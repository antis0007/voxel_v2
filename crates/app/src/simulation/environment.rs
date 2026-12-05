//! Environmental event service. Dependency loads use the existing bounded
//! residency queue; an unavailable recipient leaves its source untouched.
use super::{cellular::changed, residency::Residency};
use crate::world::{
    BlockId as B, World, chunk_coord_from_world_block as chunk,
    environment::{self as env, State},
};
use glam::IVec3;
use std::collections::HashSet;
#[cfg(test)]
mod activation_tests;
mod aggregation;
#[cfg(test)]
mod cost_tests;
#[cfg(test)]
mod interaction_tests;
mod light;
mod prune;
#[cfg(test)]
mod prune_tests;
mod roots;
mod sediment;
mod soil;
#[cfg(test)]
mod admission_tests;
#[cfg(test)]
mod tests;
const EVENTS_PER_SERVICE: usize = 512;

/// `--fixed-env-quota` (default off): each 120 Hz step services exactly up to
/// `EVENTS_PER_SERVICE` due environment events (soil and sediment cells; roots and
/// prune are already per-step counts) and ignores the shared wall-clock budget, so
/// `FrameSteps(1)` and `FrameSteps(4)` do the same work per tick.
static FIXED_ENV_QUOTA_OVERRIDE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static ENV_EVENTS_LAST_TICK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Overrides the command-line value for later steps (headless `FixedEnvQuota` step).
pub fn set_fixed_env_quota(on: bool) {
    FIXED_ENV_QUOTA_OVERRIDE.store(if on { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
}

pub fn fixed_env_quota_enabled() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    match FIXED_ENV_QUOTA_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => *FLAG.get_or_init(|| std::env::args().any(|arg| arg == "--fixed-env-quota")),
    }
}

/// `--env-sim-quota <cells>` (default 0 = off, old path): when non-zero, each
/// 120 Hz step services at most this many due soil/sediment cells (capped by
/// `EVENTS_PER_SERVICE`) in the due queue's (due, key) order, ignoring the wall
/// budget. Cells beyond 64 m of every anchor are only serviced on even fixed
/// steps; on odd steps they keep their due slot, so overflow carries to the next
/// step deterministically. `u32::MAX` = command line (parsed once).
static ENV_SIM_QUOTA_OVERRIDE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);
static ENV_SIM_QUOTA_FAR_DEFERRALS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static ENV_SIM_QUOTA_PEAK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Steps where the quota stopped servicing while a due cell still waited (carried over).
static ENV_SIM_QUOTA_CARRIES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Worst environment step cost (µs) measured while the quota was on. Report only.
static ENV_SIM_QUOTA_PEAK_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Extra far-cell holds per odd step that do not use a service slot (keeps the loop bounded).
const ENV_SIM_QUOTA_FAR_SKIP_CAP: usize = EVENTS_PER_SERVICE * 4;
/// Service slots handed back to near cells because a far cell was only held.
static ENV_SIM_QUOTA_RECLAIMED_SLOTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Report only: service slots reclaimed from odd-step far holds under the quota.
pub fn env_sim_quota_reclaimed_slots() -> u64 {
    ENV_SIM_QUOTA_RECLAIMED_SLOTS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Report only: (quota-limited steps that carried due cells over, worst step µs under the quota).
pub fn env_sim_quota_carry_stats() -> (u64, u64) {
    (
        ENV_SIM_QUOTA_CARRIES.load(std::sync::atomic::Ordering::Relaxed),
        ENV_SIM_QUOTA_PEAK_US.load(std::sync::atomic::Ordering::Relaxed),
    )
}

/// Overrides the command-line value for later steps (headless `granular_quota`).
pub fn set_env_sim_quota(cells: u32) {
    ENV_SIM_QUOTA_OVERRIDE.store(cells.min(u32::MAX - 1), std::sync::atomic::Ordering::Relaxed);
}

pub fn env_sim_quota() -> u32 {
    static FLAG: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    match ENV_SIM_QUOTA_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed) {
        u32::MAX => *FLAG.get_or_init(|| {
            let args: Vec<String> = std::env::args().collect();
            args.windows(2)
                .find(|w| w[0] == "--env-sim-quota")
                .and_then(|w| w[1].parse::<u32>().ok())
                .unwrap_or(0)
                .min(u32::MAX - 1)
        }),
        cells => cells,
    }
}

