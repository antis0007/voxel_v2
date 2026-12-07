//! Synchronous conservative commits over asynchronously prepared source chunks.
use super::residency::Residency;
use crate::world::{
    BlockId as B, World, chunk_coord_from_world_block, mark_chunk_and_neighbors_dirty,
};
use glam::{IVec3, Vec2, Vec3};
use std::collections::HashSet;
const HORIZONTAL: [IVec3; 4] = [IVec3::X, IVec3::Z, IVec3::NEG_X, IVec3::NEG_Z];
mod drainage;
#[cfg(test)]
#[path = "water_tests.rs"]
mod water_tests;
pub(super) fn allowed(world: &World, p: IVec3) -> bool {
    let cfg = world.sample_config();
    p.y >= cfg.min_world_y()
        && p.y < cfg.max_world_y()
        // Most worlds have no machine near the water: skip the anchor hash.
        && (world.factory.nodes.is_empty()
            || !world
                .factory
                .nodes
                .contains_key(&crate::world::factory::anchor(
                    p,
                    crate::world::factory::step(world),
                )))
}
pub(super) fn changed<S: std::hash::BuildHasher>(
    p: IVec3,
    blocks: &mut HashSet<IVec3, S>,
    chunks: &mut HashSet<IVec3, S>,
) {
    blocks.insert(p);
    mark_chunk_and_neighbors_dirty(chunks, p);
}
pub(super) fn admission(world: &World, a: IVec3, b: IVec3) -> bool {
    if !allowed(world, a) || !allowed(world, b) {
        return false;
    }
    const MAX_OWNERS: usize = 2 * (1 + crate::world::activity::WAKE_NEIGHBORS.len());
    // Usually the active-chunk budget has ample space. Even if every probe
    // belonged to a different new chunk, the transfer would fit: avoid all
    // coordinate conversion, deduplication and activity-map probes then.
    if world.activity.can_wake_up_to(MAX_OWNERS) {
        return true;
    }
    // Deduplicate chunk coordinates before admission. Adjacent water cells
    // usually touch one or two chunks; handing `can_wake` all 22 raw probes
    // made it repeat work proportional to the probe list square on every
    // transfer.
    let mut coords = [IVec3::ZERO; MAX_OWNERS];
    let mut index = 0;
    for p in [a, b] {
        let c = chunk_coord_from_world_block(p);
        if !coords[..index].contains(&c) {
            coords[index] = c;
            index += 1;
        }
        for d in crate::world::activity::WAKE_NEIGHBORS {
            let c = chunk_coord_from_world_block(p + d);
            if !coords[..index].contains(&c) {
                coords[index] = c;
                index += 1;
            }
        }
    }
    world.activity.can_wake(&coords[..index])
}
fn commit_transfer(
    sources: &mut Residency,
    world: &mut World,
    from: IVec3,
    to: IVec3,
    source: u8,
    target_block: B,
    target: u8,
    moved: u8,
    visited: &mut HashSet<IVec3, impl std::hash::BuildHasher>,
) -> usize {
    if moved == 0 || !matches!(target_block, B::Air | B::Water) {
        return 0;
    }
    // A force field that holds liquid is a wall at its edge; no fields, no change.
    if crate::world::factory::forcefield::blocks(world, from, to, crate::world::factory::forcefield::Filter::Liquid) {
        return 0;
    }
    let mut moved = moved;
    if crate::world::environment::State::enabled(world.generator_version) {
        while moved > 0 && !world.environment.transfer_fits(from, to, source, target, moved) {
            moved -= 1;
        }
        if moved == 0 { return 0; }
    }
    // Per-tick transfer quota (default 0 = unbounded legacy path): a deferred
    // transfer moves no volume; the source is re-woken and retries next step.
    // Under `--cellular-outer-quota` a transfer touching the cell just admitted as
    // inner (<= 64 m) skips it, so near-player flow is never delayed.
    if !outer_inner_transfer(from, to) && water_transfer_over_quota(world.activity.tick) {
        world.activity.wake(from);
        return 0;
    }
    if !admission(world, from, to) {
        world.activity.wake(from);
        return 0;
    }
    if !sources.prepare(world, &[from, to]) {
        world.activity.wake(from);
        return 0;
    }
    // Bounds, assembly guards, residency and both amounts have been checked
    // before the paired commit. One transaction keeps the moved mass atomic,
    // and pays revision/snapshot/wake bookkeeping once per transfer.
    if !world.apply_water_pair(
        from,
        source.saturating_sub(moved),
        to,
        target.saturating_add(moved),
        moved,
    ) {
        world.activity.wake(from);
        return 0;
    }
    // Meltwater thermal wake: a drained cell newly exposes its neighbours'
    // faces (ice under a puddle), so enrol them in fixed axis order.
    if source <= moved && super::heat::thermal_convection_enabled() {
        super::heat::note_meltwater_wake();
        for d in [IVec3::X, IVec3::NEG_X, IVec3::Y, IVec3::NEG_Y, IVec3::Z, IVec3::NEG_Z] {
            world.activity.wake(from + d);
        }
    }
    let horizontal = Vec2::new((to.x - from.x) as f32, (to.z - from.z) as f32);
    if horizontal.length_squared() > 0.25 {
        let direction = horizontal.normalize();
        let packet = moved as f32;
        // Momentum is intentionally weaker than the delivered packet. It
        // biases the next equalisation pass without turning a single transfer
        // into a runaway current.
        if source > moved {
            let source_motion = (world.water_velocity(from) - direction * (packet * 0.34)) * 0.94;
            world.set_water_velocity(from, source_motion);
        } else {
            world.remove_water_velocity(from);
        }
        let target_motion = (world.water_velocity(to) + direction * (packet * 0.56)) * 0.97;
        world.set_water_velocity(to, target_motion);
    }
    // A recipient can receive more mass but cannot transport it again this
    // tick. Otherwise queue order allows water to traverse an entire chunk.
    visited.insert(to);
    2
}

/// Per-tick water transfer quota override; `u32::MAX` = not set, use the CLI flag.
static WATER_QUOTA: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);
static WATER_QUOTA_TICK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);
static WATER_QUOTA_SEEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static WATER_QUOTA_USED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static WATER_QUOTA_RING: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Cumulative water transfers deferred by the per-tick quota (never reset; diagnostic only).
static WATER_DEFERRED_TOTAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Cumulative water transfers admitted under a nonzero quota (diagnostic only).
static WATER_ADMITTED_TOTAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Most transfers admitted in one fixed tick under a nonzero quota (diagnostic only).
static WATER_ADMITTED_PEAK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// CLI flag `--cellular-water-quota=<u32>` (read once at startup, default 0 = unbounded).
pub fn water_transfer_quota_flag() -> u32 {
    static N: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *N.get_or_init(|| {
        std::env::args()
            .find_map(|a| a.strip_prefix("--cellular-water-quota=").and_then(|v| v.parse::<u32>().ok()))
            .unwrap_or(0)
    })
}
/// Overrides the per-tick water transfer quota (0 = unbounded); probes restore it.
pub fn set_water_transfer_quota(n: u32) {
    WATER_QUOTA.store(n, std::sync::atomic::Ordering::Relaxed);
    for slot in &WATER_STEP_US_HIST {
        slot.store(0, std::sync::atomic::Ordering::Relaxed);
    }
}
/// Power-of-two buckets of the fixed step's cellular update time in microseconds while the
/// water transfer quota is on: bucket `b` holds steps under `2^b` us (the last is open).
/// Measurement only: nothing in the simulation reads it, so replay stays clock-free.
static WATER_STEP_US_HIST: [std::sync::atomic::AtomicU64; 20] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 20];
/// Records one fixed step's cellular update time; a no-op while the quota is 0 (legacy path).
pub fn note_water_transfer_step_us(us: u64) {
    if water_transfer_quota() == 0 {
        return;
    }
    let last = WATER_STEP_US_HIST.len() - 1;
    let bucket = usize::try_from(u64::BITS - us.leading_zeros()).map_or(last, |b| b.min(last));
    if let Some(slot) = WATER_STEP_US_HIST.get(bucket) {
        slot.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}
/// `(timed quota steps, p95 step time in us as the bucket's upper edge)` since the quota was
/// last set by override; `(0, 0)` while no quota step was timed.
pub fn water_transfer_step_us_p95() -> (u64, u64) {
    let counts: Vec<u64> = WATER_STEP_US_HIST
        .iter()
        .map(|v| v.load(std::sync::atomic::Ordering::Relaxed))
        .collect();
    let total: u64 = counts.iter().sum();
    if total == 0 {
        return (0, 0);
    }
    let need = total.saturating_mul(95).div_ceil(100);
    let mut seen = 0u64;
    for (b, count) in counts.into_iter().enumerate() {
        seen = seen.saturating_add(count);
        if seen >= need {
            return (total, 1u64.checked_shl(u32::try_from(b).unwrap_or(63)).unwrap_or(u64::MAX));
        }
    }
    (total, u64::MAX)
}
/// The per-tick water transfer cap in force: the override, else the CLI flag, else 0.
pub fn water_transfer_quota() -> u32 {
    match WATER_QUOTA.load(std::sync::atomic::Ordering::Relaxed) {
        u32::MAX => water_transfer_quota_flag(),
        n => n,
    }
}
pub fn water_transfer_deferred_total() -> u64 {
    WATER_DEFERRED_TOTAL.load(std::sync::atomic::Ordering::Relaxed)
}
/// `(admitted_total, peak_admitted_in_one_tick)` under a nonzero quota; the peak
/// never exceeds the cap, which is the per-tick bound the owner measures against.
pub fn water_transfer_admitted_stats() -> (u64, u32) {
    use std::sync::atomic::Ordering::Relaxed;
    (WATER_ADMITTED_TOTAL.load(Relaxed), WATER_ADMITTED_PEAK.load(Relaxed))
}
/// Closes the per-tick transfer window: called once per fixed step and on the
/// first transfer of a new tick. The ring is last tick's attempt count.
pub fn water_quota_begin_tick(tick: u64) {
    use std::sync::atomic::Ordering::Relaxed;
    if water_transfer_quota() == 0 || WATER_QUOTA_TICK.swap(tick, Relaxed) == tick {
        return;
    }
    WATER_QUOTA_RING.store(WATER_QUOTA_SEEN.swap(0, Relaxed), Relaxed);
    WATER_QUOTA_USED.store(0, Relaxed);
}
/// Tick-seeded round-robin admission: the `index`-th transfer attempt of the tick
/// is admitted inside the rotating window over last tick's attempts and while
/// under the cap. Depends only on the tick and counts, so replay is identical.
fn water_transfer_over_quota(tick: u64) -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    let limit = water_transfer_quota();
    if limit == 0 {
        return false;
    }
    water_quota_begin_tick(tick);
    let index = WATER_QUOTA_SEEN.fetch_add(1, Relaxed);
    let in_window = drainage_window_admits(index, tick, limit, WATER_QUOTA_RING.load(Relaxed));
    if !in_window || WATER_QUOTA_USED.load(Relaxed) >= limit {
        WATER_DEFERRED_TOTAL.fetch_add(1, Relaxed);
        return true;
    }
    let used = WATER_QUOTA_USED.fetch_add(1, Relaxed).saturating_add(1);
    WATER_ADMITTED_TOTAL.fetch_add(1, Relaxed);
    WATER_ADMITTED_PEAK.fetch_max(used, Relaxed);
    false
}
/// Synthetic check of the round-robin window (ring 10, cap 3, 4 ticks): returns
/// (every attempt admitted at least once, admitted count per tick never above the cap).
pub fn water_transfer_quota_rr_check() -> (bool, bool) {
    let (ring, limit) = (10u32, 3u32);
    let mut seen = [false; 10];
    let mut capped = true;
    for tick in 0..4u64 {
        let admitted = (0..ring).filter(|&i| drainage_window_admits(i, tick, limit, ring)).inspect(|&i| {
            if let Some(s) = seen.get_mut(i as usize) {
                *s = true;
            }
        }).count();
        capped &= admitted <= limit as usize;
    }
    (seen.iter().all(|s| *s), capped)
}
/// Drives the real admission path (`water_transfer_over_quota`) with `attempts`
/// transfers per tick for `ticks` ticks at cap `limit`, twice, then restores every
/// quota static. Returns (max admitted in one tick, admitted, deferred, every
/// attempt index admitted at least once, both runs identical, a third run that
/// opens each tick from the fixed-step hook first admits the same transfers).
pub fn water_transfer_quota_live_check(limit: u32, attempts: u32, ticks: u64) -> (u32, u64, u64, bool, bool, bool) {
    use std::sync::atomic::Ordering::Relaxed;
    let saved = (WATER_QUOTA.load(Relaxed), WATER_QUOTA_TICK.load(Relaxed), WATER_QUOTA_SEEN.load(Relaxed),
        WATER_QUOTA_USED.load(Relaxed), WATER_QUOTA_RING.load(Relaxed), WATER_DEFERRED_TOTAL.load(Relaxed));
    let saved_admitted = (WATER_ADMITTED_TOTAL.load(Relaxed), WATER_ADMITTED_PEAK.load(Relaxed));
    let run = |hook: bool| {
        WATER_QUOTA.store(limit, Relaxed);
        WATER_QUOTA_TICK.store(u64::MAX, Relaxed);
        WATER_QUOTA_SEEN.store(0, Relaxed);
        WATER_QUOTA_USED.store(0, Relaxed);
        WATER_QUOTA_RING.store(0, Relaxed);
        let mut seen = vec![false; attempts as usize];
        let (mut peak, mut admitted, mut deferred, mut trace) = (0u32, 0u64, 0u64, Vec::new());
        for tick in 0..ticks {
            if hook {
                water_quota_begin_tick(tick);
            }
            let mut this_tick = 0u32;
            for i in 0..attempts {
                if water_transfer_over_quota(tick) {
                    deferred += 1;
                } else {
                    this_tick += 1;
                    trace.push((tick, i));
                    if let Some(s) = seen.get_mut(i as usize) {
                        *s = true;
                    }
                }
            }
            peak = peak.max(this_tick);
            admitted += u64::from(this_tick);
        }
        (peak, admitted, deferred, seen.iter().all(|s| *s), trace)
    };
    let a = run(false);
    let b = run(false);
    let c = run(true);
    WATER_QUOTA.store(saved.0, Relaxed);
    WATER_QUOTA_TICK.store(saved.1, Relaxed);
    WATER_QUOTA_SEEN.store(saved.2, Relaxed);
    WATER_QUOTA_USED.store(saved.3, Relaxed);
    WATER_QUOTA_RING.store(saved.4, Relaxed);
    WATER_DEFERRED_TOTAL.store(saved.5, Relaxed);
    WATER_ADMITTED_TOTAL.store(saved_admitted.0, Relaxed);
    WATER_ADMITTED_PEAK.store(saved_admitted.1, Relaxed);
    let same = a == b;
    let hook_same = a == c;
    (a.0, a.1, a.2, a.3, same, hook_same)
}

