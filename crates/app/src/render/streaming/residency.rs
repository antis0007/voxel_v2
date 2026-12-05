//! Explicit budgets for regenerable world data. Worker-held voxel allocations
//! remain charged after cache eviction. Edited world data is never evicted here.
use crate::mesh::GeneratedChunk;
use crate::world::{BlockId, CHUNK_SIZE};
use engine_voxel::PackedBlocks;
use std::cell::RefCell;
use std::sync::{Arc, OnceLock};
use std::sync::atomic::{AtomicI8, AtomicUsize, Ordering};

const MIB: usize = 1024 * 1024;
const WEATHER_COLUMNS: usize = (CHUNK_SIZE * CHUNK_SIZE) as usize;
const WEATHER_ROOF_BYTES: usize = WEATHER_COLUMNS * std::mem::size_of::<AtomicI8>();
const UNKNOWN_ROOF: i8 = -2;
static CPU_MIB: AtomicUsize = AtomicUsize::new(256);
// Leave bounded room for an incoming mesh while its old buffers remain drawable.
pub(super) const GPU_STREAMING_RESERVE: usize = 16 * MIB;

pub fn world_residency_budgets_mib() -> (usize, usize) {
    (
        CPU_MIB.load(Ordering::Relaxed),
        super::gpu_budget::effective_mib(),
    )
}

pub fn set_world_residency_budgets_mib(cpu: usize, gpu: usize) {
    CPU_MIB.store(cpu.clamp(32, 2048), Ordering::Relaxed);
    super::gpu_budget::set_limit_mib(gpu);
}

/// Share of the mesh limit (percent, 0..=25) freed below budget when eviction
/// runs. 0 keeps the old path: evict exactly down to the limit.
static MESH_EVICT_HEADROOM_PCT: AtomicUsize = AtomicUsize::new(0);
static MESH_EVICTIONS: AtomicUsize = AtomicUsize::new(0);
static MESH_RETURNS: AtomicUsize = AtomicUsize::new(0);
/// Evicted meshes whose chunk centre was within `NEAR_EVICT_M` of the centre chunk's centre.
static MESH_NEAR_EVICTED: AtomicUsize = AtomicUsize::new(0);
const NEAR_EVICT_M: f32 = 64.0;
/// Dev switch (default off): with "1", eviction takes every farther candidate before any near one.
const NEAR_GUARD_SWITCH: &str = "VOXEL_MESH_EVICT_NEAR_GUARD";
/// Meshes evicted within 64 m (chunk centre) since the last counter reset.
pub fn mesh_near_evicted() -> usize { MESH_NEAR_EVICTED.load(Ordering::Relaxed) }
/// Eviction passes the near guard reordered since the last counter reset.
static MESH_NEAR_GUARD_PASSES: AtomicUsize = AtomicUsize::new(0);
/// True when `VOXEL_MESH_EVICT_NEAR_GUARD=1` (far victims first).
pub fn mesh_near_guard_on() -> bool {
    match MESH_NEAR_GUARD_OVERRIDE.load(Ordering::Relaxed) {
        0 => false,
        1 => true,
        _ => crate::dev_switches::is(NEAR_GUARD_SWITCH, "1"),
    }
}
/// Session override from `tune mesh_near_guard`: -1 follows the switch (default), 0 off, 1 on.
static MESH_NEAR_GUARD_OVERRIDE: AtomicI8 = AtomicI8::new(-1);
/// Sets the session override; `None` returns to the dev switch.
pub fn set_mesh_near_guard(on: Option<bool>) {
    MESH_NEAR_GUARD_OVERRIDE.store(on.map_or(-1, i8::from), Ordering::Relaxed);
}
pub fn mesh_near_guard_passes() -> usize { MESH_NEAR_GUARD_PASSES.load(Ordering::Relaxed) }
/// Near meshes the guard kept that rank order would have evicted (same eviction count).
static MESH_NEAR_SPARED: AtomicUsize = AtomicUsize::new(0);
pub fn mesh_near_spared() -> usize { MESH_NEAR_SPARED.load(Ordering::Relaxed) }
/// Chunk-centre distance from the centre chunk is under `NEAR_EVICT_M`, scaled by voxel size.
pub(super) fn chunk_centre_near(center: glam::IVec3, coord: glam::IVec3, voxel_m: f32) -> bool {
    (coord - center).as_vec3().length() * CHUNK_SIZE as f32 * voxel_m < NEAR_EVICT_M
}
/// Near-guard order: stable, so rank order holds within the far and near groups.
fn order_far_first<R>(victims: &mut [(R, glam::IVec3)], center: glam::IVec3, voxel_m: f32) {
    victims.sort_by_key(|(_, coord)| chunk_centre_near(center, *coord, voxel_m));
}
/// Fixed-input check of the guard order (runs without chunks): rank order puts a
/// near chunk first; the guard must put both far chunks ahead of it, in rank order.
pub fn mesh_near_guard_check() -> serde_json::Value {
    let near = glam::IVec3::new(1, 0, 0);
    let (far_a, far_b) = (glam::IVec3::new(8, 0, 0), glam::IVec3::new(0, 0, 9));
    let mut victims = [(3u32, near), (2, far_a), (1, far_b)];
    let near_first_before = chunk_centre_near(glam::IVec3::ZERO, victims[0].1, 1.0);
    order_far_first(&mut victims, glam::IVec3::ZERO, 1.0);
    let far_first_after = victims.map(|v| v.1) == [far_a, far_b, near];
    // A 0.125 m voxel shrinks the 8-chunk distance to 32 m, so it counts as near.
    let scaled_near = chunk_centre_near(glam::IVec3::ZERO, far_a, 0.125);
    serde_json::json!({"near_first_before":near_first_before,"far_first_after":far_first_after,"scaled_near":scaled_near})
}
/// Residency passes (one per `sync_residency_budget`), the clock for returns.
static RESIDENCY_PASSES: AtomicUsize = AtomicUsize::new(0);
/// A re-mesh within this many passes of its eviction counts as a return.
const RETURN_WINDOW: usize = 600;
const RETURN_RING: usize = 256;
struct ReturnRing { entries: [([i32; 3], usize, bool); RETURN_RING], next: usize }
static EVICTED_RING: std::sync::Mutex<ReturnRing> =
    std::sync::Mutex::new(ReturnRing { entries: [([0; 3], 0, false); RETURN_RING], next: 0 });

