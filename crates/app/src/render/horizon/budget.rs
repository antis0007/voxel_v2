//! One publication allowance per request, selected from one observed snapshot.
//! The procedural representation keeps its192MiB cap. Headroom is NOT reserved.
const MIB: usize = 1024 * 1024;
pub(super) const BASE_LIMIT: usize = 192*MIB;
pub(super) const MAX_PUBLICATION_LIMIT: usize = 512*MIB;
const TIERS: [usize;6] = [BASE_LIMIT,256*MIB,320*MIB,384*MIB,448*MIB,MAX_PUBLICATION_LIMIT];
const EDIT_SCRATCH: usize = 64*MIB;
const MAX_SAMPLE_AGE_MS: u64 = 5_000;

#[derive(Clone,Copy)]
struct Headroom {
    gpu_live: bool, gpu_age_ms: Option<u64>, gpu_budget: usize,
    gpu_usage: usize, gpu_policy: usize, cpu_available: Option<usize>,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) enum Denied { GpuUnknown,GpuStale,GpuPolicy,GpuPressure,CpuUnknown,CpuPressure }
impl Denied {
    pub fn label(self) -> &'static str { match self {
        Self::GpuUnknown=>"gpu_headroom_unknown",Self::GpuStale=>"gpu_sample_stale",
        Self::GpuPolicy=>"gpu_policy_ceiling",Self::GpuPressure=>"gpu_memory_pressure",
        Self::CpuUnknown=>"cpu_headroom_unknown",Self::CpuPressure=>"cpu_memory_pressure",
    } }
}
#[derive(Clone,Copy,Debug)]
pub(super) struct Decision { pub limit: usize, pub denial: Option<Denied> }
#[derive(Clone,Copy)]
enum Phase { Build { retained_base: usize }, Upload { unallocated_gpu: usize } }
fn cpu_build_peak(limit: usize, retained_base: usize) -> usize {
    // 2xbase capacity +2L source +2L destination +L realloc overlap +2L
    // weld/remap workspace +2xowner scratch +L margin. Credit only actual
    // retained capacity of the exact reusable base, once; Arcs are not summed.
    (2*BASE_LIMIT).saturating_add(limit.saturating_mul(8))
        .saturating_add(2*EDIT_SCRATCH).saturating_sub(retained_base.min(2*BASE_LIMIT))
}
fn admission_at(h: Headroom, phase: Phase, limit: usize) -> Result<(),Denied> {
    debug_assert!((BASE_LIMIT..=MAX_PUBLICATION_LIMIT).contains(&limit));
    if !h.gpu_live { return Err(Denied::GpuUnknown); }
    let Some(age) = h.gpu_age_ms else { return Err(Denied::GpuUnknown) };
    if age>MAX_SAMPLE_AGE_MS { return Err(Denied::GpuStale); }
    if h.gpu_policy<limit { return Err(Denied::GpuPolicy); }
    let reserve=(h.gpu_budget/5).max(512*MIB);
    let free=h.gpu_budget.saturating_sub(h.gpu_usage).saturating_sub(reserve);
    let gpu_remaining=match phase {
        Phase::Build {..}=>3*limit,
        Phase::Upload {unallocated_gpu}=>unallocated_gpu.saturating_add(limit+16*MIB),
    };
    if free<gpu_remaining { return Err(Denied::GpuPressure); }
    let available=h.cpu_available.ok_or(Denied::CpuUnknown)?;
    let cpu_remaining=match phase {
        Phase::Build {retained_base}=>cpu_build_peak(limit,retained_base),
        Phase::Upload {..}=>2*limit,
    };
    if available<cpu_remaining { return Err(Denied::CpuPressure); }
    Ok(())
}
fn select(h: Headroom, retained_base: usize) -> Decision {
    // Every tier uses the SAME snapshot. No allocations are made by selection.
    let phase=Phase::Build {retained_base};
    for limit in TIERS.into_iter().rev().filter(|&limit|limit>BASE_LIMIT) {
        if admission_at(h,phase,limit).is_ok() { return Decision {limit,denial:None}; }
    }
    Decision {limit:BASE_LIMIT,denial:admission_at(h,phase,TIERS[1]).err()}
}
fn observe() -> Headroom {
    let gpu=crate::render::gpu_residency_status();
    let bytes=|mib:usize|mib.saturating_mul(MIB);
    Headroom {
        gpu_live:gpu.detected&&gpu.live,gpu_age_ms:gpu.sample_age_ms,
        gpu_budget:bytes(if gpu.dedicated_mib>0 {gpu.os_budget_mib.min(gpu.dedicated_mib)} else {gpu.os_budget_mib}),
        gpu_usage:bytes(gpu.process_usage_mib),gpu_policy:bytes(gpu.limit_mib.min(gpu.ceiling_mib)),
        cpu_available:cpu_available(),
    }
}
pub(super) fn choose(retained_base: usize) -> Decision { select(observe(),retained_base) }
pub(super) fn build_admission(limit:usize,retained_base:usize)->Result<(),Denied> {
    admission_at(observe(),Phase::Build {retained_base},limit)
}
pub(super) fn upload_admission(limit:usize,unallocated_gpu:usize)->Result<(),Denied> {
    admission_at(observe(),Phase::Upload {unallocated_gpu},limit)
}
pub(super) fn telemetry_grace(denial:Option<Denied>,elapsed:std::time::Duration)->bool {
    matches!(denial,Some(Denied::GpuUnknown|Denied::GpuStale))&&elapsed<std::time::Duration::from_secs(6)
}
pub(super) fn admits(current:usize,additional:usize,limit:usize)->bool {
    current.checked_add(additional).is_some_and(|total|total<=limit)
}
// Adaptive horizon draw cap (`--adaptive-horizon-budget`, default off). Above
// 16.6 ms of smoothed GPU frame time the share of eligible horizon batches drawn
// falls linearly to 25% at 33.3 ms; the nearest batches are kept.
const ADAPTIVE_OVER_MS: f32 = 16.6;
const ADAPTIVE_FLOOR_MS: f32 = 33.3;
const ADAPTIVE_MIN_SCALE: f32 = 0.25;
/// GPU frame ms points reported with their draw share (curve preview only).
const ADAPTIVE_CURVE_MS: [f32; 5] = [10.0, 16.6, 25.0, 33.3, 40.0];
static ADAPTIVE_LAST_CLIPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static ADAPTIVE_TOTAL_CLIPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static ADAPTIVE_LAST_ELIGIBLE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static ADAPTIVE_CLIPPED_FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Draw share last applied (f32 bits, starts at 1.0). Drops to the target at
/// once; rises at most `ADAPTIVE_RECOVER_STEP` per frame, so the clip that lowers
/// GPU time does not immediately undo itself and flicker the far batches.
static ADAPTIVE_APPLIED_SCALE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3F80_0000);
const ADAPTIVE_RECOVER_STEP: f32 = 0.01;
thread_local! {
    static ADAPTIVE_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Session override name for `capture_switch_ab` A/B runs. Only a dev-op
/// override is read, never the environment; unset keeps the launch flag.
const ADAPTIVE_SWITCH: &str = "VOXEL_ADAPTIVE_HORIZON_BUDGET";

/// `--adaptive-horizon-budget` startup flag, read once.
fn adaptive_horizon_launch() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--adaptive-horizon-budget"))
}

/// Preference `adaptive_horizon_budget` (keyed file only, default off).
static ADAPTIVE_PREF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub(crate) fn set_adaptive_horizon_pref(on: bool) {
    ADAPTIVE_PREF.store(on, std::sync::atomic::Ordering::Relaxed);
}
pub(crate) fn adaptive_horizon_pref() -> bool {
    ADAPTIVE_PREF.load(std::sync::atomic::Ordering::Relaxed)
}

/// Launch flag or preference, unless a session override from `capture_switch_ab` forces it.
pub(crate) fn adaptive_horizon_enabled() -> bool {
    crate::dev_switches::session_override(ADAPTIVE_SWITCH)
        .unwrap_or_else(|| adaptive_horizon_launch() || adaptive_horizon_pref())
}

/// Share of eligible horizon batches to draw at `gpu_ms` (1.0 = all).
fn adaptive_scale(gpu_ms: f32) -> f32 {
    if !gpu_ms.is_finite() || gpu_ms <= ADAPTIVE_OVER_MS { return 1.0; }
    let t = ((gpu_ms - ADAPTIVE_OVER_MS) / (ADAPTIVE_FLOOR_MS - ADAPTIVE_OVER_MS)).clamp(0.0, 1.0);
    1.0 - t * (1.0 - ADAPTIVE_MIN_SCALE)
}

/// One frame of the rate limit: fall straight to `target`, recover slowly.
fn adaptive_step(applied: f32, target: f32) -> f32 {
    let applied = if applied.is_finite() { applied.clamp(ADAPTIVE_MIN_SCALE, 1.0) } else { 1.0 };
    if target <= applied { target } else { (applied + ADAPTIVE_RECOVER_STEP).min(target) }
}

/// Nearest batches kept out of `n` eligible at draw share `scale` (at least one).
/// Shared by the per-frame cutoff and the report so both count the same way.
fn adaptive_keep(n: usize, scale: f32) -> usize {
    let scale = if scale.is_finite() { scale.clamp(0.0, 1.0) } else { 1.0 };
    ((n as f32 * scale).ceil() as usize).max(1).min(n.max(1))
}

fn adaptive_applied_scale() -> f32 {
    f32::from_bits(ADAPTIVE_APPLIED_SCALE.load(std::sync::atomic::Ordering::Relaxed))
}

