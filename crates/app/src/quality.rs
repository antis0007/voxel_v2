//! Automatic quality: step the expensive settings down when frames run slow, and
//! start gently after a graphics-driver reset.
//!
//! Nobody on a struggling GPU goes hunting through menus. The governor watches a
//! measured GPU time while playing (the frame time when the adapter has no GPU
//! timestamps, as on many integrated GPUs) and, after several slow seconds, turns down
//! one setting at a time, cheapest visual loss first, with a pause between steps
//! so each one can take effect. By default it never turns anything back up on its
//! own: a setting that came back would just bring the slowdown with it. The opt-in
//! restore preference undoes the newest step after a long calm stretch, and stops
//! for the session if that step has to be taken again soon. The player can
//! still raise anything in Settings, and can switch the governor off there.
//!
//! Low-spec performance contract (proposal; nothing here activates a preset):
//! - Integrated-GPU candidate: `low_spec::weak()` / the minimum preset values, with
//!   every budget (resolution scale, passes, view distance) visible and overridable
//!   in Settings; Reset Graphics returns to the TERRAIN_PRESETS default. No VRAM
//!   size is assumed; budgets come from the adapter's reported limits.
//! - Simulation is never cut by a budget: only render resolution, passes and view.
//! - Evidence: the same build and the same recorded route (perf route) on each
//!   device, reporting p95/p99 frame time, hitch count (frames over HITCH_MS),
//!   edit-to-visible latency and peak GPU/CPU memory.
//! - Results from the 4090 and the Radeon 780M are kept separate; a 4090 result
//!   is never evidence for the 780M. Defaults change only after the 780M-01
//!   baseline exists, and no FPS target is claimed before that.
use crate::render::RenderDistanceSettings;
use std::sync::atomic::{AtomicBool, Ordering};

/// A smoothed frame time above this (about 30 fps) counts as slow. At 60 fps the
/// full-detail planet view tripped every step within a minute of play.
const SLOW_MS: f32 = 33.3;
/// How long frames must stay slow before a step is taken.
const SLOW_FOR_S: f32 = 5.0;
/// Pause after a step, so its effect is what the next decision sees.
const SETTLE_S: f32 = 8.0;
/// A single frame longer than this is a hitch (loading, a stall), not a trend.
const HITCH_MS: f32 = 250.0;
/// Smoothing time constant, seconds.
const SMOOTHING_S: f32 = 1.5;
/// Without GPU timestamps, a frame whose CPU share (the interval minus the time
/// spent waiting for the GPU in acquire and present) exceeds this is CPU-bound,
/// and lowering GPU settings would not speed it up.
const CPU_BOUND_MS: f32 = SLOW_MS * 0.75;
/// Far horizon range after the horizon step, metres.
const SHORT_HORIZON_M: u32 = 2_048;
/// Longest a spawned world waits behind the loader for its first distant
/// horizon. The full range takes about 5 s on the development desktop and longer
/// on a 4-core laptop; past this, play starts and the horizon appears when published.
const HORIZON_WAIT_S: f32 = 2.0;
/// GPU terrain memory per square chunk of streamed radius, in MiB: about five
/// vertical chunk layers per column on hills at about 1 MiB per resident mesh.
/// Measured 2026-11-16 (hills seed 74, orbit, 1080p), mean near chunks missing:
/// 8 chunks at 512 MiB 123, 5 at 512 MiB 40, 4 at 384 MiB 22, but 6 at 1 GiB 8
/// and 4 at 640 MiB 4, the level of an unlimited budget (8 chunks at 5.9 GiB: 6).
const MIB_PER_SQUARE_CHUNK: f32 = 5.0;
/// Chunks streamed past the view radius (the streamer's grace ring). They hold
/// memory too, and at a short view they are most of it.
const GRACE_CHUNKS: f32 = 2.0;
/// Seconds terrain must stay deferred at a full budget before the view shrinks.
const MEMORY_FULL_FOR_S: f32 = 4.0;
/// The memory steps never shorten the view below this many chunks.
const MEMORY_FLOOR_CHUNKS: i32 = 4;
static HORIZON_WAIT_SINCE: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

