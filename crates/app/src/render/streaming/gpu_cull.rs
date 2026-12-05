//! GPU frustum cull for the main terrain multi-draw (ENG-REN-10 slice 1).
//!
//! `VOXEL_GPU_CULL=1` turns it on, `VOXEL_GPU_CULL=check` also reads back the
//! GPU visible count now and then and logs it beside the CPU path's count.
//! Unset (default) keeps the CPU frustum cull.
//!
//! With the switch on, the CPU draw list keeps its column reject and cave
//! occlusion but hands over the chunks that failed only the per-chunk frustum
//! sphere. Those are merged back into the list in the same depth order, all
//! arguments are written as usual, and a compute pass sets each draw's
//! `instance_count` to 0 or 1 with this frame's planes. Draw call structure
//! (page runs, rebinds) is unchanged; a culled draw is an empty draw.
mod layout;

use super::ChunkKey;
use super::indirect_draws::IndirectDraws;
use glam::{IVec3, Vec3, Vec4};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Off,
    On,
    Check,
}

fn env_mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("VOXEL_GPU_CULL").as_deref() {
        Ok("1") | Ok("on") => Mode::On,
        Ok("check") => Mode::Check,
        _ => Mode::Off,
    })
}

/// Live override from the engine `cull` op: 0 = none (env choice), 1 = off, 2 = on.
static LIVE: AtomicU8 = AtomicU8::new(0);

/// Live check-readback override: 0 = none (env choice), 1 = off, 2 = on.
static LIVE_CHECK: AtomicU8 = AtomicU8::new(0);

/// Live override first, then the env choice. Live "on" keeps check mode if the env asked for it;
/// the live check override picks check or plain on while the cull is on.
fn mode() -> Mode {
    let on = match LIVE.load(Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => env_mode() != Mode::Off,
    };
    let check = match LIVE_CHECK.load(Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => env_mode() == Mode::Check,
    };
    match (on, check) {
        (false, _) => Mode::Off,
        (true, true) => Mode::Check,
        (true, false) => Mode::On,
    }
}

/// Sets the live check-readback switch; `None` returns to the `VOXEL_GPU_CULL=check` choice.
pub fn set_live_check(on: Option<bool>) {
    LIVE_CHECK.store(match on { None => 0, Some(false) => 1, Some(true) => 2 }, Ordering::Relaxed);
}

/// The live check override, or `None` when the env choice applies.
pub fn live_check() -> Option<bool> {
    match LIVE_CHECK.load(Ordering::Relaxed) {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

/// Whether check readbacks run this frame (cull on and check chosen).
pub fn check_active() -> bool { enabled() && mode() == Mode::Check }

/// Sets the live switch; `None` returns to the `VOXEL_GPU_CULL` choice.
/// Drops the published frustum-rejected list so a stale one is never merged back.
pub fn set_live(on: Option<bool>) {
    LIVE.store(match on { None => 0, Some(false) => 1, Some(true) => 2 }, Ordering::Relaxed);
    if let Ok(mut published) = PUBLISHED.lock() {
        published.outside.clear();
    }
}

/// The live override, or `None` when the env choice applies.
pub fn live() -> Option<bool> {
    match LIVE.load(Ordering::Relaxed) {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

/// Whether `VOXEL_GPU_CULL` asked for the GPU cull at launch.
pub fn env_enabled() -> bool { env_mode() != Mode::Off }

/// Whether the cull compute buffers are allocated right now.
static RESIDENT: AtomicBool = AtomicBool::new(false);

/// Whether the cull compute buffers are allocated (freed again after a live switch-off).
pub fn buffers_resident() -> bool { RESIDENT.load(Ordering::Relaxed) }

/// Check-mode readbacks so far: [samples, mismatches against the CPU path].
static CHECK_COUNTS: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];

/// Check-mode readback counts: [samples, mismatches].
pub fn check_counts() -> [u32; 2] { [CHECK_COUNTS[0].load(Ordering::Relaxed), CHECK_COUNTS[1].load(Ordering::Relaxed)] }

/// Self-checks while the cull runs in plain on mode: [checks, false culls, fell back (0/1), culled at last check].
static SELF_CHECK: [AtomicU32; 4] = [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)];

/// Self-check counters: `[checks, false_culls, fell_back, culled_last]`.
pub fn check_counters() -> [u32; 4] { SELF_CHECK.each_ref().map(|a| a.load(Ordering::Relaxed)) }

/// Frames between self-check readbacks in plain on mode.
const SELF_CHECK_EVERY: u64 = 240;

/// Whether the record pass for `frame` copies the visible count back:
/// check mode every `CHECK_EVERY` frames, plain on mode every `SELF_CHECK_EVERY`.
fn readback_due(frame: u64) -> bool {
    match mode() {
        Mode::Check => frame % u64::from(CHECK_EVERY) == 0,
        Mode::On => frame % SELF_CHECK_EVERY == 0,
        Mode::Off => false,
    }
}

/// Last check-mode readback: [gpu visible chunks, frame, draws tested, cpu_path, cpu_retest];
/// slot 0 = u32::MAX means none yet.
static LAST_GPU_VISIBLE: [AtomicU32; 5] = [
    AtomicU32::new(u32::MAX), AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0),
];

/// GPU cull survivors from the latest check readback (no extra readback):
/// `[gpu_visible, frame, draws, cpu_path, cpu_retest]`, the CPU counts taken for that same frame.
pub fn last_gpu_survivors() -> Option<[u32; 5]> {
    let visible = LAST_GPU_VISIBLE[0].load(Ordering::Relaxed);
    (visible != u32::MAX).then(|| {
        [visible, LAST_GPU_VISIBLE[1].load(Ordering::Relaxed), LAST_GPU_VISIBLE[2].load(Ordering::Relaxed),
            LAST_GPU_VISIBLE[3].load(Ordering::Relaxed), LAST_GPU_VISIBLE[4].load(Ordering::Relaxed)]
    })
}

/// CPU-side triangles for the same check frame: [candidates, cpu_path, cpu_retest].
static LAST_CHECK_TRIANGLES: [AtomicU32; 3] = [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)];

/// `[candidate, cpu_path, cpu_retest]` triangles from the frame of the latest check readback.
pub fn last_check_triangles() -> [u32; 3] {
    [LAST_CHECK_TRIANGLES[0].load(Ordering::Relaxed), LAST_CHECK_TRIANGLES[1].load(Ordering::Relaxed),
        LAST_CHECK_TRIANGLES[2].load(Ordering::Relaxed)]
}

/// The GPU cull needs the multi-draw path; without it the CPU path runs.
pub fn enabled() -> bool {
    mode() != Mode::Off && super::indirect_draws::active()
}

/// `VOXEL_HIZ=1` requests the depth-pyramid occlusion test (not built yet; the
/// switch only exists so the later stage ships behind its own flag). Needs the GPU cull.
pub fn hiz_requested() -> bool {
    static HIZ: OnceLock<bool> = OnceLock::new();
    *HIZ.get_or_init(|| matches!(std::env::var("VOXEL_HIZ").as_deref(), Ok("1") | Ok("on")))
}

/// `--gpu-horizon-cull` (parsed once, default off): with the GPU cull on, run
/// the conservative sealed-slab azimuth horizon (`horizon_cull.rs`) on the
/// draw list and on the frustum candidates handed to the GPU, so occluded
/// distant chunks get no indirect draw slot. `--terrain-horizon-cull` is the
/// same switch under the name the terrain cost A/B uses.
pub fn horizon_flag() -> bool {
    static FLAG: OnceLock<bool> = OnceLock::new();
    *FLAG.get_or_init(|| std::env::args().skip(1).any(|a| a == "--gpu-horizon-cull" || a == "--terrain-horizon-cull"))
}

/// `--shadow-far-subsurface-cull` (parsed once, default off): shadow cascades
/// 1 and up skip chunks whose centre lies beyond `FAR_SUBSURFACE_MIN_M`
/// horizontally when their mesh is low relief or sits under their column's
/// surface chunk. Off keeps the shadow draw lists unchanged.
pub fn shadow_far_subsurface_cull() -> bool {
    match LIVE_FAR_SUBSURFACE.load(Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => shadow_far_subsurface_cull_flag(),
    }
}

/// The `--shadow-far-subsurface-cull` launch flag itself. Mesh height ranges
/// are recorded at upload only when it is set, so the live override can A/B
/// the cull in one session without losing them.
pub fn shadow_far_subsurface_cull_flag() -> bool {
    static FLAG: OnceLock<bool> = OnceLock::new();
    *FLAG.get_or_init(|| std::env::args().skip(1).any(|a| a == "--shadow-far-subsurface-cull"))
}

/// `--lazy-gpu-cull-pipelines` (parsed once, default off): the cull and
/// compaction compute pipelines, already built on their first dispatch, also
/// pass the session's disk pipeline cache. Off keeps `cache: None`.
pub fn lazy_gpu_cull_pipelines() -> bool {
    static FLAG: OnceLock<bool> = OnceLock::new();
    *FLAG.get_or_init(|| std::env::args().skip(1).any(|a| a == "--lazy-gpu-cull-pipelines"))
}

/// Pipeline cache for the cull/compaction builds: the shared disk cache with
/// `--lazy-gpu-cull-pipelines`, else none.
fn cull_pipeline_cache() -> Option<&'static wgpu::PipelineCache> {
    if lazy_gpu_cull_pipelines() { crate::render::pipeline_cache::shared_cache() } else { None }
}

/// Last cull / compaction pipeline build time in microseconds and the build
/// count, reported by the cull op so a cold and a warm disk-cache run compare
/// without `--render-telemetry`. Render-side timing only, never simulation.
static CULL_BUILD_US: AtomicU32 = AtomicU32::new(0);
static COMPACT_BUILD_US: AtomicU32 = AtomicU32::new(0);
static PIPELINE_BUILDS: AtomicU32 = AtomicU32::new(0);
/// Last cull / compaction shader-module parse time (microseconds); the build
/// ms above starts after the module exists, so first-use cost is both summed.
static CULL_MODULE_US: AtomicU32 = AtomicU32::new(0);
static COMPACT_MODULE_US: AtomicU32 = AtomicU32::new(0);

/// Times one cull/compaction shader-module creation into `slot`.
fn timed_cull_module(slot: &AtomicU32, device: &wgpu::Device, label: &'static str, source: String) -> wgpu::ShaderModule {
    let start = std::time::Instant::now();
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    slot.store(u32::try_from(start.elapsed().as_micros()).unwrap_or(u32::MAX), Ordering::Relaxed);
    module
}

