//! Bounded voxel assemblies with swept translation and rotational collision.
use super::{
    cellular::allowed,
    residency::Residency,
    sandbox::{MAX_BODIES, MAX_BODY_VOXELS, RigidBody},
};
use crate::fast_hash::{FastMap, FastSet};
use crate::world::{BlockId as B, World, chunk_coord_from_world_block as chunk};
use glam::{IVec3, Quat, Vec3};
use std::collections::HashSet;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
const DIRS: [IVec3; 6] = [
    IVec3::X,
    IVec3::NEG_X,
    IVec3::Y,
    IVec3::NEG_Y,
    IVec3::Z,
    IVec3::NEG_Z,
];
/// Impact speed (m/s) at which a felled trunk breaks into wood.
const FELL_BREAK_SPEED_M: f32 = 3.0;
static SLEEP_FLOOD_STAGGER_ENV: OnceLock<bool> = OnceLock::new();
static SLEEP_FLOOD_STAGGER_OVERRIDE: AtomicU8 = AtomicU8::new(0);
static SLEEP_FLOOD_SKIPS: AtomicU64 = AtomicU64::new(0);
static SLEEP_FLOOD_PROBES: AtomicU64 = AtomicU64::new(0);

/// Configure the opt-in stagger (`--rigid-sleep-stagger` / `VOXEL_RIGID_SLEEP_STAGGER=1`, default off) at startup or via dev probe.
pub fn set_sleep_flood_stagger(enabled: bool) {
    SLEEP_FLOOD_STAGGER_OVERRIDE.store(if enabled { 2 } else { 1 }, Ordering::Relaxed);
}

/// Opt-in stagger (`--rigid-sleep-stagger` or `VOXEL_RIGID_SLEEP_STAGGER=1`, default off) probing adjacent
/// water for grounded sleeping rigid bodies every 4th tick instead of every tick.
pub fn sleep_flood_stagger_enabled() -> bool {
    match SLEEP_FLOOD_STAGGER_OVERRIDE.load(Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => *SLEEP_FLOOD_STAGGER_ENV
            .get_or_init(|| crate::dev_switches::is("VOXEL_RIGID_SLEEP_STAGGER", "1")),
    }
}

/// Number of sleeping rigid-body water flood probes skipped by the stagger gate.
pub fn sleep_flood_skips() -> u64 {
    SLEEP_FLOOD_SKIPS.load(Ordering::Relaxed)
}

/// Number of sleeping rigid-body water flood probes executed for grounded dry bodies.
pub fn sleep_flood_probes() -> u64 {
    SLEEP_FLOOD_PROBES.load(Ordering::Relaxed)
}

static LAST_BODIES: AtomicU64 = AtomicU64::new(0);
static LAST_AWAKE: AtomicU64 = AtomicU64::new(0);
static LAST_CONTACTS: AtomicU64 = AtomicU64::new(0);
static LAST_DEFERRED: AtomicU64 = AtomicU64::new(0);
static FAR_CONTACT_CAP_ENV: OnceLock<bool> = OnceLock::new();
static FAR_CONTACT_CAP_OVERRIDE: AtomicU8 = AtomicU8::new(0);
/// Bodies farther than this from the player share one per-tick pair budget.
const FAR_CONTACT_RANGE_M: f32 = 64.0;
/// Body-pair contact patches solved per tick for far bodies when the cap is on.
const FAR_CONTACT_PAIRS_PER_TICK: u32 = 32;

/// Opt-in far contact cap (`VOXEL_RIGID_FAR_CONTACT_CAP=1`, default off: unbounded path).
pub fn set_far_contact_cap(enabled: bool) {
    FAR_CONTACT_CAP_OVERRIDE.store(if enabled { 2 } else { 1 }, Ordering::Relaxed);
}

pub fn far_contact_cap_enabled() -> bool {
    match FAR_CONTACT_CAP_OVERRIDE.load(Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => *FAR_CONTACT_CAP_ENV
            .get_or_init(|| crate::dev_switches::is("VOXEL_RIGID_FAR_CONTACT_CAP", "1")),
    }
}
/// System `deterministic_rigid_quota`: body-pair contacts per 120 Hz tick.
const FIXED_CONTACT_PAIRS_PER_TICK: u32 = 64;
/// System `deterministic_rigid_quota`: fracture sites split per 120 Hz tick.
const FIXED_FRACTURE_SITES_PER_TICK: u32 = 8;
/// Report-only wall time of the last / peak rigid tick in µs; the simulation never reads it.
static LAST_TICK_US: AtomicU64 = AtomicU64::new(0);
static PEAK_TICK_US: AtomicU64 = AtomicU64::new(0);
/// Contact / fracture quotas the last tick actually applied (0 = unbounded).
static LAST_APPLIED_QUOTA: AtomicU64 = AtomicU64::new(0);
/// (last, peak) rigid tick wall time in µs since start or the last `reset_tick_time`.
pub fn rigid_tick_us() -> (u64, u64) {
    (LAST_TICK_US.load(Ordering::Relaxed), PEAK_TICK_US.load(Ordering::Relaxed))
}
pub fn reset_tick_time() {
    LAST_TICK_US.store(0, Ordering::Relaxed);
    PEAK_TICK_US.store(0, Ordering::Relaxed);
}
/// (contacts, fractures) per-tick quotas the last rigid tick applied, 0 = unbounded.
pub fn applied_quotas() -> (u32, u32) {
    let v = LAST_APPLIED_QUOTA.load(Ordering::Relaxed);
    ((v >> 32) as u32, v as u32)
}
fn store_tick_time(started: std::time::Instant) {
    let us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    LAST_TICK_US.store(us, Ordering::Relaxed);
    PEAK_TICK_US.fetch_max(us, Ordering::Relaxed);
}
/// Per-tick body-pair contact solve budget (`--rigid-step-budget <n>`, 0 = unlimited old path).
static RIGID_STEP_BUDGET: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static LAST_CAPPED: AtomicU64 = AtomicU64::new(0);
static LAST_SUBSTEPS: AtomicU64 = AtomicU64::new(0);
static LAST_SETTLE_SLEEPS: AtomicU64 = AtomicU64::new(0);
/// Cumulative budget-capped patches and settle sleeps since the last counter reset (report only).
static TOTAL_CAPPED: AtomicU64 = AtomicU64::new(0);
static TOTAL_SETTLE_SLEEPS: AtomicU64 = AtomicU64::new(0);
/// Budget-mode sleep rule: speeds under this (m/s, rad/s) for `SETTLE_SLEEP_TICKS` 120 Hz ticks.
const SETTLE_SLEEP_SPEED: f32 = 0.02;
const SETTLE_SLEEP_TICKS: u32 = 20;
/// `--rigid-far-sleep` (default off, parsed once at startup): a body beyond 64 m of the player
/// under 0.02 m/s and 0.02 rad/s for 30 consecutive calm 120 Hz steps goes to sleep, so the
/// existing sleep path skips its integration and contacts; contacts and edits reset settle_time.
static RIGID_FAR_SLEEP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
const FAR_SETTLE_RANGE_M: f32 = 64.0;
const FAR_SETTLE_TICKS: u32 = 30;
static LAST_FAR_SETTLE_SLEEPS: AtomicU64 = AtomicU64::new(0);
static TOTAL_FAR_SETTLE_SLEEPS: AtomicU64 = AtomicU64::new(0);
/// Sleeping bodies that skipped integration and contact search on the last tick (report only).
static LAST_SLEEP_CONTACT_SKIPS: AtomicU64 = AtomicU64::new(0);
pub fn rigid_sleep_contact_skips() -> u64 {
    LAST_SLEEP_CONTACT_SKIPS.load(Ordering::Relaxed)
}
pub fn set_rigid_far_sleep(enabled: bool) {
    RIGID_FAR_SLEEP.store(enabled, Ordering::Relaxed);
}
pub fn rigid_far_sleep_enabled() -> bool {
    RIGID_FAR_SLEEP.load(Ordering::Relaxed)
}
/// Squared wake-band factor (2x the calm speed thresholds) for far settling bodies.
const FAR_WAKE_BAND_SQ: f32 = 4.0;
static LAST_FAR_HYSTERESIS_HOLDS: AtomicU64 = AtomicU64::new(0);
static TOTAL_FAR_HYSTERESIS_HOLDS: AtomicU64 = AtomicU64::new(0);
/// (last tick, total) far bodies whose calm count survived a step inside the wake band (report only).
pub fn rigid_far_hysteresis_holds() -> (u64, u64) {
    (LAST_FAR_HYSTERESIS_HOLDS.load(Ordering::Relaxed), TOTAL_FAR_HYSTERESIS_HOLDS.load(Ordering::Relaxed))
}
/// (last tick, total since reset) bodies put to sleep by `--rigid-far-sleep` (report only).
pub fn rigid_far_settle_sleeps() -> (u64, u64) {
    (LAST_FAR_SETTLE_SLEEPS.load(Ordering::Relaxed), TOTAL_FAR_SETTLE_SLEEPS.load(Ordering::Relaxed))
}

/// Set once at startup from `--rigid-step-budget`; 0 keeps every body-pair contact.
pub fn set_rigid_step_budget(budget: u32) {
    RIGID_STEP_BUDGET.store(budget, Ordering::Relaxed);
}

