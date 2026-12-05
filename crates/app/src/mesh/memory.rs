//! Plan actual surface patches before admitting mesh output allocations.
use super::{ChunkMesh, GeneratedChunk, Vertex3, solid::SolidPlan};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
pub const PLANNING_BYTES: usize = 24 * 1024 * 1024;
/// Scratch buffers larger than this are dropped instead of kept per worker.
const SCRATCH_RETAIN_BYTES: usize = 16 * 1024 * 1024;

/// Read-only per-chunk mesh footprint spread: `(p50, p95, max)` of `sizes` (bytes per chunk).
/// Sorts in place; zeros when empty. Same rank rule as headless `ChunkMemory` spread.
pub fn byte_spread(sizes: &mut [u64]) -> (u64, u64, u64) {
    sizes.sort_unstable();
    let at = |q: usize| sizes.get((sizes.len().saturating_sub(1) * q).div_ceil(100)).copied().unwrap_or(0);
    (at(50), at(95), sizes.last().copied().unwrap_or(0))
}

thread_local! {
    static SCRATCH: std::cell::Cell<Option<ChunkMesh>> = const { std::cell::Cell::new(None) };
}

/// The `--mesh-scratch-pool` command-line flag opts chunk meshing into
/// per-worker scratch buffers with exact-fit output. Off by default; the
/// arguments are read once, on first use.
pub fn scratch_pool_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    match SCRATCH_OVERRIDE.load(Ordering::Relaxed) {
        1 => true,
        2 => false,
        _ => *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--mesh-scratch-pool")),
    }
}

/// Runtime override of the command-line flag (0 follows the flag, 1 on, 2 off).
static SCRATCH_OVERRIDE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Switch the scratch pool on or off for later builds, for same-session A/B
/// windows. Mesh contents are identical either way; only heap capacity and
/// timing differ. Buffers already held by workers are released on their next
/// pooled build or kept idle until then.
pub fn set_scratch_pool_override(on: bool) {
    SCRATCH_OVERRIDE.store(if on { 1 } else { 2 }, Ordering::Relaxed);
}

/// The `--compact-ground-detail-mesh` command-line flag makes ground-detail
/// planning reuse per-worker scratch vectors and keep exact-fit plans. Off by
/// default; the arguments are read once, on first use. Plan contents are
/// identical either way; only heap capacity differs.
pub fn compact_ground_detail_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--compact-ground-detail-mesh"))
}

static GROUND_DETAIL_ALLOCATED_BYTES: AtomicU64 = AtomicU64::new(0);
static GROUND_DETAIL_USED_BYTES: AtomicU64 = AtomicU64::new(0);
static GROUND_DETAIL_PLANS: AtomicU64 = AtomicU64::new(0);

/// Record one finished ground-detail plan: heap capacity and live bytes.
pub(crate) fn note_ground_detail_plan(allocated: usize, used: usize) {
    GROUND_DETAIL_PLANS.fetch_add(1, Ordering::Relaxed);
    GROUND_DETAIL_ALLOCATED_BYTES.fetch_add(allocated as u64, Ordering::Relaxed);
    GROUND_DETAIL_USED_BYTES.fetch_add(used as u64, Ordering::Relaxed);
}

static GROUND_DETAIL_REFITS: AtomicU64 = AtomicU64::new(0);
static GROUND_DETAIL_REFIT_FREED_BYTES: AtomicU64 = AtomicU64::new(0);

/// Record one compact refit after LOD or distance thinning dropped items.
pub(crate) fn note_ground_detail_refit(freed: usize) {
    GROUND_DETAIL_REFITS.fetch_add(1, Ordering::Relaxed);
    GROUND_DETAIL_REFIT_FREED_BYTES.fetch_add(freed as u64, Ordering::Relaxed);
}

/// Cumulative compact refits since start: (refits, freed bytes).
pub fn ground_detail_refit_bytes() -> (u64, u64) {
    (
        GROUND_DETAIL_REFITS.load(Ordering::Relaxed),
        GROUND_DETAIL_REFIT_FREED_BYTES.load(Ordering::Relaxed),
    )
}

static GROUND_DETAIL_TREE_REUSED: AtomicU64 = AtomicU64::new(0);
static GROUND_DETAIL_TREE_FRESH: AtomicU64 = AtomicU64::new(0);

/// Record one compact plan's local-tree buffer: reused from this worker or fresh.
pub(crate) fn note_ground_detail_tree_scratch(reused: bool) {
    let counter = if reused { &GROUND_DETAIL_TREE_REUSED } else { &GROUND_DETAIL_TREE_FRESH };
    counter.fetch_add(1, Ordering::Relaxed);
}

/// Cumulative compact local-tree buffers: (reused, fresh).
pub fn ground_detail_tree_scratch_counts() -> (u64, u64) {
    (
        GROUND_DETAIL_TREE_REUSED.load(Ordering::Relaxed),
        GROUND_DETAIL_TREE_FRESH.load(Ordering::Relaxed),
    )
}

static GROUND_DETAIL_PLAN_SCRATCH_REUSED: AtomicU64 = AtomicU64::new(0);
static GROUND_DETAIL_PLAN_SCRATCH_FRESH: AtomicU64 = AtomicU64::new(0);

/// Record one compact plan's staging vectors: reused from this worker or fresh.
pub(crate) fn note_ground_detail_plan_scratch(reused: bool) {
    let counter = if reused { &GROUND_DETAIL_PLAN_SCRATCH_REUSED } else { &GROUND_DETAIL_PLAN_SCRATCH_FRESH };
    counter.fetch_add(1, Ordering::Relaxed);
}

/// Cumulative compact plan staging vectors: (reused, fresh).
pub fn ground_detail_plan_scratch_counts() -> (u64, u64) {
    (
        GROUND_DETAIL_PLAN_SCRATCH_REUSED.load(Ordering::Relaxed),
        GROUND_DETAIL_PLAN_SCRATCH_FRESH.load(Ordering::Relaxed),
    )
}

static GROUND_DETAIL_RESERVES: AtomicU64 = AtomicU64::new(0);
static GROUND_DETAIL_RESERVED_BYTES: AtomicU64 = AtomicU64::new(0);
static GROUND_DETAIL_RESERVE_USED_BYTES: AtomicU64 = AtomicU64::new(0);

/// Record one compact up-front reservation of ground-detail mesh space:
/// bytes reserved from the plan's counts and bytes the append then wrote.
fn note_ground_detail_reserve(reserved: usize, used: usize) {
    GROUND_DETAIL_RESERVES.fetch_add(1, Ordering::Relaxed);
    GROUND_DETAIL_RESERVED_BYTES.fetch_add(reserved as u64, Ordering::Relaxed);
    GROUND_DETAIL_RESERVE_USED_BYTES.fetch_add(used as u64, Ordering::Relaxed);
}

/// Cumulative compact ground-detail reservations: (builds, reserved bytes, used bytes).
pub fn ground_detail_reserve_bytes() -> (u64, u64, u64) {
    (
        GROUND_DETAIL_RESERVES.load(Ordering::Relaxed),
        GROUND_DETAIL_RESERVED_BYTES.load(Ordering::Relaxed),
        GROUND_DETAIL_RESERVE_USED_BYTES.load(Ordering::Relaxed),
    )
}

/// Cumulative ground-detail plans since start: (plans, allocated bytes, used bytes).
pub fn ground_detail_plan_bytes() -> (u64, u64, u64) {
    (
        GROUND_DETAIL_PLANS.load(Ordering::Relaxed),
        GROUND_DETAIL_ALLOCATED_BYTES.load(Ordering::Relaxed),
        GROUND_DETAIL_USED_BYTES.load(Ordering::Relaxed),
    )
}

thread_local! {
    static COARSE_SEAM_SCRATCH: std::cell::Cell<Option<ChunkMesh>> = const { std::cell::Cell::new(None) };
}
static COARSE_SEAM_SCRATCH_OVERRIDE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static COARSE_SEAM_BUILDS: AtomicU64 = AtomicU64::new(0);
static COARSE_SEAM_RESIDENT_BYTES: AtomicU64 = AtomicU64::new(0);
static COARSE_SEAM_SCRATCH_DROPS: AtomicU64 = AtomicU64::new(0);
static COARSE_SEAM_SCRATCH_FRESH: AtomicU64 = AtomicU64::new(0);

/// Scratch builds that started from a fresh (empty) worker scratch mesh
/// rather than a reused one. Reuses = builds - fresh.
pub fn coarse_seam_scratch_fresh() -> u64 {
    COARSE_SEAM_SCRATCH_FRESH.load(Ordering::Relaxed)
}

/// The `--coarse-seam-scratch-reuse` command-line flag builds coarse (LOD)
/// chunk meshes in per-worker scratch buffers and keeps exact-fit copies.
/// Off by default; the arguments are read once, on first use.
pub fn coarse_seam_scratch_reuse_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    match COARSE_SEAM_SCRATCH_OVERRIDE.load(Ordering::Relaxed) {
        1 => true,
        2 => false,
        _ => *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--coarse-seam-scratch-reuse")),
    }
}

/// Switch coarse-seam scratch reuse on or off for later builds (A/B windows).
#[allow(dead_code)]
pub fn set_coarse_seam_scratch_override(on: bool) {
    COARSE_SEAM_SCRATCH_OVERRIDE.store(if on { 1 } else { 2 }, Ordering::Relaxed);
}

/// Cumulative coarse meshes built through the scratch path:
/// (builds, exact-fit resident bytes, oversized scratch buffers dropped).
pub fn coarse_seam_scratch_counts() -> (u64, u64, u64) {
    (
        COARSE_SEAM_BUILDS.load(Ordering::Relaxed),
        COARSE_SEAM_RESIDENT_BYTES.load(Ordering::Relaxed),
        COARSE_SEAM_SCRATCH_DROPS.load(Ordering::Relaxed),
    )
}

static COARSE_GRID_SCRATCH_BUILDS: AtomicU64 = AtomicU64::new(0);
static COARSE_GRID_SCRATCH_PEAK_CELLS: AtomicU64 = AtomicU64::new(0);

/// The `--coarse-mesh-scratch` command-line flag builds coarse (LOD 1-3)
/// meshes in per-worker scratch: output mesh buffers (exact-fit copy) and the
/// coarse cell-occupancy grids. Off by default; arguments read once.
pub fn coarse_mesh_scratch_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--coarse-mesh-scratch"))
}

/// Count one coarse build that reused grid scratch holding `cells` capacity.
pub(super) fn note_coarse_grid_scratch(cells: usize) {
    COARSE_GRID_SCRATCH_BUILDS.fetch_add(1, Ordering::Relaxed);
    COARSE_GRID_SCRATCH_PEAK_CELLS.fetch_max(cells as u64, Ordering::Relaxed);
}

static COARSE_BUILDS: AtomicU64 = AtomicU64::new(0);
static COARSE_BUILD_MICROS: AtomicU64 = AtomicU64::new(0);

/// Count one coarse (LOD 1-3) mesh build and its report-only wall time.
/// Never feeds a hash or mesh contents; only the inspect report reads it.
pub(super) fn note_coarse_build(micros: u64) {
    COARSE_BUILDS.fetch_add(1, Ordering::Relaxed);
    COARSE_BUILD_MICROS.fetch_add(micros, Ordering::Relaxed);
}

static COARSE_RESIDENT_BYTES: AtomicU64 = AtomicU64::new(0);

/// Count the resident (allocated) bytes of one finished coarse mesh on any
/// path, so the scratch A/B has a baseline. Report-only, never feeds contents.
pub(super) fn note_coarse_resident(mesh: &ChunkMesh) {
    COARSE_RESIDENT_BYTES.fetch_add(capacity_bytes(mesh) as u64, Ordering::Relaxed);
}

/// Cumulative allocated bytes of finished coarse meshes on every path.
pub fn coarse_resident_bytes() -> u64 {
    COARSE_RESIDENT_BYTES.load(Ordering::Relaxed)
}

/// Cumulative coarse builds on every path: (builds, total build µs).
pub fn coarse_build_counts() -> (u64, u64) {
    (COARSE_BUILDS.load(Ordering::Relaxed), COARSE_BUILD_MICROS.load(Ordering::Relaxed))
}

static COARSE_LAYER_REUSED: AtomicU64 = AtomicU64::new(0);
static COARSE_LAYER_FRESH: AtomicU64 = AtomicU64::new(0);

/// Count one coarse layer occupancy grid: reused capacity, or had to grow.
pub(super) fn note_coarse_layer_scratch(reused: bool) {
    let counter = if reused { &COARSE_LAYER_REUSED } else { &COARSE_LAYER_FRESH };
    counter.fetch_add(1, Ordering::Relaxed);
}

/// (layer grids that reused scratch capacity, layer grids that grew it).
pub fn coarse_layer_scratch_counts() -> (u64, u64) {
    (COARSE_LAYER_REUSED.load(Ordering::Relaxed), COARSE_LAYER_FRESH.load(Ordering::Relaxed))
}

static COARSE_TOPS_REUSED: AtomicU64 = AtomicU64::new(0);
static COARSE_TOPS_FRESH: AtomicU64 = AtomicU64::new(0);

/// Count one coarse column-top buffer: reused from this worker, or freshly boxed.
pub(super) fn note_coarse_tops_scratch(reused: bool) {
    let counter = if reused { &COARSE_TOPS_REUSED } else { &COARSE_TOPS_FRESH };
    counter.fetch_add(1, Ordering::Relaxed);
}

