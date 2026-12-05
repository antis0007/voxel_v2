//! Far terrain drawn by ray traversal instead of triangles (development view).
//!
//! `VOXEL_FAR_VOXELS=inner:outer` (chunk radii) turns it on. Chunk columns in
//! that ring are generated on this module's own threads, reduced to an
//! `engine_voxel::ray_tree::RayTree` (about a kilobyte) and appended to one GPU
//! buffer. The main pass then draws one box per chunk and `far_voxels.wgsl`
//! walks the tree per pixel. It reads the frame's camera and lighting buffers
//! and owns everything else, so the chunk streamer is not involved.
//!
//! Limits of this first version: shape and sun shading only (no materials),
//! generated terrain only (player edits in the ring are not shown), and trees
//! are never freed individually: the buffer resets when it fills or the world
//! changes.
use engine_core::fast_hash::{FastMap, FastSet};
use engine_voxel::{WorldSampleConfig, ray_tree::RayTree};
use glam::IVec3;
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use wgpu::util::DeviceExt;

/// Tree words the GPU buffer holds: 64 MiB.
const CAPACITY_WORDS: usize = 16 << 20;
const MAX_INSTANCES: usize = 1 << 17;
const WORKERS: usize = 4;
/// Columns handed to the workers per frame, and results taken per frame.
const REQUESTS_PER_FRAME: usize = 64;
const RESULTS_PER_FRAME: usize = 256;

/// Inner and outer chunk radius from `VOXEL_FAR_VOXELS`, or `None` when off.
fn ring() -> Option<(i32, i32)> {
    ring_source().map(|(inner, outer, _)| (inner, outer))
}

/// Ring plus whether it exists only because of the near cap (no `VOXEL_FAR_VOXELS`).
fn ring_source() -> Option<(i32, i32, bool)> {
    static RING: OnceLock<Option<(i32, i32, bool)>> = OnceLock::new();
    *RING.get_or_init(|| {
        let near = crate::render::near_terrain_max_chunks();
        let (inner, outer, implicit) = match std::env::var("VOXEL_FAR_VOXELS").ok() {
            Some(value) => {
                let (inner, outer) = value.split_once(':')?;
                (inner.trim().parse::<i32>().ok()?, outer.trim().parse::<i32>().ok()?, false)
            }
            // The near cap alone would leave a hole past N: cover out to the
            // view-64 edge (or a little past N) with the far ring.
            None if near > 0 => {
                let inner = i32::try_from(near.saturating_sub(2)).ok()?;
                (inner, inner.saturating_add(2).max(64).min(256), true)
            }
            None => return None,
        };
        // `--near-terrain-max-chunks=N` pulls the inner edge to N-2 so the two overlap (no seam).
        let inner = if near > 0 { i32::try_from(near.saturating_sub(2)).unwrap_or(inner) } else { inner };
        (0 <= inner && inner < outer && outer <= 256).then_some((inner, outer, implicit))
    })
}

/// True when the far ring is drawn this frame. A ring that exists only for the
/// near cap is hidden while `VOXEL_NEAR_CAP_OFF` lifts that cap, so the session
/// A/B compares N+ring against full meshes alone (it keeps building meanwhile).
pub(crate) fn ring_drawn() -> bool {
    match ring_source() {
        Some((_, _, implicit)) => !implicit || crate::render::near_terrain_live_cap() > 0,
        None => false,
    }
}

/// Active far-voxel ring `[inner, outer]` in chunks, or `None` when off (read-only, for reports).
pub(crate) fn active_ring() -> Option<[i32; 2]> {
    ring().map(|(inner, outer)| [inner, outer])
}

type Job = (u64, WorldSampleConfig, (i32, i32));
/// World generation it belongs to, column, and each non-empty chunk's tree words.
type Built = (u64, (i32, i32), Vec<(IVec3, Vec<u32>)>);

/// The pipeline and its bind groups. Built in `FarVoxels::new`, or with
/// `--lazy-secondary-pipelines` on the first `prepare` that has chunks to draw.
struct FarGpu {
    pipeline: wgpu::RenderPipeline,
    frame_groups: [wgpu::BindGroup; 2],
    tree_group: wgpu::BindGroup,
    /// `--adaptive-far-voxel-budget` brick cap baked into `pipeline` (None: shader default).
    brick_steps: Option<i32>,
}

struct FarVoxels {
    gpu: Option<FarGpu>,
    words: wgpu::Buffer,
    used_words: usize,
    instances: wgpu::Buffer,
    instance_data: Vec<[i32; 4]>,
    uploaded_instances: usize,
    /// `--far-voxel-front-to-back` only: ring center the uploaded instance
    /// order was sorted for; `None` forces a re-sort and full upload.
    sorted_center: Option<IVec3>,
    /// `--far-voxel-front-to-back` cost counters (cumulative, kept across resets):
    /// full re-sorts, of those the ones caused by a ring-center move, and instance bytes uploaded.
    sort_count: u64,
    sort_moves: u64,
    sort_upload_bytes: u64,
    /// `--far-voxel-instance-cap`: instance bytes not uploaded because they sit
    /// past the nearest `FAR_INSTANCE_CAP` (cumulative; 0 with the cap off).
    cap_skipped_bytes: u64,
    /// True while the GPU instance buffer holds only the capped nearest prefix,
    /// so an uncapped unsorted draw must re-upload the whole list first.
    cap_hole: bool,
    /// Full re-uploads made to fill that hole (cumulative; 0 with the cap never on).
    cap_hole_refills: u64,
    cube: wgpu::Buffer,
    cfg: Option<WorldSampleConfig>,
    /// Bumped whenever the trees are discarded; late results are dropped.
    generation: u64,
    requested: FastSet<(i32, i32)>,
    columns: FastMap<(i32, i32), ()>,
    jobs: mpsc::Sender<Job>,
    /// Result sender for the shared job pool when `VOXEL_JOB_POOL=1`
    /// (ENG-JOB-10); `None` means this module's own threads do the work.
    pooled: Option<mpsc::Sender<Built>>,
    built: mpsc::Receiver<Built>,
    reported: usize,
    /// Ring center chunk of the last `update`, read by `snapshot`.
    center: IVec3,
    /// Outer radius applied after the adaptive budget scale (0 before the first frame).
    budget_outer: i32,
    /// `--lazy-far-voxel-pipeline` only: the one shader module every pipeline
    /// build (first draw and tier rebuilds) shares, so it compiles once.
    shader: Option<super::pipeline_cache::LazyShaderModule>,
    /// `--lazy-far-voxel-pipeline` only: pipelines of earlier brick-step tiers,
    /// swapped back in when the tier returns instead of being rebuilt. Bounded
    /// by `KEPT_TIER_PIPELINES`; always empty with the flag off.
    kept: Vec<FarGpu>,
}