/// Times one cull/compaction pipeline build into `slot`.
fn timed_cull_build<T>(slot: &AtomicU32, create: impl FnOnce() -> T) -> T {
    let start = std::time::Instant::now();
    let out = create();
    let us = u32::try_from(start.elapsed().as_micros()).unwrap_or(u32::MAX);
    slot.store(us, Ordering::Relaxed);
    PIPELINE_BUILDS.fetch_add(1, Ordering::Relaxed);
    // A lazy build after the first-frame cache save would otherwise never reach
    // disk, so the next launch would compile it cold again (flag-gated).
    if lazy_gpu_cull_pipelines() && crate::render::pipeline_cache::save_shared_after_first_frame() {
        CACHE_SAVES.fetch_add(1, Ordering::Relaxed);
    }
    out
}

/// Disk-cache writes started after a lazy cull/compaction build.
static CACHE_SAVES: AtomicU32 = AtomicU32::new(0);

/// Live far-subsurface shadow cull override: 0 = launch flag, 1 = off, 2 = on.
static LIVE_FAR_SUBSURFACE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Sets the live override; `None` returns to the launch flag.
pub fn set_shadow_far_subsurface_live(on: Option<bool>) {
    LIVE_FAR_SUBSURFACE.store(match on { None => 0, Some(false) => 1, Some(true) => 2 }, Ordering::Relaxed);
}

/// The live override, or `None` when the launch flag applies.
pub fn shadow_far_subsurface_live() -> Option<bool> {
    match LIVE_FAR_SUBSURFACE.load(Ordering::Relaxed) {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

/// Mesh uploads that recorded a height range for the far-subsurface cull.
static FAR_SUBSURFACE_RANGES_RECORDED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Whether uploads record mesh height ranges: the launch flag, or the live
/// override switched on. Both off (default) keeps uploads unchanged.
pub fn shadow_far_subsurface_ranges_wanted() -> bool {
    shadow_far_subsurface_cull_flag() || shadow_far_subsurface_live() == Some(true)
}

/// Counts one upload that recorded a height range.
pub fn note_far_subsurface_range_recorded() {
    FAR_SUBSURFACE_RANGES_RECORDED.fetch_add(1, Ordering::Relaxed);
}

/// Uploads that recorded a height range since launch (not reset by `shadow_stats`).
pub fn far_subsurface_ranges_recorded() -> u64 {
    FAR_SUBSURFACE_RANGES_RECORDED.load(Ordering::Relaxed)
}

/// View distance (chunks) the far-subsurface acceptance A/B samples at.
pub const FAR_SUBSURFACE_ACCEPT_VIEW: i32 = 64;
/// Smoothed shadow-stage GPU ms (f32 bits) and samples by cull off / on, view 64 only.
static FAR_SUBSURFACE_MS_V64: [std::sync::atomic::AtomicU32; 2] =
    [const { std::sync::atomic::AtomicU32::new(0) }; 2];
static FAR_SUBSURFACE_SAMPLES_V64: [std::sync::atomic::AtomicU64; 2] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 2];
/// Far-ring chunks skipped / tested while view distance is 64 (cull on only).
static FAR_SUBSURFACE_SKIPPED_V64: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static FAR_SUBSURFACE_TESTED_V64: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn at_accept_view() -> bool {
    crate::render::render_distance_settings().view_distance_chunks == FAR_SUBSURFACE_ACCEPT_VIEW
}

/// Folds one filtered shadow-stage GPU sample into the cull off/on side, view 64 only.
pub(crate) fn record_far_subsurface_shadow_ms(ms: f32) {
    if !ms.is_finite() || ms <= 0.0 || ms > 1000.0 || !at_accept_view() {
        return;
    }
    let side = usize::from(shadow_far_subsurface_cull());
    let (Some(slot), Some(count)) = (FAR_SUBSURFACE_MS_V64.get(side), FAR_SUBSURFACE_SAMPLES_V64.get(side)) else {
        return;
    };
    let prev = f32::from_bits(slot.load(Ordering::Relaxed));
    let next = if prev <= 0.0 { ms } else { prev + (ms - prev) * 0.1 };
    slot.store(next.to_bits(), Ordering::Relaxed);
    count.fetch_add(1, Ordering::Relaxed);
}

/// Adds one shadow layer's far-ring skipped/tested counts, view 64 only.
pub(crate) fn note_far_subsurface_layer_v64(skipped: u64, tested: u64) {
    if (skipped | tested) == 0 || !at_accept_view() {
        return;
    }
    FAR_SUBSURFACE_SKIPPED_V64.fetch_add(skipped, Ordering::Relaxed);
    FAR_SUBSURFACE_TESTED_V64.fetch_add(tested, Ordering::Relaxed);
}

/// View-64 acceptance report: shadow ms off/on, saved ms, far-ring skips.
pub(crate) fn far_subsurface_view64_report() -> serde_json::Value {
    let read = |i: usize| (
        FAR_SUBSURFACE_MS_V64.get(i).map_or(0.0, |s| f32::from_bits(s.load(Ordering::Relaxed))),
        FAR_SUBSURFACE_SAMPLES_V64.get(i).map_or(0, |c| c.load(Ordering::Relaxed)),
    );
    let round = |v: f32| (f64::from(v) * 1000.0).round() / 1000.0;
    let ((off_ms, off_n), (on_ms, on_n)) = (read(0), read(1));
    let saved = if off_n > 0 && on_n > 0 { serde_json::json!(round(off_ms - on_ms)) } else { serde_json::Value::Null };
    serde_json::json!({
        "accept_view_chunks": FAR_SUBSURFACE_ACCEPT_VIEW,
        "view_distance_chunks": crate::render::render_distance_settings().view_distance_chunks,
        "off": {"shadow_gpu_ms": round(off_ms), "samples": off_n},
        "on": {"shadow_gpu_ms": round(on_ms), "samples": on_n},
        "saved_ms": saved,
        "chunks_skipped": FAR_SUBSURFACE_SKIPPED_V64.load(Ordering::Relaxed),
        "far_tested": FAR_SUBSURFACE_TESTED_V64.load(Ordering::Relaxed),
    })
}

/// Clears the view-64 A/B (shadow_stats reset).
pub(crate) fn reset_far_subsurface_view64() {
    for s in &FAR_SUBSURFACE_MS_V64 { s.store(0, Ordering::Relaxed); }
    for c in &FAR_SUBSURFACE_SAMPLES_V64 { c.store(0, Ordering::Relaxed); }
    FAR_SUBSURFACE_SKIPPED_V64.store(0, Ordering::Relaxed);
    FAR_SUBSURFACE_TESTED_V64.store(0, Ordering::Relaxed);
}

/// Shadow casters nearer than this (metres, horizontal) are never touched.
pub const FAR_SUBSURFACE_MIN_M: f32 = 64.0;
/// Meshes with a vertical span under this (metres) count as low relief.
pub const FAR_LOW_RELIEF_SPAN_M: f32 = 2.0;

/// Far-ring shadow caster test. `dist_sq_m` is the squared horizontal
/// distance; `span_m` the mesh's vertical extent; `top_m` its highest vertex
/// and `horizon_m` the lowest vertex of the column's highest non-empty chunk
/// (`None` when this chunk is that surface chunk). All in the same frame.
pub fn far_subsurface_culled(dist_sq_m: f32, span_m: f32, top_m: f32, horizon_m: Option<f32>) -> bool {
    far_subsurface_cull_reason(dist_sq_m, span_m, top_m, horizon_m).is_some()
}

/// Why a far-ring shadow caster is culled: low relief wins over below-horizon
/// when both hold. `None` keeps the caster.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FarCullReason {
    LowRelief,
    BelowHorizon,
}

/// Same test as `far_subsurface_culled`, returning which rule fired.
pub fn far_subsurface_cull_reason(
    dist_sq_m: f32,
    span_m: f32,
    top_m: f32,
    horizon_m: Option<f32>,
) -> Option<FarCullReason> {
    if !(dist_sq_m > FAR_SUBSURFACE_MIN_M * FAR_SUBSURFACE_MIN_M) {
        return None;
    }
    if span_m < FAR_LOW_RELIEF_SPAN_M {
        Some(FarCullReason::LowRelief)
    } else if horizon_m.is_some_and(|h| top_m < h) {
        Some(FarCullReason::BelowHorizon)
    } else {
        None
    }
}

/// Live `--gpu-horizon-cull` override: 0 = launch flag, 1 = off, 2 = on.
static LIVE_HORIZON: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Sets the live horizon override; `None` returns to the `--gpu-horizon-cull` choice.
pub fn set_horizon_live(on: Option<bool>) {
    LIVE_HORIZON.store(match on { None => 0, Some(false) => 1, Some(true) => 2 }, Ordering::Relaxed);
}