pub fn rigid_step_budget() -> u32 {
    RIGID_STEP_BUDGET.load(Ordering::Relaxed)
}
/// `--rigid-contact-budget` (default off, parsed once at startup): when no other contact quota
/// is set, 256 body-pair contacts per 120 Hz tick in body-key order with overflow carried to the
/// next tick, and bodies beyond 48 m of the player sleep at 2x the speed thresholds.
static RIGID_CONTACT_BUDGET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
const CONTACT_BUDGET_PAIRS_PER_TICK: u32 = 256;
const FAR_SLEEP_RANGE_M: f32 = 48.0;
/// Speed threshold factor beyond `FAR_SLEEP_RANGE_M`; the calm tests compare squared speeds.
const FAR_SLEEP_SPEED_FACTOR: f32 = 2.0;
pub fn set_rigid_contact_budget(enabled: bool) {
    RIGID_CONTACT_BUDGET.store(enabled, Ordering::Relaxed);
}
pub fn rigid_contact_budget_enabled() -> bool {
    RIGID_CONTACT_BUDGET.load(Ordering::Relaxed)
}
/// `--rigid-far-substep-cap` (default off, parsed once at startup): awake bodies farther than
/// `FAR_CONTACT_RANGE_M` from the player take one swept substep per 120 Hz tick; bodies within
/// 64 m keep the full swept count. Bodies are visited in the existing body-cursor order.
static RIGID_FAR_SUBSTEP_CAP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Bodies whose swept substeps the cap reduced in the last tick, and the total since reset (report only).
static LAST_FAR_SUBSTEP_CLAMPS: AtomicU64 = AtomicU64::new(0);
static TOTAL_FAR_SUBSTEP_CLAMPS: AtomicU64 = AtomicU64::new(0);
pub fn set_rigid_far_substep_cap(enabled: bool) {
    RIGID_FAR_SUBSTEP_CAP.store(enabled, Ordering::Relaxed);
}
pub fn rigid_far_substep_cap_enabled() -> bool {
    RIGID_FAR_SUBSTEP_CAP.load(Ordering::Relaxed)
}
/// (last tick, total since reset) bodies clamped to one substep by `--rigid-far-substep-cap`.
pub fn rigid_far_substep_clamps() -> (u64, u64) {
    (LAST_FAR_SUBSTEP_CLAMPS.load(Ordering::Relaxed), TOTAL_FAR_SUBSTEP_CLAMPS.load(Ordering::Relaxed))
}
/// Swept substeps the cap skipped (uncapped count minus one, summed per clamped body): last tick, total.
static LAST_FAR_SUBSTEPS_SAVED: AtomicU64 = AtomicU64::new(0);
static TOTAL_FAR_SUBSTEPS_SAVED: AtomicU64 = AtomicU64::new(0);
/// (last tick, total since reset) swept substeps skipped by `--rigid-far-substep-cap` (report only).
pub fn rigid_far_substeps_saved() -> (u64, u64) {
    (LAST_FAR_SUBSTEPS_SAVED.load(Ordering::Relaxed), TOTAL_FAR_SUBSTEPS_SAVED.load(Ordering::Relaxed))
}
/// Bodies within 64 m that kept a multi-substep sweep while the cap was on: last tick, total.
static LAST_NEAR_FULL_SWEEPS: AtomicU64 = AtomicU64::new(0);
static TOTAL_NEAR_FULL_SWEEPS: AtomicU64 = AtomicU64::new(0);
/// (last tick, total since reset) near-range bodies left at full swept substeps by the cap (report only).
pub fn rigid_near_full_sweeps() -> (u64, u64) {
    (LAST_NEAR_FULL_SWEEPS.load(Ordering::Relaxed), TOTAL_NEAR_FULL_SWEEPS.load(Ordering::Relaxed))
}
/// Off/on A/B window for `--rigid-far-substep-cap`, counted every tick whichever way the switch
/// is set: (ticks, substeps, rigid tick µs) summed since `reset_far_substep_clamps` (report only).
static WINDOW_TICKS: AtomicU64 = AtomicU64::new(0);
static WINDOW_SUBSTEPS: AtomicU64 = AtomicU64::new(0);
static WINDOW_TICK_US: AtomicU64 = AtomicU64::new(0);
/// (ticks, substeps, tick µs) summed over the A/B window since the last reset.
pub fn rigid_far_substep_window() -> (u64, u64, u64) {
    (WINDOW_TICKS.load(Ordering::Relaxed), WINDOW_SUBSTEPS.load(Ordering::Relaxed), WINDOW_TICK_US.load(Ordering::Relaxed))
}
/// Cap state the current window started with, and whether the switch changed mid-window.
static WINDOW_CAP_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static WINDOW_CAP_MIXED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Previous window, snapshotted at each reset: (ticks, substeps, tick µs, cap on, mixed). Report only.
static BASELINE_WINDOW: std::sync::Mutex<Option<(u64, u64, u64, bool, bool)>> = std::sync::Mutex::new(None);
/// Window snapshot taken by the last reset (the run before the current one), for off/on A/B.
pub fn rigid_far_substep_baseline() -> Option<(u64, u64, u64, bool, bool)> {
    BASELINE_WINDOW.lock().map(|g| *g).unwrap_or(None)
}
/// (cap on, switched mid-window) for the current window.
pub fn rigid_far_substep_window_cap() -> (bool, bool) {
    (WINDOW_CAP_ON.load(Ordering::Relaxed), WINDOW_CAP_MIXED.load(Ordering::Relaxed))
}
/// Minimum ticks per side before the off/on verdict is decided.
pub const FAR_SUBSTEP_AB_MIN_TICKS: u64 = 600;
/// Pure off/on verdict over two windows `(ticks, substeps, tick µs, cap on, mixed)`.
pub fn far_substep_ab_verdict(a: (u64, u64, u64, bool, bool), b: (u64, u64, u64, bool, bool)) -> &'static str {
    if a.3 == b.3 || a.4 || b.4 {
        return "need_off_and_on_windows";
    }
    if a.0 < FAR_SUBSTEP_AB_MIN_TICKS || b.0 < FAR_SUBSTEP_AB_MIN_TICKS {
        return "insufficient_ticks";
    }
    let (off, on) = if a.3 { (b, a) } else { (a, b) };
    let per = |w: (u64, u64, u64, bool, bool)| (w.1 as f64 / w.0 as f64, w.2 as f64 / w.0 as f64);
    let (off_sub, off_us) = per(off);
    let (on_sub, on_us) = per(on);
    if on_sub < off_sub && on_us < off_us {
        "gain"
    } else if on_sub < off_sub {
        "fewer_substeps_no_time_gain"
    } else {
        "no_gain"
    }
}
/// Swept substeps planned for bodies within 64 m in the current window, and the previous window's
/// total snapshotted at reset (report only; counted whichever way the cap is set).
static WINDOW_NEAR_SUBSTEPS: AtomicU64 = AtomicU64::new(0);
static BASELINE_NEAR_SUBSTEPS: AtomicU64 = AtomicU64::new(0);
/// (baseline window, current window) near-range swept substeps.
pub fn rigid_near_window_substeps() -> (u64, u64) {
    (BASELINE_NEAR_SUBSTEPS.load(Ordering::Relaxed), WINDOW_NEAR_SUBSTEPS.load(Ordering::Relaxed))
}
/// Pure near-fidelity verdict for the off/on A/B: windows `(ticks, cap on, mixed, near substeps)`.
/// Equal tick counts with equal near substeps means the cap left the 64 m sweep untouched.
pub fn far_substep_near_fidelity(a: (u64, bool, bool, u64), b: (u64, bool, bool, u64)) -> &'static str {
    if a.1 == b.1 || a.2 || b.2 {
        return "need_off_and_on_windows";
    }
    if a.0 < FAR_SUBSTEP_AB_MIN_TICKS || b.0 < FAR_SUBSTEP_AB_MIN_TICKS {
        return "insufficient_ticks";
    }
    if a.0 != b.0 {
        return "unequal_ticks";
    }
    if a.3 == 0 && b.3 == 0 {
        "no_near_bodies"
    } else if a.3 == b.3 {
        "near_intact"
    } else {
        "near_changed"
    }
}
/// FNV-1a fold of the pre-step state (position, rotation, velocity, angular bits) of every body
/// within 64 m, over the current window and the previous one snapshotted at reset (report only).
const NEAR_HASH_SEED: u64 = 0xcbf2_9ce4_8422_2325;
static WINDOW_NEAR_HASH: AtomicU64 = AtomicU64::new(NEAR_HASH_SEED);
static BASELINE_NEAR_HASH: AtomicU64 = AtomicU64::new(NEAR_HASH_SEED);
/// (baseline window, current window) near-range state hash.
pub fn rigid_near_window_hash() -> (u64, u64) {
    (BASELINE_NEAR_HASH.load(Ordering::Relaxed), WINDOW_NEAR_HASH.load(Ordering::Relaxed))
}
fn fold_near_hash(mut h: u64, bits: impl IntoIterator<Item = u32>) -> u64 {
    for v in bits {
        for b in v.to_le_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    h
}
/// Pure near-state verdict for repeated runs from the same start: windows `(ticks, cap on, mixed, hash)`.
pub fn far_substep_near_state(a: (u64, bool, bool, u64), b: (u64, bool, bool, u64)) -> &'static str {
    if a.1 == b.1 || a.2 || b.2 {
        return "need_off_and_on_windows";
    }
    if a.0 < FAR_SUBSTEP_AB_MIN_TICKS || b.0 < FAR_SUBSTEP_AB_MIN_TICKS {
        return "insufficient_ticks";
    }
    if a.0 != b.0 {
        return "unequal_ticks";
    }
    if a.3 == b.3 { "near_state_same" } else { "near_state_differs" }
}
pub fn reset_far_substep_clamps() {
    BASELINE_NEAR_HASH.store(WINDOW_NEAR_HASH.swap(NEAR_HASH_SEED, Ordering::Relaxed), Ordering::Relaxed);
    let prev = (
        WINDOW_TICKS.load(Ordering::Relaxed),
        WINDOW_SUBSTEPS.load(Ordering::Relaxed),
        WINDOW_TICK_US.load(Ordering::Relaxed),
        WINDOW_CAP_ON.load(Ordering::Relaxed),
        WINDOW_CAP_MIXED.load(Ordering::Relaxed),
    );
    if let Ok(mut g) = BASELINE_WINDOW.lock() {
        *g = Some(prev);
    }
    BASELINE_NEAR_SUBSTEPS.store(WINDOW_NEAR_SUBSTEPS.swap(0, Ordering::Relaxed), Ordering::Relaxed);
    WINDOW_CAP_ON.store(rigid_far_substep_cap_enabled(), Ordering::Relaxed);
    WINDOW_CAP_MIXED.store(false, Ordering::Relaxed);
    WINDOW_TICKS.store(0, Ordering::Relaxed);
    WINDOW_SUBSTEPS.store(0, Ordering::Relaxed);
    WINDOW_TICK_US.store(0, Ordering::Relaxed);
    LAST_NEAR_FULL_SWEEPS.store(0, Ordering::Relaxed);
    TOTAL_NEAR_FULL_SWEEPS.store(0, Ordering::Relaxed);
    LAST_FAR_SUBSTEP_CLAMPS.store(0, Ordering::Relaxed);
    TOTAL_FAR_SUBSTEP_CLAMPS.store(0, Ordering::Relaxed);
    LAST_FAR_SUBSTEPS_SAVED.store(0, Ordering::Relaxed);
    TOTAL_FAR_SUBSTEPS_SAVED.store(0, Ordering::Relaxed);
}
/// Pairs per tick used by `--rigid-contact-budget` when no other quota is set.
pub const fn rigid_contact_budget_pairs() -> u32 {
    CONTACT_BUDGET_PAIRS_PER_TICK
}
/// FNV-1a hash of every rigid body's origin, position, rotation, velocity and angular bits in
/// body order, so repeated headless runs with `--rigid-contact-budget` can compare replay hashes.
pub fn rigid_state_hash(bodies: &[crate::simulation::sandbox::RigidBody]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |v: u32| {
        for b in v.to_le_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    };
    for b in bodies {
        for c in b.origin.to_array() { mix(c as u32); }
        for f in b.position.to_array().into_iter().chain(b.rotation.to_array()).chain(b.velocity.to_array()).chain(b.angular.to_array()) {
            mix(f.to_bits());
        }
    }
    h
}
/// Awake bodies tested with the raised far-sleep thresholds on the last tick (report only).
static LAST_FAR_SLEEP_BODIES: AtomicU64 = AtomicU64::new(0);
pub fn rigid_far_sleep_bodies() -> u64 {
    LAST_FAR_SLEEP_BODIES.load(Ordering::Relaxed)
}
/// Far-sleep pairs (calm body beyond 64 m against a sleeping body) solved as fixed
/// obstacles: (last tick, total). Report only.
static LAST_SLEEPING_PAIR_SKIPS: AtomicU64 = AtomicU64::new(0);
static TOTAL_SLEEPING_PAIR_SKIPS: AtomicU64 = AtomicU64::new(0);
pub fn rigid_sleeping_pair_skips() -> (u64, u64) {
    (LAST_SLEEPING_PAIR_SKIPS.load(Ordering::Relaxed), TOTAL_SLEEPING_PAIR_SKIPS.load(Ordering::Relaxed))
}
/// Cumulative one-cell bodies made by rule `loose_blocks_fall` (report only).
static LOOSE_CAPTURES: AtomicU64 = AtomicU64::new(0);
/// Cumulative removal checks dropped by the 64-cell `loose_checks` cap (report only).
static LOOSE_DROPPED: AtomicU64 = AtomicU64::new(0);

