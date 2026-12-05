//! Multi-draw indirect for chunk meshes (docs/plans/2026-10-22-render-arena-and-horizon-evidence.md, Task 5).
//! Arguments are written in draw-list order and issued as one
//! `multi_draw_indexed_indirect` per run of consecutive draws on the same arena
//! page. Each list owns its buffer: queued writes all land before the frame's
//! submit, so two lists sharing one buffer would both read the last write.
use super::ChunkCache;
use engine_core::CHUNK_SIZE;
use glam::IVec3;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

static ENABLED: AtomicBool = AtomicBool::new(true);
/// Last terrain list `prepare`: runs, draws, longest run, page-change splits.
static RUN_STATS: [AtomicU32; 4] = [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)];

/// Indirect run readout of the last terrain draw list (read-only; draw order unchanged).
pub fn indirect_run_stats() -> serde_json::Value {
    let [runs, draws, max_run, page_splits] = RUN_STATS.each_ref().map(|a| a.load(Ordering::Relaxed));
    let mean_run = if runs == 0 { 0.0 } else { f64::from(draws) / f64::from(runs) };
    let runs_per_draw = if draws == 0 { 0.0 } else { f64::from(runs) / f64::from(draws) };
    let distinct_pages = DISTINCT_PAGES.load(Ordering::Relaxed);
    // Runs a page-sorted list would issue (one per page): the floor a page-sort slice can reach.
    serde_json::json!({"runs":runs,"draws":draws,"mean_run":(mean_run * 100.0).round() / 100.0,
        "max_run":max_run,"page_splits":page_splits,
        "runs_per_draw":(runs_per_draw * 1000.0).round() / 1000.0,
        "distinct_pages":distinct_pages,"excess_runs":runs.saturating_sub(distinct_pages),
        "active":active(),"peak_runs":PEAK_RUNS.load(Ordering::Relaxed),
        "peak_draws":PEAK_DRAWS.load(Ordering::Relaxed),
        "two_sided_runs":LANE_STATS[0].load(Ordering::Relaxed),
        "two_sided_draws":LANE_STATS[1].load(Ordering::Relaxed),
        "samples":SAMPLES.load(Ordering::Relaxed),
        "ring_sort":RING_SORT.load(Ordering::Relaxed),"ring_frames":RING_FRAMES.load(Ordering::Relaxed),
        "list_reuse":list_reuse_on(),"list_reuse_hits":LIST_REUSE_HITS.load(Ordering::Relaxed),
        "list_reuse_misses":LIST_REUSE_MISSES.load(Ordering::Relaxed),
        "near_first":crate::render::terrain_near_first(),
        "ring_draws":RING_DRAWS.each_ref().map(|a| a.load(Ordering::Relaxed)),
        "near_first_ab":near_first_ab_stats(),
        "front_to_back":front_to_back_stats(),
        "route":route_stats(),
        "compact":{"requested":compact_requested(),"live":compact_live_label(),"source":compact_source().unwrap_or("off"),"supported":COUNT_SUPPORTED.load(Ordering::Relaxed),
            "active":compact_active(),"frames":COMPACT_FRAMES.load(Ordering::Relaxed),
            "slots":COMPACT_SLOTS.load(Ordering::Relaxed),"count_draws":COMPACT_RUNS.load(Ordering::Relaxed),
            "missed_frames":COMPACT_MISSED.load(Ordering::Relaxed),
            "survivors":compact_survivors()}})
}

/// Last-frame terrain multi-draw counts: issued runs and draws, and submitted
/// against GPU-cull surviving slots (`null` until a cull readback lands).
pub(crate) fn terrain_cull_telemetry() -> serde_json::Value {
    let [runs, draws, ..] = RUN_STATS.each_ref().map(|a| a.load(Ordering::Relaxed));
    serde_json::json!({"runs":runs,"draws":draws,"gpu_cull":compact_survivors(),
        "adaptive_range":crate::render::frame_pacer::adaptive_indirect_range_report(),
        "range_skipped_chunks":RANGE_SKIPPED.load(Ordering::Relaxed)})
}

/// Chunks the adaptive indirect range cap dropped from last frame's main list.
static RANGE_SKIPPED: AtomicU32 = AtomicU32::new(0);
/// Floor of the adaptive indirect range cap: terrain within 64 m always draws.
const ADAPTIVE_RANGE_NEAR_M: f64 = 64.0;

/// Submitted argument slots against GPU-cull survivors from the latest cull
/// readback (no extra readback); `null` until a readback has landed.
fn compact_survivors() -> serde_json::Value {
    match super::gpu_cull::last_gpu_survivors() {
        Some([surviving, frame, submitted, ..]) => serde_json::json!({"frame":frame,"submitted":submitted,
            "surviving":surviving,"empty_slots":submitted.saturating_sub(surviving)}),
        None => serde_json::Value::Null,
    }
}

/// Device has `MULTI_DRAW_INDIRECT_COUNT` (only requested when `VOXEL_INDIRECT_COMPACT=1`).
static COUNT_SUPPORTED: AtomicBool = AtomicBool::new(false);
/// Terrain draws issued through compacted count draws since startup.
static COMPACT_FRAMES: AtomicU64 = AtomicU64::new(0);
/// Argument slots (upper bound on draws) of the last compacted terrain draw.
static COMPACT_SLOTS: AtomicU32 = AtomicU32::new(0);
/// Count draws (one per arena run) issued by the last compacted terrain draw.
static COMPACT_RUNS: AtomicU32 = AtomicU32::new(0);
/// Terrain draws that fell back to the full argument list while compaction was
/// active (no compacted arguments for this list yet): A/B runs must keep this at 0.
static COMPACT_MISSED: AtomicU64 = AtomicU64::new(0);

/// `--indirect-compact` startup flag (or the older `VOXEL_INDIRECT_COMPACT=1`)
/// packs GPU-culled survivors per run (default off). Parsed once.
fn compact_requested() -> bool {
    compact_source().is_some()
}

/// Which startup switch asked for compaction, if any.
fn compact_source() -> Option<&'static str> {
    static ON: std::sync::OnceLock<Option<&'static str>> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        if std::env::args().skip(1).any(|a| a == "--indirect-compact") {
            Some("flag")
        } else if std::env::var("VOXEL_INDIRECT_COMPACT").as_deref() == Ok("1") {
            Some("env")
        } else {
            None
        }
    })
}

/// Extra device feature to request: none unless compaction was asked for.
pub fn compact_feature(adapter_features: wgpu::Features) -> wgpu::Features {
    if compact_requested() { adapter_features & wgpu::Features::MULTI_DRAW_INDIRECT_COUNT } else { wgpu::Features::empty() }
}

