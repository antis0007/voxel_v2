//! Half-resolution diffuse exchange and ambient-only obscurance, no temporal ghosts.
use super::postprocess::SCENE_FORMAT;
static ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
pub fn enabled() -> bool {
    ENABLED.load(std::sync::atomic::Ordering::Relaxed)
}
pub fn set_enabled(value: bool) {
    let was = ENABLED.swap(value, std::sync::atomic::Ordering::Relaxed);
    // Re-enabling must not compose a field cached before the pause.
    if value && !was {
        note_chunks_dirty();
    }
}
/// The `--lazy-indirect-pipelines` launch flag leaves the exchange and planar
/// pipelines unbuilt (no eager build, no prewarm job) until their first draw.
/// Off by default (old eager/prewarm path); parsed once.
pub(crate) fn lazy_indirect_pipelines() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().any(|arg| arg == "--lazy-indirect-pipelines"))
}
/// The `--gpu-cull-reuse-clean` launch flag lets the terrain GPU cull skip its
/// cull and compact dispatches while the frustum, the chunk list and the draw
/// arguments are unchanged, reusing the last culled indirect buffers.
/// Off by default (dispatch every frame); parsed once.
pub(crate) fn gpu_cull_reuse_clean() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().any(|arg| arg == "--gpu-cull-reuse-clean"))
}
/// The `--indirect-stationary-reuse` launch flag skips the diffuse gather while
/// the camera is still, no chunk mesh was published and the cached field is
/// younger than `STATIONARY_MAX_STALE` frames; compose reuses `field`.
/// Off by default (gather every frame); parsed once.
pub(crate) fn indirect_stationary_reuse() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|arg| arg == "--indirect-stationary-reuse"))
}
/// Longest run of compose-only frames the stationary reuse allows.
const STATIONARY_MAX_STALE: u32 = 8;
/// Set when chunk meshes were published since the last `render` (flag on only).
static CHUNKS_DIRTY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Gathers skipped by the stationary reuse (also counted in `GATHER_SKIPPED`).
static STATIONARY_SKIPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Mark nearby terrain changed so the next frame gathers (called on mesh publish).
pub(crate) fn note_chunks_dirty() {
    if indirect_stationary_reuse() {
        CHUNKS_DIRTY.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}
/// Gathers that ran with the stationary flag, by first failing condition:
/// invalid field, camera motion, chunk change, age cap, sun moved, projection changed.
static STATIONARY_GATHER_REASONS: [std::sync::atomic::AtomicU64; 6] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 6];
/// Sun direction this frame and at the last gather, as f32 bits (flag on only).
static SUN_NOW: [std::sync::atomic::AtomicU32; 3] = [const { std::sync::atomic::AtomicU32::new(0) }; 3];
static SUN_GATHERED: [std::sync::atomic::AtomicU32; 3] = [const { std::sync::atomic::AtomicU32::new(0) }; 3];
/// Reuse holds while the sun stays within ~0.25 degrees of its direction at the last gather.
const SUN_REUSE_DOT: f32 = 0.99999;
/// Record this frame's sun direction (stationary flag only).
pub(crate) fn note_sun_dir(dir: [f32; 3]) {
    if indirect_stationary_reuse() {
        for (slot, value) in SUN_NOW.iter().zip(dir) {
            slot.store(value.to_bits(), std::sync::atomic::Ordering::Relaxed);
        }
    }
}
fn sun_bits(slots: &[std::sync::atomic::AtomicU32; 3]) -> [f32; 3] {
    let load = |i: usize| slots.get(i).map_or(0.0, |s| f32::from_bits(s.load(std::sync::atomic::Ordering::Relaxed)));
    [load(0), load(1), load(2)]
}
/// True when the sun turned past `SUN_REUSE_DOT` since the last gather.
fn sun_moved() -> bool {
    let (now, then) = (sun_bits(&SUN_NOW), sun_bits(&SUN_GATHERED));
    let dot = now[0] * then[0] + now[1] * then[1] + now[2] * then[2];
    !(dot >= SUN_REUSE_DOT)
}
/// Sun radiance (colour x intensity) and ambient colour this frame and at the
/// last gather, as f32 bits (flag on only).
static TONE_NOW: [std::sync::atomic::AtomicU32; 6] = [const { std::sync::atomic::AtomicU32::new(0) }; 6];
static TONE_GATHERED: [std::sync::atomic::AtomicU32; 6] = [const { std::sync::atomic::AtomicU32::new(0) }; 6];
/// Reuse holds while every tone channel stays within 1% (of the larger value) of the last gather.
const TONE_REUSE_REL: f32 = 0.01;
/// Record this frame's sun radiance and ambient colour (stationary flag only).
pub(crate) fn note_light_tone(sun_color: [f32; 3], sun_intensity: f32, ambient: [f32; 3]) {
    if indirect_stationary_reuse() {
        let tone = [
            sun_color[0] * sun_intensity, sun_color[1] * sun_intensity, sun_color[2] * sun_intensity,
            ambient[0], ambient[1], ambient[2],
        ];
        for (slot, value) in TONE_NOW.iter().zip(tone) {
            slot.store(value.to_bits(), std::sync::atomic::Ordering::Relaxed);
        }
    }
}
fn tone_bits(slots: &[std::sync::atomic::AtomicU32; 6]) -> [f32; 6] {
    let mut out = [0.0f32; 6];
    for (value, slot) in out.iter_mut().zip(slots.iter()) {
        *value = f32::from_bits(slot.load(std::sync::atomic::Ordering::Relaxed));
    }
    out
}
/// True when any tone channel moved more than `TONE_REUSE_REL`; NaN counts as moved.
fn tone_differs(now: [f32; 6], then: [f32; 6]) -> bool {
    now.iter().zip(then).any(|(a, b)| !((a - b).abs() <= TONE_REUSE_REL * a.abs().max(b.abs()).max(1e-3)))
}
fn tone_moved() -> bool {
    tone_differs(tone_bits(&TONE_NOW), tone_bits(&TONE_GATHERED))
}
/// Projection matrix (column-major) this frame and at the last gather, as f32
/// bits (flag on only): a zoom or aspect change at a fixed eye re-gathers.
static PROJ_NOW: [std::sync::atomic::AtomicU32; 16] = [const { std::sync::atomic::AtomicU32::new(0) }; 16];
static PROJ_GATHERED: [std::sync::atomic::AtomicU32; 16] = [const { std::sync::atomic::AtomicU32::new(0) }; 16];
/// Reuse holds while every projection term stays within this relative drift.
const PROJ_REUSE_REL: f32 = 1e-4;
/// Record this frame's projection matrix (stationary flag only).
pub(crate) fn note_projection(cols: [f32; 16]) {
    if indirect_stationary_reuse() {
        for (slot, value) in PROJ_NOW.iter().zip(cols) {
            slot.store(value.to_bits(), std::sync::atomic::Ordering::Relaxed);
        }
    }
}
fn proj_bits(slots: &[std::sync::atomic::AtomicU32; 16]) -> [f32; 16] {
    let mut out = [0.0f32; 16];
    for (value, slot) in out.iter_mut().zip(slots.iter()) {
        *value = f32::from_bits(slot.load(std::sync::atomic::Ordering::Relaxed));
    }
    out
}
/// True when any projection term moved more than `PROJ_REUSE_REL`; NaN counts as moved.
fn proj_differs(now: &[f32; 16], then: &[f32; 16]) -> bool {
    now.iter().zip(then).any(|(a, b)| !((a - b).abs() <= PROJ_REUSE_REL * a.abs().max(b.abs()).max(1e-3)))
}
fn projection_moved() -> bool {
    proj_differs(&proj_bits(&PROJ_NOW), &proj_bits(&PROJ_GATHERED))
}
/// Pure replay of the projection trigger over 20 still frames: a fixed
/// projection gathers at 0, 9, 18 (age cap); a zoom changing the focal term
/// on frames 5..=8 gathers at 0, 5, 6, 7, 8, 17 = 6.
fn projection_check() -> serde_json::Value {
    let replay = |zoom: bool| {
        let (mut valid, mut stale, mut gathered, mut gathers) = (false, 0u32, [0.0f32; 16], 0u32);
        for frame in 0..20u32 {
            let mut proj = [0.0f32; 16];
            let focal = if zoom { 1.0 + frame.clamp(4, 8).saturating_sub(4) as f32 * 0.05 } else { 1.0 };
            (proj[0], proj[5], proj[11], proj[14]) = (focal, focal * 1.6, -1.0, 0.1);
            let moved = proj_differs(&proj, &gathered);
            if stationary_decide(valid, true, moved, stale) {
                stale += 1;
            } else {
                (valid, stale, gathered) = (true, 0, proj);
                gathers += 1;
            }
        }
        gathers
    };
    let (fixed, zooming) = (replay(false), replay(true));
    serde_json::json!({ "fixed_gathers": fixed, "zoom_gathers": zooming, "ok": fixed == 3 && zooming == 6 })
}
/// Remember the sun direction, tone and projection the field was gathered under.
fn note_sun_gathered() {
    for (slot, value) in PROJ_GATHERED.iter().zip(proj_bits(&PROJ_NOW)) {
        slot.store(value.to_bits(), std::sync::atomic::Ordering::Relaxed);
    }
    for (slot, value) in SUN_GATHERED.iter().zip(sun_bits(&SUN_NOW)) {
        slot.store(value.to_bits(), std::sync::atomic::Ordering::Relaxed);
    }
    for (slot, value) in TONE_GATHERED.iter().zip(tone_bits(&TONE_NOW)) {
        slot.store(value.to_bits(), std::sync::atomic::Ordering::Relaxed);
    }
}
/// Pure replay of the tone trigger over 20 still frames: a steady tone gathers
/// at 0, 9, 18 (age cap); a sun dimming 0.4% per frame gathers when the drift
/// passes 1%, every 3rd frame (0, 3, ..., 18) = 7.
fn tone_check() -> serde_json::Value {
    let replay = |step: f32| {
        let (mut valid, mut stale, mut gathered, mut gathers) = (false, 0u32, [0.0f32; 6], 0u32);
        for frame in 0..20u32 {
            let level = 1.0 - frame as f32 * step;
            let tone = [level, level, level, 0.3, 0.3, 0.35];
            let lit = tone_differs(tone, gathered);
            if stationary_decide(valid, true, lit, stale) {
                stale += 1;
            } else {
                (valid, stale, gathered) = (true, 0, tone);
                gathers += 1;
            }
        }
        gathers
    };
    let (steady, dimming) = (replay(0.0), replay(0.004));
    serde_json::json!({ "steady_gathers": steady, "dimming_gathers": dimming, "ok": steady == 3 && dimming == 7 })
}
/// Count one stationary-flag gather under the first condition that blocked reuse.
fn note_stationary_gather_reason(valid: bool, still: bool, dirty: bool, lit: bool, proj: bool) {
    let index = if !valid { 0 } else if !still { 1 } else if dirty { 2 } else if lit { 4 } else if proj { 5 } else { 3 };
    if let Some(count) = STATIONARY_GATHER_REASONS.get(index) {
        count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}
/// One stationary decision: skip the gather when the field is valid, the
/// camera is still, no chunk changed and the field is not too old.
fn stationary_decide(field_valid: bool, still: bool, dirty: bool, stale: u32) -> bool {
    field_valid && still && !dirty && stale < STATIONARY_MAX_STALE
}
/// Replays `stationary_decide` over 20 still frames, a dirty chunk at frame 10
/// and motion at frame 15. Pure, no GPU: gathers at 0, 9 (age cap), 10
/// (dirty) and 15 (motion), so 4 gathers and max stale 8.
fn stationary_check() -> serde_json::Value {
    let (mut valid, mut stale) = (false, 0u32);
    let (mut gathers, mut skipped, mut max_stale) = (0u32, 0u32, 0u32);
    for frame in 0..20u32 {
        if stationary_decide(valid, frame != 15, frame == 10, stale) {
            stale += 1;
            max_stale = max_stale.max(stale);
            skipped += 1;
        } else {
            valid = true;
            stale = 0;
            gathers += 1;
        }
    }
    serde_json::json!({ "frames": 20, "gathers": gathers, "skipped": skipped, "max_stale": max_stale,
        "ok": gathers == 4 && max_stale == STATIONARY_MAX_STALE })
}
/// Pure replay of the sun trigger over 20 still frames with no chunk change:
/// a fixed sun gathers at 0, 9, 18 (age cap); a sun turning 0.1 degrees per
/// frame gathers every 3rd frame (0, 3, ..., 18).
fn sun_check() -> serde_json::Value {
    let replay = |step_deg: f32| {
        let (mut valid, mut stale, mut gathered, mut gathers) = (false, 0u32, 0.0f32, 0u32);
        for frame in 0..20u32 {
            let angle = frame as f32 * step_deg;
            let lit = !((angle - gathered).to_radians().cos() >= SUN_REUSE_DOT);
            if stationary_decide(valid, true, lit, stale) {
                stale += 1;
            } else {
                (valid, stale, gathered) = (true, 0, angle);
                gathers += 1;
            }
        }
        gathers
    };
    let (fixed, turning) = (replay(0.0), replay(0.1));
    serde_json::json!({ "fixed_gathers": fixed, "turning_gathers": turning, "ok": fixed == 3 && turning == 7 })
}
pub struct IndirectLighting {
    pub receiver: wgpu::TextureView,
    field: wgpu::TextureView,
    gather_layout: wgpu::BindGroupLayout,
    compose_layout: wgpu::BindGroupLayout,
    gather_group: wgpu::BindGroup,
    compose_group: wgpu::BindGroup,
    /// Gather and compose pipelines: built at init while bounce lighting is on
    /// at boot; otherwise through `pipeline_cache::eager` (deferred to first
    /// render or prewarmed after frame 1 by the launch flags).
    exchange: std::sync::OnceLock<(wgpu::RenderPipeline, wgpu::RenderPipeline)>,
    exchange_build: ExchangeBuild,
    /// Planar reflection resolve, drawn only while a reflection is visible: built
    /// at init, or on first resolve with `--defer-pipelines` (prewarmed after
    /// frame 1 with `--prewarm-pipelines`).
    planar: std::sync::OnceLock<wgpu::RenderPipeline>,
    planar_build: PlanarBuild,
    sampler: wgpu::Sampler,
    optical: wgpu::Buffer,
    lighting: wgpu::Buffer,
    /// Frames seen by `render` (cadence phase for `--adaptive-indirect-cadence`).
    cadence_frame: std::sync::atomic::AtomicU64,
    /// Compose-only frames since the last gather (flag on only). The cadence
    /// phase counts from the last gather, so a period change mid-cycle never
    /// reuses the field longer than `period - 1` frames.
    since_gather: std::sync::atomic::AtomicU32,
    /// True once `field` holds a gather result for the current size.
    field_valid: std::sync::atomic::AtomicBool,
    /// Camera did not move or turn this frame (written with the stationary flag).
    camera_still: std::sync::atomic::AtomicBool,
}

/// `--adaptive-indirect-cadence` launch flag (default off: gather every frame), parsed once.
pub(crate) fn adaptive_indirect_cadence() -> bool {
    match CADENCE_LIVE.load(std::sync::atomic::Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => cadence_startup_flag(),
    }
}
fn cadence_startup_flag() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|arg| arg == "--adaptive-indirect-cadence"))
}
/// Live, unsaved override of the cadence flag for same-session A/B:
/// 0 = launch flag (default), 1 = off, 2 = on.
static CADENCE_LIVE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// `Some(on)` overrides the launch flag until restart; `None` returns to it.
pub(crate) fn set_adaptive_indirect_cadence_live(on: Option<bool>) {
    let value = match on { None => 0, Some(false) => 1, Some(true) => 2 };
    CADENCE_LIVE.store(value, std::sync::atomic::Ordering::Relaxed);
}
static GATHER_SKIPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static GATHER_RUN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static GATHER_PERIOD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
/// Gathers forced off-cadence because a camera cut or fast motion
/// invalidated the cached field (flag on only).
static GATHER_FORCED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Frames rendered at gather period 1, 2 and 3 (flag on only): how often
/// pacer pressure actually stretched the cadence.
static PERIOD_FRAMES: [std::sync::atomic::AtomicU64; 3] = [const { std::sync::atomic::AtomicU64::new(0) }; 3];
/// Times the gather period changed between frames (flag on only): pressure flicker.
static PERIOD_CHANGES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Longest run of consecutive compose-only frames (flags on only); stays <= 2
/// with the cadence flag alone, <= `STATIONARY_MAX_STALE` with stationary reuse.
static MAX_STALE_FRAMES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Smoothed GPU ms above which the gather runs every 3rd frame (moderate
/// pressure, `frame_pacer::over_budget`, runs every 2nd).
const HIGH_PRESSURE_MS: f32 = 1000.0 / 40.0;

/// Gather period from frame-pacer pressure: 1 nominal, 2 moderate, 3 high.
fn gather_period() -> u64 {
    period_for(super::frame_pacer::over_budget(), super::frame_pacer::smoothed_gpu_frame_ms())
}

/// Pure pressure mapping shared by `gather_period` and `pressure_check`.
fn period_for(over_budget: bool, smoothed_gpu_ms: f32) -> u64 {
    if !over_budget {
        1
    } else if smoothed_gpu_ms > HIGH_PRESSURE_MS {
        3
    } else {
        2
    }
}

/// Replays `period_for` over fixed pressure cases (no GPU): under budget
/// always 1 (even at 40 ms), over budget 2 at/below 25 ms and 3 above it.
fn pressure_check() -> serde_json::Value {
    let cases: [(bool, f32, u64); 5] =
        [(false, 10.0, 1), (false, 40.0, 1), (true, 18.0, 2), (true, HIGH_PRESSURE_MS, 2), (true, 30.0, 3)];
    let periods: Vec<u64> = cases.iter().map(|&(over, ms, _)| period_for(over, ms)).collect();
    let ok = cases.iter().zip(&periods).all(|(&(_, _, want), &got)| want == got);
    serde_json::json!({ "high_pressure_ms": HIGH_PRESSURE_MS, "periods": periods, "ok": ok })
}

/// One cadence decision: `(run_gather, forced)` from compose-only frames since
/// the last gather, the pressure period and whether the cached field is valid.
/// Shared by `IndirectLighting::render` and `cadence_check`.
fn cadence_decide(stale: u32, period: u64, field_valid: bool) -> (bool, bool) {
    let on_cadence = u64::from(stale) + 1 >= period;
    let run = !field_valid || on_cadence;
    (run, run && !on_cadence)
}

/// Replays `cadence_decide` over a fixed 12-frame script per period (1, 2, 3),
/// plus a period-3 script with the field dropped at frame 4. Pure, no GPU:
/// proves the gather/skip arithmetic headless. Expected gathers 12/6/4, max
/// stale 0/1/2, and the invalidation forces one off-cadence gather.
fn cadence_check() -> serde_json::Value {
    let replay = |period: u64, invalidate_at: Option<u32>| {
        let (mut stale, mut valid) = (0u32, false);
        let (mut gathers, mut skipped, mut forced, mut max_stale) = (0u32, 0u32, 0u32, 0u32);
        for frame in 0..12u32 {
            if invalidate_at == Some(frame) {
                valid = false;
            }
            let (run, was_forced) = cadence_decide(stale, period, valid);
            forced += u32::from(was_forced);
            if run {
                valid = true;
                stale = 0;
                gathers += 1;
            } else {
                stale = stale.saturating_add(1);
                max_stale = max_stale.max(stale);
                skipped += 1;
            }
        }
        [gathers, skipped, forced, max_stale]
    };
    let to_json = |[gathers, skipped, forced, max_stale]: [u32; 4]| {
        serde_json::json!({ "gathers": gathers, "skipped": skipped, "forced": forced, "max_stale": max_stale })
    };
    let p1 = replay(1, None);
    let p2 = replay(2, None);
    let p3 = replay(3, None);
    let cut = replay(3, Some(4));
    // Plain integer comparisons (gathers, max_stale, forced), not JSON equality.
    let ok = p1[0] == 12 && p2[0] == 6 && p3[0] == 4 && p3[3] == 2 && cut[2] == 1;
    serde_json::json!({
        "frames": 12, "period_1": to_json(p1), "period_2": to_json(p2), "period_3": to_json(p3),
        "period_3_cut_at_4": to_json(cut), "ok": ok,
    })
}

/// The `--pacer-half-rate-diffuse-gather` launch flag: while the frame pacer
/// reports GPU pressure at view 64, the diffuse gather runs on even frames only
/// and compose reuses `field` on odd ones. Default off: full-rate gather.
pub(crate) fn pacer_half_rate_diffuse_gather() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|arg| arg == "--pacer-half-rate-diffuse-gather"))
}
/// Per-frame parity bit for the half-rate gather (flips every flagged frame).
static HALF_RATE_PARITY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Gathers skipped by the half-rate flag (also counted in `GATHER_SKIPPED`).
static HALF_RATE_SKIPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Flagged frames that saw pressure at view 64 (eligible for half rate).
static HALF_RATE_PRESSURED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Odd pressured view-64 frames that gathered anyway because the cached field
/// was invalid (camera cut or fast turn): the half rate's quality fallback.
static HALF_RATE_FORCED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// `HALF_RATE_FORCED` at the last measuring-run start.
static RUN_START_HALF_RATE_FORCED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// True when an odd pressured view-64 frame must gather only because the
/// cached field is invalid.
fn half_rate_forced(odd: bool, pressure: bool, at_view_64: bool, field_valid: bool) -> bool {
    odd && pressure && at_view_64 && !field_valid
}