static GRANULAR_TICK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);
static GRANULAR_USED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static GRANULAR_DEFERRED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Cumulative granular cells deferred by any per-tick quota since start (diagnostic only).
static GRANULAR_DEFERRED_TOTAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static GRANULAR_QUOTA: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static DRAINAGE_TICK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);
static DRAINAGE_USED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static DRAINAGE_DEFERRED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// `u32::MAX` = not overridden; read `VOXEL_CELLULAR_DRAINAGE_BUDGET` instead.
static DRAINAGE_BUDGET_OVERRIDE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);
static DRAINAGE_BUDGET_ENV: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
/// Opt-in tick-seeded round-robin window over budgeted drainage cells (default off = queue prefix).
static DRAINAGE_ROUND_ROBIN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static DRAINAGE_SEEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static DRAINAGE_RING: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Most drained cells admitted in any single budget-active step since the budget was last set.
static DRAINAGE_PEAK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Cumulative admitted / deferred drained cells and budget-active steps since the budget was last set.
static DRAINAGE_ADMITTED_TOTAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static DRAINAGE_DEFERRED_TOTAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static DRAINAGE_BUDGET_STEPS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static DRAINAGE_IDLE_STEPS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Steady river-feed cells deferred by the drainage budget since it was last set.
static DRAINAGE_FEED_DEFERRED_TOTAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Legacy-generator (pre-environment) water cells deferred by the drainage budget since it was last set.
static DRAINAGE_LEGACY_DEFERRED_TOTAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static FAST_PRESSURE_HEAD: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
static FAST_PRESSURE_HEAD_OVERRIDE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static FAST_PRESSURE_HEAD_SKIPS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static FAST_PRESSURE_HEAD_BFS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static GRANULAR_SLOPE_SKIP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
static GRANULAR_SLOPE_SKIP_OVERRIDE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static GRANULAR_SLOPE_SKIPS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Runtime toggle for hydrostatic head pre-check on deep water outlets.
/// Overrides `VOXEL_FAST_PRESSURE_HEAD` for live profiling and dev-panel probes.
pub fn set_fast_pressure_head(enabled: bool) {
    FAST_PRESSURE_HEAD_OVERRIDE.store(if enabled { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
}

/// Hydrostatic head pre-check for deep water outlets (default ON to prevent 48-cell hydraulic BFS
/// lag spikes when touching lake/river edges; `VOXEL_FAST_PRESSURE_HEAD=0` restores legacy BFS).
pub fn fast_pressure_head_enabled() -> bool {
    match FAST_PRESSURE_HEAD_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => *FAST_PRESSURE_HEAD.get_or_init(|| !crate::dev_switches::is("VOXEL_FAST_PRESSURE_HEAD", "0")),
    }
}

/// Count of 48-cell hydraulic BFS searches skipped by the hydrostatic head pre-check.
pub fn fast_pressure_head_skips() -> u64 {
    FAST_PRESSURE_HEAD_SKIPS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Count of 48-cell hydraulic BFS searches executed in `pressure_outlet`.
pub fn fast_pressure_head_bfs() -> u64 {
    FAST_PRESSURE_HEAD_BFS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Zeroes the hydrostatic head pre-check skip and BFS counters for profiling runs.
pub fn reset_fast_pressure_head_counters() {
    FAST_PRESSURE_HEAD_SKIPS.store(0, std::sync::atomic::Ordering::Relaxed);
    FAST_PRESSURE_HEAD_BFS.store(0, std::sync::atomic::Ordering::Relaxed);
}

/// Deterministic single-chunk deep-water probe exercising `cellular::step` -> `pressure_outlet`
/// on both a still enclosed pool and a submerged U-tube outlet under the current `fast_pressure_head` setting.
#[derive(Clone, Copy, Debug, Default)]
pub struct DeepWaterPressureProbe {
    pub fast_pressure_head: bool,
    pub still_skips: u64,
    pub still_bfs: u64,
    pub still_updates: usize,
    pub outlet_skips: u64,
    pub outlet_bfs: u64,
    pub outlet_updates: usize,
}

pub fn probe_deep_water_pressure_head() -> DeepWaterPressureProbe {
    use crate::{
        fluid::VoxelScalePreset,
        world::{ChunkData, WorldType},
    };
    use std::sync::Arc;

    let mut world = World::with_seed(WorldType::Superflat, VoxelScalePreset::OneMeter, 1);
    let mut blocks = Box::new([B::Air; 32 * 32 * 32]);
    for y in 0..=8 {
        for z in 0..32 {
            for x in 0..32 {
                blocks[ChunkData::local_index(x, y, z)] = B::Stone;
            }
        }
    }
    // Pool 1: still 5x5x5 enclosed deep water (surface at y=8, bottom at y=4).
    for y in 4..=8 {
        for z in 4..=8 {
            for x in 4..=8 {
                blocks[ChunkData::local_index(x, y, z)] = B::Water;
            }
        }
    }
    // Pool 2: 3x3x5 deep water with a submerged bottom tunnel to a lower air outlet.
    for y in 4..=8 {
        for z in 4..=6 {
            for x in 16..=18 {
                blocks[ChunkData::local_index(x, y, z)] = B::Water;
            }
        }
    }
    blocks[ChunkData::local_index(19, 4, 5)] = B::Water;
    blocks[ChunkData::local_index(19, 5, 5)] = B::Air;
    world.chunks.insert(
        IVec3::ZERO,
        Arc::new(ChunkData {
            blocks,
            light: Default::default(),
            torches: HashSet::new(),
            modified_bounds: None,
            structural_bounds: None,
        }),
    );

    let mut sources = Residency::default();
    let mut visited = HashSet::new();
    let mut dirty_blocks = HashSet::new();
    let mut dirty_chunks = HashSet::new();
    world.activity.tick = 0;

    let (s0, b0) = (fast_pressure_head_skips(), fast_pressure_head_bfs());
    let still_updates = step(
        &mut sources,
        &mut world,
        IVec3::new(6, 4, 6),
        (Vec3::ZERO, Vec3::ONE),
        &mut visited,
        &mut dirty_blocks,
        &mut dirty_chunks,
    );
    let (s1, b1) = (fast_pressure_head_skips(), fast_pressure_head_bfs());

    visited.clear();
    let outlet_updates = step(
        &mut sources,
        &mut world,
        IVec3::new(18, 4, 5),
        (Vec3::ZERO, Vec3::ONE),
        &mut visited,
        &mut dirty_blocks,
        &mut dirty_chunks,
    );
    let (s2, b2) = (fast_pressure_head_skips(), fast_pressure_head_bfs());

    DeepWaterPressureProbe {
        fast_pressure_head: fast_pressure_head_enabled(),
        still_skips: s1.saturating_sub(s0),
        still_bfs: b1.saturating_sub(b0),
        still_updates,
        outlet_skips: s2.saturating_sub(s1),
        outlet_bfs: b2.saturating_sub(b1),
        outlet_updates,
    }
}

/// Off/on A/B for the shared-parity far cellular rule: one walled chunk of falling water
/// 128 m from the only player, stepped `ticks` fixed ticks through the real `step`.
#[derive(Clone, Copy, Debug, Default)]
pub struct CellularFarAbProbe {
    pub ticks: u64,
    pub cells_off: u64,
    pub cells_on: u64,
    pub skips_on: u64,
    pub volume_start: u64,
    pub volume_off: u64,
    pub volume_on: u64,
    pub hash_on_a: u64,
    pub hash_on_b: u64,
}

/// Runs the far-water chunk off, on, and on again (fixed tick index, no wall clock).
pub fn probe_cellular_far_ab(ticks: u64) -> CellularFarAbProbe {
    let ticks = ticks.min(256);
    let (cells_off, volume_off, _, _, volume_start) = far_ab_run(false, ticks);
    let (cells_on, volume_on, hash_on_a, skips_on, _) = far_ab_run(true, ticks);
    let (_, _, hash_on_b, _, _) = far_ab_run(true, ticks);
    CellularFarAbProbe { ticks, cells_off, cells_on, skips_on, volume_start, volume_off, volume_on, hash_on_a, hash_on_b }
}

/// `(cells stepped, end volume, trace hash, skipped ticks, start volume)` for one run.
fn far_ab_run(on: bool, ticks: u64) -> (u64, u64, u64, u64, u64) {
    use crate::{
        fluid::VoxelScalePreset,
        world::{ChunkData, WorldType},
    };
    use std::sync::Arc;

    let chunk = IVec3::new(4, 0, 0);
    let origin = chunk * 32;
    let mut world = World::with_seed(WorldType::Superflat, VoxelScalePreset::OneMeter, 1);
    let mut blocks = Box::new([B::Air; 32 * 32 * 32]);
    for y in 0..32 {
        for z in 0..32 {
            for x in 0..32 {
                let wall = x <= 2 || x >= 29 || z <= 2 || z >= 29;
                let b = if y <= 4 || (wall && y <= 28) {
                    B::Stone
                } else if (10..=13).contains(&x) && (10..=13).contains(&z) && (18..=25).contains(&y) {
                    B::Water
                } else {
                    B::Air
                };
                blocks[ChunkData::local_index(x, y, z)] = b;
            }
        }
    }
    world.chunks.insert(
        chunk,
        Arc::new(ChunkData {
            blocks,
            light: Default::default(),
            torches: HashSet::new(),
            modified_bounds: None,
            structural_bounds: None,
        }),
    );
    let cells_in_chunk = |world: &World| {
        let mut out = Vec::new();
        for y in 0..32 {
            for z in 0..32 {
                for x in 0..32 {
                    out.push(origin + IVec3::new(x, y, z));
                }
            }
        }
        out.retain(|&p| world.get(p) == B::Water);
        out
    };
    let volume = |world: &World| -> u64 {
        cells_in_chunk(world).iter().map(|&p| u64::from(world.water_volume(p))).sum()
    };
    let volume_start = volume(&world);
    let mut sources = Residency::default();
    let mut visited = HashSet::new();
    let mut dirty_blocks = HashSet::new();
    let mut dirty_chunks = HashSet::new();
    let centers = [IVec3::ZERO];
    let (mut stepped, mut skips) = (0u64, 0u64);
    for t in 0..ticks {
        world.activity.tick = t;
        if on && super::world::cellular_far_skip(chunk, &centers, 1.0, t) {
            skips += 1;
            continue;
        }
        visited.clear();
        for p in cells_in_chunk(&world) {
            if world.get(p) == B::Water {
                stepped += 1;
                step(&mut sources, &mut world, p, (Vec3::ZERO, Vec3::ONE), &mut visited, &mut dirty_blocks, &mut dirty_chunks);
            }
        }
    }
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for p in cells_in_chunk(&world) {
        for v in [p.x as u64, p.y as u64, p.z as u64, u64::from(world.water_volume(p))] {
            hash = (hash ^ v).wrapping_mul(0x0100_0000_01b3);
        }
    }
    (stepped, volume(&world), hash, skips, volume_start)
}

/// Off/on A/B for the `--fluid-step-quota` 2048-cell cap: one walled chunk holding more
/// water cells than the cap, stepped `ticks` grouped catch-up ticks (capped with a rotating
/// cursor when on), then the same count of uncapped settle ticks. Fixed tick index, no wall clock.
#[derive(Clone, Copy, Debug, Default)]
pub struct FluidQuotaAbProbe {
    pub ticks: u64,
    pub water_cells_start: u64,
    pub volume_start: u64,
    pub volume_off: u64,
    pub volume_on: u64,
    pub peak_cells_on: u64,
    pub capped_ticks_on: u64,
    pub hash_off: u64,
    pub hash_on_a: u64,
    pub hash_on_b: u64,
    /// Peak drainage cells admitted in one grouped on-run tick (the 512 window; 0 when no drainage ran).
    pub drain_peak_on: u64,
    /// Drainage cells the rotating window deferred during the on-run.
    pub drain_deferred_on: u64,
    /// Every run put the live drainage window, totals and histogram back as they were.
    pub drain_live_kept: bool,
}

/// Runs the quota chunk off, on, and on again; never touches the live quota counters.
pub fn probe_fluid_quota_ab(ticks: u64) -> FluidQuotaAbProbe {
    let ticks = ticks.clamp(1, 128);
    let off = fluid_quota_run(false, ticks);
    let on_a = fluid_quota_run(true, ticks);
    let on_b = fluid_quota_run(true, ticks);
    FluidQuotaAbProbe {
        ticks,
        water_cells_start: off.0,
        volume_start: off.1,
        volume_off: off.2,
        volume_on: on_a.2,
        peak_cells_on: on_a.3,
        capped_ticks_on: on_a.4,
        hash_off: off.5,
        hash_on_a: on_a.5,
        hash_on_b: on_b.5,
        drain_peak_on: on_a.6,
        drain_deferred_on: on_a.7,
        drain_live_kept: off.8 && on_a.8 && on_b.8,
    }
}

/// `(start water cells, start volume, end volume, peak cells/tick, capped ticks, end hash,
/// peak drainage cells/tick, drainage cells deferred by the rotating window, live drainage
/// counters restored)`.
#[allow(clippy::type_complexity)]
fn fluid_quota_run(on: bool, ticks: u64) -> (u64, u64, u64, u64, u64, u64, u64, u64, bool) {
    use crate::{
        fluid::VoxelScalePreset,
        world::{ChunkData, WorldType},
    };
    use std::sync::Arc;

    let chunk = IVec3::new(4, 0, 0);
    let origin = chunk * 32;
    let mut world = World::with_seed(WorldType::Superflat, VoxelScalePreset::OneMeter, 1);
    let mut blocks = Box::new([B::Air; 32 * 32 * 32]);
    for y in 0..32 {
        for z in 0..32 {
            for x in 0..32 {
                let wall = x <= 2 || x >= 29 || z <= 2 || z >= 29;
                let b = if y <= 4 || (wall && y <= 28) {
                    B::Stone
                } else if (6..=25).contains(&x) && (6..=25).contains(&z) && (18..=24).contains(&y) {
                    B::Water
                } else {
                    B::Air
                };
                blocks[ChunkData::local_index(x, y, z)] = b;
            }
        }
    }
    world.chunks.insert(
        chunk,
        Arc::new(ChunkData {
            blocks,
            light: Default::default(),
            torches: HashSet::new(),
            modified_bounds: None,
            structural_bounds: None,
        }),
    );
    let water_cells = |world: &World| {
        let mut out = Vec::new();
        for y in 0..32 {
            for z in 0..32 {
                for x in 0..32 {
                    let p = origin + IVec3::new(x, y, z);
                    if world.get(p) == B::Water {
                        out.push(p);
                    }
                }
            }
        }
        out
    };
    let volume = |world: &World| -> u64 {
        water_cells(world).iter().map(|&p| u64::from(world.water_volume(p))).sum()
    };
    let cells_start = water_cells(&world).len() as u64;
    let volume_start = volume(&world);
    let mut sources = Residency::default();
    let mut visited = HashSet::new();
    let mut dirty_blocks = HashSet::new();
    let mut dirty_chunks = HashSet::new();
    let (mut cursor, mut peak, mut capped) = (0usize, 0u64, 0u64);
    // On-run: the real 512-cell rotating drainage window applies in the grouped phase
    // (session flag on, two grouped steps), then the previous live values come back.
    let prev_session = FLUID_QUOTA_SESSION.load(std::sync::atomic::Ordering::Relaxed);
    let prev_steps = fluid_grouped_steps();
    let deferred_before = fluid_rotated_deferred();
    let mut drain_peak = 0u64;
    let drain_live = DrainageLiveSnapshot::take();
    if on {
        drainage_probe_reset();
    }
    for t in 0..ticks * 2 {
        world.activity.tick = t;
        visited.clear();
        if on {
            FLUID_QUOTA_SESSION.store(t < ticks || prev_session, std::sync::atomic::Ordering::Relaxed);
            FLUID_GROUPED_STEPS.store(if t < ticks { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
        }
        let cells = water_cells(&world);
        let len = cells.len();
        // Grouped phase with the quota on: at most FLUID_STEP_CELLS, resuming where the last tick stopped.
        let cap = if on && t < ticks { FLUID_STEP_CELLS.min(len) } else { len };
        let start = if cap < len { cursor % len.max(1) } else { 0 };
        for i in 0..cap {
            let Some(&p) = cells.get((start + i) % len.max(1)) else { break };
            if world.get(p) == B::Water {
                step(&mut sources, &mut world, p, (Vec3::ZERO, Vec3::ONE), &mut visited, &mut dirty_blocks, &mut dirty_chunks);
            }
        }
        if on && t < ticks {
            peak = peak.max(cap as u64);
            if cap < len {
                capped += 1;
                cursor = start + cap;
            }
            drain_peak = drain_peak.max(u64::from(drainage_cells_last_tick()));
        }
    }
    let drain_deferred = fluid_rotated_deferred().saturating_sub(deferred_before);
    if on {
        FLUID_QUOTA_SESSION.store(prev_session, std::sync::atomic::Ordering::Relaxed);
        FLUID_GROUPED_STEPS.store(prev_steps, std::sync::atomic::Ordering::Relaxed);
    }
    // Put the live drainage window and totals back; the probe's own cells never show up live.
    drain_live.restore();
    let live_kept = DrainageLiveSnapshot::take() == drain_live;
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for p in water_cells(&world) {
        for v in [p.x as u64, p.y as u64, p.z as u64, u64::from(world.water_volume(p))] {
            hash = (hash ^ v).wrapping_mul(0x0100_0000_01b3);
        }
    }
    (cells_start, volume_start, volume(&world), peak, capped, hash, drain_peak, drain_deferred, live_kept)
}

/// Runtime toggle for diagonal slope skip on settled grains surrounded on all 4 horizontal sides.
/// Overrides `VOXEL_GRANULAR_SLOPE_SKIP` for live profiling and dev-panel probes.
pub fn set_granular_slope_skip(enabled: bool) {
    GRANULAR_SLOPE_SKIP_OVERRIDE.store(if enabled { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
}

/// Opt-in diagonal slope skip for settled grains surrounded on all 4 horizontal sides
/// (`VOXEL_GRANULAR_SLOPE_SKIP=1` or `set_granular_slope_skip(true)`). Default off preserves the diagonal chunk-request path.
pub fn granular_slope_skip_enabled() -> bool {
    match GRANULAR_SLOPE_SKIP_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => *GRANULAR_SLOPE_SKIP.get_or_init(|| crate::dev_switches::is("VOXEL_GRANULAR_SLOPE_SKIP", "1")),
    }
}

/// Count of granular diagonal slope searches skipped because all 4 horizontal neighbours were non-Air/Water.
pub fn granular_slope_skips() -> u64 {
    GRANULAR_SLOPE_SKIPS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Zeroes the granular slope-skip counter for profiling runs.
pub fn reset_granular_slope_skips() {
    GRANULAR_SLOPE_SKIPS.store(0, std::sync::atomic::Ordering::Relaxed);
}

/// Equivalence probe for `granular_slope_skip`: a settled sand pile plus one falling column,
/// stepped with the switch off and then on; `equal` compares the final blocks.
#[derive(Clone, Copy, Debug, Default)]
pub struct GranularSlopeSkipProbe {
    pub ticks: u64,
    pub skips: u64,
    pub visited_off: u64,
    pub visited_on: u64,
    pub equal: bool,
}

const GRANULAR_PROBE_TICKS: u64 = 12;

fn granular_probe_run(slope_skip: bool) -> (Option<Box<[B; 32 * 32 * 32]>>, u64, u64) {
    use crate::{
        fluid::VoxelScalePreset,
        world::{ChunkData, WorldType},
    };
    use std::sync::Arc;

    let mut world = World::with_seed(WorldType::Superflat, VoxelScalePreset::OneMeter, 1);
    let mut blocks = Box::new([B::Air; 32 * 32 * 32]);
    for z in 0..32 {
        for x in 0..32 {
            for y in 0..=3 {
                blocks[ChunkData::local_index(x, y, z)] = B::Stone;
            }
        }
    }
    // Settled pile: 5x5, 3x3 and 1x1 layers.
    for (y, lo, hi) in [(4, 4, 8), (5, 5, 7), (6, 6, 6)] {
        for z in lo..=hi {
            for x in lo..=hi {
                blocks[ChunkData::local_index(x, y, z)] = B::Sand;
            }
        }
    }
    // Disturbed column hanging in the air.
    for y in 7..=10 {
        blocks[ChunkData::local_index(20, y, 6)] = B::Sand;
    }
    world.chunks.insert(
        IVec3::ZERO,
        Arc::new(ChunkData {
            blocks,
            light: Default::default(),
            torches: HashSet::new(),
            modified_bounds: None,
            structural_bounds: None,
        }),
    );

    set_granular_slope_skip(slope_skip);
    let mut sources = Residency::default();
    let mut visited = HashSet::new();
    let mut dirty_blocks = HashSet::new();
    let mut dirty_chunks = HashSet::new();
    let before = granular_slope_skips();
    let mut stepped = 0u64;
    for tick in 0..GRANULAR_PROBE_TICKS {
        world.activity.tick = tick;
        let mut grains = Vec::new();
        if let Some(chunk) = world.chunks.get(&IVec3::ZERO) {
            for y in 4..16 {
                for z in 0..16 {
                    for x in 0..24 {
                        if chunk.blocks[ChunkData::local_index(x, y, z)] == B::Sand {
                            grains.push(IVec3::new(x, y, z));
                        }
                    }
                }
            }
        }
        for p in grains {
            visited.clear();
            stepped += 1;
            let _ = step(&mut sources, &mut world, p, (Vec3::ZERO, Vec3::ONE), &mut visited, &mut dirty_blocks, &mut dirty_chunks);
        }
    }
    let skips = granular_slope_skips().saturating_sub(before);
    let end = world.chunks.get(&IVec3::ZERO).map(|c| c.blocks.clone());
    (end, skips, stepped)
}

/// Runs the granular patch off then on and restores the previous switch state.
pub fn probe_granular_slope_skip() -> GranularSlopeSkipProbe {
    let previous = granular_slope_skip_enabled();
    let (off, _, visited_off) = granular_probe_run(false);
    let (on, skips, visited_on) = granular_probe_run(true);
    set_granular_slope_skip(previous);
    let equal = match (&off, &on) {
        (Some(a), Some(b)) => a[..] == b[..],
        _ => false,
    };
    GranularSlopeSkipProbe { ticks: GRANULAR_PROBE_TICKS, skips, visited_off, visited_on, equal }
}

/// Per-tick cap on stepped sand/gravel/ash/fallout cells; 0 = unlimited (old path).
pub fn set_granular_cell_quota(n: u32) {
    GRANULAR_QUOTA.store(n, std::sync::atomic::Ordering::Relaxed);
}
pub fn granular_cell_quota() -> u32 {
    GRANULAR_QUOTA.load(std::sync::atomic::Ordering::Relaxed)
}
/// Granular cells counted in the most recent quota-active tick.
pub fn granular_cells_last_tick() -> u32 {
    GRANULAR_USED.load(std::sync::atomic::Ordering::Relaxed)
}
/// Cells deferred (re-woken) in the most recent quota-active tick.
pub fn granular_cells_deferred() -> u32 {
    GRANULAR_DEFERRED.load(std::sync::atomic::Ordering::Relaxed)
}

/// World system `fixed_sand_quota` (default off): mirrored each update by `WorldSimulation`.
static FIXED_SAND_QUOTA: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Per-tick granular cell quota used when `fixed_sand_quota` is on and no preference quota is set.
pub const FIXED_SAND_CELLS: u32 = 2000;
pub fn set_fixed_sand_quota(on: bool) {
    FIXED_SAND_QUOTA.store(on, std::sync::atomic::Ordering::Relaxed);
}
pub fn fixed_sand_quota_active() -> bool {
    FIXED_SAND_QUOTA.load(std::sync::atomic::Ordering::Relaxed)
}

/// The per-tick granular cell cap in force: the preference quota, else the
/// `fixed_sand_quota` cap when that system is on, else 0 (unlimited).
pub fn granular_effective_quota() -> u32 {
    match granular_cell_quota() {
        0 if granular_quota_flag() > 0 => granular_quota_flag(),
        0 if fixed_sand_quota_active() => FIXED_SAND_CELLS,
        n => n,
    }
}
/// CLI flag `--cellular-granular-quota=<u32>` (read once at startup, default 0 = unbounded
/// old path): a fixed per-step granular cell cap used when no preference quota is set.
/// While nonzero, each chunk's wake batch also runs in `(y, x, z)` order, so deferred
/// grains drain in coordinate order on the next fixed step (no wall-clock branch).
pub fn granular_quota_flag() -> u32 {
    static N: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *N.get_or_init(|| {
        std::env::args()
            .find_map(|a| a.strip_prefix("--cellular-granular-quota=").and_then(|v| v.parse::<u32>().ok()))
            .unwrap_or(0)
    })
}
/// True when the granular cap is tick-keyed (preference quota, CLI flag or `fixed_sand_quota`
/// system), so the live pass drops its wall-clock deadline and grouped FrameSteps defer the
/// same grains.
pub fn granular_quota_tick_keyed() -> bool {
    granular_effective_quota() > 0
}
/// Ticks in which the granular quota deferred at least one cell (never reset).
static GRANULAR_SATURATED_TICKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub fn granular_saturated_ticks() -> u64 {
    GRANULAR_SATURATED_TICKS.load(std::sync::atomic::Ordering::Relaxed)
}
/// Cumulative granular cells deferred by the per-tick quota (never reset).
pub fn granular_deferred_total() -> u64 {
    GRANULAR_DEFERRED_TOTAL.load(std::sync::atomic::Ordering::Relaxed)
}

fn granular_over_quota(tick: u64) -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    let limit = granular_effective_quota();
    if limit == 0 {
        return false;
    }
    if GRANULAR_TICK.swap(tick, Relaxed) != tick {
        GRANULAR_USED.store(0, Relaxed);
        GRANULAR_DEFERRED.store(0, Relaxed);
    }
    if GRANULAR_USED.load(Relaxed) >= limit {
        if GRANULAR_DEFERRED.fetch_add(1, Relaxed) == 0 {
            GRANULAR_SATURATED_TICKS.fetch_add(1, Relaxed);
        }
        GRANULAR_DEFERRED_TOTAL.fetch_add(1, Relaxed);
        return true;
    }
    let used = GRANULAR_USED.fetch_add(1, Relaxed).saturating_add(1);
    GRANULAR_PEAK.fetch_max(used, Relaxed);
    false
}

/// Peak granular cells admitted in one quota-active tick (never reset); never above the cap.
static GRANULAR_PEAK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub fn granular_peak_per_tick() -> u32 {
    GRANULAR_PEAK.load(std::sync::atomic::Ordering::Relaxed)
}

/// Drives the real `granular_over_quota` admission with cap `cap`, `attempts` grains per tick
/// for `ticks` ticks, twice, then restores every granular quota static. Returns
/// `(max admitted per tick, admitted, deferred, saturated ticks, repeat_same)`.
pub fn granular_quota_live_check(cap: u32, attempts: u32, ticks: u32) -> (u32, u32, u32, u32, bool) {
    use std::sync::atomic::Ordering::Relaxed;
    let saved = (
        GRANULAR_QUOTA.load(Relaxed),
        GRANULAR_TICK.load(Relaxed),
        GRANULAR_USED.load(Relaxed),
        GRANULAR_DEFERRED.load(Relaxed),
        GRANULAR_DEFERRED_TOTAL.load(Relaxed),
        GRANULAR_SATURATED_TICKS.load(Relaxed),
        GRANULAR_PEAK.load(Relaxed),
    );
    GRANULAR_QUOTA.store(cap.max(1), Relaxed);
    let run = || {
        let (mut peak, mut admitted, mut deferred, mut saturated) = (0u32, 0u32, 0u32, 0u32);
        let mut pattern = 0u64;
        for t in 0..u64::from(ticks) {
            // Tick keys far from any live tick, so the run never shares a live counter window.
            let key = u64::MAX - 1 - t;
            let mut in_tick = 0u32;
            for i in 0..attempts {
                if granular_over_quota(key) {
                    deferred += 1;
                } else {
                    in_tick += 1;
                    admitted += 1;
                    pattern = pattern.wrapping_mul(31).wrapping_add(u64::from(i) ^ (t << 20));
                }
            }
            if in_tick < attempts {
                saturated += 1;
            }
            peak = peak.max(in_tick);
        }
        // Force the next run's first key to start a fresh window.
        GRANULAR_TICK.store(u64::MAX, Relaxed);
        (peak, admitted, deferred, saturated, pattern)
    };
    let a = run();
    let b = run();
    GRANULAR_QUOTA.store(saved.0, Relaxed);
    GRANULAR_TICK.store(saved.1, Relaxed);
    GRANULAR_USED.store(saved.2, Relaxed);
    GRANULAR_DEFERRED.store(saved.3, Relaxed);
    GRANULAR_DEFERRED_TOTAL.store(saved.4, Relaxed);
    GRANULAR_SATURATED_TICKS.store(saved.5, Relaxed);
    GRANULAR_PEAK.store(saved.6, Relaxed);
    (a.0, a.1, a.2, a.3, a == b)
}

/// Ordered wake check: a fixed seeded-hash batch of `cells` grain positions goes through the
/// real `order_drainage_wake_batch` and `granular_over_quota` with cap `cap` in one tick, twice.
/// Returns `(batch sorted (y,x,z), every deferred grain sorts after every admitted one,
/// admitted, deferred, repeat_same)`; every granular quota static is restored afterwards.
pub fn granular_wake_order_check(cap: u32, cells: u32) -> (bool, bool, u32, u32, bool) {
    use std::sync::atomic::Ordering::Relaxed;
    let saved = (
        GRANULAR_QUOTA.load(Relaxed),
        GRANULAR_TICK.load(Relaxed),
        GRANULAR_USED.load(Relaxed),
        GRANULAR_DEFERRED.load(Relaxed),
        GRANULAR_DEFERRED_TOTAL.load(Relaxed),
        GRANULAR_SATURATED_TICKS.load(Relaxed),
        GRANULAR_PEAK.load(Relaxed),
    );
    GRANULAR_QUOTA.store(cap.max(1), Relaxed);
    let run = || {
        let mut batch: Vec<IVec3> = (0..cells.min(4096))
            .map(|i| {
                let h = u64::from(i).wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
                IVec3::new((h & 31) as i32, ((h >> 5) & 31) as i32, ((h >> 10) & 31) as i32)
            })
            .collect();
        order_drainage_wake_batch(&mut batch);
        let key = |p: &IVec3| (p.y, p.x, p.z);
        let sorted = batch.windows(2).all(|w| key(&w[0]) <= key(&w[1]));
        GRANULAR_TICK.store(u64::MAX, Relaxed);
        let (mut admitted, mut deferred, mut tail_ok, mut seen_deferred) = (0u32, 0u32, true, false);
        let mut digest = 0u64;
        for p in &batch {
            if granular_over_quota(u64::MAX - 1) {
                deferred += 1;
                seen_deferred = true;
            } else {
                admitted += 1;
                tail_ok &= !seen_deferred;
                digest = digest.wrapping_mul(31).wrapping_add((p.x as u64) ^ ((p.y as u64) << 8) ^ ((p.z as u64) << 16));
            }
        }
        GRANULAR_TICK.store(u64::MAX, Relaxed);
        (sorted, tail_ok, admitted, deferred, digest)
    };
    let a = run();
    let b = run();
    GRANULAR_QUOTA.store(saved.0, Relaxed);
    GRANULAR_TICK.store(saved.1, Relaxed);
    GRANULAR_USED.store(saved.2, Relaxed);
    GRANULAR_DEFERRED.store(saved.3, Relaxed);
    GRANULAR_DEFERRED_TOTAL.store(saved.4, Relaxed);
    GRANULAR_SATURATED_TICKS.store(saved.5, Relaxed);
    GRANULAR_PEAK.store(saved.6, Relaxed);
    (a.0, a.1, a.2, a.3, a == b)
}

/// CLI flag `--fluid-step-quota` (default off, read once at startup).
pub fn fluid_step_quota_flag() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().any(|a| a == "--fluid-step-quota"))
        || FLUID_QUOTA_SESSION.load(std::sync::atomic::Ordering::Relaxed)
}
/// Session toggle (engine `granular_quota` `fluid_step_quota`), default off; ORed with the CLI flag.
static FLUID_QUOTA_SESSION: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Frames whose grouped catch-up steps ran under the tick-keyed caps since the toggle was last set.
static FLUID_QUOTA_FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub fn set_fluid_step_quota(on: bool) {
    FLUID_QUOTA_SESSION.store(on, std::sync::atomic::Ordering::Relaxed);
    FLUID_QUOTA_FRAMES.store(0, std::sync::atomic::Ordering::Relaxed);
    FLUID_CAPPED_TICKS.store(0, std::sync::atomic::Ordering::Relaxed);
    FLUID_QUOTA_PEAK.store(0, std::sync::atomic::Ordering::Relaxed);
}
pub fn fluid_quota_frames() -> u64 {
    FLUID_QUOTA_FRAMES.load(std::sync::atomic::Ordering::Relaxed)
}
/// Cellular catch-up steps the current frame groups; published by `WorldSimulation` before its loop.
static FLUID_GROUPED_STEPS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
/// Per-tick water cells when `--fluid-step-quota` is on and a frame groups more than one step.
pub const FLUID_STEP_CELLS: usize = 2048;
/// Per-tick drainage cells under the same condition (only when no drainage budget is set).
pub const FLUID_STEP_DRAINAGE_CELLS: u32 = 512;
/// Split-wake drain caps per fixed tick (`split_wake_seeds`).
pub const SPLIT_WAKE_CHUNKS: usize = 4;
pub const SPLIT_WAKE_CELLS: u32 = 2048;
static SPLIT_WAKE_LAST_TICK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub fn split_wake_last_tick() -> u32 {
    SPLIT_WAKE_LAST_TICK.load(std::sync::atomic::Ordering::Relaxed)
}
pub fn set_split_wake_last_tick(n: u32) {
    SPLIT_WAKE_LAST_TICK.store(n, std::sync::atomic::Ordering::Relaxed);
}
pub fn set_fluid_grouped_steps(n: u32) {
    FLUID_GROUPED_STEPS.store(n.max(1), std::sync::atomic::Ordering::Relaxed);
    if fluid_step_quota_active() {
        FLUID_QUOTA_FRAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}
pub fn fluid_grouped_steps() -> u32 {
    FLUID_GROUPED_STEPS.load(std::sync::atomic::Ordering::Relaxed)
}
/// The flag is on and this frame runs grouped catch-up steps: tick-keyed caps apply.
pub fn fluid_step_quota_active() -> bool {
    fluid_step_quota_flag() && fluid_grouped_steps() > 1
}

/// CLI flag `--tiered-fluid-cadence` (default off, read once at startup): water more
/// than `TIERED_NEAR_M` from the player steps only on its chunk's stride-4 tick.
pub fn tiered_fluid_cadence_flag() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().any(|a| a == "--tiered-fluid-cadence"))
        || TIERED_SESSION.load(std::sync::atomic::Ordering::Relaxed)
}
/// Session toggle (engine `granular_quota` `tiered_fluid_cadence`), default off; ORed with the CLI flag.
static TIERED_SESSION: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Near-tier radius in metres; water inside it steps every fixed tick.
pub const TIERED_NEAR_M: f32 = 64.0;
/// Far-tier cadence: a far chunk's water steps when `(tick + hash) % stride == 0`.
pub const TIERED_STRIDE: u64 = 4;
/// Far-tier water cells admitted per fixed tick; the rest are re-woken untouched.
pub const TIERED_FAR_CELLS: u32 = 1024;
/// One rotating window per stride phase: tick `t` only admits chunks on phase `t % 4`, so
/// each phase's cursor must advance over its own cells, not the other phases' cells.
static TIERED_FAR: std::sync::Mutex<TieredFarState> = std::sync::Mutex::new(TieredFarState::new());
/// Far windows plus the last (tick, seed) they served. A tick that goes backwards or a
/// new world seed (reset, reload, rewind) restarts the windows, so the admission order
/// depends only on the world, never on what ran earlier in the process.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct TieredFarState {
    windows: [TieredFarWindow; 4],
    last_tick: u64,
    last_seed: u64,
}
impl TieredFarState {
    const fn new() -> Self {
        Self { windows: [TieredFarWindow::new(); 4], last_tick: u64::MAX, last_seed: u64::MAX }
    }
}
/// `[tick, seed]` the far windows were last opened for (`u64::MAX` = none); written
/// under the `TIERED_FAR` lock, read by the off-phase fast path.
static TIERED_OPEN: [std::sync::atomic::AtomicU64; 2] =
    [const { std::sync::atomic::AtomicU64::new(u64::MAX) }; 2];
/// Off-phase far cells deferred without taking the far-window lock since the toggle was set.
static TIERED_LOCKLESS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Report only: off-phase far cells deferred on the lock-free path since the toggle was set.
pub fn tiered_fluid_lockless_defers() -> u64 {
    TIERED_LOCKLESS.load(std::sync::atomic::Ordering::Relaxed)
}
/// Far windows restarted because the tick went backwards or the seed changed.
static TIERED_REWINDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Opens `tick` on the far windows; true when they were restarted. `restart` false
/// replays the previous rule (stale cursors survive a rewind) for the report check.
fn tiered_far_begin(state: &mut TieredFarState, tick: u64, seed: u64, restart: bool) -> bool {
    let rewound = restart
        && state.last_tick != u64::MAX
        && (tick < state.last_tick || seed != state.last_seed);
    if rewound {
        state.windows = [TieredFarWindow::new(); 4];
    }
    let fresh = rewound || state.last_tick != tick;
    state.last_tick = tick;
    state.last_seed = seed;
    if fresh {
        tiered_far_slot(&mut state.windows, tick).next_tick();
    }
    rewound
}
/// The far window that owns `tick`'s phase.
fn tiered_far_slot(windows: &mut [TieredFarWindow; 4], tick: u64) -> &mut TieredFarWindow {
    let i = usize::try_from(tick % TIERED_STRIDE).unwrap_or(0) % windows.len();
    &mut windows[i]
}
/// Rotating far-tier admission window. On-phase far cells are numbered in visit order
/// each tick; the quota admits the `TIERED_FAR_CELLS` after where the last tick stopped,
/// so a full quota no longer hands every stride tick to the same leading cells.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct TieredFarWindow {
    cursor: u32,
    last_seen: u32,
    seen: u32,
    used: u32,
}
impl TieredFarWindow {
    const fn new() -> Self {
        Self { cursor: 0, last_seen: 0, seen: 0, used: 0 }
    }
    /// Starts a fixed tick: the window resumes after the cells admitted last tick.
    fn next_tick(&mut self) {
        self.cursor = if self.seen == 0 { 0 } else { (self.cursor.saturating_add(self.used)) % self.seen };
        self.last_seen = self.seen;
        self.seen = 0;
        self.used = 0;
    }
    fn admit(&mut self, on_phase: bool) -> bool {
        if !on_phase {
            return false;
        }
        let index = self.seen;
        self.seen = self.seen.saturating_add(1);
        let rel = if index >= self.cursor {
            index - self.cursor
        } else {
            index.saturating_add(self.last_seen).saturating_sub(self.cursor)
        };
        let ok = rel < TIERED_FAR_CELLS && self.used < TIERED_FAR_CELLS;
        self.used += u32::from(ok);
        ok
    }
}
/// [near stepped, far stepped, far deferred] since the toggle was last set.
static TIERED_TOTALS: [std::sync::atomic::AtomicU64; 3] = [
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
];
pub fn set_tiered_fluid_cadence(on: bool) {
    use std::sync::atomic::Ordering::Relaxed;
    TIERED_SESSION.store(on, Relaxed);
    *TIERED_FAR.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = TieredFarState::new();
    for open in &TIERED_OPEN {
        open.store(u64::MAX, Relaxed);
    }
    TIERED_LOCKLESS.store(0, Relaxed);
    TIERED_REWINDS.store(0, Relaxed);
    for total in &TIERED_TOTALS {
        total.store(0, Relaxed);
    }
}
/// [near stepped, far stepped, far deferred] water cells since the toggle was last set.
pub fn tiered_fluid_totals() -> [u64; 3] {
    TIERED_TOTALS.each_ref().map(|t| t.load(std::sync::atomic::Ordering::Relaxed))
}
/// Fluid pass CPU cost, report only (never feeds a decision), split by whether the
/// tiered cadence was on: `[passes, total us, peak us, cells stepped]` per side.
static TIERED_COST: [[std::sync::atomic::AtomicU64; 4]; 2] = [
    [const { std::sync::atomic::AtomicU64::new(0) }; 4],
    [const { std::sync::atomic::AtomicU64::new(0) }; 4],
];
/// Records one frame's water pass that stepped at least one cell.
pub fn note_tiered_fluid_cost(started: std::time::Instant, cells: u64) {
    use std::sync::atomic::Ordering::Relaxed;
    if cells == 0 {
        return;
    }
    let us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    let [passes, total, peak, stepped] = &TIERED_COST[usize::from(tiered_fluid_cadence_flag())];
    passes.fetch_add(1, Relaxed);
    total.fetch_add(us, Relaxed);
    peak.fetch_max(us, Relaxed);
    stepped.fetch_add(cells, Relaxed);
    // Same measurement split by `--cellular-outer-quota`, for the 4-core off/on A/B.
    let [passes, total, peak, stepped] = &OUTER_COST[usize::from(cellular_outer_quota_flag())];
    passes.fetch_add(1, Relaxed);
    total.fetch_add(us, Relaxed);
    peak.fetch_max(us, Relaxed);
    stepped.fetch_add(cells, Relaxed);
    // Same measurement split by the far fluid stride, for its off/on CPU A/B.
    let [passes, total, peak, stepped] = &FAR_STRIDE_COST[usize::from(far_fluid_stride_enabled())];
    passes.fetch_add(1, Relaxed);
    total.fetch_add(us, Relaxed);
    peak.fetch_max(us, Relaxed);
    stepped.fetch_add(cells, Relaxed);
}
/// Fluid pass CPU cost split by the far fluid stride off (`[0]`) and on (`[1]`):
/// `[passes, total us, peak us, cells stepped]`. Report only, never feeds a decision;
/// not reset by the toggle, so one session can compare both sides.
static FAR_STRIDE_COST: [[std::sync::atomic::AtomicU64; 4]; 2] = [
    [const { std::sync::atomic::AtomicU64::new(0) }; 4],
    [const { std::sync::atomic::AtomicU64::new(0) }; 4],
];
pub fn far_fluid_stride_cost() -> [[u64; 4]; 2] {
    use std::sync::atomic::Ordering::Relaxed;
    FAR_STRIDE_COST.each_ref().map(|side| side.each_ref().map(|v| v.load(Relaxed)))
}
/// Fluid pass CPU cost split by `--cellular-outer-quota` off (`[0]`) and on (`[1]`):
/// `[passes, total us, peak us, cells stepped]`. Report only, never feeds a decision.
static OUTER_COST: [[std::sync::atomic::AtomicU64; 4]; 2] = [
    [const { std::sync::atomic::AtomicU64::new(0) }; 4],
    [const { std::sync::atomic::AtomicU64::new(0) }; 4],
];
/// `[passes, total us, peak us, cells]` with the cadence off (`[0]`) and on (`[1]`) since
/// startup; not reset by the toggle, so one session can compare both sides.
pub fn tiered_fluid_cost_report() -> [[u64; 4]; 2] {
    use std::sync::atomic::Ordering::Relaxed;
    TIERED_COST.each_ref().map(|side| side.each_ref().map(|v| v.load(Relaxed)))
}
/// Seeded per-chunk phase so far chunks spread over the stride instead of stepping together.
fn seeded_chunk_hash(seed: u32, chunk: IVec3) -> u64 {
    let mut h = u64::from(seed) ^ 0x9E37_79B9_7F4A_7C15;
    for v in [chunk.x, chunk.y, chunk.z] {
        h ^= u64::from(v as u32);
        h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        h ^= h >> 31;
    }
    h
}
/// Report only (never read by the simulation): far-tier fluid schedule check over a
/// fixed 8x8 grid of chunks for ticks 1000..1004. Returns (samples, chunks stepping
/// exactly once per stride, repeat_same, phase counts). Needs no streamed chunks.
pub fn tiered_fluid_phase_check(seed: u32) -> (u32, u32, bool, [u32; 4]) {
    let (mut samples, mut once, mut repeat, mut hist) = (0u32, 0u32, true, [0u32; 4]);
    for i in 0..64i32 {
        let chunk = IVec3::new(i % 8 - 4, 2, i / 8 - 4);
        let hash = seeded_chunk_hash(seed, chunk);
        repeat &= hash == seeded_chunk_hash(seed, chunk);
        let steps = (1000u64..1000 + TIERED_STRIDE)
            .filter(|t| t.wrapping_add(hash) % TIERED_STRIDE == 0)
            .count();
        samples += 1;
        once += u32::from(steps == 1);
        if let Some(slot) = usize::try_from(hash.wrapping_add(1000) % TIERED_STRIDE)
            .ok()
            .and_then(|phase| hist.get_mut(phase))
        {
            *slot += 1;
        }
    }
    (samples, once, repeat, hist)
}
/// Far-tier admission shared by the live pass and the report check: a far cell steps
/// only on its chunk's stride tick and inside this tick's rotating far quota window.
fn tiered_far_admit(tick: u64, hash: u64, window: &mut TieredFarWindow) -> bool {
    window.admit(tick.wrapping_add(hash) % TIERED_STRIDE == 0)
}
/// Report only (never read by the simulation): 2048 far cells on one chunk that is on
/// phase every stride tick, replayed through the live admission rule for 4 stride ticks.
/// Returns (cells, cells never admitted, repeat_same). Needs no chunks, no clock.
pub fn tiered_fluid_starve_check() -> (u32, u32, bool) {
    const CELLS: usize = 2048;
    let run = || {
        let mut window = TieredFarWindow::new();
        let mut hit = vec![false; CELLS];
        let mut order = Vec::new();
        for stride in 0..4u64 {
            window.next_tick();
            for slot in hit.iter_mut() {
                let admit = tiered_far_admit(stride * TIERED_STRIDE, 0, &mut window);
                *slot |= admit;
                order.push(admit);
            }
        }
        (hit.iter().filter(|h| !**h).count(), order)
    };
    let (starved, first) = run();
    let (_, second) = run();
    (CELLS as u32, u32::try_from(starved).unwrap_or(u32::MAX), first == second)
}
/// Report only (never read by the simulation): four chunks, one per stride phase, 2048
/// far cells each, over 4 stride rounds. Replays admission with per-phase windows (live
/// rule) and with one shared window (previous rule). Returns (cells, starved per-phase,
/// starved shared, repeat_same). Needs no chunks, no clock.
pub fn tiered_fluid_phase_starve_check() -> (u32, u32, u32, bool) {
    const CELLS: usize = 2048;
    let run = |per_phase: bool| {
        let mut windows = [TieredFarWindow::new(); 4];
        let mut hit = vec![false; CELLS * 4];
        let mut order = Vec::new();
        for tick in 0..4 * TIERED_STRIDE {
            let window = if per_phase { tiered_far_slot(&mut windows, tick) } else { &mut windows[0] };
            window.next_tick();
            for (i, slot) in hit.iter_mut().enumerate() {
                // Chunk k is on phase when tick % 4 == k.
                let k = u64::try_from(i / CELLS).unwrap_or(0);
                let hash = (TIERED_STRIDE - k % TIERED_STRIDE) % TIERED_STRIDE;
                let admit = tiered_far_admit(tick, hash, window);
                *slot |= admit;
                order.push(admit);
            }
        }
        (u32::try_from(hit.iter().filter(|h| !**h).count()).unwrap_or(u32::MAX), order)
    };
    let (starved, first) = run(true);
    let (_, second) = run(true);
    let (shared, _) = run(false);
    ((CELLS * 4) as u32, starved, shared, first == second)
}
/// Report only (never read by the simulation): one on-phase chunk of 3000 far cells over
/// ticks 0..16, then the same ticks again on the same state (a reset or rewind). Returns
/// (cells, second run same as first with restart, same under the previous rule, live
/// restarts, live rewinds since the toggle). Needs no chunks, no clock.
pub fn tiered_fluid_rewind_check() -> (u32, bool, bool, u32, u64) {
    const CELLS: u32 = 3000;
    let run = |state: &mut TieredFarState, restart: bool, restarts: &mut u32| {
        let mut order = Vec::new();
        for tick in 0..4 * TIERED_STRIDE {
            *restarts += u32::from(tiered_far_begin(state, tick, 7, restart));
            let window = tiered_far_slot(&mut state.windows, tick);
            for _ in 0..CELLS {
                order.push(tiered_far_admit(tick, 0, window));
            }
        }
        order
    };
    let replay = |restart: bool| {
        let (mut state, mut restarts) = (TieredFarState::new(), 0u32);
        let first = run(&mut state, restart, &mut restarts);
        let second = run(&mut state, restart, &mut restarts);
        (first == second, restarts)
    };
    let (live_same, restarts) = replay(true);
    let (old_same, _) = replay(false);
    (CELLS, live_same, old_same, restarts, TIERED_REWINDS.load(std::sync::atomic::Ordering::Relaxed))
}
/// Report only (never read by the simulation): replays the far-tier admission over a
/// fixed 8x8 chunk grid, 64 far cells per chunk, for ticks 1000..1004, twice. Returns
/// (cells, admitted, deferred, peak admitted in one tick, repeat_same). Needs no chunks.
pub fn tiered_fluid_quota_check(seed: u32) -> (u32, u32, u32, u32, bool) {
    let run = || {
        let (mut admitted, mut deferred, mut peak) = (0u32, 0u32, 0u32);
        let mut order = Vec::new();
        let mut window = TieredFarWindow::new();
        for tick in 1000u64..1000 + TIERED_STRIDE {
            window.next_tick();
            for i in 0..64i32 {
                let hash = seeded_chunk_hash(seed, IVec3::new(i % 8 - 4, 2, i / 8 - 4));
                for _ in 0..64 {
                    order.push(tiered_far_admit(tick, hash, &mut window));
                }
            }
            let used = window.used;
            admitted += used;
            deferred += 64 * 64 - used;
            peak = peak.max(used);
        }
        (admitted, deferred, peak, order)
    };
    let (admitted, deferred, peak, first) = run();
    let (.., second) = run();
    (admitted + deferred, admitted, deferred, peak, first == second)
}
/// Report only (never read by the simulation): replays a seeded drainage wake burst
/// (three ticks of 400 hashed cells) through the `--drainage-step-quota` queue rule:
/// each tick sorts its pending wakes by `(y, x, z)`, admits at most `DRAINAGE_CELL_QUOTA`
/// and carries the rest intact. Runs at one step per frame and at four steps per frame
/// (the budget opens per tick, never per frame) and once more for repeatability.
/// Returns (cells, ticks to drain, peak admitted in one tick, frames 1 vs 4 same,
/// repeat same, every tick admitted in coordinate order). Needs no chunks, no clock.
pub fn drainage_quota_carry_check(seed: u32) -> (u32, u32, u32, bool, bool, bool) {
    let run = |frame_steps: u64| {
        let mut pending: Vec<IVec3> = Vec::new();
        let mut trace: Vec<Vec<IVec3>> = Vec::new();
        let (mut cells, mut peak, mut ordered) = (0u32, 0u32, true);
        let mut tick = 0u64;
        // Bounded: 1200 cells at 256 per tick drain in 5 ticks; 64 is a hard stop.
        while tick < 64 {
            for _ in 0..frame_steps {
                if tick < 3 {
                    for i in 0..400i32 {
                        let h = seeded_chunk_hash(seed, IVec3::new(i, i32::try_from(tick).unwrap_or(0), 7));
                        let c = |s: u32| i32::try_from((h >> s) & 31).unwrap_or(0);
                        pending.push(IVec3::new(c(0), c(5), c(10)));
                        cells += 1;
                    }
                }
                pending.sort_unstable_by_key(|p| (p.y, p.x, p.z));
                let take = pending.len().min(DRAINAGE_CELL_QUOTA as usize);
                let admitted: Vec<IVec3> = pending.drain(..take).collect();
                ordered &= admitted
                    .windows(2)
                    .all(|w| matches!(w, [a, b] if (a.y, a.x, a.z) <= (b.y, b.x, b.z)));
                peak = peak.max(u32::try_from(admitted.len()).unwrap_or(u32::MAX));
                if !admitted.is_empty() || tick < 3 {
                    trace.push(admitted);
                }
                tick += 1;
            }
            if pending.is_empty() && tick >= 3 {
                break;
            }
        }
        (cells, peak, ordered, trace)
    };
    let (cells, peak, ordered, one) = run(1);
    let (.., four) = run(4);
    let (.., again) = run(1);
    let ticks = u32::try_from(one.len()).unwrap_or(u32::MAX);
    (cells, ticks, peak, one == four, one == again, ordered)
}
/// Report only (never read by the simulation): replays a seeded backlog (three ticks of
/// 600 hashed cells, a quarter of them within `DRAINAGE_NEAR_M`) through the
/// `cellular_drainage_quota_enabled` admission rule of `drainage_over_budget`: near cells
/// skip the round-robin window and may use the whole budget, far cells pass the
/// tick-rotated `drainage_window_admits` cursor and stop at three quarters.
/// Returns (cells, ticks to drain, peak per tick, max far admitted per tick,
/// max near wait in ticks, max far wait in ticks, repeat same). No chunks, no clock.
pub fn drainage_quota_system_check(seed: u32) -> (u32, u32, u32, u32, u32, u32, bool) {
    let limit = drainage_system_cells();
    let far_cap = limit / DRAINAGE_FAR_SHARE_DEN * DRAINAGE_FAR_SHARE_NUM;
    let run = || {
        // (cell id, near, tick queued)
        let mut pending: Vec<(u32, bool, u32)> = Vec::new();
        let mut trace: Vec<Vec<u32>> = Vec::new();
        let (mut cells, mut peak, mut far_peak, mut near_wait, mut far_wait) = (0u32, 0u32, 0u32, 0u32, 0u32);
        let mut ring = 0u32;
        let mut tick = 0u32;
        // Bounded: 1800 cells at 512 per tick drain in a few ticks; 256 is a hard stop.
        while tick < 256 {
            if tick < 3 {
                for i in 0..600i32 {
                    let h = seeded_chunk_hash(seed, IVec3::new(i, i32::try_from(tick).unwrap_or(0), 11));
                    pending.push((cells, h & 3 == 0, tick));
                    cells += 1;
                }
            }
            let (mut used, mut far_used, mut deferred) = (0u32, 0u32, 0u32);
            let mut admitted = Vec::new();
            let mut index = 0u32;
            pending.retain(|&(id, near, queued)| {
                let in_window = near || drainage_window_admits(index, u64::from(tick), limit, ring);
                index += 1;
                let cap = if near { limit } else { far_cap };
                if used >= cap || !in_window {
                    deferred += 1;
                    return true;
                }
                used += 1;
                let wait = tick - queued;
                if near {
                    near_wait = near_wait.max(wait);
                } else {
                    far_used += 1;
                    far_wait = far_wait.max(wait);
                }
                admitted.push(id);
                false
            });
            ring = used.saturating_add(deferred);
            peak = peak.max(used);
            far_peak = far_peak.max(far_used);
            trace.push(admitted);
            tick += 1;
            if pending.is_empty() && tick >= 3 {
                break;
            }
        }
        (cells, peak, far_peak, near_wait, far_wait, trace)
    };
    let (cells, peak, far_peak, near_wait, far_wait, one) = run();
    let (.., again) = run();
    let ticks = u32::try_from(one.len()).unwrap_or(u32::MAX);
    (cells, ticks, peak, far_peak, near_wait, far_wait, one == again)
}
/// True when the cadence is on and this water cell is far from the player and either
/// off its chunk's cadence tick or past this tick's far quota. A deferred cell moves no
/// volume and is re-woken by the caller, so conservation and replay order hold.
fn tiered_fluid_deferred(world: &World, p: IVec3, body: (Vec3, Vec3)) -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    if far_fluid_stride_defers(world, p, body) {
        return true;
    }
    if !tiered_fluid_cadence_flag() {
        return false;
    }
    let near = TIERED_NEAR_M / world.voxel_scale.meters().max(f32::EPSILON);
    let offset = p.as_vec3() + Vec3::splat(0.5) - (body.0 + body.1) * 0.5;
    if offset.length_squared() <= near * near {
        TIERED_TOTALS[0].fetch_add(1, Relaxed);
        return false;
    }
    let tick = world.activity.tick;
    let seed = u64::from(world.seed);
    let hash = seeded_chunk_hash(world.seed, chunk_coord_from_world_block(p));
    // Off-phase cells never touch a window, and reopening an already-open tick is a
    // no-op, so once this (tick, seed) is open they defer without the lock: same result.
    if tick.wrapping_add(hash) % TIERED_STRIDE != 0
        && TIERED_OPEN[0].load(Relaxed) == tick
        && TIERED_OPEN[1].load(Relaxed) == seed
    {
        TIERED_LOCKLESS.fetch_add(1, Relaxed);
        TIERED_TOTALS[2].fetch_add(1, Relaxed);
        return true;
    }
    let mut state = TIERED_FAR.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if tiered_far_begin(&mut state, tick, seed, true) {
        TIERED_REWINDS.fetch_add(1, Relaxed);
    }
    TIERED_OPEN[0].store(tick, Relaxed);
    TIERED_OPEN[1].store(seed, Relaxed);
    let window = tiered_far_slot(&mut state.windows, tick);
    if !tiered_far_admit(tick, hash, window) {
        TIERED_TOTALS[2].fetch_add(1, Relaxed);
        return true;
    }
    TIERED_TOTALS[1].fetch_add(1, Relaxed);
    false
}