/// Live session override of compaction: 0 follows the launch switch, 1 off, 2 on.
/// "On" still needs the launch switch, which requests the device feature.
static COMPACT_LIVE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Live compaction switch (cull op); `None` returns to the launch switch.
pub fn set_compact_live(enabled: Option<bool>) {
    COMPACT_LIVE.store(match enabled { None => 0, Some(false) => 1, Some(true) => 2 }, Ordering::Relaxed);
}

fn compact_live_label() -> &'static str {
    match COMPACT_LIVE.load(Ordering::Relaxed) { 1 => "off", 2 => "on", _ => "launch" }
}

/// Compaction state for the cull op reply.
pub fn compact_live_state() -> serde_json::Value {
    let blocked = if !compact_requested() { Some("not_requested_at_launch") }
        else if !COUNT_SUPPORTED.load(Ordering::Relaxed) { Some("no_count_feature") }
        else { None };
    serde_json::json!({"live":compact_live_label(),"requested":compact_requested(),"active":compact_active(),
        "blocked_by":blocked})
}

/// Whether the GPU cull pass should compact this frame's terrain arguments.
pub(in crate::render) fn compact_active() -> bool {
    COMPACT_LIVE.load(Ordering::Relaxed) != 1
        && compact_requested() && COUNT_SUPPORTED.load(Ordering::Relaxed) && active()
}

/// Compacted arguments and per-run counts written by the GPU cull pass for one prepared list.
struct Compacted {
    args: wgpu::Buffer,
    counts: wgpu::Buffer,
    draws: usize,
}
/// Runs and draws summed over every terrain list `prepare` since startup or the last reset.
static ROUTE_RUNS: AtomicU64 = AtomicU64::new(0);
static ROUTE_DRAWS: AtomicU64 = AtomicU64::new(0);

/// Route-wide totals: the runs/draws ratio a page-sort slice must beat over a whole route.
fn route_stats() -> serde_json::Value {
    let (runs, draws) = (ROUTE_RUNS.load(Ordering::Relaxed), ROUTE_DRAWS.load(Ordering::Relaxed));
    let samples = SAMPLES.load(Ordering::Relaxed);
    let per = |total: u64| if samples == 0 { 0.0 } else { (total as f64 / f64::from(samples) * 100.0).round() / 100.0 };
    let ratio = if draws == 0 { 0.0 } else { (runs as f64 / draws as f64 * 1000.0).round() / 1000.0 };
    serde_json::json!({"runs":runs,"draws":draws,"runs_per_frame":per(runs),"draws_per_frame":per(draws),
        "runs_per_draw":ratio})
}

/// Zeroes the route totals, peaks and sample count (start of a measured route).
pub fn reset_indirect_run_stats() {
    for a in [&ROUTE_RUNS, &ROUTE_DRAWS, &LIST_REUSE_HITS, &LIST_REUSE_MISSES] {
        a.store(0, Ordering::Relaxed);
    }
    for a in [&SAMPLES, &PEAK_RUNS, &PEAK_DRAWS] {
        a.store(0, Ordering::Relaxed);
    }
    for a in &NEAR_FIRST_AB {
        a.store(0, Ordering::Relaxed);
    }
}
/// Last terrain list's two-sided (tuft) lane: runs, draws. Issued alongside the main runs.
static LANE_STATS: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
/// Terrain list `prepare` calls since startup (how many frames fed the readout).
static SAMPLES: AtomicU32 = AtomicU32::new(0);
/// Largest runs / draws of any terrain list `prepare` since startup (route-wide peak).
static PEAK_RUNS: AtomicU32 = AtomicU32::new(0);
static PEAK_DRAWS: AtomicU32 = AtomicU32::new(0);
/// Distinct arena pages in the last terrain list `prepare` (lower bound on runs).
static DISTINCT_PAGES: AtomicU32 = AtomicU32::new(0);

/// `[runs, draws, max_run, page_splits]` of packed `(page, offset, count)` runs.
fn run_stats(runs: &[(u32, u64, u32)]) -> [u32; 4] {
    let count = u32::try_from(runs.len()).unwrap_or(u32::MAX);
    let draws = runs.iter().fold(0u32, |sum, r| sum.saturating_add(r.2));
    let max_run = runs.iter().map(|r| r.2).max().unwrap_or(0);
    [count, draws, max_run, count.saturating_sub(1)]
}
static SUPPORTED: AtomicBool = AtomicBool::new(false);
const ARGS_BYTES: u64 = std::mem::size_of::<wgpu::util::DrawIndexedIndirectArgs>() as u64;

/// `--benchmark-no-multidraw` turns this off for A/B runs.
pub fn set_enabled(enabled: bool) {
    ENABLED.store(enabled, Ordering::Relaxed);
}

/// Recorded once at device creation from the adapter and device capabilities.
///
/// Each draw selects its draw-offset slot through `first_instance`, so without
/// `INDIRECT_FIRST_INSTANCE` every draw goes through the direct path instead.
pub fn set_supported(adapter: &wgpu::Adapter, device_features: wgpu::Features) {
    let flags = adapter.get_downlevel_capabilities().flags;
    let supported = flags.contains(wgpu::DownlevelFlags::INDIRECT_EXECUTION)
        && device_features.contains(wgpu::Features::INDIRECT_FIRST_INSTANCE);
    SUPPORTED.store(supported, Ordering::Relaxed);
    COUNT_SUPPORTED.store(device_features.contains(wgpu::Features::MULTI_DRAW_INDIRECT_COUNT), Ordering::Relaxed);
}

/// `VOXEL_FACE_CULL=0` draws every face group, for A/B runs of one build.
fn face_culling() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("VOXEL_FACE_CULL").as_deref() != Ok("0"))
}

pub fn active() -> bool {
    ENABLED.load(Ordering::Relaxed) && SUPPORTED.load(Ordering::Relaxed)
}

/// Runs of consecutive equal pages as `(page, first_draw, count)`.
#[cfg(test)]
pub(in crate::render) fn split_runs(pages: &[u32]) -> Vec<(u32, u32, u32)> {
    let mut runs: Vec<(u32, u32, u32)> = Vec::new();
    for (i, &page) in pages.iter().enumerate() {
        match runs.last_mut() {
            Some(run) if run.0 == page => run.2 += 1,
            _ => runs.push((page, i as u32, 1)),
        }
    }
    runs
}

/// Terrain list sorted by (distance ring, page) instead of pure near-first (default off).
static RING_SORT: AtomicBool = AtomicBool::new(false);
/// Terrain list `prepare` calls that applied the ring sort since startup.
static RING_FRAMES: AtomicU64 = AtomicU64::new(0);