static AUTO: AtomicBool = AtomicBool::new(true);

#[cfg(test)]
#[path = "quality/outdoor_tests.rs"]
mod outdoor_tests;
#[cfg(test)]
#[path = "quality/held_tests.rs"]
mod held_tests;

pub fn auto_enabled() -> bool {
    AUTO.load(Ordering::Relaxed)
}

pub fn set_auto_enabled(on: bool) {
    AUTO.store(on, Ordering::Relaxed);
}

/// Opt-in: also cut CPU-side work (water ripples) when frames are CPU-bound.
static CPU_CUTS: AtomicBool = AtomicBool::new(false);
const RIPPLE_CUT_LIMIT: usize = 4_096;

/// Mirror of the governor's one-shot ripple cut, for read-only probes.
static RIPPLES_CUT_SEEN: AtomicBool = AtomicBool::new(false);

pub fn ripples_cut_seen() -> bool {
    RIPPLES_CUT_SEEN.load(Ordering::Relaxed)
}

pub fn cpu_cuts_enabled() -> bool {
    CPU_CUTS.load(Ordering::Relaxed)
}

pub fn set_cpu_cuts_enabled(on: bool) {
    CPU_CUTS.store(on, Ordering::Relaxed);
}

/// Opt-in: undo automatic steps one at a time once frames stay fast. Off by
/// default, so the old "until restart" behaviour is unchanged.
static RESTORE: AtomicBool = AtomicBool::new(false);
/// Consecutive calm frames before one step is undone (also the gap between undos).
const RESTORE_CALM_FRAMES: u32 = 1_800;
/// A restored step taken again within this many frames stops restoring for the session.
const RESTORE_LOCK_FRAMES: u32 = 3_600;
/// A calm frame is under this share of the slow threshold.
const RESTORE_CALM_FRACTION: f32 = 0.7;

pub fn restore_enabled() -> bool {
    RESTORE.load(Ordering::Relaxed)
}

pub fn set_restore_enabled(on: bool) {
    RESTORE.store(on, Ordering::Relaxed);
}

/// A step the governor took, with the settings it replaced.
#[derive(Clone, Copy, Debug)]
pub struct Applied {
    pub step: Step,
    view: RenderDistanceSettings,
    horizon_m: u32,
}

impl Applied {
    /// Put back what the step changed, if the player has not changed it since.
    pub fn undo(self, view: &mut RenderDistanceSettings) {
        use crate::render as r;
        match self.step {
            Step::ShorterHorizon if r::horizon_range_m() == SHORT_HORIZON_M => r::set_horizon_range_m(self.horizon_m),
            Step::ShorterView | Step::ShortestView if view.view_distance_chunks < self.view.view_distance_chunks => {
                let fit = memory_fit_chunks(r::gpu_residency_status().limit_mib);
                *view = self.view;
                if view.view_distance_chunks > fit {
                    fit_view(view, fit);
                }
            }
            Step::NoClouds if !r::clouds_enabled() && r::clouds_chosen() => r::set_clouds_enabled(true),
            Step::FewerRipples => crate::fluid::ripples::set_column_limit(crate::fluid::ripples::MAX_COLUMNS),
            _ => {}
        }
    }
}

/// One notch down, in the order they are taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Draw the 3D scene at this percentage of the window (everything scales with
    /// it, clouds included, and the UI stays sharp).
    Resolution(u32),
    NoClouds,
    ShorterView,
    NoBounceLight,
    ShortestView,
    /// Shadow maps off for the session; shadows are not a saved setting.
    NoShadows,
    /// Far horizon range down to `SHORT_HORIZON_M`.
    ShorterHorizon,
    /// View radius down to what the GPU terrain memory limit can hold, so a
    /// small card shows a shorter view instead of holes in it.
    FitMemory,
    /// Terrain stayed deferred with the budget full: a quarter off the view.
    MemoryFull,
    /// Lower the water ripple column limit when frames are CPU-bound.
    FewerRipples,
}

