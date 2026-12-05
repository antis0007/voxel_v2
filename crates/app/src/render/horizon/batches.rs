//! Spatial index ranges share one vertex/index allocation. Partition off-thread;
//! per-frame visibility needs six cheap plane/AABB checks and no allocations.
use crate::mesh::ChunkMesh;
use glam::{Vec3, Vec4};
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};

#[derive(Clone,Copy,PartialEq,Eq,PartialOrd,Ord)]
pub enum Variant {Common,Collared,Uncollared}

#[derive(Clone)]
pub struct DrawBatch {
    pub variant:Variant,
    pub indices: Range<u32>,
    center: Vec3,
    extent: Vec3,
}
impl DrawBatch {
    pub fn selected(&self,collared:bool)->bool {
        self.variant==Variant::Common || self.variant==if collared {Variant::Collared}else{Variant::Uncollared}
    }
    pub fn conditional(&self)->bool {self.variant!=Variant::Common}

    /// Whether the batch centre lies inside the globe's chart clip.
    pub fn within_clip(&self, clip: super::clip::ChartClip) -> bool {
        super::clip::within(clip, f64::from(self.center.x), f64::from(self.center.z))
    }

    pub fn visible(&self, eye: Vec3, planes: &[Vec4; 6]) -> bool {
        let center = self.center - eye;
        planes
            .iter()
            .all(|p| p.truncate().dot(center) + p.w + p.truncate().abs().dot(self.extent) >= 0.0)
    }

    /// Lowest and highest metre of the batch's bounds.
    pub fn y_range(&self) -> (f32, f32) {
        (self.center.y - self.extent.y, self.center.y + self.extent.y)
    }

    pub fn nearby(&self, eye: Vec3, radius: f32) -> bool {
        let delta = ((self.center - eye).abs() - self.extent).max(Vec3::ZERO);
        delta.x * delta.x + delta.z * delta.z <= radius * radius
    }

    /// Squared horizontal distance from `eye` to the batch bounds; the adaptive
    /// horizon cap keeps the nearest batches first.
    pub fn distance_sq(&self, eye: Vec3) -> f32 {
        let delta = ((self.center - eye).abs() - self.extent).max(Vec3::ZERO);
        delta.x * delta.x + delta.z * delta.z
    }

    /// Whether the batch bounds' farthest horizontal corner lies strictly inside
    /// the disc of `radius` around `eye` (`horizon_resident_disc_cull`).
    pub fn inside_disc(&self, eye: Vec3, radius: f32) -> bool {
        let far = (self.center - eye).abs() + self.extent;
        radius > 0.0 && far.x * far.x + far.z * far.z < radius * radius
    }
}

#[cfg(test)]
pub fn partition(mesh: &mut ChunkMesh, scale: f32, origin: (i32, i32)) -> Vec<DrawBatch> {
    partition_variants(mesh,scale,origin,None)
}

pub fn partition_variants(mesh:&mut ChunkMesh,scale:f32,origin:(i32,i32),variants:Option<&super::collar::Ranges>)->Vec<DrawBatch> {
    // Keep both variants of a spatial region adjacent so page packing can
    // share their unchanged vertices instead of uploading two landscapes.
    let mut groups: BTreeMap<(u32, i32, i32, Variant), (Vec<u32>, Vec3, Vec3)> = BTreeMap::new();
    for (number,tri) in mesh.indices.chunks_exact(3).enumerate() {
        let index=(number*3) as u32;
        let variant=variants.map_or(Variant::Common,|v|{
            if v.collared.contains(&index){Variant::Collared}
            else if v.uncollared.contains(&index){Variant::Uncollared}else{Variant::Common}
        });
        let p = [tri[0], tri[1], tri[2]]
            .map(|i| Vec3::from_array(mesh.vertices[i as usize].pos) * scale);
        let center = (p[0] + p[1] + p[2]) / 3.0;
        let reach = (center.x - origin.0 as f32)
            .abs()
            .max((center.z - origin.1 as f32).abs());
        let level = ((reach / 512.0).max(1.0) as u32).ilog2().min(5);
        let width = (256u32 << level) as f32;
        let key = (
            level,
            (center.x / width).floor() as i32,
            (center.z / width).floor() as i32,
            variant,
        );
        let group = groups.entry(key).or_insert_with(|| {
            (
                Vec::new(),
                Vec3::splat(f32::INFINITY),
                Vec3::splat(f32::NEG_INFINITY),
            )
        });
        group.0.extend_from_slice(tri);
        for v in p {
            group.1 = group.1.min(v);
            group.2 = group.2.max(v);
        }
    }
    let mut indices = Vec::with_capacity(mesh.indices.len());
    let mut batches = Vec::with_capacity(groups.len());
    for ((_,_,_,variant), (group, min, max)) in groups {
        let start = indices.len() as u32;
        indices.extend(group);
        batches.push(DrawBatch {
            variant,
            indices: start..indices.len() as u32,
            center: (min + max) * 0.5,
            extent: (max - min) * 0.5 + Vec3::splat(4.0),
        });
    }
    mesh.indices = indices;
    batches
}

