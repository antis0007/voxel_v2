//! Limits GPU work in flight before acquiring a swapchain image.
//!
//! Queue completion bounds the backlog of our own submissions. The Vulkan
//! acquire can still wait for the presentation engine to release an image.
use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

pub(crate) struct Completion(Arc<AtomicBool>);

pub(crate) struct FramePacer<T = Completion> {
    latency: usize,
    submitted: VecDeque<T>,
    blocked_since: Cell<Option<Instant>>,
}

impl<T> FramePacer<T> {
    pub(crate) fn new(desired_maximum_frame_latency: u32) -> Self {
        let latency = desired_maximum_frame_latency.max(1) as usize;
        Self { latency, submitted: VecDeque::with_capacity(latency + 1), blocked_since: Cell::new(None) }
    }

    /// Record the last submission of a presented frame.
    pub(crate) fn submitted(&mut self, index: T) {
        self.submitted.push_back(index);
        while self.submitted.len() > self.latency {
            self.submitted.pop_front();
        }
    }

    /// The submission whose present frees the next swapchain image, once
    /// `latency` frames are in flight.
    fn gate(&self) -> Option<&T> {
        (self.submitted.len() == self.latency).then(|| &self.submitted[0])
    }
}

impl FramePacer {
    fn enabled() -> bool {
        static ENABLED: OnceLock<bool> = OnceLock::new();
        *ENABLED.get_or_init(|| std::env::var("VOXEL_FRAME_PACER").map_or(true, |v| v != "0"))
    }

    pub(crate) fn reset(&mut self) {
        self.submitted.clear();
        self.blocked_since.set(None);
    }

    pub(crate) fn track_submission(&mut self, queue: &wgpu::Queue) {
        FIRST_FRAME_SUBMITTED.store(true, Ordering::Relaxed);
        if !Self::enabled() {
            return;
        }
        let done = Arc::new(AtomicBool::new(false));
        let completion = Arc::clone(&done);
        queue.on_submitted_work_done(move || completion.store(true, Ordering::Release));
        self.submitted(Completion(done));
    }

    /// Service completion callbacks without waiting on a Vulkan fence on
    /// the event thread. Acquiring still requires the same completed frame.
    pub(crate) fn ready(&self, device: &wgpu::Device) -> bool {
        let Some(Completion(done)) = self.gate() else { return true };
        if !done.load(Ordering::Acquire) {
            let now = Instant::now();
            if let Err(error) = device.poll(wgpu::PollType::Poll) {
                eprintln!("[frame-pacer] completion poll failed: {error:?}");
                return false;
            }
            if !done.load(Ordering::Acquire) {
                if self.blocked_since.get().is_none() {
                    self.blocked_since.set(Some(now));
                }
                BACKPRESSURE_WAITS.fetch_add(1, Ordering::Relaxed);
                BACKPRESSURE_RECENT.store(true, Ordering::Relaxed);
                return false;
            }
        }
        if self.blocked_since.get().is_none() {
            // Acquired without holding a frame back: backpressure has cleared.
            BACKPRESSURE_RECENT.store(false, Ordering::Relaxed);
        }
        if let Some(started) = self.blocked_since.take() {
            let elapsed = started.elapsed();
            if elapsed >= Duration::from_millis(50) {
                eprintln!("[frame-pacer] GPU backpressure_ms={:.2}", elapsed.as_secs_f64() * 1000.0);
            }
        }
        true
    }
}

/// `--render-telemetry` startup flag (default off): records pipeline-creation
/// durations for the `render_telemetry` inspect section. Parsed once.
pub(crate) fn render_telemetry_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--render-telemetry"))
}

/// Most pipeline timings kept; later creations only add to the totals.
const PIPELINE_TIMING_CAP: usize = 128;
/// Set once the first frame has been submitted; pipeline creations after it count as lazy.
static FIRST_FRAME_SUBMITTED: AtomicBool = AtomicBool::new(false);

/// True once the first frame has been submitted.
pub(crate) fn first_frame_submitted() -> bool {
    FIRST_FRAME_SUBMITTED.load(Ordering::Relaxed)
}

/// One timed pipeline creation: label, duration, created after the first frame.
#[derive(Clone, Debug)]
pub(crate) struct PipelineTiming {
    pub label: String,
    pub ms: f32,
    pub lazy: bool,
}

/// Bounded pipeline-creation records plus totals over every timed creation.
struct PipelineTimings {
    rows: Vec<PipelineTiming>,
    count: u32,
    total_ms: f64,
    eager_count: u32,
    lazy_count: u32,
    lazy_ms: f64,
}

static PIPELINE_TIMINGS: std::sync::Mutex<PipelineTimings> = std::sync::Mutex::new(PipelineTimings {
    rows: Vec::new(), count: 0, total_ms: 0.0, eager_count: 0, lazy_count: 0, lazy_ms: 0.0,
});

/// Runs `create` and, only with `--render-telemetry`, records how long it took
/// and whether it ran at startup or lazily after the first frame.
pub(crate) fn time_pipeline<T>(label: &str, create: impl FnOnce() -> T) -> T {
    if !render_telemetry_enabled() {
        return create();
    }
    let lazy = FIRST_FRAME_SUBMITTED.load(Ordering::Relaxed);
    let start = Instant::now();
    let out = create();
    let ms = start.elapsed().as_secs_f32() * 1000.0;
    let mut g = PIPELINE_TIMINGS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if g.rows.len() < PIPELINE_TIMING_CAP {
        g.rows.push(PipelineTiming { label: label.to_owned(), ms, lazy });
    }
    g.count = g.count.saturating_add(1);
    g.total_ms += f64::from(ms);
    if lazy {
        g.lazy_count = g.lazy_count.saturating_add(1);
        g.lazy_ms += f64::from(ms);
    } else {
        g.eager_count = g.eager_count.saturating_add(1);
    }
    out
}

/// Read-only copy of the kept pipeline-creation records.
pub(crate) fn pipeline_timings_snapshot() -> Vec<PipelineTiming> {
    PIPELINE_TIMINGS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).rows.clone()
}

/// Read-only readout of recorded pipeline-creation durations.
pub(crate) fn pipeline_timing_report() -> serde_json::Value {
    let round = |v: f64| (v * 1000.0).round() / 1000.0;
    let snapshot = pipeline_timings_snapshot();
    let rows: Vec<serde_json::Value> = snapshot.iter()
        .map(|r| serde_json::json!({"label":r.label,"ms":round(f64::from(r.ms)),"lazy":r.lazy}))
        .collect();
    // Per-label totals over the kept rows (a label rebuilt lazily shows up as one
    // entry with count > 1), slowest first; ties keep first-seen order.
    let mut by_label: Vec<(&str, u32, f64, u32)> = Vec::new();
    for r in &snapshot {
        match by_label.iter_mut().find(|e| e.0 == r.label) {
            Some(e) => { e.1 += 1; e.2 += f64::from(r.ms); if r.lazy { e.3 += 1; } }
            None => by_label.push((r.label.as_str(), 1, f64::from(r.ms), u32::from(r.lazy))),
        }
    }
    by_label.sort_by(|a, b| b.2.total_cmp(&a.2));
    const SLOWEST_SHOWN: usize = 8;
    let by_label_json: Vec<serde_json::Value> = by_label.iter()
        .map(|(label, count, ms, lazy)| serde_json::json!({"label":label,"count":count,"total_ms":round(*ms),"lazy_count":lazy}))
        .collect();
    let slowest: Vec<&str> = by_label.iter().take(SLOWEST_SHOWN).map(|e| e.0).collect();
    let max_ms = snapshot.iter().map(|r| f64::from(r.ms)).fold(0.0, f64::max);
    // Horizon pipeline rows (eager at startup vs lazy on first horizon draw under
    // `--lazy-horizon-pipeline`), for before/after startup compile comparisons.
    let (mut hz_eager, mut hz_eager_ms, mut hz_lazy, mut hz_lazy_ms) = (0u32, 0.0f64, 0u32, 0.0f64);
    for r in snapshot.iter().filter(|r| r.label.contains("horizon")) {
        if r.lazy { hz_lazy += 1; hz_lazy_ms += f64::from(r.ms); } else { hz_eager += 1; hz_eager_ms += f64::from(r.ms); }
    }
    // Disk-ledger deferral counters (recorded with or without `--render-telemetry`),
    // so one report reads startup ms beside deferred builds and shader modules.
    let (hz_deferred, hz_built, hz_first_use_ms, deferred_modules) =
        crate::render::pipeline_cache::horizon_deferral_counts();
    let horizon = serde_json::json!({"lazy_flag":crate::render::pipeline_cache::lazy_horizon_pipeline(),
        "eager_count":hz_eager,"eager_ms":round(hz_eager_ms),"lazy_count":hz_lazy,"lazy_ms":round(hz_lazy_ms),
        "deferred":hz_deferred,"built":hz_built,"pending":hz_deferred.saturating_sub(hz_built),
        "first_use_ms":round(hz_first_use_ms),"deferred_shader_modules":deferred_modules});
    // `--lazy-posed-assets-pipeline`: posing builds, those through the disk cache, last ms.
    let (posed_flag, posed_builds, posed_cached, posed_last_ms) = super::posed_assets::lazy_stats();
    let (cache_state, cache_seeded_bytes) = crate::render::pipeline_cache::disk_cache_state();
    let (posed_startup, posed_reloads, posed_reloads_cached) = super::posed_assets::lazy_reload_stats();
    let posed_assets = serde_json::json!({"lazy_flag":posed_flag,"builds":posed_builds,
        "cached_builds":posed_cached,"last_build_ms":round(f64::from(posed_last_ms)),
        "builds_before_first_frame":posed_startup,"reloads":posed_reloads,
        "cached_reloads":posed_reloads_cached,
        "cache_state":cache_state,"cache_seeded_bytes":cache_seeded_bytes});
    let g = PIPELINE_TIMINGS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    serde_json::json!({"enabled":render_telemetry_enabled(),
        "first_frame_submitted":FIRST_FRAME_SUBMITTED.load(Ordering::Relaxed),
        "count":g.count,"total_ms":round(g.total_ms),
        "eager_count":g.eager_count,"lazy_count":g.lazy_count,
        "eager_ms":round(g.total_ms - g.lazy_ms),"lazy_ms":round(g.lazy_ms),
        "kept":rows.len(),"cap":PIPELINE_TIMING_CAP,"pipelines":rows,
        "distinct_labels":by_label_json.len(),"max_ms":round(max_ms),
        "slowest":slowest,"by_label":by_label_json,"horizon":horizon,"posed_assets":posed_assets,
        "terrain_screen_cull":terrain_screen_cull_telemetry(),
        "smoothed_gpu_ms":smoothed_gpu_frame_ms(),
        "cloud_step_tier":super::cloud_governor::step_tier_report()})
}

/// Screen-size terrain cull readout for render telemetry: rejected chunks last
/// frame beside the smoothed terrain pass GPU ms, so a threshold A/B reads both.
pub(crate) fn terrain_screen_cull_telemetry() -> serde_json::Value {
    use crate::render::streaming::gpu_cull;
    serde_json::json!({"min_diameter_flag_px":gpu_cull::cli_min_diameter_px(),
        "diameter_flag_active":gpu_cull::diameter_flag_active(),
        "live_diameter_active":gpu_cull::live_diameter_active(),
        "min_proj_px":gpu_cull::min_proj_px(),
        "pacer_far_subpixel":{"enabled":pacer_far_subpixel_cull_enabled(),
            "backpressure":backpressure_active(),"active":gpu_cull::pacer_far_subpixel_active(),
            "dispatches":gpu_cull::pacer_far_cull_totals().0,
            "culled_total":gpu_cull::pacer_far_cull_totals().1},
        "near_m":gpu_cull::screen_cull_near_chunks() * crate::world::CHUNK_SIZE as f32,
        "rejected_chunks":gpu_cull::last_screen_size_culled(),
        "terrain_gpu_ms_smoothed":smoothed_gpu_terrain_ms(),
        "shadow_terrain_max_dist":crate::render::shadow::terrain_max_dist_report(),
        "horizon_front_to_back":crate::render::horizon::batches::front_to_back_report(),
        "pacer_horizon_batch_trim":crate::render::horizon::pacer_horizon_trim_report(),
        "ab":gpu_cull::threshold_ab_report()})
}

/// Times `ready` found the GPU still behind (acquire held back), process-wide.
static BACKPRESSURE_WAITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Monotonic count of backpressure waits; a reader compares two values to see
/// whether the pacer held a frame back in between.
pub(crate) fn backpressure_waits() -> u64 {
    BACKPRESSURE_WAITS.load(Ordering::Relaxed)
}