/// Exact-input reuse of the terrain indirect draw list (default off).
/// 0 follows `--terrain-list-reuse`, 1 forces off, 2 forces on.
static LIST_REUSE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static LIST_REUSE_HITS: AtomicU64 = AtomicU64::new(0);
static LIST_REUSE_MISSES: AtomicU64 = AtomicU64::new(0);

fn list_reuse_flag() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).all(|a| a != "--no-terrain-list-reuse"))
}

/// `--terrain-list-reuse` or tune `terrain_list_reuse` toggles exact-input list reuse.
pub fn set_list_reuse(on: bool) {
    LIST_REUSE.store(if on { 2 } else { 1 }, Ordering::Relaxed);
}

pub fn list_reuse_on() -> bool {
    match LIST_REUSE.load(Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => list_reuse_flag(),
    }
}

/// `--terrain-ring-sort` or tune `terrain_ring_sort` turns the ring-bucketed page sort on.
pub fn set_ring_sort(on: bool) {
    RING_SORT.store(on, Ordering::Relaxed);
}

/// Ring sort switch as read by this frame's terrain list (frames.csv A/B split).
pub fn ring_sort_on() -> bool {
    RING_SORT.load(Ordering::Relaxed)
}

/// Pulled-in coarse switchover radius (chunks) this frame's grouping used; 0 = no pull (frames.csv A/B split).
pub fn coarse_ring_active_chunks() -> u32 {
    u32::try_from(super::visibility::active_coarse_ring_chunks()).unwrap_or(0)
}

/// System `terrain_near_first` (default off): ring order by chunk distance and no prepass.
static NEAR_FIRST: AtomicBool = AtomicBool::new(false);
/// Draws per ring (near, mid, far) of the last ring-ordered terrain list; zeros when unordered.
static RING_DRAWS: [AtomicU32; 3] = [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)];

/// Set once per frame from `render::terrain_near_first()` before the terrain list is built.
pub fn set_near_first(on: bool) {
    NEAR_FIRST.store(on, Ordering::Relaxed);
}

pub fn near_first_on() -> bool {
    NEAR_FIRST.load(Ordering::Relaxed)
}

/// Terrain list `prepare` calls and draws summed per near-first state since the last
/// reset: [lists_off, draws_off, lists_on, draws_on]. Lets one toggled run check that
/// the drawn count matches with the order on and off (report only).
static NEAR_FIRST_AB: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// A/B readout of the near-first order: lists, draws and mean draws per list for each state.
fn near_first_ab_stats() -> serde_json::Value {
    let [lists_off, draws_off, lists_on, draws_on] = NEAR_FIRST_AB.each_ref().map(|a| a.load(Ordering::Relaxed));
    let mean = |draws: u64, lists: u64| if lists == 0 { 0.0 } else { (draws as f64 / lists as f64 * 100.0).round() / 100.0 };
    serde_json::json!({"off":{"lists":lists_off,"draws":draws_off,"draws_per_list":mean(draws_off, lists_off)},
        "on":{"lists":lists_on,"draws":draws_on,"draws_per_list":mean(draws_on, lists_on)}})
}

/// `--terrain-front-to-back` (default off): opaque terrain draws stable-sorted by
/// 8 radial rings of 32 m from the camera chunk, no page key inside a ring.
static FRONT_TO_BACK: AtomicBool = AtomicBool::new(false);
/// Ring width and count of the front-to-back sort (last ring holds everything past 224 m).
pub(in crate::render) const FRONT_TO_BACK_RING_M: f64 = 32.0;
pub(in crate::render) const FRONT_TO_BACK_RINGS: u8 = 8;

/// Parsed once at startup; the `terrain_cost_split` op may flip it for an A/B run.
pub fn set_front_to_back(on: bool) {
    FRONT_TO_BACK.store(on, Ordering::Relaxed);
}

pub fn front_to_back_on() -> bool {
    FRONT_TO_BACK.load(Ordering::Relaxed)
}

/// Draws per 32 m radial ring of the last front-to-back terrain list; zeros while the sort is off.
static FRONT_TO_BACK_RING_DRAWS: [AtomicU32; FRONT_TO_BACK_RINGS as usize] = [const { AtomicU32::new(0) }; FRONT_TO_BACK_RINGS as usize];

/// Read-only readout of the front-to-back bucketing (switch, ring width, per-ring draw counts).
fn front_to_back_stats() -> serde_json::Value {
    serde_json::json!({"on":front_to_back_on(),"ring_m":FRONT_TO_BACK_RING_M,
        "rings":FRONT_TO_BACK_RING_DRAWS.each_ref().map(|a| a.load(Ordering::Relaxed))})
}

/// Radial ring 0..8 of a chunk: distance between its centre and the camera chunk's centre, 32 m per ring.
fn radial_ring(coord: IVec3, eye_voxels: glam::DVec3) -> u8 {
    let size = f64::from(CHUNK_SIZE);
    let half = glam::DVec3::splat(size * 0.5);
    let eye_chunk = (eye_voxels / size).floor() * size + half;
    let centre = (coord * CHUNK_SIZE).as_dvec3() + half;
    let ring = (centre.distance(eye_chunk) / FRONT_TO_BACK_RING_M).floor();
    if ring.is_finite() && ring >= 0.0 {
        ring.min(f64::from(FRONT_TO_BACK_RINGS - 1)) as u8
    } else {
        FRONT_TO_BACK_RINGS - 1
    }
}

/// Near-first ring by Chebyshev chunk distance from the eye chunk: 0 (0-8), 1 (9-24), 2 (25+).
/// While a coarse-ring pull is active, ring 1 ends at the pulled-in coarse boundary
/// so fine and coarse meshes land in separate groups.
fn chunk_ring(coord: IVec3, eye_voxels: glam::DVec3) -> u8 {
    let eye = (eye_voxels / f64::from(CHUNK_SIZE)).floor();
    let d = (coord.as_dvec3() - eye).abs().max_element();
    let coarse = super::visibility::active_coarse_ring_chunks();
    let outer = if coarse > 0 { f64::from(coarse.max(9)) } else { 24.0 };
    if d <= 8.0 { 0 } else if d <= outer { 1 } else { 2 }
}

/// Ring of a chunk by centre distance from the eye: 0 (<64 m), 1 (<192 m), 2 (farther).
/// One voxel is one metre at the default scale.
fn distance_ring(coord: IVec3, eye_voxels: glam::DVec3) -> u8 {
    if FRONT_TO_BACK.load(Ordering::Relaxed) {
        return radial_ring(coord, eye_voxels);
    }
    if NEAR_FIRST.load(Ordering::Relaxed) {
        return chunk_ring(coord, eye_voxels);
    }
    let half = f64::from(CHUNK_SIZE) * 0.5;
    let centre = (coord * CHUNK_SIZE).as_dvec3() + glam::DVec3::splat(half);
    let d2 = centre.distance_squared(eye_voxels);
    if d2 < 64.0 * 64.0 { 0 } else if d2 < 192.0 * 192.0 { 1 } else { 2 }
}