impl Step {
    /// Keep native pixels and the lighting. Only distance and clouds are cut:
    /// a world without shadows or bounce light reads as broken, not as faster.
    const ORDER: [Step; 4] = [
        Step::ShorterHorizon,
        Step::ShorterView,
        Step::ShortestView,
        Step::NoClouds,
    ];

    /// What to tell the player, in plain words.
    pub fn notice(self) -> &'static str {
        match self {
            Step::Resolution(85) => "Frame rate was low: drawing at 85% resolution.",
            Step::Resolution(70) => "Frame rate was low: drawing at 70% resolution.",
            Step::Resolution(60) => "Frame rate was low: drawing at 60% resolution.",
            Step::Resolution(_) => "Frame rate was low: drawing at 50% resolution.",
            // With restoring on, clouds can come back before a restart.
            Step::NoClouds if restore_enabled() => "Frame rate was low: clouds are off for now.",
            Step::NoClouds => "Frame rate was low: clouds are off until restart.",
            Step::ShorterView => "Frame rate was low: view distance was shortened.",
            Step::NoBounceLight => "Frame rate was low: bounce lighting is now off.",
            Step::ShortestView => "Frame rate was low: view distance is now at its minimum.",
            Step::NoShadows => "Frame rate was low: shadows are off until restart.",
            Step::ShorterHorizon => "Frame rate was low: far horizon shortened to 2 km.",
            Step::FitMemory => "Video memory limit: view distance shortened to fit.",
            Step::MemoryFull => "Video memory full: view distance shortened.",
            Step::FewerRipples => "Frame rate was low: fewer water ripples for now.",
        }
    }

    /// What to tell the player when the step is undone.
    pub fn restore_notice(self) -> &'static str {
        match self {
            Step::NoClouds => "Frame rate recovered: clouds are back on.",
            Step::ShorterHorizon => "Frame rate recovered: far horizon restored.",
            Step::FewerRipples => "Frame rate recovered: water ripples restored.",
            _ => "Frame rate recovered: view distance restored.",
        }
    }

    /// Apply the step. Returns false when it changed nothing (already at or past
    /// this setting), so the governor can move straight on to the next one.
    pub fn apply(self, view: &mut RenderDistanceSettings) -> bool {
        use crate::render as r;
        match self {
            Step::Resolution(percent) if r::scene_scale_percent() > percent => {
                r::set_scene_scale_percent(percent);
                true
            }
            Step::NoBounceLight if r::indirect_lighting_enabled() => {
                r::set_indirect_lighting_enabled(false);
                true
            }
            Step::ShorterView => shorten(view, 6),
            // A saved cut outlived the slow scene: every later launch had no clouds.
            Step::NoClouds if r::clouds_enabled() => {
                r::cut_clouds_for_session();
                true
            }
            Step::ShortestView => shorten(view, 4),
            Step::NoShadows if r::shadow::enabled() => {
                r::shadow::set_enabled(false);
                true
            }
            Step::ShorterHorizon => shorter_horizon(r::horizon_range_m())
                .map(r::set_horizon_range_m)
                .is_some(),
            Step::FitMemory => fit_view(view, memory_fit_chunks(r::gpu_residency_status().limit_mib)),
            Step::MemoryFull => shorten(view, MEMORY_FLOOR_CHUNKS),
            Step::FewerRipples if crate::fluid::ripples::column_limit() > RIPPLE_CUT_LIMIT => {
                crate::fluid::ripples::set_column_limit(RIPPLE_CUT_LIMIT);
                true
            }
            _ => false,
        }
    }
}