/// Set when `ready` adds to `BACKPRESSURE_WAITS`, cleared by the next acquire
/// that did not have to wait.
static BACKPRESSURE_RECENT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Read-only: the pacer held back the latest frame (a wait was counted and no
/// unblocked acquire has followed yet).
pub(crate) fn backpressure_active() -> bool {
    BACKPRESSURE_RECENT.load(Ordering::Relaxed)
}

/// `--pacer-far-shadow-footprint-cull` startup flag (default off), parsed once:
/// outer shadow cascades skip terrain casters beyond 64 m under 4 texels wide
/// while the pacer reports backpressure.
pub(crate) fn far_shadow_footprint_cull_flag() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--pacer-far-shadow-footprint-cull"))
}

/// `--pacer-far-shadow-refit-deadband` startup flag (default off), parsed once:
/// outer cascades beyond 64 m coalesce refit/uncovered redraws under pressure.
pub(crate) fn far_shadow_refit_deadband_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--pacer-far-shadow-refit-deadband"))
}

/// Flag on, view 64 and the pacer under GPU pressure or backpressure.
pub(crate) fn far_shadow_refit_deadband_active() -> bool {
    if !far_shadow_refit_deadband_enabled() { return false; }
    let (pressure, at_view) = gpu_pressure_at_view_64();
    at_view && (pressure || backpressure_active())
}

/// `--pacer-far-subpixel-cull` startup flag (default off), parsed once.
pub(crate) fn pacer_far_subpixel_cull_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--pacer-far-subpixel-cull"))
}

/// Flag on, view 64 and the pacer under GPU backpressure (held frame or over
/// budget). False with the flag off.
pub(crate) fn pacer_far_subpixel_cull_active() -> bool {
    if !pacer_far_subpixel_cull_enabled() { return false; }
    let (pressure, at_view) = gpu_pressure_at_view_64();
    at_view && (pressure || backpressure_active())
}

/// Smoothed GPU frame time (f32 bits; 0 = no sample yet), fed from completed
/// timestamp samples. Read by the adaptive horizon draw cap.
static SMOOTHED_GPU_MS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
const GPU_EMA_WEIGHT: f32 = 0.1;

/// Fold one completed GPU frame total into the smoothed value; hitches over 1 s
/// and invalid samples are ignored.
pub(crate) fn record_gpu_frame_ms(ms: f32) {
    if !ms.is_finite() || ms <= 0.0 || ms > 1000.0 { return; }
    let prev = smoothed_gpu_frame_ms();
    let next = if prev <= 0.0 { ms } else { prev + (ms - prev) * GPU_EMA_WEIGHT };
    SMOOTHED_GPU_MS.store(next.to_bits(), Ordering::Relaxed);
    // Sustained-over-budget streak: counts consecutive smoothed samples above
    // the frame budget, decays on samples under it. Read by opt-in consumers only.
    let streak = OVER_BUDGET_STREAK.load(Ordering::Relaxed);
    let streak = if next > OVER_BUDGET_MS { streak.saturating_add(1).min(OVER_BUDGET_STREAK_MAX) } else { streak.saturating_sub(2) };
    OVER_BUDGET_STREAK.store(streak, Ordering::Relaxed);
    if adaptive_coarse_ring_enabled() {
        adaptive_coarse_ring_step(next);
    }
    if adaptive_far_voxel_budget_enabled() {
        adaptive_far_voxel_step(next);
    }
    record_far_voxel_arm_ms(ms);
}

/// Per-arm GPU frame ms for the far-voxel budget A/B: slot 0 = flag off,
/// 1..=3 = tiers 0..2 (f32 bits EMA, 0 = no sample). Read-only telemetry.
static FAR_VOXEL_ARM_MS: [std::sync::atomic::AtomicU32; 4] = [const { std::sync::atomic::AtomicU32::new(0) }; 4];
static FAR_VOXEL_ARM_SAMPLES: [std::sync::atomic::AtomicU64; 4] = [const { std::sync::atomic::AtomicU64::new(0) }; 4];

/// Fold one raw GPU frame sample into the arm active when it completed.
fn record_far_voxel_arm_ms(ms: f32) {
    let slot = if adaptive_far_voxel_budget_enabled() {
        (FAR_VOXEL_TIER.load(Ordering::Relaxed) as usize + 1).min(FAR_VOXEL_ARM_MS.len() - 1)
    } else { 0 };
    let (Some(cell), Some(count)) = (FAR_VOXEL_ARM_MS.get(slot), FAR_VOXEL_ARM_SAMPLES.get(slot)) else { return };
    let prev = f32::from_bits(cell.load(Ordering::Relaxed));
    let next = if prev <= 0.0 { ms } else { prev + (ms - prev) * GPU_EMA_WEIGHT };
    cell.store(next.to_bits(), Ordering::Relaxed);
    count.fetch_add(1, Ordering::Relaxed);
}

/// `--adaptive-far-voxel-budget` startup flag (default off), parsed once.
fn adaptive_far_voxel_budget_startup() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--adaptive-far-voxel-budget"))
}

/// Session override of `--adaptive-far-voxel-budget` (tune `adaptive_far_voxel_budget`):
/// 0 = off, 1 = on, anything else = no override, use the startup flag.
static ADAPTIVE_FAR_VOXEL_LIVE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(u8::MAX);

/// Far-voxel budget step active: the session override if set, else the startup flag.
pub(crate) fn adaptive_far_voxel_budget_enabled() -> bool {
    match ADAPTIVE_FAR_VOXEL_LIVE.load(Ordering::Relaxed) {
        0 => false,
        1 => true,
        _ => adaptive_far_voxel_budget_startup(),
    }
}

/// Tune `adaptive_far_voxel_budget`: `Some(on)` overrides the startup flag for
/// the session, `None` returns to it. Any change restarts at tier 0 (full ring,
/// uncapped walk), so a same-session A/B starts both arms from the same state.
pub(crate) fn set_adaptive_far_voxel_budget_live(on: Option<bool>) {
    let v = on.map_or(u8::MAX, u8::from);
    if ADAPTIVE_FAR_VOXEL_LIVE.swap(v, Ordering::Relaxed) != v {
        FAR_VOXEL_TIER.store(0, Ordering::Relaxed);
        FAR_VOXEL_RUN.store(0, Ordering::Relaxed);
    }
}

/// Far-voxel budget tiers: share of the outer ring radius kept.
const FAR_VOXEL_TIERS: [f32; 3] = [1.0, 0.75, 0.50];
/// Smoothed GPU ms above which the tier steps down, and below which it steps up.
const FAR_VOXEL_DOWN_MS: f32 = 16.6;
const FAR_VOXEL_UP_MS: f32 = 13.0;
/// Consecutive samples on one side of a threshold before a tier move.
const FAR_VOXEL_HYSTERESIS: u32 = 12;
static FAR_VOXEL_TIER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Signed run: positive counts over-budget samples, negative counts relaxed ones.
static FAR_VOXEL_RUN: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
static FAR_VOXEL_MOVES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// One hysteresis step of the far-voxel tier from the smoothed GPU frame time.
fn adaptive_far_voxel_step(smoothed_ms: f32) {
    // Pinned tier: the controller holds still so each arm can be measured.
    if let Some(pin) = far_voxel_tier_pin() {
        FAR_VOXEL_TIER.store(pin, Ordering::Relaxed);
        FAR_VOXEL_RUN.store(0, Ordering::Relaxed);
        return;
    }
    let run = FAR_VOXEL_RUN.load(Ordering::Relaxed);
    let tier = FAR_VOXEL_TIER.load(Ordering::Relaxed);
    let (next, run, moved) = far_voxel_tier_decide(tier, run, smoothed_ms);
    FAR_VOXEL_TIER.store(next, Ordering::Relaxed);
    FAR_VOXEL_RUN.store(run, Ordering::Relaxed);
    if moved {
        FAR_VOXEL_MOVES.fetch_add(1, Ordering::Relaxed);
    }
}

/// Session pin of the far-voxel tier (tune `adaptive_far_voxel_tier`): tier + 1,
/// 0 = no pin (the controller steps). Only applies while the budget flag is on.
static FAR_VOXEL_TIER_PIN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn far_voxel_tier_pin() -> Option<u32> {
    FAR_VOXEL_TIER_PIN.load(Ordering::Relaxed).checked_sub(1)
}

/// Tune `adaptive_far_voxel_tier`: `Some(0..=2)` pins the tier (applied at once
/// and held while the flag is on); `None` unpins and restarts at tier 0.
pub(crate) fn set_adaptive_far_voxel_tier_pin(tier: Option<u32>) -> Result<(), String> {
    let last = (FAR_VOXEL_TIERS.len() - 1) as u32;
    let v = match tier {
        None => 0,
        Some(t) if t <= last => t + 1,
        Some(t) => return Err(format!("adaptive_far_voxel_tier must be 0..={last} or null; got {t}")),
    };
    if FAR_VOXEL_TIER_PIN.swap(v, Ordering::Relaxed) != v {
        FAR_VOXEL_TIER.store(v.saturating_sub(1), Ordering::Relaxed);
        FAR_VOXEL_RUN.store(0, Ordering::Relaxed);
    }
    Ok(())
}

/// Pure tier decision shared by the live pacer and the headless replay:
/// `(tier, run, smoothed_ms) -> (next tier, next run, moved)`.
fn far_voxel_tier_decide(tier: u32, run: i32, smoothed_ms: f32) -> (u32, i32, bool) {
    let run = if smoothed_ms > FAR_VOXEL_DOWN_MS {
        run.max(0).saturating_add(1)
    } else if smoothed_ms < FAR_VOXEL_UP_MS {
        run.min(0).saturating_sub(1)
    } else {
        0
    };
    let last = (FAR_VOXEL_TIERS.len() - 1) as u32;
    if run >= FAR_VOXEL_HYSTERESIS as i32 && tier < last {
        (tier + 1, 0, true)
    } else if run <= -(FAR_VOXEL_HYSTERESIS as i32) && tier > 0 {
        (tier - 1, 0, true)
    } else {
        (tier, run, false)
    }
}

/// Most samples one replay accepts.
const FAR_VOXEL_REPLAY_MAX: usize = 512;

/// Headless replay of the tier stepping over smoothed-GPU-ms samples (tune
/// `adaptive_far_voxel_replay`). Starts at tier 0 and never touches live state.
/// `{samples, tiers, final_tier, final_scale, final_brick_steps, moves, truncated}`.
pub(crate) fn adaptive_far_voxel_replay(samples: &[f32]) -> serde_json::Value {
    let used = &samples[..samples.len().min(FAR_VOXEL_REPLAY_MAX)];
    let (mut tier, mut run, mut moves) = (0u32, 0i32, 0u32);
    let mut tiers = Vec::with_capacity(used.len());
    for &ms in used {
        if ms.is_finite() && ms > 0.0 && ms <= 1000.0 {
            let (t, r, moved) = far_voxel_tier_decide(tier, run, ms);
            tier = t;
            run = r;
            moves += u32::from(moved);
        }
        tiers.push(tier);
    }
    let idx = tier as usize;
    serde_json::json!({"samples":used.len(),"tiers":tiers,"final_tier":tier,
        "final_scale":FAR_VOXEL_TIERS.get(idx).copied().unwrap_or(1.0),
        "final_brick_steps":FAR_VOXEL_BRICK_STEPS.get(idx).copied().unwrap_or(24),
        "moves":moves,"truncated":samples.len() > used.len()})
}

/// Outer-radius share per tier, for read-only reports (replay ring mapping).
pub(crate) fn far_voxel_tier_scales() -> &'static [f32] {
    &FAR_VOXEL_TIERS
}

/// Share of the far-voxel outer radius to keep: 1.0 when the flag is off.
pub(crate) fn adaptive_far_voxel_budget_scale() -> f32 {
    let base = if adaptive_far_voxel_budget_enabled() {
        let tier = FAR_VOXEL_TIER.load(Ordering::Relaxed) as usize;
        FAR_VOXEL_TIERS.get(tier).copied().unwrap_or(1.0)
    } else {
        1.0
    };
    // `budget_outer` floors at the inner ring and 64 m, so near terrain is untouched.
    if far_voxel_view64_clamp_active() { base * FAR_VOXEL_VIEW64_CLAMP_SHARE } else { base }
}

/// `--pacer-far-voxel-view64-clamp` startup flag (default off), parsed once.
fn far_voxel_view64_clamp_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--pacer-far-voxel-view64-clamp"))
}

/// Share of baseline brick steps and outer radius kept while the view-64 clamp is active.
const FAR_VOXEL_VIEW64_CLAMP_SHARE: f32 = 0.65;
/// Frames the far-voxel draw path saw the view-64 clamp active / times it engaged.
static FAR_VOXEL_VIEW64_CLAMP_FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static FAR_VOXEL_VIEW64_CLAMP_ENGAGES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static FAR_VOXEL_VIEW64_CLAMP_LAST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Flag on and the GPU over budget at view 64. False with the flag off.
pub(crate) fn far_voxel_view64_clamp_active() -> bool {
    if !far_voxel_view64_clamp_enabled() { return false; }
    let (pressure, at_view) = gpu_pressure_at_view_64();
    pressure && at_view
}