/// Records removal checks that rule `loose_blocks_fall` could not queue.
pub fn note_loose_dropped(n: u64) {
    LOOSE_DROPPED.fetch_add(n, Ordering::Relaxed);
}

/// Rigid-body counts from the most recent `tick` (report only, never fed back).
#[derive(Clone, Copy, Debug, Default)]
pub struct RigidCounters {
    pub bodies: u64,
    /// Bodies whose settle time has not yet reached the rest threshold.
    pub awake: u64,
    /// Support contact patches built during the last tick.
    pub contacts: u64,
    /// Cumulative sleeping flood probes skipped by the stagger gate.
    pub flood_checks_skipped: u64,
    /// Cumulative isolated blocks turned into bodies by rule `loose_blocks_fall`.
    pub loose_captures: u64,
    /// Cumulative removal checks dropped because the queue was full.
    pub loose_dropped: u64,
    /// Bodies at rest (settle time at or past the threshold) after the last tick.
    pub rigid_sleeping_count: u64,
    /// Far body-pair patches deferred by the opt-in contact cap in the last tick.
    pub rigid_contacts_deferred: u64,
    /// Bodies spawned by the `bounded_fracture_budget` drain in the last tick.
    pub fracture_spawned: u64,
    /// Fracture sites carried to the next tick by that budget, last tick and peak.
    pub fracture_deferred: u64,
    pub fracture_deferred_peak: u64,
    /// Body-pair patches over `--rigid-step-budget` in the last tick (solved as fixed obstacles).
    pub rigid_contacts_capped: u64,
    /// Rigid substeps spent in the last tick (deterministic step cost).
    pub rigid_step_substeps: u64,
    /// Configured `--rigid-step-budget` (0 = unlimited).
    pub rigid_step_budget: u64,
    /// Bodies put to sleep by the budget's 20-tick settle rule in the last tick.
    pub rigid_settle_sleeps: u64,
    /// Cumulative `rigid_contacts_capped` / `rigid_settle_sleeps` since the last reset.
    pub rigid_contacts_capped_total: u64,
    pub rigid_settle_sleeps_total: u64,
}

/// Counters filled at the end of the last rigid `tick`.
pub fn counters() -> RigidCounters {
    let (fracture_spawned, fracture_deferred, fracture_deferred_peak) = fracture::budget_stats();
    RigidCounters {
        fracture_spawned,
        fracture_deferred,
        fracture_deferred_peak,
        bodies: LAST_BODIES.load(Ordering::Relaxed),
        awake: LAST_AWAKE.load(Ordering::Relaxed),
        contacts: LAST_CONTACTS.load(Ordering::Relaxed),
        flood_checks_skipped: SLEEP_FLOOD_SKIPS.load(Ordering::Relaxed),
        loose_captures: LOOSE_CAPTURES.load(Ordering::Relaxed),
        loose_dropped: LOOSE_DROPPED.load(Ordering::Relaxed),
        rigid_sleeping_count: LAST_BODIES.load(Ordering::Relaxed)
            .saturating_sub(LAST_AWAKE.load(Ordering::Relaxed)),
        rigid_contacts_deferred: LAST_DEFERRED.load(Ordering::Relaxed),
        rigid_contacts_capped: LAST_CAPPED.load(Ordering::Relaxed),
        rigid_step_substeps: LAST_SUBSTEPS.load(Ordering::Relaxed),
        rigid_step_budget: u64::from(rigid_step_budget()),
        rigid_settle_sleeps: LAST_SETTLE_SLEEPS.load(Ordering::Relaxed),
        rigid_contacts_capped_total: TOTAL_CAPPED.load(Ordering::Relaxed),
        rigid_settle_sleeps_total: TOTAL_SETTLE_SLEEPS.load(Ordering::Relaxed),
    }
}

fn store_counters(bodies: &[RigidBody], contacts: u64, deferred: u64) {
    LAST_BODIES.store(bodies.len() as u64, Ordering::Relaxed);
    LAST_AWAKE.store(bodies.iter().filter(|b| b.settle_time < 0.9).count() as u64, Ordering::Relaxed);
    LAST_CONTACTS.store(contacts, Ordering::Relaxed);
    LAST_DEFERRED.store(deferred, Ordering::Relaxed);
}

/// Reset sleeping rigid-body water flood probe/skip counters for A/B measurement.
pub fn reset_sleep_flood_counters() {
    SLEEP_FLOOD_SKIPS.store(0, Ordering::Relaxed);
    SLEEP_FLOOD_PROBES.store(0, Ordering::Relaxed);
    TOTAL_CAPPED.store(0, Ordering::Relaxed);
    TOTAL_SETTLE_SLEEPS.store(0, Ordering::Relaxed);
    TOTAL_FAR_SETTLE_SLEEPS.store(0, Ordering::Relaxed);
}

/// Summary of an isolated sleeping rigid-body flood-stagger verification run.
#[derive(Clone, Copy, Debug)]
pub struct SleepFloodStaggerProbe {
    pub sleep_flood_stagger: bool,
    pub dry_skips: u64,
    pub dry_probes: u64,
    pub dry_still_asleep: bool,
    pub water_woke: bool,
    pub water_wake_ticks: u32,
}

/// Runs `rigid::tick` on a grounded sleeping 1-voxel stone body for 8 dry ticks
/// (checking skip/probe counts) and then places adjacent water to confirm wake within 4 ticks.
pub fn probe_sleep_flood_stagger() -> SleepFloodStaggerProbe {
    use crate::{
        fluid::VoxelScalePreset,
        world::{ChunkData, WorldType},
    };
    use std::sync::Arc;

    let mut world = World::with_seed(WorldType::Superflat, VoxelScalePreset::OneMeter, 1);
    let mut blocks = Box::new([B::Air; 32 * 32 * 32]);
    for y in 0..=4 {
        for z in 0..32 {
            for x in 0..32 {
                blocks[ChunkData::local_index(x, y, z)] = B::Stone;
            }
        }
    }
    let cell = IVec3::new(8, 5, 8);
    blocks[ChunkData::local_index(8, 5, 8)] = B::Stone;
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
    world.sandbox.add_debris(cell, &[(cell, B::Stone)], Vec3::ZERO);
    if let Some(body) = world.sandbox.bodies.first_mut() {
        body.settle_time = 1.0;
    }

    let mut residency = Residency::default();
    let mut dirty_blocks = HashSet::new();
    let mut dirty_chunks = HashSet::new();
    world.activity.tick = 0;

    let (s0, p0) = (sleep_flood_skips(), sleep_flood_probes());
    for _ in 0..8 {
        tick(
            &mut residency,
            &mut world,
            1.0 / 120.0,
            (Vec3::ZERO, Vec3::ZERO),
            &mut dirty_blocks,
            &mut dirty_chunks,
        );
        world.activity.tick += 1;
    }
    let dry_skips = sleep_flood_skips().saturating_sub(s0);
    let dry_probes = sleep_flood_probes().saturating_sub(p0);
    let dry_still_asleep = world
        .sandbox
        .bodies
        .first()
        .is_some_and(|b| b.settle_time >= 0.9);

    if let Some(mut chunk_arc) = world.chunks.get_mut(&IVec3::ZERO) {
        Arc::make_mut(&mut chunk_arc).blocks[ChunkData::local_index(9, 5, 8)] = B::Water;
    }
    // Start on an off-cadence tick (9 & 3 == 1) to exercise the worst-case 4-tick wake bound.
    world.activity.tick = 9;
    let mut water_woke = false;
    let mut water_wake_ticks = 0u32;
    for step in 1..=4u32 {
        tick(
            &mut residency,
            &mut world,
            1.0 / 120.0,
            (Vec3::ZERO, Vec3::ZERO),
            &mut dirty_blocks,
            &mut dirty_chunks,
        );
        world.activity.tick += 1;
        if world
            .sandbox
            .bodies
            .first()
            .is_some_and(|b| b.settle_time < 0.9)
        {
            water_woke = true;
            water_wake_ticks = step;
            break;
        }
    }

    SleepFloodStaggerProbe {
        sleep_flood_stagger: sleep_flood_stagger_enabled(),
        dry_skips,
        dry_probes,
        dry_still_asleep,
        water_woke,
        water_wake_ticks,
    }
}
pub(crate) mod contact;
pub(crate) mod fracture;
mod loose;

/// Check the terrain-edit wake footprint once per pose, after collision.
fn admit_motion(world: &World, positions: &[IVec3], wake_chunks: &mut FastSet<IVec3>) -> bool {
    wake_chunks.clear();
    let side = crate::world::CHUNK_SIZE;
    for &p in positions {
        if !allowed(world, p) || crate::world::orbital::cargo::security::protected(world, p) {
            return false;
        }
        wake_chunks.insert(chunk(p));
        let local = p.rem_euclid(IVec3::splat(side));
        if local.min_element() == 0 || local.max_element() == side - 1 {
            wake_chunks.extend(crate::world::activity::WAKE_NEIGHBORS.map(|d| chunk(p + d)));
        }
    }
    let coords: Vec<_> = wake_chunks.iter().copied().collect();
    world.activity.can_wake(&coords)
}

fn owner_map(bodies: &[RigidBody]) -> crate::fast_hash::FastMap<IVec3, usize> {
    bodies.iter().enumerate()
        .flat_map(|(i, b)| b.occupied.iter().map(move |(p, _)| (*p, i))).collect()
}

/// External impulses use the same mass-conserving fracture path as collisions.
pub(super) fn fracture_at(bodies: &mut Vec<RigidBody>, index: usize, cell: IVec3, energy: f32, speed: f32) {
    if index >= bodies.len() || bodies.len() >= MAX_BODIES { return; }
    if bodies[index].voxels.len() < 4 || speed < 3.0 || energy < 6.0 { return; }
    let mut body = bodies.remove(index);
    fracture::split(&mut body, bodies, contact::Impact { cell, terrain: None, energy, speed });
    bodies.insert(index, body);
}