/// Cut the view radius by a quarter, never below `floor` chunks, keeping the
/// full-detail radius inside it.
fn shorten(view: &mut RenderDistanceSettings, floor: i32) -> bool {
    let target = (view.view_distance_chunks * 3 / 4).max(floor);
    if target >= view.view_distance_chunks {
        return false;
    }
    view.view_distance_chunks = target;
    view.lod_start_chunks = view.lod_start_chunks.clamp(2, (target - 1).max(2));
    true
}

/// Largest view radius, in chunks, whose terrain fits `limit_mib` of GPU memory.
pub fn memory_fit_chunks(limit_mib: usize) -> i32 {
    let radius = (limit_mib as f32 / (std::f32::consts::PI * MIB_PER_SQUARE_CHUNK)).sqrt() - GRACE_CHUNKS;
    (radius.floor() as i32).max(MEMORY_FLOOR_CHUNKS)
}

/// Shorten the view to `fit` chunks if it is longer.
fn fit_view(view: &mut RenderDistanceSettings, fit: i32) -> bool {
    if view.view_distance_chunks <= fit {
        return false;
    }
    view.view_distance_chunks = fit;
    view.lod_start_chunks = view.lod_start_chunks.clamp(2, (fit - 1).max(2));
    true
}

/// The range the horizon step sets, if it is shorter than `current`.
fn shorter_horizon(current: u32) -> Option<u32> {
    (current > SHORT_HORIZON_M).then_some(SHORT_HORIZON_M)
}

#[derive(Default)]
pub struct Governor {
    smoothed_ms: f32,
    slow_for: f32,
    settle: f32,
    next: usize,
    /// Last renderer frame fed through the timestamp-free path.
    last_frame_id: u64,
    /// Seconds terrain has stayed deferred with the GPU budget full.
    memory_full_for: f32,
    /// Consecutive calm frames, for restoring.
    calm_frames: u32,
    /// Steps taken, newest last, for restoring.
    applied: Vec<Applied>,
    /// Last restored step and frames since.
    restored: Option<(Step, u32)>,
    /// Restoring stopped for the session after a restored step came back.
    restore_locked: bool,
    /// Seconds of smoothed CPU-bound slowness, for the ripple cut.
    cpu_slow_for: f32,
    ripples_cut: bool,
}

impl Governor {
    /// Forget the trend, e.g. when a world opens. Steps already taken stay taken.
    pub fn reset_trend(&mut self) {
        self.smoothed_ms = 0.0;
        self.slow_for = 0.0;
        self.settle = SETTLE_S;
        self.memory_full_for = 0.0;
    }

    /// Memory steps, checked before frame time: a view the terrain budget
    /// cannot hold leaves holes however fast the GPU is. Session-only like the
    /// other steps; the player's saved distance is kept (see `record_cut`).
    fn memory(&mut self, dt_s: f32, playing: bool) -> Option<Step> {
        if !playing || !auto_enabled() {
            self.memory_full_for = 0.0;
            return None;
        }
        let status = crate::render::gpu_residency_status();
        let view = crate::render::render_distance_settings().view_distance_chunks;
        // Predicted from the limit alone, so it need not wait for a settled trend.
        if view > memory_fit_chunks(status.limit_mib) {
            self.memory_full_for = 0.0;
            return Some(Step::FitMemory);
        }
        if self.settle > 0.0 {
            self.memory_full_for = 0.0;
            return None;
        }
        let full = status.deferred > 0 && status.resident_mib * 10 >= status.limit_mib * 9;
        if !full || view <= MEMORY_FLOOR_CHUNKS {
            self.memory_full_for = 0.0;
            return None;
        }
        self.memory_full_for += dt_s.min(0.1);
        if self.memory_full_for < MEMORY_FULL_FOR_S {
            return None;
        }
        self.memory_full_for = 0.0;
        self.settle = SETTLE_S;
        Some(Step::MemoryFull)
    }