/// (column-top buffers reused from worker scratch, column-top buffers boxed fresh).
pub fn coarse_tops_scratch_counts() -> (u64, u64) {
    (COARSE_TOPS_REUSED.load(Ordering::Relaxed), COARSE_TOPS_FRESH.load(Ordering::Relaxed))
}

static COARSE_WATER_REUSED: AtomicU64 = AtomicU64::new(0);
static COARSE_WATER_FRESH: AtomicU64 = AtomicU64::new(0);

/// Count one coarse water corner-cache pair: reused from this worker, or new.
pub(super) fn note_coarse_water_scratch(reused: bool) {
    let counter = if reused { &COARSE_WATER_REUSED } else { &COARSE_WATER_FRESH };
    counter.fetch_add(1, Ordering::Relaxed);
}

/// (coarse water corner caches reused from worker scratch, caches made fresh).
pub fn coarse_water_scratch_counts() -> (u64, u64) {
    (COARSE_WATER_REUSED.load(Ordering::Relaxed), COARSE_WATER_FRESH.load(Ordering::Relaxed))
}

static COARSE_FROND_REUSED: AtomicU64 = AtomicU64::new(0);
static COARSE_FROND_FRESH: AtomicU64 = AtomicU64::new(0);

/// Count one coarse palm-frond segment list: reused capacity, or had to grow.
pub(super) fn note_coarse_frond_scratch(reused: bool) {
    let counter = if reused { &COARSE_FROND_REUSED } else { &COARSE_FROND_FRESH };
    counter.fetch_add(1, Ordering::Relaxed);
}

/// (frond segment lists that kept worker capacity, lists that had to grow).
pub fn coarse_frond_scratch_counts() -> (u64, u64) {
    (COARSE_FROND_REUSED.load(Ordering::Relaxed), COARSE_FROND_FRESH.load(Ordering::Relaxed))
}

static COARSE_CANOPY_REUSED: AtomicU64 = AtomicU64::new(0);
static COARSE_CANOPY_FRESH: AtomicU64 = AtomicU64::new(0);

/// Count one coarse canopy tree list: taken from worker scratch, or allocated.
pub(super) fn note_coarse_canopy_scratch(reused: bool) {
    let counter = if reused { &COARSE_CANOPY_REUSED } else { &COARSE_CANOPY_FRESH };
    counter.fetch_add(1, Ordering::Relaxed);
}

/// (coarse canopy tree lists reused from worker scratch, lists allocated fresh).
pub fn coarse_canopy_scratch_counts() -> (u64, u64) {
    (COARSE_CANOPY_REUSED.load(Ordering::Relaxed), COARSE_CANOPY_FRESH.load(Ordering::Relaxed))
}

static COARSE_SCRATCH_HELD_PEAK: AtomicU64 = AtomicU64::new(0);

/// Peak bytes of scratch mesh capacity one worker keeps between coarse builds
/// (the memory cost the exact-fit copies trade against). Zero until a scratch build.
pub fn coarse_scratch_held_peak_bytes() -> u64 {
    COARSE_SCRATCH_HELD_PEAK.load(Ordering::Relaxed)
}

static COARSE_AUX_SCRATCH_HELD_PEAK: AtomicU64 = AtomicU64::new(0);

/// Record the work-array bytes (grids, layer, column tops, fronds, water
/// corners) one worker keeps after a `--coarse-mesh-scratch` build. Report-only.
pub(super) fn note_coarse_aux_scratch_held(bytes: usize) {
    COARSE_AUX_SCRATCH_HELD_PEAK.fetch_max(bytes as u64, Ordering::Relaxed);
}

/// Peak work-array bytes one worker keeps between coarse builds. Zero until a scratch build.
pub fn coarse_aux_scratch_held_peak_bytes() -> u64 {
    COARSE_AUX_SCRATCH_HELD_PEAK.load(Ordering::Relaxed)
}

/// (coarse builds through grid scratch, peak grid cells held by one worker).
pub fn coarse_grid_scratch_counts() -> (u64, u64) {
    (
        COARSE_GRID_SCRATCH_BUILDS.load(Ordering::Relaxed),
        COARSE_GRID_SCRATCH_PEAK_CELLS.load(Ordering::Relaxed),
    )
}

/// Run `build` on this worker's cleared scratch mesh, then return an
/// exact-capacity copy. The scratch keeps its capacity for the next chunk
/// unless it grew past `SCRATCH_RETAIN_BYTES`.
pub(super) fn build_with_coarse_seam_scratch(build: impl FnOnce(&mut ChunkMesh)) -> ChunkMesh {
    let mut scratch = COARSE_SEAM_SCRATCH.with(|cell| cell.take()).unwrap_or_else(|| {
        COARSE_SEAM_SCRATCH_FRESH.fetch_add(1, Ordering::Relaxed);
        ChunkMesh::empty()
    });
    scratch.vertices.clear();
    scratch.indices.clear();
    build(&mut scratch);
    let mesh = ChunkMesh {
        vertices: scratch.vertices.as_slice().to_vec(),
        indices: scratch.indices.as_slice().to_vec(),
    };
    COARSE_SEAM_BUILDS.fetch_add(1, Ordering::Relaxed);
    COARSE_SEAM_RESIDENT_BYTES.fetch_add(capacity_bytes(&mesh) as u64, Ordering::Relaxed);
    let held = capacity_bytes(&scratch);
    if held <= SCRATCH_RETAIN_BYTES {
        // Report-only: the largest scratch mesh one worker keeps between builds.
        COARSE_SCRATCH_HELD_PEAK.fetch_max(held as u64, Ordering::Relaxed);
        COARSE_SEAM_SCRATCH.with(|cell| cell.set(Some(scratch)));
    } else {
        COARSE_SEAM_SCRATCH_DROPS.fetch_add(1, Ordering::Relaxed);
    }
    mesh
}

/// Runtime override of `--mesh-shrink-slack` (0 follows the flag, 1 on, 2 off).
static SHRINK_SLACK_OVERRIDE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static SLACK_SHRINKS: AtomicU64 = AtomicU64::new(0);
static SLACK_RECLAIMED_BYTES: AtomicU64 = AtomicU64::new(0);

/// Heap bytes released by exact-fit slack shrinking since start (or reset).
pub fn shrink_slack_reclaimed_bytes() -> u64 {
    SLACK_RECLAIMED_BYTES.load(Ordering::Relaxed)
}

/// The `--mesh-shrink-slack` command-line flag shrinks non-pooled chunk mesh
/// vectors to exact fit when unused capacity exceeds a quarter of the live
/// bytes. Off by default; the arguments are read once, on first use.
pub fn shrink_slack_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    match SHRINK_SLACK_OVERRIDE.load(Ordering::Relaxed) {
        1 => true,
        2 => false,
        _ => *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--mesh-shrink-slack")),
    }
}

/// Switch exact-fit slack shrinking on or off for later non-pooled builds.
/// Mesh contents are identical either way; only heap capacity and timing differ.
pub fn set_shrink_slack_override(on: bool) {
    SHRINK_SLACK_OVERRIDE.store(if on { 1 } else { 2 }, Ordering::Relaxed);
}

/// Non-pooled meshes shrunk to exact fit since start (zero with the flag off).
pub fn shrink_slack_count() -> u64 {
    SLACK_SHRINKS.load(Ordering::Relaxed)
}

/// Bytes of vertex and index data actually stored in `mesh`.
pub fn live_bytes(mesh: &ChunkMesh) -> usize {
    mesh.vertices.len() * std::mem::size_of::<Vertex3>() + mesh.indices.len() * 4
}

/// Bytes allocated for `mesh` vectors, including unused capacity.
pub fn capacity_bytes(mesh: &ChunkMesh) -> usize {
    mesh.vertices.capacity() * std::mem::size_of::<Vertex3>() + mesh.indices.capacity() * 4
}

/// Allocated but unused bytes in `mesh` vectors.
pub fn slack_bytes(mesh: &ChunkMesh) -> usize {
    capacity_bytes(mesh).saturating_sub(live_bytes(mesh))
}

static BUILT_MESHES: AtomicU64 = AtomicU64::new(0);
static POOLED_MESHES: AtomicU64 = AtomicU64::new(0);
static BUILT_LIVE_BYTES: AtomicU64 = AtomicU64::new(0);
static BUILT_SLACK_BYTES: AtomicU64 = AtomicU64::new(0);
/// Share of the live/slack totals built through the scratch pool (report-only).
static POOLED_LIVE_BYTES: AtomicU64 = AtomicU64::new(0);
static POOLED_SLACK_BYTES: AtomicU64 = AtomicU64::new(0);
static BUILT_MICROS: AtomicU64 = AtomicU64::new(0);
static COPY_MICROS: AtomicU64 = AtomicU64::new(0);
static SCRATCH_RETAINED_BYTES: AtomicU64 = AtomicU64::new(0);
static SCRATCH_RETAINED_PEAK: AtomicU64 = AtomicU64::new(0);
static SCRATCH_DROPS: AtomicU64 = AtomicU64::new(0);
static SCRATCH_SHRINKS: AtomicU64 = AtomicU64::new(0);
/// Held scratch below this size is never shrunk.
const SCRATCH_SHRINK_FLOOR: usize = 1024 * 1024;

/// Times a worker's scratch buffer was shrunk because it held far more
/// capacity than the build that just used it (zero with the pool off).
pub fn scratch_pool_shrinks() -> u64 {
    SCRATCH_SHRINKS.load(Ordering::Relaxed)
}

/// Telemetry for the scratch pool's own cost (all zero with the pool off):
/// (bytes currently held by worker scratch buffers, peak held bytes,
/// oversized scratch buffers dropped instead of kept).
pub fn scratch_pool_memory() -> (u64, u64, u64) {
    (
        SCRATCH_RETAINED_BYTES.load(Ordering::Relaxed),
        SCRATCH_RETAINED_PEAK.load(Ordering::Relaxed),
        SCRATCH_DROPS.load(Ordering::Relaxed),
    )
}

/// Foliage scratch (canopy trees, leaf-spray staging) taken back by a worker:
/// its capacity no longer counts as held.
pub(crate) fn note_foliage_scratch_taken(bytes: usize) {
    let counter = if bytes > 0 { &FOLIAGE_SCRATCH_REUSES } else { &FOLIAGE_SCRATCH_FRESH };
    counter.fetch_add(1, Ordering::Relaxed);
    let bytes = bytes as u64;
    let _ = SCRATCH_RETAINED_BYTES
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |b| Some(b.saturating_sub(bytes)));
    let _ = FOLIAGE_SCRATCH_HELD
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |b| Some(b.saturating_sub(bytes)));
}

static FOLIAGE_SCRATCH_REUSES: AtomicU64 = AtomicU64::new(0);
static FOLIAGE_SCRATCH_FRESH: AtomicU64 = AtomicU64::new(0);
static FOLIAGE_SCRATCH_DROPS: AtomicU64 = AtomicU64::new(0);
static FOLIAGE_SCRATCH_HELD: AtomicU64 = AtomicU64::new(0);

/// Foliage share of the scratch pool (all zero with the pool off):
/// (canopy/spray staging takes that reused a held buffer, takes that started
/// empty, oversized foliage buffers dropped, foliage bytes currently held).
pub fn foliage_scratch_counts() -> (u64, u64, u64, u64) {
    (
        FOLIAGE_SCRATCH_REUSES.load(Ordering::Relaxed),
        FOLIAGE_SCRATCH_FRESH.load(Ordering::Relaxed),
        FOLIAGE_SCRATCH_DROPS.load(Ordering::Relaxed),
        FOLIAGE_SCRATCH_HELD.load(Ordering::Relaxed),
    )
}

/// Foliage scratch returned to a worker. Buffers above `keep` bytes are
/// released (counted as a drop) so one odd chunk cannot pin memory; returns
/// whether the caller should keep the buffer.
pub(crate) fn note_foliage_scratch_kept(bytes: usize, keep: usize) -> bool {
    if bytes > keep {
        SCRATCH_DROPS.fetch_add(1, Ordering::Relaxed);
        FOLIAGE_SCRATCH_DROPS.fetch_add(1, Ordering::Relaxed);
        return false;
    }
    FOLIAGE_SCRATCH_HELD.fetch_add(bytes as u64, Ordering::Relaxed);
    let now = SCRATCH_RETAINED_BYTES.fetch_add(bytes as u64, Ordering::Relaxed) + bytes as u64;
    SCRATCH_RETAINED_PEAK.fetch_max(now, Ordering::Relaxed);
    true
}

fn elapsed_micros(started: std::time::Instant) -> u64 {
    u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX)
}

/// Cumulative telemetry-only build timings since start: (microseconds spent in
/// `build_lod`, microseconds of that spent copying scratch into exact-fit output).
pub fn built_mesh_micros() -> (u64, u64) {
    (BUILT_MICROS.load(Ordering::Relaxed), COPY_MICROS.load(Ordering::Relaxed))
}

/// Power-of-two microsecond buckets: bucket `b` counts durations below `2^b` us.
const HIST_BUCKETS: usize = 32;
static BUILD_HIST: [AtomicU64; HIST_BUCKETS] = [const { AtomicU64::new(0) }; HIST_BUCKETS];
static COPY_HIST: [AtomicU64; HIST_BUCKETS] = [const { AtomicU64::new(0) }; HIST_BUCKETS];