/// Most earlier-tier far-voxel pipelines kept for reuse.
const KEPT_TIER_PIPELINES: usize = 4;

/// Outer radius kept at budget `scale`: never inside the inner radius nor the
/// 64 m (two chunk) floor, and the full radius at scale 1.0.
fn budget_outer(inner: i32, outer: i32, scale: f32) -> i32 {
    if scale >= 1.0 { return outer; }
    let scaled = (outer as f32 * scale.max(0.0)).ceil() as i32;
    scaled.max(inner + 1).max(2).min(outer)
}

/// Outer radius each budget tier would apply to `ring` (or the live ring when
/// `None`): `{ring:[inner,outer], outer_by_tier:[..]}`, or null with no ring.
/// Read-only; reuses `budget_outer`, so the inner ring is never trimmed.
pub(crate) fn budget_outer_by_tier(ring_override: Option<(i32, i32)>) -> serde_json::Value {
    let Some((inner, outer)) = ring_override.or_else(ring) else { return serde_json::Value::Null };
    let by_tier: Vec<i32> = super::frame_pacer::far_voxel_tier_scales().iter()
        .map(|&s| budget_outer(inner, outer, s)).collect();
    serde_json::json!({"ring":[inner, outer], "outer_by_tier":by_tier})
}

/// Read-only copy of the `[far-voxels]` counters for the engine op.
pub(crate) struct FarVoxelSnapshot {
    pub enabled: bool,
    pub ring: Option<(i32, i32)>,
    pub columns: usize,
    pub chunks: usize,
    pub tree_kib: usize,
    pub bytes_per_chunk: usize,
    pub center: [i32; 3],
    /// (far step, chunks) by horizontal chunk distance from `center`; step 0 is below every row.
    pub per_step: Vec<(u8, usize)>,
}

/// `--adaptive-far-voxel-budget` state plus the applied outer radius (0 before the first frame).
pub(crate) fn adaptive_budget_report() -> serde_json::Value {
    let mut report = super::frame_pacer::adaptive_far_voxel_report();
    let applied = STATE.lock().ok().and_then(|s| s.as_ref().map(|far| far.budget_outer)).unwrap_or(0);
    if let Some(map) = report.as_object_mut() {
        map.insert("applied_outer".into(), applied.into());
        map.insert("pacer_clamp".into(), pacer_far_voxel_clamp_report());
    }
    report
}

/// `--far-voxel-front-to-back` state and its CPU/upload cost counters (zeros
/// before the first frame or with the flag off). Read-only, for A/B reports.
pub(crate) fn front_to_back_report() -> serde_json::Value {
    let (sorts, moves, bytes, chunks) = STATE.lock().ok()
        .and_then(|s| s.as_ref().map(|far| (far.sort_count, far.sort_moves, far.sort_upload_bytes, far.uploaded_instances)))
        .unwrap_or((0, 0, 0, 0));
    let source = match FRONT_TO_BACK_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed) { 1 => "forced_off", 2 => "forced_on", _ => "flag" };
    let sorted = front_to_back_enabled() || instance_cap_enabled();
    serde_json::json!({"enabled": front_to_back_enabled(), "source": source, "sorts": sorts, "center_moves": moves,
        "upload_kib": bytes / 1024, "sorted_chunks": if sorted { chunks } else { 0 },
        "instance_cap": {"enabled": instance_cap_enabled(), "cap": FAR_INSTANCE_CAP,
            "source": match INSTANCE_CAP_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed) { 1 => "forced_off", 2 => "forced_on", _ => "flag" },
            "drawn_instances": LAST_DRAWN_INSTANCES.load(std::sync::atomic::Ordering::Relaxed),
            "upload_skipped_kib": STATE.lock().ok().and_then(|s| s.as_ref().map(|far| far.cap_skipped_bytes / 1024)).unwrap_or(0),
            "hole_refills": STATE.lock().ok().and_then(|s| s.as_ref().map(|far| far.cap_hole_refills)).unwrap_or(0),
            "reach": instance_cap_reach_report(),
            "ab": instance_cap_ab_report()}})
}