pub fn mesh_evict_headroom_pct() -> usize { MESH_EVICT_HEADROOM_PCT.load(Ordering::Relaxed) }
pub fn set_mesh_evict_headroom_pct(pct: usize) { MESH_EVICT_HEADROOM_PCT.store(pct.min(25), Ordering::Relaxed); }
/// (evictions, returns) from `evict_meshes_over_budget` since start.
pub fn mesh_eviction_counters() -> (usize, usize) {
    (MESH_EVICTIONS.load(Ordering::Relaxed), MESH_RETURNS.load(Ordering::Relaxed))
}

/// Residency pass at the last counter reset.
static MESH_COUNTERS_RESET_AT: AtomicUsize = AtomicUsize::new(0);
/// Residency passes since the last counter reset; divides returns into a rate.
pub fn mesh_evict_passes() -> usize {
    RESIDENCY_PASSES.load(Ordering::Relaxed).saturating_sub(MESH_COUNTERS_RESET_AT.load(Ordering::Relaxed))
}
/// Zeroes eviction/return counters and forgets the ring, so runs at different
/// headroom settings can be compared from a clean start.
pub fn reset_mesh_eviction_counters() {
    MESH_EVICTIONS.store(0, Ordering::Relaxed);
    MESH_RETURNS.store(0, Ordering::Relaxed);
    MESH_NEAR_EVICTED.store(0, Ordering::Relaxed);
    MESH_NEAR_GUARD_PASSES.store(0, Ordering::Relaxed);
    MESH_NEAR_SPARED.store(0, Ordering::Relaxed);
    MESH_COUNTERS_RESET_AT.store(RESIDENCY_PASSES.load(Ordering::Relaxed), Ordering::Relaxed);
    if let Ok(mut ring) = EVICTED_RING.lock() {
        ring.entries = [([0; 3], 0, false); RETURN_RING];
        ring.next = 0;
    }
}

fn note_mesh_evicted(coord: glam::IVec3) {
    MESH_EVICTIONS.fetch_add(1, Ordering::Relaxed);
    let now = RESIDENCY_PASSES.load(Ordering::Relaxed);
    if let Ok(mut ring) = EVICTED_RING.lock() {
        let slot = ring.next % RETURN_RING;
        ring.entries[slot] = (coord.to_array(), now, true);
        ring.next = (slot + 1) % RETURN_RING;
    }
}

/// Called when a mesh is installed; counts a return if the coord was evicted
/// within `RETURN_WINDOW` passes. Skips the lock until any eviction happened.
pub(super) fn note_mesh_installed(coord: glam::IVec3) {
    if MESH_EVICTIONS.load(Ordering::Relaxed) == 0 { return; }
    let now = RESIDENCY_PASSES.load(Ordering::Relaxed);
    let key = coord.to_array();
    if let Ok(mut ring) = EVICTED_RING.lock() {
        let hit = ring.entries.iter_mut()
            .find(|(k, at, live)| *live && *k == key && now.saturating_sub(*at) <= RETURN_WINDOW);
        if let Some(entry) = hit {
            entry.2 = false;
            MESH_RETURNS.fetch_add(1, Ordering::Relaxed);
        }
    }
}

pub(super) fn limits() -> (usize, usize) {
    let (cpu, gpu) = world_residency_budgets_mib();
    (cpu * MIB, gpu * MIB)
}

/// Mesh arena pages: the GPU mesh limit plus the LOD cache, with a quarter
/// extra for fragmentation. Pages are kept once made, so this caps VRAM.
pub(super) fn arena_budget(gpu_limit: usize) -> usize {
    (gpu_limit + super::lod_cache::cache_limit_bytes()) / 4 * 5
}

#[derive(Default)]
pub(super) struct VoxelAllocations(pub AtomicUsize);

/// Admitted mesh sources are stored palette-packed by default.
/// `VOXEL_PACKED_SOURCES=0` keeps every source dense. Read once.
fn packed_sources() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("VOXEL_PACKED_SOURCES").is_ok_and(|v| v != "0") || std::env::var("VOXEL_PACKED_SOURCES").is_err())
}

const PADDED: i32 = crate::mesh::PADDED_CHUNK_SIZE;
const PADDED_CELLS: usize = (PADDED * PADDED * PADDED) as usize;

thread_local! {
    // One dense chunk per thread lent to bulk readers of packed sources. Its
    // block array is kept at 34^3; `None` while lent, so a nested call allocates.
    static SCRATCH: RefCell<Option<GeneratedChunk>> = const { RefCell::new(None) };
}

/// Dropped only when the cache AND every worker release the source allocation.
pub struct ResidentChunk {
    /// Metadata always; `blocks` is empty while `packed` holds them.
    data: GeneratedChunk,
    packed: Option<PackedBlocks>,
    allocations: Arc<VoxelAllocations>,
    bytes: usize,
    /// Torch cells, scanned on first light query and dropped on any mutable access.
    torches: OnceLock<Vec<(IVec3, BlockId)>>,
    weather_roofs: OnceLock<Box<[AtomicI8]>>,
    /// Streamer updates since the last edit; read by the opt-in quiet re-pack.
    quiet: std::sync::atomic::AtomicU16,
}