/// Squared horizontal distance cutoff for this frame's horizon batches, given the
/// squared distances of every eligible batch. `None` = draw all (flag off, GPU
/// under budget or nothing to clip). Batches beyond the cutoff are skipped.
pub(crate) fn adaptive_horizon_cutoff(distances: impl Iterator<Item = f32>) -> Option<f32> {
    use std::sync::atomic::Ordering;
    if !adaptive_horizon_enabled() {
        ADAPTIVE_APPLIED_SCALE.store(1.0f32.to_bits(), Ordering::Relaxed);
        return None;
    }
    let target = adaptive_scale(crate::render::frame_pacer::smoothed_gpu_frame_ms());
    let scale = adaptive_step(adaptive_applied_scale(), target);
    ADAPTIVE_APPLIED_SCALE.store(scale.to_bits(), Ordering::Relaxed);
    if scale >= 1.0 {
        ADAPTIVE_LAST_CLIPPED.store(0, Ordering::Relaxed);
        ADAPTIVE_LAST_ELIGIBLE.store(distances.count() as u64, Ordering::Relaxed);
        return None;
    }
    let cut = ADAPTIVE_SCRATCH.with(|cell| {
        let Ok(mut scratch) = cell.try_borrow_mut() else { return None };
        scratch.clear();
        scratch.extend(distances.filter(|d| d.is_finite()));
        let n = scratch.len();
        let keep = adaptive_keep(n, scale);
        if keep >= n { return Some((None, 0, n as u64)); }
        let (_, nth, _) = scratch.select_nth_unstable_by(keep - 1, f32::total_cmp);
        Some((Some(*nth), (n - keep) as u64, n as u64))
    });
    let (cutoff, clipped, eligible) = cut.unwrap_or((None, 0, 0));
    ADAPTIVE_LAST_CLIPPED.store(clipped, Ordering::Relaxed);
    ADAPTIVE_LAST_ELIGIBLE.store(eligible, Ordering::Relaxed);
    ADAPTIVE_TOTAL_CLIPPED.fetch_add(clipped, Ordering::Relaxed);
    if clipped > 0 { ADAPTIVE_CLIPPED_FRAMES.fetch_add(1, Ordering::Relaxed); }
    cutoff
}

// Pacer horizon batch trim (`--pacer-horizon-batch-trim`, default off). At view
// 64, while smoothed terrain GPU ms is over budget (engage above 16 ms, release
// below 13 ms), horizon batches farther than 64 m are skipped; nearer stay.
const TRIM_ENGAGE_MS: f32 = 16.0;
const TRIM_RELEASE_MS: f32 = 13.0;
const TRIM_KEEP_M: f32 = 64.0;
const TRIM_VIEW_CHUNKS: i32 = 64;
static TRIM_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static TRIM_LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static TRIM_TOTAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static TRIM_FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static TRIM_AB_ON_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static TRIM_AB_ON_N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static TRIM_AB_OFF_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static TRIM_AB_OFF_N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

static TRIM_WOULD_LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static TRIM_WOULD_PEAK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Batches whose nearest horizontal bound lies strictly past `cut` (squared metres).
fn trim_beyond_count(distances: impl Iterator<Item = f32>, cut: f32) -> u64 {
    distances.filter(|d| *d > cut).count() as u64
}

/// Mean terrain GPU ms over `n` frames from a microsecond sum; `None` with no frames.
fn trim_ab_mean(sum_us: u64, n: u64) -> Option<f64> {
    (n > 0).then(|| (sum_us as f64 / n as f64).round() / 1000.0)
}

/// Frames after an engage/release excluded from the A/B (smoothing lag).
const TRIM_SETTLE_FRAMES: u64 = 30;
static TRIM_SINCE_SWITCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static TRIM_AB_SETTLE_SKIPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Whether a frame `since` frames after a switch counts toward the A/B; with no
/// switch yet (`switches == 0`) every frame counts.
fn trim_settled(since: u64, switches: u64) -> bool {
    switches == 0 || since >= TRIM_SETTLE_FRAMES
}

static TRIM_ENGAGES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static TRIM_RELEASES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// `--pacer-horizon-batch-trim` startup flag, read once (`--pacer-horizon-batch-trim-force` implies it).
pub(crate) fn pacer_horizon_batch_trim_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| pacer_horizon_batch_trim_forced() || std::env::args().skip(1).any(|a| a == "--pacer-horizon-batch-trim"))
}

/// `--pacer-horizon-batch-trim-force` startup flag, read once: holds the trim
/// engaged at view 64 regardless of GPU ms, so the owner can A/B terrain GPU ms.
fn pacer_horizon_batch_trim_forced() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--pacer-horizon-batch-trim-force"))
}

/// Pure hysteresis: engage above 16 ms, release below 13 ms, else hold.
fn trim_hysteresis(active: bool, terrain_ms: f32) -> bool {
    if !terrain_ms.is_finite() { return false; }
    if active { terrain_ms >= TRIM_RELEASE_MS } else { terrain_ms > TRIM_ENGAGE_MS }
}

/// Engage/release switches across a smoothed-ms sequence (pure; flapping readout self-test).
fn trim_transitions(start: bool, samples: &[f32]) -> (u64, u64) {
    let mut active = start;
    let (mut on, mut off) = (0u64, 0u64);
    for &ms in samples {
        let next = trim_hysteresis(active, ms);
        if next && !active { on += 1; }
        if !next && active { off += 1; }
        active = next;
    }
    (on, off)
}

/// Squared-distance cutoff (64 m) for this frame's horizon batches while the
/// trim is engaged at view 64; `None` = draw all. Counts the batches trimmed.
pub(crate) fn pacer_horizon_trim_cutoff(distances: impl Iterator<Item = f32>, view_chunks: i32) -> Option<f32> {
    use std::sync::atomic::Ordering;
    if !pacer_horizon_batch_trim_enabled() { return None; }
    let ms = crate::render::frame_pacer::smoothed_gpu_terrain_ms();
    let was = TRIM_ACTIVE.load(Ordering::Relaxed);
    let active = view_chunks == TRIM_VIEW_CHUNKS && (pacer_horizon_batch_trim_forced() || trim_hysteresis(was, ms));
    TRIM_ACTIVE.store(active, Ordering::Relaxed);
    if active && !was { TRIM_ENGAGES.fetch_add(1, Ordering::Relaxed); }
    if !active && was { TRIM_RELEASES.fetch_add(1, Ordering::Relaxed); }
    // Frames since the last engage/release; the smoothed ms lags a switch, so the
    // A/B below skips the first TRIM_SETTLE_FRAMES frames after each transition.
    let since = if active != was { 0 } else { TRIM_SINCE_SWITCH.load(Ordering::Relaxed).saturating_add(1) };
    TRIM_SINCE_SWITCH.store(since, Ordering::Relaxed);
    let settled = trim_settled(since, TRIM_ENGAGES.load(Ordering::Relaxed) + TRIM_RELEASES.load(Ordering::Relaxed));
    if view_chunks == TRIM_VIEW_CHUNKS && ms.is_finite() && !settled {
        TRIM_AB_SETTLE_SKIPPED.fetch_add(1, Ordering::Relaxed);
    }
    if view_chunks == TRIM_VIEW_CHUNKS && ms.is_finite() && settled {
        // A/B accumulators (microseconds) so the owner can compare terrain GPU ms trimmed vs untrimmed.
        let us = (ms.max(0.0) * 1000.0) as u64;
        let (sum, n) = if active { (&TRIM_AB_ON_US, &TRIM_AB_ON_N) } else { (&TRIM_AB_OFF_US, &TRIM_AB_OFF_N) };
        sum.fetch_add(us, Ordering::Relaxed);
        n.fetch_add(1, Ordering::Relaxed);
    }
    let cut = TRIM_KEEP_M * TRIM_KEEP_M;
    // Shadow count: batches past 64 m at view 64 whether or not the trim is engaged
    // (upper bound of what an engaged trim would skip this frame).
    let beyond = if view_chunks == TRIM_VIEW_CHUNKS { trim_beyond_count(distances, cut) } else { 0 };
    TRIM_WOULD_LAST.store(beyond, Ordering::Relaxed);
    if beyond > TRIM_WOULD_PEAK.load(Ordering::Relaxed) { TRIM_WOULD_PEAK.store(beyond, Ordering::Relaxed); }
    if !active {
        TRIM_LAST.store(0, Ordering::Relaxed);
        return None;
    }
    let trimmed = beyond;
    TRIM_LAST.store(trimmed, Ordering::Relaxed);
    TRIM_TOTAL.fetch_add(trimmed, Ordering::Relaxed);
    TRIM_FRAMES.fetch_add(1, Ordering::Relaxed);
    Some(cut)
}