/// Two-tier far fluid stride (CLI flag `--far-fluid-stride`, read once, or the session
/// setter; default off = unchanged). Water within 64 m steps every fixed tick; 64..128 m
/// cells step when `(tick ^ cell_hash) % 4 == 0`, beyond 128 m when `% 8 == 0`.
static FAR_FLUID_STRIDE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Water cell steps deferred by the far fluid stride since startup (report only).
static FAR_FLUID_STRIDE_DEFERRED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Inner radius (full cadence) and mid radius (stride 4) of the far fluid stride, metres.
pub const FAR_STRIDE_NEAR_M: f32 = 64.0;
pub const FAR_STRIDE_MID_M: f32 = 128.0;
pub fn far_fluid_stride_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    FAR_FLUID_STRIDE.load(std::sync::atomic::Ordering::Relaxed)
        || *ON.get_or_init(|| std::env::args().any(|a| a == "--far-fluid-stride"))
}
pub fn set_far_fluid_stride(on: bool) {
    FAR_FLUID_STRIDE.store(on, std::sync::atomic::Ordering::Relaxed);
    for c in &FAR_FLUID_STRIDE_LIVE {
        c.store(0, std::sync::atomic::Ordering::Relaxed);
    }
}
/// Live stride decisions since the last toggle: `[decision hash, near visits, near
/// deferred, latest tick seen]`. The hash is a wrapping sum of per-decision mixes of (tick, cell,
/// stride, admit), so it is independent of visit order; repeated headless runs from the
/// same save and toggle point must report the same hash. Near deferred must stay 0.
static FAR_FLUID_STRIDE_LIVE: [std::sync::atomic::AtomicU64; 4] = [
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
];
fn far_fluid_stride_record(tick: u64, p: IVec3, stride: u64, admit: bool) {
    use std::sync::atomic::Ordering::Relaxed;
    let mut h = tick.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    for v in [p.x as u32 as u64, p.y as u32 as u64, p.z as u32 as u64, stride, u64::from(admit)] {
        h = (h ^ v).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        h ^= h >> 31;
    }
    FAR_FLUID_STRIDE_LIVE[0].fetch_add(h, Relaxed);
    if stride == 1 {
        FAR_FLUID_STRIDE_LIVE[1].fetch_add(1, Relaxed);
        FAR_FLUID_STRIDE_LIVE[2].fetch_add(u64::from(!admit), Relaxed);
    }
    FAR_FLUID_STRIDE_LIVE[3].fetch_max(tick, Relaxed);
}
pub fn far_fluid_stride_live() -> [u64; 4] {
    FAR_FLUID_STRIDE_LIVE.each_ref().map(|c| c.load(std::sync::atomic::Ordering::Relaxed))
}
/// Water cell steps deferred by the far fluid stride since startup.
pub fn far_fluid_stride_deferred() -> u64 {
    FAR_FLUID_STRIDE_DEFERRED.load(std::sync::atomic::Ordering::Relaxed)
}
/// Seeded per-cell hash (fixed mix of world seed and cell coordinates; no wall clock).
fn seeded_cell_hash(seed: u32, p: IVec3) -> u64 {
    let mut h = seeded_chunk_hash(seed, p);
    h ^= h >> 29;
    h = h.wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^ (h >> 32)
}
/// Stride for a cell `dist_sq_m` square metres from the anchor: 1, 4 or 8.
pub fn far_fluid_stride_for(dist_sq_m: f32) -> u64 {
    if dist_sq_m <= FAR_STRIDE_NEAR_M * FAR_STRIDE_NEAR_M {
        1
    } else if dist_sq_m <= FAR_STRIDE_MID_M * FAR_STRIDE_MID_M {
        4
    } else {
        8
    }
}
/// Whether cell `p` at `tick` steps under the stride (pure; seed and coords only).
fn far_fluid_stride_admits(seed: u32, p: IVec3, tick: u64, dist_sq_m: f32) -> bool {
    let stride = far_fluid_stride_for(dist_sq_m);
    stride == 1 || (tick ^ seeded_cell_hash(seed, p)) % stride == 0
}
/// True when the stride is on and this far cell is off its stride tick. A deferred cell
/// moves no volume and is re-woken by the caller, so conservation and replay order hold.
fn far_fluid_stride_defers(world: &World, p: IVec3, body: (Vec3, Vec3)) -> bool {
    if !far_fluid_stride_enabled() {
        return false;
    }
    let dist_sq_m = super::residency::anchor_distance_sq_m(p, body, world.voxel_scale.meters());
    let tick = world.activity.tick;
    let admit = far_fluid_stride_admits(world.seed, p, tick, dist_sq_m);
    far_fluid_stride_record(tick, p, far_fluid_stride_for(dist_sq_m), admit);
    if admit {
        let slot = usize::from(far_fluid_stride_for(dist_sq_m) != 1);
        FAR_FLUID_STRIDE_STEPPED[slot].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return false;
    }
    FAR_FLUID_STRIDE_DEFERRED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tier = usize::from(far_fluid_stride_for(dist_sq_m) == 8);
    FAR_FLUID_STRIDE_TIERS[tier].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    true
}
/// Deferred cell steps per tier: `[64..128 m (stride 4), >128 m (stride 8)]` (report only).
static FAR_FLUID_STRIDE_TIERS: [std::sync::atomic::AtomicU64; 2] =
    [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)];