impl ResidentChunk {
    /// True while blocks are held palette-packed.
    pub(super) fn is_packed(&self) -> bool { self.packed.is_some() }

    /// Counts one quiet streamer update; returns the saturated count.
    pub(super) fn tick_quiet(&self) -> u16 {
        let next = self.quiet.load(Ordering::Relaxed).saturating_add(1);
        self.quiet.store(next, Ordering::Relaxed);
        next
    }

    /// True when `repacked` would succeed: dense, full size, packing on.
    /// The streamer filters on this so unpackable sources never hold a slot.
    pub(super) fn can_repack(&self) -> bool {
        self.packed.is_none() && packed_sources() && self.data.blocks.len() == PADDED_CELLS
    }

    /// Packed copy of a dense source with identical blocks and metadata, or
    /// `None` when packing is off, the source is already packed or not full size.
    /// Charged to the same ledger; the dense original releases its charge on drop.
    pub(super) fn repacked(&self) -> Option<Self> {
        if !self.can_repack() {
            return None;
        }
        let packed = PackedBlocks::pack(&self.data.blocks);
        let mut data = GeneratedChunk::new(self.data.chunk, Vec::new());
        copy_metadata(&mut data, &self.data);
        Some(Self::stored(data, Some(packed), &self.allocations))
    }
    pub(super) fn reaccount(&mut self, allocations: &Arc<VoxelAllocations>) {
        let bytes = self.bytes + self.weather_roof_bytes();
        self.allocations.0.fetch_sub(bytes, Ordering::Relaxed);
        allocations.0.fetch_add(bytes, Ordering::Relaxed);
        self.allocations = Arc::clone(allocations);
    }
    /// Source outside any cache, charged to its own ledger.
    #[cfg(test)]
    pub(crate) fn detached(data: GeneratedChunk) -> Self {
        Self::new(data, &Arc::new(VoxelAllocations::default()))
    }

    /// Dense source; the edit and test paths use this.
    pub(super) fn new(data: GeneratedChunk, allocations: &Arc<VoxelAllocations>) -> Self {
        Self::stored(data, None, allocations)
    }

    fn stored(data: GeneratedChunk, packed: Option<PackedBlocks>, allocations: &Arc<VoxelAllocations>) -> Self {
        let bytes = data.allocation_bytes() + packed.as_ref().map_or(0, PackedBlocks::allocation_bytes);
        allocations.0.fetch_add(bytes, Ordering::Relaxed);
        Self {
            data,
            packed,
            allocations: Arc::clone(allocations),
            bytes,
            torches: OnceLock::new(),
            weather_roofs: OnceLock::new(),
            quiet: std::sync::atomic::AtomicU16::new(0),
        }
    }

    /// Chooses storage before the source gets its `Arc`: published meshes hold
    /// a `Weak` to it, so it can never be repacked in place afterwards.
    /// Returns the data, its packed blocks if any, and the bytes it will charge.
    fn pack_for_admission(mut data: GeneratedChunk) -> (GeneratedChunk, Option<PackedBlocks>, usize) {
        let packed = (packed_sources() && data.blocks.len() == PADDED_CELLS).then(|| {
            let packed = PackedBlocks::pack(&data.blocks);
            data.blocks = Vec::new();
            packed
        });
        // Column arrays may carry spare capacity from generation; trim before charging.
        data.sky_ceiling.shrink_to_fit();
        data.bed_height.shrink_to_fit();
        data.bed_frac.shrink_to_fit();
        data.trees.shrink_to_fit();
        data.surface_frame.shrink_to_fit();
        let bytes = data.allocation_bytes() + packed.as_ref().map_or(0, PackedBlocks::allocation_bytes);
        (data, packed, bytes)
    }

    /// Chunk metadata (coord, scale, water maps, roofs, trees). `blocks` is
    /// EMPTY when the source is packed: read blocks through `get_world` or
    /// `with_dense` instead.
    pub(crate) fn meta_without_blocks(&self) -> &GeneratedChunk {
        &self.data
    }

    /// Block at a world cell, Air outside the padded volume. O(1) either way.
    #[inline]
    pub(crate) fn get_world(&self, p: IVec3) -> BlockId {
        let Some(packed) = &self.packed else { return self.data.get_world(p) };
        let local = p - self.data.origin();
        if local.min_element() < 0 || local.max_element() >= PADDED {
            return BlockId::Air;
        }
        packed.get(((local.y * PADDED + local.z) * PADDED + local.x) as usize).unwrap_or(BlockId::Air)
    }

    /// Block at a padded index `(y*34+z)*34+x`. Caller keeps it in range.
    #[inline]
    pub(crate) fn block_at_index(&self, index: usize) -> BlockId {
        match &self.packed {
            None => self.data.blocks[index],
            Some(packed) => packed.get(index).unwrap_or(BlockId::Air),
        }
    }

    pub(crate) fn voxel_meters(&self) -> f32 {
        self.data.voxel_meters
    }

    /// Lends the whole chunk with dense blocks. A packed source is unpacked
    /// into this thread's scratch chunk, so call it once per bulk pass.
    pub(crate) fn with_dense<R>(&self, f: impl FnOnce(&GeneratedChunk) -> R) -> R {
        let Some(packed) = &self.packed else { return f(&self.data) };
        let mut scratch = SCRATCH.with(|cell| cell.borrow_mut().take())
            .unwrap_or_else(|| GeneratedChunk::new(self.data.chunk, Vec::with_capacity(PADDED_CELLS)));
        copy_metadata(&mut scratch, &self.data);
        packed.unpack_into(&mut scratch.blocks);
        let out = f(&scratch);
        // Keep the 34^3 array; drop water maps a big lake left behind.
        scratch.water_levels.shrink_to(1024);
        scratch.water_deficit.shrink_to(1024);
        scratch.water_motion = Default::default();
        SCRATCH.with(|cell| *cell.borrow_mut() = Some(scratch));
        out
    }

