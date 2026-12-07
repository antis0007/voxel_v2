use glam::{DMat4, DVec2, DVec3, Mat4, Vec3, Vec4};

use crate::mesh::Vertex3;
use crate::render::{ChunkCache, render_distance_settings};
use crate::world::CHUNK_SIZE;
#[cfg(test)]
#[path = "shadow_contract.rs"]
mod contract;
#[cfg(test)]
#[path = "shadow_frame_contract.rs"]
mod frame_contract;
use super::origin::{ABSOLUTE_SLOT, DrawOffsets, DrawTransform, RenderOrigin};
use super::{coverage::ResidentCoverage, horizon::GpuMesh};
static ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
pub fn enabled() -> bool {
    ENABLED.load(std::sync::atomic::Ordering::Relaxed)
}
pub fn set_enabled(value: bool) {
    ENABLED.store(value, std::sync::atomic::Ordering::Relaxed);
}

static UNDERGROUND_FRAMES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
const SEALED_AFTER_FRAMES: u32 = 30;

/// Reports per frame whether the eye is under the surface. Always on after
/// 30 underground frames; any surface frame resets at once.
pub fn note_eye_underground(under: bool) {
    use std::sync::atomic::Ordering::Relaxed;
    if !under {
        UNDERGROUND_FRAMES.store(0, Relaxed);
    } else if UNDERGROUND_FRAMES.load(Relaxed) < SEALED_AFTER_FRAMES {
        UNDERGROUND_FRAMES.fetch_add(1, Relaxed);
    }
}

static WIND_INTERVAL: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(1);

/// Near shadow layers that only sway redraw every Nth frame (1..=4, default 1 = every frame).
pub fn set_wind_shadow_interval(n: u8) {
    WIND_INTERVAL.store(n.clamp(1, 4), std::sync::atomic::Ordering::Relaxed);
}

static LAST_TRACE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// (layers, causes) bits of the most recent shadow frame that drew layers.
pub fn last_trace_bits() -> (u8, u8) {
    let v = LAST_TRACE.load(std::sync::atomic::Ordering::Relaxed);
    ((v & 0xff) as u8, ((v >> 8) & 0xff) as u8)
}

/// Frames kept by the shadow redraw ring (`shadow_stats`).
pub const SHADOW_RING_FRAMES: usize = 120;

struct ShadowRing {
    traces: [ShadowFrameTrace; SHADOW_RING_FRAMES],
    next: usize,
    len: usize,
}

static SHADOW_RING: std::sync::Mutex<ShadowRing> = std::sync::Mutex::new(ShadowRing {
    traces: [ShadowFrameTrace { layers: 0, staged: None, patched: 0, causes: 0, adaptive_held: 0 }; SHADOW_RING_FRAMES],
    next: 0,
    len: 0,
});

fn record_ring(trace: ShadowFrameTrace) {
    let mut ring = SHADOW_RING.lock().unwrap_or_else(|e| e.into_inner());
    let slot = ring.next % SHADOW_RING_FRAMES;
    ring.traces[slot] = trace;
    ring.next = (slot + 1) % SHADOW_RING_FRAMES;
    ring.len = (ring.len + 1).min(SHADOW_RING_FRAMES);
}

/// Sums the last `SHADOW_RING_FRAMES` shadow frames: per-cascade whole, staged and
/// patched draws plus frames per `CAUSE_*` bit. Read-only unless `reset` clears the ring.
pub fn shadow_stats(reset: bool) -> serde_json::Value {
    let mut ring = SHADOW_RING.lock().unwrap_or_else(|e| e.into_inner());
    let mut whole = [0u32; CASCADE_COUNT];
    let mut staged = [0u32; CASCADE_COUNT];
    let mut patched = [0u32; CASCADE_COUNT];
    let mut causes = [0u32; 6];
    let mut drawing = 0u32;
    let mut held_frames = 0u32;
    let mut held_by_cascade = [0u32; CASCADE_COUNT];
    for trace in ring.traces.iter().take(ring.len) {
        if trace.layers != 0 || trace.patched != 0 || trace.staged.is_some() {
            drawing += 1;
        }
        held_frames += u32::from(trace.adaptive_held != 0);
        for (i, count) in held_by_cascade.iter_mut().enumerate() {
            *count += u32::from(trace.adaptive_held >> i & 1);
        }
        for i in 0..CASCADE_COUNT {
            whole[i] += u32::from(trace.layers >> i & 1);
            patched[i] += u32::from(trace.patched >> i & 1);
            staged[i] += u32::from(trace.staged == Some(i as u8));
        }
        for (bit, count) in causes.iter_mut().enumerate() {
            *count += u32::from(trace.causes >> bit & 1);
        }
    }
    let cascades: Vec<serde_json::Value> = (0..CASCADE_COUNT)
        .map(|i| serde_json::json!({"cascade": i, "whole_draws": whole[i], "staged_draws": staged[i], "patched_draws": patched[i],
            "radius_culled_chunks": RADIUS_CULLED_BY_CASCADE[i].load(std::sync::atomic::Ordering::Relaxed),
            "radius_culled_batches": RADIUS_CULLED_BATCHES_BY_CASCADE[i].load(std::sync::atomic::Ordering::Relaxed)}))
        .collect();
    let reply = serde_json::json!({
        "capacity": SHADOW_RING_FRAMES,
        "frames": ring.len,
        "frames_drawing": drawing,
        "whole_draws": whole.iter().sum::<u32>(),
        "staged_draws": staged.iter().sum::<u32>(),
        "patched_draws": patched.iter().sum::<u32>(),
        "cascades": cascades,
        "causes": {"force": causes[0], "mesh": causes[1], "coverage_handoff": causes[2],
            "receivers_uncovered": causes[3], "wind": causes[4], "refit": causes[5]},
        "reset": reset,
        "face_ranges": face_ranges_on(),
        "defer_shadow_pipelines": crate::render::pipeline_cache::defer_shadow_pipelines(),
        "shadow_pipelines": shadow_pipes_state(),
        "cascade_radius_cull": {"on": cascade_radius_cull(),
            "chunks_skipped": RADIUS_CULLED.load(std::sync::atomic::Ordering::Relaxed),
            "batches_skipped": RADIUS_CULLED_BATCHES.load(std::sync::atomic::Ordering::Relaxed)},
        "caster_distance_cap": {"on": caster_distance_cap(),
            "limit_chunks": caster_cap_chunks(2),
            "over_budget": crate::render::frame_pacer::over_budget(),
            "chunks_skipped": CASTER_CAP_SKIPPED.load(std::sync::atomic::Ordering::Relaxed),
            "redraws_deferred": CASTER_CAP_DEFERRED.load(std::sync::atomic::Ordering::Relaxed),
            "limit_changes": CASTER_CAP_LIMIT_CHANGES.load(std::sync::atomic::Ordering::Relaxed)},
        "far_cascade_pacer_throttle": far_throttle_report(),
        "outer_cascade_pacer_stride": outer_stride_report(),
        "far_wind_pacer_skip": far_wind_skip_report(),
        "far_cascade_cadence": far_cascade_cadence_report(),
        "far_cascade_dirty_gate": crate::render::frame_pacer::shadow_far_dirty_gate_report(shadow_far_cascade_dirty_gate()),
        "far_cascade_dirty_gate_beyond_64m": far_dirty_gate_beyond_report(),
        "terrain_max_dist": terrain_max_dist_report(),
        "wind_throttle": wind_throttle_report(),
        "adaptive_cascades": adaptive_cascades_report(),
        "single_cascade_budget": single_cascade_budget_report(),
        // Ring window (last `frames`), not cumulative: share of frames the cap held a layer.
        "adaptive_held_window": {"frames_held": held_frames, "held_by_cascade": held_by_cascade},
        "far_subsurface_cull": {"on": crate::render::streaming::gpu_cull::shadow_far_subsurface_cull(),
            "launch_flag": crate::render::streaming::gpu_cull::shadow_far_subsurface_cull_flag(),
            "live": crate::render::streaming::gpu_cull::shadow_far_subsurface_live(),
            "ranges_wanted": crate::render::streaming::gpu_cull::shadow_far_subsurface_ranges_wanted(),
            "ranges_recorded": crate::render::streaming::gpu_cull::far_subsurface_ranges_recorded(),
            "min_distance_m": crate::render::streaming::gpu_cull::FAR_SUBSURFACE_MIN_M,
            "chunks_skipped": FAR_SUBSURFACE_CULLED_BY_CASCADE.iter()
                .map(|c| c.load(std::sync::atomic::Ordering::Relaxed)).sum::<u64>(),
            "by_cascade": FAR_SUBSURFACE_CULLED_BY_CASCADE.iter()
                .map(|c| c.load(std::sync::atomic::Ordering::Relaxed)).collect::<Vec<_>>(),
            "far_tested": FAR_SUBSURFACE_TESTED_BY_CASCADE.iter()
                .map(|c| c.load(std::sync::atomic::Ordering::Relaxed)).sum::<u64>(),
            "tested_by_cascade": FAR_SUBSURFACE_TESTED_BY_CASCADE.iter()
                .map(|c| c.load(std::sync::atomic::Ordering::Relaxed)).collect::<Vec<_>>(),
            "culled_share": far_subsurface_culled_share(),
            "low_relief_by_cascade": FAR_LOW_RELIEF_CULLED_BY_CASCADE.iter()
                .map(|c| c.load(std::sync::atomic::Ordering::Relaxed)).collect::<Vec<_>>(),
            "below_horizon_by_cascade": FAR_SUBSURFACE_CULLED_BY_CASCADE.iter()
                .zip(&FAR_LOW_RELIEF_CULLED_BY_CASCADE)
                .map(|(a, b)| a.load(std::sync::atomic::Ordering::Relaxed)
                    .saturating_sub(b.load(std::sync::atomic::Ordering::Relaxed)))
                .collect::<Vec<_>>(),
            "shadow_stage": crate::render::frame_pacer::shadow_stage_ab_report(),
            "ab_view_64": crate::render::streaming::gpu_cull::far_subsurface_view64_report()},
        "far_footprint_cull": footprint_cull_report(),
        "far_refit_deadband": far_refit_deadband_report(),
        "shadow_tris_drawn": SHADOW_TRIS_DRAWN.load(std::sync::atomic::Ordering::Relaxed),
        "shadow_tris_skipped": SHADOW_TRIS_SKIPPED.load(std::sync::atomic::Ordering::Relaxed),
        "mesh_patch": {"on": mesh_patch_on(),
            "queued_layers": MESH_PATCH_QUEUED.load(std::sync::atomic::Ordering::Relaxed),
            "area_fallbacks": MESH_PATCH_AREA_FALLBACKS.load(std::sync::atomic::Ordering::Relaxed)},
    });
    if reset {
        ring.next = 0;
        ring.len = 0;
        MESH_PATCH_QUEUED.store(0, std::sync::atomic::Ordering::Relaxed);
        MESH_PATCH_AREA_FALLBACKS.store(0, std::sync::atomic::Ordering::Relaxed);
        SHADOW_TRIS_DRAWN.store(0, std::sync::atomic::Ordering::Relaxed);
        SHADOW_TRIS_SKIPPED.store(0, std::sync::atomic::Ordering::Relaxed);
        RADIUS_CULLED.store(0, std::sync::atomic::Ordering::Relaxed);
        RADIUS_CULLED_BATCHES.store(0, std::sync::atomic::Ordering::Relaxed);
        CASTER_CAP_SKIPPED.store(0, std::sync::atomic::Ordering::Relaxed);
        CASTER_CAP_DEFERRED.store(0, std::sync::atomic::Ordering::Relaxed);
        FAR_THROTTLE_DEFERRED.store(0, std::sync::atomic::Ordering::Relaxed);
        FAR_THROTTLE_FORCED_BYPASS.store(0, std::sync::atomic::Ordering::Relaxed);
        for c in &FAR_THROTTLE_DEFERRED_BY_CASCADE {
            c.store(0, std::sync::atomic::Ordering::Relaxed);
        }
        for c in &FAR_THROTTLE_DEFERRED_BY_CAUSE {
            c.store(0, std::sync::atomic::Ordering::Relaxed);
        }
        FAR_THROTTLE_ACTIVE_FRAMES.store(0, std::sync::atomic::Ordering::Relaxed);
        crate::render::frame_pacer::reset_far_shadow_throttle_ab();
        CASTER_CAP_LIMIT_CHANGES.store(0, std::sync::atomic::Ordering::Relaxed);
        TERRAIN_MAX_DIST_SKIPPED.store(0, std::sync::atomic::Ordering::Relaxed);
        TERRAIN_MAX_DIST_KEPT.store(0, std::sync::atomic::Ordering::Relaxed);
        FOOTPRINT_ARMED_PASSES.store(0, std::sync::atomic::Ordering::Relaxed);
        for c in &FOOTPRINT_CULLED_BY_CASCADE {
            c.store(0, std::sync::atomic::Ordering::Relaxed);
        }
        TERRAIN_MAX_DIST_PAGES_SKIPPED.store(0, std::sync::atomic::Ordering::Relaxed);
        SINGLE_BUDGET_HELD.store(0, std::sync::atomic::Ordering::Relaxed);
        SINGLE_BUDGET_FRAMES_HELD.store(0, std::sync::atomic::Ordering::Relaxed);
        SINGLE_BUDGET_FORCED_BYPASS.store(0, std::sync::atomic::Ordering::Relaxed);
        MULTI_LAYER_FRAMES.store(0, std::sync::atomic::Ordering::Relaxed);
        crate::render::frame_pacer::reset_shadow_stage_ab();
        crate::render::streaming::gpu_cull::reset_far_subsurface_view64();
        for counter in RADIUS_CULLED_BY_CASCADE.iter().chain(&RADIUS_CULLED_BATCHES_BY_CASCADE)
            .chain(&TERRAIN_MAX_DIST_SKIPPED_BY_CASCADE).chain(&TERRAIN_MAX_DIST_PAGES_SKIPPED_BY_CASCADE)
            .chain(&FAR_SUBSURFACE_CULLED_BY_CASCADE).chain(&FAR_SUBSURFACE_TESTED_BY_CASCADE)
            .chain(&FAR_LOW_RELIEF_CULLED_BY_CASCADE)
        {
            counter.store(0, std::sync::atomic::Ordering::Relaxed);
        }
    }
    reply
}

/// Terrain triangles drawn / skipped by the direct shadow loop for lod-0 chunks
/// while `VOXEL_SHADOW_FACE_RANGES=1`. Both stay 0 when the switch is off.
static SHADOW_TRIS_DRAWN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static SHADOW_TRIS_SKIPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// `shadow_mesh_patch` layers queued as scissored patches, and those whose
/// rectangle exceeded `MESH_PATCH_MAX_AREA` and redrew whole instead.
static MESH_PATCH_QUEUED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static MESH_PATCH_AREA_FALLBACKS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// `VOXEL_SHADOW_FACE_RANGES=1`: skip face groups pointing away from the light
/// in the direct shadow loop. Default off (full draws).
fn face_ranges_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::dev_switches::is("VOXEL_SHADOW_FACE_RANGES", "1"))
}

static DRAWN_FRAMES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static DRAWN_LAYERS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Cumulative (shadow frames that drew layers, layers drawn in them); layers/frames is the redraw rate.
pub fn drawn_totals() -> (u32, u32) {
    (DRAWN_FRAMES.load(std::sync::atomic::Ordering::Relaxed), DRAWN_LAYERS.load(std::sync::atomic::Ordering::Relaxed))
}

static RADIUS_CULL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static RADIUS_CULLED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Horizon parent batches skipped by the same opt-in cull (cascades 1 and up).
static RADIUS_CULLED_BATCHES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Per-cascade split of the two counters above (cascade 0 always stays 0).
static RADIUS_CULLED_BY_CASCADE: [std::sync::atomic::AtomicU64; CASCADE_COUNT] =
    [const { std::sync::atomic::AtomicU64::new(0) }; CASCADE_COUNT];
static RADIUS_CULLED_BATCHES_BY_CASCADE: [std::sync::atomic::AtomicU64; CASCADE_COUNT] =
    [const { std::sync::atomic::AtomicU64::new(0) }; CASCADE_COUNT];
/// Chunks skipped per cascade by `--shadow-far-subsurface-cull` (cascade 0 stays 0).
static FAR_SUBSURFACE_CULLED_BY_CASCADE: [std::sync::atomic::AtomicU64; CASCADE_COUNT] =
    [const { std::sync::atomic::AtomicU64::new(0) }; CASCADE_COUNT];
/// Chunks beyond `FAR_SUBSURFACE_MIN_M` tested per cascade by that switch
/// (culled or kept), the denominator for the culled share.
static FAR_SUBSURFACE_TESTED_BY_CASCADE: [std::sync::atomic::AtomicU64; CASCADE_COUNT] =
    [const { std::sync::atomic::AtomicU64::new(0) }; CASCADE_COUNT];
/// Subset of `FAR_SUBSURFACE_CULLED_BY_CASCADE` culled for low relief; the
/// rest were culled for sitting below their column's surface chunk.
static FAR_LOW_RELIEF_CULLED_BY_CASCADE: [std::sync::atomic::AtomicU64; CASCADE_COUNT] =
    [const { std::sync::atomic::AtomicU64::new(0) }; CASCADE_COUNT];
/// Terrain caster chunks skipped per cascade by `--pacer-far-shadow-footprint-cull`
/// (cascade 0 stays 0), and layer passes where the cull was armed.
static FOOTPRINT_CULLED_BY_CASCADE: [std::sync::atomic::AtomicU64; CASCADE_COUNT] =
    [const { std::sync::atomic::AtomicU64::new(0) }; CASCADE_COUNT];
static FOOTPRINT_ARMED_PASSES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Casters nearer than this (metres, xz from the camera) are never footprint-culled.
const FOOTPRINT_CULL_BEYOND_M: f32 = 64.0;
/// Casters whose light-space diameter is under this many shadow texels may be culled.
const FOOTPRINT_CULL_MIN_TEXELS: f32 = 4.0;

/// Footprint test for one caster: true when it lies beyond 64 m (xz) and its
/// diameter covers fewer than 4 texels of a `map_size` map at `per_m` NDC/m.
fn footprint_cull_hit(dist_sq_m: f32, radius_m: f32, per_m: f32, map_size: f32) -> bool {
    let texels = 2.0 * radius_m * per_m * map_size * 0.5;
    dist_sq_m > FOOTPRINT_CULL_BEYOND_M * FOOTPRINT_CULL_BEYOND_M && texels < FOOTPRINT_CULL_MIN_TEXELS
}

fn footprint_cull_report() -> serde_json::Value {
    let by: Vec<u64> = FOOTPRINT_CULLED_BY_CASCADE.iter()
        .map(|c| c.load(std::sync::atomic::Ordering::Relaxed)).collect();
    // Boundary self-test: 63 m kept, 65 m with a tiny footprint culled, 65 m wide kept.
    let check = !footprint_cull_hit(63.0 * 63.0, 0.1, 1.0 / 512.0, 2048.0)
        && footprint_cull_hit(65.0 * 65.0, 0.1, 1.0 / 512.0, 2048.0)
        && !footprint_cull_hit(65.0 * 65.0, 14.0, 1.0 / 512.0, 2048.0);
    serde_json::json!({"enabled": crate::render::frame_pacer::far_shadow_footprint_cull_flag(),
        "backpressure": crate::render::frame_pacer::backpressure_active(),
        "beyond_m": FOOTPRINT_CULL_BEYOND_M, "min_texels": FOOTPRINT_CULL_MIN_TEXELS,
        "armed_passes": FOOTPRINT_ARMED_PASSES.load(std::sync::atomic::Ordering::Relaxed),
        "culled_draws": by.iter().sum::<u64>(), "by_cascade": by, "boundary_check": check})
}

/// Layers whose far split is beyond this many metres (times world scale) may
/// use `--pacer-far-shadow-refit-deadband`; cascade 0 never does.
const FAR_DEADBAND_MIN_M: f32 = 64.0;
/// Deadband: slice shift (voxels) and frames a held refit must exceed.
const FAR_DEADBAND_VOXELS: f64 = 2.0;
const FAR_DEADBAND_MIN_FRAMES: u64 = 2;
/// A held layer always refits after this many frames, bounding staleness
/// (sun drift moves no slice center).
const FAR_DEADBAND_MAX_HOLD_FRAMES: u64 = 60;
static FAR_DEADBAND_HELD_REFIT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static FAR_DEADBAND_HELD_UNCOVERED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// True when a far layer's refit/uncovered redraw should wait: inside the hold
/// cap and either the slice moved at most 2 voxels or under 2 frames passed.
fn far_refit_deadband_hold(shift_m: f64, voxel_m: f64, frames_since: u64) -> bool {
    frames_since < FAR_DEADBAND_MAX_HOLD_FRAMES
        && (shift_m <= FAR_DEADBAND_VOXELS * voxel_m || frames_since < FAR_DEADBAND_MIN_FRAMES)
}

fn far_refit_deadband_report() -> serde_json::Value {
    // Self-test: small shift held, big shift after 2 frames released,
    // big shift on the next frame held, hold cap releases.
    let check = far_refit_deadband_hold(1.5, 1.0, 5)
        && !far_refit_deadband_hold(2.5, 1.0, 2)
        && far_refit_deadband_hold(2.5, 1.0, 1)
        && !far_refit_deadband_hold(0.0, 1.0, FAR_DEADBAND_MAX_HOLD_FRAMES);
    serde_json::json!({"enabled": crate::render::frame_pacer::far_shadow_refit_deadband_enabled(),
        "active": crate::render::frame_pacer::far_shadow_refit_deadband_active(),
        "beyond_m": FAR_DEADBAND_MIN_M, "voxels": FAR_DEADBAND_VOXELS,
        "min_frames": FAR_DEADBAND_MIN_FRAMES, "max_hold_frames": FAR_DEADBAND_MAX_HOLD_FRAMES,
        "held_refit": FAR_DEADBAND_HELD_REFIT.load(std::sync::atomic::Ordering::Relaxed),
        "held_uncovered": FAR_DEADBAND_HELD_UNCOVERED.load(std::sync::atomic::Ordering::Relaxed),
        "check": check})
}

/// Culled / tested far-ring chunks since the last reset; 0.0 when none were tested.
fn far_subsurface_culled_share() -> f64 {
    let sum = |counters: &[std::sync::atomic::AtomicU64; CASCADE_COUNT]| {
        counters.iter().map(|c| c.load(std::sync::atomic::Ordering::Relaxed)).sum::<u64>()
    };
    let tested = sum(&FAR_SUBSURFACE_TESTED_BY_CASCADE);
    if tested == 0 { 0.0 } else { sum(&FAR_SUBSURFACE_CULLED_BY_CASCADE) as f64 / tested as f64 }
}

/// `--shadow-cascade-radius-cull` (default off): cascades 1 and up skip chunks
/// whose light-space disc distance exceeds the cascade's fitted radius plus
/// the chunk bounding radius. Cascade 0 keeps the old lists.
///
/// (Below: live override of `--shadow-far-subsurface-cull`; `None` = launch flag.)
pub fn set_far_subsurface_cull_live(on: Option<bool>) {
    crate::render::streaming::gpu_cull::set_shadow_far_subsurface_live(on);
}

/// (launch flag, effective state) of `--shadow-far-subsurface-cull`.
pub fn far_subsurface_cull_state() -> (bool, bool) {
    (
        crate::render::streaming::gpu_cull::shadow_far_subsurface_cull_flag(),
        crate::render::streaming::gpu_cull::shadow_far_subsurface_cull(),
    )
}