pub fn far_fluid_stride_tiers() -> [u64; 2] {
    FAR_FLUID_STRIDE_TIERS.each_ref().map(|c| c.load(std::sync::atomic::Ordering::Relaxed))
}
/// Cell steps that ran with the stride on: `[within 64 m (full cadence), beyond 64 m on
/// their stride tick]`. Near cells are never deferred, so near parity shows as every
/// near visit landing in slot 0; deferred / (deferred + slot 1) is the far skip share.
static FAR_FLUID_STRIDE_STEPPED: [std::sync::atomic::AtomicU64; 2] =
    [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)];
pub fn far_fluid_stride_stepped() -> [u64; 2] {
    FAR_FLUID_STRIDE_STEPPED.each_ref().map(|c| c.load(std::sync::atomic::Ordering::Relaxed))
}
/// Far skip share in permille: deferred far steps over all far visits (0 with no far water).
pub fn far_fluid_stride_skip_permille() -> u64 {
    let deferred = far_fluid_stride_deferred();
    let far = deferred.saturating_add(far_fluid_stride_stepped()[1]);
    if far == 0 { 0 } else { deferred.saturating_mul(1000) / far }
}
/// Synthetic stride check over 16 ticks for cells at 32 m, 96 m and 200 m (seed 1):
/// `[steps at 32 m, steps at 96 m, steps at 200 m, repeat run identical (0/1)]`.
/// Expected `[16, 4, 2, 1]`: near every tick, mid one in four, far one in eight.
pub fn far_fluid_stride_check() -> [u64; 4] {
    let run = || {
        [32.0f32, 96.0, 200.0].map(|m| {
            let p = IVec3::new(m as i32, 0, 0);
            (0..16u64).filter(|&t| far_fluid_stride_admits(1, p, t, m * m)).count() as u64
        })
    };
    let (a, b) = (run(), run());
    [a[0], a[1], a[2], u64::from(a == b)]
}
/// Synthetic near-parity and multi-step hash check (seed 1, 32 ticks): 4 cells at each of
/// 0..=64 m and 72..=256 m (8 m steps). Returns `[near visits, near stepped, far visits,
/// far stepped, admission hash (FNV-1a over tick, cell, admit), repeat identical (0/1)]`.
/// Near parity holds when near stepped == near visits (1152): no cell within 64 m is ever
/// deferred. The hash is fixed for the seed, so repeated headless runs must match it.
pub fn far_fluid_stride_parity() -> [u64; 6] {
    let run = || {
        let mut out = [0u64; 5];
        let mut hash: u64 = 0xCBF2_9CE4_8422_2325;
        for tick in 0..32u64 {
            for d in (0..=256i32).step_by(8) {
                for k in 0..4i32 {
                    let p = IVec3::new(d, 0, k);
                    let m = d as f32;
                    let admit = far_fluid_stride_admits(1, p, tick, m * m);
                    let near = far_fluid_stride_for(m * m) == 1;
                    let base = if near { 0 } else { 2 };
                    out[base] += 1;
                    out[base + 1] += u64::from(admit);
                    for byte in [tick as u8, d as u8, k as u8, u8::from(admit)] {
                        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3);
                    }
                }
            }
        }
        out[4] = hash;
        out
    };
    let (a, b) = (run(), run());
    [a[0], a[1], a[2], a[3], a[4], u64::from(a == b)]
}
/// Synthetic flow check (seed 1, 64 ticks, report only): two disconnected 16-cell water
/// lines, one at 0..16 m and one at 200..216 m, each starting with 1600 units in its first
/// cell; each stepped cell moves a quarter of the level gap to its +x neighbour. Runs with
/// the stride off and on through `far_fluid_stride_admits`. Returns `[near line identical
/// off vs on (0/1), volume conserved on (0/1), far cell steps off, far cell steps on,
/// FNV-1a hash of the stride-on far line, repeat identical (0/1)]`. Expected near 1,
/// conserved 1, far steps on well below off (fewer cell steps is the CPU proxy).
pub fn far_fluid_stride_flow() -> [u64; 6] {
    const CELLS: usize = 16;
    const FAR_X: i32 = 200;
    let run = |stride: bool| {
        let mut lines = [[0i64; CELLS]; 2];
        lines[0][0] = 1600;
        lines[1][0] = 1600;
        let mut far_steps = 0u64;
        for tick in 0..64u64 {
            for (li, base) in [0i32, FAR_X].into_iter().enumerate() {
                let line = &mut lines[li];
                for i in 0..CELLS - 1 {
                    let x = base + i as i32;
                    let m = x as f32;
                    if stride && !far_fluid_stride_admits(1, IVec3::new(x, 0, 0), tick, m * m) {
                        continue;
                    }
                    far_steps += u64::from(li == 1);
                    let gap = (line[i] - line[i + 1]) / 4;
                    line[i] -= gap;
                    line[i + 1] += gap;
                }
            }
        }
        (lines, far_steps)
    };
    let (off, off_steps) = run(false);
    let (on, on_steps) = run(true);
    let (again, _) = run(true);
    let conserved = on.iter().all(|l| l.iter().sum::<i64>() == 1600);
    let mut hash: u64 = 0xCBF2_9CE4_8422_2325;
    for v in on[1] {
        for byte in v.to_le_bytes() {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3);
        }
    }
    [u64::from(off[0] == on[0]), u64::from(conserved), off_steps, on_steps, hash, u64::from(on == again)]
}
/// Real-step stride A/B (seed 1, 48 fixed ticks, report only): two walled water pools, one
/// ~10..25 m from the anchor (full cadence) and one ~170 m out (stride 8), stepped through
/// the real cellular `step` with the stride off, on, and on again. Returns `[near pool
/// identical off vs on (0/1), far cell visits off, far cell visits on, far cells deferred
/// on, hash of both pools on, repeat identical (0/1), live switch and counters restored
/// (0/1)]`. The live switch and every live stride counter are put back afterwards.
pub fn far_fluid_stride_real_ab() -> [u64; 7] {
    use std::sync::atomic::Ordering::Relaxed;
    let flag = FAR_FLUID_STRIDE.load(Relaxed);
    let live = far_fluid_stride_live();
    let deferred = far_fluid_stride_deferred();
    let tiers = far_fluid_stride_tiers();
    let stepped = far_fluid_stride_stepped();
    let restore = || {
        FAR_FLUID_STRIDE.store(flag, Relaxed);
        for (c, v) in FAR_FLUID_STRIDE_LIVE.iter().zip(live) {
            c.store(v, Relaxed);
        }
        FAR_FLUID_STRIDE_DEFERRED.store(deferred, Relaxed);
        for (c, v) in FAR_FLUID_STRIDE_TIERS.iter().zip(tiers) {
            c.store(v, Relaxed);
        }
        for (c, v) in FAR_FLUID_STRIDE_STEPPED.iter().zip(stepped) {
            c.store(v, Relaxed);
        }
    };
    let run = |on: bool| {
        FAR_FLUID_STRIDE.store(on, Relaxed);
        let before = FAR_FLUID_STRIDE_DEFERRED.load(Relaxed);
        let out = far_stride_real_run(48);
        let deferred_run = FAR_FLUID_STRIDE_DEFERRED.load(Relaxed).saturating_sub(before);
        restore();
        (out, deferred_run)
    };
    let ((near_off, _, far_off), _) = run(false);
    let ((near_on, hash_a, far_on), deferred_on) = run(true);
    let ((_, hash_b, _), _) = run(true);
    let restored = FAR_FLUID_STRIDE.load(Relaxed) == flag
        && far_fluid_stride_live() == live
        && far_fluid_stride_deferred() == deferred
        && far_fluid_stride_tiers() == tiers
        && far_fluid_stride_stepped() == stepped;
    [
        u64::from(near_off == near_on),
        far_off,
        far_on,
        deferred_on,
        hash_a,
        u64::from(hash_a == hash_b),
        u64::from(restored),
    ]
}
/// `(near pool hash, both pools hash, far water cell visits)` for one real-step run.
fn far_stride_real_run(ticks: u64) -> (u64, u64, u64) {
    use crate::{
        fluid::VoxelScalePreset,
        world::{ChunkData, WorldType},
    };
    use std::sync::Arc;
    let chunks = [IVec3::ZERO, IVec3::new(5, 0, 0)];
    let mut world = World::with_seed(WorldType::Superflat, VoxelScalePreset::OneMeter, 1);
    for chunk in chunks {
        let mut blocks = Box::new([B::Air; 32 * 32 * 32]);
        for y in 0..32 {
            for z in 0..32 {
                for x in 0..32 {
                    let wall = x <= 2 || x >= 29 || z <= 2 || z >= 29;
                    let b = if y <= 4 || (wall && y <= 28) {
                        B::Stone
                    } else if (10..=13).contains(&x) && (10..=13).contains(&z) && (18..=25).contains(&y) {
                        B::Water
                    } else {
                        B::Air
                    };
                    blocks[ChunkData::local_index(x, y, z)] = b;
                }
            }
        }
        world.chunks.insert(
            chunk,
            Arc::new(ChunkData {
                blocks,
                light: Default::default(),
                torches: HashSet::new(),
                modified_bounds: None,
                structural_bounds: None,
            }),
        );
    }
    let water = |world: &World, chunk: IVec3| {
        let mut out = Vec::new();
        for y in 0..32 {
            for z in 0..32 {
                for x in 0..32 {
                    let p = chunk * 32 + IVec3::new(x, y, z);
                    if world.get(p) == B::Water {
                        out.push(p);
                    }
                }
            }
        }
        out
    };
    let mut sources = Residency::default();
    let mut visited = HashSet::new();
    let mut dirty_blocks = HashSet::new();
    let mut dirty_chunks = HashSet::new();
    let mut far_visits = 0u64;
    for t in 0..ticks {
        world.activity.tick = t;
        visited.clear();
        for (i, &chunk) in chunks.iter().enumerate() {
            for p in water(&world, chunk) {
                if world.get(p) == B::Water {
                    far_visits += u64::from(i == 1);
                    step(&mut sources, &mut world, p, (Vec3::ZERO, Vec3::ONE), &mut visited, &mut dirty_blocks, &mut dirty_chunks);
                }
            }
        }
    }
    let hash_of = |world: &World, list: &[IVec3]| {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for &chunk in list {
            for p in water(world, chunk) {
                for v in [p.x as u64, p.y as u64, p.z as u64, u64::from(world.water_volume(p))] {
                    hash = (hash ^ v).wrapping_mul(0x0100_0000_01b3);
                }
            }
        }
        hash
    };
    (hash_of(&world, &chunks[..1]), hash_of(&world, &chunks), far_visits)
}

