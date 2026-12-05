//! Cave culling: a breadth-first walk from the camera chunk through linked faces.
//!
//! A chunk is drawn only if a walk that never steps back toward the camera on
//! any axis can enter it through faces that open space links. Every visible
//! point lies on a ray that is monotone per axis, so such a walk reaches it.
//! Intersecting outward-rounded ray ranges through successive openings also
//! prevents the walk from freely turning around corners between chunks.
//! Unknown chunks (unmeshed, LOD above 0, not resident) are fully open. Coarse
//! meshes can still be hidden behind exact walls; they never act as occluders.
use super::ChunkCache;
use crate::mesh::{CameraFlood, CameraVisibility, ChunkConnectivity, ChunkVisibility, FaceOpenings};
use crate::world::CHUNK_SIZE;
use glam::{IVec3, Mat4, Vec4};
use std::sync::{Arc, OnceLock, Weak};
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;
use crate::mesh::visibility_cone::{RayCone, NORMAL_SLACK as VIEW_NORMAL_SLACK};

/// Above this many chunks in the walk's box the frame skips cave culling.
const MAX_CELLS: usize = 1 << 19;
const MAX_CONES: usize = 1 << 16; // at most 6 MiB of ray ranges
const WALK_BUDGET_DEFAULT_US: u32 = 3000;
const STEPS: [IVec3; 6] = [IVec3::NEG_X, IVec3::X, IVec3::NEG_Y, IVec3::Y, IVec3::NEG_Z, IVec3::Z];

static LAST_CULLED: AtomicUsize = AtomicUsize::new(0);
/// Wall-time budget of one walk in microseconds; live limit for the engine `cull` op.
static WALK_BUDGET_US: AtomicU32 = AtomicU32::new(WALK_BUDGET_DEFAULT_US);
static WALKS: AtomicU64 = AtomicU64::new(0);
static WALKS_TIME_CUT: AtomicU64 = AtomicU64::new(0);
static WALKS_CELL_CUT: AtomicU64 = AtomicU64::new(0);
static CELLS_VISITED_LAST: AtomicU64 = AtomicU64::new(0);
/// How the last walk ended: 0 none yet, 1 complete, 2 time cut, 3 cell or cone cut.
static LAST_WALK_OUTCOME: AtomicU32 = AtomicU32::new(0);

/// Outcome of the most recent walk: "none", "complete", "time_cut" or "cell_cut".
pub fn last_walk_outcome() -> &'static str {
    match LAST_WALK_OUTCOME.load(Ordering::Relaxed) {
        1 => "complete",
        2 => "time_cut",
        3 => "cell_cut",
        _ => "none",
    }
}

/// Sets the walk's time budget, clamped to 500..=16000 us; `None` restores 3000.
pub fn set_walk_budget_micros(micros: Option<u32>) {
    let us = micros.map_or(WALK_BUDGET_DEFAULT_US, |v| v.clamp(500, 16_000));
    WALK_BUDGET_US.store(us, Ordering::Relaxed);
    // Mark the counters so the share after a budget change excludes older walks.
    BUDGET_MARK_WALKS.store(WALKS.load(Ordering::Relaxed), Ordering::Relaxed);
    BUDGET_MARK_TIME_CUT.store(WALKS_TIME_CUT.load(Ordering::Relaxed), Ordering::Relaxed);
}

static BUDGET_MARK_WALKS: AtomicU64 = AtomicU64::new(0);
static BUDGET_MARK_TIME_CUT: AtomicU64 = AtomicU64::new(0);

/// `[walks, cut by time]` since the last `set_walk_budget_micros` call.
pub fn walk_counters_since_budget() -> [u64; 2] {
    let [walks, time_cut, ..] = walk_counters();
    [walks.saturating_sub(BUDGET_MARK_WALKS.load(Ordering::Relaxed)),
        time_cut.saturating_sub(BUDGET_MARK_TIME_CUT.load(Ordering::Relaxed))]
}

pub fn walk_budget_micros() -> u32 {
    WALK_BUDGET_US.load(Ordering::Relaxed)
}