/// `{enabled, active, trimmed_batches, smoothed_terrain_gpu_ms, ...}` for pacer telemetry.
pub(crate) fn pacer_horizon_trim_report() -> serde_json::Value {
    use std::sync::atomic::Ordering;
    serde_json::json!({
        "enabled": pacer_horizon_batch_trim_enabled(),
        "active": TRIM_ACTIVE.load(Ordering::Relaxed),
        "trimmed_batches": TRIM_LAST.load(Ordering::Relaxed),
        "trimmed_total": TRIM_TOTAL.load(Ordering::Relaxed),
        "trimmed_frames": TRIM_FRAMES.load(Ordering::Relaxed),
        // Shadow count at view 64 (engaged or not): last frame and peak beyond-64 m batches.
        "would_trim_batches": TRIM_WOULD_LAST.load(Ordering::Relaxed),
        "would_trim_peak": TRIM_WOULD_PEAK.load(Ordering::Relaxed),
        // Boundary replay: 64 m exactly is kept, just past is trimmed, inner is kept.
        "beyond_check": trim_beyond_count([4095.0f32, 4096.0, 4097.0, 1.0e6].into_iter(), TRIM_KEEP_M * TRIM_KEEP_M) == 2,
        "forced": pacer_horizon_batch_trim_forced(),
        // Hysteresis switches so far; a high count against trimmed_frames means flapping.
        "engages": TRIM_ENGAGES.load(Ordering::Relaxed),
        "releases": TRIM_RELEASES.load(Ordering::Relaxed),
        // Replay 12,17,15,14,12.5,17,20,10: two engages, two releases.
        "transition_check": trim_transitions(false, &[12.0, 17.0, 15.0, 14.0, 12.5, 17.0, 20.0, 10.0]) == (2, 2),
        "keep_m": TRIM_KEEP_M, "view_chunks": TRIM_VIEW_CHUNKS,
        "engage_ms": TRIM_ENGAGE_MS, "release_ms": TRIM_RELEASE_MS,
        "smoothed_terrain_gpu_ms": (crate::render::frame_pacer::smoothed_gpu_terrain_ms() * 1000.0).round() / 1000.0,
        // Pure hysteresis replay: off@17 engages, on@14 holds, on@12 releases, off@15 stays off.
        "hysteresis_check": [trim_hysteresis(false, 17.0), trim_hysteresis(true, 14.0),
            !trim_hysteresis(true, 12.0), !trim_hysteresis(false, 15.0)],
        // Acceptance A/B at view 64: mean smoothed terrain GPU ms on trimmed vs untrimmed frames.
        "ab": {
            "active_frames": TRIM_AB_ON_N.load(Ordering::Relaxed),
            "inactive_frames": TRIM_AB_OFF_N.load(Ordering::Relaxed),
            "active_mean_terrain_gpu_ms": trim_ab_mean(TRIM_AB_ON_US.load(Ordering::Relaxed), TRIM_AB_ON_N.load(Ordering::Relaxed)),
            "inactive_mean_terrain_gpu_ms": trim_ab_mean(TRIM_AB_OFF_US.load(Ordering::Relaxed), TRIM_AB_OFF_N.load(Ordering::Relaxed)),
            "mean_check": [trim_ab_mean(0, 0).is_none(), trim_ab_mean(15_000, 1) == Some(15.0)],
            // Frames skipped right after an engage/release so lagging smoothed ms does not blur the A/B.
            "settle_frames": TRIM_SETTLE_FRAMES,
            "settle_skipped_frames": TRIM_AB_SETTLE_SKIPPED.load(Ordering::Relaxed),
            // Replay: no switch yet counts, 0 and 29 after a switch skip, 30 counts.
            "settle_check": [trim_settled(0, 0), !trim_settled(0, 1), !trim_settled(29, 2), trim_settled(30, 1)],
            // Owner readout: saves/costs/no_gain once both arms have 120 settled frames, else insufficient.
            "verdict": batch_cap_ab_verdict(
                trim_ab_mean(TRIM_AB_ON_US.load(Ordering::Relaxed), TRIM_AB_ON_N.load(Ordering::Relaxed)),
                TRIM_AB_ON_N.load(Ordering::Relaxed),
                trim_ab_mean(TRIM_AB_OFF_US.load(Ordering::Relaxed), TRIM_AB_OFF_N.load(Ordering::Relaxed)),
                TRIM_AB_OFF_N.load(Ordering::Relaxed)),
            "min_frames_per_arm": BATCH_CAP_AB_MIN_FRAMES,
            // Replay: no data, too few frames, 15 vs 18 ms saves, 18 vs 15 costs, equal no_gain.
            "verdict_check": [
                batch_cap_ab_verdict(None, 0, None, 0) == "insufficient",
                batch_cap_ab_verdict(Some(15.0), 10, Some(18.0), 200) == "insufficient",
                batch_cap_ab_verdict(Some(15.0), 200, Some(18.0), 200) == "saves",
                batch_cap_ab_verdict(Some(18.0), 200, Some(15.0), 200) == "costs",
                batch_cap_ab_verdict(Some(15.0), 200, Some(15.0), 200) == "no_gain",
            ],
        },
    })
}

// Pacer-throttled horizon upload quota (`--horizon-adaptive-budget`, default
// off). While smoothed GPU frame time is over ADAPTIVE_OVER_MS the per-frame
// horizon upload byte quota is halved, never below UPLOAD_FLOOR_BYTES (about
// one batch range), so a page still finishes and the swap is not starved.
const UPLOAD_FLOOR_BYTES: usize = 256 * 1024;
static UPLOAD_HALVED_FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static UPLOAD_FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static UPLOAD_LAST_BYTES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Frames the halved quota stays on after the last pressured frame.
const UPLOAD_HOLD_FRAMES: u32 = 30;
static UPLOAD_HOLD_LEFT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static UPLOAD_SEEN_WAITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static UPLOAD_BACKPRESSURE_FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static UPLOAD_HELD_FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// `--horizon-adaptive-budget` startup flag, read once.
fn upload_throttle_launch() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--horizon-adaptive-budget"))
}

/// Quota for `frame_bytes` at `gpu_ms`: halved over budget, floored, 4-byte aligned.
fn throttled_bytes(frame_bytes: usize, gpu_ms: f32) -> usize {
    if !gpu_ms.is_finite() || gpu_ms <= ADAPTIVE_OVER_MS { return frame_bytes; }
    let floor = UPLOAD_FLOOR_BYTES.min(frame_bytes);
    ((frame_bytes / 2).max(floor) / 4 * 4).max(4.min(frame_bytes))
}

/// Per-frame horizon upload quota after frame-pacer pressure. Identity when the
/// flag is off, so default uploads are unchanged.
pub(crate) fn horizon_upload_quota(frame_bytes: usize) -> usize {
    use std::sync::atomic::Ordering;
    if !upload_throttle_launch() { return frame_bytes; }
    let gpu_ms = crate::render::frame_pacer::smoothed_gpu_frame_ms();
    // Frame-pacer pressure: a new backpressure wait since the last quota call
    // counts as over budget even before the smoothed GPU time catches up.
    let waits = crate::render::frame_pacer::backpressure_waits();
    let previous = UPLOAD_SEEN_WAITS.swap(waits, Ordering::Relaxed);
    let backpressure = waits > previous;
    if backpressure { UPLOAD_BACKPRESSURE_FRAMES.fetch_add(1, Ordering::Relaxed); }
    let over = backpressure || (gpu_ms.is_finite() && gpu_ms > ADAPTIVE_OVER_MS);
    // Hold the halved quota for UPLOAD_HOLD_FRAMES after the last pressured
    // frame so the quota does not toggle every frame near the threshold.
    let held = if over {
        UPLOAD_HOLD_LEFT.store(UPLOAD_HOLD_FRAMES, Ordering::Relaxed);
        false
    } else {
        let left = UPLOAD_HOLD_LEFT.load(Ordering::Relaxed);
        if left > 0 { UPLOAD_HOLD_LEFT.store(left - 1, Ordering::Relaxed); }
        left > 0
    };
    if held { UPLOAD_HELD_FRAMES.fetch_add(1, Ordering::Relaxed); }
    let pressure_ms = if over || held { ADAPTIVE_OVER_MS + 1.0 } else { gpu_ms };
    let quota = throttled_bytes(frame_bytes, pressure_ms);
    UPLOAD_FRAMES.fetch_add(1, Ordering::Relaxed);
    if quota < frame_bytes { UPLOAD_HALVED_FRAMES.fetch_add(1, Ordering::Relaxed); }
    UPLOAD_LAST_BYTES.store(quota as u64, Ordering::Relaxed);
    UPLOAD_PRESSURED.store(over || held, Ordering::Relaxed);
    quota
}

// Page-start cap under the same flag: while the quota is pressured (or held),
// at most PRESSURED_PAGE_STARTS new horizon pages (each a pair of GPU buffer
// allocations) begin per frame, so one frame never allocates a burst of pages.
const PRESSURED_PAGE_STARTS: usize = 1;
static UPLOAD_PRESSURED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static PAGE_START_CAPPED_FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// New pages this frame may start after `horizon_upload_quota` ran. Unlimited
/// when the flag is off or the frame is not pressured, so defaults are unchanged.
pub(crate) fn horizon_page_start_quota() -> usize {
    if upload_throttle_launch() && UPLOAD_PRESSURED.load(std::sync::atomic::Ordering::Relaxed) {
        PRESSURED_PAGE_STARTS
    } else {
        usize::MAX
    }
}

// Live rebuild uploads also stop on a CPU time slice; under the same pressure
// that slice is halved (never below LIVE_TIME_FLOOR) so a pressured frame
// spends less time in queue writes. Identity when the flag is off.
const LIVE_TIME_FLOOR: std::time::Duration = std::time::Duration::from_micros(250);
static LIVE_TIME_HALVED_FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn halved_live_time(base: std::time::Duration) -> std::time::Duration {
    (base / 2).max(LIVE_TIME_FLOOR.min(base))
}

/// Live upload time slice for this frame, after `horizon_upload_quota` ran.
pub(crate) fn horizon_live_time_quota(base: std::time::Duration) -> std::time::Duration {
    if upload_throttle_launch() && UPLOAD_PRESSURED.load(std::sync::atomic::Ordering::Relaxed) {
        LIVE_TIME_HALVED_FRAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        halved_live_time(base)
    } else {
        base
    }
}

// Live single-write cap under the same pressure: each queue.write_buffer call
// stages at most half the base cap (never below LIVE_WRITE_FLOOR, 4-byte
// aligned), so one pressured write cannot copy a 1 MiB burst. Identity when off.
const LIVE_WRITE_FLOOR: usize = 64 * 1024;
static LIVE_WRITE_HALVED_FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn halved_live_write(base: usize) -> usize {
    ((base / 2).max(LIVE_WRITE_FLOOR.min(base)) / 4 * 4).max(4.min(base))
}

/// Live per-write byte cap for this frame, after `horizon_upload_quota` ran.
pub(crate) fn horizon_live_write_quota(base: usize) -> usize {
    if upload_throttle_launch() && UPLOAD_PRESSURED.load(std::sync::atomic::Ordering::Relaxed) {
        LIVE_WRITE_HALVED_FRAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        halved_live_write(base)
    } else {
        base
    }
}

// Rebuild request rate under the same pressure: a pressured or held frame
// doubles the interval between horizon rebuild checks (a world snapshot plus a
// new CPU build target), halving rebuild starts during bulk edits. Center moves
// still check at once. Identity when the flag is off.
static REBUILD_CHECKS_DEFERRED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn rebuild_pressured() -> bool {
    use std::sync::atomic::Ordering;
    let gpu_ms = crate::render::frame_pacer::smoothed_gpu_frame_ms();
    UPLOAD_PRESSURED.load(Ordering::Relaxed)
        || UPLOAD_HOLD_LEFT.load(Ordering::Relaxed) > 0
        || (gpu_ms.is_finite() && gpu_ms > ADAPTIVE_OVER_MS)
}

/// Whether a rebuild check is due after `elapsed` since the last one, given the
/// base interval. Counts checks the doubled interval deferred.
pub(crate) fn horizon_rebuild_check_due(elapsed: std::time::Duration, base: std::time::Duration) -> bool {
    if elapsed < base { return false; }
    if !upload_throttle_launch() || !rebuild_pressured() { return true; }
    let due = elapsed >= base.saturating_mul(2);
    if !due { REBUILD_CHECKS_DEFERRED.fetch_add(1, std::sync::atomic::Ordering::Relaxed); }
    due
}