fn hist_record(hist: &[AtomicU64; HIST_BUCKETS], micros: u64) {
    let bucket = (u64::BITS - micros.leading_zeros()) as usize;
    if let Some(slot) = hist.get(bucket.min(HIST_BUCKETS - 1)) {
        slot.fetch_add(1, Ordering::Relaxed);
    }
}

/// Upper bound in microseconds of the bucket holding the `per_mille` quantile.
fn hist_quantile(hist: &[AtomicU64; HIST_BUCKETS], per_mille: u64) -> u64 {
    let counts: Vec<u64> = hist.iter().map(|c| c.load(Ordering::Relaxed)).collect();
    let total: u64 = counts.iter().sum();
    if total == 0 {
        return 0;
    }
    let target = (total.saturating_mul(per_mille)).div_ceil(1000).max(1);
    let mut seen = 0u64;
    for (bucket, count) in counts.iter().enumerate() {
        seen += count;
        if seen >= target {
            return 1u64 << bucket.min(62);
        }
    }
    1u64 << (HIST_BUCKETS - 1)
}

/// Bucketed (power-of-two upper bound) build_lod timings since start:
/// (build p50 us, build p95 us, scratch copy p50 us, scratch copy p95 us).
/// Copy figures stay zero with the pool off.
pub fn built_mesh_quantiles() -> (u64, u64, u64, u64) {
    (
        hist_quantile(&BUILD_HIST, 500),
        hist_quantile(&BUILD_HIST, 950),
        hist_quantile(&COPY_HIST, 500),
        hist_quantile(&COPY_HIST, 950),
    )
}

fn record_built(mesh: &ChunkMesh, pooled: bool, started: std::time::Instant) {
    let micros = elapsed_micros(started);
    hist_record(&BUILD_HIST, micros);
    BUILT_MICROS.fetch_add(micros, Ordering::Relaxed);
    BUILT_MESHES.fetch_add(1, Ordering::Relaxed);
    let (live, slack) = (live_bytes(mesh) as u64, slack_bytes(mesh) as u64);
    if pooled {
        POOLED_MESHES.fetch_add(1, Ordering::Relaxed);
        POOLED_LIVE_BYTES.fetch_add(live, Ordering::Relaxed);
        POOLED_SLACK_BYTES.fetch_add(slack, Ordering::Relaxed);
    }
    BUILT_LIVE_BYTES.fetch_add(live, Ordering::Relaxed);
    BUILT_SLACK_BYTES.fetch_add(slack, Ordering::Relaxed);
}

/// Read-only split of the cumulative CPU mesh build bytes into pooled and
/// non-pooled shares. Taking it changes no counter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MeshMemorySnapshot {
    pub built: u64,
    pub pooled_meshes: u64,
    pub pooled_live_bytes: u64,
    pub pooled_slack_bytes: u64,
    pub unpooled_live_bytes: u64,
    pub unpooled_slack_bytes: u64,
    pub scratch_held_bytes: u64,
}

impl MeshMemorySnapshot {
    pub fn json(&self) -> String {
        let live = self.pooled_live_bytes + self.unpooled_live_bytes;
        let slack = self.pooled_slack_bytes + self.unpooled_slack_bytes;
        // Cumulative since start, not a delta: ground-detail plan heap use.
        let (gd_plans, gd_allocated, gd_used) = ground_detail_plan_bytes();
        let gd_compact = compact_ground_detail_enabled();
        let (gd_refits, gd_refit_freed) = ground_detail_refit_bytes();
        let (gd_reserves, gd_reserved, gd_reserve_used) = ground_detail_reserve_bytes();
        let (gd_tree_reused, gd_tree_fresh) = ground_detail_tree_scratch_counts();
        let (gd_plan_reused, gd_plan_fresh) = ground_detail_plan_scratch_counts();
        // Coarse LOD 1-3 A/B figures for `--coarse-mesh-scratch` (cumulative).
        let coarse_flag = coarse_mesh_scratch_enabled();
        let (coarse_builds, coarse_us) = coarse_build_counts();
        let coarse_us_per = coarse_us.checked_div(coarse_builds).unwrap_or(0);
        // Resident coarse mesh bytes per build on every path (flag on or off).
        let coarse_resident_per = coarse_resident_bytes().checked_div(coarse_builds).unwrap_or(0);
        let (grid_builds, grid_peak) = coarse_grid_scratch_counts();
        let (seam_builds, seam_bytes, seam_drops) = coarse_seam_scratch_counts();
        // `--coarse-seam-scratch-reuse` A/B: flag state and exact-fit bytes per scratch build.
        let seam_flag = coarse_seam_scratch_reuse_enabled();
        let seam_bytes_per = seam_bytes.checked_div(seam_builds).unwrap_or(0);
        let seam_fresh = coarse_seam_scratch_fresh();
        let seam_reused = seam_builds.saturating_sub(seam_fresh);
        let (layer_reused, layer_fresh) = coarse_layer_scratch_counts();
        let (tops_reused, tops_fresh) = coarse_tops_scratch_counts();
        let (frond_reused, frond_fresh) = coarse_frond_scratch_counts();
        let (canopy_reused, canopy_fresh) = coarse_canopy_scratch_counts();
        let (water_reused, water_fresh) = coarse_water_scratch_counts();
        let coarse_held_peak = coarse_scratch_held_peak_bytes();
        let coarse_aux_held_peak = coarse_aux_scratch_held_peak_bytes();
        format!(
            "{{\"coarse_resident_bytes_per_build\":{coarse_resident_per},\"coarse_scratch_held_peak_bytes\":{coarse_held_peak},\"coarse_aux_scratch_held_peak_bytes\":{coarse_aux_held_peak},\"coarse_water_scratch_reused\":{water_reused},\"coarse_water_scratch_fresh\":{water_fresh},\"coarse_canopy_scratch_reused\":{canopy_reused},\"coarse_canopy_scratch_fresh\":{canopy_fresh},\"coarse_frond_scratch_reused\":{frond_reused},\"coarse_frond_scratch_fresh\":{frond_fresh},\"coarse_tops_scratch_reused\":{tops_reused},\"coarse_tops_scratch_fresh\":{tops_fresh},\"coarse_layer_scratch_reused\":{layer_reused},\"coarse_layer_scratch_fresh\":{layer_fresh},\"coarse_seam_scratch_reuse\":{seam_flag},\"coarse_exact_fit_bytes_per_build\":{seam_bytes_per},\"coarse_scratch_fresh\":{seam_fresh},\"coarse_scratch_reused\":{seam_reused},\"coarse_mesh_scratch\":{coarse_flag},\"coarse_builds\":{coarse_builds},\"coarse_build_us\":{coarse_us},\"coarse_build_us_per_chunk\":{coarse_us_per},\"coarse_grid_scratch_builds\":{grid_builds},\"coarse_grid_peak_cells\":{grid_peak},\"coarse_scratch_builds\":{seam_builds},\"coarse_exact_fit_bytes\":{seam_bytes},\"coarse_scratch_drops\":{seam_drops},\"built\":{},\"pooled_meshes\":{},\"pooled_live_bytes\":{},\"pooled_slack_bytes\":{},\"unpooled_live_bytes\":{},\"unpooled_slack_bytes\":{},\"live_bytes\":{live},\"slack_bytes\":{slack},\"live_bytes_per_mesh\":{},\"slack_bytes_per_mesh\":{},\"scratch_held_bytes\":{},\"ground_detail_compact\":{gd_compact},\"ground_detail_plans\":{gd_plans},\"ground_detail_allocated_bytes\":{gd_allocated},\"ground_detail_used_bytes\":{gd_used},\"ground_detail_refits\":{gd_refits},\"ground_detail_refit_freed_bytes\":{gd_refit_freed},\"ground_detail_reserves\":{gd_reserves},\"ground_detail_reserved_bytes\":{gd_reserved},\"ground_detail_reserve_used_bytes\":{gd_reserve_used},\"ground_detail_tree_scratch_reused\":{gd_tree_reused},\"ground_detail_tree_scratch_fresh\":{gd_tree_fresh},\"ground_detail_plan_scratch_reused\":{gd_plan_reused},\"ground_detail_plan_scratch_fresh\":{gd_plan_fresh}}}",
            self.built, self.pooled_meshes, self.pooled_live_bytes, self.pooled_slack_bytes,
            self.unpooled_live_bytes, self.unpooled_slack_bytes,
            live.checked_div(self.built).unwrap_or(0), slack.checked_div(self.built).unwrap_or(0),
            self.scratch_held_bytes,
        )
    }

    /// Read-only CPU mesh bytes per built mesh: (live, slack); zeros before any build.
    pub fn per_mesh(&self) -> (u64, u64) {
        let live = self.pooled_live_bytes + self.unpooled_live_bytes;
        let slack = self.pooled_slack_bytes + self.unpooled_slack_bytes;
        (live.checked_div(self.built).unwrap_or(0), slack.checked_div(self.built).unwrap_or(0))
    }

    /// Build totals added between `before` and `self` (one meshing pass);
    /// held scratch bytes stay the current figure. Saturating, read-only.
    pub fn since(&self, before: &MeshMemorySnapshot) -> MeshMemorySnapshot {
        MeshMemorySnapshot {
            built: self.built.saturating_sub(before.built),
            pooled_meshes: self.pooled_meshes.saturating_sub(before.pooled_meshes),
            pooled_live_bytes: self.pooled_live_bytes.saturating_sub(before.pooled_live_bytes),
            pooled_slack_bytes: self.pooled_slack_bytes.saturating_sub(before.pooled_slack_bytes),
            unpooled_live_bytes: self.unpooled_live_bytes.saturating_sub(before.unpooled_live_bytes),
            unpooled_slack_bytes: self.unpooled_slack_bytes.saturating_sub(before.unpooled_slack_bytes),
            scratch_held_bytes: self.scratch_held_bytes,
        }
    }
}

pub fn mesh_memory_snapshot() -> MeshMemorySnapshot {
    let live = BUILT_LIVE_BYTES.load(Ordering::Relaxed);
    let slack = BUILT_SLACK_BYTES.load(Ordering::Relaxed);
    let pooled_live = POOLED_LIVE_BYTES.load(Ordering::Relaxed).min(live);
    let pooled_slack = POOLED_SLACK_BYTES.load(Ordering::Relaxed).min(slack);
    MeshMemorySnapshot {
        built: BUILT_MESHES.load(Ordering::Relaxed),
        pooled_meshes: POOLED_MESHES.load(Ordering::Relaxed),
        pooled_live_bytes: pooled_live,
        pooled_slack_bytes: pooled_slack,
        unpooled_live_bytes: live - pooled_live,
        unpooled_slack_bytes: slack - pooled_slack,
        scratch_held_bytes: scratch_pool_memory().0,
    }
}

/// Cumulative chunk-mesh build totals since start (telemetry only):
/// (meshes built, meshes built through the scratch pool, live bytes, slack bytes).
pub fn built_mesh_memory() -> (u64, u64, u64, u64) {
    (
        BUILT_MESHES.load(Ordering::Relaxed),
        POOLED_MESHES.load(Ordering::Relaxed),
        BUILT_LIVE_BYTES.load(Ordering::Relaxed),
        BUILT_SLACK_BYTES.load(Ordering::Relaxed),
    )
}
/// Zero the cumulative build telemetry so a measurement window (say, after
/// warm-up at one view distance) starts clean. Held scratch bytes are live
/// state and stay; the peak restarts from them. Meshing is unaffected.
pub fn reset_built_mesh_counters() {
    for counter in [&BUILT_MESHES, &POOLED_MESHES, &BUILT_LIVE_BYTES, &BUILT_SLACK_BYTES,
        &POOLED_LIVE_BYTES, &POOLED_SLACK_BYTES,
        &BUILT_MICROS, &COPY_MICROS, &SCRATCH_DROPS, &SCRATCH_SHRINKS, &SLACK_SHRINKS,
        &SLACK_RECLAIMED_BYTES, &FOLIAGE_SKIPPED_BYTES, &FOLIAGE_SKIPPED_CHUNKS,
        &SEAM_SKIPPED_VERTICES, &SEAM_SKIPPED_INDICES, &SEAM_SKIPPED_CHUNKS]
    {
        counter.store(0, Ordering::Relaxed);
    }
    for slot in BUILD_HIST.iter().chain(COPY_HIST.iter()).chain(FOLIAGE_SPLIT.iter()) {
        slot.store(0, Ordering::Relaxed);
    }
    SCRATCH_RETAINED_PEAK.store(SCRATCH_RETAINED_BYTES.load(Ordering::Relaxed), Ordering::Relaxed);
}

/// `--far-foliage-detail-cap-m=<m>` launch flag, parsed once; 0 = off (default).
fn far_foliage_detail_cap_m() -> f32 {
    static M: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *M.get_or_init(|| {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let value = args.iter().enumerate().find_map(|(i, a)| match a.strip_prefix("--far-foliage-detail-cap-m") {
            Some("") => args.get(i + 1).cloned(),
            Some(rest) => rest.strip_prefix('=').map(str::to_owned),
            None => None,
        });
        value.and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| v.is_finite() && *v > 0.0).map_or(0.0, |v| v.min(100_000.0))
    })
}