/// `--shadow-cascade-radius-cull` (default off): cascades 1 and up skip chunks
/// whose light-space disc distance exceeds the cascade's fitted radius plus
/// the chunk bounding radius. Cascade 0 keeps the old lists.
pub fn set_cascade_radius_cull(on: bool) {
    RADIUS_CULL.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub fn cascade_radius_cull() -> bool {
    RADIUS_CULL.load(std::sync::atomic::Ordering::Relaxed)
}

/// Cumulative (chunks, parent batches) skipped by the opt-in cascade radius
/// cull since start or the last `shadow_stats` reset; frame-timing readout.
pub fn cascade_radius_culled_totals() -> (u64, u64) {
    (
        RADIUS_CULLED.load(std::sync::atomic::Ordering::Relaxed),
        RADIUS_CULLED_BATCHES.load(std::sync::atomic::Ordering::Relaxed),
    )
}

static CASTER_CAP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Far-cascade chunks skipped by the opt-in caster distance cap.
static CASTER_CAP_SKIPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Far-layer redraws deferred to an even frame by `far_shadow_cascade_pacer_throttle`.
static FAR_THROTTLE_DEFERRED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Per-layer split of `FAR_THROTTLE_DEFERRED`, so a view-64 A/B shows which far layer it trims.
static FAR_THROTTLE_DEFERRED_BY_CASCADE: [std::sync::atomic::AtomicU64; CASCADE_COUNT] =
    [const { std::sync::atomic::AtomicU64::new(0) }; CASCADE_COUNT];
/// Far layers that drew on a held (odd) frame because `CAUSE_FORCE` was set.
static FAR_THROTTLE_FORCED_BYPASS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Deferred far-layer redraws split by pending cause bit (force, mesh,
/// coverage, uncovered, wind, refit); a layer with several causes counts in each.
static FAR_THROTTLE_DEFERRED_BY_CAUSE: [std::sync::atomic::AtomicU64; 6] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 6];
/// Shadow frames on which the throttle was active (switch on, pressured, view 64).
static FAR_THROTTLE_ACTIVE_FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn far_throttle_count(bits: u8, layer_causes: &[u8]) {
    for (i, c) in FAR_THROTTLE_DEFERRED_BY_CASCADE.iter().enumerate().take(8) {
        if bits & (1 << i) != 0 {
            c.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let causes = layer_causes.get(i).copied().unwrap_or(0);
            for (b, slot) in FAR_THROTTLE_DEFERRED_BY_CAUSE.iter().enumerate() {
                if causes & (1 << b) != 0 {
                    slot.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
            }
        }
    }
    FAR_THROTTLE_DEFERRED.fetch_add(u64::from(bits.count_ones()), std::sync::atomic::Ordering::Relaxed);
}

fn far_throttle_report() -> serde_json::Value {
    let (over_budget, at_view_64) = crate::render::frame_pacer::gpu_pressure_at_view_64();
    let by_cause: [u64; 6] =
        std::array::from_fn(|b| FAR_THROTTLE_DEFERRED_BY_CAUSE.get(b)
            .map_or(0, |c| c.load(std::sync::atomic::Ordering::Relaxed)));
    serde_json::json!({"active": crate::render::frame_pacer::far_shadow_cascade_throttle_active(),
        "enabled": crate::render::frame_pacer::far_shadow_cascade_throttle_enabled(),
        "over_budget": over_budget, "at_view_64": at_view_64,
        "redraws_deferred": FAR_THROTTLE_DEFERRED.load(std::sync::atomic::Ordering::Relaxed),
        "deferred_by_layer": FAR_THROTTLE_DEFERRED_BY_CASCADE.iter()
            .map(|c| c.load(std::sync::atomic::Ordering::Relaxed)).collect::<Vec<_>>(),
        "forced_bypass": FAR_THROTTLE_FORCED_BYPASS.load(std::sync::atomic::Ordering::Relaxed),
        "active_frames": FAR_THROTTLE_ACTIVE_FRAMES.load(std::sync::atomic::Ordering::Relaxed),
        "deferred_by_cause": {"force": by_cause[0], "mesh": by_cause[1], "coverage_handoff": by_cause[2],
            "receivers_uncovered": by_cause[3], "wind": by_cause[4], "refit": by_cause[5]},
        "pressured_ab_view_64": crate::render::frame_pacer::far_shadow_throttle_ab_view_64()})
}

/// Far layers (>= 2) of `bits` held this frame by the pacer throttle: odd
/// frames only, and never a layer with `CAUSE_FORCE`. Near layers never wait.
fn far_throttle_hold(bits: u8, layer_causes: &[u8], frame_index: u64) -> u8 {
    if frame_index % 2 == 0 {
        return 0;
    }
    (2..CASCADE_COUNT.min(8))
        .filter(|&i| bits & (1 << i) != 0)
        .filter(|&i| layer_causes.get(i).is_none_or(|c| c & CAUSE_FORCE == 0))
        .fold(0u8, |held, i| held | (1 << i))
}

/// Outer-layer redraws held by `--pacer-outer-shadow-stride`.
static OUTER_STRIDE_DEFERRED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Outer layers that drew on a held frame because `CAUSE_FORCE` was set.
static OUTER_STRIDE_FORCED_BYPASS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Shadow frames on which the stride was active (flag on, pressured, view 64).
static OUTER_STRIDE_ACTIVE_FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Receiver near edge (metres) from which a layer counts as outer for the stride.
const OUTER_STRIDE_BEYOND_M: f32 = 64.0;

/// Layers of `bits` whose receiver range starts at 64 m or more, held this
/// frame by the outer stride: frames off the stride only, never `CAUSE_FORCE`.
/// Returns `(held, forced_bypass)`. Layers covering ground within 64 m never wait.
fn outer_stride_hold(bits: u8, layer_causes: &[u8], frame_index: u64, stride: u64) -> (u8, u8) {
    if stride < 2 || frame_index % stride == 0 {
        return (0, 0);
    }
    let outer = (1..CASCADE_COUNT.min(8))
        .filter(|&i| bits & (1 << i) != 0 && layer_near_edge_m(i) >= OUTER_STRIDE_BEYOND_M)
        .fold(0u8, |acc, i| acc | (1 << i));
    let forced = (0..CASCADE_COUNT.min(8))
        .filter(|&i| outer & (1 << i) != 0 && layer_causes.get(i).is_some_and(|c| c & CAUSE_FORCE != 0))
        .fold(0u8, |acc, i| acc | (1 << i));
    (outer & !forced, forced)
}

/// Wind-only layer redraws skipped by `--pacer-skip-far-shadow-wind`.
static FAR_WIND_SKIPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Wind updates seen while that skip was active.
static FAR_WIND_SKIP_ACTIVE_FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// A layer whose receiver range ends beyond this (metres) counts as far.
const FAR_WIND_SKIP_BEYOND_M: f32 = 64.0;
/// Consecutive skips after which a far layer redraws anyway, so sustained
/// backpressure never freezes its sway shadows indefinitely.
const FAR_WIND_MAX_CONSECUTIVE_SKIPS: u8 = 8;
/// Per near-layer run of consecutive far-wind skips (reset on any redraw).
static FAR_WIND_SKIP_STREAK: [std::sync::atomic::AtomicU8; 2] =
    [std::sync::atomic::AtomicU8::new(0), std::sync::atomic::AtomicU8::new(0)];
/// Redraws forced because a layer hit `FAR_WIND_MAX_CONSECUTIVE_SKIPS`.
static FAR_WIND_FORCED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// True when this sway redraw of layer `i` should be skipped; bounds the run.
fn far_wind_skip_take(i: usize) -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    let Some(streak) = FAR_WIND_SKIP_STREAK.get(i) else { return false };
    if streak.load(Relaxed) >= FAR_WIND_MAX_CONSECUTIVE_SKIPS {
        streak.store(0, Relaxed);
        FAR_WIND_FORCED.fetch_add(1, Relaxed);
        return false;
    }
    streak.fetch_add(1, Relaxed);
    true
}

fn far_wind_skip_reset(i: usize) {
    if let Some(streak) = FAR_WIND_SKIP_STREAK.get(i) {
        streak.store(0, std::sync::atomic::Ordering::Relaxed);
    }
}

fn far_wind_skip_report() -> serde_json::Value {
    serde_json::json!({"enabled": crate::render::frame_pacer::pacer_skip_far_shadow_wind_flag(),
        "active": crate::render::frame_pacer::pacer_skip_far_shadow_wind_active(),
        "beyond_m": FAR_WIND_SKIP_BEYOND_M,
        "max_consecutive": FAR_WIND_MAX_CONSECUTIVE_SKIPS,
        "forced": FAR_WIND_FORCED.load(std::sync::atomic::Ordering::Relaxed),
        "skipped": FAR_WIND_SKIPPED.load(std::sync::atomic::Ordering::Relaxed),
        "active_frames": FAR_WIND_SKIP_ACTIVE_FRAMES.load(std::sync::atomic::Ordering::Relaxed)})
}

fn outer_stride_report() -> serde_json::Value {
    let (over_budget, at_view_64) = crate::render::frame_pacer::gpu_pressure_at_view_64();
    serde_json::json!({"stride_setting": crate::render::frame_pacer::pacer_outer_shadow_stride_setting(),
        "active_stride": crate::render::frame_pacer::pacer_outer_shadow_stride_active(),
        "beyond_m": OUTER_STRIDE_BEYOND_M, "over_budget": over_budget, "at_view_64": at_view_64,
        "redraws_deferred": OUTER_STRIDE_DEFERRED.load(std::sync::atomic::Ordering::Relaxed),
        "forced_bypass": OUTER_STRIDE_FORCED_BYPASS.load(std::sync::atomic::Ordering::Relaxed),
        "active_frames": OUTER_STRIDE_ACTIVE_FRAMES.load(std::sync::atomic::Ordering::Relaxed)})
}

/// Far-cascade refit/wind-only redraws deferred one frame by the same opt-in.
static CASTER_CAP_DEFERRED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Far-layer requeues after the pacer switched the cap between 32 and 24 chunks.
static CASTER_CAP_LIMIT_CHANGES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Caster distance limit for cascades 2 and up, in chunks (Chebyshev, xz).
const CASTER_CAP_CHUNKS: i32 = 32;
/// Tighter limit while the frame pacer reports sustained over-budget frames.
const CASTER_CAP_TIGHT_CHUNKS: i32 = 24;

/// `--shadow-caster-distance-cap` (default off): cascades 2 and up skip caster
/// chunks beyond 32 chunks (24 while over budget) of the render origin, and
/// far layers pending only for wind/refit redraw every other frame.
pub fn set_caster_distance_cap(on: bool) {
    CASTER_CAP.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub fn caster_distance_cap() -> bool {
    CASTER_CAP.load(std::sync::atomic::Ordering::Relaxed)
}

/// (active limit in chunks or 0, chunks skipped, redraws deferred) for the perf panel.
pub fn caster_cap_totals() -> (i32, u64, u64) {
    (
        caster_cap_chunks(2).unwrap_or(0),
        CASTER_CAP_SKIPPED.load(std::sync::atomic::Ordering::Relaxed),
        CASTER_CAP_DEFERRED.load(std::sync::atomic::Ordering::Relaxed),
    )
}

/// `--shadow-terrain-max-dist=M` radius in metres (0 = uncapped, the default).
static TERRAIN_MAX_DIST_M: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Terrain caster chunks skipped by that radius since start or the last stats reset.
static TERRAIN_MAX_DIST_SKIPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Terrain caster chunks inside the radius on layers where it applied, so the
/// report can give the share of tested chunks the cutoff removed.
static TERRAIN_MAX_DIST_KEPT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Per-layer split of the chunk and page-batch skips, so a view-64 A/B shows which layer it trims.
static TERRAIN_MAX_DIST_SKIPPED_BY_CASCADE: [std::sync::atomic::AtomicU64; CASCADE_COUNT] =
    [const { std::sync::atomic::AtomicU64::new(0) }; CASCADE_COUNT];
static TERRAIN_MAX_DIST_PAGES_SKIPPED_BY_CASCADE: [std::sync::atomic::AtomicU64; CASCADE_COUNT] =
    [const { std::sync::atomic::AtomicU64::new(0) }; CASCADE_COUNT];

/// Startup flag: every shadow layer skips terrain caster chunks whose centre is
/// farther than `m` metres (xz) from the render origin. Main passes are untouched.
pub fn set_terrain_max_dist_m(m: u32) {
    TERRAIN_MAX_DIST_M.store(m, std::sync::atomic::Ordering::Relaxed);
}

pub fn terrain_max_dist_m() -> u32 {
    TERRAIN_MAX_DIST_M.load(std::sync::atomic::Ordering::Relaxed)
}

/// `--shadow-terrain-max-dist-from-layer=N`: first shadow layer the cutoff applies
/// to (0 = every layer, the default), so near cascades keep full casters.
static TERRAIN_MAX_DIST_FROM_LAYER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn set_terrain_max_dist_from_layer(layer: u32) {
    TERRAIN_MAX_DIST_FROM_LAYER.store(layer.min(15), std::sync::atomic::Ordering::Relaxed);
}

pub fn terrain_max_dist_from_layer() -> u32 {
    TERRAIN_MAX_DIST_FROM_LAYER.load(std::sync::atomic::Ordering::Relaxed)
}

/// `--shadow-terrain-max-dist-pages`: the cutoff also drops parent (far) page
/// batches whose box lies wholly beyond it (default off = pages untouched).
static TERRAIN_MAX_DIST_PAGES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Parent page batches skipped by the cutoff since start or the last stats reset.
static TERRAIN_MAX_DIST_PAGES_SKIPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn set_terrain_max_dist_pages(on: bool) {
    TERRAIN_MAX_DIST_PAGES.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub fn terrain_max_dist_pages() -> bool {
    TERRAIN_MAX_DIST_PAGES.load(std::sync::atomic::Ordering::Relaxed)
}

/// Squared cutoff radius for `cascade`, or None when the cutoff does not apply.
fn terrain_max_dist_sq_for(cascade: usize) -> Option<f32> {
    match terrain_max_dist_m() {
        0 => None,
        _ if (cascade as u32) < terrain_max_dist_from_layer() => None,
        m => Some((m as f32) * (m as f32)),
    }
}

/// Cutoff readout for shadow stats and render telemetry.
/// Share of distance-tested terrain caster chunks the cutoff removed; null before any test.
fn terrain_max_dist_skip_fraction() -> Option<f64> {
    let skipped = TERRAIN_MAX_DIST_SKIPPED.load(std::sync::atomic::Ordering::Relaxed);
    let tested = skipped + TERRAIN_MAX_DIST_KEPT.load(std::sync::atomic::Ordering::Relaxed);
    (tested != 0).then(|| (skipped as f64 / tested as f64 * 1000.0).round() / 1000.0)
}

pub fn terrain_max_dist_report() -> serde_json::Value {
    serde_json::json!({"max_dist_m": terrain_max_dist_m(),
        "from_layer": terrain_max_dist_from_layer(),
        "on": terrain_max_dist_m() != 0,
        "pages_on": terrain_max_dist_pages(),
        "page_batches_skipped": TERRAIN_MAX_DIST_PAGES_SKIPPED.load(std::sync::atomic::Ordering::Relaxed),
        "chunks_skipped": TERRAIN_MAX_DIST_SKIPPED.load(std::sync::atomic::Ordering::Relaxed),
        "chunks_kept": TERRAIN_MAX_DIST_KEPT.load(std::sync::atomic::Ordering::Relaxed),
        "skip_fraction": terrain_max_dist_skip_fraction(),
        "chunks_skipped_by_layer": TERRAIN_MAX_DIST_SKIPPED_BY_CASCADE.iter()
            .map(|c| c.load(std::sync::atomic::Ordering::Relaxed)).collect::<Vec<_>>(),
        "page_batches_skipped_by_layer": TERRAIN_MAX_DIST_PAGES_SKIPPED_BY_CASCADE.iter()
            .map(|c| c.load(std::sync::atomic::Ordering::Relaxed)).collect::<Vec<_>>(),
        "gpu_ab": crate::render::frame_pacer::shadow_stage_ab_report()})
}

static FAR_CADENCE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(1);
/// Farthest-cascade redraws skipped by the opt-in cadence (cumulative).
static FAR_CASCADE_SKIPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// `FAR_CASCADE_SKIPPED` when the latest `terrain_cost_split` run started.
static FAR_CASCADE_SKIPPED_RUN_START: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Camera travel that always lets the farthest layer redraw, metres.
const FAR_CADENCE_MOVE_M: f64 = 8.0;
/// Sun direction dot below which the farthest layer always redraws.
const FAR_CADENCE_SUN_DOT: f32 = 0.99995;

/// `--shadow-far-cascade-cadence=N` (default 1 = every frame, 1..=8): the
/// farthest layer, pending only for wind/refit, redraws every Nth frame while
/// the camera stays within 8 m and the sun within dot 0.99995 of its last draw.
pub fn set_far_cascade_cadence(n: u8) {
    FAR_CADENCE.store(n.clamp(1, 8), std::sync::atomic::Ordering::Relaxed);
}

pub fn far_cascade_cadence() -> u8 {
    FAR_CADENCE.load(std::sync::atomic::Ordering::Relaxed).clamp(1, 8)
}

pub fn far_cascade_skipped() -> u64 {
    FAR_CASCADE_SKIPPED.load(std::sync::atomic::Ordering::Relaxed)
}

/// Snapshot the skip counter at the start of a `terrain_cost_split` run.
pub fn mark_far_cascade_run_start() {
    FAR_CASCADE_SKIPPED_RUN_START.store(far_cascade_skipped(), std::sync::atomic::Ordering::Relaxed);
}

/// Cadence report: skips since start and since the latest cost-split run began.
pub fn far_cascade_cadence_report() -> serde_json::Value {
    let total = far_cascade_skipped();
    let start = FAR_CASCADE_SKIPPED_RUN_START.load(std::sync::atomic::Ordering::Relaxed);
    serde_json::json!({"cadence": far_cascade_cadence(), "skipped": total,
        "skipped_since_run_start": total.saturating_sub(start),
        "move_m": FAR_CADENCE_MOVE_M, "sun_dot": FAR_CADENCE_SUN_DOT})
}

static SHADOW_FAR_CASCADE_DIRTY_GATE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Camera travel since a layer's last draw that always lets it redraw, metres.
const DIRTY_GATE_MOVE_M: f64 = 2.0;
/// cos(0.001 rad): sun direction dot below which a layer always redraws.
const DIRTY_GATE_SUN_DOT: f32 = 0.9999995;

/// `--shadow-far-cascade-dirty-gate` (default off): cascades 1 and up, pending
/// only for a refit, keep their stored map while the sun moved under 0.001 rad
/// and the camera under 2 m since that layer's last draw. Mesh edits in the
/// layer's volume, coverage handoffs, uncovered receivers and wind still redraw.
/// Cascade 0 is never held.
pub fn set_shadow_far_cascade_dirty_gate(on: bool) {
    SHADOW_FAR_CASCADE_DIRTY_GATE.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub fn shadow_far_cascade_dirty_gate() -> bool {
    SHADOW_FAR_CASCADE_DIRTY_GATE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Near edge, metres, a held layer must start at under the beyond-64 m option.
const DIRTY_GATE_BEYOND_M: f32 = 64.0;
static SHADOW_FAR_DIRTY_GATE_BEYOND_64: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Last receiver near edge per layer, metres (f32 bits), written each shadow update.
static LAYER_NEAR_EDGE_M: [std::sync::atomic::AtomicU32; 8] = [const { std::sync::atomic::AtomicU32::new(0) }; 8];

/// `--shadow-far-cascade-dirty-gate-beyond-64m` (default off): the dirty gate
/// only holds layers whose receiver range starts at 64 m or more, so every
/// layer covering ground inside 64 m stays live.
pub fn set_shadow_far_dirty_gate_beyond_64m(on: bool) {
    SHADOW_FAR_DIRTY_GATE_BEYOND_64.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub fn shadow_far_dirty_gate_beyond_64m() -> bool {
    SHADOW_FAR_DIRTY_GATE_BEYOND_64.load(std::sync::atomic::Ordering::Relaxed)
}

fn layer_near_edge_m(i: usize) -> f32 {
    LAYER_NEAR_EDGE_M.get(i).map_or(0.0, |s| f32::from_bits(s.load(std::sync::atomic::Ordering::Relaxed)))
}

/// Beyond-64 m option state plus each layer's near edge and whether the gate may hold it.
fn far_dirty_gate_beyond_report() -> serde_json::Value {
    let on = SHADOW_FAR_DIRTY_GATE_BEYOND_64.load(std::sync::atomic::Ordering::Relaxed);
    let edges: Vec<f64> = (0..CASCADE_COUNT).map(|i| (f64::from(layer_near_edge_m(i)) * 10.0).round() / 10.0).collect();
    let holdable: Vec<bool> = (0..CASCADE_COUNT)
        .map(|i| i >= 1 && (!on || layer_near_edge_m(i) >= DIRTY_GATE_BEYOND_M)).collect();
    serde_json::json!({"on": on, "min_near_m": DIRTY_GATE_BEYOND_M, "near_edge_m": edges, "holdable": holdable})
}

/// Active caster limit in chunks for `cascade`, or None when uncapped.
fn caster_cap_chunks(cascade: usize) -> Option<i32> {
    (cascade >= 2 && caster_distance_cap()).then(|| {
        if super::frame_pacer::over_budget() { CASTER_CAP_TIGHT_CHUNKS } else { CASTER_CAP_CHUNKS }
    })
}

/// Shadow-frame cadence for wind and outer-layer mesh redraws while
/// `--shadow-wind-throttle` is on and the smoothed GPU frame is over budget.
const WIND_THROTTLE_CADENCE: u64 = 4;
static WIND_THROTTLE_WIND_DEFERRED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static WIND_THROTTLE_MESH_DEFERRED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Frames a refit-only outer redraw may wait under `--adaptive-shadow-cascades`.
const ADAPTIVE_REFIT_MAX_DEFER: u8 = 4;
static ADAPTIVE_REFIT_DEFERRED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static ADAPTIVE_LAYERS_CAPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Whole layers held for a later frame by `--shadow-single-cascade-budget`.
static SINGLE_BUDGET_HELD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Frames on which `--shadow-single-cascade-budget` held at least one layer.
static SINGLE_BUDGET_FRAMES_HELD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Frames on which a force-caused redraw drew several whole layers despite the budget.
static SINGLE_BUDGET_FORCED_BYPASS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Frames (budget on or off) that drew more than one whole layer: the A/B count
/// the budget is meant to drive to the forced-bypass count.
static MULTI_LAYER_FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Budget on: outer layers sent to the staged path instead of a whole redraw.
static SINGLE_BUDGET_STAGED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Budget on: cascade-1 whole redraws postponed because another layer drew that frame.
static SINGLE_BUDGET_NEAR_WAITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Budget on: held outer layers (mesh/coverage only) that lost urgency and wait for the staged path.
static SINGLE_BUDGET_DEMOTED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Tune `shadow_single_cascade_budget`: session override of `--shadow-single-cascade-budget`.
pub(crate) fn set_single_cascade_budget_live(on: Option<bool>) {
    super::frame_pacer::set_shadow_single_cascade_budget_live(on);
}

pub(crate) fn single_cascade_budget_report() -> serde_json::Value {
    use std::sync::atomic::Ordering::Relaxed;
    serde_json::json!({"on": super::frame_pacer::shadow_single_cascade_budget(),
        "live_override": super::frame_pacer::shadow_single_cascade_budget_overridden(),
        "layers_held": SINGLE_BUDGET_HELD.load(Relaxed),
        "frames_held": SINGLE_BUDGET_FRAMES_HELD.load(Relaxed),
        "forced_bypass": SINGLE_BUDGET_FORCED_BYPASS.load(Relaxed),
        "multi_layer_frames": MULTI_LAYER_FRAMES.load(Relaxed),
        "outer_staged": SINGLE_BUDGET_STAGED.load(Relaxed),
        "near_waits": SINGLE_BUDGET_NEAR_WAITS.load(Relaxed),
        "outer_demoted": SINGLE_BUDGET_DEMOTED.load(Relaxed),
        "aged_released": SINGLE_BUDGET_AGED.load(Relaxed),
        "max_wait_frames": SINGLE_BUDGET_MAX_WAIT,
        "selection_check": single_budget_selection_check()})
}

/// Whole-layer pick under `--shadow-single-cascade-budget`: (drawn, held).
/// Lowest dirty cascade draws (cascade 0 is the near ring); a force-caused
/// frame or a single dirty layer keeps everything.
pub(crate) fn single_budget_pick(bits: u8, forced: bool) -> (u8, u8) {
    if forced || bits.count_ones() <= 1 {
        return (bits, 0);
    }
    let keep = bits & bits.wrapping_neg();
    (keep, bits & !keep)
}

/// Frames a held whole layer may wait under the budget before it draws anyway,
/// so a near ring dirty every frame cannot starve cascade 1.
const SINGLE_BUDGET_MAX_WAIT: u8 = 8;
/// Budget on: held layers released after waiting `SINGLE_BUDGET_MAX_WAIT` frames.
static SINGLE_BUDGET_AGED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Bounded wait under the budget: bumps each held layer's wait, resets drawn
/// ones, and returns the held layers that reached the cap (they draw this frame).
pub(crate) fn single_budget_age(keep: u8, held: u8, waits: &mut [u8; CASCADE_COUNT]) -> u8 {
    let mut aged = 0u8;
    for (i, wait) in waits.iter_mut().enumerate() {
        let bit = 1u8 << i;
        if held & bit != 0 {
            *wait = wait.saturating_add(1);
            if *wait >= SINGLE_BUDGET_MAX_WAIT {
                aged |= bit;
                *wait = 0;
            }
        } else if keep & bit != 0 {
            *wait = 0;
        }
    }
    aged
}

fn single_budget_age_check() -> bool {
    let mut waits = [0u8; CASCADE_COUNT];
    let mut released_at = None;
    for frame in 1..=u32::from(SINGLE_BUDGET_MAX_WAIT) {
        if single_budget_age(0b1, 0b10, &mut waits) == 0b10 {
            released_at = Some(frame);
            break;
        }
    }
    let drawn_resets = {
        let mut w = [3u8; CASCADE_COUNT];
        single_budget_age(0b10, 0, &mut w) == 0 && w[1] == 0 && w[0] == 3
    };
    released_at == Some(u32::from(SINGLE_BUDGET_MAX_WAIT)) && waits[1] == 0 && drawn_resets
}

/// Frame-free check of `single_budget_pick`, so a headless run can prove the
/// selection the live shadow path uses.
fn single_budget_selection_check() -> serde_json::Value {
    let all = ((1u16 << CASCADE_COUNT) - 1) as u8;
    let near_first = single_budget_pick(all, false) == (1, all & !1);
    let outer_lowest = single_budget_pick(all & !1, false) == (0b10, all & !0b11);
    let forced_keeps = single_budget_pick(all, true) == (all, 0);
    let single_kept = single_budget_pick(0b100, false) == (0b100, 0);
    let empty = single_budget_pick(0, false) == (0, 0);
    let bounded_wait = single_budget_age_check();
    serde_json::json!({"near_first": near_first, "outer_lowest_first": outer_lowest,
        "forced_keeps_all": forced_keeps, "single_layer_kept": single_kept, "empty": empty,
        "bounded_wait": bounded_wait,
        "ok": near_first && outer_lowest && forced_keeps && single_kept && empty && bounded_wait})
}

/// Tune `shadow_adaptive_cascades`: session override of `--adaptive-shadow-cascades`.
pub(crate) fn set_adaptive_cascades_live(on: Option<bool>) {
    super::frame_pacer::set_adaptive_shadow_cascades_live(on);
}

pub(crate) fn adaptive_cascades_report() -> serde_json::Value {
    use std::sync::atomic::Ordering::Relaxed;
    serde_json::json!({"on": super::frame_pacer::adaptive_shadow_cascades(),
        "live_override": super::frame_pacer::adaptive_shadow_cascades_overridden(),
        "over_budget": super::frame_pacer::adaptive_shadow_cascades_over_budget(),
        "budget_hz": super::frame_pacer::adaptive_shadow_budget_hz(),
        "budget_ms": super::frame_pacer::adaptive_shadow_budget_ms(),
        "max_refit_defer": ADAPTIVE_REFIT_MAX_DEFER,
        "refit_deferred": ADAPTIVE_REFIT_DEFERRED.load(Relaxed),
        "layers_capped": ADAPTIVE_LAYERS_CAPPED.load(Relaxed)})
}

pub(crate) fn wind_throttle_report() -> serde_json::Value {
    use std::sync::atomic::Ordering::Relaxed;
    serde_json::json!({"on": super::frame_pacer::shadow_wind_throttle_enabled(),
        "live_override": super::frame_pacer::shadow_wind_throttle_overridden(),
        "startup_flag": super::frame_pacer::shadow_wind_throttle_flag(),
        "active": super::frame_pacer::shadow_wind_throttle_active(),
        "cadence": WIND_THROTTLE_CADENCE,
        "budget_ms": super::frame_pacer::shadow_wind_throttle_budget_ms(),
        "smoothed_gpu_ms": super::frame_pacer::smoothed_gpu_frame_ms(),
        "over_budget": super::frame_pacer::smoothed_gpu_frame_ms() > super::frame_pacer::shadow_wind_throttle_budget_ms(),
        "wind_deferred": WIND_THROTTLE_WIND_DEFERRED.load(Relaxed),
        "mesh_deferred": WIND_THROTTLE_MESH_DEFERRED.load(Relaxed)})
}

pub fn wind_shadow_interval() -> u8 {
    WIND_INTERVAL.load(std::sync::atomic::Ordering::Relaxed).clamp(1, 4)
}

static WIND_FAR_STRIDE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(1);

/// Extra wind redraw stride for cascades 1 and up (1..=8, default 1 = old path).
/// Counted in shadow frames, never wall-clock.
pub fn set_wind_far_stride(n: u8) {
    WIND_FAR_STRIDE.store(n.clamp(1, 8), std::sync::atomic::Ordering::Relaxed);
}

pub fn wind_far_stride() -> u64 {
    u64::from(WIND_FAR_STRIDE.load(std::sync::atomic::Ordering::Relaxed).clamp(1, 8))
}

/// Cascade 0 always passes; cascade `i >= 1` passes on frames where
/// `(frame + i) % stride == 0`, so far cascades are staggered.
fn wind_stride_due(frame: u64, cascade: usize, stride: u64) -> bool {
    cascade == 0 || stride <= 1 || frame.wrapping_add(cascade as u64) % stride == 0
}

/// True when the opt-in underground skip is active (shared by shadow and cloud passes).
pub fn sealed_underground() -> bool {
    sealed_skip()
}

fn sealed_skip() -> bool {
    UNDERGROUND_FRAMES.load(std::sync::atomic::Ordering::Relaxed) >= SEALED_AFTER_FRAMES
}

static MAP_SIZE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(2048);

/// Shadow map edge in texels: 2048 by default, 1024 when the governor halves it.
pub fn shadow_map_size() -> u32 {
    MAP_SIZE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Accepts only 2048 or 1024; anything else is ignored. The depth texture is
/// not rebuilt here, so only start-up code that runs before the renderer
/// exists may call it (`low_spec` near shadows).
pub fn set_shadow_map_size(v: u32) {
    if v == 2048 || v == 1024 {
        MAP_SIZE.store(v, std::sync::atomic::Ordering::Relaxed);
    }
}
static NEAR_RANGE_M: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Receiver range clamp in metres; 0 (default) keeps the normal splits.
pub fn near_range_m() -> u32 {
    NEAR_RANGE_M.load(std::sync::atomic::Ordering::Relaxed)
}

/// Clamps every layer, the far one included, to `m` metres; 0 turns it off.
pub fn set_near_range_m(m: u32) {
    NEAR_RANGE_M.store(m, std::sync::atomic::Ordering::Relaxed);
}
pub const NEAR_CASCADE_COUNT: usize = 4;
pub const CASCADE_COUNT: usize = NEAR_CASCADE_COUNT + 1;
/// Static pass labels: no per-frame string allocation while recording.
const SHADOW_PASS_LABELS: [&str; CASCADE_COUNT] =
    ["shadow pass 0", "shadow pass 1", "shadow pass 2", "shadow pass 3", "shadow pass 4"];

/// Horizon caster draws: buffers rebind only on a page change, index-adjacent
/// ranges on one page merge into one draw (same triangles, same order), and a
/// page index the mesh no longer has is skipped instead of panicking.
fn draw_parents(pass: &mut wgpu::RenderPass<'_>, horizon: &GpuMesh, parents: &[(usize, std::ops::Range<u32>)]) {
    let mut bound = None;
    let mut pending: Option<(usize, std::ops::Range<u32>)> = None;
    let flush = |pass: &mut wgpu::RenderPass<'_>, run: (usize, std::ops::Range<u32>), bound: &mut Option<usize>| {
        let Some(page) = horizon.pages.get(run.0) else { return };
        if *bound != Some(run.0) {
            pass.set_vertex_buffer(0, page.vertices.slice(..));
            pass.set_index_buffer(page.indices.slice(..), wgpu::IndexFormat::Uint32);
            *bound = Some(run.0);
        }
        pass.draw_indexed(run.1, 0, ABSOLUTE_SLOT..ABSOLUTE_SLOT + 1);
    };
    for (page_index, indices) in parents {
        match pending.as_mut() {
            Some((p, run)) if *p == *page_index && run.end == indices.start => run.end = indices.end,
            _ => {
                if let Some(run) = pending.take() {
                    flush(pass, run, &mut bound);
                }
                pending = Some((*page_index, indices.clone()));
            }
        }
    }
    if let Some(run) = pending {
        flush(pass, run, &mut bound);
    }
}
pub const SHADOW_UPDATE_EPSILON: f32 = 2.0e-4;
/// Keep solar drift below about 0.006 degrees. A quarter-degree dead band
/// held shadows for roughly a third of a second at the default day speed,
/// then visibly jumped them. The cascade scheduler below bounds redraws;
/// camera-only reuse must not turn continuous sunlight into discrete steps.
pub const SUN_REUSE_DIST2: f32 = 1.0e-8;
pub const FAR_SHADOW_DISTANCE: f32 = 8192.0;

crate::shader_sources::host_struct! {
    pub struct CascadeData {
        pub light_view_proj: [[f32; 4]; 4],
        /// Normalized texture-coordinate spacing, not world metres.
        pub texel_size: f32,
        pub base_bias: f32,
        pub slope_bias: f32,
        pub far_plane: f32,
    }
}

impl crate::shader_sources::WgslType for CascadeData {
    const WGSL: &'static str = "CascadeData";
    const ALIGN: usize = 16;
}
impl crate::shader_sources::WgslType for [CascadeData; CASCADE_COUNT] {
    const WGSL: &'static str = "array<CascadeData, 5>";
    const ALIGN: usize = 16;
}
const _: [(); 5] = [(); CASCADE_COUNT];

crate::shader_sources::host_struct! {
    pub struct ShadowUniform {
        pub cascades: [CascadeData; CASCADE_COUNT],
        pub cascade_count: u32,
        pub blend_width: f32,
        pub world_scale: f32,
        pub _padding: u32,
    }
}
const _: [(); 80] = [(); std::mem::size_of::<CascadeData>()];
const _: [(); 416] = [(); std::mem::size_of::<ShadowUniform>()];
const _: [(); 400] = [(); std::mem::offset_of!(ShadowUniform, cascade_count)];

impl crate::shader_sources::WgslType for ResidentCoverage {
    const WGSL: &'static str = "ShadowResidentCoverage";
    const ALIGN: usize = 16;
}

#[cfg(test)]
mod gen_decl_contract {
    fn normalized(block: &str) -> String {
        block
            .lines()
            .map(|l| l.split("//").next().unwrap_or(""))
            .collect::<String>()
            .split_whitespace()
            .collect()
    }
    #[test]
    fn cascade_data_decl_matches() {
        let src = include_str!("../shaders/local_mist_shared.wgsl");
        let start = src.find("struct CascadeData").unwrap_or(0);
        let end = start + src[start..].find("};").unwrap_or(0) + 2;
        let want = super::CascadeData::wgsl_decl();
        assert_eq!(normalized(&src[start..end]), normalized(&want));
    }
    #[test]
    fn shadow_uniform_decl_matches() {
        let src = include_str!("../shaders/local_mist_shared.wgsl");
        let start = src.find("struct ShadowUniform").unwrap_or(0);
        let end = start + src[start..].find("};").unwrap_or(0) + 2;
        let want = super::ShadowUniform::wgsl_decl();
        assert_eq!(normalized(&src[start..end]), normalized(&want));
    }
    #[test]
    fn shadow_gen_decl_matches() {
        let src = include_str!("../shaders/shadow_shader.wgsl");
        let start = src.find("struct ShadowGenUniform").unwrap_or(0);
        let end = start + src[start..].find("};").unwrap_or(0) + 2;
        let want = super::ShadowGenUniform::wgsl_decl();
        assert_eq!(normalized(&src[start..end]), normalized(&want));
    }
}

crate::shader_sources::host_struct! {
    pub(crate) struct ShadowGenUniform {
        light_view_proj: [[f32; 4]; 4],
        world_scale: f32,
        time: f32,
        wind: [f32; 2],
        resident_coverage: ResidentCoverage,
        /// Voxel origin in xyz; w is the surface caster ceiling in voxels (0 disables it).
        render_origin: [i32; 4],
        chart: [f32; 4],
    }
}
const _: [(); 10432] = [(); std::mem::size_of::<ShadowGenUniform>()];
const _: [(); 80] = [(); std::mem::offset_of!(ShadowGenUniform, resident_coverage)];
const _: [(); 10400] = [(); std::mem::offset_of!(ShadowGenUniform, render_origin)];

/// Camera inputs the cascades are fitted around.
#[derive(Clone, Copy, Debug)]
pub struct CascadeView {
    /// Inverse view projection with the eye at zero.
    pub inv_view_proj: Mat4,
    /// Precise eye position, world metres.
    pub eye_m: DVec3,
    /// Render origin the cascade matrices are expressed in.
    pub origin: RenderOrigin,
}

impl CascadeView {
    pub const IDENTITY: CascadeView = CascadeView {
        inv_view_proj: Mat4::IDENTITY,
        eye_m: DVec3::ZERO,
        origin: RenderOrigin { voxel: glam::IVec3::ZERO },
    };
}

/// One cascade's slice of the view frustum.
struct FrustumSlice {
    /// Origin-frame corners, metres.
    corners: [Vec3; 8],
    /// Absolute centre, world metres.
    center_m: DVec3,
    radius: f32,
}

/// One cascade's light projection over origin-frame metres.
struct CascadeFit {
    light_view_proj: DMat4,
    /// `light_view_proj` with its far face at `CASTER_DEPTH_RADII` sphere radii
    /// from the light-side tangent plane. Casters past it lie behind every
    /// receiver the layer can serve; the reuse test keeps receivers inside it.
    caster_view_proj: DMat4,
    /// World metres per shadow texel.
    texel_m: f64,
    near: f64,
    far: f64,
}

/// Receiver depth a fitted layer accepts, in receiver-sphere radii from its
/// light-side tangent plane: the sphere spans 2, the rest is drift room for reuse.
const CASTER_DEPTH_RADII: f64 = 3.0;

#[derive(Clone, Copy, PartialEq)]
struct CascadeDrawKey {
    mesh_revision: u64,
    horizon: Option<(u64, bool, bool)>,
    matrix: Mat4,
    caster: Mat4,
    origin: RenderOrigin,
    scale: f32,
    caster_ceiling: i32,
}

pub struct ShadowRenderer {
    pub uniform_buffer: wgpu::Buffer,
    pub depth_view: wgpu::TextureView,
    pub depth_sampler: wgpu::Sampler,

    gen_buffers: [wgpu::Buffer; CASCADE_COUNT],
    gen_bind_groups: [wgpu::BindGroup; CASCADE_COUNT],
    /// Last uniform uploaded to each `gen_buffers` entry; an unchanged one is not re-sent.
    gen_written: [Option<ShadowGenUniform>; CASCADE_COUNT],
    depth_tex: wgpu::Texture,
    /// Layer `CASCADE_COUNT`: a far layer is drawn here over several frames,
    /// then copied into its cascade's layer in one step.
    spare_view: wgpu::TextureView,
    spare_gen_buffer: wgpu::Buffer,
    spare_gen_bind_group: wgpu::BindGroup,
    spare_indirect: super::streaming::indirect_draws::IndirectDraws,
    spare_slots: Vec<u32>,
    staged: Option<StagedLayer>,
    stage_request: Option<usize>,
    uniform_dirty: bool,
    /// None only while `--defer-shadow-pipelines` waits on the background build;
    /// shadow passes then clear their layers and draw nothing.
    pipes: Option<ShadowPipelines>,
    /// The deferred build still awaited, with what a bounded fallback needs.
    pipes_pending: Option<PendingShadowPipelines>,
    /// Bind group 0 layout, kept for `reload_pipelines`.
    gen_layout: wgpu::BindGroupLayout,
    /// Test-only copies of `pipes.parent` / `pipes.child` for the shader contract.
    #[cfg(test)]
    pipeline: wgpu::RenderPipeline,
    #[cfg(test)]
    child_pipeline: wgpu::RenderPipeline,
    layer_views: [wgpu::TextureView; CASCADE_COUNT],

    active_uniform: ShadowUniform,
    desired_uniform: ShadowUniform,
    pub shadow_map_dirty: bool,
    pub last_mesh_revision: u64,
    pending_cascades: u8,
    urgent_cascades: u8,
    frame_cascades: u8,
    /// Why each layer is pending (`CAUSE_*` bits); cleared when it is drawn or staged.
    layer_causes: [u8; CASCADE_COUNT],
    /// This frame's redraw for frames.csv: layers drawn whole, a staged layer
    /// started, and the union of their causes.
    frame_trace: ShadowFrameTrace,
    /// Ownership-changed columns per fitted far layer, redrawn as a scissored
    /// patch of the stored map instead of the whole layer (see `plan_patches`).
    patch_columns: [Vec<(i32, i32)>; CASCADE_COUNT],
    /// `CAUSE_*` bits behind each layer's queued patch columns.
    patch_causes: [u8; CASCADE_COUNT],
    /// Layers patched this frame, with their texel rect `[x, y, w, h]` and the
    /// casters that overlap it.
    frame_patches: u8,
    patch_rects: [[u32; 4]; CASCADE_COUNT],
    patch_draws: [Vec<glam::IVec3>; CASCADE_COUNT],
    patch_parents: [Vec<(usize, std::ops::Range<u32>)>; CASCADE_COUNT],
    /// Every caster height (metres) seen by a patch so far, never shrunk. A
    /// patch must also erase the previous owner, whose evicted chunks are gone;
    /// a too-wide range only promotes patches to whole redraws.
    caster_y_seen: (f32, f32),
    far_cursor: usize,
    /// Frames since creation; paces out-of-rotation redraws.
    frame_index: u64,
    /// Outer layers (>= 1) whose mesh redraw `--shadow-wind-throttle` held back
    /// to the next 4-frame cadence frame; 0 on the default path.
    throttled_mesh: u8,
    /// Consecutive frames each layer's refit-only redraw waited under
    /// `--adaptive-shadow-cascades`; all 0 on the default path.
    refit_deferred: [u8; CASCADE_COUNT],
    /// Consecutive frames each layer was held by `--shadow-single-cascade-budget`;
    /// all 0 on the default path.
    single_budget_waits: [u8; CASCADE_COUNT],
    /// Slice center (metres) and frame of each layer's last accepted refit
    /// (`--pacer-far-shadow-refit-deadband`); unused on the default path.
    deadband_center_m: [DVec3; CASCADE_COUNT],
    deadband_frame: [u64; CASCADE_COUNT],
    initialized: bool,
    force_refresh: bool,
    /// `cascade_radius_cull()` as of the last update; a live toggle redraws every layer.
    applied_radius_cull: bool,
    /// `caster_distance_cap()` as of the last update; a live toggle redraws every layer.
    applied_caster_cap: bool,
    /// `caster_cap_chunks(2)` as of the last update; a 32/24 switch requeues far layers.
    applied_caster_limit: Option<i32>,
    /// Camera eye (metres) of the latest `update`.
    eye_m: DVec3,
    /// Camera eye when the farthest layer last started a redraw (cadence gate).
    far_drawn_eye_m: Option<DVec3>,
    /// Camera position at each layer's last draw (opt-in far dirty gate).
    layer_drawn_eye_m: [Option<DVec3>; CASCADE_COUNT],
    active_light_dirs: [Vec3; CASCADE_COUNT],
    desired_light_dirs: [Vec3; CASCADE_COUNT],
    /// Caster volume of each layer's stored matrix (`CascadeFit::caster_view_proj`).
    active_casters: [Mat4; CASCADE_COUNT],
    desired_casters: [Mat4; CASCADE_COUNT],
    /// Render origin of each layer's stored matrix.
    active_origins: [Option<RenderOrigin>; CASCADE_COUNT],
    desired_origin: RenderOrigin,
    surface_caster_ceiling: i32,

    /// Absolute world metres.
    cascade_centers: [DVec3; CASCADE_COUNT],
    cascade_radii: [f32; CASCADE_COUNT],
    pub draw_lists: [Vec<glam::IVec3>; CASCADE_COUNT],
    draw_list_keys: [Option<CascadeDrawKey>; CASCADE_COUNT],
    /// Whether each stored draw list holds wind-swayed casters. Parent pages
    /// count as swaying. Meaningful while the list's key is set.
    draw_list_sways: [bool; CASCADE_COUNT],
    depth_keys: Vec<(f32, glam::IVec3)>,
    wind_time: [f32; 3],
    horizon_generation: u64,
    resident_coverage: ResidentCoverage,
    parent_draw_lists: [Vec<(usize, std::ops::Range<u32>)>; CASCADE_COUNT],
    /// Draw-offset slot of each `draw_lists` entry, index for index.
    draw_slots: [Vec<u32>; CASCADE_COUNT],
    /// One indirect buffer per cascade: writes to a shared one would all land
    /// before submit and every cascade would read the last list.
    indirect: [super::streaming::indirect_draws::IndirectDraws; CASCADE_COUNT],
    multidraw: bool,
    /// Direct path scratch: list indices whose chunk has tuft casters, so the
    /// two-sided walk skips the cache lookup for every other chunk.
    tuft_marks: Vec<TuftMark>,
}

/// Direct path: one chunk's tuft draw, copied from the main walk so the
/// two-sided walk looks the chunk up again only when its page changes.
#[derive(Clone, Copy)]
struct TuftMark {
    /// Index into the walked draw list (for the page rebind lookup).
    k: u32,
    page: u32,
    start: u32,
    end: u32,
    base_vertex: i32,
    slot: u32,
}

impl TuftMark {
    fn new(k: usize, slice: &super::streaming::DrawSlice<'_>, slot: u32) -> Self {
        Self {
            k: k as u32,
            page: slice.page,
            start: slice.two_sided.start,
            end: slice.two_sided.end,
            base_vertex: slice.base_vertex,
            slot,
        }
    }
}

fn unproject_clip(inv_view_proj: Mat4, ndc: Vec3) -> Vec3 {
    let clip = Vec4::new(ndc.x, ndc.y, ndc.z, 1.0);
    let world = inv_view_proj * clip;
    world.truncate() / world.w.max(1e-6)
}

/// True when every receiver corner lies inside the layer's caster volume.
fn covers_receivers(caster_view_proj: Mat4, corners: &[Vec3; 8]) -> bool {
    let matrix = caster_view_proj;
    // Leave three shadow texels for the PCF footprint at the map edge.
    let edge = 1.0 - 6.0 / shadow_map_size() as f32;
    corners.iter().all(|&p| {
        let q = matrix * p.extend(1.0);
        q.is_finite()
            && q.w > 0.0
            && q.x.abs() <= edge * q.w
            && q.y.abs() <= edge * q.w
            && q.z > 0.0
            && q.z < q.w
    })
}

/// Vertical half-extent assumed for a chunk column, metres: above any terrain or build height.
const COLUMN_HALF_HEIGHT_M: f64 = 100_000.0;

/// True when chunk column `(x, z)`, at any height, meets a layer's caster volume.
///
/// `origin_m` is the layer's render origin in metres; the matrix maps origin-frame metres.
fn column_reaches(caster_view_proj: Mat4, origin_m: DVec3, scale: f32, (x, z): (i32, i32)) -> bool {
    let span = f64::from(CHUNK_SIZE) * f64::from(scale);
    let low = DVec3::new(f64::from(x) * span, -COLUMN_HALF_HEIGHT_M, f64::from(z) * span) - origin_m;
    let high = DVec3::new(low.x + span, COLUMN_HALF_HEIGHT_M - origin_m.y, low.z + span);
    // A tall column is rarely outside any single plane of an oblique volume,
    // so per-plane corner tests accept nearly every column. Instead each plane
    // bounds the column's height for its best x/z corner; an empty
    // intersection of those height ranges proves the column misses.
    let (mut y_low, mut y_high) = (low.y, high.y);
    for plane in crate::render::extract_planes(caster_view_proj) {
        let n = plane.as_dvec4();
        let x = if n.x >= 0.0 { high.x } else { low.x };
        let z = if n.z >= 0.0 { high.z } else { low.z };
        let rest = n.x * x + n.z * z + n.w;
        if n.y.abs() < 1e-12 {
            if rest < 0.0 {
                return false;
            }
        } else if n.y > 0.0 {
            y_low = y_low.max(-rest / n.y);
        } else {
            y_high = y_high.min(-rest / n.y);
        }
        if y_low > y_high {
            return false;
        }
    }
    true
}

/// Receiver split distances, metres: four near layers and the far layer.
fn cascade_splits(scale: f32) -> [f32; CASCADE_COUNT + 1] {
    let lambda = 0.65;
    let n_world = (0.1 * scale).max(0.1);
    let target_f = (render_distance_settings().view_distance_chunks as f32 * CHUNK_SIZE as f32).max(128.0);
    let near_range = near_range_m() as f32 * scale;
    let f_world = if near_range > 0.0 {
        // Near layers end at half the clamp; the far layer covers the rest
        // and fades its final 22% as usual, so shading ends at the clamp.
        (near_range * 0.5).max(n_world * 2.0)
    } else {
        target_f.clamp(192.0, 512.0) * scale
    };

    let mut splits = [0.0; CASCADE_COUNT + 1];
    splits[0] = n_world;
    for i in 1..=NEAR_CASCADE_COUNT {
        let p = i as f32 / NEAR_CASCADE_COUNT as f32;
        let log = n_world * (f_world / n_world).powf(p);
        let uni = n_world + (f_world - n_world) * p;
        splits[i] = lambda * log + (1.0 - lambda) * uni;
    }
    // Keep all four existing receiver intervals and their resolution.
    // One additional layer supplies broad terrain/canopy occlusion; the
    // receiver fades its final 22% smoothly to avoid a hard range edge.
    splits[CASCADE_COUNT] = if near_range > 0.0 { near_range.max(f_world * 2.0) } else { FAR_SHADOW_DISTANCE };
    splits
}

/// Near-to-far length of the view projection, metres.
fn projection_depth(inv_view_proj: Mat4) -> f32 {
    // The visual frustum extends to the horizon, while shadow coverage stays
    // local. Normalize against the actual projection depth, not the shadow limit.
    unproject_clip(inv_view_proj, Vec3::new(0.0, 0.0, 1.0))
        .distance(unproject_clip(inv_view_proj, Vec3::ZERO))
        .max(1e-6)
}

/// Frustum slice between two depth ratios, measured from the eye.
fn frustum_slice(view: &CascadeView, ratio_near: f32, ratio_far: f32, origin_m: DVec3) -> FrustumSlice {
    let mut corners = [Vec3::ZERO; 8];
    for (idx, &x) in [-1.0, 1.0].iter().enumerate() {
        for (jdx, &y) in [-1.0, 1.0].iter().enumerate() {
            let near_pt = unproject_clip(view.inv_view_proj, Vec3::new(x, y, 0.0));
            let far_pt = unproject_clip(view.inv_view_proj, Vec3::new(x, y, 1.0));
            let ray = far_pt - near_pt;
            let base_idx = (idx * 2 + jdx) * 2;
            corners[base_idx] = near_pt + ray * ratio_near;
            corners[base_idx + 1] = near_pt + ray * ratio_far;
        }
    }
    let center = corners.iter().copied().sum::<Vec3>() / 8.0;
    let radius = corners.iter().fold(0.0f32, |r, c| r.max(c.distance(center)));
    // Eye-relative corners are small; move them to the origin frame in f64.
    let eye_rel = view.eye_m - origin_m;
    FrustumSlice {
        corners: corners.map(|c| (eye_rel + c.as_dvec3()).as_vec3()),
        center_m: view.eye_m + center.as_dvec3(),
        radius,
    }
}

/// Light-space texel phase of absolute world zero.
///
/// Shadow redraw causes, recorded per layer and written to frames.csv as
/// `shadow_cause` so a hitch frame names what invalidated its cascades.
pub const CAUSE_FORCE: u8 = 1; // first frame, publication, scale or split change, camera jump
pub const CAUSE_MESH: u8 = 2; // a caster mesh in the layer's volume changed
pub const CAUSE_COVERAGE: u8 = 4; // resident/parent ownership handoff in the layer's volume
pub const CAUSE_UNCOVERED: u8 = 8; // receivers left the stored caster volume
pub const CAUSE_WIND: u8 = 16; // near-cascade tuft sway
pub const CAUSE_REFIT: u8 = 32; // sun drift or refit, waits for the rotation

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShadowFrameTrace {
    /// Bit i: cascade i was drawn whole this frame.
    pub layers: u8,
    /// Cascade whose staged redraw started this frame.
    pub staged: Option<u8>,
    /// Bit i: a scissored patch of cascade i was redrawn (ownership handoff).
    pub patched: u8,
    /// Union of the `CAUSE_*` bits behind `layers` and `staged`.
    pub causes: u8,
    /// Bit i: `--adaptive-shadow-cascades` held outer cascade i this frame
    /// (one-layer cap or refit defer); always 0 on the default path.
    pub adaptive_held: u8,
}

/// A far cascade being redrawn across frames. Its fit is frozen when staging
/// starts; the cascade keeps its old map until the copy lands.
struct StagedLayer {
    cascade: usize,
    data: CascadeData,
    light_dir: Vec3,
    caster: Mat4,
    origin: RenderOrigin,
    draws: Vec<glam::IVec3>,
    parents: Vec<(usize, std::ops::Range<u32>)>,
    next: usize,
    slice: usize,
    done: bool,
}

/// Frames a staged far layer is spread over.
const STAGED_FRAMES: usize = 4;
/// Ownership patches: queued columns per layer before it redraws whole
/// instead, the layer fraction above which a patch is a whole redraw, and the
/// texel margin around a patch rect.
const PATCH_MAX_COLUMNS: usize = 4096;
const PATCH_MAX_AREA: f64 = 0.5;
const PATCH_PAD_TEXELS: f64 = 2.0;
/// Mesh-change patches (`shadow_mesh_patch`): changed columns at most, and
/// the layer fraction above which they redraw the whole layer.
const MESH_PATCH_MAX_COLUMNS: usize = 4;
const MESH_PATCH_MAX_AREA: f64 = 0.25;

/// The `shadow_mesh_patch` system of the open world; off when no world has
/// published (an unpublished set reads every system as on).
fn mesh_patch_on() -> bool {
    let systems = crate::world::systems::Systems::active();
    !systems.off_ids().is_empty() && systems.enabled("shadow_mesh_patch")
}
/// Below this many draws a far layer redraws in one frame; staging only
/// delays it.
const STAGED_MIN_DRAWS: usize = 1024;

/// Snapping the ortho window to it keeps every cascade's texel grid fixed to
/// the world when the render origin moves.
pub fn world_locked_texel_offset(view_rel: DMat4, origin_m: DVec3, texel_size: f64) -> DVec2 {
    let zero = view_rel.transform_point3(-origin_m);
    let phase = |v: f64| v - (v / texel_size).round() * texel_size;
    DVec2::new(phase(zero.x), phase(zero.y))
}

/// Fits the light projection around a sphere, in origin-frame metres.
fn fit_cascade(center_m: DVec3, radius: f64, light_dir: DVec3, up: DVec3, origin_m: DVec3, scale: f64) -> CascadeFit {
    // A large Z-pullback keeps tall objects and far terrain that cast long
    // shadows at sunrise and sunset inside the light's depth range.
    let z_pullback = 8000.0 * scale;
    // Subtract the origin before anything rounds: far from spawn the
    // absolute centre has no f32 precision left.
    let light_eye = center_m - origin_m + light_dir * radius;
    // Avoid subtracting two large world positions to recover the light
    // direction: that rotates the basis slightly during distant travel.
    let view = glam::dcamera::rh::view::look_to_mat4(light_eye, -light_dir, up);
    // A rotation-invariant sphere, with quantized extent, keeps the
    // shadow texel grid from breathing with floating-point camera noise.
    let extent = ((radius + 7.0 * scale) / scale).ceil() * scale;
    let texel_m = (extent * 2.0) / f64::from(shadow_map_size());
    let offset = world_locked_texel_offset(view, origin_m, texel_m);
    let near = -z_pullback;
    let far = radius * 2.0 + z_pullback;
    let ortho = |far| glam::dcamera::rh::proj::directx::orthographic(
        -extent + offset.x,
        extent + offset.x,
        -extent + offset.y,
        extent + offset.y,
        near,
        far,
    );
    CascadeFit {
        light_view_proj: ortho(far) * view,
        caster_view_proj: ortho(radius * CASTER_DEPTH_RADII) * view,
        texel_m,
        near,
        far,
    }
}

/// The five shadow pipelines, always built together.
struct ShadowPipelines {
    /// Parent (horizon) casters: the fragment stage discards resident-owned columns.
    /// Built with the rest, or on the first horizon draw with `--lazy-shadow-pipelines`.
    parent: std::sync::OnceLock<wgpu::RenderPipeline>,
    /// Inputs for the lazy parent build; `None` once built eagerly.
    parent_build: Option<(wgpu::Device, wgpu::PipelineLayout, wgpu::ShaderModule, Option<wgpu::PipelineCache>)>,
    /// Writes the far plane over a scissored rect: a partial depth clear.
    /// Built with the rest, or on the first patch pass with `--defer-pipelines`.
    reset: std::sync::OnceLock<wgpu::RenderPipeline>,
    /// Inputs for the deferred reset build; `None` once built eagerly.
    reset_build: Option<(wgpu::Device, wgpu::PipelineLayout, wgpu::ShaderModule, Option<wgpu::PipelineCache>)>,
    /// Chunk casters: depth only. Built with the rest, or on the first far-cascade,
    /// patch or staged draw with `--lazy-shadow-pipelines`.
    child: std::sync::OnceLock<wgpu::RenderPipeline>,
    /// Inputs for the lazy chunk caster build; `None` once built eagerly.
    child_build: Option<(wgpu::Device, wgpu::PipelineLayout, wgpu::ShaderModule, Option<wgpu::PipelineCache>)>,
    /// Built with the rest, or on the first near-cascade draw with `--lazy-shadow-pipelines`.
    child_cutout: std::sync::OnceLock<wgpu::RenderPipeline>,
    /// Inputs for the lazy near cutout build; `None` once built eagerly.
    child_cutout_build: Option<(wgpu::Device, wgpu::PipelineLayout, wgpu::ShaderModule, Option<wgpu::PipelineCache>)>,
    /// No-cull `child_cutout` for `DrawSlice::two_sided` (cascades 0-1).
    /// Built with the rest, or on the first tuft draw with `--lazy-shadow-pipelines`.
    two_sided: std::sync::OnceLock<wgpu::RenderPipeline>,
    /// Inputs for the lazy two-sided build; `None` once built eagerly.
    two_sided_build: Option<(wgpu::Device, wgpu::PipelineLayout, wgpu::ShaderModule, Option<wgpu::PipelineCache>)>,
}

/// What a deferred shadow build needs if the worker has not delivered in time.
struct PendingShadowPipelines {
    polls: u32,
    /// `--lazy-shadow-pipelines`: no worker job; build on the first shadow pass.
    lazy: bool,
    device: wgpu::Device,
    layout: wgpu::PipelineLayout,
    /// Compiled on the first build under `--defer-shader-modules`.
    module: crate::render::pipeline_cache::LazyShaderModule,
    cache: Option<wgpu::PipelineCache>,
}

/// Prewarm slot label for the deferred shadow pipelines.
const SHADOW_PIPELINES_LABEL: &str = "shadow pipelines";
/// Frames to wait for the background build before building on the render thread.
const SHADOW_PIPELINE_POLLS: u32 = 1800;
/// How the shadow pipelines were built: 0 not yet, 1 synchronous init,
/// 2 background worker, 3 render-thread fallback, 4 still pending, 5 dev reload,
/// 6 lazy first shadow pass (`--lazy-shadow-pipelines`).
static SHADOW_PIPES_SOURCE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Frames the shadow pass ran clear-only while waiting for deferred pipelines.
static SHADOW_PIPES_WAIT_FRAMES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Lazy mode: frames whose shadow pass had nothing to draw, so the build waited.
static SHADOW_LAZY_IDLE_FRAMES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Two-sided tuft pipeline: 0 eager (with the rest), 1 waiting for the first
/// tuft draw (lazy mode), 2 built on that draw.
static SHADOW_TUFT_PIPE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Milliseconds the lazy two-sided build took on its first tuft draw (f32 bits).
static SHADOW_TUFT_PIPE_MS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Patch-reset pipeline under `--lazy-shadow-pipelines`: 0 not lazy, 1 waiting
/// for the first patch pass, 2 built on that pass.
static SHADOW_RESET_PIPE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Milliseconds the lazy patch-reset build took (f32 bits).
static SHADOW_RESET_PIPE_MS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Near cutout pipeline: 0 eager, 1 waiting for the first near-cascade draw (lazy), 2 built there.
static SHADOW_CUTOUT_PIPE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Milliseconds the lazy near cutout build took (f32 bits).
static SHADOW_CUTOUT_PIPE_MS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Lazy mode: milliseconds the parent (horizon) caster build took on its first horizon draw (f32 bits).
static SHADOW_PARENT_PIPE_MS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Parent (horizon) caster: 0 eager, 1 waiting for its first horizon draw (lazy), 2 built there.
static SHADOW_PARENT_PIPE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Far chunk caster: 0 eager, 1 waiting for its first draw (lazy), 2 built there.
static SHADOW_CHILD_PIPE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Lazy mode: milliseconds the far chunk caster build took on its first draw (f32 bits).
static SHADOW_CHILD_PIPE_MS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Horizon (parent) caster state for the startup `horizon_first_use` report:
/// "waiting" (deferred, not drawn yet), "first_use" (built on first draw),
/// "eager" (built at construction) or "none" (no shadow pipelines built yet).
/// `eager_builds` comes from the caller's ledger guard (no re-lock here).
pub(crate) fn horizon_caster_state(eager_builds: usize) -> &'static str {
    match SHADOW_PARENT_PIPE.load(std::sync::atomic::Ordering::Relaxed) {
        1 => "waiting",
        2 => "first_use",
        _ if eager_builds > 0 => "eager",
        _ => "none",
    }
}

fn shadow_pipes_state() -> serde_json::Value {
    use std::sync::atomic::Ordering::Relaxed;
    let source = match SHADOW_PIPES_SOURCE.load(Relaxed) {
        1 => "sync",
        2 => "worker",
        3 => "fallback",
        4 => "pending",
        5 => "reload",
        6 => "lazy",
        _ => "none",
    };
    let first_use_built = [&SHADOW_PARENT_PIPE, &SHADOW_CHILD_PIPE, &SHADOW_CUTOUT_PIPE,
        &SHADOW_TUFT_PIPE, &SHADOW_RESET_PIPE].iter().filter(|s| s.load(Relaxed) == 2).count();
    let first_use_total_ms: f32 = [&SHADOW_PARENT_PIPE_MS, &SHADOW_CHILD_PIPE_MS, &SHADOW_CUTOUT_PIPE_MS,
        &SHADOW_TUFT_PIPE_MS, &SHADOW_RESET_PIPE_MS].iter().map(|s| f32::from_bits(s.load(Relaxed))).sum();
    serde_json::json!({"source": source, "wait_frames": SHADOW_PIPES_WAIT_FRAMES.load(Relaxed),
        "fallback_after_frames": SHADOW_PIPELINE_POLLS, "lazy": lazy_shadow_pipelines(),
        "lazy_casters": lazy_shadow_casters(),
        "lazy_horizon": crate::render::pipeline_cache::lazy_horizon_pipeline(),
        "lazy_idle_frames": SHADOW_LAZY_IDLE_FRAMES.load(Relaxed),
        "two_sided": match SHADOW_TUFT_PIPE.load(Relaxed) { 1 => "waiting", 2 => "first_use", _ => "eager" },
        "two_sided_ms": f32::from_bits(SHADOW_TUFT_PIPE_MS.load(Relaxed)),
        "reset": match SHADOW_RESET_PIPE.load(Relaxed) { 1 => "waiting", 2 => "first_use", _ => "not_lazy" },
        "reset_ms": f32::from_bits(SHADOW_RESET_PIPE_MS.load(Relaxed)),
        "cutout": match SHADOW_CUTOUT_PIPE.load(Relaxed) { 1 => "waiting", 2 => "first_use", _ => "eager" },
        "cutout_ms": f32::from_bits(SHADOW_CUTOUT_PIPE_MS.load(Relaxed)),
        "parent": match SHADOW_PARENT_PIPE.load(Relaxed) { 1 => "waiting", 2 => "first_use", _ => "eager" },
        "parent_ms": f32::from_bits(SHADOW_PARENT_PIPE_MS.load(Relaxed)),
        "child": match SHADOW_CHILD_PIPE.load(Relaxed) { 1 => "waiting", 2 => "first_use", _ => "eager" },
        "child_ms": f32::from_bits(SHADOW_CHILD_PIPE_MS.load(Relaxed)),
        // Sum of the five first-use builds, to set against the eager `build_ms`.
        "first_use_built": first_use_built,
        "first_use_total_ms": first_use_total_ms,
        "build_ms": crate::render::pipeline_cache::ledger_ms(SHADOW_PIPELINES_LABEL)})
}

/// The `--lazy-shadow-pipelines` launch flag: renderer init skips the shadow
/// caster pipeline build and the first shadow pass builds them on the render
/// thread. Off by default (eager init unchanged); parsed once.
pub(crate) fn lazy_shadow_pipelines() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().any(|arg| arg == "--lazy-shadow-pipelines"))
}

/// The `--lazy-shadow-casters` launch flag: keep the eager shadow build but
/// leave the near cutout and two-sided tuft casters for the first shadow pass
/// that draws them. Off by default (eager init unchanged); parsed once.
pub(crate) fn lazy_shadow_casters() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().any(|arg| arg == "--lazy-shadow-casters"))
}

/// `render_telemetry` pipeline labels for the cutout and two-sided casters.
const SHADOW_CUTOUT_LABEL: &str = "shadow near caster pipeline";
const SHADOW_TUFT_LABEL: &str = "shadow two-sided tuft pipeline";
/// `render_telemetry` label for the horizon (parent) caster built on first use.
const SHADOW_PARENT_LABEL: &str = "shadow horizon caster pipeline";

/// The shadow pipelines (gen, patch reset, child, near cutout, two-sided) from one module.
/// Startup and the development reload share this so a reload matches a restart.
fn build_shadow_pipelines(device: &wgpu::Device, pipeline_layout: &wgpu::PipelineLayout,
    shadow_shader: &wgpu::ShaderModule, pipeline_cache: Option<&wgpu::PipelineCache>, lazy_tufts: bool,
) -> ShadowPipelines {
    // Lazy mode leaves the parent (horizon) caster for its first horizon draw.
    // `--lazy-horizon-pipeline` defers only the parent, and never on the prewarm path.
    let pipeline = std::sync::OnceLock::new();
    let lazy_parent = lazy_tufts || (crate::render::pipeline_cache::lazy_horizon_pipeline()
        && !crate::render::pipeline_cache::defer_shadow_pipelines());
    let parent_build = if lazy_parent {
        SHADOW_PARENT_PIPE.store(1, std::sync::atomic::Ordering::Relaxed);
        if crate::render::pipeline_cache::lazy_horizon_pipeline() {
            crate::render::pipeline_cache::note_horizon_deferred();
        }
        Some((device.clone(), pipeline_layout.clone(), shadow_shader.clone(), pipeline_cache.cloned()))
    } else {
        SHADOW_PARENT_PIPE.store(0, std::sync::atomic::Ordering::Relaxed);
        let start = std::time::Instant::now();
        // Timed (only under `--render-telemetry`) so the frame pacer ledger shows
        // the eager horizon caster beside the lazy first-use row.
        let _ = pipeline.set(crate::render::frame_pacer::time_pipeline(SHADOW_PARENT_LABEL,
            || build_parent_pipeline(device, pipeline_layout, shadow_shader, pipeline_cache)));
        crate::render::pipeline_cache::note_horizon_eager(start.elapsed().as_secs_f64() * 1000.0);
        None
    };
    let reset = std::sync::OnceLock::new();
    // Lazy mode also leaves the patch reset for the first patch pass.
    SHADOW_RESET_PIPE.store(u8::from(lazy_tufts), std::sync::atomic::Ordering::Relaxed);
    let reset_build = if lazy_tufts || crate::render::pipeline_cache::defer_pipelines() {
        crate::render::pipeline_cache::note_shadow_reset_deferred();
        queue_shadow_reset_prewarm(&reset, device, pipeline_layout, shadow_shader, pipeline_cache);
        Some((device.clone(), pipeline_layout.clone(), shadow_shader.clone(), pipeline_cache.cloned()))
    } else {
        let _ = reset.set(build_shadow_reset_pipeline(device, pipeline_layout, shadow_shader, pipeline_cache));
        None
    };
    // Keep the distant, staged cascades on the early-depth path.
    // `--lazy-shadow-casters` defers only the cutout and two-sided casters.
    let lazy_casters = lazy_tufts || lazy_shadow_casters();
    // The eager caster compiles are independent: build them on scoped threads.
    let (mut eager_child, mut eager_cutout, mut eager_tuft) = std::thread::scope(|s| {
        let c = (!lazy_tufts).then(|| s.spawn(||
            build_child_pipeline(device, pipeline_layout, shadow_shader, pipeline_cache)));
        let t = (!lazy_casters).then(|| s.spawn(|| crate::render::frame_pacer::time_pipeline(SHADOW_TUFT_LABEL,
            || build_two_sided_pipeline(device, pipeline_layout, shadow_shader, pipeline_cache))));
        let k = (!lazy_casters).then(|| crate::render::frame_pacer::time_pipeline(SHADOW_CUTOUT_LABEL,
            || build_near_cutout_pipeline(device, pipeline_layout, shadow_shader, pipeline_cache)));
        let c = c.map(|h| h.join().unwrap_or_else(|p| std::panic::resume_unwind(p)));
        let t = t.map(|h| h.join().unwrap_or_else(|p| std::panic::resume_unwind(p)));
        (c, k, t)
    });
    let child_pipeline = std::sync::OnceLock::new();
    let child_build = if lazy_tufts {
        SHADOW_CHILD_PIPE.store(1, std::sync::atomic::Ordering::Relaxed);
        Some((device.clone(), pipeline_layout.clone(), shadow_shader.clone(), pipeline_cache.cloned()))
    } else {
        SHADOW_CHILD_PIPE.store(0, std::sync::atomic::Ordering::Relaxed);
        if let Some(c) = eager_child.take() { let _ = child_pipeline.set(c); }
        None
    };
    let child_cutout = std::sync::OnceLock::new();
    let child_cutout_build = if lazy_casters {
        SHADOW_CUTOUT_PIPE.store(1, std::sync::atomic::Ordering::Relaxed);
        Some((device.clone(), pipeline_layout.clone(), shadow_shader.clone(), pipeline_cache.cloned()))
    } else {
        SHADOW_CUTOUT_PIPE.store(0, std::sync::atomic::Ordering::Relaxed);
        if let Some(k) = eager_cutout.take() { let _ = child_cutout.set(k); }
        None
    };
    // Two-sided tuft run (blades stored once): near cascades only, no cull.
    let two_sided = std::sync::OnceLock::new();
    let two_sided_build = if lazy_casters {
        SHADOW_TUFT_PIPE.store(1, std::sync::atomic::Ordering::Relaxed);
        Some((device.clone(), pipeline_layout.clone(), shadow_shader.clone(), pipeline_cache.cloned()))
    } else {
        SHADOW_TUFT_PIPE.store(0, std::sync::atomic::Ordering::Relaxed);
        if let Some(t) = eager_tuft.take() { let _ = two_sided.set(t); }
        None
    };
    ShadowPipelines {
        parent: pipeline,
        parent_build,
        reset,
        reset_build,
        child: child_pipeline,
        child_build,
        child_cutout,
        child_cutout_build,
        two_sided,
        two_sided_build,
    }
}

/// The alpha-tested depth fragment stage shared by the near and tuft casters.
fn cutout_fragment(shadow_shader: &wgpu::ShaderModule) -> Option<wgpu::FragmentState<'_>> {
    Some(wgpu::FragmentState {
        module: shadow_shader,
        entry_point: Some("fs_cutout"),
        compilation_options: Default::default(),
        targets: &[],
    })
}