/// `[walks, cut by time, cut by cell or cone limits, cells visited by the last walk]`.
pub fn walk_counters() -> [u64; 4] {
    [WALKS.load(Ordering::Relaxed), WALKS_TIME_CUT.load(Ordering::Relaxed),
        WALKS_CELL_CUT.load(Ordering::Relaxed), CELLS_VISITED_LAST.load(Ordering::Relaxed)]
}

/// Topology rebuilds whose box exceeded `MAX_CELLS`, so cave culling was skipped.
static OVERSIZE_BOXES: AtomicU64 = AtomicU64::new(0);

pub fn oversize_boxes() -> u64 {
    OVERSIZE_BOXES.load(Ordering::Relaxed)
}
static OPEN_REALM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Hell's vertical shelves are open to the sky: on 2026-11-16 the walk spent its
/// whole 3 ms budget and culled ~350 of ~6,100 draws. Skip it there unless
/// `VOXEL_CAVE_CULL_HELL=1` keeps it for A/B runs.
pub fn set_open_realm(open: bool) {
    static KEEP: OnceLock<bool> = OnceLock::new();
    let keep = *KEEP.get_or_init(|| std::env::var("VOXEL_CAVE_CULL_HELL").is_ok_and(|v| v.trim() == "1"));
    OPEN_REALM.store(open && !keep, Ordering::Relaxed);
}

/// On unless `VOXEL_CAVE_CULL=0`. In a half-metre cavern on 2026-11-04 it cut
/// terrain draws 607 to 354 and triangles 17%; surface poses were unchanged.
pub fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("VOXEL_CAVE_CULL").map_or(true, |v| v.trim() != "0"))
}

/// Chunks inside the frustum that the last draw list dropped as occluded.
pub fn last_culled() -> usize {
    LAST_CULLED.load(Ordering::Relaxed)
}

/// Dense chunk box shared by the walk's per-chunk arrays.
#[derive(Clone, Copy)]
pub(super) struct Grid {
    min: IVec3,
    size: IVec3,
}

impl Grid {
    pub(super) fn spanning(min: IVec3, max: IVec3) -> Option<Self> {
        let size = max.as_i64vec3() - min.as_i64vec3() + glam::I64Vec3::ONE;
        let cells = size.x.checked_mul(size.y)?.checked_mul(size.z)?;
        (size.min_element() > 0 && cells as u64 <= MAX_CELLS as u64)
            .then(|| Self { min, size: size.as_ivec3() })
    }
    pub(super) fn cells(self) -> usize {
        (self.size.x * self.size.y * self.size.z) as usize
    }
    pub(super) fn index(self, c: IVec3) -> Option<usize> {
        let l = c - self.min;
        (l.min_element() >= 0 && l.cmplt(self.size).all())
            .then(|| ((l.y * self.size.z + l.z) * self.size.x + l.x) as usize)
    }
    fn coord(self, i: usize) -> IVec3 {
        let i = i as i32;
        let (x, rest) = (i % self.size.x, i / self.size.x);
        self.min + IVec3::new(x, rest / self.size.z, rest % self.size.z)
    }
}

/// Chunks the walk reached; anything outside the grid counts as reached.
#[cfg(test)]
pub(super) struct Reach {
    grid: Grid,
    reached: Vec<bool>,
}

#[derive(Default)]
pub(super) struct Scratch {
    topology: Option<Topology>,
    links: Vec<Option<ChunkConnectivity>>,
    reached: Vec<bool>,
    entered: Vec<u8>,
    view: Vec<u8>,
    queue: Vec<usize>,
    spill_candidates: Vec<usize>,
    spill: Vec<usize>,
    reach_valid: bool,
    reach_declined: bool,
    // Only meshes with spatial openings need the larger entry masks.
    portal_index: Vec<u32>,
    portals: Vec<Arc<ChunkVisibility>>,
    portal_entries: Vec<FaceOpenings>,
    camera_flood: CameraFlood,
    camera_key: Option<(IVec3, usize, bool)>,
    camera_openings: Option<CameraVisibility>,
    camera_has_mask: bool,
    // Keep the identity allocation alive, not the terrain data. A raw pointer
    // alone could be reused after eviction and incorrectly reuse an old mask.
    _camera_source: Weak<super::ResidentChunk>,
    dirty: engine_core::fast_hash::FastSet<IVec3>,
    // Back-off while the walk hides almost nothing (open surface).
    rest_until: Option<Instant>,
    rest_streak: u32,
    parents: Vec<u32>,
    last_trace: Option<Instant>,
    view_normals: Option<[glam::Vec3; 4]>,
    cone_index: Vec<u32>,
    cones: Vec<RayCone>,
}