/// One half-rate decision: skip only on an odd frame under pressure at view 64
/// with a valid cached field.
fn half_rate_skip(odd: bool, pressure: bool, at_view_64: bool, field_valid: bool) -> bool {
    odd && pressure && at_view_64 && field_valid
}

/// Replays `half_rate_skip` over 12 frames per case (no GPU): pressured at
/// view 64 skips 6, no pressure or another view skips 0, and an invalid
/// field at frame 5 forces that odd frame to gather (5 skips).
fn half_rate_check() -> serde_json::Value {
    let replay = |pressure: bool, at_view: bool, invalidate_at: Option<u32>| {
        let (mut valid, mut skipped, mut forced) = (false, 0u32, 0u32);
        for frame in 0..12u32 {
            if invalidate_at == Some(frame) {
                valid = false;
            }
            if half_rate_forced(frame % 2 == 1, pressure, at_view, valid) {
                forced += 1;
            }
            if half_rate_skip(frame % 2 == 1, pressure, at_view, valid) {
                skipped += 1;
            } else {
                valid = true;
            }
        }
        (skipped, forced)
    };
    let runs = [replay(true, true, None), replay(false, true, None), replay(true, false, None), replay(true, true, Some(5))];
    let cases = runs.map(|r| r.0);
    let forced = runs.map(|r| r.1);
    let states = [
        half_rate_state(false, true, true, 3),
        half_rate_state(true, false, true, 0),
        half_rate_state(true, true, false, 0),
        half_rate_state(true, true, true, 0),
        half_rate_state(true, true, true, 4),
    ];
    let ok = cases == [6, 0, 0, 5]
        && forced == [0, 0, 0, 1]
        && states == ["flag_off", "not_view_64", "no_pressure", "pressured_no_skips", "skipping"];
    serde_json::json!({ "frames": 12, "skipped": cases, "forced": forced, "states": states, "ok": ok })
}