// `--horizon-batch-reuse` (default off): while the camera is still and the horizon
// mesh generation is unchanged, the renderer replays last frame's compacted draw
// ranges instead of re-culling, re-ranking and re-merging every batch.
pub static HORIZON_BATCH_REUSE: AtomicBool = AtomicBool::new(false);
static REUSED_FRAMES: AtomicU64 = AtomicU64::new(0);
static REBUILT_FRAMES: AtomicU64 = AtomicU64::new(0);
static REUSE_CACHE: Mutex<Option<ReuseCache>> = Mutex::new(None);
/// Camera displacement (m) below which the cached draw list is kept.
pub const REUSE_MAX_MOVE_M: f32 = 0.25;
/// Minimum dot between the cached and current view forward vectors.
pub const REUSE_MIN_FORWARD_DOT: f32 = 0.999992;
/// Largest change in any normalised frustum plane component (catches resize / fov).
const REUSE_PLANE_TOLERANCE: f32 = 5.0e-3;

pub fn set_horizon_batch_reuse(on: bool) { HORIZON_BATCH_REUSE.store(on, Ordering::Relaxed); }
pub fn horizon_batch_reuse() -> bool { HORIZON_BATCH_REUSE.load(Ordering::Relaxed) }

/// Everything besides the camera that decides which ranges are drawn.
#[derive(Clone, Copy, PartialEq)]
pub struct ReuseKey {
    pub generation: u64,
    pub pages: usize,
    pub slot: u32,
    pub merge: bool,
    pub clip: Option<super::clip::ChartClip>,
    pub resident_disc: Option<f32>,
    pub budget_cap: bool,
    pub front_to_back: bool,
}

// `--horizon-front-to-back` (default off): within each page, batches beyond
// 64 m are emitted in ascending radial bucket order (8 buckets out to the
// horizon range) so nearer terrain fills depth first. Batches within 64 m keep
// their old order and lead; off keeps the old order exactly.
static HORIZON_FRONT_TO_BACK: AtomicBool = AtomicBool::new(false);
static FTB_FRAMES: AtomicU64 = AtomicU64::new(0);
static FTB_SORTED: AtomicU64 = AtomicU64::new(0);
/// Batches nearer than this keep their partition order.
pub const FRONT_TO_BACK_NEAR_M: f32 = 64.0;
/// Radial buckets between `FRONT_TO_BACK_NEAR_M` and the horizon range.
pub const FRONT_TO_BACK_BUCKETS: u32 = 8;

/// Session switch name: `capture_switch_ab` (or any dev override) flips the
/// order live for an in-session A/B; unset keeps the launch flag's choice.
pub const FRONT_TO_BACK_SWITCH: &str = "VOXEL_HORIZON_FRONT_TO_BACK";

pub fn set_horizon_front_to_back(on: bool) { HORIZON_FRONT_TO_BACK.store(on, Ordering::Relaxed); }
/// `--horizon-front-to-back` launch value, ignoring any session override.
pub fn horizon_front_to_back_launch() -> bool { HORIZON_FRONT_TO_BACK.load(Ordering::Relaxed) }
pub fn horizon_front_to_back() -> bool {
    if let Some(on) = crate::dev_switches::session_override(FRONT_TO_BACK_SWITCH) { return on; }
    if front_to_back_alternate_on() {
        return alternate_phase(FTB_ALT_FRAME.load(Ordering::Relaxed), FTB_ALT_PERIOD_FRAMES);
    }
    horizon_front_to_back_launch()
}