/// What the cap would cut from the current nearest-first list: chunks past the
/// cap (`dropped_instances`) and the chunk distance from the ring center of the
/// last kept and first dropped chunk (null when nothing is cut or the list is
/// unsorted). Read-only; reported whether or not the cap is on.
fn instance_cap_reach_report() -> serde_json::Value {
    let Ok(state) = STATE.lock() else { return serde_json::Value::Null };
    let Some(far) = state.as_ref() else {
        return serde_json::json!({"uploaded": 0, "dropped_instances": 0, "kept_radius_chunks": null, "dropped_radius_chunks": null});
    };
    let uploaded = far.uploaded_instances.min(far.instance_data.len());
    let dropped = uploaded.saturating_sub(FAR_INSTANCE_CAP);
    let dist = |i: usize| -> Option<f64> {
        let c = far.sorted_center?;
        let [x, y, z, _] = *far.instance_data.get(i)?;
        let (dx, dy, dz) = (f64::from(x - c.x), f64::from(y - c.y), f64::from(z - c.z));
        Some(((dx * dx + dy * dy + dz * dz).sqrt() * 100.0).round() / 100.0)
    };
    let (kept, cut) = if dropped > 0 { (dist(FAR_INSTANCE_CAP - 1), dist(FAR_INSTANCE_CAP)) } else { (None, None) };
    serde_json::json!({"uploaded": uploaded, "dropped_instances": dropped,
        "kept_radius_chunks": kept, "dropped_radius_chunks": cut})
}

/// Same-session A/B of the instance cap: per arm (0 off, 1 on) the count and
/// sum of smoothed terrain-stage GPU ms seen at far-voxel draws. Telemetry only.
static INSTANCE_CAP_AB: std::sync::Mutex<[(u64, f64); 2]> = std::sync::Mutex::new([(0, 0.0); 2]);

/// Adds one draw-time sample to the active arm; skips frames with no GPU sample yet.
fn note_instance_cap_sample(capped: bool) {
    let ms = super::frame_pacer::smoothed_gpu_terrain_ms();
    if !(ms > 0.0 && ms.is_finite()) {
        return;
    }
    let mut ab = INSTANCE_CAP_AB.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let arm = &mut ab[usize::from(capped)];
    arm.0 = arm.0.saturating_add(1);
    arm.1 += f64::from(ms);
}

/// `{off, on}` sample counts and mean terrain GPU ms, plus `saved_ms` (off - on)
/// once both arms have samples. Not a measurement of the far pass alone.
fn instance_cap_ab_report() -> serde_json::Value {
    let ab = *INSTANCE_CAP_AB.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mean = |(n, sum): (u64, f64)| if n == 0 { None } else { Some((sum / n as f64 * 1000.0).round() / 1000.0) };
    let (off, on) = (mean(ab[0]), mean(ab[1]));
    let saved = off.zip(on).map(|(a, b)| ((a - b) * 1000.0).round() / 1000.0);
    serde_json::json!({"off": {"samples": ab[0].0, "terrain_gpu_ms": off},
        "on": {"samples": ab[1].0, "terrain_gpu_ms": on},
        "samples": ab[0].0 + ab[1].0, "saved_ms": saved})
}

/// Clears both instance-cap A/B arms (dev-panel `instance_cap_ab_reset`).
pub(crate) fn reset_instance_cap_ab() {
    *INSTANCE_CAP_AB.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = [(0, 0.0); 2];
}

/// Nearest chunks kept per frame by `--far-voxel-instance-cap`.
const FAR_INSTANCE_CAP: usize = 512;

/// Instances issued by the last far-voxel draw (render telemetry only).
static LAST_DRAWN_INSTANCES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// `--pacer-far-voxel-clamp` startup flag (default off), parsed once. On: the
/// instance list is kept nearest-first and, while the frame pacer reports GPU
/// backpressure, the draw stops at a distant-ring radius and instance budget.
fn pacer_far_voxel_clamp_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|arg| arg == "--pacer-far-voxel-clamp"))
}

/// Chunk-centre radius (chunks, 3D) never clamped: 64 m (two 32 m chunks) plus
/// the chunk half-diagonal, rounded up, so no chunk with any part within 64 m drops.
const PACER_CLAMP_NEAR_KEEP_CHUNKS: i64 = 3;
/// Share of the outer ring radius drawn while clamped.
const PACER_CLAMP_OUTER_SHARE: f32 = 0.5;
/// Instances drawn while clamped (the near-keep set is always drawn in full).
const PACER_CLAMP_INSTANCE_BUDGET: usize = 1024;
static PACER_CLAMP_FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static PACER_CLAMP_DROPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static PACER_CLAMP_LAST_DROPPED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Drawn frames the clamp stays on after backpressure clears. The pacer clears
/// its flag on the first unblocked acquire, so without a hold the distant ring
/// would pop in and out every other frame.
const PACER_CLAMP_RELEASE_HOLD_FRAMES: u32 = 30;
static PACER_CLAMP_HOLD_LEFT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static PACER_CLAMP_HELD_FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Once per drawn frame (flag on only): backpressure re-arms the hold, a clear
/// frame spends one held frame. Off: never touched, so the hold stays 0.
fn pacer_clamp_tick_hold() {
    use std::sync::atomic::Ordering::Relaxed;
    if !pacer_far_voxel_clamp_enabled() {
        return;
    }
    if super::frame_pacer::backpressure_active() {
        PACER_CLAMP_HOLD_LEFT.store(PACER_CLAMP_RELEASE_HOLD_FRAMES, Relaxed);
    } else if PACER_CLAMP_HOLD_LEFT.load(Relaxed) > 0 {
        PACER_CLAMP_HOLD_LEFT.fetch_sub(1, Relaxed);
        PACER_CLAMP_HELD_FRAMES.fetch_add(1, Relaxed);
    }
}