/// Why the half-rate gather is or is not skipping this run, for the owner's
/// view-64 reading: flag off, another view distance, no pacer pressure,
/// pressure without skips yet (field invalid every odd frame), or skipping.
fn half_rate_state(flag: bool, at_view_64: bool, pressure: bool, run_skipped: u64) -> &'static str {
    if !flag {
        "flag_off"
    } else if !at_view_64 {
        "not_view_64"
    } else if run_skipped > 0 {
        "skipping"
    } else if !pressure {
        "no_pressure"
    } else {
        "pressured_no_skips"
    }
}

/// The `--pacer-skip-planar-diffuse` launch flag: while the frame pacer reports
/// GPU over-budget, the planar reflection resolve pass is not submitted; the
/// primary diffuse gather and compose still run. Default off: always resolves.
pub(crate) fn pacer_skip_planar_diffuse() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|arg| arg == "--pacer-skip-planar-diffuse"))
}
/// Planar resolve passes requested while the flag was on.
static PLANAR_REQUESTED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Planar resolve passes skipped under pacer pressure.
static PLANAR_SKIPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// One planar-skip decision: skip only with the flag on and the pacer over budget.
fn planar_skip(flag: bool, over_budget: bool) -> bool {
    flag && over_budget
}

/// Longest run of consecutive planar skips before one resolve is forced, so
/// sustained pressure cannot hide reflections indefinitely (flag on only).
const PLANAR_MAX_SKIP_STREAK: u64 = 8;
/// Resolves forced by `PLANAR_MAX_SKIP_STREAK` while the pacer was over budget.
static PLANAR_FORCED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// `planar_skip` bounded by the streak cap: returns `(skip, forced)`, where
/// `forced` marks a pressured request that resolves because `streak` hit the cap.
fn planar_skip_capped(flag: bool, over_budget: bool, streak: u64) -> (bool, bool) {
    let want = planar_skip(flag, over_budget);
    let forced = want && streak >= PLANAR_MAX_SKIP_STREAK;
    (want && !forced, forced)
}

/// Replays `planar_skip_capped` over 18 pressured frames (no GPU): the cap
/// gives runs of 8 skips then 1 forced resolve, so 16 skips, 2 forced and a
/// max streak of 8; flag off gives 0 skips and 0 forced.
fn planar_cap_check() -> serde_json::Value {
    let replay = |flag: bool| {
        (0..18u32).fold(((0u64, 0u64, 0u64), 0u32, 0u32), |(state, skips, forced), _| {
            let (skip, force) = planar_skip_capped(flag, true, state.0);
            (planar_streak_step(state, skip), skips + u32::from(skip), forced + u32::from(force))
        })
    };
    let ((_, on_max, _), on_skips, on_forced) = replay(true);
    let (_, off_skips, off_forced) = replay(false);
    let ok = on_skips == 16 && on_forced == 2 && on_max == PLANAR_MAX_SKIP_STREAK && off_skips == 0 && off_forced == 0;
    serde_json::json!({
        "frames": 18, "cap": PLANAR_MAX_SKIP_STREAK, "skipped": [on_skips, off_skips],
        "forced": [on_forced, off_forced], "max_streak": on_max, "ok": ok,
    })
}

/// Replays `planar_skip` over 12 frames per case (no GPU): flag on with
/// pressure skips 12, flag off or no pressure skips 0.
fn planar_skip_check() -> serde_json::Value {
    let replay = |flag: bool, pressure: bool| (0..12u32).filter(|_| planar_skip(flag, pressure)).count() as u32;
    let cases = [replay(true, true), replay(false, true), replay(true, false), replay(false, false)];
    let ok = cases == [12, 0, 0, 0];
    serde_json::json!({ "frames": 12, "skipped": cases, "ok": ok })
}

/// Consecutive planar skips ending at the latest request (flag on only).
static PLANAR_STREAK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Longest run of consecutive planar skips seen.
static PLANAR_MAX_STREAK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Skip/resolve decision changes between consecutive requests (reflection flicker).
static PLANAR_TOGGLES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Folds one decision into `(streak, max_streak, toggles)`; `prev_skip` is the
/// previous decision, which a running streak > 0 implies.
fn planar_streak_step(state: (u64, u64, u64), skip: bool) -> (u64, u64, u64) {
    let (streak, max, toggles) = state;
    let prev_skip = streak > 0;
    let toggles = toggles + u64::from(prev_skip != skip);
    let streak = if skip { streak + 1 } else { 0 };
    (streak, max.max(streak), toggles)
}

/// Replays `planar_streak_step` over a fixed pressure pattern (no GPU):
/// 3 skip, 2 resolve, 5 skip, 2 resolve gives max streak 5 and 4 toggles.
fn planar_streak_check() -> serde_json::Value {
    let pattern = [true, true, true, false, false, true, true, true, true, true, false, false];
    let (_, max, toggles) = pattern.iter().fold((0, 0, 0), |s, &p| planar_streak_step(s, planar_skip(true, p)));
    serde_json::json!({ "frames": pattern.len(), "max_streak": max, "toggles": toggles, "ok": max == 5 && toggles == 4 })
}

/// Why planar resolves are or are not being skipped: `flag_off`, `no_pressure`
/// (pacer within budget, none skipped this run), `pressured_no_skips` (over
/// budget but no request reached the pass yet) or `skipping`.
fn planar_state(flag: bool, pressure: bool, run_skipped: u64) -> &'static str {
    if !flag {
        "flag_off"
    } else if run_skipped > 0 {
        "skipping"
    } else if !pressure {
        "no_pressure"
    } else {
        "pressured_no_skips"
    }
}

