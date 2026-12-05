//! Spatial simulation scheduling. Near activity gets low latency; a fair lane
//! always services distant activity, independently of render distance.
use super::{cellular, residency::Residency};
use crate::{
    fluid::{FluidStats, VoxelScalePreset},
    mesh::GeneratedChunk,
    world::{
        self, BlockId as B, World,
        activity::{MAX_ACTIVE_CHUNKS, Mask},
        chunk_coord_from_world_block,
    },
};
use glam::IVec3;
use std::{
    collections::{HashSet, VecDeque},
    sync::mpsc,
    time::Duration,
};
// The simulation shares the frame with streaming and meshing. Two and a half
// milliseconds is enough for visible flow while avoiding a permanent catch-up
// debt on fine voxel worlds.
// Timers count fixed simulation ticks (125 ms each), not wall time.
const NEAR_REFRESH_TICKS: u64 = 4;
const RETRY_TICKS: u64 = 16;
const FRAME_BUDGET: Duration = Duration::from_micros(2_500);
// Water gets a larger slice only while its backlog grows. At the fixed slice a
// flooded cave or dam break advanced at the pace of the slowest frame, because
// every unprocessed cell waited for the next tick.
const WATER_BACKLOG_CELLS: usize = 2_048;
const WATER_BACKLOG_BUDGET: Duration = Duration::from_micros(6_000);