    /// Feed one frame. Returns the step to take now, if any. `playing` is false in
    /// menus and while loading, where frame time says nothing about the game.
    pub fn frame(&mut self, frame_ms: f32, dt_s: f32, playing: bool) -> Option<Step> {
        if !playing || !auto_enabled() || !frame_ms.is_finite() || frame_ms >= HITCH_MS {
            self.slow_for = 0.0;
            self.calm_frames = 0;
            return None;
        }
        let k = (dt_s / SMOOTHING_S).clamp(0.0, 1.0);
        self.smoothed_ms = if self.smoothed_ms == 0.0 {
            frame_ms
        } else {
            self.smoothed_ms + (frame_ms - self.smoothed_ms) * k
        };
        self.calm_frames = if self.smoothed_ms < SLOW_MS * RESTORE_CALM_FRACTION { self.calm_frames.saturating_add(1) } else { 0 };
        if let Some((_, since)) = self.restored.as_mut() {
            *since = since.saturating_add(1);
        }
        if self.settle > 0.0 {
            self.settle -= dt_s;
            self.slow_for = 0.0;
            return None;
        }
        if self.smoothed_ms <= SLOW_MS {
            self.slow_for = 0.0;
            return None;
        }
        self.slow_for += dt_s;
        if self.slow_for < SLOW_FOR_S {
            return None;
        }
        self.slow_for = 0.0;
        self.settle = SETTLE_S;
        let step = Step::ORDER.get(self.next).copied()?;
        self.next += 1;
        Some(step)
    }

    /// Adapt from fresh GPU measurements of the current configuration, or from
    /// GPU-bound frame times when the adapter has no timestamps.
    pub fn gpu_frame(&mut self, stats: crate::render::RenderFrameStats, dt_s: f32, playing: bool) -> Option<Step> {
        if let Some(step) = self.memory(dt_s, playing) {
            return Some(step);
        }
        if !stats.gpu_timestamps_supported {
            return self.untimed_frame(stats, dt_s, playing);
        }
        if stats.gpu_sample_count == 0 { return None; }
        if stats.gpu_sample_config_id != stats.config_id
            || stats.frame_id.saturating_sub(stats.gpu_sample_frame_id) > 8
            || stats.gpu_pass_total_ms <= 0.0
        {
            self.slow_for = 0.0;
            return None;
        }
        // CPU streaming stalls cannot be cured by blurring the world.
        self.frame(stats.gpu_pass_total_ms, dt_s.min(0.1), playing)
    }

    /// Frame-time fallback. `stats` belong to the previous render, which falls
    /// inside the interval `dt_s`. A frame counts only when the CPU's share fits
    /// `CPU_BOUND_MS`: then the slowness was spent waiting on the GPU, and CPU
    /// streaming stalls, which show up as CPU time, still never blur the world.
    fn untimed_frame(&mut self, stats: crate::render::RenderFrameStats, dt_s: f32, playing: bool) -> Option<Step> {
        if stats.frame_id == self.last_frame_id {
            // No new render since the last call: nothing measured.
            return None;
        }
        self.last_frame_id = stats.frame_id;
        let frame_ms = dt_s * 1000.0;
        let gpu_wait_ms = stats.surface_acquire_ms.max(0.0) + stats.present_ms.max(0.0);
        if !frame_ms.is_finite() || frame_ms - gpu_wait_ms > CPU_BOUND_MS {
            // Left out of the trend rather than resetting it, so an occasional
            // streaming spike does not restart a GPU-bound slow stretch.
            return self.cpu_bound_frame(frame_ms, dt_s, playing);
        }
        self.frame(frame_ms, dt_s.min(0.1), playing)
    }