/// Replays `planar_state` over each input combination (no GPU).
fn planar_state_check() -> serde_json::Value {
    let cases = [
        planar_state(false, true, 3),
        planar_state(true, false, 0),
        planar_state(true, true, 0),
        planar_state(true, false, 2),
    ];
    let ok = cases == ["flag_off", "no_pressure", "pressured_no_skips", "skipping"];
    serde_json::json!({ "states": cases, "ok": ok })
}

/// `planar_state` for the live flag, pacer pressure and this run's skips.
fn planar_live_state() -> &'static str {
    use std::sync::atomic::Ordering::Relaxed;
    let (_, start_skip) = *RUN_START_PLANAR.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let run_skipped = PLANAR_SKIPPED.load(Relaxed).saturating_sub(start_skip);
    planar_state(pacer_skip_planar_diffuse(), super::frame_pacer::over_budget(), run_skipped)
}

/// Records one planar decision in the streak/toggle counters (flag on only).
fn note_planar_decision(skip: bool) {
    use std::sync::atomic::Ordering::Relaxed;
    let state = (PLANAR_STREAK.load(Relaxed), PLANAR_MAX_STREAK.load(Relaxed), PLANAR_TOGGLES.load(Relaxed));
    let (streak, max, toggles) = planar_streak_step(state, skip);
    PLANAR_STREAK.store(streak, Relaxed);
    PLANAR_MAX_STREAK.store(max, Relaxed);
    PLANAR_TOGGLES.store(toggles, Relaxed);
    PLANAR_RUN_MAX_STREAK.fetch_max(streak, Relaxed);
}

/// Longest planar skip streak since the last measuring-run start.
static PLANAR_RUN_MAX_STREAK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// `PLANAR_FORCED` at the last measuring-run start.
static RUN_START_PLANAR_FORCED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// `PLANAR_TOGGLES` at the last measuring-run start.
static RUN_START_PLANAR_TOGGLES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Reflection flicker rate: skip/resolve changes per 100 planar requests,
/// rounded to 0.01; null when nothing was requested.
fn planar_toggle_rate(toggles: u64, requested: u64) -> serde_json::Value {
    if requested == 0 {
        return serde_json::Value::Null;
    }
    serde_json::json!(((toggles as f64 * 100.0 / requested as f64) * 100.0).round() / 100.0)
}

/// Replays the run-scoped flicker rate (no GPU): 18 capped pressured frames
/// toggle on each forced resolve and the skip after it (start skip counts
/// one), giving 4 toggles and 22.22 per 100; no requests give null.
fn planar_toggle_check() -> serde_json::Value {
    let (state, _) = (0..18u32).fold(((0u64, 0u64, 0u64), ()), |(state, _), _| {
        let (skip, _) = planar_skip_capped(true, true, state.0);
        (planar_streak_step(state, skip), ())
    });
    let rate = planar_toggle_rate(state.2, 18);
    let ok = state.2 == 4 && rate.as_f64() == Some(22.22) && planar_toggle_rate(0, 0).is_null();
    serde_json::json!({ "frames": 18, "toggles": state.2, "per_100": rate, "ok": ok })
}

/// Samples needed on each side of the GPU split before a verdict is given.
const PLANAR_VERDICT_MIN_SAMPLES: usize = 8;
/// Estimated saving (ms) at or below which skipping counts as no gain.
const PLANAR_VERDICT_MIN_SAVED_MS: f64 = 0.05;
/// Flicker rate (toggles per 100 requests) above which a gain is flagged.
const PLANAR_VERDICT_MAX_FLICKER: f64 = 25.0;

/// Run verdict for the planar skip: `insufficient_samples`, `no_gain`,
/// `gain_with_flicker` or `gain`. Reads estimates only; it is not a measurement.
fn planar_verdict(resolved: usize, skipped: usize, saved_ms: Option<f64>, flicker: Option<f64>) -> &'static str {
    let Some(saved) = saved_ms.filter(|_| resolved >= PLANAR_VERDICT_MIN_SAMPLES && skipped >= PLANAR_VERDICT_MIN_SAMPLES)
    else {
        return "insufficient_samples";
    };
    if saved <= PLANAR_VERDICT_MIN_SAVED_MS {
        "no_gain"
    } else if flicker.is_some_and(|rate| rate > PLANAR_VERDICT_MAX_FLICKER) {
        "gain_with_flicker"
    } else {
        "gain"
    }
}

/// Replays `planar_verdict` over each outcome (no GPU).
fn planar_verdict_check() -> serde_json::Value {
    let cases = [
        planar_verdict(4, 20, Some(2.0), Some(5.0)),
        planar_verdict(20, 20, Some(0.01), Some(5.0)),
        planar_verdict(20, 20, Some(2.0), Some(40.0)),
        planar_verdict(20, 20, Some(2.0), Some(22.22)),
        planar_verdict(20, 20, None, None),
    ];
    let ok = cases == ["insufficient_samples", "no_gain", "gain_with_flicker", "gain", "insufficient_samples"];
    serde_json::json!({ "verdicts": cases, "ok": ok })
}

/// Run-scoped forced/max-streak bookkeeping replay (no GPU): 16 pressured
/// frames with a run start at frame 4 (mid-streak, run max resets to the live
/// streak). The cap forces frame 8, so the run sees max streak 8 and 1 forced.
fn planar_run_check() -> serde_json::Value {
    let mut state = (0u64, 0u64, 0u64);
    let (mut run_max, mut forced, mut run_forced_start) = (0u64, 0u64, 0u64);
    for frame in 0..16u32 {
        if frame == 4 {
            run_max = state.0;
            run_forced_start = forced;
        }
        let (skip, force) = planar_skip_capped(true, true, state.0);
        forced += u64::from(force);
        state = planar_streak_step(state, skip);
        run_max = run_max.max(state.0);
    }
    let run_forced = forced - run_forced_start;
    let ok = run_max == PLANAR_MAX_SKIP_STREAK && run_forced == 1;
    serde_json::json!({ "frames": 16, "run_start_frame": 4, "run_max_streak": run_max, "run_forced": run_forced, "ok": ok })
}

/// Planar decision of the frame being recorded: 0 none, 1 resolved, 2 skipped
/// (set by `resolve_planar`, consumed by `note_planar_frame`; flag on only).
static PENDING_PLANAR: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Per render frame id: `id << 1 | skipped`, tagged only when a planar request was made.
static PLANAR_FRAMES: [std::sync::atomic::AtomicU64; GATHER_RING] =
    [const { std::sync::atomic::AtomicU64::new(u64::MAX) }; GATHER_RING];
/// Run-scoped GPU frame total ms split by planar decision: (resolved, skipped).
static PLANAR_GPU_SPLIT: std::sync::Mutex<(Vec<f32>, Vec<f32>)> = std::sync::Mutex::new((Vec::new(), Vec::new()));
const PLANAR_GPU_SPLIT_CAP: usize = 4096;

/// Tag render frame `frame_id` with its planar decision, if one was made.
pub(crate) fn note_planar_frame(frame_id: u64) {
    use std::sync::atomic::Ordering::Relaxed;
    let pending = PENDING_PLANAR.swap(0, Relaxed);
    if pending == 0 {
        return;
    }
    if let Some(slot) = PLANAR_FRAMES.get((frame_id % GATHER_RING as u64) as usize) {
        slot.store((frame_id << 1) | u64::from(pending == 2), Relaxed);
    }
}

/// `Some(skipped)` when `frame_id` carried a planar decision still in the ring.
fn planar_skipped_on(frame_id: u64) -> Option<bool> {
    let slot = PLANAR_FRAMES.get((frame_id % GATHER_RING as u64) as usize)?;
    let value = slot.load(std::sync::atomic::Ordering::Relaxed);
    (value != u64::MAX && value >> 1 == frame_id & (u64::MAX >> 1)).then_some(value & 1 == 1)
}

/// Feed one completed GPU frame total; kept only for frames tagged with a planar decision.
pub(crate) fn record_planar_gpu_total(frame_id: u64, total_ms: f32) {
    if !total_ms.is_finite() {
        return;
    }
    let Some(skipped) = planar_skipped_on(frame_id) else { return };
    let mut split = PLANAR_GPU_SPLIT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let side = if skipped { &mut split.1 } else { &mut split.0 };
    if side.len() < PLANAR_GPU_SPLIT_CAP {
        side.push(total_ms);
    }
}

/// `(avg, p95, spread)` in ms rounded to 0.001, where spread is p95 minus avg
/// (a frame-time smoothness reading); nulls when empty.
fn planar_ms_stats(samples: &[f32]) -> (serde_json::Value, serde_json::Value, serde_json::Value) {
    if samples.is_empty() {
        return (serde_json::Value::Null, serde_json::Value::Null, serde_json::Value::Null);
    }
    let avg = samples.iter().map(|&v| f64::from(v)).sum::<f64>() / samples.len() as f64;
    let mut sorted = samples.to_vec();
    sorted.sort_by(f32::total_cmp);
    let index = ((sorted.len() as f64 * 0.95).ceil() as usize).saturating_sub(1).min(sorted.len() - 1);
    let p95 = sorted.get(index).map_or(avg, |&v| f64::from(v));
    let round = |v: f64| serde_json::json!((v * 1000.0).round() / 1000.0);
    (round(avg), round(p95), round((p95 - avg).max(0.0)))
}

/// Run's GPU frame total ms on planar-resolved vs planar-skipped frames, with
/// the avg difference as an estimate of the planar pass cost. Estimates only.
fn planar_gpu_split_report() -> serde_json::Value {
    let split = PLANAR_GPU_SPLIT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (r_avg, r_p95, r_spread) = planar_ms_stats(&split.0);
    let (s_avg, s_p95, s_spread) = planar_ms_stats(&split.1);
    let saved = match (r_avg.as_f64(), s_avg.as_f64()) {
        (Some(r), Some(s)) => serde_json::json!(((r - s) * 1000.0).round() / 1000.0),
        _ => serde_json::Value::Null,
    };
    serde_json::json!({
        "resolved_frames": split.0.len(), "skipped_frames": split.1.len(),
        "resolved_gpu_ms_avg": r_avg, "resolved_gpu_ms_p95": r_p95, "resolved_spread_ms": r_spread,
        "skipped_gpu_ms_avg": s_avg, "skipped_gpu_ms_p95": s_p95, "skipped_spread_ms": s_spread,
        "saved_ms_est": saved,
    })
}