/// Called once per far-voxel prepare: counts clamp-active frames and engages.
pub(crate) fn note_far_voxel_view64_clamp_frame() {
    let active = far_voxel_view64_clamp_active();
    if active { FAR_VOXEL_VIEW64_CLAMP_FRAMES.fetch_add(1, Ordering::Relaxed); }
    if active && !FAR_VOXEL_VIEW64_CLAMP_LAST.swap(true, Ordering::Relaxed) {
        FAR_VOXEL_VIEW64_CLAMP_ENGAGES.fetch_add(1, Ordering::Relaxed);
    } else if !active {
        FAR_VOXEL_VIEW64_CLAMP_LAST.store(false, Ordering::Relaxed);
    }
}

/// `--pacer-far-cutout-cull` startup flag (default off), parsed once.
fn pacer_far_cutout_cull_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--pacer-far-cutout-cull"))
}

/// Distance kept for cutout/foliage draws while the cull is active.
const PACER_FAR_CUTOUT_KEEP_M: f32 = 64.0;
/// Frames the cull applied / cutout draws and indices it left out since startup.
static PACER_FAR_CUTOUT_FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static PACER_FAR_CUTOUT_DRAWS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static PACER_FAR_CUTOUT_INDICES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static PACER_FAR_CUTOUT_LAST_DRAWS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// A/B at view 64 (flag on only): raw terrain GPU microseconds and sample
/// counts on frames with the cull active ([0]) vs inactive ([1]).
static PACER_FAR_CUTOUT_AB_US: [std::sync::atomic::AtomicU64; 2] =
    [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)];
static PACER_FAR_CUTOUT_AB_N: [std::sync::atomic::AtomicU64; 2] =
    [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)];

/// Fold one terrain GPU sample into the far-cutout A/B; no-op with the flag
/// off or away from view 64.
fn fold_pacer_far_cutout_ab(ms: f32) {
    if !pacer_far_cutout_cull_enabled() || !ms.is_finite() { return; }
    let (pressure, at_view) = gpu_pressure_at_view_64();
    if !at_view { return; }
    let arm = usize::from(!pressure);
    if let (Some(sum), Some(n)) = (PACER_FAR_CUTOUT_AB_US.get(arm), PACER_FAR_CUTOUT_AB_N.get(arm)) {
        sum.fetch_add((ms.max(0.0) * 1000.0) as u64, Ordering::Relaxed);
        n.fetch_add(1, Ordering::Relaxed);
    }
}

/// Mean ms from a microsecond sum and count; `None` with no samples.
fn pacer_far_cutout_ab_mean(sum_us: u64, n: u64) -> Option<f64> {
    if n == 0 { return None; }
    Some(((sum_us as f64 / n as f64) / 1000.0 * 1000.0).round() / 1000.0)
}

/// Flag on and the GPU over budget at view 64. False with the flag off.
pub(crate) fn pacer_far_cutout_cull_active() -> bool {
    if !pacer_far_cutout_cull_enabled() { return false; }
    let (pressure, at_view) = gpu_pressure_at_view_64();
    pressure && at_view
}

/// Chunk-centre range for the cutout cap while active, `chunk_size` voxels per
/// chunk: 64 m plus the chunk half-diagonal, so no chunk with any part within
/// 64 m is dropped. 0.0 (no cap) when inactive.
pub(crate) fn pacer_far_cutout_range_m(chunk_size: i32) -> f32 {
    if !pacer_far_cutout_cull_active() { return 0.0; }
    PACER_FAR_CUTOUT_KEEP_M + chunk_size.max(0) as f32 * 0.866_025_4
}

/// One main terrain list built with the pacer cull applied: adds its skips.
pub(crate) fn note_pacer_far_cutout_culled(draws: u32, indices: u32) {
    PACER_FAR_CUTOUT_FRAMES.fetch_add(1, Ordering::Relaxed);
    PACER_FAR_CUTOUT_DRAWS.fetch_add(u64::from(draws), Ordering::Relaxed);
    PACER_FAR_CUTOUT_INDICES.fetch_add(u64::from(indices), Ordering::Relaxed);
    PACER_FAR_CUTOUT_LAST_DRAWS.store(draws, Ordering::Relaxed);
}

/// `{enabled, active, keep_m, frames, culled_draws, culled_indices, last_draws, smoothed_gpu_terrain_ms}`.
pub(crate) fn pacer_far_cutout_cull_report() -> serde_json::Value {
    serde_json::json!({"enabled":pacer_far_cutout_cull_enabled(),"active":pacer_far_cutout_cull_active(),
        "keep_m":PACER_FAR_CUTOUT_KEEP_M,
        "frames":PACER_FAR_CUTOUT_FRAMES.load(Ordering::Relaxed),
        "culled_draws":PACER_FAR_CUTOUT_DRAWS.load(Ordering::Relaxed),
        "culled_indices":PACER_FAR_CUTOUT_INDICES.load(Ordering::Relaxed),
        "last_draws":PACER_FAR_CUTOUT_LAST_DRAWS.load(Ordering::Relaxed),
        "smoothed_gpu_terrain_ms":smoothed_gpu_terrain_ms(),
        // Acceptance A/B at view 64: mean raw terrain GPU ms, cull active vs inactive.
        "ab":{"active_frames":ab_n(0),"inactive_frames":ab_n(1),
            "active_mean_terrain_gpu_ms":pacer_far_cutout_ab_mean(ab_us(0), ab_n(0)),
            "inactive_mean_terrain_gpu_ms":pacer_far_cutout_ab_mean(ab_us(1), ab_n(1)),
            "mean_check":[pacer_far_cutout_ab_mean(0, 0).is_none(), pacer_far_cutout_ab_mean(15_000, 1) == Some(15.0)]},
        // Range replay at chunk size 32: keep 64 m plus half-diagonal (~91.7 m) when active.
        "range_check":(PACER_FAR_CUTOUT_KEEP_M + 32.0 * 0.866_025_4 - 91.712_81).abs() < 0.01})
}

fn ab_us(arm: usize) -> u64 {
    PACER_FAR_CUTOUT_AB_US.get(arm).map_or(0, |c| c.load(Ordering::Relaxed))
}

fn ab_n(arm: usize) -> u64 {
    PACER_FAR_CUTOUT_AB_N.get(arm).map_or(0, |c| c.load(Ordering::Relaxed))
}

/// `--pacer-shadow-cutout-cull` startup flag (default off), parsed once.
fn pacer_shadow_cutout_cull_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--pacer-shadow-cutout-cull"))
}

/// Shadow cutout/tuft caster distance kept while the shadow cull is active.
const PACER_SHADOW_CUTOUT_KEEP_M: f32 = 64.0;
static PACER_SHADOW_CUTOUT_FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static PACER_SHADOW_CUTOUT_DRAWS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static PACER_SHADOW_CUTOUT_TUFTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Flag on, view 64 and the pacer under GPU backpressure (held frame or over
/// budget). False with the flag off.
pub(crate) fn pacer_shadow_cutout_cull_active() -> bool {
    if !pacer_shadow_cutout_cull_enabled() { return false; }
    let (pressure, at_view) = gpu_pressure_at_view_64();
    at_view && (pressure || backpressure_active())
}

/// Chunk-centre range (metres) for shadow cutout/tuft casters while active:
/// 64 m plus the chunk half-diagonal (`chunk_m` metres per chunk side), so no
/// chunk with any part within 64 m changes. 0.0 (no cap) when inactive.
pub(crate) fn pacer_shadow_cutout_range_m(chunk_m: f32) -> f32 {
    if !pacer_shadow_cutout_cull_active() { return 0.0; }
    PACER_SHADOW_CUTOUT_KEEP_M + chunk_m.max(0.0) * 0.866_025_4
}

/// One shadow layer drawn with the cull applied: far chunks moved to the
/// depth-only caster and far tuft draws left out.
pub(crate) fn note_pacer_shadow_cutout_culled(draws: u32, tufts: u32) {
    PACER_SHADOW_CUTOUT_FRAMES.fetch_add(1, Ordering::Relaxed);
    PACER_SHADOW_CUTOUT_DRAWS.fetch_add(u64::from(draws), Ordering::Relaxed);
    PACER_SHADOW_CUTOUT_TUFTS.fetch_add(u64::from(tufts), Ordering::Relaxed);
}

/// `{enabled, active, keep_m, frames, depth_only_draws, culled_tufts, backpressure_waits}`.
pub(crate) fn pacer_shadow_cutout_cull_report() -> serde_json::Value {
    serde_json::json!({"enabled":pacer_shadow_cutout_cull_enabled(),"active":pacer_shadow_cutout_cull_active(),
        "keep_m":PACER_SHADOW_CUTOUT_KEEP_M,
        "frames":PACER_SHADOW_CUTOUT_FRAMES.load(Ordering::Relaxed),
        "depth_only_draws":PACER_SHADOW_CUTOUT_DRAWS.load(Ordering::Relaxed),
        "culled_tufts":PACER_SHADOW_CUTOUT_TUFTS.load(Ordering::Relaxed),
        "backpressure_waits":backpressure_waits()})
}

/// Far-voxel outer-brick walk cap per tier (24 is the uncapped walk).
const FAR_VOXEL_BRICK_STEPS: [i32; 3] = [24, 18, 12];

/// Outer bricks walked per far-voxel pixel: `None` (shader default, uncapped) when the flag is off.
pub(crate) fn adaptive_far_voxel_brick_steps() -> Option<i32> {
    let base = if adaptive_far_voxel_budget_enabled() {
        let tier = FAR_VOXEL_TIER.load(Ordering::Relaxed) as usize;
        Some(FAR_VOXEL_BRICK_STEPS.get(tier).copied().unwrap_or(24))
    } else {
        None
    };
    if !far_voxel_view64_clamp_active() { return base; }
    let baseline = base.unwrap_or(24);
    Some(((baseline as f32 * FAR_VOXEL_VIEW64_CLAMP_SHARE).ceil() as i32).clamp(1, baseline))
}

/// Tune `adaptive_far_voxel_ab_reset`: clears the per-arm GPU ms and sample
/// counts so a same-session tier A/B starts clean. Tier and pin are untouched.
pub(crate) fn reset_adaptive_far_voxel_ab() {
    for cell in &FAR_VOXEL_ARM_MS { cell.store(0, Ordering::Relaxed); }
    for count in &FAR_VOXEL_ARM_SAMPLES { count.store(0, Ordering::Relaxed); }
    for cell in PACER_FAR_CUTOUT_AB_US.iter().chain(PACER_FAR_CUTOUT_AB_N.iter()) { cell.store(0, Ordering::Relaxed); }
}

/// GPU ms saved per tier against the flag-off arm (`off - tier`); `None` when
/// either arm has no sample yet.
fn far_voxel_saved_ms() -> Vec<Option<f32>> {
    let arm = |i: usize| FAR_VOXEL_ARM_MS.get(i).map(|c| f32::from_bits(c.load(Ordering::Relaxed))).filter(|&ms| ms > 0.0);
    let off = arm(0);
    (1..FAR_VOXEL_ARM_MS.len()).map(|i| Some(off? - arm(i)?)).collect()
}

/// `{enabled, tier, scale, brick_steps, run, moves, down_ms, up_ms, hysteresis}` for `far_voxel_stats`.
pub(crate) fn adaptive_far_voxel_report() -> serde_json::Value {
    serde_json::json!({"enabled":adaptive_far_voxel_budget_enabled(),
        "tier":FAR_VOXEL_TIER.load(Ordering::Relaxed),"scale":adaptive_far_voxel_budget_scale(),
        "brick_steps":adaptive_far_voxel_brick_steps().unwrap_or(24),
        "run":FAR_VOXEL_RUN.load(Ordering::Relaxed),"moves":FAR_VOXEL_MOVES.load(Ordering::Relaxed),
        "down_ms":FAR_VOXEL_DOWN_MS,"up_ms":FAR_VOXEL_UP_MS,"hysteresis":FAR_VOXEL_HYSTERESIS,
        "pinned_tier":far_voxel_tier_pin(),
        "gpu_ab":{"arms":["off","tier0","tier1","tier2"],
            "gpu_ms":FAR_VOXEL_ARM_MS.iter().map(|c| f32::from_bits(c.load(Ordering::Relaxed))).collect::<Vec<_>>(),
            "samples":FAR_VOXEL_ARM_SAMPLES.iter().map(|c| c.load(Ordering::Relaxed)).collect::<Vec<_>>(),
            "total_samples":FAR_VOXEL_ARM_SAMPLES.iter().map(|c| c.load(Ordering::Relaxed)).sum::<u64>(),
            "saved_ms_by_tier":far_voxel_saved_ms()},
        "view64_clamp":{"enabled":far_voxel_view64_clamp_enabled(),"active":far_voxel_view64_clamp_active(),
            "share":FAR_VOXEL_VIEW64_CLAMP_SHARE,
            "active_frames":FAR_VOXEL_VIEW64_CLAMP_FRAMES.load(Ordering::Relaxed),
            "engages":FAR_VOXEL_VIEW64_CLAMP_ENGAGES.load(Ordering::Relaxed),
            "smoothed_gpu_terrain_ms":smoothed_gpu_terrain_ms()},
        "far_cutout_cull":pacer_far_cutout_cull_report(),
        "shadow_cutout_cull":pacer_shadow_cutout_cull_report()})
}

/// `--adaptive-coarse-ring` startup flag (default off), parsed once.
fn adaptive_coarse_ring_startup() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--adaptive-coarse-ring"))
}