/// Distance past which leaf-spray quads are dropped: `max(cap, 64)` metres,
/// or 0 when the flag is off. With no flag, the world switch
/// `far_canopy_thinning` (default off) applies the 64 m floor.
pub fn far_foliage_threshold_m() -> f32 {
    let cap = far_foliage_detail_cap_m();
    if cap > 0.0 {
        cap.max(64.0)
    } else if far_canopy_thinning_on() {
        64.0
    } else {
        0.0
    }
}

/// `far_canopy_thinning` world switch; off while no world has published its mask.
fn far_canopy_thinning_on() -> bool {
    crate::world::systems::published_some_off()
        && crate::world::systems::Systems::active().enabled("far_canopy_thinning")
}

/// Distance past which `far_canopy_thinning` halves palm frond leaflets.
pub const FAR_CANOPY_HALVE_M: f32 = 96.0;

/// True when `far_canopy_thinning` is on and this chunk lies beyond
/// `FAR_CANOPY_HALVE_M`; such chunks are remeshed in full once within range.
pub(super) fn far_canopy_halved(chunk: &GeneratedChunk) -> bool {
    let halved = far_canopy_thinning_on()
        && super::ground_detail::beyond_centre_range(chunk, FAR_CANOPY_HALVE_M);
    if halved {
        note_flattened(chunk.chunk, chunk.voxel_meters, FAR_CANOPY_HALVE_M);
        FAR_CANOPY_HALVED_CHUNKS.fetch_add(1, Ordering::Relaxed);
    }
    halved
}

/// Chunk mesh builds thinned by `far_canopy_thinning` past 96 m since start.
static FAR_CANOPY_HALVED_CHUNKS: AtomicU64 = AtomicU64::new(0);

/// (`far_canopy_thinning` halve range in metres, 0 when off; thinned chunk
/// builds since start) for the chunk-memory telemetry op.
pub fn far_canopy_thinning_state() -> (f32, u64) {
    let range = if far_canopy_thinning_on() { FAR_CANOPY_HALVE_M } else { 0.0 };
    (range, FAR_CANOPY_HALVED_CHUNKS.load(Ordering::Relaxed))
}

/// True when this chunk lies past the far-foliage threshold from the viewer.
/// The `compact_chunk_meshes` system (default off, not offered) fits every
/// finished non-pooled chunk mesh to exact capacity. Contents are unchanged.
fn compact_chunk_meshes_on() -> bool {
    crate::world::systems::published_some_off()
        && crate::world::systems::Systems::active().enabled("compact_chunk_meshes")
}

/// Fits a finished push-grown mesh (water surface, coarse far LOD) to exact
/// capacity when `compact_chunk_meshes` is on. Contents are unchanged; the
/// freed bytes join `slack_shrinks`/`slack_reclaimed_bytes`.
pub(super) fn compact_finished_mesh(mesh: &mut ChunkMesh) {
    if !compact_chunk_meshes_on() {
        return;
    }
    let before = slack_bytes(mesh);
    if before == 0 {
        return;
    }
    mesh.vertices.shrink_to_fit();
    mesh.indices.shrink_to_fit();
    SLACK_SHRINKS.fetch_add(1, Ordering::Relaxed);
    let freed = before.saturating_sub(slack_bytes(mesh)) as u64;
    SLACK_RECLAIMED_BYTES.fetch_add(freed, Ordering::Relaxed);
}

pub(super) fn far_foliage_capped(chunk: &GeneratedChunk) -> bool {
    let capped = super::ground_detail::beyond_centre_range(chunk, far_foliage_threshold_m());
    if capped {
        note_foliage_capped(chunk.chunk, chunk.voxel_meters);
    }
    capped
}

/// Chunks meshed without leaf sprays by the far-foliage cap, so they can be
/// remeshed with full foliage once the viewer comes within range. Bounded like
/// `DETAIL_RANGE_BARE`; dropped bookkeeping only means a chunk stays plain
/// until its next ordinary remesh.
static FOLIAGE_CAPPED: std::sync::Mutex<Vec<(glam::IVec3, f32, f32)>> = std::sync::Mutex::new(Vec::new());
/// Capped chunks handed back for a full-foliage remesh.
static FOLIAGE_REFILLS: AtomicU64 = AtomicU64::new(0);

fn note_foliage_capped(coord: glam::IVec3, voxel_meters: f32) {
    note_flattened(coord, voxel_meters, far_foliage_threshold_m());
}

/// Record a chunk meshed with reduced foliage until the viewer is within
/// `range_m`. A chunk flattened by both rules keeps the larger range; the
/// remesh inside it records the smaller rule again if it still applies.
fn note_flattened(coord: glam::IVec3, voxel_meters: f32, range_m: f32) {
    let Ok(mut capped) = FOLIAGE_CAPPED.lock() else { return };
    if let Some(entry) = capped.iter_mut().find(|e| e.0 == coord) {
        entry.2 = entry.2.max(range_m);
        return;
    }
    if capped.len() >= DETAIL_RANGE_BARE_MAX {
        capped.drain(..DETAIL_RANGE_BARE_MAX / 2);
    }
    capped.push((coord, voxel_meters, range_m));
}

/// Horizontal distance past which `--thin-far-crown-surface` flattens crowns.
pub const FAR_CROWN_SURFACE_M: f32 = 64.0;

/// `--thin-far-crown-surface` launch flag, parsed once; off by default, which
/// keeps one sculpted quad per leaf face at every distance.
pub fn thin_far_crown_surface_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--thin-far-crown-surface"))
}

/// True when the flag is on and this chunk lies beyond `FAR_CROWN_SURFACE_M`
/// from the viewer. Such chunks merge leaf faces into flat greedy patches;
/// leaf sprays are unaffected. Within 64 m nothing changes.
pub(super) fn far_crown_thinned(chunk: &GeneratedChunk) -> bool {
    if let Some((flat, _)) = CROWN_AB.get() {
        return flat;
    }
    let thinned = thin_far_crown_surface_enabled()
        && super::ground_detail::beyond_centre_range(chunk, FAR_CROWN_SURFACE_M);
    if thinned {
        note_flattened(chunk.chunk, chunk.voxel_meters, FAR_CROWN_SURFACE_M);
    }
    // `far_canopy_thinning` (default off) also flattens the outer crown shell
    // past 96 m; the solid mesher evaluates it once per build and passes it in.
    thinned
}

static CROWN_THINNED_BYTES: AtomicU64 = AtomicU64::new(0);
static CROWN_THINNED_CHUNKS: AtomicU64 = AtomicU64::new(0);

/// Record crown-surface bytes saved by `--thin-far-crown-surface` for one chunk.
pub(super) fn note_crown_thinned_bytes(bytes: usize) {
    if bytes == 0 || CROWN_AB.get().is_some() {
        return;
    }
    CROWN_THINNED_BYTES.fetch_add(bytes as u64, Ordering::Relaxed);
    CROWN_THINNED_CHUNKS.fetch_add(1, Ordering::Relaxed);
}

/// (bytes, chunk meshes) saved by far crown thinning since start.
pub fn far_crown_thinned_counts() -> (u64, u64) {
    (CROWN_THINNED_BYTES.load(Ordering::Relaxed), CROWN_THINNED_CHUNKS.load(Ordering::Relaxed))
}

/// Crown-surface bytes actually emitted, split by tier: [sculpted, flat] x
/// [bytes, chunk meshes]. Recorded only with `--thin-far-crown-surface` on, so
/// the owner can compare bytes per chunk inside and beyond 64 m.
static CROWN_TIER: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Record one chunk's crown-surface bytes for its tier (flag on only).
pub(super) fn note_crown_tier_bytes(flat: bool, bytes: usize) {
    if let Some((forced, sum)) = CROWN_AB.get() {
        CROWN_AB.set(Some((forced, sum.saturating_add(bytes as u64))));
        return;
    }
    if bytes == 0 || !thin_far_crown_surface_enabled() {
        return;
    }
    let base = if flat { 2 } else { 0 };
    CROWN_TIER[base].fetch_add(bytes as u64, Ordering::Relaxed);
    CROWN_TIER[base + 1].fetch_add(1, Ordering::Relaxed);
}

/// Whole-chunk solid vertices of streamed chunks with crown faces, by tier:
/// [sculpted, flat]. Same gating as `CROWN_TIER`, so the mesh counts there
/// divide these into the live distant vertex load per chunk.
static CROWN_TIER_VERTICES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Whole-chunk solid planning microseconds of streamed crown chunks, by tier:
/// [sculpted, flat]. Diagnostic meshing throughput only; never fed into output.
static CROWN_TIER_MICROS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Planning start time, taken only with the flag on outside the A/B probe, so
/// the default path reads no clock.
pub(super) fn crown_tier_clock() -> Option<std::time::Instant> {
    (thin_far_crown_surface_enabled() && CROWN_AB.get().is_none()).then(std::time::Instant::now)
}

/// Record one chunk's whole solid vertex count and planning time for its crown
/// tier (flag on only).
pub(super) fn note_crown_tier_vertices(flat: bool, crown_bytes: usize, vertices: usize,
    started: Option<std::time::Instant>) {
    if crown_bytes == 0 || CROWN_AB.get().is_some() || !thin_far_crown_surface_enabled() {
        return;
    }
    CROWN_TIER_VERTICES[usize::from(flat)].fetch_add(vertices as u64, Ordering::Relaxed);
    if let Some(started) = started {
        CROWN_TIER_MICROS[usize::from(flat)].fetch_add(elapsed_micros(started), Ordering::Relaxed);
    }
}

/// (sculpted, flat) whole-chunk solid planning microseconds per streamed crown chunk.
pub fn far_crown_tier_micros() -> (u64, u64) {
    let load = |i: usize| CROWN_TIER[i].load(Ordering::Relaxed).max(1);
    let us = |i: usize| CROWN_TIER_MICROS[i].load(Ordering::Relaxed);
    (us(0) / load(1), us(1) / load(3))
}

/// (sculpted, flat) whole-chunk solid vertices per streamed crown chunk.
pub fn far_crown_tier_vertices() -> (u64, u64) {
    let load = |i: usize| CROWN_TIER[i].load(Ordering::Relaxed).max(1);
    let verts = |i: usize| CROWN_TIER_VERTICES[i].load(Ordering::Relaxed);
    (verts(0) / load(1), verts(1) / load(3))
}

/// (sculpted bytes per chunk, sculpted meshes, flat bytes per chunk, flat meshes).
pub fn far_crown_tier_split() -> (u64, u64, u64, u64) {
    let load = |i: usize| CROWN_TIER[i].load(Ordering::Relaxed);
    let (sb, sn, fb, fn_) = (load(0), load(1), load(2), load(3));
    (sb / sn.max(1), sn, fb / fn_.max(1), fn_)
}

/// Chunks meshed with sculpted crowns while `--thin-far-crown-surface` is on,
/// so they can be flattened once the viewer leaves them behind. Bounded like
/// `DETAIL_RANGE_BARE`; dropped bookkeeping only means a chunk keeps its
/// sculpted crown until its next ordinary remesh (the previous behaviour).
static CROWN_SCULPTED: std::sync::Mutex<Vec<(glam::IVec3, f32)>> = std::sync::Mutex::new(Vec::new());
/// Sculpted-crown chunks handed back for a flat remesh.
static CROWN_SHEDS: AtomicU64 = AtomicU64::new(0);

/// Record a chunk that drew sculpted crown faces (flag on only).
pub(super) fn note_crown_sculpted(coord: glam::IVec3, voxel_meters: f32) {
    if !thin_far_crown_surface_enabled() || CROWN_AB.get().is_some() {
        return;
    }
    let Ok(mut sculpted) = CROWN_SCULPTED.lock() else { return };
    if sculpted.iter().any(|&(c, _)| c == coord) {
        return;
    }
    if sculpted.len() >= DETAIL_RANGE_BARE_MAX {
        sculpted.drain(..DETAIL_RANGE_BARE_MAX / 2);
    }
    sculpted.push((coord, voxel_meters));
}

/// Removes and returns sculpted-crown chunks now more than one chunk span past
/// `FAR_CROWN_SURFACE_M` (the span is hysteresis against the 64 m refill, so a
/// viewer on the boundary does not remesh chunks back and forth). Empty, and
/// no work, with the flag off.
pub fn take_far_crown_shed() -> Vec<glam::IVec3> {
    let Ok(mut sculpted) = CROWN_SCULPTED.lock() else { return Vec::new() };
    if sculpted.is_empty() {
        return Vec::new();
    }
    let mut shed = Vec::new();
    sculpted.retain(|&(coord, voxel_meters)| {
        let range = FAR_CROWN_SURFACE_M + 32.0 * voxel_meters;
        let far = super::ground_detail::beyond_centre_range_at(coord, voxel_meters, range);
        if far {
            shed.push(coord);
        }
        !far
    });
    shed
}

thread_local! {
    /// Set only inside `far_crown_tier_ab`: (force flat crowns, crown bytes
    /// planned). While set, crown planning records no global counter or list.
    static CROWN_AB: std::cell::Cell<Option<(bool, u64)>> = const { std::cell::Cell::new(None) };
}