    /// A CPU-bound frame: after `SLOW_FOR_S` of them, offer the ripple cut once.
    /// Does nothing unless `cpu_cuts_enabled()`.
    fn cpu_bound_frame(&mut self, frame_ms: f32, dt_s: f32, playing: bool) -> Option<Step> {
        if !playing || !auto_enabled() || !cpu_cuts_enabled() || self.ripples_cut || !frame_ms.is_finite() || frame_ms >= HITCH_MS {
            self.cpu_slow_for = 0.0;
            return None;
        }
        if frame_ms <= SLOW_MS {
            self.cpu_slow_for = 0.0;
            return None;
        }
        self.cpu_slow_for += dt_s.min(0.1);
        if self.cpu_slow_for < SLOW_FOR_S {
            return None;
        }
        self.cpu_slow_for = 0.0;
        self.ripples_cut = true;
        RIPPLES_CUT_SEEN.store(true, Ordering::Relaxed);
        Some(Step::FewerRipples)
    }

    /// The next step at once, when the one just returned changed nothing.
    pub fn force_next(&mut self) -> Option<Step> {
        let step = Step::ORDER.get(self.next).copied()?;
        self.next += 1;
        Some(step)
    }

    /// Steps still available.
    pub fn remaining(&self) -> usize {
        Step::ORDER.len().saturating_sub(self.next)
    }

    /// Note a step that changed something, with the settings it replaced. A
    /// restored step that comes back soon stops restoring for the session.
    pub fn note_applied(&mut self, step: Step, view: RenderDistanceSettings, horizon_m: u32) {
        if !Step::ORDER.contains(&step) && step != Step::FewerRipples {
            return;
        }
        if self.restored.is_some_and(|(s, since)| s == step && since < RESTORE_LOCK_FRAMES) {
            self.restore_locked = true;
        }
        self.applied.push(Applied { step, view, horizon_m });
        self.calm_frames = 0;
    }

    /// The newest step to undo now, after `RESTORE_CALM_FRAMES` calm frames in a
    /// row; at most one per that many frames. None unless restoring is switched on.
    pub fn take_restore(&mut self) -> Option<Applied> {
        if !restore_enabled() || !auto_enabled() || self.restore_locked || self.calm_frames < RESTORE_CALM_FRAMES {
            return None;
        }
        let undo = self.applied.pop()?;
        self.calm_frames = 0;
        self.settle = SETTLE_S;
        self.restored = Some((undo.step, 0));
        if let Some(index) = Step::ORDER.iter().position(|s| *s == undo.step) {
            self.next = self.next.min(index);
        }
        Some(undo)
    }
}

/// True while a spawned world should keep waiting for its first distant
/// horizon. `waiting` means the near terrain is ready but the horizon is not;
/// the wait is capped at `HORIZON_WAIT_S` from when that began.
pub fn hold_for_horizon(waiting: bool) -> bool {
    let mut since = HORIZON_WAIT_SINCE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if !waiting {
        *since = None;
        return false;
    }
    let started = *since.get_or_insert_with(std::time::Instant::now);
    started.elapsed().as_secs_f32() < HORIZON_WAIT_S
}

/// True once the capped horizon wait has run out and play went ahead without it.
pub fn horizon_wait_expired() -> bool {
    HORIZON_WAIT_SINCE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .is_some_and(|started| started.elapsed().as_secs_f32() >= HORIZON_WAIT_S)
}

/// A cut kept for this session only: the player's value and the value the cut left.
/// Saving the cut value made every slow session shrink the view for good.
#[derive(Clone, Copy, Debug)]
struct Held<T> {
    chosen: T,
    cut: T,
}

impl<T: Copy + PartialEq> Held<T> {
    /// Fold in a cut that replaced `before` with `after`.
    fn record(slot: &mut Option<Self>, before: T, after: T) {
        if before == after {
            return;
        }
        let chosen = match *slot {
            Some(held) if held.cut == before => held.chosen,
            _ => before,
        };
        *slot = Some(Held { chosen, cut: after });
    }

    /// The value to save: the player's choice while the cut is still in place.
    fn saved(slot: Option<Self>, live: T) -> T {
        match slot {
            Some(held) if held.cut == live => held.chosen,
            _ => live,
        }
    }
}