/// CLI flag `--drainage-film-settle` (default off, read once at startup): sub-film
/// sheets with a tiny head stop spreading, and sub-visible transfers skip remeshing.
pub fn drainage_film_settle_flag() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().any(|a| a == "--drainage-film-settle"))
        || FILM_SESSION.load(std::sync::atomic::Ordering::Relaxed)
}
/// Session toggle (engine `granular_quota` `film_settle`), default off; ORed with the CLI flag.
static FILM_SESSION: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn set_drainage_film_settle(on: bool) {
    FILM_SESSION.store(on, std::sync::atomic::Ordering::Relaxed);
    if let Ok(mut debt) = FILM_DEBT.lock() {
        debt.clear();
    }
}
/// Remesh hysteresis: quiet micro-transfers add their volume to each touched
/// cell; once a cell has absorbed 1/8 cell unseen it is remeshed and reset.
static FILM_DEBT: std::sync::Mutex<std::collections::BTreeMap<(i32, i32, i32), u64>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());
/// Cells tracked before the debt map is cleared (bounded fallback).
const FILM_DEBT_CAP: usize = 65_536;
pub(super) static FILM_FLUSHED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Adds `moved` to the hidden debt of `p`; true when `p` should remesh now.
pub(super) fn film_debt_due(p: IVec3, moved: u64, threshold: u64) -> bool {
    let Ok(mut debt) = FILM_DEBT.lock() else {
        return true;
    };
    if debt.len() >= FILM_DEBT_CAP {
        debt.clear();
    }
    let key = (p.x, p.y, p.z);
    let total = debt.get(&key).copied().unwrap_or(0).saturating_add(moved);
    if total >= threshold {
        debt.remove(&key);
        FILM_FLUSHED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        true
    } else {
        debt.insert(key, total);
        false
    }
}
/// Fixed ticks between settle flushes of leftover remesh debt (120 Hz steps).
const FILM_FLUSH_PERIOD: u64 = 64;
static FILM_FLUSH_TICK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);
/// Cells remeshed by the periodic settle flush since startup.
static FILM_SETTLE_FLUSHED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Settle flush: once every `FILM_FLUSH_PERIOD` fixed ticks, every cell still
/// holding hidden debt is remeshed and cleared, so a sheet that went still
/// before reaching the hysteresis threshold never keeps a stale surface.
/// Runs at most once per tick; the debt map is ordered, so the order is fixed.
fn film_debt_settle_flush<S: std::hash::BuildHasher>(
    tick: u64,
    blocks: &mut HashSet<IVec3, S>,
    chunks: &mut HashSet<IVec3, S>,
) {
    use std::sync::atomic::Ordering::Relaxed;
    if !tick.is_multiple_of(FILM_FLUSH_PERIOD) || FILM_FLUSH_TICK.swap(tick, Relaxed) == tick {
        return;
    }
    let pending = match FILM_DEBT.lock() {
        Ok(mut debt) => std::mem::take(&mut *debt),
        Err(_) => return,
    };
    for &(x, y, z) in pending.keys() {
        changed(IVec3::new(x, y, z), blocks, chunks);
    }
    FILM_SETTLE_FLUSHED.fetch_add(pending.len() as u64, Relaxed);
}
/// Once per fixed step after the world simulation: a sheet whose cells all went
/// to sleep steps no water cell, so the in-step flush would never run and its
/// hidden debt would stay stale. Shares the once-per-tick guard. Flag off: no-op.
/// Also closes this tick's report, so a fully asleep sheet reads 0 active cells
/// instead of keeping the last stepped tick's numbers.
pub fn drainage_film_tick<S: std::hash::BuildHasher>(
    tick: u64,
    moved_ul: u64,
    blocks: &mut HashSet<IVec3, S>,
    chunks: &mut HashSet<IVec3, S>,
) {
    if drainage_film_settle_flag() {
        film_debt_settle_flush(tick, blocks, chunks);
        film_settle_close(tick, moved_ul, chunks.len());
    }
}
static FILM_TICK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);
static FILM_ACTIVE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static FILM_MOVED_START: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static FILM_DIRTY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// `[active water cells, moved_ul, dirty chunks]` of the last completed fixed tick.
static FILM_LAST: [std::sync::atomic::AtomicU64; 3] = [
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
];
/// Spreads skipped and remeshes suppressed by the film settle since startup.
pub(super) static FILM_SETTLED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub(super) static FILM_QUIET: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Quiet transfers that woke only their own two cells, not the flat neighbours.
static FILM_QUIET_WAKES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// `--drainage-film-settle`: true when a level transfer keeps both cells wet and
/// under the film depth (half a quantum) and moves under 1/32 cell. The world
/// then wakes only `from` and `to`, so a settling sheet stops waking flat
/// neighbours. Same test as the quiet remesh path in `drainage::commit_transfer`.
pub fn drainage_film_quiet_wake(from: IVec3, to: IVec3, source: u64, target: u64, moved: u64, quantum: u64) -> bool {
    let film = quantum / 2;
    let quiet = drainage_film_settle_flag()
        && from.y == to.y
        && target > 0
        && source > moved
        && moved < quantum * 8 / 32
        && source < film
        && target + moved < film;
    if quiet {
        FILM_QUIET_WAKES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    quiet
}

/// Per fixed tick drainage report, recorded only with `--drainage-film-settle`.
/// Accumulates during the tick; `film_settle_close` publishes it.
fn film_settle_note(_tick: u64, _moved_ul: u64, dirty_chunks: usize) {
    use std::sync::atomic::Ordering::Relaxed;
    FILM_ACTIVE.fetch_add(1, Relaxed);
    FILM_DIRTY.fetch_max(dirty_chunks as u64, Relaxed);
}
/// Publishes the tick's counters once per fixed tick (guarded by tick number).
fn film_settle_close(tick: u64, moved_ul: u64, dirty_chunks: usize) {
    use std::sync::atomic::Ordering::Relaxed;
    if FILM_TICK.swap(tick, Relaxed) == tick {
        return;
    }
    FILM_DIRTY.fetch_max(dirty_chunks as u64, Relaxed);
    let start = FILM_MOVED_START.swap(moved_ul, Relaxed);
    FILM_LAST[0].store(FILM_ACTIVE.swap(0, Relaxed), Relaxed);
    FILM_LAST[1].store(moved_ul.saturating_sub(start), Relaxed);
    FILM_LAST[2].store(FILM_DIRTY.swap(0, Relaxed), Relaxed);
}

/// `(active water cells, moved_ul, dirty chunks)` for the last fixed tick, then
/// `(settled spreads, quiet transfers, hysteresis remesh flushes, settle-flush remeshes,
/// quiet pair-only wakes)` totals. All zero while the flag is off.
pub fn drainage_film_report() -> [u64; 8] {
    use std::sync::atomic::Ordering::Relaxed;
    [
        FILM_LAST[0].load(Relaxed),
        FILM_LAST[1].load(Relaxed),
        FILM_LAST[2].load(Relaxed),
        FILM_SETTLED.load(Relaxed),
        FILM_QUIET.load(Relaxed),
        FILM_FLUSHED.load(Relaxed),
        FILM_SETTLE_FLUSHED.load(Relaxed),
        FILM_QUIET_WAKES.load(Relaxed),
    ]
}

/// Per-step cap on drained water cells; 0 = unbounded legacy path. Overrides the env switch.
pub fn set_cellular_drainage_budget(n: u32) {
    DRAINAGE_BUDGET_OVERRIDE.store(n.min(u32::MAX - 1), std::sync::atomic::Ordering::Relaxed);
    reset_drainage_step_histogram();
    DRAINAGE_PEAK.store(0, std::sync::atomic::Ordering::Relaxed);
    DRAINAGE_ADMITTED_TOTAL.store(0, std::sync::atomic::Ordering::Relaxed);
    DRAINAGE_DEFERRED_TOTAL.store(0, std::sync::atomic::Ordering::Relaxed);
    DRAINAGE_BUDGET_STEPS.store(0, std::sync::atomic::Ordering::Relaxed);
    DRAINAGE_IDLE_STEPS.store(0, std::sync::atomic::Ordering::Relaxed);
    DRAINAGE_FEED_DEFERRED_TOTAL.store(0, std::sync::atomic::Ordering::Relaxed);
    DRAINAGE_LEGACY_DEFERRED_TOTAL.store(0, std::sync::atomic::Ordering::Relaxed);
}
/// Steady river-feed cells deferred by the drainage budget since it was last set (subset of the deferred total).
pub fn drainage_feed_deferred_total() -> u64 {
    DRAINAGE_FEED_DEFERRED_TOTAL.load(std::sync::atomic::Ordering::Relaxed)
}
/// Legacy-generator water cells deferred by the drainage budget since it was last set (subset of the deferred total).
pub fn drainage_legacy_deferred_total() -> u64 {
    DRAINAGE_LEGACY_DEFERRED_TOTAL.load(std::sync::atomic::Ordering::Relaxed)
}
/// `(admitted, deferred, steps)` totals since the budget was last set; admitted never
/// exceeds `budget * steps`, and a deferred cell is re-woken intact so no volume is lost.
pub fn drainage_totals() -> (u64, u64, u64) {
    use std::sync::atomic::Ordering::Relaxed;
    (
        DRAINAGE_ADMITTED_TOTAL.load(Relaxed),
        DRAINAGE_DEFERRED_TOTAL.load(Relaxed),
        DRAINAGE_BUDGET_STEPS.load(Relaxed),
    )
}
/// Peak drained cells admitted in one step since the budget was last set; never exceeds a non-zero budget.
pub fn drainage_cells_peak() -> u32 {
    DRAINAGE_PEAK.load(std::sync::atomic::Ordering::Relaxed)
}
/// Active drainage budget (`VOXEL_CELLULAR_DRAINAGE_BUDGET=<n>`, default 0 = unbounded).
/// With `--fluid-step-quota` on and grouped catch-up steps, an unset budget becomes 512.
/// With `--drainage-step-quota` on (and no explicit budget), every fixed step caps at
/// `DRAINAGE_CELL_QUOTA`, ahead of the grouped-step fluid fallback.
pub fn cellular_drainage_budget() -> u32 {
    match explicit_drainage_budget() {
        0 if drainage_step_quota_flag() => DRAINAGE_CELL_QUOTA,
        0 if drainage_quota_system() => drainage_system_cells(),
        0 if fluid_step_quota_active() => FLUID_STEP_DRAINAGE_CELLS,
        n => n,
    }
}
/// Budget set by the override or the existing env switch (0 = none), before the fluid quota fallback.
fn explicit_drainage_budget() -> u32 {
    match DRAINAGE_BUDGET_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed) {
        u32::MAX => *DRAINAGE_BUDGET_ENV.get_or_init(|| {
            std::env::var("VOXEL_CELLULAR_DRAINAGE_BUDGET")
                .ok()
                .and_then(|v| v.trim().parse::<u32>().ok())
                .unwrap_or(0)
        }),
        n => n,
    }
}
/// The 512-cell fluid quota fallback supplies the drainage budget: it rotates its
/// admission window by tick so the same leading cells cannot starve the rest.
fn fluid_quota_rotates() -> bool {
    explicit_drainage_budget() == 0 && fluid_step_quota_active() && !drainage_step_quota_flag()
}
/// Per-tick drained water cells under `--drainage-step-quota`.
pub const DRAINAGE_CELL_QUOTA: u32 = 256;
/// Per-tick drained water cells under the `cellular_drainage_quota_enabled` world system.
pub const DRAINAGE_SYSTEM_CELLS: u32 = 512;
/// `cellular_drainage_max_cells_per_tick`: the `max_cells_per_tick` of the
/// `cellular_drainage_quota_enabled` row in `assets/systems.ron`, read once,
/// clamped to 1..=65536; a missing or broken row falls back to `DRAINAGE_SYSTEM_CELLS`.
pub fn drainage_system_cells() -> u32 {
    static CELLS: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *CELLS.get_or_init(|| {
        crate::world::systems::def("cellular_drainage_quota_enabled")
            .and_then(|d| d.max_cells_per_tick)
            .map_or(DRAINAGE_SYSTEM_CELLS, |n| n.clamp(1, 65_536))
    })
}
/// Cells within this many metres of the player's body take the drainage budget first.
pub const DRAINAGE_NEAR_M: f32 = 64.0;
/// Share of the system budget far cells may use, so near cells always keep a quarter.
const DRAINAGE_FAR_SHARE_NUM: u32 = 3;
const DRAINAGE_FAR_SHARE_DEN: u32 = 4;
/// Mirror of the default-off `cellular_drainage_quota_enabled` world system, synced each update.
static DRAINAGE_QUOTA_SYSTEM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Near-player drained cells admitted since startup under the world system (report only).
static DRAINAGE_NEAR_ADMITTED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub fn set_drainage_quota_system(on: bool) {
    DRAINAGE_QUOTA_SYSTEM.store(on, std::sync::atomic::Ordering::Relaxed);
}
pub fn drainage_quota_system() -> bool {
    DRAINAGE_QUOTA_SYSTEM.load(std::sync::atomic::Ordering::Relaxed)
}
/// `(stepped this tick, deferred backlog this tick, peak per tick, near admitted total)` for the tick caller.
pub fn drainage_quota_report() -> (u32, u32, u32, u64) {
    use std::sync::atomic::Ordering::Relaxed;
    (
        DRAINAGE_USED.load(Relaxed),
        DRAINAGE_DEFERRED.load(Relaxed),
        DRAINAGE_PEAK.load(Relaxed),
        DRAINAGE_NEAR_ADMITTED.load(Relaxed),
    )
}
/// Whether `p` lies within `DRAINAGE_NEAR_M` of the player's body centre.
fn drainage_near_player(world: &World, p: IVec3, body: (Vec3, Vec3)) -> bool {
    let near = DRAINAGE_NEAR_M / world.voxel_scale.meters().max(f32::EPSILON);
    let offset = p.as_vec3() + Vec3::splat(0.5) - (body.0 + body.1) * 0.5;
    offset.length_squared() <= near * near
}
/// CLI flag `--drainage-step-quota` (default off, read once): drainage takes a fixed
/// 256-cell quota every fixed step, each chunk's wake batch runs in `(y, x, z)` order,
/// and over-quota cells are re-woken intact for the next step (no wall-clock branch).
/// The `drainageStepQuota` session rule overrides it (not saved).
pub fn drainage_step_quota_flag() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    match DRAINAGE_STEP_QUOTA_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => *ON.get_or_init(|| std::env::args().any(|a| a == "--drainage-step-quota")),
    }
}
/// Session override of `--drainage-step-quota`: 0 = follow the CLI flag, 1 = off, 2 = on.
static DRAINAGE_STEP_QUOTA_OVERRIDE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Session rule `drainageStepQuota`: turns the fixed 256-cell step quota on or off and
/// clears the drainage totals so the next report covers only the new mode.
pub fn set_drainage_step_quota(on: bool) {
    use std::sync::atomic::Ordering::Relaxed;
    DRAINAGE_STEP_QUOTA_OVERRIDE.store(if on { 2 } else { 1 }, Relaxed);
    DRAINAGE_PEAK.store(0, Relaxed);
    DRAINAGE_ADMITTED_TOTAL.store(0, Relaxed);
    DRAINAGE_DEFERRED_TOTAL.store(0, Relaxed);
    DRAINAGE_BUDGET_STEPS.store(0, Relaxed);
    DRAINAGE_IDLE_STEPS.store(0, Relaxed);
    reset_drainage_step_histogram();
}
/// Width in cells of one bucket of the per-step admitted-cell histogram.
const DRAINAGE_HIST_BUCKET_CELLS: u32 = 32;
/// Buckets `[0, 32), [32, 64), ...`; the last bucket holds every step at or above 480 cells.
static DRAINAGE_STEP_HIST: [std::sync::atomic::AtomicU64; 16] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 16];
/// Records one closed budgeted step that admitted `cells` drained cells (counts only, no clock).
fn note_drainage_step_cells(cells: u32) {
    let last = DRAINAGE_STEP_HIST.len() - 1;
    let bucket = usize::try_from(cells / DRAINAGE_HIST_BUCKET_CELLS).map_or(last, |b| b.min(last));
    if let Some(slot) = DRAINAGE_STEP_HIST.get(bucket) {
        slot.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}
fn reset_drainage_step_histogram() {
    for slot in &DRAINAGE_STEP_HIST {
        slot.store(0, std::sync::atomic::Ordering::Relaxed);
    }
    for slot in &DRAINAGE_STEP_US_HIST {
        slot.store(0, std::sync::atomic::Ordering::Relaxed);
    }
}
/// Power-of-two buckets of the cellular world step's wall time in microseconds while a
/// drainage budget is active: bucket `b` holds steps under `2^b` us (the last is open).
/// Measurement only: nothing in the simulation reads it, so replay stays clock-free.
static DRAINAGE_STEP_US_HIST: [std::sync::atomic::AtomicU64; 20] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 20];
/// Records one fixed step's cellular update time; a no-op on the legacy unbudgeted path.
pub fn note_drainage_step_us(us: u64) {
    if cellular_drainage_budget() == 0 {
        return;
    }
    let last = DRAINAGE_STEP_US_HIST.len() - 1;
    let bucket = usize::try_from(u64::BITS - us.leading_zeros()).map_or(last, |b| b.min(last));
    if let Some(slot) = DRAINAGE_STEP_US_HIST.get(bucket) {
        slot.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}
/// `(timed budgeted steps, p95 step time in us as the bucket's upper edge)` since the budget
/// or step quota was last set; `(0, 0)` while no budgeted step was timed.
pub fn drainage_step_us_p95() -> (u64, u64) {
    let counts: Vec<u64> = DRAINAGE_STEP_US_HIST
        .iter()
        .map(|v| v.load(std::sync::atomic::Ordering::Relaxed))
        .collect();
    let total: u64 = counts.iter().sum();
    if total == 0 {
        return (0, 0);
    }
    let need = total.saturating_mul(95).div_ceil(100);
    let mut seen = 0u64;
    for (b, count) in counts.into_iter().enumerate() {
        seen = seen.saturating_add(count);
        if seen >= need {
            return (total, 1u64.checked_shl(u32::try_from(b).unwrap_or(63)).unwrap_or(u64::MAX));
        }
    }
    (total, u64::MAX)
}
/// `(closed budgeted steps, p95 admitted cells per step as the bucket's upper edge)` since the
/// budget or step quota was last set. A step closes when the next budgeted step opens, so the
/// newest step is not counted yet. With the 256-cell quota on, p95 never exceeds 256.
pub fn drainage_step_cells_p95() -> (u64, u32) {
    let counts: Vec<u64> = DRAINAGE_STEP_HIST
        .iter()
        .map(|v| v.load(std::sync::atomic::Ordering::Relaxed))
        .collect();
    let total: u64 = counts.iter().sum();
    if total == 0 {
        return (0, 0);
    }
    let need = total.saturating_mul(95).div_ceil(100);
    let mut seen = 0u64;
    let mut edge = 0u32;
    for count in counts {
        seen = seen.saturating_add(count);
        edge = edge.saturating_add(DRAINAGE_HIST_BUCKET_CELLS);
        if seen >= need {
            break;
        }
    }
    let cap = cellular_drainage_budget();
    (total, if cap > 0 { edge.min(cap) } else { edge })
}
/// Sorts one chunk's wake batch by `(y, x, z)` when the step quota is on; a no-op otherwise,
/// so the default path keeps the activity queue's order. Any active granular cap (CLI flag,
/// `granular_cell_quota` preference or the `fixed_sand_quota` world system) also sorts, so
/// grains deferred by the per-tick quota drain in coordinate order on the next step.
pub fn order_drainage_wake_batch(batch: &mut [IVec3]) {
    if drainage_step_quota_flag() || granular_effective_quota() > 0 {
        batch.sort_unstable_by_key(|p| (p.y, p.x, p.z));
    }
}
/// Drainage cells deferred by the rotating fluid quota window since startup.
static FLUID_ROTATED_DEFERRED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub fn fluid_rotated_deferred() -> u64 {
    FLUID_ROTATED_DEFERRED.load(std::sync::atomic::Ordering::Relaxed)
}
/// Fixed ticks whose water pass stopped on the 2048-cell fluid quota (reset with the toggle).
static FLUID_CAPPED_TICKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Peak water cells stepped in one quota-active tick (reset with the toggle); never above 2048.
static FLUID_QUOTA_PEAK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Records one quota-active tick: `cells` stepped, `capped` when the 2048 cap stopped it.
pub fn note_fluid_quota_tick(cells: usize, capped: bool) {
    use std::sync::atomic::Ordering::Relaxed;
    FLUID_QUOTA_PEAK.fetch_max(cells as u64, Relaxed);
    if capped {
        FLUID_CAPPED_TICKS.fetch_add(1, Relaxed);
    }
}
/// `(capped ticks, peak cells in one quota-active tick)` since the toggle was last set.
pub fn fluid_quota_tick_report() -> (u64, u64) {
    use std::sync::atomic::Ordering::Relaxed;
    (FLUID_CAPPED_TICKS.load(Relaxed), FLUID_QUOTA_PEAK.load(Relaxed))
}
/// Grouped catch-up frame cost, report only (never feeds a decision), split by whether
/// the fluid quota capped that frame: `[frames, total us, peak us, ticks]` per side.
static GROUPED_COST: [[std::sync::atomic::AtomicU64; 4]; 2] = [
    [const { std::sync::atomic::AtomicU64::new(0) }; 4],
    [const { std::sync::atomic::AtomicU64::new(0) }; 4],
];
/// Records one frame that grouped more than one catch-up step.
pub fn note_grouped_frame_cost(started: std::time::Instant, ticks: u32, quota_on: bool) {
    use std::sync::atomic::Ordering::Relaxed;
    let us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    let [frames, total, peak, steps] = &GROUPED_COST[usize::from(quota_on)];
    frames.fetch_add(1, Relaxed);
    total.fetch_add(us, Relaxed);
    peak.fetch_max(us, Relaxed);
    steps.fetch_add(u64::from(ticks), Relaxed);
}
/// `[frames, total us, peak us, ticks]` for grouped frames with the quota off (`[0]`) and on (`[1]`),
/// since startup; not reset by the toggle, so one session can compare both sides.
pub fn grouped_frame_cost_report() -> [[u64; 4]; 2] {
    use std::sync::atomic::Ordering::Relaxed;
    GROUPED_COST.each_ref().map(|side| side.each_ref().map(|v| v.load(Relaxed)))
}
/// Drained water cells stepped in the most recent budget-active tick.
pub fn drainage_cells_last_tick() -> u32 {
    DRAINAGE_USED.load(std::sync::atomic::Ordering::Relaxed)
}
/// Drained water cells deferred (re-woken, untouched) in the most recent budget-active tick.
pub fn drainage_cells_deferred() -> u32 {
    DRAINAGE_DEFERRED.load(std::sync::atomic::Ordering::Relaxed)
}

/// Deferral moves no volume: the cell is re-woken intact and resumes next step,
/// in the activity queue's deterministic order, so replay and conservation hold.
/// Under the `cellular_drainage_quota_enabled` system (no explicit budget), cells within
/// `DRAINAGE_NEAR_M` of the player skip the round-robin window and may use the whole budget;
/// other cells always rotate through the tick-seeded window and stop at three quarters.
fn drainage_over_budget(world: &World, p: IVec3, body: (Vec3, Vec3)) -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    let tick = world.activity.tick;
    if cellular_outer_quota_flag() && explicit_drainage_budget() == 0 && !drainage_step_quota_flag() {
        return outer_quota_defers(world, p, body, tick);
    }
    let limit = cellular_drainage_budget();
    if limit == 0 {
        return false;
    }
    // `--cellular-outer-quota` with an explicit budget or `--drainage-step-quota`: inner
    // (<= 64 m) cells skip that budget and do not use its slots (flag off: unchanged).
    if cellular_outer_quota_flag() && drainage_near_player(world, p, body) {
        OUTER_INNER_BUDGET_BYPASS.fetch_add(1, Relaxed);
        return false;
    }
    drainage_begin_tick(tick);
    let index = DRAINAGE_SEEN.fetch_add(1, Relaxed);
    let rotates = fluid_quota_rotates();
    let system = drainage_quota_system()
        && explicit_drainage_budget() == 0
        && !drainage_step_quota_flag();
    let near = system && drainage_near_player(world, p, body);
    let in_window = near
        || !(DRAINAGE_ROUND_ROBIN.load(Relaxed) || rotates || system)
        || drainage_window_admits(index, tick, limit, DRAINAGE_RING.load(Relaxed));
    let cap = if system && !near {
        limit / DRAINAGE_FAR_SHARE_DEN * DRAINAGE_FAR_SHARE_NUM
    } else {
        limit
    };
    if DRAINAGE_USED.load(Relaxed) >= cap || !in_window {
        if rotates {
            FLUID_ROTATED_DEFERRED.fetch_add(1, Relaxed);
        }
        DRAINAGE_DEFERRED.fetch_add(1, Relaxed);
        DRAINAGE_DEFERRED_TOTAL.fetch_add(1, Relaxed);
        return true;
    }
    DRAINAGE_ADMITTED_TOTAL.fetch_add(1, Relaxed);
    if near {
        DRAINAGE_NEAR_ADMITTED.fetch_add(1, Relaxed);
    }
    let used = DRAINAGE_USED.fetch_add(1, Relaxed).saturating_add(1);
    DRAINAGE_PEAK.fetch_max(used, Relaxed);
    false
}