struct Topology {
    owner: Weak<super::residency::VoxelAllocations>,
    revision: u64,
    camera: IVec3,
    grid: Option<Grid>,
    valid_until: Option<Instant>,
    coverage: crate::render::coverage::ResidentCoverage,
}

#[cfg(test)]
impl Reach {
    pub(super) fn reaches(&self, c: IVec3) -> bool {
        self.grid.index(c).is_none_or(|i| self.reached[i])
    }

    /// `links[i]` is chunk `i`'s connectivity, `None` when unknown.
    pub(super) fn walk(
        grid: Grid,
        links: &[Option<ChunkConnectivity>],
        camera: IVec3,
        in_view: impl Fn(IVec3) -> bool,
    ) -> Option<Self> {
        let mut scratch = Scratch::default();
        scratch.links.extend_from_slice(links);
        scratch.spill_candidates.extend(links.iter().enumerate()
            .filter_map(|(i, link)| link.is_some_and(ChunkConnectivity::spills).then_some(i)));
        scratch.walk(grid, camera, in_view, None)?;
        Some(Self { grid, reached: scratch.reached })
    }
}

impl Scratch {
    fn walk(&mut self, grid: Grid, camera: IVec3, in_view: impl Fn(IVec3) -> bool, deadline: Option<Instant>) -> Option<()> {
        let start = grid.index(camera)?;
        let Self { links, reached, entered, view, queue, spill_candidates, spill,
            portal_index, portals, portal_entries, camera_openings, parents, last_trace,
            camera_key, view_normals, cone_index, cones, .. } = self;
        if links.len() != grid.cells() {
            return None;
        }
        let cells = grid.cells();
        reached.clear();
        reached.resize(cells, false);
        entered.clear();
        entered.resize(cells, 0);
        portal_entries.fill([0; 6]);
        cone_index.clear();
        cone_index.resize(cells, u32::MAX);
        cones.clear();
        cones.push(RayCone::OPEN);
        cone_index[start] = 0;
        let eye_in_chunk = camera_key.map_or(glam::Vec3::splat(CHUNK_SIZE as f32 * 0.5),
            |(voxel, _, _)| (voxel - camera * CHUNK_SIZE).as_vec3() + glam::Vec3::splat(0.5));
        // 0 unknown, 1 inside, 2 outside.
        view.clear();
        view.resize(cells, 0);
        let mut inside = |j: usize| {
            if view[j] == 0 {
                view[j] = if in_view(grid.coord(j)) { 1 } else { 2 };
            }
            view[j] == 1
        };
        queue.clear();
        let trace = trace_enabled();
        if trace {
            parents.clear();
            parents.resize(cells, u32::MAX);
        }
        reached[start] = true;
        queue.push(start);
        WALKS.fetch_add(1, Ordering::Relaxed);
        let mut head = 0;
        // Every step moves one chunk farther from the camera, so FIFO order
        // finishes each Manhattan layer before the next is dequeued and every
        // entry face is known by then.
        while let Some(&i) = queue.get(head) {
            // Fall back to frustum drawing if the cave walk cannot finish in
            // budget. A partial reach mask would hide legitimate terrain.
            if head & 31 == 0 && deadline.is_some_and(|end| Instant::now() >= end) {
                WALKS_TIME_CUT.fetch_add(1, Ordering::Relaxed);
                LAST_WALK_OUTCOME.store(2, Ordering::Relaxed);
                CELLS_VISITED_LAST.store(head as u64, Ordering::Relaxed);
                return None;
            }
            head += 1;
            let c = grid.coord(i);
            let rays = cones[cone_index[i] as usize];
            let openings = if i == start {
                camera_openings.unwrap_or(CameraVisibility::OPEN).openings
            } else if let Some(&slot) = portal_index.get(i).filter(|&&slot| slot != u32::MAX) {
                portals[slot as usize].exits(&portal_entries[slot as usize])
            } else {
                let exits = links[i].map_or(0x3f, |links| links.exits_from(entered[i]));
                std::array::from_fn(|d| if exits & (1 << d) != 0 { u64::MAX } else { 0 })
            };
            for (d, step) in STEPS.iter().enumerate() {
                if openings[d] == 0 {
                    continue;
                }
                let axis = d / 2;
                let toward_camera = if d & 1 == 0 {
                    c[axis] > camera[axis]
                } else {
                    c[axis] < camera[axis]
                };
                if toward_camera {
                    continue;
                }
                let n = c + *step;
                let Some(j) = grid.index(n) else { continue };
                if !inside(j) {
                    continue;
                }
                let rays = if i == start { camera_openings.unwrap_or(CameraVisibility::OPEN).rays[d] } else { rays };
                let incoming = rays.through_face(c - camera, d, openings[d], eye_in_chunk, *view_normals);
                if incoming.empty() { continue; }
                if !reached[j] {
                    // Overflow declines culling for this frame, never truncates
                    // reachable geometry to satisfy a memory or time budget.
                    if cones.len() == MAX_CONES {
                        WALKS_CELL_CUT.fetch_add(1, Ordering::Relaxed);
                        LAST_WALK_OUTCOME.store(3, Ordering::Relaxed);
                        CELLS_VISITED_LAST.store(head as u64, Ordering::Relaxed);
                        return None;
                    }
                    cone_index[j] = cones.len() as u32;
                    cones.push(incoming);
                    reached[j] = true;
                    queue.push(j);
                    if trace { parents[j] = i as u32; }
                } else {
                    cones[cone_index[j] as usize].merge(incoming);
                }
                entered[j] |= 1 << (d ^ 1);
                if let Some(&slot) = portal_index.get(j).filter(|&&slot| slot != u32::MAX) {
                    portal_entries[slot as usize][d ^ 1] |= openings[d];
                }
            }
        }
        LAST_WALK_OUTCOME.store(1, Ordering::Relaxed);
        CELLS_VISITED_LAST.store(head as u64, Ordering::Relaxed);
        if trace && last_trace.is_none_or(|last| last.elapsed().as_secs_f32() >= 1.0) {
            *last_trace = Some(Instant::now());
            // Prefer an upward escape. This is the loaded-box boundary, not
            // proof of reaching the physical surface through a real shaft.
            let end = queue.iter().copied().find(|&i| grid.coord(i).y == grid.min.y + grid.size.y - 1);
            let mut path = Vec::new();
            if let Some(mut i) = end {
                while path.len() < 64 {
                    path.push((grid.coord(i), links[i].is_none()));
                    if parents[i] == u32::MAX { break; }
                    i = parents[i] as usize;
                }
                path.reverse();
            }
            eprintln!("[cave_visibility] camera={camera:?} seed_tiles={:?} reached={}/{} upper_escape={} path_chunk_unknown={path:?}",
                camera_openings.unwrap_or(CameraVisibility::OPEN).openings.map(u64::count_ones), queue.len(), cells, end.is_some());
        }
        // Torches, fittings and models can draw past their own chunk.
        spill.clear();
        spill.extend(spill_candidates.iter().copied()
            .filter(|&i| !reached[i] && inside(i))
            .filter(|&i| {
                let c = grid.coord(i);
                (-1..=1).any(|y| (-1..=1).any(|z| (-1..=1).any(|x| {
                    grid.index(c + IVec3::new(x, y, z)).is_some_and(|j| reached[j])
                })))
            })
        );
        for &i in spill.iter() {
            reached[i] = true;
        }
        Some(())
    }
}