/// The live horizon override, or `None` when the launch flag applies.
pub fn horizon_live() -> Option<bool> {
    match LIVE_HORIZON.load(Ordering::Relaxed) {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

/// The live override (else the launch flag) applies only while the GPU cull itself runs.
pub fn horizon_active() -> bool { horizon_live().unwrap_or_else(horizon_flag) && enabled() }

/// Chunks nearer than this (metres, horizontal) are never hidden by the CPU far horizon.
pub const TERRAIN_HORIZON_MIN_M: f32 = 64.0;

/// Far-only horizon pass: only columns within this many metres (horizontal) act
/// as occluders, bounding the per-build column scan at view 64.
pub const TERRAIN_HORIZON_OCCLUDER_MAX_M: f32 = 192.0;

/// `--terrain-horizon-cull` alone, parsed once (`--gpu-horizon-cull` keeps its GPU-only meaning).
fn terrain_horizon_flag() -> bool {
    static FLAG: OnceLock<bool> = OnceLock::new();
    *FLAG.get_or_init(|| std::env::args().skip(1).any(|a| a == "--terrain-horizon-cull"))
}

/// `--terrain-horizon-cull` (or the shared live override) runs the horizon pass on the
/// CPU draw list for chunks beyond `TERRAIN_HORIZON_MIN_M`, so they get neither a draw
/// nor a depth-prepass entry. With the GPU cull on it also drops far GPU candidates,
/// unless the full `--gpu-horizon-cull` pass already runs. Default off.
pub fn terrain_horizon_active() -> bool {
    horizon_live().unwrap_or_else(terrain_horizon_flag) && !horizon_active()
}

/// Far-only horizon pass running beside the GPU cull (diagnostics only).
pub fn terrain_horizon_with_gpu_cull() -> bool { terrain_horizon_active() && enabled() }

/// Last draw list build of the horizon pass: chunks tested, indices of the hidden
/// chunks (draw + prepass work saved), and builds counted (diagnostics only).
static TERRAIN_HORIZON_STATS: [std::sync::atomic::AtomicU64; 3] = [const { std::sync::atomic::AtomicU64::new(0) }; 3];

/// Overwrites the tested/hidden-index counts once per draw list build.
pub(super) fn record_terrain_horizon(tested: usize, hidden_indices: u64) {
    TERRAIN_HORIZON_STATS[0].store(u64::try_from(tested).unwrap_or(u64::MAX), Ordering::Relaxed);
    TERRAIN_HORIZON_STATS[1].store(hidden_indices, Ordering::Relaxed);
    TERRAIN_HORIZON_STATS[2].fetch_add(1, Ordering::Relaxed);
}

/// `[tested, hidden_indices, builds]` from the last horizon draw list build.
pub fn terrain_horizon_stats() -> [u64; 3] {
    TERRAIN_HORIZON_STATS.each_ref().map(|a| a.load(Ordering::Relaxed))
}

/// Logs the features this design would use once, at device creation.
pub fn log_adapter(adapter: &wgpu::Adapter) {
    let info = adapter.get_info();
    if hiz_requested() {
        println!("[gpu-cull] VOXEL_HIZ requested: depth pyramid not implemented, frustum cull only");
    }
    let features = adapter.features();
    println!(
        "[gpu-cull] adapter=\"{}\" type={:?} backend={:?} multi_draw_indirect_count={} indirect_first_instance={} indirect_execution={}",
        info.name,
        info.device_type,
        info.backend,
        features.contains(wgpu::Features::MULTI_DRAW_INDIRECT_COUNT),
        features.contains(wgpu::Features::INDIRECT_FIRST_INSTANCE),
        adapter.get_downlevel_capabilities().flags.contains(wgpu::DownlevelFlags::INDIRECT_EXECUTION),
    );
}

/// Draw list order: depth, then coordinate (same as visibility.rs).
fn order(a: &(f32, ChunkKey), b: &(f32, ChunkKey)) -> std::cmp::Ordering {
    a.0.total_cmp(&b.0)
        .then_with(|| (a.1.coord.x, a.1.coord.y, a.1.coord.z).cmp(&(b.1.coord.x, b.1.coord.y, b.1.coord.z)))
}

/// Planes and frustum-rejected chunks from the last draw list build.
struct Published {
    planes: [Vec4; 5],
    forward: Vec3,
    outside: Vec<(f32, ChunkKey)>,
}

static PUBLISHED: Mutex<Published> = Mutex::new(Published {
    planes: [Vec4::ZERO; 5],
    forward: Vec3::ZERO,
    outside: Vec::new(),
});

/// Last draw list build: chunks tested, frustum-rejected, horizon-hidden, drawn.
static COUNTS: [AtomicU32; 4] = [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)];

/// Overwrites the counters once per draw list build (read-only diagnostics).
pub(super) fn record_frame(tested: usize, outside: usize, horizon_hidden: usize, drawn: usize) {
    for (slot, n) in COUNTS.iter().zip([tested, outside, horizon_hidden, drawn]) {
        slot.store(u32::try_from(n).unwrap_or(u32::MAX), Ordering::Relaxed);
    }
}

/// Last draw list build per tier: full chunks, full triangles, coarse chunks, coarse triangles.
static TIERS: [AtomicU32; 4] = [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)];

/// Overwrites the per-tier counters once per draw list build (read-only diagnostics).
pub(super) fn record_tiers(counts: [u64; 4]) {
    for (slot, n) in TIERS.iter().zip(counts) {
        slot.store(u32::try_from(n).unwrap_or(u32::MAX), Ordering::Relaxed);
    }
}

/// Last prepared horizon backdrop: upload pages, triangles.
static HORIZON_TIER: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];

/// Overwrites the horizon tier counters once per backdrop build (read-only diagnostics).
pub(crate) fn record_horizon_tier(pages: usize, triangles: usize) {
    for (slot, n) in HORIZON_TIER.iter().zip([pages, triangles]) {
        slot.store(u32::try_from(n).unwrap_or(u32::MAX), Ordering::Relaxed);
    }
}

/// `[pages, triangles]` from the last prepared horizon backdrop.
pub fn last_horizon_tier() -> [u32; 2] {
    HORIZON_TIER.each_ref().map(|c| c.load(Ordering::Relaxed))
}

/// `[full_chunks, full_triangles, coarse_chunks, coarse_triangles]` from the last draw list build.
pub fn last_frame_tiers() -> [u32; 4] {
    TIERS.each_ref().map(|c| c.load(Ordering::Relaxed))
}

/// Last draw list build per CPU stage, `[chunks, triangles]` pairs for:
/// resident, after column reject, after frustum, after cave occlusion,
/// after horizon cull, submitted (draw list plus GPU-cull candidates).
pub(super) const STAGE_COUNT: usize = 6;
static STAGES: [[AtomicU64; 2]; STAGE_COUNT] = [const { [AtomicU64::new(0), AtomicU64::new(0)] }; STAGE_COUNT];

/// Overwrites the per-stage survivor counters once per draw list build (read-only diagnostics).
pub(super) fn record_stages(stages: &[[u64; 2]; STAGE_COUNT]) {
    for (slot, pair) in STAGES.iter().zip(stages) {
        slot[0].store(pair[0], Ordering::Relaxed);
        slot[1].store(pair[1], Ordering::Relaxed);
    }
}

/// Per-stage `[chunks, triangles]` from the last draw list build.
pub fn last_stages() -> [[u64; 2]; STAGE_COUNT] {
    STAGES.each_ref().map(|s| [s[0].load(Ordering::Relaxed), s[1].load(Ordering::Relaxed)])
}

/// `[reused, dispatched]` cull frames and the last cull record CPU time in µs
/// (`--gpu-cull-reuse-clean` telemetry; dispatched counts on every cull frame).
static REUSE: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
static RECORD_US: AtomicU32 = AtomicU32::new(0);
/// Last record CPU time in µs split by path: `[reused frame, dispatched frame]`,
/// so the stage time drop of a reused frame reads against a full cull frame.
static RECORD_SPLIT_US: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
/// Summed record CPU time in µs per path `[reused, dispatched]`, so the report
/// can give per-path means beside the `REUSE` frame counts (flag-gated).
static RECORD_SUM_US: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// Stores the record time of one cull frame in the shared and per-path slots.
fn store_record_us(start: std::time::Instant, reused: bool) {
    let us = u32::try_from(start.elapsed().as_micros()).unwrap_or(u32::MAX);
    RECORD_US.store(us, Ordering::Relaxed);
    RECORD_SPLIT_US[usize::from(!reused)].store(us, Ordering::Relaxed);
    RECORD_SUM_US[usize::from(!reused)].fetch_add(u64::from(us), Ordering::Relaxed);
}

/// `{reused_us, dispatched_us, saved_us}`: mean record µs per path and the
/// estimated CPU µs the reused frames saved against the dispatched mean.
fn record_mean_report(reused: u64, dispatched: u64) -> serde_json::Value {
    let mean = |slot: usize, frames: u64| RECORD_SUM_US[slot].load(Ordering::Relaxed).checked_div(frames);
    let (r, d) = (mean(0, reused), mean(1, dispatched));
    let saved = match (r, d) {
        (Some(r), Some(d)) => Some(d.saturating_sub(r).saturating_mul(reused)),
        _ => None,
    };
    serde_json::json!({"reused_us":r,"dispatched_us":d,"saved_us":saved})
}

/// Why a `--gpu-cull-reuse-clean` frame dispatched instead of reusing, first
/// blocking cause in check order (read-only telemetry, flag-gated).
#[derive(Clone, Copy)]
enum MissReason {
    First = 0,
    Args = 1,
    Spheres = 2,
    Bind = 3,
    Params = 4,
    Planes = 5,
}
static REUSE_MISS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];
/// On reused cull frames: `[compact output reused, compact re-dispatched]`
/// (run bases or compact buffers changed while the cull result stood).
static COMPACT_REUSE: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
/// On `Planes` misses: `[last delta, smallest delta, near misses (< 10x eps)]`,
/// deltas in millionths, so the owner can judge whether the epsilon is too tight.
static PLANE_MISS_DELTA: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(u64::MAX), AtomicU64::new(0)];

/// Default largest frustum plane component change that still counts as the same view.
const REUSE_PLANE_EPS: f32 = 1e-4;

/// Plane epsilon for `--gpu-cull-reuse-clean`: `--gpu-cull-reuse-eps-micro=N`
/// (millionths, 1..=100000) overrides the 1e-4 default so the owner can tune it
/// from the `plane_miss` report without a rebuild. Parsed once; absent or
/// invalid keeps the default.
fn reuse_plane_eps() -> f32 {
    static EPS: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *EPS.get_or_init(|| {
        std::env::args()
            .find_map(|arg| arg.strip_prefix("--gpu-cull-reuse-eps-micro=").and_then(|v| v.parse::<u32>().ok()))
            .filter(|v| (1..=100_000).contains(v))
            .map_or(REUSE_PLANE_EPS, |v| v as f32 * 1e-6)
    })
}

/// `[current reuse streak, longest streak, forced re-dispatches]` for
/// `--gpu-cull-reuse-clean` (flag-gated telemetry).
static REUSE_STREAK: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// GPU work a reused frame did not issue: `[cull workgroups, upload bytes]`
/// (params and visible-count writes), summed over all reused frames so the
/// owner can set it beside the view-64 stage time (flag-gated telemetry).
static REUSE_SAVED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Adds one reused frame's skipped cull dispatch and uploads to `REUSE_SAVED`.
fn note_reuse_saved(draws: usize) {
    let groups = u64::try_from(draws).unwrap_or(u64::MAX).div_ceil(u64::from(layout::WORKGROUP));
    REUSE_SAVED[0].fetch_add(groups, Ordering::Relaxed);
    REUSE_SAVED[1].fetch_add(u64::from(layout::PARAMS_BYTES) + 4, Ordering::Relaxed);
}

/// `--gpu-cull-reuse-max-streak=N` (1..=100000) forces a full cull dispatch after
/// N consecutive reused frames, bounding how long one cull result can stand.
/// Absent or invalid is 0: no cap (the old unbounded reuse). Parsed once.
fn reuse_max_streak() -> u64 {
    static MAX: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MAX.get_or_init(|| {
        std::env::args()
            .find_map(|arg| arg.strip_prefix("--gpu-cull-reuse-max-streak=").and_then(|v| v.parse::<u64>().ok()))
            .filter(|v| (1..=100_000).contains(v))
            .unwrap_or(0)
    })
}

/// True when the streak cap says this otherwise reusable frame must dispatch.
fn streak_forces_dispatch() -> bool {
    let cap = reuse_max_streak();
    cap != 0 && REUSE_STREAK[0].load(Ordering::Relaxed) >= cap
}

/// Largest component change between two plane sets.
fn plane_delta(a: &[Vec4; 5], b: &[Vec4; 5]) -> f32 {
    a.iter().zip(b).map(|(x, y)| (*x - *y).abs().max_element()).fold(0.0, f32::max)
}

/// Records the plane delta of one `Planes` miss (flag-gated telemetry).
fn note_plane_miss(delta: f32) {
    let micro = if delta.is_finite() { (f64::from(delta) * 1e6).min(u64::MAX as f64) as u64 } else { u64::MAX };
    PLANE_MISS_DELTA[0].store(micro, Ordering::Relaxed);
    PLANE_MISS_DELTA[1].fetch_min(micro, Ordering::Relaxed);
    if delta < reuse_plane_eps() * 10.0 {
        PLANE_MISS_DELTA[2].fetch_add(1, Ordering::Relaxed);
    }
}