/// CLI flag `--cellular-outer-quota` (default off = the unbounded legacy pass, read once):
/// water within `DRAINAGE_NEAR_M` of the player always steps; farther cells share at most
/// `CELLULAR_OUTER_CELLS` per fixed tick through a tick-seeded round-robin window, and the
/// rest are re-woken intact for the next tick (no volume moves, no wall clock).
pub fn cellular_outer_quota_flag() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    match OUTER_QUOTA_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => *ON.get_or_init(|| std::env::args().any(|a| a == "--cellular-outer-quota")),
    }
}
/// Live override of `--cellular-outer-quota`: 0 = command line, 1 = off, 2 = on.
static OUTER_QUOTA_OVERRIDE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Overrides the command-line value for later fixed ticks (engine op `granular_quota`).
pub fn set_cellular_outer_quota(on: bool) {
    OUTER_QUOTA_OVERRIDE.store(if on { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
}
/// Outer-ring (> 64 m) water cells stepped per fixed tick under `--cellular-outer-quota`.
pub const CELLULAR_OUTER_CELLS: u32 = 256;
/// Outer-ring counters: `[tick, seen this tick, stepped this tick, seen last tick]`.
static OUTER_STATE: [std::sync::atomic::AtomicU64; 4] = [
    std::sync::atomic::AtomicU64::new(u64::MAX),
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
];
/// Outer-ring cells deferred since startup under `--cellular-outer-quota` (report only).
static OUTER_DEFERRED_TOTAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// `--cellular-outer-quota` admission: inner cells never defer; outer cells defer once
/// the tick's outer quota is spent or they fall outside this tick's rotating window.
fn outer_quota_defers(world: &World, p: IVec3, body: (Vec3, Vec3), tick: u64) -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    let [_, seen, used, ring] = &OUTER_STATE;
    drainage_begin_tick(tick);
    let [inner_now, _, outer_peak] = &OUTER_LIVE;
    outer_begin_tick(tick);
    let inner = drainage_near_player(world, p, body);
    OUTER_INNER_CELL.with(|cell| cell.set(inner.then_some(p)));
    if inner {
        inner_now.fetch_add(1, Relaxed);
        DRAINAGE_NEAR_ADMITTED.fetch_add(1, Relaxed);
        DRAINAGE_ADMITTED_TOTAL.fetch_add(1, Relaxed);
        let stepped = DRAINAGE_USED.fetch_add(1, Relaxed).saturating_add(1);
        DRAINAGE_PEAK.fetch_max(stepped, Relaxed);
        return false;
    }
    let index = u32::try_from(seen.fetch_add(1, Relaxed)).unwrap_or(u32::MAX);
    let last = u32::try_from(ring.load(Relaxed)).unwrap_or(u32::MAX);
    let admitted = used.load(Relaxed) < u64::from(CELLULAR_OUTER_CELLS)
        && drainage_window_admits(index, tick, CELLULAR_OUTER_CELLS, last);
    if !admitted {
        OUTER_DEFERRED_TOTAL.fetch_add(1, Relaxed);
        OUTER_TICK_DEFERRED[0].fetch_add(1, Relaxed);
        DRAINAGE_DEFERRED.fetch_add(1, Relaxed);
        DRAINAGE_DEFERRED_TOTAL.fetch_add(1, Relaxed);
        return true;
    }
    let outer_now = used.fetch_add(1, Relaxed).saturating_add(1);
    outer_peak.fetch_max(outer_now, Relaxed);
    DRAINAGE_ADMITTED_TOTAL.fetch_add(1, Relaxed);
    let stepped = DRAINAGE_USED.fetch_add(1, Relaxed).saturating_add(1);
    DRAINAGE_PEAK.fetch_max(stepped, Relaxed);
    false
}
/// Opens outer-ring tick `tick` once: last tick's seen count becomes the round-robin
/// ring and the per-tick inner/deferred counters roll to their last-tick slots.
/// Depends only on the fixed tick number, so replay rolls at the same points.
fn outer_begin_tick(tick: u64) {
    use std::sync::atomic::Ordering::Relaxed;
    let [open, seen, used, ring] = &OUTER_STATE;
    if open.swap(tick, Relaxed) != tick {
        let [inner_now, inner_last, _] = &OUTER_LIVE;
        ring.store(seen.swap(0, Relaxed), Relaxed);
        used.store(0, Relaxed);
        inner_last.store(inner_now.swap(0, Relaxed), Relaxed);
        let [now, last] = &OUTER_TICK_DEFERRED;
        last.store(now.swap(0, Relaxed), Relaxed);
    }
}
thread_local! {
    /// The cell `outer_quota_defers` last admitted as inner on this thread (None when outer).
    static OUTER_INNER_CELL: std::cell::Cell<Option<IVec3>> = const { std::cell::Cell::new(None) };
}
/// Water transfers that skipped the per-transfer quota because they touch an inner cell.
static OUTER_INNER_TRANSFER_BYPASS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Whether a transfer `from -> to` touches the inner cell being stepped while
/// `--cellular-outer-quota` and a transfer quota are both on (flag off: always false).
fn outer_inner_transfer(from: IVec3, to: IVec3) -> bool {
    if water_transfer_quota() == 0 || !cellular_outer_quota_flag() {
        return false;
    }
    let inner = OUTER_INNER_CELL.with(|cell| cell.get()).is_some_and(|p| p == from || p == to);
    if inner {
        OUTER_INNER_TRANSFER_BYPASS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    inner
}
/// Inner-cell water transfers that skipped the transfer quota since startup (report only).
pub fn cellular_outer_inner_bypass() -> u64 {
    OUTER_INNER_TRANSFER_BYPASS.load(std::sync::atomic::Ordering::Relaxed)
}
/// Inner cells that skipped an explicit drainage budget or `--drainage-step-quota`
/// under `--cellular-outer-quota` since startup (report only).
static OUTER_INNER_BUDGET_BYPASS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Read side of `OUTER_INNER_BUDGET_BYPASS`.
pub fn cellular_outer_inner_budget_bypass() -> u64 {
    OUTER_INNER_BUDGET_BYPASS.load(std::sync::atomic::Ordering::Relaxed)
}
/// Outer-ring deferrals the cell scheduler did not charge to the step's cell allowance
/// under `--cellular-outer-quota` since startup (report only).
static OUTER_BUDGET_REFUNDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Before a cell step: `Some(outer deferred so far)` while `--cellular-outer-quota` is on,
/// else None (legacy path: the scheduler charges every cell as before).
pub fn cellular_outer_deferred_mark() -> Option<u64> {
    cellular_outer_quota_flag().then(|| OUTER_DEFERRED_TOTAL.load(std::sync::atomic::Ordering::Relaxed))
}
/// After a cell step: true when that step was an outer-quota deferral (no volume moved,
/// cell re-woken), so a far backlog cannot use up the allowance before inner (<= 64 m) cells.
pub fn cellular_outer_deferred_refund(mark: Option<u64>) -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    let refund = mark.is_some_and(|m| OUTER_DEFERRED_TOTAL.load(Relaxed) > m);
    if refund {
        OUTER_BUDGET_REFUNDS.fetch_add(1, Relaxed);
    }
    refund
}
/// Read side of `OUTER_BUDGET_REFUNDS`.
pub fn cellular_outer_budget_refunds() -> u64 {
    OUTER_BUDGET_REFUNDS.load(std::sync::atomic::Ordering::Relaxed)
}
/// Outer-ring cells deferred `[this tick, last closed tick]` under `--cellular-outer-quota`.
static OUTER_TICK_DEFERRED: [std::sync::atomic::AtomicU64; 2] = [
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
];
/// `(outer deferred this tick, outer deferred last closed tick)`; report only.
pub fn cellular_outer_quota_deferred_tick() -> (u64, u64) {
    use std::sync::atomic::Ordering::Relaxed;
    let [now, last] = &OUTER_TICK_DEFERRED;
    (now.load(Relaxed), last.load(Relaxed))
}
/// Inner-ring and peak counters under `--cellular-outer-quota` (report only):
/// `[inner stepped this tick, inner stepped last tick, max outer stepped in any tick]`.
static OUTER_LIVE: [std::sync::atomic::AtomicU64; 3] = [
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
];
/// `(inner stepped this tick, inner stepped last tick, outer peak per tick since startup)`;
/// the peak never exceeds `CELLULAR_OUTER_CELLS` while the flag is on. Report only.
/// The fourth value is `OUTER_COST` (fluid pass cost with the flag off / on, since startup).
pub fn cellular_outer_quota_live() -> (u64, u64, u64, [[u64; 4]; 2]) {
    use std::sync::atomic::Ordering::Relaxed;
    let [now, last, peak] = &OUTER_LIVE;
    let cost = OUTER_COST.each_ref().map(|side| side.each_ref().map(|v| v.load(Relaxed)));
    (now.load(Relaxed), last.load(Relaxed), peak.load(Relaxed), cost)
}
/// `--cellular-outer-quota` live counters (report only):
/// `(on, outer cells seen last tick, outer cells stepped this tick, outer deferred since startup)`.
pub fn cellular_outer_quota_report() -> (bool, u64, u64, u64) {
    use std::sync::atomic::Ordering::Relaxed;
    let [_, _, used, ring] = &OUTER_STATE;
    (cellular_outer_quota_flag(), ring.load(Relaxed), used.load(Relaxed), OUTER_DEFERRED_TOTAL.load(Relaxed))
}
/// Report only (never read by the simulation): replays a seeded backlog (three ticks of
/// 900 hashed cells, a quarter within `DRAINAGE_NEAR_M`) through the `outer_quota_defers`
/// rule: inner cells always step, outer cells pass the tick-rotated window and stop at
/// `CELLULAR_OUTER_CELLS`. Returns (cells, ticks to drain, max outer stepped per tick,
/// max inner wait in ticks, max outer wait in ticks, repeat same). No chunks, no clock.
pub fn cellular_outer_quota_check(seed: u32) -> (u32, u32, u32, u32, u32, bool) {
    let limit = CELLULAR_OUTER_CELLS;
    let run = || {
        // (cell id, inner, tick queued)
        let mut pending: Vec<(u32, bool, u32)> = Vec::new();
        let mut trace: Vec<Vec<u32>> = Vec::new();
        let (mut cells, mut outer_peak, mut inner_wait, mut outer_wait) = (0u32, 0u32, 0u32, 0u32);
        let mut ring = 0u32;
        let mut tick = 0u32;
        // Bounded: ~2000 outer cells at 256 per tick drain in about eight ticks; 256 is a hard stop.
        while tick < 256 {
            if tick < 3 {
                for i in 0..900i32 {
                    let h = seeded_chunk_hash(seed, IVec3::new(i, i32::try_from(tick).unwrap_or(0), 17));
                    pending.push((cells, h & 3 == 0, tick));
                    cells += 1;
                }
            }
            let (mut seen, mut used) = (0u32, 0u32);
            let mut admitted = Vec::new();
            pending.retain(|&(id, inner, queued)| {
                let wait = tick - queued;
                if inner {
                    inner_wait = inner_wait.max(wait);
                    admitted.push(id);
                    return false;
                }
                let index = seen;
                seen += 1;
                if used >= limit || !drainage_window_admits(index, u64::from(tick), limit, ring) {
                    return true;
                }
                used += 1;
                outer_wait = outer_wait.max(wait);
                admitted.push(id);
                false
            });
            ring = seen;
            outer_peak = outer_peak.max(used);
            trace.push(admitted);
            tick += 1;
            if pending.is_empty() && tick >= 3 {
                break;
            }
        }
        (cells, outer_peak, inner_wait, outer_wait, trace)
    };
    let (cells, outer_peak, inner_wait, outer_wait, one) = run();
    let (.., again) = run();
    let ticks = u32::try_from(one.len()).unwrap_or(u32::MAX);
    (cells, ticks, outer_peak, inner_wait, outer_wait, one == again)
}

/// Opens per-tick drainage counters the first time `tick` is seen; returns whether it was new.
fn drainage_begin_tick(tick: u64) -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    if DRAINAGE_TICK.swap(tick, Relaxed) == tick {
        return false;
    }
    let used = DRAINAGE_USED.load(Relaxed);
    if DRAINAGE_BUDGET_STEPS.load(Relaxed) > 0 {
        note_drainage_step_cells(used);
    }
    let deferred = DRAINAGE_DEFERRED.load(Relaxed);
    drainage_window_fold(tick, used, deferred);
    let ring = used.saturating_add(deferred);
    DRAINAGE_RING.store(ring, Relaxed);
    DRAINAGE_SEEN.store(0, Relaxed);
    DRAINAGE_USED.store(0, Relaxed);
    DRAINAGE_DEFERRED.store(0, Relaxed);
    DRAINAGE_BUDGET_STEPS.fetch_add(1, Relaxed);
    true
}