/// Flag on and the frame pacer under recent GPU backpressure (or inside the
/// release hold after it). False with the flag off.
fn pacer_far_voxel_clamp_active() -> bool {
    pacer_far_voxel_clamp_enabled()
        && (super::frame_pacer::backpressure_active()
            || PACER_CLAMP_HOLD_LEFT.load(std::sync::atomic::Ordering::Relaxed) > 0)
}

/// Instances to draw from a nearest-first list `sorted` around `center` with
/// ring outer radius `outer` chunks: chunks within the near-keep radius always,
/// then out to the clamped ring radius and up to the instance budget.
fn pacer_clamped_count(sorted: &[[i32; 4]], center: IVec3, outer: i32) -> usize {
    let d2 = |&[x, y, z, _]: &[i32; 4]| {
        let (dx, dy, dz) = (i64::from(x - center.x), i64::from(y - center.y), i64::from(z - center.z));
        dx * dx + dy * dy + dz * dz
    };
    let near = PACER_CLAMP_NEAR_KEEP_CHUNKS;
    let ring = i64::from((outer.max(0) as f32 * PACER_CLAMP_OUTER_SHARE).ceil() as i32).max(near);
    let near_count = sorted.partition_point(|i| d2(i) <= near * near);
    let ring_count = sorted.partition_point(|i| d2(i) <= ring * ring);
    ring_count.min(PACER_CLAMP_INSTANCE_BUDGET).max(near_count)
}

/// Column requests and built results taken per frame while clamped.
const PACER_CLAMP_REQUESTS_PER_FRAME: usize = 16;
const PACER_CLAMP_RESULTS_PER_FRAME: usize = 64;
static PACER_CLAMP_BATCH_FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// `(requests, results)` per frame: the clamped batches while the clamp is
/// active, else the full `REQUESTS_PER_FRAME` / `RESULTS_PER_FRAME`.
fn pacer_clamped_batches() -> (usize, usize) {
    if pacer_far_voxel_clamp_active() {
        PACER_CLAMP_BATCH_FRAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        (PACER_CLAMP_REQUESTS_PER_FRAME.min(REQUESTS_PER_FRAME), PACER_CLAMP_RESULTS_PER_FRAME.min(RESULTS_PER_FRAME))
    } else {
        (REQUESTS_PER_FRAME, RESULTS_PER_FRAME)
    }
}

/// `{enabled, active, near_keep_chunks, outer_share, instance_budget, frames, dropped_total, last_dropped,
/// request_batch, result_batch, batch_frames}`.
fn pacer_far_voxel_clamp_report() -> serde_json::Value {
    use std::sync::atomic::Ordering::Relaxed;
    serde_json::json!({"enabled": pacer_far_voxel_clamp_enabled(), "active": pacer_far_voxel_clamp_active(),
        "request_batch": PACER_CLAMP_REQUESTS_PER_FRAME, "result_batch": PACER_CLAMP_RESULTS_PER_FRAME,
        "batch_frames": PACER_CLAMP_BATCH_FRAMES.load(Relaxed),
        "release_hold_frames": PACER_CLAMP_RELEASE_HOLD_FRAMES, "hold_left": PACER_CLAMP_HOLD_LEFT.load(Relaxed),
        "held_frames": PACER_CLAMP_HELD_FRAMES.load(Relaxed),
        "near_keep_chunks": PACER_CLAMP_NEAR_KEEP_CHUNKS, "outer_share": PACER_CLAMP_OUTER_SHARE,
        "instance_budget": PACER_CLAMP_INSTANCE_BUDGET, "frames": PACER_CLAMP_FRAMES.load(Relaxed),
        "dropped_total": PACER_CLAMP_DROPPED.load(Relaxed), "last_dropped": PACER_CLAMP_LAST_DROPPED.load(Relaxed),
        "backpressure_waits": super::frame_pacer::backpressure_waits()})
}

/// The `--far-voxel-instance-cap` launch flag sorts far chunk instances
/// nearest-first and draws only the nearest `FAR_INSTANCE_CAP`, so distant
/// horizon chunks drop first. Off by default (all chunks); parsed once.
pub(super) fn instance_cap_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    match INSTANCE_CAP_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => *ON.get_or_init(|| std::env::args().any(|arg| arg == "--far-voxel-instance-cap")),
    }
}

/// Dev-panel override of `--far-voxel-instance-cap` for same-session A/B:
/// 0 follows the launch flag (default), 1 forces off, 2 forces on.
static INSTANCE_CAP_OVERRIDE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Sets the dev-panel instance-cap override (`None` returns to the launch flag).
/// A change forces the next frame to re-sort and re-upload the instance list.
pub(crate) fn set_instance_cap_override(on: Option<bool>) {
    let code = match on { None => 0, Some(false) => 1, Some(true) => 2 };
    if INSTANCE_CAP_OVERRIDE.swap(code, std::sync::atomic::Ordering::Relaxed) != code {
        if let Ok(mut state) = STATE.lock() {
            if let Some(far) = state.as_mut() {
                far.sorted_center = None;
            }
        }
    }
}