// Focus-height rebuilds under the same pressure: a refinement focus band change
// normally forces an immediate rebuild check; a pressured or held frame keeps
// the last check time so the request waits for the (doubled) interval instead.
// Center moves still check at once. Identity when the flag is off.
static FOCUS_CHECKS_DEFERRED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Whether a refinement focus change should wait for the normal check interval
/// rather than reset it. Always false when the flag is off.
pub(crate) fn horizon_defer_focus_check() -> bool {
    let defer = upload_throttle_launch() && rebuild_pressured();
    if defer { FOCUS_CHECKS_DEFERRED.fetch_add(1, std::sync::atomic::Ordering::Relaxed); }
    defer
}

// Same-center rebuild starts under the same pressure: a rebuild whose center
// did not move normally waits REBUILD_INTERVAL after the last start; a
// pressured or held frame doubles that wait. Center moves still start at once.
// Identity when the flag is off.
static SAME_CENTER_BUILDS_DEFERRED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Whether a same-center rebuild must still wait after `elapsed` since the last
/// build start, given the base interval. Counts starts the doubled wait deferred.
pub(crate) fn horizon_same_center_build_wait(elapsed: std::time::Duration, base: std::time::Duration) -> bool {
    if elapsed < base { return true; }
    if !upload_throttle_launch() || !rebuild_pressured() { return false; }
    let wait = elapsed < base.saturating_mul(2);
    if wait { SAME_CENTER_BUILDS_DEFERRED.fetch_add(1, std::sync::atomic::Ordering::Relaxed); }
    wait
}

// Failed-target retries under the same pressure: a retry of a target that just
// failed normally waits the backoff `base`; a pressured or held frame doubles
// that wait (never past `cap`). Identity when the flag is off.
static RETRIES_DEFERRED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Whether a failed-target retry must still wait after `elapsed`, given the
/// backoff `base` and its `cap`. Counts retries the doubled wait deferred.
pub(crate) fn horizon_retry_wait(elapsed: std::time::Duration, base: std::time::Duration, cap: std::time::Duration) -> bool {
    if elapsed < base { return true; }
    if !upload_throttle_launch() || !rebuild_pressured() { return false; }
    let wait = elapsed < base.saturating_mul(2).min(cap.max(base));
    if wait { RETRIES_DEFERRED.fetch_add(1, std::sync::atomic::Ordering::Relaxed); }
    wait
}

/// Count a frame whose remaining byte budget was left unused by the page cap.
pub(crate) fn note_page_start_capped() {
    PAGE_START_CAPPED_FRAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

fn upload_throttle_report() -> serde_json::Value {
    use std::sync::atomic::Ordering;
    const MIB: usize = 1024 * 1024;
    serde_json::json!({
        "launch": upload_throttle_launch(),
        "over_ms": ADAPTIVE_OVER_MS,
        "floor_bytes": UPLOAD_FLOOR_BYTES,
        "frames": UPLOAD_FRAMES.load(Ordering::Relaxed),
        "halved_frames": UPLOAD_HALVED_FRAMES.load(Ordering::Relaxed),
        "last_quota_bytes": UPLOAD_LAST_BYTES.load(Ordering::Relaxed),
        "pacer_backpressure_waits": crate::render::frame_pacer::backpressure_waits(),
        "hold_frames": UPLOAD_HOLD_FRAMES,
        "hold_left": UPLOAD_HOLD_LEFT.load(Ordering::Relaxed),
        "backpressure_frames": UPLOAD_BACKPRESSURE_FRAMES.load(Ordering::Relaxed),
        "held_frames": UPLOAD_HELD_FRAMES.load(Ordering::Relaxed),
        "pressured_page_starts": PRESSURED_PAGE_STARTS,
        "page_start_quota_now": if horizon_page_start_quota() == usize::MAX { serde_json::Value::Null }
            else { serde_json::json!(horizon_page_start_quota()) },
        "page_start_capped_frames": PAGE_START_CAPPED_FRAMES.load(Ordering::Relaxed),
        "live_time_halved_frames": LIVE_TIME_HALVED_FRAMES.load(Ordering::Relaxed),
        "live_time_floor_us": LIVE_TIME_FLOOR.as_micros() as u64,
        "live_time_us_1250_pressured": halved_live_time(std::time::Duration::from_micros(1_250)).as_micros() as u64,
        "live_write_halved_frames": LIVE_WRITE_HALVED_FRAMES.load(Ordering::Relaxed),
        "live_write_floor_bytes": LIVE_WRITE_FLOOR,
        "live_write_1mib_pressured": halved_live_write(1024 * 1024),
        "rebuild_checks_deferred": REBUILD_CHECKS_DEFERRED.load(Ordering::Relaxed),
        "rebuild_check_pressured_now": upload_throttle_launch() && rebuild_pressured(),
        "focus_checks_deferred": FOCUS_CHECKS_DEFERRED.load(Ordering::Relaxed),
        "same_center_builds_deferred": SAME_CENTER_BUILDS_DEFERRED.load(Ordering::Relaxed),
        "retries_deferred": RETRIES_DEFERRED.load(Ordering::Relaxed),
        // Quota preview for an 8 MiB / 2 MiB / 256 KiB frame budget at 25 ms.
        "quota_8mib_at_25ms": throttled_bytes(8 * MIB, 25.0),
        "quota_2mib_at_25ms": throttled_bytes(2 * MIB, 25.0),
        "quota_256kib_at_25ms": throttled_bytes(UPLOAD_FLOOR_BYTES, 25.0),
        "quota_8mib_at_10ms": throttled_bytes(8 * MIB, 10.0),
    })
}

// Resident-disc skip (`horizon_resident_disc_cull` world system, default off):
// horizon batches whose bounds lie wholly inside the resident chunk disc, shrunk
// by a one-chunk overlap margin, are left out of the cap and the draw loop.
const DISC_SWITCH: &str = "horizon_resident_disc_cull";
const DISC_MARGIN_CHUNKS: u32 = 1;
static DISC_LAST_SKIPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static DISC_TOTAL_SKIPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn disc_radius(view_chunks: u32, chunk_m: f32) -> f32 {
    view_chunks.saturating_sub(DISC_MARGIN_CHUNKS) as f32 * chunk_m
}

/// Inner skip radius in render metres, or None while the switch is off.
pub(crate) fn horizon_resident_disc(view_chunks: u32, chunk_m: f32) -> Option<f32> {
    crate::world::systems::Systems::active()
        .enabled(DISC_SWITCH)
        .then(|| disc_radius(view_chunks, chunk_m))
        .filter(|r| *r > 0.0)
}

/// Records how many batches the disc skipped this frame.
pub(crate) fn note_resident_disc_skipped(count: u64) {
    use std::sync::atomic::Ordering;
    DISC_LAST_SKIPPED.store(count, Ordering::Relaxed);
    DISC_TOTAL_SKIPPED.fetch_add(count, Ordering::Relaxed);
}

fn resident_disc_report() -> serde_json::Value {
    use std::sync::atomic::Ordering;
    let chunk_m = crate::world::CHUNK_SIZE as f32;
    serde_json::json!({
        "switch": DISC_SWITCH,
        "enabled": crate::world::systems::Systems::active().enabled(DISC_SWITCH),
        "margin_chunks": DISC_MARGIN_CHUNKS,
        "radius_at_view64_m": disc_radius(64, chunk_m),
        "skipped_last": DISC_LAST_SKIPPED.load(Ordering::Relaxed),
        "skipped_total": DISC_TOTAL_SKIPPED.load(Ordering::Relaxed),
    })
}

// Distance-weighted batch budget cap (`--horizon-batch-budget-cap`, default off):
// every eligible batch within BATCH_CAP_PRESERVE_M of the eye is kept; beyond it
// only the BATCH_CAP_FAR nearest batches are drawn. Pure distance order, so the
// same view always keeps the same set (ties at the cutoff are all kept).
const BATCH_CAP_PRESERVE_M: f32 = 64.0;
const BATCH_CAP_FAR: usize = 256;
static BATCH_CAP_LAST_SKIPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static BATCH_CAP_LAST_FAR: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static BATCH_CAP_TOTAL_SKIPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static BATCH_CAP_FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
thread_local! {
    static BATCH_CAP_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Session override name for `capture_switch_ab` A/B runs of the batch cap at a
/// fixed view (dev-op override only, never the environment; unset keeps the flag).
const BATCH_CAP_SWITCH: &str = "VOXEL_HORIZON_BATCH_BUDGET_CAP";

/// `--horizon-batch-budget-cap` startup flag, read once.
fn horizon_batch_budget_cap_launch() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1)
        .any(|a| a == "--horizon-batch-budget-cap" || a == "--horizon-batch-budget-cap-gpu"
            || a == "--horizon-batch-budget-cap-scaled"))
}

/// Launch flag, unless a `capture_switch_ab` session override forces it on or off.
pub(crate) fn horizon_batch_budget_cap_enabled() -> bool {
    crate::dev_switches::session_override(BATCH_CAP_SWITCH).unwrap_or_else(horizon_batch_budget_cap_launch)
}

/// `--horizon-batch-budget-cap-gpu` startup flag, read once: the cap engages only
/// while smoothed GPU frame time exceeds BATCH_CAP_GPU_BUDGET_MS.
fn horizon_batch_budget_cap_gpu_gated() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1)
        .any(|a| a == "--horizon-batch-budget-cap-gpu" || a == "--horizon-batch-budget-cap-scaled"))
}

/// `--horizon-batch-budget-cap-scaled` startup flag, read once: GPU-gated, and the
/// far batch allowance shrinks with the overrun (256 at 16.6 ms down to 64 at 33.3 ms).
fn horizon_batch_budget_cap_scaled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--horizon-batch-budget-cap-scaled"))
}

/// Far batch allowance at this smoothed GPU frame time; fixed unless scaled mode.
fn batch_cap_far_limit(scaled: bool, gpu_ms: f32) -> usize {
    if !scaled { return BATCH_CAP_FAR; }
    adaptive_keep(BATCH_CAP_FAR, adaptive_scale(gpu_ms))
}