// Interleaved A/B (`--horizon-front-to-back-alternate` or the session switch
// below, default off): the order flips every `FTB_ALT_PERIOD_FRAMES` frames so
// one view-64 session fills both order means under the same drift (thermals,
// camera, streaming). An explicit order override still wins; off keeps the
// launch order exactly.
static FTB_ALT_LAUNCH: AtomicBool = AtomicBool::new(false);
static FTB_ALT_FRAME: AtomicU64 = AtomicU64::new(0);
/// Frames per half-cycle; well above `FTB_SETTLE_FRAMES` so each half keeps samples.
pub const FTB_ALT_PERIOD_FRAMES: u64 = 600;
/// Session switch that turns the interleaved A/B on or off live.
pub const FRONT_TO_BACK_ALT_SWITCH: &str = "VOXEL_HORIZON_FRONT_TO_BACK_ALTERNATE";

pub fn set_horizon_front_to_back_alternate(on: bool) { FTB_ALT_LAUNCH.store(on, Ordering::Relaxed); }
pub fn front_to_back_alternate_on() -> bool {
    crate::dev_switches::session_override(FRONT_TO_BACK_ALT_SWITCH).unwrap_or_else(|| FTB_ALT_LAUNCH.load(Ordering::Relaxed))
}

/// Advances the interleave clock once per horizon frame; a no-op while off.
pub fn advance_front_to_back_alternate() {
    if front_to_back_alternate_on() { FTB_ALT_FRAME.fetch_add(1, Ordering::Relaxed); }
}

/// Pure interleave rule: old order in even half-cycles, front-to-back in odd ones.
pub fn alternate_phase(frame: u64, period: u64) -> bool {
    (frame / period.max(1)) % 2 == 1
}

fn alternate_report() -> serde_json::Value {
    let frame = FTB_ALT_FRAME.load(Ordering::Relaxed);
    let phase_check = [0u64, 600, 1200, 599].map(|f| alternate_phase(f, FTB_ALT_PERIOD_FRAMES));
    serde_json::json!({
        "enabled": front_to_back_alternate_on(),
        "launch": FTB_ALT_LAUNCH.load(Ordering::Relaxed),
        "switch": FRONT_TO_BACK_ALT_SWITCH,
        "period_frames": FTB_ALT_PERIOD_FRAMES,
        "frame": frame,
        "phase_sorted": alternate_phase(frame, FTB_ALT_PERIOD_FRAMES),
        // Pure replay at period 600: frames 0, 600, 1200, 599.
        "phase_check": phase_check,
    })
}

/// Bucket 0 for batches within 64 m, then 1..=8 spread evenly to `range_m`;
/// anything past the range lands in the last bucket.
pub fn radial_bucket(distance_sq: f32, range_m: f32) -> u32 {
    let d = distance_sq.max(0.0).sqrt();
    if !d.is_finite() { return FRONT_TO_BACK_BUCKETS; }
    if d <= FRONT_TO_BACK_NEAR_M { return 0; }
    let span = (range_m - FRONT_TO_BACK_NEAR_M).max(1.0);
    let step = span / FRONT_TO_BACK_BUCKETS as f32;
    (((d - FRONT_TO_BACK_NEAR_M) / step) as u32).min(FRONT_TO_BACK_BUCKETS - 1) + 1
}

/// Fills `order` with batch indices in draw order: stable by radial bucket, so
/// equal buckets (and every batch within 64 m) keep partition order.
pub fn front_to_back_order(batches: &[DrawBatch], eye: Vec3, range_m: f32, order: &mut Vec<usize>) {
    order.clear();
    order.extend(0..batches.len());
    order.sort_by_key(|&i| batches.get(i).map_or(FRONT_TO_BACK_BUCKETS, |b| radial_bucket(b.distance_sq(eye), range_m)));
    FTB_SORTED.fetch_add(batches.len() as u64, Ordering::Relaxed);
}