/// Fixed steps per drainage work window (1 s at 120 Hz); tick-counted, no wall clock.
pub const DRAINAGE_WORK_WINDOW_TICKS: u64 = 120;
/// First tick of the open drainage work window.
static DRAINAGE_WIN_START: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Open window: most cells stepped / most cells deferred in one tick.
static DRAINAGE_WIN_STEPPED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static DRAINAGE_WIN_BACKLOG: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Last closed window's peaks, published for the tick caller.
static DRAINAGE_WIN_LAST_STEPPED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static DRAINAGE_WIN_LAST_BACKLOG: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Folds the finished tick's stepped / deferred counts into the open window and closes the
/// window every `DRAINAGE_WORK_WINDOW_TICKS` ticks (report only; never changes admission).
fn drainage_window_fold(tick: u64, stepped: u32, deferred: u32) {
    use std::sync::atomic::Ordering::Relaxed;
    DRAINAGE_WIN_STEPPED.fetch_max(stepped, Relaxed);
    DRAINAGE_WIN_BACKLOG.fetch_max(deferred, Relaxed);
    let start = DRAINAGE_WIN_START.load(Relaxed);
    if tick < start || tick - start >= DRAINAGE_WORK_WINDOW_TICKS {
        DRAINAGE_WIN_LAST_STEPPED.store(DRAINAGE_WIN_STEPPED.swap(0, Relaxed), Relaxed);
        DRAINAGE_WIN_LAST_BACKLOG.store(DRAINAGE_WIN_BACKLOG.swap(0, Relaxed), Relaxed);
        DRAINAGE_WIN_START.store(tick, Relaxed);
    }
}

/// `(window ticks, max cells stepped in one tick, max deferred backlog in one tick)` over the
/// last closed `DRAINAGE_WORK_WINDOW_TICKS` window: the max-tick drainage work for the tick caller.
pub fn drainage_window_work() -> (u64, u32, u32) {
    use std::sync::atomic::Ordering::Relaxed;
    (
        DRAINAGE_WORK_WINDOW_TICKS,
        DRAINAGE_WIN_LAST_STEPPED.load(Relaxed),
        DRAINAGE_WIN_LAST_BACKLOG.load(Relaxed),
    )
}

/// Live drainage window, totals and step histogram, saved before a synthetic probe run and
/// put back after it so the probe leaves the live quota counters as they were.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct DrainageLiveSnapshot {
    wide: [u64; 9],
    narrow: [u32; 9],
    hist: [u64; 16],
}
impl DrainageLiveSnapshot {
    fn wide_cells() -> [&'static std::sync::atomic::AtomicU64; 9] {
        [
            &DRAINAGE_TICK,
            &DRAINAGE_ADMITTED_TOTAL,
            &DRAINAGE_DEFERRED_TOTAL,
            &DRAINAGE_BUDGET_STEPS,
            &DRAINAGE_IDLE_STEPS,
            &DRAINAGE_FEED_DEFERRED_TOTAL,
            &DRAINAGE_LEGACY_DEFERRED_TOTAL,
            &FLUID_ROTATED_DEFERRED,
            &DRAINAGE_WIN_START,
        ]
    }
    fn narrow_cells() -> [&'static std::sync::atomic::AtomicU32; 9] {
        [
            &DRAINAGE_USED,
            &DRAINAGE_DEFERRED,
            &DRAINAGE_SEEN,
            &DRAINAGE_RING,
            &DRAINAGE_PEAK,
            &DRAINAGE_WIN_STEPPED,
            &DRAINAGE_WIN_BACKLOG,
            &DRAINAGE_WIN_LAST_STEPPED,
            &DRAINAGE_WIN_LAST_BACKLOG,
        ]
    }
    fn take() -> Self {
        use std::sync::atomic::Ordering::Relaxed;
        Self {
            wide: Self::wide_cells().map(|c| c.load(Relaxed)),
            narrow: Self::narrow_cells().map(|c| c.load(Relaxed)),
            hist: DRAINAGE_STEP_HIST.each_ref().map(|c| c.load(Relaxed)),
        }
    }
    fn restore(&self) {
        use std::sync::atomic::Ordering::Relaxed;
        for (c, v) in Self::wide_cells().iter().zip(self.wide) {
            c.store(v, Relaxed);
        }
        for (c, v) in Self::narrow_cells().iter().zip(self.narrow) {
            c.store(v, Relaxed);
        }
        for (c, v) in DRAINAGE_STEP_HIST.iter().zip(self.hist) {
            c.store(v, Relaxed);
        }
    }
}