    /// True when every padded cell is `block`; packed sources answer from the palette.
    pub(crate) fn is_all(&self, block: BlockId) -> bool {
        match &self.packed {
            None => self.data.blocks.len() == PADDED_CELLS && self.data.blocks.iter().all(|&b| b == block),
            Some(PackedBlocks::Uniform { block: only, len }) => *only == block && *len == PADDED_CELLS,
            Some(PackedBlocks::Indexed { .. }) => false,
            Some(PackedBlocks::Dense(blocks)) => blocks.iter().all(|&b| b == block),
        }
    }

    /// True when any padded cell matches; packed sources answer from the palette.
    pub(crate) fn contains_any(&self, hit: impl Fn(BlockId) -> bool) -> bool {
        match &self.packed {
            None => self.data.blocks.iter().any(|&b| hit(b)),
            Some(PackedBlocks::Uniform { block, .. }) => hit(*block),
            Some(PackedBlocks::Indexed { palette, .. }) => palette.iter().any(|&b| hit(b)),
            Some(PackedBlocks::Dense(blocks)) => blocks.iter().any(|&b| hit(b)),
        }
    }

    /// Mutable chunk with dense blocks. A packed source is unpacked here and
    /// stays dense; derived caches are dropped and the charge is refreshed.
    pub(super) fn edit(&mut self) -> &mut GeneratedChunk {
        *self.quiet.get_mut() = 0;
        if let Some(packed) = self.packed.take() {
            packed.unpack_into(&mut self.data.blocks);
            self.refresh_allocation_size();
        }
        self.torches.take();
        if self.weather_roofs.take().is_some() {
            self.allocations.0.fetch_sub(WEATHER_ROOF_BYTES, Ordering::Relaxed);
        }
        &mut self.data
    }

    /// Bytes this source charges to the budget.
    pub(super) fn allocation_bytes(&self) -> usize {
        self.bytes
    }

    fn append_torch_cells(&self, out: &mut Vec<(IVec3, BlockId)>) {
        out.extend_from_slice(self.torches.get_or_init(|| {
            // Most packed sources hold no light block at all: skip the unpack.
            if self.packed.is_some() && !self.contains_any(BlockId::is_light_source) {
                return Vec::new();
            }
            self.with_dense(GeneratedChunk::torch_cells)
        }));
    }

    fn weather_roof_bytes(&self) -> usize {
        self.weather_roofs.get().map_or(0, |_| WEATHER_ROOF_BYTES)
    }

    /// Highest solid or liquid cell in this column, or one below the chunk.
    pub(crate) fn weather_roof(&self, p: IVec3) -> i32 {
        let roofs = self.weather_roofs.get_or_init(|| {
            let roofs = (0..WEATHER_COLUMNS).map(|_| AtomicI8::new(UNKNOWN_ROOF)).collect();
            self.allocations.0.fetch_add(WEATHER_ROOF_BYTES, Ordering::Relaxed);
            roofs
        });
        let index = (p.z.rem_euclid(CHUNK_SIZE) * CHUNK_SIZE + p.x.rem_euclid(CHUNK_SIZE)) as usize;
        let bottom = self.data.chunk.y * CHUNK_SIZE;
        let mut roof = roofs[index].load(Ordering::Relaxed);
        if roof == UNKNOWN_ROOF {
            roof = (0..CHUNK_SIZE)
                .rev()
                .find(|&y| {
                    let block = self.get_world(IVec3::new(p.x, bottom + y, p.z));
                    block.is_solid() || matches!(block, BlockId::Water | BlockId::Lava)
                })
                .map_or(-1, |y| y as i8);
            roofs[index].store(roof, Ordering::Relaxed);
        }
        bottom + i32::from(roof)
    }

    pub(super) fn refresh_allocation_size(&mut self) {
        let bytes = self.data.allocation_bytes() + self.packed.as_ref().map_or(0, PackedBlocks::allocation_bytes);
        if bytes >= self.bytes {
            self.allocations
                .0
                .fetch_add(bytes - self.bytes, Ordering::Relaxed);
        } else {
            self.allocations
                .0
                .fetch_sub(self.bytes - bytes, Ordering::Relaxed);
        }
        self.bytes = bytes;
    }
}

// A player edit may copy a worker-held immutable source within the source
// budget. Each copy owns its own allocation charge and releases it on drop.
impl Clone for ResidentChunk {
    fn clone(&self) -> Self { Self::stored(self.data.clone(), self.packed.clone(), &self.allocations) }
}

/// Copies every field but `blocks`, reusing `out`'s allocations. The full
/// destructure makes a new `GeneratedChunk` field a compile error here.
fn copy_metadata(out: &mut GeneratedChunk, from: &GeneratedChunk) {
    let GeneratedChunk {
        voxel_meters, generator_version, material_config, flora_config, manyfold_shell,
        water_levels, water_deficit, water_motion, chunk, blocks: _, sky_ceiling,
        bed_height, bed_frac, trees, surface_frame,
    } = from;
    out.voxel_meters = *voxel_meters;
    out.generator_version = *generator_version;
    out.material_config = *material_config;
    out.flora_config = *flora_config;
    out.manyfold_shell = *manyfold_shell;
    out.water_levels.clone_from(water_levels);
    out.water_deficit.clone_from(water_deficit);
    out.water_motion.clone_from(water_motion);
    out.chunk = *chunk;
    out.sky_ceiling.clone_from(sky_ceiling);
    out.bed_height.clone_from(bed_height);
    out.bed_frac.clone_from(bed_frac);
    out.trees.clone_from(trees);
    out.surface_frame.clone_from(surface_frame);
}