static HELD_VIEW: std::sync::Mutex<Option<Held<RenderDistanceSettings>>> = std::sync::Mutex::new(None);
static HELD_HORIZON: std::sync::Mutex<Option<Held<u32>>> = std::sync::Mutex::new(None);

fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Note a governor step's view and horizon change so preferences keep the choice.
pub fn record_cut(view: (RenderDistanceSettings, RenderDistanceSettings), horizon_m: (u32, u32)) {
    Held::record(&mut lock(&HELD_VIEW), view.0, view.1);
    Held::record(&mut lock(&HELD_HORIZON), horizon_m.0, horizon_m.1);
}

/// View distance to save, given the live one.
pub fn saved_view(live: RenderDistanceSettings) -> RenderDistanceSettings {
    Held::saved(*lock(&HELD_VIEW), live)
}

/// Far horizon range to save, given the live one.
pub fn saved_horizon_m(live: u32) -> u32 {
    Held::saved(*lock(&HELD_HORIZON), live)
}

/// Marker left when the graphics device was lost, read once at the next start.
fn marker_path() -> std::path::PathBuf {
    std::path::Path::new("saves").join("gpu-reset.flag")
}

/// Record a lost graphics device in the crash log for support and, when
/// `mark_next_launch`, as a marker so the next launch starts with lowered
/// settings. Benchmark and capture runs must not lower the player's session.
pub fn record_gpu_reset(adapter: &str, reason: &str, mark_next_launch: bool) {
    use std::io::Write;
    let _ = std::fs::create_dir_all("saves");
    let line = format!(
        "----\nunix_time={}\nGPU DEVICE LOST adapter={adapter} reason={reason}\n",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    );
    if let Ok(mut log) = std::fs::OpenOptions::new().create(true).append(true).open("saves/crash.log") {
        let _ = log.write_all(line.as_bytes());
    }
    if mark_next_launch {
        let _ = std::fs::write(marker_path(), format!("{adapter}\n{reason}\n"));
    }
}