/// Cutout (two-sided) draws the last main terrain list left out (`--terrain-cutout-range-m`).
static SKIPPED_CUTOUT: AtomicU32 = AtomicU32::new(0);

/// Skipped cutout draws of the last main terrain list; 0 with the flag off.
pub(in crate::render) fn skipped_cutout_draws() -> u32 {
    SKIPPED_CUTOUT.load(Ordering::Relaxed)
}

/// Tuft indices the skipped cutout draws held (the geometry and overdraw the cap removed).
static SKIPPED_CUTOUT_INDICES: AtomicU32 = AtomicU32::new(0);

/// Skipped cutout indices of the last main terrain list; 0 with the flag off.
pub(in crate::render) fn skipped_cutout_indices() -> u32 {
    SKIPPED_CUTOUT_INDICES.load(Ordering::Relaxed)
}

/// Water draws the last main terrain list left out (`--terrain-translucent-range-m`).
static SKIPPED_TRANSLUCENT: AtomicU32 = AtomicU32::new(0);

/// Skipped water draws of the last main terrain list; 0 with the flag off.
pub(in crate::render) fn skipped_translucent_draws() -> u32 {
    SKIPPED_TRANSLUCENT.load(Ordering::Relaxed)
}

/// Water indices the skipped draws held.
static SKIPPED_TRANSLUCENT_INDICES: AtomicU32 = AtomicU32::new(0);

/// Skipped water indices of the last main terrain list; 0 with the flag off.
pub(in crate::render) fn skipped_translucent_indices() -> u32 {
    SKIPPED_TRANSLUCENT_INDICES.load(Ordering::Relaxed)
}

/// Chunks of the last main terrain list whose mesh carries a separate water group
/// (uploaded while the translucent range was on); only these can be capped, so a
/// live override shows its coverage here until older meshes re-upload.
static SPLIT_TRANSLUCENT: AtomicU32 = AtomicU32::new(0);

/// Water-split chunks of the last main terrain list; 0 while no mesh was split.
pub(in crate::render) fn split_translucent_chunks() -> u32 {
    SPLIT_TRANSLUCENT.load(Ordering::Relaxed)
}

/// Chunk centre farther than `range` voxels from the eye (1 voxel = 1 m at default scale).
fn beyond_range(coord: IVec3, eye_voxels: glam::DVec3, range: f64) -> bool {
    let half = f64::from(CHUNK_SIZE) * 0.5;
    let centre = (coord * CHUNK_SIZE).as_dvec3() + glam::DVec3::splat(half);
    centre.distance_squared(eye_voxels) > range * range
}

/// Per-chunk (non-multidraw) path: eye and range for the cutout cap, `None`
/// when the cap is off or no flat eye exists (old path).
pub(in crate::render) fn direct_cutout_eye(eye_voxels: Option<glam::DVec3>) -> Option<(glam::DVec3, f64)> {
    let (m, from_pacer) = cutout_cap_m();
    DIRECT_CUTOUT_FROM_PACER.store(from_pacer && eye_voxels.is_some(), Ordering::Relaxed);
    eye_voxels.filter(|_| m > 0.0).map(|eye| (eye, f64::from(m)))
}

/// Per-chunk path: the last `direct_cutout_eye` took its range from the pacer cull.
static DIRECT_CUTOUT_FROM_PACER: AtomicBool = AtomicBool::new(false);
/// Indirect list path: the list being built took its cutout range from the pacer cull.
static LIST_CUTOUT_FROM_PACER: AtomicBool = AtomicBool::new(false);

/// Cutout cap in metres and whether it came from `--pacer-far-cutout-cull`:
/// the launch/live range wins; else the pacer range (0.0 = old path).
fn cutout_cap_m() -> (f32, bool) {
    let m = super::terrain_cutout_range_m();
    if m > 0.0 {
        return (m, false);
    }
    let pacer = crate::render::frame_pacer::pacer_far_cutout_range_m(CHUNK_SIZE);
    (pacer, pacer > 0.0)
}

/// Per-chunk path: true when this chunk's tuft draw lies beyond the cutout cap.
pub(in crate::render) fn direct_cutout_beyond(coord: IVec3, cutout_eye: Option<(glam::DVec3, f64)>) -> bool {
    cutout_eye.is_some_and(|(eye, range)| beyond_range(coord, eye, range))
}

/// Per-chunk path: publish the main pass's skipped tuft draws and indices into
/// the same counters the indirect list uses.
pub(in crate::render) fn record_direct_cutout_skips(draws: u32, indices: u32) {
    SKIPPED_CUTOUT.store(draws, Ordering::Relaxed);
    SKIPPED_CUTOUT_INDICES.store(indices, Ordering::Relaxed);
    if DIRECT_CUTOUT_FROM_PACER.load(Ordering::Relaxed) {
        crate::render::frame_pacer::note_pacer_far_cutout_culled(draws, indices);
    }
}

/// Stable order of draw indices by (ring, page): near rings first, list order kept within a page.
fn ring_page_order(rings: &[u8], pages: impl Iterator<Item = u32>, order: &mut Vec<u32>) {
    order.clear();
    order.extend(0..u32::try_from(rings.len()).unwrap_or(u32::MAX));
    let keys: Vec<(u8, u32)> = rings.iter().copied().zip(pages).collect();
    order.sort_by_key(|&i| keys.get(i as usize).copied().unwrap_or((u8::MAX, u32::MAX)));
}

/// Stable sort by page: one run per page, list order kept within each page.
fn group_by_page<T>(draws: &mut [(u32, T)]) {
    // Already grouped (one page, or an unchanged order): skip the stable sort's scratch buffer.
    if draws.is_sorted_by_key(|&(page, _)| page) {
        return;
    }
    draws.sort_by_key(|&(page, _)| page);
}

/// Exact-input key for skipping `prepare_ordered` when nothing changed.
#[derive(Clone, Copy, PartialEq, Eq)]
struct ListKey {
    mesh_epoch: u64,
    eye_bits: Option<[u64; 3]>,
    switches: u8,
    cutout_bits: u32,
    liquid_bits: u32,
    range_chunks: Option<u32>,
    list_hash: u64,
    len: u32,
}