/// Bucket slots: bucket 0 (within 64 m) plus the radial buckets.
pub const FRONT_TO_BACK_SLOTS: usize = FRONT_TO_BACK_BUCKETS as usize + 1;
/// Batches drawn per radial bucket in the latest front-to-back frame.
static FTB_LAST_FRAME: [AtomicU64; FRONT_TO_BACK_SLOTS] = [const { AtomicU64::new(0) }; FRONT_TO_BACK_SLOTS];

/// Counts one frame drawn with the front-to-back order and clears the
/// per-bucket tallies for the frame about to be drawn.
pub fn note_front_to_back_frame() {
    FTB_FRAMES.fetch_add(1, Ordering::Relaxed);
    for slot in &FTB_LAST_FRAME { slot.store(0, Ordering::Relaxed); }
}

/// Adds one page's drawn batches per radial bucket to this frame's tallies.
pub fn add_bucket_draws(hist: &[u32; FRONT_TO_BACK_SLOTS]) {
    for (slot, &n) in FTB_LAST_FRAME.iter().zip(hist) {
        if n > 0 { slot.fetch_add(u64::from(n), Ordering::Relaxed); }
    }
}

/// Smoothed terrain GPU ms summed (in microseconds) over freshly built horizon
/// frames, split by order: index 0 = old page order, 1 = front-to-back. Lets
/// two view-64 launches (flag off / on) be compared from the same report.
static FTB_GPU_US_SUM: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static FTB_GPU_SAMPLES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Records the current smoothed terrain GPU ms against the order this horizon
/// frame used; skipped until the pacer has a GPU sample.
pub fn note_horizon_gpu_sample(sorted: bool) {
    let ms = crate::render::frame_pacer::smoothed_gpu_terrain_ms();
    if !(ms.is_finite() && ms > 0.0) { return; }
    // After a live order flip the smoothed ms still carries the old order, so
    // the next `FTB_SETTLE_FRAMES` samples are dropped rather than misfiled.
    let code = 1 + u8::from(sorted);
    let prev = FTB_LAST_ORDER.swap(code, Ordering::Relaxed);
    let (left, skip, flipped) = settle_step(prev, code, FTB_SETTLE_LEFT.load(Ordering::Relaxed));
    FTB_SETTLE_LEFT.store(left, Ordering::Relaxed);
    if flipped { FTB_FLIPS.fetch_add(1, Ordering::Relaxed); }
    if skip {
        FTB_SETTLE_SKIPPED.fetch_add(1, Ordering::Relaxed);
        return;
    }
    let slot = usize::from(sorted);
    let us = (f64::from(ms) * 1000.0).round() as u64;
    if let (Some(sum), Some(n)) = (FTB_GPU_US_SUM.get(slot), FTB_GPU_SAMPLES.get(slot)) {
        sum.fetch_add(us, Ordering::Relaxed);
        n.fetch_add(1, Ordering::Relaxed);
    }
    // The row's acceptance is at view 64: keep a second pair of means that only
    // counts frames drawn at that view, so a session that changed view mid-run
    // still yields a clean view-64 verdict.
    if view64_sample(crate::render::render_distance_settings().view_distance_chunks) {
        if let (Some(sum), Some(n)) = (FTB_V64_US_SUM.get(slot), FTB_V64_SAMPLES.get(slot)) {
            sum.fetch_add(us, Ordering::Relaxed);
            n.fetch_add(1, Ordering::Relaxed);
        }
    } else {
        FTB_V64_OFF_VIEW.fetch_add(1, Ordering::Relaxed);
    }
}

/// View distance (chunks) the row's A/B is judged at.
pub const FTB_AB_VIEW_CHUNKS: i32 = 64;
static FTB_V64_US_SUM: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static FTB_V64_SAMPLES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static FTB_V64_OFF_VIEW: AtomicU64 = AtomicU64::new(0);

/// Pure view filter for the view-64 means.
pub fn view64_sample(view_chunks: i32) -> bool { view_chunks == FTB_AB_VIEW_CHUNKS }

fn v64_samples(slot: usize) -> u64 {
    FTB_V64_SAMPLES.get(slot).map_or(0, |a| a.load(Ordering::Relaxed))
}

fn v64_mean_ms(slot: usize) -> Option<f64> {
    let n = v64_samples(slot);
    let sum = FTB_V64_US_SUM.get(slot).map_or(0, |a| a.load(Ordering::Relaxed));
    (n > 0).then(|| sum as f64 / n as f64 / 1000.0)
}