/// Parent (horizon) caster: its fragment stage discards resident-owned columns.
fn build_parent_pipeline(device: &wgpu::Device, pipeline_layout: &wgpu::PipelineLayout,
    shadow_shader: &wgpu::ShaderModule, pipeline_cache: Option<&wgpu::PipelineCache>,
) -> wgpu::RenderPipeline {
    caster_pipeline(device, pipeline_layout, shadow_shader, pipeline_cache,
        "shadow gen pipeline", "vs_main", Some(wgpu::FragmentState {
            module: shadow_shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[],
        }), Some(wgpu::Face::Back))
}

/// Back-culled depth-only chunk caster for the far cascades and patches.
fn build_child_pipeline(device: &wgpu::Device, pipeline_layout: &wgpu::PipelineLayout,
    shadow_shader: &wgpu::ShaderModule, pipeline_cache: Option<&wgpu::PipelineCache>,
) -> wgpu::RenderPipeline {
    // Timed (only under `--render-telemetry`): eager at init, lazy on first shadow pass.
    crate::render::frame_pacer::time_pipeline("shadow child caster pipeline", || {
        caster_pipeline(device, pipeline_layout, shadow_shader, pipeline_cache,
            "shadow child caster pipeline", "vs_opaque", None, Some(wgpu::Face::Back))
    })
}