/// Scaled-mode share last applied (f32 bits, starts at 1.0). Falls to the GPU
/// target at once and recovers `ADAPTIVE_RECOVER_STEP` per frame, so the far
/// allowance does not swing back the frame the cap brings GPU time under budget.
static BATCH_CAP_APPLIED_SCALE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3F80_0000);

/// Rate-limited far allowance for the scaled mode: (new applied share, batches).
fn batch_cap_scaled_step(applied: f32, gpu_ms: f32) -> (f32, usize) {
    let next = adaptive_step(applied, adaptive_scale(gpu_ms));
    (next, adaptive_keep(BATCH_CAP_FAR, next))
}

const BATCH_CAP_GPU_BUDGET_MS: f32 = ADAPTIVE_OVER_MS;
static BATCH_CAP_GPU_IDLE_FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static BATCH_CAP_LAST_LIMIT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(BATCH_CAP_FAR as u64);
/// Last frame's far cutoff in world metres (f32 bits; 0 = nothing skipped).
static BATCH_CAP_LAST_CUT_M: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Whether the GPU-gated mode lets the cap apply at this smoothed GPU frame time
/// (0 = no sample yet, which keeps every batch).
fn batch_cap_over_budget(gpu_ms: f32) -> bool {
    gpu_ms.is_finite() && gpu_ms > BATCH_CAP_GPU_BUDGET_MS
}

/// Squared cutoff and skipped/far counts for `scratch` (squared distances, reordered).
fn batch_cap_cutoff(scratch: &mut [f32], preserve: f32, far_cap: usize) -> (Option<f32>, u64, u64) {
    let near_sq = preserve * preserve;
    let mut far = 0usize;
    for i in 0..scratch.len() {
        if scratch[i] > near_sq { scratch.swap(far, i); far += 1; }
    }
    if far <= far_cap { return (None, 0, far as u64); }
    if far_cap == 0 { return (Some(near_sq), far as u64, far as u64); }
    let far_slice = &mut scratch[..far];
    let (_, nth, _) = far_slice.select_nth_unstable_by(far_cap - 1, f32::total_cmp);
    let cut = *nth;
    let kept = far_slice.iter().filter(|d| **d <= cut).count();
    (Some(cut), far.saturating_sub(kept) as u64, far as u64)
}

/// Squared horizontal cutoff for this frame (render metres), given the squared
/// distances of every eligible horizon batch. `None` = flag off or under the cap.
pub(crate) fn horizon_batch_budget_cutoff(distances: impl Iterator<Item = f32>, metres_per_unit: f32) -> Option<f32> {
    use std::sync::atomic::Ordering;
    batch_cap_track_view();
    if !horizon_batch_budget_cap_enabled() {
        // `capture_switch_ab` off arm: bank terrain GPU time so the A/B compares runs.
        if crate::dev_switches::session_override(BATCH_CAP_SWITCH) == Some(false) && batch_cap_arm_settled(false) {
            batch_cap_note_terrain_bucket(&BATCH_CAP_TERRAIN_US_OFF, &BATCH_CAP_TERRAIN_N_OFF);
            batch_cap_note_frame_bucket(&BATCH_CAP_FRAME_US_OFF, &BATCH_CAP_FRAME_N_OFF);
        }
        return None;
    }
    let gpu_ms = crate::render::frame_pacer::smoothed_gpu_frame_ms();
    let scaled = horizon_batch_budget_cap_scaled();
    // Scaled mode stays engaged while its applied share is still recovering.
    let scaled_step = scaled.then(|| {
        let applied = f32::from_bits(BATCH_CAP_APPLIED_SCALE.load(Ordering::Relaxed));
        let (next, keep) = batch_cap_scaled_step(applied, gpu_ms);
        BATCH_CAP_APPLIED_SCALE.store(next.to_bits(), Ordering::Relaxed);
        (next, keep)
    });
    let recovering = scaled_step.is_some_and(|(next, _)| next < 1.0);
    if horizon_batch_budget_cap_gpu_gated() && !batch_cap_over_budget(gpu_ms) && !recovering {
        BATCH_CAP_LAST_SKIPPED.store(0, Ordering::Relaxed);
        BATCH_CAP_LAST_CUT_M.store(0, Ordering::Relaxed);
        BATCH_CAP_GPU_IDLE_FRAMES.fetch_add(1, Ordering::Relaxed);
        batch_cap_note_terrain_ms(false);
        return None;
    }
    let unit = if metres_per_unit.is_finite() && metres_per_unit > 0.0 { metres_per_unit } else { 1.0 };
    let preserve = BATCH_CAP_PRESERVE_M / unit;
    let far_limit = scaled_step.map_or_else(|| batch_cap_far_limit(false, gpu_ms), |(_, keep)| keep);
    let (cut, skipped, far) = BATCH_CAP_SCRATCH.with(|cell| {
        let Ok(mut scratch) = cell.try_borrow_mut() else { return (None, 0, 0) };
        scratch.clear();
        scratch.extend(distances.filter(|d| d.is_finite()));
        batch_cap_cutoff(&mut scratch, preserve, far_limit)
    });
    BATCH_CAP_LAST_LIMIT.store(far_limit as u64, Ordering::Relaxed);
    BATCH_CAP_LAST_CUT_M.store(cut.map_or(0.0, |c| c.max(0.0).sqrt() * unit).to_bits(), Ordering::Relaxed);
    BATCH_CAP_LAST_SKIPPED.store(skipped, Ordering::Relaxed);
    BATCH_CAP_LAST_FAR.store(far, Ordering::Relaxed);
    BATCH_CAP_TOTAL_SKIPPED.fetch_add(skipped, Ordering::Relaxed);
    if skipped > 0 { BATCH_CAP_FRAMES.fetch_add(1, Ordering::Relaxed); }
    batch_cap_note_terrain_ms(skipped > 0);
    cut
}

// In-run A/B of terrain GPU time: smoothed terrain GPU microseconds summed over
// frames where the cap skipped batches versus frames where it drew everything.
static BATCH_CAP_TERRAIN_US_CAPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static BATCH_CAP_TERRAIN_N_CAPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static BATCH_CAP_TERRAIN_US_FULL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static BATCH_CAP_TERRAIN_N_FULL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Add this frame's smoothed terrain GPU time to the capped or full bucket
/// (frames without a GPU sample are not counted).
fn batch_cap_note_terrain_ms(capped: bool) {
    if !batch_cap_arm_settled(true) { return; }
    batch_cap_note_frame_bucket(&BATCH_CAP_FRAME_US_ON, &BATCH_CAP_FRAME_N_ON);
    if capped { batch_cap_note_terrain_bucket(&BATCH_CAP_TERRAIN_US_CAPPED, &BATCH_CAP_TERRAIN_N_CAPPED); }
    else { batch_cap_note_terrain_bucket(&BATCH_CAP_TERRAIN_US_FULL, &BATCH_CAP_TERRAIN_N_FULL); }
}

// A/B settle window: the smoothed terrain GPU time is an EMA (weight 0.1), so
// for the first frames after the arm flips it still carries the other arm's
// cost. Those frames are not banked (0.9^30 leaves about 4% of the old arm).
const BATCH_CAP_SETTLE_FRAMES: u64 = 30;
/// Arm last seen by the banking paths: 0 none yet, 1 cap on, 2 cap off.
static BATCH_CAP_ARM: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static BATCH_CAP_ARM_FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static BATCH_CAP_SETTLE_SKIPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static BATCH_CAP_ARM_FLIPS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Pure settle rule: frames already spent in the current arm before this one.
fn batch_cap_settle_ready(frames_in_arm: u64) -> bool {
    frames_in_arm >= BATCH_CAP_SETTLE_FRAMES
}

/// Track the arm for this frame; false while inside the settle window.
fn batch_cap_arm_settled(on: bool) -> bool {
    use std::sync::atomic::Ordering;
    let arm = if on { 1 } else { 2 };
    let prev = BATCH_CAP_ARM.swap(arm, Ordering::Relaxed);
    let frames = if prev == arm {
        BATCH_CAP_ARM_FRAMES.fetch_add(1, Ordering::Relaxed)
    } else {
        if prev != 0 { BATCH_CAP_ARM_FLIPS.fetch_add(1, Ordering::Relaxed); }
        BATCH_CAP_ARM_FRAMES.store(1, Ordering::Relaxed);
        0
    };
    let ready = batch_cap_settle_ready(frames);
    if !ready { BATCH_CAP_SETTLE_SKIPPED.fetch_add(1, Ordering::Relaxed); }
    ready
}

// Frames drawn with the cap forced off by the `capture_switch_ab` session override.
static BATCH_CAP_TERRAIN_US_OFF: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static BATCH_CAP_TERRAIN_N_OFF: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn batch_cap_note_terrain_bucket(sum: &std::sync::atomic::AtomicU64, n: &std::sync::atomic::AtomicU64) {
    use std::sync::atomic::Ordering;
    let ms = crate::render::frame_pacer::smoothed_gpu_terrain_ms();
    if !ms.is_finite() || ms <= 0.0 || ms > 1000.0 { return; }
    sum.fetch_add((ms * 1000.0).round() as u64, Ordering::Relaxed);
    n.fetch_add(1, Ordering::Relaxed);
}

// Whole-frame A/B: the row's acceptance is view-64 frame time, not only the
// terrain stage, so each settled arm also banks the smoothed GPU frame total.
static BATCH_CAP_FRAME_US_ON: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static BATCH_CAP_FRAME_N_ON: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static BATCH_CAP_FRAME_US_OFF: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static BATCH_CAP_FRAME_N_OFF: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn batch_cap_note_frame_bucket(sum: &std::sync::atomic::AtomicU64, n: &std::sync::atomic::AtomicU64) {
    use std::sync::atomic::Ordering;
    let ms = crate::render::frame_pacer::smoothed_gpu_frame_ms();
    if !ms.is_finite() || ms <= 0.0 || ms > 1000.0 { return; }
    sum.fetch_add((ms * 1000.0).round() as u64, Ordering::Relaxed);
    n.fetch_add(1, Ordering::Relaxed);
}