fn view64_report() -> serde_json::Value {
    let side = |slot: usize| serde_json::json!({
        "samples": v64_samples(slot),
        "mean_terrain_gpu_ms": v64_mean_ms(slot).map(|m| (m * 1000.0).round() / 1000.0),
    });
    serde_json::json!({
        "view_chunks": FTB_AB_VIEW_CHUNKS,
        "current_view_chunks": crate::render::render_distance_settings().view_distance_chunks,
        "old_order": side(0),
        "sorted": side(1),
        "off_view_samples": FTB_V64_OFF_VIEW.load(Ordering::Relaxed),
        "saved_ms": v64_mean_ms(0).zip(v64_mean_ms(1)).map(|(old, sorted)| ((old - sorted) * 1000.0).round() / 1000.0),
        "ab_verdict": front_to_back_verdict(v64_mean_ms(1), v64_samples(1), v64_mean_ms(0), v64_samples(0)),
        // Pure filter replay: view 64, 63, 32.
        "view_check": [view64_sample(64), view64_sample(63), view64_sample(32)],
    })
}

/// Samples dropped after each live order flip while the smoothed GPU ms settles.
pub const FTB_SETTLE_FRAMES: u32 = 60;
/// Order of the last sampled frame: 0 none yet, 1 old order, 2 front-to-back.
static FTB_LAST_ORDER: AtomicU8 = AtomicU8::new(0);
static FTB_SETTLE_LEFT: AtomicU32 = AtomicU32::new(0);
static FTB_FLIPS: AtomicU64 = AtomicU64::new(0);
static FTB_SETTLE_SKIPPED: AtomicU64 = AtomicU64::new(0);

/// Pure settle rule: `(settle frames left, drop this sample, order flipped)`.
/// The first sample of a run never counts as a flip.
pub fn settle_step(prev: u8, code: u8, left: u32) -> (u32, bool, bool) {
    let flipped = prev != 0 && prev != code;
    let left = if flipped { FTB_SETTLE_FRAMES } else { left };
    if left > 0 { (left - 1, true, flipped) } else { (0, false, flipped) }
}

fn gpu_mean_report(slot: usize) -> serde_json::Value {
    let n = FTB_GPU_SAMPLES.get(slot).map_or(0, |a| a.load(Ordering::Relaxed));
    let sum = FTB_GPU_US_SUM.get(slot).map_or(0, |a| a.load(Ordering::Relaxed));
    let mean = if n == 0 { serde_json::Value::Null } else { serde_json::json!((sum as f64 / n as f64).round() / 1000.0) };
    serde_json::json!({ "samples": n, "mean_terrain_gpu_ms": mean })
}