fn water_budget(pending: usize) -> Duration {
    if pending > WATER_BACKLOG_CELLS {
        WATER_BACKLOG_BUDGET
    } else {
        FRAME_BUDGET
    }
}
const FACTORY_BUDGET: Duration = Duration::from_micros(750);
// Per-tick work cap. Wall time (`deadline`) is the real frame guard; this only
// stops one tick from monopolising a frame. The old 768 cap starved wet areas:
// a dam break with ~850 active cells flowed at a third of its intended speed.
const MAX_CELLS: usize = 8192;
/// Per-step cell cap under the default-off `fixed_step_sim_quota` world system.
pub(super) const FIXED_STEP_SIM_OPS: usize = 2048;
static WATER_CELL_QUOTA: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Counted water cells per tick; 0 keeps the wall-clock budget.
pub fn set_water_cell_quota(n: u32) { WATER_CELL_QUOTA.store(n, std::sync::atomic::Ordering::Relaxed); }
pub fn water_cell_quota() -> u32 { WATER_CELL_QUOTA.load(std::sync::atomic::Ordering::Relaxed) }
static COUNTED_DEBT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// World rule (default off): cellular carry-over is counted in cells, not wall microseconds.
pub fn set_counted_debt(on: bool) { COUNTED_DEBT.store(on, std::sync::atomic::Ordering::Relaxed); }
pub fn counted_debt_enabled() -> bool { COUNTED_DEBT.load(std::sync::atomic::Ordering::Relaxed) }
static TICK_CLOCKED_EDITS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// World rule (default off): tool edits are released by a per-tick count in (priority,
/// enqueue tick, cell) order, keyed on the 120 Hz tick, instead of on source readiness alone.
pub fn set_tick_clocked_edits(on: bool) { TICK_CLOCKED_EDITS.store(on, std::sync::atomic::Ordering::Relaxed); }
pub fn tick_clocked_edits() -> bool { TICK_CLOCKED_EDITS.load(std::sync::atomic::Ordering::Relaxed) }
/// Last published (queued, released, clock tick, released in last update) of the tick-clocked edit queue.
static EDIT_CLOCK_STATE: [std::sync::atomic::AtomicU64; 4] = [const { std::sync::atomic::AtomicU64::new(0) }; 4];
pub fn tick_clocked_edit_report() -> [u64; 4] {
    EDIT_CLOCK_STATE.each_ref().map(|v| v.load(std::sync::atomic::Ordering::Relaxed))
}
/// Report-only counters for system water_quota_per_tick: (fluid steps run under the
/// switch, steps cut at the per-tick allowance, peak cells in one such step). Never steer stepping.
static PER_TICK_QUOTA_STATS: [std::sync::atomic::AtomicU64; 3] = [const { std::sync::atomic::AtomicU64::new(0) }; 3];
/// `(steps, steps_at_quota, peak_cells, allowance)` for the water_quota_per_tick switch.
pub fn water_per_tick_quota_report() -> [u64; 4] {
    let [a, b, c] = PER_TICK_QUOTA_STATS.each_ref().map(|v| v.load(std::sync::atomic::Ordering::Relaxed));
    [a, b, c, counted_quota() as u64]
}
/// Report-only `(last activity tick stepped under water_quota_per_tick, peak grouped-step
/// count published under it)`; the peak must stay 1 for the tick-keyed quota. Never steers stepping.
static PER_TICK_QUOTA_KEYS: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];
/// `(last_tick, peak_grouped_steps)` for the water_quota_per_tick switch.
pub fn water_per_tick_quota_keys() -> [u64; 2] {
    PER_TICK_QUOTA_KEYS.each_ref().map(|v| v.load(std::sync::atomic::Ordering::Relaxed))
}
fn note_per_tick_quota_step(cells: usize, allowance: usize, tick: u64) {
    use std::sync::atomic::Ordering::Relaxed;
    PER_TICK_QUOTA_KEYS[0].store(tick, Relaxed);
    PER_TICK_QUOTA_KEYS[1].fetch_max(u64::from(super::cellular::fluid_grouped_steps()), Relaxed);
    PER_TICK_QUOTA_STATS[0].fetch_add(1, Relaxed);
    if cells >= allowance { PER_TICK_QUOTA_STATS[1].fetch_add(1, Relaxed); }
    PER_TICK_QUOTA_STATS[2].fetch_max(cells as u64, Relaxed);
}
/// Per-step cell quota used by the counted-debt rule (the water quota, or `MAX_CELLS` when unset).
fn counted_quota() -> usize {
    match water_cell_quota() { 0 => MAX_CELLS, q => (q as usize).clamp(512, MAX_CELLS) }
}
// Generated cave floors hold hundreds of thousands of unsettled water cells per
// view. Seeding them all at load filled the queue faster than sources could be
// regenerated, so a player's own edit waited tens of seconds behind them.
// Seeds farther than this (in chunks) wait until the player comes near. Cave
// floors lie two to three chunks under the surface, so the vertical reach is short.
const SEED_RADIUS: i32 = 4;
const SEED_DEPTH: i32 = 1;
const MAX_DORMANT: usize = 8192;
// Chunks a tool edit touched are visited first on every cellular tick for this
// long. In the near lane they waited their turn in a rotation of up to 125
// backlogged chunks, so a broken block's sand or water moved about once per
// half second and physics looked paused.
const EDIT_PRIORITY_TICKS: u64 = 64;
const MAX_EDIT_CHUNKS: usize = 32;
struct Recovery {
    rx: mpsc::Receiver<Option<IVec3>>,
    generation: u64,
}
/// Reserved share of chunk visits for chunks that just moved water. Off by default.
pub static FRONT_LANE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Front-lane visits that served a chunk / found the lane empty (stat only).
pub static FRONT_SERVED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static FRONT_IDLE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Step active chunks beyond 64 m of every player on alternate ticks. Off by default.
static FAR_HALF_RATE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static FAR_CHUNK_SKIPS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub fn set_far_half_rate(on: bool) {
    FAR_HALF_RATE.store(on, std::sync::atomic::Ordering::Relaxed);
}
pub fn far_half_rate_enabled() -> bool {
    FAR_HALF_RATE.load(std::sync::atomic::Ordering::Relaxed)
}
pub fn far_chunk_skips() -> u64 {
    FAR_CHUNK_SKIPS.load(std::sync::atomic::Ordering::Relaxed)
}
/// Low-power preset: far half rate, catch-up cap 1, half the water quota, and chunk sleep
/// stamps (synced onto the world in `WorldSimulation::update`). Off by default.
static LOW_POWER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static PRIOR_FAR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static PRIOR_CATCHUP: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(4);
static PRIOR_QUOTA: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Turn the low-power preset on (saving the three prior values) or off (restoring them).
pub fn apply_low_power(on: bool) {
    use std::sync::atomic::Ordering::Relaxed;
    if LOW_POWER.swap(on, Relaxed) == on {
        return;
    }
    if on {
        PRIOR_FAR.store(far_half_rate_enabled(), Relaxed);
        PRIOR_CATCHUP.store(cellular_catch_up_cap(), Relaxed);
        PRIOR_QUOTA.store(water_cell_quota(), Relaxed);
        PRIOR_CELLULAR_FAR.store(cellular_far_half_enabled(), Relaxed);
        set_cellular_far_half(true);
        set_far_half_rate(true);
        set_cellular_catch_up_cap(1);
        set_water_cell_quota(water_cell_quota() / 2);
    } else {
        set_far_half_rate(PRIOR_FAR.load(Relaxed));
        set_cellular_catch_up_cap(PRIOR_CATCHUP.load(Relaxed));
        set_water_cell_quota(PRIOR_QUOTA.load(Relaxed));
        set_cellular_far_half(PRIOR_CELLULAR_FAR.load(Relaxed));
    }
}
static PRIOR_CELLULAR_FAR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Low-power field: chunks whose whole 3x3x3 neighbourhood lies beyond 64 m of every
/// player step cellular work on even fixed ticks only (one shared parity, no per-chunk
/// hash), so the boundary ring stays full rate. Replaces the hashed far rule while on.
static CELLULAR_FAR_HALF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static CELLULAR_FAR_SKIPS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub fn set_cellular_far_half(on: bool) {
    CELLULAR_FAR_HALF.store(on, std::sync::atomic::Ordering::Relaxed);
}
pub fn cellular_far_half_enabled() -> bool {
    CELLULAR_FAR_HALF.load(std::sync::atomic::Ordering::Relaxed)
}
/// Chunk visits deferred by the shared-parity far rule; their activity bits stay queued.
pub fn cellular_far_skips() -> u64 {
    CELLULAR_FAR_SKIPS.load(std::sync::atomic::Ordering::Relaxed)
}
/// Zeroes the far-skip counter so off/on runs can be compared from the same start.
pub fn reset_cellular_far_skips() {
    CELLULAR_FAR_SKIPS.store(0, std::sync::atomic::Ordering::Relaxed);
}
/// Shared-parity far rule: true when chunk `c` and all 26 neighbours lie beyond 64 m
/// (Chebyshev chunk distance > r + 1) of every player chunk and the fixed tick is odd.
pub fn cellular_far_skip(c: IVec3, centers: &[IVec3], voxel_m: f32, tick: u64) -> bool {
    let r = (64.0 / (32.0 * voxel_m.max(1.0e-3))).ceil() as i32;
    tick & 1 != 0
        && centers.iter().all(|&p| {
            let d = (c - p).abs();
            d.x.max(d.y).max(d.z) > r + 1
        })
}
/// Deterministic classifier check at 1 m voxels (r = 2 chunks): `[far_odd, far_even,
/// boundary_odd, near_odd, two_players_odd]`. Expected `[true, false, false, false, false]`.
pub fn probe_cellular_far_rule() -> [bool; 5] {
    let p = [IVec3::ZERO];
    [
        cellular_far_skip(IVec3::new(4, 0, 0), &p, 1.0, 1),
        cellular_far_skip(IVec3::new(4, 0, 0), &p, 1.0, 2),
        cellular_far_skip(IVec3::new(3, 0, 0), &p, 1.0, 1),
        cellular_far_skip(IVec3::new(1, 1, 0), &p, 1.0, 1),
        cellular_far_skip(IVec3::new(4, 0, 0), &[IVec3::ZERO, IVec3::new(6, 0, 0)], 1.0, 1),
    ]
}
pub fn low_power_enabled() -> bool {
    LOW_POWER.load(std::sync::atomic::Ordering::Relaxed)
}
/// `(far_half_rate, catch_up_cap, water_quota)` saved when the preset is on, so preferences keep the player's own values.
pub fn low_power_prior() -> Option<(bool, u32, u32)> {
    use std::sync::atomic::Ordering::Relaxed;
    low_power_enabled().then(|| (PRIOR_FAR.load(Relaxed), PRIOR_CATCHUP.load(Relaxed), PRIOR_QUOTA.load(Relaxed)))
}
/// Conduct heat in chunks beyond `near_radius_m()` of every player on alternate ticks. Off by default.
static THERMAL_FAR_HALF_RATE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub(super) static THERMAL_FAR_SKIPS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub fn set_thermal_far_half_rate(on: bool) {
    THERMAL_FAR_HALF_RATE.store(on, std::sync::atomic::Ordering::Relaxed);
}
pub fn thermal_far_half_rate_enabled() -> bool {
    THERMAL_FAR_HALF_RATE.load(std::sync::atomic::Ordering::Relaxed)
}
/// Thermal cell steps deferred by the far half-rate rule (stat only).
pub fn thermal_far_skips() -> u64 {
    THERMAL_FAR_SKIPS.load(std::sync::atomic::Ordering::Relaxed)
}
const FRONT_CAP: usize = 512;
pub struct WorldSimulation {
    pub(crate) player_tick: engine_core::time::TickId,
    pub(crate) cpu_region: Option<super::cpu_region::Region>,
    pub(crate) authority_error: Option<String>,
    /// `VOXEL_CA_REGION=1` read once at construction; off by default.
    ca_region_switch: bool,
    /// Snapshot published by the last CPU region step (switch-driven path).
    pub(crate) last_region_step: Option<std::sync::Arc<super::cpu_region::Snapshot>>,
    enabled: bool,
    scale: VoxelScalePreset,
    sources: Residency,
    tool_source: super::tool_source::Source,
    cellular_debt_us: u64,
    stats: FluidStats,
    near: VecDeque<IVec3>,
    ready: VecDeque<IVec3>,
    ready_set: crate::fast_hash::FastSet<IVec3>,
    // Front lane (`/gamerule waterfronts true`): chunks whose last batch moved mass.
    front: VecDeque<IVec3>,
    front_set: crate::fast_hash::FastSet<IVec3>,
    next_near: u64,
    near_centers: Vec<IVec3>,
    guest_turn: u64,
    recovery: Option<Recovery>,
    next_recovery: u64,
    machine_cursor: usize,
    smeltery_work: world::smeltery::Work,
    springs: super::springs::Springs,
    visited: crate::fast_hash::FastSet<IVec3>,
    touched: crate::fast_hash::FastSet<IVec3>,
    // Reused per-chunk snapshot of pending cells; avoids a fresh allocation each tick.
    batch: Vec<IVec3>,
    // Load-time seeds outside `SEED_RADIUS`, merged when the player approaches.
    // Runtime only: a reload re-seeds from the streamed chunks.
    dormant: crate::fast_hash::FastMap<IVec3, Box<Mask>>,
    seed_centers: Vec<IVec3>,
    wake_queue: VecDeque<(IVec3, Box<Mask>)>,
    // Edited chunk -> last cellular tick it keeps priority. Runtime only.
    edited: crate::fast_hash::FastMap<IVec3, u64>,
    edit_cells: VecDeque<IVec3>,
    /// When set, counted units (not wall time) end the cellular step.
    pub(crate) unit_budget: Option<engine_core::time::UnitBudget>,
    quota_applied: bool,
    pub status: Option<String>,
    /// Counted cellular work; runtime only, never saved or hashed.
    pub(crate) work: WorkCounters,
}
/// Integer totals of legacy cellular work done by `WorldSimulation::update`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorkCounters {
    /// Cellular catch-up steps run.
    pub cellular_steps: u64,
    /// Cells taken from the activity set and stepped.
    pub cells_stepped: u64,
    /// Steps that stopped on `MAX_CELLS` or the budget with work left.
    pub budget_exhausted_steps: u32,
    /// Most cells stepped in one cellular step.
    pub peak_cells_in_step: u32,
    /// Rigid-body substeps run (one per body per substep, capped per tick).
    pub bodies_stepped: u64,
    /// Stepped cells whose block was heat-active (fire, lava, steam...) at step start.
    pub thermal_cells: u64,
    /// Chunk sleep stamps (`activity_sleep_stamps` rule); zero while the rule is off.
    pub cells_slept: u64,
    pub cells_woken: u64,
    pub wake_gap_ticks_max: u64,
    /// Sleep stamps evicted at the 65,536-entry cap.
    pub stamps_evicted: u64,
    /// Last fixed-step tick on which `cells_stepped` rose (0 if none).
    pub settle_tick: u64,
    /// Fixed-step ticks on which at least one cellular cell was stepped.
    pub busy_ticks: u64,
    /// Cells visited by support searches in the last edit hook.
    pub support_visits: u32,
    /// Counted-debt rule: unused cells (`quota - cells served`) carried into the next step; 0 while off.
    pub debt_cells: u32,
    /// Factory machines serviced by `factory::tick_world` (the `machine_cursor` advance).
    pub factory_jobs: u64,
}
impl WorkCounters {
    pub fn json(&self) -> String {
        format!("{{\"cellular_steps\":{},\"cells_stepped\":{},\"budget_exhausted_steps\":{},\"peak_cells_in_step\":{},\"bodies_stepped\":{},\"thermal_cells\":{},\"cells_slept\":{},\"cells_woken\":{},\"wake_gap_ticks_max\":{},\"stamps_evicted\":{},\"settle_tick\":{},\"busy_ticks\":{},\"support_visits\":{},\"thermal_far_skips\":{},\"debt_cells\":{},\"factory_jobs\":{},\"cellular_far_skips\":{}}}",
            self.cellular_steps, self.cells_stepped, self.budget_exhausted_steps, self.peak_cells_in_step, self.bodies_stepped, self.thermal_cells,
            self.cells_slept, self.cells_woken, self.wake_gap_ticks_max, self.stamps_evicted, self.settle_tick, self.busy_ticks, self.support_visits,
            thermal_far_skips(), self.debt_cells, self.factory_jobs, cellular_far_skips())
    }
    /// Copy the activity sleep totals in (they are kept by `Activity`).
    pub fn with_sleep(mut self, s: crate::world::activity::SleepCounters) -> Self {
        self.cells_slept = s.cells_slept;
        self.cells_woken = s.cells_woken;
        self.wake_gap_ticks_max = s.wake_gap_ticks_max;
        self.stamps_evicted = s.stamps_evicted;
        self
    }
}
static LAST_CELLULAR_DEBT_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static CELLULAR_CATCH_UP_CAP: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(4);
static NEAR_LANE_EIGHTHS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(6);
static NEAR_RADIUS_M: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(48);
pub static NEAR_SERVED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static FAIR_SERVED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Eighths of chunk visits given to the near lane; 4..=7, default 6 (the old 3/4 pattern).
pub fn set_near_lane_eighths(n: u32) { NEAR_LANE_EIGHTHS.store(n.clamp(4, 7), std::sync::atomic::Ordering::Relaxed); }
pub fn near_lane_eighths() -> u32 { NEAR_LANE_EIGHTHS.load(std::sync::atomic::Ordering::Relaxed).clamp(4, 7) }
/// Near-list radius in metres; 8..=64, default 48.
pub fn set_near_radius_m(n: u32) { NEAR_RADIUS_M.store(n.clamp(8, 64), std::sync::atomic::Ordering::Relaxed); }
pub fn near_radius_m() -> u32 { NEAR_RADIUS_M.load(std::sync::atomic::Ordering::Relaxed).clamp(8, 64) }
static CATCH_UP_DEFERRED:std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Cellular ticks one frame may run to catch up; clamped to 1..=4 (default 4).
pub fn set_cellular_catch_up_cap(n: u32) { CELLULAR_CATCH_UP_CAP.store(n.clamp(1, 4), std::sync::atomic::Ordering::Relaxed); }
pub fn cellular_catch_up_cap() -> u32 { CELLULAR_CATCH_UP_CAP.load(std::sync::atomic::Ordering::Relaxed).clamp(1, 4) }
/// Frames that left cellular debt behind.
pub fn catch_up_deferred() -> u64 { CATCH_UP_DEFERRED.load(std::sync::atomic::Ordering::Relaxed) }
/// Work counters last published by any simulation pass (read by the dev engine).
static LAST_REGION: std::sync::Mutex<Option<(u64, u64, u64)>> = std::sync::Mutex::new(None);
static LAST_WORK: std::sync::Mutex<Option<WorkCounters>> = std::sync::Mutex::new(None);
/// Dev-engine cell cap for the water pass when the session sets none; 0 = off (wall-clock budget).
pub static DEBUG_UNIT_BUDGET: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