/// Replays the frame tag ring and stats (no GPU): frames 1-4 resolve at 10 ms,
/// frames 5-8 skip at 7 ms, frame 9 has no request; frame 1's tag is then
/// overwritten by frame 65, so a late frame-1 sample is dropped.
fn planar_split_check() -> serde_json::Value {
    let tag = |id: u64, pending: u8| (id << 1) | u64::from(pending == 2);
    let ring: Vec<(u64, u64)> = (1..=8u64).map(|id| (id % GATHER_RING as u64, tag(id, if id <= 4 { 1 } else { 2 }))).collect();
    let lookup = |id: u64, ring: &[(u64, u64)]| {
        ring.iter().find(|(slot, _)| *slot == id % GATHER_RING as u64).map(|&(_, v)| v)
            .filter(|v| v >> 1 == id).map(|v| v & 1 == 1)
    };
    let (mut resolved, mut skipped) = (Vec::new(), Vec::new());
    for id in 1..=9u64 {
        match lookup(id, &ring) {
            Some(true) => skipped.push(7.0f32),
            Some(false) => resolved.push(10.0f32),
            None => {}
        }
    }
    let mut late = ring.clone();
    if let Some(entry) = late.iter_mut().find(|(slot, _)| *slot == 1) {
        entry.1 = tag(65, 1);
    }
    let dropped = lookup(1, &late).is_none();
    let (r_avg, _, _) = planar_ms_stats(&resolved);
    let (s_avg, _, _) = planar_ms_stats(&skipped);
    let ok = resolved.len() == 4 && skipped.len() == 4 && r_avg.as_f64() == Some(10.0) && s_avg.as_f64() == Some(7.0) && dropped;
    serde_json::json!({ "resolved": resolved.len(), "skipped": skipped.len(), "late_dropped": dropped, "ok": ok })
}

/// Whether the last `render` ran the gather (read by `note_gather_frame`).
static LAST_GATHER_RAN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
const GATHER_RING: usize = 64;
/// Per render frame id: `id << 1 | ran`, so a delayed GPU sample can be told
/// apart as a gather frame or a compose-only frame. Written only with the flag.
static GATHER_FRAMES: [std::sync::atomic::AtomicU64; GATHER_RING] =
    [const { std::sync::atomic::AtomicU64::new(u64::MAX) }; GATHER_RING];

/// Tag render frame `frame_id` with whether its diffuse gather ran (flag on only).
pub(crate) fn note_gather_frame(frame_id: u64) {
    use std::sync::atomic::Ordering::Relaxed;
    // Either reuse flag tags frames, so the GPU split covers stationary skips too.
    if !adaptive_indirect_cadence() && !indirect_stationary_reuse() && !pacer_half_rate_diffuse_gather() {
        return;
    }
    let ran = LAST_GATHER_RAN.load(Relaxed) as u64;
    if let Some(slot) = GATHER_FRAMES.get((frame_id % GATHER_RING as u64) as usize) {
        slot.store((frame_id << 1) | ran, Relaxed);
    }
}

/// `Some(ran)` when `frame_id` was tagged and its slot was not overwritten since.
pub(crate) fn gather_ran_on(frame_id: u64) -> Option<bool> {
    let slot = GATHER_FRAMES.get((frame_id % GATHER_RING as u64) as usize)?;
    let value = slot.load(std::sync::atomic::Ordering::Relaxed);
    (value != u64::MAX && value >> 1 == frame_id & (u64::MAX >> 1)).then_some(value & 1 == 1)
}

/// Counter snapshot (gathers, skipped, forced) at the last measuring-run start.
static RUN_START: std::sync::Mutex<(u64, u64, u64)> = std::sync::Mutex::new((0, 0, 0));
/// `STATIONARY_SKIPPED` at the last measuring-run start.
static RUN_START_STATIONARY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// `STATIONARY_GATHER_REASONS` at the last measuring-run start.
static RUN_START_REASONS: [std::sync::atomic::AtomicU64; 6] = [const { std::sync::atomic::AtomicU64::new(0) }; 6];
/// Longest stationary compose-only run since the last measuring-run start.
static STATIONARY_RUN_MAX_STALE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Run-scoped gather reasons: `now - start` per slot, named like `gather_reasons`.
fn stationary_run_reasons(now: [u64; 6], start: [u64; 6]) -> serde_json::Value {
    let d = |i: usize| now.get(i).copied().unwrap_or(0).saturating_sub(start.get(i).copied().unwrap_or(0));
    serde_json::json!({ "invalid": d(0), "motion": d(1), "chunks_dirty": d(2),
        "age_cap": d(3), "lighting": d(4), "projection": d(5) })
}
fn load_reasons(slots: &[std::sync::atomic::AtomicU64; 6]) -> [u64; 6] {
    let mut out = [0u64; 6];
    for (value, slot) in out.iter_mut().zip(slots.iter()) {
        *value = slot.load(std::sync::atomic::Ordering::Relaxed);
    }
    out
}
/// Pure check of the run delta: totals 3 age_cap + 1 motion before the run,
/// 5 age_cap + 2 motion + 1 projection after, so the run reports 2/1/1.
fn stationary_run_reasons_check() -> serde_json::Value {
    let run = stationary_run_reasons([0, 2, 0, 5, 0, 1], [0, 1, 0, 3, 0, 0]);
    let ok = run["age_cap"] == 2 && run["motion"] == 1 && run["projection"] == 1 && run["invalid"] == 0;
    serde_json::json!({ "run": run, "ok": ok })
}
/// Fewest run frames (gathers + skips) a stationary verdict reads.
const STATIONARY_VERDICT_MIN_FRAMES: u64 = 16;
/// Run verdict for the stationary reuse: `flag_off`, `insufficient_samples`,
/// `reuse_effective` (at least half the run's gathers skipped as still),
/// `blocked_by_<reason>` (the reason that forced most gathers) or `no_reuse`.
/// Counter reading only; it is not a GPU measurement.
fn stationary_verdict(enabled: bool, frames: u64, still_skipped: u64, reasons: [u64; 6]) -> &'static str {
    const BLOCKED: [&str; 6] = [
        "blocked_by_invalid", "blocked_by_motion", "blocked_by_chunks_dirty",
        "blocked_by_age_cap", "blocked_by_lighting", "blocked_by_projection",
    ];
    if !enabled {
        return "flag_off";
    }
    if frames < STATIONARY_VERDICT_MIN_FRAMES {
        return "insufficient_samples";
    }
    if still_skipped.saturating_mul(2) >= frames {
        return "reuse_effective";
    }
    let mut best: Option<(usize, u64)> = None;
    for (index, &count) in reasons.iter().enumerate() {
        if count > 0 && best.map_or(true, |(_, top)| count > top) {
            best = Some((index, count));
        }
    }
    best.and_then(|(index, _)| BLOCKED.get(index).copied()).unwrap_or("no_reuse")
}
/// Replays `stationary_verdict` over each outcome (no GPU).
fn stationary_verdict_check() -> serde_json::Value {
    let cases = [
        stationary_verdict(false, 100, 50, [0; 6]),
        stationary_verdict(true, 8, 6, [0, 0, 0, 1, 0, 0]),
        stationary_verdict(true, 90, 80, [0, 1, 0, 9, 0, 0]),
        stationary_verdict(true, 100, 10, [1, 70, 15, 4, 0, 0]),
        stationary_verdict(true, 100, 20, [0, 5, 60, 10, 5, 0]),
        stationary_verdict(true, 100, 0, [0; 6]),
    ];
    let ok = cases == [
        "flag_off", "insufficient_samples", "reuse_effective",
        "blocked_by_motion", "blocked_by_chunks_dirty", "no_reuse",
    ];
    serde_json::json!({ "verdicts": cases, "ok": ok })
}
/// Run-scoped reason deltas as an array (same slot order as `gather_reasons`).
fn stationary_run_reason_counts() -> [u64; 6] {
    let (now, start) = (load_reasons(&STATIONARY_GATHER_REASONS), load_reasons(&RUN_START_REASONS));
    let mut out = [0u64; 6];
    for ((value, n), s) in out.iter_mut().zip(now).zip(start) {
        *value = n.saturating_sub(s);
    }
    out
}
/// Planar (requested, skipped) at the last measuring-run start.
static RUN_START_PLANAR: std::sync::Mutex<(u64, u64)> = std::sync::Mutex::new((0, 0));
/// Snapshot the cadence counters so a run reports its own gathers/skips.
pub(crate) fn mark_cadence_run_start() {
    use std::sync::atomic::Ordering::Relaxed;
    *RUN_START.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
        (GATHER_RUN.load(Relaxed), GATHER_SKIPPED.load(Relaxed), GATHER_FORCED.load(Relaxed));
    RUN_START_STATIONARY.store(STATIONARY_SKIPPED.load(Relaxed), Relaxed);
    for (start, count) in RUN_START_REASONS.iter().zip(STATIONARY_GATHER_REASONS.iter()) {
        start.store(count.load(Relaxed), Relaxed);
    }
    STATIONARY_RUN_MAX_STALE.store(0, Relaxed);
    *RUN_START_PLANAR.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
        (PLANAR_REQUESTED.load(Relaxed), PLANAR_SKIPPED.load(Relaxed));
    RUN_START_PLANAR_FORCED.store(PLANAR_FORCED.load(Relaxed), Relaxed);
    RUN_START_PLANAR_TOGGLES.store(PLANAR_TOGGLES.load(Relaxed), Relaxed);
    PLANAR_RUN_MAX_STREAK.store(PLANAR_STREAK.load(Relaxed), Relaxed);
    {
        let mut split = PLANAR_GPU_SPLIT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        split.0.clear();
        split.1.clear();
    }
    *RUN_START_HALF_RATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
        (HALF_RATE_PRESSURED.load(Relaxed), HALF_RATE_SKIPPED.load(Relaxed));
    RUN_START_HALF_RATE_FORCED.store(HALF_RATE_FORCED.load(Relaxed), Relaxed);
}