/// Same-chunk A/B of crown tiers for headless checks: generates the chunks in a
/// cube of `radius` (at most 2) around `centre` and plans each twice, sculpted
/// (the 0-64 m tier) and flat (the beyond-64 m tier). Reads generated terrain
/// only, works with the flag off and nothing streamed.
/// Returns (chunks with crown faces, [sculpted, flat] crown bytes,
/// [sculpted, flat] whole-chunk planning microseconds, [sculpted, flat]
/// whole-chunk solid [vertices, bytes] for the distant vertex load). The timings
/// are diagnostic telemetry only (meshing throughput), never fed back into output.
pub fn far_crown_tier_ab(
    cfg: &engine_voxel::WorldSampleConfig,
    centre: glam::IVec3,
    radius: i32,
) -> (u64, [u64; 2], [u64; 2], [[u64; 2]; 2]) {
    let never = AtomicBool::new(false);
    let r = radius.clamp(0, 2);
    let (mut chunks, mut bytes, mut micros) = (0u64, [0u64; 2], [0u64; 2]);
    let mut whole = [[0u64; 2]; 2];
    let plan_crowns = |chunk: &GeneratedChunk, flat: bool| {
        CROWN_AB.set(Some((flat, 0)));
        let started = std::time::Instant::now();
        let plan = SolidPlan::for_lod(chunk, &never, 0);
        let us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
        let sum = CROWN_AB.get().map_or(0, |(_, s)| s);
        CROWN_AB.set(None);
        let solid = plan.as_ref().map_or([0, 0], |p| {
            [p.vertices as u64, mesh_bytes(p.vertices, p.indices) as u64]
        });
        (if plan.is_some() { sum } else { 0 }, us, solid)
    };
    for y in -1..=1 {
        for z in -r..=r {
            for x in -r..=r {
                let coord = centre + glam::IVec3::new(x, y, z);
                let Some(chunk) = crate::world::generate_padded(cfg, coord, &never) else { continue };
                let (sculpted, sculpted_us, sculpted_solid) = plan_crowns(&chunk, false);
                if sculpted == 0 {
                    continue;
                }
                let (flat, flat_us, flat_solid) = plan_crowns(&chunk, true);
                for (tier, solid) in [sculpted_solid, flat_solid].into_iter().enumerate() {
                    for (k, v) in solid.into_iter().enumerate() {
                        whole[tier][k] = whole[tier][k].saturating_add(v);
                    }
                }
                chunks += 1;
                bytes[0] = bytes[0].saturating_add(sculpted);
                bytes[1] = bytes[1].saturating_add(flat);
                micros[0] = micros[0].saturating_add(sculpted_us);
                micros[1] = micros[1].saturating_add(flat_us);
            }
        }
    }
    (chunks, bytes, micros, whole)
}

/// Counts sculpted-crown chunks actually sent back for a flat remesh.
pub fn note_far_crown_sheds(n: usize) {
    CROWN_SHEDS.fetch_add(n as u64, Ordering::Relaxed);
}

/// Sculpted-crown chunks remeshed flat since start.
pub fn far_crown_sheds() -> u64 {
    CROWN_SHEDS.load(Ordering::Relaxed)
}

/// Removes and returns capped chunks now inside the far-foliage threshold.
/// Empty, and no work, when the cap is off (nothing is ever recorded).
pub fn take_far_foliage_due() -> Vec<glam::IVec3> {
    let Ok(mut capped) = FOLIAGE_CAPPED.lock() else { return Vec::new() };
    if capped.is_empty() {
        return Vec::new();
    }
    let mut due = Vec::new();
    capped.retain(|&(coord, voxel_meters, range)| {
        let still_far = super::ground_detail::beyond_centre_range_at(coord, voxel_meters, range);
        if !still_far {
            due.push(coord);
        }
        still_far
    });
    due
}

/// Counts capped chunks actually sent back for a full-foliage remesh.
pub fn note_far_foliage_refills(n: usize) {
    FOLIAGE_REFILLS.fetch_add(n as u64, Ordering::Relaxed);
}

/// Capped chunks remeshed with full foliage since start.
pub fn far_foliage_refills() -> u64 {
    FOLIAGE_REFILLS.load(Ordering::Relaxed)
}

/// Mesh bytes (vertices + indices) of leaf sprays dropped by the far-foliage cap.
static FOLIAGE_SKIPPED_BYTES: AtomicU64 = AtomicU64::new(0);
/// Chunk meshes that dropped at least one leaf spray under the cap.
static FOLIAGE_SKIPPED_CHUNKS: AtomicU64 = AtomicU64::new(0);

/// Per-chunk split while the far-foliage cap is on: [capped meshes, capped
/// live bytes, capped build us, full meshes, full live bytes, full build us].
/// Telemetry only; nothing is recorded when the cap is off.
static FOLIAGE_SPLIT: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

fn record_foliage_split(chunk: &GeneratedChunk, mesh: &ChunkMesh, micros: u64) {
    let range = far_foliage_threshold_m();
    if range <= 0.0 {
        return;
    }
    let base = if super::ground_detail::beyond_centre_range(chunk, range) { 0 } else { 3 };
    FOLIAGE_SPLIT[base].fetch_add(1, Ordering::Relaxed);
    FOLIAGE_SPLIT[base + 1].fetch_add(live_bytes(mesh) as u64, Ordering::Relaxed);
    FOLIAGE_SPLIT[base + 2].fetch_add(micros, Ordering::Relaxed);
}

/// Far-foliage split as (capped bytes/chunk, capped us/chunk, capped meshes,
/// full bytes/chunk, full us/chunk, full meshes) since the last reset.
pub fn far_foliage_split() -> (u64, u64, u64, u64, u64, u64) {
    let v: [u64; 6] = std::array::from_fn(|i| FOLIAGE_SPLIT[i].load(Ordering::Relaxed));
    let per = |total: u64, n: u64| total.checked_div(n).unwrap_or(0);
    (per(v[1], v[0]), per(v[2], v[0]), v[0], per(v[4], v[3]), per(v[5], v[3]), v[3])
}

/// Mesh bytes for `vertices` vertices plus `indices` u32 indices.
pub(super) fn mesh_bytes(vertices: usize, indices: usize) -> usize {
    vertices * std::mem::size_of::<Vertex3>() + indices * 4
}

pub(super) fn note_foliage_skipped(vertices: usize, indices: usize) {
    note_foliage_skipped_bytes(mesh_bytes(vertices, indices));
}

/// Record foliage detail bytes saved by the far-foliage cap for one chunk mesh.
pub(super) fn note_foliage_skipped_bytes(bytes: usize) {
    if bytes == 0 {
        return;
    }
    FOLIAGE_SKIPPED_BYTES.fetch_add(bytes as u64, Ordering::Relaxed);
    FOLIAGE_SKIPPED_CHUNKS.fetch_add(1, Ordering::Relaxed);
}

/// (bytes, chunk meshes) saved by the far-foliage cap since the last reset.
pub fn far_foliage_skipped() -> (u64, u64) {
    (FOLIAGE_SKIPPED_BYTES.load(Ordering::Relaxed), FOLIAGE_SKIPPED_CHUNKS.load(Ordering::Relaxed))
}

/// Chebyshev chunk distance from the viewer past which `--skip-far-coarse-seams`
/// drops the coarse terrain seam skirts.
pub const FAR_COARSE_SEAM_CHUNKS: i32 = 32;

/// `--skip-far-coarse-seams` launch flag, parsed once; off by default, which
/// keeps the seam skirts on every coarse chunk.
pub fn skip_far_coarse_seams() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--skip-far-coarse-seams"))
}

/// True when the flag is on and this chunk lies more than
/// `FAR_COARSE_SEAM_CHUNKS` chunks (Chebyshev, horizontal) from the viewer.
pub(super) fn far_coarse_seams_skipped(chunk: &GeneratedChunk) -> bool {
    skip_far_coarse_seams() && super::ground_detail::beyond_chunk_ring(chunk.chunk, FAR_COARSE_SEAM_CHUNKS)
}

/// Horizontal distance from the viewer past which `--far-coarse-lod-bias`
/// steps a coarse chunk one LOD tier higher.
pub const FAR_COARSE_LOD_BIAS_M: f32 = 64.0;
/// Coarsest LOD the coarsened mesher supports (eight-voxel cells).
const MAX_COARSE_LOD: u8 = 3;

/// `--far-coarse-lod-bias` launch flag, parsed once; off by default, which
/// keeps the streamed LOD for every coarse chunk.
pub fn far_coarse_lod_bias_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    match LOD_BIAS_OVERRIDE.load(Ordering::Relaxed) {
        1 => true,
        2 => false,
        _ => *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--far-coarse-lod-bias")),
    }
}

/// 0 follows the launch flag, 1 forces the bias on, 2 forces it off.
static LOD_BIAS_OVERRIDE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Session override of `--far-coarse-lod-bias` for scripted on/off runs in one
/// session; applies to chunks meshed after the call.
pub fn set_far_coarse_lod_bias_override(on: bool) {
    LOD_BIAS_OVERRIDE.store(if on { 1 } else { 2 }, Ordering::Relaxed);
}

static LOD_BIASED_CHUNKS: AtomicU64 = AtomicU64::new(0);
static LOD_BIASED_BYTES: AtomicU64 = AtomicU64::new(0);

/// LOD a coarse chunk should mesh at: one tier above `lod` (clamped to the
/// coarsest supported tier) when the flag is on and the chunk lies beyond
/// `FAR_COARSE_LOD_BIAS_M`; `lod` unchanged otherwise.
pub(super) fn far_coarse_lod(chunk: &GeneratedChunk, lod: u8) -> u8 {
    if lod == 0 || lod >= MAX_COARSE_LOD || !far_coarse_lod_bias_enabled() {
        return lod;
    }
    if !super::ground_detail::beyond_centre_range(chunk, FAR_COARSE_LOD_BIAS_M) {
        return lod;
    }
    lod + 1
}

/// Record one biased chunk and the mesh bytes it published.
pub(super) fn note_far_coarse_lod_biased(mesh: &ChunkMesh) {
    let bytes = mesh.vertices.len() * std::mem::size_of::<Vertex3>() + mesh.indices.len() * 4;
    LOD_BIASED_CHUNKS.fetch_add(1, Ordering::Relaxed);
    LOD_BIASED_BYTES.fetch_add(bytes as u64, Ordering::Relaxed);
    LOD_BIASED_TRIANGLES.fetch_add((mesh.indices.len() / 3) as u64, Ordering::Relaxed);
}

static LOD_BIASED_TRIANGLES: AtomicU64 = AtomicU64::new(0);

/// (biased chunk builds, mesh bytes of those builds) since start.
pub fn far_coarse_lod_bias_counts() -> (u64, u64) {
    (LOD_BIASED_CHUNKS.load(Ordering::Relaxed), LOD_BIASED_BYTES.load(Ordering::Relaxed))
}

/// (triangles of biased builds, mean triangles per biased chunk, mean bytes
/// per biased chunk); the means are 0 until a biased chunk is built.
pub fn far_coarse_lod_bias_per_chunk() -> (u64, u64, u64) {
    let chunks = LOD_BIASED_CHUNKS.load(Ordering::Relaxed);
    let tris = LOD_BIASED_TRIANGLES.load(Ordering::Relaxed);
    let bytes = LOD_BIASED_BYTES.load(Ordering::Relaxed);
    if chunks == 0 {
        return (tris, 0, 0);
    }
    (tris, tris / chunks, bytes / chunks)
}

/// Same-chunk A/B for `--far-coarse-lod-bias` from generated terrain (works
/// headless, flag state ignored): each chunk in a (2r+1)^2 x 3 box (r <= 2)
/// around `centre` is meshed dry at LOD 1 and at the biased LOD 2. Returns
/// (chunks, [base, biased] triangles, [base, biased] mesh bytes).
pub fn far_coarse_lod_bias_ab(cfg: &engine_voxel::WorldSampleConfig, centre: glam::IVec3, radius: i32) -> (u64, [u64; 2], [u64; 2]) {
    far_coarse_lod_bias_ab_from(cfg, centre, radius, 1)
}

/// `far_coarse_lod_bias_ab` for any streamed coarse tier: meshes each chunk at
/// `base_lod` (clamped to 1..=2) and at the one-tier-coarser biased LOD.
pub fn far_coarse_lod_bias_ab_from(cfg: &engine_voxel::WorldSampleConfig, centre: glam::IVec3, radius: i32, base_lod: u8) -> (u64, [u64; 2], [u64; 2]) {
    let never = AtomicBool::new(false);
    let r = radius.clamp(0, 2);
    let base = base_lod.clamp(1, MAX_COARSE_LOD - 1);
    let (mut chunks, mut tris, mut bytes) = (0u64, [0u64; 2], [0u64; 2]);
    for y in -1..=1 {
        for z in -r..=r {
            for x in -r..=r {
                let coord = centre + glam::IVec3::new(x, y, z);
                let Some(chunk) = crate::world::generate_padded(cfg, coord, &never) else { continue };
                chunks += 1;
                for (tier, lod) in [base, base + 1].into_iter().enumerate() {
                    let mut mesh = super::build_coarsened_mesh(&chunk, lod, false);
                    compact_finished_mesh(&mut mesh);
                    tris[tier] = tris[tier].saturating_add((mesh.indices.len() / 3) as u64);
                    bytes[tier] = bytes[tier].saturating_add(mesh_bytes(mesh.vertices.len(), mesh.indices.len()) as u64);
                }
            }
        }
    }
    (chunks, tris, bytes)
}