pub fn front_to_back_report() -> serde_json::Value {
    let last_frame: Vec<u64> = FTB_LAST_FRAME.iter().map(|a| a.load(Ordering::Relaxed)).collect();
    let bucket_check = [32.0f32, 65.0, 600.0, 4000.0, 9000.0].map(|d| radial_bucket(d * d, 4096.0));
    serde_json::json!({
        "enabled": horizon_front_to_back(),
        // In-session A/B: `launch` is the CLI flag, `live_override` the session
        // switch (null = none); `source` says which one decides the order.
        "launch": horizon_front_to_back_launch(),
        "switch": FRONT_TO_BACK_SWITCH,
        "live_override": crate::dev_switches::session_override(FRONT_TO_BACK_SWITCH),
        "source": if crate::dev_switches::session_override(FRONT_TO_BACK_SWITCH).is_some() { "session" } else { "launch" },
        "buckets": FRONT_TO_BACK_BUCKETS,
        "near_m": FRONT_TO_BACK_NEAR_M,
        "frames": FTB_FRAMES.load(Ordering::Relaxed),
        "sorted_batches": FTB_SORTED.load(Ordering::Relaxed),
        // Pure bucket check at a 4096 m range: 32 m, 65 m, 600 m, 4000 m, 9000 m.
        "bucket_check": bucket_check,
        // Batches drawn per bucket (0 = within 64 m) in the latest sorted frame.
        "bucket_slots": FRONT_TO_BACK_SLOTS,
        "last_frame_bucket_draws": last_frame,
        // Smoothed terrain GPU ms over horizon frames per order; compare an
        // off launch's `old_order` with an on launch's `sorted` at view 64.
        "gpu_ms": { "old_order": gpu_mean_report(0), "sorted": gpu_mean_report(1) },
        // Old-order mean minus sorted mean (null until both sides have samples)
        // and a verdict once each side has `ab_min_samples` frames.
        "saved_ms": gpu_mean_ms(0).zip(gpu_mean_ms(1)).map(|(old, sorted)| ((old - sorted) * 1000.0).round() / 1000.0),
        "ab_verdict": front_to_back_verdict(gpu_mean_ms(1), gpu_samples(1), gpu_mean_ms(0), gpu_samples(0)),
        "ab_min_samples": FTB_AB_MIN_SAMPLES,
        "ab_gain_ms": FTB_AB_GAIN_MS,
        // Same A/B restricted to frames drawn at view 64 (the row's acceptance view).
        "view64": view64_report(),
        // Live flips seen and samples dropped while the smoothed ms settled.
        "settle_frames": FTB_SETTLE_FRAMES,
        "order_flips": FTB_FLIPS.load(Ordering::Relaxed),
        "settle_skipped": FTB_SETTLE_SKIPPED.load(Ordering::Relaxed),
        "ab_resets": FTB_AB_RESETS.load(Ordering::Relaxed),
        "alternate": alternate_report(),
        // Pure settle replay: first sample, same order, flip, last settle frame.
        "settle_check": [
            settle_step(0, 2, 0).1,
            settle_step(2, 2, 0).1,
            settle_step(1, 2, 0) == (FTB_SETTLE_FRAMES - 1, true, true),
            settle_step(2, 2, 1) == (0, true, false),
        ],
        // Pure verdict replay: 3.0 vs 2.5 ms, 3.0 vs 3.4 ms, 3.0 vs 2.98 ms, too few samples.
        "verdict_check": [
            front_to_back_verdict(Some(2.5), 600, Some(3.0), 600),
            front_to_back_verdict(Some(3.4), 600, Some(3.0), 600),
            front_to_back_verdict(Some(2.98), 600, Some(3.0), 600),
            front_to_back_verdict(Some(2.5), 10, Some(3.0), 600),
        ],
    })
}

/// Times the order A/B means were cleared (shadow_stats reset).
static FTB_AB_RESETS: AtomicU64 = AtomicU64::new(0);

/// Clears both order means (all views and view 64), the off-view tally and the
/// settle state, so one session can rerun a clean view-64 off/on pass. The
/// draw order itself and the frame/bucket tallies are untouched.
pub fn reset_front_to_back_ab() {
    for a in FTB_GPU_US_SUM.iter().chain(&FTB_GPU_SAMPLES).chain(&FTB_V64_US_SUM).chain(&FTB_V64_SAMPLES) {
        a.store(0, Ordering::Relaxed);
    }
    FTB_V64_OFF_VIEW.store(0, Ordering::Relaxed);
    FTB_LAST_ORDER.store(0, Ordering::Relaxed);
    FTB_SETTLE_LEFT.store(0, Ordering::Relaxed);
    FTB_FLIPS.store(0, Ordering::Relaxed);
    FTB_SETTLE_SKIPPED.store(0, Ordering::Relaxed);
    FTB_AB_RESETS.fetch_add(1, Ordering::Relaxed);
}

/// Compact A/B readout for the shadow-stage report beside its reset.
pub fn front_to_back_ab_brief() -> serde_json::Value {
    serde_json::json!({
        "enabled": horizon_front_to_back(),
        "ab_resets": FTB_AB_RESETS.load(Ordering::Relaxed),
        "samples": [gpu_samples(0), gpu_samples(1)],
        "view64_samples": [v64_samples(0), v64_samples(1)],
        "view64_verdict": front_to_back_verdict(v64_mean_ms(1), v64_samples(1), v64_mean_ms(0), v64_samples(0)),
        "alternate": alternate_report(),
    })
}

/// Frames each order needs before the A/B verdict leaves "insufficient".
pub const FTB_AB_MIN_SAMPLES: u64 = 300;
/// Mean terrain GPU ms difference that counts as a real saving or cost.
pub const FTB_AB_GAIN_MS: f64 = 0.05;