/// Current counters; zeros when far voxels are off or not yet built.
pub(crate) fn snapshot(table: &engine_voxel::FarRegionTable) -> FarVoxelSnapshot {
    let mut out = FarVoxelSnapshot {
        enabled: ring().is_some(), ring: ring(), columns: 0, chunks: 0, tree_kib: 0, bytes_per_chunk: 0,
        center: [0; 3], per_step: Vec::new(),
    };
    let Ok(state) = STATE.lock() else { return out };
    let Some(far) = state.as_ref() else { return out };
    out.columns = far.columns.len();
    out.chunks = far.instance_data.len();
    out.tree_kib = far.used_words * 4 / 1024;
    out.bytes_per_chunk = far.used_words * 4 / far.instance_data.len().max(1);
    out.center = far.center.to_array();
    let mut counts: std::collections::BTreeMap<u8, usize> = std::collections::BTreeMap::new();
    for row in &table.steps {
        counts.entry(row.step).or_insert(0);
    }
    for [x, _, z, _] in &far.instance_data {
        let dist = (x - far.center.x).unsigned_abs().max((z - far.center.z).unsigned_abs());
        *counts.entry(table.step_for_distance(dist, 0, 0)).or_insert(0) += 1;
    }
    out.per_step = counts.into_iter().collect();
    out
}

static STATE: Mutex<Option<FarVoxels>> = Mutex::new(None);

/// The 12 triangles of a unit cube, counter-clockwise seen from outside.
fn cube_vertices() -> Vec<[f32; 3]> {
    let mut out = Vec::with_capacity(36);
    for axis in 0..3 {
        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
        for positive in [false, true] {
            let corner = |du: f32, dv: f32| {
                let mut p = [0.0f32; 3];
                p[axis] = f32::from(u8::from(positive));
                p[u] = du;
                p[v] = dv;
                p
            };
            let quad = [corner(0.0, 0.0), corner(1.0, 0.0), corner(1.0, 1.0), corner(0.0, 1.0)];
            let order = if positive { [0, 1, 2, 0, 2, 3] } else { [0, 2, 1, 0, 3, 2] };
            out.extend(order.map(|i| quad[i]));
        }
    }
    out
}

/// Chunks of a column that can hold its surface, with their trees.
fn build_column(cfg: &WorldSampleConfig, column: (i32, i32)) -> Vec<(IVec3, Vec<u32>)> {
    let size = engine_core::CHUNK_SIZE;
    let (x0, z0) = (column.0 * size, column.1 * size);
    let heights = [(0, 0), (size - 1, 0), (0, size - 1), (size - 1, size - 1), (size / 2, size / 2)]
        .map(|(dx, dz)| engine_worldgen::sample_column(cfg, x0 + dx, z0 + dz).height);
    let low = heights.iter().copied().min().unwrap_or(0);
    let high = heights.iter().copied().max().unwrap_or(0);
    // One chunk of headroom above the highest sampled ground for crowns and roofs.
    let range = low.div_euclid(size)..=(high + size / 2).div_euclid(size);
    let mut out = Vec::new();
    for y in range {
        let coord = IVec3::new(column.0, y, column.1);
        let data = engine_worldgen::generate(cfg, coord);
        let tree = RayTree::build(|p| data.blocks[engine_voxel::ChunkData::local_index(p.x, p.y, p.z)].is_opaque());
        if tree != RayTree::default() {
            out.push((coord, tree.gpu_words()));
        }
    }
    out
}

impl FarGpu {
    fn new(
        device: &wgpu::Device,
        camera: &wgpu::Buffer,
        lighting: &wgpu::Buffer,
        words: &wgpu::Buffer,
        shader: Option<&super::pipeline_cache::LazyShaderModule>,
    ) -> Self {
        // Timed like the other pipelines so startup telemetry shows whether the
        // build ran at bootstrap or (with --lazy-secondary-pipelines) on first draw.
        let (pipeline, brick_steps) = super::frame_pacer::time_pipeline("far voxels", || Self::build_pipeline(device, shader));
        let group = |index: u32, buffer: &wgpu::Buffer| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("far voxels"),
                layout: &pipeline.get_bind_group_layout(index),
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }],
            })
        };
        let frame_groups = [group(0, camera), group(1, lighting)];
        let tree_group = group(2, words);
        Self { pipeline, frame_groups, tree_group, brick_steps }
    }

    fn build_pipeline(
        device: &wgpu::Device,
        lazy_module: Option<&super::pipeline_cache::LazyShaderModule>,
    ) -> (wgpu::RenderPipeline, Option<i32>) {
        // Lazy flag on: compile through the shared LazyShaderModule so the
        // first-draw compile shows in startup telemetry and tier rebuilds reuse
        // it; off: the old direct call.
        let direct_module;
        let shader = match lazy_module {
            Some(lazy) => lazy.get(device),
            None => {
                direct_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("far voxels"),
                    source: wgpu::ShaderSource::Wgsl(crate::shader_sources::far_voxels_shader_source().into()),
                });
                &direct_module
            }
        };
        let scene = |write_mask| Some(wgpu::ColorTargetState { format: super::postprocess::SCENE_FORMAT, blend: None, write_mask });
        // Flag off: no override, so the pipeline is the uncapped default walk.
        let brick_steps = super::frame_pacer::adaptive_far_voxel_brick_steps();
        let step_constant = [("FAR_VOXEL_BRICK_STEPS", f64::from(brick_steps.unwrap_or(24)))];
        let fragment_constants: &[(&str, f64)] = if brick_steps.is_some() { &step_constant } else { &[] };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("far voxels"),
            layout: None,
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_far_voxels"),
                compilation_options: Default::default(),
                buffers: &[
                    Some(wgpu::VertexBufferLayout {
                        array_stride: 12,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![0 => Float32x3],
                    }),
                    Some(wgpu::VertexBufferLayout {
                        array_stride: 16,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &wgpu::vertex_attr_array![1 => Sint32x4],
                    }),
                ],
            },
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some("fs_far_voxels"),
                compilation_options: wgpu::PipelineCompilationOptions { constants: fragment_constants, ..Default::default() },
                // The main pass's second target (bounce receiver) is left untouched.
                targets: &[scene(wgpu::ColorWrites::ALL), scene(wgpu::ColorWrites::empty())],
            }),
            primitive: wgpu::PrimitiveState { cull_mode: Some(wgpu::Face::Front), ..Default::default() },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Greater),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            multiview_mask: None,
            // Off by default (no cache, the old path); the flag lets the
            // first-use build reuse the session's disk-backed cache.
            cache: if far_voxel_pipeline_cache() { super::pipeline_cache::shared_cache() } else { None },
        });
        (pipeline, brick_steps)
    }
}