/// Half-rate (pressured, skipped) at the last measuring-run start.
static RUN_START_HALF_RATE: std::sync::Mutex<(u64, u64)> = std::sync::Mutex::new((0, 0));

/// Run-scoped half-rate gather counts: `{pressured_frames, skipped,
/// skipped_ratio}` since the last measuring-run start. The ratio is skips per
/// pressured frame (about 0.5 at steady pressure; null with no pressure).
fn half_rate_run_report() -> serde_json::Value {
    use std::sync::atomic::Ordering::Relaxed;
    let (start_pressured, start_skip) = *RUN_START_HALF_RATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let pressured = HALF_RATE_PRESSURED.load(Relaxed).saturating_sub(start_pressured);
    let skipped = HALF_RATE_SKIPPED.load(Relaxed).saturating_sub(start_skip);
    let ratio = if pressured > 0 {
        serde_json::json!(((skipped as f64 / pressured as f64) * 1000.0).round() / 1000.0)
    } else {
        serde_json::Value::Null
    };
    let forced = HALF_RATE_FORCED.load(Relaxed).saturating_sub(RUN_START_HALF_RATE_FORCED.load(Relaxed));
    serde_json::json!({ "pressured_frames": pressured, "skipped": skipped, "skipped_ratio": ratio, "forced": forced })
}

/// `half_rate_state` for the live flag, pacer pressure and this run's skips.
fn half_rate_live_state() -> &'static str {
    use std::sync::atomic::Ordering::Relaxed;
    let (pressure, at_view) = super::frame_pacer::gpu_pressure_at_view_64();
    let (_, start_skip) = *RUN_START_HALF_RATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let run_skipped = HALF_RATE_SKIPPED.load(Relaxed).saturating_sub(start_skip);
    half_rate_state(pacer_half_rate_diffuse_gather(), at_view, pressure, run_skipped)
}

/// Run-scoped planar resolve counts: `{requested, skipped, skipped_ratio}`
/// since the last measuring-run start (ratio null when nothing was requested).
fn planar_run_report() -> serde_json::Value {
    use std::sync::atomic::Ordering::Relaxed;
    let (start_req, start_skip) = *RUN_START_PLANAR.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let requested = PLANAR_REQUESTED.load(Relaxed).saturating_sub(start_req);
    let skipped = PLANAR_SKIPPED.load(Relaxed).saturating_sub(start_skip);
    let toggles = PLANAR_TOGGLES.load(Relaxed).saturating_sub(RUN_START_PLANAR_TOGGLES.load(Relaxed));
    let ratio = if requested > 0 {
        serde_json::json!(((skipped as f64 / requested as f64) * 1000.0).round() / 1000.0)
    } else {
        serde_json::Value::Null
    };
    let flicker = planar_toggle_rate(toggles, requested);
    let split = planar_gpu_split_report();
    let count = |key: &str| split.get(key).and_then(serde_json::Value::as_u64).unwrap_or(0) as usize;
    let verdict = planar_verdict(
        count("resolved_frames"),
        count("skipped_frames"),
        split.get("saved_ms_est").and_then(serde_json::Value::as_f64),
        flicker.as_f64(),
    );
    serde_json::json!({
        "requested": requested, "skipped": skipped, "skipped_ratio": ratio,
        "forced": PLANAR_FORCED.load(Relaxed).saturating_sub(RUN_START_PLANAR_FORCED.load(Relaxed)),
        "max_streak": PLANAR_RUN_MAX_STREAK.load(Relaxed),
        "toggles": toggles,
        "toggles_per_100": flicker,
        "gpu_split": split,
        "verdict": verdict,
    })
}

/// Stationary-reuse counter snapshot for headless scenarios: the flag, this
/// run's gather/skip counts and the `stationary_reuse` block of `cadence_report`.
pub(crate) fn stationary_reuse_snapshot() -> serde_json::Value {
    let report = cadence_report();
    serde_json::json!({
        "enabled": indirect_stationary_reuse(),
        "run": report.get("run").cloned().unwrap_or(serde_json::Value::Null),
        "max_stale_frames": report.get("max_stale_frames").cloned().unwrap_or(serde_json::Value::Null),
        "stationary_reuse": report.get("stationary_reuse").cloned().unwrap_or(serde_json::Value::Null),
    })
}

/// `{enabled, period, gathers, skipped}` for the cadence flag.
pub(crate) fn cadence_report() -> serde_json::Value {
    use std::sync::atomic::Ordering::Relaxed;
    let (run_gathers, run_skipped, run_forced) = *RUN_START.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let run_g = GATHER_RUN.load(Relaxed).saturating_sub(run_gathers);
    let run_s = GATHER_SKIPPED.load(Relaxed).saturating_sub(run_skipped);
    let run_still = STATIONARY_SKIPPED.load(Relaxed).saturating_sub(RUN_START_STATIONARY.load(Relaxed));
    // Share of the run's frames whose gather the stationary reuse skipped.
    let still_ratio = if run_g + run_s > 0 {
        serde_json::json!(((run_still as f64 / (run_g + run_s) as f64) * 1000.0).round() / 1000.0)
    } else {
        serde_json::Value::Null
    };
    serde_json::json!({
        "run": {
            "gathers": run_g,
            "skipped": run_s,
            "forced": GATHER_FORCED.load(Relaxed).saturating_sub(run_forced),
            "stationary_skipped": run_still,
            "stationary_skipped_ratio": still_ratio,
        },
        "enabled": adaptive_indirect_cadence(),
        "startup_flag": cadence_startup_flag(),
        "live_override": match CADENCE_LIVE.load(Relaxed) { 1 => serde_json::json!(false), 2 => serde_json::json!(true), _ => serde_json::Value::Null },
        "period": GATHER_PERIOD.load(Relaxed),
        "gathers": GATHER_RUN.load(Relaxed),
        "skipped": GATHER_SKIPPED.load(Relaxed),
        "forced": GATHER_FORCED.load(Relaxed),
        "period_frames": PERIOD_FRAMES.iter().map(|c| c.load(Relaxed)).collect::<Vec<_>>(),
        "period_changes": PERIOD_CHANGES.load(Relaxed),
        "max_stale_frames": MAX_STALE_FRAMES.load(Relaxed),
        "check": cadence_check(),
        "pressure_check": pressure_check(),
        "pacer_half_rate": {
            "enabled": pacer_half_rate_diffuse_gather(),
            "view_64": super::frame_pacer::gpu_pressure_at_view_64().1,
            "state": half_rate_live_state(),
            "pressured_frames": HALF_RATE_PRESSURED.load(Relaxed),
            "skipped": HALF_RATE_SKIPPED.load(Relaxed),
            "forced": HALF_RATE_FORCED.load(Relaxed),
            "run": half_rate_run_report(),
            "check": half_rate_check(),
        },
        "pacer_planar_skip": {
            "enabled": pacer_skip_planar_diffuse(),
            "over_budget": super::frame_pacer::over_budget(),
            "requested": PLANAR_REQUESTED.load(Relaxed),
            "skipped": PLANAR_SKIPPED.load(Relaxed),
            "run": planar_run_report(),
            "check": planar_skip_check(),
            "streak": PLANAR_STREAK.load(Relaxed),
            "max_streak": PLANAR_MAX_STREAK.load(Relaxed),
            "toggles": PLANAR_TOGGLES.load(Relaxed),
            "streak_check": planar_streak_check(),
            "state": planar_live_state(),
            "state_check": planar_state_check(),
            "max_skip_streak": PLANAR_MAX_SKIP_STREAK,
            "forced": PLANAR_FORCED.load(Relaxed),
            "cap_check": planar_cap_check(),
            "run_check": planar_run_check(),
            "split_check": planar_split_check(),
            "toggle_check": planar_toggle_check(),
            "verdict_check": planar_verdict_check(),
        },
        "stationary_reuse": {
            "enabled": indirect_stationary_reuse(),
            "max_stale": STATIONARY_MAX_STALE,
            "skipped": STATIONARY_SKIPPED.load(Relaxed),
            "gather_reasons": {
                "invalid": STATIONARY_GATHER_REASONS[0].load(Relaxed),
                "motion": STATIONARY_GATHER_REASONS[1].load(Relaxed),
                "chunks_dirty": STATIONARY_GATHER_REASONS[2].load(Relaxed),
                "age_cap": STATIONARY_GATHER_REASONS[3].load(Relaxed),
                "lighting": STATIONARY_GATHER_REASONS[4].load(Relaxed),
                "projection": STATIONARY_GATHER_REASONS[5].load(Relaxed),
            },
            "run_gather_reasons": stationary_run_reasons(load_reasons(&STATIONARY_GATHER_REASONS), load_reasons(&RUN_START_REASONS)),
            "run_max_stale": STATIONARY_RUN_MAX_STALE.load(Relaxed),
            "run_reasons_check": stationary_run_reasons_check(),
            "run_verdict": stationary_verdict(indirect_stationary_reuse(), run_g + run_s, run_still, stationary_run_reason_counts()),
            "verdict_check": stationary_verdict_check(),
            "proj_reuse_rel": PROJ_REUSE_REL,
            "projection_check": projection_check(),
            "sun_reuse_dot": SUN_REUSE_DOT,
            "sun_check": sun_check(),
            "tone_reuse_rel": TONE_REUSE_REL,
            "tone_check": tone_check(),
            "check": stationary_check(),
        },
    })
}
const PLANAR_LABEL: &str = "planar reflection resolve pipeline";
const EXCHANGE_LABEL: &str = "diffuse exchange pipelines";