/// Wet half of the `--far-coarse-lod-bias` A/B (flag state ignored): each
/// chunk with water in the same box as `far_coarse_lod_bias_ab` has its water
/// meshed with all walls and with interior walls skipped. Returns (wet chunks,
/// [all, skipped] triangles, [all, skipped] bytes).
pub fn far_water_skirts_ab(cfg: &engine_voxel::WorldSampleConfig, centre: glam::IVec3, radius: i32) -> (u64, [u64; 2], [u64; 2]) {
    let never = AtomicBool::new(false);
    let r = radius.clamp(0, 2);
    let (mut chunks, mut tris, mut bytes) = (0u64, [0u64; 2], [0u64; 2]);
    for y in -1..=1 {
        for z in -r..=r {
            for x in -r..=r {
                let coord = centre + glam::IVec3::new(x, y, z);
                let Some(chunk) = crate::world::generate_padded(cfg, coord, &never) else { continue };
                if !chunk.blocks.contains(&crate::world::BlockId::Water) {
                    continue;
                }
                chunks += 1;
                for (tier, (t, b)) in super::water_skirt_ab(&chunk).into_iter().enumerate() {
                    tris[tier] = tris[tier].saturating_add(t);
                    bytes[tier] = bytes[tier].saturating_add(b);
                }
            }
        }
    }
    (chunks, tris, bytes)
}

static WATER_SKIRTS_SKIPPED: AtomicU64 = AtomicU64::new(0);
static WATER_SKIRT_CHUNKS: AtomicU64 = AtomicU64::new(0);

/// True when `--far-coarse-lod-bias` is on, `lod >= 2` and the chunk lies
/// beyond `FAR_COARSE_LOD_BIAS_M`: its interior water walls are left out.
pub(super) fn far_water_skirts_skipped(chunk: &GeneratedChunk, lod: u8) -> bool {
    lod >= 2 && far_coarse_lod_bias_enabled() && super::ground_detail::beyond_centre_range(chunk, FAR_COARSE_LOD_BIAS_M)
}

/// Record interior water walls left out of one chunk mesh (one quad each).
pub(super) fn note_far_water_skirts_skipped(walls: usize) {
    if walls == 0 {
        return;
    }
    WATER_SKIRTS_SKIPPED.fetch_add(walls as u64, Ordering::Relaxed);
    WATER_SKIRT_CHUNKS.fetch_add(1, Ordering::Relaxed);
}

/// (water walls skipped, mesh bytes saved, chunk meshes) since start.
/// Each wall is four vertices and six indices.
pub fn far_water_skirts_skipped_counts() -> (u64, u64, u64) {
    let walls = WATER_SKIRTS_SKIPPED.load(Ordering::Relaxed);
    let per_wall = 4 * std::mem::size_of::<Vertex3>() as u64 + 6 * 4;
    (walls, walls.saturating_mul(per_wall), WATER_SKIRT_CHUNKS.load(Ordering::Relaxed))
}

static SEAM_SKIPPED_VERTICES: AtomicU64 = AtomicU64::new(0);
static SEAM_SKIPPED_INDICES: AtomicU64 = AtomicU64::new(0);
static SEAM_SKIPPED_CHUNKS: AtomicU64 = AtomicU64::new(0);

/// Record seam-skirt vertices and indices left out of one coarse chunk mesh.
pub(super) fn note_coarse_seams_skipped(vertices: usize, indices: usize) {
    if vertices == 0 && indices == 0 {
        return;
    }
    SEAM_SKIPPED_VERTICES.fetch_add(vertices as u64, Ordering::Relaxed);
    SEAM_SKIPPED_INDICES.fetch_add(indices as u64, Ordering::Relaxed);
    SEAM_SKIPPED_CHUNKS.fetch_add(1, Ordering::Relaxed);
}

/// (vertices, indices, bytes, chunk meshes) of seam skirts skipped since the last reset.
pub fn far_coarse_seams_skipped_counts() -> (u64, u64, u64, u64) {
    let v = SEAM_SKIPPED_VERTICES.load(Ordering::Relaxed);
    let i = SEAM_SKIPPED_INDICES.load(Ordering::Relaxed);
    let bytes = v.saturating_mul(std::mem::size_of::<Vertex3>() as u64).saturating_add(i.saturating_mul(4));
    (v, i, bytes, SEAM_SKIPPED_CHUNKS.load(Ordering::Relaxed))
}

/// Horizontal distance from the viewer past which `--skip-far-ground-detail`
/// leaves ground detail out of a chunk mesh.
pub const FAR_GROUND_DETAIL_SKIP_M: f32 = 64.0;

static FAR_GROUND_DETAIL_SKIPPED: AtomicU64 = AtomicU64::new(0);

/// `--skip-far-ground-detail` launch flag, parsed once; off by default, which
/// keeps ground detail at every distance the other rules allow. Unlike
/// `--ground-detail-distance-lod` it never thins detail within 64 m.
pub fn skip_far_ground_detail_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    match SKIP_FAR_OVERRIDE.load(Ordering::Relaxed) {
        1 => true,
        2 => false,
        _ => *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--skip-far-ground-detail")),
    }
}

/// Runtime override of `--skip-far-ground-detail` (0 follows the flag, 1 on, 2 off).
static SKIP_FAR_OVERRIDE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Switch the far ground-detail skip on or off for later chunk builds, for
/// same-session A/B windows. Chunks already meshed keep their detail until
/// their next remesh.
pub fn set_skip_far_ground_detail_override(on: bool) {
    SKIP_FAR_OVERRIDE.store(if on { 1 } else { 2 }, Ordering::Relaxed);
}

/// True when the skip is on and the chunk centre lies beyond 64 m of the viewer.
fn far_ground_detail_skipped(chunk: &GeneratedChunk) -> bool {
    skip_far_ground_detail_enabled() && super::ground_detail::beyond_centre_range(chunk, FAR_GROUND_DETAIL_SKIP_M)
}

/// Chunk builds whose ground-detail scan was skipped since start. Their
/// vertices were never planned, so no saved-vertex total is counted here.
pub fn far_ground_detail_skipped_chunks() -> u64 {
    FAR_GROUND_DETAIL_SKIPPED.load(Ordering::Relaxed)
}

static NEAR_GROUND_DETAIL_CHUNKS: AtomicU64 = AtomicU64::new(0);
static NEAR_GROUND_DETAIL_VERTICES: AtomicU64 = AtomicU64::new(0);
static NEAR_GROUND_DETAIL_INDICES: AtomicU64 = AtomicU64::new(0);

/// Records the detail size of a chunk meshed in full while the skip is on.
fn note_near_ground_detail(vertices: usize, indices: usize) {
    NEAR_GROUND_DETAIL_CHUNKS.fetch_add(1, Ordering::Relaxed);
    NEAR_GROUND_DETAIL_VERTICES.fetch_add(vertices as u64, Ordering::Relaxed);
    NEAR_GROUND_DETAIL_INDICES.fetch_add(indices as u64, Ordering::Relaxed);
}

/// Estimated detail vertices, indices and bytes the skip saved: skipped
/// chunks times the mean detail size of chunks meshed in full within 64 m.
/// Far chunks are never scanned, so this is an estimate, not an exact count.
/// Also returns the near-chunk sample count the mean came from.
pub fn far_ground_detail_saved_estimate() -> (u64, u64, u64, u64) {
    let near = NEAR_GROUND_DETAIL_CHUNKS.load(Ordering::Relaxed);
    if near == 0 {
        return (0, 0, 0, 0);
    }
    let skipped = far_ground_detail_skipped_chunks();
    let v = NEAR_GROUND_DETAIL_VERTICES.load(Ordering::Relaxed).saturating_mul(skipped) / near;
    let i = NEAR_GROUND_DETAIL_INDICES.load(Ordering::Relaxed).saturating_mul(skipped) / near;
    let bytes = v.saturating_mul(std::mem::size_of::<Vertex3>() as u64).saturating_add(i.saturating_mul(4));
    (v, i, bytes, near)
}

/// Mesh-plan timing (chunk count, total microseconds) while the skip is on,
/// split into chunks planned without detail beyond 64 m and chunks planned in
/// full within 64 m. Telemetry only; never feeds back into meshing.
static FAR_SKIP_PLAN_FAR: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static FAR_SKIP_PLAN_NEAR: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

fn note_far_skip_plan_micros(slot: &[AtomicU64; 2], started: Option<std::time::Instant>) {
    let Some(started) = started else { return };
    let [count, micros] = slot;
    count.fetch_add(1, Ordering::Relaxed);
    micros.fetch_add(elapsed_micros(started), Ordering::Relaxed);
}

/// Mean mesh-plan microseconds per chunk with the skip on:
/// (skipped chunks beyond 64 m, full-detail chunks within 64 m). Zero when
/// no chunk of that class was planned yet.
pub fn far_ground_detail_plan_micros() -> (u64, u64) {
    let mean = |slot: &[AtomicU64; 2]| {
        let [count, micros] = slot;
        micros.load(Ordering::Relaxed).checked_div(count.load(Ordering::Relaxed)).unwrap_or(0)
    };
    (mean(&FAR_SKIP_PLAN_FAR), mean(&FAR_SKIP_PLAN_NEAR))
}

/// `--ground-detail-distance-lod` launch flag, parsed once; off by default,
/// which keeps full ground detail at every distance the other rules allow.
pub fn ground_detail_distance_lod_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    match DISTANCE_LOD_OVERRIDE.load(Ordering::Relaxed) {
        1 => true,
        2 => false,
        _ => *ON.get_or_init(|| std::env::args().skip(1).any(|a| a == "--ground-detail-distance-lod")),
    }
}

/// Runtime override of `--ground-detail-distance-lod` (0 follows the flag, 1 on, 2 off).
static DISTANCE_LOD_OVERRIDE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Switch distance-tiered ground detail on or off for later chunk builds, for
/// same-session A/B windows. Chunks already meshed keep their detail until
/// their next remesh.
pub fn set_ground_detail_distance_lod_override(on: bool) {
    DISTANCE_LOD_OVERRIDE.store(if on { 1 } else { 2 }, Ordering::Relaxed);
}

static DISTANCE_LOD_SAVED_BYTES: AtomicU64 = AtomicU64::new(0);
static DISTANCE_LOD_THINNED_CHUNKS: AtomicU64 = AtomicU64::new(0);
static DISTANCE_LOD_SKIPPED_CHUNKS: AtomicU64 = AtomicU64::new(0);
static DISTANCE_LOD_FULL_CHUNKS: AtomicU64 = AtomicU64::new(0);

/// Chunk meshes beyond 64 m whose ground-detail scan was never run under
/// `--ground-detail-distance-lod`; their skipped bytes are not counted in
/// the saved total because the full plan was never built.
static DISTANCE_LOD_UNBUILT: AtomicU64 = AtomicU64::new(0);

/// Ground-detail scans skipped outright for chunks beyond 64 m.
pub fn ground_detail_distance_lod_unbuilt() -> u64 {
    DISTANCE_LOD_UNBUILT.load(Ordering::Relaxed)
}

/// Chunk meshes kept at full ground detail (within 32 m) while
/// `--ground-detail-distance-lod` is on; zero when the flag is off.
pub fn ground_detail_distance_lod_full_chunks() -> u64 {
    DISTANCE_LOD_FULL_CHUNKS.load(Ordering::Relaxed)
}

fn detail_plan_bytes(p: &super::ground_detail::DetailPlan) -> u64 {
    (p.vertices() * std::mem::size_of::<Vertex3>() + p.indices() * 4) as u64
}

fn note_distance_lod(tier: u8, full_bytes: u64, kept_bytes: u64) {
    DISTANCE_LOD_SAVED_BYTES.fetch_add(full_bytes.saturating_sub(kept_bytes), Ordering::Relaxed);
    let counter = if tier >= 2 { &DISTANCE_LOD_SKIPPED_CHUNKS } else { &DISTANCE_LOD_THINNED_CHUNKS };
    counter.fetch_add(1, Ordering::Relaxed);
}

/// Chunks meshed thinned or bare by `--ground-detail-distance-lod`, with voxel
/// size and tier, so they remesh with more detail once the viewer comes
/// closer. Bounded like `DETAIL_RANGE_BARE`; dropped bookkeeping only means a
/// chunk keeps its reduced detail until its next ordinary remesh.
static DISTANCE_LOD_REDUCED: std::sync::Mutex<Vec<(glam::IVec3, f32, u8)>> = std::sync::Mutex::new(Vec::new());
static DISTANCE_LOD_REFILLS: AtomicU64 = AtomicU64::new(0);

fn note_distance_lod_reduced(coord: glam::IVec3, voxel_meters: f32, tier: u8) {
    let Ok(mut reduced) = DISTANCE_LOD_REDUCED.lock() else { return };
    if let Some(entry) = reduced.iter_mut().find(|e| e.0 == coord) {
        *entry = (coord, voxel_meters, tier);
        return;
    }
    if reduced.len() >= DETAIL_RANGE_BARE_MAX {
        reduced.drain(..DETAIL_RANGE_BARE_MAX / 2);
    }
    reduced.push((coord, voxel_meters, tier));
}

fn tier_at(coord: glam::IVec3, voxel_meters: f32) -> u8 {
    use super::ground_detail::beyond_centre_range_at;
    if beyond_centre_range_at(coord, voxel_meters, 64.0) {
        2
    } else if beyond_centre_range_at(coord, voxel_meters, 32.0) {
        1
    } else {
        0
    }
}