fn trace_enabled() -> bool {
    static TRACE: OnceLock<bool> = OnceLock::new();
    *TRACE.get_or_init(|| std::env::var("VOXEL_CAVE_TRACE").is_ok_and(|v| v == "1"))
}

/// Camera position of a perspective view-projection, `None` for orthographic.
pub(super) fn eye_from(view_proj: Mat4) -> Option<glam::Vec3> {
    let h = view_proj.inverse() * Vec4::Z;
    let eye = h.truncate() / h.w;
    (h.w.abs() > f32::EPSILON && eye.is_finite()).then_some(eye)
}

/// Per-frame cave-culling filter for `build_draw_list`.
pub(super) struct Occlusion<'a> {
    reach: Option<(Grid, &'a [bool])>,
    culled: usize,
}

impl<'a> Occlusion<'a> {
    pub(super) fn new(cache: &ChunkCache, eye: Option<glam::Vec3>, coverage: &crate::render::coverage::ResidentCoverage, side_planes: &[Vec4], scratch: &'a mut Scratch) -> Self {
        // On open ground the walk hid nothing yet re-ran on every mesh upload
        // (2.3-3.4 ms a frame while streaming, 2026-11-18). Drawing without
        // it is always correct, so an unhelpful walk rests before the next try.
        if scratch.rest_until.is_some_and(|until| Instant::now() < until) {
            return Self { reach: None, culled: 0 };
        }
        let reach = eye.filter(|eye| enabled() && !OPEN_REALM.load(Ordering::Relaxed) && eye.is_finite()).and_then(|eye| {
            let camera = (eye / CHUNK_SIZE as f32).floor().as_ivec3();
            let grid = Self::topology(cache, camera, coverage, scratch)?;
            Self::camera_seed(cache, eye.floor().as_ivec3(), camera, scratch);
            let normals: [glam::Vec3; 4] = std::array::from_fn(|i| side_planes[i].truncate());
            if normals.iter().any(|n| !n.is_finite() || n.length_squared() < 0.99) { return None; }
            if scratch.view_normals.is_none_or(|old|
                old.iter().zip(normals).any(|(a, b)| a.distance(b) > VIEW_NORMAL_SLACK)) {
                scratch.view_normals = Some(normals);
                scratch.reach_valid = false;
            }
            if !scratch.reach_valid {
                let normals = scratch.view_normals?;
                let span = (grid.min - camera).abs().max((grid.min + grid.size - camera).abs()).as_vec3()
                    + glam::Vec3::ONE;
                let half_diagonal = CHUNK_SIZE as f32 * 0.5 * 3.0_f32.sqrt();
                let reach = span.length() * CHUNK_SIZE as f32 + half_diagonal;
                let padding = half_diagonal + VIEW_NORMAL_SLACK * reach + 1.0;
                let radius = half_diagonal + 4.5; // same overhang allowance as draw bounds
                // A visible ray stays within the view cone. Anchor at the chunk
                // centre and widen it for ALL eye positions inside that chunk
                // and all rotations accepted by the cache. Never use a far or
                // near plane here: those can cut required intermediate cells.
                scratch.reach_declined = scratch.walk(grid, camera, |coord| {
                    let delta = (coord - camera).as_vec3() * CHUNK_SIZE as f32;
                    normals.iter().all(|n| n.dot(delta) + padding >= -radius)
                }, Some(Instant::now() + std::time::Duration::from_micros(u64::from(walk_budget_micros())))).is_none();
                scratch.reach_valid = true;
            }
            (!scratch.reach_declined).then_some((grid, scratch.reached.as_slice()))
        });
        Self { reach, culled: 0 }
    }