/// The `--far-voxel-pipeline-cache` launch flag builds the far-voxel pipeline
/// through the shared disk pipeline cache. Off by default; parsed once.
pub(super) fn far_voxel_pipeline_cache() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().any(|arg| arg == "--far-voxel-pipeline-cache"))
}

/// The `--lazy-far-voxel-pipeline` launch flag defers only the far-voxel
/// shader and pipeline to the first frame with chunks to draw, without the
/// other secondary pipelines. Off by default (eager build); parsed once.
pub(super) fn lazy_far_voxel_pipeline() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().any(|arg| arg == "--lazy-far-voxel-pipeline"))
}

/// The `--far-voxel-front-to-back` launch flag uploads far chunk instances
/// sorted nearest-first by squared chunk distance from the ring center, for
/// early depth rejection. Off by default (append order); parsed once.
pub(super) fn front_to_back_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    match FRONT_TO_BACK_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => *ON.get_or_init(|| std::env::args().any(|arg| arg == "--far-voxel-front-to-back")),
    }
}

/// Dev-panel override of `--far-voxel-front-to-back` for same-session A/B:
/// 0 follows the launch flag (default), 1 forces off, 2 forces on.
static FRONT_TO_BACK_OVERRIDE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Sets the dev-panel front-to-back override (`None` returns to the launch flag).
/// A change forces the next frame to re-sort and re-upload the whole instance list.
pub(crate) fn set_front_to_back_override(on: Option<bool>) {
    let code = match on { None => 0, Some(false) => 1, Some(true) => 2 };
    if FRONT_TO_BACK_OVERRIDE.swap(code, std::sync::atomic::Ordering::Relaxed) != code {
        if let Ok(mut state) = STATE.lock() {
            if let Some(far) = state.as_mut() {
                far.sorted_center = None;
            }
        }
    }
}

impl FarVoxels {
    fn new(device: &wgpu::Device, camera: &wgpu::Buffer, lighting: &wgpu::Buffer) -> Self {
        let words = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("far voxel trees"),
            size: (CAPACITY_WORDS * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let instances = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("far voxel chunks"),
            size: (MAX_INSTANCES * 16) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let cube = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("far voxel box"),
            contents: bytemuck::cast_slice(&cube_vertices()),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let shader = lazy_far_voxel_pipeline().then(|| {
            super::pipeline_cache::LazyShaderModule::deferred_owned("far voxels", crate::shader_sources::far_voxels_shader_source())
        });
        let gpu = if super::pipeline_cache::lazy_secondary_pipelines() || lazy_far_voxel_pipeline() {
            super::pipeline_cache::note_lazy_secondary_deferred();
            super::pipeline_cache::note_far_voxel_deferred();
            None
        } else {
            Some(FarGpu::new(device, camera, lighting, &words, shader.as_ref()))
        };
        let (jobs, job_rx) = mpsc::channel::<Job>();
        let (built_tx, built) = mpsc::channel::<Built>();
        let job_rx = Arc::new(Mutex::new(job_rx));
        // On the shared pool no thread starts here: columns run as its
        // far-terrain class and borrow whatever workers are idle.
        let pooled = crate::job_pool::enabled().then(|| built_tx.clone());
        for index in 0..if pooled.is_some() { 0 } else { WORKERS } {
            let (job_rx, built_tx) = (Arc::clone(&job_rx), built_tx.clone());
            let spawned = std::thread::Builder::new().name(format!("far-voxels-{index}")).spawn(move || {
                loop {
                    let job = match job_rx.lock() {
                        Ok(queue) => queue.recv(),
                        Err(_) => return,
                    };
                    let Ok((generation, cfg, column)) = job else { return };
                    if built_tx.send((generation, column, build_column(&cfg, column))).is_err() {
                        return;
                    }
                }
            });
            if let Err(error) = spawned {
                eprintln!("[far-voxels] worker {index} did not start: {error}");
            }
        }
        Self {
            gpu, words, used_words: 0, instances, instance_data: Vec::new(),
            uploaded_instances: 0, sorted_center: None, sort_count: 0, sort_moves: 0, sort_upload_bytes: 0, cap_skipped_bytes: 0, cap_hole: false, cap_hole_refills: 0, cube, cfg: None, generation: 0, requested: FastSet::default(),
            columns: FastMap::default(), jobs, pooled, built, reported: 0, center: IVec3::ZERO,
            budget_outer: 0, shader, kept: Vec::new(),
        }
    }

    /// Hands one column to the workers. False when it was not taken (pool
    /// queue full or no pool yet): the column stays unrequested and is
    /// offered again on a later frame.
    fn request(&self, cfg: WorldSampleConfig, column: (i32, i32)) -> bool {
        let Some(built) = &self.pooled else {
            return self.jobs.send((self.generation, cfg, column)).is_ok();
        };
        let Some(pool) = crate::job_pool::current() else { return false };
        let Ok(slot) = pool.try_reserve(crate::job_pool::Class::FarTerrain) else { return false };
        let (built, generation) = (built.clone(), self.generation);
        slot.submit(Box::new(move |_: &crate::job_pool::Worker<'_>| {
            // Results are applied in `update` on the frame thread, so nothing
            // depends on which worker ran this. The receiver outlives the job.
            let _ = built.send((generation, column, build_column(&cfg, column)));
        }));
        true
    }