impl Drop for ResidentChunk {
    fn drop(&mut self) {
        // Free the actual array before making its budget available again.
        drop(self.packed.take());
        drop(std::mem::take(&mut self.data.blocks));
        drop(std::mem::take(&mut self.data.water_levels));
        drop(std::mem::take(&mut self.data.water_deficit));
        drop(std::mem::take(&mut self.data.water_motion));
        self.allocations.0.fetch_sub(self.bytes + self.weather_roof_bytes(), Ordering::Relaxed);
    }
}

use super::{ChunkCache, ChunkKey};
use glam::IVec3;

const MAX_COVER_RADIUS: i32 = 8;
const COVER_RANKS: usize = (MAX_COVER_RADIUS * MAX_COVER_RADIUS + 1) as usize;

// The scheduling and repair loops share one view of reclaimable GPU memory.
#[derive(Default)]
pub(super) struct RequestBudget {
    pending_growth: Option<usize>,
    fading_lods: Option<usize>,
    cover: Option<[usize; COVER_RANKS]>,
}

impl ChunkCache {
    /// Torch cells of every resident source within `chunk_radius` chunks of `center`.
    pub(crate) fn append_torch_cells_within(
        &self, center: IVec3, chunk_radius: i32,
        include_chunk: impl Fn(IVec3) -> bool, out: &mut Vec<(IVec3, BlockId)>,
    ) {
        for (coord, source) in &self.cpu_chunks {
            if (*coord - center).abs().max_element() <= chunk_radius && include_chunk(*coord) {
                source.append_torch_cells(out);
            }
        }
    }

    pub(super) fn mesh_limit(&self) -> usize {
        // Keep bounded growth room for nearby edited meshes. Ordinary
        // streaming must not consume the last bytes then protect every
        // displayed column from eviction, permanently blocking replacement.
        let reserve=(self.residency_limits.1/8).max(GPU_STREAMING_RESERVE).min(64*MIB);
        self.residency_limits.1.saturating_sub(reserve)
    }

    fn replacement_limit(&self,coord:IVec3)->usize {
        if (coord-self.center_chunk).abs().max_element()<=1 && self.gpu_meshes.contains_key(&coord) {
            self.residency_limits.1.saturating_sub(GPU_STREAMING_RESERVE)
        } else {self.mesh_limit()}
    }

    pub(super) fn trim_lod_budget(&mut self) {
        if self.frozen {
            return;
        }
        let pending = self.pending_gpu.bytes();
        self.lod_meshes.trim_inactive_to(self.mesh_limit().saturating_sub(self.gpu_bytes).saturating_sub(pending));
        // The existing streaming reserve can carry live fades. Never exceed
        // the actual device allowance, including validated pending uploads.
        self.lod_meshes.trim_to(self.residency_limits.1.saturating_sub(self.gpu_bytes).saturating_sub(pending));
    }

    // Total ordering prevents equal-distance chunks from evicting each other.
    pub(super) fn residency_rank(&self, coord: IVec3) -> (i32, i64, i64, i32, i32, i32) {
        let d = (coord - self.center_chunk).as_i64vec3();
        (
            (d.abs().max_element() > 1) as i32,
            d.x * d.x + d.z * d.z,
            // A deep floor must not outrank the camera's floor/roof merely
            // because its absolute Y is smaller. Keep coordinate ties total.
            d.y.abs(),
            coord.y,
            coord.z,
            coord.x,
        )
    }

    pub(super) fn source_limit(&self) -> usize {
        self.residency_limits
            .0
            .saturating_sub(super::terrain::reservation_bytes())
    }

    pub(super) fn cpu_bytes(&self) -> usize {
        self.voxel_allocations.0.load(Ordering::Relaxed)
    }

    /// Sources are regenerable meshing inputs, so a published column keeps
    /// its GPU meshes, never its sources: at view 28 the published sources
    /// alone exceed the budget, and protecting them left nothing to evict,
    /// so admission failed and the last ring regenerated forever.
    fn trim_sources_to(&mut self, limit: usize) {
        if self.frozen || self.cpu_bytes() <= limit {
            return;
        }
        let mut victims: Vec<_> = self
            .cpu_chunks
            .iter()
            .filter(|(q, source)| Arc::strong_count(source) == 1
                && !self.horizon_pin_coords.contains(*q)
                && !self.edit_proxies.contains(q)
                && !self.quality_proxies.coords.contains(*q))
            .map(|(&coord, _)| (self.residency_rank(coord), coord))
            .collect();
        victims.sort_unstable_by(|a, b| b.0.cmp(&a.0));
        for (_, coord) in victims {
            if self.cpu_bytes() <= limit {
                break;
            }
            self.cpu_chunks.remove(&coord);
            self.cpu_evictions += 1;
        }
    }

    pub(super) fn admit_source(&mut self, coord: IVec3, data: GeneratedChunk) -> bool {
        // Packing runs here, on the frame thread, inside the collect loop's
        // per-frame count and time bound (CHUNK_GENERATION_COLLECT_BUDGET).
        let (data, packed, bytes) = ResidentChunk::pack_for_admission(data);
        // This cache is a current meshing source, not a published GPU snapshot.
        // A rejected regenerated source must not leave an older cache entry
        // which enqueue_missing could stamp with the current revision.
        self.cpu_chunks.remove(&coord);
        if self.frozen && self.cpu_bytes().saturating_add(bytes) > self.source_limit() {
            // Deferred, not evicted for: the caller regenerates it after thaw.
            return false;
        }
        if self.cpu_bytes().saturating_add(bytes) > self.source_limit() {
            // Evict a batch to a low-water mark: sorting once avoids repeatedly
            // scanning the whole cache per source, or quadratic slider changes.
            self.trim_sources_to((self.source_limit() * 7 / 8).saturating_sub(bytes));
        }
        if self.cpu_bytes().saturating_add(bytes) > self.source_limit() {
            return false;
        }
        self.cpu_chunks.insert(
            coord,
            Arc::new(ResidentChunk::stored(data, packed, &self.voxel_allocations)),
        );
        true
    }