impl WorldSimulation {
    /// Check authority deadlines before *any* gameplay writer runs this step.
    pub(crate) fn prepare_step(&mut self) -> bool {
        if self.authority_error.is_some() { return false; }
        let result = self.player_tick.next().ok_or_else(|| "player tick exhausted".to_string())
            .and_then(|tick| match (&mut self.cpu_region, tick.cellular_tick()) {
                (Some(region), Some(ca_tick)) => region.ready(ca_tick),
                _ => Ok(true),
            });
        if matches!(result, Ok(false)) {
            let slow = self.cpu_region.as_ref().is_some_and(|r| r.stall_exceeded());
            self.status = Some(if slow { "Waiting for slow GPU cellular result" } else { "Waiting for GPU cellular result" }.into());
            return false;
        }
        if let Err(error) = result {
            self.status = Some(error.clone());
            self.authority_error = Some(error);
            return false;
        }
        if self.cpu_region.is_some() { self.status = None; }
        true
    }
    /// The per-frame wall-clock budget the windowed game grants a pass.
    pub fn live_budget(world: &World) -> super::Budget {
        // `VOXEL_SIM_TICK_BUDGET=1`: no wall deadline; the per-tick MAX_CELLS
        // count caps work, so a window run matches the headless hash.
        // Counted-debt rule: the allowance comes from the carried cell count, not wall time.
        // A per-tick thermal quota (preference, default 0) is likewise tick-keyed: grouped
        // FrameSteps must not cut thermal or ice-melt cells by wall time, so drop the deadline.
        // World system `fixed_sand_quota`: sand is capped per tick, so grouped steps share no wall deadline.
        if counted_debt_enabled() || water_cell_quota() > 0 || super::effective_thermal_cell_quota() > 0 || world.rules.systems.enabled("fixed_sand_quota")
            // System water_quota_per_tick: water cells are capped per fixed tick (counted quota or
            // MAX_CELLS), so grouped FrameSteps cannot move water work between ticks by wall time.
            || world.rules.systems.enabled("water_quota_per_tick")
            // System deterministic_rigid_quota: rigid contacts/fractures are capped per tick, and the
            // cells they read must not shift between grouped FrameSteps by wall time either.
            || world.rules.systems.enabled("deterministic_rigid_quota")
            // System fixed_step_sim_quota: each 120 Hz step gets the same FIXED_STEP_SIM_OPS cell
            // cap instead of sharing one Instant deadline across grouped FrameSteps.
            || world.rules.systems.enabled("fixed_step_sim_quota")
            // CLI `--deterministic-step-budget`: every caller (residency, undo replay, passes run
            // before the first `fixed::finish`) drops the shared wall deadline from frame one.
            || super::fixed::deterministic_step_budget()
            // World rule tick_clocked_edits: edits are released by the 120 Hz tick quota, so the
            // cells they wake are capped per tick (MAX_CELLS) instead of by a millisecond allowance.
            || tick_clocked_edits()
            // CLI `--fluid-step-quota`: grouped catch-up ticks are capped by cell count, not wall time.
            || super::cellular::fluid_step_quota_flag()
            // CLI `--cellular-water-quota`: water transfers are capped per fixed tick by count.
            || super::cellular::water_transfer_quota() > 0
            // CLI `--drainage-step-quota` / rule drainageStepQuota: drainage is capped at 256 cells
            // per fixed tick with carry-over, so grouped FrameSteps need no wall deadline.
            || super::cellular::drainage_step_quota_flag()
            // CLI `--cellular-granular-quota=N` or the granular quota preference: sand is capped
            // per tick by count, so no wall deadline.
            || super::cellular::granular_quota_tick_keyed() || std::env::var_os("VOXEL_SIM_TICK_BUDGET").is_some_and(|v| v == "1") {
            return super::Budget::UNBOUNDED;
        }
        super::Budget::wall(water_budget(world.activity.pending()))
    }
    /// Read-only: accumulated cellular step debt in microseconds.
    pub fn cellular_debt_us(&self) -> u64 { self.cellular_debt_us }
    /// Read-only: last published CPU-region snapshot (tick, hash, applied_sequence) of any simulation.
    pub fn last_region_readout() -> Option<(u64, u64, u64)> { LAST_REGION.lock().ok().and_then(|r| *r) }
    /// Debt last published by any simulation pass (for the dev engine, which has no sim handle).
    pub fn last_cellular_debt_us() -> u64 { LAST_CELLULAR_DEBT_US.load(std::sync::atomic::Ordering::Relaxed) }
    /// Work counters last published by any simulation pass (for the dev engine).
    pub fn last_work() -> WorkCounters {
        let mut w = LAST_WORK.lock().ok().and_then(|w| *w).unwrap_or_default();
        w.support_visits = super::rigid::SUPPORT_VISITS.load(std::sync::atomic::Ordering::Relaxed);
        w
    }
    pub fn new() -> Self {
        Self {
            player_tick: Default::default(),
            cpu_region: None,
            authority_error: None,
            ca_region_switch: crate::dev_switches::is("VOXEL_CA_REGION", "1"),
            last_region_step: None,
            enabled: true,
            scale: VoxelScalePreset::OneMeter,
            sources: Residency::default(),
            tool_source: Default::default(),
            cellular_debt_us: 0,
            stats: FluidStats::default(),
            near: VecDeque::new(),
            ready: VecDeque::new(),
            ready_set: Default::default(),
            front: VecDeque::new(),
            front_set: Default::default(),
            next_near: 0,
            near_centers: Vec::new(),
            guest_turn: 0,
            recovery: None,
            next_recovery: 0,
            status: None,
            machine_cursor: 0,
            smeltery_work: Default::default(),
            springs: Default::default(),
            visited: crate::fast_hash::FastSet::with_capacity_and_hasher(MAX_CELLS, Default::default()),
            touched: crate::fast_hash::FastSet::with_capacity_and_hasher(128, Default::default()),
            batch: Vec::with_capacity(256),
            dormant: Default::default(),
            seed_centers: Vec::new(),
            wake_queue: VecDeque::new(),
            edited: Default::default(),
            edit_cells: VecDeque::new(),
            unit_budget: None,
            quota_applied: false,
            work: WorkCounters::default(),
        }
    }
    /// Gives the chunks an edit at `p` can wake priority for a few seconds.
    fn prioritize_edit(&mut self, tick: u64, p: IVec3) {
        let until = tick.saturating_add(EDIT_PRIORITY_TICKS);
        for d in std::iter::once(IVec3::ZERO).chain(world::activity::WAKE_NEIGHBORS) {
            let c = chunk_coord_from_world_block(p + d);
            if let Some(t) = self.edited.get_mut(&c) {
                *t = until;
            } else if self.edited.len() < MAX_EDIT_CHUNKS {
                self.edited.insert(c, until);
            }
        }
    }
    #[cfg(test)]
    pub fn edit_priority_chunks(&self) -> usize {
        self.edited.len()
    }
    /// Wakes a streamed chunk's candidate cells now if near `player`, else later.
    pub fn seed(&mut self, world: &mut World, player: IVec3, c: IVec3, mask: Box<Mask>) {
        let center = chunk_coord_from_world_block(player);
        if within_seed_radius(center, c) {
            self.wake_or_queue(world, c, mask);
            return;
        }
        if let Some(held) = self.dormant.get_mut(&c) {
            for (a, b) in held.iter_mut().zip(mask.iter()) {
                *a |= b;
            }
            return;
        }
        if self.dormant.len() >= MAX_DORMANT {
            // Forget the farthest; its water stays still until an edit wakes it.
            let far = self.dormant.keys().copied().max_by_key(|k| (*k - center).abs().max_element());
            match far {
                Some(far) if (far - center).abs().max_element() > (c - center).abs().max_element() => {
                    self.dormant.remove(&far);
                }
                _ => return,
            }
        }
        self.dormant.insert(c, mask);
        self.seed_centers.clear();
    }
    fn wake_dormant(&mut self, world: &mut World, centers: &[IVec3]) {
        if self.seed_centers == centers {
            return;
        }
        self.seed_centers.clear();
        self.seed_centers.extend_from_slice(centers);
        let near: Vec<IVec3> = self.dormant.keys().copied()
            .filter(|&c| centers.iter().any(|&center| within_seed_radius(center, c))).collect();
        for c in near {
            if let Some(mask) = self.dormant.remove(&c) {
                self.wake_or_queue(world, c, mask);
            }
        }
    }
    /// Merges a wake now, or queues it for the per-tick drain when `split_wake_seeds` is on.
    fn wake_or_queue(&mut self, world: &mut World, c: IVec3, mask: Box<Mask>) {
        if !world.rules.systems.enabled("split_wake_seeds") {
            world.activity.merge(c, &mask);
            return;
        }
        if let Some((_, held)) = self.wake_queue.iter_mut().find(|(k, _)| *k == c) {
            for (a, b) in held.iter_mut().zip(mask.iter()) {
                *a |= b;
            }
        } else {
            self.wake_queue.push_back((c, mask));
        }
    }
    /// Releases at most SPLIT_WAKE_CHUNKS / SPLIT_WAKE_CELLS of queued wakes, nearest first.
    fn drain_wake_queue(&mut self, world: &mut World, centers: &[IVec3]) {
        if self.wake_queue.is_empty() {
            super::cellular::set_split_wake_last_tick(0);
            return;
        }
        self.wake_queue.make_contiguous().sort_by_cached_key(|(c, _)| {
            let d = centers.iter().map(|&a| (*c - a).as_i64vec3().length_squared())
                .min().unwrap_or(0);
            (d, c.y, c.z, c.x)
        });
        let mut chunks = 0;
        let mut cells = 0u32;
        while let Some((_, mask)) = self.wake_queue.front() {
            let n: u32 = mask.iter().map(|w| w.count_ones()).sum();
            if chunks >= super::cellular::SPLIT_WAKE_CHUNKS
                || (chunks > 0 && cells + n > super::cellular::SPLIT_WAKE_CELLS) {
                break;
            }
            if let Some((c, mask)) = self.wake_queue.pop_front() {
                world.activity.merge(c, &mask);
            }
            chunks += 1;
            cells += n;
        }
        super::cellular::set_split_wake_last_tick(cells);
    }
    pub fn dormant_chunks(&self) -> usize {
        self.dormant.len()
    }
    pub fn reset_for_world(&mut self, scale: VoxelScalePreset) {
        self.player_tick = Default::default();
        self.cpu_region = None;
        self.authority_error = None;
        self.scale = scale;
        self.sources.reset();
        self.tool_source.reset();
        self.cellular_debt_us = 0;
        self.machine_cursor = 0;
        self.smeltery_work = Default::default();
        self.springs = Default::default();
        self.stats = FluidStats::default();
        self.near.clear();
        self.ready.clear();
        self.ready_set.clear();
        self.recovery = None;
        self.next_near = 0;
        self.near_centers.clear();
        self.next_recovery = 0;
        self.status = None;
        self.dormant.clear();
        self.seed_centers.clear();
        self.wake_queue.clear();
        self.edited.clear();
        self.edit_cells.clear();
        // Front-lane coordinates belong to the previous world.
        self.front.clear();
        self.front_set.clear();
    }
    /// Block until every requested chunk has been generated and queued. Used
    /// by headless runs so a tick never depends on worker timing.
    pub fn settle(&mut self, world: &mut World) {
        if self.cpu_region.is_some() { return; }
        loop {
            self.sources.poll(world);
            for c in self.sources.completed() {
                self.queue_ready(world, c);
            }
            if self.sources.is_idle() {
                return;
            }
            std::thread::sleep(Duration::from_micros(200));
        }
    }
    pub fn set_enabled(&mut self, v: bool) {
        self.enabled = self.cpu_region.is_some() || v;
    }
    /// Cold player sources have an independent bounded worker. The stroke
    /// stays queued while it runs; no generation or disk wait enters the frame.
    pub fn prefetch_tool_edit(&mut self, world: &mut World, p: IVec3) {
        // Start cold generation during the swing, rather than after break time.
        // This loads source data only; it grants no terrain edit admission.
        if let super::tool_source::Admission::Failed(error) = self.tool_source.prepare(world, p) {
            self.status = Some(error);
        }
    }