/// Session override of `--adaptive-coarse-ring` (tune `adaptive_coarse_ring`):
/// 0 = off, 1 = on, anything else = no override, use the startup flag.
static ADAPTIVE_COARSE_LIVE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(u8::MAX);

/// Adaptive coarse-ring step active: the session override if set, else the startup flag.
pub(crate) fn adaptive_coarse_ring_enabled() -> bool {
    match ADAPTIVE_COARSE_LIVE.load(Ordering::Relaxed) {
        0 => false,
        1 => true,
        _ => adaptive_coarse_ring_startup(),
    }
}

/// Tune `adaptive_coarse_ring`: `Some(on)` overrides the startup flag for the
/// session, `None` returns to it. Any change restarts the step from no pull, so
/// switching it off returns the ring to its static radius at once.
pub(crate) fn set_adaptive_coarse_ring_live(on: Option<bool>) {
    let v = on.map_or(u8::MAX, u8::from);
    if ADAPTIVE_COARSE_LIVE.swap(v, Ordering::Relaxed) != v {
        ADAPTIVE_COARSE_PULL.store(0, Ordering::Relaxed);
        ADAPTIVE_COARSE_COOLDOWN_LEFT.store(0, Ordering::Relaxed);
    }
}

/// Most chunks the adaptive step pulls the coarse ring inward; the 64 m floor
/// in the streaming LOD selection still applies on top.
const ADAPTIVE_COARSE_MAX_CHUNKS: u32 = 8;
/// Samples between adaptive steps (hysteresis against oscillation).
const ADAPTIVE_COARSE_COOLDOWN: u32 = 60;
/// Smoothed GPU ms under this share of the budget lets the ring move back out.
const ADAPTIVE_COARSE_RELAX_SHARE: f32 = 0.75;
static ADAPTIVE_COARSE_PULL: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static ADAPTIVE_COARSE_COOLDOWN_LEFT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// One hysteresis step: pull in one chunk while over budget, push out one chunk
/// once well under budget, at most one move per cooldown window.
fn adaptive_coarse_ring_step(smoothed_ms: f32) {
    let left = ADAPTIVE_COARSE_COOLDOWN_LEFT.load(Ordering::Relaxed);
    if left > 0 {
        ADAPTIVE_COARSE_COOLDOWN_LEFT.store(left - 1, Ordering::Relaxed);
        return;
    }
    let pull = ADAPTIVE_COARSE_PULL.load(Ordering::Relaxed);
    let next = if over_budget() && pull < ADAPTIVE_COARSE_MAX_CHUNKS {
        pull + 1
    } else if smoothed_ms < OVER_BUDGET_MS * ADAPTIVE_COARSE_RELAX_SHARE && pull > 0 {
        pull - 1
    } else {
        return;
    };
    ADAPTIVE_COARSE_PULL.store(next, Ordering::Relaxed);
    ADAPTIVE_COARSE_COOLDOWN_LEFT.store(ADAPTIVE_COARSE_COOLDOWN, Ordering::Relaxed);
    let moves = if next > pull { &ADAPTIVE_COARSE_MOVES_IN } else { &ADAPTIVE_COARSE_MOVES_OUT };
    moves.fetch_add(1, Ordering::Relaxed);
}

/// Adaptive coarse-ring moves since startup: pulled in / pushed back out.
static ADAPTIVE_COARSE_MOVES_IN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static ADAPTIVE_COARSE_MOVES_OUT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Chunks the adaptive step currently pulls the coarse ring inward (0 when off).
pub(crate) fn adaptive_coarse_ring_chunks() -> u32 {
    if adaptive_coarse_ring_enabled() { ADAPTIVE_COARSE_PULL.load(Ordering::Relaxed) } else { 0 }
}

/// `{max_chunks, cooldown_samples, cooldown_left, moves_in, moves_out, relax_ms}`
/// so an A/B run can see whether the adaptive step moved at all.
pub(crate) fn adaptive_coarse_ring_report() -> serde_json::Value {
    serde_json::json!({"max_chunks":ADAPTIVE_COARSE_MAX_CHUNKS,"cooldown_samples":ADAPTIVE_COARSE_COOLDOWN,
        "cooldown_left":ADAPTIVE_COARSE_COOLDOWN_LEFT.load(Ordering::Relaxed),
        "moves_in":ADAPTIVE_COARSE_MOVES_IN.load(Ordering::Relaxed),
        "moves_out":ADAPTIVE_COARSE_MOVES_OUT.load(Ordering::Relaxed),
        "relax_ms":OVER_BUDGET_MS * ADAPTIVE_COARSE_RELAX_SHARE})
}

/// Smoothed GPU frame budget (60 Hz) above which a sample counts as over budget.
const OVER_BUDGET_MS: f32 = 1000.0 / 60.0;
/// Consecutive over-budget samples before `over_budget` reports true.
const OVER_BUDGET_AFTER: u32 = 30;
const OVER_BUDGET_STREAK_MAX: u32 = 120;
static OVER_BUDGET_STREAK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// True after `OVER_BUDGET_AFTER` smoothed GPU samples stayed over the 60 Hz
/// budget; samples under it decay the streak twice as fast. False with no samples.
pub(crate) fn over_budget() -> bool {
    OVER_BUDGET_STREAK.load(Ordering::Relaxed) >= OVER_BUDGET_AFTER
}

/// GPU frame-budget pressure as seen at the view-64 acceptance distance:
/// `(over_budget, at_view_64)`. Read by the half-rate diffuse gather flag.
pub(crate) fn gpu_pressure_at_view_64() -> (bool, bool) {
    let at_view = crate::render::render_distance_settings().view_distance_chunks == DIRTY_GATE_ACCEPT_VIEW;
    (over_budget(), at_view)
}

/// `far_shadow_cascade_pacer_throttle` (assets/systems.ron, default off) is on
/// and the GPU is over budget at view 64: far shadow cascades (>= 2) may
/// alternate non-forced redraws. False when no world has published.
pub(crate) fn far_shadow_cascade_throttle_active() -> bool {
    if !far_shadow_cascade_throttle_enabled() {
        return false;
    }
    let (pressure, at_view) = gpu_pressure_at_view_64();
    pressure && at_view
}

/// The `far_shadow_cascade_pacer_throttle` switch alone, ignoring pressure.
pub(crate) fn far_shadow_cascade_throttle_enabled() -> bool {
    let systems = crate::world::systems::Systems::active();
    !systems.off_ids().is_empty() && systems.enabled("far_shadow_cascade_pacer_throttle")
}

/// `--pacer-outer-shadow-stride[=N]` startup flag (default off), parsed once:
/// 0 when off, else the redraw stride N (default 2, clamped to 2..=4).
pub(crate) fn pacer_outer_shadow_stride_setting() -> u64 {
    static STRIDE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *STRIDE.get_or_init(|| {
        std::env::args().skip(1).find_map(|a| {
            if a == "--pacer-outer-shadow-stride" {
                return Some(2);
            }
            a.strip_prefix("--pacer-outer-shadow-stride=")
                .map(|n| n.parse::<u64>().unwrap_or(2).clamp(2, 4))
        }).unwrap_or(0)
    })
}

/// Active outer shadow-cascade redraw stride: the flag's stride while the GPU
/// is over budget at view 64, else 0 (every frame, the old path).
pub(crate) fn pacer_outer_shadow_stride_active() -> u64 {
    let stride = pacer_outer_shadow_stride_setting();
    if stride == 0 {
        return 0;
    }
    let (pressure, at_view) = gpu_pressure_at_view_64();
    if pressure && at_view { stride } else { 0 }
}

/// `--pacer-skip-far-shadow-wind` startup flag (default off), parsed once.
pub(crate) fn pacer_skip_far_shadow_wind_flag() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--pacer-skip-far-shadow-wind"))
}

/// Flag on, view 64 and the pacer held back the latest frame
/// (`BACKPRESSURE_RECENT`): wind-only redraws of layers reaching past 64 m skip.
pub(crate) fn pacer_skip_far_shadow_wind_active() -> bool {
    pacer_skip_far_shadow_wind_flag() && backpressure_active() && gpu_pressure_at_view_64().1
}

/// Smoothed GPU frame milliseconds; 0.0 until a timestamp sample completes.
pub(crate) fn smoothed_gpu_frame_ms() -> f32 {
    f32::from_bits(SMOOTHED_GPU_MS.load(Ordering::Relaxed))
}

/// Adaptive terrain upload cap per 60 fps frame: nominal and under GPU pressure.
const ADAPTIVE_UPLOAD_NOMINAL_KIB: usize = 2 * 1024;
const ADAPTIVE_UPLOAD_PRESSURE_KIB: usize = 512;

/// `--adaptive-upload-budget` startup flag (default off: uploads stay uncapped
/// unless another budget is set), parsed once.
pub(crate) fn adaptive_upload_budget_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--adaptive-upload-budget"))
}

/// Terrain mesh upload cap in KiB per 60 fps frame: 0 when the flag is off,
/// 2 MiB nominal, 512 KiB while `over_budget` holds (streak hysteresis).
pub(crate) fn adaptive_upload_budget_kib() -> usize {
    if !adaptive_upload_budget_enabled() {
        0
    } else if over_budget() {
        ADAPTIVE_UPLOAD_PRESSURE_KIB
    } else {
        ADAPTIVE_UPLOAD_NOMINAL_KIB
    }
}

/// `--shadow-wind-throttle` startup flag (default off), parsed once.
fn shadow_wind_throttle_startup() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--shadow-wind-throttle"))
}

/// Session override (tune `shadow_wind_throttle`): 0 = off, 1 = on, anything
/// else = no override, use the startup flag.
static SHADOW_WIND_THROTTLE_LIVE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(u8::MAX);

/// Shadow wind/far-mesh throttle switched on: the session override if set,
/// else the startup flag.
pub(crate) fn shadow_wind_throttle_enabled() -> bool {
    match SHADOW_WIND_THROTTLE_LIVE.load(Ordering::Relaxed) {
        0 => false,
        1 => true,
        _ => shadow_wind_throttle_startup(),
    }
}

/// Tune `shadow_wind_throttle`: `Some(on)` overrides `--shadow-wind-throttle`
/// for the session, `None` returns to the startup flag.
pub(crate) fn set_shadow_wind_throttle_live(on: Option<bool>) {
    SHADOW_WIND_THROTTLE_LIVE.store(on.map_or(u8::MAX, u8::from), Ordering::Relaxed);
}

/// Whether a session override of `--shadow-wind-throttle` is set.
pub(crate) fn shadow_wind_throttle_overridden() -> bool {
    SHADOW_WIND_THROTTLE_LIVE.load(Ordering::Relaxed) <= 1
}

/// Startup value of `--shadow-wind-throttle`, independent of the session override.
pub(crate) fn shadow_wind_throttle_flag() -> bool {
    shadow_wind_throttle_startup()
}

/// Throttle enabled and the smoothed GPU frame is over the 60 Hz budget.
/// False until a GPU timestamp sample completes.
pub(crate) fn shadow_wind_throttle_active() -> bool {
    shadow_wind_throttle_enabled() && smoothed_gpu_frame_ms() > OVER_BUDGET_MS
}

/// `--adaptive-shadow-cascades` startup flag (default off), parsed once: outer
/// cascades (>= 2) take at most one full-layer redraw per frame and refit-only
/// redraws wait up to 4 frames while over budget.
pub(crate) fn adaptive_shadow_cascades() -> bool {
    match ADAPTIVE_SHADOW_CASCADES_LIVE.load(Ordering::Relaxed) {
        0 => false,
        1 => true,
        _ => adaptive_shadow_cascades_startup(),
    }
}

fn adaptive_shadow_cascades_startup() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--adaptive-shadow-cascades"))
}

/// `--shadow-single-cascade-budget` startup flag (default off), parsed once:
/// at most one whole shadow layer redraws per frame (lowest cascade first);
/// held outer layers stay pending and reach the staged redraw path.
pub(crate) fn shadow_single_cascade_budget() -> bool {
    match SHADOW_SINGLE_BUDGET_LIVE.load(Ordering::Relaxed) {
        0 => false,
        1 => true,
        _ => shadow_single_cascade_budget_startup(),
    }
}

fn shadow_single_cascade_budget_startup() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--shadow-single-cascade-budget"))
}

/// Session override (tune `shadow_single_cascade_budget`): 0 = off, 1 = on,
/// anything else = no override, use the startup flag.
static SHADOW_SINGLE_BUDGET_LIVE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(u8::MAX);