/// Report only: (far cells held to the next even step, peak cells serviced in one step under the quota).
pub fn env_sim_quota_stats() -> (u64, u32) {
    (
        ENV_SIM_QUOTA_FAR_DEFERRALS.load(std::sync::atomic::Ordering::Relaxed),
        ENV_SIM_QUOTA_PEAK.load(std::sync::atomic::Ordering::Relaxed),
    )
}

/// `--tiered-far-environment-cadence` (default off): soil cells more than 64 m
/// from every active anchor reschedule at four times their interval, aligned so
/// `(tick + cell_hash) & 3 == 0`, and integrate the longer step in one solve.
/// Cells within 64 m keep the normal cadence. 0 = command line, 1 = off, 2 = on.
static TIERED_FAR_ENV_OVERRIDE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static TIERED_FAR_ENV_RESCHEDULES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
const TIERED_NEAR_METRES: i64 = 64;

/// Overrides the command-line value for later steps (headless `granular_quota`).
pub fn set_tiered_far_environment_cadence(on: bool) {
    TIERED_FAR_ENV_OVERRIDE.store(if on { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
}

pub fn tiered_far_environment_cadence_enabled() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    match TIERED_FAR_ENV_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => *FLAG.get_or_init(|| std::env::args().any(|arg| arg == "--tiered-far-environment-cadence")),
    }
}

/// `--env-far-prune` (default off): an owner more than 64 m from every active
/// anchor whose soil water and sediment stock stay quiet for 16 consecutive
/// services is left out of the schedule (parked) instead of being held active;
/// the patch keeps its state and edits, fluid contact or the player returning
/// within 64 m reschedule it. Off keeps the existing schedule and pruning.
/// 0 = command line, 1 = off, 2 = on.
static ENV_FAR_PRUNE_OVERRIDE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static ENV_FAR_PRUNED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Report only: [near, far] scheduled owners, sampled once per 120 steps while on.
static ENV_FAR_ACTIVE: [std::sync::atomic::AtomicU64; 2] =
    [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)];

/// Overrides the command-line value for later steps.
pub fn set_env_far_prune(on: bool) {
    ENV_FAR_PRUNE_OVERRIDE.store(if on { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
}

pub fn env_far_prune_enabled() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    match ENV_FAR_PRUNE_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => *FLAG.get_or_init(|| std::env::args().any(|arg| arg == "--env-far-prune")),
    }
}

/// Report only: (near scheduled, far scheduled, owners parked in total).
pub fn env_far_prune_stats() -> (u64, u64, u64) {
    (
        ENV_FAR_ACTIVE[0].load(std::sync::atomic::Ordering::Relaxed),
        ENV_FAR_ACTIVE[1].load(std::sync::atomic::Ordering::Relaxed),
        ENV_FAR_PRUNED.load(std::sync::atomic::Ordering::Relaxed),
    )
}

/// Report only: owners parked right now, sampled each step the sweep runs.
static ENV_FAR_PARKED_NOW: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Report only: parked owners put back on the schedule after a switch-off.
static ENV_FAR_RELEASED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Report only: FNV-1a over the parked owner keys in key order, refreshed every
/// 120 fixed steps by the sweep. Equal runs with equal inputs must report equal
/// digests; 0 when nothing is parked.
static ENV_FAR_PARKED_DIGEST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Report only: deterministic digest of the parked owner set (see above).
pub fn env_far_parked_digest() -> u64 {
    ENV_FAR_PARKED_DIGEST.load(std::sync::atomic::Ordering::Relaxed)
}

/// Report only: (owners parked now, owners released after the switch went off).
pub fn env_far_parked_stats() -> (u64, u64) {
    (
        ENV_FAR_PARKED_NOW.load(std::sync::atomic::Ordering::Relaxed),
        ENV_FAR_RELEASED.load(std::sync::atomic::Ordering::Relaxed),
    )
}

/// Report only: soil reschedules that took the far quarter-cadence tier.
pub fn tiered_far_env_reschedules() -> u64 {
    TIERED_FAR_ENV_RESCHEDULES.load(std::sync::atomic::Ordering::Relaxed)
}