/// True when the cull result of `last` still holds for `now`: same non-plane
/// parameters, same chunk spheres and arguments (`clean`), planes within the epsilon.
fn reuse_allowed(last: Option<&([Vec4; 5], Vec<u8>)>, planes: &[Vec4; 5], params_tail: &[u8], clean: bool) -> bool {
    let Some((last_planes, last_tail)) = last else { return false };
    clean
        && last_tail.as_slice() == params_tail
        && last_planes.iter().zip(planes).all(|(a, b)| (*a - *b).abs().max_element() < reuse_plane_eps())
}

/// `{flag, reused, dispatched, record_us, reused_us, dispatched_us, reuse_permille}`
/// for the `culling` inspect section.
pub fn reuse_report() -> serde_json::Value {
    let (reused, dispatched) = (REUSE[0].load(Ordering::Relaxed), REUSE[1].load(Ordering::Relaxed));
    let total = reused.saturating_add(dispatched);
    let permille = if total == 0 { 0 } else { reused.saturating_mul(1000) / total };
    serde_json::json!({"flag":crate::render::indirect::gpu_cull_reuse_clean(),
        "reused":reused,"dispatched":dispatched,
        "record_us":RECORD_US.load(Ordering::Relaxed),
        "reused_us":RECORD_SPLIT_US[0].load(Ordering::Relaxed),
        "dispatched_us":RECORD_SPLIT_US[1].load(Ordering::Relaxed),
        "reuse_permille":permille,
        "mean":record_mean_report(reused, dispatched),
        "miss":{"first":miss(MissReason::First),"args":miss(MissReason::Args),
            "spheres":miss(MissReason::Spheres),"bind":miss(MissReason::Bind),
            "params":miss(MissReason::Params),"planes":miss(MissReason::Planes)},
        "compact":{"reused":COMPACT_REUSE[0].load(Ordering::Relaxed),
            "redispatched":COMPACT_REUSE[1].load(Ordering::Relaxed)},
        "plane_miss":{"eps_micro":(reuse_plane_eps() * 1e6).round() as u64,
            "eps_source":if reuse_plane_eps() == REUSE_PLANE_EPS { "default" } else { "flag" },
            "last_delta_micro":PLANE_MISS_DELTA[0].load(Ordering::Relaxed),
            "min_delta_micro":match PLANE_MISS_DELTA[1].load(Ordering::Relaxed) { u64::MAX => None, v => Some(v) },
            "near":PLANE_MISS_DELTA[2].load(Ordering::Relaxed)},
        "streak":{"cap":reuse_max_streak(),"current":REUSE_STREAK[0].load(Ordering::Relaxed),
            "longest":REUSE_STREAK[1].load(Ordering::Relaxed),
            "forced":REUSE_STREAK[2].load(Ordering::Relaxed)},
        "saved":{"cull_workgroups":REUSE_SAVED[0].load(Ordering::Relaxed),
            "upload_bytes":REUSE_SAVED[1].load(Ordering::Relaxed)}})
}

fn miss(reason: MissReason) -> u64 {
    REUSE_MISS[reason as usize].load(Ordering::Relaxed)
}

/// `[tested, outside, horizon_hidden, drawn]` from the last draw list build.
pub fn last_frame() -> [u32; 4] {
    COUNTS.each_ref().map(|c| c.load(Ordering::Relaxed))
}

/// Called by the draw list build. `outside` is swapped out, so the caller
/// gets the previous buffer back to reuse.
pub(super) fn publish(planes: &[Vec4; 6], forward: Vec3, outside: &mut Vec<(f32, ChunkKey)>) {
    outside.sort_unstable_by(order);
    let Ok(mut published) = PUBLISHED.lock() else { return };
    published.planes.copy_from_slice(&planes[..5]);
    published.forward = forward;
    std::mem::swap(&mut published.outside, outside);
    outside.clear();
}

/// Marks "no live override": the startup flag value applies.
const NO_LIVE_PX: u32 = u32::MAX;

/// Live screen-size threshold bits (f32) set by the engine `cull` op, or `NO_LIVE_PX`.
static MIN_PROJ_PX_BITS: AtomicU32 = AtomicU32::new(NO_LIVE_PX);

fn sanitize_px(px: Option<f32>) -> f32 { px.filter(|v| v.is_finite() && *v > 0.0).unwrap_or(0.0) }

/// Preference `terrain_min_proj_px` bits (f32); 0 (default) = off.
static PREF_PX_BITS: AtomicU32 = AtomicU32::new(0);

/// Saved preference threshold (px); 0 when off.
pub fn min_proj_px_pref() -> f32 { f32::from_bits(PREF_PX_BITS.load(Ordering::Relaxed)) }

/// Sets the saved preference; non-finite or non-positive turns it off.
pub fn set_min_proj_px_pref(px: f32) { PREF_PX_BITS.store(sanitize_px(Some(px)).to_bits(), Ordering::Relaxed); }

/// Startup default from `--terrain-min-proj-px=<px>` or its alias
/// `--gpu-cull-min-px=<px>` (parsed once); the saved
/// preference when the flag is absent or invalid (0 = off by default).
fn cli_min_proj_px() -> f32 {
    let cli = cli_radius_px();
    if cli > 0.0 {
        cli
    } else if diameter_flag_active() {
        // The shader compares the projected radius; half the diameter threshold is the same test.
        cli_min_diameter_px() * 0.5
    } else {
        min_proj_px_pref()
    }
}

/// Radius threshold from `--terrain-min-proj-px` / `--gpu-cull-min-px` (parsed once; 0 = absent).
fn cli_radius_px() -> f32 {
    static CLI: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *CLI.get_or_init(|| {
        sanitize_px(std::env::args().skip(1).find_map(|a| {
            a.strip_prefix("--terrain-min-proj-px=")
                .or_else(|| a.strip_prefix("--gpu-cull-min-px="))
                .and_then(|v| v.parse::<f32>().ok())
        }))
    })
}

/// Projected bounding-sphere diameter threshold (px) from `--terrain-cull-min-px=<px>`
/// (parsed once; default 0 = off, suggested test value 2). `--far-chunk-min-px=<px>`
/// gives the projected radius instead (same 64 m near floor), stored as twice that.
pub fn cli_min_diameter_px() -> f32 {
    static CLI: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *CLI.get_or_init(|| {
        sanitize_px(std::env::args().skip(1).find_map(|a| {
            a.strip_prefix("--terrain-cull-min-px=")
                .and_then(|v| v.parse::<f32>().ok())
                .or_else(|| a.strip_prefix("--far-chunk-min-px=").and_then(|v| v.parse::<f32>().ok()).map(|r| r * 2.0))
        }))
    })
}

/// True when `--terrain-cull-min-px` supplies the threshold: no live override, no
/// radius flag. The preference and adaptive governor yield to it.
pub fn diameter_flag_active() -> bool {
    !min_proj_px_live() && cli_radius_px() <= 0.0 && cli_min_diameter_px() > 0.0
}

/// True when the threshold comes from the engine `cull` op rather than the startup flag.
pub fn min_proj_px_live() -> bool { MIN_PROJ_PX_BITS.load(Ordering::Relaxed) != NO_LIVE_PX }

/// Chunks beyond `SCREEN_CULL_CHUNKS` whose bounding sphere projects to a radius
/// below this many pixels are culled. 0 (default) = off.
pub fn min_proj_px() -> f32 {
    match MIN_PROJ_PX_BITS.load(Ordering::Relaxed) {
        NO_LIVE_PX => match cli_min_proj_px() {
            cli if cli > 0.0 => cli,
            _ => match crate::render::frame_pacer::adaptive_terrain_cull_px() {
                px if px > 0.0 => px,
                _ if crate::render::frame_pacer::pacer_far_subpixel_cull_active() => PACER_FAR_SUBPIXEL_PX,
                _ if far_subpixel_switch() => FAR_SUBPIXEL_PX,
                _ => 0.0,
            },
        },
        bits => f32::from_bits(bits),
    }
}

/// Radius threshold (px) the `gpu_cull_far_subpixel` world switch applies beyond 64 m.
const FAR_SUBPIXEL_PX: f32 = 1.25;

/// The default-off `gpu_cull_far_subpixel` switch of the open world (read each frame).
fn far_subpixel_switch() -> bool {
    // An unpublished mask reads as all-on; only a loaded world's mask counts.
    crate::world::systems::published_some_off()
        && crate::world::systems::def("gpu_cull_far_subpixel").is_some()
        && crate::world::systems::Systems::active().enabled("gpu_cull_far_subpixel")
}

/// Radius threshold (px; 2.5 px diameter) `--pacer-far-subpixel-cull` applies beyond 64 m.
const PACER_FAR_SUBPIXEL_PX: f32 = 1.25;

/// True when `--pacer-far-subpixel-cull` under backpressure supplies the threshold
/// (no live, startup, preference or adaptive value set).
pub fn pacer_far_subpixel_active() -> bool {
    !min_proj_px_live()
        && cli_min_proj_px() <= 0.0
        && crate::render::frame_pacer::adaptive_terrain_cull_px() <= 0.0
        && crate::render::frame_pacer::pacer_far_subpixel_cull_active()
}

/// Cull dispatches recorded with `--pacer-far-subpixel-cull` supplying the
/// threshold, and the far chunks those dispatches dropped (saturating totals).
static PACER_FAR_DISPATCHES: AtomicU32 = AtomicU32::new(0);
static PACER_FAR_CULLED_TOTAL: AtomicU32 = AtomicU32::new(0);

fn note_pacer_far_cull(culled: usize) {
    let add = u32::try_from(culled).unwrap_or(u32::MAX);
    let _ = PACER_FAR_DISPATCHES.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| Some(v.saturating_add(1)));
    let _ = PACER_FAR_CULLED_TOTAL.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| Some(v.saturating_add(add)));
}

/// `(dispatches, culled_chunks)` totals while the pacer far cull was active.
pub fn pacer_far_cull_totals() -> (u32, u32) {
    (PACER_FAR_DISPATCHES.load(Ordering::Relaxed), PACER_FAR_CULLED_TOTAL.load(Ordering::Relaxed))
}

/// True when the `gpu_cull_far_subpixel` switch supplies the threshold (no live,
/// startup, preference or adaptive value set).
pub fn far_subpixel_cull_active() -> bool {
    !min_proj_px_live()
        && cli_min_proj_px() <= 0.0
        && crate::render::frame_pacer::adaptive_terrain_cull_px() <= 0.0
        && far_subpixel_switch()
}