    fn topology(cache: &ChunkCache, camera: IVec3, coverage: &crate::render::coverage::ResidentCoverage, scratch: &mut Scratch) -> Option<Grid> {
        let revision = cache.gpu_mesh_revision;
        let now = Instant::now();
        if let Some(saved) = &scratch.topology
            && saved.revision == revision
            && saved.camera == camera
            && saved.owner.as_ptr() == Arc::as_ptr(&cache.voxel_allocations)
            && saved.valid_until.is_none_or(|end| now < end)
            && scratch.dirty == cache.dirty_meshes
            && saved.coverage == *coverage
        {
            return saved.grid;
        }
        // Include coarse targets without trusting their simplified geometry to
        // close a passage. Keep the original exact-mesh box as a fallback when
        // a distant resident outlier would exceed the bounded scratch budget.
        let (mut min, mut max) = (camera, camera);
        let (mut exact_min, mut exact_max) = (camera, camera);
        let mut valid_until: Option<Instant> = None;
        for &started in cache.arriving_columns.values() {
            let end = started + crate::render::LOD_TRANSITION_TIME;
            if now < end { valid_until = Some(valid_until.map_or(end, |old| old.min(end))); }
        }
        for (&coord, mesh) in &cache.gpu_meshes {
            min = min.min(coord);
            max = max.max(coord);
            if mesh.lod == 0 {
                exact_min = exact_min.min(coord);
                exact_max = exact_max.max(coord);
                if let Some((_, started, _)) = mesh.outgoing_lod {
                    let end = started + crate::render::LOD_TRANSITION_TIME;
                    if now < end {
                        valid_until = Some(valid_until.map_or(end, |old| old.min(end)));
                    }
                }
            }
        }
        // One open border cell also covers geometry spilling outside the
        // resident bounds, without turning spill visibility into a flood.
        let grid = Grid::spanning(min - IVec3::ONE, max + IVec3::ONE)
            .or_else(|| Grid::spanning(exact_min - IVec3::ONE, exact_max + IVec3::ONE));
        // Cache both an accepted grid and a box that exceeded the cell limit.
        scratch.reach_valid = false;
        if scratch.topology.as_ref().is_none_or(|saved|
            saved.owner.as_ptr() != Arc::as_ptr(&cache.voxel_allocations)) {
            scratch.camera_key = None;
        }
        scratch.dirty.clone_from(&cache.dirty_meshes);
        scratch.topology = Some(Topology {
            owner: Arc::downgrade(&cache.voxel_allocations),
            revision,
            camera,
            grid,
            valid_until,
            coverage: *coverage,
        });
        scratch.portals.clear();
        if grid.is_none() {
            OVERSIZE_BOXES.fetch_add(1, Ordering::Relaxed);
        }
        let grid = grid?;
        scratch.links.clear();
        scratch.links.resize(grid.cells(), None);
        scratch.spill_candidates.clear();
        scratch.portal_index.clear();
        scratch.portal_index.resize(grid.cells(), u32::MAX);
        scratch.portal_entries.clear();
        for (&coord, mesh) in &cache.gpu_meshes {
            if let Some(i) = grid.index(coord) {
                // A fading-in exact wall still contains the outgoing mesh's
                // openings. It may close the walk only after the fade ends.
                let fading = mesh.outgoing_lod.is_some_and(|(_, started, _)|
                    now < started + crate::render::LOD_TRANSITION_TIME);
                let arriving = cache.arriving_columns.get(&(coord.x, coord.z))
                    .is_some_and(|&start| now < start + crate::render::LOD_TRANSITION_TIME);
                let visibility = if mesh.lod == 0 && !fading && !arriving
                    && !cache.dirty_meshes.contains(&coord)
                    && cache.published_coords.contains(&coord)
                    && coverage.contains_column(coord.x, coord.z) {
                    mesh.connectivity.as_ref()
                } else { None };
                let links = visibility.map(|data| data.links);
                scratch.links[i] = links;
                if let Some(data) = visibility.filter(|data| data.has_openings()) {
                    scratch.portal_index[i] = scratch.portals.len() as u32;
                    scratch.portals.push(Arc::clone(data));
                    scratch.portal_entries.push([0; 6]);
                }
                // Coarse/unknown geometry has no trustworthy spill metadata.
                // Keep a one-chunk halo around reached space for its overhangs.
                if links.is_none_or(ChunkConnectivity::spills) {
                    scratch.spill_candidates.push(i);
                }
            }
        }
        Some(grid)
    }

