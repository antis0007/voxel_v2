//! Rendering and atmospheric shading.
//! Chunk residency and terrain work are owned by render/streaming.rs.

mod cloud_noise;
use cloud_noise::{gen_shape_noise_data, gen_detail_noise_data};

mod capture;
pub mod portals;
mod frame_pacer;
pub(crate) mod profile_zone;
mod upload_staging;
pub(crate) mod pipeline_cache;
pub mod coverage;
pub mod globe;
pub mod globe_driver;
pub(crate) fn flush_review_captures() {
    if !capture::flush(std::time::Duration::from_secs(2)) {
        eprintln!("[capture] end-of-review flush timed out");
    }
}
pub(crate) fn acceptance_capture_result(path: &std::path::Path) -> Option<bool> {
    capture::watched_result(path)
}
pub(crate) use capture::{LIVE_FRAME_NAME, begin_live_frame, cancel_live_frame};
pub(crate) use capture::analyze_saved_region as analyze_saved_capture;
pub(crate) use capture::CaptureMetrics as CaptureMetricsView;
pub(crate) use capture::analyze_reference_pattern as analyze_reference_capture;
pub(crate) use capture::{capture_pixel_diff, capture_stats, CaptureStats, ice_overcast_metrics_enabled, reference_stats as reference_capture_stats, write_reference_png};
pub(crate) mod horizon;
mod planet;
/// Planet cover grid cells per edge off the solved face (halved under low_spec::weak).
pub fn planet_cover_side() -> usize { planet::unsolved_side() }
mod planet_frame;
mod origin;
pub(crate) mod far_voxels;
#[cfg(test)]
mod ray_tree_gpu_tests;
mod streaming;
pub use streaming::{ChunkCache, ChunkKey, ChunkStreamer, DrawScratch, build_draw_list_with_coverage};
#[cfg(feature = "multiplayer")]
pub use streaming::PortalWarmup;
pub use streaming::{live_mesh_samples, live_mesh_summary};
pub use streaming::{mesh_evict_headroom_pct, mesh_evict_passes, mesh_eviction_counters, mesh_near_evicted, mesh_near_guard_check, mesh_near_guard_on, mesh_near_guard_passes, mesh_near_spared, reset_mesh_eviction_counters, set_mesh_evict_headroom_pct, set_mesh_near_guard};
pub use streaming::{cache_entry_limit, lod_cache_counters, lod_cache_evictions_by_cause, lod_cache_evictions_per_min, lod_cache_window_secs, lod_cache_hit_rate, lod_cache_mib, reset_lod_cache_counters, set_cache_entry_limit, set_cache_limit_mib};
pub use streaming::catch_up_waits;
pub use streaming::stream_shared_hits;
pub use streaming::set_mesh_lane_sharing;
pub use streaming::{catch_up_history, catch_up_snapshot, chunks_per_ms, ms_per_frame, ms_spread_pct, upload_bytes_per_ms, CatchUpHistory, CatchUpReport};
pub use streaming::{request_residency_bands, residency_bands, BandStat};
pub use streaming::{arena_fill, arena_peak, StreamingSnapshot,reset_backlog_peak, reset_edit_latency, streaming_snapshot, upload_frames};
pub use streaming::{chunk_stages, StagePercentiles};
pub use streaming::{arm_view_fill, view_fill_detail, view_fill_near, view_fill_previous, view_fill_previous_missing, view_fill_previous_near, view_fill_snapshot, view_fill_timeout};
pub use streaming::{
    MAX_GPU_MIB, gpu_residency_limit_mib, gpu_residency_status, mesh_budget_mib,
    set_light_background_work, light_background_work, set_near_fine_first, near_fine_first, coarse_within_64m, chunk_within_m, NEAR_FINE_RADIUS_M, set_mesh_budget_mib, mesh_planning_peak, set_mesh_planner_core_cap, set_world_residency_budgets_mib, world_residency_budgets_mib,
};
pub use streaming::{chunk_mesh_memory, chunk_source_memory};
pub use streaming::{set_upload_budget_kib, upload_budget_kib, upload_budget_live, upload_budget_max_kib};
pub use streaming::{far_governor_on, feed_far_governor, set_far_governor, set_far_governor_live};
pub use streaming::{set_terrain_coarse_ring_bias, set_terrain_coarse_ring_bias_live, terrain_coarse_ring_bias_pref, terrain_coarse_ring_counters};
pub use streaming::set_terrain_coarse_ring_chunks_live;
pub(crate) use frame_pacer::set_adaptive_coarse_ring_live;
pub(crate) use frame_pacer::set_adaptive_far_voxel_budget_live;
pub(crate) use frame_pacer::adaptive_far_voxel_replay;
pub(crate) use frame_pacer::set_adaptive_far_voxel_tier_pin;
pub(crate) use frame_pacer::reset_adaptive_far_voxel_ab;
pub(crate) use frame_pacer::{adaptive_indirect_range_report, set_adaptive_indirect_range_budget_hz, set_adaptive_indirect_range_live, set_adaptive_indirect_range_pin};
pub(crate) use frame_pacer::set_shadow_wind_throttle_live;
pub(crate) use frame_pacer::time_pipeline;
pub(crate) use shadow::wind_throttle_report as shadow_wind_throttle_report;

/// Read-only `render_telemetry` inspect readout: startup pipeline-creation ms
/// (recorded only with `--render-telemetry`) and last-frame terrain cull counts.
pub(crate) fn render_telemetry() -> serde_json::Value {
    serde_json::json!({"enabled":frame_pacer::render_telemetry_enabled(),
        "pipelines":frame_pacer::pipeline_timing_report(),
        "menu_lazy_hits":crate::egui_ui::menu_lazy_pipeline_hits(),
        "menu_lazy":crate::egui_ui::menu_lazy_pipeline_report(),
        "terrain":streaming::indirect_draws::terrain_cull_telemetry()})
}

/// Read-only `pipelines` inspect readout: per-pipeline creation ms and eager vs
/// lazy (after first frame) counts; populated only with `--render-telemetry`.
pub(crate) fn pipeline_timings() -> serde_json::Value {
    frame_pacer::pipeline_timing_report()
}
pub(crate) use streaming::{chunk_bounds_sphere, extract_planes};
pub(crate) use streaming::StreamInterestChange;
pub(crate) use streaming::ResidentChunk;
pub(crate) use streaming::{set_terrain_min_proj_px_pref, terrain_min_proj_px_pref};
pub(crate) use streaming::set_terrain_cull_live_thresholds;
pub(crate) use frame_pacer::terrain_screen_cull_telemetry;
pub(crate) use streaming::{set_gpu_horizon_cull_live, cull_counters, gpu_cull_live, horizon_live, set_gpu_cull_check_live, set_gpu_cull_live, set_horizon_live, set_stream_stage, set_terrain_min_proj_px, stream_stage, set_stream_discover_radius, stream_discover_state, stream_discover_deferral};
pub(crate) use streaming::{set_stream_cancel_stale, stream_cancel_stale_state, stream_urgent_ready_latency, stream_urgent_ready_quantiles};
pub(crate) use streaming::{set_stream_far_cap, stream_far_cap_report};
pub(crate) use streaming::stream_cancel_stale_check;
pub(crate) use streaming::{set_terrain_detail_range_live, terrain_detail_range_m};
pub(crate) use streaming::{set_stream_repack, stream_repack, stream_sources};
pub(crate) use streaming::{last_walk_outcome, set_walk_budget_micros, walk_budget_micros, walk_counters_since_budget};
pub(crate) use streaming::occlusion;
pub use streaming::indirect_draws::set_enabled as set_multidraw_enabled;
pub use streaming::indirect_draws::set_ring_sort as set_terrain_ring_sort;
pub use streaming::indirect_draws::set_front_to_back as set_terrain_front_to_back;
pub(crate) use streaming::indirect_draws::{indirect_run_stats, reset_indirect_run_stats};
pub(crate) use streaming::indirect_draws::{compact_live_state as indirect_compact_state, set_compact_live as set_indirect_compact_live};

mod atmosphere;
mod planet_air;
mod torch_occlusion;
mod torch_bounce;
mod water_ripples;
mod terrain_material_table;
pub mod sky_volume;
mod sky_volume_gpu;
mod sky_probe;
mod posed_assets;
pub mod atmosphere_config;
pub mod atmosphere_params;
pub mod cloud_governor;
pub mod view_governor;
mod debug;
#[cfg(test)]
mod material_finish_contract;
#[cfg(test)]
mod directional_facet_contract;
#[cfg(test)]
mod directional_facet_diffuse_contract;
#[cfg(test)]
mod axis_unroll_contract;
mod indirect;
mod postprocess;
mod viewmodel_texture;
mod foliage_atlas;
pub use indirect::{
    enabled as indirect_lighting_enabled, set_enabled as set_indirect_lighting_enabled,
};
pub(crate) use indirect::stationary_reuse_snapshot as indirect_stationary_snapshot;
pub mod shadow;
pub(crate) mod terrain_cost_split;

use anyhow::{Context, Result};
use glam::{IVec3, Mat4, Vec3, Vec4};
use origin::{ABSOLUTE_SLOT, DrawOffsets, DrawTransform, RenderOrigin};
use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};

/// Set by `--benchmark-scene=igpu-surface`: pick the low-power (integrated) GPU.
pub static GPU_POWER_LOW: AtomicBool = AtomicBool::new(false);
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

const LOD_TRANSITION_TIME: Duration = Duration::from_millis(320);

fn lod_transition_phase(started: Instant, now: Instant) -> Option<u32> {
    let elapsed = now.saturating_duration_since(started);
    (elapsed < LOD_TRANSITION_TIME).then(|| {
        (elapsed.as_nanos() * 64 / LOD_TRANSITION_TIME.as_nanos()) as u32
    })
}
use wgpu::util::DeviceExt;
use winit::{dpi::PhysicalSize, window::Window};

use crate::mesh::{LineVertex, UiVertex, Vertex3};
use crate::world::{
    CHUNK_SIZE, CloudControls, CloudWeatherField, CloudWeatherUploadManifest, LightingState,
    WEATHER_CLIPMAP_LEVEL_COUNT, WEATHER_TEXTURE_RESOLUTION,
};

use atmosphere::{
    AtmosphereRuntime, AtmosphereRuntimeState, cloud_composite_shader_source,
    cloud_shader_source_for_filtering, cloud_temporal_shader_source, sky_shader_source_for_filtering,
    world_shader_source_for_filtering,
};
pub use atmosphere_params::AtmosphereMode;
pub use debug::RenderDebugView;

/// Lighting and cloud controls as last handed to `upload_lighting` (after review overrides).
static LAST_UPLOADED_LIGHTING: std::sync::Mutex<Option<(LightingState, CloudControls)>> = std::sync::Mutex::new(None);
/// Read-only copy of the frame lighting the renderer last uploaded; `None` before the first frame.
pub fn last_uploaded_lighting() -> Option<(LightingState, CloudControls)> {
    *LAST_UPLOADED_LIGHTING.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

const DEFAULT_VIEW_DISTANCE_CHUNKS: i32 = 12;
/// Preserve full detail through ring 6 and half-resolution detail through ring 10.
const DEFAULT_LOD_START_CHUNKS: i32 = 6;
const DEFAULT_LOD_LEVELS: u32 = 3;

static VIEW_DISTANCE_CHUNKS_ATOMIC: AtomicI32 = AtomicI32::new(DEFAULT_VIEW_DISTANCE_CHUNKS);
static LOD_START_CHUNKS_ATOMIC: AtomicI32 = AtomicI32::new(DEFAULT_LOD_START_CHUNKS);
static LOD_LEVELS_ATOMIC: AtomicU32 = AtomicU32::new(DEFAULT_LOD_LEVELS);
// Photoreal filmic grade is the default target (reference-photo bar); the
// Concept Art preset re-enables the stylized BOTW/TOTK grade at runtime.
static STYLIZED_SHADING_ATOMIC: AtomicBool = AtomicBool::new(false);

pub fn stylized_shading_enabled() -> bool {
    STYLIZED_SHADING_ATOMIC.load(Ordering::Relaxed)
}

pub fn set_stylized_shading_enabled(enabled: bool) {
    STYLIZED_SHADING_ATOMIC.store(enabled, Ordering::Relaxed);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderDistanceSettings {
    pub view_distance_chunks: i32,
    pub lod_start_chunks: i32,
    pub lod_levels: u8,
}

impl RenderDistanceSettings {
    pub fn rescale_blocks(self, old_meters: f32, new_meters: f32) -> Self {
        let ratio = old_meters / new_meters.max(0.01);
        sanitize_render_distance_settings(Self {
            view_distance_chunks: (self.view_distance_chunks as f32 * ratio).round() as i32,
            lod_start_chunks: (self.lod_start_chunks as f32 * ratio).round() as i32,
            lod_levels: self.lod_levels,
        })
    }
}

fn sanitize_render_distance_settings(
    mut settings: RenderDistanceSettings,
) -> RenderDistanceSettings {
    settings.view_distance_chunks = settings.view_distance_chunks.clamp(4, 64);
    settings.lod_start_chunks = settings
        .lod_start_chunks
        .clamp(2, settings.view_distance_chunks - 1);
    settings.lod_levels = settings.lod_levels.clamp(1, 4);
    settings.lod_start_chunks = settings.lod_start_chunks.min(4);
    settings
}

/// Metres of distant terrain built beyond the streamed chunks.
pub fn horizon_range_m() -> u32 { horizon::horizon_range_m() }
pub fn set_horizon_range_m(metres: u32) { horizon::set_horizon_range_m(metres) }
pub const MIN_HORIZON_RANGE_M: u32 = horizon::MIN_HORIZON_RANGE_M;
pub const MAX_HORIZON_RANGE_M: u32 = horizon::FAR_PLANE as u32;

pub fn render_distance_settings() -> RenderDistanceSettings {
    sanitize_render_distance_settings(RenderDistanceSettings {
        view_distance_chunks: VIEW_DISTANCE_CHUNKS_ATOMIC.load(Ordering::Relaxed),
        lod_start_chunks: LOD_START_CHUNKS_ATOMIC.load(Ordering::Relaxed),
        lod_levels: LOD_LEVELS_ATOMIC.load(Ordering::Relaxed) as u8,
    })
}

pub fn set_render_distance_settings(settings: RenderDistanceSettings) {
    let settings = sanitize_render_distance_settings(settings);
    VIEW_DISTANCE_CHUNKS_ATOMIC.store(settings.view_distance_chunks, Ordering::Relaxed);
    LOD_START_CHUNKS_ATOMIC.store(settings.lod_start_chunks, Ordering::Relaxed);
    LOD_LEVELS_ATOMIC.store(settings.lod_levels as u32, Ordering::Relaxed);
}

pub const MAX_TORCH_LIGHTS: usize = 64;

#[derive(Clone, Copy, Debug, Default)]
pub struct ChunkStreamerStats {
    pub cpu_budget_bytes: usize,
    pub gpu_budget_bytes: usize,
    pub budget_deferred: usize,
    pub cpu_evictions: usize,
    pub gpu_evictions: usize,
    pub lod_cache_hits: usize,
    pub lod_cache_bytes: usize,
    pub cpu_resident_bytes: usize,
    pub gpu_resident_bytes: usize,
    pub terrain_buffer_bytes: usize,
    pub queued_mesh_bytes: usize,
    pub upload_staging_bytes: usize,
    pub upload_staging_jobs: usize,
    pub terrain_generated: usize,
    pub terrain_scheduled: usize,
    /// Running totals: ordinary terrain jobs with the simulation-activity scan,
    /// and those deferred by the engine `cull` op `discover_radius`.
    pub discover_scanned: u64,
    pub discover_skipped: u64,
    pub mesh_dispatched: usize,
    pub meshes_uploaded: usize,
    pub uploaded_vertices: usize,
    pub uploaded_indices: usize,
    pub requested: usize,
    pub generating: usize,
    pub meshing: usize,
    pub ready_chunks: usize,
    pub ready_meshes: usize,
    pub pending_schedule: usize,
    pub parked_offscreen: usize,
    /// Report-only wall-time mesh build percentiles over the last 256 accepted chunks.
    pub mesh_ms_p50: f32,
    pub mesh_ms_p95: f32,
    pub mesh_ms_max: f32,
    /// Report-only finished meshes accepted per second (1 s window).
    pub meshes_per_s: f32,
    /// Report-only backlog drain timer (live run, else last finished run).
    pub catch_up_ms: f32,
    pub catch_up_frames: u32,
    pub catch_up_chunks: u32,
    pub catch_up_peak_upload_bytes: usize,
    pub catch_up_active: bool,
    /// Ready meshes the `--upload-budget-kb` byte budget carried to the next frame (0 when uncapped).
    pub deferred_mesh_uploads: usize,
    /// Wall time of this frame's chunk mesh upload drain (ready queue to staged writes).
    pub mesh_upload_ms: f32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct WeatherUploadStats {
    pub clipmap_batches: usize,
    pub dirty_rects: usize,
    pub uploaded_bytes: usize,
    pub cpu_upload_ms: f32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RenderFrameStats {
    pub frame_id: u64,
    pub config_id: u64,
    /// Completed GPU samples, consumed once. Zero means the numeric timing is
    /// retained for the live display only and must not enter an average.
    pub gpu_sample_count: usize,
    pub gpu_sample_frame_id: u64,
    pub gpu_sample_config_id: u64,
    pub surface_acquire_ms: f32,
    pub stream_upload_ms: f32,
    pub shadow_encode_ms: f32,
    pub terrain_encode_ms: f32,
    pub cloud_encode_ms: f32,
    pub ui_encode_ms: f32,
    pub overlay_encode_ms: f32,
    pub submit_ms: f32,
    pub present_ms: f32,
    pub terrain_draw_calls: usize,
    pub terrain_indices: usize,
    pub shadow_draw_calls: usize,
    pub shadow_redraw: bool,
    /// What the shadow pass redrew this frame and why (`shadow::CAUSE_*`).
    pub shadow_trace: shadow::ShadowFrameTrace,
    pub cloud_raymarch_passes: usize,
    pub cloud_temporal_passes: usize,
    pub outline_vertices: usize,
    pub invert_outline_vertices: usize,
    pub ui_vertices: usize,
    pub gpu_pass_total_ms: f32,
    pub gpu_shadow_ms: f32,
    pub gpu_terrain_ms: f32,
    pub gpu_indirect_ms: f32,
    pub gpu_cloud_raymarch_ms: f32,
    pub gpu_cloud_temporal_ms: f32,
    pub gpu_sky_ms: f32,
    pub gpu_sky_probe_ms: f32,
    pub gpu_cloud_composite_ms: f32,
    pub gpu_outline_ms: f32,
    pub gpu_postprocess_ms: f32,
    pub gpu_ui_ms: f32,
    pub gpu_timestamps_supported: bool,
    pub cloud_history_invalidations: usize,
    pub cloud_history_camera_invalidations: usize,
    pub cloud_history_hard_cut_invalidations: usize,
    pub cloud_history_weather_invalidations: usize,
    pub cloud_history_external_invalidations: usize,
    /// `multi_draw_indexed_indirect` runs of this frame's terrain list (0 on the direct path).
    pub terrain_indirect_runs: usize,
    /// Terrain list drew through compacted count draws this frame (frames.csv A/B split).
    pub terrain_compacted: bool,
    /// Terrain list used the ring-bucketed page sort this frame (frames.csv A/B split).
    pub terrain_ring_sort: bool,
    /// Indirect argument slots submitted by this frame's terrain list (0 on the direct path).
    pub terrain_indirect_slots: usize,
    /// Latest GPU-cull readback `[frame, draws tested, survivors]`; held between readbacks.
    pub terrain_cull_readback: Option<[u32; 3]>,
    /// Active pulled-in coarse LOD ring (chunks, 0 = no pull) this frame (frames.csv A/B split).
    pub terrain_coarse_ring_chunks: u32,
    /// Far-region governor level 0..2 this frame (0 while off; frames.csv A/B split).
    pub terrain_far_governor_level: u8,
}

struct ResolvedDraw<'a> {
    page: u32,
    vertices: &'a wgpu::Buffer,
    indices: &'a wgpu::Buffer,
    index_range: std::ops::Range<u32>,
    two_sided: std::ops::Range<u32>,
    base_vertex: i32,
    slot: u32,
}

/// One chunk draw from the live lookups.
macro_rules! chunk_draw {
    ($key:expr, $trans:expr, $cache:expr, $offsets:expr, $xf:expr) => {{
        if $trans.contains(&$key.coord) { continue; }
        let Some(s) = $cache.draw_slice($key.coord) else { continue };
        ResolvedDraw {
            page: s.page,
            vertices: s.vertices,
            indices: s.indices,
            index_range: s.index_range,
            two_sided: s.two_sided,
            base_vertex: s.base_vertex,
            slot: $offsets.slot($key.coord, || $xf($key.coord)),
        }
    }};
}

#[derive(Clone, Copy, Debug, Default)]
struct GpuPassTimings {
    total_ms: f32,
    shadow_ms: f32,
    terrain_ms: f32,
    indirect_ms: f32,
    cloud_raymarch_ms: f32,
    cloud_temporal_ms: f32,
    sky_ms: f32,
    sky_probe_ms: f32,
    cloud_composite_ms: f32,
    outline_ms: f32,
    postprocess_ms: f32,
    ui_ms: f32,
}

#[derive(Clone, Copy, Debug, Default)]
struct CloudHistoryFrameStats {
    invalidations: usize,
    camera_invalidations: usize,
    hard_cut_invalidations: usize,
    weather_invalidations: usize,
    external_invalidations: usize,
}

#[derive(Clone, Copy, Debug)]
enum CloudHistoryInvalidationReason {
    CameraMotion,
    HardCut,
    WeatherUpload,
    External,
}

const GPU_TIMESTAMP_BUFFERED_FRAMES: usize = 8;
const GPU_TIMESTAMP_PASS_COUNT: u32 = GPU_TIMESTAMP_SHADOW_PASS_COUNT + 10;
const GPU_TIMESTAMP_QUERY_COUNT: u32 = GPU_TIMESTAMP_PASS_COUNT * 2;
const GPU_TIMESTAMP_RESULT_BYTES: u64 = GPU_TIMESTAMP_QUERY_COUNT as u64 * wgpu::QUERY_SIZE as u64;
const GPU_TIMESTAMP_RESOLVE_BYTES: u64 = GPU_TIMESTAMP_RESULT_BYTES
    .div_ceil(wgpu::QUERY_RESOLVE_BUFFER_ALIGNMENT)
    * wgpu::QUERY_RESOLVE_BUFFER_ALIGNMENT;
const GPU_TIMESTAMP_SHADOW_PASS_COUNT: u32 = shadow::CASCADE_COUNT as u32;
const GPU_TIMESTAMP_PASS_TERRAIN: u32 = GPU_TIMESTAMP_SHADOW_PASS_COUNT;
const GPU_TIMESTAMP_PASS_CLOUD_RAYMARCH: u32 = GPU_TIMESTAMP_PASS_TERRAIN + 1;
const GPU_TIMESTAMP_PASS_CLOUD_TEMPORAL: u32 = GPU_TIMESTAMP_PASS_TERRAIN + 2;
const GPU_TIMESTAMP_PASS_SKY: u32 = GPU_TIMESTAMP_PASS_TERRAIN + 3;
const GPU_TIMESTAMP_PASS_CLOUD_COMPOSITE: u32 = GPU_TIMESTAMP_PASS_TERRAIN + 4;
const GPU_TIMESTAMP_PASS_OUTLINE: u32 = GPU_TIMESTAMP_PASS_TERRAIN + 5;
const GPU_TIMESTAMP_PASS_UI: u32 = GPU_TIMESTAMP_PASS_TERRAIN + 6;
const GPU_TIMESTAMP_PASS_INDIRECT: u32 = GPU_TIMESTAMP_PASS_TERRAIN + 7;
const GPU_TIMESTAMP_PASS_POSTPROCESS: u32 = GPU_TIMESTAMP_PASS_TERRAIN + 8;
const GPU_TIMESTAMP_PASS_SKY_PROBE: u32 = GPU_TIMESTAMP_PASS_TERRAIN + 9;

fn allocate_pass_timestamp_writes<'a>(
    query_set: Option<&'a wgpu::QuerySet>,
    query_count: &mut u32,
    pass_queries: &mut [Option<(u32, u32)>; GPU_TIMESTAMP_PASS_COUNT as usize],
    pass_index: u32,
) -> Option<wgpu::RenderPassTimestampWrites<'a>> {
    let query_set = query_set?;
    let begin = *query_count;
    let end = begin + 1;
    *query_count += 2;
    pass_queries[pass_index as usize] = Some((begin, end));
    Some(wgpu::RenderPassTimestampWrites {
        query_set,
        beginning_of_pass_write_index: Some(begin),
        end_of_pass_write_index: Some(end),
    })
}

#[derive(Clone, Copy, Debug)]
struct GpuTimestampReadback {
    slot_index: usize,
    submission_id: u64,
    ok: bool,
}

struct GpuProfilerSlot {
    query_set: wgpu::QuerySet,
    resolve_buffer: wgpu::Buffer,
    readback_buffer: wgpu::Buffer,
    pending: bool,
    submission_id: u64,
    frame_id: u64,
    config_id: u64,
    query_count: u32,
    pass_queries: [Option<(u32, u32)>; GPU_TIMESTAMP_PASS_COUNT as usize],
}

#[derive(Debug)]
pub(crate) enum SurfaceFrameError {
    Lost,
    Outdated,
    Timeout,
    Other,
}

impl std::fmt::Display for SurfaceFrameError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{self:?}")
    }
}

impl std::error::Error for SurfaceFrameError {}

// One callback per device, installed before any optional profiler resources.
// A false flag means no loss has been reported, not a GPU-completion fence.
fn acquire_surface_frame(surface:&wgpu::Surface<'_>,lost:&AtomicBool,pacer:&frame_pacer::FramePacer,device:&wgpu::Device)->Result<wgpu::SurfaceTexture,SurfaceFrameError> {
    let _zone = profile_zone::zone("acquire");
    if lost.load(Ordering::Acquire) {return Err(SurfaceFrameError::Lost);}
    let ready = pacer.ready(device);
    if lost.load(Ordering::Acquire) {return Err(SurfaceFrameError::Lost);}
    if !ready { return Err(SurfaceFrameError::Timeout); }
    let result = match surface.get_current_texture() {
        wgpu::CurrentSurfaceTexture::Success(frame) | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => Ok(frame),
        wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => Err(SurfaceFrameError::Timeout),
        wgpu::CurrentSurfaceTexture::Outdated => Err(SurfaceFrameError::Outdated),
        wgpu::CurrentSurfaceTexture::Lost => Err(SurfaceFrameError::Lost),
        wgpu::CurrentSurfaceTexture::Validation => Err(SurfaceFrameError::Other),
    };
    if let Err(error)=&result {
        static FAILURES:std::sync::atomic::AtomicU64=std::sync::atomic::AtomicU64::new(0);
        let count=FAILURES.fetch_add(1,Ordering::Relaxed)+1;
        if count.is_power_of_two() {eprintln!("[surface-acquire] failure={count} error={error:?}");}
    }
    result
}

/// First device-loss report of the process, kept for the crash log: stderr is
/// not visible in normal play.
static DEVICE_LOSS_REPORT: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// wgpu's reason and message for the device loss, if one was reported.
pub fn device_loss_report() -> Option<String> {
    DEVICE_LOSS_REPORT.lock().ok().and_then(|g| g.clone())
}

/// Forget the stored report before the device is rebuilt in session.
pub fn reset_device_loss_report() {
    if let Ok(mut g) = DEVICE_LOSS_REPORT.lock() { *g = None; }
}

fn install_device_loss_signal(device: &wgpu::Device) -> Arc<AtomicBool> {
    let lost = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&lost);
    device.set_device_lost_callback(move |reason, message| {
        if !signal.swap(true, Ordering::AcqRel) {
            eprintln!("[device-lost] reason={reason:?} message={message}");
            if let Ok(mut g) = DEVICE_LOSS_REPORT.lock() {
                if g.is_none() { *g = Some(format!("{reason:?}: {message}")); }
            }
        }
    });
    lost
}

struct GpuProfiler {
    slots: Vec<GpuProfilerSlot>,
    next_slot: usize,
    next_submission_id: u64,
    timestamp_period_ns: f32,
    done_tx: mpsc::Sender<GpuTimestampReadback>,
    done_rx: mpsc::Receiver<GpuTimestampReadback>,
    last_timings: GpuPassTimings,
    completed: VecDeque<GpuTimingSample>,
    device_lost: Arc<AtomicBool>,
    failed: bool,
}

#[derive(Clone, Copy)]
struct GpuTimingSample {
    timings: GpuPassTimings,
    frame_id: u64,
    config_id: u64,
}

impl GpuProfiler {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue, device_lost: Arc<AtomicBool>) -> Option<Self> {
        if !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            return None;
        }

        // Optional diagnostic allocations must not become invalid resources
        // silently published into the next render encoder.
        let internal_scope = device.push_error_scope(wgpu::ErrorFilter::Internal);
        let validation_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let memory_scope = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let (done_tx, done_rx) = mpsc::channel();
        let slots = (0..GPU_TIMESTAMP_BUFFERED_FRAMES)
            .map(|slot_index| {
                let query_set = device.create_query_set(&wgpu::QuerySetDescriptor {
                    label: Some(&format!("gpu timestamp queries {slot_index}")),
                    ty: wgpu::QueryType::Timestamp,
                    count: GPU_TIMESTAMP_QUERY_COUNT,
                });
                let resolve_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(&format!("gpu timestamp resolve {slot_index}")),
                    size: GPU_TIMESTAMP_RESOLVE_BYTES,
                    usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                    mapped_at_creation: false,
                });
                let readback_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(&format!("gpu timestamp readback {slot_index}")),
                    size: GPU_TIMESTAMP_RESOLVE_BYTES,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                });

                GpuProfilerSlot {
                    query_set,
                    resolve_buffer,
                    readback_buffer,
                    pending: false,
                    submission_id: 0,
                    frame_id: 0,
                    config_id: 0,
                    query_count: 0,
                    pass_queries: [None; GPU_TIMESTAMP_PASS_COUNT as usize],
                }
            })
            .collect();

        // These scopes cover resource creation only. Resolve them at startup,
        // never by waiting on a submitted frame in the rendering loop.
        let memory = memory_scope.pop();
        let validation = validation_scope.pop();
        let internal = internal_scope.pop();
        let errors = pollster::block_on(async { [memory.await, validation.await, internal.await] });
        if device_lost.load(Ordering::Acquire) || errors.iter().any(Option::is_some) {
            eprintln!("GPU profiling unavailable: diagnostic resource allocation failed");
            return None;
        }
        Some(Self {
            slots,
            next_slot: 0,
            next_submission_id: 0,
            timestamp_period_ns: queue.get_timestamp_period(),
            done_tx,
            done_rx,
            last_timings: GpuPassTimings::default(),
            completed: VecDeque::with_capacity(GPU_TIMESTAMP_BUFFERED_FRAMES * 2),
            device_lost,
            failed: false,
        })
    }

    fn healthy(&self) -> bool {
        !self.failed && !self.device_lost.load(Ordering::Acquire)
    }

    fn disable(&mut self, reason: &str) {
        if !self.failed {
            eprintln!("GPU profiling disabled: {reason}");
        }
        self.failed = true;
        self.last_timings = GpuPassTimings::default();
        self.completed.clear();
    }

    fn acquire_slot(&mut self) -> Option<usize> {
        if !self.healthy() || self.completed.len() >= GPU_TIMESTAMP_BUFFERED_FRAMES {
            return None;
        }
        for _ in 0..self.slots.len() {
            let slot_index = self.next_slot;
            self.next_slot = (self.next_slot + 1) % self.slots.len();
            if !self.slots[slot_index].pending {
                self.slots[slot_index].query_count = 0;
                self.slots[slot_index].pass_queries = [None; GPU_TIMESTAMP_PASS_COUNT as usize];
                return Some(slot_index);
            }
        }
        None
    }

    fn query_set(&self, slot_index: usize) -> &wgpu::QuerySet {
        &self.slots[slot_index].query_set
    }

    fn resolve_results(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        slot_index: usize,
        query_count: u32,
    ) {
        if query_count == 0 || !self.healthy() {
            return;
        }
        let slot = &self.slots[slot_index];
        encoder.resolve_query_set(&slot.query_set, 0..query_count, &slot.resolve_buffer, 0);
        encoder.copy_buffer_to_buffer(
            &slot.resolve_buffer,
            0,
            &slot.readback_buffer,
            0,
            GPU_TIMESTAMP_RESOLVE_BYTES,
        );
    }

    fn mark_submitted(
        &mut self,
        slot_index: usize,
        query_count: u32,
        pass_queries: [Option<(u32, u32)>; GPU_TIMESTAMP_PASS_COUNT as usize],
        frame_id: u64,
        config_id: u64,
    ) {
        if query_count == 0 || !self.healthy() {
            return;
        }

        let submission_id = self.next_submission_id;
        self.next_submission_id = self.next_submission_id.wrapping_add(1);
        let tx = self.done_tx.clone();
        let slot = &mut self.slots[slot_index];
        slot.pending = true;
        slot.submission_id = submission_id;
        slot.frame_id = frame_id;
        slot.config_id = config_id;
        slot.query_count = query_count;
        slot.pass_queries = pass_queries;
        let requested = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            slot.readback_buffer
                .slice(..GPU_TIMESTAMP_RESULT_BYTES)
                .map_async(wgpu::MapMode::Read, move |result| {
                    let _ = tx.send(GpuTimestampReadback {
                        slot_index,
                        submission_id,
                        ok: result.is_ok(),
                    });
                });
        }));
        if requested.is_err() {
            self.disable("timing map request became invalid");
        }
    }
    fn collect_finished(&mut self, device: &wgpu::Device) -> bool {
        if !self.healthy() {
            self.disable("device lost or profiling unavailable");
            return false;
        }
        if device.poll(wgpu::PollType::Poll).is_err() || !self.healthy() {
            self.disable("device polling failed or device lost");
            return false;
        }
        while let Ok(done) = self.done_rx.try_recv() {
            let Some(slot) = self.slots.get_mut(done.slot_index) else {
                continue;
            };
            if !slot.pending || slot.submission_id != done.submission_id {
                continue;
            }
            slot.pending = false;
            if !done.ok || self.device_lost.load(Ordering::Acquire) {
                // A failed/destroyed mapping is not safe to unmap or recycle.
                self.disable("timing map failed or device lost");
                return false;
            }
            let period = self.timestamp_period_ns;
            let frame_id = slot.frame_id;
            let config_id = slot.config_id;
            // A lost device can invalidate the range after the map callback.
            // Retire the profiler without retrying the invalid mapping.
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mapped = slot
                    .readback_buffer
                    .slice(..GPU_TIMESTAMP_RESULT_BYTES)
                    .get_mapped_range().ok()?;
                let mut raw = [0u64; GPU_TIMESTAMP_QUERY_COUNT as usize];
                if mapped.len() != GPU_TIMESTAMP_RESULT_BYTES as usize {
                    return None;
                }
                for (value, bytes) in raw.iter_mut().zip(mapped.chunks_exact(8)) {
                    let Ok(arr) = <[u8; 8]>::try_from(bytes) else { return None; };
                    *value = u64::from_le_bytes(arr);
                }
                drop(mapped);
                slot.readback_buffer.unmap();
                Some(Self::decode_timings(&raw, &slot.pass_queries, period))
            }));
            match result {
                Ok(Some(timings)) if self.healthy() => {
                    // At most eight pending readbacks can join eight queued
                    // samples. Stop requesting timestamps under backpressure;
                    // gameplay never waits for the optional profiler.
                    self.completed.push_back(GpuTimingSample { timings, frame_id, config_id });
                }
                _ => {
                    self.disable("timing readback invalidated; timing resources retired");
                    return false;
                }
            }
        }
        true
    }
    fn take_sample(&mut self) -> Option<GpuTimingSample> {
        let sample = self.completed.pop_front()?;
        self.last_timings = sample.timings;
        Some(sample)
    }

    fn decode_timings(
        raw: &[u64],
        pass_queries: &[Option<(u32, u32)>; GPU_TIMESTAMP_PASS_COUNT as usize],
        timestamp_period_ns: f32,
    ) -> GpuPassTimings {
        let shadow_ms = (0..GPU_TIMESTAMP_SHADOW_PASS_COUNT)
            .map(|pass_index| {
                Self::pass_duration_ms(raw, pass_queries, pass_index, timestamp_period_ns)
            })
            .sum::<f32>();
        let terrain_ms = Self::pass_duration_ms(
            raw,
            pass_queries,
            GPU_TIMESTAMP_PASS_TERRAIN,
            timestamp_period_ns,
        );
        let indirect_ms = Self::pass_duration_ms(
            raw,
            pass_queries,
            GPU_TIMESTAMP_PASS_INDIRECT,
            timestamp_period_ns,
        );
        let cloud_raymarch_ms = Self::pass_duration_ms(
            raw,
            pass_queries,
            GPU_TIMESTAMP_PASS_CLOUD_RAYMARCH,
            timestamp_period_ns,
        );
        let cloud_temporal_ms = Self::pass_duration_ms(
            raw,
            pass_queries,
            GPU_TIMESTAMP_PASS_CLOUD_TEMPORAL,
            timestamp_period_ns,
        );
        let sky_ms = Self::pass_duration_ms(
            raw,
            pass_queries,
            GPU_TIMESTAMP_PASS_SKY,
            timestamp_period_ns,
        );
        let cloud_composite_ms = Self::pass_duration_ms(
            raw,
            pass_queries,
            GPU_TIMESTAMP_PASS_CLOUD_COMPOSITE,
            timestamp_period_ns,
        );
        let outline_ms = Self::pass_duration_ms(
            raw,
            pass_queries,
            GPU_TIMESTAMP_PASS_OUTLINE,
            timestamp_period_ns,
        );
        let ui_ms = Self::pass_duration_ms(
            raw,
            pass_queries,
            GPU_TIMESTAMP_PASS_UI,
            timestamp_period_ns,
        );

        let postprocess_ms = Self::pass_duration_ms(
            raw, pass_queries, GPU_TIMESTAMP_PASS_POSTPROCESS, timestamp_period_ns,
        );
        let sky_probe_ms = Self::pass_duration_ms(
            raw, pass_queries, GPU_TIMESTAMP_PASS_SKY_PROBE, timestamp_period_ns,
        );
        GpuPassTimings {
            // Keep the legacy subtotal stable for adaptive quality and old benchmarks.
            total_ms: shadow_ms
                + terrain_ms
                + indirect_ms
                + cloud_raymarch_ms
                + cloud_temporal_ms
                + sky_ms
                + cloud_composite_ms
                + outline_ms
                + postprocess_ms
                + ui_ms,
            shadow_ms,
            terrain_ms,
            indirect_ms,
            cloud_raymarch_ms,
            cloud_temporal_ms,
            sky_ms,
            sky_probe_ms,
            cloud_composite_ms,
            outline_ms,
            postprocess_ms,
            ui_ms,
        }
    }

    fn pass_duration_ms(
        raw: &[u64],
        pass_queries: &[Option<(u32, u32)>; GPU_TIMESTAMP_PASS_COUNT as usize],
        pass_index: u32,
        timestamp_period_ns: f32,
    ) -> f32 {
        let Some((begin_index, end_index)) = pass_queries[pass_index as usize] else {
            return 0.0;
        };
        let begin = raw[begin_index as usize];
        let end = raw[end_index as usize];
        if end <= begin {
            return 0.0;
        }

        ((end - begin) as f64 * timestamp_period_ns as f64 / 1_000_000.0) as f32
    }
}

// Deterministic spatial integration. Temporal reprojection remains
// available for diagnostics, but an estimated volume depth can drag unrelated
// cloud samples together during translation. The default uses the current frame.
static CLOUD_RENDER_SCALE: AtomicU32 = AtomicU32::new(4);
/// Requested divisor: 2 = Ultra, 3 = High, 4 = Balanced.
/// Extra divisor added by the adaptive cloud governor (0 = none).
static CLOUD_AUTO_BUMP: AtomicU32 = AtomicU32::new(0);
static CLOUD_ADAPTIVE_ENABLED: AtomicBool = AtomicBool::new(true);
static CLOUDS_ENABLED: AtomicBool = AtomicBool::new(true);
/// Clouds cut by automatic quality for this session only; the saved choice stays on.
static CLOUDS_CUT: AtomicBool = AtomicBool::new(false);
static INTEGRATED_GPU: AtomicBool = AtomicBool::new(false);

/// The selected adapter shares system memory and power with the CPU (or is a
/// software rasterizer). Known once the GPU is initialised.
pub fn integrated_gpu() -> bool {
    INTEGRATED_GPU.load(Ordering::Relaxed)
}

/// Depth-only terrain prepass: the single shipped path, on for every adapter
/// (the AXIOM_TERRAIN_PREPASS switch was removed, ENG-REN-CAL016).
pub fn terrain_prepass() -> bool {
    crate::low_spec::lean_paths().terrain_prepass
}

/// System `terrain_near_first` (assets/systems.ron, default off): terrain draws in
/// chunk rings near to far and the depth prepass is skipped. Off until a world publishes.
pub fn terrain_near_first() -> bool {
    LOW_POWER_TERRAIN.load(std::sync::atomic::Ordering::Relaxed)
        || (crate::world::systems::published_some_off()
            && crate::world::systems::Systems::active().enabled("terrain_near_first"))
}

/// Preference `low_power_terrain` (default off).
static LOW_POWER_TERRAIN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Projected-size cull threshold (px) the preference applies, same as the settings toggle.
const LOW_POWER_MIN_PROJ_PX: f32 = 6.0;
/// Coarse ring bias steps (4 chunks each) the preference applies.
const LOW_POWER_COARSE_RING_BIAS: u32 = 1;
/// Cutout (tuft) draw distance cap in metres the preference applies.
const LOW_POWER_CUTOUT_RANGE_M: f32 = 192.0;
/// Terrain GPU stage budget (ms) for the adaptive outer ring cap the preference applies.
const LOW_POWER_RING_BUDGET_MS: f32 = 8.0;
/// Chunk mesh upload budget (KiB per 60 fps frame) the preference applies when the
/// slider and flag leave the budget off.
const LOW_POWER_UPLOAD_BUDGET_KIB: usize = 2048;
/// Ground-detail (blade/detritus) meshing range in metres the preference applies
/// when neither `--terrain-detail-range-m` nor a live op value sets one.
const LOW_POWER_DETAIL_RANGE_M: f32 = 192.0;
/// Main-list water draw range in metres the preference applies when neither
/// `--terrain-translucent-range-m` nor a live op value sets one.
const LOW_POWER_TRANSLUCENT_RANGE_M: f32 = 256.0;
/// Far shadow cascade redraw cadence (frames) the preference applies while the
/// launch flag and live op leave it at 1 (every frame).
const LOW_POWER_FAR_SHADOW_CADENCE: u8 = 2;
/// Far sparse-chunk cull threshold (indices, chunks wholly past 64 m) the preference
/// applies while `--terrain-far-min-indices` and a live op value leave it off.
const LOW_POWER_FAR_MIN_INDICES: u32 = 24;
/// True while the preference itself turned the adaptive indirect cadence on (so off
/// clears only its own override, never a flag or op choice).
static LOW_POWER_SET_INDIRECT_CADENCE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Preference `low_power_terrain`: turns the landed far-terrain savers on together
/// through their live overrides, so their own saved preferences stay untouched.
/// Off (default) only clears overrides this preference set, keeping the old path.
/// The upload byte budget applies as an unsaved fallback only while the slider and
/// flag leave it off. The prepass near-ring cap (launch flag only) is left out: the
/// near-first order this preference enables already skips the prepass. The far
/// shadow cascade cadence (2) is a fallback only while flag and op leave it at 1.
pub fn set_low_power_terrain(on: bool) {
    let was = LOW_POWER_TERRAIN.swap(on, std::sync::atomic::Ordering::Relaxed);
    if on {
        streaming::set_terrain_min_proj_px(Some(LOW_POWER_MIN_PROJ_PX));
        streaming::set_terrain_coarse_ring_bias_live(Some(LOW_POWER_COARSE_RING_BIAS));
        streaming::set_terrain_cutout_range_live(Some(LOW_POWER_CUTOUT_RANGE_M));
        streaming::set_terrain_ring_budget_live(Some(LOW_POWER_RING_BUDGET_MS));
        streaming::set_upload_budget_pref_kib(LOW_POWER_UPLOAD_BUDGET_KIB);
        // Ground-detail range cap: a fallback only while the launch flag and a live
        // op value leave it off, so an explicit range always wins.
        if !streaming::terrain_detail_range_live() && streaming::terrain_detail_launch_m() <= 0.0 {
            streaming::set_terrain_detail_range_live(Some(LOW_POWER_DETAIL_RANGE_M));
        }
        // Water distance cap: same fallback rule, an explicit range always wins.
        if !streaming::terrain_translucent_range_live() && streaming::terrain_translucent_launch_m() <= 0.0 {
            streaming::set_terrain_translucent_range_live(Some(LOW_POWER_TRANSLUCENT_RANGE_M));
        }
        // Far shadow cascade cadence: fallback only while still every frame.
        if shadow::far_cascade_cadence() <= 1 {
            shadow::set_far_cascade_cadence(LOW_POWER_FAR_SHADOW_CADENCE);
        }
        // Far sparse-chunk cull: fallback only while flag and live op leave it off.
        if streaming::gpu_cull::far_min_indices() == 0
            && streaming::gpu_cull::far_min_indices_source() == "flag"
        {
            streaming::gpu_cull::set_far_min_indices_live(Some(LOW_POWER_FAR_MIN_INDICES));
        }
        // Adaptive indirect gather cadence: fallback only while flag and op leave it off.
        if !indirect::adaptive_indirect_cadence() {
            indirect::set_adaptive_indirect_cadence_live(Some(true));
            LOW_POWER_SET_INDIRECT_CADENCE.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    } else if was {
        if LOW_POWER_SET_INDIRECT_CADENCE.swap(false, std::sync::atomic::Ordering::Relaxed)
            && indirect::adaptive_indirect_cadence()
        {
            indirect::set_adaptive_indirect_cadence_live(None);
        }
        if streaming::gpu_cull::far_min_indices_source() == "live"
            && streaming::gpu_cull::far_min_indices() == LOW_POWER_FAR_MIN_INDICES
        {
            streaming::gpu_cull::set_far_min_indices_live(None);
        }
        if shadow::far_cascade_cadence() == LOW_POWER_FAR_SHADOW_CADENCE {
            shadow::set_far_cascade_cadence(1);
        }
        if streaming::terrain_translucent_range_live()
            && streaming::terrain_translucent_range_m() == LOW_POWER_TRANSLUCENT_RANGE_M
        {
            streaming::set_terrain_translucent_range_live(None);
        }
        if streaming::terrain_detail_range_live()
            && streaming::terrain_detail_range_m() == LOW_POWER_DETAIL_RANGE_M
        {
            streaming::set_terrain_detail_range_live(None);
        }
        streaming::set_terrain_min_proj_px(None);
        streaming::set_terrain_coarse_ring_bias_live(None);
        streaming::set_terrain_cutout_range_live(None);
        streaming::set_terrain_ring_budget_live(None);
        streaming::set_upload_budget_pref_kib(0);
    }
}
pub fn low_power_terrain() -> bool { LOW_POWER_TERRAIN.load(std::sync::atomic::Ordering::Relaxed) }

/// `terrain_savers` (name -> active) for the `terrain_cost_split` engine op.
pub(crate) fn terrain_savers() -> serde_json::Value {
    serde_json::json!({
        "preference": low_power_terrain(),
        "near_first_order": terrain_near_first(),
        "projected_size_cull": streaming::gpu_cull::min_proj_px() > 0.0,
        "coarse_ring_bias": streaming::terrain_coarse_ring_bias_pref() > 0
            || low_power_terrain(),
        "cutout_distance_cap": streaming::terrain_cutout_range_m() > 0.0,
        "adaptive_outer_ring_cap": streaming::terrain_ring_budget_ms() > 0.0,
        "upload_byte_budget": streaming::upload_budget_effective_kib() > 0,
        "prepass_near_ring_cap": terrain_prepass_range_chunks() > 0,
        "prepass_distance_cutoff": frame_pacer::terrain_prepass_cutoff_enabled(),
        "near_depth_prepass_only": near_depth_prepass_only(),
        "ground_detail_range_cap": streaming::terrain_detail_range_m() > 0.0,
        "translucent_distance_cap": streaming::terrain_translucent_range_m() > 0.0,
        // Report-only: front-to-back overrides near-first order, so the preference
        // leaves it off. Far shadow cadence > 1 is applied as a fallback by the preference.
        "front_to_back_order": streaming::indirect_draws::front_to_back_on(),
        "far_shadow_cadence": shadow::far_cascade_cadence() > 1,
        "far_sparse_chunk_cull": streaming::gpu_cull::far_min_indices() > 0,
        "adaptive_indirect_cadence": indirect::adaptive_indirect_cadence(),
    })
}

/// Preference `terrain_prepass_cutoff` (default off): same as `--terrain-prepass-cutoff`.
pub fn set_terrain_prepass_cutoff(on: bool) { frame_pacer::set_terrain_prepass_cutoff_pref(on) }
pub fn terrain_prepass_cutoff() -> bool { frame_pacer::terrain_prepass_cutoff_pref() }
/// Live cutoff range for the `terrain_cost_split` op (unsaved; 0 = default 28, else 4..=64).
pub(crate) fn set_terrain_prepass_cutoff_range_live(chunks: u32) { frame_pacer::set_prepass_cutoff_range_live(chunks) }

/// Preference `terrain_prepass_auto` (default off = prepass always on).
pub fn set_terrain_prepass_auto(on: bool) { terrain_cost_split::set_prepass_auto(on) }
pub fn terrain_prepass_auto() -> bool { terrain_cost_split::prepass_auto_on() }
/// `prepass_auto` report for the inspect `culling` section.
pub fn terrain_prepass_auto_report() -> serde_json::Value { terrain_cost_split::prepass_auto_report() }

/// Depth prepass range in chunks (Chebyshev from the eye chunk); 0 = every chunk
/// (the old path). Set by the low-spec preset (12) or AXIOM_TERRAIN_PREPASS_RANGE.
/// The session switch `VOXEL_PREPASS_RANGE_FLIP` (capture_switch_ab) swaps a resolved
/// range for unlimited and unlimited for the low-spec value, so one session can A/B both.
/// `--terrain-prepass-range=N` (parsed once) overrides the resolved range, so the owner
/// can sweep N without a variable; with the flip on it swaps N against unlimited.
pub fn terrain_prepass_range_chunks() -> u32 {
    // `--near-depth-prepass-only` stands in for an absent `--terrain-prepass-range`:
    // the depth prepass keeps chunks within 64 m and farther chunks draw once in the main pass.
    let flag = terrain_prepass_range_flag().or_else(|| near_depth_prepass_only().then_some(NEAR_DEPTH_PREPASS_CHUNKS));
    // `--terrain-prepass-cutoff` fills an unlimited resolved range (0 when off).
    let resolved = flag.unwrap_or_else(|| match crate::low_spec::lean_paths().terrain_prepass_range_chunks {
        0 => frame_pacer::prepass_max_dist_chunks(),
        n => frame_pacer::pacer_far_prepass_cap(n),
    });
    if !crate::dev_switches::is_set("VOXEL_PREPASS_RANGE_FLIP") {
        return resolved;
    }
    let capped = flag.filter(|n| *n > 0).unwrap_or(crate::low_spec::LeanPaths::LOW.terrain_prepass_range_chunks);
    if resolved == 0 { capped } else { 0 }
}

/// Prepass range for `--near-depth-prepass-only`: 64 m in chunks at 1 m voxels
/// (Chebyshev from the eye chunk), at least one chunk.
/// Chunk-centre distance limit for `--near-depth-prepass-only` (metres).
pub(crate) const NEAR_DEPTH_PREPASS_M: f64 = 64.0;
pub(crate) const NEAR_DEPTH_PREPASS_CHUNKS: u32 = if CHUNK_SIZE >= 64 { 1 } else { (64 / CHUNK_SIZE) as u32 };

/// `--near-depth-prepass-only` startup flag, parsed once (default off = old path).
/// A live `terrain_cost_split` override (`set_near_depth_prepass_only_live`) wins over it.
pub fn near_depth_prepass_only() -> bool {
    match NEAR_DEPTH_PREPASS_LIVE.load(std::sync::atomic::Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => near_depth_prepass_only_flag(),
    }
}

fn near_depth_prepass_only_flag() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--near-depth-prepass-only"))
}

/// Session override for `--near-depth-prepass-only`: 0 = follow the flag, 1 = off, 2 = on.
static NEAR_DEPTH_PREPASS_LIVE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Set (`Some`) or clear (`None`) the unsaved session override.
pub(crate) fn set_near_depth_prepass_only_live(on: Option<bool>) {
    let v = match on { None => 0, Some(false) => 1, Some(true) => 2 };
    NEAR_DEPTH_PREPASS_LIVE.store(v, std::sync::atomic::Ordering::Relaxed);
}

/// "live" when the session override is set, else "flag".
pub(crate) fn near_depth_prepass_only_source() -> &'static str {
    if NEAR_DEPTH_PREPASS_LIVE.load(std::sync::atomic::Ordering::Relaxed) == 0 { "flag" } else { "live" }
}

/// `--terrain-prepass-range=N` startup flag, parsed once (clamped to 1024); None when absent.
pub fn terrain_prepass_range_flag() -> Option<u32> {
    static N: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    *N.get_or_init(|| std::env::args()
        .find_map(|a| a.strip_prefix("--terrain-prepass-range=").and_then(|v| v.trim().parse::<u32>().ok()))
        .map(|v| v.min(1024)))
}

/// `--near-terrain-max-chunks=N` startup flag, parsed once: full-mesh opaque chunks
/// are drawn only within N chunks (Chebyshev from the eye chunk) and the far-voxel
/// ring starts at N-2. 0 or absent = every chunk (the old path).
pub fn near_terrain_max_chunks() -> u32 {
    static N: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *N.get_or_init(|| std::env::args()
        .find_map(|a| a.strip_prefix("--near-terrain-max-chunks=").and_then(|v| v.trim().parse::<u32>().ok()))
        .map_or(0, |v| v.min(1024)))
}

/// Cap the draw loop applies this frame: the startup cap, or 0 while the session
/// switch `VOXEL_NEAR_CAP_OFF` (capture_switch_ab) is on, so one session can A/B
/// N against full view distance. A ring that exists only for the cap is hidden then
/// (`far_voxels::ring_drawn`); an explicit `VOXEL_FAR_VOXELS` ring stays drawn.
pub fn near_terrain_live_cap() -> u32 {
    if crate::dev_switches::is_set("VOXEL_NEAR_CAP_OFF") { 0 } else { near_terrain_max_chunks() }
}

/// Chunks the near-terrain cap left out of the last rendered frame.
static NEAR_TERRAIN_SKIPPED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub(crate) fn near_terrain_skipped_chunks() -> usize { NEAR_TERRAIN_SKIPPED.load(Ordering::Relaxed) }

/// Chunks the depth-prepass range cap left to the main pass in the last rendered frame.
static PREPASS_SKIPPED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub(crate) fn prepass_skipped_chunks() -> usize { PREPASS_SKIPPED.load(Ordering::Relaxed) }
/// Prepass path of the last frame: 0 none (no prepass / no frame), 1 direct (range applied),
/// 2 multidraw (indirect list drawn whole; only taken with no range cap).
static PREPASS_PATH: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// "none", "direct" or "multidraw" for the `terrain_cost_split` prepass_range report.
pub(crate) fn prepass_last_path() -> &'static str {
    match PREPASS_PATH.load(Ordering::Relaxed) { 1 => "direct", 2 => "multidraw", _ => "none" }
}
/// True when the last frame's prepass honoured the range cap (direct path).
pub(crate) fn prepass_range_applied() -> bool { PREPASS_PATH.load(Ordering::Relaxed) == 1 }
/// True when the last frame had indirect multidraw available but the prepass range cap
/// forced the per-chunk direct path (the cap costs multidraw; report-only).
static PREPASS_MULTIDRAW_FORFEITED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub(crate) fn prepass_multidraw_forfeited() -> bool { PREPASS_MULTIDRAW_FORFEITED.load(Ordering::Relaxed) }

/// Opt-in cheaper low-layer cloud march (bit 3 of scene_seed.w).
pub fn cloud_lean_march() -> bool {
    crate::low_spec::lean_live().cloud_lean_march
}

/// Opt-in: skip cloud layers behind an almost opaque one (bit 4 of scene_seed.w).
pub fn cloud_layer_occlusion_skip() -> bool {
    CLOUD_LAYER_SKIP.load(std::sync::atomic::Ordering::Relaxed)
}

static CLOUD_LAYER_SKIP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Startup/settings setter for the cloud layer skip; defaults off.
pub fn set_cloud_layer_skip(on: bool) {
    CLOUD_LAYER_SKIP.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Opt-in: restore per-material relief in natural_surface_blended (bit 7 of scene_seed.w).
pub fn terrain_surface_relief_enabled() -> bool {
    TERRAIN_RELIEF.load(std::sync::atomic::Ordering::Relaxed)
}

static TERRAIN_RELIEF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Startup/settings setter for natural terrain surface relief; defaults off.
pub fn set_terrain_surface_relief(on: bool) {
    TERRAIN_RELIEF.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Opt-in lean terrain: depth prepass plus a steeper far-LOD plan (AXIOM_TERRAIN_LEAN=1); off by default.
pub fn terrain_lean() -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    if TERRAIN_LEAN_AB.load(Relaxed) {
        return TERRAIN_LEAN_RUNTIME.load(Relaxed);
    }
    terrain_lean_env()
}

fn terrain_lean_env() -> bool {
    crate::low_spec::lean_paths().terrain_lean
}

static TERRAIN_LEAN_AB: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static TERRAIN_LEAN_RUNTIME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Benchmark A/B for lean terrain: call before the renderer is built.
pub fn enable_terrain_lean_ab() {
    TERRAIN_LEAN_AB.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Switches lean terrain at runtime; only effective after `enable_terrain_lean_ab`.
pub fn set_terrain_lean(on: bool) {
    TERRAIN_LEAN_RUNTIME.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Opt-in: merge adjacent horizon batches into one draw (AXIOM_HORIZON_MERGE=1); off by default.
pub fn horizon_merge() -> bool {
    crate::low_spec::lean_live().horizon_merge
}

/// Integrated-GPU shading tier: `LEAN_SHADING` in world_shader.wgsl, analytic
/// exposure (no meter), no bloom or SSAO, and a smaller torch-light budget.
/// Discrete adapters get the full path. `VOXEL_LEAN_SHADING=0|1` overrides it
/// for comparisons; the adapter default is read live, not cached, so a call
/// before the GPU is initialised cannot pin the wrong tier.
pub fn lean_shading() -> bool {
    static FORCED: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    FORCED
        .get_or_init(|| match crate::dev_switches::get("VOXEL_LEAN_SHADING") {
            Some("1") => Some(true),
            Some("0") => Some(false),
            _ => None,
        })
        .unwrap_or_else(integrated_gpu)
}

/// `VOXEL_TERRAIN_SKIP=torches,fog` turns terrain fragment stages off (profiling only).
/// Unset means no change. Active skips print once.
fn terrain_skip(stage: &str) -> bool {
    static SKIPS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    SKIPS
        .get_or_init(|| {
            let v: Vec<String> = crate::dev_switches::get("VOXEL_TERRAIN_SKIP")
                .unwrap_or_default()
                .split(',')
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| matches!(s.as_str(), "torches" | "fog" | "ambient" | "materials"))
                .collect();
            if !v.is_empty() {
                eprintln!("terrain skip active: {}", v.join(","));
            }
            v
        })
        .iter()
        .any(|s| s == stage)
}

/// Nearest world lights uploaded per frame. Every terrain pixel tests each one.
pub fn torch_light_budget() -> usize {
    if lean_shading() { 8 } else { MAX_TORCH_LIGHTS }
}

/// Player setting. Off skips the raymarch and reports a cloudless sky to every
/// shader (no coverage, no storm, no terrain cloud shadow or cloud fog).
pub fn clouds_enabled() -> bool {
    CLOUDS_ENABLED.load(Ordering::Relaxed) && !CLOUDS_CUT.load(Ordering::Relaxed)
}
/// The player's choice. Settings writes the shown state back every frame, so an
/// unchanged value must not turn a session cut into a saved choice.
pub fn set_clouds_enabled(enabled: bool) {
    if enabled != clouds_enabled() {
        CLOUDS_ENABLED.store(enabled, Ordering::Relaxed);
        CLOUDS_CUT.store(false, Ordering::Relaxed);
    }
}
/// Clouds off until restart or until the player turns them on; not saved.
pub fn cut_clouds_for_session() {
    CLOUDS_CUT.store(true, Ordering::Relaxed);
}
/// The saved setting, ignoring a session cut.
pub fn clouds_chosen() -> bool {
    CLOUDS_ENABLED.load(Ordering::Relaxed)
}
fn draw_clouds() -> bool {
    clouds_enabled() && !render_isolation().skip_clouds
}

/// Controlled reviews must compare the same quality even when their GPU cost differs.
pub fn set_cloud_adaptive_enabled(enabled: bool) {
    CLOUD_ADAPTIVE_ENABLED.store(enabled, Ordering::Relaxed);
    if !enabled { CLOUD_AUTO_BUMP.store(0, Ordering::Relaxed); }
}

pub fn cloud_render_scale() -> u32 {
    CLOUD_RENDER_SCALE.load(Ordering::Relaxed)
}
pub fn set_cloud_render_scale(scale: u32) {
    CLOUD_RENDER_SCALE.store(scale.clamp(2, 4), Ordering::Relaxed);
}
/// Preserve the normal 640x360 quality floor at the requested setting. Sustained
/// GPU overload may temporarily use a 426x240 floor instead; otherwise the
/// governor's requests are clamped away at 720p/1080p and cannot relieve load.
///
/// `width` and `height` are the scene size (see `scene_dims`). The 360-row floor
/// scales with the render resolution, so a smaller scene gets a proportionally
/// smaller cloud image and the clouds cost less in step with everything else.
pub fn effective_cloud_render_scale(width: u32, height: u32) -> u32 {
    if integrated_gpu() || crate::low_spec::active() {
        // Bound ray count from the first frame on shared-memory adapters.
        // The full-resolution composite still depth-tests the reconstructed cloud.
        let budget = width.div_ceil(256).max(height.div_ceil(144));
        return cloud_render_scale().max(budget).max(3).min(8);
    }
    let percent = scene_scale_percent();
    let fraction = percent as f32 / 100.0;
    let divisor = |size: u32, floor: f32| {
        let ratio = size as f32 / (floor * fraction);
        // At full resolution keep the long-standing whole-number floor exactly.
        (if percent >= 100 { ratio.floor() } else { ratio.round() }) as u32
    };
    let normal_maximum = divisor(height, 240.0).min(divisor(width, 426.0)).clamp(1, 4);
    let base = cloud_render_scale().min(normal_maximum);
    // Lean terrain mode: one coarser cloud divisor (opt-in, default off).
    let lean = u32::from(terrain_lean() && base < 4);
    let base = base + lean;
    let bump = CLOUD_AUTO_BUMP.load(Ordering::Relaxed);
    if bump == 0 { return base; }
    let adaptive_maximum = divisor(height, 240.0).min(divisor(width, 426.0)).clamp(1, 6);
    (base + bump).min(adaptive_maximum)
}
/// Divisor request including the governor's bump and the render resolution,
/// used to notice changes that need the scene targets rebuilt.
fn cloud_scale_request(width: u32, height: u32) -> u32 {
    let (width, height) = scene_dims(width, height);
    // Recreate targets only when their effective dimensions change. A governor
    // step clipped by the minimum image size must not cause a full resize hitch.
    effective_cloud_render_scale(width, height) + scene_scale_percent() * 8
}

/// Internal render resolution as a percentage of the window. The 3D scene (terrain,
/// sky, clouds, depth) is drawn at this size and the resolve pass scales it up to
/// the window; the UI and text stay at native resolution.
static SCENE_SCALE_PERCENT: AtomicU32 = AtomicU32::new(100);
pub const MIN_SCENE_SCALE_PERCENT: u32 = 50;
pub const MIN_SCENE_SCALE_WEAK_PERCENT: u32 = 33;
/// Lowest allowed render scale: one third on weak hardware, half elsewhere.
pub fn min_scene_scale() -> u32 {
    if crate::low_spec::weak() || crate::low_spec::active() { MIN_SCENE_SCALE_WEAK_PERCENT } else { MIN_SCENE_SCALE_PERCENT }
}
pub fn scene_scale_percent() -> u32 {
    SCENE_SCALE_PERCENT.load(Ordering::Relaxed)
}
pub fn set_scene_scale_percent(percent: u32) {
    SCENE_SCALE_PERCENT.store(percent.clamp(min_scene_scale(), 100), Ordering::Relaxed);
}
/// The window size scaled by the render resolution, never below 320x180 (or the
/// window itself when that is smaller).
pub(crate) fn scene_dims(width: u32, height: u32) -> (u32, u32) {
    let percent = scene_scale_percent().clamp(min_scene_scale(), 100);
    if percent >= 100 {
        return (width.max(1), height.max(1));
    }
    let scaled = |size: u32, floor: u32| ((size * percent + 50) / 100).max(floor.min(size)).max(1);
    (scaled(width, 320), scaled(height, 180))
}
/// A copy of the surface configuration at the scene size.
pub(crate) fn scene_config(config: &wgpu::SurfaceConfiguration) -> wgpu::SurfaceConfiguration {
    let (width, height) = scene_dims(config.width, config.height);
    let mut scene = config.clone();
    scene.width = width;
    scene.height = height;
    scene
}
const CLOUD_TEMPORAL_ENABLED: bool = false;

#[derive(Clone, Copy, Default)]
struct RenderIsolation {
    skip_clouds: bool,
    skip_horizon: bool,
    skip_horizon_work: bool,
}

fn render_isolation() -> RenderIsolation {
    static OPTIONS: std::sync::OnceLock<RenderIsolation> = std::sync::OnceLock::new();
    *OPTIONS.get_or_init(|| RenderIsolation {
        skip_clouds: crate::dev_switches::is("VOXEL_REVIEW_SKIP_CLOUDS", "1"),
        skip_horizon: crate::low_spec::active()
            || crate::dev_switches::is("VOXEL_REVIEW_SKIP_HORIZON", "1"),
        skip_horizon_work: crate::dev_switches::is("VOXEL_REVIEW_SKIP_HORIZON_WORK", "1"),
    })
}

use crate::shader_sources::{LINE_SHADER, SHADOW_SHADER, UI_SHADER};

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct CameraUniform {
    view_proj: [[f32; 4]; 4],
    camera_pos: [f32; 4],
    inv_view_proj: [[f32; 4]; 4],
    world_params: [f32; 4],
    prev_view_proj: [[f32; 4]; 4],
    camera_forward: [f32; 4],
    ray_right: [f32; 4],
    ray_up: [f32; 4],
    previous_camera_pos: [f32; 4],
    scene_seed: [u32; 4],
    /// x: conservative published resident coverage in metres. A negative
    /// value means "no override"; zero means no resident mesh is published.
    coverage: [f32; 4],
    resident_coverage: coverage::ResidentCoverage,
    /// xyz: `RenderOrigin` in voxels, the frame chunk vertices are drawn in.
    render_origin: [i32; 4],
    /// xyz: eye minus render origin, metres, less the view residual.
    eye_from_origin: [f32; 4],
    planet: [[f32; 4]; 8],
    /// Portal destination clip plane, eye-relative; zero in the primary view.
    portal_clip: [f32; 4],
    /// Chart shear undo around the eye, as `planet_frame::Eye::shader_rows`.
    planet_flat: [[f32; 4]; 3],
    /// Eye direction to fixed star axes, `planet::sky_axes`; zero: identity.
    sky_axes: [[f32; 4]; 3],
    terrain_arrival: coverage::TerrainArrival,
    reflection_plane: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct LightingUniform {
    sun_dir_intensity: [f32; 4],
    moon_dir_intensity: [f32; 4],
    sun_color_daylight: [f32; 4],
    moon_color_twilight: [f32; 4],
    ambient_exposure: [f32; 4],
    sky_top_saturation: [f32; 4],
    /// xyz: horizon sky colour. w: distant terrain range in metres, zero
    /// when no backdrop is drawn; the world shader closes its far edge there.
    sky_horizon_reserved: [f32; 4],
    fog_color_density: [f32; 4],
    fog_params: [f32; 4],
    weather_globals: [[f32; 4]; 4],
    cloud_authoring: [[f32; 4]; 2],
    weather_clip_regions: [[f32; 4]; WEATHER_CLIPMAP_LEVEL_COUNT],
    weather_clip_summaries: [[f32; 4]; WEATHER_CLIPMAP_LEVEL_COUNT],
    held_torch_pos_radius: [f32; 4],
    held_torch_color_strength: [f32; 4],
    torch_meta: [f32; 4],
    torch_positions: [[f32; 4]; MAX_TORCH_LIGHTS],
    torch_colors: [[f32; 4]; MAX_TORCH_LIGHTS],
    material_tints: [[f32; 4]; 256],
    material_properties: [[f32; 4]; 256],
    surface_weather: [f32; 4],
    /// cosmos chamber, aurora, meteor shower, rainbow.
    mood: [f32; 4],
    /// fireflies, pollen, diamond dust, embers.
    ambience: [f32; 4],
    biome_ambience: [f32; 4],
    mana_ambience: [f32; 4],
    location_mood: [f32; 4],
    /// Three linear palette colours, flow controls, then detail controls.
    magic: [[f32; 4]; 5],
    /// `SkyArt::lighting_words`: solar disc, sky grade and cloud art controls.
    sky_art: [[f32; 4]; 2],
    torch_group_bounds: [[f32; 4]; 16],
    /// `LightingState::realm`: sunless-realm fill, air, glow pools and shaft.
    realm: [[f32; 4]; 12],
    // Two placed flame bitsets, the held flag, and the bounce patch count.
    local_light_meta: [u32; 4],
    bounce_positions: [[f32; 4]; torch_bounce::CAPACITY],
    bounce_radiance: [[f32; 4]; torch_bounce::CAPACITY],
    /// xyz is the grid minimum in metres. w is one when the grid is populated.
    torch_grid_origin: [f32; 4],
    /// Lit steam, filtered impact strokes, foliage preview, packed foliage season.
    effects: [u32; 4],
    torch_grid_masks: [[u32; 4]; TORCH_GRID_PACKED_CELLS],
    fire_style: [[f32; 4]; 5],
    fire_temperatures: [[f32; 4]; 16],
    /// `LightingState::cloud_palette`: biome tints for occluded and sunlit cloud.
    cloud_palette: [[f32; 4]; 2],
}

const TORCH_GRID_EDGE_M: f32 = 8.0;
const TORCH_GRID_DIMS: [usize; 3] = [8, 4, 8];
const TORCH_GRID_PACKED_CELLS: usize = TORCH_GRID_DIMS[0] * TORCH_GRID_DIMS[1] * TORCH_GRID_DIMS[2] / 2;
const _: () = assert!(std::mem::size_of::<LightingUniform>() <= 16 * 1024);

fn bin_torch_lights(uniform: &mut LightingUniform, eye: Vec3) {
    let count = uniform.torch_meta[0] as usize;
    if count < 8 || !eye.is_finite() {
        return;
    }
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ENABLED.get_or_init(|| !crate::dev_switches::is("VOXEL_TORCH_GRID", "0")) {
        return;
    }

    let half = Vec3::new(4.0, 2.0, 4.0);
    let origin = ((eye / TORCH_GRID_EDGE_M).floor() - half) * TORCH_GRID_EDGE_M;
    uniform.torch_grid_origin = origin.extend(1.0).to_array();
    for i in 0..count {
        let [x, y, z, radius] = uniform.torch_positions[i];
        if radius <= 0.0 || uniform.torch_colors[i][3] <= 0.0 {
            continue;
        }
        let center = Vec3::new(x, y, z) - origin;
        let radius = Vec3::splat(radius);
        let min = ((center - radius) / TORCH_GRID_EDGE_M).floor().as_ivec3();
        let max = ((center + radius) / TORCH_GRID_EDGE_M).floor().as_ivec3();
        for z in min.z.max(0)..=max.z.min(TORCH_GRID_DIMS[2] as i32 - 1) {
            for y in min.y.max(0)..=max.y.min(TORCH_GRID_DIMS[1] as i32 - 1) {
                for x in min.x.max(0)..=max.x.min(TORCH_GRID_DIMS[0] as i32 - 1) {
                    let index = x as usize + TORCH_GRID_DIMS[0] * (y as usize + TORCH_GRID_DIMS[1] * z as usize);
                    uniform.torch_grid_masks[index / 2][(index % 2) * 2 + i / 32] |= 1 << (i % 32);
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct CloudWeatherUniformState {
    regions: [[f32; 4]; WEATHER_CLIPMAP_LEVEL_COUNT],
    summaries: [[f32; 4]; WEATHER_CLIPMAP_LEVEL_COUNT],
}

impl Default for CloudWeatherUniformState {
    fn default() -> Self {
        Self {
            regions: [[0.0, 0.0, 1.0, 1.0]; WEATHER_CLIPMAP_LEVEL_COUNT],
            summaries: [[1.0, 0.0, 0.0, 0.0]; WEATHER_CLIPMAP_LEVEL_COUNT],
        }
    }
}

fn cloud_weather_uniform_state(
    weather_field: Option<&CloudWeatherField>,
) -> CloudWeatherUniformState {
    let Some(weather_field) = weather_field else {
        return CloudWeatherUniformState::default();
    };
    let meta = weather_field.gpu_meta();
    let mut state = CloudWeatherUniformState {
        regions: std::array::from_fn(|level| {
            [
                meta[level].origin_x,
                meta[level].origin_z,
                meta[level].span_m,
                meta[level].span_m.recip(),
            ]
        }),
        summaries: std::array::from_fn(|level| {
            [
                meta[level].resolution,
                meta[level].avg_coverage,
                meta[level].avg_storm,
                meta[level].avg_precipitation,
            ]
        }),
    };
    if !clouds_enabled() {
        // A zero inverse span maps every position to the clip corner, where
        // each level's weight is zero, so the terrain samples no cloud shadow.
        // Zero coverage and storm clear the sky grade and the cloud fog.
        for (region, summary) in state.regions.iter_mut().zip(&mut state.summaries) {
            region[3] = 0.0;
            summary[1] = 0.0;
            summary[2] = 0.0;
        }
    }
    state
}

/// The material studio's tints with the season layered over the meadow (1) and
/// canopy (6) families, so the year turns without touching any mesh.
fn seasonal_tints(state: &LightingState) -> [[f32; 4]; 256] {
    let mut tints = crate::material_studio::snapshot().tints;
    for k in 0..3 {
        tints[1][k] *= state.grass_tint[k];
        tints[6][k] *= state.foliage_tint[k];
    }
    tints
}

fn lighting_uniform_from_state(
    state: &LightingState,
    cloud_controls: &CloudControls,
    sky_time: f32,
    held_torch: Option<TorchLight>,
    torch_lights: &[TorchLight],
    weather_state: CloudWeatherUniformState,
    debug_view: RenderDebugView,
) -> LightingUniform {
    let mut local_light_meta = [0, 0, u32::from(held_torch.is_some_and(|light| light.flame)), 0];
    let mut torch_positions = [[0.0; 4]; MAX_TORCH_LIGHTS];
    let mut torch_colors = [[0.0; 4]; MAX_TORCH_LIGHTS];
    let mut fire_temperatures = [[crate::fire_style::fallback_temperature(); 4]; 16];

    // Moving lights go first so the shader can time-seed exactly that prefix
    // (torch_meta.z). Light sums are order-independent, so no light changes.
    let moving_count = torch_lights.iter().filter(|torch| torch.moving).count().min(MAX_TORCH_LIGHTS);
    let ordered = torch_lights
        .iter()
        .filter(|torch| torch.moving)
        .chain(torch_lights.iter().filter(|torch| !torch.moving));
    for (index, torch) in ordered.take(MAX_TORCH_LIGHTS).enumerate() {
        fire_temperatures[index / 4][index % 4] = torch.temperature_c;
        if torch.flame {
            local_light_meta[index / 32] |= 1 << (index % 32);
        }
        torch_positions[index] = [
            torch.position.x,
            torch.position.y,
            torch.position.z,
            torch.radius.max(0.0),
        ];
        torch_colors[index] = [
            torch.color[0],
            torch.color[1],
            torch.color[2],
            torch.strength.max(0.0) * if torch.flame { crate::fire_style::emission_scale(torch.temperature_c) } else { 1.0 },
        ];
    }

    // Eight finite light groups reject distant pixels before individual BRDFs.
    let mut torch_group_bounds = [[0.0; 4]; 16];
    for group in 0..8 {
        let mut min = Vec3::splat(f32::MAX);
        let mut max = Vec3::splat(-f32::MAX);
        for index in group*8..((group+1)*8).min(torch_lights.len().min(MAX_TORCH_LIGHTS)) {
            let light = torch_positions[index];
            let position = Vec3::new(light[0],light[1],light[2]);
            let radius = Vec3::splat(light[3]);
            min = min.min(position-radius);
            max = max.max(position+radius);
        }
        torch_group_bounds[group*2] = min.extend(0.0).to_array();
        torch_group_bounds[group*2+1] = max.extend(0.0).to_array();
    }

    let held_torch_pos_radius = held_torch.map_or([0.0; 4], |torch| {
        [
            torch.position.x,
            torch.position.y,
            torch.position.z,
            torch.radius.max(0.0),
        ]
    });

    let held_torch_color_strength = held_torch.map_or([0.0; 4], |torch| {
        [
            torch.color[0],
            torch.color[1],
            torch.color[2],
            torch.strength.max(0.0) * if torch.flame { crate::fire_style::emission_scale(torch.temperature_c) } else { 1.0 },
        ]
    });

    let render_settings = render_distance_settings();
    let visible_world = render_settings.view_distance_chunks as f32 * CHUNK_SIZE as f32;
    let distance_scale = (visible_world / 576.0).clamp(0.45, 3.0);

    let fog_start = (state.fog_start * distance_scale).min(visible_world * 0.36);
    let fog_end_target = (state.fog_end * distance_scale).max(visible_world * 0.82);
    let fog_end = fog_end_target
        .min(visible_world * 0.985)
        .max(fog_start + 24.0);

    LightingUniform {
        sun_dir_intensity: [
            state.sun_dir.x,
            state.sun_dir.y,
            state.sun_dir.z,
            state.sun_intensity,
        ],
        moon_dir_intensity: [
            state.moon_dir.x,
            state.moon_dir.y,
            state.moon_dir.z,
            state.moon_intensity,
        ],
        sun_color_daylight: [
            state.sun_color[0],
            state.sun_color[1],
            state.sun_color[2],
            state.daylight,
        ],
        moon_color_twilight: [
            state.moon_color[0],
            state.moon_color[1],
            state.moon_color[2],
            state.twilight,
        ],
        ambient_exposure: [
            state.ambient_color[0],
            state.ambient_color[1],
            state.ambient_color[2],
            state.exposure,
        ],
        sky_top_saturation: [
            state.sky_top[0],
            state.sky_top[1],
            state.sky_top[2],
            state.saturation,
        ],
        sky_horizon_reserved: [
            state.sky_horizon[0],
            state.sky_horizon[1],
            state.sky_horizon[2],
            if render_isolation().skip_horizon { 0.0 } else { horizon::horizon_range_m() as f32 },
        ],
        fog_color_density: [
            state.fog_color[0],
            state.fog_color[1],
            state.fog_color[2],
            0.0,
        ],
        fog_params: [fog_start, fog_end, state.fog_height, state.fog_falloff],
        weather_globals: [
            [
                sky_time * cloud_controls.advection,
                cloud_controls.wind_speed,
                cloud_controls.wind_dir_angle.to_radians().cos(),
                cloud_controls.wind_dir_angle.to_radians().sin(),
            ],
            [
                cloud_controls.base_height,
                cloud_controls.layer_thickness,
                cloud_controls.wind_shear,
                cloud_controls.erosion,
            ],
            [
                cloud_controls.noise_scale,
                cloud_controls.detail_strength,
                cloud_controls.silver_lining,
                cloud_controls.layer_separation,
            ],
            [
                cloud_controls.cirrus,
                cloud_controls.mid_layer_height,
                cloud_controls.cumulus,
                cloud_controls.stratus,
            ],
        ],
        cloud_authoring: [
            [
                cloud_controls.density,
                cloud_controls.altocumulus,
                cloud_controls.altostratus,
                cloud_controls.storm_thickness,
            ],
            [
                cloud_controls.anvil_spread,
                cloud_controls.coverage,
                cloud_controls.cumulonimbus,
                cloud_controls.advection,
            ],
        ],
        weather_clip_regions: weather_state.regions,
        weather_clip_summaries: weather_state.summaries,
        held_torch_pos_radius,
        held_torch_color_strength,
        torch_meta: [
            torch_lights.len().min(MAX_TORCH_LIGHTS) as f32,
            sky_time,
            moving_count as f32,
            debug_view.as_u32() as f32,
        ],
        torch_positions,
        torch_colors,
        torch_group_bounds,
        material_tints: seasonal_tints(state),
        material_properties: crate::material_studio::snapshot().properties,
        // Wetness is written by `upload_lighting`, which knows where the camera is.
        surface_weather: [0.0; 4],
        mood: state.mood,
        ambience: state.ambience,
        biome_ambience: state.biome_ambience,
        mana_ambience: state.mana_ambience,
        location_mood: state.location_mood,
        cloud_palette: state.cloud_palette,
        realm: state.realm,
        local_light_meta,
        torch_grid_origin: [0.0; 4],
        effects: [
            0,
            0,
            0,
            crate::foliage::season_word(state.foliage_season)
                | if stylized_shading_enabled() { 1 << 8 } else { 0 },
        ],
        torch_grid_masks: [[0; 4]; TORCH_GRID_PACKED_CELLS],
        fire_style: crate::fire_style::words(held_torch.map_or_else(crate::fire_style::fallback_temperature, |t| t.temperature_c)),
        fire_temperatures,
        bounce_positions: [[0.0; 4]; torch_bounce::CAPACITY],
        bounce_radiance: [[0.0; 4]; torch_bounce::CAPACITY],
        magic: crate::egui_ui::magic_style::world_uniform(),
        sky_art: {
            let mut words = atmosphere_params::SkyArt::active().lighting_words();
            words[1][3] = state.cave_darkness;
            words
        },
    }
}

#[derive(Clone, Copy, Debug)]
pub struct TorchLight {
    pub temperature_c: f32,
    pub position: Vec3,
    pub radius: f32,
    pub color: [f32; 3],
    pub strength: f32,
    /// Follows the player or a spell. Its flicker is seeded from time alone so
    /// walking does not re-roll it; static lights seed from their position.
    pub moving: bool,
    pub flame: bool,
}

/// Maps conventional clip depth (0 near .. 1 far) to reverse-Z (1 near .. 0 far):
/// z' = w - z. It is an involution, so it also converts inverse matrices back.
const REVERSE_Z: Mat4 = Mat4::from_cols(
    Vec4::new(1.0, 0.0, 0.0, 0.0),
    Vec4::new(0.0, 1.0, 0.0, 0.0),
    Vec4::new(0.0, 0.0, -1.0, 0.0),
    Vec4::new(0.0, 0.0, 1.0, 1.0),
);

struct DynamicVertexBuffer {
    buffer: wgpu::Buffer,
    capacity: usize,
    label: &'static str,
}

impl DynamicVertexBuffer {
    fn new<T: bytemuck::Pod>(device: &wgpu::Device, label: &'static str, capacity: usize) -> Self {
        let capacity = capacity.max(1);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: (capacity * std::mem::size_of::<T>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            buffer,
            capacity,
            label,
        }
    }

    fn ensure_capacity<T: bytemuck::Pod>(&mut self, device: &wgpu::Device, len: usize) {
        if len <= self.capacity {
            return;
        }

        self.capacity = len.next_power_of_two().max(1);
        self.buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(self.label),
            size: (self.capacity * std::mem::size_of::<T>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
    }

    fn upload<T: bytemuck::Pod>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        data: &[T],
    ) -> bool {
        if data.is_empty() {
            return false;
        }

        self.ensure_capacity::<T>(device, data.len());
        queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(data));
        true
    }

    fn slice<T>(&self, len: usize) -> wgpu::BufferSlice<'_> {
        self.buffer.slice(..(len * std::mem::size_of::<T>()) as u64)
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
pub enum CameraMedium {
    #[default]
    Air,
    Water { depth_m: f32 },
    Lava,
}

impl CameraMedium {
    fn uniform(self) -> f32 {
        match self {
            Self::Air => 0.0,
            Self::Water { depth_m } => 1.0 + depth_m,
            Self::Lava => -1.0,
        }
    }
}

/// Terrain, props and fluids pipeline. mode: 0 ordinary, 1 depth-only prepass,
/// 2 colour pass after the prepass; bit 4 drops back-face culling (two-sided tufts)
/// and gives the prepass its cutout fragment stage.
/// Shared by startup and the development shader reload.
fn create_world_pipeline(
    device: &wgpu::Device,
    world_layout: &wgpu::PipelineLayout,
    world_shader: &wgpu::ShaderModule,
    pipeline_cache: Option<&wgpu::PipelineCache>,
    backstop: bool,
    mode: u8,
) -> wgpu::RenderPipeline {
    let two_sided = mode & 4 != 0;
    let mode = mode & 3;
    let backstop_constant = if backstop { 1.0 } else { 0.0 };
    let air_balance = if crate::world::systems::published_some_off() {
        crate::world::systems::Systems::active().enabled("air_balance")
    } else {
        crate::world::systems::Systems::default().enabled("air_balance")
    };
    let frag_constants = [
        ("LEAN_SHADING", if lean_shading() { 1.0 } else { 0.0 }),
        ("SKIP_TORCHES", if terrain_skip("torches") { 1.0 } else { 0.0 }),
        ("SKIP_FOG", if terrain_skip("fog") { 1.0 } else { 0.0 }),
        ("SKIP_AMBIENT", if terrain_skip("ambient") { 1.0 } else { 0.0 }),
        ("SKIP_MATERIALS", if terrain_skip("materials") { 1.0 } else { 0.0 }),
        ("CAVE_WATER_FAST", if crate::low_spec::lean_paths().cave_water_fast { 1.0 } else { 0.0 }),
        ("TERRAIN_BACKSTOP", backstop_constant),
        ("AIR_BALANCE", if air_balance { 1.0 } else { 0.0 }),
    ];
    let frag_targets = [
        Some(wgpu::ColorTargetState {
            format: postprocess::SCENE_FORMAT,
            blend: Some(wgpu::BlendState::REPLACE),
            write_mask: wgpu::ColorWrites::ALL,
        }),
        Some(wgpu::ColorTargetState {
            format: postprocess::SCENE_FORMAT,
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        }),
    ];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(if backstop { "terrain depth backstop" } else { "world pipeline" }),
        layout: Some(world_layout),
        vertex: wgpu::VertexState {
            module: world_shader,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: &[("TERRAIN_BACKSTOP", backstop_constant), terrain_material_table::override_constant()],
                ..Default::default()
            },
            buffers: &[
                Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Vertex3>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x3,
                        1 => Float32x3,
                        2 => Float32x3,
                        3 => Float32x4,
                        4 => Float32
                    ],
                }),
                Some(DrawTransform::LAYOUT),
            ],
        },
        // The opaque prepass is depth-only. The tuft run's prepass carries sward
        // cards, whose open texels must not write depth (`fs_tuft_depth`).
        fragment: if mode == 1 && !two_sided { None } else if mode == 1 { Some(wgpu::FragmentState {
            module: world_shader,
            entry_point: Some("fs_tuft_depth"),
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: &frag_constants,
                ..Default::default()
            },
            targets: &[],
        }) } else { Some(wgpu::FragmentState {
            module: world_shader,
            entry_point: Some("fs_main"),
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: &frag_constants,
                ..Default::default()
            },
            targets: &frag_targets,
        }) },
        primitive: wgpu::PrimitiveState {
            // The fallback fills coverage gaps using the same
            // outward-facing terrain as the ordinary world pass.
            cull_mode: if two_sided { None } else { Some(wgpu::Face::Back) },
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(mode != 2),
            depth_compare: Some(if mode == 2 { wgpu::CompareFunction::GreaterEqual } else { wgpu::CompareFunction::Greater }),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        multiview_mask: None,
        cache: pipeline_cache,
    })
}

/// Development shader reload (`reload_shaders` workbench op): last outcome.
#[derive(Clone, Debug, Default)]
pub(crate) struct ShaderReloadRecord {
    pub ok: bool,
    pub reload_ms: f64,
    pub error: Option<String>,
    pub reloads: u32,
    /// Scene resolve (post) pipelines swapped on the same reload.
    pub post_ok: bool,
    pub post_error: Option<String>,
    /// Sky pipeline swapped on the same reload; its failure keeps the old one.
    pub sky_ok: bool,
    pub sky_error: Option<String>,
    /// UI overlay pipeline swapped on the same reload; its failure keeps the old one.
    pub ui_ok: bool,
    pub ui_error: Option<String>,
    /// Outline/line pipelines (line, invert, survey) swapped together; failure keeps all three old ones.
    pub line_ok: bool,
    pub line_error: Option<String>,
    /// Entity posing compute pipeline; `entity_live` is false when it was not built yet (nothing swapped).
    pub entity_ok: bool,
    pub entity_error: Option<String>,
    pub entity_live: bool,
    /// Shadow pipelines swapped (only when the reload opted in with `include_shadow`).
    pub shadow_swapped: bool,
    pub shadow_reload_ms: f64,
    pub shadow_error: Option<String>,
    /// Terrain cull/compaction compute pipelines; `cull_live` is false when the GPU cull
    /// was not built yet (nothing swapped). Failure keeps the old pipelines.
    pub cull_ok: bool,
    pub cull_error: Option<String>,
    pub cull_live: bool,
    pub cull_reload_ms: f64,
}

static SHADER_RELOAD_PENDING: AtomicBool = AtomicBool::new(false);
/// Opt-in: the next queued reload also rebuilds the shadow pipelines (default off = restart-only).
static SHADER_RELOAD_SHADOW: AtomicBool = AtomicBool::new(false);

/// Marks the next queued reload to also swap the live shadow pipelines.
pub(crate) fn request_shadow_reload() {
    SHADER_RELOAD_SHADOW.store(true, std::sync::atomic::Ordering::Release);
}
static SHADER_RELOAD_LAST: std::sync::Mutex<Option<ShaderReloadRecord>> = std::sync::Mutex::new(None);

/// Queues a terrain pipeline reload for the next frame and returns the previous
/// outcome. Refused unless `VOXEL_SHADER_DEV_DIR` is set, so shipped builds never reload.
pub(crate) fn request_shader_reload() -> Result<Option<ShaderReloadRecord>, String> {
    if std::env::var_os("VOXEL_SHADER_DEV_DIR").is_none() {
        return Err("Shader reload needs VOXEL_SHADER_DEV_DIR set to <repo>/crates/app/src".into());
    }
    SHADER_RELOAD_PENDING.store(true, std::sync::atomic::Ordering::Release);
    Ok(SHADER_RELOAD_LAST.lock().map(|last| last.clone()).unwrap_or(None))
}

/// True while a queued reload has not yet run on a frame (headless never draws, so it stays queued).
pub(crate) fn shader_reload_pending() -> bool {
    SHADER_RELOAD_PENDING.load(std::sync::atomic::Ordering::Acquire)
}

/// Opt-in auto reload: with `VOXEL_SHADER_DEV_WATCH` and `VOXEL_SHADER_DEV_DIR` set,
/// every 30th frame polls the newest `.wgsl` stamp and queues a reload when it moves.
static SHADER_WATCH_FRAME: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static SHADER_WATCH_STAMP: std::sync::Mutex<Option<std::time::SystemTime>> = std::sync::Mutex::new(None);

pub(crate) fn shader_watch_enabled() -> bool {
    std::env::var_os("VOXEL_SHADER_DEV_WATCH").is_some() && std::env::var_os("VOXEL_SHADER_DEV_DIR").is_some()
}

/// True once a development reload has replaced the baked terrain cull source.
pub(crate) fn cull_source_reloaded() -> bool {
    streaming::gpu_cull::reloaded_source_active()
}

fn poll_shader_watch() {
    if !shader_watch_enabled() || SHADER_WATCH_FRAME.fetch_add(1, Ordering::Relaxed) % 30 != 0 {
        return;
    }
    let Some(stamp) = crate::shader_sources::dev_dir_stamp() else { return };
    let Ok(mut seen) = SHADER_WATCH_STAMP.lock() else { return };
    // The first poll only records the baseline; startup already loaded from disk.
    if seen.is_some_and(|previous| previous != stamp) {
        SHADER_RELOAD_PENDING.store(true, Ordering::Release);
    }
    *seen = Some(stamp);
}

pub struct Gpu {
    pub camera_medium: CameraMedium,
    /// World-space sea level in metres. Sent through the spare camera coverage
    /// lane so terrain can receive the shallow caustic spill without a second
    /// uniform buffer.
    pub water_level_m: f32,
    /// RGB + intensity of active spell effects for the trippy resolve.
    screen_magic: [f32; 4],
    motion_boost: f32,
    camera_roll: f32,
    camera_up: Vec3,
    finite_world: bool,
    /// No far-field horizon mesh: the Manyfold and every pocket realm, whose
    /// columns are not a heightfield (closed caverns, hanging islands).
    no_horizon: bool,
    /// The Nether: the sky draws the realm dome (`cam.planet[0].w = -1`).
    realm_sky: bool,
    /// Manyfold shell axis, metres. The interior fill aims here.
    manyfold_axis_y: f32,
    /// Underground zone grade: veil rgb+amount, then desat/pulse/swirl/gain.
    zone_grade: ([f32; 4], [f32; 4]),
    postprocess: postprocess::PostProcess,
    indirect: indirect::IndirectLighting,
    portals: portals::Stage,
    pub fxaa_enabled: bool,
    surface: wgpu::Surface<'static>,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    device_lost: Arc<AtomicBool>,
    upload_staging: Arc<upload_staging::UploadStaging>,
    chunk_upload_credits: std::sync::Mutex<Vec<upload_staging::Credit>>,
    frame_pacer: frame_pacer::FramePacer,
    unthrottled_present_mode: wgpu::PresentMode,
    config: wgpu::SurfaceConfiguration,
    size: PhysicalSize<u32>,
    adapter_summary: String,
    camera_buffer: wgpu::Buffer,
    /// Bytes last written to `camera_buffer`; an identical frame skips the write.
    last_camera_bytes: Vec<u8>,
    camera_bind_group: wgpu::BindGroup,
    lighting_buffer: wgpu::Buffer,
    /// Bytes last written to `lighting_buffer`; an identical frame skips the write.
    last_lighting_bytes: Vec<u8>,
    /// Reused packing buffers for weather uploads (primary, secondary, shadow);
    /// keeps their capacity across frames instead of reallocating per upload call.
    weather_upload_scratch: [Vec<u8>; 3],
    lighting_bind_group: wgpu::BindGroup,
    torch_blockage: torch_occlusion::State,
    sky_volume: sky_volume_gpu::SkyVolumeGpu,
    atmosphere: AtmosphereRuntime,
    shadow_renderer: shadow::ShadowRenderer,
    /// Indirect arguments for the main terrain pass (multi-draw path).
    chunk_indirect: streaming::indirect_draws::IndirectDraws,
    /// Optional GPU frustum cull of `chunk_indirect` (`VOXEL_GPU_CULL`).
    gpu_cull: streaming::gpu_cull::GpuCull,
    /// Per-chunk draw transforms for the main pass and shadow cascades.
    draw_offsets: DrawOffsets,
    /// Chunk vertex frame; `None` before the first camera upload.
    render_origin: Option<RenderOrigin>,
    horizon_detail: horizon::detail::Gpu,
    water_ripples: water_ripples::Tile,
    terrain_materials: terrain_material_table::Table,
    foliage_atlas: foliage_atlas::Atlas,
    world_surface_bind_group: wgpu::BindGroup,
    cloud_texture_layout: wgpu::BindGroupLayout,
    cloud_render_layout: wgpu::BindGroupLayout,
    cloud_sampler: wgpu::Sampler,
    /// Repeating sampler for world-space weather/noise fields. This must stay
    /// separate from the clamp sampler used for the composited cloud target.
    cloud_field_sampler: wgpu::Sampler,
    weather_primary_tex: wgpu::Texture,
    weather_primary_view: wgpu::TextureView,
    weather_secondary_tex: wgpu::Texture,
    weather_secondary_view: wgpu::TextureView,
    cloud_shadow_tex: wgpu::Texture,
    cloud_shadow_view: wgpu::TextureView,
    shape_noise_view: wgpu::TextureView,
    detail_noise_view: wgpu::TextureView,
    blue_noise_view: wgpu::TextureView,
    cloud_bind_group: wgpu::BindGroup,
    cloud_render_bind_group: wgpu::BindGroup,
    // cloud_target: final temporal-resolved cloud texture read by the composite pass.
    // cloud_current_*: per-frame raw raymarch output before temporal blending.
    // cloud_history_*: previous resolved result used for temporal accumulation.
    // History is explicitly invalidated on resize/bootstrap/discontinuous motion.
    cloud_target_tex: wgpu::Texture,
    cloud_target: wgpu::TextureView,
    cloud_current_tex: wgpu::Texture,
    cloud_current_view: wgpu::TextureView,
    cloud_history_tex: wgpu::Texture,
    cloud_history_view: wgpu::TextureView,
    cloud_temporal_layout: wgpu::BindGroupLayout,
    cloud_temporal_bind_group: wgpu::BindGroup,
    cloud_temporal_pipeline: wgpu::RenderPipeline,
    cloud_pipeline: wgpu::RenderPipeline,
    cloud_composite_pipeline: wgpu::RenderPipeline,
    sky_pipeline: wgpu::RenderPipeline,
    world_pipeline: wgpu::RenderPipeline,
    /// (depth-only, colour-after-prepass); always built (single shipped path).
    world_prepass_pipelines: Option<(wgpu::RenderPipeline, wgpu::RenderPipeline)>,
    /// No-cull twins for the two-sided tuft run (`DrawSlice::two_sided`).
    world_two_sided_pipeline: wgpu::RenderPipeline,
    world_two_sided_prepass: Option<(wgpu::RenderPipeline, wgpu::RenderPipeline)>,
    terrain_backstop: wgpu::RenderPipeline,
    horizon: horizon::Horizon,
    planet_mesh: Option<planet::Mesh>,
    outgoing_planet_mesh: Option<(planet::Mesh, Instant)>,
    terrain_arrival: coverage::TerrainArrival,
    planet_progress: Option<Arc<planet::progress::Progress>>,
    planet_build: Option<planet::CoverJob>,
    scene_stream: Option<DynamicVertexBuffer>,
    posed_assets: Option<posed_assets::PosedAssets>,
    scene_vertices: usize,
    line_pipeline: wgpu::RenderPipeline,
    line_invert_pipeline: wgpu::RenderPipeline,
    survey_line_pipeline: wgpu::RenderPipeline,
    ui_pipeline: wgpu::RenderPipeline,
    outline_stream: DynamicVertexBuffer,
    invert_outline_stream: DynamicVertexBuffer,
    survey_outline_stream: DynamicVertexBuffer,
    ui_stream: DynamicVertexBuffer,
    depth: wgpu::TextureView,
    /// Opaque scene occupancy, copied before fallback terrain writes its real depth.
    terrain_backstop_depth: wgpu::TextureView,
    clear_color: [f32; 3],
    current_lighting: LightingState,
    current_debug_view: RenderDebugView,
    last_camera_pos: Vec3,
    last_camera_residual: Vec3,
    /// Planet placement for this frame's camera; chunks, outlines and the
    /// cover shader all read this one value.
    planet_eye: Option<planet_frame::Eye>,
    last_rotation_view_proj: Mat4,
    last_camera_forward: Vec3,
    last_world_scale: f32,
    globe: Option<globe::gpu::Globe>,
    globe_visible: bool,
    globe_driver: globe_driver::GlobeDriver,
    planet_cover_handoff: globe::band::CoverHandoff,
    /// Origin of `GlobeView::clock_s`; render-thread wall time, never simulation time.
    globe_clock: std::time::Instant,
    tier: crate::altitude::Tier,
    /// Published resident coverage radius in metres; the globe fades in past it.
    globe_disc_radius_m: f32,
    /// Set by `update_horizon` when the horizon is cleared and the globe alone draws distant ground.
    horizon_globe_only: bool,
    cloud_history_valid: bool,
    cloud_render_scale: u32,
    cloud_governor: cloud_governor::CloudGovernor,
    last_frame_instant: Instant,
    frame_index: u32,
    render_frame_id: u64,
    // Monotonic sky time, used by the spell grade so its cadence is independent
    // of frame rate. frame_index is retained for temporal jitter only.
    effect_time: f32,
    torch_bounce: torch_bounce::Cache,
    cloud_history_frame_stats: CloudHistoryFrameStats,
    last_weather_upload_stats: WeatherUploadStats,
    last_render_stats: RenderFrameStats,
    capture_path: Option<std::path::PathBuf>,
    pending_captures: Vec<capture::PendingCapture>,
    gpu_profiler: Option<GpuProfiler>,
}

// ---------------------------------------------------------------------------
// CPU-only noise data generators — called from background threads at startup
// so the main thread does not freeze during GPU initialisation.
// ---------------------------------------------------------------------------

/// Periodic 3D hash shared by the cloud shape and detail noise generators.
/// Seed weather clipmap arrays with zeros so the bind groups are valid before the
/// CPU weather subsystem uploads its first real frame.
fn gen_weather_texture_data() -> Vec<u8> {
    vec![
        0u8;
        WEATHER_TEXTURE_RESOLUTION as usize
            * WEATHER_TEXTURE_RESOLUTION as usize
            * WEATHER_CLIPMAP_LEVEL_COUNT
            * 16
    ]
}
#[derive(Clone, Copy, Debug)]
pub struct LoadingProgress {
    pub detail: &'static str,
    pub progress_01: f32,
}

struct PendingNoiseThreads {
    shape_noise_rx: mpsc::Receiver<Vec<u8>>,
    detail_noise_rx: mpsc::Receiver<Vec<u8>>,
    weather_tex_rx: mpsc::Receiver<Vec<u8>>,
    shape_noise_data: Option<Vec<u8>>,
    detail_noise_data: Option<Vec<u8>>,
    weather_tex_data: Option<Vec<u8>>,
}

pub struct GpuBootstrap {
    surface: wgpu::Surface<'static>,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    device_lost: Arc<AtomicBool>,
    frame_pacer: frame_pacer::FramePacer,
    unthrottled_present_mode: wgpu::PresentMode,
    config: wgpu::SurfaceConfiguration,
    size: PhysicalSize<u32>,
    adapter_summary: String,
    default_lighting: LightingState,
    clear_color: [f32; 3],
    /// Shared by the pipelines built during init, saved once they exist.
    pipeline_cache: Option<pipeline_cache::DiskCache>,
    noise_threads: PendingNoiseThreads,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GpuInitStage {
    CoreBindings,
    CloudFields,
    ShaderModules,
    Pipelines,
    Finalize,
    Complete,
}

pub struct GpuPendingInit {
    bootstrap: Option<GpuBootstrap>,
    stage: GpuInitStage,

    camera_buffer: Option<wgpu::Buffer>,
    camera_layout: Option<wgpu::BindGroupLayout>,
    camera_bind_group: Option<wgpu::BindGroup>,

    lighting_buffer: Option<wgpu::Buffer>,
    lighting_layout: Option<wgpu::BindGroupLayout>,
    lighting_bind_group: Option<wgpu::BindGroup>,
    torch_blockage: Option<torch_occlusion::State>,
    sky_volume: Option<sky_volume_gpu::SkyVolumeGpu>,
    atmosphere_layout: Option<wgpu::BindGroupLayout>,
    atmosphere_runtime: Option<AtmosphereRuntime>,
    shadow_renderer: Option<shadow::ShadowRenderer>,

    world_surface_layout: Option<wgpu::BindGroupLayout>,
    cloud_texture_layout: Option<wgpu::BindGroupLayout>,
    cloud_render_layout: Option<wgpu::BindGroupLayout>,
    cloud_temporal_layout: Option<wgpu::BindGroupLayout>,

    world_surface_bind_group: Option<wgpu::BindGroup>,
    horizon_detail: Option<horizon::detail::Gpu>,
    water_ripples: Option<water_ripples::Tile>,
    terrain_materials: Option<terrain_material_table::Table>,
    foliage_atlas: Option<foliage_atlas::Atlas>,

    cloud_sampler: Option<wgpu::Sampler>,
    cloud_field_sampler: Option<wgpu::Sampler>,
    weather_primary_tex: Option<wgpu::Texture>,
    weather_primary_view: Option<wgpu::TextureView>,
    weather_secondary_tex: Option<wgpu::Texture>,
    weather_secondary_view: Option<wgpu::TextureView>,
    cloud_shadow_tex: Option<wgpu::Texture>,
    cloud_shadow_view: Option<wgpu::TextureView>,
    cloud_target_tex: Option<wgpu::Texture>,
    cloud_target: Option<wgpu::TextureView>,
    cloud_current_tex: Option<wgpu::Texture>,
    cloud_current_view: Option<wgpu::TextureView>,
    cloud_history_tex: Option<wgpu::Texture>,
    cloud_history_view: Option<wgpu::TextureView>,
    shape_noise_view: Option<wgpu::TextureView>,
    detail_noise_view: Option<wgpu::TextureView>,
    blue_noise_view: Option<wgpu::TextureView>,
    cloud_bind_group: Option<wgpu::BindGroup>,
    cloud_render_bind_group: Option<wgpu::BindGroup>,
    cloud_temporal_bind_group: Option<wgpu::BindGroup>,

    depth: Option<wgpu::TextureView>,
    terrain_backstop_depth: Option<wgpu::TextureView>,

    cloud_shader: Option<wgpu::ShaderModule>,
    cloud_composite_shader: Option<wgpu::ShaderModule>,
    sky_shader: Option<wgpu::ShaderModule>,
    world_shader: Option<wgpu::ShaderModule>,
    line_shader: Option<wgpu::ShaderModule>,
    shadow_shader: Option<pipeline_cache::LazyShaderModule>,
    ui_shader: Option<wgpu::ShaderModule>,
    cloud_temporal_shader: Option<wgpu::ShaderModule>,

    cloud_pipeline: Option<wgpu::RenderPipeline>,
    cloud_composite_pipeline: Option<wgpu::RenderPipeline>,
    sky_pipeline: Option<wgpu::RenderPipeline>,
    cloud_temporal_pipeline: Option<wgpu::RenderPipeline>,
    world_pipeline: Option<wgpu::RenderPipeline>,
    world_prepass_pipelines: Option<(wgpu::RenderPipeline, wgpu::RenderPipeline)>,
    world_two_sided_pipeline: Option<wgpu::RenderPipeline>,
    world_two_sided_prepass: Option<(wgpu::RenderPipeline, wgpu::RenderPipeline)>,
    terrain_backstop: Option<wgpu::RenderPipeline>,
    line_pipeline: Option<wgpu::RenderPipeline>,
    line_invert_pipeline: Option<wgpu::RenderPipeline>,
    survey_line_pipeline: Option<wgpu::RenderPipeline>,
    ui_pipeline: Option<wgpu::RenderPipeline>,
    /// Post-processing and bounce lighting built during `Pipelines`, with the
    /// surface and scene sizes they were built for.
    scene_passes: Option<(ScenePassKey, postprocess::PostProcess, indirect::IndirectLighting)>,

    outline_stream: Option<DynamicVertexBuffer>,
    invert_outline_stream: Option<DynamicVertexBuffer>,
    survey_outline_stream: Option<DynamicVertexBuffer>,
    ui_stream: Option<DynamicVertexBuffer>,

}

/// Surface size and scene size; the post-process and bounce targets follow both.
type ScenePassKey = (u32, u32, (u32, u32));

fn scene_pass_key(config: &wgpu::SurfaceConfiguration) -> ScenePassKey {
    (config.width, config.height, scene_dims(config.width, config.height))
}
impl GpuBootstrap {
    pub async fn new(window: Arc<Window>) -> Result<Self> {
        let probe = crate::dev_switches::is_set("VOXEL_PLAYABLE_PROBE");
        let mut bootstrap_lap = std::time::Instant::now();
        let mut probe_stage = |stage| {
            if probe {
                let now = std::time::Instant::now();
                println!("[playable-probe] gpu_stage={stage} ms={:.1}", (now - bootstrap_lap).as_secs_f64() * 1000.0);
                bootstrap_lap = now;
            }
        };
        let (shape_tx, shape_noise_rx) = mpsc::channel();
        let (detail_tx, detail_noise_rx) = mpsc::channel();
        let (weather_tx, weather_tex_rx) = mpsc::channel();

        thread::spawn(move || {
            let _ = shape_tx.send(gen_shape_noise_data());
        });
        thread::spawn(move || {
            let _ = detail_tx.send(gen_detail_noise_data());
        });
        thread::spawn(move || {
            let _ = weather_tx.send(gen_weather_texture_data());
        });

        let size = window.inner_size();
        let mut instance_desc = wgpu::InstanceDescriptor::new_with_display_handle_from_env(Box::new(window.clone()));
        let narrowed = pipeline_cache::apply_shader_backend_switch(&mut instance_desc);
        let mut instance = wgpu::Instance::new(instance_desc);
        let mut surface = instance.create_surface(window.clone())?;
        probe_stage("instance_surface");

        // `VOXEL_GPU_POWER=low` picks the integrated GPU, to measure weak-hardware cost on a dev box.
        let power_preference = if GPU_POWER_LOW.load(std::sync::atomic::Ordering::Relaxed) || crate::dev_switches::is("VOXEL_GPU_POWER", "low") {
            wgpu::PowerPreference::LowPower
        } else {
            wgpu::PowerPreference::HighPerformance
        };
        let mut adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            })
            .await
            .context("No suitable GPU adapter found");
        if adapter.is_err() && narrowed {
            // `AXIOM_SHADER_BACKEND=vulkan` found nothing: fall back to today's default instance.
            pipeline_cache::note_backend_fallback();
            instance = wgpu::Instance::new(
                wgpu::InstanceDescriptor::new_with_display_handle_from_env(Box::new(window.clone())),
            );
            surface = instance.create_surface(window.clone())?;
            adapter = instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference,
                    compatible_surface: Some(&surface),
                    force_fallback_adapter: false,
                    apply_limit_buckets: false,
                })
                .await
                .context("No suitable GPU adapter found");
        }
        let adapter = adapter?;
        probe_stage("adapter");
        let adapter_info = adapter.get_info();
        crate::crash_log::set_gpu(format!("{} ({:?}, {:?})", adapter_info.name, adapter_info.backend, adapter_info.device_type));
        INTEGRATED_GPU.store(
            matches!(adapter_info.device_type, wgpu::DeviceType::IntegratedGpu | wgpu::DeviceType::Cpu),
            Ordering::Relaxed,
        );
        streaming::configure_gpu_residency(&adapter);
        let adapter_summary = format!(
            "{} / {:?} / {:?}",
            adapter_info.name, adapter_info.backend, adapter_info.device_type
        );
        pipeline_cache::note_cache_supported(!pipeline_cache::feature(&adapter).is_empty());
        let requested_features = adapter.features()
            & (wgpu::Features::TIMESTAMP_QUERY
                | wgpu::Features::FLOAT32_FILTERABLE
                | wgpu::Features::INDIRECT_FIRST_INSTANCE)
            | pipeline_cache::feature(&adapter)
            | streaming::indirect_draws::compact_feature(adapter.features());

        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("device"),
                required_features: requested_features,
                required_limits: wgpu::Limits::default(),
                experimental_features: wgpu::ExperimentalFeatures::disabled(),
                memory_hints: wgpu::MemoryHints::Performance,
                trace: wgpu::Trace::Off,
            })
            .await?;
        probe_stage("device");
        streaming::indirect_draws::set_supported(&adapter, device.features());
        streaming::gpu_cull::log_adapter(&adapter);
        crate::mesh::models::posed::set_enabled(true);
        pipeline_cache::note_backend(adapter_info.backend);
        let pipeline_cache = pipeline_cache::DiskCache::open(&device, &adapter_info);
        probe_stage("pipeline_cache");

        let device_lost = install_device_loss_signal(&device);
        let caps = surface.get_capabilities(&adapter);
        // On composited Windows Vulkan surfaces, prefer a replaceable queued
        // image to Immediate's synchronous image recycling. Keep the portable
        // automatic fallback on surfaces without Mailbox.
        let unthrottled_present_mode = if cfg!(windows)
            && adapter_info.backend == wgpu::Backend::Vulkan
            && caps.present_modes.contains(&wgpu::PresentMode::Mailbox)
        {
            wgpu::PresentMode::Mailbox
        } else {
            wgpu::PresentMode::AutoNoVsync
        };
        let format = caps
            .formats
            .iter()
            .copied()
            .find(wgpu::TextureFormat::is_srgb)
            .unwrap_or(caps.formats[0]);

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | (caps.usages & wgpu::TextureUsages::COPY_SRC),
            format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: size.width.max(1),
            height: size.height.max(1),
            // A GPU-bound integrated adapter would otherwise queue a whole
            // extra 30-60 ms frame between input and the screen.
            desired_maximum_frame_latency: if integrated_gpu() { 1 } else { 2 },
            present_mode: wgpu::PresentMode::AutoVsync,
            alpha_mode: caps.alpha_modes[0],
            view_formats: if format.is_srgb() {
                vec![format.remove_srgb_suffix()]
            } else {
                vec![]
            },
        };
        surface.configure(&device, &config);
        probe_stage("surface_configure");

        let default_lighting = LightingState::from_time(0.50);
        let clear_color = [
            default_lighting.sky_horizon[0] * 0.72 + default_lighting.sky_top[0] * 0.28,
            default_lighting.sky_horizon[1] * 0.72 + default_lighting.sky_top[1] * 0.28,
            default_lighting.sky_horizon[2] * 0.72 + default_lighting.sky_top[2] * 0.28,
        ];

        Ok(Self {
            surface,
            device,
            queue,
            device_lost,
            frame_pacer: frame_pacer::FramePacer::new(config.desired_maximum_frame_latency),
            unthrottled_present_mode,
            config,
            size,
            adapter_summary,
            default_lighting,
            clear_color,
            pipeline_cache,
            noise_threads: PendingNoiseThreads {
                shape_noise_rx,
                detail_noise_rx,
                weather_tex_rx,
                shape_noise_data: None,
                detail_noise_data: None,
                weather_tex_data: None,
            },
        })
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn surface_format(&self) -> wgpu::TextureFormat {
        self.config.format
    }

    pub fn size(&self) -> PhysicalSize<u32> {
        self.size
    }

    pub fn resize(&mut self, new_size: PhysicalSize<u32>) {
        if new_size.width == 0 || new_size.height == 0 {
            return;
        }
        self.size = new_size;
        self.config.width = new_size.width;
        self.config.height = new_size.height;
        self.surface.configure(&self.device, &self.config);
        self.frame_pacer.reset();
    }

    pub fn render_loading_frame<F>(
        &mut self,
        clear_color: [f32; 3],
        overlay: F,
    ) -> Result<(), SurfaceFrameError>
    where
        F: FnOnce(
            &wgpu::Device,
            &wgpu::Queue,
            &mut wgpu::CommandEncoder,
            &wgpu::TextureView,
            u32,
            u32,
        ),
    {
        let frame = acquire_surface_frame(&self.surface,&self.device_lost,&self.frame_pacer,&self.device)?;
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("loading encoder"),
            });

        {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                multiview_mask: None,
                label: Some("loading clear pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: clear_color[0] as f64,
                            g: clear_color[1] as f64,
                            b: clear_color[2] as f64,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
        }

        // Blend egui gamma-space premultiplied colors after the scene resolve.
        let ui_view = frame.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.config.format.remove_srgb_suffix()),
            ..Default::default()
        });
        overlay(
            &self.device,
            &self.queue,
            &mut encoder,
            &ui_view,
            self.config.width,
            self.config.height,
        );

        self.queue.submit(Some(encoder.finish()));
        self.frame_pacer.track_submission(&self.queue);
        self.queue.present(frame);
        Ok(())
    }

    pub fn into_pending_init(self) -> GpuPendingInit {
        GpuPendingInit {
            bootstrap: Some(self),
            stage: GpuInitStage::CoreBindings,

            camera_buffer: None,
            camera_layout: None,
            camera_bind_group: None,

            lighting_buffer: None,
            lighting_layout: None,
            lighting_bind_group: None,
            torch_blockage: None,
            sky_volume: None,
            atmosphere_layout: None,
            atmosphere_runtime: None,
            shadow_renderer: None,

            world_surface_layout: None,
            cloud_texture_layout: None,
            cloud_render_layout: None,
            cloud_temporal_layout: None,

            world_surface_bind_group: None,
            horizon_detail: None,
            water_ripples: None,
            terrain_materials: None,
            foliage_atlas: None,

            cloud_sampler: None,
            cloud_field_sampler: None,
            weather_primary_tex: None,
            weather_primary_view: None,
            weather_secondary_tex: None,
            weather_secondary_view: None,
            cloud_shadow_tex: None,
            cloud_shadow_view: None,
            cloud_target_tex: None,
            cloud_target: None,
            cloud_current_tex: None,
            cloud_current_view: None,
            cloud_history_tex: None,
            cloud_history_view: None,
            shape_noise_view: None,
            detail_noise_view: None,
            blue_noise_view: None,
            cloud_bind_group: None,
            cloud_render_bind_group: None,
            cloud_temporal_bind_group: None,

            depth: None,
            terrain_backstop_depth: None,

            cloud_shader: None,
            cloud_composite_shader: None,
            sky_shader: None,
            world_shader: None,
            line_shader: None,
            shadow_shader: None,
            ui_shader: None,
            cloud_temporal_shader: None,

            cloud_pipeline: None,
            cloud_composite_pipeline: None,
            sky_pipeline: None,
            cloud_temporal_pipeline: None,
            world_pipeline: None,
            world_prepass_pipelines: None,
            world_two_sided_pipeline: None,
            world_two_sided_prepass: None,
            terrain_backstop: None,
            line_pipeline: None,
            line_invert_pipeline: None,
            survey_line_pipeline: None,
            ui_pipeline: None,
            scene_passes: None,

            outline_stream: None,
            invert_outline_stream: None,
            survey_outline_stream: None,
            ui_stream: None,

        }
    }
}
impl GpuPendingInit {
    pub fn progress(&self) -> LoadingProgress {
        match self.stage {
            GpuInitStage::CoreBindings => LoadingProgress {
                detail: "Starting graphics",
                progress_01: 0.20,
            },
            GpuInitStage::CloudFields => LoadingProgress {
                detail: "Loading textures",
                progress_01: 0.45,
            },
            GpuInitStage::ShaderModules => LoadingProgress {
                detail: "Loading shaders",
                progress_01: 0.65,
            },
            GpuInitStage::Pipelines => LoadingProgress {
                detail: "Starting graphics",
                progress_01: 0.82,
            },
            GpuInitStage::Finalize => LoadingProgress {
                detail: "Finishing",
                progress_01: 0.92,
            },
            GpuInitStage::Complete => LoadingProgress {
                detail: "Done",
                progress_01: 1.0,
            },
        }
    }

    pub fn size(&self) -> PhysicalSize<u32> {
        self.bootstrap
            .as_ref()
            .map(|bootstrap| bootstrap.size())
            .unwrap_or_else(|| PhysicalSize::new(0, 0))
    }

    pub fn resize(&mut self, new_size: PhysicalSize<u32>) {
        if let Some(bootstrap) = self.bootstrap.as_mut() {
            bootstrap.resize(new_size);
        }
    }

    pub fn render_loading_frame<F>(
        &mut self,
        clear_color: [f32; 3],
        overlay: F,
    ) -> Result<(), SurfaceFrameError>
    where
        F: FnOnce(
            &wgpu::Device,
            &wgpu::Queue,
            &mut wgpu::CommandEncoder,
            &wgpu::TextureView,
            u32,
            u32,
        ),
    {
        match self.bootstrap.as_mut() {
            Some(bootstrap) => bootstrap.render_loading_frame(clear_color, overlay),
            None => Err(SurfaceFrameError::Other),
        }
    }

    pub fn step(&mut self) -> Result<Option<Gpu>> {
        let stage = self.stage;
        let device = self
            .bootstrap
            .as_ref()
            .context("renderer bootstrap missing")?
            .device
            .clone();
        let validation_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let started = std::time::Instant::now();
        let result = self.step_inner();
        if let Some(error) = pollster::block_on(validation_scope.pop()) {
            anyhow::bail!("Renderer initialization failed at {stage:?}: {error}");
        }
        println!(
            "[startup-timing] renderer stage={stage:?} ms={:.1}",
            started.elapsed().as_secs_f64() * 1000.0
        );
        result
    }

    fn step_inner(&mut self) -> Result<Option<Gpu>> {
        match self.stage {
            GpuInitStage::CoreBindings => {
                let bootstrap = self.bootstrap.as_ref().context("bootstrap missing")?;
                let device = &bootstrap.device;
                let default_lighting = bootstrap.default_lighting;

                let camera_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("camera buffer"),
                    contents: bytemuck::bytes_of(&CameraUniform {
                        view_proj: Mat4::IDENTITY.to_cols_array_2d(),
                        camera_pos: [0.0, 0.0, 0.0, 0.0],
                        inv_view_proj: Mat4::IDENTITY.to_cols_array_2d(),
                        world_params: [1.0, 1.0, 0.0, 0.0],
                        prev_view_proj: Mat4::IDENTITY.to_cols_array_2d(),
                        camera_forward: [0.0, 0.0, -1.0, 0.0],
                        ray_right: [1.0, 0.0, 0.0, -1.0],
                        ray_up: [0.0, 1.0, 0.0, -0.01],
                        previous_camera_pos: [0.0; 4],
                        scene_seed: [0; 4],
                        coverage: [-1.0, 0.0, 0.0, 0.0],
                        resident_coverage: coverage::ResidentCoverage::default(),
                        render_origin: [0; 4],
                        eye_from_origin: [0.0; 4],
                        planet: [[0.0; 4]; 8],
                        portal_clip: [0.0; 4],
                        reflection_plane: [0.0; 4],
                        planet_flat: [[0.0; 4]; 3],
                        sky_axes: [[0.0; 4]; 3],
                        terrain_arrival: coverage::TerrainArrival::default(),
                    }),
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                });

                let camera_layout =
                    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                        label: Some("camera layout"),
                        entries: &[wgpu::BindGroupLayoutEntry {
                            binding: 0,
                            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT
                                | wgpu::ShaderStages::COMPUTE,
                            ty: wgpu::BindingType::Buffer {
                                ty: wgpu::BufferBindingType::Uniform,
                                has_dynamic_offset: false,
                                min_binding_size: None,
                            },
                            count: None,
                        }],
                    });

                let camera_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("camera bind group"),
                    layout: &camera_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: camera_buffer.as_entire_binding(),
                    }],
                });

                let lighting_layout =
                    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                        label: Some("lighting layout"),
                        entries: &[wgpu::BindGroupLayoutEntry {
                            binding: 0,
                            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT
                                | wgpu::ShaderStages::COMPUTE,
                            ty: wgpu::BindingType::Buffer {
                                ty: wgpu::BufferBindingType::Uniform,
                                has_dynamic_offset: false,
                                min_binding_size: None,
                            },
                            count: None,
                        }, wgpu::BindGroupLayoutEntry {
                            binding: 1,
                            visibility: wgpu::ShaderStages::FRAGMENT,
                            ty: wgpu::BindingType::Texture {
                                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                                view_dimension: wgpu::TextureViewDimension::D2,
                                multisampled: false,
                            },
                            count: None,
                        }, wgpu::BindGroupLayoutEntry {
                            binding: 2,
                            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                            ty: wgpu::BindingType::Buffer {
                                ty: wgpu::BufferBindingType::Storage { read_only: true },
                                has_dynamic_offset: false,
                                min_binding_size: None,
                            },
                            count: None,
                        }, wgpu::BindGroupLayoutEntry {
                            binding: 3,
                            visibility: wgpu::ShaderStages::FRAGMENT,
                            ty: wgpu::BindingType::Texture {
                                sample_type: wgpu::TextureSampleType::Uint,
                                view_dimension: wgpu::TextureViewDimension::D3,
                                multisampled: false,
                            },
                            count: None,
                        }, wgpu::BindGroupLayoutEntry {
                            binding: 4,
                            visibility: wgpu::ShaderStages::FRAGMENT,
                            ty: wgpu::BindingType::Buffer {
                                ty: wgpu::BufferBindingType::Uniform,
                                has_dynamic_offset: false,
                                min_binding_size: None,
                            },
                            count: None,
                        }, wgpu::BindGroupLayoutEntry {
                            binding: 5,
                            visibility: wgpu::ShaderStages::FRAGMENT,
                            ty: wgpu::BindingType::Texture {
                                sample_type: wgpu::TextureSampleType::Uint,
                                view_dimension: wgpu::TextureViewDimension::D3,
                                multisampled: false,
                            },
                            count: None,
                        }, wgpu::BindGroupLayoutEntry {
                            binding: 6,
                            visibility: wgpu::ShaderStages::FRAGMENT,
                            ty: wgpu::BindingType::Buffer {
                                ty: wgpu::BufferBindingType::Uniform,
                                has_dynamic_offset: false,
                                min_binding_size: None,
                            },
                            count: None,
                        }],
                    });

                let lighting_buffer =
                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("lighting buffer"),
                        contents: bytemuck::bytes_of(&lighting_uniform_from_state(
                            &default_lighting,
                            &CloudControls::default(),
                            0.0,
                            None,
                            &[],
                            CloudWeatherUniformState::default(),
                            RenderDebugView::default(),
                        )),
                        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    });

                let kit_atlas = viewmodel_texture::atlas(device, &bootstrap.queue);
                let torch_blockage = torch_occlusion::State::new(device);
                let sky_volume = sky_volume_gpu::SkyVolumeGpu::new(device);
                let [fine_probes, fine_window, coarse_probes, coarse_window] = sky_volume.bindings();
                let lighting_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("lighting bind group"),
                    layout: &lighting_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: lighting_buffer.as_entire_binding(),
                    }, wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&kit_atlas),
                    }, wgpu::BindGroupEntry {
                        binding: 2,
                        resource: torch_blockage.buffer().as_entire_binding(),
                    }, wgpu::BindGroupEntry {
                        binding: 3,
                        resource: fine_probes,
                    }, wgpu::BindGroupEntry {
                        binding: 4,
                        resource: fine_window,
                    }, wgpu::BindGroupEntry {
                        binding: 5,
                        resource: coarse_probes,
                    }, wgpu::BindGroupEntry {
                        binding: 6,
                        resource: coarse_window,
                    }],
                });

                let atmosphere_layout = AtmosphereRuntime::create_bind_group_layout(device);

                let world_surface_layout =
                    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                        label: Some("world surface layout"),
                        entries: &[
                            wgpu::BindGroupLayoutEntry {
                                binding: 0,
                                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT
                                    | wgpu::ShaderStages::COMPUTE,
                                ty: wgpu::BindingType::Buffer {
                                    ty: wgpu::BufferBindingType::Uniform,
                                    has_dynamic_offset: false,
                                    min_binding_size: None,
                                },
                                count: None,
                            },
                            wgpu::BindGroupLayoutEntry {
                                binding: 1,
                                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT
                                    | wgpu::ShaderStages::COMPUTE,
                                ty: wgpu::BindingType::Texture {
                                    sample_type: wgpu::TextureSampleType::Depth,
                                    view_dimension: wgpu::TextureViewDimension::D2Array,
                                    multisampled: false,
                                },
                                count: None,
                            },
                            wgpu::BindGroupLayoutEntry {
                                binding: 2,
                                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT
                                    | wgpu::ShaderStages::COMPUTE,
                                ty: wgpu::BindingType::Sampler(
                                    wgpu::SamplerBindingType::Comparison,
                                ),
                                count: None,
                            },
                            wgpu::BindGroupLayoutEntry {
                                binding: 3,
                                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT
                                    | wgpu::ShaderStages::COMPUTE,
                                ty: wgpu::BindingType::Texture {
                                    sample_type: wgpu::TextureSampleType::Float {
                                        filterable: device.features().contains(wgpu::Features::FLOAT32_FILTERABLE),
                                    },
                                    view_dimension: wgpu::TextureViewDimension::D2Array,
                                    multisampled: false,
                                },
                                count: None,
                            },
                            wgpu::BindGroupLayoutEntry {
                                binding: 4,
                                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT
                                    | wgpu::ShaderStages::COMPUTE,
                                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                                count: None,
                            },
                            // Distant-terrain detail map (render/horizon/detail.rs).
                            wgpu::BindGroupLayoutEntry {
                                binding: 5,
                                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT
                                    | wgpu::ShaderStages::COMPUTE,
                                ty: wgpu::BindingType::Texture {
                                    sample_type: wgpu::TextureSampleType::Float {
                                        filterable: true,
                                    },
                                    view_dimension: wgpu::TextureViewDimension::D2Array,
                                    multisampled: false,
                                },
                                count: None,
                            },
                            wgpu::BindGroupLayoutEntry {
                                binding: 6,
                                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT
                                    | wgpu::ShaderStages::COMPUTE,
                                ty: wgpu::BindingType::Buffer {
                                    ty: wgpu::BufferBindingType::Uniform,
                                    has_dynamic_offset: false,
                                    min_binding_size: None,
                                },
                                count: None,
                            },
                            wgpu::BindGroupLayoutEntry {
                                binding: 7,
                                visibility: wgpu::ShaderStages::FRAGMENT,
                                ty: wgpu::BindingType::Texture {
                                    sample_type: wgpu::TextureSampleType::Depth,
                                    view_dimension: wgpu::TextureViewDimension::D2,
                                    multisampled: false,
                                },
                                count: None,
                            },
                            wgpu::BindGroupLayoutEntry {
                                binding: 8,
                                visibility: wgpu::ShaderStages::FRAGMENT,
                                ty: wgpu::BindingType::Texture {
                                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                                    view_dimension: wgpu::TextureViewDimension::D2Array,
                                    multisampled: false,
                                },
                                count: None,
                            },
                            wgpu::BindGroupLayoutEntry {
                                binding: 9,
                                visibility: wgpu::ShaderStages::FRAGMENT,
                                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                                count: None,
                            },
                            wgpu::BindGroupLayoutEntry {
                                binding: 10,
                                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                                ty: wgpu::BindingType::Buffer {
                                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                                    has_dynamic_offset: false,
                                    min_binding_size: None,
                                },
                                count: None,
                            },
                            terrain_material_table::layout_entry(),
                        ],
                    });

                let cloud_texture_layout =
                    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                        label: Some("cloud texture layout"),
                        entries: &[
                            wgpu::BindGroupLayoutEntry {
                                binding: 2,
                                visibility: wgpu::ShaderStages::FRAGMENT,
                                ty: wgpu::BindingType::Buffer {
                                    ty: wgpu::BufferBindingType::Uniform,
                                    has_dynamic_offset: false,
                                    min_binding_size: None,
                                },
                                count: None,
                            },
                            wgpu::BindGroupLayoutEntry {
                                binding: 0,
                                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT
                                    | wgpu::ShaderStages::COMPUTE,
                                ty: wgpu::BindingType::Texture {
                                    sample_type: wgpu::TextureSampleType::Float {
                                        filterable: true,
                                    },
                                    view_dimension: wgpu::TextureViewDimension::D2,
                                    multisampled: false,
                                },
                                count: None,
                            },
                            wgpu::BindGroupLayoutEntry {
                                binding: 1,
                                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT
                                    | wgpu::ShaderStages::COMPUTE,
                                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                                count: None,
                            },
                        ],
                    });

                let cloud_render_layout =
                    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                        label: Some("cloud render layout"),
                        entries: &[
                            wgpu::BindGroupLayoutEntry {
                                binding: 0,
                                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT
                                    | wgpu::ShaderStages::COMPUTE,
                                ty: wgpu::BindingType::Texture {
                                    sample_type: wgpu::TextureSampleType::Float {
                                        filterable: device
                                            .features()
                                            .contains(wgpu::Features::FLOAT32_FILTERABLE),
                                    },
                                    view_dimension: wgpu::TextureViewDimension::D2Array,
                                    multisampled: false,
                                },
                                count: None,
                            },
                            wgpu::BindGroupLayoutEntry {
                                binding: 1,
                                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT
                                    | wgpu::ShaderStages::COMPUTE,
                                ty: wgpu::BindingType::Texture {
                                    sample_type: wgpu::TextureSampleType::Float {
                                        filterable: device
                                            .features()
                                            .contains(wgpu::Features::FLOAT32_FILTERABLE),
                                    },
                                    view_dimension: wgpu::TextureViewDimension::D2Array,
                                    multisampled: false,
                                },
                                count: None,
                            },
                            wgpu::BindGroupLayoutEntry {
                                binding: 2,
                                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT
                                    | wgpu::ShaderStages::COMPUTE,
                                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                                count: None,
                            },
                            wgpu::BindGroupLayoutEntry {
                                binding: 3,
                                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT
                                    | wgpu::ShaderStages::COMPUTE,
                                ty: wgpu::BindingType::Texture {
                                    sample_type: wgpu::TextureSampleType::Float {
                                        filterable: true,
                                    },
                                    view_dimension: wgpu::TextureViewDimension::D3,
                                    multisampled: false,
                                },
                                count: None,
                            },
                            wgpu::BindGroupLayoutEntry {
                                binding: 4,
                                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT
                                    | wgpu::ShaderStages::COMPUTE,
                                ty: wgpu::BindingType::Texture {
                                    sample_type: wgpu::TextureSampleType::Float {
                                        filterable: true,
                                    },
                                    view_dimension: wgpu::TextureViewDimension::D3,
                                    multisampled: false,
                                },
                                count: None,
                            },
                            wgpu::BindGroupLayoutEntry {
                                binding: 5,
                                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT
                                    | wgpu::ShaderStages::COMPUTE,
                                ty: wgpu::BindingType::Texture {
                                    sample_type: wgpu::TextureSampleType::Float {
                                        filterable: true,
                                    },
                                    view_dimension: wgpu::TextureViewDimension::D2,
                                    multisampled: false,
                                },
                                count: None,
                            },
                            wgpu::BindGroupLayoutEntry {
                                binding: 6,
                                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT
                                    | wgpu::ShaderStages::COMPUTE,
                                ty: wgpu::BindingType::Texture {
                                    sample_type: wgpu::TextureSampleType::Depth,
                                    view_dimension: wgpu::TextureViewDimension::D2,
                                    multisampled: false,
                                },
                                count: None,
                            },
                            wgpu::BindGroupLayoutEntry {
                                binding: 7,
                                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT
                                    | wgpu::ShaderStages::COMPUTE,
                                ty: wgpu::BindingType::Texture {
                                    sample_type: wgpu::TextureSampleType::Float {
                                        filterable: device
                                            .features()
                                            .contains(wgpu::Features::FLOAT32_FILTERABLE),
                                    },
                                    view_dimension: wgpu::TextureViewDimension::D2Array,
                                    multisampled: false,
                                },
                                count: None,
                            },
                        ],
                    });

                let cloud_temporal_bg_layout =
                    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                        label: Some("cloud temporal bind group layout"),
                        entries: &[
                            wgpu::BindGroupLayoutEntry {
                                binding: 0,
                                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT
                                    | wgpu::ShaderStages::COMPUTE,
                                ty: wgpu::BindingType::Texture {
                                    sample_type: wgpu::TextureSampleType::Float {
                                        filterable: true,
                                    },
                                    view_dimension: wgpu::TextureViewDimension::D2,
                                    multisampled: false,
                                },
                                count: None,
                            },
                            wgpu::BindGroupLayoutEntry {
                                binding: 1,
                                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT
                                    | wgpu::ShaderStages::COMPUTE,
                                ty: wgpu::BindingType::Texture {
                                    sample_type: wgpu::TextureSampleType::Float {
                                        filterable: true,
                                    },
                                    view_dimension: wgpu::TextureViewDimension::D2,
                                    multisampled: false,
                                },
                                count: None,
                            },
                            wgpu::BindGroupLayoutEntry {
                                binding: 2,
                                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT
                                    | wgpu::ShaderStages::COMPUTE,
                                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                                count: None,
                            },
                        ],
                    });

                self.camera_buffer = Some(camera_buffer);
                self.camera_layout = Some(camera_layout);
                self.camera_bind_group = Some(camera_bind_group);

                self.lighting_buffer = Some(lighting_buffer);
                self.lighting_layout = Some(lighting_layout);
                self.lighting_bind_group = Some(lighting_bind_group);
                self.torch_blockage = Some(torch_blockage);
                self.sky_volume = Some(sky_volume);
                self.atmosphere_layout = Some(atmosphere_layout);

                self.world_surface_layout = Some(world_surface_layout);
                self.cloud_texture_layout = Some(cloud_texture_layout);
                self.cloud_render_layout = Some(cloud_render_layout);
                self.cloud_temporal_layout = Some(cloud_temporal_bg_layout);

                self.stage = GpuInitStage::CloudFields;
                Ok(None)
            }

            GpuInitStage::CloudFields => {
                let bootstrap = self.bootstrap.as_mut().context("bootstrap missing")?;

                // Poll all workers each step and keep any partial results we already have.
                // This stays non-blocking and avoids artificially serializing readiness.
                let mut waiting = false;

                if bootstrap.noise_threads.shape_noise_data.is_none() {
                    match bootstrap.noise_threads.shape_noise_rx.try_recv() {
                        Ok(data) => bootstrap.noise_threads.shape_noise_data = Some(data),
                        Err(mpsc::TryRecvError::Empty) => waiting = true,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            anyhow::bail!("shape noise worker disconnected");
                        }
                    }
                }

                if bootstrap.noise_threads.detail_noise_data.is_none() {
                    match bootstrap.noise_threads.detail_noise_rx.try_recv() {
                        Ok(data) => bootstrap.noise_threads.detail_noise_data = Some(data),
                        Err(mpsc::TryRecvError::Empty) => waiting = true,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            anyhow::bail!("detail noise worker disconnected");
                        }
                    }
                }

                if bootstrap.noise_threads.weather_tex_data.is_none() {
                    match bootstrap.noise_threads.weather_tex_rx.try_recv() {
                        Ok(data) => bootstrap.noise_threads.weather_tex_data = Some(data),
                        Err(mpsc::TryRecvError::Empty) => waiting = true,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            anyhow::bail!("weather texture worker disconnected");
                        }
                    }
                }

                if waiting
                    || bootstrap.noise_threads.shape_noise_data.is_none()
                    || bootstrap.noise_threads.detail_noise_data.is_none()
                    || bootstrap.noise_threads.weather_tex_data.is_none()
                {
                    return Ok(None);
                }

                let shape_noise_data = bootstrap
                    .noise_threads
                    .shape_noise_data
                    .take()
                    .ok_or_else(|| anyhow::anyhow!("shape noise data missing"))?;
                let detail_noise_data = bootstrap
                    .noise_threads
                    .detail_noise_data
                    .take()
                    .ok_or_else(|| anyhow::anyhow!("detail noise data missing"))?;
                let weather_tex_data = bootstrap
                    .noise_threads
                    .weather_tex_data
                    .take()
                    .ok_or_else(|| anyhow::anyhow!("weather texture data missing"))?;

                let device = &bootstrap.device;
                let queue = &bootstrap.queue;
                let config = &bootstrap.config;

                let cloud_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                    label: Some("cloud sampler"),
                    address_mode_u: wgpu::AddressMode::ClampToEdge,
                    address_mode_v: wgpu::AddressMode::ClampToEdge,
                    address_mode_w: wgpu::AddressMode::ClampToEdge,
                    mag_filter: wgpu::FilterMode::Linear,
                    min_filter: wgpu::FilterMode::Linear,
                    mipmap_filter: wgpu::MipmapFilterMode::Linear,
                    ..Default::default()
                });

                let cloud_field_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                    label: Some("cloud field sampler"),
                    address_mode_u: wgpu::AddressMode::Repeat,
                    address_mode_v: wgpu::AddressMode::Repeat,
                    address_mode_w: wgpu::AddressMode::Repeat,
                    mag_filter: wgpu::FilterMode::Linear,
                    min_filter: wgpu::FilterMode::Linear,
                    mipmap_filter: wgpu::MipmapFilterMode::Linear,
                    ..Default::default()
                });

                let (weather_primary_tex, weather_primary_view) = Gpu::create_weather_texture(
                    device,
                    queue,
                    "weather primary",
                    &weather_tex_data,
                );
                let zero_secondary = vec![0u8; weather_tex_data.len()];
                let (weather_secondary_tex, weather_secondary_view) = Gpu::create_weather_texture(
                    device,
                    queue,
                    "weather secondary",
                    &zero_secondary,
                );
                let zero_shadow = vec![0u8; weather_tex_data.len()];
                let (cloud_shadow_tex, cloud_shadow_view) =
                    Gpu::create_weather_texture(device, queue, "cloud shadow field", &zero_shadow);
                let shape_noise_view = Gpu::create_shape_noise_3d(device, queue, shape_noise_data);
                let detail_noise_view =
                    Gpu::create_detail_noise_3d(device, queue, detail_noise_data);
                let blue_noise_view = Gpu::create_blue_noise_texture(device, queue);

                let (cloud_target_tex, cloud_target) = Gpu::create_cloud_target(device, config);

                // create_cloud_texture() already adds RENDER_ATTACHMENT | TEXTURE_BINDING.
                // extra usages are only the additional flags specific to each role.
                let (cloud_current_tex, cloud_current_view) = Gpu::create_cloud_texture(
                    device,
                    config,
                    "cloud current",
                    wgpu::TextureUsages::COPY_SRC,
                );

                let (cloud_history_tex, cloud_history_view) = Gpu::create_cloud_texture(
                    device,
                    config,
                    "cloud history",
                    wgpu::TextureUsages::COPY_DST,
                );

                let cloud_temporal_bind_group = Gpu::create_cloud_temporal_bind_group(
                    device,
                    self.cloud_temporal_layout.as_ref().context("cloud temporal layout missing")?,
                    &cloud_sampler,
                    &cloud_current_view,
                    &cloud_history_view,
                );

                let cloud_bind_group = Gpu::create_cloud_bind_group(
                    device,
                    self.cloud_texture_layout.as_ref().context("cloud texture layout missing")?,
                    &cloud_sampler,
                    &cloud_target,
                    self.camera_buffer.as_ref().context("camera buffer missing")?,
                );

                let depth = Gpu::create_depth(device, config);
                let terrain_backstop_depth = Gpu::create_terrain_backstop_depth(device, config);
                let cloud_render_bind_group = Gpu::create_cloud_render_bind_group(
                    device,
                    self.cloud_render_layout.as_ref().context("cloud render layout missing")?,
                    &cloud_field_sampler,
                    &weather_primary_view,
                    &weather_secondary_view,
                    &shape_noise_view,
                    &detail_noise_view,
                    &blue_noise_view,
                    &depth,
                    &cloud_shadow_view,
                );
                let atmosphere_runtime = AtmosphereRuntime::new(
                    device,
                    queue,
                    self.atmosphere_layout.as_ref().context("atmosphere layout missing")?.clone(),
                    self.camera_layout.as_ref().context("camera layout missing")?,
                    self.lighting_layout.as_ref().context("lighting layout missing")?,
                    self.camera_bind_group.as_ref().context("camera bind group missing")?,
                    scene_dims(config.width, config.height).0,
                    scene_dims(config.width, config.height).1,
                    &bootstrap.default_lighting,
                    &CloudControls::default(),
                    bootstrap.pipeline_cache.as_ref().map(pipeline_cache::DiskCache::cache),
                );

                self.cloud_sampler = Some(cloud_sampler);
                self.cloud_field_sampler = Some(cloud_field_sampler);
                self.weather_primary_tex = Some(weather_primary_tex);
                self.weather_primary_view = Some(weather_primary_view);
                self.weather_secondary_tex = Some(weather_secondary_tex);
                self.weather_secondary_view = Some(weather_secondary_view);
                self.cloud_shadow_tex = Some(cloud_shadow_tex);
                self.cloud_shadow_view = Some(cloud_shadow_view);
                self.shape_noise_view = Some(shape_noise_view);
                self.detail_noise_view = Some(detail_noise_view);
                self.blue_noise_view = Some(blue_noise_view);
                self.cloud_target_tex = Some(cloud_target_tex);
                self.cloud_target = Some(cloud_target);
                self.cloud_current_tex = Some(cloud_current_tex);
                self.cloud_current_view = Some(cloud_current_view);
                self.cloud_history_tex = Some(cloud_history_tex);
                self.cloud_history_view = Some(cloud_history_view);
                self.cloud_bind_group = Some(cloud_bind_group);
                self.cloud_render_bind_group = Some(cloud_render_bind_group);
                self.cloud_temporal_bind_group = Some(cloud_temporal_bind_group);

                self.depth = Some(depth);
                self.terrain_backstop_depth = Some(terrain_backstop_depth);
                self.atmosphere_runtime = Some(atmosphere_runtime);

                self.stage = GpuInitStage::ShaderModules;
                Ok(None)
            }

            GpuInitStage::ShaderModules => {
                let bootstrap = self.bootstrap.as_ref().context("bootstrap missing")?;
                let device = &bootstrap.device;
                let float_filterable = device.features().contains(wgpu::Features::FLOAT32_FILTERABLE);
                let hardware_weather_filtering = device.features().contains(wgpu::Features::FLOAT32_FILTERABLE)
                    && !std::env::args().any(|arg| arg == "--benchmark-reference-weather-filtering");
                let dev_override = std::env::var_os("VOXEL_SHADER_DEV_DIR").is_some();
                let world_source = if dev_override {
                    world_shader_source_for_filtering(hardware_weather_filtering)
                } else if hardware_weather_filtering {
                    include_str!(concat!(env!("OUT_DIR"), "/validated_world_filtered.wgsl")).to_owned()
                } else {
                    include_str!(concat!(env!("OUT_DIR"), "/validated_world.wgsl")).to_owned()
                };
                let world_fingerprint=format!("{:016x}",crate::shader_sources::source_fingerprint(&world_source));
                let validated=if hardware_weather_filtering { env!("VOXEL_VALIDATED_FILTERED_WORLD_FNV") }
                    else { env!("VOXEL_VALIDATED_WORLD_FNV") };
                // A stale build is fatal; a VOXEL_SHADER_DEV_DIR override is expected to
                // differ and is validated by wgpu when the module is created below.
                let build_match = world_fingerprint == validated;
                anyhow::ensure!(build_match || dev_override,
                    "Build/runtime WGSL source mismatch: built validator={validated}, runtime={world_fingerprint}");
                println!("[shader-validation] world_fnv1a64={world_fingerprint} build_match={build_match} dev_override={dev_override} hardware_weather_filtering={hardware_weather_filtering}");
                // Same modules, labels and creation order as before; VOXEL_PARALLEL_SHADER_MODULES=1
                // compiles them on workers and joins before the Pipelines stage.
                // --defer-shader-modules with deferred or lazy shadow pipelines: the shadow
                // module leaves this batch and compiles on the first shadow build.
                let defer_shadow_module = pipeline_cache::defer_shader_modules()
                    && (shadow::lazy_shadow_pipelines() || pipeline_cache::defer_shadow_pipelines());
                let mut sources: Vec<(&'static str, String)> = vec![
                    ("cloud shader", cloud_shader_source_for_filtering(float_filterable).into()),
                    ("cloud composite shader", cloud_composite_shader_source().into()),
                    ("sky shader", sky_shader_source_for_filtering(float_filterable).into()),
                    ("world shader", world_source),
                    ("line shader", LINE_SHADER.into()),
                    ("shadow shader", SHADOW_SHADER.into()),
                    ("ui shader", UI_SHADER.into()),
                    ("cloud temporal shader", cloud_temporal_shader_source().into()),
                ];
                if defer_shadow_module {
                    sources.retain(|(label, _)| *label != "shadow shader");
                }
                let mut modules = pipeline_cache::compile_shader_modules(device, sources)?.into_iter();
                let mut next = |label: &str| modules.next().with_context(|| format!("{label} missing"));
                self.cloud_shader = Some(next("cloud shader")?);
                self.cloud_composite_shader = Some(next("cloud composite shader")?);
                self.sky_shader = Some(next("sky shader")?);
                self.world_shader = Some(next("world shader")?);
                self.line_shader = Some(next("line shader")?);
                self.shadow_shader = Some(if defer_shadow_module {
                    pipeline_cache::LazyShaderModule::deferred("shadow shader", SHADOW_SHADER)
                } else {
                    pipeline_cache::LazyShaderModule::ready("shadow shader", SHADOW_SHADER, next("shadow shader")?)
                });
                self.ui_shader = Some(next("ui shader")?);
                self.cloud_temporal_shader = Some(next("cloud temporal shader")?);

                self.stage = GpuInitStage::Pipelines;
                Ok(None)
            }

            GpuInitStage::Pipelines => {
                let bootstrap = self.bootstrap.as_ref().context("bootstrap missing")?;
                let device = &bootstrap.device;
                let config = &bootstrap.config;
                let pipeline_cache = bootstrap.pipeline_cache.as_ref().map(pipeline_cache::DiskCache::cache);
                let camera_l = self.camera_layout.as_ref().context("camera layout missing")?;
                let lighting_l = self.lighting_layout.as_ref().context("lighting layout missing")?;
                let atmosphere_l = self.atmosphere_layout.as_ref().context("atmosphere layout missing")?;
                let cloud_render_l = self.cloud_render_layout.as_ref().context("cloud render layout missing")?;
                let surface_l = self.world_surface_layout.as_ref().context("world surface layout missing")?;
                let cloud_tex_l = self.cloud_texture_layout.as_ref().context("cloud texture layout missing")?;
                let cloud_temporal_l = self.cloud_temporal_layout.as_ref().context("cloud temporal layout missing")?;

                let cloud_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("cloud layout"),
                    bind_group_layouts: &[
                        Some(camera_l),
                        Some(lighting_l),
                        Some(atmosphere_l),
                        Some(cloud_render_l),
                    ],
                    immediate_size: 0,
                });

                let sky_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("sky layout"),
                    bind_group_layouts: &[
                        Some(camera_l),
                        Some(lighting_l),
                        Some(atmosphere_l),
                        Some(surface_l),
                    ],
                    immediate_size: 0,
                });

                let cloud_composite_layout =
                    device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some("cloud composite layout"),
                        bind_group_layouts: &[
                            Some(lighting_l),
                            Some(cloud_tex_l),
                            Some(atmosphere_l),
                            Some(cloud_render_l),
                        ],
                        immediate_size: 0,
                    });

                let world_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("world layout"),
                    bind_group_layouts: &[
                        Some(camera_l),
                        Some(lighting_l),
                        Some(atmosphere_l),
                        Some(surface_l),
                    ],
                    immediate_size: 0,
                });

                let line_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("line layout"),
                    bind_group_layouts: &[Some(camera_l)],
                    immediate_size: 0,
                });

                let ui_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("ui layout"),
                    bind_group_layouts: &[],
                    immediate_size: 0,
                });

                let cloud_temporal_pipeline_layout =
                    device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some("cloud temporal pipeline layout"),
                        bind_group_layouts: &[
                            Some(camera_l),
                            Some(lighting_l),
                            Some(cloud_temporal_l),
                        ],
                        immediate_size: 0,
                    });

                // A pass with no vertex buffers that draws one full-screen triangle.
                let fullscreen = |label: &str,
                                  layout: &wgpu::PipelineLayout,
                                  module: &wgpu::ShaderModule,
                                  format: wgpu::TextureFormat,
                                  blend: Option<wgpu::BlendState>,
                                  depth_stencil: Option<wgpu::DepthStencilState>| {
                    frame_pacer::time_pipeline(label, || device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                        label: Some(label),
                        layout: Some(layout),
                        vertex: wgpu::VertexState {
                            module,
                            entry_point: Some("vs_main"),
                            compilation_options: wgpu::PipelineCompilationOptions::default(),
                            buffers: &[],
                        },
                        fragment: Some(wgpu::FragmentState {
                            module,
                            entry_point: Some("fs_main"),
                            compilation_options: wgpu::PipelineCompilationOptions::default(),
                            targets: &[Some(wgpu::ColorTargetState {
                                format,
                                blend,
                                write_mask: wgpu::ColorWrites::ALL,
                            })],
                        }),
                        primitive: wgpu::PrimitiveState::default(),
                        depth_stencil,
                        multisample: Default::default(),
                        multiview_mask: None,
                        cache: pipeline_cache,
                    }))
                };

                let world_shader = self.world_shader.as_ref().unwrap();
                // mode: 0 ordinary, 1 depth-only prepass, 2 colour pass after the prepass.
                // Bit 4: no back-face cull, for the two-sided tuft run (blades
                // are stored once instead of once per winding).
                let world_pipeline = |backstop: bool, mode: u8| {
                    let label = if backstop { "world pipeline backstop" } else { "world pipeline" };
                    frame_pacer::time_pipeline(label, || create_world_pipeline(device, &world_layout, world_shader, pipeline_cache, backstop, mode))
                };

                let line_shader = self.line_shader.as_ref().unwrap();
                let line_pipeline = |label: &str, blend: wgpu::BlendState, depth_compare| {
                    frame_pacer::time_pipeline(label, || device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                        label: Some(label),
                        layout: Some(&line_layout),
                        vertex: wgpu::VertexState {
                            module: line_shader,
                            entry_point: Some("vs_main"),
                            compilation_options: wgpu::PipelineCompilationOptions::default(),
                            buffers: &[Some(wgpu::VertexBufferLayout {
                                array_stride: std::mem::size_of::<LineVertex>() as u64,
                                step_mode: wgpu::VertexStepMode::Vertex,
                                attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x4],
                            })],
                        },
                        fragment: Some(wgpu::FragmentState {
                            module: line_shader,
                            entry_point: Some("fs_main"),
                            compilation_options: wgpu::PipelineCompilationOptions::default(),
                            targets: &[Some(wgpu::ColorTargetState {
                                format: postprocess::SCENE_FORMAT,
                                blend: Some(blend),
                                write_mask: wgpu::ColorWrites::ALL,
                            })],
                        }),
                        primitive: wgpu::PrimitiveState {
                            topology: wgpu::PrimitiveTopology::LineList,
                            ..Default::default()
                        },
                        depth_stencil: Some(wgpu::DepthStencilState {
                            format: wgpu::TextureFormat::Depth32Float,
                            depth_write_enabled: Some(false),
                            depth_compare: Some(depth_compare),
                            stencil: Default::default(),
                            bias: Default::default(),
                        }),
                        multisample: Default::default(),
                        multiview_mask: None,
                        cache: pipeline_cache,
                    }))
                };

                let ui_shader = self.ui_shader.as_ref().unwrap();
                let ui_pipeline = || {
                    frame_pacer::time_pipeline("ui pipeline", || device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                        label: Some("ui pipeline"),
                        layout: Some(&ui_layout),
                        vertex: wgpu::VertexState {
                            module: ui_shader,
                            entry_point: Some("vs_main"),
                            compilation_options: wgpu::PipelineCompilationOptions::default(),
                            buffers: &[Some(wgpu::VertexBufferLayout {
                                array_stride: std::mem::size_of::<UiVertex>() as u64,
                                step_mode: wgpu::VertexStepMode::Vertex,
                                attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x3],
                            })],
                        },
                        fragment: Some(wgpu::FragmentState {
                            module: ui_shader,
                            entry_point: Some("fs_main"),
                            compilation_options: wgpu::PipelineCompilationOptions::default(),
                            targets: &[Some(wgpu::ColorTargetState {
                                format: config.format,
                                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                                write_mask: wgpu::ColorWrites::ALL,
                            })],
                        }),
                        primitive: wgpu::PrimitiveState::default(),
                        depth_stencil: None,
                        multisample: Default::default(),
                        multiview_mask: None,
                        cache: pipeline_cache,
                    }))
                };

                let premultiplied_over = wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                    operation: wgpu::BlendOperation::Add,
                };
                let invert_blend = wgpu::BlendState {
                    color: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::OneMinusDst,
                        dst_factor: wgpu::BlendFactor::Zero,
                        operation: wgpu::BlendOperation::Add,
                    },
                    alpha: wgpu::BlendComponent::OVER,
                };
                let sky_depth = wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::Equal),
                    stencil: Default::default(),
                    bias: Default::default(),
                };
                let cloud_shader = self.cloud_shader.as_ref().context("cloud shader missing")?;
                let sky_shader = self.sky_shader.as_ref().context("sky shader missing")?;
                let composite_shader = self.cloud_composite_shader.as_ref().context("cloud composite shader missing")?;
                let temporal_shader = self.cloud_temporal_shader.as_ref().context("cloud temporal shader missing")?;
                let shadow_shader = self.shadow_shader.as_ref().context("shadow shader missing")?;
                let blue_noise_view = self.blue_noise_view.as_ref().context("blue noise view missing")?;
                let camera_layout = self.camera_layout.as_ref().context("camera layout missing")?;
                let depth = self.depth.as_ref().context("depth target missing")?;

                // The driver compiles each shader when its pipeline is created.
                // After a shader edit that took about 4.4 s in series, so the
                // pipelines are built on parallel threads. Post-processing and
                // bounce lighting join them here instead of compiling in series
                // in `Complete`, which reuses them if the window size still matches.
                let optical_buffer = self.torch_blockage.as_ref().context("torch blockage missing")?.buffer();
                let optical_lighting = self.lighting_buffer.as_ref().context("lighting buffer missing")?;
                let foliage_atlas = foliage_atlas::Atlas::new(device, &bootstrap.queue);
                // Eleven build groups in fixed declaration order. `VOXEL_PIPELINE_THREADS`
                // bounds the workers; unset keeps one thread per group as before.
                // `--parallel-pipeline-init` splits the world pair and the prepass
                // quartet into separate jobs (13 total) and starts the heavy world
                // jobs first so the capped workers are not left behind one long group.
                use std::sync::Mutex;
                // Split is the default; `--serial-pipeline-groups` restores 11 groups.
                let split = pipeline_cache::split_bootstrap_groups();
                const SPLIT_ORDER: [usize; 13] = [5, 11, 0, 10, 12, 6, 9, 1, 2, 3, 4, 7, 8];
                let jobs = if split { SPLIT_ORDER.len() } else { 11 };
                let prepass_s = Mutex::new(None);
                let (world_b_s, prepass_b_s) = (Mutex::new(None), Mutex::new(None));
                let (cloud_s, sky_s, composite_s, temporal_s, world_s) =
                    (Mutex::new(None), Mutex::new(None), Mutex::new(None), Mutex::new(None), Mutex::new(None));
                let (backstop_s, lines_s, ui_s, shadow_s, scene_s) =
                    (Mutex::new(None), Mutex::new(None), Mutex::new(None), Mutex::new(None), Mutex::new(None));
                let timed = |label: &str, build: &dyn Fn()| pipeline_cache::timed(label, false, build);
                let run = |index: usize| match index {
                    0 => timed("scene passes", &|| {
                        let key = scene_pass_key(config);
                        let postprocess = postprocess::PostProcess::new(device, config, blue_noise_view, pipeline_cache);
                        let indirect = indirect::IndirectLighting::new(
                            device, &scene_config(config), camera_layout, depth, &postprocess.scene, optical_buffer, optical_lighting, pipeline_cache);
                        pipeline_cache::fill(&scene_s, (key, postprocess, indirect));
                    }),
                    1 => timed("cloud pipeline", &|| pipeline_cache::fill(&cloud_s, fullscreen("cloud pipeline", &cloud_layout,
                        cloud_shader, wgpu::TextureFormat::Rgba16Float, None, None))),
                    2 => timed("sky pipeline", &|| pipeline_cache::fill(&sky_s, fullscreen("sky pipeline", &sky_layout, sky_shader,
                        postprocess::SCENE_FORMAT, Some(wgpu::BlendState::REPLACE), Some(sky_depth.clone())))),
                    3 => timed("cloud composite pipeline", &|| {
                        let blend = wgpu::BlendState { color: premultiplied_over, alpha: premultiplied_over };
                        pipeline_cache::fill(&composite_s, fullscreen("cloud composite pipeline", &cloud_composite_layout,
                            composite_shader, postprocess::SCENE_FORMAT, Some(blend), None));
                    }),
                    4 => timed("cloud temporal pipeline", &|| pipeline_cache::fill(&temporal_s, fullscreen("cloud temporal pipeline",
                        &cloud_temporal_pipeline_layout, temporal_shader, wgpu::TextureFormat::Rgba16Float,
                        Some(wgpu::BlendState::REPLACE), None))),
                    5 if split => timed("world pipeline", &|| pipeline_cache::fill(&world_s, world_pipeline(false, 0))),
                    5 => timed("world pipelines", &|| {
                        pipeline_cache::fill(&world_s, world_pipeline(false, 0));
                        pipeline_cache::fill(&world_b_s, world_pipeline(false, 4));
                    }),
                    11 if split => timed("world two-sided pipeline", &|| pipeline_cache::fill(&world_b_s, world_pipeline(false, 4))),
                    6 => timed("terrain backstop", &|| pipeline_cache::fill(&backstop_s, world_pipeline(true, 0))),
                    7 => timed("line pipelines", &|| pipeline_cache::fill(&lines_s, (
                        line_pipeline("line pipeline", wgpu::BlendState::ALPHA_BLENDING, wgpu::CompareFunction::GreaterEqual),
                        line_pipeline("line invert pipeline", invert_blend, wgpu::CompareFunction::GreaterEqual),
                        line_pipeline("survey line pipeline", wgpu::BlendState::ALPHA_BLENDING, wgpu::CompareFunction::Always),
                    ))),
                    8 => timed("ui pipeline", &|| pipeline_cache::fill(&ui_s, ui_pipeline())),
                    9 => timed("shadow renderer", &|| pipeline_cache::fill(&shadow_s,
                        shadow::ShadowRenderer::new_lazy(device, shadow_shader, &foliage_atlas, pipeline_cache))),
                    // Depth prepass variants, built after the batch on this thread before.
                    10 if split => timed("world prepass pipelines", &|| pipeline_cache::fill(&prepass_s,
                        (world_pipeline(false, 1), world_pipeline(false, 2)))),
                    10 => timed("world prepass pipelines", &|| {
                        pipeline_cache::fill(&prepass_s, (world_pipeline(false, 1), world_pipeline(false, 2)));
                        pipeline_cache::fill(&prepass_b_s, (world_pipeline(false, 5), world_pipeline(false, 6)));
                    }),
                    12 if split => timed("world two-sided prepass pipelines", &|| pipeline_cache::fill(&prepass_b_s,
                        (world_pipeline(false, 5), world_pipeline(false, 6)))),
                    _ => {}
                };
                // Split mode maps each counter slot through SPLIT_ORDER; default runs 0..11 in order.
                let run_slot = |slot: usize| run(if split { SPLIT_ORDER.get(slot).copied().unwrap_or(usize::MAX) } else { slot });
                pipeline_cache::run_jobs(jobs, pipeline_cache::pipeline_threads(jobs), &run_slot)?;
                let cloud = pipeline_cache::take(cloud_s, "cloud pipeline")?;
                let sky = pipeline_cache::take(sky_s, "sky pipeline")?;
                let composite = pipeline_cache::take(composite_s, "cloud composite pipeline")?;
                let temporal = pipeline_cache::take(temporal_s, "cloud temporal pipeline")?;
                let world = (pipeline_cache::take(world_s, "world pipeline")?,
                    pipeline_cache::take(world_b_s, "world two-sided pipeline")?);
                let backstop = pipeline_cache::take(backstop_s, "terrain backstop")?;
                let (line, line_invert, survey_line) = pipeline_cache::take(lines_s, "line pipelines")?;
                let ui = pipeline_cache::take(ui_s, "ui pipeline")?;
                let shadow = pipeline_cache::take(shadow_s, "shadow renderer")?;
                let scene_passes = pipeline_cache::take(scene_s, "scene passes")?;
                let (prepass, two_sided_prepass) = (pipeline_cache::take(prepass_s, "world prepass pipelines")?,
                    pipeline_cache::take(prepass_b_s, "world two-sided prepass pipelines")?);
                // Every pipeline that takes the cache exists now (the atmosphere's
                // were built in `CloudFields`).
                if let Some(cache) = &bootstrap.pipeline_cache {
                    cache.save();
                }
                self.scene_passes = Some(scene_passes);
                self.cloud_pipeline = Some(cloud);
                self.sky_pipeline = Some(sky);
                self.cloud_composite_pipeline = Some(composite);
                self.cloud_temporal_pipeline = Some(temporal);
                self.world_prepass_pipelines = Some(prepass);
                self.world_two_sided_prepass = Some(two_sided_prepass);
                let (world, world_two_sided) = world;
                self.world_pipeline = Some(world);
                self.world_two_sided_pipeline = Some(world_two_sided);
                self.terrain_backstop = Some(backstop);
                self.line_pipeline = Some(line);
                self.line_invert_pipeline = Some(line_invert);
                self.survey_line_pipeline = Some(survey_line);
                self.ui_pipeline = Some(ui);
                self.shadow_renderer = Some(shadow);
                self.foliage_atlas = Some(foliage_atlas);

                self.stage = GpuInitStage::Finalize;
                Ok(None)
            }

            GpuInitStage::Finalize => {
                let bootstrap = self.bootstrap.as_ref().context("bootstrap missing")?;
                let device = &bootstrap.device;

                self.outline_stream = Some(DynamicVertexBuffer::new::<LineVertex>(
                    device,
                    "outline stream",
                    64,
                ));
                self.invert_outline_stream = Some(DynamicVertexBuffer::new::<LineVertex>(
                    device,
                    "invert outline stream",
                    64,
                ));
                self.survey_outline_stream = Some(DynamicVertexBuffer::new::<LineVertex>(
                    device,
                    "survey outline stream",
                    64,
                ));
                self.ui_stream = Some(DynamicVertexBuffer::new::<UiVertex>(
                    device,
                    "ui stream",
                    1024,
                ));

                let horizon_detail = horizon::detail::Gpu::new(device);
                let water_ripples = water_ripples::Tile::new(device);
                let terrain_materials = terrain_material_table::Table::new(device);
                let world_surface_bind_group = Gpu::create_world_surface_bind_group(
                    device,
                    self.world_surface_layout.as_ref().unwrap(),
                    &self.shadow_renderer.as_ref().unwrap().uniform_buffer,
                    &self.shadow_renderer.as_ref().unwrap().depth_view,
                    &self.shadow_renderer.as_ref().unwrap().depth_sampler,
                    self.cloud_shadow_view.as_ref().unwrap(),
                    self.cloud_field_sampler.as_ref().unwrap(),
                    &horizon_detail,
                    self.terrain_backstop_depth.as_ref().unwrap(),
                    self.foliage_atlas.as_ref().unwrap(),
                    &water_ripples.buffer,
                    &terrain_materials.buffer,
                );
                self.water_ripples = Some(water_ripples);
                self.terrain_materials = Some(terrain_materials);
                self.world_surface_bind_group = Some(world_surface_bind_group);
                self.horizon_detail = Some(horizon_detail);

                // Do not recurse into self.step() here. Keep the staged init explicit and
                // let the outer bootstrap loop call step() again on the next tick.
                pipeline_cache::note_renderer_init();
                self.stage = GpuInitStage::Complete;
                Ok(None)
            }

            GpuInitStage::Complete => {
                let bootstrap = self.bootstrap.take().expect("bootstrap missing");
                let gpu_profiler = GpuProfiler::new(&bootstrap.device, &bootstrap.queue,
                    Arc::clone(&bootstrap.device_lost));
                // Prewarm only: the posing compute pipeline joins the post-first-frame queue.
                posed_assets::PosedAssets::queue_prewarm(&bootstrap.device);
                // Built beside the other pipelines; rebuilt only if the window
                // or render resolution changed since, as their targets are sized.
                let (postprocess, indirect) = match self.scene_passes.take() {
                    Some((key, postprocess, indirect)) if key == scene_pass_key(&bootstrap.config) => {
                        (postprocess, indirect)
                    }
                    _ => {
                        let pipeline_cache = bootstrap.pipeline_cache.as_ref().map(pipeline_cache::DiskCache::cache);
                        let postprocess = postprocess::PostProcess::new(
                            &bootstrap.device,
                            &bootstrap.config,
                            self.blue_noise_view.as_ref().unwrap(),
                            pipeline_cache,
                        );
                        let indirect = indirect::IndirectLighting::new(
                            &bootstrap.device,
                            &scene_config(&bootstrap.config),
                            self.camera_layout.as_ref().unwrap(),
                            self.depth.as_ref().unwrap(),
                            &postprocess.scene,
                            self.torch_blockage.as_ref().unwrap().buffer(),
                            self.lighting_buffer.as_ref().unwrap(),
                            pipeline_cache,
                        );
                        (postprocess, indirect)
                    }
                };

                let initial_cloud_scale = cloud_scale_request(bootstrap.config.width, bootstrap.config.height);
                let portal_stage = portals::Stage::new(&bootstrap.device, self.camera_layout.clone().unwrap());
                let mut gpu = Gpu {
                    portals: portal_stage,
                    camera_medium: CameraMedium::Air,
                    water_level_m: 0.0,
                    screen_magic: [0.0; 4],
            motion_boost: 0.0,
            camera_roll: 0.0,
            camera_up: Vec3::Y,
            finite_world: false,
            no_horizon: false,
            realm_sky: false,
            manyfold_axis_y: 0.0,
                    zone_grade: crate::world::zones::NO_GRADE,
                    postprocess,
                    indirect,
                    fxaa_enabled: true,
                    globe: globe::active().then(|| globe::gpu::Globe::new(&bootstrap.device, postprocess::SCENE_FORMAT)),
                    // Task 8 drives this from the altitude tier.
                    globe_visible: globe::active(),
                    globe_driver: globe_driver::GlobeDriver::default(),
                    planet_cover_handoff: globe::band::CoverHandoff::default(),
                    globe_clock: std::time::Instant::now(),
                    tier: crate::altitude::Tier::Surface,
                    globe_disc_radius_m: 0.0,
                    horizon_globe_only: false,
                    surface: bootstrap.surface,
                    device: bootstrap.device,
                    queue: bootstrap.queue,
                    device_lost: bootstrap.device_lost,
                    upload_staging: Arc::default(),
                    chunk_upload_credits: Default::default(),
                    frame_pacer: bootstrap.frame_pacer,
                    unthrottled_present_mode: bootstrap.unthrottled_present_mode,
                    config: bootstrap.config,
                    size: bootstrap.size,
                    adapter_summary: bootstrap.adapter_summary,

                    camera_buffer: self.camera_buffer.take().unwrap(),
                    last_camera_bytes: Vec::new(),
                    camera_bind_group: self.camera_bind_group.take().unwrap(),

                    lighting_buffer: self.lighting_buffer.take().unwrap(),
                    last_lighting_bytes: Vec::new(),
                    weather_upload_scratch: Default::default(),
                    lighting_bind_group: self.lighting_bind_group.take().unwrap(),
                    torch_blockage: self.torch_blockage.take().unwrap(),
                    sky_volume: self.sky_volume.take().unwrap(),
                    atmosphere: self.atmosphere_runtime.take().unwrap(),

                    shadow_renderer: self.shadow_renderer.take().unwrap(),
                    chunk_indirect: Default::default(),
                    gpu_cull: Default::default(),
                    draw_offsets: Default::default(),
                    render_origin: None,
                    horizon_detail: self.horizon_detail.take().unwrap(),
                    water_ripples: self.water_ripples.take().unwrap(),
                    terrain_materials: self.terrain_materials.take().unwrap(),
                    foliage_atlas: self.foliage_atlas.take().unwrap(),
                    world_surface_bind_group: self.world_surface_bind_group.take().unwrap(),

                    cloud_texture_layout: self.cloud_texture_layout.take().unwrap(),
                    cloud_render_layout: self.cloud_render_layout.take().unwrap(),
                    cloud_sampler: self.cloud_sampler.take().unwrap(),
                    cloud_field_sampler: self.cloud_field_sampler.take().unwrap(),
                    weather_primary_tex: self.weather_primary_tex.take().unwrap(),
                    weather_primary_view: self.weather_primary_view.take().unwrap(),
                    weather_secondary_tex: self.weather_secondary_tex.take().unwrap(),
                    weather_secondary_view: self.weather_secondary_view.take().unwrap(),
                    cloud_shadow_tex: self.cloud_shadow_tex.take().unwrap(),
                    cloud_shadow_view: self.cloud_shadow_view.take().unwrap(),
                    shape_noise_view: self.shape_noise_view.take().unwrap(),
                    detail_noise_view: self.detail_noise_view.take().unwrap(),
                    blue_noise_view: self.blue_noise_view.take().unwrap(),
                    cloud_bind_group: self.cloud_bind_group.take().unwrap(),
                    cloud_render_bind_group: self.cloud_render_bind_group.take().unwrap(),

                    cloud_target_tex: self.cloud_target_tex.take().unwrap(),
                    cloud_target: self.cloud_target.take().unwrap(),
                    cloud_current_tex: self.cloud_current_tex.take().unwrap(),
                    cloud_current_view: self.cloud_current_view.take().unwrap(),
                    cloud_history_tex: self.cloud_history_tex.take().unwrap(),
                    cloud_history_view: self.cloud_history_view.take().unwrap(),

                    cloud_temporal_layout: self.cloud_temporal_layout.take().unwrap(),
                    cloud_temporal_bind_group: self.cloud_temporal_bind_group.take().unwrap(),
                    cloud_temporal_pipeline: self.cloud_temporal_pipeline.take().unwrap(),

                    cloud_pipeline: self.cloud_pipeline.take().unwrap(),
                    cloud_composite_pipeline: self.cloud_composite_pipeline.take().unwrap(),
                    sky_pipeline: self.sky_pipeline.take().unwrap(),
                    world_pipeline: self.world_pipeline.take().unwrap(),
                    world_prepass_pipelines: self.world_prepass_pipelines.take(),
                    world_two_sided_pipeline: self.world_two_sided_pipeline.take().unwrap(),
                    world_two_sided_prepass: self.world_two_sided_prepass.take(),
                    terrain_backstop: self.terrain_backstop.take().unwrap(),
                    horizon: horizon::Horizon::default(),
                    planet_mesh: None,
                    outgoing_planet_mesh: None,
                    terrain_arrival: coverage::TerrainArrival::default(),
                    planet_progress: None,
                    planet_build: None,
                    scene_stream: None,
                    posed_assets: None,
                    scene_vertices: 0,
                    line_pipeline: self.line_pipeline.take().unwrap(),
                    line_invert_pipeline: self.line_invert_pipeline.take().unwrap(),
                    survey_line_pipeline: self.survey_line_pipeline.take().unwrap(),
                    ui_pipeline: self.ui_pipeline.take().unwrap(),

                    outline_stream: self.outline_stream.take().unwrap(),
                    invert_outline_stream: self.invert_outline_stream.take().unwrap(),
                    survey_outline_stream: self.survey_outline_stream.take().unwrap(),
                    ui_stream: self.ui_stream.take().unwrap(),

                    depth: self.depth.take().unwrap(),
                    terrain_backstop_depth: self.terrain_backstop_depth.take().unwrap(),

                    clear_color: bootstrap.clear_color,
                    current_lighting: bootstrap.default_lighting,
                    current_debug_view: RenderDebugView::None,
                    last_camera_pos: Vec3::ZERO,
                    last_camera_residual: Vec3::ZERO,
                    planet_eye: None,
                    last_rotation_view_proj: Mat4::IDENTITY,
                    last_camera_forward: Vec3::NEG_Z,
                    last_world_scale: 1.0,

                    // History is invalid until the first resolved cloud frame is produced.
                    cloud_history_valid: false,
                    cloud_render_scale: initial_cloud_scale,
                    cloud_governor: cloud_governor::CloudGovernor::default(),
                    last_frame_instant: Instant::now(),
                    frame_index: 0,
                    render_frame_id: 0,
                    effect_time: 0.0,
                    torch_bounce: torch_bounce::Cache::default(),
                    cloud_history_frame_stats: CloudHistoryFrameStats::default(),
                    last_weather_upload_stats: WeatherUploadStats::default(),
                    last_render_stats: RenderFrameStats::default(),
                    capture_path: None,
                    pending_captures: Vec::new(),
                    gpu_profiler,
                };

                // If the window was resized during startup, textures created early
                // in the pipeline (like depth and clouds) may have the old size.
                // Rebuilding all targets at the same size is especially expensive:
                // wgpu keeps the old resources alive until their last GPU use has
                // retired, so an unconditional resize can briefly double VRAM and
                // trigger a D3D12 out-of-memory failure during startup.
                let final_size = gpu.size;
                let configured_size = PhysicalSize::new(gpu.config.width, gpu.config.height);
                if configured_size != final_size {
                    gpu.resize(final_size);
                }

                Ok(Some(gpu))
            }
        }
    }
}
impl Gpu {
    pub fn device_usable(&self) -> bool {
        !self.device_lost.load(Ordering::Acquire)
    }

    pub fn upload_scene(&mut self, vertices: &[Vertex3]) {
        let _zone = profile_zone::zone("upload_scene");
        let fallback = crate::mesh::models::posed::with_frame(|placements, pool, generation| {
            if posed_assets::PosedAssets::supported(&self.device.limits()) {
                if !placements.is_empty() || self.posed_assets.is_some() {
                    let posed = self.posed_assets.get_or_insert_with(|| posed_assets::PosedAssets::first_use(&self.device));
                    posed.upload(&self.device, &self.queue, placements, pool, generation);
                    if posed.vertices().is_some() {
                        return None;
                    }
                }
            }
            if placements.iter().all(|p| p.count == 0) {
                return None;
            }
            let mut expanded = vertices.to_vec();
            for p in placements {
                let source = &pool[p.first as usize..(p.first + p.count) as usize];
                expanded.extend(source.iter().map(|v| {
                    crate::mesh::models::posed::pose(v, p)
                }));
            }
            Some(expanded)
        });
        let vertices = fallback.as_deref().unwrap_or(vertices);
        self.scene_vertices = vertices.len();
        if vertices.is_empty() {
            return;
        }
        let stream = self.scene_stream.get_or_insert_with(|| {
            DynamicVertexBuffer::new::<Vertex3>(
                &self.device,
                "animated scene models",
                vertices.len(),
            )
        });
        stream.upload(&self.device, &self.queue, vertices);
    }
    pub fn set_zone_grade(&mut self, grade: ([f32; 4], [f32; 4])) {
        self.zone_grade = grade;
    }

    /// Dash / slide screen boost, 0..1 (speed streaks and edge smear).
    pub fn set_motion_boost(&mut self, boost: f32) {
        self.motion_boost = if boost.is_finite() { boost.clamp(0.0, 1.0) } else { 0.0 };
    }

    /// View roll in radians (wall-run lean). Rendering only; culling stays upright.
    pub fn set_camera_up(&mut self, up: Vec3) {
        self.camera_up = up.try_normalize().unwrap_or(Vec3::Y);
    }

    pub fn set_camera_roll(&mut self, roll: f32) {
        self.camera_roll = if roll.is_finite() { roll.clamp(-0.5, 0.5) } else { 0.0 };
    }

    pub fn set_screen_magic(&mut self, intensity: f32, color: [f32; 3]) {
        self.screen_magic = [
            color[0].clamp(0.0, 2.0),
            color[1].clamp(0.0, 2.0),
            color[2].clamp(0.0, 2.0),
            intensity.clamp(0.0, 1.0),
        ];
    }

    pub fn vsync(&self) -> bool {
        self.config.present_mode == wgpu::PresentMode::AutoVsync
    }

    pub fn set_vsync(&mut self, enabled: bool) {
        if self.vsync() != enabled {
            self.config.present_mode = if enabled {
                wgpu::PresentMode::AutoVsync
            } else {
                self.unthrottled_present_mode
            };
            println!("[present] mode={:?}", self.config.present_mode);
            self.surface.configure(&self.device, &self.config);
            self.frame_pacer.reset();
        }
    }

    pub fn begin_frame_stats(&mut self) {
        self.last_weather_upload_stats = WeatherUploadStats::default();
        self.cloud_history_frame_stats = CloudHistoryFrameStats::default();
        poll_shader_watch();
        if SHADER_RELOAD_PENDING.swap(false, Ordering::AcqRel) {
            self.reload_world_shader();
        }
    }

    /// Rebuilds the terrain, props and fluids pipelines from `VOXEL_SHADER_DEV_DIR`
    /// through `create_world_pipeline`; the old pipelines stay on any error.
    fn reload_world_shader(&mut self) {
        let started = Instant::now();
        let filtering = self.device.features().contains(wgpu::Features::FLOAT32_FILTERABLE)
            && !std::env::args().any(|arg| arg == "--benchmark-reference-weather-filtering");
        let built = crate::shader_sources::reload_dev(filtering).and_then(|source| {
            let device = &self.device;
            let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("world shader (reloaded)"),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            });
            let groups: Vec<wgpu::BindGroupLayout> =
                (0..4).map(|i| self.world_pipeline.get_bind_group_layout(i)).collect();
            let group_refs: Vec<Option<&wgpu::BindGroupLayout>> = groups.iter().map(Some).collect();
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("world layout (reloaded)"),
                bind_group_layouts: &group_refs,
                immediate_size: 0,
            });
            let build = |backstop: bool, mode: u8| create_world_pipeline(device, &layout, &module, None, backstop, mode);
            let pipelines = (
                build(false, 0),
                build(false, 4),
                build(true, 0),
                self.world_prepass_pipelines.is_some().then(|| (build(false, 1), build(false, 2))),
                self.world_two_sided_prepass.is_some().then(|| (build(false, 5), build(false, 6))),
            );
            match pollster::block_on(scope.pop()) {
                Some(error) => Err(error.to_string()),
                None => Ok(pipelines),
            }
        });
        let error = match built {
            Ok((world, two_sided, backstop, prepass, two_sided_prepass)) => {
                self.world_pipeline = world;
                self.world_two_sided_pipeline = two_sided;
                self.terrain_backstop = backstop;
                self.world_prepass_pipelines = prepass;
                self.world_two_sided_prepass = two_sided_prepass;
                None
            }
            Err(error) => Some(error),
        };
        // Scene resolve (post): swapped independently; its failure keeps only its old pipelines.
        let post_error = crate::shader_sources::reload_dev_post()
            .and_then(|source| self.postprocess.reload_shader(&self.device, source))
            .err();
        // Sky: same descriptor as the startup `fullscreen("sky pipeline", ..)`; old pipeline kept on error.
        let sky_filtering = self.device.features().contains(wgpu::Features::FLOAT32_FILTERABLE);
        let sky_built = crate::shader_sources::reload_dev_sky(sky_filtering).and_then(|source| {
            let device = &self.device;
            let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("sky shader (reloaded)"),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            });
            let groups: Vec<wgpu::BindGroupLayout> =
                (0..4).map(|i| self.sky_pipeline.get_bind_group_layout(i)).collect();
            let group_refs: Vec<Option<&wgpu::BindGroupLayout>> = groups.iter().map(Some).collect();
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("sky layout (reloaded)"),
                bind_group_layouts: &group_refs,
                immediate_size: 0,
            });
            let pipeline = frame_pacer::time_pipeline("sky pipeline (reloaded)", || device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("sky pipeline (reloaded)"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: postprocess::SCENE_FORMAT,
                        blend: Some(wgpu::BlendState::REPLACE),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::Equal),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            }));
            match pollster::block_on(scope.pop()) {
                Some(error) => Err(error.to_string()),
                None => Ok(pipeline),
            }
        });
        let sky_error = match sky_built {
            Ok(pipeline) => {
                self.sky_pipeline = pipeline;
                None
            }
            Err(error) => Some(error),
        };
        // UI overlay: same descriptor as the startup `ui pipeline` (no bind groups); old one kept on error.
        let ui_built = crate::shader_sources::reload_dev_ui().and_then(|source| {
            let device = &self.device;
            let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("ui shader (reloaded)"),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            });
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("ui layout (reloaded)"),
                bind_group_layouts: &[],
                immediate_size: 0,
            });
            let pipeline = frame_pacer::time_pipeline("ui pipeline (reloaded)", || device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("ui pipeline (reloaded)"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<UiVertex>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x3],
                    })],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: self.config.format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            }));
            match pollster::block_on(scope.pop()) {
                Some(error) => Err(error.to_string()),
                None => Ok(pipeline),
            }
        });
        let ui_error = match ui_built {
            Ok(pipeline) => {
                self.ui_pipeline = pipeline;
                None
            }
            Err(error) => Some(error),
        };
        // Outline/line: same descriptors as the startup `line_pipeline(..)` closure; all three or none swap.
        let line_built = crate::shader_sources::reload_dev_line().and_then(|source| {
            let device = &self.device;
            let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("line shader (reloaded)"),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            });
            let camera = self.line_pipeline.get_bind_group_layout(0);
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("line layout (reloaded)"),
                bind_group_layouts: &[Some(&camera)],
                immediate_size: 0,
            });
            let build = |label: &str, blend: wgpu::BlendState, depth_compare| {
                frame_pacer::time_pipeline(label, || device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&layout),
                    vertex: wgpu::VertexState {
                        module: &module,
                        entry_point: Some("vs_main"),
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                        buffers: &[Some(wgpu::VertexBufferLayout {
                            array_stride: std::mem::size_of::<LineVertex>() as u64,
                            step_mode: wgpu::VertexStepMode::Vertex,
                            attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x4],
                        })],
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &module,
                        entry_point: Some("fs_main"),
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: postprocess::SCENE_FORMAT,
                            blend: Some(blend),
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::LineList,
                        ..Default::default()
                    },
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: wgpu::TextureFormat::Depth32Float,
                        depth_write_enabled: Some(false),
                        depth_compare: Some(depth_compare),
                        stencil: Default::default(),
                        bias: Default::default(),
                    }),
                    multisample: Default::default(),
                    multiview_mask: None,
                    cache: None,
                }))
            };
            let invert_blend = wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::OneMinusDst,
                    dst_factor: wgpu::BlendFactor::Zero,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent::OVER,
            };
            let pipelines = (
                build("line pipeline (reloaded)", wgpu::BlendState::ALPHA_BLENDING, wgpu::CompareFunction::GreaterEqual),
                build("line invert pipeline (reloaded)", invert_blend, wgpu::CompareFunction::GreaterEqual),
                build("survey line pipeline (reloaded)", wgpu::BlendState::ALPHA_BLENDING, wgpu::CompareFunction::Always),
            );
            match pollster::block_on(scope.pop()) {
                Some(error) => Err(error.to_string()),
                None => Ok(pipelines),
            }
        });
        let line_error = match line_built {
            Ok((line, invert, survey)) => {
                self.line_pipeline = line;
                self.line_invert_pipeline = invert;
                self.survey_line_pipeline = survey;
                None
            }
            Err(error) => Some(error),
        };
        // Entity posing compute pipeline; it is built lazily, so nothing swaps before the first posed entity.
        let entity_live = self.posed_assets.is_some();
        let entity_error = match self.posed_assets.as_mut() {
            Some(posed) => crate::shader_sources::reload_dev_posed()
                .and_then(|source| posed.reload(&self.device, source)).err(),
            None => None,
        };
        // Shadow pipelines only when opted in; the old ones stay on any error.
        let shadow_started = Instant::now();
        let (shadow_swapped, shadow_error) = if SHADER_RELOAD_SHADOW.swap(false, Ordering::AcqRel) {
            match crate::shader_sources::reload_dev_shadow()
                .and_then(|source| self.shadow_renderer.reload_pipelines(&self.device, source)) {
                Ok(()) => (true, None),
                Err(error) => (false, Some(error)),
            }
        } else {
            (false, None)
        };
        let shadow_reload_ms = shadow_started.elapsed().as_secs_f64() * 1000.0;
        // Terrain cull/compaction compute; built lazily, so nothing swaps before the GPU cull runs.
        let cull_started = Instant::now();
        let (cull_live, cull_error) = match crate::shader_sources::reload_dev_cull()
            .and_then(|source| self.gpu_cull.reload(&self.device, source)) {
            Ok(live) => (live, None),
            Err(error) => (false, Some(error)),
        };
        let cull_reload_ms = cull_started.elapsed().as_secs_f64() * 1000.0;
        eprintln!("[shader-dev] cull live={cull_live} cull_reload_ms={cull_reload_ms:.1} cull_error={cull_error:?} source_reloaded={}",
            streaming::gpu_cull::reloaded_source_active());
        let reload_ms = started.elapsed().as_secs_f64() * 1000.0;
        eprintln!("[shader-dev] reload ok={} reload_ms={reload_ms:.1} error={error:?} post_error={post_error:?} sky_error={sky_error:?} ui_error={ui_error:?} line_error={line_error:?} entity_error={entity_error:?} shadow_swapped={shadow_swapped} shadow_error={shadow_error:?}", error.is_none());
        if let Ok(mut last) = SHADER_RELOAD_LAST.lock() {
            let reloads = last.as_ref().map_or(0, |r| r.reloads) + 1;
            *last = Some(ShaderReloadRecord { ok: error.is_none(), reload_ms, error, reloads,
                post_ok: post_error.is_none(), post_error, sky_ok: sky_error.is_none(), sky_error,
                ui_ok: ui_error.is_none(), ui_error, line_ok: line_error.is_none(), line_error,
                entity_ok: entity_error.is_none(), entity_error, entity_live,
                shadow_swapped, shadow_reload_ms, shadow_error,
                cull_ok: cull_error.is_none(), cull_error, cull_live, cull_reload_ms });
        }
    }

    pub fn last_render_stats(&self) -> RenderFrameStats {
        self.last_render_stats
    }

    pub fn last_weather_upload_stats(&self) -> WeatherUploadStats {
        self.last_weather_upload_stats
    }

    fn invalidate_cloud_history_with_reason(&mut self, reason: CloudHistoryInvalidationReason) {
        self.cloud_history_valid = false;
        self.cloud_history_frame_stats.invalidations = 1;
        match reason {
            CloudHistoryInvalidationReason::CameraMotion => {
                self.cloud_history_frame_stats.camera_invalidations = 1;
            }
            CloudHistoryInvalidationReason::HardCut => {
                self.cloud_history_frame_stats.hard_cut_invalidations = 1;
            }
            CloudHistoryInvalidationReason::WeatherUpload => {
                self.cloud_history_frame_stats.weather_invalidations = 1;
            }
            CloudHistoryInvalidationReason::External => {
                self.cloud_history_frame_stats.external_invalidations = 1;
            }
        }
    }

    pub fn adapter_summary(&self) -> &str {
        &self.adapter_summary
    }

    fn create_world_surface_bind_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        shadow_uniform: &wgpu::Buffer,
        shadow_depth: &wgpu::TextureView,
        shadow_sampler: &wgpu::Sampler,
        cloud_shadow: &wgpu::TextureView,
        cloud_field_sampler: &wgpu::Sampler,
        horizon_detail: &horizon::detail::Gpu,
        terrain_backstop_depth: &wgpu::TextureView,
        foliage: &foliage_atlas::Atlas,
        water_ripples: &wgpu::Buffer,
        terrain_materials: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("world surface bind group"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: shadow_uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(shadow_depth),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(shadow_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(cloud_shadow),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(cloud_field_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&horizon_detail.view),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: horizon_detail.params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(terrain_backstop_depth),
                },
                wgpu::BindGroupEntry { binding: 8, resource: wgpu::BindingResource::TextureView(&foliage.view) },
                wgpu::BindGroupEntry { binding: 9, resource: wgpu::BindingResource::Sampler(&foliage.sampler) },
                wgpu::BindGroupEntry { binding: 10, resource: water_ripples.as_entire_binding() },
                terrain_material_table::bind_entry(terrain_materials),
            ],
        })
    }

    fn create_depth(
        device: &wgpu::Device,
        config: &wgpu::SurfaceConfiguration,
    ) -> wgpu::TextureView {
        device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("depth"),
                size: wgpu::Extent3d {
                    width: scene_dims(config.width, config.height).0,
                    height: scene_dims(config.width, config.height).1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Depth32Float,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default())
    }

    fn create_terrain_backstop_depth(
        device: &wgpu::Device,
        config: &wgpu::SurfaceConfiguration,
    ) -> wgpu::TextureView {
        let (width, height) = scene_dims(config.width, config.height);
        device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("terrain backstop scene depth"),
                size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Depth32Float,
                usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default())
    }

    /// Create a cloud render texture.
    /// Base usages are always:
    ///     - RENDER_ATTACHMENT
    ///     - TEXTURE_BINDING
    /// `extra_usages` adds any additional flags needed by the specific role
    /// (for example COPY_SRC for cloud_current/cloud_target, COPY_DST for history).
    fn create_cloud_texture(
        device: &wgpu::Device,
        config: &wgpu::SurfaceConfiguration,
        label: &'static str,
        extra_usages: wgpu::TextureUsages,
    ) -> (wgpu::Texture, wgpu::TextureView) {
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: scene_dims(config.width, config.height).0
                    .div_ceil(effective_cloud_render_scale(
                        scene_dims(config.width, config.height).0,
                        scene_dims(config.width, config.height).1,
                    ))
                    .max(1),
                height: scene_dims(config.width, config.height).1
                    .div_ceil(effective_cloud_render_scale(
                        scene_dims(config.width, config.height).0,
                        scene_dims(config.width, config.height).1,
                    ))
                    .max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            // COPY_SRC/COPY_DST are both required now:
            // - bootstrap current -> target on invalid history frames
            // - target -> history each frame
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST
                | extra_usages,
            view_formats: &[],
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        (tex, view)
    }

    fn create_cloud_target(
        device: &wgpu::Device,
        config: &wgpu::SurfaceConfiguration,
    ) -> (wgpu::Texture, wgpu::TextureView) {
        // Target is both render destination and copy source/destination.
        Self::create_cloud_texture(device, config, "cloud target", wgpu::TextureUsages::empty())
    }

    fn create_cloud_bind_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        target: &wgpu::TextureView,
        camera: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cloud bind group"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: camera.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(target),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        })
    }

    fn create_cloud_temporal_bind_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        current: &wgpu::TextureView,
        history: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cloud temporal bind group"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(current),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(history),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        })
    }

    fn create_cloud_render_bind_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        weather_primary: &wgpu::TextureView,
        weather_secondary: &wgpu::TextureView,
        shape_noise: &wgpu::TextureView,
        detail_noise: &wgpu::TextureView,
        blue_noise: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        cloud_shadow: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cloud render bind group"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(weather_primary),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(weather_secondary),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(shape_noise),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(detail_noise),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(blue_noise),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(cloud_shadow),
                },
            ],
        })
    }

    /// Upload pre-computed shape noise data (128³, RGBA8) to a GPU texture.
    fn create_shape_noise_3d(device: &wgpu::Device, queue: &wgpu::Queue, data: Vec<u8>) -> wgpu::TextureView {
        cloud_noise::upload(device, queue, data, 64).create_view(&Default::default())
    }

    /// Upload pre-computed detail noise data (32³, RGBA8) with filtered mips to a GPU texture.
    fn create_detail_noise_3d(device: &wgpu::Device, queue: &wgpu::Queue, data: Vec<u8>) -> wgpu::TextureView {
        cloud_noise::upload(device, queue, data, 32).create_view(&Default::default())
    }

    fn create_blue_noise_texture(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
        // Hash noise with its low frequencies removed, rank mapped to uniform R8.
        // The former 64px interleaved-gradient lattice was visible on distant
        // cloud bases. This larger tile has no shared diagonal phase.
        let size = 256u32;
        let total = (size * size) as usize;
        let hash = |mut v: u32| {
            v ^= v >> 16;
            v = v.wrapping_mul(0x7feb352d);
            v ^= v >> 15;
            v = v.wrapping_mul(0x846ca68b);
            ((v ^ (v >> 16)) as f64 / u32::MAX as f64) as f32
        };
        let raw: Vec<f32> = (0..total).map(|i| hash(i as u32 ^ 0xa1539e27)).collect();
        let mut ranked: Vec<(usize, f32)> = (0..total)
            .map(|i| {
                let x = i as u32 % size;
                let y = i as u32 / size;
                let at = |dx: i32, dy: i32| {
                    raw[(((y as i32 + dy).rem_euclid(size as i32) as u32) * size
                        + (x as i32 + dx).rem_euclid(size as i32) as u32)
                        as usize]
                };
                (
                    i,
                    raw[i] - (at(-1, 0) + at(1, 0) + at(0, -1) + at(0, 1)) * 0.25,
                )
            })
            .collect();
        ranked.sort_unstable_by(|a, b| a.1.total_cmp(&b.1));
        let mut data = vec![0u8; total];
        for (rank, (index, _)) in ranked.into_iter().enumerate() {
            data[index] = (rank * 256 / total) as u8;
        }
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("blue noise"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size),
                rows_per_image: Some(size),
            },
            wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
        );
        tex.create_view(&wgpu::TextureViewDescriptor::default())
    }

    /// Create a weather clipmap texture array.
    fn create_weather_texture(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        label: &str,
        data: &[u8],
    ) -> (wgpu::Texture, wgpu::TextureView) {
        let size = WEATHER_TEXTURE_RESOLUTION;

        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: WEATHER_CLIPMAP_LEVEL_COUNT as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(16 * size),
                rows_per_image: Some(size),
            },
            wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: WEATHER_CLIPMAP_LEVEL_COUNT as u32,
            },
        );
        let view = tex.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        (tex, view)
    }

    pub fn resize(&mut self, new_size: PhysicalSize<u32>) {
        if new_size.width == 0 || new_size.height == 0 {
            return;
        }
        self.size = new_size;
        self.config.width = new_size.width;
        self.config.height = new_size.height;
        self.surface.configure(&self.device, &self.config);
        self.frame_pacer.reset();
        self.resize_scene_targets();
    }

    fn resize_scene_targets(&mut self) {
        let (scene_width, scene_height) = scene_dims(self.config.width, self.config.height);
        self.atmosphere.resize(&self.queue, scene_width, scene_height);
        self.depth = Self::create_depth(&self.device, &self.config);
        self.terrain_backstop_depth = Self::create_terrain_backstop_depth(&self.device, &self.config);
        self.world_surface_bind_group = Self::create_world_surface_bind_group(
            &self.device,
            &self.world_pipeline.get_bind_group_layout(3),
            &self.shadow_renderer.uniform_buffer,
            &self.shadow_renderer.depth_view,
            &self.shadow_renderer.depth_sampler,
            &self.cloud_shadow_view,
            &self.cloud_field_sampler,
            &self.horizon_detail,
            &self.terrain_backstop_depth,
            &self.foliage_atlas,
            &self.water_ripples.buffer,
            &self.terrain_materials.buffer,
        );
        self.postprocess.resize(&self.device, &self.config);
        self.indirect.resize(
            &self.device,
            &scene_config(&self.config),
            &self.depth,
            &self.postprocess.scene,
        );
        self.cloud_render_bind_group = Self::create_cloud_render_bind_group(
            &self.device,
            &self.cloud_render_layout,
            &self.cloud_field_sampler,
            &self.weather_primary_view,
            &self.weather_secondary_view,
            &self.shape_noise_view,
            &self.detail_noise_view,
            &self.blue_noise_view,
            &self.depth,
            &self.cloud_shadow_view,
        );
        self.resize_cloud_targets();
    }

    /// A cloud quality adjustment does not resize terrain, depth, atmosphere,
    /// postprocessing or the swapchain. Keep those allocations and bindings.
    fn resize_cloud_targets(&mut self) {
        self.cloud_render_scale = cloud_scale_request(self.size.width, self.size.height);
        (self.cloud_target_tex, self.cloud_target) =
            Self::create_cloud_target(&self.device, &self.config);
        (self.cloud_current_tex, self.cloud_current_view) = Self::create_cloud_texture(
            &self.device,
            &self.config,
            "cloud current",
            wgpu::TextureUsages::empty(),
        );
        (self.cloud_history_tex, self.cloud_history_view) = Self::create_cloud_texture(
            &self.device,
            &self.config,
            "cloud history",
            wgpu::TextureUsages::empty(),
        );
        self.cloud_bind_group = Self::create_cloud_bind_group(
            &self.device,
            &self.cloud_texture_layout,
            &self.cloud_sampler,
            &self.cloud_target,
            &self.camera_buffer,
        );
        self.cloud_temporal_bind_group = Self::create_cloud_temporal_bind_group(
            &self.device,
            &self.cloud_temporal_layout,
            &self.cloud_sampler,
            &self.cloud_current_view,
            &self.cloud_history_view,
        );

        self.cloud_history_valid = false;
    }

    /// Portal graph drawn as windows this frame; cloned only on a new revision.
    pub fn set_portals(&mut self, network: &crate::world::portals::Network, revision: u64,
        realm_gates: Vec<crate::world::portals::realm::Gate>) {
        self.portals.set_network(network, revision);
        self.portals.set_realm_gates(realm_gates);
    }

    pub fn request_acceptance_capture(&mut self, path: std::path::PathBuf) {
        capture::watch(path.clone());
        self.request_capture(path);
    }

    pub fn horizon_budget_exhausted(&self, world: &crate::world::World) -> bool { self.horizon.budget_exhausted_for(world) }

    pub fn request_capture(&mut self, path: std::path::PathBuf) {
        if let Some(prev) = self.capture_path.replace(path) {
            capture::cancel_live_frame(&prev);
        }
    }

    pub fn set_tier(&mut self, tier: crate::altitude::Tier) {
        self.globe_driver.set_tier(tier);
        self.tier = tier;
    }

    /// Drives the globe for this frame; `projection` is the conventional terrain projection.
    pub fn update_globe(&mut self, world: &crate::world::World, day: &crate::world::DayNightCycle, eye_m: glam::DVec3, forward: Vec3, up: Vec3, projection: Mat4, focal_px: f32) {
        if !self.device_usable() { return; }
        let Some(globe) = self.globe.as_mut() else { return };
        // Same up the terrain view builds: gravity frame, then wall-run roll about forward.
        let up = up.try_normalize().unwrap_or(Vec3::Y);
        let up = if self.camera_roll.abs() > 1e-5 {
            glam::Quat::from_axis_angle(forward.normalize_or_zero(), self.camera_roll) * up
        } else {
            up
        };
        let view = globe_driver::GlobeView {
            eye_m,
            forward,
            up,
            projection: REVERSE_Z * projection,
            sun_dir: self.current_lighting.sun_dir,
            moon_dir: self.current_lighting.moon_dir,
            moon_intensity: self.current_lighting.moon_intensity,
            sky_light: { let [r, g, b] = self.current_lighting.ambient_color; [r, g, b, self.current_lighting.daylight] },
            moon_disc: if world.sample_config().is_planet() && !self.current_lighting.hell {
                crate::planet::moon_disc(eye_m, crate::planet::tick_of(day))
            } else {
                [0.0; 4]
            },
            focal_px,
            sky_time_s: self.effect_time,
            clouds: day.cloud_controls(),
            weather_seed: day.weather_seed(),
            weather_days: crate::world::synoptic::days(day),
            clock_s: self.globe_clock.elapsed().as_secs_f64(),
            debug_view: self.current_debug_view.as_u32(),
        };
        let clusters = || globe::shell::factory_clusters(world);
        let cfg = world.sample_config();
        self.globe_driver.update(globe, &self.queue, cfg, &crate::world::storage::save_directory, &view, &clusters);
        self.planet_cover_handoff.update(
            eye_m.y, view.clock_s,
            cfg.is_planet() && self.globe_visible && self.globe_driver.ground_ready_for(cfg),
            self.planet_mesh.as_ref().is_some_and(|mesh| mesh.cfg == cfg),
        );
        if self.globe_driver.running() {
            let chunk_m = CHUNK_SIZE as f32 * world.voxel_scale.meters();
            // Fade only over a horizon which will actually be submitted. A
            // pending/disabled horizon, or a planet cover replaced by this
            // globe, cannot fill the transparent band beneath it.
            let horizon_drawn = !self.horizon_globe_only && !self.globe_driver.orbit_view()
                && self.planet_mesh.is_none() && self.horizon.mesh.is_some()
                && self.horizon.published_source() == Some(world.sample_config())
                && !render_isolation().skip_horizon;
            let radius = if horizon_drawn { self.globe_disc_radius_m } else { 0.0 };
            let mask = globe::band::GlobeMask::new(*self.horizon.resident_coverage(), chunk_m, radius, eye_m);
            globe.set_mask(&self.queue, &mask);
        }
    }

    pub fn globe_stats(&self) -> globe_driver::GlobeStats {
        self.globe_driver.stats()
    }

    /// From orbit the globe supplies its own weather and cloud shadows.
    /// Resume clipmap work before descent reaches the volumetric handoff.
    pub fn needs_local_cloud_weather(&self, altitude_m: f32) -> bool {
        altitude_m <= globe::shell::HANDOFF_FALLBACK_TOP_M as f32
            || !(self.globe_visible && self.globe_driver.planet_world() && self.globe_driver.ground_ready())
            || self.current_debug_view.as_u32() != 0
    }

    pub fn update_horizon(
        &mut self,
        world: &mut crate::world::World,
        eye: Vec3,
        coverage_radius: f32,
        resident: coverage::ResidentCoverage,
        desired_resident: coverage::ResidentCoverage,
        cache:&streaming::ChunkCache,
        fov_degrees:f32,
        fast_start: bool,
    ) {
        let cfg = world.sample_config();
        self.terrain_arrival = coverage::TerrainArrival::default();
        self.finite_world = cfg.world_type == crate::world::WorldType::Manyfold;
        self.no_horizon = self.finite_world || cfg.world_type.realm().is_some();
        self.realm_sky = cfg.world_type == crate::world::WorldType::Nether;
        self.manyfold_axis_y = if self.finite_world {
            engine_worldgen::manyfold::axis_y(cfg.generator_version)
        } else {
            0.0
        };
        if self.outgoing_planet_mesh.as_ref().is_some_and(|(mesh, started)| {
            mesh.cfg != cfg || lod_transition_phase(*started, Instant::now()).is_none()
        }) {
            self.outgoing_planet_mesh = None;
        }
        if self.no_horizon {
            self.planet_mesh = None;
            if let Some(job) = self.planet_build.take() { job.cancel.store(true, Ordering::Relaxed); }
            self.horizon.clear_mesh();
            return;
        }
        if render_isolation().skip_horizon_work {
            return;
        }
        let altitude_m = f64::from(eye.y);
        let preparing_descent = altitude_m < crate::altitude::PLANET_SURFACE_LOAD_STOP_M
            && (eye.y < self.last_camera_pos.y - 0.02 || self.planet_build.as_ref().is_some_and(|job| {
                job.cfg == cfg && job.anchor.is_some() && !job.cancel.load(Ordering::Relaxed)
            }));
        // Start the landing patch while the globe still covers most pixels.
        let high_planet_view = cfg.is_planet() && !preparing_descent
            && !crate::altitude::needs_surface_cover(self.tier, altitude_m);
        let globe_drawn = self.globe.is_some() && self.globe_visible && self.globe_driver.ground_ready_for(cfg);
        if high_planet_view && globe_drawn {
            self.horizon.set_resident_coverage(resident, desired_resident);
            if let Some(job) = &self.planet_build { job.cancel.store(true, Ordering::Relaxed); }
            if self.planet_build.as_ref().is_some_and(|job| job.worker.is_finished()) {
                self.planet_build = None;
            }
            return;
        }
        // Both planet covers and ordinary horizons join the installed perimeter.
        // Capture the same publication proof before selecting either world path.
        let root=&world.regions.view.root;
        if !self.horizon.collar_observation_current(cache.gpu_mesh_revision,cfg,root,&resident) {
            let input=cache.collar_input(self.horizon.current_collar(),&resident);
            self.horizon.set_collar_observation(input,cache.gpu_mesh_revision,cfg,Arc::clone(root),resident);
        }
        if cfg.is_planet() {
            // `eye` arrives in metres. Check the target before publishing a
            // worker result, since a teleport can change it mid-build.
            let anchor = if high_planet_view { None } else { planet::anchor_for(&cfg, eye) };
            if self.planet_mesh.as_ref().is_some_and(|mesh| mesh.cfg != cfg) { self.planet_mesh = None; }
            if let Some(job) = &self.planet_build && (job.cfg != cfg || job.anchor != anchor) {
                job.cancel.store(true, Ordering::Relaxed);
            }
            if self.planet_build.as_ref().is_some_and(|job| job.cfg != cfg) { self.planet_build = None; }
            // The shell is not a horizon mesh, but it uses the same residency
            // mask. Without this the cover never yields, so its facets stay
            // drawn through the ground after the player has arrived.
            self.horizon.set_resident_coverage(resident, desired_resident);
            // Both stages arrive as complete mapped buffers. Keep the previous
            // cover until the replacement is ready to crossfade.
            let mut published_startup = false;
            if self.outgoing_planet_mesh.is_none() {
                let ready = if self.planet_build.as_ref().is_some_and(|job| job.worker.is_finished()) {
                    self.planet_build.take().and_then(|job| job.worker.join().ok().flatten())
                } else {
                    self.planet_build.as_ref().filter(|job| !job.cancel.load(Ordering::Relaxed))
                        .and_then(|job| job.terrain.try_recv().ok().map(|mesh| {
                            eprintln!("[planet-cover-publish] stage=terrain anchor={:?} elapsed_ms={:.1}",
                                job.anchor, job.started.elapsed().as_secs_f64() * 1000.0);
                            mesh
                        }))
                };
                if let Some(mesh) = ready && mesh.cfg == cfg && mesh.anchor == anchor {
                    published_startup = !mesh.refined;
                    self.outgoing_planet_mesh = self.planet_mesh.replace(mesh)
                        .map(|previous| (previous, Instant::now()));
                }
            }
            let input = self.horizon.current_collar().cloned();
            let stale = self.planet_mesh.as_ref().is_none_or(|mesh| (!high_planet_view && !mesh.refined) || mesh.anchor != anchor
                || (input.is_some() && self.horizon.collar_settled(Instant::now())
                    && !mesh.matches_collar(input.as_ref())));
            if stale && !published_startup && self.planet_build.is_none() {
                let startup = high_planet_view || (fast_start && self.planet_mesh.is_none()
                    && engine_worldgen::planetary::active(&cfg));
                let source = self.planet_mesh.as_ref().filter(|m| m.refined && m.anchor == anchor)
                    .map(|m| Arc::clone(&m.source));
                let shells = self.planet_mesh.as_ref().map(|m| m.shells.clone()).unwrap_or_default();
                let device = self.device.clone();
                let progress = Arc::new(planet::progress::Progress::new(6 + u32::from(anchor.is_some())));
                self.planet_progress = Some(Arc::clone(&progress));
                let (send_terrain, terrain) = std::sync::mpsc::sync_channel(1);
                let cancel = Arc::new(AtomicBool::new(false));
                let cancel_worker = Arc::clone(&cancel);
                let started = Instant::now();
                let patch_first = crate::world::systems::Systems::active().enabled("planet_cover_patch_first");
                let worker = std::thread::spawn(move || {
                    let stage = if startup { "startup" } else if source.is_some() { "join" } else { "refined" };
                    let terrain_ms = std::sync::atomic::AtomicU64::new(0);
                    let coarse_ms = std::sync::atomic::AtomicU64::new(0);
                    let terrain_ready = |cpu: planet::Cpu| {
                        if cancel_worker.load(Ordering::Relaxed) { return; }
                        let now_ms = started.elapsed().as_millis() as u64;
                        let _ = coarse_ms.compare_exchange(0, now_ms.max(1), Ordering::Relaxed, Ordering::Relaxed);
                        terrain_ms.store(now_ms, Ordering::Relaxed);
                        let terrain = planet::Mesh::upload(&device, cpu);
                        let _ = send_terrain.try_send(terrain);
                    };
                    let mesh = if startup { planet::build_startup_with_progress(cfg, anchor, Some(&progress)) }
                        else { planet::build_with_progress(cfg, anchor, input, source, shells, Some(&progress),
                            Some(planet::Streaming { terrain_ready: &terrain_ready, cancel: &cancel_worker, patch_first })) };
                    if cancel_worker.load(Ordering::Relaxed) { return None; }
                    let build_ms = started.elapsed().as_secs_f64() * 1000.0;
                    let triangles = mesh.indices.len() / 3;
                    let upload_started = Instant::now();
                    progress.begin("Terrain Upload", 0);
                    let uploaded = planet::Mesh::upload(&device, mesh);
                    eprintln!("[planet-cover] stage={stage} anchor={anchor:?} triangles={} terrain_ready_ms={} build_ms={:.1} upload_ms={:.1} phases_ms:{} totals:{} coarse_ms={}",
                        triangles,terrain_ms.load(Ordering::Relaxed), build_ms,
                        upload_started.elapsed().as_secs_f64() * 1000.0, progress.phase_report(),
                        progress.phase_totals(), coarse_ms.load(Ordering::Relaxed));
                    crate::perf::session_log::event("planet-cover", format_args!("stage={stage} triangles={triangles} build_ms={build_ms:.1}"));
                    Some(uploaded)
                });
                self.planet_build = Some(planet::CoverJob { cfg, anchor, cancel, started, terrain, worker });
            }
            if !globe_drawn && self.planet_mesh.is_some() {
                self.terrain_arrival = cache.terrain_arrival(&resident, |_| true);
            }
            return;
        }
        self.planet_mesh = None;
        if let Some(job) = self.planet_build.take() { job.cancel.store(true, Ordering::Relaxed); }
        self.horizon.set_device_loss_signal(&self.device_lost);
        if !self.device_usable() || crate::low_spec::active() { return; }
        self.horizon.set_refinement_projection(self.config.height as f32/(2.0*(fov_degrees.to_radians()*0.5).tan()));
        self.horizon.set_resident_coverage(resident, desired_resident);
        let scale = world.voxel_scale.meters();
        let revision = world.revision();
        let visible_world =
            render_distance_settings().view_distance_chunks as f32 * CHUNK_SIZE as f32 * scale;
        // The horizon may only hide where resident GPU coverage is actually
        // published. A fixed fraction of the requested radius left a gap when
        // streaming had not reached that fraction yet.
        let hidden_radius = if coverage_radius.is_finite() {
            coverage_radius.clamp(0.0, visible_world)
        } else {
            0.0
        };
        self.globe_disc_radius_m = hidden_radius;
        if globe::active() {
            let (clip, keep) = globe::band::horizon_clip(self.tier, eye.as_dvec3());
            let globe_ready = self.globe_visible && self.globe_driver.ground_ready_for(cfg);
            // At a chart edge the neighbouring part of the horizon is the
            // only cover until the current world's globe tiles can draw.
            self.horizon.set_chart_clip(if globe_ready { clip } else { None });
            self.horizon_globe_only = !keep && globe_ready;
            if self.horizon_globe_only {
                // Above the load stop the globe alone draws the ground.
                self.horizon.clear_mesh();
                return;
            }
        }
        self.horizon.update(
            &self.device,
            &self.queue,
            world,
            revision,
            eye,
            hidden_radius,
            fast_start,
        );
        if !render_isolation().skip_horizon && !(self.globe_visible && self.globe_driver.orbit_view()) {
            self.terrain_arrival = cache.terrain_arrival(&resident, |column| self.horizon.covers_streaming_column(cfg, column));
        }
        if let Some(update) = self.horizon.take_detail_update() {
            self.horizon_detail.apply(&self.queue, update.as_deref());
        }
    }
    pub fn horizon_quality_columns(&mut self,cfg:crate::world::WorldSampleConfig,eye:Vec3,forward:Vec3,fov_degrees:f32)->Vec<(i32,i32)> {
        if render_isolation().skip_horizon_work { return Vec::new(); }
        let focal=self.config.height as f32/(2.0*(fov_degrees.to_radians()*0.5).tan());
        let ordinary_lod0_m=render_distance_settings().lod_start_chunks as f32*32.0*cfg.voxel_meters();
        self.horizon.quality_columns(cfg,eye,forward,focal,[self.config.width,self.config.height],ordinary_lod0_m)
    }
    pub fn horizon_quality_parent_valid(&self,snapshot:&crate::world::WorldSnapshot,eye:Vec3,columns:&[(i32,i32)])->bool {
        self.horizon.quality_parent_valid(snapshot,eye,columns)
    }
    pub fn horizon_retention_columns(&self) -> Vec<(i32,i32)> { self.horizon.retention_columns() }
    pub fn planet_loading_progress(&self, cfg: crate::world::WorldSampleConfig) -> Option<(&'static str, u64, u64)> {
        let job = self.planet_build.as_ref()?;
        if job.cfg != cfg || job.cancel.load(Ordering::Relaxed) { return None; }
        if job.worker.is_finished() { return Some(("Terrain Publication", 0, 0)); }
        let p = self.planet_progress.as_ref()?.snapshot();
        Some((p.name, p.done, p.total))
    }

    pub fn horizon_work_stage(&self) -> &'static str { self.horizon.work_stage() }
    pub fn horizon_upload_pages(&self) -> Option<(usize, usize)> { self.horizon.upload_pages() }
    pub fn horizon_building_base(&self) -> bool { self.horizon.building_base() }
    pub fn globe_enabled(&self) -> bool { self.globe.is_some() }
    pub fn horizon_published_source(&self) -> Option<crate::world::WorldSampleConfig> { self.horizon.published_source() }
    pub fn horizon_published_revision(&self) -> Option<u64> { self.horizon.published_revision() }
    pub fn horizon_baked_columns(&self, columns:&[(i32,i32)]) -> std::collections::HashSet<(i32,i32)> { self.horizon.baked_columns(columns) }

    pub fn horizon_ready(&self) -> bool {
        // Minimum-spec mode deliberately disables horizon generation. Waiting
        // for its mesh there leaves an otherwise loaded world behind the loader.
        let resident = usize::from(self.globe_driver.ground_ready());
        self.no_horizon || crate::low_spec::active() || self.planet_mesh.is_some() || render_isolation().skip_horizon_work
            || globe::band::horizon_ready(globe::active(), self.tier, self.horizon.mesh.is_some(), resident)
    }

    pub fn planet_detail_ready(&self) -> bool {
        if self.planet_eye.as_ref().is_some_and(|eye|
            !crate::altitude::needs_surface_cover(self.tier, eye.chart_m().y))
        {
            return true;
        }
        self.planet_mesh.as_ref().is_none_or(|mesh| mesh.refined
            && self.planet_build.as_ref().is_none_or(|job| job.anchor == mesh.anchor))
    }

    /// True once the current world has a far-field mesh. A later rebuild
    /// (edits, walking) must not show the terrain loader over gameplay.
    pub fn horizon_loaded_this_world(&self) -> bool {
        self.no_horizon || self.horizon.loaded_this_world() || self.planet_mesh.is_some() || render_isolation().skip_horizon_work
    }

    pub fn set_copper_reflection(&mut self, world: &crate::world::World, eye: glam::DVec3,
        forward: Vec3, up: Vec3, scale: f32) {
        self.portals.select_reflection(world, eye, forward, up, scale);
    }

    pub fn upload_camera(
        &mut self,
        precise_eye: glam::DVec3,
        world_scale: f32,
        forward: Vec3,
        projection: Mat4,
        world_seed: u32,
        generator_version: u32,
        planet_tick: u64,
        coverage_radius: f32,
    ) {
        self.horizon.set_refinement_projection(self.config.height as f32 * projection.y_axis.y.abs() * 0.5);
        // Invert only the rotation/projection. Inverting the translated f32 matrix
        // makes rays and motion estimates increasingly unstable away from the origin.
        // Capture-time A/B uses the same executable and shader pipeline.
        static MIST_DISABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let mist_disabled = *MIST_DISABLED.get_or_init(|| {
            let disabled = crate::dev_switches::is("VOXEL_LOCAL_MIST", "0");
            eprintln!("[mist] analytic_enabled={}", !disabled);
            disabled
        });
        let eye = precise_eye.as_vec3();
        let residual = (precise_eye - eye.as_dvec3()).as_vec3();
        let eye_voxels = precise_eye / f64::from(world_scale);
        let render_origin = RenderOrigin::follow(self.render_origin, eye_voxels, origin::origin_bias_voxels());
        self.render_origin = Some(render_origin);
        let eye_from_origin = render_origin.eye_uniform(precise_eye, f64::from(world_scale), residual);
        self.planet_eye = self.planet_mesh.is_some()
            .then(|| planet_frame::Eye::new(precise_eye, planet_frame::far_m(f64::from(world_scale))));
        let globe_sky = self.globe.is_some() && self.globe_visible && self.globe_driver.running();
        let planet_frame = self.planet_mesh.is_some() || self.globe_driver.planet_world() || globe_sky;
        let cur_forward = forward.normalize();
        // Callers supply a conventional 0 = near, 1 = far projection. The scene is
        // drawn reverse-Z into a 32-bit float depth buffer: 24-bit forward-Z gave
        // steps of ~1 m at 1 km and ~76 m at 8 km, so distant shoreline terrain and
        // water z-fought. Shaders that reconstruct depth read the reversed matrix.
        // Camera roll (wall run lean) tilts only the up vector.
        let roll = self.camera_roll;
        let up_axis = if roll.abs() > 1e-5 {
            glam::Quat::from_axis_angle(cur_forward, roll) * self.camera_up
        } else {
            self.camera_up
        };
        let standard_view_proj = projection
            * glam::camera::rh::view::look_to_mat4(Vec3::ZERO, cur_forward, up_axis)
            * Mat4::from_translation(-residual);
        let standard_inv_view_proj = Mat4::from_translation(eye) * standard_view_proj.inverse();
        // Cascades fit around the precise eye; f32 absolute corners lose
        // centimetres far from spawn.
        let cascade_view = shadow::CascadeView {
            inv_view_proj: (projection * glam::camera::rh::view::look_to_mat4(Vec3::ZERO, cur_forward, up_axis)).inverse(),
            eye_m: precise_eye,
            origin: render_origin,
        };
        let projection = REVERSE_Z * projection;
        let rotation_view_proj = REVERSE_Z * standard_view_proj;
        // REVERSE_Z is its own inverse, so the reversed inverse needs no second inversion.
        let inv_view_proj = standard_inv_view_proj * REVERSE_Z;
        let right = cur_forward.cross(up_axis).normalize() / projection.x_axis.x;
        let up = right.normalize().cross(cur_forward) / projection.y_axis.y;
        let prev_forward = self.last_camera_forward;

        let angular_motion = (1.0 - cur_forward.dot(prev_forward).clamp(-1.0, 1.0)).clamp(0.0, 1.0);
        let translation_delta =
            (eye - self.last_camera_pos) + (residual - self.last_camera_residual);
        let translation_motion = (translation_delta.length() / 8.0).clamp(0.0, 1.0);
        let camera_motion = (angular_motion * 6.0 + translation_motion * 0.25).clamp(0.0, 1.0);

        if CLOUD_TEMPORAL_ENABLED && camera_motion > 0.28 {
            self.invalidate_cloud_history_with_reason(CloudHistoryInvalidationReason::CameraMotion);
        }

        let render_settings = render_distance_settings();
        let visible_world =
            render_settings.view_distance_chunks as f32 * CHUNK_SIZE as f32 * world_scale;

        self.frame_index = self.frame_index.wrapping_add(1);

        let uniform = CameraUniform {
                // Terrain and outlines subtract the eye before projection.
                view_proj: rotation_view_proj.to_cols_array_2d(),
                camera_pos: [eye.x, eye.y, eye.z, self.camera_medium.uniform()],
                inv_view_proj: inv_view_proj.to_cols_array_2d(),
                world_params: [
                    world_scale,
                    world_scale.recip(),
                    camera_motion,
                    visible_world,
                ],
                scene_seed: [
                    world_seed,
                    generator_version,
                    u32::from(mist_disabled),
                    u32::from(!shadow::enabled()) | (u32::from(!indirect_lighting_enabled()) << 1)
                        | (u32::from(integrated_gpu() || crate::low_spec::active()) << 2)
                        | (u32::from(cloud_lean_march()) << 3)
                        | (u32::from(cloud_layer_occlusion_skip()) << 4)
                        | ((cloud_governor::step_tier() & 3) << 5)
                        | (u32::from(terrain_surface_relief_enabled()) << 7),
                ],
                // x: resident coverage radius; y: sea level in metres; z: radius of
                // the full-detail (LOD 0) ring in metres. The caustic spill and
                // the water waves read these without another uniform slot.
                coverage: [
                    coverage_radius,
                    self.water_level_m,
                    if render_settings.lod_levels > 1 {
                        render_settings.lod_start_chunks as f32 * CHUNK_SIZE as f32 * world_scale
                    } else {
                        visible_world
                    },
                    // Planet cover yields only to published resident columns.
                    if self.planet_eye.is_some() {
                        0.0
                    } else {
                        self.horizon.exclusion_radius()
                    },
                ],
                resident_coverage: *self.horizon.resident_coverage(),
                // Previous projection has no translation; temporal uses camera deltas.
                prev_view_proj: self.last_rotation_view_proj.to_cols_array_2d(),
                camera_forward: [
                    cur_forward.x,
                    cur_forward.y,
                    cur_forward.z,
                    self.frame_index as f32,
                ],
                ray_right: [right.x, right.y, right.z, projection.z_axis.z],
                ray_up: [up.x, up.y, up.z, projection.w_axis.z],
                previous_camera_pos: [
                    self.last_camera_pos.x,
                    self.last_camera_pos.y,
                    self.last_camera_pos.z,
                    self.horizon.visibility(),
                ],
                render_origin: render_origin.voxel.extend(0).to_array(),
                eye_from_origin: eye_from_origin.extend(0.0).to_array(),
                planet: {
                    let mesh_planet = self.planet_mesh.is_some();
                    // Keep celestial orientation independent of terrain publication and altitude tiers.
                    let mut planet = crate::planet::camera(precise_eye, planet_frame, planet_tick);
                    if !mesh_planet { planet[0][3] = 0.0; }
                    if self.globe_driver.planet_world() { crate::planet::hide_meshed_bodies(&mut planet, precise_eye, planet_tick); }
                    if self.realm_sky {
                        planet[0][3] = if self.current_lighting.hell { 2.0 } else { -1.0 };
                        if self.current_lighting.hell {
                            // Hell's moons need the observer frame even when
                            // the distant globe is inactive at ground level.
                            let frame = engine_core::cube_sphere::atlas::frame(precise_eye);
                            planet[1][3] = precise_eye.y as f32;
                            planet[2] = frame.x_axis.as_vec3().extend(0.0).to_array();
                            planet[3] = frame.y_axis.as_vec3().extend(0.0).to_array();
                            planet[4] = frame.z_axis.as_vec3().extend(0.0).to_array();
                            planet[5..8].copy_from_slice(&crate::planet::hell_moons::sky(world_seed, precise_eye, planet_tick));
                        }
                    }
                    planet
                },
                portal_clip: [0.0; 4],
                reflection_plane: self.portals.primary_reflection_plane(eye.as_dvec3()),
                planet_flat: self.planet_eye.as_ref().map_or([[0.0; 4]; 3], planet_frame::Eye::shader_rows),
                terrain_arrival: self.terrain_arrival,
                sky_axes: {
                    let mut axes = if planet_frame {
                        crate::planet::sky_axes(precise_eye, true, planet_tick)
                    } else {
                        crate::planet::flat_sky_axes(self.current_lighting.sun_dir)
                    };
                    axes[0][3] = if globe_sky { self.globe_driver.cloud_shell_blend() } else { -1.0 };
                    axes
                },
            };
        // The only writer of `camera_buffer`: a still camera skips the upload.
        let camera_bytes = bytemuck::bytes_of(&uniform);
        if self.last_camera_bytes.as_slice() != camera_bytes {
            self.queue.write_buffer(&self.camera_buffer, 0, camera_bytes);
            self.last_camera_bytes.clear();
            self.last_camera_bytes.extend_from_slice(camera_bytes);
        }
        self.portals.set_root(uniform, precise_eye, cur_forward, up_axis, projection, world_scale, render_origin);

        let hard_cut = translation_delta.length() > 24.0 * world_scale.max(1.0)
            || angular_motion > 0.18
            || (world_scale - self.last_world_scale).abs() > 1e-4;

        if CLOUD_TEMPORAL_ENABLED && hard_cut {
            self.invalidate_cloud_history_with_reason(CloudHistoryInvalidationReason::HardCut);
        }
        // Cadence flag only: a stale diffuse field must not lag a cut or fast turn.
        if (indirect::adaptive_indirect_cadence() || indirect::pacer_half_rate_diffuse_gather())
            && (hard_cut || camera_motion > 0.28)
        {
            self.indirect.invalidate_field();
        }
        if indirect::indirect_stationary_reuse() {
            self.indirect.note_camera_still(
                translation_delta.length() < 1e-4 && angular_motion < 1e-6
                    && (world_scale - self.last_world_scale).abs() <= 1e-6,
            );
            indirect::note_sun_dir(self.current_lighting.sun_dir.to_array());
            indirect::note_projection(projection.to_cols_array());
            indirect::note_light_tone(
                self.current_lighting.sun_color,
                self.current_lighting.sun_intensity,
                self.current_lighting.ambient_color,
            );
        }

        self.last_camera_pos = eye;
        self.last_camera_residual = residual;
        self.last_rotation_view_proj = rotation_view_proj;
        self.last_camera_forward = cur_forward;
        self.last_world_scale = world_scale;

        self.shadow_renderer.update(
            self.current_lighting.sun_dir,
            cascade_view,
            0.05 * world_scale,
            world_scale,
        );
        self.atmosphere.sync_camera(
            &self.device,
            &self.queue,
            &self.camera_bind_group,
            eye.y,
            visible_world,
        );
    }

    /// Opaque voxels around `eye` (voxel coordinates) for torch ray tests.
    pub fn upload_torch_blockage(&mut self, cache: &ChunkCache, eye: Vec3, scale: f32, lights: &[TorchLight]) {
        self.torch_blockage.upload(&self.queue, cache, eye, scale, lights);
        self.sky_volume.update(&self.device, &self.queue, cache, eye);
    }

    pub fn upload_extinguished_torches(&mut self, cells: Vec<[i32; 3]>) {
        self.torch_blockage.upload_extinguished(&self.queue, cells);
    }

    pub fn upload_lighting(
        &mut self,
        lighting: &LightingState,
        cloud_controls: &CloudControls,
        surface_wind: glam::Vec2,
        sky_time: f32,
        held_torch: Option<TorchLight>,
        torch_lights: &[TorchLight],
        weather_field: Option<&CloudWeatherField>,
        resident_world: Option<(&crate::world::World, &ChunkCache)>,
        debug_view: RenderDebugView,
        atmosphere_mode: AtmosphereMode,
    ) {
        let frame = (sky_time - self.effect_time).clamp(0.0, 0.1);
        crate::mesh::water_motion::set_clock(sky_time, frame);
        self.effect_time = sky_time;
        let mut review_lighting = *lighting;
        if let Some(exposure) = crate::terrain_review::fixed_exposure() {
            review_lighting.exposure = exposure;
        }
        let lighting = &review_lighting;
        let mut review_clouds = *cloud_controls;
        if let Some(wind) = crate::terrain_review::wind_override() { review_clouds.wind_speed = wind; }
        let cloud_controls = &review_clouds;
        *LAST_UPLOADED_LIGHTING.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some((*lighting, *cloud_controls));
        let mode = crate::terrain_review::light_mode();
        let mut held_torch = if mode == "off" { None } else { held_torch };
        let torch_lights = if mode == "off" || mode == "sweep" { &[][..] } else { torch_lights };
        if mode == "sweep" {
            static REVIEW_CLOCK: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
            let angle = REVIEW_CLOCK.get_or_init(std::time::Instant::now).elapsed().as_secs_f32() * 0.25;
            held_torch = Some(TorchLight { temperature_c: crate::fire_style::fallback_temperature(),
                flame: false,
                position: self.last_camera_pos + Vec3::new(angle.cos() * 6.0, 1.5, -10.0 + angle.sin() * 6.0),
                radius: 18.0, color: [1.0; 3], strength: 4.4, moving: true,
            });
        }
        if mode == "on" {
            held_torch = Some(TorchLight { temperature_c: crate::fire_style::fallback_temperature(),
                flame: false,
                position: self.last_camera_pos + self.last_camera_forward * 0.42
                    + self.last_camera_forward.cross(Vec3::Y) * 0.18 - Vec3::Y * 0.28,
                radius: 18.0, color: [1.0, 0.56, 0.22], strength: 4.4, moving: true,
            });
        }
        self.shadow_renderer.set_detail_wind(
            sky_time, surface_wind.to_array(),
        );
        let mut uniform = lighting_uniform_from_state(
            lighting,
            cloud_controls,
            sky_time,
            held_torch,
            torch_lights,
            cloud_weather_uniform_state(weather_field),
            debug_view,
        );
        bin_torch_lights(&mut uniform, self.last_camera_pos);
        // Ground wets under the rain that is falling here, not under the day's
        // storm share: the same local field the streaks are drawn from.
        let eye_xz = glam::Vec2::new(self.last_camera_pos.x, self.last_camera_pos.z);
        crate::world::publish_local_rain(weather_field.filter(|_| clouds_enabled()), eye_xz);
        let rain_here = crate::world::local_rain(eye_xz)
            .unwrap_or(((cloud_controls.cumulonimbus - 0.10) / 0.65).clamp(0.0, 1.0));
        let wet = crate::material_studio::weather_surface(rain_here);
        uniform.surface_weather[0] = wet[0];
        uniform.surface_weather[1] = wet[1];
        static EFFECTS: std::sync::OnceLock<[u32; 3]> = std::sync::OnceLock::new();
        uniform.effects[..3].copy_from_slice(EFFECTS.get_or_init(|| {
            let enabled = |name| {
                u32::from(std::env::var_os(name).as_deref() != Some(std::ffi::OsStr::new("0")))
            };
            [enabled("VOXEL_LIT_STEAM"), enabled("VOXEL_SPELL_STROKE"), crate::foliage::review_appearance()]
        }));
        if let Some((world, chunks)) = resident_world {
            let patches = self.torch_bounce.update(world, chunks, held_torch, torch_lights);
            uniform.local_light_meta[3] = patches.len() as u32;
            for (i, patch) in patches.iter().enumerate() {
                uniform.bounce_positions[i] = patch.position;
                uniform.bounce_radiance[i] = patch.radiance;
            }
        } else {
            self.torch_bounce.clear();
        }
        let ripple_world = resident_world.map(|(world, _)| world);
        self.water_ripples.upload(&self.queue, ripple_world.map(|world| &world.ripples),
            self.last_camera_pos / ripple_world.map_or(1.0, |world| world.voxel_scale.meters()));
        // No-op until a VOXEL_RON_LIVE_RELOAD material reload bumps the revision.
        self.terrain_materials.sync(&self.queue);
        // Planet has continuous far terrain. Its air must not become denser
        // when the chunk view distance is lowered; weather owns visibility.
        if self.planet_mesh.is_some() || self.planet_build.is_some() {
            uniform.fog_params[0] = lighting.fog_start.max(0.0);
            uniform.fog_params[1] = lighting.fog_end.max(uniform.fog_params[0] + 24.0);
        }
        // Previously unused fog word: finite Manyfold environment fill. Keep
        // the uniform layout stable while giving its enclosed sky a spectrum.
        // Values above 2 are the shell axis in metres. 1 keeps the stage-A axis.
        uniform.fog_color_density[3] = if self.finite_world { self.manyfold_axis_y.max(1.0) } else { 0.0 };
        // Previously unused surface words: the ground wind in real m/s
        // (`world::wind_at`), the same vector the shadow pass sways with.
        uniform.surface_weather[2] = surface_wind.x;
        uniform.surface_weather[3] = surface_wind.y;
        let lighting_bytes = bytemuck::bytes_of(&uniform);
        if self.last_lighting_bytes.as_slice() != lighting_bytes {
            self.queue.write_buffer(&self.lighting_buffer, 0, lighting_bytes);
            self.last_lighting_bytes.clear();
            self.last_lighting_bytes.extend_from_slice(lighting_bytes);
        }
        self.atmosphere.set_state(
            &self.queue,
            AtmosphereRuntimeState {
                mode: atmosphere_mode,
                debug_view,
            },
        );
        self.atmosphere.sync_from_lighting(lighting, cloud_controls);
        self.current_lighting = *lighting;
        self.current_debug_view = debug_view;

        // Camera upload fits shadows once, with the new camera and lighting.
        self.clear_color = [
            lighting.sky_horizon[0] * 0.72 + lighting.sky_top[0] * 0.28,
            lighting.sky_horizon[1] * 0.72 + lighting.sky_top[1] * 0.28,
            lighting.sky_horizon[2] * 0.72 + lighting.sky_top[2] * 0.28,
        ];
    }

    pub fn invalidate_cloud_history(&mut self) {
        self.invalidate_cloud_history_with_reason(CloudHistoryInvalidationReason::External);
    }

    pub fn upload_cloud_weather(
        &mut self,
        weather_field: &CloudWeatherField,
        upload_manifest: &CloudWeatherUploadManifest,
    ) {
        if upload_manifest.is_empty() {
            return;
        }

        let upload_start = Instant::now();
        let mut stats = WeatherUploadStats::default();
        stats.clipmap_batches = upload_manifest.clipmap_uploads().len();
        let mut should_invalidate_history = false;
        let [mut primary_upload_bytes, mut secondary_upload_bytes, mut shadow_upload_bytes] =
            std::mem::take(&mut self.weather_upload_scratch);
        for upload_batch in upload_manifest.clipmap_uploads() {
            should_invalidate_history |= upload_batch.invalidate_history;
            for &dirty_rect in upload_batch.dirty_rects() {
                stats.dirty_rects += 1;
                let origin = wgpu::Origin3d {
                    x: dirty_rect.texel_x,
                    y: dirty_rect.texel_y,
                    z: upload_batch.array_layer(),
                };
                let layout = wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(dirty_rect.packed_bytes_per_row()),
                    rows_per_image: Some(dirty_rect.rows_per_image()),
                };
                let extent = wgpu::Extent3d {
                    width: dirty_rect.texel_width,
                    height: dirty_rect.texel_height,
                    depth_or_array_layers: 1,
                };
                weather_field.pack_primary_upload_bytes(
                    upload_batch.clipmap_level,
                    dirty_rect,
                    &mut primary_upload_bytes,
                );
                stats.uploaded_bytes += primary_upload_bytes.len();
                self.queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.weather_primary_tex,
                        mip_level: 0,
                        origin,
                        aspect: wgpu::TextureAspect::All,
                    },
                    &primary_upload_bytes,
                    layout,
                    extent,
                );

                weather_field.pack_secondary_upload_bytes(
                    upload_batch.clipmap_level,
                    dirty_rect,
                    &mut secondary_upload_bytes,
                );
                stats.uploaded_bytes += secondary_upload_bytes.len();
                self.queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.weather_secondary_tex,
                        mip_level: 0,
                        origin,
                        aspect: wgpu::TextureAspect::All,
                    },
                    &secondary_upload_bytes,
                    layout,
                    extent,
                );

                weather_field.pack_shadow_upload_bytes(
                    upload_batch.clipmap_level,
                    dirty_rect,
                    &mut shadow_upload_bytes,
                );
                stats.uploaded_bytes += shadow_upload_bytes.len();
                self.queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.cloud_shadow_tex,
                        mip_level: 0,
                        origin,
                        aspect: wgpu::TextureAspect::All,
                    },
                    &shadow_upload_bytes,
                    layout,
                    extent,
                );
            }
        }
        self.weather_upload_scratch = [primary_upload_bytes, secondary_upload_bytes, shadow_upload_bytes];

        if should_invalidate_history {
            self.invalidate_cloud_history_with_reason(
                CloudHistoryInvalidationReason::WeatherUpload,
            );
        }
        stats.cpu_upload_ms = upload_start.elapsed().as_secs_f32() * 1000.0;
        self.last_weather_upload_stats = stats;
    }

    /// Pixels per unit of tangent for a vertical field of view in radians.
    pub fn focal_px(&self, fov_radians: f32) -> f32 {
        self.config.height as f32 / (2.0 * (fov_radians * 0.5).tan())
    }

    pub fn aspect_ratio(&self) -> f32 {
        self.config.width as f32 / self.config.height.max(1) as f32
    }

    /// Apply backpressure before streaming and uniform uploads, while letting
    /// the caller keep servicing gameplay and networking on every redraw.
    pub fn ready_for_frame(&self) -> bool {
        self.frame_pacer.ready(&self.device)
    }

    pub fn flush_chunk_uploads(&self) {
        let credits = std::mem::take(&mut *self.chunk_upload_credits.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
        if !credits.is_empty() && self.device_usable() {
            self.queue.submit([]);
            upload_staging::release_after_submit(&self.queue, credits);
        }
    }

    pub fn flush_pending_frame_work(&mut self) {
        let bakes = self.sky_volume.take_pending();
        let credits = std::mem::take(&mut *self.chunk_upload_credits.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
        if self.device_usable() && (!credits.is_empty() || bakes.iter().any(Option::is_some)) {
            self.queue.submit(bakes.into_iter().flatten());
            upload_staging::release_after_submit(&self.queue, credits);
        }
    }

    fn submit_frame(&mut self, encoder: wgpu::CommandEncoder) -> wgpu::SubmissionIndex {
        let credits = std::mem::take(&mut *self.chunk_upload_credits.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
        let bakes = self.sky_volume.take_pending();
        let submission = self.queue.submit(bakes.into_iter().flatten().chain([encoder.finish()]));
        upload_staging::release_after_submit(&self.queue, credits);
        submission
    }

    pub fn size(&self) -> PhysicalSize<u32> {
        self.size
    }
    pub fn render_loading_frame<F>(
        &mut self,
        clear_color: [f32; 3],
        overlay: F,
    ) -> Result<(), SurfaceFrameError>
    where
        F: FnOnce(
            &wgpu::Device,
            &wgpu::Queue,
            &mut wgpu::CommandEncoder,
            &wgpu::TextureView,
            u32,
            u32,
        ),
    {
        // Loading must not repeat the last world's GPU sample or draw counts.
        self.render_frame_id = self.render_frame_id.wrapping_add(1);
        self.last_render_stats = RenderFrameStats {
            frame_id: self.render_frame_id,
            ..Default::default()
        };
        let acquire_start = Instant::now();
        let result = acquire_surface_frame(&self.surface,&self.device_lost,&self.frame_pacer,&self.device);
        self.last_render_stats.surface_acquire_ms = acquire_start.elapsed().as_secs_f32() * 1000.0;
        let frame = result?;
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("loading encoder"),
            });

        {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                multiview_mask: None,
                label: Some("loading clear pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: clear_color[0] as f64,
                            g: clear_color[1] as f64,
                            b: clear_color[2] as f64,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
        }

        // Blend egui gamma-space premultiplied colors after the scene resolve.
        let ui_view = frame.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.config.format.remove_srgb_suffix()),
            ..Default::default()
        });
        overlay(
            &self.device,
            &self.queue,
            &mut encoder,
            &ui_view,
            self.config.width,
            self.config.height,
        );

        if !self.pending_captures.is_empty() {
            let _ = self.device.poll(wgpu::PollType::Poll);
            self.pending_captures.retain(|capture| !capture.finish_if_ready());
        }
        let capture=self.capture_path.take().and_then(|path| {
            if self.pending_captures.len() >= capture::MAX_PENDING_READBACKS {
                eprintln!("[capture] dropped {}: readback queue full (capacity={})", path.display(), capture::MAX_PENDING_READBACKS);
                capture::cancel_live_frame(&path);
                return None;
            }
            capture::PendingCapture::encode(&self.device, &mut encoder, &frame.texture, &self.config, path)
        });
        self.submit_frame(encoder);
        self.frame_pacer.track_submission(&self.queue);
        if let Some(mut capture)=capture { capture.map(); self.pending_captures.push(capture); }
        self.queue.present(frame);
        pipeline_cache::after_world_frame();
        Ok(())
    }

    pub fn render_cached_with_overlay<F>(
        &mut self,
        chunk_cache: &ChunkCache,
        draw_list: &[ChunkKey],
        outline_vertices: &[LineVertex],
        invert_outline_vertices: &[LineVertex],
        survey_outline_vertices: &[LineVertex],
        ui_vertices: &[UiVertex],
        paused: bool,
        overlay: F,
    ) -> Result<(), SurfaceFrameError>
    where
        F: FnOnce(
            &wgpu::Device,
            &wgpu::Queue,
            &mut wgpu::CommandEncoder,
            &wgpu::TextureView,
            u32,
            u32,
        ),
    {
        if CLOUD_ADAPTIVE_ENABLED.load(Ordering::Relaxed)
            && !paused && draw_clouds()
            && self.last_render_stats.cloud_raymarch_passes != 0
            && self.last_render_stats.gpu_sample_count != 0
            && self.last_render_stats.gpu_sample_config_id == self.last_render_stats.config_id
            && self.cloud_governor.update_cloud_cost(
            self.last_render_stats.gpu_pass_total_ms,
            self.last_render_stats.gpu_cloud_raymarch_ms,
            self.last_frame_instant.elapsed().as_secs_f32(),
        ) {
            CLOUD_AUTO_BUMP.store(self.cloud_governor.bump(), Ordering::Relaxed);
            // Cloud resolution follows measured GPU time, so two builds (or two
            // GPUs) can settle on different looks. Say so instead of changing
            // the image silently.
            eprintln!(
                "[cloud-governor] step {} effective_divisor={} (gpu pass {:.1} ms)",
                self.cloud_governor.bump(),
                cloud_scale_request(self.size.width, self.size.height) % 8,
                self.last_render_stats.gpu_pass_total_ms
            );
        }
        if !paused && draw_clouds() && self.last_render_stats.cloud_raymarch_passes != 0 {
            cloud_governor::step_tier_update(frame_pacer::smoothed_gpu_frame_ms());
            if self.last_render_stats.gpu_sample_count != 0
                && self.last_render_stats.gpu_sample_config_id == self.last_render_stats.config_id
            {
                cloud_governor::step_tier_sample(
                    self.last_render_stats.gpu_cloud_raymarch_ms,
                    self.last_render_stats.gpu_pass_total_ms,
                );
            }
        }
        self.last_frame_instant = Instant::now();
        let mut preflight_trace = crate::gameplay_trace::Trace::new();
        if self.cloud_render_scale != cloud_scale_request(self.size.width, self.size.height) {
            if self.cloud_render_scale / 8 == scene_scale_percent() {
                self.resize_cloud_targets();
            } else {
                self.resize_scene_targets();
            }
        }
        preflight_trace.mark("render-target-resize");
        if self
            .gpu_profiler
            .as_mut()
            .is_some_and(|profiler| !profiler.collect_finished(&self.device))
        {
            // Drop all slots together; no failed map can be reused next frame.
            self.gpu_profiler = None;
        }
        preflight_trace.mark("render-gpu-poll");

        let acquire_start = Instant::now();
        let frame = acquire_surface_frame(&self.surface,&self.device_lost,&self.frame_pacer,&self.device)?;
        let mut frame_stats = RenderFrameStats::default();
        self.render_frame_id = self.render_frame_id.wrapping_add(1);
        frame_stats.frame_id = self.render_frame_id;
        if let Some(profiler) = self.gpu_profiler.as_mut() {
            let completed = profiler.take_sample();
            let gpu_timings = profiler.last_timings;
            if let Some(sample) = completed {
                terrain_cost_split::record(sample.frame_id, sample.timings.terrain_ms);
                terrain_cost_split::record_shadow(sample.timings.shadow_ms);
                terrain_cost_split::record_indirect(sample.frame_id, sample.timings.indirect_ms);
                indirect::record_planar_gpu_total(sample.frame_id, sample.timings.total_ms);
                frame_pacer::record_gpu_frame_ms(sample.timings.total_ms);
                frame_pacer::record_gpu_terrain_ms(sample.timings.terrain_ms);
                frame_stats.gpu_sample_count = 1;
                frame_stats.gpu_sample_frame_id = sample.frame_id;
                frame_stats.gpu_sample_config_id = sample.config_id;
            }
            frame_stats.gpu_pass_total_ms = gpu_timings.total_ms;
            frame_stats.gpu_shadow_ms = gpu_timings.shadow_ms;
            frame_stats.gpu_terrain_ms = gpu_timings.terrain_ms;
            streaming::observe_far_governor(gpu_timings.terrain_ms);
            frame_stats.gpu_indirect_ms = gpu_timings.indirect_ms;
            frame_stats.gpu_cloud_raymarch_ms = gpu_timings.cloud_raymarch_ms;
            frame_stats.gpu_cloud_temporal_ms = gpu_timings.cloud_temporal_ms;
            frame_stats.gpu_sky_ms = gpu_timings.sky_ms;
            frame_stats.gpu_sky_probe_ms = gpu_timings.sky_probe_ms;
            frame_stats.gpu_cloud_composite_ms = gpu_timings.cloud_composite_ms;
            frame_stats.gpu_outline_ms = gpu_timings.outline_ms;
            frame_stats.gpu_postprocess_ms = gpu_timings.postprocess_ms;
            frame_stats.gpu_ui_ms = gpu_timings.ui_ms;
            frame_stats.gpu_timestamps_supported = true;
        }
        frame_stats.surface_acquire_ms = acquire_start.elapsed().as_secs_f32() * 1000.0;

        let surface_size = frame.texture.size();
        let frame = if surface_size.width != self.config.width
            || surface_size.height != self.config.height
        {
            drop(frame);
            self.resize(PhysicalSize::new(surface_size.width, surface_size.height));
            let reacquire_start = Instant::now();
            let reacquired = acquire_surface_frame(&self.surface,&self.device_lost,&self.frame_pacer,&self.device)?;
            frame_stats.surface_acquire_ms += reacquire_start.elapsed().as_secs_f32() * 1000.0;
            reacquired
        } else {
            frame
        };

        // Fingerprint the effective pass configuration, not requested quality.
        // It travels with the readback so a resize/debug/pause change cannot
        // silently relabel an older GPU measurement as the current frame.
        let distance = render_distance_settings();
        frame_stats.config_id = [
            scene_dims(self.config.width, self.config.height).0,
            scene_dims(self.config.width, self.config.height).1,
            effective_cloud_render_scale(
                scene_dims(self.config.width, self.config.height).0,
                scene_dims(self.config.width, self.config.height).1,
            ),
            self.current_debug_view.as_u32(), u32::from(paused),
            u32::from(shadow::enabled()), u32::from(indirect_lighting_enabled()),
            u32::from(self.portals.reflection_active()),
            distance.view_distance_chunks as u32, distance.lod_start_chunks as u32,
            distance.lod_levels as u32, self.config.present_mode as u32,
            u32::from(self.fxaa_enabled), u32::from(!draw_clouds()),
            u32::from(render_isolation().skip_horizon),
        ].into_iter().fold(0xcbf29ce484222325u64, |hash, value| {
            (hash ^ value as u64).wrapping_mul(0x100000001b3)
        });

        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let upload_start = Instant::now();
        let projected_outlines;
        let projected_invert_outlines;
        let projected_survey_outlines;
        let survey_outline_vertices = if let Some(frame) = &self.planet_eye {
            projected_survey_outlines = planet::outlines(survey_outline_vertices, frame, self.last_world_scale);
            projected_survey_outlines.as_slice()
        } else {
            survey_outline_vertices
        };
        let (outline_vertices, invert_outline_vertices) = if let Some(frame) = &self.planet_eye {
            projected_outlines = planet::outlines(outline_vertices, frame, self.last_world_scale);
            projected_invert_outlines = planet::outlines(invert_outline_vertices, frame, self.last_world_scale);
            (projected_outlines.as_slice(), projected_invert_outlines.as_slice())
        } else { (outline_vertices, invert_outline_vertices) };
        let has_outline = self
            .outline_stream
            .upload(&self.device, &self.queue, outline_vertices);
        let has_invert_outline =
            self.invert_outline_stream
                .upload(&self.device, &self.queue, invert_outline_vertices);
        let has_survey_outline = self.survey_outline_stream
            .upload(&self.device, &self.queue, survey_outline_vertices);
        let has_ui = self
            .ui_stream
            .upload(&self.device, &self.queue, ui_vertices);
        frame_stats.stream_upload_ms = upload_start.elapsed().as_secs_f32() * 1000.0;

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("encoder"),
            });
        let gpu_timestamp_slot = self
            .gpu_profiler
            .as_mut()
            .and_then(GpuProfiler::acquire_slot);
        let gpu_query_set = gpu_timestamp_slot.map(|slot_index| {
            self.gpu_profiler
                .as_ref()
                .unwrap()
                .query_set(slot_index)
                .clone()
        });
        let mut gpu_query_count = 0u32;
        let mut gpu_pass_queries = [None; GPU_TIMESTAMP_PASS_COUNT as usize];

        // Static terrain does not need a full shadow redraw every frame. Re-render
        // only when the snapped light camera or the uploaded mesh set changes.
        let shadow_start = Instant::now();
        self.shadow_renderer.set_horizon_source(
            self.horizon.shadow_generation(),
            self.horizon.resident_coverage(),
        );
        let redraw_shadow_map = !paused
            && shadow::enabled()
            && self
                .shadow_renderer
                .apply_update_if_needed(
                    &mut encoder,
                    chunk_cache.shadow_caster_revision,
                    chunk_cache.shadow_caster_columns_since(self.shadow_renderer.last_mesh_revision).as_deref(),
                );

        // The main pass and every shadow cascade draw in the render-origin frame.
        let origin = self.render_origin.unwrap_or(RenderOrigin { voxel: IVec3::ZERO });
        let voxel_m = f64::from(self.last_world_scale);
        let planet_eye = self.planet_eye;
        let arrival = self.terrain_arrival;
        let planet_corners = std::cell::RefCell::new(crate::fast_hash::FastMap::default());
        let planet_corners = &planet_corners;
        let chunk_transform = move |c: IVec3| {
            let mut transform = if let Some(eye) = &planet_eye {
                let eye_origin = eye.chart_m() - origin.voxel.as_dvec3() * voxel_m;
                let mut corners = planet_corners.borrow_mut();
                planet_frame::chunk_draw_with_corners(origin, c, eye, voxel_m, |corner| {
                    *corners.entry(corner).or_insert_with(|| {
                        eye.relative(corner.as_dvec3() * f64::from(crate::world::CHUNK_SIZE) * voxel_m)
                            + eye_origin
                    })
                })
            } else {
                DrawTransform::flat(origin.chunk_offset(c))
            };
            // Bit 0 selects chart bending, bits 1 through 8 hold the mesh LOD transition.
            transform.offset[3] += (arrival.phase(c.x, c.z) << 9) as f32;
            transform
        };
        self.draw_offsets.begin_frame(DrawTransform::flat(origin.absolute_offset()));
        if redraw_shadow_map {
            self.shadow_renderer.build_cascade_draw_lists(chunk_cache, self.horizon.mesh.as_ref());
            self.shadow_renderer.prepare_draws(
                &self.device,
                &self.queue,
                chunk_cache,
                &mut self.draw_offsets,
                if planet_eye.is_some() && self.planet_mesh.is_some() {
                    engine_core::cube_sphere::atlas::PITCH_M as f32
                } else { 0.0 },
                chunk_transform,
            );
        }
        // Main-pass slots and indirect arguments are taken before the upload; the
        // offset table must be complete before any pass binds it. This work and
        // the upload count toward terrain encode time, not shadow time.
        let main_prepare_start = Instant::now();
        let mut resident_transitions = Vec::new();
        // Chunks still dithering in over the cover. The depth prepass has no
        // fragment stage, so it would write depth for pixels the colour pass
        // discards and leave them at the black clear colour. They skip the
        // prepass and draw with the ordinary pipeline, like a crossfade.
        let mut arriving = Vec::new();
        let mut transitioning = HashSet::new();
        let absolute = DrawTransform::flat(origin.absolute_offset());
        let mut horizon_transition = None;
        let mut planet_transition = None;
        let globe_ready = self.globe.is_some() && self.globe_visible && self.globe_driver.ground_ready();
        let globe_phase = if self.globe_driver.planet_world() { self.planet_cover_handoff.phase() } else { 64 };
        let globe_drawn = globe_ready && globe_phase > 0;
        let cover_drawn = !globe_drawn || globe_phase < 64;
        let globe_cover_handoff = !paused && globe_drawn && cover_drawn;
        let mut cover_handoff_slot = None;
        if !paused {
            for key in draw_list {
                if let Some((previous, phase)) = chunk_cache.lod_transition(key.coord, main_prepare_start) {
                    let slots = self.draw_offsets.transition_slots(chunk_transform(key.coord), phase);
                    resident_transitions.push((key.coord, previous, slots));
                    transitioning.insert(key.coord);
                } else if self.terrain_arrival.phase(key.coord.x, key.coord.z) != 0 {
                    let slot = self.draw_offsets.slot(key.coord, || chunk_transform(key.coord));
                    arriving.push((key.coord, slot));
                    transitioning.insert(key.coord);
                }
            }
            horizon_transition = self.horizon.lod_transition(main_prepare_start)
                .map(|(mesh, phase)| (mesh, self.draw_offsets.transition_slots(absolute, phase)));
            if globe_cover_handoff {
                cover_handoff_slot = Some(self.draw_offsets.transition_slots(absolute, globe_phase).0);
            } else {
                planet_transition = self.outgoing_planet_mesh.as_ref().and_then(|(mesh, started)| {
                    let phase = lod_transition_phase(*started, main_prepare_start)?;
                    Some((mesh, self.draw_offsets.transition_slots(absolute, phase)))
                });
            }
        }
        let near_first = terrain_near_first();
        streaming::indirect_draws::set_near_first(near_first);
        // A capped prepass range needs per-chunk draws (the indirect lists hold every chunk).
        let prepass_range = terrain_prepass_range_chunks();
        // Adaptive ring cap (`--terrain-ring-budget-ms`) tightens it; 0 when the flag is off.
        let near_cap = terrain_cost_split::combined_near_cap(near_terrain_live_cap());
        // The near cap filters `draw_list` before the indirect lists are built, so it keeps multidraw.
        let multidraw_available = !paused && streaming::indirect_draws::active();
        let multidraw = multidraw_available && prepass_range == 0;
        PREPASS_MULTIDRAW_FORFEITED.store(multidraw_available && prepass_range > 0, Ordering::Relaxed);
        // Per-chunk tuft draws honour `--terrain-cutout-range-m` too; `None` (cap off) keeps the old path.
        let direct_cutout = streaming::indirect_draws::direct_cutout_eye(
            planet_eye.is_none().then(|| self.last_camera_pos.as_dvec3() / voxel_m.max(1e-6)));
        let eye_chunk = {
            let v = self.last_camera_pos.as_dvec3() / voxel_m.max(1e-6) / f64::from(CHUNK_SIZE as u32);
            let v = v.floor();
            let c = |x: f64| if x.is_finite() { x.clamp(-1.0e9, 1.0e9) as i32 } else { 0 };
            IVec3::new(c(v.x), c(v.y), c(v.z))
        };
        // Opt-in near-to-far handoff: drop full-mesh chunks beyond `near_cap` (the
        // far-voxel ring covers them). With the cap at 0 the list is untouched.
        let near_list: Vec<ChunkKey>;
        let draw_list: &[ChunkKey] = if near_cap > 0 {
            near_list = draw_list.iter().copied()
                .filter(|k| terrain_cost_split::ring_keeps(k.coord, eye_chunk, near_cap)).collect();
            NEAR_TERRAIN_SKIPPED.store(draw_list.len().saturating_sub(near_list.len()),Ordering::Relaxed);
            &near_list
        } else {
            NEAR_TERRAIN_SKIPPED.store(0, Ordering::Relaxed);
            draw_list
        };
        // `--near-depth-prepass-only` (no explicit range, no flip): also require the chunk
        // centre within 64 m of the eye, so corner chunks of the Chebyshev ring draw once.
        let near_centre = (prepass_range == NEAR_DEPTH_PREPASS_CHUNKS && near_depth_prepass_only()
            && terrain_prepass_range_flag().is_none()
            && !crate::dev_switches::is_set("VOXEL_PREPASS_RANGE_FLIP"))
            .then(|| (self.last_camera_pos.as_dvec3() / voxel_m.max(1e-6), voxel_m.max(1e-6)));
        // True when the depth prepass draws this chunk (always with no range cap).
        let in_prepass_range = |coord: IVec3| {
            prepass_range == 0 || {
                let d = |a: i32, b: i32| (i64::from(a) - i64::from(b)).abs();
                d(coord.x, eye_chunk.x).max(d(coord.y, eye_chunk.y)).max(d(coord.z, eye_chunk.z))
                    <= i64::from(prepass_range)
                    && near_centre.is_none_or(|(eye, vm)| {
                        let half = f64::from(CHUNK_SIZE as u32) * 0.5;
                        let centre = coord.as_dvec3() * f64::from(CHUNK_SIZE as u32) + glam::DVec3::splat(half);
                        let m = centre.distance(eye) * f64::from(vm);
                        !m.is_finite() || m <= NEAR_DEPTH_PREPASS_M
                    })
            }
        };
        if !paused && !multidraw {
            for key in draw_list {
                self.draw_offsets.slot(key.coord, || chunk_transform(key.coord));
            }
        }
        if !paused {
            let size = scene_dims(self.config.width, self.config.height);
            for coord in self.portals.plan(&self.device, chunk_cache, [size.0, size.1])
                .into_iter().chain(self.portals.plan_reflection(&self.device, chunk_cache, [size.0, size.1])) {
                self.draw_offsets.slot(coord, || chunk_transform(coord));
            }
        }
        let multidraw_counts = if multidraw {
            let offsets = &mut self.draw_offsets;
            // GPU cull: frustum-rejected chunks join the list; the pass below zeroes them.
            let gpu_coords = self.gpu_cull.candidates(draw_list, &transitioning);
            let cpu_list = gpu_coords.is_none();
            // Frustum-rejected candidates come from the uncapped list: keep the near cap on them.
            let near_ok = |c: &IVec3| near_cap == 0 || {
                let d = |a: i32, b: i32| (i64::from(a) - i64::from(b)).abs();
                d(c.x, eye_chunk.x).max(d(c.y, eye_chunk.y)).max(d(c.z, eye_chunk.z)) <= i64::from(near_cap)
            };
            let coords = gpu_coords.unwrap_or(&[]).iter().copied().filter(near_ok)
                .chain(draw_list.iter().map(|k| k.coord).filter(|c| cpu_list && !transitioning.contains(c)));
            // Bent planet chunks are rotated per chunk; only flat worlds skip face groups.
            let eye_voxels = planet_eye.is_none().then(|| self.last_camera_pos.as_dvec3() / voxel_m.max(1e-6));
            let counts = self.chunk_indirect.prepare(&self.device, &self.queue, chunk_cache, coords, |c| {
                offsets.slot(c, || chunk_transform(c))
            }, eye_voxels, cpu_list);
            if crate::dev_switches::is_set("VOXEL_FACE_CULL_LOG") {
                eprintln!("[benchmark] face_cull_indices={}/{}", counts.1, self.chunk_indirect.full_indices());
            }
            let scene_height = scene_dims(self.config.width, self.config.height).1;
            self.gpu_cull.record(&self.device, &self.queue, &mut encoder, &self.chunk_indirect, scene_height);
            counts
        } else {
            // Direct path: still give the CPU screen-size fallback its scene height.
            crate::render::streaming::gpu_cull::note_direct_viewport_height(scene_dims(self.config.width, self.config.height).1);
            (0, 0)
        };
        self.draw_offsets.upload(&self.device, &self.queue);
        // Development view (`VOXEL_FAR_VOXELS`): flat worlds only, like face groups.
        if !paused && planet_eye.is_none() {
            far_voxels::prepare(&self.device, &self.queue, &self.camera_buffer, &self.lighting_buffer,
                chunk_cache.world_sample_config(), chunk_cache.center_chunk);
        }
        let main_prepare_ms = main_prepare_start.elapsed().as_secs_f32() * 1000.0;
        if redraw_shadow_map && let Some(draw_offsets) = self.draw_offsets.buffer() {
            let mut shadow_timestamp_queries = [None; shadow::CASCADE_COUNT];
            if gpu_query_set.is_some() {
                for pass_index in 0..GPU_TIMESTAMP_SHADOW_PASS_COUNT {
                    if !self.shadow_renderer.times_cascade(pass_index as usize) {
                        continue;
                    }
                    let begin = gpu_query_count;
                    let end = begin + 1;
                    gpu_query_count += 2;
                    gpu_pass_queries[pass_index as usize] = Some((begin, end));
                    shadow_timestamp_queries[pass_index as usize] = Some((begin, end));
                }
            }
            let scene_casters = (self.scene_vertices > 0)
                .then(|| self.scene_stream.as_ref().map(|s| (s.slice::<Vertex3>(self.scene_vertices), self.scene_vertices as u32)))
                .flatten();
            let posed_casters = self.posed_assets.as_ref().and_then(|p| p.vertices());
            self.shadow_renderer.render(
                &mut encoder,
                chunk_cache,
                self.horizon.mesh.as_ref(),
                scene_casters,
                posed_casters,
                gpu_query_set.as_ref(),
                &shadow_timestamp_queries,
                draw_offsets,
            );
        }
        frame_stats.shadow_redraw = redraw_shadow_map;
        // Skipped calls (paused, shadows off) leave the previous frame's trace behind.
        frame_stats.shadow_trace = if redraw_shadow_map { self.shadow_renderer.frame_trace() } else { Default::default() };
        frame_stats.shadow_draw_calls = if redraw_shadow_map {
            self.shadow_renderer.draw_call_count()
        } else {
            0
        };
        frame_stats.shadow_encode_ms = shadow_start.elapsed().as_secs_f32() * 1000.0 - main_prepare_ms;

        let terrain_start = Instant::now();
        let probe_timestamps = allocate_pass_timestamp_writes(
            gpu_query_set.as_ref(), &mut gpu_query_count, &mut gpu_pass_queries,
            GPU_TIMESTAMP_PASS_SKY_PROBE,
        ).map(|writes| wgpu::ComputePassTimestampWrites {
            query_set: writes.query_set,
            beginning_of_pass_write_index: writes.beginning_of_pass_write_index,
            end_of_pass_write_index: writes.end_of_pass_write_index,
        });
        self.atmosphere.record_sky_probe(
            &mut encoder, &self.camera_bind_group, &self.lighting_bind_group, probe_timestamps,
        );
        if let Some(globe) = &self.globe {
            let (uniform, sun, dome) = globe.local_light_slots();
            self.atmosphere.copy_sun_and_dome(&mut encoder, uniform, sun, dome);
        }
        if let Some(posed) = &self.posed_assets { posed.record(&mut encoder); }
        let scene_view = &self.postprocess.scene;
        let globe_replaces_horizon = self.globe_visible && self.globe_driver.orbit_view();
        let backstop_active = !paused && self.horizon.resident_coverage().header[3] != 0;
        let planet_backstop = self.planet_mesh.as_ref()
            .filter(|_| backstop_active && cover_drawn)
            .and_then(|mesh| mesh.backstop.as_ref().filter(|(_, count)| *count > 0)
                .map(|backstop| (mesh, backstop)));
        let horizon_backstop = self.horizon.mesh.as_ref().filter(|mesh| {
            if !backstop_active || self.planet_mesh.is_some() || render_isolation().skip_horizon
                || globe_replaces_horizon { return false; }
            // Avoid a full depth copy and fallback pass when every batch would
            // be rejected below. Use the same draw predicates, without allocation.
            let planes = streaming::extract_planes(REVERSE_Z * self.last_rotation_view_proj);
            let margin = 8 + render_distance_settings().view_distance_chunks;
            let reach = margin as f32 * CHUNK_SIZE as f32 * self.last_world_scale;
            let chart_clip = self.horizon.chart_clip();
            mesh.pages.iter().any(|page| page.batches.iter().any(|batch| {
                batch.selected(false)
                    && batch.nearby(self.last_camera_pos, reach)
                    && batch.visible(self.last_camera_pos, &planes)
                    && chart_clip.is_none_or(|c| batch.within_clip(c))
            }))
        });
        let draw_backstop = planet_backstop.is_some() || horizon_backstop.is_some();
        // One timing interval spans both passes and the depth copy between them.
        let terrain_timestamps = allocate_pass_timestamp_writes(
            gpu_query_set.as_ref(),
            &mut gpu_query_count,
            &mut gpu_pass_queries,
            GPU_TIMESTAMP_PASS_TERRAIN,
        );
        // `terrain_cost_split` dev op only: 1x1 scissor on the terrain passes (vertex-only cost).
        let cost_split_scissor = terrain_cost_split::scissor_frame(self.render_frame_id, paused);
        // Preference `terrain_prepass_auto` (default off: always false) may skip the prepass;
        // the main pass then takes the no-prepass pipeline and depth clear.
        let auto_skip = terrain_cost_split::skip_prepass(
            self.render_frame_id, paused, self.world_prepass_pipelines.is_some());
        // System `terrain_near_first` (default off) also skips it: nearest rings draw first.
        let prepass = self.world_prepass_pipelines.as_ref().filter(|_| !paused && !auto_skip && !near_first);
        // `terrain_cost_split` split_prepass phase only: the prepass writes the interval end,
        // later terrain passes write no timestamps, so the sample is prepass-only time.
        let cost_split_prepass_only = terrain_cost_split::prepass_only_frame(self.render_frame_id, prepass.is_some());
        let mut prepass_timestamps_taken = false;
        // Opaque chunks drawn by the depth prepass this frame (cost-split op report).
        let mut prepass_chunks = 0usize;
        if let Some((depth_pipeline, _)) = prepass {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                multiview_mask: None,
                label: Some("terrain depth prepass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: terrain_timestamps.as_ref().map(|writes| wgpu::RenderPassTimestampWrites {
                    query_set: writes.query_set,
                    beginning_of_pass_write_index: writes.beginning_of_pass_write_index,
                    end_of_pass_write_index: if cost_split_prepass_only { writes.end_of_pass_write_index } else { None },
                }),
                occlusion_query_set: None,
            });
            prepass_timestamps_taken = true;
            if cost_split_scissor { pass.set_scissor_rect(0, 0, 1, 1); }
            pass.set_pipeline(depth_pipeline);
            pass.set_bind_group(0, &self.camera_bind_group, &[]);
            pass.set_bind_group(1, &self.lighting_bind_group, &[]);
            pass.set_bind_group(2, self.atmosphere.bind_group(), &[]);
            pass.set_bind_group(3, &self.world_surface_bind_group, &[]);
            if let Some(draw_offsets) = self.draw_offsets.buffer() {
                pass.set_vertex_buffer(1, draw_offsets.slice(..));
            }
            // Chunk page bound in slot 0, carried from the opaque loop into the
            // tuft loop (pipeline switches keep buffer bindings).
            let mut bound_page = None;
            if multidraw {
                self.chunk_indirect.draw_uncounted(&mut pass, chunk_cache);
                prepass_chunks = draw_list.len();
            } else {
                for (i, key) in draw_list.iter().enumerate() {
                    // Out-of-range chunks write depth in the main pass instead.
                    if !in_prepass_range(key.coord) { continue; }
                    prepass_chunks += 1;
                    let slice = chunk_draw!(key, transitioning, chunk_cache, self.draw_offsets, chunk_transform);
                    if bound_page != Some(slice.page) {
                        pass.set_vertex_buffer(0, slice.vertices.slice(..));
                        pass.set_index_buffer(slice.indices.slice(..), wgpu::IndexFormat::Uint32);
                        bound_page = Some(slice.page);
                    }
                    let slot = slice.slot;
                    pass.draw_indexed(slice.index_range, slice.base_vertex, slot..slot + 1);
                }
            }
            // Two-sided tufts (blades stored once) need the no-cull twin.
            if let Some((two_sided_depth, _)) = self.world_two_sided_prepass.as_ref() {
                if multidraw {
                    pass.set_pipeline(two_sided_depth);
                    self.chunk_indirect.draw_two_sided(&mut pass, chunk_cache);
                } else {
                    // Bound lazily: a frame without tufts skips the switch.
                    let mut two_sided_bound = false;
                    for key in draw_list.iter() {
                        // Test for tufts before the slot lookup; the opaque loop
                        // above already took every slot, so skipping it is safe.
                        if transitioning.contains(&key.coord) { continue; }
                        // Out-of-range tufts write depth in the main pass instead.
                        if !in_prepass_range(key.coord) { continue; }
                        let Some(slice) = chunk_cache.draw_slice(key.coord) else { continue };
                        if slice.two_sided.is_empty() { continue; }
                        // Capped tufts are skipped in the main pass too, so write no depth.
                        if streaming::indirect_draws::direct_cutout_beyond(key.coord, direct_cutout) { continue; }
                        if !two_sided_bound {
                            pass.set_pipeline(two_sided_depth);
                            two_sided_bound = true;
                        }
                        if bound_page != Some(slice.page) {
                            pass.set_vertex_buffer(0, slice.vertices.slice(..));
                            pass.set_index_buffer(slice.indices.slice(..), wgpu::IndexFormat::Uint32);
                            bound_page = Some(slice.page);
                        }
                        let slot = self.draw_offsets.slot(key.coord, || chunk_transform(key.coord));
                        pass.draw_indexed(slice.two_sided, slice.base_vertex, slot..slot + 1);
                    }
                }
            }
        }
        // Report-only: chunks that drew once in the main pass instead of the prepass.
        PREPASS_SKIPPED.store(
            if prepass.is_some() { draw_list.len().saturating_sub(prepass_chunks) } else { 0 },
            Ordering::Relaxed);
        PREPASS_PATH.store(match (prepass.is_some(), multidraw) { (false, _) => 0, (true, false) => 1, (true, true) => 2 },
            Ordering::Relaxed);
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                multiview_mask: None,
                label: Some("main pass"),
                color_attachments: &[
                    Some(wgpu::RenderPassColorAttachment {
                        view: scene_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: if paused {
                                wgpu::LoadOp::Clear(wgpu::Color {
                                    r: 0.12,
                                    g: 0.12,
                                    b: 0.16,
                                    a: 1.0,
                                })
                            } else {
                                wgpu::LoadOp::Clear(wgpu::Color::BLACK)
                            },
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: &self.indirect.receiver,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                ],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth,
                    depth_ops: Some(wgpu::Operations {
                        load: if prepass.is_some() { wgpu::LoadOp::Load } else { wgpu::LoadOp::Clear(0.0) },
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: terrain_timestamps.as_ref().and_then(|writes| {
                    let begin = if prepass_timestamps_taken { None } else { writes.beginning_of_pass_write_index };
                    let end = if draw_backstop || globe_cover_handoff || cost_split_prepass_only {
                        None
                    } else {
                        writes.end_of_pass_write_index
                    };
                    // With the depth prepass holding the begin and a backstop or cover pass owing the end,
                    // this pass sits inside the interval and writes neither. wgpu rejects such an attachment
                    // as a fatal validation error, so the prepass crashed every planet frame with GPU timing on.
                    (begin.is_some() || end.is_some()).then_some(wgpu::RenderPassTimestampWrites {
                        query_set: writes.query_set,
                        beginning_of_pass_write_index: begin,
                        end_of_pass_write_index: end,
                    })
                }),
                occlusion_query_set: None,
            });

            if !paused {
                let mut terrain_draw_calls = 0usize;
                let mut terrain_indices = 0usize;
                if cost_split_scissor { pass.set_scissor_rect(0, 0, 1, 1); }
                pass.set_pipeline(prepass.map_or(&self.world_pipeline, |(_, after)| after));
                pass.set_bind_group(0, &self.camera_bind_group, &[]);
                pass.set_bind_group(1, &self.lighting_bind_group, &[]);
                pass.set_bind_group(2, self.atmosphere.bind_group(), &[]);
                pass.set_bind_group(3, &self.world_surface_bind_group, &[]);
                if let Some(draw_offsets) = self.draw_offsets.buffer() {
                    pass.set_vertex_buffer(1, draw_offsets.slice(..));
                }
                // Chunk page whose vertex/index buffers are bound in slot 0 (None
                // when unknown). Carried across the opaque, tuft and fade loops so
                // a loop starting on the page the previous one ended on skips the
                // two rebind calls; pipeline switches keep buffer bindings.
                let mut bound_page = None;
                frame_stats.terrain_far_governor_level = streaming::far_governor_level();
                if multidraw {
                    frame_stats.terrain_compacted = self.chunk_indirect.draw(&mut pass, chunk_cache);
                    frame_stats.terrain_indirect_runs = self.chunk_indirect.run_count();
                    frame_stats.terrain_ring_sort = streaming::indirect_draws::ring_sort_on();
                    frame_stats.terrain_coarse_ring_chunks = streaming::indirect_draws::coarse_ring_active_chunks();
                    frame_stats.terrain_indirect_slots = self.chunk_indirect.slot_count();
                    frame_stats.terrain_cull_readback = streaming::gpu_cull::last_gpu_survivors()
                        .map(|[surviving, frame, tested, ..]| [frame, tested, surviving]);
                    terrain_draw_calls += multidraw_counts.0;
                    terrain_indices += multidraw_counts.1;
                } else {
                    // Keep front-to-back order and rebind only on a page change.
                    // With a prepass range cap, the first sweep draws in-range chunks with the
                    // after-prepass pipeline and the second draws the rest with the ordinary
                    // depth-writing pipeline. Without a cap only the first sweep runs, unfiltered.
                    let capped = prepass.is_some() && prepass_range > 0;
                    for far in if capped { &[false, true][..] } else { &[false][..] } {
                        let far = *far;
                        let mut far_bound = false;
                        for (i, key) in draw_list.iter().enumerate() {
                            if capped && in_prepass_range(key.coord) == far { continue; }
                            let slice = chunk_draw!(key, transitioning, chunk_cache, self.draw_offsets, chunk_transform);
                            if far && !far_bound {
                                pass.set_pipeline(&self.world_pipeline);
                                far_bound = true;
                            }
                            if bound_page != Some(slice.page) {
                                pass.set_vertex_buffer(0, slice.vertices.slice(..));
                                pass.set_index_buffer(slice.indices.slice(..), wgpu::IndexFormat::Uint32);
                                bound_page = Some(slice.page);
                            }
                            terrain_indices += slice.index_range.len();
                            // Slots were taken above; this lookup never adds one.
                            let slot = slice.slot;
                            pass.draw_indexed(slice.index_range, slice.base_vertex, slot..slot + 1);
                            terrain_draw_calls += 1;
                        }
                    }
                }
                // Two-sided tufts: blades are stored once and drawn with the
                // no-cull twin instead of once per winding.
                let two_sided_pipeline = match (prepass, self.world_two_sided_prepass.as_ref()) {
                    (Some(_), Some((_, after))) => after,
                    _ => &self.world_two_sided_pipeline,
                };
                // No tufts this frame: skip the pipeline switch; the world
                // pipeline is rebound after the crossfades either way.
                // True while the bound pipeline is still the plain world pipeline,
                // so the rebind after the crossfades can be skipped.
                let mut world_still_bound = prepass.is_none();
                if multidraw {
                    if self.chunk_indirect.has_two_sided() {
                        pass.set_pipeline(two_sided_pipeline);
                        world_still_bound = false;
                        self.chunk_indirect.draw_two_sided(&mut pass, chunk_cache);
                    }
                } else {
                    // With a prepass range cap, far tufts (skipped by the prepass) draw in a
                    // second sweep with the ordinary depth-writing two-sided pipeline.
                    let capped = prepass.is_some() && prepass_range > 0;
                    let (mut cutout_skipped, mut cutout_skipped_indices) = (0u32, 0u32);
                    for far in if capped { &[false, true][..] } else { &[false][..] } {
                    let far = *far;
                    let mut two_sided_bound = false;
                    for key in draw_list.iter() {
                        // Most chunks carry no tufts: test that before the slot
                        // hash lookup (slots were all taken above, so skipping
                        // the lookup changes nothing).
                        if transitioning.contains(&key.coord) { continue; }
                        if capped && in_prepass_range(key.coord) == far { continue; }
                        let Some(slice) = chunk_cache.draw_slice(key.coord) else { continue };
                        if slice.two_sided.is_empty() { continue; }
                        if streaming::indirect_draws::direct_cutout_beyond(key.coord, direct_cutout) {
                            cutout_skipped = cutout_skipped.saturating_add(1);
                            cutout_skipped_indices = cutout_skipped_indices.saturating_add(slice.two_sided.len() as u32);
                            continue;
                        }
                        if !two_sided_bound {
                            pass.set_pipeline(if far { &self.world_two_sided_pipeline } else { two_sided_pipeline });
                            two_sided_bound = true;
                            world_still_bound = false;
                        }
                        if bound_page != Some(slice.page) {
                            pass.set_vertex_buffer(0, slice.vertices.slice(..));
                            pass.set_index_buffer(slice.indices.slice(..), wgpu::IndexFormat::Uint32);
                            bound_page = Some(slice.page);
                        }
                        terrain_indices += slice.two_sided.len();
                        let slot = self.draw_offsets.slot(key.coord, || chunk_transform(key.coord));
                        pass.draw_indexed(slice.two_sided, slice.base_vertex, slot..slot + 1);
                        terrain_draw_calls += 1;
                    }
                    }
                    streaming::indirect_draws::record_direct_cutout_skips(cutout_skipped, cutout_skipped_indices);
                }
                let mut fade_bound_page = bound_page;
                // Fade pipeline currently bound: Some(two_sided), None when
                // unknown. Bound lazily before the first draw that needs it, so
                // a pass with no fade tufts (or the world pipeline still bound)
                // skips the switch. Draw order is unchanged.
                let mut fade_pipeline: Option<bool> = world_still_bound.then_some(false);
                // No crossfades this frame: skip both pipeline switches; the
                // world pipeline is rebound right after either way.
                for two_sided in if resident_transitions.is_empty() && arriving.is_empty() { &[][..] } else { &[false, true][..] } {
                    let two_sided = *two_sided;
                    // LOD crossfades and arriving chunks: culled runs first, then their tufts.
                    let fades = resident_transitions.iter().flat_map(|&(coord, ref previous, (old_slot, new_slot))| {
                        [(previous.clone(), old_slot), (chunk_cache.draw_slice(coord), new_slot)]
                    });
                    let arrivals = arriving.iter().map(|&(coord, slot)| (chunk_cache.draw_slice(coord), slot));
                    for (slice, slot) in fades.chain(arrivals) {
                        {
                            let Some(slice) = slice else { continue; };
                            let slice = &slice;
                            let range = if two_sided { slice.two_sided.clone() } else { slice.index_range.clone() };
                            if range.is_empty() { continue; }
                            if fade_pipeline != Some(two_sided) {
                                pass.set_pipeline(if two_sided { &self.world_two_sided_pipeline } else { &self.world_pipeline });
                                fade_pipeline = Some(two_sided);
                            }
                            if fade_bound_page != Some(slice.page) {
                                pass.set_vertex_buffer(0, slice.vertices.slice(..));
                                pass.set_index_buffer(slice.indices.slice(..), wgpu::IndexFormat::Uint32);
                                fade_bound_page = Some(slice.page);
                            }
                            terrain_indices += range.len();
                            pass.draw_indexed(range, slice.base_vertex, slot..slot + 1);
                            terrain_draw_calls += 1;
                        }
                    }
                }
                if let Some(two_sided) = fade_pipeline {
                    world_still_bound = !two_sided;
                }
                // Same pipeline already bound (no prepass twin, no tufts, no fades): skip.
                if !world_still_bound {
                    pass.set_pipeline(&self.world_pipeline);
                }
                if planet_eye.is_none() && far_voxels::draw(&mut pass) {
                    // The far pass replaced the pipeline, groups and vertex buffers.
                    pass.set_pipeline(&self.world_pipeline);
                    pass.set_bind_group(0, &self.camera_bind_group, &[]);
                    pass.set_bind_group(1, &self.lighting_bind_group, &[]);
                    pass.set_bind_group(2, self.atmosphere.bind_group(), &[]);
                    pass.set_bind_group(3, &self.world_surface_bind_group, &[]);
                    if let Some(draw_offsets) = self.draw_offsets.buffer() {
                        pass.set_vertex_buffer(1, draw_offsets.slice(..));
                    }
                }
                // A Planet backstop protects resident/scene pixels, not farther
                // ordinary cover. Defer that cover until after the depth copy.
                if let Some(mesh) = self.planet_mesh.as_ref()
                    .filter(|_| cover_drawn && planet_backstop.is_none()) {
                    let current_slot = cover_handoff_slot
                        .or_else(|| planet_transition.as_ref().map(|(_, (_, slot))| *slot)).unwrap_or(ABSOLUTE_SLOT);
                    let previous = planet_transition.map(|(mesh, (slot, _))| (mesh, slot));
                    for (mesh, slot) in previous.into_iter().chain([(mesh, current_slot)]) {
                        pass.set_vertex_buffer(0, mesh.vertices.slice(..));
                        pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
                        let indices = mesh.index_range(self.horizon.current_collar(), self.horizon.resident_coverage());
                        terrain_indices += indices.len();
                        pass.draw_indexed(indices, 0, slot..slot + 1);
                        terrain_draw_calls += 1;
                    }
                }
                if let Some(globe) = self.globe.as_ref().filter(|_| globe_drawn && !globe_cover_handoff) {
                    globe.draw(&mut pass);
                    // The globe replaced the pipeline and group 0; the draws below use the world's.
                    pass.set_pipeline(&self.world_pipeline);
                    pass.set_bind_group(0, &self.camera_bind_group, &[]);
                    pass.set_bind_group(1, &self.lighting_bind_group, &[]);
                    pass.set_bind_group(2, self.atmosphere.bind_group(), &[]);
                    pass.set_bind_group(3, &self.world_surface_bind_group, &[]);
                }
                // The flat horizon sits at the globe's sea level and occludes all but the disc centre
                // from orbit; Task 10 replaces this with the full altitude transition.
                if let Some(mesh) = self.horizon.mesh.as_ref().filter(|_| self.planet_mesh.is_none() && !render_isolation().skip_horizon && !globe_replaces_horizon) {
                    let planes =
                        streaming::extract_planes(REVERSE_Z * self.last_rotation_view_proj);
                    let current_slot = horizon_transition.as_ref().map_or(ABSOLUTE_SLOT, |(_, (_, slot))| *slot);
                    let previous = horizon_transition.map(|(mesh, (slot, _))| (mesh, slot));
                    let clip = self.horizon.chart_clip();
                    let merge = horizon_merge();
                    // `--adaptive-horizon-budget` (off = None): skip the farthest batches under GPU load.
                    let eye = self.last_camera_pos;
                    // `horizon_resident_disc_cull` (off = None): skip batches inside the resident disc.
                    let resident_disc = horizon::horizon_resident_disc(
                        u32::try_from(render_distance_settings().view_distance_chunks).unwrap_or(0),
                        CHUNK_SIZE as f32 * self.last_world_scale,
                    );
                    let mut disc_skipped = 0u64;
                    let eligible_distances = || {
                        previous.iter().map(|(m, _)| *m).chain([mesh]).flat_map(|m| {
                            m.pages.iter().flat_map(|p| p.batches.iter()).filter(move |b| {
                                b.selected(m.collared) && (!m.cull || b.visible(eye, &planes)) && clip.is_none_or(|c| b.within_clip(c))
                                    && resident_disc.is_none_or(|r| !b.inside_disc(eye, r))
                            })
                        }).map(|b| b.distance_sq(eye))
                    };
                    // `--horizon-front-to-back-alternate` (off = no-op): one interleave tick per horizon frame.
                    horizon::batches::advance_front_to_back_alternate();
                    // `--horizon-batch-reuse` (off = None): replay last frame's draws while the camera is still.
                    let reuse_key = (horizon::batches::horizon_batch_reuse() && previous.is_none() && !horizon::adaptive_horizon_enabled() && !horizon::pacer_horizon_batch_trim_enabled())
                        .then(|| horizon::batches::ReuseKey {
                            generation: self.horizon.shadow_generation(), pages: mesh.pages.len(), slot: current_slot,
                            merge, clip, resident_disc, budget_cap: horizon::horizon_batch_budget_cap_enabled(),
                            front_to_back: horizon::batches::horizon_front_to_back(),
                        });
                    // `--horizon-front-to-back` (off = old page order): nearer radial buckets draw first.
                    let front_to_back = horizon::batches::horizon_front_to_back();
                    let horizon_range = horizon::horizon_range_m() as f32;
                    let mut batch_order: Vec<usize> = Vec::new();
                    let reused = reuse_key.and_then(|k| horizon::batches::reuse_draws(k, eye, self.last_camera_forward, &planes));
                    if front_to_back && reused.is_none() { horizon::batches::note_front_to_back_frame(); }
                    if reused.is_none() { horizon::batches::note_horizon_gpu_sample(front_to_back); }
                    let mut recorded: Option<Vec<(usize, std::ops::Range<u32>)>> = reuse_key.filter(|_| reused.is_none()).map(|_| Vec::new());
                    let adaptive_cutoff = if reused.is_some() { None } else { horizon::adaptive_horizon_cutoff(eligible_distances()) };
                    // `--horizon-batch-budget-cap` (off = None): keep all batches within 64 m, nearest 256 beyond.
                    let budget_cutoff = if reused.is_some() { None } else { horizon::horizon_batch_budget_cutoff(eligible_distances(), 1.0) };
                    let horizon_cutoff = match (adaptive_cutoff, budget_cutoff) {
                        (Some(a), Some(b)) => Some(a.min(b)),
                        (a, b) => a.or(b),
                    };
                    // `--pacer-horizon-batch-trim` (off = None): at view 64 under terrain GPU pressure, skip batches past 64 m.
                    let trim_cutoff = if reused.is_some() { None } else {
                        horizon::pacer_horizon_trim_cutoff(eligible_distances(), render_distance_settings().view_distance_chunks)
                    };
                    let horizon_cutoff = match (horizon_cutoff, trim_cutoff) {
                        (Some(a), Some(b)) => Some(a.min(b)),
                        (a, b) => a.or(b),
                    };
                    for (mesh, slot) in previous.into_iter().chain([(mesh, current_slot)]).filter(|_| reused.is_none()) {
                        for (page_index, page) in mesh.pages.iter().enumerate() {
                            let culled = front_to_back || horizon_cutoff.is_some() || resident_disc.is_some() || mesh.cull || clip.is_some() || page.batches.iter().any(|b|b.conditional());
                            if !culled {
                                pass.set_vertex_buffer(0, page.vertices.slice(..));
                                pass.set_index_buffer(page.indices.slice(..), wgpu::IndexFormat::Uint32);
                            }
                            if culled {
                                let mut run: Option<std::ops::Range<u32>> = None;
                                let mut bound = false;
                                let mut bucket_hist = [0u32; horizon::batches::FRONT_TO_BACK_SLOTS];
                                if front_to_back {
                                    horizon::batches::front_to_back_order(&page.batches, eye, horizon_range, &mut batch_order);
                                } else {
                                    batch_order.clear();
                                    batch_order.extend(0..page.batches.len());
                                }
                                for batch in batch_order.iter().filter_map(|&i| page.batches.get(i)) {
                                    if !batch.selected(mesh.collared) || (mesh.cull && !batch.visible(self.last_camera_pos, &planes)) || clip.is_some_and(|c| !batch.within_clip(c))
                                        || horizon_cutoff.is_some_and(|c| batch.distance_sq(self.last_camera_pos) > c) {
                                        continue;
                                    }
                                    if resident_disc.is_some_and(|r| batch.inside_disc(self.last_camera_pos, r)) {
                                        disc_skipped += 1;
                                        continue;
                                    }
                                    if !bound {
                                        // Bind lazily: pages with every batch culled skip two state calls.
                                        pass.set_vertex_buffer(0, page.vertices.slice(..));
                                        pass.set_index_buffer(page.indices.slice(..), wgpu::IndexFormat::Uint32);
                                        bound = true;
                                    }
                                    if front_to_back {
                                        let b = horizon::batches::radial_bucket(batch.distance_sq(eye), horizon_range) as usize;
                                        if let Some(n) = bucket_hist.get_mut(b) { *n += 1; }
                                    }
                                    if merge {
                                        match run.as_mut() {
                                            Some(r) if r.end == batch.indices.start => {
                                                r.end = batch.indices.end;
                                                continue;
                                            }
                                            _ => {
                                                if let Some(r) = run.replace(batch.indices.clone()) {
                                                    if let Some(list) = recorded.as_mut() { list.push((page_index, r.clone())); }
                                                    terrain_indices += r.len();
                                                    terrain_draw_calls += 1;
                                                    pass.draw_indexed(r, 0, slot..slot + 1);
                                                }
                                                continue;
                                            }
                                        }
                                    }
                                    pass.draw_indexed(batch.indices.clone(), 0, slot..slot + 1);
                                    if let Some(list) = recorded.as_mut() { list.push((page_index, batch.indices.clone())); }
                                    terrain_draw_calls += 1;
                                    terrain_indices += batch.indices.len();
                                }
                                if front_to_back { horizon::batches::add_bucket_draws(&bucket_hist); }
                                if let Some(r) = run {
                                    if let Some(list) = recorded.as_mut() { list.push((page_index, r.clone())); }
                                    terrain_indices += r.len();
                                    terrain_draw_calls += 1;
                                    pass.draw_indexed(r, 0, slot..slot + 1);
                                }
                            } else {
                                pass.draw_indexed(0..page.count, 0, slot..slot + 1);
                                if let Some(list) = recorded.as_mut() { list.push((page_index, 0..page.count)); }
                                terrain_draw_calls += 1;
                                terrain_indices += page.count as usize;
                            }
                        }
                    }
                    if let (Some(key), Some(draws)) = (reuse_key, recorded) {
                        horizon::batches::store_draws(key, eye, self.last_camera_forward, planes, draws, disc_skipped);
                    }
                    if let Some((draws, skipped)) = reused {
                        disc_skipped = skipped;
                        let mut bound_page = None;
                        for (page_index, range) in draws {
                            let Some(page) = mesh.pages.get(page_index) else { continue };
                            if bound_page != Some(page_index) {
                                pass.set_vertex_buffer(0, page.vertices.slice(..));
                                pass.set_index_buffer(page.indices.slice(..), wgpu::IndexFormat::Uint32);
                                bound_page = Some(page_index);
                            }
                            terrain_indices += range.len();
                            terrain_draw_calls += 1;
                            pass.draw_indexed(range, 0, current_slot..current_slot + 1);
                        }
                    }
                    if resident_disc.is_some() {
                        horizon::note_resident_disc_skipped(disc_skipped);
                    }
                }
                frame_stats.terrain_draw_calls = terrain_draw_calls;
                if self.scene_vertices > 0
                    && let Some(stream) = &self.scene_stream {
                        pass.set_vertex_buffer(0, stream.slice::<Vertex3>(self.scene_vertices));
                        pass.draw(0..self.scene_vertices as u32, ABSOLUTE_SLOT..ABSOLUTE_SLOT + 1);
                        frame_stats.terrain_draw_calls += 1;
                    }
                if let Some((posed, count)) = self.posed_assets.as_ref().and_then(|p| p.vertices()) {
                    pass.set_vertex_buffer(0, posed);
                    pass.draw(0..count, ABSOLUTE_SLOT..ABSOLUTE_SLOT + 1);
                    frame_stats.terrain_draw_calls += 1;
                }
                frame_stats.terrain_indices = terrain_indices;
                terrain_cost_split::note_counts(
                    self.render_frame_id, frame_stats.terrain_draw_calls, terrain_indices, prepass_chunks,
                    streaming::gpu_cull::last_screen_size_culled() as usize,
                );
            }
        }
        if draw_backstop {
            // Planet cover is deferred: protect resident chunks (including exact
            // edit proxies), scene and posed draws before any procedural parent.
            // Flat-world horizon ordering stays unchanged, retaining its exact
            // edit geometry in the copied protection mask too.
            encoder.copy_texture_to_texture(
                self.depth.texture().as_image_copy(),
                self.terrain_backstop_depth.texture().as_image_copy(),
                self.depth.texture().size(),
            );
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                multiview_mask: None,
                label: Some("terrain backstop pass"),
                color_attachments: &[
                    Some(wgpu::RenderPassColorAttachment {
                        view: scene_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: &self.indirect.receiver,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                ],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: terrain_timestamps.as_ref().and_then(|writes| (!globe_cover_handoff && !cost_split_prepass_only).then(|| wgpu::RenderPassTimestampWrites {
                    query_set: writes.query_set,
                    beginning_of_pass_write_index: None,
                    end_of_pass_write_index: writes.end_of_pass_write_index,
                })),
                occlusion_query_set: None,
            });
            pass.set_pipeline(if planet_backstop.is_some() {
                &self.world_pipeline
            } else {
                &self.terrain_backstop
            });
            pass.set_bind_group(0, &self.camera_bind_group, &[]);
            pass.set_bind_group(1, &self.lighting_bind_group, &[]);
            pass.set_bind_group(2, self.atmosphere.bind_group(), &[]);
            pass.set_bind_group(3, &self.world_surface_bind_group, &[]);
            if let Some(draw_offsets) = self.draw_offsets.buffer() {
                pass.set_vertex_buffer(1, draw_offsets.slice(..));
            }
            if let Some((mesh, (indices, count))) = planet_backstop {
                // Ordinary unowned/collared cover draws first. The backstop may
                // replace farther cover at a resident-owned footprint, while the
                // copied mask keeps resident terrain and scene objects untouched.
                let current_slot = cover_handoff_slot
                    .or_else(|| planet_transition.as_ref().map(|(_, (_, slot))| *slot)).unwrap_or(ABSOLUTE_SLOT);
                let previous = planet_transition.map(|(mesh, (slot, _))| (mesh, slot));
                for (cover, slot) in previous.into_iter().chain([(mesh, current_slot)]) {
                    pass.set_vertex_buffer(0, cover.vertices.slice(..));
                    pass.set_index_buffer(cover.indices.slice(..), wgpu::IndexFormat::Uint32);
                    let range = cover.index_range(self.horizon.current_collar(), self.horizon.resident_coverage());
                    frame_stats.terrain_indices += range.len();
                    pass.draw_indexed(range, 0, slot..slot + 1);
                    frame_stats.terrain_draw_calls += 1;
                }
                pass.set_pipeline(&self.terrain_backstop);
                pass.set_vertex_buffer(0, mesh.vertices.slice(..));
                pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
                let backstop_slot = cover_handoff_slot.unwrap_or(ABSOLUTE_SLOT);
                pass.draw_indexed(0..*count, 0, backstop_slot..backstop_slot + 1);
                frame_stats.terrain_draw_calls += 1;
                frame_stats.terrain_indices += *count as usize;
            }
            if let Some(mesh) = horizon_backstop {
                let planes = streaming::extract_planes(REVERSE_Z * self.last_rotation_view_proj);
                let margin = 8 + render_distance_settings().view_distance_chunks;
                let reach = margin as f32 * CHUNK_SIZE as f32 * self.last_world_scale;
                let backstop_clip = self.horizon.chart_clip();
                // Same lean switch as the horizon pass: adjacent visible batches
                // in one page are drawn as one contiguous index range.
                let backstop_merge = horizon_merge();
                for page in &mesh.pages {
                    let mut bound = false;
                    let mut run: Option<std::ops::Range<u32>> = None;
                    for batch in &page.batches {
                        if !batch.selected(false)
                            || !batch.nearby(self.last_camera_pos, reach)
                            || !batch.visible(self.last_camera_pos, &planes)
                            || backstop_clip.is_some_and(|c| !batch.within_clip(c))
                        {
                            continue;
                        }
                        if !bound {
                            pass.set_vertex_buffer(0, page.vertices.slice(..));
                            pass.set_index_buffer(page.indices.slice(..), wgpu::IndexFormat::Uint32);
                            bound = true;
                        }
                        if backstop_merge {
                            match run.as_mut() {
                                Some(r) if r.end == batch.indices.start => r.end = batch.indices.end,
                                _ => {
                                    if let Some(r) = run.replace(batch.indices.clone()) {
                                        frame_stats.terrain_indices += r.len();
                                        frame_stats.terrain_draw_calls += 1;
                                        pass.draw_indexed(r, 0, ABSOLUTE_SLOT..ABSOLUTE_SLOT + 1);
                                    }
                                }
                            }
                            continue;
                        }
                        pass.draw_indexed(batch.indices.clone(), 0, ABSOLUTE_SLOT..ABSOLUTE_SLOT + 1);
                        frame_stats.terrain_draw_calls += 1;
                        frame_stats.terrain_indices += batch.indices.len();
                    }
                    if let Some(r) = run {
                        frame_stats.terrain_indices += r.len();
                        frame_stats.terrain_draw_calls += 1;
                        pass.draw_indexed(r, 0, ABSOLUTE_SLOT..ABSOLUTE_SLOT + 1);
                    }
                }
            }
        }
        if let Some(globe) = self.globe.as_ref().filter(|_| globe_cover_handoff) {
            // Snapshot actual cover (including its backstop) so the globe can
            // fill gaps at shorelines and mismatched silhouettes during the overlap.
            encoder.copy_texture_to_texture(
                self.depth.texture().as_image_copy(),
                self.terrain_backstop_depth.texture().as_image_copy(),
                self.depth.texture().size(),
            );
            let binding = globe.bind_cover_handoff(&self.device, &self.queue, &self.terrain_backstop_depth, globe_phase);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("planet cover handoff"),
                color_attachments: &[scene_view, &self.indirect.receiver].map(|view| Some(wgpu::RenderPassColorAttachment {
                    view, depth_slice: None, resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                })),
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: terrain_timestamps.filter(|_| !cost_split_prepass_only).map(|mut writes| {
                    writes.beginning_of_pass_write_index = None;
                    writes
                }),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            globe.draw_with_cover(&mut pass, Some(&binding));
        }
        frame_stats.terrain_encode_ms = terrain_start.elapsed().as_secs_f32() * 1000.0 + main_prepare_ms;
        let mut lighting_trace = crate::gameplay_trace::Trace::new();
        if !paused && indirect_lighting_enabled() {
            let timestamps = allocate_pass_timestamp_writes(
                gpu_query_set.as_ref(),
                &mut gpu_query_count,
                &mut gpu_pass_queries,
                GPU_TIMESTAMP_PASS_INDIRECT,
            );
            self.indirect.render(
                &mut encoder,
                &self.camera_bind_group,
                scene_view,
                timestamps.map(|t| {
                    (
                        t.query_set,
                        t.beginning_of_pass_write_index.unwrap(),
                        t.end_of_pass_write_index.unwrap(),
                    )
                }),
            );
            indirect::note_gather_frame(self.render_frame_id);
        }

        if !paused { self.record_planar_reflection(&mut encoder, chunk_cache); }
        indirect::note_planar_frame(self.render_frame_id);
        lighting_trace.mark("render-indirect");
        let cloud_start = Instant::now();
        if !paused {
            let cloud_extent = wgpu::Extent3d {
                width: scene_dims(self.config.width, self.config.height).0
                    .div_ceil(effective_cloud_render_scale(
                        scene_dims(self.config.width, self.config.height).0,
                        scene_dims(self.config.width, self.config.height).1,
                    ))
                .max(1),
                height: scene_dims(self.config.width, self.config.height).1
                    .div_ceil(effective_cloud_render_scale(
                        scene_dims(self.config.width, self.config.height).0,
                        scene_dims(self.config.width, self.config.height).1,
                    ))
                .max(1),
                depth_or_array_layers: 1,
            };

            // Above the top slab the globe's cloud shell replaces the march and its composite.
            let march_handoff = !(self.globe_visible && self.globe.is_some()) || self.globe_driver.march_allowed();
            let march = draw_clouds() && march_handoff && !self.current_lighting.hell && self.camera_medium == CameraMedium::Air
                && !shadow::sealed_underground();
            if !march {
                // History from before the handoff would blend old clouds in on descent.
                self.cloud_history_valid = false;
            }
            if march {
                let mut cloud_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    multiview_mask: None,
                    label: Some("cloud raymarch pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &self.cloud_current_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: allocate_pass_timestamp_writes(
                        gpu_query_set.as_ref(),
                        &mut gpu_query_count,
                        &mut gpu_pass_queries,
                        GPU_TIMESTAMP_PASS_CLOUD_RAYMARCH,
                    ),
                    occlusion_query_set: None,
                });
                cloud_pass.set_pipeline(&self.cloud_pipeline);
                cloud_pass.set_bind_group(0, &self.camera_bind_group, &[]);
                cloud_pass.set_bind_group(1, &self.lighting_bind_group, &[]);
                cloud_pass.set_bind_group(2, self.atmosphere.bind_group(), &[]);
                cloud_pass.set_bind_group(3, &self.cloud_render_bind_group, &[]);
                cloud_pass.draw(0..3, 0..1);
            }
            frame_stats.cloud_raymarch_passes = usize::from(march);

            if CLOUD_TEMPORAL_ENABLED && self.cloud_history_valid && march {
                let mut temporal_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    multiview_mask: None,
                    label: Some("cloud temporal pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &self.cloud_target,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: allocate_pass_timestamp_writes(
                        gpu_query_set.as_ref(),
                        &mut gpu_query_count,
                        &mut gpu_pass_queries,
                        GPU_TIMESTAMP_PASS_CLOUD_TEMPORAL,
                    ),
                    occlusion_query_set: None,
                });
                temporal_pass.set_pipeline(&self.cloud_temporal_pipeline);
                temporal_pass.set_bind_group(0, &self.camera_bind_group, &[]);
                temporal_pass.set_bind_group(1, &self.lighting_bind_group, &[]);
                temporal_pass.set_bind_group(2, &self.cloud_temporal_bind_group, &[]);
                temporal_pass.draw(0..3, 0..1);
                frame_stats.cloud_temporal_passes = 1;
            } else if march {
                encoder.copy_texture_to_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.cloud_current_tex,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.cloud_target_tex,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    cloud_extent,
                );
            }

            if CLOUD_TEMPORAL_ENABLED && march {
                encoder.copy_texture_to_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.cloud_target_tex,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.cloud_history_tex,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    cloud_extent,
                );
                self.cloud_history_valid = true;
            } else {
                self.cloud_history_valid = false;
            }

            if !shadow::sealed_underground() {
                let mut sky_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    multiview_mask: None,
                    label: Some("sky pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: scene_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &self.depth,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: allocate_pass_timestamp_writes(
                        gpu_query_set.as_ref(),
                        &mut gpu_query_count,
                        &mut gpu_pass_queries,
                        GPU_TIMESTAMP_PASS_SKY,
                    ),
                    occlusion_query_set: None,
                });
                sky_pass.set_pipeline(&self.sky_pipeline);
                sky_pass.set_bind_group(0, &self.camera_bind_group, &[]);
                sky_pass.set_bind_group(1, &self.lighting_bind_group, &[]);
                sky_pass.set_bind_group(2, self.atmosphere.bind_group(), &[]);
                sky_pass.set_bind_group(3, &self.world_surface_bind_group, &[]);
                sky_pass.draw(0..3, 0..1);
            }

            if march {
                let mut composite_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    multiview_mask: None,
                    label: Some("cloud composite pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: scene_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: allocate_pass_timestamp_writes(
                        gpu_query_set.as_ref(),
                        &mut gpu_query_count,
                        &mut gpu_pass_queries,
                        GPU_TIMESTAMP_PASS_CLOUD_COMPOSITE,
                    ),
                    occlusion_query_set: None,
                });
                composite_pass.set_pipeline(&self.cloud_composite_pipeline);
                composite_pass.set_bind_group(0, &self.lighting_bind_group, &[]);
                composite_pass.set_bind_group(1, &self.cloud_bind_group, &[]);
                composite_pass.set_bind_group(2, self.atmosphere.bind_group(), &[]);
                composite_pass.set_bind_group(3, &self.cloud_render_bind_group, &[]);
                composite_pass.draw(0..3, 0..1);
            }
            self.record_portals(&mut encoder, chunk_cache);
            let scene_view = &self.postprocess.scene;

            if has_outline || has_invert_outline || has_survey_outline {
                let mut outline_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    multiview_mask: None,
                    label: Some("outline pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: scene_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &self.depth,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: allocate_pass_timestamp_writes(
                        gpu_query_set.as_ref(),
                        &mut gpu_query_count,
                        &mut gpu_pass_queries,
                        GPU_TIMESTAMP_PASS_OUTLINE,
                    ),
                    occlusion_query_set: None,
                });

                if has_survey_outline {
                    outline_pass.set_pipeline(&self.survey_line_pipeline);
                    outline_pass.set_bind_group(0, &self.camera_bind_group, &[]);
                    outline_pass.set_vertex_buffer(
                        0,
                        self.survey_outline_stream.slice::<LineVertex>(survey_outline_vertices.len()),
                    );
                    outline_pass.draw(0..survey_outline_vertices.len() as u32, 0..1);
                }

                if has_outline {
                    outline_pass.set_pipeline(&self.line_pipeline);
                    outline_pass.set_bind_group(0, &self.camera_bind_group, &[]);
                    outline_pass.set_vertex_buffer(
                        0,
                        self.outline_stream
                            .slice::<LineVertex>(outline_vertices.len()),
                    );
                    outline_pass.draw(0..outline_vertices.len() as u32, 0..1);
                }

                if has_invert_outline {
                    outline_pass.set_pipeline(&self.line_invert_pipeline);
                    outline_pass.set_bind_group(0, &self.camera_bind_group, &[]);
                    outline_pass.set_vertex_buffer(
                        0,
                        self.invert_outline_stream
                            .slice::<LineVertex>(invert_outline_vertices.len()),
                    );
                    outline_pass.draw(0..invert_outline_vertices.len() as u32, 0..1);
                }
            }
        }
        frame_stats.cloud_encode_ms = cloud_start.elapsed().as_secs_f32() * 1000.0;

        // Native stylised resolve. The previous art-pixel downscale was the
        // dominant source of the "cheap low-resolution" read: it discarded
        // most of the scene's material and lighting detail before presentation.
        // Keep the 16-bit float precision + native write dither, but no block
        // sampling, palette quantization, or block contour by default.
        let pixel_scale = 1.0;
        let sublime = postprocess::sublime_params(
            self.last_rotation_view_proj,
            self.current_lighting.sun_dir,
            self.camera_up,
            self.current_lighting.sun_color,
            self.current_lighting.cave_darkness,
            !self.current_lighting.hell
                && !matches!(self.camera_medium, CameraMedium::Water { .. })
                && matches!(self.current_debug_view, RenderDebugView::None),
            !lean_shading(),
        );
        let mut resolve_trace = crate::gameplay_trace::Trace::new();
        self.postprocess.render(
            &self.device,
            &self.queue,
            &mut encoder,
            &view,
            &self.depth,
            [
                // A locked review exposure is an absolute value, so the
                // art compensation applies to the time-of-day policy only.
                if crate::terrain_review::fixed_exposure().is_some() {
                    self.current_lighting.exposure.max(0.01)
                } else {
                    self.current_lighting.exposure.max(0.01)
                        * atmosphere_params::SkyArt::active().exposure_gain()
                },
                self.current_lighting.saturation,
                if self.fxaa_enabled { 1.0 } else { 0.0 },
                if matches!(self.current_debug_view, RenderDebugView::None | RenderDebugView::Unfogged) {
                    0.0
                } else {
                    1.0
                },
                pixel_scale,
                0.85, // optional palette dither; final write uses native blue noise
                0.0,  // no palette quantization: preserve the authored ramps
                0.0,  // no block contour: lighting owns the silhouettes
                if crate::terrain_review::fixed_exposure().is_some() || lean_shading() {
                    0.0
                } else {
                    atmosphere_params::SkyArt::active().bloom_strength
                },
                1.05, // Bloom threshold in exposed linear HDR.
                self.effect_time,
                0.06, // restrained vignette
                self.screen_magic[0],
                self.screen_magic[1],
                self.screen_magic[2],
                self.screen_magic[3],
                self.current_lighting.mood_tint[0],
                self.current_lighting.mood_tint[1],
                self.current_lighting.mood_tint[2],
                self.current_lighting.mood_tint[3],
                self.zone_grade.0[0],
                self.zone_grade.0[1],
                self.zone_grade.0[2],
                self.zone_grade.0[3],
                self.zone_grade.1[0],
                self.zone_grade.1[1],
                self.zone_grade.1[2],
                self.zone_grade.1[3],
                self.motion_boost,
                // Fogged underwater surfaces still write depth. Applying SSAO
                // to the resolved water can redraw their silhouettes in haze.
                if matches!(self.camera_medium, CameraMedium::Water { .. }) || lean_shading() {
                    0.0
                } else {
                    sky_volume::ssao_scale()
                },
                if self.current_lighting.hell { 1.0 } else { 0.0 },
                0.0,
                sublime[0], sublime[1], sublime[2], sublime[3],
                sublime[4], sublime[5], sublime[6], sublime[7],
                sublime[8], sublime[9], sublime[10], sublime[11],
                // flags: x = stylized shading (Concept Art preset), yzw reserved.
                if stylized_shading_enabled() { 1.0 } else { 0.0 },
                0.0,
                0.0,
                0.0,
            ],
            allocate_pass_timestamp_writes(
                gpu_query_set.as_ref(), &mut gpu_query_count, &mut gpu_pass_queries,
                GPU_TIMESTAMP_PASS_POSTPROCESS,
            ),
        );
        resolve_trace.mark("render-postprocess");
        let ui_start = Instant::now();
        if has_ui {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                multiview_mask: None,
                label: Some("ui pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: allocate_pass_timestamp_writes(
                    gpu_query_set.as_ref(),
                    &mut gpu_query_count,
                    &mut gpu_pass_queries,
                    GPU_TIMESTAMP_PASS_UI,
                ),
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.ui_pipeline);
            pass.set_vertex_buffer(0, self.ui_stream.slice::<UiVertex>(ui_vertices.len()));
            pass.draw(0..ui_vertices.len() as u32, 0..1);
        }
        frame_stats.outline_vertices = outline_vertices.len();
        frame_stats.invert_outline_vertices = invert_outline_vertices.len();
        frame_stats.ui_vertices = ui_vertices.len();
        frame_stats.ui_encode_ms = ui_start.elapsed().as_secs_f32() * 1000.0;

        let overlay_start = Instant::now();
        // Blend egui gamma-space premultiplied colors after the scene resolve.
        let ui_view = frame.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.config.format.remove_srgb_suffix()),
            ..Default::default()
        });
        overlay(
            &self.device,
            &self.queue,
            &mut encoder,
            &ui_view,
            self.config.width,
            self.config.height,
        );
        frame_stats.overlay_encode_ms = overlay_start.elapsed().as_secs_f32() * 1000.0;

        let mut readback_trace = crate::gameplay_trace::Trace::new();
        if !self.pending_captures.is_empty() {
            let _ = self.device.poll(wgpu::PollType::Poll);
            readback_trace.mark("capture-poll");
            self.pending_captures
                .retain(|capture| !capture.finish_if_ready());
            readback_trace.mark("capture-readback");
        }
        let capture = self.capture_path.take().and_then(|path| {
            if self.pending_captures.len() >= capture::MAX_PENDING_READBACKS {
                eprintln!("[capture] dropped {}: readback queue full (capacity={})", path.display(), capture::MAX_PENDING_READBACKS);
                capture::cancel_live_frame(&path);
                return None;
            }
            capture::PendingCapture::encode(
                &self.device,
                &mut encoder,
                &frame.texture,
                &self.config,
                path,
            )
        });
        readback_trace.mark("capture-encode");

        if let Some(slot_index) = gpu_timestamp_slot
            && gpu_query_count != 0 {
                self.gpu_profiler
                    .as_ref()
                    .expect("profiler slot allocated without profiler")
                    .resolve_results(&mut encoder, slot_index, gpu_query_count);
            }

        frame_pacer::debug_stall(&self.device, &mut encoder, frame_stats.frame_id);
        let submit_start = Instant::now();
        self.submit_frame(encoder);
        self.frame_pacer.track_submission(&self.queue);
        if let Some(slot_index) = gpu_timestamp_slot
            && let Some(profiler) = self.gpu_profiler.as_mut() {
                profiler.mark_submitted(slot_index, gpu_query_count, gpu_pass_queries,
                    frame_stats.frame_id, frame_stats.config_id);
            }
        frame_stats.submit_ms = submit_start.elapsed().as_secs_f32() * 1000.0;

        if let Some(mut capture) = capture {
            capture.map();
            self.pending_captures.push(capture);
        }

        let present_start = Instant::now();
        self.queue.present(frame);
        frame_stats.present_ms = present_start.elapsed().as_secs_f32() * 1000.0;
        frame_stats.cloud_history_invalidations = self.cloud_history_frame_stats.invalidations;
        frame_stats.cloud_history_camera_invalidations =
            self.cloud_history_frame_stats.camera_invalidations;
        frame_stats.cloud_history_hard_cut_invalidations =
            self.cloud_history_frame_stats.hard_cut_invalidations;
        frame_stats.cloud_history_weather_invalidations =
            self.cloud_history_frame_stats.weather_invalidations;
        frame_stats.cloud_history_external_invalidations =
            self.cloud_history_frame_stats.external_invalidations;
        self.last_render_stats = frame_stats;
        Ok(())
    }
}

#[cfg(test)]
#[path = "render/sky_probe_timing_tests.rs"]
mod sky_probe_timing_tests;