/// `Some(on)` overrides `--shadow-single-cascade-budget` for the session;
/// `None` returns to the startup flag.
pub(crate) fn set_shadow_single_cascade_budget_live(on: Option<bool>) {
    SHADOW_SINGLE_BUDGET_LIVE.store(on.map_or(u8::MAX, u8::from), Ordering::Relaxed);
}

/// Whether a session override of `--shadow-single-cascade-budget` is set.
pub(crate) fn shadow_single_cascade_budget_overridden() -> bool {
    SHADOW_SINGLE_BUDGET_LIVE.load(Ordering::Relaxed) <= 1
}

/// Session override (tune `shadow_adaptive_cascades`): 0 = off, 1 = on,
/// anything else = no override, use the startup flag.
static ADAPTIVE_SHADOW_CASCADES_LIVE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(u8::MAX);

/// `Some(on)` overrides `--adaptive-shadow-cascades` for the session; `None`
/// returns to the startup flag.
pub(crate) fn set_adaptive_shadow_cascades_live(on: Option<bool>) {
    ADAPTIVE_SHADOW_CASCADES_LIVE.store(on.map_or(u8::MAX, u8::from), Ordering::Relaxed);
}

/// Whether a session override of `--adaptive-shadow-cascades` is set.
pub(crate) fn adaptive_shadow_cascades_overridden() -> bool {
    ADAPTIVE_SHADOW_CASCADES_LIVE.load(Ordering::Relaxed) <= 1
}

/// Over-budget hint for the adaptive cascade cap: flag on and the smoothed GPU
/// frame exceeds the target budget. False until a GPU timestamp sample completes.
pub(crate) fn adaptive_shadow_cascades_over_budget() -> bool {
    adaptive_shadow_cascades() && smoothed_gpu_frame_ms() > adaptive_shadow_budget_ms()
}

/// Target refresh for the adaptive cascade budget: `--adaptive-shadow-budget-hz=N`
/// (30..=360), parsed once; default 60 keeps the 16.6 ms budget (144 gives 6.9 ms).
pub(crate) fn adaptive_shadow_budget_hz() -> u32 {
    static HZ: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *HZ.get_or_init(|| {
        std::env::args()
            .skip(1)
            .find_map(|a| a.strip_prefix("--adaptive-shadow-budget-hz=").and_then(|v| v.parse::<u32>().ok()))
            .map_or(60, |hz| hz.clamp(30, 360))
    })
}

/// Smoothed GPU frame milliseconds above which the adaptive cascade cap defers refits.
pub(crate) fn adaptive_shadow_budget_ms() -> f32 {
    match adaptive_shadow_budget_hz() {
        60 => OVER_BUDGET_MS,
        hz => 1000.0 / hz as f32,
    }
}

/// Smoothed GPU frame milliseconds above which the shadow wind throttle engages.
pub(crate) fn shadow_wind_throttle_budget_ms() -> f32 {
    OVER_BUDGET_MS
}

/// Smoothed terrain GPU stage time (f32 bits; 0 = no sample yet). The horizon
/// batches draw inside this stage, so it shows what the adaptive cap saves.
static SMOOTHED_TERRAIN_MS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Smoothed shadow-stage GPU ms (f32 bits; 0 = no sample yet), split by
/// whether the terrain shadow distance cutoff was on, so a live A/B in one
/// session reads both sides. Index 0 = cutoff off, 1 = cutoff on.
static SMOOTHED_SHADOW_MS: [std::sync::atomic::AtomicU32; 2] =
    [std::sync::atomic::AtomicU32::new(0), std::sync::atomic::AtomicU32::new(0)];
static SHADOW_SAMPLES: [std::sync::atomic::AtomicU64; 2] =
    [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)];

/// Fold one completed shadow-stage sample into the side matching the cutoff
/// state; same filter as the frame total.
pub(crate) fn record_gpu_shadow_ms(ms: f32, cutoff_on: bool) {
    if !ms.is_finite() || ms <= 0.0 || ms > 1000.0 { return; }
    crate::render::streaming::gpu_cull::record_far_subsurface_shadow_ms(ms);
    let side = usize::from(cutoff_on);
    let (Some(slot), Some(count)) = (SMOOTHED_SHADOW_MS.get(side), SHADOW_SAMPLES.get(side)) else { return };
    let prev = f32::from_bits(slot.load(Ordering::Relaxed));
    let next = if prev <= 0.0 { ms } else { prev + (ms - prev) * GPU_EMA_WEIGHT };
    slot.store(next.to_bits(), Ordering::Relaxed);
    count.fetch_add(1, Ordering::Relaxed);
    // Same sample, folded by dirty-gate state (index 1 = gate on) for a live A/B.
    let gate = usize::from(crate::render::shadow::shadow_far_cascade_dirty_gate());
    if let (Some(slot), Some(count)) = (SHADOW_MS_BY_GATE.get(gate), SHADOW_SAMPLES_BY_GATE.get(gate)) {
        let prev = f32::from_bits(slot.load(Ordering::Relaxed));
        let next = if prev <= 0.0 { ms } else { prev + (ms - prev) * GPU_EMA_WEIGHT };
        slot.store(next.to_bits(), Ordering::Relaxed);
        count.fetch_add(1, Ordering::Relaxed);
    }
    // Acceptance view: the same gate split, only while view distance is 64 chunks.
    if crate::render::render_distance_settings().view_distance_chunks == DIRTY_GATE_ACCEPT_VIEW {
        if let (Some(slot), Some(count)) = (SHADOW_MS_BY_GATE_V64.get(gate), SHADOW_SAMPLES_BY_GATE_V64.get(gate)) {
            let prev = f32::from_bits(slot.load(Ordering::Relaxed));
            let next = if prev <= 0.0 { ms } else { prev + (ms - prev) * GPU_EMA_WEIGHT };
            slot.store(next.to_bits(), Ordering::Relaxed);
            count.fetch_add(1, Ordering::Relaxed);
        }
        // Over budget at view 64: split by the far cascade throttle switch (index 1 = on).
        if over_budget() {
            let side = usize::from(far_shadow_cascade_throttle_enabled());
            if let (Some(slot), Some(count)) = (SHADOW_MS_BY_THROTTLE_V64.get(side), SHADOW_SAMPLES_BY_THROTTLE_V64.get(side)) {
                let prev = f32::from_bits(slot.load(Ordering::Relaxed));
                let next = if prev <= 0.0 { ms } else { prev + (ms - prev) * GPU_EMA_WEIGHT };
                slot.store(next.to_bits(), Ordering::Relaxed);
                count.fetch_add(1, Ordering::Relaxed);
            }
        }
        // Gate on at view 64: split by the beyond-64 m option (index 1 = on).
        if gate == 1 {
            let beyond = usize::from(crate::render::shadow::shadow_far_dirty_gate_beyond_64m());
            if let (Some(slot), Some(count)) = (SHADOW_MS_BY_BEYOND_V64.get(beyond), SHADOW_SAMPLES_BY_BEYOND_V64.get(beyond)) {
                let prev = f32::from_bits(slot.load(Ordering::Relaxed));
                let next = if prev <= 0.0 { ms } else { prev + (ms - prev) * GPU_EMA_WEIGHT };
                slot.store(next.to_bits(), Ordering::Relaxed);
                count.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

/// Shadow-stage GPU ms (f32 bits) and samples with the gate on at view 64,
/// by beyond-64 m option off / on.
static SHADOW_MS_BY_BEYOND_V64: [std::sync::atomic::AtomicU32; 2] =
    [std::sync::atomic::AtomicU32::new(0), std::sync::atomic::AtomicU32::new(0)];
static SHADOW_SAMPLES_BY_BEYOND_V64: [std::sync::atomic::AtomicU64; 2] =
    [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)];

/// Shadow-stage GPU ms (f32 bits) and samples while over budget at view 64,
/// by `far_shadow_cascade_pacer_throttle` off / on.
static SHADOW_MS_BY_THROTTLE_V64: [std::sync::atomic::AtomicU32; 2] =
    [std::sync::atomic::AtomicU32::new(0), std::sync::atomic::AtomicU32::new(0)];
static SHADOW_SAMPLES_BY_THROTTLE_V64: [std::sync::atomic::AtomicU64; 2] =
    [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)];

/// Pressured view-64 shadow ms A/B for the far cascade throttle (off/on, saved_ms).
pub(crate) fn far_shadow_throttle_ab_view_64() -> serde_json::Value {
    gate_ab_map(&SHADOW_MS_BY_THROTTLE_V64, &SHADOW_SAMPLES_BY_THROTTLE_V64)
}

/// Clears the throttle A/B so a fresh shadow_stats run starts empty.
pub(crate) fn reset_far_shadow_throttle_ab() {
    for s in &SHADOW_MS_BY_THROTTLE_V64 {
        s.store(0, Ordering::Relaxed);
    }
    for c in &SHADOW_SAMPLES_BY_THROTTLE_V64 {
        c.store(0, Ordering::Relaxed);
    }
}

/// Holds the beyond-64 m option gave up per cascade (layer within 64 m kept live).
static SHADOW_FAR_DIRTY_GATE_NEAR_RELEASES: [std::sync::atomic::AtomicU64; 4] = [
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
];

pub(crate) fn record_shadow_far_dirty_gate_near_release(cascade: usize) {
    let slot = cascade.min(SHADOW_FAR_DIRTY_GATE_NEAR_RELEASES.len() - 1);
    if let Some(c) = SHADOW_FAR_DIRTY_GATE_NEAR_RELEASES.get(slot) {
        c.fetch_add(1, Ordering::Relaxed);
    }
}

/// View distance (chunks) the dirty-gate acceptance check reads shadow ms at.
const DIRTY_GATE_ACCEPT_VIEW: i32 = 64;
/// Shadow-stage GPU ms (f32 bits) and samples by gate off / on, view 64 only.
static SHADOW_MS_BY_GATE_V64: [std::sync::atomic::AtomicU32; 2] =
    [std::sync::atomic::AtomicU32::new(0), std::sync::atomic::AtomicU32::new(0)];
static SHADOW_SAMPLES_BY_GATE_V64: [std::sync::atomic::AtomicU64; 2] =
    [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)];

/// Off/on map of smoothed ms + samples, and off - on saved ms once both sides have samples.
fn gate_ab_map(ms: &[std::sync::atomic::AtomicU32; 2], n: &[std::sync::atomic::AtomicU64; 2]) -> serde_json::Value {
    let read = |i: usize| (
        ms.get(i).map_or(0.0, |s| f32::from_bits(s.load(Ordering::Relaxed))),
        n.get(i).map_or(0, |c| c.load(Ordering::Relaxed)),
    );
    let round = |v: f32| (f64::from(v) * 1000.0).round() / 1000.0;
    let ((off_ms, off_n), (on_ms, on_n)) = (read(0), read(1));
    let saved = if off_n > 0 && on_n > 0 { serde_json::json!(round(off_ms - on_ms)) } else { serde_json::Value::Null };
    serde_json::json!({"off": {"ms": round(off_ms), "samples": off_n},
        "on": {"ms": round(on_ms), "samples": on_n}, "saved_ms": saved})
}

/// Smoothed shadow-stage GPU ms (f32 bits) and sample counts, by dirty-gate off / on.
static SHADOW_MS_BY_GATE: [std::sync::atomic::AtomicU32; 2] =
    [std::sync::atomic::AtomicU32::new(0), std::sync::atomic::AtomicU32::new(0)];
static SHADOW_SAMPLES_BY_GATE: [std::sync::atomic::AtomicU64; 2] =
    [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)];

/// Far-cascade redraws held by `--shadow-far-cascade-dirty-gate` (cumulative).
static SHADOW_FAR_DIRTY_GATE_SKIPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Held far redraws per cascade index (index 0 never holds; last slot folds any overflow).
static SHADOW_FAR_DIRTY_GATE_BY_CASCADE: [std::sync::atomic::AtomicU64; 4] = [
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
];
/// Redraws the gate let through only because a chunk edit/handoff hit the layer.
static SHADOW_FAR_DIRTY_GATE_EDIT_RELEASES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub(crate) fn record_shadow_far_dirty_gate_skip(cascade: usize) {
    SHADOW_FAR_DIRTY_GATE_SKIPPED.fetch_add(1, Ordering::Relaxed);
    let slot = cascade.min(SHADOW_FAR_DIRTY_GATE_BY_CASCADE.len() - 1);
    if let Some(c) = SHADOW_FAR_DIRTY_GATE_BY_CASCADE.get(slot) {
        c.fetch_add(1, Ordering::Relaxed);
    }
}

pub(crate) fn record_shadow_far_dirty_gate_edit_release() {
    SHADOW_FAR_DIRTY_GATE_EDIT_RELEASES.fetch_add(1, Ordering::Relaxed);
}