fn fold_list_hash(mut hash: u64, coord: IVec3, slot: u32) -> u64 {
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let hi = ((coord.x as u32) as u64) | (((coord.y as u32) as u64) << 32);
    let lo = ((coord.z as u32) as u64) | (u64::from(slot) << 32);
    hash ^= hi;
    hash = hash.wrapping_mul(PRIME);
    hash ^= lo;
    hash.wrapping_mul(PRIME)
}

/// One draw list's indirect argument buffer.
#[derive(Default)]
pub(in crate::render) struct IndirectDraws {
    buffer: Option<wgpu::Buffer>,
    capacity: u64,
    /// `(page, byte offset, draw count)` from the last `prepare`.
    runs: Vec<(u32, u64, u32)>,
    // Retain CPU staging capacity just as we retain the GPU argument buffer.
    draws: Vec<(u32, wgpu::util::DrawIndexedIndirectArgs)>,
    upload_bytes: Vec<u8>,
    uploaded_bytes: Vec<u8>,
    /// Chunk of each draw, in argument order (ungrouped lists only; gpu_cull.rs).
    coords: Vec<IVec3>,
    /// Indices of every listed mesh before face-group culling (last `prepare`).
    total_indices: usize,
    /// Two-sided tuft runs of the same meshes, in their own buffer; the
    /// caller draws them with a no-cull pipeline (`draw_two_sided`).
    two_sided: Option<Box<IndirectDraws>>,
    /// Reused scratch for the distinct-page count of the run readout.
    page_scratch: Vec<u32>,
    /// Set by the GPU cull pass after compacting this frame's list; cleared by every prepare.
    compact: std::sync::Mutex<Option<Compacted>>,
    /// Distance ring of each draw (ring-sorted terrain lists only) and the reorder scratch.
    rings: Vec<u8>,
    ring_order: Vec<u32>,
    /// Bumped on every argument buffer write (GPU cull reuse gate).
    upload_generation: u64,
    /// Tuft draws left out of the two-sided lane by the last prepare's cutout range.
    last_cutout_skipped: u32,
    /// Exact-input cache for `--terrain-list-reuse`.
    last_key: Option<ListKey>,
    last_result: (usize, usize),
    scratch: Vec<(IVec3, u32)>,
}

impl IndirectDraws {
    /// Count of argument buffer writes so far; unchanged means the GPU-written
    /// instance counts from the last cull are still in the buffer.
    pub(in crate::render) fn upload_generation(&self) -> u64 {
        self.upload_generation
    }