    fn reset(&mut self, cfg: Option<WorldSampleConfig>) {
        self.cfg = cfg;
        self.generation += 1;
        self.used_words = 0;
        self.instance_data.clear();
        self.uploaded_instances = 0;
        self.sorted_center = None;
        self.cap_hole = false;
        self.requested.clear();
        self.columns.clear();
    }

    fn update(&mut self, queue: &wgpu::Queue, cfg: Option<WorldSampleConfig>, center: IVec3, (inner, outer): (i32, i32)) {
        if cfg != self.cfg {
            self.reset(cfg);
        }
        self.center = center;
        let Some(cfg) = self.cfg else { return };
        // Nearest missing columns of the ring first, a bounded number per frame.
        let mut wanted: Vec<(i32, (i32, i32))> = Vec::new();
        for dz in -outer..=outer {
            let mut dx = -outer;
            while dx <= outer {
                let reach = dx.abs().max(dz.abs());
                let column = (center.x + dx, center.z + dz);
                if reach >= inner && !self.requested.contains(&column) {
                    wanted.push((dx * dx + dz * dz, column));
                }
                dx = if dz.abs() < inner && dx > -inner && dx < inner { inner } else { dx + 1 };
            }
        }
        // --pacer-far-voxel-clamp: under backpressure fewer new columns and
        // results per frame (nearest still first). Off: the full batches.
        let (requests_per_frame, results_per_frame) = pacer_clamped_batches();
        if wanted.len() > requests_per_frame {
            wanted.select_nth_unstable(requests_per_frame);
            wanted.truncate(requests_per_frame);
        }
        // Keep the workers' queue short so a moving camera is not stuck behind stale columns.
        let waiting = self.requested.len().saturating_sub(self.columns.len());
        for (_, column) in wanted.into_iter().take((4 * requests_per_frame).saturating_sub(waiting)) {
            if self.request(cfg, column) {
                self.requested.insert(column);
            } else if self.pooled.is_some() {
                // The pool queue is full; the rest wait for a later frame.
                break;
            }
        }
        let first_word = self.used_words;
        let mut staged: Vec<u32> = Vec::new();
        for _ in 0..results_per_frame {
            let Ok((generation, column, chunks)) = self.built.try_recv() else { break };
            if generation != self.generation {
                continue;
            }
            self.columns.insert(column, ());
            for (coord, words) in chunks {
                let offset = first_word + staged.len();
                if offset + words.len() > CAPACITY_WORDS || self.instance_data.len() >= MAX_INSTANCES {
                    eprintln!("[far-voxels] buffer full at {} chunks; restarting", self.instance_data.len());
                    self.reset(Some(cfg));
                    return;
                }
                self.instance_data.push([coord.x, coord.y, coord.z, offset as i32]);
                staged.extend(words);
            }
        }
        if !staged.is_empty() {
            queue.write_buffer(&self.words, (first_word * 4) as u64, bytemuck::cast_slice(&staged));
            self.used_words += staged.len();
        }
        if front_to_back_enabled() || instance_cap_enabled() || pacer_far_voxel_clamp_enabled() {
            // Nearest chunks first so the reverse-Z depth test (Greater, depth
            // write on) rejects occluded raymarch fragments early. Each entry
            // carries its own tree offset, so reordering changes no output.
            // Re-sorted only when chunks arrive or the ring center moves.
            if self.uploaded_instances < self.instance_data.len() || self.sorted_center != Some(center) {
                let c = center;
                self.sort_count += 1;
                if self.sorted_center.is_some_and(|prev| prev != center) {
                    self.sort_moves += 1;
                }
                self.instance_data.sort_by_key(|&[x, y, z, _]| {
                    let (dx, dy, dz) = (i64::from(x - c.x), i64::from(y - c.y), i64::from(z - c.z));
                    (dx * dx + dy * dy + dz * dz, x, y, z)
                });
                // --far-voxel-instance-cap: the draw reads only the nearest prefix,
                // so upload just that prefix. Off: the whole sorted list.
                let total = self.instance_data.len();
                let sent = if instance_cap_enabled() { total.min(FAR_INSTANCE_CAP) } else { total };
                self.sort_upload_bytes += (sent * 16) as u64;
                self.cap_skipped_bytes += ((total - sent) * 16) as u64;
                queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&self.instance_data[..sent]));
                self.uploaded_instances = self.instance_data.len();
                self.sorted_center = Some(center);
                self.cap_hole = sent < total;
            }
        } else if self.cap_hole {
            // The cap was switched off (dev-panel override) after a capped upload:
            // entries past the prefix were never written, so send the whole list.
            queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&self.instance_data));
            self.uploaded_instances = self.instance_data.len();
            self.cap_hole = false;
            self.cap_hole_refills += 1;
        } else if self.uploaded_instances < self.instance_data.len() {
            let new = &self.instance_data[self.uploaded_instances..];
            queue.write_buffer(&self.instances, (self.uploaded_instances * 16) as u64, bytemuck::cast_slice(new));
            self.uploaded_instances = self.instance_data.len();
        }
        if self.columns.len() / 1024 != self.reported / 1024 {
            self.reported = self.columns.len();
            println!("[far-voxels] columns={} chunks={} tree_kib={} bytes_per_chunk={}",
                self.columns.len(), self.instance_data.len(), self.used_words * 4 / 1024,
                self.used_words * 4 / self.instance_data.len().max(1));
        }
    }
}