/// Back-culled alpha-tested caster for the near cascades (0-1).
fn build_near_cutout_pipeline(device: &wgpu::Device, pipeline_layout: &wgpu::PipelineLayout,
    shadow_shader: &wgpu::ShaderModule, pipeline_cache: Option<&wgpu::PipelineCache>,
) -> wgpu::RenderPipeline {
    caster_pipeline(device, pipeline_layout, shadow_shader, pipeline_cache,
        "shadow near caster pipeline", "vs_cutout", cutout_fragment(shadow_shader), Some(wgpu::Face::Back))
}

/// No-cull tuft caster for `DrawSlice::two_sided`.
fn build_two_sided_pipeline(device: &wgpu::Device, pipeline_layout: &wgpu::PipelineLayout,
    shadow_shader: &wgpu::ShaderModule, pipeline_cache: Option<&wgpu::PipelineCache>,
) -> wgpu::RenderPipeline {
    caster_pipeline(device, pipeline_layout, shadow_shader, pipeline_cache,
        "shadow two-sided tuft pipeline", "vs_cutout", cutout_fragment(shadow_shader), None)
}

/// One depth-only caster pipeline over the chunk vertex + draw transform layout.
#[allow(clippy::too_many_arguments)]
fn caster_pipeline(device: &wgpu::Device, pipeline_layout: &wgpu::PipelineLayout,
    shadow_shader: &wgpu::ShaderModule, pipeline_cache: Option<&wgpu::PipelineCache>,
    label: &str, vertex_entry: &str, fragment: Option<wgpu::FragmentState<'_>>, cull_mode: Option<wgpu::Face>,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(pipeline_layout),
        vertex: wgpu::VertexState {
            module: shadow_shader,
            entry_point: Some(vertex_entry),
            compilation_options: Default::default(),
            buffers: &[
                Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Vertex3>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 },
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 36, shader_location: 3 },
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32, offset: 52, shader_location: 4 },
                    ],
                }),
                Some(DrawTransform::LAYOUT),
            ],
        },
        fragment,
        primitive: wgpu::PrimitiveState {
            cull_mode,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: wgpu::DepthBiasState {
                constant: 2,
                slope_scale: 2.0,
                clamp: 0.0,
            },
        }),
        multisample: Default::default(),
        multiview_mask: None,
        cache: pipeline_cache,
    })
}