/// Dirty-gate report: held far redraws plus the smoothed shadow-stage GPU ms
/// (cutoff-off side), so a gate on/off A/B at view 64 reads both numbers.
pub(crate) fn shadow_far_dirty_gate_report(on: bool) -> serde_json::Value {
    let ms = SMOOTHED_SHADOW_MS.first().map_or(0.0, |s| f32::from_bits(s.load(Ordering::Relaxed)));
    let samples = SHADOW_SAMPLES.first().map_or(0, |c| c.load(Ordering::Relaxed));
    let ab: serde_json::Map<String, serde_json::Value> = ["off", "on"].iter().enumerate().map(|(i, side)| {
        let ms = SHADOW_MS_BY_GATE.get(i).map_or(0.0, |s| f32::from_bits(s.load(Ordering::Relaxed)));
        let n = SHADOW_SAMPLES_BY_GATE.get(i).map_or(0, |c| c.load(Ordering::Relaxed));
        (side.to_string(), serde_json::json!({"ms": (f64::from(ms) * 1000.0).round() / 1000.0, "samples": n}))
    }).collect();
    serde_json::json!({"on": on,
        "skipped": SHADOW_FAR_DIRTY_GATE_SKIPPED.load(Ordering::Relaxed),
        "skipped_by_cascade": SHADOW_FAR_DIRTY_GATE_BY_CASCADE.iter()
            .map(|c| c.load(Ordering::Relaxed)).collect::<Vec<_>>(),
        "edit_releases": SHADOW_FAR_DIRTY_GATE_EDIT_RELEASES.load(Ordering::Relaxed),
        "shadow_gpu_ms_smoothed": (f64::from(ms) * 1000.0).round() / 1000.0,
        "shadow_samples": samples,
        "ab": ab,
        "ab_view_64": gate_ab_map(&SHADOW_MS_BY_GATE_V64, &SHADOW_SAMPLES_BY_GATE_V64),
        "beyond_64m_ab_view_64": gate_ab_map(&SHADOW_MS_BY_BEYOND_V64, &SHADOW_SAMPLES_BY_BEYOND_V64),
        "near_releases_by_cascade": SHADOW_FAR_DIRTY_GATE_NEAR_RELEASES.iter()
            .map(|c| c.load(Ordering::Relaxed)).collect::<Vec<_>>(),
        "view_distance_chunks": crate::render::render_distance_settings().view_distance_chunks,
        "accept_view_chunks": DIRTY_GATE_ACCEPT_VIEW,
        "move_m": 2.0, "sun_rad": 0.001})
}

/// Smoothed shadow-stage GPU ms and sample count for cutoff off / on.
pub(crate) fn shadow_stage_ab_report() -> serde_json::Value {
    let read = |i: usize| -> (f32, u64) {
        (SMOOTHED_SHADOW_MS.get(i).map_or(0.0, |s| f32::from_bits(s.load(Ordering::Relaxed))),
         SHADOW_SAMPLES.get(i).map_or(0, |c| c.load(Ordering::Relaxed)))
    };
    let read_terrain = |i: usize| -> (f32, u64) {
        (TERRAIN_CUTOFF_MS.get(i).map_or(0.0, |s| f32::from_bits(s.load(Ordering::Relaxed))),
         TERRAIN_CUTOFF_SAMPLES.get(i).map_or(0, |c| c.load(Ordering::Relaxed)))
    };
    let (off_ms, off_n) = read(0);
    let (on_ms, on_n) = read(1);
    let (t_off_ms, t_off_n) = read_terrain(0);
    let (t_on_ms, t_on_n) = read_terrain(1);
    let round = |v: f32| (f64::from(v) * 1000.0).round() / 1000.0;
    // Saved ms (off minus on) only once both sides have samples; null otherwise.
    let saved = |off: f32, off_n: u64, on: f32, on_n: u64| -> serde_json::Value {
        if off_n == 0 || on_n == 0 { serde_json::Value::Null } else { serde_json::json!(round(off - on)) }
    };
    serde_json::json!({"off":{"shadow_gpu_ms_smoothed":round(off_ms),"samples":off_n,
            "terrain_gpu_ms_smoothed":round(t_off_ms),"terrain_samples":t_off_n},
        "on":{"shadow_gpu_ms_smoothed":round(on_ms),"samples":on_n,
            "terrain_gpu_ms_smoothed":round(t_on_ms),"terrain_samples":t_on_n},
        "shadow_saved_ms":saved(off_ms, off_n, on_ms, on_n),
        "terrain_saved_ms":saved(t_off_ms, t_off_n, t_on_ms, t_on_n),
        "terrain_gpu_ms_smoothed":round(smoothed_gpu_terrain_ms()),
        "horizon_front_to_back":crate::render::horizon::batches::front_to_back_ab_brief()})
}

/// Smoothed terrain-stage GPU ms (f32 bits) split by the terrain shadow
/// distance cutoff state, index 0 = off, 1 = on; read-only telemetry.
static TERRAIN_CUTOFF_MS: [std::sync::atomic::AtomicU32; 2] =
    [std::sync::atomic::AtomicU32::new(0), std::sync::atomic::AtomicU32::new(0)];
static TERRAIN_CUTOFF_SAMPLES: [std::sync::atomic::AtomicU64; 2] =
    [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)];

/// Fold one already-filtered terrain-stage sample into the cutoff side.
fn fold_terrain_cutoff_side(ms: f32, cutoff_on: bool) {
    let side = usize::from(cutoff_on);
    let (Some(slot), Some(count)) = (TERRAIN_CUTOFF_MS.get(side), TERRAIN_CUTOFF_SAMPLES.get(side)) else { return };
    let prev = f32::from_bits(slot.load(Ordering::Relaxed));
    let next = if prev <= 0.0 { ms } else { prev + (ms - prev) * GPU_EMA_WEIGHT };
    slot.store(next.to_bits(), Ordering::Relaxed);
    count.fetch_add(1, Ordering::Relaxed);
}

/// Clear both shadow-stage A/B sides (shadow_stats reset).
pub(crate) fn reset_shadow_stage_ab() {
    for s in &SMOOTHED_SHADOW_MS { s.store(0, Ordering::Relaxed); }
    for c in &SHADOW_SAMPLES { c.store(0, Ordering::Relaxed); }
    for s in &TERRAIN_CUTOFF_MS { s.store(0, Ordering::Relaxed); }
    for c in &TERRAIN_CUTOFF_SAMPLES { c.store(0, Ordering::Relaxed); }
    // Dirty-gate A/B sides and counters, so one session can rerun a clean view-64 off/on pass.
    for s in SHADOW_MS_BY_GATE.iter().chain(&SHADOW_MS_BY_GATE_V64).chain(&SHADOW_MS_BY_BEYOND_V64) {
        s.store(0, Ordering::Relaxed);
    }
    for c in SHADOW_SAMPLES_BY_GATE.iter().chain(&SHADOW_SAMPLES_BY_GATE_V64).chain(&SHADOW_SAMPLES_BY_BEYOND_V64)
        .chain(&SHADOW_FAR_DIRTY_GATE_BY_CASCADE).chain(&SHADOW_FAR_DIRTY_GATE_NEAR_RELEASES)
    {
        c.store(0, Ordering::Relaxed);
    }
    SHADOW_FAR_DIRTY_GATE_SKIPPED.store(0, Ordering::Relaxed);
    SHADOW_FAR_DIRTY_GATE_EDIT_RELEASES.store(0, Ordering::Relaxed);
    // Horizon front-to-back order means, for the same clean same-session rerun.
    crate::render::horizon::batches::reset_front_to_back_ab();
}

/// Fold one completed terrain stage sample; same filter as the frame total.
pub(crate) fn record_gpu_terrain_ms(ms: f32) {
    if !ms.is_finite() || ms <= 0.0 || ms > 1000.0 { return; }
    let prev = smoothed_gpu_terrain_ms();
    let next = if prev <= 0.0 { ms } else { prev + (ms - prev) * GPU_EMA_WEIGHT };
    SMOOTHED_TERRAIN_MS.store(next.to_bits(), Ordering::Relaxed);
    fold_pacer_far_cutout_ab(ms);
    fold_terrain_cutoff_side(ms, crate::render::shadow::terrain_max_dist_m() != 0);
    if terrain_prepass_cutoff_enabled() {
        prepass_cutoff_step(next);
    }
    if adaptive_terrain_cull_enabled() {
        let applied = f32::from_bits(ADAPTIVE_CULL_PX.load(Ordering::Relaxed));
        let stepped = adaptive_cull_step(applied, adaptive_cull_target(next));
        ADAPTIVE_CULL_PX.store(stepped.to_bits(), Ordering::Relaxed);
    }
    if adaptive_indirect_range_enabled() {
        // A/B bucket by the cap that drew this sample (raw ms, not smoothed).
        let capped = INDIRECT_RANGE_CHUNKS.load(Ordering::Relaxed) < INDIRECT_RANGE_MAX_CHUNKS;
        let lane = usize::from(capped) * 2;
        INDIRECT_RANGE_AB[lane].fetch_add(1, Ordering::Relaxed);
        INDIRECT_RANGE_AB[lane + 1].fetch_add((f64::from(ms) * 1000.0) as u64, Ordering::Relaxed);
        let cap = INDIRECT_RANGE_CHUNKS.load(Ordering::Relaxed).clamp(INDIRECT_RANGE_MIN_CHUNKS, INDIRECT_RANGE_MAX_CHUNKS);
        let bucket = ((cap - INDIRECT_RANGE_MIN_CHUNKS) / INDIRECT_RANGE_STEP_CHUNKS) as usize;
        if let Some(slot) = INDIRECT_RANGE_DWELL.get(bucket) {
            slot.fetch_add(1, Ordering::Relaxed);
        }
        adaptive_indirect_range_step(next);
    }
}

/// Terrain stage samples by cap state: [uncapped count, uncapped µs sum,
/// capped count, capped µs sum]. Only written while the flag is on.
static INDIRECT_RANGE_AB: [std::sync::atomic::AtomicU64; 4] = [const { std::sync::atomic::AtomicU64::new(0) }; 4];

/// `{uncapped:{samples,mean_ms}, capped:{samples,mean_ms}, saved_ms}`; mean is
/// `null` with no samples in that state, saved_ms `null` until both have some.
fn adaptive_indirect_range_ab() -> serde_json::Value {
    let ab = INDIRECT_RANGE_AB.each_ref().map(|a| a.load(Ordering::Relaxed));
    let mean = |n: u64, us: u64| (n > 0).then(|| (us as f64 / n as f64 / 10.0).round() / 100.0);
    let (open, capped) = (mean(ab[0], ab[1]), mean(ab[2], ab[3]));
    let d = INDIRECT_RANGE_DRAWS_AB.each_ref().map(|a| a.load(Ordering::Relaxed));
    let per = |n: u64, sum: u64| (n > 0).then(|| (sum as f64 / n as f64 * 10.0).round() / 10.0);
    let (open_draws, capped_draws) = (per(d[0], d[1]), per(d[3], d[4]));
    serde_json::json!({"uncapped":{"samples":ab[0],"mean_ms":open,"frames":d[0],"mean_draws":open_draws},
        "capped":{"samples":ab[2],"mean_ms":capped,"frames":d[3],"mean_draws":capped_draws,
            "mean_skipped_chunks":per(d[3], d[5])},
        "saved_ms":open.zip(capped).map(|(o, c)| ((o - c) * 100.0).round() / 100.0),
        "saved_draws":open_draws.zip(capped_draws).map(|(o, c)| ((o - c) * 10.0).round() / 10.0)})
}

/// Main-list indirect draws by cap state: [uncapped frames, uncapped draw sum,
/// uncapped skipped sum (stays 0), capped frames, capped draw sum, capped skipped-chunk sum]. Only
/// written while the range flag is on; cleared with the ms buckets.
static INDIRECT_RANGE_DRAWS_AB: [std::sync::atomic::AtomicU64; 6] = [const { std::sync::atomic::AtomicU64::new(0) }; 6];

/// Fold one frame's main-list indirect draw count into the cap-state A/B
/// (called from the indirect list build). No-op while the flag is off.
pub(crate) fn record_indirect_range_draws(draws: u32, skipped: u32) {
    if !adaptive_indirect_range_enabled() { return; }
    let capped = INDIRECT_RANGE_CHUNKS.load(Ordering::Relaxed) < INDIRECT_RANGE_MAX_CHUNKS;
    let lane = usize::from(capped) * 3;
    INDIRECT_RANGE_DRAWS_AB[lane].fetch_add(1, Ordering::Relaxed);
    INDIRECT_RANGE_DRAWS_AB[lane + 1].fetch_add(u64::from(draws), Ordering::Relaxed);
    INDIRECT_RANGE_DRAWS_AB[lane + 2].fetch_add(u64::from(skipped), Ordering::Relaxed);
}

/// Terrain stage samples per cap value: bucket i = 32 + 4*i chunks (32..=64).
/// Only written while the range flag is on; cleared with the A/B buckets.
const INDIRECT_RANGE_DWELL_BUCKETS: usize = 9;
static INDIRECT_RANGE_DWELL: [std::sync::atomic::AtomicU64; INDIRECT_RANGE_DWELL_BUCKETS] =
    [const { std::sync::atomic::AtomicU64::new(0) }; INDIRECT_RANGE_DWELL_BUCKETS];