/// Seeded, position-only phase in 0..4 for the far tier.
fn far_phase(seed: u64, p: IVec3) -> u64 {
    let mut h = seed
        ^ (p.x as u32 as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (p.y as u32 as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ (p.z as u32 as u64).wrapping_mul(0x1656_67B1_9E37_79F9);
    h ^= h >> 33;
    h = h.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    h ^= h >> 33;
    h & 3
}

/// Far-tier due tick: four intervals, then the next tick with
/// `(due + phase) & 3 == 0`. Pure, so the schedule repeats for a seed.
fn far_due_at(now: u64, delay: u64, phase: u64) -> u64 {
    let due_at = now + delay * 4;
    due_at + ((4 - ((due_at + phase) & 3)) & 3)
}

/// Report only (never read by the simulation): far-tier schedule check over a
/// fixed 8x8 grid of cells 80 m apart, each scheduled twice from tick 1000
/// with interval 8. Returns (samples, aligned, repeat_same, phase counts,
/// cells beyond 64 m of the origin anchor). Needs no streamed chunks.
pub fn tiered_far_env_phase_check(seed: u64) -> (u32, u32, bool, [u32; 4], u32) {
    let (mut samples, mut aligned, mut repeat, mut hist, mut far) = (0u32, 0u32, true, [0u32; 4], 0u32);
    for i in 0..64i32 {
        let p = IVec3::new((i % 8 - 4) * 80, 64, (i / 8 - 4) * 80);
        let phase = far_phase(seed, p);
        let a = far_due_at(1000, 8, phase);
        let b = far_due_at(1000, 8, far_phase(seed, p));
        samples += 1;
        repeat &= a == b;
        if (a + phase) & 3 == 0 && a >= 1032 && a <= 1035 {
            aligned += 1;
        }
        if let Some(slot) = hist.get_mut(phase as usize) {
            *slot += 1;
        }
        if beyond_near_tier(p, IVec3::ZERO, None, 1) {
            far += 1;
        }
    }
    (samples, aligned, repeat, hist, far)
}

/// Report only (never read by the simulation): replays the soil reschedule rule
/// for the same 8x8 grid as `tiered_far_env_phase_check` over `ticks` fixed steps
/// (interval 8, first due 1000 + i % 8) with the tiered cadence off and twice on.
/// Returns [near cells, far cells, solves off, solves on, far solves off,
/// far solves on, due-sequence digest on (run a), digest on (run b)]. Needs no
/// streamed chunks, so a headless run can see the far-tier solve cut and repeat.
pub fn tiered_far_env_schedule_ab(seed: u64, ticks: u64) -> [u64; 8] {
    let ticks = ticks.min(120 * 600);
    let end = 1000 + ticks;
    let run = |tiered: bool| {
        let (mut solves, mut far_solves, mut digest) = (0u64, 0u64, 0xCBF2_9CE4_8422_2325u64);
        for i in 0..64i32 {
            let p = IVec3::new((i % 8 - 4) * 80, 64, (i / 8 - 4) * 80);
            let far = tiered && beyond_near_tier(p, IVec3::ZERO, None, 1);
            let phase = far_phase(seed, p);
            let mut due = 1000 + u64::from(i.unsigned_abs() % 8);
            while due < end {
                solves += 1;
                if beyond_near_tier(p, IVec3::ZERO, None, 1) {
                    far_solves += 1;
                }
                digest = (digest ^ due).wrapping_mul(0x0100_0000_01B3);
                due = if far { far_due_at(due, 8, phase) } else { due + 8 };
            }
        }
        (solves, far_solves, digest)
    };
    let near = (0..64i32)
        .filter(|i| !beyond_near_tier(IVec3::new((i % 8 - 4) * 80, 64, (i / 8 - 4) * 80), IVec3::ZERO, None, 1))
        .count() as u64;
    let (off, far_off, _) = run(false);
    let (on, far_on, digest_a) = run(true);
    let (_, _, digest_b) = run(true);
    [near, 64 - near, off, on, far_off, far_on, digest_a, digest_b]
}

/// True when `p` is beyond 64 m (horizontal and vertical, Chebyshev) of the
/// player and the optional second anchor.
/// Report only: synthetic `--env-sim-quota` schedule on a fixed 8x8 grid (24 m
/// spacing, 25 cells within 64 m) where every cell is due again one step after
/// service. Mirrors the live loop's policy: (due, key) order, `quota` cells per
/// step, odd-step far holds that keep their due slot (bounded slot reclaim).
/// Returns [peak per step, near solves, far solves, far solves on odd steps,
/// worst near wait in steps, carried steps, digest run A, digest run B].
pub fn env_sim_quota_schedule_ab(quota: u32, ticks: u64) -> [u64; 8] {
    let ticks = ticks.min(120 * 600);
    let quota = if quota == 0 { u32::MAX } else { quota };
    let cells: Vec<(IVec3, bool)> = (0..64i32)
        .map(|i| {
            let p = IVec3::new((i % 8 - 4) * 24, 64, (i / 8 - 4) * 24);
            (p, beyond_near_tier(p, IVec3::ZERO, None, 1))
        })
        .collect();
    let run = || {
        let mut due: std::collections::BTreeSet<(u64, usize)> = (0..cells.len()).map(|k| (0, k)).collect();
        let mut out = [0u64; 6];
        let mut digest = 0xCBF2_9CE4_8422_2325u64;
        for now in 0..ticks {
            let far_off_tick = now % 2 == 1;
            let (mut serviced, mut slot, mut allowance) = (0u32, 0usize, if far_off_tick { ENV_SIM_QUOTA_FAR_SKIP_CAP } else { 0 });
            let mut held = Vec::new();
            while slot < EVENTS_PER_SERVICE {
                slot += 1;
                if serviced >= quota {
                    break;
                }
                let Some(&(d, k)) = due.first().filter(|(d, _)| *d <= now) else {
                    break;
                };
                due.remove(&(d, k));
                let (_, far) = cells.get(k).copied().unwrap_or((IVec3::ZERO, false));
                if far_off_tick && far {
                    held.push((d, k));
                    if allowance > 0 {
                        allowance -= 1;
                        slot -= 1;
                    }
                    continue;
                }
                serviced += 1;
                if far {
                    out[2] += 1;
                    out[3] += u64::from(far_off_tick);
                } else {
                    out[1] += 1;
                    out[4] = out[4].max(now - d);
                }
                digest = (digest ^ (now << 8 ^ k as u64)).wrapping_mul(0x0100_0000_01B3);
                due.insert((now + 1, k));
            }
            if serviced >= quota && due.first().is_some_and(|(d, _)| *d <= now) {
                out[5] += 1;
            }
            due.extend(held);
            out[0] = out[0].max(u64::from(serviced));
        }
        (out, digest)
    };
    let (a, digest_a) = run();
    let (_, digest_b) = run();
    [a[0], a[1], a[2], a[3], a[4], a[5], digest_a, digest_b]
}

fn beyond_near_tier(p: IVec3, player: IVec3, extra: Option<IVec3>, cells_per_metre: i32) -> bool {
    let radius = TIERED_NEAR_METRES * i64::from(cells_per_metre.max(1));
    let far = |a: IVec3| {
        let d = p - a;
        i64::from(d.x).abs().max(i64::from(d.y).abs()).max(i64::from(d.z).abs()) > radius
    };
    far(player) && extra.is_none_or(far)
}

static TIERED_FAR_ENV_PULLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Due entries examined per one-second re-entry pass (bounded work).
const NEAR_REENTRY_SCAN: usize = 256;

/// Report only: far-tier events pulled back to the near cadence after an
/// anchor came within 64 m.
pub fn tiered_far_env_pulls() -> u64 {
    TIERED_FAR_ENV_PULLS.load(std::sync::atomic::Ordering::Relaxed)
}

static TIERED_FAR_ENV_CATCHUPS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Report only: near-tier soil solves under the tiered cadence that integrated
/// more than `MAX_SECONDS` of deferred far-tier time (capped at the far cap).
pub fn tiered_far_env_catchups() -> u64 {
    TIERED_FAR_ENV_CATCHUPS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Once per second under the tiered cadence: events due later than the
/// near-tier cap (only far-tier reschedules or long wakes land there) whose
/// cell is now within 64 m of an anchor are rescheduled one second ahead, so
/// a returning player never waits the far interval. The scan walks the due
/// set in order from `tick + MAX_SECONDS`, so it is deterministic and bounded.
fn pull_near_reentries(world: &mut World, player: IVec3, extra: Option<IVec3>) {
    let now = world.environment.tick;
    let from = now.saturating_add(soil::MAX_SECONDS + 1);
    let cells_per_metre = world.environment.cells_per_metre;
    let pulls: Vec<env::Key> = world
        .environment
        .due
        .range((from, (i32::MIN, i32::MIN, i32::MIN))..)
        .take(NEAR_REENTRY_SCAN)
        .filter(|(_, key)| !beyond_near_tier(env::position(*key), player, extra, cells_per_metre))
        .map(|(_, key)| *key)
        .collect();
    let due_at = now.saturating_add(1);
    for key in pulls {
        // `schedule` only moves an event earlier, never later.
        if world.environment.schedule(key, due_at) {
            TIERED_FAR_ENV_PULLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// Set once the tiered cadence has serviced an update; cleared when the
/// mode-exit drain finds no deferred backlog. Never set on the default path.
static TIERED_FAR_ENV_DRAIN_PENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static TIERED_FAR_ENV_DRAINS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Report only: events pulled forward after the tiered cadence was switched
/// off, and whether a drain is still pending.
pub fn tiered_far_env_drains() -> (u64, bool) {
    (
        TIERED_FAR_ENV_DRAINS.load(std::sync::atomic::Ordering::Relaxed),
        TIERED_FAR_ENV_DRAIN_PENDING.load(std::sync::atomic::Ordering::Relaxed),
    )
}

/// Once per second after the tiered cadence is switched off: events due later
/// than the near-tier cap (far-tier reschedules) are moved one second ahead
/// regardless of distance, so the off side of a same-session A/B is not
/// carrying the far backlog. Bounded by `NEAR_REENTRY_SCAN`; returns false
/// once nothing is left to pull.
fn drain_far_backlog(world: &mut World) -> bool {
    let now = world.environment.tick;
    let from = now.saturating_add(soil::MAX_SECONDS + 1);
    let keys: Vec<env::Key> = world
        .environment
        .due
        .range((from, (i32::MIN, i32::MIN, i32::MIN))..)
        .take(NEAR_REENTRY_SCAN)
        .map(|(_, key)| *key)
        .collect();
    let due_at = now.saturating_add(1);
    let mut moved = false;
    for key in keys {
        if world.environment.schedule(key, due_at) {
            moved = true;
            TIERED_FAR_ENV_DRAINS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    moved
}

static ENV_EVENTS_TOTAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static ENV_BUDGET_CUTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Process totals: (events serviced, updates the wall-clock budget stopped early).
/// Cuts stay 0 under `--fixed-env-quota`; a nonzero count is where grouped
/// `FrameSteps` can diverge from one step per frame.
pub fn env_quota_totals() -> (u64, u64) {
    (
        ENV_EVENTS_TOTAL.load(std::sync::atomic::Ordering::Relaxed),
        ENV_BUDGET_CUTS.load(std::sync::atomic::Ordering::Relaxed),
    )
}

static ENV_COST_LAST_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static ENV_COST_PEAK_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static ENV_COST_TOTAL_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Report only (never read by the simulation): environment update cost in
/// microseconds as (last tick, peak tick, process total), so the owner can
/// compare per-tick cost with `--fixed-env-quota` off and on.
pub fn env_step_cost_us() -> (u64, u64, u64) {
    (
        ENV_COST_LAST_US.load(std::sync::atomic::Ordering::Relaxed),
        ENV_COST_PEAK_US.load(std::sync::atomic::Ordering::Relaxed),
        ENV_COST_TOTAL_US.load(std::sync::atomic::Ordering::Relaxed),
    )
}

/// Report only: [microseconds, updates] per cadence mode, index 0 = tiered off,
/// 1 = tiered on, so one session can A/B the far tier without a restart.
static ENV_COST_BY_MODE: [[std::sync::atomic::AtomicU64; 2]; 2] = [
    [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)],
    [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)],
];
/// Report only: soil solves taken on the [near, far] tier while tiered is on.
static TIERED_SOLVES: [std::sync::atomic::AtomicU64; 2] =
    [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)];

/// Report only: ([off_us, off_updates], [on_us, on_updates]) environment cost
/// accumulated with the tiered far cadence off and on.
pub fn env_cost_by_tier_mode() -> ([u64; 2], [u64; 2]) {
    let read = |m: &[std::sync::atomic::AtomicU64; 2]| {
        [m[0].load(std::sync::atomic::Ordering::Relaxed), m[1].load(std::sync::atomic::Ordering::Relaxed)]
    };
    (read(&ENV_COST_BY_MODE[0]), read(&ENV_COST_BY_MODE[1]))
}

/// Report only: [near, far] soil solves under the tiered cadence.
pub fn tiered_far_env_solves() -> [u64; 2] {
    [
        TIERED_SOLVES[0].load(std::sync::atomic::Ordering::Relaxed),
        TIERED_SOLVES[1].load(std::sync::atomic::Ordering::Relaxed),
    ]
}

/// Report only: [microseconds, updates] per `--env-far-prune` mode, index 0 =
/// off, 1 = on, so one session can A/B parking without a restart.
static ENV_COST_BY_FAR_PRUNE: [[std::sync::atomic::AtomicU64; 2]; 2] = [
    [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)],
    [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)],
];

/// Report only: ([off_us, off_updates], [on_us, on_updates]) environment cost
/// accumulated with `--env-far-prune` off and on.
pub fn env_cost_by_far_prune_mode() -> ([u64; 2], [u64; 2]) {
    let read = |m: &[std::sync::atomic::AtomicU64; 2]| {
        [m[0].load(std::sync::atomic::Ordering::Relaxed), m[1].load(std::sync::atomic::Ordering::Relaxed)]
    };
    (read(&ENV_COST_BY_FAR_PRUNE[0]), read(&ENV_COST_BY_FAR_PRUNE[1]))
}

fn record_env_cost(started: std::time::Instant) {
    let us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    let mode = &ENV_COST_BY_MODE[usize::from(tiered_far_environment_cadence_enabled())];
    mode[0].fetch_add(us, std::sync::atomic::Ordering::Relaxed);
    mode[1].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let prune_mode = &ENV_COST_BY_FAR_PRUNE[usize::from(env_far_prune_enabled())];
    prune_mode[0].fetch_add(us, std::sync::atomic::Ordering::Relaxed);
    prune_mode[1].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    ENV_COST_LAST_US.store(us, std::sync::atomic::Ordering::Relaxed);
    ENV_COST_PEAK_US.fetch_max(us, std::sync::atomic::Ordering::Relaxed);
    ENV_COST_TOTAL_US.fetch_add(us, std::sync::atomic::Ordering::Relaxed);
}

static ENV_QUOTA_SATURATED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Report only: updates that used every `EVENTS_PER_SERVICE` slot while a due
/// event still waited (the per-tick cap, not wall time, left a backlog). Under
/// `--fixed-env-quota` this is the counterpart of budget cuts.
pub fn env_quota_saturated() -> u64 {
    ENV_QUOTA_SATURATED.load(std::sync::atomic::Ordering::Relaxed)
}

static ENV_SOURCE_DEFERRALS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Report only: due events put back because their chunk sources or sky light
/// were not ready yet. Sources load on a worker thread, so under
/// `--fixed-env-quota` this is the input still tied to wall time; a nonzero
/// count differing between `FrameSteps(1)` and `FrameSteps(4)` explains a
/// remaining divergence.
pub fn env_source_deferrals() -> u64 {
    ENV_SOURCE_DEFERRALS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Environment events serviced by the most recent update (both modes).
pub fn env_events_last_tick() -> u32 {
    ENV_EVENTS_LAST_TICK.load(std::sync::atomic::Ordering::Relaxed)
}

pub(super) fn update(
    world: &mut World,
    sources: &mut Residency,
    player: IVec3,
    extra: Option<IVec3>,
    blocks: &mut HashSet<IVec3>,
    chunks: &mut HashSet<IVec3>,
    budget: super::Budget,
) {
    if !State::enabled(world.generator_version) || world.ca_view.is_some() {
        return;
    }
    let cost_started = std::time::Instant::now();
    world.environment.fixed_steps += 1;
    world.environment.target_tick = world.environment.fixed_steps / 120;
    // One unavailable sky chunk used to stop this loop, and `tick` only moved
    // once that event finished. After a dig the overlay then sat hundreds of
    // seconds behind while every other patch waited on the same ray.
    world.environment.tick = world.environment.target_tick;
    // A bounded contact probe, independent of view direction or render LOD.
    // Ordinary edits and fluid transfers supply the rest of the frontier.
    if world.environment.fixed_steps.is_multiple_of(120) {
        world.environment.wake(player - IVec3::Y);
        if let Some(e) = extra {
            world.environment.wake(e - IVec3::Y);
        }
        if tiered_far_environment_cadence_enabled() {
            pull_near_reentries(world, player, extra);
        } else if TIERED_FAR_ENV_DRAIN_PENDING.load(std::sync::atomic::Ordering::Relaxed) && !drain_far_backlog(world) {
            TIERED_FAR_ENV_DRAIN_PENDING.store(false, std::sync::atomic::Ordering::Relaxed);
        }
    }
    let mut retry = Vec::new();
    let sim_quota = env_sim_quota();
    let fixed = fixed_env_quota_enabled() || sim_quota > 0;
    let far_off_tick = sim_quota > 0 && !world.environment.fixed_steps.is_multiple_of(2);
    let mut far_held = Vec::new();
    let tiered = tiered_far_environment_cadence_enabled();
    let far_prune = env_far_prune_enabled();
    if far_prune && world.environment.fixed_steps.is_multiple_of(120) {
        let cpm = world.environment.cells_per_metre;
        let far = world
            .environment
            .scheduled
            .keys()
            .filter(|&&k| beyond_near_tier(env::position(k), player, extra, cpm))
            .count() as u64;
        let total = world.environment.scheduled.len() as u64;
        ENV_FAR_ACTIVE[0].store(total.saturating_sub(far), std::sync::atomic::Ordering::Relaxed);
        ENV_FAR_ACTIVE[1].store(far, std::sync::atomic::Ordering::Relaxed);
    }
    if tiered {
        TIERED_FAR_ENV_DRAIN_PENDING.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    // After a switch-off, pulled far cells still integrate their deferred span.
    let draining = !tiered && TIERED_FAR_ENV_DRAIN_PENDING.load(std::sync::atomic::Ordering::Relaxed);
    let mut serviced = 0u32;
    let mut slots_used = 0usize;
    // Under the quota, odd-step far holds do not use a service slot, so a run of
    // far cells at the queue head cannot starve near cells behind it. Bounded.
    let mut far_skip_allowance = if far_off_tick { ENV_SIM_QUOTA_FAR_SKIP_CAP } else { 0 };
    let mut slot = 0usize;
    while slot < EVENTS_PER_SERVICE {
        slot += 1;
        if sim_quota > 0 && serviced >= sim_quota {
            break;
        }
        slots_used += 1;
        if !fixed && !budget.has_time() {
            if world.environment.due.first().is_some_and(|(due, _)| *due <= world.environment.tick) {
                ENV_BUDGET_CUTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            break;
        }
        let mut trace=crate::gameplay_trace::Trace::new();
        let now = world.environment.tick;
        let Some((due, key)) = world.environment.due.first().copied().filter(|(due, _)| *due <= now) else {
            break;
        };
        let p = env::position(key);
        let cfg = world.sample_config();
        if p.y < cfg.min_world_y() || p.y >= cfg.max_world_y() {
            world.environment.complete_event(due, key);
            continue;
        }
        if far_off_tick && beyond_near_tier(p, player, extra, world.environment.cells_per_metre) {
            // Half rate beyond 64 m: keep the due slot for the next even step.
            world.environment.complete_event(due, key);
            far_held.push((due, key));
            if far_skip_allowance > 0 {
                far_skip_allowance -= 1;
                slot -= 1;
                slots_used -= 1;
                ENV_SIM_QUOTA_RECLAIMED_SLOTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            continue;
        }
        let owner = world.environment.owner(p);
        let extent = world.environment.patches.get(&owner).map_or(1, |p| p.extent);
        let mut positions = std::mem::take(&mut world.environment.source_positions);
        positions.clear();
        positions.push(p);
        env::append_face_positions(env::position(owner), extent, &mut positions);
        positions.extend((1..world.environment.cells_per_metre).map(|depth| p - IVec3::Y * depth));
        positions.retain(|q| q.y >= cfg.min_world_y() && q.y < cfg.max_world_y());
        let mut ready = true;
        for &q in &positions {
            ready &= sources.request_environment(world, chunk(q), chunk(p));
        }
        if !ready || !sources.prepare(world, &positions) {
            world.environment.blocked += 1;
            world.environment.source_positions = positions;
            world.environment.complete_event(due, key);
            retry.push((due, key));
            continue;
        }
        trace.mark("environment-sources");
        if !light::prepare(world, sources, p) {
            world.environment.blocked += 1;
            world.environment.source_positions = positions;
            world.environment.complete_event(due, key);
            retry.push((due, key));
            continue;
        }
        trace.mark("environment-light");
        world.environment.source_positions = positions;
        world.environment.event_tick = Some(now);
        let far = tiered && beyond_near_tier(p, player, extra, world.environment.cells_per_metre);
        // A near cell last solved more than `MAX_SECONDS` ago under the tiered
        // cadence was on the far tier (pulled back on re-entry): integrate its
        // whole deferred span (up to the far cap) instead of dropping the rest.
        let catch_up = (tiered || draining)
            && !far
            && world
                .environment
                .patches
                .get(&world.environment.owner(p))
                .is_some_and(|patch| now.saturating_sub(patch.last_tick) > soil::MAX_SECONDS);
        if catch_up {
            TIERED_FAR_ENV_CATCHUPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        if tiered {
            TIERED_SOLVES[usize::from(far)].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        let soil_repeat = if far || catch_up {
            soil::process_capped(world, p, now, blocks, chunks, soil::FAR_MAX_SECONDS)
        } else {
            soil::process(world, p, now, blocks, chunks)
        };
        trace.mark("environment-soil");
        let sediment_repeat = sediment::process(world, p, blocks, chunks);
        trace.mark("environment-sediment");
        world.environment.event_tick = None;
        serviced += 1;
        world.environment.complete_event(due, key);
        let park = far_prune && {
            let beyond = beyond_near_tier(p, player, extra, world.environment.cells_per_metre);
            if beyond {
                soil_repeat && !sediment_repeat && prune::far_settled(world, p)
            } else {
                let owner = world.environment.owner(p);
                world.environment.far_quiet.remove(&owner);
                false
            }
        };
        if park {
            let owner = world.environment.owner(p);
            world.environment.far_parked.insert(owner);
            ENV_FAR_PRUNED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        } else if soil_repeat || sediment_repeat {
            let owner = world.environment.owner(p);
            let delay = if sediment_repeat { 1 } else { soil::interval(world, p) };
            let mut due_at = now + delay;
            if far && !sediment_repeat {
                // Quarter cadence: four intervals, then the next tick whose
                // seeded phase matches, so the far tier staggers deterministically.
                let phase = far_phase(u64::from(world.seed), env::position(owner));
                due_at = far_due_at(now, delay, phase);
                TIERED_FAR_ENV_RESCHEDULES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            world.environment.schedule(owner, due_at);
        }
    }
    ENV_SOURCE_DEFERRALS.fetch_add(retry.len() as u64, std::sync::atomic::Ordering::Relaxed);
    if sim_quota > 0 {
        ENV_SIM_QUOTA_FAR_DEFERRALS.fetch_add(far_held.len() as u64, std::sync::atomic::Ordering::Relaxed);
        ENV_SIM_QUOTA_PEAK.fetch_max(serviced, std::sync::atomic::Ordering::Relaxed);
        if serviced >= sim_quota
            && world.environment.due.first().is_some_and(|(due, _)| *due <= world.environment.tick)
        {
            ENV_SIM_QUOTA_CARRIES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    for (due, key) in far_held {
        world.environment.schedule(key, due);
    }
    for (due, key) in retry {
        world.environment.schedule(key, due);
    }
    if slots_used == EVENTS_PER_SERVICE
        && world.environment.due.first().is_some_and(|(due, _)| *due <= world.environment.tick)
    {
        ENV_QUOTA_SATURATED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    ENV_EVENTS_LAST_TICK.store(serviced, std::sync::atomic::Ordering::Relaxed);
    ENV_EVENTS_TOTAL.fetch_add(u64::from(serviced), std::sync::atomic::Ordering::Relaxed);
    prune::sweep(world, player);
    record_env_cost(cost_started);
    if sim_quota > 0 {
        ENV_SIM_QUOTA_PEAK_US.fetch_max(
            ENV_COST_LAST_US.load(std::sync::atomic::Ordering::Relaxed),
            std::sync::atomic::Ordering::Relaxed,
        );
    }
}

/// Every stored patch belongs to one actual cell. Purely solid neighbors are
/// not recursively allocated: allocation follows a nonzero physical exchange.
fn ensure_patch(world: &mut World, p: IVec3) -> bool {
    if world.environment.patches.contains_key(&world.environment.owner(p)) {
        return true;
    }
    if aggregation::buried(world, p) {
        return true;
    }
    let cfg = world.sample_config();
    let material = world.get(p);
    let exposed = world.get(p + IVec3::Y) == B::Air;
    world.environment.create_patch(cfg, p, material, exposed, true)
}