    fn camera_seed(cache: &ChunkCache, voxel: IVec3, camera: IVec3, scratch: &mut Scratch) {
        let now = Instant::now();
        let mesh = cache.gpu_meshes.get(&camera);
        let trusted = mesh.is_some_and(|mesh| mesh.lod == 0
            && !cache.dirty_meshes.contains(&camera)
            && cache.published_coords.contains(&camera)
            && !mesh.outgoing_lod.is_some_and(|(_, start, _)| now < start + crate::render::LOD_TRANSITION_TIME))
            && !cache.arriving_columns.get(&(camera.x, camera.z))
                .is_some_and(|&start| now < start + crate::render::LOD_TRANSITION_TIME)
            && scratch.topology.as_ref().is_some_and(|saved| saved.coverage.contains_column(camera.x, camera.z));
        let source = trusted.then(|| cache.observation_source(camera)).flatten();
        let identity = mesh.map_or(0, |mesh| mesh.observation_source.as_ptr() as usize);
        let key = (voxel, identity, trusted);
        if scratch.camera_key.is_none_or(|(old, _, _)| old != voxel) {
            scratch.reach_valid = false;
        }
        if scratch.camera_key == Some(key) && (source.is_none() || scratch.camera_has_mask) {
            return;
        }
        let matching_mask = scratch.camera_has_mask
            && scratch.camera_key.is_some_and(|(_, old_identity, _)| old_identity == identity);
        let local = voxel - camera * CHUNK_SIZE;
        let (openings, has_mask) = if let Some(chunk) = source {
            let openings = chunk.with_dense(|chunk| scratch.camera_flood.openings(chunk, local, !matching_mask));
            (openings, scratch.camera_flood.has_mask())
        } else if trusted && matching_mask {
            // The 4 KiB mask still describes this installed mesh after its CPU
            // voxel source is evicted. Moving within it needs no terrain reload.
            (scratch.camera_flood.cached_openings(local), true)
        } else { (None, false) };
        if openings != scratch.camera_openings { scratch.reach_valid = false; }
        scratch.camera_key = Some(key);
        scratch.camera_openings = openings;
        scratch.camera_has_mask = has_mask;
        scratch._camera_source = mesh.map(|mesh| mesh.observation_source.clone()).unwrap_or_default();
    }