/// `{samples, by_cap:[{chunks, samples}], mean_cap_chunks}`; only caps with
/// samples are listed, mean is `null` with no samples.
fn adaptive_indirect_range_dwell() -> serde_json::Value {
    let mut total = 0u64;
    let mut weighted = 0u64;
    let mut by_cap = Vec::new();
    for (i, slot) in INDIRECT_RANGE_DWELL.iter().enumerate() {
        let n = slot.load(Ordering::Relaxed);
        if n == 0 { continue; }
        let chunks = INDIRECT_RANGE_MIN_CHUNKS + INDIRECT_RANGE_STEP_CHUNKS * i as u32;
        total = total.saturating_add(n);
        weighted = weighted.saturating_add(n.saturating_mul(u64::from(chunks)));
        by_cap.push(serde_json::json!({"chunks":chunks,"samples":n}));
    }
    let mean = (total > 0).then(|| (weighted as f64 / total as f64 * 10.0).round() / 10.0);
    serde_json::json!({"samples":total,"by_cap":by_cap,"mean_cap_chunks":mean})
}

fn clear_indirect_range_ab() {
    for slot in INDIRECT_RANGE_AB.iter().chain(INDIRECT_RANGE_DRAWS_AB.iter()).chain(INDIRECT_RANGE_DWELL.iter()) {
        slot.store(0, Ordering::Relaxed);
    }
    INDIRECT_RANGE_SINCE_MOVE.store(0, Ordering::Relaxed);
}

/// `--adaptive-indirect-terrain-range` startup flag (default off), parsed once.
fn adaptive_indirect_range_startup() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--adaptive-indirect-terrain-range"))
}

/// Session override of the flag (tune `adaptive_indirect_terrain_range`):
/// 0 = off, 1 = on, anything else = no override, use the startup flag.
static ADAPTIVE_INDIRECT_RANGE_LIVE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(u8::MAX);

/// Range cap active: the session override if set, else the startup flag.
pub(crate) fn adaptive_indirect_range_enabled() -> bool {
    match ADAPTIVE_INDIRECT_RANGE_LIVE.load(Ordering::Relaxed) {
        0 => false,
        1 => true,
        _ => adaptive_indirect_range_startup(),
    }
}

/// Tune `adaptive_indirect_terrain_range`: `Some(on)` overrides the startup flag
/// for the session, `None` returns to it. Any change restarts the cap at its
/// 64-chunk ceiling with no cooldown and clears the A/B buckets, so each arm of
/// a same-session A/B starts from the same state.
pub(crate) fn set_adaptive_indirect_range_live(on: Option<bool>) {
    let v = on.map_or(u8::MAX, u8::from);
    if ADAPTIVE_INDIRECT_RANGE_LIVE.swap(v, Ordering::Relaxed) != v {
        let pin = INDIRECT_RANGE_PIN.load(Ordering::Relaxed);
        INDIRECT_RANGE_CHUNKS.store(if pin == 0 { INDIRECT_RANGE_MAX_CHUNKS } else { pin }, Ordering::Relaxed);
        INDIRECT_RANGE_COOLDOWN_LEFT.store(0, Ordering::Relaxed);
        clear_indirect_range_ab();
    }
}

const INDIRECT_RANGE_MIN_CHUNKS: u32 = 32;
const INDIRECT_RANGE_MAX_CHUNKS: u32 = 64;
const INDIRECT_RANGE_STEP_CHUNKS: u32 = 4;
/// Terrain samples between range moves (hysteresis against oscillation).
const INDIRECT_RANGE_COOLDOWN: u32 = 60;
/// Smoothed terrain ms above this share of the 60 Hz budget pulls the range in;
/// below the relax share it moves back out.
const INDIRECT_RANGE_PRESSURE_SHARE: f32 = 0.6;
const INDIRECT_RANGE_RELAX_SHARE: f32 = 0.4;
static INDIRECT_RANGE_CHUNKS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(INDIRECT_RANGE_MAX_CHUNKS);
static INDIRECT_RANGE_COOLDOWN_LEFT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static INDIRECT_RANGE_MOVES: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// Session pin of the cap (tune `adaptive_indirect_terrain_cap`); 0 = no pin,
/// the controller steps. A pin freezes the cap at a fixed radius so an owner
/// A/B compares one radius against 64 without the controller moving it.
static INDIRECT_RANGE_PIN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Tune `adaptive_indirect_terrain_cap`: `Some(chunks)` pins the cap (32..=64,
/// multiple of 4) while the range flag is on; `None` unpins and restarts at 64.
/// Any change clears the A/B buckets and cooldown.
pub(crate) fn set_adaptive_indirect_range_pin(chunks: Option<u32>) -> Result<(), String> {
    let v = match chunks {
        None => 0,
        Some(c) if (INDIRECT_RANGE_MIN_CHUNKS..=INDIRECT_RANGE_MAX_CHUNKS).contains(&c) && c % INDIRECT_RANGE_STEP_CHUNKS == 0 => c,
        Some(c) => return Err(format!("adaptive_indirect_terrain_cap must be {INDIRECT_RANGE_MIN_CHUNKS}..={INDIRECT_RANGE_MAX_CHUNKS} in steps of {INDIRECT_RANGE_STEP_CHUNKS}, or null; got {c}")),
    };
    if INDIRECT_RANGE_PIN.swap(v, Ordering::Relaxed) != v {
        INDIRECT_RANGE_CHUNKS.store(if v == 0 { INDIRECT_RANGE_MAX_CHUNKS } else { v }, Ordering::Relaxed);
        INDIRECT_RANGE_COOLDOWN_LEFT.store(0, Ordering::Relaxed);
        clear_indirect_range_ab();
    }
    Ok(())
}

/// Target refresh for the indirect range budget: `--adaptive-indirect-terrain-budget-hz=N`
/// (30..=360), parsed once; default 60 keeps the 16.6 ms budget unchanged.
fn indirect_range_budget_hz() -> u32 {
    match INDIRECT_RANGE_BUDGET_HZ_LIVE.load(Ordering::Relaxed) {
        0 => indirect_range_budget_hz_startup(),
        hz => hz,
    }
}

/// Session override of the budget refresh (tune `adaptive_indirect_terrain_budget_hz`);
/// 0 = no override, use the startup flag.
static INDIRECT_RANGE_BUDGET_HZ_LIVE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Tune `adaptive_indirect_terrain_budget_hz`: `Some(hz)` (30..=360) overrides the
/// startup budget for the session, `None` returns to it, so one session can run
/// the 60 vs 144 Hz settled-cap A/B. Any change restarts the cap (pin or 64),
/// clears cooldown and the A/B buckets.
pub(crate) fn set_adaptive_indirect_range_budget_hz(hz: Option<u32>) -> Result<(), String> {
    let v = match hz {
        None => 0,
        Some(h) if (30..=360).contains(&h) => h,
        Some(h) => return Err(format!("adaptive_indirect_terrain_budget_hz must be 30..=360 or null; got {h}")),
    };
    if INDIRECT_RANGE_BUDGET_HZ_LIVE.swap(v, Ordering::Relaxed) != v {
        let pin = INDIRECT_RANGE_PIN.load(Ordering::Relaxed);
        INDIRECT_RANGE_CHUNKS.store(if pin == 0 { INDIRECT_RANGE_MAX_CHUNKS } else { pin }, Ordering::Relaxed);
        INDIRECT_RANGE_COOLDOWN_LEFT.store(0, Ordering::Relaxed);
        clear_indirect_range_ab();
    }
    Ok(())
}

/// Controller samples since the cap last moved (cleared with the A/B buckets).
static INDIRECT_RANGE_SINCE_MOVE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Samples without a move after which the cap counts as settled (two cooldowns).
const INDIRECT_RANGE_SETTLED_SAMPLES: u64 = INDIRECT_RANGE_COOLDOWN as u64 * 2;

fn indirect_range_budget_hz_startup() -> u32 {
    static HZ: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *HZ.get_or_init(|| {
        std::env::args()
            .skip(1)
            .find_map(|a| a.strip_prefix("--adaptive-indirect-terrain-budget-hz=").and_then(|v| v.parse::<u32>().ok()))
            .map_or(60, |hz| hz.clamp(30, 360))
    })
}

/// Frame budget the range cap's pressure/relax shares apply to.
fn indirect_range_budget_ms() -> f32 {
    match indirect_range_budget_hz() {
        60 => OVER_BUDGET_MS,
        hz => 1000.0 / hz as f32,
    }
}

/// One hysteresis step of the indirect terrain draw radius cap (4-chunk moves).
fn adaptive_indirect_range_step(terrain_ms: f32) {
    if INDIRECT_RANGE_PIN.load(Ordering::Relaxed) != 0 { return; }
    INDIRECT_RANGE_SINCE_MOVE.fetch_add(1, Ordering::Relaxed);
    let left = INDIRECT_RANGE_COOLDOWN_LEFT.load(Ordering::Relaxed);
    if left > 0 {
        INDIRECT_RANGE_COOLDOWN_LEFT.store(left - 1, Ordering::Relaxed);
        return;
    }
    let cap = INDIRECT_RANGE_CHUNKS.load(Ordering::Relaxed).clamp(INDIRECT_RANGE_MIN_CHUNKS, INDIRECT_RANGE_MAX_CHUNKS);
    let budget = indirect_range_budget_ms();
    let next = if terrain_ms > budget * INDIRECT_RANGE_PRESSURE_SHARE && cap > INDIRECT_RANGE_MIN_CHUNKS {
        cap.saturating_sub(INDIRECT_RANGE_STEP_CHUNKS).max(INDIRECT_RANGE_MIN_CHUNKS)
    } else if terrain_ms < budget * INDIRECT_RANGE_RELAX_SHARE && cap < INDIRECT_RANGE_MAX_CHUNKS {
        (cap + INDIRECT_RANGE_STEP_CHUNKS).min(INDIRECT_RANGE_MAX_CHUNKS)
    } else {
        return;
    };
    INDIRECT_RANGE_CHUNKS.store(next, Ordering::Relaxed);
    INDIRECT_RANGE_COOLDOWN_LEFT.store(INDIRECT_RANGE_COOLDOWN, Ordering::Relaxed);
    INDIRECT_RANGE_SINCE_MOVE.store(0, Ordering::Relaxed);
    INDIRECT_RANGE_MOVES[usize::from(next > cap)].fetch_add(1, Ordering::Relaxed);
}

/// Indirect terrain draw radius cap in chunks; `None` while the flag is off or
/// the cap sits at its 64-chunk ceiling (old path, no filtering).
pub(crate) fn adaptive_indirect_range_chunks() -> Option<u32> {
    if !adaptive_indirect_range_enabled() { return None; }
    let cap = INDIRECT_RANGE_CHUNKS.load(Ordering::Relaxed);
    (cap < INDIRECT_RANGE_MAX_CHUNKS).then_some(cap.max(INDIRECT_RANGE_MIN_CHUNKS))
}

/// `{enabled, cap_chunks, min, max, step, moves_in, moves_out, pressure_ms, relax_ms}`.
pub(crate) fn adaptive_indirect_range_report() -> serde_json::Value {
    serde_json::json!({"enabled":adaptive_indirect_range_enabled(),
        "cap_chunks":INDIRECT_RANGE_CHUNKS.load(Ordering::Relaxed),
        "min_chunks":INDIRECT_RANGE_MIN_CHUNKS,"max_chunks":INDIRECT_RANGE_MAX_CHUNKS,
        "step_chunks":INDIRECT_RANGE_STEP_CHUNKS,
        "pinned_chunks":match INDIRECT_RANGE_PIN.load(Ordering::Relaxed) { 0 => None, c => Some(c) },
        "moves_in":INDIRECT_RANGE_MOVES[0].load(Ordering::Relaxed),
        "moves_out":INDIRECT_RANGE_MOVES[1].load(Ordering::Relaxed),
        "budget_hz":indirect_range_budget_hz(),
        "budget_hz_live":match INDIRECT_RANGE_BUDGET_HZ_LIVE.load(Ordering::Relaxed) { 0 => None, h => Some(h) },
        "samples_since_move":INDIRECT_RANGE_SINCE_MOVE.load(Ordering::Relaxed),
        "settled":INDIRECT_RANGE_SINCE_MOVE.load(Ordering::Relaxed) >= INDIRECT_RANGE_SETTLED_SAMPLES,
        "settled_after_samples":INDIRECT_RANGE_SETTLED_SAMPLES,
        "pressure_ms":indirect_range_budget_ms() * INDIRECT_RANGE_PRESSURE_SHARE,
        "relax_ms":indirect_range_budget_ms() * INDIRECT_RANGE_RELAX_SHARE,
        "smoothed_terrain_ms":smoothed_gpu_terrain_ms(),
        "terrain_ms_ab":adaptive_indirect_range_ab(),
        "cap_dwell":adaptive_indirect_range_dwell()})
}

/// `--adaptive-terrain-cull` startup flag (default off), parsed once.
pub(crate) fn adaptive_terrain_cull_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--adaptive-terrain-cull"))
}