/// Only run connectivity after an external edit, never on the hot motion path.
/// Missing cells stay missing; disconnected pieces inherit point velocity.
fn repair(body: &mut RigidBody, s: &Residency, w: &mut World) -> bool {
    if body.occupied.iter().all(|&(p, b)| s.read(w, p).is_some_and(|(id, _)| id == b)) {
        return true;
    }
    let old_center = body.occupied_center();
    let mut remaining: crate::fast_hash::FastMap<_, _> = body.occupied.iter().copied()
        .filter(|&(p, b)| s.read(w, p).is_some_and(|(id, _)| id == b)).collect();
    let mut groups = Vec::new();
    // Original cell order makes fragment admission deterministic at the cap.
    for &(seed, _) in &body.occupied {
        let Some(b) = remaining.remove(&seed) else { continue };
        let mut cells = vec![(seed, b)];
        let mut cursor = 0;
        while cursor < cells.len() {
            let p = cells[cursor].0;
            for d in DIRS {
                let q = p + d;
                if let Some(b) = remaining.remove(&q) { cells.push((q, b)); }
            }
            cursor += 1;
        }
        groups.push(cells);
    }
    if groups.is_empty() { return false; }
    let mut fragments = Vec::new();
    for cells in groups {
        let origin = cells[0].0;
        let mut fragment = RigidBody {
            felled_tree: body.felled_tree,
            origin, position: Vec3::ZERO, velocity: body.velocity,
            rotation: Quat::IDENTITY, angular: body.angular, debt: body.debt,
            settle_time: 0.0, was_submerged: body.was_submerged,
            voxels: cells.iter().map(|&(p, b)| (p - origin, b)).collect(), occupied: cells,
        };
        let (_, center, _) = fragment.mass_properties();
        fragment.velocity += body.angular.cross(origin.as_vec3() + center - old_center);
        fragments.push(fragment);
    }
    *body = fragments.remove(0);
    // Reserve the removed parent's slot. Overflow stays as ordinary terrain.
    let room = MAX_BODIES.saturating_sub(w.sandbox.bodies.len() + 1);
    w.sandbox.bodies.extend(fragments.into_iter().take(room));
    true
}

/// Turn one construction block into its own free body. False when the cell
/// is not construction material, is protected, or already belongs to a body.
pub(crate) fn detach_cell(w: &mut World, cell: IVec3) -> bool {
    let block = w.get(cell);
    structural(block) && allowed(w, cell)
        && !crate::world::orbital::cargo::security::protected(w, cell)
        && w.sandbox.add_debris(cell, &[(cell, block)], Vec3::ZERO)
}

fn structural(b: B) -> bool {
    matches!(b, B::RigidCore | B::Log) || fragment_material(b)
}

/// Authored construction can detach after edits. Natural stone and uncut
/// trees stay in the static world; loaded chunks do not initiate collapse.
pub(super) fn fragment_material(b: B) -> bool {
    matches!(b, B::Planks | B::StoneBricks | B::WeatheredBricks | B::Cobblestone
        | B::Concrete | B::SteelPlate | B::RustedSteel | B::HazardPaint | B::WindowGlass
        | B::CopperBlock | B::TinBlock | B::IronBlock | B::BronzeBlock | B::SteelBlock)
}

/// Visited-cell budget for one structural support search.
const SUPPORT_BUDGET: u32 = 40_000;

pub(super) enum SupportResult { Anchored, Floating(Vec<IVec3>), Unknown }

/// Bounded flood over detachable cells from `seed`. Any solid non-leaf,
/// non-detachable cell touched is an anchor. Budget or an unloaded chunk
/// gives `Unknown`; nothing falls on a guess. Cells come back in (y,x,z) order.
pub(super) fn support_search(s: &mut Residency, w: &mut World, seed: IVec3, budget: u32) -> SupportResult {
    let mut seen: FastSet<IVec3> = Default::default();
    let mut left = budget;
    support_search_shared(s, w, seed, &mut seen, &mut left)
}

/// Visits made by support searches in the last edit hook (read by `last_work`).
pub(super) static SUPPORT_VISITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// As `support_search`, with `seen` and `budget` shared across searches. A cell
/// already in `seen` from an earlier search is conservatively treated as anchored.
pub(super) fn support_search_shared(s: &mut Residency, w: &mut World, seed: IVec3,
    seen: &mut FastSet<IVec3>, budget: &mut u32) -> SupportResult {
    let mut queue = vec![seed];
    let mut mine: FastSet<IVec3> = Default::default();
    let mut cells = Vec::new();
    while let Some(q) = queue.pop() {
        if !mine.insert(q) { continue; }
        if seen.contains(&q) { return SupportResult::Anchored; }
        seen.insert(q);
        if *budget == 0 || !s.request_for(w, chunk(q), chunk(seed)) {
            return SupportResult::Unknown;
        }
        *budget -= 1;
        let Some((b, _)) = s.read(w, q) else { return SupportResult::Unknown };
        if !fragment_material(b) {
            if b.is_solid() && !matches!(b, B::Leaves | B::PineLeaves | B::PalmLeaves) {
                return SupportResult::Anchored;
            }
            continue;
        }
        cells.push(q);
        queue.extend(DIRS.map(|d| q + d));
    }
    cells.sort_unstable_by_key(|c| (c.y, c.x, c.z));
    SupportResult::Floating(cells)
}

/// Edit hook, on by default; AXIOM_STRUCTURAL=0 disables. Searches from the cell and hands
/// small floating components to `capture`; larger ones are left for a later slice.
pub(super) fn after_edit(s: &mut Residency, w: &mut World, p: IVec3) {
    static ENV_ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ENV_ON.get_or_init(|| !std::env::var_os("AXIOM_STRUCTURAL").is_some_and(|v| v == "0")) {
        return;
    }
    // The edited cell is often air now; test each detachable neighbour.
    let shared = crate::dev_switches::is("AXIOM_STRUCTURAL_SHARED", "1");
    let mut seen: FastSet<IVec3> = Default::default();
    let mut left = SUPPORT_BUDGET;
    let mut visits = 0u32;
    for seed in std::iter::once(p).chain(DIRS.map(|d| p + d)) {
        if !s.read(w, seed).is_some_and(|(b, _)| fragment_material(b)) { continue; }
        if shared && seen.contains(&seed) { continue; }
        let result = if shared {
            support_search_shared(s, w, seed, &mut seen, &mut left)
        } else {
            let mut own: FastSet<IVec3> = Default::default();
            let mut b = SUPPORT_BUDGET;
            let r = support_search_shared(s, w, seed, &mut own, &mut b);
            visits += SUPPORT_BUDGET - b;
            r
        };
        if let SupportResult::Floating(cells) = result
            && cells.len() <= MAX_BODY_VOXELS
            && let Some(&low) = cells.first()
        {
            capture(s, w, low);
        }
    }
    if shared { visits = SUPPORT_BUDGET - left; }
    SUPPORT_VISITS.store(visits, std::sync::atomic::Ordering::Relaxed);
}

fn advance(body: &mut RigidBody, position: Vec3, rotation: Quat) {
    let shift = position.floor().as_ivec3();
    body.origin += shift;
    body.position = position - shift.as_vec3();
    body.rotation = rotation;
}

fn supported(s: &Residency, w: &World, body: &RigidBody, owned: &crate::fast_hash::FastSet<IVec3>, center: Vec3) -> bool {
    let mut footprint = Vec::new();
    for &(p, _) in &body.occupied {
        let below = p - IVec3::Y;
        if !owned.contains(&below) && s.read(w, below).is_some_and(|(b, _)| b.is_solid()) {
            for (x, z) in [(-1, -1), (-1, 1), (1, -1), (1, 1)] {
                footprint.push((p.x as i64 * 2 + x, p.z as i64 * 2 + z));
            }
        }
    }
    if footprint.is_empty() { return false; }
    footprint.sort_unstable();
    footprint.dedup();
    let turn = |a: (i64, i64), b: (i64, i64), c: (i64, i64)|
        (b.0-a.0)*(c.1-a.1) - (b.1-a.1)*(c.0-a.0);
    let mut hull = Vec::new();
    for &p in &footprint {
        while hull.len() >= 2 && turn(hull[hull.len()-2], hull[hull.len()-1], p) <= 0 { hull.pop(); }
        hull.push(p);
    }
    let lower = hull.len();
    for &p in footprint.iter().rev().skip(1) {
        while hull.len() > lower && turn(hull[hull.len()-2], hull[hull.len()-1], p) <= 0 { hull.pop(); }
        hull.push(p);
    }
    // Use the convex support polygon, not its AABB: diagonal feet must not
    // suspend a centre of mass outside the area they actually support.
    hull.windows(2).all(|edge| {
        let (a, b) = (edge[0], edge[1]);
        (b.0-a.0) as f64 * (center.z as f64 * 2.0-a.1 as f64)
            - (b.1-a.1) as f64 * (center.x as f64 * 2.0-a.0 as f64) >= -1e-5
    })
}

/// True when any cell of the body rests directly on a solid cell it does not own.
fn touches_ground(s: &Residency, w: &World, body: &RigidBody, owned: &crate::fast_hash::FastSet<IVec3>) -> bool {
    body.occupied.iter().any(|&(p, _)| {
        let below = p - IVec3::Y;
        !owned.contains(&below) && s.read(w, below).is_some_and(|(b, _)| b.is_solid())
    })
}

fn support_manifold(s: &Residency, w: &World, body: &RigidBody,
    owned: &crate::fast_hash::FastSet<IVec3>, owners: &crate::fast_hash::FastMap<IVec3, usize>) -> contact::Manifold {
    let mut manifold = contact::Manifold::default();
    for &(p, material) in &body.occupied {
        let below = p - IVec3::Y;
        if !owned.contains(&below) && let Some((obstacle, _)) = s.read(w, below).filter(|(b, _)| b.is_solid()) {
            manifold.push(contact::Contact {
                cell: p, obstacle_cell: below, other: owners.get(&below).copied(),
                point: p.as_vec3() + Vec3::new(0.5, 0.0, 0.5),
                normal: Vec3::Y, material, obstacle,
            });
        }
    }
    manifold
}