impl ShadowPipelines {
    /// The parent (horizon) caster, building it here on first use when lazy.
    fn parent_pipeline(&self) -> Option<&wgpu::RenderPipeline> {
        if let Some(built) = self.parent.get() {
            return Some(built);
        }
        let (device, layout, module, cache) = self.parent_build.as_ref()?;
        Some(self.parent.get_or_init(|| {
            let start = std::time::Instant::now();
            let build = || build_parent_pipeline(device, layout, module, cache.as_ref());
            // The horizon flag also logs the first-use build in the pipeline ledger
            // and, under `--render-telemetry`, as a lazy row in the frame pacer timings.
            let built = if crate::render::pipeline_cache::lazy_horizon_pipeline() {
                crate::render::frame_pacer::time_pipeline(SHADOW_PARENT_LABEL,
                    || crate::render::pipeline_cache::timed(SHADOW_PARENT_LABEL, true, build))
            } else {
                crate::render::frame_pacer::time_pipeline(SHADOW_PARENT_LABEL, build)
            };
            let ms_f64 = start.elapsed().as_secs_f64() * 1000.0;
            if crate::render::pipeline_cache::lazy_horizon_pipeline() {
                crate::render::pipeline_cache::note_horizon_built(ms_f64);
            }
            let ms = ms_f64 as f32;
            SHADOW_PARENT_PIPE_MS.store(ms.to_bits(), std::sync::atomic::Ordering::Relaxed);
            SHADOW_PARENT_PIPE.store(2, std::sync::atomic::Ordering::Relaxed);
            built
        }))
    }

    /// The far chunk caster, building it here on first use when lazy.
    fn child_pipeline(&self) -> Option<&wgpu::RenderPipeline> {
        if let Some(built) = self.child.get() {
            return Some(built);
        }
        let (device, layout, module, cache) = self.child_build.as_ref()?;
        Some(self.child.get_or_init(|| {
            let start = std::time::Instant::now();
            let built = build_child_pipeline(device, layout, module, cache.as_ref());
            let ms = (start.elapsed().as_secs_f64() * 1000.0) as f32;
            SHADOW_CHILD_PIPE_MS.store(ms.to_bits(), std::sync::atomic::Ordering::Relaxed);
            SHADOW_CHILD_PIPE.store(2, std::sync::atomic::Ordering::Relaxed);
            built
        }))
    }

    /// The near cutout pipeline, building it here on first use when lazy.
    fn child_cutout_pipeline(&self) -> Option<&wgpu::RenderPipeline> {
        if let Some(built) = self.child_cutout.get() {
            return Some(built);
        }
        let (device, layout, module, cache) = self.child_cutout_build.as_ref()?;
        Some(self.child_cutout.get_or_init(|| {
            let start = std::time::Instant::now();
            let built = crate::render::frame_pacer::time_pipeline(SHADOW_CUTOUT_LABEL,
                || build_near_cutout_pipeline(device, layout, module, cache.as_ref()));
            let ms = (start.elapsed().as_secs_f64() * 1000.0) as f32;
            SHADOW_CUTOUT_PIPE_MS.store(ms.to_bits(), std::sync::atomic::Ordering::Relaxed);
            SHADOW_CUTOUT_PIPE.store(2, std::sync::atomic::Ordering::Relaxed);
            built
        }))
    }

    /// The two-sided tuft pipeline, building it here on first use when lazy.
    fn two_sided_pipeline(&self) -> Option<&wgpu::RenderPipeline> {
        if let Some(built) = self.two_sided.get() {
            return Some(built);
        }
        let (device, layout, module, cache) = self.two_sided_build.as_ref()?;
        Some(self.two_sided.get_or_init(|| {
            let start = std::time::Instant::now();
            let built = crate::render::frame_pacer::time_pipeline(SHADOW_TUFT_LABEL,
                || build_two_sided_pipeline(device, layout, module, cache.as_ref()));
            let ms = (start.elapsed().as_secs_f64() * 1000.0) as f32;
            SHADOW_TUFT_PIPE_MS.store(ms.to_bits(), std::sync::atomic::Ordering::Relaxed);
            SHADOW_TUFT_PIPE.store(2, std::sync::atomic::Ordering::Relaxed);
            built
        }))
    }

    /// The patch-reset pipeline, building it here on first use when deferred.
    fn reset_pipeline(&self) -> Option<&wgpu::RenderPipeline> {
        if let Some(built) = self.reset.get() {
            return Some(built);
        }
        let (device, layout, module, cache) = self.reset_build.as_ref()?;
        Some(self.reset.get_or_init(|| {
            let start = std::time::Instant::now();
            // A prewarmed build from the first module is taken here (ms ~0);
            // after a shader reload it is stale, so this builds directly.
            let built = if SHADOW_RESET_PREWARM.load(std::sync::atomic::Ordering::Relaxed) == 1 {
                crate::render::pipeline_cache::timed(SHADOW_RESET_LABEL, true,
                    || build_shadow_reset_pipeline(device, layout, module, cache.as_ref()))
            } else {
                build_shadow_reset_pipeline(device, layout, module, cache.as_ref())
            };
            let ms = start.elapsed().as_secs_f64() * 1000.0;
            crate::render::pipeline_cache::note_shadow_reset_built(ms);
            if SHADOW_RESET_PIPE.load(std::sync::atomic::Ordering::Relaxed) == 1 {
                SHADOW_RESET_PIPE_MS.store((ms as f32).to_bits(), std::sync::atomic::Ordering::Relaxed);
                SHADOW_RESET_PIPE.store(2, std::sync::atomic::Ordering::Relaxed);
            }
            built
        }))
    }
}

/// Prewarm label of the shadow patch-reset pipeline (matches the first-use `timed` lookup).
const SHADOW_RESET_LABEL: &str = "shadow patch reset pipeline";

/// 0 = no reset prewarm queued, 1 = queued from the startup module, 2 = stale (module rebuilt).
static SHADOW_RESET_PREWARM: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// With `--prewarm-pipelines`, queue the deferred patch reset on the deferred
/// prewarm tier once; the first patch pass still builds it on a miss.
fn queue_shadow_reset_prewarm(cell: &std::sync::OnceLock<wgpu::RenderPipeline>, device: &wgpu::Device,
    pipeline_layout: &wgpu::PipelineLayout, shadow_shader: &wgpu::ShaderModule,
    pipeline_cache: Option<&wgpu::PipelineCache>,
) {
    use std::sync::atomic::Ordering::Relaxed;
    if !crate::render::pipeline_cache::prewarm_pipelines() {
        return;
    }
    if SHADOW_RESET_PREWARM.load(Relaxed) != 0 {
        SHADOW_RESET_PREWARM.store(2, Relaxed);
        return;
    }
    SHADOW_RESET_PREWARM.store(1, Relaxed);
    let (device, layout, module, cache) =
        (device.clone(), pipeline_layout.clone(), shadow_shader.clone(), pipeline_cache.cloned());
    crate::render::pipeline_cache::eager_tier(cell, SHADOW_RESET_LABEL, crate::render::pipeline_cache::TIER_DEFERRED, move || {
        let begin = std::time::Instant::now();
        let built = build_shadow_reset_pipeline(&device, &layout, &module, cache.as_ref());
        crate::render::pipeline_cache::note_shadow_reset_prewarmed(begin.elapsed().as_secs_f64() * 1000.0);
        built
    });
}

/// WebGPU copies depth only as whole subresources, so a partial clear is
/// a full-screen triangle at the far plane under a scissor rect.
fn build_shadow_reset_pipeline(device: &wgpu::Device, pipeline_layout: &wgpu::PipelineLayout,
    shadow_shader: &wgpu::ShaderModule, pipeline_cache: Option<&wgpu::PipelineCache>,
) -> wgpu::RenderPipeline {
    // Timed (only under `--render-telemetry`) on every path: eager, prewarm and first use.
    crate::render::frame_pacer::time_pipeline(SHADOW_RESET_LABEL, || device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("shadow patch reset pipeline"),
        layout: Some(pipeline_layout),
        vertex: wgpu::VertexState {
            module: shadow_shader,
            entry_point: Some("vs_depth_reset"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: None,
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        multiview_mask: None,
        cache: pipeline_cache,
    }))
}