/// Removes and returns reduced chunks whose distance tier is now lower (closer)
/// than the tier they were meshed at. Empty, and no work, while the flag is off.
pub fn take_distance_lod_due() -> Vec<glam::IVec3> {
    let Ok(mut reduced) = DISTANCE_LOD_REDUCED.lock() else { return Vec::new() };
    if reduced.is_empty() {
        return Vec::new();
    }
    let mut due = Vec::new();
    reduced.retain(|&(coord, voxel_meters, tier)| {
        let closer = tier_at(coord, voxel_meters) < tier;
        if closer {
            due.push(coord);
        }
        !closer
    });
    DISTANCE_LOD_REFILLS.fetch_add(due.len() as u64, Ordering::Relaxed);
    due
}

/// Chunks meshed with ground detail (full or thinned) under
/// `--ground-detail-distance-lod`, with voxel size and tier, so they remesh
/// with less detail once the viewer has moved away. Bounded like
/// `DETAIL_RANGE_BARE`; dropped bookkeeping only keeps extra detail longer.
static DISTANCE_LOD_DETAILED: std::sync::Mutex<Vec<(glam::IVec3, f32, u8)>> = std::sync::Mutex::new(Vec::new());
static DISTANCE_LOD_SHEDS: AtomicU64 = AtomicU64::new(0);

fn note_distance_lod_detailed(coord: glam::IVec3, voxel_meters: f32, tier: u8) {
    let Ok(mut detailed) = DISTANCE_LOD_DETAILED.lock() else { return };
    if tier >= 2 {
        detailed.retain(|e| e.0 != coord);
        return;
    }
    if let Some(entry) = detailed.iter_mut().find(|e| e.0 == coord) {
        *entry = (coord, voxel_meters, tier);
        return;
    }
    if detailed.len() >= DETAIL_RANGE_BARE_MAX {
        detailed.drain(..DETAIL_RANGE_BARE_MAX / 2);
    }
    detailed.push((coord, voxel_meters, tier));
}

/// Tier with one chunk span of hysteresis added to each boundary, so a viewer
/// on a boundary does not remesh chunks back and forth.
fn shed_tier_at(coord: glam::IVec3, voxel_meters: f32) -> u8 {
    use super::ground_detail::beyond_centre_range_at;
    let span = 32.0 * voxel_meters;
    if beyond_centre_range_at(coord, voxel_meters, 64.0 + span) {
        2
    } else if beyond_centre_range_at(coord, voxel_meters, 32.0 + span) {
        1
    } else {
        0
    }
}

/// Removes and returns detailed chunks the viewer has left behind, whose
/// hysteresis tier is now higher (farther) than the tier they were meshed at.
/// With the flag off the list is cleared and nothing is returned, so turning
/// the flag off never sheds detail.
pub fn take_distance_lod_shed() -> Vec<glam::IVec3> {
    let Ok(mut detailed) = DISTANCE_LOD_DETAILED.lock() else { return Vec::new() };
    if detailed.is_empty() {
        return Vec::new();
    }
    if !ground_detail_distance_lod_enabled() {
        detailed.clear();
        return Vec::new();
    }
    let mut shed = Vec::new();
    detailed.retain(|&(coord, voxel_meters, tier)| {
        let farther = shed_tier_at(coord, voxel_meters) > tier;
        if farther {
            shed.push(coord);
        }
        !farther
    });
    shed
}

/// Counts detailed chunks actually sent back for a thinner remesh.
pub fn note_distance_lod_sheds(n: usize) {
    DISTANCE_LOD_SHEDS.fetch_add(n as u64, Ordering::Relaxed);
}

/// Detailed chunks remeshed thinner or bare because the viewer moved away.
pub fn ground_detail_distance_lod_sheds() -> u64 {
    DISTANCE_LOD_SHEDS.load(Ordering::Relaxed)
}

/// Reduced chunks handed back for a remesh because the viewer came closer.
pub fn ground_detail_distance_lod_refills() -> u64 {
    DISTANCE_LOD_REFILLS.load(Ordering::Relaxed)
}

/// Same-chunk A/B of the three distance tiers for headless checks: generates
/// the chunks in a cube of `radius` (at most 2) around `centre` from `cfg`, and
/// sums ground-detail bytes as full (within 32 m), thinned (32-64 m) and bare
/// (beyond 64 m) would emit them. Reads generated terrain only and touches no
/// counter or flag, so it works with nothing streamed and the flag off.
/// Returns (chunks with detail, [full, thinned, bare] bytes).
pub fn ground_detail_distance_lod_tier_bytes(
    cfg: &engine_voxel::WorldSampleConfig,
    centre: glam::IVec3,
    radius: i32,
) -> (u64, [u64; 3]) {
    let never = AtomicBool::new(false);
    let r = radius.clamp(0, 2);
    let level = super::ground_detail::ground_detail();
    let (mut chunks, mut bytes) = (0u64, [0u64; 3]);
    for y in -1..=1 {
        for z in -r..=r {
            for x in -r..=r {
                let coord = centre + glam::IVec3::new(x, y, z);
                let Some(chunk) = crate::world::generate_padded(cfg, coord, &never) else { continue };
                let Some(full) = super::ground_detail::DetailPlan::new(&chunk, &never) else { continue };
                let full = full.for_lod(0, level);
                if full.empty() {
                    continue;
                }
                chunks += 1;
                bytes[0] = bytes[0].saturating_add(detail_plan_bytes(&full));
                bytes[1] = bytes[1].saturating_add(detail_plan_bytes(&full.thinned()));
            }
        }
    }
    (chunks, bytes)
}

/// (saved ground-detail bytes, thinned chunk meshes, skipped chunk meshes)
/// under `--ground-detail-distance-lod`.
pub fn ground_detail_distance_lod_counts() -> (u64, u64, u64) {
    (
        DISTANCE_LOD_SAVED_BYTES.load(Ordering::Relaxed),
        DISTANCE_LOD_THINNED_CHUNKS.load(Ordering::Relaxed),
        DISTANCE_LOD_SKIPPED_CHUNKS.load(Ordering::Relaxed),
    )
}

/// Chunk meshes that skipped ground detail under `--terrain-detail-range-m`.
static DETAIL_RANGE_SKIPS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Chunk meshes built without ground detail because of the detail range cap.
pub fn detail_range_skips() -> u64 {
    DETAIL_RANGE_SKIPS.load(Ordering::Relaxed)
}

/// Chunks meshed without ground detail by the range cap, with their voxel size,
/// so they can be remeshed once the viewer comes within range. Bounded: past
/// the limit the oldest bookkeeping is dropped (those chunks stay bare until
/// their next ordinary remesh, as before this list existed).
static DETAIL_RANGE_BARE: std::sync::Mutex<Vec<(glam::IVec3, f32)>> = std::sync::Mutex::new(Vec::new());
const DETAIL_RANGE_BARE_MAX: usize = 32 * 1024;
/// Bare chunks handed back for a remesh because the viewer came within range.
static DETAIL_RANGE_REFILLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn note_detail_range_bare(coord: glam::IVec3, voxel_meters: f32) {
    let Ok(mut bare) = DETAIL_RANGE_BARE.lock() else { return };
    if bare.iter().any(|&(c, _)| c == coord) {
        return;
    }
    if bare.len() >= DETAIL_RANGE_BARE_MAX {
        bare.drain(..DETAIL_RANGE_BARE_MAX / 2);
    }
    bare.push((coord, voxel_meters));
}

/// Removes and returns bare chunks now inside the detail range (all of them
/// when the cap is off). Empty, and no work, when nothing was skipped.
pub fn take_detail_range_due() -> Vec<glam::IVec3> {
    let Ok(mut bare) = DETAIL_RANGE_BARE.lock() else { return Vec::new() };
    if bare.is_empty() {
        return Vec::new();
    }
    let range = crate::render::terrain_detail_range_m();
    let mut due = Vec::new();
    bare.retain(|&(coord, voxel_meters)| {
        let still_far = super::ground_detail::beyond_centre_range_at(coord, voxel_meters, range);
        if !still_far {
            due.push(coord);
        }
        still_far
    });
    due
}

/// Counts bare chunks actually sent back for a remesh.
pub fn note_detail_range_refills(n: usize) {
    DETAIL_RANGE_REFILLS.fetch_add(n as u64, Ordering::Relaxed);
}

/// Bare chunks remeshed with detail since start.
pub fn detail_range_refills() -> u64 {
    DETAIL_RANGE_REFILLS.load(Ordering::Relaxed)
}

/// Chunks meshed WITH ground detail while the range cap was on, so their
/// detail can be dropped once the viewer leaves them behind. Bounded like
/// `DETAIL_RANGE_BARE`; dropped bookkeeping only means a chunk keeps its detail
/// until its next ordinary remesh (the pre-list behaviour).
static DETAIL_RANGE_FULL: std::sync::Mutex<Vec<(glam::IVec3, f32)>> = std::sync::Mutex::new(Vec::new());
/// Detailed chunks handed back for a bare remesh because the viewer left range.
static DETAIL_RANGE_SHEDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn note_detail_range_full(coord: glam::IVec3, voxel_meters: f32) {
    let Ok(mut full) = DETAIL_RANGE_FULL.lock() else { return };
    if full.iter().any(|&(c, _)| c == coord) {
        return;
    }
    if full.len() >= DETAIL_RANGE_BARE_MAX {
        full.drain(..DETAIL_RANGE_BARE_MAX / 2);
    }
    full.push((coord, voxel_meters));
}

/// Removes and returns detailed chunks now more than one chunk span beyond the
/// detail range (the extra span is hysteresis so a viewer on the boundary does
/// not remesh chunks back and forth). With the cap off the list is cleared and
/// nothing is returned, so turning the cap off never sheds detail.
pub fn take_detail_range_shed() -> Vec<glam::IVec3> {
    let Ok(mut full) = DETAIL_RANGE_FULL.lock() else { return Vec::new() };
    if full.is_empty() {
        return Vec::new();
    }
    let range = crate::render::terrain_detail_range_m();
    if range.is_nan() || range <= 0.0 {
        full.clear();
        return Vec::new();
    }
    let mut shed = Vec::new();
    full.retain(|&(coord, voxel_meters)| {
        let far = super::ground_detail::beyond_centre_range_at(coord, voxel_meters, range + 32.0 * voxel_meters);
        if far {
            shed.push(coord);
        }
        !far
    });
    shed
}

/// Counts detailed chunks actually sent back for a bare remesh.
pub fn note_detail_range_sheds(n: usize) {
    DETAIL_RANGE_SHEDS.fetch_add(n as u64, Ordering::Relaxed);
}

/// Detailed chunks remeshed bare since start.
pub fn detail_range_sheds() -> u64 {
    DETAIL_RANGE_SHEDS.load(Ordering::Relaxed)
}

pub struct MeshPlan {
    pub vertices: usize,
    pub indices: usize,
    plan: SolidPlan,
    detail: super::ground_detail::DetailPlan,
    detail_level: super::ground_detail::GroundDetail,
}
fn is_water_vertex(vertex: &Vertex3) -> bool {
    vertex.surface[2] % 64.0 == 8.0
}

/// Decode these two values in the vertex shader, before interpolation. Preserve
/// roof occlusion for cave water. Every face meeting a water corner samples
/// optics as the top face would, so the side wall and the surface agree on depth
/// and bed colour at their shared edge. Vertices on a cell boundary (integer y)
/// belong to the column above them.
type WaterOptics = (f32, [f32; 3], u8);
type WaterOpticsCache = [Option<([u32; 3], WaterOptics)>; 128];

fn encode_water_vertex(chunk: &GeneratedChunk, vertex: &mut Vertex3, cache: &mut WaterOpticsCache) {
    let pos = glam::Vec3::from_array(vertex.pos);
    let normal = glam::Vec3::from_array(vertex.normal);
    let at_surface = pos.y - pos.y.floor() > 0.002;
    let sample = if normal.y > 0.5 || at_surface {
        pos
    } else {
        pos + glam::Vec3::Y * 0.02
    };
    // Greedy faces and adjacent quads often repeat the same corner. Cache
    // the costly column walk without allocating per-chunk hash tables.
    let key = sample.to_array().map(f32::to_bits);
    let hash = (sample.x as i32).wrapping_mul(73)
        ^ (sample.z as i32).wrapping_mul(31)
        ^ (key[1] ^ (key[1] >> 19)) as i32;
    let slot = &mut cache[hash as usize & 127];
    let (depth, bed_color, shore) = match *slot {
        Some((cached_key, optics)) if cached_key == key => optics,
        _ => {
            let optics = chunk.water_surface_optics(sample, glam::Vec3::Y);
            *slot = Some((key, optics));
            optics
        }
    };
    vertex.color = bed_color;
    vertex.surface[3] = pack_water(chunk, sample, pos, normal, depth, shore);
}