/// Owned inputs of the gather and compose pipelines, matching the descriptors
/// `new` built inline, so they can build on first render or on the prewarm worker.
#[derive(Clone)]
struct ExchangeBuild {
    device: wgpu::Device,
    gather: (super::pipeline_cache::LazyShaderModule, wgpu::PipelineLayout),
    compose: (super::pipeline_cache::LazyShaderModule, wgpu::PipelineLayout),
    refraction: bool,
    cache: Option<wgpu::PipelineCache>,
}

impl ExchangeBuild {
    fn new(
        device: &wgpu::Device,
        camera: &wgpu::BindGroupLayout,
        gather_layout: &wgpu::BindGroupLayout,
        compose_layout: &wgpu::BindGroupLayout,
        refraction: bool,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        // VOXEL_PARALLEL_SHADER_MODULES=1 compiles the gather and compose modules as one
        // joined batch; off (default) or on a batch error keeps the sequential calls below.
        // --defer-shader-modules skips the batch so both modules wait for their first build.
        let defer = super::pipeline_cache::defer_shader_modules();
        let mut batched = (super::pipeline_cache::parallel_shader_modules() && !defer)
            .then(|| {
                let sources = vec![
                    ("diffuse exchange", crate::shader_sources::indirect_shader_source(false)),
                    ("diffuse exchange", crate::shader_sources::indirect_shader_source(true)),
                ];
                super::pipeline_cache::compile_shader_modules(device, sources)
                    .map_err(|error| eprintln!("[startup] parallel diffuse exchange modules failed, compiling sequentially: {error:#}"))
                    .ok()
                    .filter(|modules| modules.len() == 2)
            })
            .flatten()
            .map(Vec::into_iter);
        let mut part = |composite: bool, layout: &wgpu::BindGroupLayout| {
            // Flag off: `new_owned` compiles here, exactly like the direct call it replaced.
            let shader = match batched.as_mut().and_then(Iterator::next) {
                Some(module) => super::pipeline_cache::LazyShaderModule::ready("diffuse exchange", "", module),
                None => super::pipeline_cache::LazyShaderModule::new_owned(
                    device,
                    "diffuse exchange",
                    crate::shader_sources::indirect_shader_source(composite),
                ),
            };
            let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("diffuse layout"),
                bind_group_layouts: &[Some(camera), Some(layout)],
                immediate_size: 0,
            });
            (shader, pl)
        };
        let gather = part(false, gather_layout);
        let compose = part(true, compose_layout);
        Self { device: device.clone(), gather, compose, refraction, cache: cache.cloned() }
    }

    /// Returns (gather, compose).
    fn build(&self) -> (wgpu::RenderPipeline, wgpu::RenderPipeline) {
        let gather_constants = [("WATER_SCENE_REFRACTION", if self.refraction { 1.0 } else { 0.0 })];
        let pipeline = |composite: bool, (lazy, pl): &(super::pipeline_cache::LazyShaderModule, wgpu::PipelineLayout)| {
            let shader = lazy.get(&self.device);
            let blend = if composite {
                Some(wgpu::BlendState {
                    color: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::One,
                        dst_factor: wgpu::BlendFactor::One,
                        operation: wgpu::BlendOperation::Add,
                    },
                    alpha: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::Zero,
                        dst_factor: wgpu::BlendFactor::One,
                        operation: wgpu::BlendOperation::Add,
                    },
                })
            } else {
                None
            };
            self.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("diffuse exchange pipeline"),
                layout: Some(pl),
                vertex: wgpu::VertexState {
                    module: shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: shader,
                    entry_point: Some("fs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions {
                        constants: if composite { &[] } else { &gather_constants },
                        ..Default::default()
                    },
                    targets: &[Some(wgpu::ColorTargetState {
                        format: SCENE_FORMAT,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
                cache: self.cache.as_ref(),
            })
        };
        // Timed only with --render-telemetry (includes a deferred shader-module compile).
        (
            super::frame_pacer::time_pipeline("diffuse exchange gather", || pipeline(false, &self.gather)),
            super::frame_pacer::time_pipeline("diffuse exchange compose", || pipeline(true, &self.compose)),
        )
    }
}

/// Owned inputs of the planar resolve pipeline, so it can build on first use
/// or on the prewarm worker. Matches the composite pipeline built in `new`.
#[derive(Clone)]
struct PlanarBuild {
    device: wgpu::Device,
    shader: super::pipeline_cache::LazyShaderModule,
    layout: wgpu::PipelineLayout,
    cache: Option<wgpu::PipelineCache>,
}