    pub fn prepare_tool_edit(&mut self, world: &mut World, p: IVec3) -> bool {
        self.prepare_tool_edit_ranked(world, p, super::tool_source::PRIORITY_DIRECT)
    }
    /// Follow-on cells of one action (vein mining): with `tick_clocked_edits` on they are
    /// released after direct edits queued in the same tick; otherwise identical to `prepare_tool_edit`.
    pub fn prepare_follow_on_edit(&mut self, world: &mut World, p: IVec3) -> bool {
        self.prepare_tool_edit_ranked(world, p, super::tool_source::PRIORITY_FOLLOW_ON)
    }
    fn prepare_tool_edit_ranked(&mut self, world: &mut World, p: IVec3, priority: u8) -> bool {
        if !tick_clocked_edits() {
            return self.prepare_tool_edit_now(world, p);
        }
        if !self.tool_source.clock.admit(p, priority) {
            // Not released yet: start the cold source load, then wait for the tick quota.
            self.prefetch_tool_edit(world, p);
            self.tool_source.waiting = true;
            return false;
        }
        // Released: a source that is not ready yet is waited on, never skipped.
        let ready = self.prepare_tool_edit_now(world, p);
        if ready { self.tool_source.clock.consume(p); }
        ready
    }
    /// (queued, released, tick) of the tick-clocked edit queue.
    pub fn tick_clocked_edit_state(&self) -> (usize, usize, u64) {
        let c = &self.tool_source.clock;
        (c.queued(), c.released(), c.tick)
    }
    fn prepare_tool_edit_now(&mut self, world: &mut World, p: IVec3) -> bool {
        self.prioritize_edit(world.activity.tick, p);
        let admission = if tick_clocked_edits() { self.tool_source.prepare_settled(world, p) } else { self.tool_source.prepare(world, p) };
        match admission {
            super::tool_source::Admission::Ready=>{
                if !world.activity.can_wake_edit(p) {
                    self.tool_source.waiting = true;
                    return false;
                }
                world.environment.make_player_room(p);
                world.environment.player_edit=true;
                let affected=[p,p+IVec3::Y,p-IVec3::Y,p+IVec3::X,p-IVec3::X,p+IVec3::Z,p-IVec3::Z];
                if crate::world::environment::State::enabled(world.generator_version)
                    && (!world.environment.can_wake(&affected) || !world.environment.can_refine(&affected)
                        || !world.environment.can_invalidate_light(p)) {
                    world.environment.player_edit=false;
                    self.tool_source.waiting=true;
                    false
                }else{
                    for d in std::iter::once(IVec3::Y).chain(std::iter::once(IVec3::ZERO)).chain(world::activity::WAKE_NEIGHBORS) {
                        let cell=p+d;
                        if self.edit_cells.len()<256 && !self.edit_cells.contains(&cell) { self.edit_cells.push_back(cell); }
                    }
                    true
                }
            },
            super::tool_source::Admission::Waiting=>false,
            super::tool_source::Admission::Failed(error)=>{self.status=Some(error);false}
        }
    }
    pub fn tool_edit_waiting(&self)->bool { self.tool_source.waiting }
    pub fn enabled(&self) -> bool {
        self.enabled
    }
    pub fn stats(&self) -> FluidStats {
        self.stats
    }
    fn queue_front(&mut self, world: &World, c: IVec3, moved: usize) {
        if moved > 0 && world.activity.contains(c) && self.front.len() < FRONT_CAP && self.front_set.insert(c) {
            self.front.push_back(c);
        }
    }
    fn queue_ready(&mut self, world: &World, c: IVec3) {
        if self.ready.len() >= MAX_ACTIVE_CHUNKS {
            self.ready.retain(|c| world.activity.contains(*c));
            self.ready_set.retain(|c| world.activity.contains(*c));
        }
        if world.activity.contains(c) && self.ready_set.insert(c) {
            self.ready.push_back(c);
        }
    }
    fn recover(&mut self, world: &mut World) -> bool {
        if !world.activity.recovery {
            return false;
        }
        if self.recovery.is_none() && world.simulation_writeback_pending() {
            // Publish pre-scan edits first. Pause background mutations briefly
            // so a busy frontier cannot keep this barrier dirty forever.
            world.request_simulation_writeback();
            return true;
        }
        if self.recovery.is_none() && world.activity.tick >= self.next_recovery {
            let (tx, rx) = mpsc::sync_channel(2);
            let view = world.regions.view.clone();
            match std::thread::Builder::new()
                .name("simulation-recovery".into())
                .spawn(move || {
                    for &c in view.records.keys() {
                        if tx.send(Some(c)).is_err() {
                            return;
                        }
                    }
                    let _ = tx.send(None);
                }) {
                Ok(_) => {
                    self.recovery = Some(Recovery {
                        rx,
                        generation: world.activity.recovery_generation,
                    })
                }
                Err(e) => {
                    self.status = Some(format!("Cannot resume simulation activity: {e}"));
                    self.next_recovery = world.activity.tick.saturating_add(RETRY_TICKS);
                }
            }
        }
        if world.activity.chunks() >= MAX_ACTIVE_CHUNKS - 16 {
            return false;
        }
        let Some(recovery) = &self.recovery else {
            return false;
        };
        // Cold/migrated checkpoints lack cell masks. Stream a chunk rescan at
        // a time without materializing a world-sized coordinate list.
        match recovery.rx.try_recv() {
            Ok(Some(c)) => {
                world.activity.merge(c, &[u64::MAX; 512]);
            }
            Ok(None) => {
                if recovery.generation == world.activity.recovery_generation {
                    world.activity.recovery = false;
                }
                self.recovery = None;
                self.next_recovery = world.activity.tick.saturating_add(RETRY_TICKS);
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.recovery = None;
                self.next_recovery = world.activity.tick.saturating_add(RETRY_TICKS);
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }
        false
    }
    pub fn update(
        &mut self,
        world: &mut World,
        player: &crate::player::Player,
        dt: f32,
        blocks: &mut HashSet<IVec3>,
        chunks: &mut HashSet<IVec3>,
        budget: super::Budget,
    ) {
        let _zone = crate::render::profile_zone::zone("sim_step");
        let quota = water_cell_quota();
        if quota > 0 {
            self.unit_budget = Some(engine_core::time::UnitBudget { quota: (quota as usize).clamp(512, MAX_CELLS) });
            self.quota_applied = true;
        } else if self.quota_applied {
            self.unit_budget = None;
            self.quota_applied = false;
        }
        // Low-power preset also turns on chunk sleep stamps (default cap); off restores the prior setting.
        world.activity.sync_low_power(low_power_enabled());
        super::cellular::set_fixed_sand_quota(world.rules.systems.enabled("fixed_sand_quota"));
        super::cellular::set_drainage_quota_system(world.rules.systems.enabled("cellular_drainage_quota_enabled"));
        let mut trace=crate::gameplay_trace::Trace::new();
        let Some(tick) = self.player_tick.next() else {
            self.authority_error = Some("player tick exhausted".into());
            return;
        };
        if self.ca_region_switch && self.cpu_region.is_none() {
            self.ca_region_switch = false; // one attempt; failure keeps the legacy path
            let p = player.pos.floor().as_ivec3();
            let origin = IVec3::new(p.x & !7, p.y & !7, p.z & !7);
            if let Ok(region) = super::cpu_region::Region::import(world, origin) {
                self.cpu_region = Some(region);
            }
        }
        if let Some(region) = self.cpu_region.as_mut() {
            if let Some(ca_tick) = tick.cellular_tick() {
                if let Err(error) = region.advance(ca_tick) {
                    self.authority_error = Some(error);
                    return;
                }
                self.last_region_step = Some(region.published.clone());
                if let Ok(mut r) = LAST_REGION.lock() {
                    *r = Some((region.published.tick, region.published.hash, region.published.applied_sequence));
                }
                world.publish_ca_view(region.published.clone(), blocks, chunks);
            }
            region.settle_results(world);
            self.player_tick = tick;
            return; // No legacy, factory extraction, rigid, thermal or residency writer.
        }
        let previous_tick = self.player_tick.0;
        self.player_tick = tick;
        if tick_clocked_edits() {
            // Keyed on the 120 Hz player tick index, never on frame dt: one 4-step frame
            // equals four 1-step frames. Each update is one completed step (bounded in advance).
            let steps = tick.0.saturating_sub(previous_tick).max(1);
            let released = self.tool_source.clock.advance(steps, super::tool_source::EDITS_PER_TICK);
            let (queued, held, clock) = self.tick_clocked_edit_state();
            for (slot, v) in EDIT_CLOCK_STATE.iter().zip([queued as u64, held as u64, clock, released as u64]) {
                slot.store(v, std::sync::atomic::Ordering::Relaxed);
            }
        }
        self.stats.applied_updates_last_step = 0;
        self.stats.simulated_chunks_last_step = 0;
        self.sources.poll(world);
        for c in self.sources.completed() {
            self.queue_ready(world, c);
        }
        trace.mark("simulation-sources");
        let anchor = chunk_coord_from_world_block(player.pos.floor().as_ivec3());
        let mut centers = vec![anchor];
        #[cfg(feature = "multiplayer")]
        if let Some(context) = &world.multiplayer {
            let scale = world.voxel_scale.meters();
            centers.extend(context.players.iter().map(|p|
                chunk_coord_from_world_block((p.feet / scale).floor().as_ivec3())));
            centers.sort_unstable_by_key(|p| (p.x, p.y, p.z));
            centers.dedup();
        }
        self.wake_dormant(world, &centers);
        world.activity.promote();
        let waiting_for_writeback = self.recover(world);
        if !waiting_for_writeback {
            world::smeltery::tick(
                world, dt, &mut self.sources, &mut self.smeltery_work,
                budget.child(Duration::from_micros(350)).min(budget),
                blocks, chunks,
            );
            if world.rules.systems.automation() {
                let cursor_before = self.machine_cursor;
                world::factory::tick_world(
                    world,
                    player,
                    dt,
                    &mut self.sources,
                    &mut self.machine_cursor,
                    budget.child(FACTORY_BUDGET).min(budget),
                    blocks,
                    chunks,
                );
                let jobs = self.machine_cursor.wrapping_sub(cursor_before) as u64;
                self.work.factory_jobs = self.work.factory_jobs.saturating_add(jobs);
            }
        }
        trace.mark("simulation-factory-recovery");
        self.status = self.sources.error.clone().or(self.status.take());
        if self.enabled && !waiting_for_writeback && dt.is_finite() && dt > 0.0 {
            self.springs.update(world, &mut self.sources, player.pos, dt, budget);
            let mut extra = None;
            #[cfg(feature = "multiplayer")]
            if world.rules.water_follows_all_players {
                if let Some(context) = &world.multiplayer {
                    let scale = world.voxel_scale.meters();
                    let mut guests: Vec<_> = context.players.iter().filter(|p| p.alive).collect();
                    guests.sort_unstable_by_key(|p| p.id);
                    if !guests.is_empty() {
                        let g = guests[(self.guest_turn % guests.len() as u64) as usize];
                        extra = Some((g.feet / scale).floor().as_ivec3());
                        self.guest_turn = self.guest_turn.wrapping_add(1);
                    }
                }
            }
            super::environment::update(world, &mut self.sources, player.pos.floor().as_ivec3(), extra, blocks, chunks,
                budget.child(Duration::from_micros(500)).min(budget));
            trace.mark("environment");
            // The counted substep quota in rigid::tick bounds the work, so the
            // wall-time gate no longer decides whether bodies step.
            {
                let substeps = super::rigid::tick(
                    &mut self.sources,
                    world,
                    dt,
                    world::player_aabb(
                        player.pos,
                        world.voxel_scale,
                        player.scale,
                        player.crouch_t,
                    ),
                    blocks,
                    chunks,
                );
                self.work.bodies_stepped += u64::from(substeps);
            }
            trace.mark("rigid");
            // Fine voxel worlds are not rendered at 50-60 fluid Hz. A 30 Hz
            // floor keeps flow responsive without paying a full simulation
            // catch-up cost every rendered frame.
            let interval = (0.08 * self.scale.meters()).max(1.0 / 30.0);
            // Time is kept as whole microseconds so repeated adds never drift.
            let interval_us = (interval * 1.0e6) as u64;
            let cap = cellular_catch_up_cap();
            let debt_limit = if cap < 4 { interval_us * cap as u64 * 2 } else { interval_us * 8 };
            self.cellular_debt_us = (self.cellular_debt_us + (dt * 1.0e6) as u64).min(debt_limit);
            LAST_CELLULAR_DEBT_US.store(self.cellular_debt_us, std::sync::atomic::Ordering::Relaxed);
            let center = chunk_coord_from_world_block(player.pos.floor().as_ivec3());
            let water_end = budget.child(water_budget(world.activity.pending())).min(budget);
            let cells_before_step = self.work.cells_stepped;
            // Report-only fluid pass timer, split by tiered cadence; never feeds a decision.
            let fluid_pass_started = std::time::Instant::now();
            let mut catch_up = 0;
            let counted = counted_debt_enabled();
            // System water_quota_per_tick: each fixed tick gets exactly its own quota, so unused
            // cells are not carried into the next tick (grouped FrameSteps cannot shift work).
            let per_tick_quota = world.rules.systems.enabled("water_quota_per_tick");
            if !counted || per_tick_quota { self.work.debt_cells = 0; }
            // `--fluid-step-quota`: publish how many catch-up steps this frame groups, so
            // water and drainage take tick-keyed caps only when more than one runs.
            // water_quota_per_tick: the grouped-frame fluid and drainage caps apply only when
            // several steps share a frame, so 1 and 4 steps per frame would cut different cells;
            // publish one step so every tick keeps the same per-tick caps.
            let grouped = if per_tick_quota { 1 } else { (self.cellular_debt_us / interval_us.max(1)).min(cap as u64) as u32 };
            super::cellular::set_fluid_grouped_steps(grouped);
            let fluid_cap = if super::cellular::fluid_step_quota_active() { super::cellular::FLUID_STEP_CELLS } else { MAX_CELLS };
            // fixed_step_sim_quota (default off): identical per-step op cap; `cells` resets each step.
            let fluid_cap = if world.rules.systems.enabled("fixed_step_sim_quota") { fluid_cap.min(FIXED_STEP_SIM_OPS) } else { fluid_cap };
            // Report-only cost of grouped catch-up frames (quota on vs off); never steers stepping.
            let grouped_started = (super::cellular::fluid_grouped_steps() > 1).then(std::time::Instant::now);
            while self.cellular_debt_us >= interval_us && catch_up < cap && (counted || per_tick_quota || water_end.has_time()) {
                self.cellular_debt_us -= interval_us;
                LAST_CELLULAR_DEBT_US.store(self.cellular_debt_us, std::sync::atomic::Ordering::Relaxed);
                catch_up += 1;
                world.activity.tick = world.activity.tick.wrapping_add(1);
                // Open this tick's water transfer window (no-op at quota 0, the default).
                super::cellular::water_quota_begin_tick(world.activity.tick);
                self.drain_wake_queue(world, &centers);
                // Rebuild the near list when the player crosses a chunk, or
                // every half second. Rebuilding it every 125 ms at quarter
                // scale scanned thousands of inactive chunk coordinates.
                if self.near_centers != centers || world.activity.tick >= self.next_near {
                    self.near.clear();
                    let r = (near_radius_m() as f32 / (32.0 * self.scale.meters())).ceil() as i32;
                    self.near.extend(world.activity.active_chunks().filter(|&c|
                        centers.iter().any(|&a| (c - a).abs().max_element() <= r)));
                    self.near.make_contiguous().sort_by_cached_key(|c| {
                        let d = centers.iter().map(|&a| (*c - a).as_i64vec3().length_squared())
                            .min().unwrap_or(0);
                        (d, c.y, c.z, c.x)
                    });
                    self.near_centers.clone_from(&centers);
                    self.next_near = world.activity.tick.saturating_add(NEAR_REFRESH_TICKS);
                }
                let body = world::player_aabb(
                    player.pos,
                    world.voxel_scale,
                    player.scale,
                    player.crouch_t,
                );
                // Flag --thermal-near-priority (default off): 64 m near bucket for the thermal quota.
                super::thermal::set_near_focus(player.pos.floor().as_ivec3(), (64.0 / self.scale.meters()).ceil() as i32);
                // Flag --thermal-step-quota (default off): this tick's sorted far-key window.
                super::thermal::refresh_far_window(world, player.pos.floor().as_ivec3(), (64.0 / self.scale.meters()).ceil() as i32);
                if world.rules.warm_ice_melts {
                    // Rule warm_ice_melts: bounded scan, 64 m around the player.
                    let r = (64.0 / self.scale.meters()).ceil() as i32;
                    super::thermal::enrol_warm_ice(&mut self.sources, world, player.pos.floor().as_ivec3(), r);
                }
                let ice_thaw = world.rules.systems.enabled("ice_thaw");
                if super::thermal::ambient_ice_sweep() || ice_thaw || world.rules.systems.enabled("ambient_ice_sweep") {
                    // Rule ambient_ice_sweep: 64 seeded cells of a 96-cell box around the player.
                    let r = super::thermal::AMBIENT_ICE_SWEEP_RADIUS;
                    super::thermal::sweep_ambient_ice(&mut self.sources, world, player.pos.floor().as_ivec3(), r);
                }
                // Switch --thermal-shaded-ice-wake (default off): buried and shaded warm ice.
                let r = super::thermal::AMBIENT_ICE_SWEEP_RADIUS;
                super::thermal::wake_shaded_ice(&mut self.sources, world, player.pos.floor().as_ivec3(), r);
                if super::heat::freeze_surface_water_enabled() {
                    // Rule freeze_surface_water: capped open-water scan, 64 m around the player.
                    let r = (64.0 / self.scale.meters()).ceil() as i32;
                    super::thermal::enrol_cold_water(&mut self.sources, world, player.pos.floor().as_ivec3(), r);
                }
                if super::thermal::warm_ice_edit_enrol() || ice_thaw {
                    // Rule warm_ice_edit_enrol: edited ice (placed or uncovered)
                    // joins the thermal set this step; bounded by the 256-cell queue.
                    for i in 0..self.edit_cells.len() {
                        let Some(&p) = self.edit_cells.get(i) else { break };
                        super::thermal::enrol_edited_ice(&mut self.sources, world, p);
                    }
                }
                if super::heat::block_light_melt_enabled() {
                    // --thermal-block-light-melt: a placed light source enrols the ice it lights.
                    for i in 0..self.edit_cells.len() {
                        let Some(&p) = self.edit_cells.get(i) else { break };
                        super::thermal::enrol_lit_meltables(world, p);
                    }
                }
                self.visited.clear();
                self.touched.clear();
                // --thermal-phase-priority (default off): reserved phase cells run before the live budget.
                super::thermal::phase_priority_prepass(&mut self.sources, world, &mut self.visited, blocks, chunks);
                let tick = world.activity.tick;
                self.edited.retain(|_, until| *until >= tick);
                let mut edited: Vec<IVec3> =
                    self.edited.keys().copied().filter(|&c| world.activity.contains(c)).collect();
                edited.sort_unstable_by_key(|c| {
                    let d = (*c - center).as_i64vec3();
                    (d.length_squared(), c.y, c.z, c.x)
                });
                let mut cells = 0;
                // Nearby reactions must not wait behind a saved chunk's tens
                // of thousands of older wake bits. Use the same conservative
                // rules and wall budget, with the foreground event reserve.
                for _ in 0..self.edit_cells.len().min(64) {
                    if !counted && !per_tick_quota && !water_end.has_time() { break; }
                    let Some(p)=self.edit_cells.pop_front() else { break };
                    let c=chunk_coord_from_world_block(p);
                    if !self.sources.request_for(world,c,c) {
                        self.edit_cells.push_back(p);
                        continue;
                    }
                    if !world.activity.take_cell(p) { continue; }
                    if !self.visited.insert(p) { world.activity.wake(p); continue; }
                    let foreground=world.environment.player_edit;
                    world.environment.player_edit=true;
                    let changed=cellular::step(&mut self.sources,world,p,body,&mut self.visited,blocks,chunks);
                    world.environment.player_edit=foreground;
                    self.stats.applied_updates_last_step+=changed;
                    cells+=1;
                    // A failed conservative admission leaves the wake durable.
                    if changed==0 { self.edit_cells.push_back(p); }
                }
                let mut exhausted = false;
                // Counted-debt allowance: this step's quota plus the cells left unused last step.
                let allowance = (counted_quota() + self.work.debt_cells as usize).min(MAX_CELLS);
                for visit in 0..128 {
                    let debug_cap = DEBUG_UNIT_BUDGET.load(std::sync::atomic::Ordering::Relaxed);
                    // water_quota_per_tick: the counted per-tick quota caps cells (no carry), never wall time.
                    let in_budget = |spent: usize| spent < fluid_cap && if counted || per_tick_quota { spent < allowance } else { match self.unit_budget.or((debug_cap > 0).then_some(engine_core::time::UnitBudget { quota: debug_cap as usize })) {
                        Some(u) => u.has_units(spent),
                        None => water_end.has_time(),
                    } };
                    if cells >= MAX_CELLS || !in_budget(cells) {
                        exhausted = true;
                        if fluid_cap < MAX_CELLS {
                            super::cellular::note_fluid_quota_tick(cells, cells >= fluid_cap);
                        }
                        break;
                    }
                    let edit = edited.get(visit).copied();
                    let eighths = near_lane_eighths();
                    let near_on = if eighths == 6 { visit % 4 != 0 } else { (visit % 8) < eighths as usize };
                    let preferred = if edit.is_none() && near_on {
                        self.near.pop_front()
                    } else {
                        None
                    };
                    let front_on = edit.is_none() && visit % 4 == 1 && FRONT_LANE.load(std::sync::atomic::Ordering::Relaxed);
                    let fronted = if front_on {
                        let f = self.front.pop_front();
                        if let Some(f) = f {
                            self.front_set.remove(&f);
                            FRONT_SERVED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        } else {
                            FRONT_IDLE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                        f
                    } else {
                        None
                    };
                    let c = edit.or(fronted).or(preferred).or_else(|| {
                        if (visit / 4 + world.activity.tick as usize).is_multiple_of(2)
                            && let Some(c) = self.ready.pop_front() {
                                self.ready_set.remove(&c);
                                return Some(c);
                            }
                        world.activity.next_fair()
                    });
                    let Some(c) = c else {
                        break;
                    };
                    if edit.is_none() && fronted.is_none() {
                        if preferred.is_some() {
                            NEAR_SERVED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        } else {
                            FAIR_SERVED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                    }
                    if preferred.is_some() && world.activity.contains(c) {
                        self.near.push_back(c);
                    }
                    if !world.activity.contains(c) {
                        continue;
                    }
                    if edit.is_none() && cellular_far_half_enabled() {
                        // Chunk and all 26 neighbours beyond r: Chebyshev distance > r + 1.
                        if cellular_far_skip(c, &centers, world.voxel_scale.meters(), world.activity.tick) {
                            CELLULAR_FAR_SKIPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            continue;
                        }
                    } else if edit.is_none() && FAR_HALF_RATE.load(std::sync::atomic::Ordering::Relaxed) {
                        let r = (64.0 / (32.0 * world.voxel_scale.meters())).ceil() as i32;
                        let far = centers.iter().all(|&p| {
                            let d = (c - p).abs();
                            d.x.max(d.y).max(d.z) > r
                        });
                        let h = (c.x as u64).wrapping_mul(0x9E37_79B1)
                            ^ (c.y as u64).wrapping_mul(0x85EB_CA6B)
                            ^ (c.z as u64).wrapping_mul(0xC2B2_AE35);
                        if far && (world.activity.tick ^ (h >> 7)) & 1 != 0 {
                            FAR_CHUNK_SKIPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            continue;
                        }
                    }
                    if !self.touched.insert(c) {
                        continue;
                    }
                    // Admit the central source before consuming work bits.
                    let admitted = if edit.is_some() || preferred.is_some() {
                        self.sources.request_for(world, c, c)
                    } else {
                        self.sources.request_distant(world, c, c)
                    };
                    if !admitted {
                        continue;
                    }
                    // Snapshot the chunk's whole pending set before stepping any of
                    // it. Work created by transfers in this chunk waits for a
                    // later pass, while the existing backlog can drain in one
                    // pass instead of 256 cells per tick.
                    let mut batch = std::mem::take(&mut self.batch);
                    batch.clear();
                    // Bound both snapshot construction and the deadline-expiry
                    // requeue. Draining 8192 bits then reawakening almost all of
                    // them escaped the wall budget on large mined/wet chunks.
                    let batch_limit=(MAX_CELLS-cells).min(1024);
                    while batch.len() < batch_limit && in_budget(cells + batch.len()) {
                        let part = world.activity.take(c, batch_limit - batch.len());
                        if part.is_empty() {
                            break;
                        }
                        batch.extend_from_slice(&part);
                    }
                    cellular::order_drainage_wake_batch(&mut batch);
                    let mut moved = 0usize;
                    let thermal_skip = edit.is_none() && thermal_far_half_rate_enabled() && {
                        let r = (near_radius_m() as f32 / (32.0 * world.voxel_scale.meters())).ceil() as i32;
                        let far = centers.iter().all(|&p| {
                            let d = (c - p).abs();
                            d.x.max(d.y).max(d.z) > r
                        });
                        let h = (c.x as u64).wrapping_mul(0x9E37_79B1)
                            ^ (c.y as u64).wrapping_mul(0x85EB_CA6B)
                            ^ (c.z as u64).wrapping_mul(0xC2B2_AE35);
                        far && (world.activity.tick.wrapping_add(h >> 7)) & 1 == 1
                    };
                    super::thermal::FAR_SKIP_CHUNK.store(thermal_skip, std::sync::atomic::Ordering::Relaxed);
                    for (i, &p) in batch.iter().enumerate() {
                        if !in_budget(cells) {
                            for &p in &batch[i..] {
                                world.activity.wake(p);
                            }
                            exhausted = true;
                            break;
                        }
                        cells += 1;
                        if !self.visited.insert(p) {
                            world.activity.wake(p);
                            continue;
                        }
                        if self.sources.read(world, p).is_some_and(|(b, _)| super::thermal::active(b)) {
                            self.work.thermal_cells += 1;
                        }
                        let outer_mark = cellular::cellular_outer_deferred_mark();
                        let changed = cellular::step(
                            &mut self.sources,
                            world,
                            p,
                            body,
                            &mut self.visited,
                            blocks,
                            chunks,
                        );
                        // `--cellular-outer-quota` (default off): an outer-ring deferral did no
                        // work, so it does not use the allowance inner cells need this step.
                        if cellular::cellular_outer_deferred_refund(outer_mark) {
                            cells = cells.saturating_sub(1);
                        }
                        moved += changed;
                        self.stats.applied_updates_last_step += changed;
                    }
                    super::thermal::FAR_SKIP_CHUNK.store(false, std::sync::atomic::Ordering::Relaxed);
                    self.batch = batch;
                    if FRONT_LANE.load(std::sync::atomic::Ordering::Relaxed) {
                        self.queue_front(world, c, moved);
                    }
                    self.queue_ready(world, c);
                }
                self.stats.simulated_chunks_last_step += self.touched.len();
                self.work.cellular_steps += 1;
                self.work.cells_stepped += cells as u64;
                self.work.peak_cells_in_step = self.work.peak_cells_in_step.max(u32::try_from(cells).unwrap_or(u32::MAX));
                if exhausted { self.work.budget_exhausted_steps = self.work.budget_exhausted_steps.saturating_add(1); }
                if per_tick_quota { note_per_tick_quota_step(cells, allowance, world.activity.tick as u64); }
                if counted && !per_tick_quota {
                    // Carry `quota - cells served` (bounded by one quota) in cells, never microseconds.
                    let left = counted_quota().saturating_sub(cells).min(counted_quota());
                    self.work.debt_cells = u32::try_from(left).unwrap_or(u32::MAX);
                }
            }
            if let Some(started) = grouped_started {
                super::cellular::note_grouped_frame_cost(started, catch_up, fluid_cap < MAX_CELLS);
            }
            super::cellular::note_tiered_fluid_cost(
                fluid_pass_started,
                self.work.cells_stepped.saturating_sub(cells_before_step),
            );
            if self.cellular_debt_us >= interval_us {
                CATCH_UP_DEFERRED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            if self.work.cells_stepped > cells_before_step {
                self.work.settle_tick = tick.0;
                self.work.busy_ticks = self.work.busy_ticks.saturating_add(1);
            }
            // Split so the session log names which part of an idle pool still costs time.
            trace.mark("cellular-cells");
            world.set_ripple_focus(player.eye(world.voxel_scale));
            world.advance_ripples(dt);
            trace.mark("cellular-ripples");
            super::kernel_field::update(world, &mut self.sources, tick, &centers, player);
            trace.mark("cellular-kernel");
            // Field planes: a no-op unless `/gamerule planes true` switched them on.
            world.planes.step(tick.0);
        }
        trace.mark("cellular");
        if let Ok(mut last) = LAST_WORK.lock() { *last = Some(self.work); }
        self.stats.active_chunks = world.activity.chunks();
        self.stats.pending_updates = world.activity.pending();
        self.stats.inflight_chunks = self.sources.pending();
        self.stats.source_bytes = self.sources.bytes();
        self.stats.recovering = world.activity.recovery || world.activity.has_deferred();
        self.stats.source_failed = self.sources.error.is_some();
        self.stats.writeback_pressure = self.sources.memory_pressure || waiting_for_writeback;
    }
}

fn within_seed_radius(center: IVec3, c: IVec3) -> bool {
    let d = (c - center).abs();
    d.x <= SEED_RADIUS && d.z <= SEED_RADIUS && d.y <= SEED_DEPTH
}

/// Runs on terrain workers using the complete voxel halo. Settled ocean water
/// does not wake simply because it enters view; only potential motion is seeded.
pub(crate) fn discover(chunk: &GeneratedChunk) -> Option<Box<Mask>> {
    // Stream contiguous rows and use the guaranteed one-voxel halo. Avoid
    // coordinate conversion and six bounds checks for every candidate cell.
    const S: usize = crate::mesh::PADDED_CHUNK_SIZE as usize;
    const PLANE: usize = S * S;
    let mut mask: Option<Box<Mask>> = None;
    for y in 0..32usize {
        for z in 0..32usize {
            let row = ((y + 1) * S + z + 1) * S + 1;
            for x in 0..32usize {
                let i = row + x;
                let b = chunk.blocks[i];
                if !matches!(b, B::Water | B::SulfuricAcid | B::Sand | B::Gravel | B::Ash | B::Fallout | B::RigidCore)
                    && !super::thermal::active(b)
                {
                    continue;
                }
                let down = chunk.blocks[i - PLANE];
                let unstable = if super::thermal::active(b) || b == B::RigidCore {
                    true
                } else if b == B::SulfuricAcid {
                    down == B::Air || [i - 1, i + 1, i - S, i + S]
                        .into_iter().any(|side| chunk.blocks[side] == B::Air)
                        || [i - PLANE, i + PLANE, i - 1, i + 1, i - S, i + S]
                            .into_iter().any(|side| super::thermal::acid_reaction(chunk.blocks[side]).is_some())
                } else if b == B::Water {
                    let p = chunk.chunk * crate::world::CHUNK_SIZE
                        + IVec3::new(x as i32, y as i32, z as i32);
                    // Saved seepage/river films can differ inside the same
                    // legacy eighth. Seed the exact surface gradient too.
                    let fill = chunk.water_fill(p);
                    let unstable = down == B::Air
                        || (down == B::Water
                            && chunk.water_fill(p - IVec3::Y) < 1.0)
                        || [i - 1, i + 1, i - S, i + S]
                            .iter()
                            .zip([IVec3::NEG_X, IVec3::X, IVec3::NEG_Z, IVec3::Z])
                            .any(|(&n, d)| {
                                let target = if chunk.blocks[n] == B::Water {
                                    chunk.water_fill(p + d)
                                } else {
                                    0.0
                                };
                                matches!(chunk.blocks[n], B::Air | B::Water)
                                    && (fill > target + 0.000001
                                        || (fill > 0.0 && fill <= 0.125
                                            && target == 0.0
                                            && matches!(
                                                chunk.blocks[n - PLANE],
                                                B::Air | B::Water
                                            )))
                            });
                    unstable && !chunk.flora_config.is_some_and(|cfg| {
                        p.y > cfg.water_level()
                            && engine_worldgen::steady_water_column(&cfg, p.x, p.z)
                                .is_some_and(|(bed, head)| p.y > bed && (p.y as f32) < head)
                    })
                } else {
                    matches!(down, B::Air | B::Water)
                        || [i - 1, i + 1, i - S, i + S].iter().any(|&n| {
                            matches!(chunk.blocks[n], B::Air | B::Water)
                                && matches!(chunk.blocks[n - PLANE], B::Air | B::Water)
                        })
                };
                if unstable {
                    let bit = (y * 32 + z) * 32 + x;
                    mask.get_or_insert_with(|| Box::new([0; 512]))[bit / 64] |= 1 << (bit % 64);
                }
            }
        }
    }
    mask
}

#[cfg(test)]
#[path = "seed_tests.rs"]
mod seed_tests;
#[cfg(test)]
#[path = "edit_priority_tests.rs"]
mod edit_priority_tests;