impl ShadowRenderer {
    /// Development reload (`reload_shaders` with `include_shadow`): rebuilds every shadow
    /// pipeline from `source`. Any validation error keeps all old pipelines.
    pub fn reload_pipelines(&mut self, device: &wgpu::Device, source: String) -> Result<(), String> {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shadow shader (reloaded)"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shadow gen pipeline layout (reloaded)"),
            bind_group_layouts: &[Some(&self.gen_layout)],
            immediate_size: 0,
        });
        let built = build_shadow_pipelines(device, &layout, &module, None, false);
        if let Some(error) = pollster::block_on(scope.pop()) {
            return Err(error.to_string());
        }
        self.pipes = Some(built);
        // A reload during a deferred wait supersedes the queued build; report
        // it so shadow_stats never shows "pending" with pipelines in place.
        self.pipes_pending = None;
        SHADOW_PIPES_SOURCE.store(5, std::sync::atomic::Ordering::Relaxed);
        // Stored maps came from the old shader: redraw every layer.
        self.shadow_map_dirty = true;
        Ok(())
    }

    /// `--defer-shadow-pipelines`: takes the background build once it lands
    /// (and redraws every layer); after `SHADOW_PIPELINE_POLLS` frames without
    /// it, builds here so shadows never stay off. A no-op once built.
    fn poll_pipelines(&mut self) {
        if self.pipes.is_some() {
            return;
        }
        // Lazy: wait for a frame that draws something (a cascade, a patch or a
        // staged slice) so a frame with shadows idle never pays for the build.
        if self.pipes_pending.as_ref().is_some_and(|p| p.lazy) && !self.has_shadow_work() {
            SHADOW_LAZY_IDLE_FRAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return;
        }
        let Some(pending) = self.pipes_pending.as_mut() else { return };
        pending.polls = pending.polls.saturating_add(1);
        SHADOW_PIPES_WAIT_FRAMES.store(pending.polls, std::sync::atomic::Ordering::Relaxed);
        let mut source = 2;
        let lazy = pending.lazy;
        let prewarmed = if lazy { None }
            else { crate::render::pipeline_cache::poll_prewarmed::<ShadowPipelines>(SHADOW_PIPELINES_LABEL) };
        let built = prewarmed
            .or_else(|| (lazy || pending.polls >= SHADOW_PIPELINE_POLLS).then(|| {
                source = if lazy { 6 } else { 3 };
                crate::render::pipeline_cache::timed(SHADOW_PIPELINES_LABEL, true, || {
                    let module = pending.module.get(&pending.device);
                    build_shadow_pipelines(&pending.device, &pending.layout, module, pending.cache.as_ref(), lazy)
                })
            }));
        if let Some(built) = built {
            SHADOW_PIPES_SOURCE.store(source, std::sync::atomic::Ordering::Relaxed);
            self.pipes = Some(built);
            self.pipes_pending = None;
            self.shadow_map_dirty = true;
        }
    }

    /// True when this frame's shadow pass would draw: a full cascade, a patched
    /// layer or an unfinished staged slice.
    fn has_shadow_work(&self) -> bool {
        (0..CASCADE_COUNT).any(|i| self.renders_cascade(i))
            || self.frame_patches != 0
            || self.staged.as_ref().is_some_and(|s| !s.done)
    }

    pub fn new(device: &wgpu::Device, shadow_shader: &wgpu::ShaderModule,
        foliage: &super::foliage_atlas::Atlas, pipeline_cache: Option<&wgpu::PipelineCache>) -> Self {
        let module = crate::render::pipeline_cache::LazyShaderModule::ready("shadow shader", "", shadow_shader.clone());
        Self::new_lazy(device, &module, foliage, pipeline_cache)
    }

    /// As `new`, with a module that may still be uncompiled; deferred and lazy
    /// shadow builds compile it on their first build, eager builds here.
    pub fn new_lazy(device: &wgpu::Device, shadow_module: &crate::render::pipeline_cache::LazyShaderModule,
        foliage: &super::foliage_atlas::Atlas, pipeline_cache: Option<&wgpu::PipelineCache>) -> Self {
        let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shadow depth array"),
            size: wgpu::Extent3d {
                width: shadow_map_size(),
                height: shadow_map_size(),
                depth_or_array_layers: CASCADE_COUNT as u32 + 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });

        // The sampled array stops before the spare layer.
        let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            base_array_layer: 0,
            array_layer_count: Some(CASCADE_COUNT as u32),
            ..Default::default()
        });
        let spare_view = depth_tex.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2),
            base_array_layer: CASCADE_COUNT as u32,
            array_layer_count: Some(1),
            ..Default::default()
        });

        let layer_views = std::array::from_fn(|i| {
            depth_tex.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2),
                base_array_layer: i as u32,
                array_layer_count: Some(1),
                ..Default::default()
            })
        });

        let depth_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shadow sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });

        let gen_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shadow gen layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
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
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                    multisampled: false,
                },
                count: None,
            }, wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            }],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shadow gen pipeline layout"),
            bind_group_layouts: &[Some(&gen_layout)],
            immediate_size: 0,
        });

        // `--defer-shadow-pipelines`: a tier 0 prewarm job builds them and the
        // render polls; off (default) builds them here exactly as before.
        let mut pipes_pending = None;
        SHADOW_PIPES_WAIT_FRAMES.store(0, std::sync::atomic::Ordering::Relaxed);
        let pipes = if lazy_shadow_pipelines() && !crate::render::pipeline_cache::defer_shadow_pipelines() {
            pipes_pending = Some(PendingShadowPipelines {
                polls: 0,
                lazy: true,
                device: device.clone(),
                layout: pipeline_layout.clone(),
                module: shadow_module.clone(),
                cache: pipeline_cache.cloned(),
            });
            None
        } else if crate::render::pipeline_cache::defer_shadow_pipelines() {
            let (d, l, m, c) = (device.clone(), pipeline_layout.clone(), shadow_module.clone(), pipeline_cache.cloned());
            let queued = crate::render::pipeline_cache::queue_first_tier(SHADOW_PIPELINES_LABEL,
                move || build_shadow_pipelines(&d, &l, m.get(&d), c.as_ref(), false));
            if queued {
                pipes_pending = Some(PendingShadowPipelines {
                    polls: 0,
                    lazy: false,
                    device: device.clone(),
                    layout: pipeline_layout.clone(),
                    module: shadow_module.clone(),
                    cache: pipeline_cache.cloned(),
                });
                None
            } else {
                Some(crate::render::pipeline_cache::timed(SHADOW_PIPELINES_LABEL, false,
                    || build_shadow_pipelines(device, &pipeline_layout, shadow_module.get(device), pipeline_cache, false)))
            }
        } else {
            // Same build as before; only timed so the ledger has the synchronous baseline.
            Some(crate::render::pipeline_cache::timed(SHADOW_PIPELINES_LABEL, false,
                || build_shadow_pipelines(device, &pipeline_layout, shadow_module.get(device), pipeline_cache, false)))
        };
        SHADOW_PIPES_SOURCE.store(if pipes.is_some() { 1 } else { 4 }, std::sync::atomic::Ordering::Relaxed);

        let gen_buffer = || {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("shadow gen buffer"),
                size: std::mem::size_of::<ShadowGenUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let gen_bind_group = |buffer: &wgpu::Buffer| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("shadow gen bind group"),
                layout: &gen_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                }, wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&foliage.view),
                }, wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&foliage.sampler),
                }],
            })
        };
        let gen_buffers = std::array::from_fn(|_| gen_buffer());
        let gen_bind_groups = std::array::from_fn(|i| gen_bind_group(&gen_buffers[i]));
        let spare_gen_buffer = gen_buffer();
        let spare_gen_bind_group = gen_bind_group(&spare_gen_buffer);

        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("shadow uniform buffer"),
            size: std::mem::size_of::<ShadowUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            uniform_buffer,
            depth_view,
            depth_sampler,
            gen_buffers,
            gen_bind_groups,
            gen_written: [None; CASCADE_COUNT],
            depth_tex,
            spare_view,
            spare_gen_buffer,
            spare_gen_bind_group,
            spare_indirect: Default::default(),
            spare_slots: Vec::new(),
            staged: None,
            stage_request: None,
            uniform_dirty: false,
            #[cfg(test)]
            pipeline: pipes.as_ref().and_then(|p| p.parent_pipeline().cloned()).expect("tests build shadow pipelines synchronously"),
            #[cfg(test)]
            child_pipeline: pipes.as_ref().and_then(|p| p.child_pipeline().cloned()).expect("tests build shadow pipelines synchronously"),
            pipes,
            pipes_pending,
            gen_layout,
            layer_views,
            active_uniform: unsafe { std::mem::zeroed() },
            desired_uniform: unsafe { std::mem::zeroed() },
            shadow_map_dirty: true,
            last_mesh_revision: u64::MAX,
            pending_cascades: 0,
            urgent_cascades: 0,
            frame_cascades: 0,
            layer_causes: [0; CASCADE_COUNT],
            frame_trace: ShadowFrameTrace::default(),
            patch_columns: std::array::from_fn(|_| Vec::new()),
            patch_causes: [0; CASCADE_COUNT],
            frame_patches: 0,
            patch_rects: [[0; 4]; CASCADE_COUNT],
            patch_draws: std::array::from_fn(|_| Vec::new()),
            patch_parents: std::array::from_fn(|_| Vec::new()),
            caster_y_seen: (f32::INFINITY, f32::NEG_INFINITY),
            far_cursor: 1,
            frame_index: 0,
            throttled_mesh: 0,
            refit_deferred: [0; CASCADE_COUNT],
            single_budget_waits: [0; CASCADE_COUNT],
            deadband_center_m: [DVec3::ZERO; CASCADE_COUNT],
            deadband_frame: [0; CASCADE_COUNT],
            initialized: false,
            force_refresh: true,
            applied_radius_cull: cascade_radius_cull(),
            applied_caster_cap: caster_distance_cap(),
            applied_caster_limit: caster_cap_chunks(2),
            eye_m: DVec3::ZERO,
            far_drawn_eye_m: None,
            layer_drawn_eye_m: [None; CASCADE_COUNT],
            active_light_dirs: [Vec3::ZERO; CASCADE_COUNT],
            desired_light_dirs: [Vec3::ZERO; CASCADE_COUNT],
            active_casters: [Mat4::IDENTITY; CASCADE_COUNT],
            desired_casters: [Mat4::IDENTITY; CASCADE_COUNT],
            active_origins: [None; CASCADE_COUNT],
            desired_origin: CascadeView::IDENTITY.origin,
            surface_caster_ceiling: 0,
            cascade_centers: [DVec3::ZERO; CASCADE_COUNT],
            cascade_radii: [0.0; CASCADE_COUNT],
            draw_lists: std::array::from_fn(|_| Vec::new()),
            draw_list_keys: [None; CASCADE_COUNT],
            draw_list_sways: [true; CASCADE_COUNT],
            depth_keys: Vec::new(),
            wind_time: [0.0; 3],
            horizon_generation: u64::MAX,
            resident_coverage: ResidentCoverage::default(),
            parent_draw_lists: std::array::from_fn(|_| Vec::new()),
            draw_slots: std::array::from_fn(|_| Vec::new()),
            indirect: std::array::from_fn(|_| Default::default()),
            multidraw: false,
            tuft_marks: Vec::new(),
        }
    }

    pub fn update(
        &mut self,
        light_dir: Vec3,
        view: CascadeView,
        camera_near: f32,
        world_scale: f32,
    ) {
        let safe_dir = if light_dir.length_squared() > 1e-6 {
            light_dir.normalize()
        } else {
            Vec3::new(0.3, 1.0, 0.2).normalize()
        };
        let scale = world_scale.max(0.25);
        self.eye_m = view.eye_m;
        // Voxel habitats stream independently of ordinary ground chunks. Keep
        // upper structures out of the surface maps even while they are resident.
        // Align the ceiling to a chunk boundary for the depth-only child pass.
        let surface_caster_ceiling = if view.eye_m.y < crate::altitude::LOAD_STOP_M {
            let chunk_m = f64::from(CHUNK_SIZE) * f64::from(scale);
            (crate::altitude::LOAD_STOP_M / chunk_m).ceil() as i32 * CHUNK_SIZE
        } else {
            0
        };
        if self.surface_caster_ceiling != surface_caster_ceiling {
            self.surface_caster_ceiling = surface_caster_ceiling;
            self.force_refresh = true;
            self.shadow_map_dirty = true;
        }
        // Live radius-cull toggle: rebuild every layer so none keeps the other mode's casters.
        if self.applied_radius_cull != cascade_radius_cull() {
            self.applied_radius_cull = cascade_radius_cull();
            self.force_refresh = true;
            self.shadow_map_dirty = true;
            // The draw key omits the cull mode, so a still camera would reuse the old lists.
            self.draw_list_keys.fill(None);
        }
        if self.applied_caster_cap != caster_distance_cap() {
            self.applied_caster_cap = caster_distance_cap();
            self.force_refresh = true;
            self.shadow_map_dirty = true;
        }
        // Opt-in cap: when the pacer flips the far limit (32 <-> 24 chunks), stored
        // far layers hold the old ring; requeue them as coverage so widening is never deferred.
        let limit = caster_cap_chunks(2);
        if self.applied_caster_limit != limit {
            let was_on = self.applied_caster_limit.is_some();
            self.applied_caster_limit = limit;
            if was_on && limit.is_some() {
                const FAR: u8 = ((1u16 << CASCADE_COUNT) - 1) as u8 & !0b11;
                self.pending_cascades |= FAR;
                self.note_cause(FAR, CAUSE_COVERAGE);
                CASTER_CAP_LIMIT_CHANGES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
        let splits = cascade_splits(scale);
        for (slot, near) in LAYER_NEAR_EDGE_M.iter().zip(splits.iter()) {
            slot.store(near.to_bits(), std::sync::atomic::Ordering::Relaxed);
        }
        let origin_m = view.origin.voxel.as_dvec3() * f64::from(scale);

        let up = if safe_dir.y.abs() > 0.96 {
            Vec3::X
        } else {
            Vec3::Y
        };

        let mut cascades = [CascadeData {
            light_view_proj: Mat4::IDENTITY.to_cols_array_2d(),
            texel_size: 0.0,
            base_bias: 0.0,
            slope_bias: 0.0,
            far_plane: 0.0,
        }; CASCADE_COUNT];
        self.desired_light_dirs = [safe_dir; CASCADE_COUNT];
        self.desired_origin = view.origin;

        let projection_depth = projection_depth(view.inv_view_proj);
        for i in 0..CASCADE_COUNT {
            let ratio_near = (splits[i] - camera_near) / projection_depth;
            let ratio_far = (splits[i + 1] - camera_near) / projection_depth;
            let FrustumSlice { corners, center_m, radius } =
                frustum_slice(&view, ratio_near, ratio_far, origin_m);

            // Discontinuous camera jumps must not reuse shadow projections.
            if i == 0 && center_m.distance(self.cascade_centers[i]) > f64::from(radius.max(1.0) * 0.25) {
                self.force_refresh = true;
            }
            self.cascade_centers[i] = center_m;
            self.cascade_radii[i] = radius;

            // A camera pan does not change an existing world-space shadow.
            // Reuse its actual texture/matrix pair while every new receiver
            // still fits, rather than rerasterizing all four maps each frame.
            // A matrix from another render origin is in another frame.
            let same_frame = self.initialized
                && self.active_origins[i] == Some(view.origin)
                && self.active_uniform.world_scale == scale
                && (self.active_uniform.cascades[i].far_plane - splits[i + 1]).abs() < 1e-4;
            let covered = same_frame && covers_receivers(self.active_casters[i], &corners);
            if covered && safe_dir.distance_squared(self.active_light_dirs[i]) <= SUN_REUSE_DIST2 {
                cascades[i] = self.active_uniform.cascades[i];
                self.desired_light_dirs[i] = self.active_light_dirs[i];
                self.desired_casters[i] = self.active_casters[i];
                continue;
            }
            // Opt-in far deadband: outer layers past 64 m keep their stored
            // map under pacer pressure until the slice moves past 2 voxels and
            // 2 frames passed. Only with an unchanged frame, so the kept
            // matrix still matches its texture.
            if same_frame
                && !self.force_refresh
                && i >= 1
                && splits[i + 1] > FAR_DEADBAND_MIN_M * scale
                && super::frame_pacer::far_shadow_refit_deadband_active()
            {
                let shift = center_m.distance(self.deadband_center_m[i]);
                let frames = self.frame_index.wrapping_sub(self.deadband_frame[i]);
                if far_refit_deadband_hold(shift, f64::from(scale), frames) {
                    let counter = if covered { &FAR_DEADBAND_HELD_REFIT } else { &FAR_DEADBAND_HELD_UNCOVERED };
                    counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    cascades[i] = self.active_uniform.cascades[i];
                    self.desired_light_dirs[i] = self.active_light_dirs[i];
                    self.desired_casters[i] = self.active_casters[i];
                    continue;
                }
            }
            self.deadband_center_m[i] = center_m;
            self.deadband_frame[i] = self.frame_index;
            self.pending_cascades |= 1 << i;
            // Sun drift alone may wait for the rotation; lost coverage may not.
            if !covered {
                self.urgent_cascades |= 1 << i;
            }
            self.note_cause(1 << i, if covered { CAUSE_REFIT } else { CAUSE_UNCOVERED });

            let fit = fit_cascade(
                center_m,
                f64::from(radius),
                safe_dir.as_dvec3(),
                up.as_dvec3(),
                origin_m,
                f64::from(scale),
            );
            self.desired_casters[i] = fit.caster_view_proj.as_mat4();
            let texel_size = fit.texel_m as f32;
            let depth_range = (fit.far - fit.near) as f32;
            cascades[i] = CascadeData {
                light_view_proj: fit.light_view_proj.as_mat4().to_cols_array_2d(),
                texel_size: 1.0 / shadow_map_size() as f32,
                // Convert a small physical receiver bias to normalized depth.
                // Fixed depth biases over this 16km range detached shadows by metres.
                base_bias: (0.025 * scale + texel_size * 0.35) / depth_range,
                slope_bias: (0.06 * scale + texel_size * 1.5) / depth_range,
                far_plane: splits[i + 1],
            };
        }

        self.desired_uniform = ShadowUniform {
            cascades,
            cascade_count: CASCADE_COUNT as u32,
            blend_width: 8.0 * scale,
            world_scale: scale,
            _padding: 0,
        };

        if self.active_uniform.world_scale != self.desired_uniform.world_scale
            || self
                .active_uniform
                .cascades
                .iter()
                .zip(&cascades)
                .any(|(a, b)| (a.far_plane - b.far_plane).abs() > 0.01)
        {
            self.force_refresh = true;
        }
        // Each cascade compares against the matrix actually stored in its own
        // texture layer. Deferred layers never publish an unmatched matrix.
        for i in 0..CASCADE_COUNT {
            let a = &self.active_uniform.cascades[i].light_view_proj;
            let b = &self.desired_uniform.cascades[i].light_view_proj;
            let delta = a
                .iter()
                .flatten()
                .zip(b.iter().flatten())
                .map(|(x, y)| (x - y).abs())
                .fold(0.0f32, f32::max);
            if delta > SHADOW_UPDATE_EPSILON {
                // Urgency was decided by the fit above; a refit alone does not
                // justify redrawing a layer out of rotation.
                self.pending_cascades |= 1 << i;
                self.note_cause(1 << i, CAUSE_REFIT);
            }
        }
    }

    fn note_cause(&mut self, layers: u8, cause: u8) {
        for (i, causes) in self.layer_causes.iter_mut().enumerate() {
            if layers & (1 << i) != 0 {
                *causes |= cause;
            }
        }
    }

    /// What this frame's shadow pass redrew and why; see `CAUSE_*`.
    pub fn frame_trace(&self) -> ShadowFrameTrace {
        self.frame_trace
    }

    pub fn set_detail_wind(&mut self, time: f32, wind: [f32; 2]) {
        if self.wind_time != [time, wind[0], wind[1]]
            && (wind[0].abs() + wind[1].abs() + self.wind_time[1].abs() + self.wind_time[2].abs()) > 0.001
        {
            // Tuft shadows only belong to the two near cascades. Refresh both
            // with the same time as color/depth; distant cascades omit tufts.
            // A layer whose drawn list holds nothing that sways (a cave, bare
            // rock, open space) has the same depth at any wind time and is
            // left alone. A list that is unknown or about to change refreshes.
            let mut sway = 0u8;
            // Opt-in (`--pacer-skip-far-shadow-wind`): under pacer backpressure
            // at view 64, a sway-only redraw of a layer reaching past 64 m skips.
            let far_wind_skip = super::frame_pacer::pacer_skip_far_shadow_wind_active();
            if far_wind_skip {
                FAR_WIND_SKIP_ACTIVE_FRAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            for i in 0..2 {
                if self.pending_cascades & (1 << i) != 0 || self.draw_list_keys[i].is_none() {
                    sway |= 1 << i;
                } else if self.draw_list_sways[i]
                    && self.frame_index % wind_shadow_interval() as u64 == 0
                    && wind_stride_due(self.frame_index, i, wind_far_stride())
                {
                    if far_wind_skip
                        && i + 1 < CASCADE_COUNT
                        && layer_near_edge_m(i + 1) > FAR_WIND_SKIP_BEYOND_M
                        && far_wind_skip_take(i)
                    {
                        FAR_WIND_SKIPPED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    } else if super::frame_pacer::shadow_wind_throttle_active() && self.frame_index % WIND_THROTTLE_CADENCE != 0 {
                        WIND_THROTTLE_WIND_DEFERRED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    } else {
                        sway |= 1 << i;
                    }
                }
            }
            for i in 0..2 {
                if sway & (1 << i) != 0 {
                    far_wind_skip_reset(i);
                }
            }
            self.pending_cascades |= sway;
            // Both near layers follow the wind every frame: a second cascade
            // one wind step behind the receivers made canopy shadows flicker
            // across the cascade blend band while the camera moved.
            self.urgent_cascades |= sway;
            self.note_cause(sway, CAUSE_WIND);
        }
        self.wind_time = [time, wind[0], wind[1]];
    }

    /// Bit set of layers whose active caster volume reaches any of `columns`.
    /// A layer without a stored matrix counts as reached.
    fn layers_reaching(&self, columns: &[(i32, i32)]) -> u8 {
        let scale = self.active_uniform.world_scale.max(0.25);
        let mut reached = 0u8;
        for i in 0..CASCADE_COUNT {
            let Some(origin) = self.active_origins[i] else {
                reached |= 1 << i;
                continue;
            };
            let origin_m = origin.voxel.as_dvec3() * f64::from(scale);
            if columns.iter().any(|&c| column_reaches(self.active_casters[i], origin_m, scale, c)) {
                reached |= 1 << i;
            }
        }
        reached
    }

    pub fn set_horizon_source(&mut self, generation: u64, coverage: &ResidentCoverage) {
        let coverage_changed = self.resident_coverage != *coverage;
        if coverage_changed {
            self.draw_list_keys.fill(None);
        }
        if self.horizon_generation != generation {
            self.horizon_generation = generation;
            self.resident_coverage = *coverage;
            // A parent publication replaces parent casters in every layer
            // together. Do not retain shadows from an obsolete owner.
            self.shadow_map_dirty = true;
            self.force_refresh = true;
        } else if coverage_changed {
            let changed = self.resident_coverage.changed_columns(coverage);
            self.resident_coverage = *coverage;
            // An ownership handoff swaps parent and chunk casters in the
            // changed columns. Update the affected layers with the visible
            // handoff so neither an old map nor a partial redraw can keep
            // casting from the previous owner.
            let reached = self.layers_reaching(&changed);
            let scale = self.active_uniform.world_scale.max(0.25);
            if let Some(staged) = &self.staged {
                let origin_m = staged.origin.voxel.as_dvec3() * f64::from(scale);
                if changed.iter().any(|&c| column_reaches(staged.caster, origin_m, scale, c)) {
                    // Slices drawn so far hold the previous owner. Drop them and
                    // queue the refit again; the stored map is patched below.
                    let i = staged.cascade;
                    self.staged = None;
                    self.pending_cascades |= 1 << i;
                    self.note_cause(1 << i, CAUSE_COVERAGE);
                }
            }
            // A fitted far layer is thousands of draws, but the handoff covers
            // a few columns of it: redraw only the texels those columns can
            // shadow, in this same frame. Near and unfitted layers redraw whole.
            let mut whole = reached;
            // VOXEL_SHADOW_PATCH=0 restores whole-layer handoffs for same-exe A/B.
            static PATCHES: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            let patches = *PATCHES.get_or_init(|| std::env::var("VOXEL_SHADOW_PATCH").map_or(true, |v| v != "0"));
            for i in (2..CASCADE_COUNT).filter(|_| patches) {
                let Some(origin) = self.active_origins[i] else { continue };
                if reached & (1 << i) == 0 {
                    continue;
                }
                let origin_m = origin.voxel.as_dvec3() * f64::from(scale);
                let caster = self.active_casters[i];
                let columns = &mut self.patch_columns[i];
                columns.extend(changed.iter().copied().filter(|&c| column_reaches(caster, origin_m, scale, c)));
                // Paused frames do not draw; do not let a backlog grow unbounded.
                if columns.len() <= PATCH_MAX_COLUMNS {
                    whole &= !(1 << i);
                    self.patch_causes[i] |= CAUSE_COVERAGE;
                } else {
                    columns.clear();
                    self.patch_causes[i] = 0;
                }
            }
            self.pending_cascades |= whole;
            self.urgent_cascades |= whole;
            self.note_cause(whole, CAUSE_COVERAGE);
        }
    }

    /// Turns queued ownership columns into scissored patches of the stored
    /// far maps, or into whole redraws when the patch would cover most of
    /// the layer. Run after `apply_update_if_needed`, with this frame's casters.
    fn plan_patches(&mut self, cache: &ChunkCache, horizon: Option<&GpuMesh>) {
        self.frame_patches = 0;
        if self.patch_columns.iter().all(Vec::is_empty) {
            return;
        }
        let scale = self.active_uniform.world_scale.max(0.25);
        // Vertical extent of every caster: an orthographic light smears a
        // column along the sun, so its texel footprint depends on its height.
        let mut y_range = self.caster_y_seen;
        let chunk_m = CHUNK_SIZE as f32 * scale;
        for (_, members) in cache.published_column_members() {
            for coord in members {
                y_range.0 = y_range.0.min(coord.y as f32 * chunk_m);
                y_range.1 = y_range.1.max((coord.y + 1) as f32 * chunk_m);
            }
        }
        for page in horizon.map_or(&[][..], |mesh| &mesh.pages[..]) {
            for batch in &page.batches {
                let (low, high) = batch.y_range();
                y_range = (y_range.0.min(low), y_range.1.max(high));
            }
        }
        self.caster_y_seen = y_range;
        if y_range.0 > y_range.1 {
            for columns in &mut self.patch_columns {
                columns.clear();
            }
            self.patch_causes = [0; CASCADE_COUNT];
            return;
        }
        let size = shadow_map_size() as f64;
        for i in 0..CASCADE_COUNT {
            let columns = std::mem::take(&mut self.patch_columns[i]);
            // Mesh-only patches (`queue_mesh_patches`) fall back sooner.
            let cause = match std::mem::take(&mut self.patch_causes[i]) {
                0 => CAUSE_COVERAGE,
                c => c,
            };
            let max_area = if cause == CAUSE_MESH { MESH_PATCH_MAX_AREA } else { PATCH_MAX_AREA };
            let Some(origin) = self.active_origins[i].filter(|_| !columns.is_empty()) else { continue };
            if self.renders_cascade(i) {
                continue;
            }
            let origin_m = origin.voxel.as_dvec3() * f64::from(scale);
            let matrix = Mat4::from_cols_array_2d(&self.active_uniform.cascades[i].light_view_proj).as_dmat4();
            let span = f64::from(chunk_m);
            let (mut lo, mut hi) = (glam::DVec2::splat(f64::INFINITY), glam::DVec2::splat(f64::NEG_INFINITY));
            for &(x, z) in &columns {
                for corner in 0..8 {
                    let p = DVec3::new(
                        (f64::from(x) + f64::from(corner & 1)) * span,
                        f64::from(if corner & 2 == 0 { y_range.0 } else { y_range.1 }),
                        (f64::from(z) + f64::from((corner >> 2) & 1)) * span,
                    ) - origin_m;
                    let ndc = matrix.project_point3(p).truncate();
                    lo = lo.min(ndc);
                    hi = hi.max(ndc);
                }
            }
            // NDC y points up, texel rows down. Pad by the caster pipeline's
            // slope bias reach and a texel of rasterisation slack.
            let x0 = ((lo.x * 0.5 + 0.5) * size - PATCH_PAD_TEXELS).floor().clamp(0.0, size);
            let x1 = ((hi.x * 0.5 + 0.5) * size + PATCH_PAD_TEXELS).ceil().clamp(0.0, size);
            let y0 = ((0.5 - hi.y * 0.5) * size - PATCH_PAD_TEXELS).floor().clamp(0.0, size);
            let y1 = ((0.5 - lo.y * 0.5) * size + PATCH_PAD_TEXELS).ceil().clamp(0.0, size);
            if x1 <= x0 || y1 <= y0 {
                continue;
            }
            if (x1 - x0) * (y1 - y0) > max_area * size * size {
                // Most of the layer: one whole redraw with the stored fit.
                if cause == CAUSE_MESH {
                    MESH_PATCH_AREA_FALLBACKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                self.frame_cascades |= 1 << i;
                self.frame_trace.layers |= 1 << i;
                self.frame_trace.causes |= cause;
                continue;
            }
            // Planes of the caster volume narrowed to the rect select every
            // caster that can write a texel inside it.
            let to_ndc = |t: f64| t / size * 2.0 - 1.0;
            let (nx0, nx1) = (to_ndc(x0), to_ndc(x1));
            let (ny0, ny1) = (-to_ndc(y1), -to_ndc(y0));
            let narrow = glam::DMat4::from_cols(
                glam::DVec4::new(2.0 / (nx1 - nx0), 0.0, 0.0, 0.0),
                glam::DVec4::new(0.0, 2.0 / (ny1 - ny0), 0.0, 0.0),
                glam::DVec4::Z,
                glam::DVec4::new(-(nx1 + nx0) / (nx1 - nx0), -(ny1 + ny0) / (ny1 - ny0), 0.0, 1.0),
            );
            let caster = (narrow * self.active_casters[i].as_dmat4()).as_mat4();
            let (draws, parents) = self.cull_lists(cache, horizon, matrix.as_mat4(), caster, origin, i);
            self.patch_draws[i] = draws;
            self.patch_parents[i] = parents;
            self.patch_rects[i] = [x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32];
            self.frame_patches |= 1 << i;
            self.frame_trace.patched |= 1 << i;
            self.frame_trace.causes |= cause;
        }
    }

    /// `shadow_mesh_patch` (assets/systems.ron, default off): a mesh change of
    /// at most `MESH_PATCH_MAX_COLUMNS` columns queues scissored patches of the
    /// fitted far layers it reaches instead of whole redraws. Returns the
    /// layers queued; the rest redraw whole as before.
    fn queue_mesh_patches(&mut self, reached: u8, changed_columns: Option<&[(i32, i32)]>) -> u8 {
        let Some(columns) = changed_columns.filter(|c| !c.is_empty() && c.len() <= MESH_PATCH_MAX_COLUMNS) else { return 0 };
        if !self.initialized || self.force_refresh || !mesh_patch_on() {
            return 0;
        }
        let scale = self.active_uniform.world_scale.max(0.25);
        let staged = self.staged.as_ref().map(|s| s.cascade);
        let mut patched = 0;
        for i in 2..CASCADE_COUNT {
            if reached & (1 << i) == 0 || staged == Some(i) || self.pending_cascades & (1 << i) != 0 {
                continue;
            }
            let Some(origin) = self.active_origins[i] else { continue };
            let origin_m = origin.voxel.as_dvec3() * f64::from(scale);
            let caster = self.active_casters[i];
            let queue = &mut self.patch_columns[i];
            queue.extend(columns.iter().copied().filter(|&c| column_reaches(caster, origin_m, scale, c)));
            if queue.len() <= PATCH_MAX_COLUMNS {
                self.patch_causes[i] |= CAUSE_MESH;
                patched |= 1 << i;
                MESH_PATCH_QUEUED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            } else {
                // Queued handoff columns are dropped too: redraw promptly.
                queue.clear();
                self.patch_causes[i] = 0;
                self.urgent_cascades |= 1 << i;
            }
        }
        patched
    }

    /// Whether cascade `i` draws anything this frame (whole or patch); for GPU timing.
    pub fn times_cascade(&self, i: usize) -> bool {
        (self.frame_cascades | self.frame_patches) & (1 << i) != 0
    }

    /// `changed_columns` are the caster columns changed since the revision this
    /// renderer last applied; `None` means the change is unattributed and every
    /// layer redraws.
    pub fn apply_update_if_needed(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        mesh_revision: u64,
        changed_columns: Option<&[(i32, i32)]>,
    ) -> bool {
        const ALL: u8 = (1 << CASCADE_COUNT) - 1;
        if self.shadow_map_dirty {
            self.pending_cascades |= ALL;
            self.note_cause(ALL, CAUSE_FORCE);
            self.throttled_mesh = 0;
        } else if self.last_mesh_revision != mesh_revision {
            // A layer whose caster volume misses every changed column keeps its
            // map: its stored depth came from casters that did not change.
            let reached = match changed_columns {
                Some(columns) if self.initialized => self.layers_reaching(columns),
                _ => ALL,
            };
            let patched = self.queue_mesh_patches(reached, changed_columns);
            let mut whole = reached & !patched;
            // Opt-in throttle: over budget, outer-layer whole redraws wait for
            // the 4-frame cadence; the near layer and first draws never wait.
            if self.initialized
                && super::frame_pacer::shadow_wind_throttle_active()
                && self.frame_index % WIND_THROTTLE_CADENCE != 0
            {
                let held = whole & !1 & !self.pending_cascades;
                if held != 0 {
                    WIND_THROTTLE_MESH_DEFERRED.fetch_add(u64::from(held.count_ones()), std::sync::atomic::Ordering::Relaxed);
                }
                self.throttled_mesh |= held;
                whole &= !held;
            }
            self.pending_cascades |= whole;
            self.note_cause(whole, CAUSE_MESH);
        }
        if self.throttled_mesh != 0
            && (self.frame_index % WIND_THROTTLE_CADENCE == 0 || !super::frame_pacer::shadow_wind_throttle_active())
        {
            let held = std::mem::take(&mut self.throttled_mesh);
            self.pending_cascades |= held;
            self.note_cause(held, CAUSE_MESH);
        }
        // The finished previous frame (whole, staged and patch plans included) enters the ring.
        if self.frame_index != 0 {
            record_ring(self.frame_trace);
        }
        self.frame_trace = ShadowFrameTrace::default();
        // The revision has been consumed into pending work even if this frame
        // only stages a distant layer or no layer reaches the changed columns.
        // Re-reading it next frame would continually requeue the same change.
        self.last_mesh_revision = mesh_revision;
        self.frame_cascades = 0;
        self.frame_patches = 0;
        self.frame_index = self.frame_index.wrapping_add(1);
        self.stage_request = None;
        self.install_staged_if_done(encoder);
        // Queued ownership patches draw this frame (`plan_patches`).
        let patches = self.patch_columns.iter().any(|columns| !columns.is_empty());
        if self.pending_cascades == 0 {
            return self.uniform_dirty || self.staged.is_some() || patches;
        }
        if !self.initialized || self.force_refresh {
            self.frame_cascades = ALL;
            self.staged = None;
            self.frame_trace.causes |= CAUSE_FORCE;
        } else {
            self.frame_cascades = self.pending_cascades & (1 | self.urgent_cascades);
            // Opt-in cap: at most one outer (>= 2) full-layer redraw per frame;
            // force-caused layers stay immediate. Held layers remain pending.
            if super::frame_pacer::adaptive_shadow_cascades() {
                let outer = self.frame_cascades & !0b11;
                let forced = (2..CASCADE_COUNT)
                    .filter(|&i| outer & (1 << i) != 0 && self.layer_causes[i] & CAUSE_FORCE != 0)
                    .fold(0u8, |bits, i| bits | (1 << i));
                let rest = outer & !forced;
                let keep = if forced != 0 { 0 } else { rest & rest.wrapping_neg() };
                let held = rest & !keep;
                if held != 0 {
                    ADAPTIVE_LAYERS_CAPPED.fetch_add(u64::from(held.count_ones()), std::sync::atomic::Ordering::Relaxed);
                    self.frame_cascades &= !held;
                    self.frame_trace.adaptive_held |= held;
                }
            }
            // Opt-in budget: one whole layer per frame, lowest cascade first
            // (cascade 0 is the near ring). Held layers stay pending; outer ones
            // reach the staged path below. Force-caused layers stay immediate.
            let single_budget = super::frame_pacer::shadow_single_cascade_budget();
            if single_budget {
                let bits = self.frame_cascades;
                let forced = (0..CASCADE_COUNT).any(|i| bits & (1 << i) != 0 && self.layer_causes[i] & CAUSE_FORCE != 0);
                if forced && bits.count_ones() > 1 {
                    SINGLE_BUDGET_FORCED_BYPASS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                let (mut keep, mut held) = single_budget_pick(bits, forced);
                // Bounded wait: a layer held SINGLE_BUDGET_MAX_WAIT frames draws now.
                let aged = single_budget_age(keep, held, &mut self.single_budget_waits);
                if aged != 0 {
                    SINGLE_BUDGET_AGED.fetch_add(u64::from(aged.count_ones()), std::sync::atomic::Ordering::Relaxed);
                    keep |= aged;
                    held &= !aged;
                    self.frame_cascades = keep;
                }
                if held != 0 {
                    SINGLE_BUDGET_HELD.fetch_add(u64::from(held.count_ones()), std::sync::atomic::Ordering::Relaxed);
                    SINGLE_BUDGET_FRAMES_HELD.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    self.frame_cascades = keep;
                    self.frame_trace.adaptive_held |= held;
                    // Held outer layers dirty only by mesh/coverage drop urgency,
                    // so the rotation stages them instead of a later whole redraw.
                    let demote = (2..CASCADE_COUNT)
                        .filter(|&i| held & (1 << i) != 0)
                        .filter(|&i| {
                            let c = self.layer_causes[i];
                            c != 0 && c & !(CAUSE_MESH | CAUSE_COVERAGE) == 0
                        })
                        .fold(0u8, |bits, i| bits | (1 << i));
                    if demote != 0 {
                        SINGLE_BUDGET_DEMOTED.fetch_add(u64::from(demote.count_ones()), std::sync::atomic::Ordering::Relaxed);
                        self.urgent_cascades &= !demote;
                    }
                }
            }
            // Opt-in (`far_shadow_cascade_pacer_throttle`): under GPU pressure at
            // view 64, non-forced far layers (>= 2) wait for even frames.
            let far_throttle = super::frame_pacer::far_shadow_cascade_throttle_active();
            if far_throttle {
                FAR_THROTTLE_ACTIVE_FRAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let held = far_throttle_hold(self.frame_cascades, &self.layer_causes, self.frame_index);
                if self.frame_index % 2 == 1 {
                    let far = self.frame_cascades & !0b11 & !held;
                    FAR_THROTTLE_FORCED_BYPASS.fetch_add(u64::from(far.count_ones()), std::sync::atomic::Ordering::Relaxed);
                }
                if held != 0 {
                    far_throttle_count(held, &self.layer_causes);
                    self.frame_cascades &= !held;
                    self.frame_trace.adaptive_held |= held;
                }
            }
            // Opt-in (`--pacer-outer-shadow-stride`): under GPU pressure at view
            // 64, non-forced layers starting beyond 64 m redraw every Nth frame.
            let outer_stride = super::frame_pacer::pacer_outer_shadow_stride_active();
            if outer_stride != 0 {
                OUTER_STRIDE_ACTIVE_FRAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let (held, forced) = outer_stride_hold(self.frame_cascades, &self.layer_causes, self.frame_index, outer_stride);
                OUTER_STRIDE_FORCED_BYPASS.fetch_add(u64::from(forced.count_ones()), std::sync::atomic::Ordering::Relaxed);
                if held != 0 {
                    OUTER_STRIDE_DEFERRED.fetch_add(u64::from(held.count_ones()), std::sync::atomic::Ordering::Relaxed);
                    self.frame_cascades &= !held;
                    self.frame_trace.adaptive_held |= held;
                }
            }
            if self.frame_cascades.count_ones() > 1 {
                MULTI_LAYER_FRAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            // A staged layer that is now urgent, or whose frame moved, redraws
            // in full instead; the partial map is dropped.
            if let Some(staged) = &self.staged
                && (self.frame_cascades & (1 << staged.cascade) != 0
                    || staged.origin != self.desired_origin
                    || self.desired_uniform.world_scale != self.active_uniform.world_scale)
            {
                self.staged = None;
            }
            // Fairly rotate the outer cascades: continuous uploads cannot
            // starve a distant layer. While chunks stream in, every upload
            // reaches the far layers, and a far layer is thousands of draws,
            // so one far layer at a time is staged across frames instead.
            // Sealed underground (opt-in) leaves far layers pending; they stage on surfacing.
            if self.staged.is_none() && !sealed_skip() && self.frame_index % (if super::terrain_lean() { 2 } else { 1 }) == 0 {
                for _ in 1..CASCADE_COUNT {
                    let i = self.far_cursor;
                    self.far_cursor = 1 + i % (CASCADE_COUNT - 1);
                    if self.pending_cascades & (1 << i) != 0 && self.frame_cascades & (1 << i) == 0 {
                        // Single-cascade budget: a whole-layer pick (cascade 1)
                        // waits while another whole layer draws this frame.
                        if single_budget && i < 2 && self.frame_cascades != 0 {
                            if self.single_budget_waits[i] + 1 < SINGLE_BUDGET_MAX_WAIT {
                                self.single_budget_waits[i] += 1;
                                SINGLE_BUDGET_NEAR_WAITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                continue;
                            }
                            // Waited the cap: draws alongside this frame's layer.
                            SINGLE_BUDGET_AGED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                        if single_budget && i < 2 {
                            self.single_budget_waits[i] = 0;
                        }
                        // Opt-in cap: a far layer pending only for wind/refit
                        // waits on odd frames; force/uncovered/mesh/coverage never wait.
                        if far_throttle && far_throttle_hold(1 << i, &self.layer_causes, self.frame_index) != 0 {
                            far_throttle_count(1 << i, &self.layer_causes);
                            continue;
                        }
                        if outer_stride != 0
                            && outer_stride_hold(1 << i, &self.layer_causes, self.frame_index, outer_stride).0 != 0
                        {
                            OUTER_STRIDE_DEFERRED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            continue;
                        }
                        let soft = self.layer_causes[i];
                        if i >= 2
                            && caster_distance_cap()
                            && soft != 0
                            && soft & !(CAUSE_WIND | CAUSE_REFIT) == 0
                            && self.frame_index % 2 == 1
                        {
                            CASTER_CAP_DEFERRED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            continue;
                        }
                        // Opt-in: over budget, a refit-only outer layer waits up to 4 frames.
                        if i >= 2
                            && soft == CAUSE_REFIT
                            && self.refit_deferred[i] < ADAPTIVE_REFIT_MAX_DEFER
                            && super::frame_pacer::adaptive_shadow_cascades_over_budget()
                        {
                            self.refit_deferred[i] += 1;
                            self.frame_trace.adaptive_held |= 1 << i;
                            ADAPTIVE_REFIT_DEFERRED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            continue;
                        }
                        self.refit_deferred[i] = 0;
                        if self.far_dirty_gate_holds(i, soft) {
                            // Opt-in dirty gate: nothing in this layer changed enough to redraw.
                            self.pending_cascades &= !(1 << i);
                            self.layer_causes[i] = 0;
                            super::frame_pacer::record_shadow_far_dirty_gate_skip(i);
                            continue;
                        }
                        self.layer_drawn_eye_m[i] = Some(self.eye_m);
                        if i == CASCADE_COUNT - 1 && self.far_cadence_holds(soft) {
                            // Opt-in cadence: the stored far depth and matrix stay published.
                            FAR_CASCADE_SKIPPED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            continue;
                        }
                        if i == CASCADE_COUNT - 1 {
                            self.far_drawn_eye_m = Some(self.eye_m);
                        }
                        if self.initialized && i >= 2 {
                            if single_budget {
                                // Outer layer routed to the staged path under the budget.
                                SINGLE_BUDGET_STAGED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            }
                            self.stage_request = Some(i);
                            self.pending_cascades &= !(1 << i);
                            self.urgent_cascades &= !(1 << i);
                            self.frame_trace.staged = Some(i as u8);
                            self.frame_trace.causes |= std::mem::take(&mut self.layer_causes[i]);
                        } else {
                            self.frame_cascades |= 1 << i;
                        }
                        break;
                    }
                }
            }
        }
        if self.frame_cascades == 0 {
            return self.uniform_dirty || self.stage_request.is_some() || self.staged.is_some() || patches;
        }
        self.active_uniform.cascade_count = self.desired_uniform.cascade_count;
        self.active_uniform.world_scale = self.desired_uniform.world_scale;
        self.active_uniform.blend_width = self.desired_uniform.blend_width;
        for i in 0..CASCADE_COUNT {
            if !self.renders_cascade(i) {
                continue;
            }
            self.active_uniform.cascades[i] = self.desired_uniform.cascades[i];
            self.active_light_dirs[i] = self.desired_light_dirs[i];
            self.active_casters[i] = self.desired_casters[i];
            self.active_origins[i] = Some(self.desired_origin);
        }
        self.uniform_dirty = true;
        self.frame_trace.layers = self.frame_cascades;
        for i in 0..CASCADE_COUNT {
            if self.frame_cascades & (1 << i) != 0 {
                self.frame_trace.causes |= std::mem::take(&mut self.layer_causes[i]);
                self.layer_drawn_eye_m[i] = Some(self.eye_m);
            }
        }
        DRAWN_FRAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        DRAWN_LAYERS.fetch_add(self.frame_trace.layers.count_ones(), std::sync::atomic::Ordering::Relaxed);
        LAST_TRACE.store(
            u32::from(self.frame_trace.layers) | (u32::from(self.frame_trace.causes) << 8),
            std::sync::atomic::Ordering::Relaxed,
        );
        self.pending_cascades &= !self.frame_cascades;
        self.urgent_cascades &= !self.frame_cascades;
        self.shadow_map_dirty = false;
        self.initialized = true;
        self.force_refresh = false;
        true
    }

    /// Opt-in far cadence: true when the farthest layer, pending only for
    /// wind/refit, may keep its stored map this frame. Cadence 1 never holds.
    fn far_cadence_holds(&self, soft: u8) -> bool {
        let cadence = u64::from(far_cascade_cadence());
        if cadence <= 1 || soft == 0 || soft & !(CAUSE_WIND | CAUSE_REFIT) != 0 {
            return false;
        }
        if self.frame_index % cadence == 0 {
            return false;
        }
        let far = CASCADE_COUNT - 1;
        let Some(drawn_eye) = self.far_drawn_eye_m else { return false };
        if drawn_eye.distance(self.eye_m) > FAR_CADENCE_MOVE_M {
            return false;
        }
        self.desired_light_dirs[far].dot(self.active_light_dirs[far]) >= FAR_CADENCE_SUN_DOT
    }

    /// Opt-in far dirty gate: true when layer `i >= 1`, pending only for a
    /// refit, stays within 0.001 rad of sun and 2 m of camera since its last draw.
    fn far_dirty_gate_holds(&self, i: usize, soft: u8) -> bool {
        if i == 0 || !shadow_far_cascade_dirty_gate() || self.force_refresh {
            return false;
        }
        if shadow_far_dirty_gate_beyond_64m() && layer_near_edge_m(i) < DIRTY_GATE_BEYOND_M {
            // Kept live only because it covers ground inside 64 m: count the hold given up.
            if soft == CAUSE_REFIT && self.far_dirty_gate_within(i) {
                super::frame_pacer::record_shadow_far_dirty_gate_near_release(i);
            }
            return false;
        }
        if soft & (CAUSE_MESH | CAUSE_COVERAGE) != 0 {
            // A chunk edit or handoff hit this layer's bounds: always redraw.
            if self.far_dirty_gate_within(i) {
                super::frame_pacer::record_shadow_far_dirty_gate_edit_release();
            }
            return false;
        }
        soft == CAUSE_REFIT && self.far_dirty_gate_within(i)
    }

    /// Sun within 0.001 rad and camera within 2 m of layer `i`'s last draw.
    fn far_dirty_gate_within(&self, i: usize) -> bool {
        let Some(drawn_eye) = self.layer_drawn_eye_m.get(i).copied().flatten() else { return false };
        if drawn_eye.distance(self.eye_m) >= DIRTY_GATE_MOVE_M {
            return false;
        }
        match (self.desired_light_dirs.get(i), self.active_light_dirs.get(i)) {
            (Some(desired), Some(active)) => desired.dot(*active) >= DIRTY_GATE_SUN_DOT,
            _ => false,
        }
    }

    /// Publish the depth and its projection in the same frame.
    fn install_staged_if_done(&mut self, encoder: &mut wgpu::CommandEncoder) {
        let Some(staged) = self.staged.take_if(|s| s.done) else { return };
        let i = staged.cascade;
        let layer = |z: u32| wgpu::TexelCopyTextureInfo {
            texture: &self.depth_tex,
            mip_level: 0,
            origin: wgpu::Origin3d { x: 0, y: 0, z },
            aspect: wgpu::TextureAspect::DepthOnly,
        };
        encoder.copy_texture_to_texture(
            layer(CASCADE_COUNT as u32),
            layer(i as u32),
            wgpu::Extent3d { width: shadow_map_size(), height: shadow_map_size(), depth_or_array_layers: 1 },
        );
        self.active_uniform.cascades[i] = staged.data;
        self.active_light_dirs[i] = staged.light_dir;
        self.active_casters[i] = staged.caster;
        self.active_origins[i] = Some(staged.origin);
        self.uniform_dirty = true;
    }

    /// Draws of the slice the staged layer renders this frame.
    fn staged_slice(&self) -> Option<&[glam::IVec3]> {
        let staged = self.staged.as_ref().filter(|s| !s.done)?;
        let end = (staged.next + staged.slice).min(staged.draws.len());
        Some(&staged.draws[staged.next..end])
    }

    pub fn renders_cascade(&self, i: usize) -> bool {
        self.frame_cascades & (1 << i) != 0 && !sealed_skip()
    }
    /// Takes draw-offset slots for this frame's cascade lists.
    ///
    /// Also writes indirect arguments when multi-draw is active. Call after
    /// `build_cascade_draw_lists` and before `offsets` is uploaded.
    pub fn prepare_draws(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        cache: &ChunkCache,
        offsets: &mut DrawOffsets,
        chart_pitch: f32,
        transform: impl Fn(glam::IVec3) -> DrawTransform,
    ) {
        self.multidraw = super::streaming::indirect_draws::active();
        // List building may promote a small staged request to a full redraw.
        // Upload both uniforms only after that decision so they share a fit.
        if self.uniform_dirty {
            queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&self.active_uniform));
            self.uniform_dirty = false;
        }
        for i in 0..CASCADE_COUNT {
            if !self.times_cascade(i) {
                continue;
            }
            // A patch redraws part of the stored map with its stored fit.
            let patch = !self.renders_cascade(i);
            let origin = self.active_origins[i].unwrap_or(self.desired_origin);
            let gen_uni = ShadowGenUniform {
                light_view_proj: self.active_uniform.cascades[i].light_view_proj,
                world_scale: self.active_uniform.world_scale,
                time: if i < 2 { self.wind_time[0] } else { -1.0 },
                wind: [self.wind_time[1], self.wind_time[2]],
                resident_coverage: self.resident_coverage,
                render_origin: origin.voxel.extend(self.surface_caster_ceiling).to_array(),
                chart: [chart_pitch, 0.0, 0.0, 0.0],
            };
            let same = self.gen_written[i]
                .as_ref()
                .is_some_and(|w| bytemuck::bytes_of(w) == bytemuck::bytes_of(&gen_uni));
            if !same {
                queue.write_buffer(&self.gen_buffers[i], 0, bytemuck::bytes_of(&gen_uni));
                self.gen_written[i] = Some(gen_uni);
            }
            self.draw_slots[i].clear();
            let mut slot_of = |c| offsets.slot(c, || transform(c));
            let list = if patch { &self.patch_draws[i] } else { &self.draw_lists[i] };
            // Opt-in `--pacer-shadow-cutout-cull` on the multidraw path: cascade 1
            // under view-64 backpressure leaves tufts past 64 m (+ half-diagonal)
            // out of its two-sided lane; opaque runs and nearer tufts unchanged.
            let scale = f64::from(self.active_uniform.world_scale);
            let cut_range = if self.multidraw && i == 1 && !patch && scale > 0.0 {
                crate::render::frame_pacer::pacer_shadow_cutout_range_m(CHUNK_SIZE as f32 * self.active_uniform.world_scale)
            } else {
                0.0
            };
            if self.multidraw && cut_range > 0.0 {
                let cut = (self.eye_m / scale, f64::from(cut_range) / scale);
                let tufts = self.indirect[i].prepare_grouped_cut(device, queue, cache, list.iter().copied(), slot_of, cut);
                crate::render::frame_pacer::note_pacer_shadow_cutout_culled(0, tufts);
            } else if self.multidraw {
                // Only cascades 0 and 1 draw tuft casters (`render`, `render_patches`).
                self.indirect[i].prepare_grouped(device, queue, cache, list.iter().copied(), slot_of, i < 2);
            } else {
                self.draw_slots[i].extend(list.iter().map(|&c| slot_of(c)));
            }
        }
        if let Some(staged) = self.staged.as_ref().filter(|s| !s.done) {
            if staged.next == 0 {
                let gen_uni = ShadowGenUniform {
                    light_view_proj: staged.data.light_view_proj,
                    world_scale: self.active_uniform.world_scale,
                    time: -1.0,
                    wind: [self.wind_time[1], self.wind_time[2]],
                    resident_coverage: self.resident_coverage,
                    render_origin: staged.origin.voxel.extend(self.surface_caster_ceiling).to_array(),
                    chart: [chart_pitch, 0.0, 0.0, 0.0],
                };
                queue.write_buffer(&self.spare_gen_buffer, 0, bytemuck::bytes_of(&gen_uni));
            }
            let end = (staged.next + staged.slice).min(staged.draws.len());
            let slice = &staged.draws[staged.next..end];
            let mut slot_of = |c| offsets.slot(c, || transform(c));
            self.spare_slots.clear();
            if self.multidraw {
                // The staged pass never draws tuft casters (`render_staged`).
                self.spare_indirect.prepare_grouped(device, queue, cache, slice.iter().copied(), slot_of, false);
            } else {
                self.spare_slots.extend(slice.iter().map(|&c| slot_of(c)));
            }
        }
    }

    /// Cascade 0's pipeline and bind group, its uniform set to `light_view_proj`.
    #[cfg(test)]
    pub(in crate::render) fn test_cascade(
        &self,
        queue: &wgpu::Queue,
        light_view_proj: Mat4,
    ) -> (&wgpu::RenderPipeline, &wgpu::BindGroup) {
        let uniform = ShadowGenUniform {
            light_view_proj: light_view_proj.to_cols_array_2d(),
            world_scale: 1.0,
            time: 0.0,
            wind: [0.0; 2],
            resident_coverage: ResidentCoverage::default(),
            render_origin: [0; 4],
            chart: [0.0; 4],
        };
        queue.write_buffer(&self.gen_buffers[0], 0, bytemuck::bytes_of(&uniform));
        let pipes = self.pipes.as_ref().expect("tests build shadow pipelines synchronously");
        (pipes.parent_pipeline().expect("tests build shadow pipelines synchronously"), &self.gen_bind_groups[0])
    }

    pub fn build_cascade_draw_lists(&mut self, cache: &ChunkCache, horizon: Option<&GpuMesh>) {
        let mut prepared_cascade = None;
        if let Some(i) = self.stage_request.take() {
            let data = self.desired_uniform.cascades[i];
            let matrix = Mat4::from_cols_array_2d(&data.light_view_proj);
            let origin = self.desired_origin;
            let (draws, parents) = self.cull_lists(cache, horizon, matrix, self.desired_casters[i], origin, i);
            if draws.len() < STAGED_MIN_DRAWS {
                self.frame_cascades |= 1 << i;
                self.active_uniform.cascades[i] = data;
                self.active_light_dirs[i] = self.desired_light_dirs[i];
                self.active_casters[i] = self.desired_casters[i];
                self.active_origins[i] = Some(origin);
                self.uniform_dirty = true;
                self.draw_list_sways[i] = Self::list_sways(cache, &draws, &parents);
                self.draw_lists[i] = draws;
                self.parent_draw_lists[i] = parents;
                self.draw_list_keys[i] = Some(self.draw_key(cache, horizon, matrix, self.active_casters[i], origin));
                prepared_cascade = Some(i);
            } else {
                let slice = draws.len().div_ceil(STAGED_FRAMES);
                self.staged = Some(StagedLayer {
                    cascade: i,
                    data,
                    light_dir: self.desired_light_dirs[i],
                    caster: self.desired_casters[i],
                    origin,
                    draws,
                    parents,
                    next: 0,
                    slice,
                    done: false,
                });
            }
        }
        // After staging so a promoted layer is not also patched; before the
        // whole-layer lists so a patch promoted to a whole redraw gets one.
        self.plan_patches(cache, horizon);
        // A staged request promoted above already has its final draw lists.
        for i in 0..CASCADE_COUNT {
            if prepared_cascade == Some(i) || !self.renders_cascade(i) {
                continue;
            }
            let matrix = Mat4::from_cols_array_2d(&self.active_uniform.cascades[i].light_view_proj);
            let origin = self.active_origins[i].unwrap_or(self.desired_origin);
            let caster = self.active_casters[i];
            let key = self.draw_key(cache, horizon, matrix, caster, origin);
            // Wind can change the shadow texels while leaving the entire draw list valid.
            if self.draw_list_keys[i] == Some(key) {
                continue;
            }
            let (draws, parents) = self.cull_lists(cache, horizon, matrix, caster, origin, i);
            self.draw_list_sways[i] = Self::list_sways(cache, &draws, &parents);
            self.draw_lists[i] = draws;
            self.parent_draw_lists[i] = parents;
            self.draw_list_keys[i] = Some(key);
        }
    }

    fn list_sways(cache: &ChunkCache, draws: &[glam::IVec3], parents: &[(usize, std::ops::Range<u32>)]) -> bool {
        !parents.is_empty() || draws.iter().any(|coord| cache.gpu_meshes.get(coord).is_none_or(|mesh| mesh.sways))
    }

    fn draw_key(
        &self,
        cache: &ChunkCache,
        horizon: Option<&GpuMesh>,
        matrix: Mat4,
        caster: Mat4,
        origin: RenderOrigin,
    ) -> CascadeDrawKey {
        CascadeDrawKey {
            mesh_revision: cache.gpu_mesh_revision,
            horizon: horizon.map(|mesh| (self.horizon_generation, mesh.cull, mesh.collared)),
            matrix,
            caster,
            origin,
            scale: self.active_uniform.world_scale,
            caster_ceiling: self.surface_caster_ceiling,
        }
    }

    /// Chunk and parent-page draws inside `caster`'s volume, nearest the light first.
    fn cull_lists(
        &mut self,
        cache: &ChunkCache,
        horizon: Option<&GpuMesh>,
        matrix: Mat4,
        caster: Mat4,
        origin: RenderOrigin,
        cascade: usize,
    ) -> (Vec<glam::IVec3>, Vec<(usize, std::ops::Range<u32>)>) {
        let keys = &mut self.depth_keys;
        keys.clear();
        let mut parents = Vec::new();
        {
            // Cull against the caster volume: geometry deeper than every receiver casts nothing here.
            let planes = crate::render::extract_planes(caster);
            // The matrix maps origin-frame metres; offset the chunk in integers first.
            let scale = self.active_uniform.world_scale;
            let origin_m = origin.voxel.as_vec3() * scale;
            let chunk_center = |coord| {
                let corner = Vec4::from_array(origin.chunk_offset(coord)).truncate();
                (corner + Vec3::splat(CHUNK_SIZE as f32 * 0.5)) * scale
            };
            let (_, radius) = crate::render::chunk_bounds_sphere(glam::IVec3::ZERO);
            let radius = (radius + 0.04 / scale.max(0.0001)) * scale;
            // The fitted receiver sphere lies inside the unit light-space disc
            // (extent >= radius); a chunk farther than its own radius beyond
            // that disc can write no texel any receiver of this layer samples.
            let disc = (cascade >= 1 && cascade_radius_cull()).then(|| {
                let per_m = matrix.row(0).truncate().length().max(matrix.row(1).truncate().length());
                let limit = 1.0 + radius * per_m + 4.0 / shadow_map_size() as f32;
                limit * limit
            });
            let mut disc_skipped = 0u64;
            let cap = caster_cap_chunks(cascade);
            let origin_chunk = origin.voxel.div_euclid(glam::IVec3::splat(CHUNK_SIZE));
            let mut cap_skipped = 0u64;
            let max_dist_sq = terrain_max_dist_sq_for(cascade);
            let mut max_dist_skipped = 0u64;
            let mut max_dist_kept = 0u64;
            let far_subsurface = cascade >= 1 && crate::render::streaming::gpu_cull::shadow_far_subsurface_cull();
            let mut far_subsurface_skipped = 0u64;
            let mut far_subsurface_tested = 0u64;
            let mut far_low_relief_skipped = 0u64;
            // Footprint cull (default off): outer cascades under pacer backpressure.
            let footprint_per_m = (cascade >= 1
                && crate::render::frame_pacer::far_shadow_footprint_cull_flag()
                && crate::render::frame_pacer::backpressure_active())
            .then(|| matrix.row(0).truncate().length().max(matrix.row(1).truncate().length()));
            if footprint_per_m.is_some() {
                FOOTPRINT_ARMED_PASSES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            let mut footprint_skipped = 0u64;
            let far_min_sq = crate::render::streaming::gpu_cull::FAR_SUBSURFACE_MIN_M
                * crate::render::streaming::gpu_cull::FAR_SUBSURFACE_MIN_M;
            for ((x, z), members) in cache.published_column_members() {
                if let Some(cap) = cap
                    && (x - origin_chunk.x).abs().max((z - origin_chunk.z).abs()) > cap
                {
                    cap_skipped += members.len() as u64;
                    continue;
                }
                if self.resident_coverage.header[3] != 0
                    && !self.resident_coverage.contains_column(x, z)
                {
                    continue;
                }
                // Column surface chunk: (its chunk y, lowest vertex y in voxels).
                let surface = far_subsurface
                    .then(|| {
                        members.iter()
                            .filter_map(|c| {
                                let range = cache.gpu_meshes.get(c).filter(|m| m.index_count != 0)?.y_range?;
                                Some((c.y, (c.y * CHUNK_SIZE) as f32 + range[0]))
                            })
                            .max_by_key(|&(y, _)| y)
                    })
                    .flatten();
                for &coord in members {
                    if self.surface_caster_ceiling != 0
                        && coord.y >= self.surface_caster_ceiling / CHUNK_SIZE
                    {
                        continue;
                    }
                    let center = chunk_center(coord);
                    if let Some(limit_sq) = max_dist_sq
                        && center.x * center.x + center.z * center.z > limit_sq
                    {
                        max_dist_skipped += 1;
                        continue;
                    }
                    if max_dist_sq.is_some() {
                        max_dist_kept += 1;
                    }
                    if planes.iter().any(|p| p.truncate().dot(center) + p.w < -radius)
                        || cache.gpu_meshes.get(&coord).is_none_or(|mesh| mesh.index_count == 0)
                    {
                        continue;
                    }
                    if let Some(per_m) = footprint_per_m
                        && footprint_cull_hit(
                            center.x * center.x + center.z * center.z,
                            radius,
                            per_m,
                            shadow_map_size() as f32,
                        )
                    {
                        footprint_skipped += 1;
                        continue;
                    }
                    if far_subsurface
                        && let Some(range) = cache.gpu_meshes.get(&coord).and_then(|m| m.y_range)
                    {
                        let base = (coord.y * CHUNK_SIZE) as f32;
                        let horizon_m = surface.filter(|&(y, _)| y != coord.y).map(|(_, low)| low * scale);
                        let dist_sq = center.x * center.x + center.z * center.z;
                        if dist_sq > far_min_sq {
                            far_subsurface_tested += 1;
                        }
                        if let Some(reason) = crate::render::streaming::gpu_cull::far_subsurface_cull_reason(
                            dist_sq,
                            (range[1] - range[0]) * scale,
                            (base + range[1]) * scale,
                            horizon_m,
                        ) {
                            far_subsurface_skipped += 1;
                            if reason == crate::render::streaming::gpu_cull::FarCullReason::LowRelief {
                                far_low_relief_skipped += 1;
                            }
                            continue;
                        }
                    }
                    let light = matrix * center.extend(1.0);
                    if let Some(limit_sq) = disc {
                        if light.x * light.x + light.y * light.y > limit_sq {
                            disc_skipped += 1;
                            continue;
                        }
                    }
                    keys.push((light.z, coord));
                }
            }
            if cap_skipped != 0 {
                CASTER_CAP_SKIPPED.fetch_add(cap_skipped, std::sync::atomic::Ordering::Relaxed);
            }
            if max_dist_kept != 0 {
                TERRAIN_MAX_DIST_KEPT.fetch_add(max_dist_kept, std::sync::atomic::Ordering::Relaxed);
            }
            if max_dist_skipped != 0 {
                TERRAIN_MAX_DIST_SKIPPED.fetch_add(max_dist_skipped, std::sync::atomic::Ordering::Relaxed);
                if let Some(counter) = TERRAIN_MAX_DIST_SKIPPED_BY_CASCADE.get(cascade) {
                    counter.fetch_add(max_dist_skipped, std::sync::atomic::Ordering::Relaxed);
                }
            }
            if far_subsurface_skipped != 0
                && let Some(counter) = FAR_SUBSURFACE_CULLED_BY_CASCADE.get(cascade)
            {
                counter.fetch_add(far_subsurface_skipped, std::sync::atomic::Ordering::Relaxed);
            }
            if footprint_skipped != 0
                && let Some(counter) = FOOTPRINT_CULLED_BY_CASCADE.get(cascade)
            {
                counter.fetch_add(footprint_skipped, std::sync::atomic::Ordering::Relaxed);
            }
            if far_low_relief_skipped != 0
                && let Some(counter) = FAR_LOW_RELIEF_CULLED_BY_CASCADE.get(cascade)
            {
                counter.fetch_add(far_low_relief_skipped, std::sync::atomic::Ordering::Relaxed);
            }
            if far_subsurface_tested != 0
                && let Some(counter) = FAR_SUBSURFACE_TESTED_BY_CASCADE.get(cascade)
            {
                counter.fetch_add(far_subsurface_tested, std::sync::atomic::Ordering::Relaxed);
            }
            crate::render::streaming::gpu_cull::note_far_subsurface_layer_v64(far_subsurface_skipped, far_subsurface_tested);
            if disc_skipped != 0 {
                RADIUS_CULLED.fetch_add(disc_skipped, std::sync::atomic::Ordering::Relaxed);
                if let Some(counter) = RADIUS_CULLED_BY_CASCADE.get(cascade) {
                    counter.fetch_add(disc_skipped, std::sync::atomic::Ordering::Relaxed);
                }
            }
            // Depth is LessEqual in this pass. Fill the light's nearer surfaces
            // first so buried cave/fluid geometry can fail early depth testing.
            // Hash-map order otherwise changes after resident mesh updates.
            keys.sort_unstable_by(|(depth_a, a), (depth_b, b)| {
                depth_a.total_cmp(depth_b)
                    .then_with(|| (a.x, a.y, a.z).cmp(&(b.x, b.y, b.z)))
            });
            // Same opt-in disc for parent pages: the batch box must reach the
            // light-space square |x|,|y| <= 1 + margin (a superset of the disc).
            let page_square = disc.map(|_| {
                let limit = 1.0 + 4.0 / shadow_map_size() as f32;
                let (r0, r1) = (matrix.row(0), matrix.row(1));
                let keep = Vec4::new(0.0, 0.0, 0.0, 1.0);
                [
                    (-r0.truncate()).extend(limit - r0.w),
                    r0.truncate().extend(limit + r0.w),
                    (-r1.truncate()).extend(limit - r1.w),
                    r1.truncate().extend(limit + r1.w),
                    keep,
                    keep,
                ]
            });
            let mut page_skipped = 0u64;
            let page_limit = max_dist_sq.filter(|_| terrain_max_dist_pages()).map(f32::sqrt);
            let mut page_dist_skipped = 0u64;
            if let Some(horizon) = horizon {
                for (page_index, page) in horizon.pages.iter().enumerate() {
                    if !horizon.cull && page_square.is_none() && page_limit.is_none()
                        && !page.batches.iter().any(|b|b.conditional())
                    {
                        if page.count != 0 {
                            parents.push((page_index, 0..page.count));
                        }
                    } else {
                        for batch in &page.batches {
                            if batch.selected(horizon.collared) && (!horizon.cull || batch.visible(origin_m, &planes)) {
                                if page_square.as_ref().is_some_and(|square| !batch.visible(origin_m, square)) {
                                    page_skipped += 1;
                                    continue;
                                }
                                if page_limit.is_some_and(|limit| !batch.nearby(origin_m, limit)) {
                                    page_dist_skipped += 1;
                                    continue;
                                }
                                parents.push((page_index, batch.indices.clone()));
                            }
                        }
                    }
                }
            }
            if page_dist_skipped != 0 {
                TERRAIN_MAX_DIST_PAGES_SKIPPED.fetch_add(page_dist_skipped, std::sync::atomic::Ordering::Relaxed);
                if let Some(counter) = TERRAIN_MAX_DIST_PAGES_SKIPPED_BY_CASCADE.get(cascade) {
                    counter.fetch_add(page_dist_skipped, std::sync::atomic::Ordering::Relaxed);
                }
            }
            if page_skipped != 0 {
                RADIUS_CULLED_BATCHES.fetch_add(page_skipped, std::sync::atomic::Ordering::Relaxed);
                if let Some(counter) = RADIUS_CULLED_BATCHES_BY_CASCADE.get(cascade) {
                    counter.fetch_add(page_skipped, std::sync::atomic::Ordering::Relaxed);
                }
            }
        }
        (keys.iter().map(|&(_, coord)| coord).collect(), parents)
    }
    pub fn draw_call_count(&self) -> usize {
        (0..CASCADE_COUNT)
            .filter(|&i| self.renders_cascade(i))
            .map(|i| self.draw_lists[i].len() + self.parent_draw_lists[i].len())
            .sum::<usize>()
            + (0..CASCADE_COUNT)
                .filter(|&i| self.frame_patches & (1 << i) != 0)
                .map(|i| self.patch_draws[i].len() + self.patch_parents[i].len())
                .sum::<usize>()
            + self.staged_slice().map_or(0, |slice| slice.len())
    }

    pub fn render<'a>(
        &'a mut self,
        encoder: &mut wgpu::CommandEncoder,
        cache: &'a ChunkCache,
        horizon: Option<&'a GpuMesh>,
        scene_casters: Option<(wgpu::BufferSlice<'a>, u32)>,
        posed_casters: Option<(wgpu::BufferSlice<'a>, u32)>,
        timestamp_query_set: Option<&'a wgpu::QuerySet>,
        timestamp_queries: &[Option<(u32, u32)>; CASCADE_COUNT],
        draw_offsets: &wgpu::Buffer,
    ) {
        self.poll_pipelines();
        let mut marks = std::mem::take(&mut self.tuft_marks);
        for i in 0..CASCADE_COUNT {
            if !self.renders_cascade(i) {
                continue;
            }
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                multiview_mask: None,
                label: Some(SHADOW_PASS_LABELS.get(i).copied().unwrap_or("shadow pass")),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.layer_views[i],
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: timestamp_query_set.zip(timestamp_queries[i]).map(
                    |(query_set, (begin, end))| wgpu::RenderPassTimestampWrites {
                        query_set,
                        beginning_of_pass_write_index: Some(begin),
                        end_of_pass_write_index: Some(end),
                    },
                ),
                occlusion_query_set: None,
            });
            // Deferred pipelines not landed yet: the pass only clears the layer.
            let Some(pipes) = self.pipes.as_ref() else { continue };
            // Near cutout and child are each present (eager) or buildable (lazy).
            let near = if i < 2 { pipes.child_cutout_pipeline() } else { None };
            let Some(caster) = near.or_else(|| pipes.child_pipeline()) else { continue };
            pass.set_pipeline(caster);
            pass.set_bind_group(0, &self.gen_bind_groups[i], &[]);
            pass.set_vertex_buffer(1, draw_offsets.slice(..));
            let mut bound_page = None;
            let face_ranges = face_ranges_on();
            // Cascade fit puts the light eye at `center + light_dir * radius`,
            // so the stored direction already points toward the sun.
            let to_sun = self.active_light_dirs[i];
            // Direct path: mark tuft entries so the second walk visits only those.
            marks.clear();
            // Multidraw path: the direct list is not walked at all (it drew nothing anyway).
            let direct: &[glam::IVec3] = if self.multidraw {
                self.indirect[i].draw(&mut pass, cache);
                &[]
            } else {
                &self.draw_lists[i]
            };
            // Opt-in `--pacer-shadow-cutout-cull`: on cascade 1 under view-64
            // backpressure, chunks past 64 m draw with the depth-only caster
            // and add no tuft draws; nearer chunks stay on the old path.
            let scale = self.active_uniform.world_scale;
            let far_caster = if i >= 1 && near.is_some() && !self.multidraw {
                let range = crate::render::frame_pacer::pacer_shadow_cutout_range_m(CHUNK_SIZE as f32 * scale);
                pipes.child_pipeline().filter(|_| range > 0.0).map(|p| (p, f64::from(range) * f64::from(range)))
            } else {
                None
            };
            let mut far_bound = false;
            let (mut far_draws, mut far_tufts) = (0u32, 0u32);
            for (k, (coord, &slot)) in direct.iter().zip(&self.draw_slots[i]).enumerate() {
                if let Some(slice) = cache.draw_slice(*coord) {
                    let far = far_caster.is_some_and(|(_, range_sq)| {
                        let center = (*coord * CHUNK_SIZE + glam::IVec3::splat(CHUNK_SIZE / 2)).as_dvec3() * f64::from(scale);
                        center.distance_squared(self.eye_m) > range_sq
                    });
                    if let Some((child, _)) = far_caster
                        && far != far_bound
                    {
                        pass.set_pipeline(if far { child } else { caster });
                        far_bound = far;
                    }
                    if far {
                        far_draws += 1;
                        far_tufts += u32::from(!slice.two_sided.is_empty());
                    }
                    if bound_page != Some(slice.page) {
                        pass.set_vertex_buffer(0, slice.vertices.slice(..));
                        pass.set_index_buffer(slice.indices.slice(..), wgpu::IndexFormat::Uint32);
                        bound_page = Some(slice.page);
                    }
                    if face_ranges && cache.gpu_meshes.get(coord).is_some_and(|m| m.lod == 0) {
                        // Back-face culled pipeline: groups facing away from the
                        // light never write depth, so skipping them is exact.
                        let base = slice.index_range.start;
                        let total = slice.index_range.len() as u32;
                        let mut drawn = 0u32;
                        slice.faces.runs_lit(to_sun, total, |first, count| {
                            drawn += count;
                            pass.draw_indexed(base + first..base + first + count, slice.base_vertex, slot..slot + 1);
                        });
                        SHADOW_TRIS_DRAWN.fetch_add(u64::from(drawn / 3), std::sync::atomic::Ordering::Relaxed);
                        SHADOW_TRIS_SKIPPED.fetch_add(u64::from(total.saturating_sub(drawn) / 3), std::sync::atomic::Ordering::Relaxed);
                    } else {
                        pass.draw_indexed(slice.index_range.clone(), slice.base_vertex, slot..slot + 1);
                    }
                    if i < 2 && !far && !slice.two_sided.is_empty() {
                        marks.push(TuftMark::new(k, &slice, slot));
                    }
                }
            }
            if far_caster.is_some() {
                crate::render::frame_pacer::note_pacer_shadow_cutout_culled(far_draws, far_tufts);
            }
            if i < 2 && (self.multidraw || !marks.is_empty()) {
                self.draw_two_sided(&mut pass, cache, i, &self.draw_lists[i], &marks);
            }
            if let Some(horizon) = horizon
                && !self.parent_draw_lists[i].is_empty()
                && let Some(parent) = pipes.parent_pipeline()
            {
                pass.set_pipeline(parent);
                draw_parents(&mut pass, horizon, &self.parent_draw_lists[i]);
            }
            // Cast real directional shadows from vehicles, Spartans, and posed assets in near/mid cascades.
            if i < 2 && let Some(child) = pipes.child_pipeline() {
                let mut bound_entity_pipe = false;
                if let Some((slice, count)) = scene_casters && count > 0 {
                    pass.set_pipeline(child);
                    bound_entity_pipe = true;
                    pass.set_vertex_buffer(0, slice);
                    pass.draw(0..count, crate::render::ABSOLUTE_SLOT..crate::render::ABSOLUTE_SLOT + 1);
                }
                if let Some((slice, count)) = posed_casters && count > 0 {
                    if !bound_entity_pipe {
                        pass.set_pipeline(child);
                    }
                    pass.set_vertex_buffer(0, slice);
                    pass.draw(0..count, crate::render::ABSOLUTE_SLOT..crate::render::ABSOLUTE_SLOT + 1);
                }
            }
        }
        self.render_patches(encoder, cache, horizon, timestamp_query_set, timestamp_queries, draw_offsets, &mut marks);
        self.tuft_marks = marks;
        self.render_staged(encoder, cache, horizon, timestamp_query_set, timestamp_queries, draw_offsets);
    }

    /// Tuft casters stored once (`DrawSlice::two_sided`), with the no-cull
    /// pipeline. Leaves the two-sided pipeline bound.
    /// Direct path: `marks` holds the tuft draws copied from the main walk of
    /// `list`; the cache is looked up again only to rebind on a page change.
    fn draw_two_sided(&self, pass: &mut wgpu::RenderPass<'_>, cache: &ChunkCache, i: usize, list: &[glam::IVec3], marks: &[TuftMark]) {
        let Some(two_sided) = self.pipes.as_ref().and_then(ShadowPipelines::two_sided_pipeline) else { return };
        pass.set_pipeline(two_sided);
        if self.multidraw {
            self.indirect[i].draw_two_sided(pass, cache);
            return;
        }
        // Pages hold many chunks: rebind only when the page changes.
        let mut bound_page = None;
        for m in marks {
            if bound_page != Some(m.page) {
                let Some(coord) = list.get(m.k as usize) else { continue };
                let Some(slice) = cache.draw_slice(*coord).filter(|s| s.page == m.page) else { continue };
                pass.set_vertex_buffer(0, slice.vertices.slice(..));
                pass.set_index_buffer(slice.indices.slice(..), wgpu::IndexFormat::Uint32);
                bound_page = Some(m.page);
            }
            pass.draw_indexed(m.start..m.end, m.base_vertex, m.slot..m.slot + 1);
        }
    }

    /// Ownership patches: keep the stored far map, reset the patch rect to the
    /// far plane and redraw the casters that reach it, all under one scissor.
    fn render_patches(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        cache: &ChunkCache,
        horizon: Option<&GpuMesh>,
        timestamp_query_set: Option<&wgpu::QuerySet>,
        timestamp_queries: &[Option<(u32, u32)>; CASCADE_COUNT],
        draw_offsets: &wgpu::Buffer,
        marks: &mut Vec<TuftMark>,
    ) {
        let Some(pipes) = self.pipes.as_ref() else { return };
        // No patched layer: skip so a deferred reset pipeline stays unbuilt.
        if self.frame_patches == 0 {
            return;
        }
        let Some(reset_pipeline) = pipes.reset_pipeline() else { return };
        let Some(child_pipeline) = pipes.child_pipeline() else { return };
        for i in 0..CASCADE_COUNT {
            if self.frame_patches & (1 << i) == 0 {
                continue;
            }
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                multiview_mask: None,
                label: Some("shadow patch pass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.layer_views[i],
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: timestamp_query_set.zip(timestamp_queries[i]).map(
                    |(query_set, (begin, end))| wgpu::RenderPassTimestampWrites {
                        query_set,
                        beginning_of_pass_write_index: Some(begin),
                        end_of_pass_write_index: Some(end),
                    },
                ),
                occlusion_query_set: None,
            });
            let [x, y, w, h] = self.patch_rects[i];
            pass.set_scissor_rect(x, y, w, h);
            pass.set_bind_group(0, &self.gen_bind_groups[i], &[]);
            pass.set_pipeline(reset_pipeline);
            pass.draw(0..3, 0..1);
            pass.set_pipeline(child_pipeline);
            pass.set_vertex_buffer(1, draw_offsets.slice(..));
            marks.clear();
            if self.multidraw {
                self.indirect[i].draw(&mut pass, cache);
            } else {
                let mut bound_page = None;
                for (k, (coord, &slot)) in self.patch_draws[i].iter().zip(&self.draw_slots[i]).enumerate() {
                    if let Some(slice) = cache.draw_slice(*coord) {
                        if bound_page != Some(slice.page) {
                            pass.set_vertex_buffer(0, slice.vertices.slice(..));
                            pass.set_index_buffer(slice.indices.slice(..), wgpu::IndexFormat::Uint32);
                            bound_page = Some(slice.page);
                        }
                        pass.draw_indexed(slice.index_range.clone(), slice.base_vertex, slot..slot + 1);
                        if i < 2 && !slice.two_sided.is_empty() {
                            marks.push(TuftMark::new(k, &slice, slot));
                        }
                    }
                }
            }
            if i < 2 && (self.multidraw || !marks.is_empty()) {
                self.draw_two_sided(&mut pass, cache, i, &self.patch_draws[i], marks);
            }
            if let Some(horizon) = horizon
                && !self.patch_parents[i].is_empty()
                && let Some(parent) = pipes.parent_pipeline()
            {
                pass.set_pipeline(parent);
                draw_parents(&mut pass, horizon, &self.patch_parents[i]);
            }
        }
    }

    /// One slice of the staged far layer into the spare layer; the last slice
    /// adds the parent pages and marks the result ready for the next frame.
    fn render_staged<'a>(
        &'a mut self,
        encoder: &mut wgpu::CommandEncoder,
        cache: &'a ChunkCache,
        horizon: Option<&'a GpuMesh>,
        timestamp_query_set: Option<&'a wgpu::QuerySet>,
        timestamp_queries: &[Option<(u32, u32)>; CASCADE_COUNT],
        draw_offsets: &wgpu::Buffer,
    ) {
        let Some(pipes) = self.pipes.as_ref() else { return };
        let Some(child_pipeline) = pipes.child_pipeline() else { return };
        let Some(staged) = self.staged.as_mut().filter(|s| !s.done) else { return };
        let end = (staged.next + staged.slice).min(staged.draws.len());
        let last = end == staged.draws.len();
        let slice = &staged.draws[staged.next..end];
        let i = staged.cascade;
        debug_assert!(self.frame_cascades & (1 << i) == 0, "a staged layer is not also redrawn");
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                multiview_mask: None,
                label: Some("shadow staged pass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.spare_view,
                    depth_ops: Some(wgpu::Operations {
                        load: if staged.next == 0 { wgpu::LoadOp::Clear(1.0) } else { wgpu::LoadOp::Load },
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: timestamp_query_set.zip(timestamp_queries[i]).map(
                    |(query_set, (begin, end))| wgpu::RenderPassTimestampWrites {
                        query_set,
                        beginning_of_pass_write_index: Some(begin),
                        end_of_pass_write_index: Some(end),
                    },
                ),
                occlusion_query_set: None,
            });
            pass.set_pipeline(child_pipeline);
            pass.set_bind_group(0, &self.spare_gen_bind_group, &[]);
            pass.set_vertex_buffer(1, draw_offsets.slice(..));
            if self.multidraw {
                self.spare_indirect.draw_uncounted(&mut pass, cache);
            } else {
                let mut bound_page = None;
                for (coord, &slot) in slice.iter().zip(&self.spare_slots) {
                    if let Some(slice) = cache.draw_slice(*coord) {
                        if bound_page != Some(slice.page) {
                            pass.set_vertex_buffer(0, slice.vertices.slice(..));
                            pass.set_index_buffer(slice.indices.slice(..), wgpu::IndexFormat::Uint32);
                            bound_page = Some(slice.page);
                        }
                        pass.draw_indexed(slice.index_range, slice.base_vertex, slot..slot + 1);
                    }
                }
            }
            if last && let Some(horizon) = horizon && !staged.parents.is_empty()
                && let Some(parent) = pipes.parent_pipeline() {
                pass.set_pipeline(parent);
                draw_parents(&mut pass, horizon, &staged.parents);
            }
        }
        staged.next = end;
        staged.done = last;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{DVec2, DVec3, IVec3};

    /// Texel coordinates of `world_point` (voxels) in cascade 0.
    fn cascade_texel_of(origin: RenderOrigin, eye: DVec3, world_point: DVec3, scale: f64) -> DVec2 {
        let projection = glam::camera::rh::proj::directx::perspective(1.2, 16.0 / 9.0, 0.05, 4096.0);
        let forward = Vec3::new(1.0, -0.3, 0.2).normalize();
        let view = CascadeView {
            inv_view_proj: (projection * glam::camera::rh::view::look_to_mat4(Vec3::ZERO, forward, Vec3::Y)).inverse(),
            eye_m: eye * scale,
            origin,
        };
        let origin_m = origin.voxel.as_dvec3() * scale;
        let splits = cascade_splits(scale as f32);
        let depth = projection_depth(view.inv_view_proj);
        let near = 0.05 * scale as f32;
        let slice = frustum_slice(&view, (splits[0] - near) / depth, (splits[1] - near) / depth, origin_m);
        let dir = DVec3::new(0.4, 0.6, 0.3).normalize();
        let fit = fit_cascade(slice.center_m, f64::from(slice.radius), dir, DVec3::Y, origin_m, scale);
        let ndc = fit.light_view_proj.project_point3(world_point * scale - origin_m);
        (ndc.truncate() * 0.5 + 0.5) * f64::from(shadow_map_size())
    }

    /// A layer fitted around a receiver sphere far from spawn, sun low in the south-west.
    fn far_layer() -> (CascadeFit, DVec3, DVec3, f64, DVec3) {
        let scale = 1.0;
        let origin = RenderOrigin { voxel: IVec3::new(-897_024, 0, 4096) };
        let origin_m = origin.voxel.as_dvec3() * scale;
        let center = DVec3::new(-897_000.0, 70.0, 4100.0);
        let radius = 40.0;
        let dir = DVec3::new(-0.6, 0.45, -0.66).normalize();
        (fit_cascade(center, radius, dir, DVec3::Y, origin_m, scale), origin_m, center, radius, dir)
    }

    #[test]
    fn caster_volume_keeps_receivers_and_light_side_casters_and_drops_deeper_ones() {
        let (fit, origin_m, center, radius, dir) = far_layer();
        let caster = fit.caster_view_proj.as_mat4();
        let inside = |world: DVec3| {
            let q = caster * (world - origin_m).as_vec3().extend(1.0);
            q.x.abs() <= q.w && q.y.abs() <= q.w && q.z >= 0.0 && q.z <= q.w
        };
        for offset in [DVec3::ZERO, dir * radius, -dir * radius * 0.99, DVec3::X * radius * 0.7] {
            assert!(inside(center + offset), "receiver {offset}");
        }
        assert!(inside(center + dir * 5000.0), "a mountain toward the sun still casts");
        assert!(!inside(center - dir * radius * 2.2), "behind every receiver");
        // Same lateral window as the drawn matrix: only the far face moved.
        let p = (center + DVec3::new(13.0, -4.0, 9.0) - origin_m).as_vec3().extend(1.0);
        let (a, b) = (fit.light_view_proj.as_mat4() * p, caster * p);
        assert!((a.x - b.x).abs() < 1e-5 && (a.y - b.y).abs() < 1e-5);
    }

    #[test]
    fn ownership_changes_reach_only_layers_whose_caster_volume_holds_the_column() {
        let (fit, origin_m, center, radius, dir) = far_layer();
        let caster = fit.caster_view_proj.as_mat4();
        let column = |p: DVec3| ((p.x / 32.0).floor() as i32, (p.z / 32.0).floor() as i32);
        assert!(column_reaches(caster, origin_m, 1.0, column(center)));
        // Toward the sun, 3 km out along its azimuth: tall casters there shade the receivers.
        let sunward = center + DVec3::new(dir.x, 0.0, dir.z).normalize() * 3000.0;
        assert!(column_reaches(caster, origin_m, 1.0, column(sunward)));
        // Away from the sun the column runs below the receivers' depth.
        let behind = center - DVec3::new(dir.x, 0.0, dir.z).normalize() * 3000.0;
        assert!(!column_reaches(caster, origin_m, 1.0, column(behind)));
        // Sideways, outside the lateral window.
        let side = center + DVec3::new(-dir.z, 0.0, dir.x).normalize() * (radius * 4.0 + 64.0);
        assert!(!column_reaches(caster, origin_m, 1.0, column(side)));
    }

    #[test]
    fn cascade_texel_grid_is_world_locked_across_origin_moves() {
        // Same absolute camera and sun; origins one grid cell apart.
        let scale = 1.0;
        let eye = DVec3::new(900_040.0, 120.0, -77.0);
        let a = RenderOrigin { voxel: IVec3::new(897_024, 0, -4096) };
        let b = RenderOrigin { voxel: IVec3::new(901_120, 0, -4096) };
        let world_point = DVec3::new(900_050.5, 100.0, -70.25);
        let ta = cascade_texel_of(a, eye, world_point, scale);
        let tb = cascade_texel_of(b, eye, world_point, scale);
        assert!((ta - tb).abs().max_element() < 1e-3, "{ta} vs {tb}");
    }
}