fn gpu_samples(slot: usize) -> u64 {
    FTB_GPU_SAMPLES.get(slot).map_or(0, |a| a.load(Ordering::Relaxed))
}

fn gpu_mean_ms(slot: usize) -> Option<f64> {
    let n = gpu_samples(slot);
    let sum = FTB_GPU_US_SUM.get(slot).map_or(0, |a| a.load(Ordering::Relaxed));
    (n > 0).then(|| sum as f64 / n as f64 / 1000.0)
}

/// "saves" / "costs" / "no_gain" for sorted vs old-order mean terrain GPU ms,
/// or "insufficient" until both sides have enough frames.
pub fn front_to_back_verdict(sorted: Option<f64>, sorted_n: u64, old: Option<f64>, old_n: u64) -> &'static str {
    let (Some(s), Some(o)) = (sorted, old) else { return "insufficient" };
    if sorted_n < FTB_AB_MIN_SAMPLES || old_n < FTB_AB_MIN_SAMPLES { return "insufficient"; }
    let saved = o - s;
    if saved >= FTB_AB_GAIN_MS { "saves" } else if saved <= -FTB_AB_GAIN_MS { "costs" } else { "no_gain" }
}

/// One frame's compacted horizon draws: `(page index, index range)`.
pub struct ReuseCache {
    eye: Vec3,
    forward: Vec3,
    planes: [Vec4; 6],
    key: ReuseKey,
    pub draws: Vec<(usize, Range<u32>)>,
    pub disc_skipped: u64,
}

fn normalised(plane: Vec4) -> Vec4 {
    let len = plane.truncate().length();
    if len > 1.0e-12 { plane / len } else { plane }
}

fn camera_still(cache: &ReuseCache, eye: Vec3, forward: Vec3, planes: &[Vec4; 6]) -> bool {
    eye.distance_squared(cache.eye) < REUSE_MAX_MOVE_M * REUSE_MAX_MOVE_M
        && forward.normalize_or_zero().dot(cache.forward.normalize_or_zero()) > REUSE_MIN_FORWARD_DOT
        && cache.planes.iter().zip(planes).all(|(a, b)| {
            (normalised(*a) - normalised(*b)).abs().max_element() <= REUSE_PLANE_TOLERANCE
        })
}

/// Last frame's draws when they still apply, counted as a reused frame. `None`
/// (switch off, camera moved, generation or key changed) means rebuild.
pub fn reuse_draws(key: ReuseKey, eye: Vec3, forward: Vec3, planes: &[Vec4; 6]) -> Option<(Vec<(usize, Range<u32>)>, u64)> {
    if !horizon_batch_reuse() { return None; }
    let guard = REUSE_CACHE.lock().ok()?;
    let cache = guard.as_ref().filter(|c| c.key == key && camera_still(c, eye, forward, planes))?;
    REUSED_FRAMES.fetch_add(1, Ordering::Relaxed);
    Some((cache.draws.clone(), cache.disc_skipped))
}

/// Stores a freshly built draw list; the camera pose becomes the new anchor.
pub fn store_draws(key: ReuseKey, eye: Vec3, forward: Vec3, planes: [Vec4; 6], draws: Vec<(usize, Range<u32>)>, disc_skipped: u64) {
    if !horizon_batch_reuse() { return; }
    REBUILT_FRAMES.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut guard) = REUSE_CACHE.lock() {
        *guard = Some(ReuseCache { eye, forward, planes, key, draws, disc_skipped });
    }
}

pub fn batch_reuse_report() -> serde_json::Value {
    let cached = REUSE_CACHE.lock().ok().and_then(|g| g.as_ref().map(|c| c.draws.len()));
    serde_json::json!({
        "enabled": horizon_batch_reuse(),
        "reused_frames": REUSED_FRAMES.load(Ordering::Relaxed),
        "rebuilt_frames": REBUILT_FRAMES.load(Ordering::Relaxed),
        "cached_draws": cached,
        "max_move_m": REUSE_MAX_MOVE_M,
        "min_forward_dot": REUSE_MIN_FORWARD_DOT,
    })
}