    pub(super) fn reserve_pending_gpu(&mut self,key:ChunkKey,bytes:usize) -> Option<super::PendingGpuLease> {
        if self.pending_gpu.contains(&key.coord) {return None;}
        if !self.admit_mesh(key,bytes) {return None;}
        let reservation=self.pending_gpu.reserve(key.coord,bytes);
        if reservation.is_none(){self.budget_deferred.insert(key,bytes);}
        reservation
    }
    /// Reservation already includes this destination; do not charge it twice.
    pub(super) fn pending_publication_fits(&self,key:ChunkKey,bytes:usize) -> bool {
        let all=self.gpu_bytes.saturating_add(self.lod_meshes.bytes()).saturating_add(self.pending_gpu.bytes());
        let own_growth=bytes.saturating_sub(self.gpu_meshes.get(&key.coord).map_or(0,|m|m.bytes));
        let post=self.gpu_bytes.saturating_sub(self.gpu_meshes.get(&key.coord).map_or(0,|m|m.bytes))
            .saturating_add(bytes).saturating_add(self.pending_gpu.projected_growth(self).saturating_sub(own_growth));
        all<=self.residency_limits.1 && post<=self.replacement_limit(key.coord) && self.quality_mesh_fits(key,bytes,true)
            && self.supplemental_gpu_bytes().saturating_sub(
                if self.horizon_pin_coords.contains(&key.coord)||self.edit_proxies.contains(&key.coord) {
                    self.gpu_meshes.get(&key.coord).map_or(0,|m|m.bytes)
                } else {0}).saturating_add(self.pending_gpu.supplemental_bytes(self))<=super::edit_proxies::BYTE_LIMIT
    }

    fn is_near_surface_request(&self, key: ChunkKey) -> bool {
        let settings = super::render_distance_settings();
        let radius = if self.residency_limits.1 <= 512 << 20 {
            settings.view_distance_chunks.min(MAX_COVER_RADIUS)
        } else {
            settings.lod_start_chunks.clamp(2, MAX_COVER_RADIUS)
        };
        let delta = (key.coord - self.center_chunk).as_i64vec3();
        delta.x * delta.x + delta.z * delta.z <= i64::from(radius).pow(2)
            && !self.gpu_meshes.contains_key(&key.coord)
            && self.ordinary_source_interested(key.coord)
    }