/// True when the `--adaptive-terrain-cull` governor supplies the threshold (no
/// live, startup or preference value set).
pub fn adaptive_cull_active() -> bool {
    !min_proj_px_live() && cli_min_proj_px() <= 0.0 && crate::render::frame_pacer::adaptive_terrain_cull_px() > 0.0
}

/// Near radius (m) the adaptive governor leaves unculled.
const ADAPTIVE_NEAR_M: f32 = 64.0;

/// Adaptive governor state for the terrain cost report.
pub fn adaptive_cull_report() -> serde_json::Value {
    serde_json::json!({
        "enabled": crate::render::frame_pacer::adaptive_terrain_cull_enabled(),
        "active": adaptive_cull_active(),
        "px": crate::render::frame_pacer::adaptive_terrain_cull_px(),
        "near_m": ADAPTIVE_NEAR_M,
        "terrain_ms_smoothed": crate::render::frame_pacer::smoothed_gpu_terrain_ms(),
        "screen_culled": last_screen_size_culled(),
    })
}

/// Live override of the screen-size threshold; non-finite or non-positive turns it
/// off, `None` returns to the startup flag value (off without the flag).
pub fn set_min_proj_px(px: Option<f32>) {
    let bits = px.map_or(NO_LIVE_PX, |v| sanitize_px(Some(v)).to_bits());
    LIVE_DIAMETER.store(false, Ordering::Relaxed);
    MIN_PROJ_PX_BITS.store(bits, Ordering::Relaxed);
}

/// True while the live threshold came from `set_min_diameter_px` (64 m near floor).
static LIVE_DIAMETER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Live diameter override with the same semantics as `--terrain-cull-min-px`
/// (projected diameter px, 64 m near floor) for a one-session A/B. `None` leaves
/// the current threshold alone; a non-positive value turns the live cull off.
pub fn set_min_diameter_px(px: Option<f32>) {
    let Some(d) = px else { return };
    let d = sanitize_px(Some(d));
    MIN_PROJ_PX_BITS.store((d * 0.5).to_bits(), Ordering::Relaxed);
    LIVE_DIAMETER.store(d > 0.0, Ordering::Relaxed);
}

/// True when the live threshold uses diameter semantics.
pub fn live_diameter_active() -> bool { min_proj_px_live() && LIVE_DIAMETER.load(Ordering::Relaxed) }

/// Before-change snapshot for a one-session threshold A/B: the radius threshold,
/// smoothed terrain GPU ms and rejected chunks just before the last live change.
static AB_PREV_PX_BITS: AtomicU32 = AtomicU32::new(0);
static AB_PREV_MS_BITS: AtomicU32 = AtomicU32::new(0);
static AB_PREV_REJECTED: AtomicU32 = AtomicU32::new(0);
static AB_CHANGES: AtomicU32 = AtomicU32::new(0);

/// Engine `cull` op entry: applies the radius then diameter override (same order
/// and semantics as calling both setters) and snapshots the A/B "before" side
/// when the effective threshold changed.
pub fn set_live_thresholds(radius_px: Option<f32>, diameter_px: Option<f32>) {
    let before_px = min_proj_px();
    let before_ms = crate::render::frame_pacer::smoothed_gpu_terrain_ms();
    let before_rejected = last_screen_size_culled();
    set_min_proj_px(radius_px);
    set_min_diameter_px(diameter_px);
    if min_proj_px().to_bits() != before_px.to_bits() {
        AB_PREV_PX_BITS.store(before_px.to_bits(), Ordering::Relaxed);
        AB_PREV_MS_BITS.store(before_ms.to_bits(), Ordering::Relaxed);
        AB_PREV_REJECTED.store(before_rejected, Ordering::Relaxed);
        AB_CHANGES.fetch_add(1, Ordering::Relaxed);
    }
}

/// A/B readout: before-change values beside the current ones. The smoothed ms
/// needs a few seconds of frames after a change to settle; the delta is null
/// until both sides have a GPU sample.
pub fn threshold_ab_report() -> serde_json::Value {
    let prev_ms = f32::from_bits(AB_PREV_MS_BITS.load(Ordering::Relaxed));
    let now_ms = crate::render::frame_pacer::smoothed_gpu_terrain_ms();
    let delta = (prev_ms > 0.0 && now_ms > 0.0).then(|| now_ms - prev_ms);
    let (cache_state, cache_seeded_bytes) = crate::render::pipeline_cache::disk_cache_state();
    serde_json::json!({"changes":AB_CHANGES.load(Ordering::Relaxed),
        "prev_min_proj_px":f32::from_bits(AB_PREV_PX_BITS.load(Ordering::Relaxed)),
        "prev_terrain_gpu_ms":prev_ms,
        "prev_rejected_chunks":AB_PREV_REJECTED.load(Ordering::Relaxed),
        "terrain_gpu_ms_delta":delta,
        "lazy_pipelines":{"flag":lazy_gpu_cull_pipelines(),
            "disk_cache":cull_pipeline_cache().is_some(),
            "builds":PIPELINE_BUILDS.load(Ordering::Relaxed),
            "cache_saves":CACHE_SAVES.load(Ordering::Relaxed),
            "cache_state":cache_state,
            "cache_seeded_bytes":cache_seeded_bytes,
            "cull_build_ms":CULL_BUILD_US.load(Ordering::Relaxed) as f32 / 1000.0,
            "compact_build_ms":COMPACT_BUILD_US.load(Ordering::Relaxed) as f32 / 1000.0,
            "cull_module_ms":CULL_MODULE_US.load(Ordering::Relaxed) as f32 / 1000.0,
            "compact_module_ms":COMPACT_MODULE_US.load(Ordering::Relaxed) as f32 / 1000.0,
            "first_use_ms":(first_use_us() as f32 / 1000.0)}})
}

/// Summed last cull/compaction module + pipeline build time, microseconds.
fn first_use_us() -> u32 {
    [&CULL_BUILD_US, &COMPACT_BUILD_US, &CULL_MODULE_US, &COMPACT_MODULE_US]
        .iter()
        .fold(0u32, |acc, slot| acc.saturating_add(slot.load(Ordering::Relaxed)))
}

/// Chunks nearer than this (camera to sphere centre) are never screen-size culled.
const SCREEN_CULL_CHUNKS: f32 = 24.0;

/// Near radius (chunks) inside which the screen-size cull never drops a chunk.
pub fn screen_cull_near_chunks() -> f32 {
    if adaptive_cull_active()
        || diameter_flag_active()
        || live_diameter_active()
        || pacer_far_subpixel_active()
        || far_subpixel_cull_active()
    {
        ADAPTIVE_NEAR_M / crate::world::CHUNK_SIZE as f32
    } else {
        SCREEN_CULL_CHUNKS
    }
}

/// Why a set screen-size threshold drops nothing: before any terrain frame recorded a
/// scene height there is nothing to project with. `None` when it applies or the threshold is 0.
pub fn screen_cull_blocker() -> Option<&'static str> {
    if min_proj_px() <= 0.0 || enabled() || VIEWPORT_H.load(Ordering::Relaxed) > 0 {
        // With the GPU pass off, the CPU draw list applies the same test.
        None
    } else if mode() == Mode::Off {
        Some("gpu_cull_off")
    } else {
        Some("no_multi_draw")
    }
}

/// True when a positive threshold is set and the GPU pass or its CPU fallback applies it.
pub fn screen_cull_applied() -> bool { min_proj_px() > 0.0 && screen_cull_blocker().is_none() }

/// Which pass applies the screen-size cull: "off", "gpu", "cpu" or "none" (blocked).
pub fn screen_cull_path() -> &'static str {
    if min_proj_px() <= 0.0 {
        "off"
    } else if enabled() {
        "gpu"
    } else if screen_cull_blocker().is_none() {
        "cpu"
    } else {
        "none"
    }
}

/// Scene height (px) from the last multi-draw frame; 0 until one ran.
static VIEWPORT_H: AtomicU32 = AtomicU32::new(0);

/// Direct-draw frames (no multi-draw) publish the scene height so the CPU
/// screen-size fallback also applies there; with the threshold at 0 nothing changes.
pub fn note_direct_viewport_height(viewport_height: u32) {
    VIEWPORT_H.store(viewport_height, Ordering::Relaxed);
}

/// Draw-list cache key part: threshold bits and scene height.
pub(super) fn cpu_screen_key() -> [u32; 2] { [min_proj_px().to_bits(), VIEWPORT_H.load(Ordering::Relaxed)] }

/// CPU fallback of the screen-size cull for the draw list, only while the GPU pass is off.
pub(super) fn cpu_screen_cull(planes: &[Vec4; 6]) -> Option<ScreenCull> {
    if enabled() {
        return None;
    }
    let five = [planes[0], planes[1], planes[2], planes[3], planes[4]];
    ScreenCull::new(&five, VIEWPORT_H.load(Ordering::Relaxed))
}

/// Draw list build with the GPU pass off publishes its CPU screen-size cull count.
pub(super) fn note_cpu_screen_culled(culled: usize) {
    SCREEN_CULLED.store(u32::try_from(culled).unwrap_or(u32::MAX), Ordering::Relaxed);
}

/// Draws the screen-size test dropped in the last recorded cull pass (CPU count, same test).
static SCREEN_CULLED: AtomicU32 = AtomicU32::new(0);

/// Chunks the screen-size cull dropped last frame; 0 while it is off.
pub fn last_screen_size_culled() -> u32 { SCREEN_CULLED.load(Ordering::Relaxed) }

/// Screen-size cull inputs derived from this frame's normalized planes.
#[derive(Clone, Copy)]
pub(super) struct ScreenCull {
    min_px: f32,
    focal_px: f32,
    far: f32,
    eye: Vec3,
}

impl ScreenCull {
    /// `None` when the threshold is off or the planes give no usable eye/focal length.
    fn new(planes: &[Vec4; 5], viewport_height: u32) -> Option<Self> {
        let min_px = min_proj_px();
        if min_px <= 0.0 || viewport_height == 0 {
            return None;
        }
        // Bottom and top normals: dot = -cos(fov_y).
        let cos_fov = -planes[2].truncate().dot(planes[3].truncate());
        let tan_half = ((1.0 - cos_fov) / (1.0 + cos_fov)).max(0.0).sqrt();
        let focal_px = viewport_height as f32 * 0.5 / tan_half;
        if !focal_px.is_finite() || focal_px <= 0.0 {
            return None;
        }
        let eye = plane_eye(planes)?;
        let far = screen_cull_near_chunks() * crate::world::CHUNK_SIZE as f32;
        Some(Self { min_px, focal_px, far, eye })
    }

    pub(super) fn hides(&self, center: Vec3, radius: f32) -> bool {
        let dist = center.distance(self.eye);
        dist > self.far && radius * self.focal_px < self.min_px * dist
    }
}