fn batch_cap_frame_ab() -> serde_json::Value {
    use std::sync::atomic::Ordering;
    let (us_on, n_on) = (BATCH_CAP_FRAME_US_ON.load(Ordering::Relaxed), BATCH_CAP_FRAME_N_ON.load(Ordering::Relaxed));
    let (us_off, n_off) = (BATCH_CAP_FRAME_US_OFF.load(Ordering::Relaxed), BATCH_CAP_FRAME_N_OFF.load(Ordering::Relaxed));
    let on = batch_cap_mean_ms(us_on, n_on);
    let off = batch_cap_mean_ms(us_off, n_off);
    let verdict = batch_cap_ab_verdict(on, n_on, off, n_off);
    serde_json::json!({
        "on_frames": n_on, "on_mean_ms": on,
        "off_frames": n_off, "off_mean_ms": off,
        "saved_ms": on.zip(off).map(|(c, f)| ((f - c) * 1000.0).round() / 1000.0),
        "verdict": verdict,
        "view_64_verdict": batch_cap_view64_verdict(BATCH_CAP_AB_VIEW.load(Ordering::Relaxed), verdict),
    })
}

// The terrain A/B is per view distance: a change clears every bucket and the
// arm, so a view-64 run never mixes with frames from another view.
static BATCH_CAP_AB_VIEW: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static BATCH_CAP_AB_VIEW_RESETS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Pure rule: whether moving from `prev` to `now` view chunks clears the A/B (0 = unset).
fn batch_cap_ab_view_changed(prev: u32, now: u32) -> bool {
    prev != 0 && prev != now
}

fn batch_cap_track_view() {
    use std::sync::atomic::Ordering;
    let now = u32::try_from(crate::render::render_distance_settings().view_distance_chunks).unwrap_or(0);
    let prev = BATCH_CAP_AB_VIEW.swap(now, Ordering::Relaxed);
    if !batch_cap_ab_view_changed(prev, now) { return; }
    for s in [&BATCH_CAP_TERRAIN_US_CAPPED, &BATCH_CAP_TERRAIN_N_CAPPED, &BATCH_CAP_TERRAIN_US_FULL,
        &BATCH_CAP_TERRAIN_N_FULL, &BATCH_CAP_TERRAIN_US_OFF, &BATCH_CAP_TERRAIN_N_OFF, &BATCH_CAP_ARM_FRAMES,
        &BATCH_CAP_FRAME_US_ON, &BATCH_CAP_FRAME_N_ON, &BATCH_CAP_FRAME_US_OFF, &BATCH_CAP_FRAME_N_OFF] {
        s.store(0, Ordering::Relaxed);
    }
    BATCH_CAP_ARM.store(0, Ordering::Relaxed);
    BATCH_CAP_AB_VIEW_RESETS.fetch_add(1, Ordering::Relaxed);
}

/// Mean terrain GPU ms for a bucket; `None` when it has no frames.
fn batch_cap_mean_ms(sum_us: u64, frames: u64) -> Option<f64> {
    (frames > 0).then(|| (sum_us as f64 / frames as f64).round() / 1000.0)
}

fn batch_cap_terrain_ab() -> serde_json::Value {
    use std::sync::atomic::Ordering;
    let (cs, cn) = (BATCH_CAP_TERRAIN_US_CAPPED.load(Ordering::Relaxed), BATCH_CAP_TERRAIN_N_CAPPED.load(Ordering::Relaxed));
    let (fs, fname) = (BATCH_CAP_TERRAIN_US_FULL.load(Ordering::Relaxed), BATCH_CAP_TERRAIN_N_FULL.load(Ordering::Relaxed));
    let capped = batch_cap_mean_ms(cs, cn);
    let full = batch_cap_mean_ms(fs, fname);
    let on_n = cn + fname;
    let on = batch_cap_mean_ms(cs + fs, on_n);
    let (os, on_off) = (BATCH_CAP_TERRAIN_US_OFF.load(Ordering::Relaxed), BATCH_CAP_TERRAIN_N_OFF.load(Ordering::Relaxed));
    let off = batch_cap_mean_ms(os, on_off);
    serde_json::json!({
        "capped_frames": cn, "full_frames": fname,
        "capped_mean_ms": capped, "full_mean_ms": full,
        "saved_ms": capped.zip(full).map(|(c, f)| ((f - c) * 1000.0).round() / 1000.0),
        "switch_on_frames": on_n, "switch_on_mean_ms": on,
        "switch_off_frames": on_off, "switch_off_mean_ms": off,
        "saved_vs_off_ms": on.zip(off).map(|(c, f)| ((f - c) * 1000.0).round() / 1000.0),
        "settle_frames": BATCH_CAP_SETTLE_FRAMES,
        "settle_skipped": BATCH_CAP_SETTLE_SKIPPED.load(Ordering::Relaxed),
        "arm_flips": BATCH_CAP_ARM_FLIPS.load(Ordering::Relaxed),
        "settle_check": serde_json::json!({
            "frame_0": batch_cap_settle_ready(0),
            "frame_29": batch_cap_settle_ready(29),
            "frame_30": batch_cap_settle_ready(30),
        }),
        "mean_check": serde_json::json!({
            "empty": batch_cap_mean_ms(0, 0),
            "two_frames_9ms_11ms": batch_cap_mean_ms(20_000, 2),
        }),
        "view_chunks": BATCH_CAP_AB_VIEW.load(Ordering::Relaxed),
        "view_resets": BATCH_CAP_AB_VIEW_RESETS.load(Ordering::Relaxed),
        "view_reset_check": serde_json::json!({
            "first": batch_cap_ab_view_changed(0, 64),
            "same": batch_cap_ab_view_changed(64, 64),
            "changed": batch_cap_ab_view_changed(32, 64),
        }),
        "min_arm_frames": BATCH_CAP_AB_MIN_FRAMES,
        "gain_threshold_ms": BATCH_CAP_AB_GAIN_MS,
        "verdict": batch_cap_ab_verdict(on, on_n, off, on_off),
        // Acceptance verdict: only an A/B banked at view 64 counts for the row.
        "view_64_verdict": batch_cap_view64_verdict(BATCH_CAP_AB_VIEW.load(Ordering::Relaxed),
            batch_cap_ab_verdict(on, on_n, off, on_off)),
        "view_64_check": serde_json::json!({
            "unset": batch_cap_view64_verdict(0, "saves"),
            "view_32": batch_cap_view64_verdict(32, "saves"),
            "view_64": batch_cap_view64_verdict(64, "saves"),
        }),
        "saved_vs_off_pct": on.zip(off).filter(|(_, f)| *f > 0.0)
            .map(|(c, f)| (((f - c) / f) * 1000.0).round() / 10.0),
        "verdict_check": serde_json::json!({
            "too_few": batch_cap_ab_verdict(Some(8.0), 10, Some(10.0), 500),
            "saves": batch_cap_ab_verdict(Some(8.0), 500, Some(10.0), 500),
            "no_gain": batch_cap_ab_verdict(Some(10.0), 500, Some(10.02), 500),
            "costs": batch_cap_ab_verdict(Some(11.0), 500, Some(10.0), 500),
        }),
    })
}

// A/B verdict: both arms need this many settled frames (about 2 s at 60 fps),
// and a difference under the threshold reads as no gain.
const BATCH_CAP_AB_MIN_FRAMES: u64 = 120;
const BATCH_CAP_AB_GAIN_MS: f64 = 0.05;

/// Pure verdict from arm means and settled frame counts.
fn batch_cap_ab_verdict(on: Option<f64>, on_n: u64, off: Option<f64>, off_n: u64) -> &'static str {
    let (Some(c), Some(f)) = (on, off) else { return "insufficient" };
    if on_n < BATCH_CAP_AB_MIN_FRAMES || off_n < BATCH_CAP_AB_MIN_FRAMES { return "insufficient"; }
    let saved = f - c;
    if saved >= BATCH_CAP_AB_GAIN_MS { "saves" }
    else if saved <= -BATCH_CAP_AB_GAIN_MS { "costs" }
    else { "no_gain" }
}

/// Acceptance view distance (chunks) for the batch-cap A/B.
const BATCH_CAP_ACCEPT_VIEW: u32 = 64;

/// Pure rule: the A/B verdict, or `wrong_view` when it was not banked at view 64.
fn batch_cap_view64_verdict(view_chunks: u32, verdict: &'static str) -> &'static str {
    if view_chunks == BATCH_CAP_ACCEPT_VIEW { verdict } else { "wrong_view" }
}

/// Pure acceptance step for the row's view-64 frame-time check: what the owner
/// does next given the A/B view and the frame verdict. A finished A/B in which
/// the cap never skipped a batch is `cap_idle`: the on arm drew everything, so
/// the result says nothing about the cap (raise load or use the fixed mode).
fn batch_cap_acceptance_state(view_chunks: u32, frame_verdict: &'static str, cap_engaged: bool) -> &'static str {
    if view_chunks != BATCH_CAP_ACCEPT_VIEW { return "set_view_64"; }
    if frame_verdict != "insufficient" && !cap_engaged { return "cap_idle"; }
    match frame_verdict {
        "insufficient" => "keep_running",
        "saves" => "accept",
        "costs" => "reject",
        _ => "no_gain",
    }
}

/// Pure rule: why the cap has not skipped a batch (what to change before a
/// `cap_idle` A/B is worth rerunning), or `engaged` once it has skipped any.
fn batch_cap_idle_reason(enabled: bool, skipped_total: u64, gpu_gated: bool, over_budget: bool,
    far_eligible: u64, far_limit: u64) -> &'static str {
    if skipped_total > 0 { return "engaged"; }
    if !enabled { return "flag_off"; }
    if gpu_gated && !over_budget { return "gpu_under_budget"; }
    if far_eligible == 0 { return "no_far_batches"; }
    if far_eligible <= far_limit { return "under_far_cap"; }
    "waiting"
}

/// Pure rule: the launch or scene change that makes an idle cap engage, so a
/// `cap_idle` view-64 A/B can be rerun with the cap actually skipping batches.
fn batch_cap_idle_fix(reason: &str) -> &'static str {
    match reason {
        "engaged" => "none",
        "flag_off" => "launch_with_horizon_batch_budget_cap",
        "gpu_under_budget" => "drop_gpu_gate_or_raise_load",
        "no_far_batches" => "set_view_64_and_wait_for_horizon",
        "under_far_cap" => "face_open_terrain_at_view_64",
        _ => "keep_running",
    }
}