    /// A saturated cache may consist entirely of published columns. Retire a
    /// complete, distant column so new near terrain can publish. Removing the
    /// whole bundle also lets the horizon cover its footprint again.
    fn distant_cover(&self) -> impl Iterator<Item = ((i32, i32), i64, usize)> + '_ {
        self.published_columns.iter().filter_map(move |(&column, members)| {
            let dx = i64::from(column.0) - i64::from(self.center_chunk.x);
            let dz = i64::from(column.1) - i64::from(self.center_chunk.z);
            if dx.abs().max(dz.abs()) <= 2 || members.iter().any(|q| {
                self.horizon_pin_coords.contains(q) || self.edit_proxies.contains(q)
                    || self.quality_proxies.coords.contains(q) || self.pending_gpu.contains(q)
            }) {
                return None;
            }
            let bytes = members.iter().filter_map(|q| self.gpu_meshes.get(q)).map(|mesh| mesh.bytes).sum();
            (bytes > 0).then_some((column, dx * dx + dz * dz, bytes))
        })
    }

    fn retire_distant_cover(&mut self, key: ChunkKey, deficit: usize) -> bool {
        if !self.is_near_surface_request(key) { return false; }
        let rank = self.residency_rank(key.coord).1;
        let mut candidates: Vec<_> = self.distant_cover()
            .filter(|&(_, distance, _)| distance > rank)
            .collect();
        if candidates.iter().map(|&(_, _, bytes)| bytes).sum::<usize>() < deficit {
            return false;
        }
        // Prefer keeping the leading strip, but never pin it: on small budgets
        // that can strand all capacity ahead of the camera and starve its room.
        candidates.sort_unstable_by_key(|&(column, distance, _)| (
            self.near_stream_path(IVec3::new(column.0, self.center_chunk.y, column.1)),
            std::cmp::Reverse((distance, column)),
        ));
        let mut freed = 0;
        for (column, _, bytes) in candidates {
            let Some(members) = self.published_columns.remove(&column) else {
                continue;
            };
            self.arriving_columns.remove(&column);
            for coord in members {
                self.published_coords.remove(&coord);
                if let Some(mesh) = self.gpu_meshes.remove(&coord) {
                    self.gpu_bytes = self.gpu_bytes.saturating_sub(mesh.bytes);
                    self.budget_deferred.insert(ChunkKey { coord, lod: mesh.lod }, mesh.bytes);
                    self.gpu_evictions += 1;
                }
            }
            freed += bytes;
            if freed >= deficit { break; }
        }
        self.publication_dirty = true;
        self.mark_mesh_set_changed();
        true
    }

    pub(super) fn admit_mesh(&mut self, key: ChunkKey, bytes: usize) -> bool {
        if !self.quality_mesh_fits(key,bytes,false) {
            self.budget_deferred.insert(key,bytes);return false;
        }
        let replaced = self.gpu_meshes.get(&key.coord).map_or(0, |mesh| mesh.bytes);
        let pending=self.pending_gpu.bytes();
        let pending_growth=self.pending_gpu.projected_growth(self);
        if self.horizon_pin_coords.contains(&key.coord) || self.edit_proxies.contains(&key.coord) {
            let pinned=self.supplemental_gpu_bytes();
            if pinned.saturating_sub(replaced).saturating_add(self.pending_gpu.supplemental_bytes(self)).saturating_add(bytes)>super::edit_proxies::BYTE_LIMIT {
                self.budget_deferred.insert(key,bytes); return false;
            }
        }
        let limit = self.replacement_limit(key.coord);
        // Never remove the displayed mesh before upload succeeds. Reject before
        // evicting anything if even the replacement overlap cannot fit.
        if bytes.saturating_add(replaced).saturating_add(pending) > self.residency_limits.1 {
            self.budget_deferred.insert(key, bytes);
            return false;
        }
        let needed = self
            .gpu_bytes
            .saturating_sub(replaced)
            .saturating_add(bytes).saturating_add(pending_growth);
        if needed > limit && self.frozen {
            self.budget_deferred.insert(key, bytes);
            return false;
        }
        if needed > limit {
            let rank = self.residency_rank(key.coord);
            let mut victims: Vec<_> = self
                .gpu_meshes
                .iter()
                .filter(|(coord, mesh)| {
                    **coord != key.coord && mesh.bytes > 0
                        && !self.horizon_pin_coords.contains(*coord)
                        && !self.published_coords.contains(*coord)
                        && !self.edit_proxies.contains(coord)
                        && !self.pending_gpu.contains(coord)
                })
                .filter_map(|(&coord, mesh)| {
                    let candidate_rank = self.residency_rank(coord);
                    (candidate_rank > rank).then_some((candidate_rank, coord, mesh.bytes))
                })
                .collect();
            // Reject before evicting anything if the candidate still cannot fit.
            let deficit = needed.saturating_sub(limit).saturating_sub(victims.iter().map(|v| v.2).sum());
            if deficit > 0 && !self.retire_distant_cover(key, deficit) {
                self.budget_deferred.insert(key, bytes);
                return false;
            }
            victims.sort_unstable_by(|a, b| b.0.cmp(&a.0));
            for (_, coord, size) in victims {
                if self
                    .gpu_bytes
                    .saturating_sub(replaced)
                    .saturating_add(bytes).saturating_add(pending_growth)
                    <= limit
                {
                    break;
                }
                let Some(old) = self.gpu_meshes.remove(&coord) else {
                    continue;
                };
                self.budget_deferred.insert(
                    ChunkKey {
                        coord,
                        lod: old.lod,
                    },
                    size,
                );
                self.gpu_bytes = self.gpu_bytes.saturating_sub(size);
                self.gpu_evictions += 1;
                self.mark_mesh_set_changed();
            }
        }
        // Keep the previous mesh through failed/retried GPU uploads.
        self.lod_meshes
            .trim_inactive_to(limit.saturating_sub(self.gpu_bytes).saturating_sub(pending).saturating_sub(bytes));
        if self.gpu_bytes.saturating_add(self.lod_meshes.bytes()).saturating_add(pending).saturating_add(bytes) > self.residency_limits.1 {
            self.budget_deferred.insert(key, bytes);
            return false;
        }
        self.budget_deferred.remove(&key);
        true
    }

    pub(super) fn sync_residency_budget(&mut self) {
        let limits = limits();
        if self.residency_limits.1 != limits.1 {
            self.budget_deferred.clear();
        }
        // Keep rejected mesh sizes across movement. Admission ranks them
        // against the current center, so newly near terrain can still retry.
        let old_lod = self.terrain_lod_settings();
        if self.residency_limits.1 != limits.1 {
            // A fixed 64 MiB coarse cache hit 7% when flying on a 5.8 GiB
            // budget. Keep it a thirty-second of the mesh budget (64..=512 MiB).
            super::lod_cache::set_cache_limit_mib((limits.1 / MIB / 32).max(64));
            self.arena.set_budget(arena_budget(limits.1));
        }
        self.residency_limits = limits;
        let new_lod = self.terrain_lod_settings();
        if old_lod.lod_start_chunks != new_lod.lod_start_chunks || old_lod.lod_levels != new_lod.lod_levels {
            self.publication_dirty = true;
            self.refresh_published_columns();
        }
        self.trim_lod_budget();
        RESIDENCY_PASSES.fetch_add(1, Ordering::Relaxed);
        self.evict_meshes_over_budget();
        self.trim_sources_to(self.source_limit());
    }

    pub(super) fn evict_meshes_over_budget(&mut self) {
        if self.frozen {
            return;
        }
        let pending_growth = self.pending_gpu.projected_growth(self);
        if self.gpu_bytes.saturating_add(pending_growth) > self.mesh_limit() {
            // Requested membership may grow while the old column is still
            // published. Resource pressure must not silently unpublish it.
            let mut victims: Vec<_> = self.gpu_meshes.iter()
                .filter(|(q, mesh)| mesh.bytes > 0 && !self.horizon_pin_coords.contains(*q) && !self.published_coords.contains(*q) && !self.edit_proxies.contains(q) && !self.pending_gpu.contains(q))
                .map(|(&coord, _)| (self.residency_rank(coord), coord))
                .collect();
            victims.sort_unstable_by(|a, b| b.0.cmp(&a.0));
            let voxel_m = self.world_sample_config().map_or(1.0, |cfg| cfg.voxel_meters());
            let center = self.center_chunk;
            // Rank-order near flags, kept only with the guard on, to count spared near meshes.
            let rank_near: Vec<bool> = if mesh_near_guard_on() {
                let flags = victims.iter().map(|(_, c)| chunk_centre_near(center, *c, voxel_m)).collect();
                order_far_first(&mut victims, center, voxel_m);
                MESH_NEAR_GUARD_PASSES.fetch_add(1, Ordering::Relaxed);
                flags
            } else { Vec::new() };
            let (mut taken, mut near_taken) = (0usize, 0usize);
            // Headroom 0 targets the limit itself (old path).
            let limit = self.mesh_limit();
            let target = limit.saturating_sub(limit / 100 * mesh_evict_headroom_pct());
            for (_, coord) in victims {
                if self.gpu_bytes.saturating_add(pending_growth) <= target {
                    break;
                }
                let Some(mesh) = self.gpu_meshes.remove(&coord) else {
                    continue;
                };
                note_mesh_evicted(coord);
                taken += 1;
                if chunk_centre_near(center, coord, voxel_m) {
                    MESH_NEAR_EVICTED.fetch_add(1, Ordering::Relaxed);
                    near_taken += 1;
                }
                self.gpu_bytes = self.gpu_bytes.saturating_sub(mesh.bytes);
                self.budget_deferred.insert(
                    ChunkKey {
                        coord,
                        lod: mesh.lod,
                    },
                    mesh.bytes,
                );
                self.gpu_evictions += 1;
                self.mark_mesh_set_changed();
            }
            // Near meshes rank order would have taken for the same count, minus those still taken.
            let rank_near_taken = rank_near.iter().take(taken).filter(|n| **n).count();
            MESH_NEAR_SPARED.fetch_add(rank_near_taken.saturating_sub(near_taken), Ordering::Relaxed);
        }
    }

    pub(super) fn budget_allows_request(&self, key: ChunkKey, scan: &mut RequestBudget) -> bool {
        let Some(&bytes) = self.budget_deferred.get(&key) else { return true; };
        let replaced = self.gpu_meshes.get(&key.coord).map_or(0, |mesh| mesh.bytes);
        let pending = self.pending_gpu.bytes();
        if bytes > super::super::upload_staging::BYTE_LIMIT
            || bytes.saturating_add(replaced).saturating_add(pending) > self.residency_limits.1
        {
            return false;
        }
        let growth = *scan.pending_growth.get_or_insert_with(|| self.pending_gpu.projected_growth(self));
        let projected = self.gpu_bytes.saturating_sub(replaced).saturating_add(bytes).saturating_add(growth);
        let deficit = projected.saturating_sub(self.replacement_limit(key.coord));
        if deficit == 0 {
            // Inactive meshes are reclaimable, but live fades are not. Avoid
            // regenerating a rejected candidate every frame while a fade ends.
            let fading = *scan.fading_lods.get_or_insert_with(|| self.lod_meshes.fading_bytes());
            return self.gpu_bytes.saturating_add(pending).saturating_add(bytes).saturating_add(fading) <= self.residency_limits.1;
        }
        if !self.is_near_surface_request(key) { return false; }

        let cover = scan.cover.get_or_insert_with(|| {
            // Bucket each
            // column by the largest request rank that can reclaim it.
            let mut bytes_by_rank = [0usize; COVER_RANKS];
            for (_, distance, bytes) in self.distant_cover() {
                bytes_by_rank[(distance - 1).min(COVER_RANKS as i64 - 1) as usize] += bytes;
            }
            for rank in (0..COVER_RANKS - 1).rev() {
                bytes_by_rank[rank] += bytes_by_rank[rank + 1];
            }
            bytes_by_rank
        });
        deficit <= cover[self.residency_rank(key.coord).1 as usize]
    }
}

