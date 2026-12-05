//! Window-loop side of the simulation thread.
//!
//! First window slice. The fixed steps still run inline in the frame loop;
//! each step publishes a small immutable pose here and the
//! drawn camera position blends the two newest (`fixed::blend_offset`); view
//! direction is not blended. Nothing reads a clock: the tick is a count
//! of published steps. The headless driver (`headless/threaded.rs`) already
//! runs its steps on a thread; moving the window steps there comes next.
use glam::{DVec3, Vec3};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// Drawn camera position blends the two newest step poses, so motion is even
/// at any frame rate instead of hopping in whole 1/120 s steps. On by default;
/// `VOXEL_CAMERA_BLEND=0` draws the stepped position for A/B.
pub(crate) fn blend_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("VOXEL_CAMERA_BLEND").is_none_or(|v| v != "0"))
}

/// The player after one fixed step. Copied out, so a reader never touches the world.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Pose {
    /// Steps published before this one.
    pub tick: u64,
    /// Voxel units, as `Player::precise_pos`.
    pub pos: DVec3,
    pub vel: Vec3,
    /// Radians.
    pub yaw: f32,
    pub pitch: f32,
    /// Eye minus `pos`, voxel units: crouch, slide drop, step and landing springs.
    pub lift: DVec3,
    /// Camera roll, radians, and lens widening, degrees.
    pub roll: f32,
    pub fov: f32,
    /// Something moved the player between steps: do not blend across it.
    pub cut: bool,
}

/// Newest last. Two, so a reader can blend from one to the next.
static POSES: Mutex<Option<[Pose; 2]>> = Mutex::new(None);

/// Publishes the pose a step ended on. `start` is where that step began; if it
/// is not where the previous step ended, the player was moved outside a step.
pub(crate) fn publish(start: DVec3, mut new: Pose) {
    let mut poses = POSES.lock().unwrap_or_else(PoisonError::into_inner);
    let next = match *poses {
        Some([_, last]) => {
            new.tick = last.tick.wrapping_add(1);
            new.cut = last.pos != start;
            [last, new]
        }
        None => {
            new.tick = 0;
            new.cut = false;
            [new, new]
        }
    };
    *poses = Some(next);
}