/// Eye position from the left, right and top planes (all pass through it); `None` when degenerate.
fn plane_eye(planes: &[Vec4; 5]) -> Option<Vec3> {
    let [a, b, c] = [planes[0], planes[1], planes[3]];
    let (na, nb, nc) = (a.truncate(), b.truncate(), c.truncate());
    let det = na.dot(nb.cross(nc));
    if det.abs() < 1e-6 {
        return None;
    }
    let eye = -(a.w * nb.cross(nc) + b.w * nc.cross(na) + c.w * na.cross(nb)) / det;
    eye.is_finite().then_some(eye)
}

/// Chunks whose bounding sphere comes closer than this (m) are never far-sparse culled.
const FAR_MIN_INDICES_NEAR_M: f32 = 64.0;

/// Minimum index count for terrain chunks past 64 m in the GPU cull, from
/// `--terrain-far-min-indices <u32>` or `--terrain-far-min-indices=<u32>` (parsed once; 0 = off).
/// A live `terrain_cost_split` override (see `set_far_min_indices_live`) wins over the flag.
pub fn far_min_indices() -> u32 {
    match FAR_MIN_LIVE.load(Ordering::Relaxed) {
        FAR_MIN_FOLLOW_FLAG => far_min_indices_flag(),
        n => n,
    }
}

/// Sentinel in `FAR_MIN_LIVE`: no session override, follow the launch flag.
const FAR_MIN_FOLLOW_FLAG: u32 = u32::MAX;

/// Session override of the far sparse-chunk threshold (not saved); starts at "follow the flag".
static FAR_MIN_LIVE: AtomicU32 = AtomicU32::new(FAR_MIN_FOLLOW_FLAG);

/// Sets the session threshold (`Some(0)` = off) or clears it back to the flag (`None`).
pub fn set_far_min_indices_live(min_indices: Option<u32>) {
    let v = min_indices.map_or(FAR_MIN_FOLLOW_FLAG, |n| n.min(FAR_MIN_FOLLOW_FLAG - 1));
    FAR_MIN_LIVE.store(v, Ordering::Relaxed);
}

/// Where the threshold comes from: "live" (session override) or "flag".
pub fn far_min_indices_source() -> &'static str {
    if FAR_MIN_LIVE.load(Ordering::Relaxed) == FAR_MIN_FOLLOW_FLAG { "flag" } else { "live" }
}

/// The launch flag's threshold alone (0 = off), parsed once.
pub fn far_min_indices_flag() -> u32 {
    static CLI: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *CLI.get_or_init(|| {
        let args: Vec<String> = std::env::args().skip(1).collect();
        args.iter()
            .enumerate()
            .find_map(|(i, a)| match a.strip_prefix("--terrain-far-min-indices") {
                Some(rest) if rest.starts_with('=') => Some(rest[1..].parse::<u32>().ok()),
                Some("") => Some(args.get(i + 1).and_then(|v| v.parse::<u32>().ok())),
                _ => None,
            })
            .flatten()
            .unwrap_or(0)
    })
}

/// Which pass applies the far sparse-chunk cull: "off", "gpu" or "none" (GPU cull pass off).
pub fn far_min_indices_path() -> &'static str {
    if far_min_indices() == 0 {
        "off"
    } else if enabled() {
        "gpu"
    } else {
        "none"
    }
}

/// Same test as the cull shader: few indices and wholly farther than 64 m from the eye.
fn far_sparse(center: Vec3, radius: f32, eye: Vec3, index_count: u32, min_indices: u32) -> bool {
    min_indices > 0 && index_count < min_indices && center.distance(eye) - radius > FAR_MIN_INDICES_NEAR_M
}

/// Chunks the far sparse-chunk cull dropped in the last recorded cull pass (CPU count, same test).
static FAR_MIN_SKIPPED: AtomicU32 = AtomicU32::new(0);

/// Far sparse chunks skipped last cull pass; 0 while the flag is off or the GPU pass is off.
pub fn last_far_min_skipped() -> u32 { FAR_MIN_SKIPPED.load(Ordering::Relaxed) }

/// Indices those skipped far sparse chunks held last cull pass (vertex work the draw left out).
static FAR_MIN_SKIPPED_INDICES: AtomicU32 = AtomicU32::new(0);

/// Indices skipped by the far sparse-chunk cull last pass; 0 while it is off.
pub fn last_far_min_skipped_indices() -> u32 { FAR_MIN_SKIPPED_INDICES.load(Ordering::Relaxed) }

const IDLE: u8 = 0;
const COPIED: u8 = 1;
const MAPPING: u8 = 2;
const READY: u8 = 3;
const FAILED: u8 = 4;
/// Frames between check readbacks.
const CHECK_EVERY: u32 = 30;

struct Gpu {
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    spheres: wgpu::Buffer,
    sphere_capacity: u64,
    visible: wgpu::Buffer,
    readback: wgpu::Buffer,
    /// Bind group and the argument/sphere buffers it was made for.
    bind: Option<(wgpu::BindGroup, wgpu::Buffer, wgpu::Buffer)>,
    /// Compaction pass resources, made on first use with `VOXEL_INDIRECT_COMPACT=1`.
    compact: Option<Compact>,
}

/// Compaction pass: packs each run's surviving draws for `multi_draw_indexed_indirect_count`.
struct Compact {
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    /// Draw slots the buffers hold.
    capacity: u64,
    bases: wgpu::Buffer,
    args: wgpu::Buffer,
    counts: wgpu::Buffer,
    bind: Option<wgpu::BindGroup>,
    scratch: Vec<u8>,
    uploaded: Vec<u8>,
}

const COMPACT_ARGS_BYTES: u64 = std::mem::size_of::<wgpu::util::DrawIndexedIndirectArgs>() as u64;

fn compact_buffers(device: &wgpu::Device, slots: u64) -> [wgpu::Buffer; 3] {
    let make = |label, size, usage| device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size, usage, mapped_at_creation: false });
    use wgpu::BufferUsages as U;
    [
        make("terrain compact run bases", slots * 4, U::STORAGE | U::COPY_DST),
        make("terrain compacted draws", slots * COMPACT_ARGS_BYTES, U::STORAGE | U::INDIRECT),
        make("terrain compacted counts", slots * 4, U::STORAGE | U::INDIRECT | U::COPY_DST),
    ]
}

/// Prewarm slot label for the compaction pipeline.
const COMPACT_PREWARM_LABEL: &str = "terrain compact pipeline";

/// Last cull source that a development reload validated; a compaction pipeline
/// built lazily after that reload uses it instead of the baked source. `None`
/// (default, and always without a reload) keeps the baked `GPU_CULL_SHADER`.
static RELOADED_SOURCE: Mutex<Option<String>> = Mutex::new(None);

/// True when a development reload has replaced the baked cull source.
pub(crate) fn reloaded_source_active() -> bool {
    RELOADED_SOURCE.lock().map(|source| source.is_some()).unwrap_or(false)
}

impl Compact {
    /// With `--prewarm-pipelines`, queues the compaction pipeline for the
    /// background worker after the first frame; off, nothing is queued and the
    /// first compacted frame builds it as before.
    fn queue_prewarm(device: &wgpu::Device, group0: &wgpu::BindGroupLayout) {
        if !crate::render::pipeline_cache::prewarm_pipelines() {
            return;
        }
        let (owned, group0) = (device.clone(), group0.clone());
        crate::render::pipeline_cache::eager_tier(
            &std::sync::OnceLock::new(),
            COMPACT_PREWARM_LABEL,
            crate::render::pipeline_cache::TIER_DEFERRED,
            move || Self::build_pipeline(&owned, &group0),
        );
    }

    fn new(device: &wgpu::Device, group0: &wgpu::BindGroupLayout) -> Self {
        let (layout, pipeline) = if crate::render::pipeline_cache::prewarm_pipelines() {
            crate::render::pipeline_cache::timed(COMPACT_PREWARM_LABEL, true, || Self::build_pipeline(device, group0))
        } else {
            Self::build_pipeline(device, group0)
        };
        let capacity = 16_384;
        let [bases, args, counts] = compact_buffers(device, capacity);
        Self { pipeline, layout, capacity, bases, args, counts, bind: None, scratch: Vec::new(), uploaded: Vec::new() }
    }

    fn build_pipeline(device: &wgpu::Device, group0: &wgpu::BindGroupLayout) -> (wgpu::BindGroupLayout, wgpu::ComputePipeline) {
        let storage = |binding, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("terrain compact layout"),
            entries: &[
                storage(layout::BINDING_RUN_BASE, true),
                storage(layout::BINDING_COMPACTED, false),
                storage(layout::BINDING_RUN_COUNTS, false),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("terrain compact pipeline layout"),
            bind_group_layouts: &[Some(group0), Some(&layout)],
            immediate_size: 0,
        });
        let build = |source: String| {
            let module = timed_cull_module(&COMPACT_MODULE_US, device, "terrain compact shader", source);
            timed_cull_build(&COMPACT_BUILD_US, || crate::render::frame_pacer::time_pipeline("terrain compact pipeline", || device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("terrain compact pipeline"),
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some("compact"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: cull_pipeline_cache(),
            })))
        };
        // A reload validated only the cull entry when compaction was not built yet,
        // so the reloaded source builds in an error scope and falls back to the baked one.
        let reloaded = RELOADED_SOURCE.lock().ok().and_then(|source| source.clone());
        let pipeline = match reloaded {
            Some(source) => {
                let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
                let pipeline = build(source);
                match pollster::block_on(scope.pop()) {
                    None => pipeline,
                    Some(error) => {
                        eprintln!("[shader-dev] reloaded compact source failed, using baked: {error}");
                        build(crate::shader_sources::GPU_CULL_SHADER.to_owned())
                    }
                }
            }
            None => build(crate::shader_sources::GPU_CULL_SHADER.to_owned()),
        };
        (layout, pipeline)
    }
}