/// Requests and uploads far chunk trees for this frame. Call before the main pass.
pub(super) fn prepare(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    camera: &wgpu::Buffer,
    lighting: &wgpu::Buffer,
    cfg: Option<WorldSampleConfig>,
    center: IVec3,
) {
    let Some(ring) = ring() else { return };
    let Ok(mut state) = STATE.lock() else { return };
    let far = state.get_or_insert_with(|| FarVoxels::new(device, camera, lighting));
    // --pacer-far-voxel-view64-clamp: count frames the clamp shapes this draw (off: no-op).
    super::frame_pacer::note_far_voxel_view64_clamp_frame();
    // --adaptive-far-voxel-budget: a tier change re-streams the ring at the new
    // outer radius (trees are never freed one by one). Off: always the full ring.
    let outer = budget_outer(ring.0, ring.1, super::frame_pacer::adaptive_far_voxel_budget_scale());
    if far.budget_outer != 0 && far.budget_outer != outer {
        let cfg = far.cfg;
        far.reset(cfg);
    }
    far.budget_outer = outer;
    far.update(queue, cfg, center, (ring.0, outer));
    // A tier move also changes the per-pixel brick cap: rebuild the pipeline
    // (rare, gated by the 12-sample hysteresis). Off: the cap never changes.
    let steps = super::frame_pacer::adaptive_far_voxel_brick_steps();
    if far.gpu.as_ref().is_some_and(|gpu| gpu.brick_steps != steps) {
        // --lazy-far-voxel-pipeline: keep the outgoing tier's pipeline and swap a
        // kept one back in when its tier returns (bind groups reference the same
        // long-lived buffers). Off: the old rebuild every move, nothing kept.
        let reuse = lazy_far_voxel_pipeline();
        let outgoing = far.gpu.take();
        let found = if reuse { far.kept.iter().position(|gpu| gpu.brick_steps == steps) } else { None };
        far.gpu = match found {
            Some(index) => {
                super::pipeline_cache::note_far_voxel_tier_reused();
                Some(far.kept.swap_remove(index))
            }
            None => {
                // Profiling wall-clock for the startup ledger only.
                let started = std::time::Instant::now();
                let gpu = FarGpu::new(device, camera, lighting, &far.words, far.shader.as_ref());
                super::pipeline_cache::note_far_voxel_rebuilt(started.elapsed().as_secs_f64() * 1000.0);
                Some(gpu)
            }
        };
        if let Some(old) = outgoing.filter(|_| reuse) {
            if far.kept.len() >= KEPT_TIER_PIPELINES {
                far.kept.remove(0);
            }
            far.kept.push(old);
        }
    }
    if far.gpu.is_none() && far.uploaded_instances != 0 {
        // Deferred by --lazy-secondary-pipelines or --lazy-far-voxel-pipeline:
        // the first chunks to draw build it.
        // Profiling wall-clock for the startup ledger only.
        let started = std::time::Instant::now();
        far.gpu = Some(FarGpu::new(device, camera, lighting, &far.words, far.shader.as_ref()));
        super::pipeline_cache::note_lazy_secondary_built();
        super::pipeline_cache::note_far_voxel_built(started.elapsed().as_secs_f64() * 1000.0);
    }
}

/// Draws the far chunks into the main pass. Returns true when it changed the
/// pass's pipeline, bind groups and vertex buffers, which the caller restores.
pub(super) fn draw(pass: &mut wgpu::RenderPass<'_>) -> bool {
    if !ring_drawn() {
        return false;
    }
    let Ok(state) = STATE.lock() else { return false };
    let Some(far) = state.as_ref().filter(|far| far.uploaded_instances != 0) else { return false };
    let Some(gpu) = far.gpu.as_ref() else { return false };
    pass.set_pipeline(&gpu.pipeline);
    pass.set_bind_group(0, &gpu.frame_groups[0], &[]);
    pass.set_bind_group(1, &gpu.frame_groups[1], &[]);
    pass.set_bind_group(2, &gpu.tree_group, &[]);
    pass.set_vertex_buffer(0, far.cube.slice(..));
    pass.set_vertex_buffer(1, far.instances.slice(..));
    // --far-voxel-instance-cap: the list is sorted nearest-first, so the prefix
    // keeps the nearest chunks. Off: every uploaded instance.
    let capped = instance_cap_enabled();
    let mut drawn = if capped { far.uploaded_instances.min(FAR_INSTANCE_CAP) } else { far.uploaded_instances };
    // --pacer-far-voxel-clamp: under GPU backpressure stop the nearest-first
    // prefix at the clamped ring and budget; chunks within 64 m always draw.
    pacer_clamp_tick_hold();
    if pacer_far_voxel_clamp_active() {
        if let Some(center) = far.sorted_center {
            let outer = if far.budget_outer > 0 { far.budget_outer } else { ring().map_or(0, |r| r.1) };
            let sorted = far.instance_data.get(..drawn).unwrap_or(&[]);
            let kept = pacer_clamped_count(sorted, center, outer).min(drawn);
            use std::sync::atomic::Ordering::Relaxed;
            PACER_CLAMP_FRAMES.fetch_add(1, Relaxed);
            PACER_CLAMP_DROPPED.fetch_add((drawn - kept) as u64, Relaxed);
            PACER_CLAMP_LAST_DROPPED.store(drawn - kept, Relaxed);
            drawn = kept;
        }
    }
    LAST_DRAWN_INSTANCES.store(drawn, std::sync::atomic::Ordering::Relaxed);
    note_instance_cap_sample(capped);
    pass.draw(0..36, 0..drawn as u32);
    true
}