/// Water cell corners that touch a non-water cell at the surface row: the water
/// edge against a bank, a wall, or the lower side of a flow step. The shader
/// holds these still so waves never pull the surface off its neighbours. Only
/// the four cells around the corner are read, so both chunks that share a border
/// vertex (each with a one-voxel halo) agree.
fn water_corner_flags(chunk: &GeneratedChunk, sample: glam::Vec3) -> f32 {
    let row = (sample.y - 0.00001).floor() as i32;
    let (x, z) = (sample.x.floor() as i32, sample.z.floor() as i32);
    let mut pin = 0.0;
    // Water standing above a corner cell is a level drop: a pour or a step
    // spilling onto this surface. Off the water_drop_foam switch nothing here
    // runs. A drop carries the shore bit without the pin bit (8192 alone, a
    // code nothing else writes); the shader holds that corner still and adds
    // flow-driven drop foam. A solid bank keeps its own code.
    let drop = super::water_motion::drop_foam()
        && [(-1, -1), (0, -1), (-1, 0), (0, 0)].into_iter().any(|(dx, dz)| {
            chunk.get_world(glam::IVec3::new(x + dx, row + 1, z + dz)) == crate::world::BlockId::Water
        });
    for (dx, dz) in [(-1, -1), (0, -1), (-1, 0), (0, 0)] {
        let block = chunk.get_world(glam::IVec3::new(x + dx, row, z + dz));
        if block != crate::world::BlockId::Water {
            // A lower water step can pin geometry, but only a solid bank
            // gets a meniscus and shoreline foam.
            if block.is_solid() {
                return 4096.0 + 8192.0;
            }
            pin = 4096.0;
        }
    }
    if drop { 8192.0 } else { pin }
}

/// `surface.w`: `8 + depth*64 + 4096*pinned + 8192*shore + 16384*direction + sky/2`.
/// 1/64 m depth precision keeps films out of the surf band; depth caps at 48 m.
fn pack_water(
    chunk: &GeneratedChunk,
    sample: glam::Vec3,
    pos: glam::Vec3,
    normal: glam::Vec3,
    depth: f32,
    shore_direction: u8,
) -> f32 {
    8.0 + (depth.min(48.0) * 64.0).ceil() + water_corner_flags(chunk, sample)
        + 16384.0 * f32::from(shore_direction)
        + 0.5 * chunk.sky_visibility(pos, normal)
}

/// Coarse solid meshes retain exact water surfaces. Encode their optics at
/// those actual vertices with the same rule as LOD 0, including banks and rims.
pub fn encode_water(chunk: &GeneratedChunk, mesh: &mut ChunkMesh) {
    let mut optics_cache = [None; 128];
    for vertex in &mut mesh.vertices {
        if !is_water_vertex(vertex) {
            continue;
        }
        encode_water_vertex(chunk, vertex, &mut optics_cache);
    }
}

impl MeshPlan {
    pub fn for_chunk(chunk: &GeneratedChunk, cancelled: &AtomicBool, lod: u8) -> Option<Self> {
        let plan_started = skip_far_ground_detail_enabled().then(std::time::Instant::now);
        let plan = SolidPlan::for_lod(chunk, cancelled, lod)?;
        let detail_level = super::ground_detail::ground_detail();
        let skip = lod > 1 || detail_level == super::ground_detail::GroundDetail::Off
            || super::ground_detail::beyond_near_radius(chunk);
        let range_skip = !skip
            && super::ground_detail::beyond_centre_range(chunk, crate::render::terrain_detail_range_m());
        if range_skip {
            DETAIL_RANGE_SKIPS.fetch_add(1, Ordering::Relaxed);
            note_detail_range_bare(chunk.chunk, chunk.voxel_meters);
        } else if !skip && crate::render::terrain_detail_range_m() > 0.0 {
            note_detail_range_full(chunk.chunk, chunk.voxel_meters);
        }
        let detail = if skip || range_skip {
            super::ground_detail::DetailPlan::empty_plan()
        } else {
            if far_ground_detail_skipped(chunk) {
                // Beyond 64 m the detail scan never runs; tier 2 bookkeeping
                // remeshes the chunk with full detail once it comes within 64 m.
                FAR_GROUND_DETAIL_SKIPPED.fetch_add(1, Ordering::Relaxed);
                note_far_skip_plan_micros(&FAR_SKIP_PLAN_FAR, plan_started);
                note_distance_lod_reduced(chunk.chunk, chunk.voxel_meters, 2);
                return Some(Self {
                    vertices: plan.vertices,
                    indices: plan.indices,
                    plan,
                    detail: super::ground_detail::DetailPlan::empty_plan(),
                    detail_level,
                });
            }
            let tier = if ground_detail_distance_lod_enabled() {
                super::ground_detail::distance_tier(chunk)
            } else {
                0
            };
            if tier >= 2 {
                // Beyond 64 m the detail is dropped whole, so the scan that
                // would place it is skipped too; the mesh is the same.
                note_distance_lod(tier, 0, 0);
                note_distance_lod_reduced(chunk.chunk, chunk.voxel_meters, tier);
                note_distance_lod_detailed(chunk.chunk, chunk.voxel_meters, tier);
                DISTANCE_LOD_UNBUILT.fetch_add(1, Ordering::Relaxed);
                return Some(Self {
                    vertices: plan.vertices,
                    indices: plan.indices,
                    plan,
                    detail: super::ground_detail::DetailPlan::empty_plan(),
                    detail_level,
                });
            }
            let full = super::ground_detail::DetailPlan::new(chunk, cancelled)?.for_lod(lod, detail_level);
            if skip_far_ground_detail_enabled() {
                note_near_ground_detail(full.vertices(), full.indices());
                note_far_skip_plan_micros(&FAR_SKIP_PLAN_NEAR, plan_started);
            }
            if tier == 0 {
                if ground_detail_distance_lod_enabled() {
                    DISTANCE_LOD_FULL_CHUNKS.fetch_add(1, Ordering::Relaxed);
                    note_distance_lod_detailed(chunk.chunk, chunk.voxel_meters, 0);
                }
                full
            } else {
                let full_bytes = detail_plan_bytes(&full);
                let kept = if tier == 1 {
                    full.thinned()
                } else {
                    super::ground_detail::DetailPlan::empty_plan()
                };
                note_distance_lod(tier, full_bytes, detail_plan_bytes(&kept));
                note_distance_lod_reduced(chunk.chunk, chunk.voxel_meters, tier);
                note_distance_lod_detailed(chunk.chunk, chunk.voxel_meters, tier);
                kept
            }
        };
        Some(Self {
            vertices: plan.vertices + detail.vertices(),
            indices: plan.indices + detail.indices(),
            plan,
            detail,
            detail_level,
        })
    }
    pub fn lod_invariant(&self) -> bool {
        self.plan.lod_invariant() && self.detail.empty()
    }
    pub fn bytes(&self) -> usize {
        self.vertices * std::mem::size_of::<Vertex3>() + self.indices * 4 + PLANNING_BYTES
    }
    pub fn build_lod(&self, chunk: &GeneratedChunk, lod: u8) -> ChunkMesh {
        let started = std::time::Instant::now();
        if !scratch_pool_enabled() {
            let mut mesh = self.build_into(chunk, lod, ChunkMesh {
                vertices: Vec::with_capacity(self.vertices),
                indices: Vec::with_capacity(self.indices),
            });
            // Planned capacity is an upper bound; greedy merging often uses
            // far less. Opt-in: release the excess before it is counted.
            // The `compact_chunk_meshes` system (default off) drops the
            // threshold: every non-empty mesh with spare capacity is fitted.
            let compact = compact_chunk_meshes_on() && slack_bytes(&mesh) > 0;
            if compact || (shrink_slack_enabled() && slack_bytes(&mesh) > live_bytes(&mesh) / 4) {
                let before = slack_bytes(&mesh);
                mesh.vertices.shrink_to_fit();
                mesh.indices.shrink_to_fit();
                SLACK_SHRINKS.fetch_add(1, Ordering::Relaxed);
                let freed = before.saturating_sub(slack_bytes(&mesh)) as u64;
                SLACK_RECLAIMED_BYTES.fetch_add(freed, Ordering::Relaxed);
            }
            record_built(&mesh, false, started);
            return mesh;
        }
        // Reuse this worker's scratch buffers, then copy into exact-length
        // vectors. Contents are identical to the default path; only heap
        // capacity differs.
        let mut scratch = SCRATCH.with(|cell| cell.take()).unwrap_or_else(ChunkMesh::empty);
        let held = capacity_bytes(&scratch) as u64;
        let _ = SCRATCH_RETAINED_BYTES
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |b| Some(b.saturating_sub(held)));
        scratch.vertices.clear();
        scratch.indices.clear();
        scratch.vertices.reserve(self.vertices);
        scratch.indices.reserve(self.indices);
        let scratch = self.build_into(chunk, lod, scratch);
        let copy_started = std::time::Instant::now();
        let mesh = ChunkMesh {
            vertices: scratch.vertices.as_slice().to_vec(),
            indices: scratch.indices.as_slice().to_vec(),
        };
        let copy_micros = elapsed_micros(copy_started);
        hist_record(&COPY_HIST, copy_micros);
        COPY_MICROS.fetch_add(copy_micros, Ordering::Relaxed);
        let mut scratch = scratch;
        // One huge chunk must not pin its capacity on this worker forever:
        // when the held capacity is far above what this build used, shrink
        // to twice this build's need (contents were already copied out).
        if capacity_bytes(&scratch) > SCRATCH_SHRINK_FLOOR
            && capacity_bytes(&scratch) > live_bytes(&scratch).saturating_mul(4)
        {
            let (v, i) = (scratch.vertices.len() * 2, scratch.indices.len() * 2);
            scratch.vertices.shrink_to(v);
            scratch.indices.shrink_to(i);
            SCRATCH_SHRINKS.fetch_add(1, Ordering::Relaxed);
        }
        let kept = capacity_bytes(&scratch);
        if kept <= SCRATCH_RETAIN_BYTES {
            let now = SCRATCH_RETAINED_BYTES.fetch_add(kept as u64, Ordering::Relaxed) + kept as u64;
            SCRATCH_RETAINED_PEAK.fetch_max(now, Ordering::Relaxed);
            SCRATCH.with(|cell| cell.set(Some(scratch)));
        } else {
            SCRATCH_DROPS.fetch_add(1, Ordering::Relaxed);
        }
        record_built(&mesh, true, started);
        mesh
    }

    fn build_into(&self, chunk: &GeneratedChunk, lod: u8, output: ChunkMesh) -> ChunkMesh {
        let started = std::time::Instant::now();
        let mesh = self.build_into_inner(chunk, lod, output);
        record_foliage_split(chunk, &mesh, elapsed_micros(started));
        mesh
    }

    fn build_into_inner(&self, chunk: &GeneratedChunk, lod: u8, output: ChunkMesh) -> ChunkMesh {
        let mut mesh = self.plan.build(chunk, output, lod);
        let before_detail = mesh.vertices.len();
        let before_indices = mesh.indices.len();
        let detail_started = std::time::Instant::now();
        // `--compact-ground-detail-mesh`: reserve the plan's vertex and index
        // budget once instead of growing by doubling during the append.
        // Capacity only; the written geometry is unchanged.
        let reserve = super::memory::compact_ground_detail_enabled() && !self.detail.empty();
        let reserved = if reserve {
            let (v, i) = (self.detail.vertices(), self.detail.indices());
            mesh.vertices.reserve(v);
            mesh.indices.reserve(i);
            v * std::mem::size_of::<Vertex3>() + i * std::mem::size_of::<u32>()
        } else {
            0
        };
        self.detail.append(chunk, &mut mesh, lod, self.detail_level);
        if reserve {
            let used = mesh.vertices.len().saturating_sub(before_detail) * std::mem::size_of::<Vertex3>()
                + mesh.indices.len().saturating_sub(before_indices) * std::mem::size_of::<u32>();
            note_ground_detail_reserve(reserved, used);
        }
        let detail_micros = u64::try_from(detail_started.elapsed().as_micros()).unwrap_or(u64::MAX);
        super::ground_detail::record_near_detail_vertices(self.detail_level, mesh.vertices.len().saturating_sub(before_detail), detail_micros);
        let canopy = super::canopy::Canopy::new(chunk);
        let macro_normals = super::macro_normal::MacroNormals::new(chunk, 1i32 << lod);
        let mut optics_cache = [None; 128];
        for vertex in &mut mesh.vertices {
            // Negative detail is torch geometry; kind 40 carries fire emission.
            if is_water_vertex(vertex) {
                encode_water_vertex(chunk, vertex, &mut optics_cache);
            } else if vertex.surface[3] >= 0.0 && vertex.surface[2] % 64.0 != 40.0 && !super::hedron::is_cut(vertex) {
                let pos = glam::Vec3::from_array(vertex.pos);
                let normal = glam::Vec3::from_array(vertex.normal);
                vertex.surface[3] = super::canopy::Canopy::pack_sky(
                    chunk.sky_visibility(pos, normal), canopy.visibility(pos + normal * 0.3));
                if vertex.surface[2] % 64.0 == 10.0 {
                    super::water_motion::encode_liquid_current(chunk, vertex);
                }
                if let Some(macro_normals) = &macro_normals {
                    macro_normals.pack(vertex);
                }
            }
        }
        mesh
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::BlockId;
    use glam::IVec3;

    #[test]
    fn distant_lods_do_not_plan_discarded_ground_cover() {
        let mut chunk = GeneratedChunk::new(
            IVec3::ZERO,
            vec![BlockId::Air; (crate::mesh::PADDED_CHUNK_SIZE as usize).pow(3)],
        );
        for z in 1..=32 {
            for x in 1..=32 {
                chunk.set_world(IVec3::new(x, 1, z), BlockId::Grass);
            }
        }
        let never = AtomicBool::new(false);
        let near = MeshPlan::for_chunk(&chunk, &never, 0).unwrap();
        assert!(!near.detail.empty());
        let far = MeshPlan::for_chunk(&chunk, &never, 2).unwrap();
        assert!(far.detail.empty());
        assert_eq!(far.vertices, far.plan.vertices);
        assert_eq!(far.indices, far.plan.indices);
    }
}