/// Packs the culled list's survivors per run and hands the result to `indirect`'s draw.
/// Off (and its buffers freed) unless `indirect_draws::compact_active()`.
fn record_compact(
    gpu: &mut Gpu,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    encoder: &mut wgpu::CommandEncoder,
    indirect: &IndirectDraws,
    draws: usize,
    reuse: bool,
) {
    if !super::indirect_draws::compact_active() {
        gpu.compact = None;
        return;
    }
    let Some((group0, _, _)) = &gpu.bind else { return };
    let compact = gpu.compact.get_or_insert_with(|| Compact::new(device, &gpu.layout));
    let needed = draws as u64;
    if needed > compact.capacity {
        compact.capacity = needed.next_power_of_two();
        [compact.bases, compact.args, compact.counts] = compact_buffers(device, compact.capacity);
        compact.uploaded.clear();
        compact.bind = None;
    }
    compact.scratch.clear();
    for base in indirect.run_bases() {
        compact.scratch.extend_from_slice(&base.to_ne_bytes());
    }
    if compact.scratch.len() as u64 != needed * 4 {
        return;
    }
    if reuse && compact.bind.is_some() && compact.scratch == compact.uploaded {
        // Same culled args and run bases as the last dispatch: its output still stands.
        COMPACT_REUSE[0].fetch_add(1, Ordering::Relaxed);
        indirect.set_compacted(compact.args.clone(), compact.counts.clone());
        return;
    }
    if reuse {
        COMPACT_REUSE[1].fetch_add(1, Ordering::Relaxed);
    }
    if compact.scratch != compact.uploaded {
        queue.write_buffer(&compact.bases, 0, &compact.scratch);
        std::mem::swap(&mut compact.scratch, &mut compact.uploaded);
    }
    encoder.clear_buffer(&compact.counts, 0, Some(needed * 4));
    let group1 = compact.bind.get_or_insert_with(|| device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("terrain compact"),
        layout: &compact.layout,
        entries: &[
            wgpu::BindGroupEntry { binding: layout::BINDING_RUN_BASE, resource: compact.bases.as_entire_binding() },
            wgpu::BindGroupEntry { binding: layout::BINDING_COMPACTED, resource: compact.args.as_entire_binding() },
            wgpu::BindGroupEntry { binding: layout::BINDING_RUN_COUNTS, resource: compact.counts.as_entire_binding() },
        ],
    }));
    {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("terrain compact"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&compact.pipeline);
        pass.set_bind_group(layout::GROUP, group0, &[]);
        pass.set_bind_group(layout::COMPACT_GROUP, &*group1, &[]);
        pass.dispatch_workgroups((draws as u32).div_ceil(layout::WORKGROUP), 1, 1);
    }
    indirect.set_compacted(compact.args.clone(), compact.counts.clone());
}

/// Expected numbers for one pending readback.
#[derive(Clone, Copy, Default)]
struct Expected {
    frame: u64,
    draws: u32,
    cpu_path: u32,
    cpu_retest: u32,
    /// Triangles: [candidates, cpu_path, cpu_retest].
    triangles: [u32; 3],
    /// Taken in plain on mode: a false cull turns the GPU cull off.
    self_check: bool,
}

#[derive(Default)]
pub(in crate::render) struct GpuCull {
    planes: [Vec4; 5],
    candidates: Vec<IVec3>,
    /// Sorted coordinates handed over by the frustum, for the check count.
    outside: Vec<(i32, i32, i32)>,
    sphere_bytes: Vec<u8>,
    uploaded_spheres: Vec<u8>,
    gpu: Option<Gpu>,
    state: Arc<AtomicU8>,
    expected: Expected,
    frame: u64,
    /// Planes and non-plane params of the last dispatched cull, plus the
    /// argument upload generation it ran on (`--gpu-cull-reuse-clean` only).
    dispatched: Option<([Vec4; 5], Vec<u8>)>,
    dispatched_generation: u64,
}