/// True once, if the previous session ended in a lost graphics device.
pub fn take_gpu_reset() -> bool {
    std::fs::remove_file(marker_path()).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(gov: &mut Governor, ms: f32, seconds: f32) -> Vec<Step> {
        let dt = ms / 1000.0;
        let mut out = Vec::new();
        let mut t = 0.0;
        while t < seconds {
            out.extend(gov.frame(ms, dt, true));
            t += dt;
        }
        out
    }

    fn settled() -> Governor {
        let mut g = Governor::default();
        g.reset_trend();
        // Let the post-open settle window pass at a healthy frame time.
        run(&mut g, 8.0, SETTLE_S + 1.0);
        g
    }

    #[test]
    fn fast_frames_never_trigger() {
        set_auto_enabled(true);
        assert!(run(&mut settled(), 12.0, 120.0).is_empty());
    }

    #[test]
    fn sustained_slow_frames_step_down_in_order_with_pauses() {
        set_auto_enabled(true);
        let mut g = settled();
        let steps = run(&mut g, 40.0, 140.0);
        assert_eq!(steps, Step::ORDER.to_vec(), "every step taken once, in order");
        assert_eq!(g.remaining(), 0);
        // Every step after the first waits a settle window plus a slow stretch.
        let mut g = settled();
        let first_window = run(&mut g, 40.0, SLOW_FOR_S + 1.0);
        assert_eq!(first_window.len(), 1, "one step per slow stretch");
    }

    #[test]
    fn hitches_loading_and_menus_are_ignored() {
        set_auto_enabled(true);
        let mut g = settled();
        for _ in 0..2_000 {
            assert!(g.frame(400.0, 0.4, true).is_none(), "a hitch is not a trend");
            assert!(g.frame(60.0, 0.06, false).is_none(), "menus say nothing");
        }
    }

    #[test]
    fn a_brief_dip_does_not_trigger() {
        set_auto_enabled(true);
        let mut g = settled();
        assert!(run(&mut g, 45.0, 3.0).is_empty());
        assert!(run(&mut g, 10.0, 10.0).is_empty());
        assert!(run(&mut g, 45.0, 3.0).is_empty(), "the slow clock restarted");
    }

    #[test]
    fn switched_off_it_does_nothing() {
        set_auto_enabled(false);
        let mut g = settled();
        let steps = run(&mut g, 60.0, 60.0);
        set_auto_enabled(true);
        assert!(steps.is_empty());
    }

    #[test]
    fn resolution_steps_only_ever_lower_the_resolution() {
        let mut view = RenderDistanceSettings { view_distance_chunks: 28, lod_start_chunks: 10, lod_levels: 4 };
        crate::render::set_scene_scale_percent(100);
        assert!(Step::Resolution(85).apply(&mut view));
        assert_eq!(crate::render::scene_scale_percent(), 85);
        assert!(!Step::Resolution(85).apply(&mut view), "already there");
        assert!(Step::Resolution(70).apply(&mut view));
        crate::render::set_scene_scale_percent(60);
        assert!(!Step::Resolution(70).apply(&mut view), "never raises it");
        assert_eq!(crate::render::scene_scale_percent(), 60);
        crate::render::set_scene_scale_percent(100);
    }

    #[test]
    fn no_clouds_turns_clouds_off_once() {
        let mut view = RenderDistanceSettings { view_distance_chunks: 28, lod_start_chunks: 10, lod_levels: 4 };
        crate::render::set_clouds_enabled(true);
        assert!(Step::NoClouds.apply(&mut view));
        assert!(!crate::render::clouds_enabled());
        assert!(crate::render::clouds_chosen(), "the cut is not the saved setting");
        assert!(!Step::NoClouds.apply(&mut view), "already off: nothing to do");
        crate::render::set_clouds_enabled(false);
        crate::render::set_clouds_enabled(true);
        assert!(crate::render::clouds_enabled(), "the player turning clouds on lifts the cut");
        crate::render::set_clouds_enabled(false);
        assert!(!crate::render::clouds_chosen(), "a later choice to turn them off is saved");
        crate::render::set_clouds_enabled(true);
        assert_eq!(view.view_distance_chunks, 28, "the view is untouched by this step");
    }

    #[test]
    fn horizon_step_only_shortens_a_longer_range() {
        // The range is a global the horizon tests read, so the rule is tested pure.
        assert_eq!(shorter_horizon(crate::render::MAX_HORIZON_RANGE_M), Some(SHORT_HORIZON_M));
        assert_eq!(shorter_horizon(SHORT_HORIZON_M), None, "already there");
        assert_eq!(shorter_horizon(4096), None, "never lengthens it");
    }

    #[test]
    fn horizon_wait_resets_when_nothing_is_pending() {
        assert!(hold_for_horizon(true), "a fresh wait holds");
        assert!(!horizon_wait_expired());
        assert!(!hold_for_horizon(false));
        assert!(!horizon_wait_expired(), "cleared with the wait");
    }

    #[test]
    fn view_steps_shorten_but_respect_floors_and_lod_radius() {
        let mut v = RenderDistanceSettings { view_distance_chunks: 28, lod_start_chunks: 10, lod_levels: 4 };
        assert!(shorten(&mut v, 12));
        assert_eq!(v.view_distance_chunks, 21);
        assert!(shorten(&mut v, 12));
        assert_eq!(v.view_distance_chunks, 15);
        assert!(shorten(&mut v, 12));
        assert_eq!(v.view_distance_chunks, 12);
        assert!(!shorten(&mut v, 12), "already at the floor");
        assert!(v.lod_start_chunks < v.view_distance_chunks && v.lod_start_chunks >= 2);
    }
}