/// Clears the per-tick drainage window so a synthetic probe run starts from an empty ring
/// regardless of live state (repeat runs then match). Totals are left as they are.
fn drainage_probe_reset() {
    use std::sync::atomic::Ordering::Relaxed;
    DRAINAGE_TICK.store(u64::MAX, Relaxed);
    DRAINAGE_RING.store(0, Relaxed);
    DRAINAGE_SEEN.store(0, Relaxed);
    DRAINAGE_USED.store(0, Relaxed);
    DRAINAGE_DEFERRED.store(0, Relaxed);
}

/// Called once per fixed step after the world simulation: a cellular tick with no
/// drainage candidates still closes, so last-tick counters do not go stale, the
/// round-robin ring empties, and idle ticks count toward `budget * steps`.
/// No-op while the budget is 0 (legacy path).
pub fn drainage_settle_step(tick: u64) {
    // `--cellular-outer-quota` closes its own tick too, so idle ticks do not leave
    // last-tick outer counters stale (the flag defaults off: no change to the legacy path).
    if cellular_outer_quota_flag() {
        outer_begin_tick(tick);
    }
    if cellular_drainage_budget() == 0 {
        return;
    }
    if drainage_begin_tick(tick) {
        DRAINAGE_IDLE_STEPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}
/// Cellular ticks closed by `drainage_settle_step` with no drainage candidate since the budget was last set.
pub fn drainage_idle_steps() -> u64 {
    DRAINAGE_IDLE_STEPS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Toggles the round-robin drainage window (only matters while a budget is set).
pub fn set_drainage_round_robin(on: bool) {
    DRAINAGE_ROUND_ROBIN.store(on, std::sync::atomic::Ordering::Relaxed);
}
/// Whether the round-robin drainage window is on.
pub fn drainage_round_robin() -> bool {
    DRAINAGE_ROUND_ROBIN.load(std::sync::atomic::Ordering::Relaxed)
}

/// Admits the `index`-th drainage candidate of this tick when it falls in the window
/// `[cursor, cursor + limit)` over last tick's candidate count `ring`, with
/// `cursor = tick * limit mod ring`. The cursor depends only on the tick and the
/// previous tick's count, so replay picks the same cells and every cell gets a turn
/// within `ceil(ring / limit)` steps instead of the queue tail starving.
/// Candidates beyond last tick's count take any budget left.
fn drainage_window_admits(index: u32, tick: u64, limit: u32, ring: u32) -> bool {
    if ring <= limit || index >= ring {
        return true;
    }
    let ring = u64::from(ring);
    let cursor = (tick % ring) * u64::from(limit) % ring;
    (u64::from(index) + ring - cursor) % ring < u64::from(limit)
}

fn transfer(
    sources: &mut Residency,
    world: &mut World,
    from: IVec3,
    to: IVec3,
    max: u8,
    visited: &mut HashSet<IVec3, impl std::hash::BuildHasher>,
) -> usize {
    let Some((B::Water, source)) = sources.read(world, from) else {
        world.activity.wake(from);
        return 0;
    };
    let Some((target_block, target)) = sources.read(world, to) else {
        world.activity.wake(from);
        return 0;
    };
    let moved = source.min(8 - target).min(max);
    commit_transfer(
        sources,
        world,
        from,
        to,
        source,
        target_block,
        target,
        moved,
        visited,
    )
}

// A bounded hydraulic connection search lets a submerged outlet push water
// upward below the source column's free surface. No mass is created, no solid
// is crossed, and unavailable source data postpones the rule.
fn pressure_outlet(
    sources: &mut Residency,
    world: &mut World,
    p: IVec3,
    resting_head: i64,
) -> Option<(IVec3, IVec3, u64)> {
    let owner = chunk_coord_from_world_block(p);
    let mut surface = p;
    let exact = crate::world::environment::State::enabled(world.generator_version);
    let volume = if exact { world.environment.quantum() as i64 * 8 } else { 8 };
    let read = |sources: &Residency, world: &World, q| {
        if exact {
            sources.water_cell(world, q).map(|(id, fill)| (id, fill as i64))
        } else {
            sources.read(world, q).map(|(id, fill)| (id, i64::from(fill)))
        }
    };
    let mut head = i64::from(p.y) * volume;
    for rise in 1..=9 {
        let q = p + IVec3::Y * rise;
        if !sources.request_for(world, chunk_coord_from_world_block(q), owner) {
            world.activity.wake(p);
            return None;
        }
        match read(sources, world, q)? {
            (B::Water, fill) => {
                if rise > 8 {
                    return None;
                }
                surface = q;
                head = i64::from(q.y) * volume + fill;
            }
            _ => break,
        }
    }
    if surface == p {
        return None;
    }
    if fast_pressure_head_enabled() {
        let mut enclosed = true;
        for d in HORIZONTAL {
            let sq = surface + d;
            if !sources.request_for(world, chunk_coord_from_world_block(sq), owner) {
                world.activity.wake(p);
                return None;
            }
            if !matches!(read(sources, world, sq), Some((B::Water, fill)) if fill == volume) {
                enclosed = false;
                break;
            }
            let pq = p + d;
            if !sources.request_for(world, chunk_coord_from_world_block(pq), owner) {
                world.activity.wake(p);
                return None;
            }
            match read(sources, world, pq) {
                Some((B::Water, fill)) if fill == volume => {}
                Some((id, _)) if id.is_solid() && id.is_opaque() => {}
                _ => {
                    enclosed = false;
                    break;
                }
            }
        }
        if enclosed {
            FAST_PRESSURE_HEAD_SKIPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return None;
        }
    }
    FAST_PRESSURE_HEAD_BFS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut queue = [IVec3::ZERO; 48];
    queue[0] = p;
    let (mut cursor, mut len) = (0, 1);
    while cursor < len {
        let from = queue[cursor];
        cursor += 1;
        for d in [
            IVec3::NEG_Y,
            IVec3::X,
            IVec3::Z,
            IVec3::NEG_X,
            IVec3::NEG_Z,
            IVec3::Y,
        ] {
            let q = from + d;
            let base = i64::from(q.y) * volume;
            if base >= head
                || (q - p).abs().max_element() > 8
                || queue[..len].contains(&q)
                || !allowed(world, q)
            {
                continue;
            }
            if !sources.request_for(world, chunk_coord_from_world_block(q), owner) {
                world.activity.wake(p);
                return None;
            }
            let (id, fill) = read(sources, world, q)?;
            if !matches!(id, B::Air | B::Water) {
                continue;
            }
            let difference = head - (base + fill);
            if fill < volume && difference > resting_head {
                return Some((surface, q, difference as u64));
            }
            // Only filled water transmits pressure. Never jump an air gap.
            if id == B::Water && fill == volume && len < queue.len() {
                queue[len] = q;
                len += 1;
            }
        }
    }
    None
}
pub(super) fn step(
    sources: &mut Residency,
    world: &mut World,
    p: IVec3,
    body: (Vec3, Vec3),
    visited: &mut HashSet<IVec3, impl std::hash::BuildHasher>,
    blocks: &mut HashSet<IVec3>,
    chunks: &mut HashSet<IVec3>,
) -> usize {
    if !allowed(world, p) {
        return 0;
    }
    let Some((b, source_volume)) = sources.read(world, p) else {
        world.activity.wake(p);
        return 0;
    };
    // 3D Noita-style multi-liquid interaction, alloying, and density stratification.
    // Never hijack steady lake/river surface water (doing so wakes entire water bodies into
    // unbudgeted cascades and floating walls), and respect the per-step drainage budget for water.
    let steady_water = b == B::Water && world.is_steady_surface_water(p);
    if !steady_water && (b.is_liquid() || b == B::Steam) && super::noita_liquids::enabled() {
        if b == B::Water && drainage_over_budget(world, p, body) {
            world.activity.wake(p);
            return 0;
        }
        if let Some(handled) = super::noita_liquids::step_reactive_liquid(
            sources, world, p, b, visited, blocks, chunks,
        ) {
            return handled;
        }
    }
    if steady_water {
        return if crate::world::environment::State::enabled(world.generator_version) {
            // Steady river-feed cells share the drainage budget; a deferred cell
            // moves no volume and resumes next step (budget 0 = legacy path).
            if tiered_fluid_deferred(world, p, body) {
                world.activity.wake(p);
                return 0;
            }
            if drainage_over_budget(world, p, body) {
                DRAINAGE_FEED_DEFERRED_TOTAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                world.activity.wake(p);
                return 0;
            }
            drainage::river_feed(sources, world, p, visited, blocks, chunks)
        } else {
            0
        };
    }
    if b == B::SulfuricAcid {
        return super::thermal::step_acid(sources, world, p, visited, blocks, chunks);
    }
    if b == B::RigidCore {
        super::rigid::capture(sources, world, p);
        return 0;
    }
    if super::rigid::fragment_material(b) {
        super::rigid::after_edit(sources, world, p);
        super::rigid::capture(sources, world, p);
        // Construction still participates in heat and combustion below.
    }
    if super::thermal::active(b)
        || world
            .sandbox
            .cells
            .contains_key(&crate::simulation::sandbox::key(p))
    {
        let count = super::thermal::step(sources, world, p, visited, blocks, chunks);
        if super::thermal::active(b) || sources.read(world, p).is_none_or(|(id, _)| id != b) {
            return count;
        }
    }
    if !matches!(b, B::Water | B::Sand | B::Gravel | B::Ash | B::Fallout) {
        return 0;
    }
    let down = p - IVec3::Y;
    let cfg = world.sample_config();
    if down.y < cfg.min_world_y() {
        return 0;
    }
    if b == B::Water && crate::world::environment::State::enabled(world.generator_version) {
        if tiered_fluid_deferred(world, p, body) {
            world.activity.wake(p);
            return 0;
        }
        if drainage_over_budget(world, p, body) {
            world.activity.wake(p);
            return 0;
        }
        if drainage_film_settle_flag() {
            film_settle_note(world.activity.tick, world.activity.water_stats.moved_ul, chunks.len());
            film_debt_settle_flush(world.activity.tick, blocks, chunks);
        }
        return drainage::step(sources, world, p, body, visited, blocks, chunks);
    }
    // A rule sees a complete neighbourhood. Missing sources suspend it; they
    // are never interpreted as air or procedural replacements for saved edits.
    let positions = [
        p,
        down,
        p + IVec3::X,
        p - IVec3::X,
        p + IVec3::Z,
        p - IVec3::Z,
    ];
    let owner = chunk_coord_from_world_block(p);
    let mut requested = [owner; 6];
    let mut count = 0;
    let mut ready = true;
    for q in positions {
        let coord = chunk_coord_from_world_block(q);
        if !requested[..count].contains(&coord) {
            requested[count] = coord;
            count += 1;
            ready &= sources.request_for(world, coord, owner);
        }
    }
    if !ready {
        world.activity.wake(p);
        return 0;
    }
    // Legacy-generator water shares the drainage budget too; a deferred cell
    // moves no volume and resumes next step (budget 0 = legacy path).
    if b == B::Water && tiered_fluid_deferred(world, p, body) {
        world.activity.wake(p);
        return 0;
    }
    if b == B::Water && drainage_over_budget(world, p, body) {
        DRAINAGE_LEGACY_DEFERRED_TOTAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        world.activity.wake(p);
        return 0;
    }
    if matches!(b, B::Sand | B::Gravel | B::Ash | B::Fallout) {
        // Inside the kernel ring this grain is the kernel's (`kernel_powders` rule) and must not move twice.
        if super::kernel_field::owned(b) && world.kernel_powders.claim(p) {
            return 0;
        }
        if granular_over_quota(world.activity.tick) {
            world.activity.wake(p);
            return 0;
        }
        let Some((below, _)) = sources.read(world, down) else {
            world.activity.wake(p);
            return 0;
        };
        let mut target = None;
        // Table-driven: a powder also sinks through any lighter liquid and swaps places with it.
        let swaps_liquid = !matches!(below, B::Air | B::Water)
            && below.material().physics.matter_state == engine_content::MatterState::Liquid
            && below.material().physics.density < b.material().physics.density;
        if matches!(below, B::Air | B::Water) || swaps_liquid {
            target = Some(down);
        } else {
            if granular_slope_skip_enabled()
                && HORIZONTAL.iter().all(|&d| {
                    sources
                        .read(world, p + d)
                        .is_some_and(|(id, _)| !matches!(id, B::Air | B::Water))
                })
            {
                GRANULAR_SLOPE_SKIPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                return 0;
            }
            // All possible landing cells must be known before selecting one.
            // An unloaded neighbour is not a wall and must not bias the slope.
            for d in HORIZONTAL {
                ready &= sources.request_for(
                    world,
                    chunk_coord_from_world_block(down + d),
                    chunk_coord_from_world_block(p),
                );
            }
            if !ready {
                world.activity.wake(p);
                return 0;
            }
            let phase = (world.activity.tick as usize)
                .wrapping_add(p.x as usize)
                .wrapping_add(p.z as usize)
                % 4;
            for i in 0..4 {
                let d = HORIZONTAL[(i + phase) % 4];
                let side = p + d;
                let landing = down + d;
                let clear = |q: IVec3| {
                    sources
                        .read(world, q)
                        .is_some_and(|(id, _)| matches!(id, B::Air | B::Water))
                };
                let overlaps_player = |q: IVec3| {
                    q.as_vec3().cmplt(body.1).all() && (q.as_vec3() + Vec3::ONE).cmpgt(body.0).all()
                };
                if clear(side) && clear(landing) && allowed(world, side) {
                    if overlaps_player(side) || overlaps_player(landing) {
                        // Leaving the area is not a voxel edit, so retain the
                        // wakeup rather than sleeping behind a moving player.
                        world.activity.wake(p);
                        continue;
                    }
                    target = Some(landing);
                    break;
                }
            }
        }
        let Some(to) = target else {
            return 0;
        };
        if to.as_vec3().cmplt(body.1).all() && (to.as_vec3() + Vec3::ONE).cmpgt(body.0).all() {
            world.activity.wake(p);
            return 0;
        }
        let Some((_, displaced)) = sources.read(world, to) else {
            world.activity.wake(p);
            return 0;
        };
        if !admission(world, p, to) || !sources.prepare(world, &[p, to]) {
            world.activity.wake(p);
            return 0;
        }
        let swapped = sources.read(world, to).map(|(id, _)| id).filter(|id| {
            !matches!(id, B::Air | B::Water) && id.material().physics.matter_state == engine_content::MatterState::Liquid
        });
        world.set_many(&[(p, swapped.unwrap_or(B::Air)), (to, b)]);
        if world.get(to) != b {
            world.set(p,b);
            world.activity.wake(p);
            return 0;
        }
        if displaced > 0 && !crate::world::environment::State::enabled(world.generator_version) {
            world.set_water_volume(p, displaced);
        }
        visited.insert(to);
        return 2;
    }
    if b != B::Water {
        return 0;
    }
    let mut updates = match sources.read(world, down) {
        Some((down_block, down_volume)) => commit_transfer(
            sources,
            world,
            p,
            down,
            source_volume,
            down_block,
            down_volume,
            source_volume.min(8 - down_volume).min(8),
            visited,
        ),
        None => {
            world.activity.wake(p);
            0
        }
    };
    // Current is presentation data. It cannot move water against its head.
    world.set_water_velocity(p, world.water_velocity(p) * 0.75);
    // Decorrelate neighbouring columns. A global rotating order made entire
    // sheets prefer the same axis on each tick.
    let phase = (p.x as u32).wrapping_mul(73856093)
        ^ (p.z as u32).wrapping_mul(19349663)
        ^ world.activity.tick as u32;
    for i in 0..4 {
        let to = p + HORIZONTAL[(i + phase as usize) % 4];
        let Some((source_block, source)) = sources.read(world, p) else {
            world.activity.wake(p);
            break;
        };
        let Some((target_block, target)) = sources.read(world, to) else {
            world.activity.wake(p);
            break;
        };
        if source_block != B::Water {
            break;
        }
        let moved = source.saturating_sub(target) / 2;
        if moved > 0 {
            updates += commit_transfer(
                sources,
                world,
                p,
                to,
                source,
                target_block,
                target,
                moved,
                visited,
            );
        } else if source == 1
            && target == 0
            && sources.read(world, to).is_some_and(|(id, _)| id == B::Air)
        {
            // The final eighth-cell used to stay forever at a ledge because
            // integer equalisation rounded 1/2 to zero. Allow it to drain only
            // toward a real lower outlet; flat puddles cannot wander endlessly.
            let outlet = to - IVec3::Y;
            if !sources.request_for(
                world,
                chunk_coord_from_world_block(outlet),
                chunk_coord_from_world_block(p),
            ) {
                world.activity.wake(p);
            } else if sources
                .read(world, outlet)
                .is_some_and(|(id, amount)| id == B::Air || (id == B::Water && amount < 8))
                && allowed(world, to)
            {
                updates += transfer(sources, world, p, outlet, 1, visited);
            }
        }
    }
    if updates == 0
        && (world.activity.tick == 0
            || (world.activity.tick as usize)
                .wrapping_add(p.x as usize)
                .wrapping_add(p.z as usize).is_multiple_of(8))
        && sources
            .read(world, p)
            .is_some_and(|(id, v)| id == B::Water && v == 8)
    {
        // A still pool can contain thousands of water cells. Searching for a
        // hydraulic outlet from every one of them on every tick was the most
        // expensive part of deep-water scenes. The lookup is staggered; each
        // cell is still revisited regularly, but not eight times per second.
        if let Some((surface, outlet, head)) = pressure_outlet(sources, world, p, 1) {
            // A hydraulic connection is expensive to find, so move a useful
            // packet once found. Two units left deep outlets visibly starved;
            // four still cannot exceed the recipient's remaining capacity.
            updates += transfer(sources, world, surface, outlet, (head / 2).min(4) as u8, visited);
        }
    }
    if updates == 0 {
        world.remove_water_velocity(p);
    }
    updates
}