pub(super) fn capture(s: &mut Residency, w: &mut World, p: IVec3) {
    if w.sandbox.bodies.len() >= MAX_BODIES {
        return;
    }
    // One owner map for the whole flood fill instead of a body scan per cell.
    let owners = owner_map(&w.sandbox.bodies);
    if owners.contains_key(&p) {
        return;
    }
    let mut queue = vec![p];
    let mut seen: crate::fast_hash::FastSet<IVec3> = Default::default();
    let mut voxels = Vec::new();
    let automatic = s.read(w, p).is_some_and(|(b, _)| b != B::RigidCore);
    let mut anchored = false;
    let mut has_core = false;
    while let Some(q) = queue.pop() {
        if !seen.insert(q) {
            continue;
        }
        if !s.request_for(w, chunk(q), chunk(p)) {
            w.activity.wake(p);
            return;
        }
        let Some((b, _)) = s.read(w, q) else {
            w.activity.wake(p);
            return;
        };
        if !structural(b) {
            if b.is_solid() && !matches!(b, B::Leaves | B::PineLeaves | B::PalmLeaves) { anchored = true; }
            continue;
        }
        if !super::cellular::allowed(w, q)
            || crate::world::orbital::cargo::security::protected(w, q)
            || owners.contains_key(&q)
        {
            return;
        }
        voxels.push((q, b));
        has_core |= b == B::RigidCore;
        if voxels.len() > MAX_BODY_VOXELS {
            return;
        }
        queue.extend(DIRS.map(|d| q + d));
    }
    if voxels.is_empty() || (automatic && anchored && !has_core) {
        return;
    }
    w.sandbox.bodies.push(RigidBody {
        felled_tree: false,
        origin: p,
        position: Vec3::ZERO,
        velocity: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        angular: Vec3::ZERO,
        debt: 0.0,
        settle_time: 0.0,
        was_submerged: false,
        voxels: voxels.iter().map(|(q, b)| (*q - p, *b)).collect(),
        occupied: voxels,
    });
}
/// Awake volume bodies stepped per tick, round-robin via `body_cursor`.
const VOLUME_STEP_QUOTA: usize = 2000;
/// Read-only pose integration for volume bodies: gravity, hull ground contact,
/// sleep counting. Never writes the grid, so no chunk is dirtied. Stamp-on-sleep is not yet done.
pub(super) fn step_volume_bodies(w: &mut World, dt: f32, blocks: &mut HashSet<IVec3>, chunks: &mut HashSet<IVec3>) {
    if !dt.is_finite() || dt <= 0.0 { return; }
    let g = 9.81 / w.voxel_scale.meters();
    let mut bodies = std::mem::take(&mut w.sandbox.volume_bodies);
    let len = bodies.len();
    if len > 0 {
        let start = w.sandbox.body_cursor % len;
        for k in 0..len.min(VOLUME_STEP_QUOTA) {
            let b = &mut bodies[(start + k) % len];
            if b.sleep_ticks >= 30 {
                // Wake when the support was dug out: same probe an awake body would take.
                // Sleepers probe on every 4th pass of the cursor to keep 2000 resting bodies cheap.
                if (start + k) / len % 4 != 0 && (w.sandbox.body_cursor / len) % 4 != 0 { continue; }
                let probe = b.pos + Vec3::new(0.0, -g * dt * dt, 0.0);
                let supported = b.hull.iter().any(|h| w.solid((probe + b.rot * *h).floor().as_ivec3()));
                if supported { continue; }
                b.sleep_ticks = 0;
            }
            b.vel.y -= g * dt;
            let next = b.pos + b.vel * dt;
            let rot = (b.rot * super::detmath::quat_from_scaled_axis(b.ang * dt)).normalize();
            let hit = b.hull.iter().any(|h| w.solid((next + rot * *h).floor().as_ivec3()));
            if hit {
                b.vel = Vec3::new(b.vel.x * 0.5, 0.0, b.vel.z * 0.5);
                b.ang *= 0.5;
            } else {
                b.pos = next;
                b.rot = rot;
            }
            if b.vel.length() < 0.05 && b.ang.length() < 0.05 { b.sleep_ticks = b.sleep_ticks.saturating_add(1); }
            else { b.sleep_ticks = 0; }
        }
        w.sandbox.body_cursor = w.sandbox.body_cursor.wrapping_add(VOLUME_STEP_QUOTA.min(len));
    }
    // Stamp-on-sleep: a sleeping, upright body whose rounded cells are all air becomes blocks.
    let mut kept = Vec::with_capacity(bodies.len());
    for b in bodies {
        // Drop bodies that fell out of the world or went non-finite; they would never sleep.
        if !b.pos.is_finite() || !b.rot.is_finite() || b.pos.y < -512.0 { continue; }
        if b.sleep_ticks < 30 || b.rot.angle_between(Quat::IDENTITY) > 0.02 {
            kept.push(b);
            continue;
        }
        let base = b.pos.round().as_ivec3();
        let [sx, sy, sz] = b.size.map(|s| s as i32);
        let mut edits = Vec::new();
        for z in 0..sz { for y in 0..sy { for x in 0..sx {
            let id = b.cells[(x + sx * (y + sy * z)) as usize];
            if id != crate::world::BlockId::Air { edits.push((base + IVec3::new(x, y, z), id)); }
        }}}
        if edits.is_empty() || edits.iter().any(|(p, _)| w.get(*p) != crate::world::BlockId::Air) {
            kept.push(b);
            continue;
        }
        w.set_many(&edits);
        for &(p, _) in &edits {
            blocks.insert(p);
            crate::world::mark_chunk_and_neighbors_dirty(chunks, p);
        }
    }
    w.sandbox.volume_bodies = kept;
}
/// Substeps all bodies may take in one simulation tick.
const RIGID_STEP_QUOTA: usize = 160;
/// Held assemblies chase the grip target at `GRIP_GAIN` per second of offset,
/// up to `GRIP_SPEED_M` m/s; `GRIP_RATE` is how fast a weightless body reaches that.
const GRIP_GAIN: f32 = 10.0;
const GRIP_SPEED_M: f32 = 24.0;
const GRIP_RATE: f32 = 40.0;
/// A held assembly stops spinning within a fraction of a second.
const GRIP_SPIN_DAMP: f32 = 8.0;
pub(super) fn tick(
    s: &mut Residency,
    w: &mut World,
    dt: f32,
    player: (Vec3, Vec3),
    blocks: &mut HashSet<IVec3>,
    chunks: &mut HashSet<IVec3>,
) -> u32 {
    // Report-only wall clock for rigid_probe; never feeds back into stepping.
    let tick_started = std::time::Instant::now();
    loose::drain(s, w);
    static ENV_ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *ENV_ON.get_or_init(|| std::env::var_os("AXIOM_VOLUME_BODIES").is_some_and(|v| v == "1")) {
        w.sandbox.volume_bodies_enabled = true;
    }
    static NEAR_ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *NEAR_ON.get_or_init(|| std::env::var_os("AXIOM_RIGID_NEAR_FIRST").is_some_and(|v| v == "1")) {
        w.sandbox.rigid_near_first = true;
    }
    if w.sandbox.volume_bodies_enabled {
        step_volume_bodies(w, dt, blocks, chunks);
    }
    w.sandbox.refresh_grip();
    let count = w.sandbox.bodies.len();
    LAST_SLEEP_CONTACT_SKIPS.store(0, Ordering::Relaxed);
    if count == 0 || !dt.is_finite() || dt <= 0.0 {
        store_counters(&w.sandbox.bodies, 0, 0);
        LAST_CAPPED.store(0, Ordering::Relaxed);
        LAST_SETTLE_SLEEPS.store(0, Ordering::Relaxed);
        LAST_FAR_SETTLE_SLEEPS.store(0, Ordering::Relaxed);
        LAST_SUBSTEPS.store(0, Ordering::Relaxed);
        LAST_FAR_SUBSTEP_CLAMPS.store(0, Ordering::Relaxed);
        LAST_FAR_SUBSTEPS_SAVED.store(0, Ordering::Relaxed);
        LAST_NEAR_FULL_SWEEPS.store(0, Ordering::Relaxed);
        contact::store_contact_quota_stats(0, 0);
        LAST_APPLIED_QUOTA.store(0, Ordering::Relaxed);
        store_tick_time(tick_started);
        return 0;
    }
    let mut contact_patches = 0u64;
    // `--rigid-step-budget`: shared per-tick body-pair budget, pairs kept in body-index order.
    let step_budget_on = rigid_step_budget() > 0;
    // `--rigid-far-sleep` or the `rigid_far_sleep_gate` world rule (both default off).
    let far_settle_on = rigid_far_sleep_enabled() || w.rules.systems.enabled("rigid_far_sleep_gate");
    let mut far_settle_sleeps = 0u64;
    let far_substep_cap = rigid_far_substep_cap_enabled();
    let mut far_substep_clamps = 0u64;
    let mut far_substeps_saved = 0u64;
    let mut near_full_sweeps = 0u64;
    let mut near_window_steps = 0u64;
    let mut near_state_hash = WINDOW_NEAR_HASH.load(Ordering::Relaxed);
    let mut step_budget = rigid_step_budget();
    let mut capped = 0u64;
    let mut settle_sleeps = 0u64;
    let far_cap = far_contact_cap_enabled();
    let mut far_budget = FAR_CONTACT_PAIRS_PER_TICK;
    let mut far_deferred = 0u64;
    // Body-pair contacts skipped by the far-body quota alone this tick (report only).
    let mut far_quota_pairs = 0u64;
    // Rule `bounded_fracture_budget`: collision breaks queue and drain once per step.
    // Weak-hardware fracture quota (0 = off) also routes breaks through the queue.
    // System `deterministic_rigid_quota` (default off): when the weak-hardware quotas are 0,
    // a fixed 64 body-pair contacts and 8 fracture sites per 120 Hz tick, body-key order.
    // System `fixed_step_sim_quota` (default off) gives every 120 Hz step the same rigid op caps.
    let fixed_quota = w.rules.systems.enabled("deterministic_rigid_quota")
        || w.rules.systems.enabled("fixed_step_sim_quota");
    let fracture_quota = match fracture::rigid_fracture_quota() {
        0 if fixed_quota => FIXED_FRACTURE_SITES_PER_TICK,
        n => n,
    };
    let bounded_fracture = w.rules.systems.enabled("bounded_fracture_budget") || fracture_quota > 0;
    // Weak-hardware contact quota (0 = off): body-pair contacts per tick, body-key order.
    let contact_budget_on = rigid_contact_budget_enabled();
    let contact_quota = match contact::rigid_contact_quota() {
        0 if fixed_quota => FIXED_CONTACT_PAIRS_PER_TICK,
        0 if contact_budget_on => CONTACT_BUDGET_PAIRS_PER_TICK,
        n => n,
    };
    // Squared calm-threshold factor for far bodies (1.0 keeps the old rule).
    let far_sleep_sq = FAR_SLEEP_SPEED_FACTOR * FAR_SLEEP_SPEED_FACTOR;
    LAST_APPLIED_QUOTA.store((u64::from(contact_quota) << 32) | u64::from(fracture_quota), Ordering::Relaxed);
    let mut contact_budget = contact_quota;
    let mut contact_quota_deferred = 0u32;
    let mut far_sleep_bodies = 0u64;
    let mut sleeping_pair_skips = 0u64;
    let mut far_hysteresis_holds = 0u64;
    for body in &mut w.sandbox.bodies {
        body.debt = (body.debt + dt).min(0.25);
    }
    let scale = w.voxel_scale.meters();
    #[cfg(feature = "multiplayer")]
    let remote_bounds: Vec<_> = w.multiplayer.iter().flat_map(|context| &context.players)
        .map(|target| (target.min / scale, target.max / scale))
        .collect();
    let mut ready_chunks = FastMap::default();
    let mut wake_chunks = FastSet::default();
    let mut terrain_chips = 0;
    // `--rigid-far-contact-quota` (0 = old path): bodies within 64 m always solve body-pair
    // contacts; far bodies solve up to the quota per tick, round-robin in body-index order.
    let far_body_quota = contact::rigid_far_contact_quota() as usize;
    let far_quota_plan = if far_body_quota > 0 {
        let eye = player.0 / scale;
        let range = FAR_CONTACT_RANGE_M / scale;
        let far: Vec<usize> = w.sandbox.bodies.iter().enumerate()
            .filter(|(_, b)| (b.origin.as_vec3() + b.position - eye).length_squared() > range * range)
            .map(|(i, _)| i)
            .collect();
        contact::far_quota_plan(w.sandbox.bodies.len(), &far, far_body_quota)
    } else {
        Vec::new()
    };
    contact::store_far_quota_stats(&far_quota_plan, w.sandbox.bodies.len());
    // Counted substep quota per tick; wall time no longer decides
    // which bodies step, so the result is repeatable.
    let mut quota = RIGID_STEP_QUOTA;
    for _ in 0..count {
        if w.sandbox.bodies.is_empty() || quota == 0 {
            break;
        }
        let index = if w.sandbox.rigid_near_first {
            // Nearest body that still owes time; ties go to the lower index.
            let eye = player.0 / scale;
            let mut best: Option<(usize, f32)> = None;
            for (i, b) in w.sandbox.bodies.iter().enumerate() {
                if b.debt <= 1e-6 { continue; }
                let d = (b.origin.as_vec3() + b.position - eye).length_squared();
                if best.is_none_or(|(_, bd)| d < bd) { best = Some((i, d)); }
            }
            match best { Some((i, _)) => i, None => break }
        } else {
            w.sandbox.body_cursor % w.sandbox.bodies.len()
        };
        let mut body = w.sandbox.bodies.remove(index);
        let held = w.sandbox.grip.filter(|grip| grip.holds(&body));
        ready_chunks.clear();
        let mut ready = true;
        for &(p, _) in &body.occupied {
            let coord = chunk(p);
            ready &= *ready_chunks.entry(coord).or_insert_with(|| s.request(w, coord));
        }
        if ready && !repair(&mut body, s, w) {
            continue;
        }
        if ready {
            if body.felled_tree && body.settle_time >= 0.9 {
                let cells: Vec<_> = body.occupied.iter().map(|(p, _)| *p).collect();
                if s.prepare(w, &cells) && crate::world::expedition::finish_tree(w, &mut body, blocks, chunks) {
                    continue;
                }
                body.debt = 0.0;
                w.sandbox.bodies.insert(index, body);
                w.sandbox.body_cursor = (index + 1) % w.sandbox.bodies.len();
                continue;
            }
            // A held assembly never sleeps, settles or rests on its support.
            if held.is_some() { body.settle_time = 0.0; }
            let (mass, rest_center, _) = body.mass_properties();
            let world_center = body.origin.as_vec3() + body.position + body.rotation * rest_center;
            let mut old: crate::fast_hash::FastSet<_> = body.occupied.iter().map(|(p, _)| *p).collect();
            let radius = body.voxels.iter().map(|(p, _)| (p.as_vec3() - rest_center).length())
                .fold(0.0_f32, f32::max);
            let can_rest = body.velocity.y <= 0.0 && body.velocity.y * scale > -0.5
                && body.angular.length() * radius * scale < 0.15;
            let grounded = held.is_none() && can_rest && supported(s, w, &body, &old, world_center);
            // Sleeping contraptions retain their identity. Recheck support so
            // digging out the ground wakes them; impulses reset settle_time.
            if body.settle_time >= 0.9 && body.velocity == Vec3::ZERO && body.angular == Vec3::ZERO {
                let flooded = if grounded && !body.was_submerged {
                    if sleep_flood_stagger_enabled()
                        && ((w.activity.tick as usize).wrapping_add(index) & 3) != 0
                    {
                        SLEEP_FLOOD_SKIPS.fetch_add(1, Ordering::Relaxed);
                        false
                    } else {
                        SLEEP_FLOOD_PROBES.fetch_add(1, Ordering::Relaxed);
                        body.occupied.iter().step_by(body.occupied.len().div_ceil(8).max(1))
                            .any(|(p, _)| DIRS.iter().any(|d| s.read(w, *p + *d).is_some_and(|(b, _)| b == B::Water)))
                    }
                } else {
                    false
                };
                // A body that went calm while wedged (centre outside its support hull, held by a
                // side contact) stays asleep while any cell still has ground under it; without
                // this it woke every tick and a collapse pile never slept.
                let wedged = !grounded && held.is_none() && can_rest
                    && touches_ground(s, w, &body, &old);
                if (grounded || wedged) && !body.was_submerged && !flooded {
                    LAST_SLEEP_CONTACT_SKIPS.fetch_add(1, Ordering::Relaxed);
                    body.debt = 0.0;
                    w.sandbox.bodies.insert(index, body);
                    w.sandbox.body_cursor = (index + 1) % w.sandbox.bodies.len();
                    continue;
                }
                body.settle_time = 0.0;
            }
            // Include tip speed in the sweep. Limit elapsed time instead of
            // allowing fast fragments to tunnel once the substep cap is hit.
            let sweep_speed = body.velocity.length() + body.angular.length() * radius + 5.0 * 9.81 / scale * 0.05;
            let dt = body.debt.min(1.0 / 20.0).min(16.0 / sweep_speed.max(1.0));
            body.debt -= dt;
            let entry_fall = (-body.velocity.y * scale).max(0.0);
            let mut acceleration = if held.is_some() { 0.0 } else { -9.81 / scale };
            let resting = grounded;
            let mut water_drag = 0.0;
            // Assemblies obey the same coarse buoyancy rule as the player:
            // wooden frames float, dense cores sink, and everything in water
            // loses speed to drag. This is sampled from the body's occupied
            // cells, so partial submersion settles instead of snapping.
            // Sample a bounded subset of the assembly instead of querying the
            // world for every voxel every tick. Eight probes are enough to
            // distinguish a floating edge from a fully submerged frame.
            let stride = body.occupied.len().div_ceil(8).max(1);
            let mut sampled = 0usize;
            let mut submerged = 0usize;
            for (p, _) in body.occupied.iter().step_by(stride) {
                sampled += 1;
                // The body's own cells contain structural blocks, not water, so
                // probe the six neighbours instead of the cell itself.
                if DIRS.iter().any(|d| w.get(*p + *d) == B::Water) {
                    submerged += 1;
                }
            }
            if submerged > 0 && sampled > 0 {
                if !body.was_submerged && body.velocity.y * scale < -1.2 {
                    let centre_cells = body
                        .occupied
                        .iter()
                        .map(|(p, _)| p.as_vec3() + Vec3::splat(0.5))
                        .sum::<Vec3>()
                        / body.occupied.len() as f32;
                    let centre = centre_cells * scale;
                    if let Some(surface) = w.water_surface_at(centre) {
                        let strength = ((-body.velocity.y * scale) / 9.0).clamp(0.22, 1.0);
                        w.adventure.splash(surface, strength);
                        w.disturb_water_surface(surface, strength);
                    }
                }
                let fraction = submerged as f32 / sampled as f32;
                let density_ratio = mass / body.voxels.len() as f32;
                acceleration += fraction * (1.0 - density_ratio).clamp(-1.0, 1.0) * 9.81 / scale * 4.0;
                water_drag = fraction * 2.4;
            }
            body.was_submerged = submerged > 0 && sampled > 0;
            let mut steps = ((sweep_speed * dt / 0.25).ceil() as usize).clamp(1, 64);
            // `--rigid-far-substep-cap`: one swept substep per tick beyond 64 m (default off).
            let beyond_far_range = (world_center * scale - player.0).length() > FAR_CONTACT_RANGE_M;
            if !beyond_far_range {
                // Report-only near-fidelity A/B: swept substeps planned within 64 m, either cap state.
                near_window_steps += steps as u64;
                near_state_hash = fold_near_hash(near_state_hash, body.position.to_array().into_iter()
                    .chain(body.rotation.to_array()).chain(body.velocity.to_array())
                    .chain(body.angular.to_array()).map(f32::to_bits));
            }
            if far_substep_cap && steps > 1 {
                if beyond_far_range {
                    far_substeps_saved += (steps - 1) as u64;
                    steps = 1;
                    far_substep_clamps += 1;
                } else {
                    // Report-only: near bodies that kept their full multi-substep sweep.
                    near_full_sweeps += 1;
                }
            }
            let tree = body.felled_tree;
            let mut proposed = Vec::with_capacity(body.voxels.len());
            let mut positions = Vec::with_capacity(body.voxels.len() * 2);
            let mut heat = Vec::with_capacity(body.voxels.len());
            let mut edits = Vec::with_capacity(body.voxels.len() * 2);
            let mut proposed_cells = FastSet::default();
            // Built only when a contact query needs it; other bodies do not move meanwhile.
            let mut owners_cache: Option<crate::fast_hash::FastMap<IVec3, usize>> = None;
            let mut support_contacts = contact::Manifold::default();
            if resting {
                let owners = owners_cache.get_or_insert_with(|| owner_map(&w.sandbox.bodies));
                support_contacts = support_manifold(s, w, &body, &old, owners);
                contact_patches += support_contacts.patch_count() as u64;
            }
            let mut fractured = false;
            let mut simulated = 0.0;
            for substep in 0..steps {
                if quota == 0 {
                    body.debt =
                        (body.debt + dt * (steps - substep) as f32 / steps as f32).min(0.25);
                    break;
                }
                quota -= 1;
                let h = dt / steps as f32;
                let previous_velocity = body.velocity;
                let previous_angular = body.angular;
                let previous_settle = body.settle_time;
                let support_checkpoint = support_contacts.checkpoint(&w.sandbox.bodies);
                // A fresh cut tips about the bottom of the trunk. Gravity
                // accelerates the tip until the tree comes off that pivot.
                let hinged = tree && body.voxels.len() > 1 && body.angular != Vec3::ZERO
                    && body.velocity.length() * scale < 1.5
                    && (body.rotation * Vec3::Y).y > 0.15 && !body.was_submerged;
                if hinged {
                    let arm = body.rotation * rest_center;
                    body.angular += arm.cross(Vec3::Y * acceleration) * h / arm.length_squared().max(1.0);
                }
                body.velocity.y = (body.velocity.y + acceleration * h).max(-30.0 / scale);
                body.velocity *= super::detmath::exp(-water_drag * h);
                body.angular *= super::detmath::exp(-(0.18 + water_drag * 0.7) * h);
                if let Some(grip) = held {
                    // Servo the held voxel toward the target. Collision still
                    // goes through the sweep below, so a held body cannot be
                    // pushed through terrain or the player.
                    let at = body.origin.as_vec3() + body.position
                        + body.rotation * body.voxels[grip.voxel].0.as_vec3() + Vec3::splat(0.5);
                    let want = ((grip.target - at) * GRIP_GAIN).clamp_length_max(GRIP_SPEED_M / scale);
                    let blend = 1.0 - super::detmath::exp(-GRIP_RATE * super::sandbox::Grip::authority(mass) * h);
                    body.velocity += (want - body.velocity) * blend;
                    body.angular *= super::detmath::exp(-GRIP_SPIN_DAMP * h);
                }
                if resting && !support_contacts.is_empty() {
                    let _ = contact::solve_support(&mut body, &mut w.sandbox.bodies, &support_contacts, scale);
                }
                let rotation =
                    (super::detmath::quat_from_scaled_axis(body.angular * h) * body.rotation).normalize();
                let voxel_rotation = super::sandbox::VoxelRotation::new(rotation);
                let position = if hinged {
                    body.velocity = if (rotation * Vec3::Y).y <= 0.15 {
                        body.angular.cross(rotation * rest_center)
                    } else {
                        Vec3::ZERO
                    };
                    body.position
                } else {
                    body.position + body.velocity * h + body.rotation * rest_center - rotation * rest_center
                };
                let base = body.origin + position.round().as_ivec3();
                proposed.clear();
                proposed.extend(body
                    .voxels
                    .iter()
                    .map(|&(p, b)| (base + voxel_rotation.apply(p), b)));
                if proposed == body.occupied {
                    advance(&mut body, position, rotation);
                    simulated += h;
                    continue;
                }
                let mut blocked = false;
                let mut loaded = true;
                let mut manifold = contact::Manifold::default();
                let origin_allowed = allowed(w, body.origin);
                for (voxel_index, &(p, _)) in proposed.iter().enumerate() {
                    let from = body.occupied[voxel_index].0;
                    if p == from { continue; }
                    if !origin_allowed || !allowed(w, p) {
                        blocked = true;
                        break;
                    }
                    let min = p.as_vec3();
                    let max = min + Vec3::ONE;
                    let occupied = min.cmplt(player.1).all() && max.cmpgt(player.0).all();
                    #[cfg(feature = "multiplayer")]
                    let occupied = occupied || remote_bounds.iter().any(|&(lo, hi)| min.cmplt(hi).all() && max.cmpgt(lo).all());
                    if occupied {
                        blocked = true;
                        break;
                    }
                    if old.contains(&p) { continue; }
                    let coord = chunk(p);
                    if !*ready_chunks.entry(coord).or_insert_with(|| s.request(w, coord)) {
                        loaded = false;
                        continue;
                    }
                    let Some((obstacle, _)) = s.read(w, p) else {
                        loaded = false;
                        continue;
                    };
                    if obstacle != B::Air {
                        blocked = true;
                        let direction = (from - p).as_vec3();
                        let axis = if direction.y.abs() >= direction.x.abs().max(direction.z.abs()) { 1 }
                            else if direction.x.abs() > direction.z.abs() { 0 } else { 2 };
                        let mut normal = Vec3::ZERO;
                        normal[axis] = direction[axis].signum();
                        if normal != Vec3::ZERO {
                            manifold.push(contact::Contact {
                                cell: from,
                                obstacle_cell: p,
                                other: owners_cache.get_or_insert_with(|| owner_map(&w.sandbox.bodies)).get(&p).copied(),
                                point: p.as_vec3() + Vec3::splat(0.5) + normal * 0.5,
                                normal, material: body.voxels[voxel_index].1, obstacle,
                            });
                        }
                    }
                }
                if !loaded {
                    support_checkpoint.restore(&mut w.sandbox.bodies);
                    body.velocity = previous_velocity;
                    body.angular = previous_angular;
                    body.settle_time = previous_settle;
                    body.debt = (body.debt + h * (steps - substep) as f32).min(0.25);
                    break;
                }
                if blocked {
                    // A felled trunk that lands hard splits into wood on impact
                    // rather than skidding on as one body. Below the threshold it
                    // keeps tipping and settles as before.
                    if hinged {
                        body.velocity = body.angular.cross(body.rotation * rest_center);
                    }
                    // A body that entered this substep calm (wedged on a side contact, not
                    // grounded) only meets one substep of gravity here; that contact keeps
                    // the settle timers like the resting support solve, so a pile can sleep.
                    // The end-of-tick calm check still resets them on real motion.
                    let gentle = held.is_none() && !hinged
                        && previous_velocity.length_squared() * scale * scale < 0.02
                        && previous_angular.length_squared() * radius.max(0.5).powi(2) * scale * scale < 0.02;
                    if far_cap && (world_center * scale - player.0).length() > FAR_CONTACT_RANGE_M {
                        far_deferred += u64::from(manifold.defer_far_pairs(&mut far_budget));
                    }
                    // `rigid_far_sleep_gate`: a calm body beyond 64 m leaves sleeping bodies
                    // asleep (fixed obstacle, no impulse); impacts still wake them.
                    if far_settle_on && gentle
                        && (world_center * scale - player.0).length() > FAR_SETTLE_RANGE_M
                    {
                        sleeping_pair_skips += u64::from(manifold.skip_sleeping_pairs(&w.sandbox.bodies));
                    }
                    if far_quota_plan.get(index) == Some(&2) {
                        let mut none_left = 0;
                        let skipped = u64::from(manifold.defer_far_pairs(&mut none_left));
                        far_deferred += skipped;
                        far_quota_pairs = far_quota_pairs.saturating_add(skipped);
                    }
                    if step_budget_on {
                        capped += u64::from(manifold.defer_pairs_by_body_key(&mut step_budget, &w.sandbox.bodies));
                    }
                    if contact_quota > 0 {
                        contact_quota_deferred = contact_quota_deferred.saturating_add(
                            manifold.defer_pairs_quota_carry(&mut contact_budget, &w.sandbox.bodies));
                    }
                    let impact = if gentle {
                        contact::solve_support(&mut body, &mut w.sandbox.bodies, &manifold, scale)
                    } else {
                        contact::solve(&mut body, &mut w.sandbox.bodies, &manifold, scale)
                    };
                    let chipped = terrain_chips < 2 && impact.is_some_and(|hit| {
                        let Some((p, normal)) = hit.terrain else { return false };
                        if hit.speed < 5.0 || hit.energy < 10.0 { return false; }
                        let hardness = w.get(p).material().physics.hardness.max(0.0);
                        hit.speed > 5.0 + 2.0 * hardness && hit.energy > 10.0 + 10.0 * hardness
                            && crate::world::expedition::eject_terrain(
                                w, p, normal, (hit.speed * 0.3).min(4.0))
                    });
                    terrain_chips += usize::from(chipped);
                    if tree && impact.is_some_and(|i| {
                        i.speed > FELL_BREAK_SPEED_M && i.terrain.is_none_or(|(p, _)| {
                            let obstacle = w.get(p);
                            obstacle.is_solid() && !matches!(obstacle, B::Leaves | B::PineLeaves | B::PalmLeaves)
                        })
                    }) {
                        body.settle_time = 0.9;
                        break;
                    }
                    if let Some(impact) = impact {
                        if bounded_fracture {
                            fracture::enqueue(&body, impact);
                        } else if fracture::split(&mut body, &mut w.sandbox.bodies, impact) {
                            fractured = true;
                            body.debt = (body.debt + h * (steps - substep - 1) as f32).min(0.25);
                            break;
                        }
                    }
                    if chipped {
                        // The next sweep must rebuild its body ownership index.
                        body.debt = (body.debt + h * (steps - substep - 1) as f32).min(0.25);
                        simulated += h;
                        break;
                    }
                    if manifold.is_empty() {
                        body.velocity = Vec3::ZERO;
                        if tree {
                            body.angular = Vec3::ZERO;
                        }
                        simulated += h;
                        break;
                    }
                    // Keep the last collision-free pose, but spend the next
                    // sweep on the resolved velocity so tangential motion slides.
                    simulated += h;
                    continue;
                }
                {
                    edits.clear();
                    proposed_cells.clear();
                    proposed_cells.extend(proposed.iter().map(|&(p, _)| p));
                    // Only the changed boundary touches the expensive world
                    // setter. Interior cells retain their material and light.
                    edits.extend(body.occupied.iter()
                        .filter(|(p, _)| !proposed_cells.contains(p))
                        .map(|(p, _)| (*p, B::Air)));
                    edits.extend(proposed.iter().zip(&body.occupied).filter_map(|(&(p, b), &(from, _))| {
                        (p != from && (!old.contains(&p) || s.read(w, p).is_some_and(|(id, _)| id != b)))
                            .then_some((p, b))
                    }));
                    positions.clear();
                    positions.extend(edits.iter().map(|(p, _)| *p));
                    let has_heat = !w.sandbox.cells.is_empty();
                    if !admit_motion(w, &positions, &mut wake_chunks)
                        || !s.prepare(w, &positions)
                    {
                        support_checkpoint.restore(&mut w.sandbox.bodies);
                        body.velocity = previous_velocity;
                        body.angular = previous_angular;
                        body.settle_time = previous_settle;
                        body.debt = (body.debt + h * (steps - substep) as f32).min(0.25);
                        break;
                    }
                    if has_heat {
                        // Only recorded heat follows the material. Ambient
                        // temperature is sampled at the new position.
                        heat.clear();
                        heat.extend(body.occupied.iter().map(|(p, _)| w.sandbox.cells.get(&super::sandbox::key(*p)).copied()));
                    }
                    w.set_many(&edits);
                    if has_heat {
                        for &(p, _) in &body.occupied {
                            w.sandbox.cells.remove(&super::sandbox::key(p));
                        }
                        for (&(p, _), &state) in proposed.iter().zip(&heat) {
                            if let Some(state) = state {
                                w.sandbox.set(p, state);
                            } else {
                                w.sandbox.cells.remove(&super::sandbox::key(p));
                            }
                        }
                    }
                    for &(p, _) in &edits {
                        blocks.insert(p);
                        crate::world::mark_chunk_and_neighbors_dirty(chunks, p);
                    }
                    std::mem::swap(&mut body.occupied, &mut proposed);
                    if held.is_some() && let Some(grip) = &mut w.sandbox.grip {
                        grip.cell = body.occupied[grip.voxel].0;
                    }
                    old.clear();
                    old.extend(body.occupied.iter().map(|(p, _)| *p));
                    if resting {
                        let owners = owners_cache.get_or_insert_with(|| owner_map(&w.sandbox.bodies));
                        support_contacts = support_manifold(s, w, &body, &old, owners);
                    }
                }
                advance(&mut body, position, rotation);
                simulated += h;
            }
            // Falling bodies crush creatures they land on: damage scales with
            // fall speed and mass (voxel count), and needs a hard impact.
            if entry_fall > 3.0 && !body.occupied.is_empty() {
                let mut lo = Vec3::splat(f32::MAX);
                let mut hi = Vec3::splat(f32::MIN);
                for (p, _) in &body.occupied {
                    lo = lo.min(p.as_vec3());
                    hi = hi.max(p.as_vec3() + Vec3::ONE);
                }
                let damage = (entry_fall - 3.0) * (body.occupied.len() as f32).sqrt() * 0.5;
                let hit = crate::world::adventure::crush_enemies(&mut w.adventure.enemies, lo, hi, scale, damage);
                if hit > 0 {
                    // Creatures absorb momentum: the body is slowed by the impact.
                    body.velocity *= 0.6;
                    body.angular *= 0.8;
                }
            }
            if fractured {
                w.sandbox.bodies.insert(index, body);
                w.sandbox.body_cursor = (index + 1) % w.sandbox.bodies.len();
                continue;
            }
            let felled_tree = body.felled_tree;
            // Debris from a cracked crater keeps its blocks and simply stops being a body.
            let debris = body.voxels.iter().any(|(_, b)| !structural(*b));
            if felled_tree || debris {
                let calm =
                    body.velocity.length_squared() * scale * scale < 0.12
                    && body.angular.length_squared() * radius.max(0.5).powi(2) * scale * scale < 0.06;
                if body.settle_time < 0.9 {
                    body.settle_time = if calm { body.settle_time + simulated } else { 0.0 };
                }
                if body.settle_time >= 0.9 {
                    if felled_tree {
                        body.velocity = Vec3::ZERO;
                        body.angular = Vec3::ZERO;
                    } else {
                        for (p, _) in body.occupied {
                            w.activity.wake(p);
                        }
                        continue;
                    }
                }
            } else {
                // `--rigid-contact-budget`: 2x speed thresholds beyond 48 m; contacts, edits and
                // impulses still reset settle_time, so far bodies wake as before.
                let sleep_sq = if contact_budget_on
                    && (world_center * scale - player.0).length() > FAR_SLEEP_RANGE_M
                { far_sleep_bodies += 1; far_sleep_sq } else { 1.0 };
                let calm = body.velocity.length_squared() * scale * scale < 0.02 * sleep_sq
                    && body.angular.length_squared() * radius.max(0.5).powi(2) * scale * scale < 0.02 * sleep_sq;
                let was_awake = body.settle_time < 0.9;
                // `rigid_far_sleep_gate` hysteresis: beyond 64 m a body already counting calm steps
                // keeps its count while under 2x the calm thresholds (the wake band); sleep itself
                // still needs the 0.02 test below. Within 64 m nothing changes.
                let far_hold = !calm && far_settle_on && held.is_none() && body.settle_time > 0.0
                    && body.velocity.length_squared() * scale * scale < 0.02 * FAR_WAKE_BAND_SQ
                    && body.angular.length_squared() * radius.max(0.5).powi(2) * scale * scale < 0.02 * FAR_WAKE_BAND_SQ
                    && (world_center * scale - player.0).length() > FAR_SETTLE_RANGE_M;
                if far_hold { far_hysteresis_holds += 1; }
                body.settle_time = if calm || far_hold { body.settle_time + simulated } else { 0.0 };
                // `--rigid-step-budget`: sleep after 20 fixed ticks with linear and angular
                // speed under 0.02 (woken by contacts/edits that reset settle_time).
                if step_budget_on && was_awake && body.settle_time > 0.0 && body.settle_time < 0.9
                    && body.velocity.length() * scale < SETTLE_SLEEP_SPEED
                    && body.angular.length() < SETTLE_SLEEP_SPEED
                    && body.settle_time >= SETTLE_SLEEP_TICKS as f32 / 120.0
                {
                    body.settle_time = 0.9;
                    settle_sleeps += 1;
                }
                // `--rigid-far-sleep`: beyond 64 m, sleep after 30 calm fixed steps under
                // 0.02 m/s and 0.02 rad/s; within 64 m the rules above are unchanged.
                if far_settle_on && held.is_none() && body.settle_time > 0.0 && body.settle_time < 0.9
                    && body.settle_time >= FAR_SETTLE_TICKS as f32 / 120.0
                    && body.velocity.length() * scale < SETTLE_SLEEP_SPEED
                    && body.angular.length() < SETTLE_SLEEP_SPEED
                    && (world_center * scale - player.0).length() > FAR_SETTLE_RANGE_M
                {
                    body.settle_time = 0.9;
                    far_settle_sleeps += 1;
                }
                if body.settle_time >= 0.9 && !body.was_submerged {
                    body.velocity = Vec3::ZERO;
                    body.angular = Vec3::ZERO;
                }
            }
        }
        w.sandbox.bodies.insert(index, body);
        w.sandbox.body_cursor = (index + 1) % w.sandbox.bodies.len();
    }
    if bounded_fracture {
        fracture::drain(&mut w.sandbox.bodies, player.0 / scale, w.seed, fracture_quota);
    } else {
        fracture::discard_pending();
    }
    contact::store_far_quota_pairs(far_quota_pairs);
    store_counters(&w.sandbox.bodies, contact_patches, far_deferred);
    contact::store_contact_quota_stats(contact_quota.saturating_sub(contact_budget), contact_quota_deferred);
    LAST_CAPPED.store(capped, Ordering::Relaxed);
    LAST_FAR_SLEEP_BODIES.store(far_sleep_bodies, Ordering::Relaxed);
    LAST_SLEEPING_PAIR_SKIPS.store(sleeping_pair_skips, Ordering::Relaxed);
    TOTAL_SLEEPING_PAIR_SKIPS.fetch_add(sleeping_pair_skips, Ordering::Relaxed);
    LAST_SETTLE_SLEEPS.store(settle_sleeps, Ordering::Relaxed);
    LAST_FAR_SETTLE_SLEEPS.store(far_settle_sleeps, Ordering::Relaxed);
    LAST_FAR_HYSTERESIS_HOLDS.store(far_hysteresis_holds, Ordering::Relaxed);
    TOTAL_FAR_HYSTERESIS_HOLDS.fetch_add(far_hysteresis_holds, Ordering::Relaxed);
    TOTAL_FAR_SETTLE_SLEEPS.fetch_add(far_settle_sleeps, Ordering::Relaxed);
    LAST_FAR_SUBSTEP_CLAMPS.store(far_substep_clamps, Ordering::Relaxed);
    TOTAL_FAR_SUBSTEP_CLAMPS.fetch_add(far_substep_clamps, Ordering::Relaxed);
    LAST_FAR_SUBSTEPS_SAVED.store(far_substeps_saved, Ordering::Relaxed);
    TOTAL_FAR_SUBSTEPS_SAVED.fetch_add(far_substeps_saved, Ordering::Relaxed);
    LAST_NEAR_FULL_SWEEPS.store(near_full_sweeps, Ordering::Relaxed);
    TOTAL_NEAR_FULL_SWEEPS.fetch_add(near_full_sweeps, Ordering::Relaxed);
    TOTAL_CAPPED.fetch_add(capped, Ordering::Relaxed);
    TOTAL_SETTLE_SLEEPS.fetch_add(settle_sleeps, Ordering::Relaxed);
    // Rigid substeps spent this tick (quota counts down from the cap).
    let spent = RIGID_STEP_QUOTA.saturating_sub(quota);
    LAST_SUBSTEPS.store(spent as u64, Ordering::Relaxed);
    store_tick_time(tick_started);
    if rigid_far_substep_cap_enabled() != WINDOW_CAP_ON.load(Ordering::Relaxed) {
        WINDOW_CAP_MIXED.store(true, Ordering::Relaxed);
    }
    WINDOW_TICKS.fetch_add(1, Ordering::Relaxed);
    WINDOW_SUBSTEPS.fetch_add(spent as u64, Ordering::Relaxed);
    WINDOW_NEAR_SUBSTEPS.fetch_add(near_window_steps, Ordering::Relaxed);
    WINDOW_NEAR_HASH.store(near_state_hash, Ordering::Relaxed);
    WINDOW_TICK_US.fetch_add(LAST_TICK_US.load(Ordering::Relaxed), Ordering::Relaxed);
    if !far_quota_plan.is_empty() {
        // Report only: wall time of ticks planned under the far-body quota.
        contact::store_far_quota_tick_us(u64::try_from(tick_started.elapsed().as_micros()).unwrap_or(u64::MAX));
    }
    u32::try_from(spent).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod felling_tests {
    use super::*;
    use crate::fluid::VoxelScalePreset;
    use crate::simulation::sandbox::RigidBody;
    use crate::world::{World, WorldType};


    /// A felled trunk dropped from height breaks into wood; a slow one does not.
    fn fall(speed_voxels: f32) -> (usize, usize) {
        let mut world = World::with_seed(WorldType::Superflat, VoxelScalePreset::OneMeter, 3);
        let base = IVec3::new(0, 60, 0);
        let voxels: Vec<_> = (0..4).map(|y| (IVec3::new(0, y, 0), B::Log)).collect();
        let occupied: Vec<_> = voxels.iter().map(|(p, b)| (base + *p, *b)).collect();
        world.set_many(&occupied.iter().map(|(p, _)| (*p, B::Air)).collect::<Vec<_>>());
        world.set_many(&occupied);
        world.sandbox.bodies.push(RigidBody {
            felled_tree: true,
            origin: base,
            position: Vec3::ZERO,
            velocity: Vec3::new(0.0, -speed_voxels, 0.0),
            rotation: glam::Quat::IDENTITY,
            angular: Vec3::ZERO,
            debt: 0.0,
            settle_time: 0.0,
            was_submerged: false,
            voxels: voxels.clone(),
            occupied,
        });
        // Simulation only runs on resident chunks. Make the column from the
        // floor to the trunk resident, the same way player edits do.
        world.set_many(&[(IVec3::new(0, 2, 0), B::Stone), (IVec3::new(0, 40, 0), B::Stone)]);
        let before = world.inventory.dropped.len();
        let mut sources = Residency::default();
        let (mut blocks, mut chunks) = (HashSet::new(), HashSet::new());
        for _ in 0..200 {
            tick(
                &mut sources,
                &mut world,
                1.0 / 60.0,
                (Vec3::splat(1000.0), Vec3::splat(1001.0)),
                &mut blocks,
                &mut chunks,
            );
        }
        (world.sandbox.bodies.len(), world.inventory.dropped.len() - before)
    }

    #[test]
    fn hard_landing_breaks_felled_trunk_into_wood() {
        // 3 m/s is the threshold; 20 voxels/s at 1 m voxels is 20 m/s.
        let (bodies, _) = fall(20.0);
        assert_eq!(bodies, 0, "hard landing should dissolve the body");
    }
}