impl GpuCull {
    /// Development shader reload: rebuilds the cull (and, when made, the
    /// compaction) pipeline from `source` inside a validation error scope and
    /// swaps them only when both build. Any error keeps the old pipelines.
    /// `Ok(false)` means nothing was built yet, so nothing was swapped.
    pub(in crate::render) fn reload(&mut self, device: &wgpu::Device, source: String) -> Result<bool, String> {
        let Some(gpu) = self.gpu.as_mut() else {
            // Not built yet: check the module parses and keep the source for the
            // lazy build (which still falls back to the baked source on error).
            let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
            let _module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("terrain gpu cull shader (reload check)"),
                source: wgpu::ShaderSource::Wgsl(source.as_str().into()),
            });
            if let Some(error) = pollster::block_on(scope.pop()) {
                return Err(error.to_string());
            }
            if let Ok(mut last) = RELOADED_SOURCE.lock() {
                *last = Some(source);
            }
            return Ok(false);
        };
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("terrain gpu cull shader (reloaded)"),
            source: wgpu::ShaderSource::Wgsl(source.as_str().into()),
        });
        let build = |label: &str, layouts: &[Option<&wgpu::BindGroupLayout>], entry: &str| {
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: layouts,
                immediate_size: 0,
            });
            crate::render::frame_pacer::time_pipeline(label, || device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: cull_pipeline_cache(),
            }))
        };
        let cull = build("terrain gpu cull pipeline (reloaded)", &[Some(&gpu.layout)], "cull");
        let compact = gpu.compact.as_ref().map(|compact| {
            build("terrain compact pipeline (reloaded)", &[Some(&gpu.layout), Some(&compact.layout)], "compact")
        });
        if let Some(error) = pollster::block_on(scope.pop()) {
            return Err(error.to_string());
        }
        gpu.pipeline = cull;
        if let (Some(compact), Some(pipeline)) = (gpu.compact.as_mut(), compact) {
            compact.pipeline = pipeline;
        }
        if let Ok(mut last) = RELOADED_SOURCE.lock() {
            *last = Some(source);
        }
        Ok(true)
    }

    /// Main pass coordinates in draw order, or `None` for the CPU path.
    pub(in crate::render) fn candidates(&mut self, draw_list: &[ChunkKey], transitioning: &HashSet<IVec3>) -> Option<&[IVec3]> {
        if !enabled() {
            return None;
        }
        let published = PUBLISHED.lock().ok()?;
        self.planes = published.planes;
        let forward = published.forward;
        self.candidates.clear();
        let mut outside = published.outside.iter().peekable();
        for key in draw_list.iter().filter(|k| !transitioning.contains(&k.coord)) {
            let entry = (forward.dot(key.coord.as_vec3()), *key);
            while let Some(next) = outside.next_if(|o| order(o, &entry).is_lt()) {
                // A crossfading or arriving chunk draws in its own dithered
                // pass; an indirect copy would give it prepass depth that the
                // dither then leaves black.
                if !transitioning.contains(&next.1.coord) {
                    self.candidates.push(next.1.coord);
                }
            }
            self.candidates.push(key.coord);
        }
        self.candidates.extend(outside.map(|o| o.1.coord).filter(|c| !transitioning.contains(c)));
        if mode() == Mode::Check || readback_due(self.frame + 1) {
            self.outside.clear();
            self.outside.extend(published.outside.iter().map(|o| (o.1.coord.x, o.1.coord.y, o.1.coord.z)));
            self.outside.sort_unstable();
        }
        Some(&self.candidates)
    }

    /// Records the cull pass after `indirect` was prepared from `candidates`.
    pub(in crate::render) fn record(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        indirect: &IndirectDraws,
        viewport_height: u32,
    ) {
        VIEWPORT_H.store(viewport_height, Ordering::Relaxed);
        if !enabled() {
            // The CPU draw list owns SCREEN_CULLED while the GPU pass is off.
            self.release_if_idle();
            return;
        }
        self.frame += 1;
        self.poll_check();
        let Some((args, coords)) = indirect.gpu_cull_inputs() else { return };
        if coords.is_empty() {
            return;
        }
        let gpu = self.gpu.get_or_insert_with(|| Gpu::new(device));
        RESIDENT.store(true, Ordering::Relaxed);

        let record_start = std::time::Instant::now();
        let reuse_flag = crate::render::indirect::gpu_cull_reuse_clean();
        let mut clean = reuse_flag && indirect.upload_generation() == self.dispatched_generation;
        let args_clean = clean;
        let needed = coords.len() as u64 * u64::from(layout::SPHERE_BYTES);
        let skip_spheres = clean && self.uploaded_spheres.len() as u64 == needed;
        if !skip_spheres {
            self.sphere_bytes.clear();
            for &coord in coords {
                let (center, radius) = super::chunk_bounds_sphere(coord);
                for v in [center.x, center.y, center.z, radius] {
                    self.sphere_bytes.extend_from_slice(&v.to_ne_bytes());
                }
            }
            if needed > gpu.sphere_capacity {
                gpu.sphere_capacity = needed.next_power_of_two().max(16_384 * u64::from(layout::SPHERE_BYTES));
                gpu.spheres = sphere_buffer(device, gpu.sphere_capacity);
                self.uploaded_spheres.clear();
            }
            if self.sphere_bytes != self.uploaded_spheres {
                clean = false;
                queue.write_buffer(&gpu.spheres, 0, &self.sphere_bytes);
                std::mem::swap(&mut self.sphere_bytes, &mut self.uploaded_spheres);
            }
        }

        let mut params = [0u8; layout::PARAMS_BYTES as usize];
        for (i, plane) in self.planes.iter().enumerate() {
            for (j, v) in plane.to_array().iter().enumerate() {
                let at = (i * 4 + j) * 4;
                params[at..at + 4].copy_from_slice(&v.to_ne_bytes());
            }
        }
        params[80..84].copy_from_slice(&(coords.len() as u32).to_ne_bytes());
        let screen = ScreenCull::new(&self.planes, viewport_height);
        if let Some(s) = screen {
            for (k, v) in [s.min_px, s.focal_px, s.far, s.eye.x, s.eye.y, s.eye.z].iter().enumerate() {
                let at = 84 + k * 4;
                params[at..at + 4].copy_from_slice(&v.to_ne_bytes());
            }
        }
        // Far sparse-chunk cull: bytes stay zero (identical params) while the flag is 0.
        let far_min = far_min_indices();
        let far_eye = if far_min > 0 { plane_eye(&self.planes) } else { None };
        if let Some(eye) = far_eye {
            for (k, v) in [eye.x, eye.y, eye.z].iter().enumerate() {
                let at = 96 + k * 4;
                params[at..at + 4].copy_from_slice(&v.to_ne_bytes());
            }
            params[108..112].copy_from_slice(&far_min.to_ne_bytes());
        }
        let bind_current = matches!(&gpu.bind, Some((_, a, s)) if a == args && *s == gpu.spheres);
        let compact_ready = !super::indirect_draws::compact_active() || gpu.compact.is_some();
        let reusable = reuse_flag
            && bind_current
            && compact_ready
            && reuse_allowed(self.dispatched.as_ref(), &self.planes, &params[80..], clean);
        let forced = reusable && streak_forces_dispatch();
        if reusable && !forced {
            // Args still hold the last cull's instance counts; SCREEN_CULLED is unchanged.
            REUSE[0].fetch_add(1, Ordering::Relaxed);
            let streak = REUSE_STREAK[0].fetch_add(1, Ordering::Relaxed).saturating_add(1);
            REUSE_STREAK[1].fetch_max(streak, Ordering::Relaxed);
            note_reuse_saved(coords.len());
            record_compact(gpu, device, queue, encoder, indirect, coords.len(), true);
            store_record_us(record_start, true);
            return;
        }
        if reuse_flag {
            REUSE_STREAK[0].store(0, Ordering::Relaxed);
        }
        if forced {
            REUSE_STREAK[2].fetch_add(1, Ordering::Relaxed);
        } else if reuse_flag {
            let reason = match self.dispatched.as_ref() {
                None => MissReason::First,
                Some(_) if !args_clean => MissReason::Args,
                Some(_) if !clean => MissReason::Spheres,
                Some(_) if !bind_current || !compact_ready => MissReason::Bind,
                Some((_, tail)) if tail.as_slice() != &params[80..] => MissReason::Params,
                Some((last, _)) => {
                    note_plane_miss(plane_delta(last, &self.planes));
                    MissReason::Planes
                }
            };
            REUSE_MISS[reason as usize].fetch_add(1, Ordering::Relaxed);
        }
        if let Some(s) = screen {
            let planes = self.planes;
            let culled = coords.iter().filter(|c| {
                let (center, radius) = super::chunk_bounds_sphere(**c);
                !planes.iter().any(|p| p.truncate().dot(center) + p.w < -radius) && s.hides(center, radius)
            }).count();
            SCREEN_CULLED.store(u32::try_from(culled).unwrap_or(u32::MAX), Ordering::Relaxed);
            if pacer_far_subpixel_active() {
                note_pacer_far_cull(culled);
            }
        } else {
            SCREEN_CULLED.store(0, Ordering::Relaxed);
        }
        if let Some(eye) = far_eye {
            let planes = self.planes;
            let (mut skipped, mut skipped_indices) = (0u32, 0u32);
            for (c, tris) in coords.iter().zip(indirect.draw_triangles()) {
                let (center, radius) = super::chunk_bounds_sphere(*c);
                let indices = tris.saturating_mul(3);
                if !planes.iter().any(|p| p.truncate().dot(center) + p.w < -radius)
                    && !screen.is_some_and(|s| s.hides(center, radius))
                    && far_sparse(center, radius, eye, indices, far_min)
                {
                    skipped = skipped.saturating_add(1);
                    skipped_indices = skipped_indices.saturating_add(indices);
                }
            }
            FAR_MIN_SKIPPED.store(skipped, Ordering::Relaxed);
            FAR_MIN_SKIPPED_INDICES.store(skipped_indices, Ordering::Relaxed);
        } else {
            FAR_MIN_SKIPPED.store(0, Ordering::Relaxed);
            FAR_MIN_SKIPPED_INDICES.store(0, Ordering::Relaxed);
        }
        queue.write_buffer(&gpu.params, 0, &params);
        queue.write_buffer(&gpu.visible, 0, &[0u8; 4]);

        let stale = !matches!(&gpu.bind, Some((_, a, s)) if a == args && *s == gpu.spheres);
        if stale {
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("terrain gpu cull"),
                layout: &gpu.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: layout::BINDING_PARAMS, resource: gpu.params.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: layout::BINDING_SPHERES, resource: gpu.spheres.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: layout::BINDING_ARGS, resource: args.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: layout::BINDING_VISIBLE, resource: gpu.visible.as_entire_binding() },
                ],
            });
            gpu.bind = Some((group, args.clone(), gpu.spheres.clone()));
        }
        let Some((group, _, _)) = &gpu.bind else { return };
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("terrain gpu cull"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&gpu.pipeline);
            pass.set_bind_group(layout::GROUP, group, &[]);
            pass.dispatch_workgroups((coords.len() as u32).div_ceil(layout::WORKGROUP), 1, 1);
        }

        if readback_due(self.frame) && self.state.load(Ordering::Acquire) == IDLE {
            encoder.copy_buffer_to_buffer(&gpu.visible, 0, &gpu.readback, 0, 4);
            let planes = self.planes;
            let (mut cpu_retest, mut cpu_path, mut triangles) = (0u32, 0u32, [0u32; 3]);
            for (c, tris) in coords.iter().zip(indirect.draw_triangles()) {
                triangles[0] = triangles[0].saturating_add(tris);
                let (center, radius) = super::chunk_bounds_sphere(*c);
                let small = screen.is_some_and(|s| s.hides(center, radius))
                    || far_eye.is_some_and(|e| far_sparse(center, radius, e, tris.saturating_mul(3), far_min));
                if !small && !planes.iter().any(|p| p.truncate().dot(center) + p.w < -radius) {
                    cpu_retest += 1;
                    triangles[2] = triangles[2].saturating_add(tris);
                }
                if self.outside.binary_search(&(c.x, c.y, c.z)).is_err() {
                    cpu_path += 1;
                    triangles[1] = triangles[1].saturating_add(tris);
                }
            }
            let self_check = mode() == Mode::On;
            self.expected = Expected { frame: self.frame, draws: coords.len() as u32, cpu_path, cpu_retest, triangles, self_check };
            self.state.store(COPIED, Ordering::Release);
        }
        if let Some(gpu) = self.gpu.as_mut() {
            record_compact(gpu, device, queue, encoder, indirect, coords.len(), false);
        }
        if reuse_flag {
            REUSE[1].fetch_add(1, Ordering::Relaxed);
            self.dispatched = Some((self.planes, params[80..].to_vec()));
            self.dispatched_generation = indirect.upload_generation();
            store_record_us(record_start, false);
        }
    }

    /// Frees the cull buffers once the live switch turned the cull off, unless a
    /// readback map is in flight (that waits for a later frame). Re-enabling
    /// allocates them again on first use.
    fn release_if_idle(&mut self) {
        if self.gpu.is_none() {
            return;
        }
        if matches!(self.state.load(Ordering::Acquire), MAPPING | READY) {
            return;
        }
        self.gpu = None;
        self.uploaded_spheres.clear();
        self.state.store(IDLE, Ordering::Release);
        RESIDENT.store(false, Ordering::Relaxed);
    }

    /// Advances the check readback; the copy from an earlier frame has been
    /// submitted by the time this runs.
    fn poll_check(&mut self) {
        let Some(gpu) = &self.gpu else { return };
        match self.state.load(Ordering::Acquire) {
            COPIED => {
                self.state.store(MAPPING, Ordering::Release);
                let state = self.state.clone();
                gpu.readback.slice(..).map_async(wgpu::MapMode::Read, move |result| {
                    state.store(if result.is_ok() { READY } else { FAILED }, Ordering::Release);
                });
            }
            READY => {
                let gpu_visible = gpu.readback.slice(..).get_mapped_range().ok().map(|view| {
                    let mut word = [0u8; 4];
                    word.copy_from_slice(&view[..4]);
                    u32::from_ne_bytes(word)
                }).unwrap_or(u32::MAX);
                gpu.readback.unmap();
                let e = self.expected;
                if e.self_check {
                    // Only a count comes back: fewer GPU survivors than CPU-drawn chunks means at
                    // least that many chunks the CPU path draws were culled on the GPU.
                    self.state.store(IDLE, Ordering::Release);
                    if gpu_visible == u32::MAX {
                        return;
                    }
                    SELF_CHECK[0].fetch_add(1, Ordering::Relaxed);
                    SELF_CHECK[3].store(e.draws.saturating_sub(gpu_visible), Ordering::Relaxed);
                    let false_culls = e.cpu_path.saturating_sub(gpu_visible);
                    if false_culls > 0 {
                        SELF_CHECK[1].fetch_add(false_culls, Ordering::Relaxed);
                        SELF_CHECK[2].store(1, Ordering::Relaxed);
                        println!(
                            "[gpu-cull] self-check frame={} gpu_visible={} cpu_path={}: false cull, GPU cull off",
                            e.frame, gpu_visible, e.cpu_path,
                        );
                        set_live(Some(false));
                    }
                    return;
                }
                CHECK_COUNTS[0].fetch_add(1, Ordering::Relaxed);
                if gpu_visible != u32::MAX {
                    LAST_GPU_VISIBLE[1].store(u32::try_from(e.frame).unwrap_or(u32::MAX), Ordering::Relaxed);
                    LAST_GPU_VISIBLE[2].store(e.draws, Ordering::Relaxed);
                    LAST_GPU_VISIBLE[3].store(e.cpu_path, Ordering::Relaxed);
                    LAST_GPU_VISIBLE[4].store(e.cpu_retest, Ordering::Relaxed);
                    for (slot, n) in LAST_CHECK_TRIANGLES.iter().zip(e.triangles) {
                        slot.store(n, Ordering::Relaxed);
                    }
                    LAST_GPU_VISIBLE[0].store(gpu_visible, Ordering::Relaxed);
                }
                if gpu_visible != e.cpu_path {
                    CHECK_COUNTS[1].fetch_add(1, Ordering::Relaxed);
                }
                println!(
                    "[gpu-cull] frame={} draws={} gpu_visible={} cpu_path={} cpu_retest={} match={}",
                    e.frame, e.draws, gpu_visible, e.cpu_path, e.cpu_retest, gpu_visible == e.cpu_path,
                );
                self.state.store(IDLE, Ordering::Release);
            }
            FAILED => {
                println!("[gpu-cull] readback map failed");
                self.state.store(IDLE, Ordering::Release);
            }
            _ => {}
        }
    }
}

fn sphere_buffer(device: &wgpu::Device, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("terrain cull spheres"),
        size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

impl Gpu {
    fn new(device: &wgpu::Device) -> Self {
        let storage = |binding, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("terrain gpu cull layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: layout::BINDING_PARAMS,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(u64::from(layout::PARAMS_BYTES)),
                    },
                    count: None,
                },
                storage(layout::BINDING_SPHERES, true),
                storage(layout::BINDING_ARGS, false),
                storage(layout::BINDING_VISIBLE, false),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("terrain gpu cull pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let build = |source: String| {
            let module = timed_cull_module(&CULL_MODULE_US, device, "terrain gpu cull shader", source);
            timed_cull_build(&CULL_BUILD_US, || crate::render::frame_pacer::time_pipeline("terrain gpu cull pipeline", || device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("terrain gpu cull pipeline"),
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some("cull"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: cull_pipeline_cache(),
            })))
        };
        // After a development reload (or a re-enable that freed the buffers) the
        // last validated source builds in an error scope; without one, the baked source.
        let reloaded = RELOADED_SOURCE.lock().ok().and_then(|source| source.clone());
        let pipeline = match reloaded {
            Some(source) => {
                let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
                let pipeline = build(source);
                match pollster::block_on(scope.pop()) {
                    None => pipeline,
                    Some(error) => {
                        eprintln!("[shader-dev] reloaded cull source failed, using baked: {error}");
                        build(crate::shader_sources::GPU_CULL_SHADER.to_owned())
                    }
                }
            }
            None => build(crate::shader_sources::GPU_CULL_SHADER.to_owned()),
        };
        let small = |label, usage| device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: 16,
            usage,
            mapped_at_creation: false,
        });
        let capacity = 16_384 * u64::from(layout::SPHERE_BYTES);
        Compact::queue_prewarm(device, &layout);
        Self {
            pipeline,
            layout,
            params: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("terrain cull params"),
                size: u64::from(layout::PARAMS_BYTES),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            spheres: sphere_buffer(device, capacity),
            sphere_capacity: capacity,
            visible: small("terrain cull visible", wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST),
            readback: small("terrain cull readback", wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST),
            bind: None,
            compact: None,
        }
    }
}