#[cfg(test)]
mod source_trim_tests {
    use super::*;
    use crate::render::streaming::{ChunkCache, ChunkKey};
    use crate::world::{BlockId, CHUNK_SIZE};
    use glam::IVec3;

    fn source(coord: IVec3) -> GeneratedChunk {
        let padded = (CHUNK_SIZE + 2) as usize;
        GeneratedChunk::new(coord, vec![BlockId::Stone; padded * padded * padded])
    }

    #[test]
    fn published_source_is_evicted_for_a_new_source_under_pressure() {
        let mut cache = ChunkCache::new(IVec3::ZERO);
        let bytes = source(IVec3::ZERO).allocation_bytes();
        // Room for one source and a half, so the second admission must evict.
        cache.residency_limits.0 = super::super::terrain::reservation_bytes() + bytes + bytes / 2;
        let far = IVec3::new(6, 0, 0);
        let near = IVec3::new(2, 0, 0);
        cache.visible = vec![ChunkKey { coord: far, lod: 0 }, ChunkKey { coord: near, lod: 0 }];
        cache.rebuild_visible_sets();
        assert!(cache.admit_source(far, source(far)));
        cache.published_coords.insert(far);
        assert!(cache.admit_source(near, source(near)), "a published source must be evictable");
        assert_eq!(cache.cpu_evictions, 1);
        assert!(!cache.cpu_chunks.contains_key(&far));
        assert!(cache.cpu_chunks.contains_key(&near));
    }

    #[test]
    fn pinned_source_is_kept_under_pressure() {
        let mut cache = ChunkCache::new(IVec3::ZERO);
        let bytes = source(IVec3::ZERO).allocation_bytes();
        cache.residency_limits.0 = super::super::terrain::reservation_bytes() + bytes + bytes / 2;
        let pinned = IVec3::new(6, 0, 0);
        cache.visible = vec![ChunkKey { coord: pinned, lod: 0 }];
        cache.rebuild_visible_sets();
        assert!(cache.admit_source(pinned, source(pinned)));
        cache.horizon_pin_coords.insert(pinned);
        assert!(!cache.admit_source(IVec3::new(2, 0, 0), source(IVec3::new(2, 0, 0))));
        assert!(cache.cpu_chunks.contains_key(&pinned));
    }
}