/// The two newest poses, or none before the first step.
pub(crate) fn latest() -> Option<[Pose; 2]> {
    *POSES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Test load for the row's acceptance check: `VOXEL_SIM_STEP_LOAD_MS=1..=8`
/// makes every window step cost that much longer. Zero (the default) adds
/// nothing. Read once.
fn step_load_ms() -> u64 {
    static LOAD: OnceLock<u64> = OnceLock::new();
    *LOAD.get_or_init(|| {
        std::env::var("VOXEL_SIM_STEP_LOAD_MS").ok().and_then(|v| v.parse::<u64>().ok()).map_or(0, |ms| ms.min(8))
    })
}

static STEPS: AtomicU64 = AtomicU64::new(0);
/// `frame_steps` of the last finished threaded headless run (0 = none). Reporting only.
pub(crate) static HEADLESS_FRAME_STEPS: AtomicU64 = AtomicU64::new(0);
static STEP_MICROS: AtomicU64 = AtomicU64::new(0);
static STEP_PEAK_MICROS: AtomicU64 = AtomicU64::new(0);

/// Ends one window step that began at `began`: spends the test load, then
/// records what the step cost the frame thread. Measurement only; nothing in
/// the simulation reads it.
pub(crate) fn end_inline_step(began: Instant) {
    let load = Duration::from_millis(step_load_ms());
    if !load.is_zero() {
        let until = Instant::now() + load;
        while Instant::now() < until {
            std::hint::spin_loop();
        }
    }
    let micros = u64::try_from(began.elapsed().as_micros()).unwrap_or(u64::MAX);
    STEPS.fetch_add(1, Ordering::Relaxed);
    STEP_MICROS.fetch_add(micros, Ordering::Relaxed);
    STEP_PEAK_MICROS.fetch_max(micros, Ordering::Relaxed);
    FRAME_MICROS.fetch_add(micros, Ordering::Relaxed);
    if SAMPLING.load(Ordering::Relaxed) {
        record_sample(micros);
    }
}

/// Steps from the headless simulation thread that reached the ring.
static HEADLESS_SAMPLED: AtomicU64 = AtomicU64::new(0);

/// Ends one headless thread step that began at `began`. It adds the step to
/// the same percentile ring as window steps, and only while sampling is on.
/// It does not add the test load or touch the window totals. Reporting only:
/// the step result, tick and digest never read it.
pub(crate) fn end_headless_step(began: Instant) {
    if SAMPLING.load(Ordering::Relaxed) {
        HEADLESS_SAMPLED.fetch_add(1, Ordering::Relaxed);
        record_sample(u64::try_from(began.elapsed().as_micros()).unwrap_or(u64::MAX));
    }
}

/// Recent step durations kept for percentiles. Reporting only: no simulation
/// state, digest or step count ever reads these samples or the switch.
const RING_LEN: usize = 512;
/// One fixed step at 120 Hz, in microseconds; longer steps count as over budget.
const STEP_BUDGET_US: u64 = 1_000_000 / 120;

struct StepRing {
    micros: [u64; RING_LEN],
    next: usize,
    len: usize,
}

static RING: Mutex<StepRing> = Mutex::new(StepRing { micros: [0; RING_LEN], next: 0, len: 0 });
/// Off by default (zero cost). Turned on by the first workbench `report()`.
static SAMPLING: AtomicBool = AtomicBool::new(false);

/// Turns step-duration sampling on or off. Reporting only.
pub(crate) fn set_sampling(on: bool) {
    // A forced-off run keeps the ring empty so its digest can be compared with
    // a sampled run of the same script.
    let on = on && sampling_allowed();
    let was = SAMPLING.swap(on, Ordering::Relaxed);
    if on && !was {
        // Window steps that ran before this turn-on and never reached the ring.
        UNSAMPLED_BEFORE_ON.store(STEPS.load(Ordering::Relaxed), Ordering::Relaxed);
    }
}

/// `VOXEL_SIM_STEP_SAMPLING=0` keeps sampling off even with a workbench
/// session, for the sampled-versus-unsampled digest comparison. Any other
/// value, or none (the default), allows it. Read once. Reporting only.
fn sampling_allowed() -> bool {
    static ALLOWED: OnceLock<bool> = OnceLock::new();
    *ALLOWED.get_or_init(|| std::env::var("VOXEL_SIM_STEP_SAMPLING").map_or(true, |v| v.trim() != "0"))
}

/// Window step count when sampling last turned on. Reporting only.
static UNSAMPLED_BEFORE_ON: AtomicU64 = AtomicU64::new(0);

/// Steps sampled since sampling turned on, and how many of them ran over
/// budget. Reporting only, like the ring.
static SAMPLED: AtomicU64 = AtomicU64::new(0);
static SAMPLED_OVER: AtomicU64 = AtomicU64::new(0);

/// Slowest sampled step since the previous report, across every new step even
/// when the ring dropped it. Reporting only.
static MAX_SINCE_REPORT: AtomicU64 = AtomicU64::new(0);

fn record_sample(micros: u64) {
    SAMPLED.fetch_add(1, Ordering::Relaxed);
    MAX_SINCE_REPORT.fetch_max(micros, Ordering::Relaxed);
    if micros > STEP_BUDGET_US {
        SAMPLED_OVER.fetch_add(1, Ordering::Relaxed);
    }
    let mut ring = RING.lock().unwrap_or_else(PoisonError::into_inner);
    let at = ring.next % RING_LEN;
    if let Some(slot) = ring.micros.get_mut(at) {
        *slot = micros;
    }
    ring.next = (at + 1) % RING_LEN;
    ring.len = (ring.len + 1).min(RING_LEN);
}

/// `SAMPLED` at the previous report, so one report can describe only the steps
/// since the last one (before and after a load). Reporting only.
static SAMPLED_AT_LAST_REPORT: AtomicU64 = AtomicU64::new(0);
/// `HEADLESS_SAMPLED` at the previous report. Reporting only.
static HEADLESS_AT_LAST_REPORT: AtomicU64 = AtomicU64::new(0);
/// `SAMPLED_OVER` at the previous report. Reporting only.
static OVER_AT_LAST_REPORT: AtomicU64 = AtomicU64::new(0);

/// The newest `count` ring samples (at most the ring length), sorted.
fn newest_sorted(count: usize) -> Vec<u64> {
    let ring = RING.lock().unwrap_or_else(PoisonError::into_inner);
    let k = count.min(ring.len);
    let mut out: Vec<u64> = (0..k)
        .filter_map(|i| ring.micros.get((ring.next + RING_LEN - k + i) % RING_LEN).copied())
        .collect();
    out.sort_unstable();
    out
}

/// p50, p95, max and over-budget per 1,000 over the steps sampled since the
/// previous report (capped by the ring), then moves the mark to now.
fn since_last_report() -> serde_json::Value {
    let now = SAMPLED.load(Ordering::Relaxed);
    let new = now.saturating_sub(SAMPLED_AT_LAST_REPORT.swap(now, Ordering::Relaxed));
    let headless_now = HEADLESS_SAMPLED.load(Ordering::Relaxed);
    let headless_new = headless_now.saturating_sub(HEADLESS_AT_LAST_REPORT.swap(headless_now, Ordering::Relaxed));
    // Over-budget steps across every new step, even ones the ring dropped.
    let over_now = SAMPLED_OVER.load(Ordering::Relaxed);
    let over_all = over_now.saturating_sub(OVER_AT_LAST_REPORT.swap(over_now, Ordering::Relaxed));
    let samples = newest_sorted(usize::try_from(new).unwrap_or(RING_LEN));
    let n = samples.len();
    let at = |q: usize| if n == 0 { 0 } else { samples.get((n - 1) * q / 100).copied().unwrap_or(0) };
    let over = samples.iter().filter(|&&us| us > STEP_BUDGET_US).count();
    let mean = samples.iter().sum::<u64>().checked_div(n as u64).unwrap_or(0);
    let max_all = MAX_SINCE_REPORT.swap(0, Ordering::Relaxed);
    serde_json::json!({
        "max_all_us": max_all,
        // The acceptance figure: p95 of the new steps fits one 120 Hz step.
        "p95_within_budget": at(95) <= STEP_BUDGET_US,
        "over_budget_all": over_all,
        "over_budget_all_per_1000": over_all.saturating_mul(1000).checked_div(new).unwrap_or(0),
        "mean_us": mean,
        "budget_us": STEP_BUDGET_US,
        "new_sampled": new,
        "headless_new": headless_new,
        "window_new": new.saturating_sub(headless_new),
        "over_budget": over,
        // More steps ran than the ring holds: the figures cover only the newest.
        "truncated": new > RING_LEN as u64,
        "p99_us": at(99),
        "samples": n,
        "p50_us": at(50),
        "p95_us": at(95),
        "p95_ms": at(95) as f64 / 1000.0,
        "max_us": samples.last().copied().unwrap_or(0),
        "over_budget_per_1000": if n == 0 { 0 } else { over * 1000 / n },
    })
}

/// p50, p95, max and over-budget steps per 1,000 over the ring.
fn percentiles() -> serde_json::Value {
    let samples = newest_sorted(RING_LEN);
    let n = samples.len();
    let at = |q: usize| if n == 0 { 0 } else { samples.get((n - 1) * q / 100).copied().unwrap_or(0) };
    let over = samples.iter().filter(|&&us| us > STEP_BUDGET_US).count();
    let sampled = SAMPLED.load(Ordering::Relaxed);
    let sampled_over = SAMPLED_OVER.load(Ordering::Relaxed);
    serde_json::json!({
        "p95_ms": at(95) as f64 / 1000.0,
        "p99_us": at(99),
        "sampled_total": sampled,
        "over_budget_total": sampled_over,
        "over_budget_total_per_1000": sampled_over.saturating_mul(1000).checked_div(sampled).unwrap_or(0),
        "sampling": SAMPLING.load(Ordering::Relaxed),
        "sampling_allowed": sampling_allowed(),
        "headless_sampled_total": HEADLESS_SAMPLED.load(Ordering::Relaxed),
        "unsampled_window_steps": UNSAMPLED_BEFORE_ON.load(Ordering::Relaxed),
        "ring_capacity": RING_LEN,
        "samples": n,
        "budget_us": STEP_BUDGET_US,
        "p50_us": at(50),
        "p95_us": at(95),
        "max_us": samples.last().copied().unwrap_or(0),
        "over_budget_per_1000": if n == 0 { 0 } else { over * 1000 / n },
    })
}

static FRAME_MICROS: AtomicU64 = AtomicU64::new(0);
static FRAME_PEAK_MICROS: AtomicU64 = AtomicU64::new(0);
static FRAME_TOTAL_MICROS: AtomicU64 = AtomicU64::new(0);
static FRAMES: AtomicU64 = AtomicU64::new(0);
static DEFERRED: AtomicU64 = AtomicU64::new(0);

/// Called once per frame before its steps: closes the previous frame's step
/// cost into the per-frame totals. Measurement only.
pub(crate) fn begin_frame_steps() {
    let spent = FRAME_MICROS.swap(0, Ordering::Relaxed);
    if spent != 0 {
        FRAMES.fetch_add(1, Ordering::Relaxed);
        FRAME_TOTAL_MICROS.fetch_add(spent, Ordering::Relaxed);
        FRAME_PEAK_MICROS.fetch_max(spent, Ordering::Relaxed);
    }
}

/// Steps a frame pushed to later frames because its time budget ran out.
pub(crate) fn note_deferred(steps: u64) {
    DEFERRED.fetch_add(steps, Ordering::Relaxed);
}

/// Where window steps run and what they have cost the frame thread so far.
pub(crate) fn report() -> serde_json::Value {
    // Only the workbench asks for this report, so a query means a session is
    // connected: start sampling from here on.
    set_sampling(true);
    let steps = STEPS.load(Ordering::Relaxed);
    serde_json::json!({
        "inline": true,
        "load_ms": step_load_ms(),
        "steps": steps,
        "mean_us": STEP_MICROS.load(Ordering::Relaxed).checked_div(steps).unwrap_or(0),
        "peak_us": STEP_PEAK_MICROS.load(Ordering::Relaxed),
        "frames_with_steps": FRAMES.load(Ordering::Relaxed),
        "frame_mean_us": FRAME_TOTAL_MICROS.load(Ordering::Relaxed).checked_div(FRAMES.load(Ordering::Relaxed)).unwrap_or(0),
        "frame_peak_us": FRAME_PEAK_MICROS.load(Ordering::Relaxed),
        "deferred_steps": DEFERRED.load(Ordering::Relaxed),
        "pose_tick": latest().map(|[_, newest]| newest.tick),
        "recent": percentiles(),
        "since_last_report": since_last_report(),
    })
}

/// Signed shortest turn from one angle to another, in radians.
fn turn(from: f32, to: f32) -> f32 {
    let d = (to - from).rem_euclid(std::f32::consts::TAU);
    if d > std::f32::consts::PI { d - std::f32::consts::TAU } else { d }
}

/// `a` at 0, `b` at 1. A cut, or an alpha that is not a number, gives `b`.
pub(crate) fn lerp(a: &Pose, b: &Pose, alpha: f32) -> Pose {
    if b.cut || !alpha.is_finite() {
        return *b;
    }
    let t = alpha.clamp(0.0, 1.0);
    Pose {
        tick: b.tick,
        pos: a.pos.lerp(b.pos, f64::from(t)),
        vel: a.vel.lerp(b.vel, t),
        yaw: a.yaw + turn(a.yaw, b.yaw) * t,
        pitch: a.pitch + (b.pitch - a.pitch) * t,
        lift: a.lift.lerp(b.lift, f64::from(t)),
        roll: a.roll + (b.roll - a.roll) * t,
        fov: a.fov + (b.fov - a.fov) * t,
        cut: false,
    }
}