impl PlanarBuild {
    fn new(
        device: &wgpu::Device,
        camera: &wgpu::BindGroupLayout,
        compose_layout: &wgpu::BindGroupLayout,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        // Compiles here unless --defer-shader-modules; then on first build (prewarm or draw).
        let shader = super::pipeline_cache::LazyShaderModule::new_owned(
            device,
            "diffuse exchange",
            crate::shader_sources::indirect_shader_source(true),
        );
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("diffuse layout"),
            bind_group_layouts: &[Some(camera), Some(compose_layout)],
            immediate_size: 0,
        });
        Self { device: device.clone(), shader, layout, cache: cache.cloned() }
    }

    fn build(&self) -> wgpu::RenderPipeline {
        let add = |src_factor| wgpu::BlendComponent {
            src_factor,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        super::frame_pacer::time_pipeline("diffuse exchange planar", || {
        let shader = self.shader.get(&self.device);
        self.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("diffuse exchange pipeline"),
            layout: Some(&self.layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some("fs_planar"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: SCENE_FORMAT,
                    blend: Some(wgpu::BlendState {
                        color: add(wgpu::BlendFactor::One),
                        alpha: add(wgpu::BlendFactor::Zero),
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: self.cache.as_ref(),
        })
        })
    }
}

impl IndirectLighting {
    pub fn new(
        device: &wgpu::Device,
        config: &wgpu::SurfaceConfiguration,
        camera: &wgpu::BindGroupLayout,
        depth: &wgpu::TextureView,
        scene: &wgpu::TextureView,
        optical: &wgpu::Buffer,
        lighting: &wgpu::Buffer,
        pipeline_cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let layout = |name| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(name),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Depth,
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding:4,visibility:wgpu::ShaderStages::FRAGMENT,
                        ty:wgpu::BindingType::Buffer {ty:wgpu::BufferBindingType::Storage {read_only:true},has_dynamic_offset:false,min_binding_size:None},count:None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding:5,visibility:wgpu::ShaderStages::FRAGMENT,
                        ty:wgpu::BindingType::Buffer {ty:wgpu::BufferBindingType::Uniform,has_dynamic_offset:false,min_binding_size:None},count:None,
                    },
                ],
            })
        };
        let gather_layout = layout("diffuse exchange inputs");
        let compose_layout = layout("diffuse resolve inputs");
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("diffuse bilinear"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let receiver = Self::texture(
            device,
            config.width,
            config.height,
            "diffuse material and ambient",
        );
        let field = Self::texture(
            device,
            config.width.div_ceil(2),
            config.height.div_ceil(2),
            "half resolution diffuse exchange",
        );
        let group = |layout: &wgpu::BindGroupLayout, input: &wgpu::TextureView| {
            Self::group(device, layout, depth, &receiver, &sampler, input, optical, lighting)
        };
        let gather_group = group(&gather_layout, scene);
        let compose_group = group(&compose_layout, &field);
        let refraction = std::env::var_os("VOXEL_WATER_SCENE_REFRACTION").as_deref()
            != Some(std::ffi::OsStr::new("0"));
        let exchange_build = ExchangeBuild::new(
            device, camera, &gather_layout, &compose_layout, refraction, pipeline_cache,
        );
        let exchange = std::sync::OnceLock::new();
        let lazy = lazy_indirect_pipelines();
        if lazy {
            // Both slots stay empty; the draw sites build them on first use.
            super::pipeline_cache::note_lazy_indirect_deferred();
            super::pipeline_cache::note_lazy_indirect_deferred();
        } else if enabled() {
            // Bounce lighting draws on the first frame: build now, as before.
            let _ = exchange.set(exchange_build.build());
        } else {
            let owned = exchange_build.clone();
            // Bounce lighting is off at boot, so the first frame never draws it.
            super::pipeline_cache::eager_tier(&exchange, EXCHANGE_LABEL, super::pipeline_cache::TIER_DEFERRED, move || owned.build());
        }
        let planar_build = PlanarBuild::new(device, camera, &compose_layout, pipeline_cache);
        let planar = std::sync::OnceLock::new();
        if !lazy {
            let owned = planar_build.clone();
            // Deferred tier: a late request still builds synchronously in `timed`.
            super::pipeline_cache::eager_tier(&planar, PLANAR_LABEL, super::pipeline_cache::TIER_DEFERRED, move || owned.build());
        }
        Self {
            receiver,
            field,
            gather_layout,
            compose_layout,
            gather_group,
            compose_group,
            exchange,
            exchange_build,
            planar,
            planar_build,
            sampler,
            optical:optical.clone(), lighting:lighting.clone(),
            cadence_frame: std::sync::atomic::AtomicU64::new(0),
            since_gather: std::sync::atomic::AtomicU32::new(0),
            field_valid: std::sync::atomic::AtomicBool::new(false),
            camera_still: std::sync::atomic::AtomicBool::new(false),
        }
    }
    fn texture(device: &wgpu::Device, w: u32, h: u32, label: &str) -> wgpu::TextureView {
        device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: w.max(1),
                    height: h.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: SCENE_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default())
    }
    fn group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        depth: &wgpu::TextureView,
        receiver: &wgpu::TextureView,
        sampler: &wgpu::Sampler,
        input: &wgpu::TextureView,
        optical: &wgpu::Buffer,
        lighting: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("diffuse inputs"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(receiver),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(input),
                },
                wgpu::BindGroupEntry {binding:4,resource:optical.as_entire_binding()},
                wgpu::BindGroupEntry {binding:5,resource:lighting.as_entire_binding()},
            ],
        })
    }
    pub fn resize(
        &mut self,
        device: &wgpu::Device,
        config: &wgpu::SurfaceConfiguration,
        depth: &wgpu::TextureView,
        scene: &wgpu::TextureView,
    ) {
        self.receiver = Self::texture(device, config.width, config.height, "diffuse receiver");
        self.field = Self::texture(
            device,
            config.width.div_ceil(2),
            config.height.div_ceil(2),
            "diffuse exchange",
        );
        self.field_valid.store(false, std::sync::atomic::Ordering::Relaxed);
        self.gather_group = Self::group(
            device,
            &self.gather_layout,
            depth,
            &self.receiver,
            &self.sampler,
            scene,
            &self.optical, &self.lighting,
        );
        self.compose_group = Self::group(
            device,
            &self.compose_layout,
            depth,
            &self.receiver,
            &self.sampler,
            &self.field,
            &self.optical, &self.lighting,
        );
    }
    pub(super) fn resolve_planar(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        camera: &wgpu::BindGroup,
        scene: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        reflection: &wgpu::TextureView,
    ) {
        let flag = pacer_skip_planar_diffuse();
        if flag {
            use std::sync::atomic::Ordering::Relaxed;
            PLANAR_REQUESTED.fetch_add(1, Relaxed);
            let (skip, forced) =
                planar_skip_capped(flag, super::frame_pacer::over_budget(), PLANAR_STREAK.load(Relaxed));
            if forced {
                PLANAR_FORCED.fetch_add(1, Relaxed);
            }
            note_planar_decision(skip);
            PENDING_PLANAR.store(if skip { 2 } else { 1 }, Relaxed);
            if skip {
                PLANAR_SKIPPED.fetch_add(1, Relaxed);
                return;
            }
        }
        let group = Self::group(device, &self.compose_layout, depth, &self.receiver, &self.sampler, reflection, &self.optical, &self.lighting);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("planar reflection resolve"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: scene, depth_slice: None, resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None, timestamp_writes: None, occlusion_query_set: None,
            multiview_mask: None,
        });
        let planar = self.planar.get_or_init(|| {
            let start = std::time::Instant::now();
            let built = super::pipeline_cache::timed(PLANAR_LABEL, true, || self.planar_build.build());
            if lazy_indirect_pipelines() {
                super::pipeline_cache::note_lazy_indirect_built(start.elapsed().as_secs_f64() * 1000.0);
            }
            built
        });
        pass.set_pipeline(planar);
        pass.set_bind_group(0, camera, &[]);
        pass.set_bind_group(1, &group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Drop the cached field after a camera cut or fast motion so the next
    /// `render` gathers even off-cadence. Read only with the cadence flag.
    pub(crate) fn invalidate_field(&self) {
        self.field_valid.store(false, std::sync::atomic::Ordering::Relaxed);
    }

    /// Record whether the camera stayed still this frame (stationary flag only).
    pub(crate) fn note_camera_still(&self, still: bool) {
        self.camera_still.store(still, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn render(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        camera: &wgpu::BindGroup,
        scene: &wgpu::TextureView,
        timing: Option<(&wgpu::QuerySet, u32, u32)>,
    ) {
        let (gather, compose) = self.exchange.get_or_init(|| {
            let start = std::time::Instant::now();
            let built = super::pipeline_cache::timed(EXCHANGE_LABEL, true, || self.exchange_build.build());
            if lazy_indirect_pipelines() {
                super::pipeline_cache::note_lazy_indirect_built(start.elapsed().as_secs_f64() * 1000.0);
            }
            built
        });
        // Default path gathers every frame. With the cadence flag, pressure
        // stretches the gather to every 2nd/3rd frame; compose reuses `field`.
        // With the stationary flag, a still camera over unchanged chunks reuses
        // `field` for up to `STATIONARY_MAX_STALE` frames first.
        let stationary = indirect_stationary_reuse();
        let stationary_skip = stationary && {
            use std::sync::atomic::Ordering::Relaxed;
            let dirty = CHUNKS_DIRTY.swap(false, Relaxed);
            let (valid, still, stale) =
                (self.field_valid.load(Relaxed), self.camera_still.load(Relaxed), self.since_gather.load(Relaxed));
            let lit = sun_moved() || tone_moved();
            let proj = projection_moved();
            let skip = stationary_decide(valid, still, dirty || lit || proj, stale);
            if !skip {
                note_stationary_gather_reason(valid, still, dirty, lit, proj);
            }
            skip
        };
        let run_gather = if stationary_skip {
            use std::sync::atomic::Ordering::Relaxed;
            let stale = self.since_gather.load(Relaxed).saturating_add(1);
            self.since_gather.store(stale, Relaxed);
            MAX_STALE_FRAMES.fetch_max(stale, Relaxed);
            STATIONARY_RUN_MAX_STALE.fetch_max(stale, Relaxed);
            GATHER_SKIPPED.fetch_add(1, Relaxed);
            STATIONARY_SKIPPED.fetch_add(1, Relaxed);
            LAST_GATHER_RAN.store(false, Relaxed);
            false
        } else if pacer_half_rate_diffuse_gather() {
            use std::sync::atomic::Ordering::Relaxed;
            // Parity flips every flagged frame; the pacer decides pressure.
            let odd = HALF_RATE_PARITY.fetch_xor(true, Relaxed);
            let (pressure, at_view) = super::frame_pacer::gpu_pressure_at_view_64();
            if pressure && at_view {
                HALF_RATE_PRESSURED.fetch_add(1, Relaxed);
            }
            let field_valid = self.field_valid.load(Relaxed);
            if half_rate_forced(odd, pressure, at_view, field_valid) {
                HALF_RATE_FORCED.fetch_add(1, Relaxed);
            }
            let skip = half_rate_skip(odd, pressure, at_view, field_valid);
            if skip {
                let stale = self.since_gather.load(Relaxed).saturating_add(1);
                self.since_gather.store(stale, Relaxed);
                MAX_STALE_FRAMES.fetch_max(stale, Relaxed);
                GATHER_SKIPPED.fetch_add(1, Relaxed);
                HALF_RATE_SKIPPED.fetch_add(1, Relaxed);
            } else {
                self.field_valid.store(true, Relaxed);
                self.since_gather.store(0, Relaxed);
                GATHER_RUN.fetch_add(1, Relaxed);
            }
            LAST_GATHER_RAN.store(!skip, Relaxed);
            !skip
        } else if adaptive_indirect_cadence() {
            use std::sync::atomic::Ordering::Relaxed;
            self.cadence_frame.fetch_add(1, Relaxed);
            let period = gather_period();
            if GATHER_PERIOD.swap(period as u32, Relaxed) != period as u32 {
                PERIOD_CHANGES.fetch_add(1, Relaxed);
            }
            if let Some(count) = PERIOD_FRAMES.get(period.saturating_sub(1) as usize) {
                count.fetch_add(1, Relaxed);
            }
            // Phase from the last gather, not a global frame modulo.
            let stale = self.since_gather.load(Relaxed);
            let (run, forced) = cadence_decide(stale, period, self.field_valid.load(Relaxed));
            if forced {
                GATHER_FORCED.fetch_add(1, Relaxed);
            }
            if run {
                self.field_valid.store(true, Relaxed);
                self.since_gather.store(0, Relaxed);
                GATHER_RUN.fetch_add(1, Relaxed);
            } else {
                let stale = stale.saturating_add(1);
                self.since_gather.store(stale, Relaxed);
                MAX_STALE_FRAMES.fetch_max(stale, Relaxed);
                GATHER_SKIPPED.fetch_add(1, Relaxed);
            }
            LAST_GATHER_RAN.store(run, Relaxed);
            run
        } else {
            // Every frame gathers here, so a later live switch-on starts fresh.
            if CADENCE_LIVE.load(std::sync::atomic::Ordering::Relaxed) != 0 {
                self.since_gather.store(0, std::sync::atomic::Ordering::Relaxed);
            }
            if stationary {
                use std::sync::atomic::Ordering::Relaxed;
                self.field_valid.store(true, Relaxed);
                self.since_gather.store(0, Relaxed);
                GATHER_RUN.fetch_add(1, Relaxed);
                LAST_GATHER_RAN.store(true, Relaxed);
            }
            true
        };
        if stationary && run_gather {
            note_sun_gathered();
        }
        for composite in [false, true] {
            if !composite && !run_gather {
                continue;
            }
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                multiview_mask: None,
                label: Some(if composite {
                    "diffuse resolve"
                } else {
                    "diffuse gather"
                }),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: if composite { scene } else { &self.field },
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: if composite {
                            wgpu::LoadOp::Load
                        } else {
                            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                        },
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: timing.map(|(query_set, start, end)| {
                    wgpu::RenderPassTimestampWrites {
                        query_set,
                        beginning_of_pass_write_index: if composite && run_gather { None } else { Some(start) },
                        end_of_pass_write_index: if composite { Some(end) } else { None },
                    }
                }),
                occlusion_query_set: None,
            });
            pass.set_pipeline(if composite { compose } else { gather });
            pass.set_bind_group(0, camera, &[]);
            pass.set_bind_group(
                1,
                if composite {
                    &self.compose_group
                } else {
                    &self.gather_group
                },
                &[],
            );
            pass.draw(0..3, 0..1);
        }
    }
}