    /// Index of each draw's run start, in argument order (compaction output base).
    pub(in crate::render) fn run_bases(&self) -> impl Iterator<Item = u32> + '_ {
        self.runs.iter().flat_map(|&(_, offset, count)| {
            std::iter::repeat_n(u32::try_from(offset / ARGS_BYTES).unwrap_or(u32::MAX), count as usize)
        })
    }

    /// Hands over the compacted arguments for this frame's draws (GPU cull pass).
    pub(in crate::render) fn set_compacted(&self, args: wgpu::Buffer, counts: wgpu::Buffer) {
        if let Ok(mut slot) = self.compact.lock() {
            *slot = Some(Compacted { args, counts, draws: self.draws.len() });
        }
    }

    /// `multi_draw_indexed_indirect` runs issued by `draw` for the last `prepare` (frames.csv).
    pub(in crate::render) fn run_count(&self) -> usize {
        self.runs.len()
    }

    /// Argument slots (one per draw) in the last `prepare` (frames.csv submitted count).
    pub(in crate::render) fn slot_count(&self) -> usize {
        self.draws.len()
    }

    /// Index count the last `prepare` would submit with no face culling.
    pub(in crate::render) fn full_indices(&self) -> usize {
        self.total_indices
    }

    /// Writes arguments for the meshes at `coords` (in order, skipping ones with
    /// no geometry) and records the per-page runs. Returns (draws, indices).
    /// `slot_of` gives each mesh's draw-offset slot, written to `first_instance`.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::render) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        cache: &ChunkCache,
        coords: impl Iterator<Item = IVec3>,
        mut slot_of: impl FnMut(IVec3) -> u32,
        eye_voxels: Option<glam::DVec3>,
        reuse_ok: bool,
    ) -> (usize, usize) {
        let ring_sort = RING_SORT.load(Ordering::Relaxed);
        let near_first = NEAR_FIRST.load(Ordering::Relaxed);
        let front_to_back = FRONT_TO_BACK.load(Ordering::Relaxed);
        let ring_eye = eye_voxels.filter(|_| ring_sort || near_first || front_to_back);
        if ring_eye.is_some() {
            RING_FRAMES.fetch_add(1, Ordering::Relaxed);
        }
        let (cutout_m, cutout_from_pacer) = cutout_cap_m();
        LIST_CUTOUT_FROM_PACER.store(cutout_from_pacer && eye_voxels.is_some(), Ordering::Relaxed);
        let cutout_eye = eye_voxels.filter(|_| cutout_m > 0.0).map(|eye| (eye, f64::from(cutout_m)));
        let liquid_m = super::terrain_translucent_range_m();
        let liquid_eye = eye_voxels.filter(|_| liquid_m > 0.0).map(|eye| (eye, f64::from(liquid_m)));
        // Adaptive draw radius cap (`--adaptive-indirect-terrain-range`); never
        // below 64 m so near terrain is untouched. `None` keeps the old path.
        let range_chunks = crate::render::frame_pacer::adaptive_indirect_range_chunks();
        let range_eye = eye_voxels.zip(range_chunks)
            .map(|(eye, chunks)| (eye, (f64::from(chunks) * f64::from(CHUNK_SIZE)).max(ADAPTIVE_RANGE_NEAR_M)));
        let mut range_skipped = 0u32;
        let coords = coords.filter(|&c| {
            let beyond = range_eye.is_some_and(|(eye, range)| beyond_range(c, eye, range));
            if beyond { range_skipped = range_skipped.saturating_add(1); }
            !beyond
        });
        let face_cull = face_culling();
        let result = if list_reuse_on() && reuse_ok {
            self.scratch.clear();
            let mut list_hash = 0xcbf2_9ce4_8422_2325u64;
            for coord in coords {
                let slot = slot_of(coord);
                self.scratch.push((coord, slot));
                list_hash = fold_list_hash(list_hash, coord, slot);
            }
            let switches = u8::from(ring_sort)
                | (u8::from(near_first) << 1)
                | (u8::from(front_to_back) << 2)
                | (u8::from(face_cull) << 3);
            let key = ListKey {
                mesh_epoch: cache.gpu_meshes.epoch(),
                eye_bits: eye_voxels.map(|e| [e.x.to_bits(), e.y.to_bits(), e.z.to_bits()]),
                switches,
                cutout_bits: cutout_m.to_bits(),
                liquid_bits: liquid_m.to_bits(),
                range_chunks,
                list_hash,
                len: u32::try_from(self.scratch.len()).unwrap_or(u32::MAX),
            };
            if self.last_key == Some(key) {
                LIST_REUSE_HITS.fetch_add(1, Ordering::Relaxed);
                if let Ok(slot) = self.compact.get_mut() {
                    *slot = None;
                }
                self.last_result
            } else {
                LIST_REUSE_MISSES.fetch_add(1, Ordering::Relaxed);
                let scratch = std::mem::take(&mut self.scratch);
                let res = self.prepare_ordered(device, queue, cache, scratch.iter().map(|&(c, _)| c), &mut slot_of, false, true, eye_voxels.filter(|_| face_cull), ring_eye, cutout_eye, liquid_eye);
                self.scratch = scratch;
                self.last_key = Some(key);
                self.last_result = res;
                res
            }
        } else {
            if list_reuse_on() {
                LIST_REUSE_MISSES.fetch_add(1, Ordering::Relaxed);
            }
            self.last_key = None;
            self.prepare_ordered(device, queue, cache, coords, slot_of, false, true, eye_voxels.filter(|_| face_cull), ring_eye, cutout_eye, liquid_eye)
        };
        RANGE_SKIPPED.store(range_skipped, Ordering::Relaxed);
        let mut per_ring = [0u32; 3];
        if ring_eye.is_some() {
            for &ring in &self.rings {
                // Front-to-back rings 2..8 fold into the far counter.
                if let Some(n) = per_ring.get_mut(usize::from(ring.min(2))) {
                    *n = n.saturating_add(1);
                }
            }
        }
        for (slot, value) in RING_DRAWS.iter().zip(per_ring) {
            slot.store(value, Ordering::Relaxed);
        }
        let mut radial = [0u32; FRONT_TO_BACK_RINGS as usize];
        if ring_eye.is_some() && FRONT_TO_BACK.load(Ordering::Relaxed) {
            for &ring in &self.rings {
                if let Some(n) = radial.get_mut(usize::from(ring)) {
                    *n = n.saturating_add(1);
                }
            }
        }
        for (slot, value) in FRONT_TO_BACK_RING_DRAWS.iter().zip(radial) {
            slot.store(value, Ordering::Relaxed);
        }
        let stats = run_stats(&self.runs);
        crate::render::frame_pacer::record_indirect_range_draws(stats[1], range_skipped);
        for (slot, value) in RUN_STATS.iter().zip(stats) {
            slot.store(value, Ordering::Relaxed);
        }
        PEAK_RUNS.fetch_max(stats[0], Ordering::Relaxed);
        PEAK_DRAWS.fetch_max(stats[1], Ordering::Relaxed);
        let lane = self.two_sided.as_ref().map_or([0; 4], |lane| run_stats(&lane.runs));
        LANE_STATS[0].store(lane[0], Ordering::Relaxed);
        LANE_STATS[1].store(lane[1], Ordering::Relaxed);
        SAMPLES.fetch_add(1, Ordering::Relaxed);
        let ab = if NEAR_FIRST.load(Ordering::Relaxed) { 2 } else { 0 };
        NEAR_FIRST_AB[ab].fetch_add(1, Ordering::Relaxed);
        NEAR_FIRST_AB[ab + 1].fetch_add(u64::from(stats[1]), Ordering::Relaxed);
        ROUTE_RUNS.fetch_add(u64::from(stats[0]), Ordering::Relaxed);
        ROUTE_DRAWS.fetch_add(u64::from(stats[1]), Ordering::Relaxed);
        self.page_scratch.clear();
        self.page_scratch.extend(self.runs.iter().map(|r| r.0));
        self.page_scratch.sort_unstable();
        self.page_scratch.dedup();
        DISTINCT_PAGES.store(u32::try_from(self.page_scratch.len()).unwrap_or(u32::MAX), Ordering::Relaxed);
        result
    }

    /// `prepare`, but one run per arena page, keeping list order within a page.
    ///
    /// Neighbouring chunks rarely share a page, so a list in spatial order
    /// splits into about one run (and one vertex/index rebind) per draw. For
    /// depth-only passes the lost cross-page order costs less than the rebinds.
    /// `tufts == false` leaves the two-sided lane empty, for callers that never
    /// call `draw_two_sided` on this list (no build, sort or upload of unused runs).
    pub(in crate::render) fn prepare_grouped(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        cache: &ChunkCache,
        coords: impl Iterator<Item = IVec3>,
        mut slot_of: impl FnMut(IVec3) -> u32,
        tufts: bool,
    ) -> (usize, usize) {
        self.scratch.clear();
        let mut list_hash = 0xcbf2_9ce4_8422_2325u64;
        for coord in coords {
            let slot = slot_of(coord);
            self.scratch.push((coord, slot));
            list_hash = fold_list_hash(list_hash, coord, slot);
        }
        let key = ListKey {
            mesh_epoch: cache.gpu_meshes.epoch(),
            eye_bits: None,
            switches: 0x80u8.wrapping_add(u8::from(tufts)),
            cutout_bits: 0,
            liquid_bits: 0,
            range_chunks: None,
            list_hash,
            len: u32::try_from(self.scratch.len()).unwrap_or(u32::MAX),
        };
        if self.last_key == Some(key) {
            return self.last_result;
        }
        let scratch = std::mem::take(&mut self.scratch);
        let res = self.prepare_ordered(device, queue, cache, scratch.iter().map(|&(c, _)| c), &mut slot_of, true, tufts, None, None, None, None);
        self.scratch = scratch;
        self.last_key = Some(key);
        self.last_result = res;
        res
    }

    /// `prepare_grouped` with tufts whose chunk centre lies beyond
    /// `cutout_eye` (eye in voxels, range in voxels) left out of the two-sided
    /// lane. Opaque runs are unchanged. Returns the tuft draws left out.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::render) fn prepare_grouped_cut(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        cache: &ChunkCache,
        coords: impl Iterator<Item = IVec3>,
        slot_of: impl FnMut(IVec3) -> u32,
        cutout_eye: (glam::DVec3, f64),
    ) -> u32 {
        self.last_key = None;
        self.prepare_ordered(device, queue, cache, coords, slot_of, true, true, None, None, Some(cutout_eye), None);
        self.last_cutout_skipped
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_ordered(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        cache: &ChunkCache,
        coords: impl Iterator<Item = IVec3>,
        mut slot_of: impl FnMut(IVec3) -> u32,
        group_pages: bool,
        tufts: bool,
        eye_voxels: Option<glam::DVec3>,
        ring_eye: Option<glam::DVec3>,
        cutout_eye: Option<(glam::DVec3, f64)>,
        liquid_eye: Option<(glam::DVec3, f64)>,
    ) -> (usize, usize) {
        let mut cutout_skipped = 0u32;
        let mut cutout_skipped_indices = 0u32;
        let mut liquid_skipped = 0u32;
        let mut liquid_skipped_indices = 0u32;
        let mut liquid_split = 0u32;
        self.draws.clear();
        self.coords.clear();
        self.rings.clear();
        if let Ok(slot) = self.compact.get_mut() {
            *slot = None;
        }
        self.total_indices = 0;
        let mut indices = 0usize;
        let lane = self.two_sided.get_or_insert_with(Default::default);
        lane.draws.clear();
        lane.coords.clear();
        for coord in coords {
            let Some(slice) = cache.draw_slice(coord) else { continue };
            self.total_indices += slice.index_range.len() + slice.two_sided.len();
            let first_instance = slot_of(coord);
            if tufts && !slice.two_sided.is_empty() && cutout_eye.is_some_and(|(eye, range)| beyond_range(coord, eye, range)) {
                cutout_skipped = cutout_skipped.saturating_add(1);
                cutout_skipped_indices = cutout_skipped_indices.saturating_add(u32::try_from(slice.two_sided.len()).unwrap_or(u32::MAX));
            } else if tufts && !slice.two_sided.is_empty() {
                indices += slice.two_sided.len();
                lane.draws.push((slice.page, wgpu::util::DrawIndexedIndirectArgs {
                    index_count: slice.two_sided.len() as u32,
                    instance_count: 1,
                    first_index: slice.two_sided.start,
                    base_vertex: slice.base_vertex,
                    first_instance,
                }));
            }
            // Chunk-local eye: the subtraction is in f64, so far chunks keep voxel accuracy.
            let eye = eye_voxels.map(|eye| (eye - (coord * CHUNK_SIZE).as_dvec3()).as_vec3());
            let ring = ring_eye.map(|eye| distance_ring(coord, eye));
            let draws = &mut self.draws;
            let draw_coords = &mut self.coords;
            let rings = &mut self.rings;
            if slice.faces.liquid != 0 {
                liquid_split = liquid_split.saturating_add(1);
            }
            let skip = if slice.faces.liquid != 0 && liquid_eye.is_some_and(|(eye, range)| beyond_range(coord, eye, range)) {
                liquid_skipped = liquid_skipped.saturating_add(1);
                liquid_skipped_indices = liquid_skipped_indices.saturating_add(slice.faces.liquid);
                slice.faces.liquid
            } else { 0 };
            slice.faces.runs_from(eye, slice.index_range.len() as u32, skip, |first, count| {
                indices += count as usize;
                draws.push((slice.page, wgpu::util::DrawIndexedIndirectArgs {
                    index_count: count,
                    instance_count: 1,
                    first_index: slice.index_range.start + first,
                    base_vertex: slice.base_vertex,
                    first_instance,
                }));
                // Grouped lists drop their coords (no GPU cull input), so never record them.
                if !group_pages {
                    draw_coords.push(coord);
                }
                if let Some(ring) = ring {
                    rings.push(ring);
                }
            });
        }
        self.last_cutout_skipped = cutout_skipped;
        if group_pages {
            group_by_page(&mut self.draws);
        } else if ring_eye.is_some() && self.rings.len() == self.draws.len() {
            self.apply_ring_order();
        }
        if !group_pages {
            SKIPPED_CUTOUT.store(cutout_skipped, Ordering::Relaxed);
            SKIPPED_CUTOUT_INDICES.store(cutout_skipped_indices, Ordering::Relaxed);
            if LIST_CUTOUT_FROM_PACER.load(Ordering::Relaxed) {
                crate::render::frame_pacer::note_pacer_far_cutout_culled(cutout_skipped, cutout_skipped_indices);
            }
            SKIPPED_TRANSLUCENT.store(liquid_skipped, Ordering::Relaxed);
            SKIPPED_TRANSLUCENT_INDICES.store(liquid_skipped_indices, Ordering::Relaxed);
            SPLIT_TRANSLUCENT.store(liquid_split, Ordering::Relaxed);
        }
        let mut lane_draws = 0;
        if let Some(lane) = self.two_sided.as_mut() {
            // Always page-grouped: grass is depth-tested, order buys little.
            group_by_page(&mut lane.draws);
            lane.pack_arguments();
            lane.upload(device, queue, "chunk two-sided indirect draws");
            lane_draws = lane.draws.len();
        }
        self.pack_arguments();
        if self.upload_bytes.is_empty() {
            return (lane_draws, indices);
        }
        self.upload(device, queue, "chunk indirect draws");
        (self.draws.len() + lane_draws, indices)
    }

    /// Reorders draws (and their GPU-cull coords) by (ring, page), keeping list order inside a page.
    fn apply_ring_order(&mut self) {
        // Front-to-back: stable sort by ring alone, so list order is kept inside a ring.
        let by_ring = FRONT_TO_BACK.load(Ordering::Relaxed);
        ring_page_order(&self.rings, self.draws.iter().map(|d| if by_ring { 0 } else { d.0 }), &mut self.ring_order);
        if self.ring_order.windows(2).all(|w| w[0] < w[1]) {
            return;
        }
        let draws: Vec<_> = self.ring_order.iter().filter_map(|&i| self.draws.get(i as usize).copied()).collect();
        let keep_coords = self.coords.len() == self.draws.len();
        if keep_coords {
            let coords: Vec<IVec3> = self.ring_order.iter().filter_map(|&i| self.coords.get(i as usize).copied()).collect();
            self.coords = coords;
        }
        self.draws = draws;
    }

    fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, label: &'static str) {
        if self.upload_bytes.is_empty() {
            return;
        }
        let allocate = self.buffer.is_none() || (self.upload_bytes.len() as u64) > self.capacity;
        if allocate {
            self.capacity = (self.upload_bytes.len() as u64).next_power_of_two().max(16_384 * ARGS_BYTES);
            self.buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: self.capacity,
                // STORAGE lets the GPU cull pass write instance counts.
                usage: wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            }));
        }
        if (allocate || self.upload_bytes != self.uploaded_bytes)
            && let Some(buffer) = &self.buffer
        {
            queue.write_buffer(buffer, 0, &self.upload_bytes);
            std::mem::swap(&mut self.upload_bytes, &mut self.uploaded_bytes);
            self.upload_generation = self.upload_generation.wrapping_add(1);
        }
    }

    /// Argument buffer and the chunk of each draw, for the GPU cull pass.
    pub(in crate::render) fn gpu_cull_inputs(&self) -> Option<(&wgpu::Buffer, &[IVec3])> {
        let buffer = self.buffer.as_ref()?;
        (self.coords.len() == self.draws.len()).then_some((buffer, self.coords.as_slice()))
    }

    /// Triangles of each prepared draw, aligned with `gpu_cull_inputs` coordinates.
    pub(in crate::render) fn draw_triangles(&self) -> impl Iterator<Item = u32> + '_ {
        self.draws.iter().map(|(_, a)| a.index_count / 3)
    }

    /// Pack arguments and page runs together, in the exact submitted order.
    /// Empty batches must also clear runs so no previous-frame draws survive.
    fn pack_arguments(&mut self) {
        self.upload_bytes.clear();
        self.upload_bytes.reserve(self.draws.len() * ARGS_BYTES as usize);
        self.runs.clear();
        for (index, (page, args)) in self.draws.iter().enumerate() {
            self.upload_bytes.extend_from_slice(args.as_bytes());
            match self.runs.last_mut() {
                Some((previous_page, _, count)) if previous_page == page => *count += 1,
                _ => self.runs.push((*page, index as u64 * ARGS_BYTES, 1)),
            }
        }
    }

    /// Packs caller-built `(page, args)` draws in order, merging index-adjacent draws on
    /// the same page and slot, and uploads them. Returns the submitted draw count.
    pub(in crate::render) fn prepare_args(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        list: impl Iterator<Item = (u32, wgpu::util::DrawIndexedIndirectArgs)>,
    ) -> usize {
        self.draws.clear();
        self.coords.clear();
        for (page, args) in list {
            if let Some((p, last)) = self.draws.last_mut()
                && *p == page
                && last.first_instance == args.first_instance
                && last.base_vertex == args.base_vertex
                && last.first_index + last.index_count == args.first_index
            {
                last.index_count += args.index_count;
                continue;
            }
            self.draws.push((page, args));
        }
        self.pack_arguments();
        self.upload(device, queue, "horizon indirect draws");
        self.draws.len()
    }

    /// Index count of the last `prepare_args` list.
    pub(in crate::render) fn submitted_indices(&self) -> usize {
        self.draws.iter().map(|(_, a)| a.index_count as usize).sum()
    }

    /// Issues the prepared runs; `bind` sets the page's vertex and index buffers.
    pub(in crate::render) fn draw_with(&self, pass: &mut wgpu::RenderPass<'_>, mut bind: impl FnMut(&mut wgpu::RenderPass<'_>, u32)) {
        let Some(buffer) = &self.buffer else { return };
        for &(page, offset, count) in &self.runs {
            bind(pass, page);
            pass.multi_draw_indexed_indirect(buffer, offset, count);
        }
    }

    /// Issues the prepared runs. Buffers rebind only when the page changes.
    /// Returns true when the compacted count draws were used.
    /// Main colour pass only: this call feeds the compact readout counters.
    pub(in crate::render) fn draw(&self, pass: &mut wgpu::RenderPass<'_>, cache: &ChunkCache) -> bool {
        self.draw_inner(pass, cache, true)
    }

    /// Same draws without touching the compact readout (prepass, shadow and
    /// tuft lists), so `frames`/`missed_frames` count one main pass per frame
    /// and lists the cull pass never compacts do not read as misses.
    pub(in crate::render) fn draw_uncounted(&self, pass: &mut wgpu::RenderPass<'_>, cache: &ChunkCache) -> bool {
        self.draw_inner(pass, cache, false)
    }

    fn draw_inner(&self, pass: &mut wgpu::RenderPass<'_>, cache: &ChunkCache, counted: bool) -> bool {
        let Some(buffer) = &self.buffer else { return false };
        // Compacted path: each run reads only its surviving draws; run r's count sits at its base word.
        if let Ok(slot) = self.compact.lock()
            && let Some(compact) = slot.as_ref().filter(|c| c.draws == self.draws.len())
        {
            for &(page, offset, count) in &self.runs {
                let Some((vertices, indices)) = cache.page_buffers(page) else { continue };
                pass.set_vertex_buffer(0, vertices.slice(..));
                pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.multi_draw_indexed_indirect_count(&compact.args, offset, &compact.counts, offset / ARGS_BYTES * 4, count);
            }
            if counted {
                COMPACT_FRAMES.fetch_add(1, Ordering::Relaxed);
                COMPACT_SLOTS.store(u32::try_from(compact.draws).unwrap_or(u32::MAX), Ordering::Relaxed);
                COMPACT_RUNS.store(u32::try_from(self.runs.len()).unwrap_or(u32::MAX), Ordering::Relaxed);
            }
            return true;
        }
        if counted && compact_active() && !self.draws.is_empty() {
            COMPACT_MISSED.fetch_add(1, Ordering::Relaxed);
        }
        for &(page, offset, count) in &self.runs {
            let Some((vertices, indices)) = cache.page_buffers(page) else { continue };
            pass.set_vertex_buffer(0, vertices.slice(..));
            pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.multi_draw_indexed_indirect(buffer, offset, count);
        }
        false
    }

    /// Issues the two-sided tuft runs; the caller binds a no-cull pipeline.
    pub(in crate::render) fn draw_two_sided(&self, pass: &mut wgpu::RenderPass<'_>, cache: &ChunkCache) {
        if let Some(lane) = &self.two_sided {
            lane.draw_uncounted(pass, cache);
        }
    }

    pub(in crate::render) fn has_two_sided(&self) -> bool {
        self.two_sided.as_ref().is_some_and(|lane| !lane.runs.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::{group_by_page, split_runs};

    #[test]
    fn grouping_issues_one_run_per_page_and_keeps_order_within_a_page() {
        // Spatial order alternating across three pages: one run per draw.
        let mut draws: Vec<(u32, usize)> = [2, 0, 1, 0, 2, 1, 0].into_iter().zip(0..).collect();
        let pages: Vec<u32> = draws.iter().map(|d| d.0).collect();
        assert_eq!(split_runs(&pages).len(), 7);
        group_by_page(&mut draws);
        let pages: Vec<u32> = draws.iter().map(|d| d.0).collect();
        assert_eq!(split_runs(&pages), vec![(0, 0, 3), (1, 3, 2), (2, 5, 2)]);
        assert_eq!(draws.iter().map(|d| d.1).collect::<Vec<_>>(), vec![1, 3, 6, 2, 5, 0, 4]);
    }

    #[test]
    fn indirect_runs_split_on_page_change() {
        assert_eq!(split_runs(&[0, 0, 1, 0]), vec![(0, 0, 2), (1, 2, 1), (0, 3, 1)]);
        assert_eq!(split_runs(&[]), vec![]);
        assert_eq!(split_runs(&[3]), vec![(3, 0, 1)]);
    }
}