/// Pure rule: how much of the settled on arm had the cap skipping batches.
/// A `partial` on arm dilutes the view-64 verdict with uncapped frames.
fn batch_cap_engagement(capped_frames: u64, on_frames: u64) -> &'static str {
    if on_frames == 0 { return "no_on_frames"; }
    if capped_frames == 0 { return "idle"; }
    if capped_frames.saturating_mul(2) < on_frames { "partial" } else { "mostly_capped" }
}

/// One-glance acceptance summary: state, frames still needed per arm, and both
/// verdicts, so a view-64 A/B run shows when it has enough data.
fn batch_cap_acceptance() -> serde_json::Value {
    use std::sync::atomic::Ordering;
    let view = BATCH_CAP_AB_VIEW.load(Ordering::Relaxed);
    let (us_on, n_on) = (BATCH_CAP_FRAME_US_ON.load(Ordering::Relaxed), BATCH_CAP_FRAME_N_ON.load(Ordering::Relaxed));
    let (us_off, n_off) = (BATCH_CAP_FRAME_US_OFF.load(Ordering::Relaxed), BATCH_CAP_FRAME_N_OFF.load(Ordering::Relaxed));
    let on = batch_cap_mean_ms(us_on, n_on);
    let off = batch_cap_mean_ms(us_off, n_off);
    let frame = batch_cap_ab_verdict(on, n_on, off, n_off);
    let capped_banked = BATCH_CAP_TERRAIN_N_CAPPED.load(Ordering::Relaxed);
    let idle_reason = batch_cap_idle_reason(horizon_batch_budget_cap_enabled(),
        BATCH_CAP_TOTAL_SKIPPED.load(Ordering::Relaxed), horizon_batch_budget_cap_gpu_gated(),
        batch_cap_over_budget(crate::render::frame_pacer::smoothed_gpu_frame_ms()),
        BATCH_CAP_LAST_FAR.load(Ordering::Relaxed), BATCH_CAP_LAST_LIMIT.load(Ordering::Relaxed));
    serde_json::json!({
        "state": batch_cap_acceptance_state(view, frame, capped_banked > 0),
        "view_chunks": view,
        "frame_verdict": frame,
        // Settled on-arm frames in which the cap skipped at least one batch.
        "capped_frames_banked": capped_banked,
        "engagement": batch_cap_engagement(capped_banked, n_on),
        "capped_share_pct": (n_on > 0).then(|| ((capped_banked as f64 / n_on as f64) * 1000.0).round() / 10.0),
        "engagement_check": serde_json::json!({
            "empty": batch_cap_engagement(0, 0),
            "idle": batch_cap_engagement(0, 200),
            "partial": batch_cap_engagement(50, 200),
            "mostly": batch_cap_engagement(150, 200),
        }),
        "idle_reason": idle_reason,
        "idle_fix": batch_cap_idle_fix(idle_reason),
        "idle_fix_check": serde_json::json!({
            "off": batch_cap_idle_fix("flag_off"),
            "gated_cool": batch_cap_idle_fix("gpu_under_budget"),
            "none_far": batch_cap_idle_fix("no_far_batches"),
            "few_far": batch_cap_idle_fix("under_far_cap"),
            "skipped": batch_cap_idle_fix("engaged"),
            "waiting": batch_cap_idle_fix("waiting"),
        }),
        "idle_check": serde_json::json!({
            "waiting": batch_cap_idle_reason(true, 0, false, true, 900, 256),
            "off": batch_cap_idle_reason(false, 0, false, false, 900, 256),
            "gated_cool": batch_cap_idle_reason(true, 0, true, false, 900, 256),
            "none_far": batch_cap_idle_reason(true, 0, false, false, 0, 256),
            "few_far": batch_cap_idle_reason(true, 0, false, false, 200, 256),
            "skipped": batch_cap_idle_reason(true, 5, false, false, 900, 256),
        }),
        "on_frames_needed": BATCH_CAP_AB_MIN_FRAMES.saturating_sub(n_on),
        "off_frames_needed": BATCH_CAP_AB_MIN_FRAMES.saturating_sub(n_off),
        "saved_pct": on.zip(off).filter(|(_, f)| *f > 0.0)
            .map(|(c, f)| (((f - c) / f) * 1000.0).round() / 10.0),
        "check": serde_json::json!({
            "view_32": batch_cap_acceptance_state(32, "saves", true),
            "short": batch_cap_acceptance_state(64, "insufficient", true),
            "saves": batch_cap_acceptance_state(64, "saves", true),
            "costs": batch_cap_acceptance_state(64, "costs", true),
            "flat": batch_cap_acceptance_state(64, "no_gain", true),
            "idle": batch_cap_acceptance_state(64, "saves", false),
            "short_idle": batch_cap_acceptance_state(64, "insufficient", false),
        }),
    })
}

/// Pure replay: 100 batches inside the preserve radius plus 1000 beyond it.
fn batch_cap_check() -> serde_json::Value {
    let mut d: Vec<f32> = (0..100).map(|i| (i as f32 * 0.5).powi(2))
        .chain((0..1000).map(|i| (BATCH_CAP_PRESERVE_M + 1.0 + i as f32).powi(2))).collect();
    let n = d.len();
    let (cut, skipped, far) = batch_cap_cutoff(&mut d, BATCH_CAP_PRESERVE_M, BATCH_CAP_FAR);
    let near_kept = d.iter().filter(|x| **x <= BATCH_CAP_PRESERVE_M * BATCH_CAP_PRESERVE_M).count();
    serde_json::json!({
        "eligible": n, "far": far, "skipped": skipped, "kept": n as u64 - skipped,
        "near_kept": near_kept, "cutoff_m": cut.map(f32::sqrt),
    })
}

fn batch_cap_report() -> serde_json::Value {
    use std::sync::atomic::Ordering;
    serde_json::json!({
        "flag": "--horizon-batch-budget-cap",
        "enabled": horizon_batch_budget_cap_enabled(),
        "launch_flag": horizon_batch_budget_cap_launch(),
        "ab_switch": BATCH_CAP_SWITCH,
        "session_override": crate::dev_switches::session_override(BATCH_CAP_SWITCH),
        "gpu_gated": horizon_batch_budget_cap_gpu_gated(),
        "gpu_budget_ms": BATCH_CAP_GPU_BUDGET_MS,
        "gpu_over_budget_now": batch_cap_over_budget(crate::render::frame_pacer::smoothed_gpu_frame_ms()),
        "gpu_idle_frames": BATCH_CAP_GPU_IDLE_FRAMES.load(Ordering::Relaxed),
        "gate_check": serde_json::json!({
            "no_sample": batch_cap_over_budget(0.0),
            "at_10ms": batch_cap_over_budget(10.0),
            "at_25ms": batch_cap_over_budget(25.0),
        }),
        "preserve_m": BATCH_CAP_PRESERVE_M,
        "far_cap_batches": BATCH_CAP_FAR,
        "scaled": horizon_batch_budget_cap_scaled(),
        "far_limit_last": BATCH_CAP_LAST_LIMIT.load(Ordering::Relaxed),
        "scaled_check": serde_json::json!({
            "fixed_at_40ms": batch_cap_far_limit(false, 40.0),
            "at_10ms": batch_cap_far_limit(true, 10.0),
            "at_25ms": batch_cap_far_limit(true, 25.0),
            "at_40ms": batch_cap_far_limit(true, 40.0),
        }),
        "scaled_applied_share": f32::from_bits(BATCH_CAP_APPLIED_SCALE.load(Ordering::Relaxed)),
        "recover_check": serde_json::json!({
            "drop_at_40ms": batch_cap_scaled_step(1.0, 40.0).1,
            "first_frame_back_at_10ms": batch_cap_scaled_step(0.25, 10.0).1,
            "after_10_frames_at_10ms": (0..10).fold(0.25f32, |a, _| batch_cap_scaled_step(a, 10.0).0),
        }),
        "skipped_last": BATCH_CAP_LAST_SKIPPED.load(Ordering::Relaxed),
        "far_eligible_last": BATCH_CAP_LAST_FAR.load(Ordering::Relaxed),
        "cutoff_m_last": (f32::from_bits(BATCH_CAP_LAST_CUT_M.load(Ordering::Relaxed)) * 10.0).round() / 10.0,
        "skipped_total": BATCH_CAP_TOTAL_SKIPPED.load(Ordering::Relaxed),
        "capped_frames": BATCH_CAP_FRAMES.load(Ordering::Relaxed),
        "smoothed_terrain_gpu_ms": (crate::render::frame_pacer::smoothed_gpu_terrain_ms() * 1000.0).round() / 1000.0,
        "check": batch_cap_check(),
        "terrain_ab": batch_cap_terrain_ab(),
        "frame_ab": batch_cap_frame_ab(),
        "acceptance": batch_cap_acceptance(),
    })
}