    /// Whether exact walls hide a frustum-visible chunk, at any detail level.
    pub(super) fn hides(&mut self, coord: IVec3) -> bool {
        let hidden = self.reach.is_some_and(|(grid, reached)| {
            grid.index(coord).is_some_and(|i| !reached[i])
        });
        self.culled += usize::from(hidden);
        hidden
    }

    /// `hides` without counting, for chunks the frustum already rejected.
    pub(super) fn peek(&self, coord: IVec3) -> bool {
        self.reach.is_some_and(|(grid, reached)| grid.index(coord).is_some_and(|i| !reached[i]))
    }

    /// Records the count and reports whether the walk paid for itself: it
    /// hid at least one in 32 of the chunks that passed the frustum. `None`
    /// when no walk ran. Pass the result to `Scratch::settle`.
    pub(super) fn publish(&self, kept: usize) -> Option<bool> {
        LAST_CULLED.store(self.culled, Ordering::Relaxed);
        self.reach.map(|_| self.culled * 32 >= kept + self.culled)
    }
}

impl Scratch {
    /// An unhelpful walk rests 0.5 s, then 1 s, then 2 s; a helpful one (a
    /// cave) runs every frame again. Tests keep the walk on every call.
    pub(super) fn settle(&mut self, helpful: Option<bool>) {
        match helpful {
            Some(true) => { self.rest_streak = 0; self.rest_until = None; }
            Some(false) if !cfg!(test) => {
                self.rest_streak = (self.rest_streak + 1).min(3);
                self.rest_until = Some(Instant::now()
                    + std::time::Duration::from_millis(250 << self.rest_streak));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
#[path = "occlusion_tests.rs"]
mod tests;