const ADAPTIVE_CULL_MIN_PX: f32 = 1.0;
const ADAPTIVE_CULL_MAX_PX: f32 = 4.0;
const ADAPTIVE_CULL_LOW_MS: f32 = 14.0;
const ADAPTIVE_CULL_HIGH_MS: f32 = 18.0;
const ADAPTIVE_CULL_STEP_PX: f32 = 0.25;
/// Applied adaptive threshold (f32 bits), starts at the 1.0 px floor.
static ADAPTIVE_CULL_PX: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3f80_0000);

/// Target threshold: 1 px under 14 ms terrain time, 4 px above 18 ms, linear between.
pub(crate) fn adaptive_cull_target(terrain_ms: f32) -> f32 {
    if !terrain_ms.is_finite() { return ADAPTIVE_CULL_MIN_PX; }
    let t = ((terrain_ms - ADAPTIVE_CULL_LOW_MS) / (ADAPTIVE_CULL_HIGH_MS - ADAPTIVE_CULL_LOW_MS)).clamp(0.0, 1.0);
    ADAPTIVE_CULL_MIN_PX + t * (ADAPTIVE_CULL_MAX_PX - ADAPTIVE_CULL_MIN_PX)
}

fn adaptive_cull_step(applied: f32, target: f32) -> f32 {
    let applied = if applied.is_finite() { applied } else { ADAPTIVE_CULL_MIN_PX };
    (applied + (target - applied).clamp(-ADAPTIVE_CULL_STEP_PX, ADAPTIVE_CULL_STEP_PX))
        .clamp(ADAPTIVE_CULL_MIN_PX, ADAPTIVE_CULL_MAX_PX)
}

/// Governor threshold (px) for terrain chunks beyond 64 m; 0.0 while the flag is off.
pub(crate) fn adaptive_terrain_cull_px() -> f32 {
    if !adaptive_terrain_cull_enabled() { return 0.0; }
    f32::from_bits(ADAPTIVE_CULL_PX.load(Ordering::Relaxed))
}

/// Smoothed terrain GPU stage milliseconds; 0.0 until a sample completes.
pub(crate) fn smoothed_gpu_terrain_ms() -> f32 {
    f32::from_bits(SMOOTHED_TERRAIN_MS.load(Ordering::Relaxed))
}

/// Depth prepass distance cutoff (Chebyshev chunks) when the flag is on, and
/// the tighter cutoff under terrain GPU pressure.
const PREPASS_CUTOFF_CHUNKS: u32 = 28;
const PREPASS_CUTOFF_PRESSURE_CHUNKS: u32 = 16;
/// Smoothed terrain stage ms that tightens the cutoff, and the lower level that
/// releases it (hysteresis so the range does not flap around one value).
const PREPASS_CUTOFF_TIGHTEN_MS: f32 = 16.0;
const PREPASS_CUTOFF_RELEASE_MS: f32 = 12.0;

/// True while the cutoff is tightened to the pressure range.
static PREPASS_CUTOFF_TIGHT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Times the cutoff tightened or released (telemetry).
static PREPASS_CUTOFF_CHANGES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Preference `terrain_prepass_cutoff` (keyed file only, default off).
static PREPASS_CUTOFF_PREF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn set_terrain_prepass_cutoff_pref(on: bool) {
    PREPASS_CUTOFF_PREF.store(on, Ordering::Relaxed);
}
pub(crate) fn terrain_prepass_cutoff_pref() -> bool {
    PREPASS_CUTOFF_PREF.load(Ordering::Relaxed)
}

/// `--terrain-prepass-cutoff` startup flag, parsed once.
fn terrain_prepass_cutoff_flag() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--terrain-prepass-cutoff"))
}

/// Cutoff on when the startup flag or the preference is set (default off: the
/// prepass draws every chunk, the old path).
pub(crate) fn terrain_prepass_cutoff_enabled() -> bool {
    terrain_prepass_cutoff_flag() || terrain_prepass_cutoff_pref()
}

fn prepass_cutoff_step(smoothed_ms: f32) {
    let tight = PREPASS_CUTOFF_TIGHT.load(Ordering::Relaxed);
    let next = if tight { smoothed_ms >= PREPASS_CUTOFF_RELEASE_MS } else { smoothed_ms > PREPASS_CUTOFF_TIGHTEN_MS };
    if next != tight {
        PREPASS_CUTOFF_TIGHT.store(next, Ordering::Relaxed);
        PREPASS_CUTOFF_CHANGES.fetch_add(1, Ordering::Relaxed);
    }
}

/// Live cutoff range from the `terrain_cost_split` op (unsaved; 0 = the default 28).
static PREPASS_CUTOFF_RANGE_LIVE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
const PREPASS_CUTOFF_RANGE_MIN: u32 = 4;
const PREPASS_CUTOFF_RANGE_MAX: u32 = 64;

/// Set the live cutoff range; 0 restores the default, others clamp to 4..=64.
pub(crate) fn set_prepass_cutoff_range_live(chunks: u32) {
    let v = if chunks == 0 { 0 } else { chunks.clamp(PREPASS_CUTOFF_RANGE_MIN, PREPASS_CUTOFF_RANGE_MAX) };
    PREPASS_CUTOFF_RANGE_LIVE.store(v, Ordering::Relaxed);
}

/// Cutoff range without pressure: the live override or the default.
fn prepass_cutoff_range() -> u32 {
    match PREPASS_CUTOFF_RANGE_LIVE.load(Ordering::Relaxed) {
        0 => PREPASS_CUTOFF_CHUNKS,
        n => n,
    }
}

/// Depth prepass distance cutoff in chunks; 0 = disabled (every chunk drawn).
/// Chunks beyond it still draw in the main terrain pass.
pub(crate) fn prepass_max_dist_chunks() -> u32 {
    let base = if !terrain_prepass_cutoff_enabled() {
        0
    } else if PREPASS_CUTOFF_TIGHT.load(Ordering::Relaxed) {
        PREPASS_CUTOFF_PRESSURE_CHUNKS.min(prepass_cutoff_range())
    } else {
        prepass_cutoff_range()
    };
    if !pacer_far_prepass_clamp_active() { return base; }
    PACER_FAR_PREPASS_CLAMP_FRAMES.fetch_add(1, Ordering::Relaxed);
    let near = crate::render::NEAR_DEPTH_PREPASS_CHUNKS.max(1);
    if base == 0 { near } else { base.min(near) }
}

/// Lookups where the clamp capped a resolved low-spec prepass range (telemetry).
static PACER_FAR_PREPASS_CAPPED_RANGE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Caps an already resolved, limited prepass range (the low-spec preset) to 64 m
/// while the pacer clamp is active; unchanged when off or when the range is already near.
pub(crate) fn pacer_far_prepass_cap(range: u32) -> u32 {
    if range == 0 || !pacer_far_prepass_clamp_active() { return range; }
    let near = crate::render::NEAR_DEPTH_PREPASS_CHUNKS.max(1);
    if range <= near { return range; }
    PACER_FAR_PREPASS_CAPPED_RANGE.fetch_add(1, Ordering::Relaxed);
    near
}

/// `--pacer-far-prepass-clamp` startup flag (default off), parsed once.
pub(crate) fn pacer_far_prepass_clamp_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--pacer-far-prepass-clamp"))
}

/// Flag on, view 64 and the pacer under GPU backpressure: the depth prepass keeps
/// chunks within 64 m and farther chunks draw only in the main pass.
pub(crate) fn pacer_far_prepass_clamp_active() -> bool {
    if !pacer_far_prepass_clamp_enabled() { return false; }
    let (pressure, at_view) = gpu_pressure_at_view_64();
    at_view && (pressure || backpressure_active())
}

/// Range lookups that applied the 64 m clamp (telemetry).
static PACER_FAR_PREPASS_CLAMP_FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Telemetry for the prepass distance cutoff.
pub(crate) fn prepass_cutoff_report() -> serde_json::Value {
    serde_json::json!({
        "enabled": terrain_prepass_cutoff_enabled(),
        "startup_flag": terrain_prepass_cutoff_flag(),
        "preference": terrain_prepass_cutoff_pref(),
        "max_dist_chunks": prepass_max_dist_chunks(),
        "range_chunks": prepass_cutoff_range(),
        "range_live": PREPASS_CUTOFF_RANGE_LIVE.load(Ordering::Relaxed),
        "tight":PREPASS_CUTOFF_TIGHT.load(Ordering::Relaxed),
        "changes": PREPASS_CUTOFF_CHANGES.load(Ordering::Relaxed),
        "tighten_ms": PREPASS_CUTOFF_TIGHTEN_MS,
        "release_ms": PREPASS_CUTOFF_RELEASE_MS,
        "terrain_ms_smoothed": smoothed_gpu_terrain_ms(),
        "pacer_far_clamp": {
            "enabled": pacer_far_prepass_clamp_enabled(),
            "active": pacer_far_prepass_clamp_active(),
            "backpressure": backpressure_active(),
            "backpressure_waits": backpressure_waits(),
            "clamped_lookups": PACER_FAR_PREPASS_CLAMP_FRAMES.load(Ordering::Relaxed),
            "capped_range_lookups": PACER_FAR_PREPASS_CAPPED_RANGE.load(Ordering::Relaxed),
            "near_chunks": crate::render::NEAR_DEPTH_PREPASS_CHUNKS,
        },
    })
}

/// `--gpu-horizon-cull` counters from the last draw list build: draw list
/// chunks hidden, GPU candidate slots dropped, builds that ran it.
static GPU_HORIZON_CULL: [std::sync::atomic::AtomicU32; 3] = [const { std::sync::atomic::AtomicU32::new(0) }; 3];

/// Overwrites the hidden/slot counts once per draw list build (read-only diagnostics).
pub(crate) fn record_gpu_horizon_cull(hidden: usize, slots: usize) {
    for (slot, n) in GPU_HORIZON_CULL.iter().zip([hidden, slots]) {
        slot.store(u32::try_from(n).unwrap_or(u32::MAX), Ordering::Relaxed);
    }
    GPU_HORIZON_CULL[2].fetch_add(1, Ordering::Relaxed);
}

/// Telemetry for the GPU-path horizon cull (`culling` inspect section).
pub(crate) fn gpu_horizon_cull_report() -> serde_json::Value {
    let [hidden, slots, builds] = GPU_HORIZON_CULL.each_ref().map(|a| a.load(Ordering::Relaxed));
    serde_json::json!({
        "flag": crate::render::streaming::gpu_horizon_cull_flag(),
        "active": crate::render::streaming::gpu_horizon_cull_active(),
        "live": crate::render::streaming::gpu_horizon_cull_live(),
        "hidden": hidden,
        "slots_culled": slots,
        "culled": u64::from(hidden) + u64::from(slots),
        "builds": builds,
    })
}

/// Debug hook `VOXEL_DEBUG_GPU_STALL=<frame>:<copies>`: once, at the first
/// world frame from `frame` on, queue `copies` 256 MiB buffer copies to make
/// the GPU fall seconds behind.
/// Each copy is a separate command, so the driver watchdog never fires; it
/// reproduces the acquire timeout this module prevents.
pub(crate) fn debug_stall(device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, frame_id: u64) {
    use std::sync::OnceLock;
    static PLAN: OnceLock<Option<(u64, u32)>> = OnceLock::new();
    let plan = PLAN.get_or_init(|| {
        let value = std::env::var("VOXEL_DEBUG_GPU_STALL").ok()?;
        let (frame, copies) = value.split_once(':')?;
        Some((frame.parse().ok()?, copies.parse().ok()?))
    });
    let Some((frame, copies)) = *plan else { return };
    // Loading-screen frames advance the same counter, so fire on the first
    // world frame at or after `frame`, once.
    static FIRED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if frame_id < frame || FIRED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    const BYTES: u64 = 256 << 20;
    let buffer = |label| device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label), size: BYTES, usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let (src, dst) = (buffer("debug-stall-src"), buffer("debug-stall-dst"));
    for _ in 0..copies {
        encoder.copy_buffer_to_buffer(&src, 0, &dst, 0, BYTES);
    }
    eprintln!("[frame-pacer] debug stall queued frame={frame_id} copies={copies}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gate_is_the_submission_frame_latency_frames_back() {
        for latency in [1u32, 2, 3] {
            let mut pacer = FramePacer::<usize>::new(latency);
            for frame in 0..6usize {
                let expected = frame.checked_sub(latency as usize);
                assert_eq!(pacer.gate().copied(), expected, "latency={latency} frame={frame}");
                pacer.submitted(frame);
            }
        }
        assert_eq!(FramePacer::<usize>::new(0).latency, 1, "zero latency still gates one frame back");
    }
}