/// Frame-stats view of the adaptive cap for the terrain cost op.
pub(crate) fn adaptive_horizon_report() -> serde_json::Value {
    use std::sync::atomic::Ordering;
    let gpu_ms = crate::render::frame_pacer::smoothed_gpu_frame_ms();
    let enabled = adaptive_horizon_enabled();
    let last_eligible = ADAPTIVE_LAST_ELIGIBLE.load(Ordering::Relaxed) as usize;
    let predicted_clipped_now = last_eligible
        .saturating_sub(adaptive_keep(last_eligible, if enabled { adaptive_scale(gpu_ms) } else { 1.0 }));
    serde_json::json!({
        "enabled": enabled,
        "launch": adaptive_horizon_launch(),
        "preference": adaptive_horizon_pref(),
        "switch": ADAPTIVE_SWITCH,
        "live_override": crate::dev_switches::session_override(ADAPTIVE_SWITCH),
        "smoothed_gpu_ms": (gpu_ms * 1000.0).round() / 1000.0,
        "scale": if enabled { adaptive_scale(gpu_ms) } else { 1.0 },
        // Share actually drawn last frame after the recovery rate limit.
        "applied_scale": (adaptive_applied_scale() * 1000.0).round() / 1000.0,
        "recover_step": ADAPTIVE_RECOVER_STEP,
        // Frames to climb from the 25% floor back to full draws.
        "recover_frames_from_floor": ((1.0 - ADAPTIVE_MIN_SCALE) / ADAPTIVE_RECOVER_STEP).round() as u32,
        "clipped_last": ADAPTIVE_LAST_CLIPPED.load(Ordering::Relaxed),
        "clipped_total": ADAPTIVE_TOTAL_CLIPPED.load(Ordering::Relaxed),
        "eligible_last": ADAPTIVE_LAST_ELIGIBLE.load(Ordering::Relaxed),
        "drawn_last": ADAPTIVE_LAST_ELIGIBLE.load(Ordering::Relaxed)
            .saturating_sub(ADAPTIVE_LAST_CLIPPED.load(Ordering::Relaxed)),
        "clipped_frames": ADAPTIVE_CLIPPED_FRAMES.load(Ordering::Relaxed),
        "smoothed_terrain_gpu_ms": (crate::render::frame_pacer::smoothed_gpu_terrain_ms() * 1000.0).round() / 1000.0,
        "over_ms": ADAPTIVE_OVER_MS,
        "floor_ms": ADAPTIVE_FLOOR_MS,
        "min_scale": ADAPTIVE_MIN_SCALE,
        // Draw share at fixed GPU ms points, so the curve can be checked headless.
        "curve": ADAPTIVE_CURVE_MS.iter()
            .map(|&ms| serde_json::json!({"gpu_ms": ms, "scale": (adaptive_scale(ms) * 1000.0).round() / 1000.0}))
            .collect::<Vec<_>>(),
        "curve_scale_25ms": (adaptive_scale(25.0) * 1000.0).round() / 1000.0,
        "curve_scale_40ms": adaptive_scale(40.0),
        // Batch counts the cutoff would keep out of 1000 eligible, same rounding as draws.
        "kept_per_1000_at_25ms": adaptive_keep(1000, adaptive_scale(25.0)),
        "kept_per_1000_at_40ms": adaptive_keep(1000, adaptive_scale(40.0)),
        "clipped_per_1000_at_25ms": 1000 - adaptive_keep(1000, adaptive_scale(25.0)),
        // Batches last frame's eligible set would lose at the current target share.
        "predicted_clipped_now": predicted_clipped_now,
        // `--horizon-batch-reuse`: frames that replayed last frame's draw list.
        "batch_reuse": super::batches::batch_reuse_report(),
        // `--horizon-front-to-back`: radial bucket draw order beyond 64 m.
        "front_to_back": super::batches::front_to_back_report(),
        "upload_throttle": upload_throttle_report(),
        "resident_disc_cull": resident_disc_report(),
        "batch_budget_cap": batch_cap_report(),
    })
}

// Windows follows the repository's existing read-only kernel32 FFI style.
// On other platforms we currently have no verified RAM/commit measurement, so
// expansion is denied rather than inventing capacity from a configured ceiling.
fn usable_cpu_bytes(physical: u64, commit: u64, address_space: u64) -> usize {
    usize::try_from(physical.min(commit).min(address_space)).unwrap_or(usize::MAX)
}
#[cfg(windows)]
fn cpu_available() -> Option<usize> {
    #[repr(C)]
    #[derive(Default)]
    struct MemoryStatus {
        length: u32, load: u32, total_phys: u64, avail_phys: u64,
        total_page: u64, avail_page: u64, total_virtual: u64, avail_virtual: u64,
        avail_extended: u64,
    }
    #[link(name="kernel32")]
    unsafe extern "system" { fn GlobalMemoryStatusEx(status: *mut MemoryStatus) -> i32; }
    let mut status = MemoryStatus { length: std::mem::size_of::<MemoryStatus>() as u32, ..Default::default() };
    // Correct MEMORYSTATUSEX layout; initialized writable storage lives through
    // this synchronous read-only OS query. No handles are acquired.
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    (ok != 0).then(|| usable_cpu_bytes(status.avail_phys, status.avail_page, status.avail_virtual))
}
#[cfg(not(windows))]
fn cpu_available() -> Option<usize> { None }


#[cfg(test)]
mod tests {
    use super::*;
    fn ample()->Headroom { Headroom {gpu_live:true,gpu_age_ms:Some(0),gpu_budget:24*1024*MIB,
        gpu_usage:3*1024*MIB,gpu_policy:5*1024*MIB,cpu_available:Some(16*1024*MIB)} }
    #[test]
    fn every_cpu_and_gpu_tier_boundary_is_monotone_and_bounded() {
        for (index,&limit) in TIERS.iter().enumerate().skip(1) {
            let prior=TIERS[index-1];
            let peak=cpu_build_peak(limit,0);
            assert_eq!(select(Headroom {cpu_available:Some(peak),..ample()},0).limit,limit);
            assert_eq!(select(Headroom {cpu_available:Some(peak-1),..ample()},0).limit,prior);
            assert_eq!(select(Headroom {gpu_policy:limit,..ample()},0).limit,limit);
            assert_eq!(select(Headroom {gpu_policy:limit-1,..ample()},0).limit,prior);
            let h=ample();let reserve=(h.gpu_budget/5).max(512*MIB);
            assert_eq!(select(Headroom {gpu_usage:h.gpu_budget-reserve-3*limit,..h},0).limit,limit);
            assert_eq!(select(Headroom {gpu_usage:h.gpu_budget-reserve-3*limit+1,..h},0).limit,prior);
        }
        assert_eq!(select(ample(),0).limit,MAX_PUBLICATION_LIMIT);
        assert_eq!(BASE_LIMIT,192*MIB);
        assert_eq!(cpu_build_peak(256*MIB,0),2560*MIB);
        assert_eq!(cpu_build_peak(MAX_PUBLICATION_LIMIT,0),4608*MIB);
    }
    #[test]
    fn unknown_stale_and_low_telemetry_keep_legacy_limit() {
        for (h,reason) in [
            (Headroom {gpu_live:false,..ample()},Denied::GpuUnknown),
            (Headroom {gpu_age_ms:None,..ample()},Denied::GpuUnknown),
            (Headroom {gpu_age_ms:Some(5_001),..ample()},Denied::GpuStale),
            (Headroom {gpu_policy:BASE_LIMIT,..ample()},Denied::GpuPolicy),
            (Headroom {gpu_usage:24*1024*MIB,..ample()},Denied::GpuPressure),
            (Headroom {cpu_available:None,..ample()},Denied::CpuUnknown),
            (Headroom {cpu_available:Some(1100*MIB),..ample()},Denied::CpuPressure),
        ] {let decision=select(h,0);assert_eq!(decision.limit,BASE_LIMIT);assert_eq!(decision.denial,Some(reason));}
        assert_eq!(select(ample(),0).limit,MAX_PUBLICATION_LIMIT);
    }
    #[test]
    fn retained_base_is_credited_once_and_never_fictitiously() {
        let limit=MAX_PUBLICATION_LIMIT;let capacity=184*MIB;
        let before=Headroom {cpu_available:Some(cpu_build_peak(limit,0)),..ample()};
        assert_eq!(admission_at(before,Phase::Build {retained_base:0},limit),Ok(()));
        let after=Headroom {cpu_available:Some(before.cpu_available.unwrap()-capacity),..before};
        assert_eq!(admission_at(after,Phase::Build {retained_base:capacity},limit),Ok(()));
        assert_eq!(admission_at(after,Phase::Build {retained_base:0},limit),Err(Denied::CpuPressure));
        assert_eq!(cpu_build_peak(limit,usize::MAX),cpu_build_peak(limit,2*BASE_LIMIT));
    }
    #[test]
    fn owned_pages_and_partial_buffers_do_not_revoke_admission() {
        for &limit in TIERS.iter().skip(1) {
            let h=ample();let reserve=(h.gpu_budget/5).max(512*MIB);
            let initial=Headroom {cpu_available:Some(cpu_build_peak(limit,0)+32*MIB),
                gpu_usage:h.gpu_budget-reserve-3*limit-8*MIB,..h};
            assert_eq!(admission_at(initial,Phase::Build {retained_base:0},limit),Ok(()));
            for allocated in [0,limit/2,limit] {
                let live=Headroom {cpu_available:Some(initial.cpu_available.unwrap()-limit),gpu_usage:initial.gpu_usage+allocated,..initial};
                assert_eq!(admission_at(live,Phase::Upload {unallocated_gpu:limit-allocated},limit),Ok(()));
            }
            assert_eq!(admission_at(Headroom {cpu_available:Some(2*limit-1),..initial},Phase::Upload {unallocated_gpu:0},limit),Err(Denied::CpuPressure));
        }
    }
    #[test]
    fn physical_commit_address_space_and_total_admission_are_checked() {
        let plenty=(16*1024*MIB) as u64;let low=(512*MIB) as u64;
        for (physical,commit,address) in [(low,plenty,plenty),(plenty,low,plenty),(plenty,plenty,low)] {
            assert_eq!(select(Headroom {cpu_available:Some(usable_cpu_bytes(physical,commit,address)),..ample()},0).limit,BASE_LIMIT);
        }
        assert!(admits(MAX_PUBLICATION_LIMIT-8,8,MAX_PUBLICATION_LIMIT));
        assert!(!admits(MAX_PUBLICATION_LIMIT-8,9,MAX_PUBLICATION_LIMIT));
        assert!(!admits(usize::MAX,1,usize::MAX));
    }
    #[test]
    fn unknown_to_fresh_can_change_allowance_but_grace_is_bounded() {
        use std::time::Duration;
        assert!(telemetry_grace(Some(Denied::GpuUnknown),Duration::ZERO));
        assert!(!telemetry_grace(Some(Denied::GpuUnknown),Duration::from_secs(6)));
        assert!(!telemetry_grace(Some(Denied::CpuPressure),Duration::ZERO));
        assert_eq!(select(Headroom {gpu_live:false,..ample()},0).limit,BASE_LIMIT);
        assert_eq!(select(ample(),0).limit,MAX_PUBLICATION_LIMIT);
    }
}
