mod boundary;
mod connected;
mod connectivity;
pub use connectivity::{CameraFlood, ChunkConnectivity, ChunkVisibility, FaceOpenings};
pub(crate) use connectivity::CameraVisibility;
pub(crate) mod visibility_cone;
mod memory;
pub mod models;
pub use memory::{MeshPlan, PLANNING_BYTES, encode_water};
pub use memory::{MeshMemorySnapshot, mesh_memory_snapshot, built_mesh_memory,built_mesh_micros, built_mesh_quantiles, scratch_pool_enabled, scratch_pool_memory, scratch_pool_shrinks, reset_built_mesh_counters, set_scratch_pool_override};
#[allow(unused_imports)]
pub use memory::{set_shrink_slack_override, shrink_slack_count, shrink_slack_enabled, shrink_slack_reclaimed_bytes};
pub use memory::{far_foliage_refills, far_foliage_skipped, far_foliage_split, far_foliage_threshold_m, note_far_foliage_refills, take_far_foliage_due};
pub use memory::far_canopy_thinning_state;
pub use memory::foliage_scratch_counts;
pub use memory::byte_spread;
#[allow(unused_imports)]
pub use memory::{compact_ground_detail_enabled, ground_detail_plan_bytes};
pub use memory::{FAR_COARSE_SEAM_CHUNKS, far_coarse_seams_skipped_counts, skip_far_coarse_seams};
pub use memory::{FAR_COARSE_LOD_BIAS_M, far_coarse_lod_bias_ab, far_coarse_lod_bias_ab_from,far_coarse_lod_bias_counts, far_coarse_lod_bias_enabled, far_coarse_lod_bias_per_chunk, far_water_skirts_ab, far_water_skirts_skipped_counts, set_far_coarse_lod_bias_override};
pub use memory::{FAR_GROUND_DETAIL_SKIP_M, far_ground_detail_plan_micros, far_ground_detail_saved_estimate, far_ground_detail_skipped_chunks, set_skip_far_ground_detail_override, skip_far_ground_detail_enabled};
pub use memory::{FAR_CROWN_SURFACE_M, far_crown_sheds, far_crown_thinned_counts, far_crown_tier_ab, far_crown_tier_micros, far_crown_tier_split, far_crown_tier_vertices, note_far_crown_sheds,
    take_far_crown_shed, thin_far_crown_surface_enabled};
pub use memory::{
    ground_detail_distance_lod_counts, ground_detail_distance_lod_enabled, ground_detail_distance_lod_full_chunks,
    ground_detail_distance_lod_refills, ground_detail_distance_lod_unbuilt, set_ground_detail_distance_lod_override, take_distance_lod_due,
    ground_detail_distance_lod_sheds, note_distance_lod_sheds, take_distance_lod_shed,
    ground_detail_distance_lod_tier_bytes,
};
pub use memory::{detail_range_refills, detail_range_sheds, detail_range_skips, note_detail_range_refills, note_detail_range_sheds, take_detail_range_due, take_detail_range_shed};
pub(crate) mod canopy;
mod crown_surface;
mod turf_relief;
pub use turf_relief::relief_vertices as turf_relief_vertices;
/// Whether grass tops get turf relief now (env `VOXEL_TURF_RELIEF` wins over the saved level).
pub fn turf_relief_on() -> bool {
    turf_relief::enabled()
}
mod leaf_sprays;
mod ground_detail;
pub use ground_detail::{SurfaceCapture, surface_capture};
pub use ground_detail::{GroundDetail, ground_detail, set_ground_detail, take_ground_detail_change, set_mesh_listed_torches, mesh_listed_torches, set_near_ground_detail_m, near_ground_detail_m, set_viewer_chunk, near_detail_vertices, near_detail_by_level, near_detail_micros_by_level, ground_detail_forced, reset_near_detail_counters, request_ground_detail_rebuild};
pub mod mining;
pub mod smooth_terrain;
pub use smooth_terrain::{
    enabled as smooth_terrain_enabled,
    set_enabled as set_smooth_terrain_enabled,
    take_changed as take_smooth_terrain_change,
};
mod solid;
pub(crate) mod packed_quad;
mod hedron;
pub(crate) mod torch_flame;
mod torch_body;
mod fire;
pub(crate) mod palm_fronds;
pub mod water_motion;
pub(crate) mod prop_palette;
mod macro_normal;
use glam::{IVec3, Vec3};

use crate::world::{BlockId, CHUNK_SIZE};

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex3 {
    pub pos: [f32; 3],
    pub color: [f32; 3],
    pub normal: [f32; 3],
    pub surface: [f32; 4],
    pub ao_strength: f32,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct LineVertex {
    pub pos: [f32; 3],
    pub color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct UiVertex {
    pub pos: [f32; 2],
    pub color: [f32; 3],
}

pub struct ChunkMesh {
    pub vertices: Vec<Vertex3>,
    pub indices: Vec<u32>,
}

pub const CHUNK_PAD: i32 = 1;
pub use engine_core::PADDED_CHUNK_SIZE;
#[cfg(test)]
mod coarse_seams;
#[cfg(test)]
mod terrain_contract;
/// Vertical inset (in voxel units) keeping free water surfaces recessed below
/// the top edge of surrounding bank and shoreline blocks.
pub const WATER_SURFACE_INSET: f32 = 0.135;
pub const LAVA_SURFACE_INSET: f32 = 0.08;
pub const ACID_SURFACE_INSET: f32 = 0.10;

pub(crate) fn free_water_height(fill: f32) -> f32 {
    fill.clamp(0.0, 1.0) * (1.0 - WATER_SURFACE_INSET)
}
/// `ao_strength` marking a water wall vertex that sits on the free surface. The
/// shader rides such vertices on the same waves as the top face. Water lighting
/// clamps ao to [0, 1], so the value is invisible to shading.
pub const WATER_SURFACE_RIM_AO: f32 = 1.5;

impl ChunkMesh {
    pub fn empty() -> Self {
        Self {
            vertices: Vec::new(),
            indices: Vec::new(),
        }
    }
}

/// Cubic chunk plus an exact one-voxel halo shared by every mesh LOD.
#[derive(Clone)]
pub struct GeneratedChunk {
    pub voxel_meters: f32,
    /// World generator that built this chunk. Torch meshes read it for local up.
    pub generator_version: u32,
    /// Material identity is independent of the surface-flora generator gate.
    pub(crate) material_config: Option<engine_voxel::WorldSampleConfig>,
    pub(crate) flora_config: Option<engine_voxel::WorldSampleConfig>,
    /// Pin this chunk's stair vertices onto the shell cylinder.
    pub manyfold_shell: bool,
    pub water_levels: crate::fast_hash::FastMap<IVec3, u8>,
    pub water_deficit: crate::fast_hash::FastMap<IVec3, u64>,
    /// Fills the last mesh showed for cells patched since; drives the surface
    /// animation between simulation steps. Empty for freshly built sources.
    pub water_motion: water_motion::WaterMotion,
    pub chunk: IVec3,
    pub blocks: Vec<BlockId>,
    /// Highest opaque cell per padded column; generated terrain supplies roofs
    /// above this chunk too. Lighting metadata, never collision geometry.
    pub sky_ceiling: Vec<i32>,
    /// Terrain surface height per padded column from the generator, kept even
    /// when it lies below this chunk. Water that runs off the bottom of the
    /// chunk uses it to finish its depth, so neighbouring chunks of one ocean
    /// agree with each other and with the horizon mesh. Empty when unknown.
    pub bed_height: Vec<i32>,
    /// Generator 30+: the true seabed height above or below `bed_height`, in
    /// voxels (-0.5..=0.5), for padded columns that hold water. Whole-voxel beds
    /// make a gentle shelf step in one colour ring per voxel; adding this keeps
    /// the water depth continuous. Empty for older generators and dry chunks.
    pub bed_frac: Vec<f32>,
    /// Generated trees whose crowns can reach this chunk's columns. Ground
    /// cover reads root zones and canopy shade from it. Empty when unknown.
    pub trees: Vec<TreeFootprint>,
    /// Smoothed slope lattice from the generator (`engine_worldgen::surface_frame`).
    /// The mesher packs it into natural terrain normals. Empty when unknown.
    pub surface_frame: Vec<u16>,
}

/// Trunk base and crown extent of one generated tree, in metres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TreeFootprint {
    pub x: f32,
    pub z: f32,
    pub base_y: f32,
    pub reach: f32,
    pub crown_low: f32,
    pub top: f32,
    pub rainforest: bool,
    pub canopy: engine_worldgen::TreeCanopy,
}

impl GeneratedChunk {
    /// Conservative allocation estimate including hash buckets and control bytes.
    pub fn allocation_bytes(&self) -> usize {
        self.blocks.capacity() * std::mem::size_of::<BlockId>()
            + self.sky_ceiling.capacity() * std::mem::size_of::<i32>()
            + self.bed_height.capacity() * std::mem::size_of::<i32>()
            + self.bed_frac.capacity() * std::mem::size_of::<f32>()
            + self.trees.capacity() * std::mem::size_of::<TreeFootprint>()
            + self.surface_frame.capacity() * std::mem::size_of::<u16>()
            + self.water_levels.capacity() * (std::mem::size_of::<(IVec3, u8)>() + 1) * 2
            + self.water_deficit.capacity() * (std::mem::size_of::<(IVec3, u64)>() + 1) * 2
            + self.water_motion.allocation_bytes()
    }

    pub fn new(chunk: IVec3, blocks: Vec<BlockId>) -> Self {
        Self {
            voxel_meters: 1.0,
            generator_version: 0,
            material_config: None,
            flora_config: None,
            manyfold_shell: false,
            chunk,
            blocks,
            sky_ceiling: Vec::new(),
            bed_height: Vec::new(),
            bed_frac: Vec::new(),
            trees: Vec::new(),
            surface_frame: Vec::new(),
            water_levels: Default::default(),
            water_deficit: Default::default(),
            water_motion: Default::default(),
        }
    }

    pub fn origin(&self) -> IVec3 {
        self.chunk * CHUNK_SIZE - IVec3::splat(CHUNK_PAD)
    }

    pub fn water_fill(&self, p: IVec3) -> f32 {
        let coarse = f32::from(self.water_levels.get(&p).copied().unwrap_or(8)) * 0.125;
        let Some(&deficit) = self.water_deficit.get(&p) else { return coarse };
        let volume = f64::from(self.voxel_meters).powi(3) * 1_000_000_000.0;
        (f64::from(coarse) - deficit as f64 / volume) as f32
    }

    /// Torch blocks in this chunk's own cells. The halo belongs to the neighbour,
    /// which reports those cells itself.
    pub fn torch_cells(&self) -> Vec<(IVec3, BlockId)> {
        let origin = self.origin();
        let mut out = Vec::new();
        for y in CHUNK_PAD..CHUNK_PAD + CHUNK_SIZE {
            for z in CHUNK_PAD..CHUNK_PAD + CHUNK_SIZE {
                for x in CHUNK_PAD..CHUNK_PAD + CHUNK_SIZE {
                    let block = self.blocks[Self::local_index(x, y, z)];
                    if block.is_light_source() {
                        out.push((origin + IVec3::new(x, y, z), block));
                    }
                }
            }
        }
        out
    }

    fn local_index(x: i32, y: i32, z: i32) -> usize {
        ((y * PADDED_CHUNK_SIZE + z) * PADDED_CHUNK_SIZE + x) as usize
    }

    pub fn get_world(&self, p: IVec3) -> BlockId {
        self.get_padded(p - self.origin())
    }

    #[inline]
    fn get_padded(&self, local: IVec3) -> BlockId {
        if local.min_element() < 0 || local.max_element() >= PADDED_CHUNK_SIZE {
            return BlockId::Air;
        }
        self.blocks[Self::local_index(local.x, local.y, local.z)]
    }

    pub fn set_world(&mut self, p: IVec3, block: BlockId) {
        let local = p - self.origin();
        if local.min_element() >= 0 && local.max_element() < PADDED_CHUNK_SIZE {
            self.blocks[Self::local_index(local.x, local.y, local.z)] = block;
            if !self.sky_ceiling.is_empty() {
                let column = (local.z * PADDED_CHUNK_SIZE + local.x) as usize;
                if Self::sky_occluder(block) {
                    self.sky_ceiling[column] = self.sky_ceiling[column].max(p.y);
                } else if self.sky_ceiling[column] == p.y {
                    self.sky_ceiling[column] = self.local_roof(local.x, local.z);
                }
            }
        }
    }

    pub fn local_roof(&self, x: i32, z: i32) -> i32 {
        let base = Self::local_index(x, 0, z);
        let plane = (PADDED_CHUNK_SIZE * PADDED_CHUNK_SIZE) as usize;
        let bottom = self.origin().y;
        (0..PADDED_CHUNK_SIZE)
            .rev()
            .find(|&y| Self::sky_occluder(self.blocks[base + y as usize * plane]))
            .map_or(bottom - 1, |y| bottom + y)
    }

    fn sky_occluder(block: BlockId) -> bool {
        block.is_opaque() && !block.is_leaf_cutout()
    }

    pub fn sky_visibility(&self, pos: Vec3, normal: Vec3) -> f32 {
        if self.sky_ceiling.is_empty() {
            return 1.0;
        }
        let air = pos + normal * 0.55;
        // Columns describe cell centres. Reconstruct visibility at the shared
        // vertex, rather than selecting one side of a roof edge with floor().
        // Average transmitted light, not roof heights (which invents a roof).
        let local = air - self.origin().as_vec3() - Vec3::new(0.5, 0.0, 0.5);
        let cell = local.floor().as_ivec3();
        let fraction = local - local.floor();
        let sample = |dx: i32, dz: i32| {
            let x = (cell.x + dx).clamp(0, PADDED_CHUNK_SIZE - 1);
            let z = (cell.z + dz).clamp(0, PADDED_CHUNK_SIZE - 1);
            let roof = self.sky_ceiling[(z * PADDED_CHUNK_SIZE + x) as usize] as f32;
            let cover_m = ((roof + 0.5 - air.y) * self.voxel_meters).max(0.0);
            if cover_m == 0.0 {
                1.0
            } else {
                (-(cover_m * 0.48)).exp().max(0.006)
            }
        };
        let low = sample(0, 0) * (1.0 - fraction.x) + sample(1, 0) * fraction.x;
        let high = sample(0, 1) * (1.0 - fraction.x) + sample(1, 1) * fraction.x;
        low * (1.0 - fraction.z) + high * fraction.z
    }

    /// Depth in metres of a water column that is still wet at the chunk's bottom
    /// row, `cells` voxels deep so far, finished down to the generated seabed.
    /// `None` when the bed is unknown or inside this chunk (a cave or lake that
    /// continues below), where the caller keeps its conservative floor.
    fn depth_below_chunk(&self, p: IVec3, cells: f32) -> Option<f32> {
        let local = p - self.origin();
        let in_column = (0..PADDED_CHUNK_SIZE).contains(&local.x)
            && (0..PADDED_CHUNK_SIZE).contains(&local.z);
        let bed = *self
            .bed_height
            .get((local.z * PADDED_CHUNK_SIZE + local.x) as usize)
            .filter(|_| in_column)?;
        // `p.y` is the first row below the chunk; the bed block is at `bed`.
        (bed < p.y).then(|| {
            ((cells + (p.y - bed) as f32) * self.voxel_meters - self.bed_correction(p, None))
                .max(0.02 * self.voxel_meters)
        })
    }

    /// Metres to take off a depth that ends on the generated bed, so the bed sits
    /// at its true fractional height. Zero when the column was edited (the bed row
    /// no longer matches the generated one) or carries no fraction.
    fn bed_correction(&self, p: IVec3, bed_row: Option<i32>) -> f32 {
        let local = p - self.origin();
        if self.bed_frac.is_empty()
            || !(0..PADDED_CHUNK_SIZE).contains(&local.x)
            || !(0..PADDED_CHUNK_SIZE).contains(&local.z)
        {
            return 0.0;
        }
        let i = (local.z * PADDED_CHUNK_SIZE + local.x) as usize;
        match (self.bed_height.get(i), self.bed_frac.get(i)) {
            (Some(&bed), Some(&frac)) if bed_row.is_none_or(|row| row == bed) => {
                frac * self.voxel_meters
            }
            _ => 0.0,
        }
    }

    #[cfg(test)]
    pub fn water_optics(&self, pos: Vec3, normal: Vec3) -> (f32, [f32; 3]) {
        let (depth, color, _) = self.water_surface_optics(pos, normal);
        (depth, color)
    }

    fn water_surface_optics(&self, pos: Vec3, normal: Vec3) -> (f32, [f32; 3], u8) {
        // A centimetre probe falls through thin films into their substrate.
        let inside = pos - normal * 0.00001;
        let mut depth = 0.0;
        let mut water_samples = 0;
        let mut solid_shore_samples = 0;
        let mut bed_color = Vec3::ZERO;
        let mut bed_rise = glam::Vec2::ZERO;
        let floor_y = self.origin().y;
        // Sample all 4 cells around a shared vertex corner. Adjacent banks
        // contribute bed colour while depth comes only from actual water.
        for dx in [-0.125, 0.125] {
            for dz in [-0.125, 0.125] {
                let mut p = (inside + Vec3::new(dx, 0.0, dz)).floor().as_ivec3();
                let top_block = self.get_world(p);
                if top_block != BlockId::Water {
                    if top_block.is_opaque() {
                        solid_shore_samples += 1;
                        bed_color += Vec3::from_array(top_block.color(p));
                    }
                    continue;
                }
                // Match the rendered body: water with water above fills this
                // cell even when simulation retains a fractional volume.
                let mut cells = if self.get_world(p + IVec3::Y) == BlockId::Water {
                    1.0
                } else {
                    self.water_fill(p)
                };
                p.y -= 1;
                while p.y >= floor_y && self.get_world(p) == BlockId::Water {
                    cells += 1.0;
                    p.y -= 1;
                }
                let meters = cells * self.voxel_meters;
                let bed = self.get_world(p);
                // Reuse the existing depth walk. Unknown beds beneath this
                // source halo are deep enough that their tint is attenuated.
                let bed = if bed.is_opaque() { bed } else { BlockId::Sand };
                bed_color += Vec3::from_array(bed.color(p));
                let column_depth = if p.y < floor_y {
                    self.depth_below_chunk(p, cells).unwrap_or_else(|| meters.max(10.0))
                } else {
                    (meters - self.bed_correction(p, Some(p.y))).max(0.001 * self.voxel_meters)
                };
                depth += column_depth;
                bed_rise -= glam::Vec2::new(dx, dz) * column_depth;
                water_samples += 1;
            }
        }
        if water_samples == 0 {
            (10.0, BlockId::Sand.color(inside.floor().as_ivec3()), 0)
        } else {
            let total = (water_samples + solid_shore_samples) as f32;
            // Banks contribute substrate colour, never imaginary water depth.
            let mut avg_depth = depth / water_samples as f32;
            if solid_shore_samples > 0 {
                let shore_cap = (0.12 + 0.11 * water_samples as f32) * self.voxel_meters;
                avg_depth = avg_depth.min(shore_cap);
            }
            // Air beside an exposed water wall is not a shallow bed. Clamping
            // incomplete corners to 18 cm erased the real column depth even
            // on two-metre flow steps, tinting their whole side like the bed.
            let shore_direction = if avg_depth > 1.5 || bed_rise.abs().max_element() < 0.01 {
                0
            } else if bed_rise.x.abs() >= bed_rise.y.abs() {
                if bed_rise.x > 0.0 { 1 } else { 2 }
            } else if bed_rise.y > 0.0 {
                3
            } else {
                4
            };
            (avg_depth, (bed_color / total).to_array(), shore_direction)
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct FaceMaterial {
    block: BlockId,
    color_bits: [u32; 3],
    water_depth_bucket: u8,
    capped_turf: bool,
    gas_links: u8,
    /// Connected-texture family override; `None` keeps the material's family.
    face_family: Option<u8>,
}

pub(crate) const GAS_LINK_DIRECTIONS: [IVec3; 6] =
    [IVec3::NEG_X, IVec3::NEG_Y, IVec3::NEG_Z, IVec3::X, IVec3::Y, IVec3::Z];

fn visible_gas(block: BlockId) -> bool {
    matches!(block, BlockId::Steam | BlockId::Smoke)
}

impl FaceMaterial {
    fn crystal_tint(mut self, chunk: &GeneratedChunk, p: IVec3) -> Self {
        if self.block == BlockId::Crystal
            && let Some(cfg) = chunk.material_config.as_ref()
            && let Some(tint) = crate::world::adventure::hedrons::voxel_tint(cfg, p)
        {
            self.color_bits = tint.map(f32::to_bits);
        }
        self
    }

    fn from_block(block: BlockId, world_pos: IVec3) -> Self {
        Self::from_block_with_water_bucket(block, world_pos, 0)
    }

    fn from_block_with_water_bucket(
        block: BlockId,
        world_pos: IVec3,
        water_depth_bucket: u8,
    ) -> Self {
        // Keep base albedo identical across LODs. Period-two voxel tint used to
        // split every near face and then disappear abruptly in distant meshes.
        // World-space shader detail supplies the fine surface variation.
        static COLORS: std::sync::OnceLock<Vec<[f32; 3]>> = std::sync::OnceLock::new();
        let color = if block.is_opaque() || block.is_liquid() {
            COLORS.get_or_init(|| {
                crate::material::ALL_BLOCK_IDS
                    .iter()
                    .map(|&id| {
                        let mut mean = [0.0; 3];
                        for y in 0..2 {
                            for z in 0..2 {
                                for x in 0..2 {
                                    let sample = id.color(IVec3::new(x, y, z));
                                    for c in 0..3 {
                                        mean[c] += sample[c] * 0.125;
                                    }
                                }
                            }
                        }
                        mean
                    })
                    .collect()
            })[block.as_u32() as usize]
        } else {
            block.color(world_pos)
        };
        Self {
            block,
            color_bits: [color[0].to_bits(), color[1].to_bits(), color[2].to_bits()],
            water_depth_bucket,
            capped_turf: false,
            gas_links: 0,
            face_family: None,
        }
    }

    fn surface(self) -> crate::material::SurfaceDetail {
        let mut surface = self.block.surface();
        if self.capped_turf {
            surface.texture_kind = crate::material::terrain_family::CAPPED_TURF;
        }
        if let Some(family) = self.face_family {
            surface.texture_kind = u32::from(family);
        }
        if visible_gas(self.block) {
            surface.specular = (64 + self.gas_links) as f32;
            surface.detail_strength = 0.85;
        }
        surface
    }

    fn color(self) -> [f32; 3] {
        [
            f32::from_bits(self.color_bits[0]),
            f32::from_bits(self.color_bits[1]),
            f32::from_bits(self.color_bits[2]),
        ]
    }
}

/// Colour and finish a plain full-cube face of `block` carries per vertex. The
/// terrain material table (render/terrain_material_table.rs) is built from it.
pub(crate) fn table_face(block: BlockId) -> ([f32; 3], crate::material::SurfaceDetail) {
    let face = FaceMaterial::from_block(block, IVec3::ZERO);
    (face.color(), face.surface())
}

/// Distance below which the low-spec far table never coarsens terrain.
pub(crate) const LOW_SPEC_FULL_DETAIL_M: i32 = 64;

/// Dev switch `VOXEL_LOW_SPEC_FAR_TABLE=1`: distance LOD also follows the
/// `low_spec` rows of `assets/far_regions.ron`. Off by default.
pub(crate) fn low_spec_far_table_on() -> bool {
    crate::dev_switches::is("VOXEL_LOW_SPEC_FAR_TABLE", "1")
}

fn far_region_table() -> &'static engine_voxel::FarRegionTable {
    static TABLE: std::sync::OnceLock<engine_voxel::FarRegionTable> = std::sync::OnceLock::new();
    // A malformed table leaves the default (empty) one, so LOD stays unchanged.
    TABLE.get_or_init(|| ron::from_str(include_str!("../assets/far_regions.ron")).unwrap_or_default())
}

/// Raise `base` to the low-spec far step at `dist_chunks` (Chebyshev chunk
/// distance), clamped below `lod_levels`. Never lowers `base` and never
/// coarsens inside `LOW_SPEC_FULL_DETAIL_M`. Identity when the switch is off.
pub(crate) fn low_spec_far_lod(dist_chunks: i32, base: u8, lod_levels: u8) -> u8 {
    if !low_spec_far_table_on() {
        return base;
    }
    low_spec_far_step(dist_chunks, base, lod_levels)
}

/// The low-spec far step at `dist_chunks` regardless of the switch (the far
/// governor uses it). Never lowers `base`; identity inside `LOW_SPEC_FULL_DETAIL_M`.
pub(crate) fn low_spec_far_step(dist_chunks: i32, base: u8, lod_levels: u8) -> u8 {
    if lod_levels <= 1 {
        return base;
    }
    if dist_chunks.saturating_mul(crate::world::CHUNK_SIZE) < LOW_SPEC_FULL_DETAIL_M {
        return base;
    }
    let table = far_region_table();
    let dist = u32::try_from(dist_chunks).unwrap_or(0);
    let step = table.step_for_distance_in(true, dist, base, table.low_spec_hysteresis());
    base.max(step.min(lod_levels - 1))
}

/// Water for a submerged plant cell, so its faces mesh as the water it stands in.
fn water_for_plant(block: BlockId) -> BlockId {
    if engine_content::flora::is_submerged(block) { BlockId::Water } else { block }
}

fn face_visible(block: BlockId, neighbor: BlockId) -> bool {
    if block.is_empty() || block.is_model() {
        return false;
    }

    if visible_gas(block) && visible_gas(neighbor) {
        false
    } else if block.is_liquid() {
        block != neighbor && !neighbor.is_solid()
    } else {
        // Keep the canopy shell, but draw wood and terrain visible through it.
        !neighbor.is_opaque() || (neighbor.is_leaf_cutout() && !block.is_leaf_cutout())
    }
}

fn world_pos_from_mesh_local(chunk_data: &GeneratedChunk, local: [i32; 3]) -> IVec3 {
    IVec3::new(
        chunk_data.chunk.x * CHUNK_SIZE + local[0],
        chunk_data.chunk.y * CHUNK_SIZE + local[1],
        chunk_data.chunk.z * CHUNK_SIZE + local[2],
    )
}

fn mesh_block_at(chunk_data: &GeneratedChunk, local: [i32; 3]) -> BlockId {
    chunk_data.get_padded(IVec3::from_array(local) + IVec3::splat(CHUNK_PAD))
}

fn add_axes(a: [i32; 3], b: [i32; 3]) -> [i32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn mesh_vertex(chunk_data: &GeneratedChunk, local: [i32; 3]) -> [f32; 3] {
    let p = world_pos_from_mesh_local(chunk_data, local);
    let mut out = [p.x as f32, p.y as f32, p.z as f32];
    if chunk_data.manyfold_shell
        && let Some(curve) = engine_worldgen::manyfold::shell_curve(chunk_data.generator_version)
    {
        let metres = Vec3::from_array(out) * chunk_data.voxel_meters;
        out = (curve.project(metres) / chunk_data.voxel_meters).to_array();
    }
    if let Some(drum) = station_drum(chunk_data) {
        let metres = f64::from(chunk_data.voxel_meters);
        out = (drum.project(p.as_dvec3() * metres, chunk_data.voxel_meters) / metres).as_vec3().to_array();
    }
    out
}

/// The station drum whose curved hull this chunk's stair corners are pinned to.
pub(crate) fn station_drum(chunk_data: &GeneratedChunk) -> Option<crate::world::orbital::habitat::drum::Drum> {
    crate::world::orbital::habitat::drum::for_chunk(chunk_data.chunk, chunk_data.voxel_meters)
}

/// Hull faces of a station drum take the cylinder's own normal, so treads and
/// risers pinned to it light as one surface. Endcap faces keep theirs.
fn drum_normal(
    chunk_data: &GeneratedChunk,
    drum: crate::world::orbital::habitat::drum::Drum,
    quad: [[f32; 3]; 4],
    axis_normal: [f32; 3],
) -> Option<[f32; 3]> {
    if axis_normal[0] != 0.0 { return None; }
    let centre = quad.iter().fold(glam::DVec3::ZERO, |sum, p| sum + Vec3::from_array(*p).as_dvec3()) * 0.25;
    let rel = drum.local(centre * f64::from(chunk_data.voxel_meters));
    let radial = Vec3::new(0.0, rel.y, rel.z).try_normalize()?;
    let facing = radial.dot(Vec3::from_array(axis_normal));
    (facing.abs() > 1e-3).then(|| (radial * facing.signum()).to_array())
}

/// Whether any corner of a face sits in a station drum's stair band.
fn drum_bends(chunk_data: &GeneratedChunk, locals: &[[i32; 3]; 4]) -> bool {
    station_drum(chunk_data).is_some_and(|drum| locals.iter().any(|&local| {
        let metres = world_pos_from_mesh_local(chunk_data, local).as_dvec3() * f64::from(chunk_data.voxel_meters);
        drum.bends(drum.local(metres), chunk_data.voxel_meters)
    }))
}

fn face_normal_from_axis(axis: usize, positive: bool) -> [f32; 3] {
    let sign = if positive { 1.0 } else { -1.0 };
    match axis {
        0 => [sign, 0.0, 0.0],
        1 => [0.0, sign, 0.0],
        2 => [0.0, 0.0, sign],
        _ => unreachable!(),
    }
}

fn normal_from_quad(quad: [[f32; 3]; 4]) -> [f32; 3] {
    let a = Vec3::from_array(quad[0]);
    let b = Vec3::from_array(quad[1]);
    let c = Vec3::from_array(quad[2]);
    (b - a).cross(c - a).normalize_or_zero().to_array()
}

/// In-plane growth per quad edge, in cells (mesh positions are cell units).
pub(super) const T_JUNCTION_SEAL: f32 = 1.0 / 256.0;

/// Pushes each corner of a planar quad outward along both of its edges.
fn seal_t_junctions(quad: [[f32; 3]; 4], amount: f32) -> [[f32; 3]; 4] {
    let [a, b, c, d] = quad.map(Vec3::from_array);
    let eu = (b - a).normalize_or_zero() * amount;
    let ev = (d - a).normalize_or_zero() * amount;
    [a - eu - ev, b + eu - ev, c + eu + ev, d - eu + ev].map(|v| v.to_array())
}

fn emit_greedy_face(
    mesh: &mut ChunkMesh,
    chunk_data: &GeneratedChunk,
    axis: usize,
    positive: bool,
    plane: i32,
    u0: i32,
    v0: i32,
    width: i32,
    height: i32,
    material: FaceMaterial,
    sculpt_crown: bool,
    sward_cards: bool,
) {
    let u_axis = (axis + 1) % 3;
    let v_axis = (axis + 2) % 3;

    let mut base = [0; 3];
    base[axis] = plane;
    base[u_axis] = u0;
    base[v_axis] = v0;

    let mut du = [0; 3];
    du[u_axis] = width;

    let mut dv = [0; 3];
    dv[v_axis] = height;

    let locals = [
        base,
        add_axes(base, du),
        add_axes(add_axes(base, du), dv),
        add_axes(base, dv),
    ];
    let crown = crown_surface::applies(material.block).then(|| {
        locals.map(|local| {
            crown_surface::CrownCorner::sample(IVec3::from_array(local), 1, |p| {
                mesh_block_at(chunk_data, p.to_array())
            })
        })
    });
    let [mut a, mut b, mut c, mut d] = std::array::from_fn(|i| {
        let local = locals[i];
        let point = mesh_vertex(chunk_data, local);
        if let Some(corners) = crown.as_ref().filter(|_| sculpt_crown && !chunk_data.manyfold_shell) {
            let offset = corners[i].offset(IVec3::from_array(local), 1, chunk_data.voxel_meters);
            return (Vec3::from_array(point) + offset).to_array();
        }
        point
    });

    let surface_inset = match material.block {
        BlockId::Water => WATER_SURFACE_INSET,
        BlockId::Lava => LAVA_SURFACE_INSET,
        BlockId::SulfuricAcid => ACID_SURFACE_INSET,
        _ => 0.0,
    };
    if surface_inset > 0.0 {
        if axis == 1 && positive {
            for p in [&mut a, &mut b, &mut c, &mut d] {
                p[1] -= surface_inset;
            }
        } else if axis != 1 {
            let mut top_cell = base;
            top_cell[axis] = if positive { plane - 1 } else { plane };
            top_cell[1] += if u_axis == 1 { width - 1 } else { height - 1 };
            let mut above = top_cell;
            above[1] += 1;
            if mesh_block_at(chunk_data, above) != material.block {
                if u_axis == 1 {
                    b[1] -= surface_inset;
                    c[1] -= surface_inset;
                } else {
                    c[1] -= surface_inset;
                    d[1] -= surface_inset;
                }
            }
        }
    }

    let turf = (turf_relief::applies(material.block, axis, positive)
        && !chunk_data.manyfold_shell
        && station_drum(chunk_data).is_none())
    .then(|| turf_relief::apply(chunk_data, &locals))
    .flatten();
    let quad = if positive { [a, b, c, d] } else { [d, c, b, a] };
    let axis_normal = face_normal_from_axis(axis, positive);
    let drum = station_drum(chunk_data).filter(|_| drum_bends(chunk_data, &locals));
    let bent = chunk_data.manyfold_shell || drum.is_some();
    let face_normal = if let Some(normal) = drum.and_then(|drum| drum_normal(chunk_data, drum, quad, axis_normal)) {
        normal
    } else if bent {
        let curved = normal_from_quad(quad);
        if Vec3::from_array(curved).length_squared() > 1e-8 { curved } else { axis_normal }
    } else {
        axis_normal
    };
    let mut corner_ao = face_corner_ao(chunk_data, axis, positive, plane, u0, v0, width, height);
    if drum.is_some() && axis != 0 {
        // The stairs that shaded these corners are gone; a cylinder has no creases.
        corner_ao = [corner_ao.into_iter().fold(0.0, f32::max); 4];
    }

    let water_top = material.block == BlockId::Water && axis == 1 && positive;
    let border = |coordinate: i32| coordinate == 0 || coordinate == CHUNK_SIZE;
    let steps = [
        if water_top || border(v0) { width } else { 1 },
        if water_top || border(u0 + width) { height } else { 1 },
        if water_top || border(v0 + height) { width } else { 1 },
        if water_top || border(u0) { height } else { 1 },
    ];
    let (locals, steps) = if positive {
        (locals, steps)
    } else {
        (
            [locals[3], locals[2], locals[1], locals[0]],
            [steps[2], steps[1], steps[0], steps[3]],
        )
    };
    if boundary::emit_conforming_face(
        mesh,
        chunk_data,
        locals,
        steps,
        material,
        face_normal,
        corner_ao,
        if axis == 1 && positive { surface_inset } else { 0.0 },
    ) {
        return;
    }

    // Interior greedy edges are not subdivided, so a large quad meets its
    // smaller neighbours at T-junctions; rasterisation leaves sub-pixel gaps
    // there and the sky behind a cave wall sparkles through. Growing the quad
    // a sliver in its own plane closes them: the overlap is coplanar or tucked
    // inside solid rock. Liquids keep exact edges for their surface insets.
    let quad = if surface_inset == 0.0 && !bent {
        seal_t_junctions(quad, T_JUNCTION_SEAL)
    } else {
        quad
    };
    let first = mesh.vertices.len();
    push_face(
        &mut mesh.vertices,
        &mut mesh.indices,
        quad,
        material.color(),
        face_normal,
        material.surface(),
        corner_ao,
    );
    if let Some(turf) = turf {
        // The floor is the base of the same stand as the blades: worn soil
        // where the sward is gone, a lighter mat where it is deep, straw
        // where it is dry. Kept narrow so grass_top and climate tint lead.
        for (i, vertex) in mesh.vertices[first..].iter_mut().take(4).enumerate() {
            let (depth, dry) = (turf.depth[i], turf.dry[i]);
            let worn = 1.0 - (depth / 0.14).min(1.0);
            let tone = [
                (0.88 + 0.14 * depth) * (1.0 + 0.10 * dry) * (1.0 - 0.06 * worn),
                (0.90 + 0.11 * depth) * (1.0 + 0.02 * dry) * (1.0 - 0.18 * worn),
                (0.93 + 0.05 * depth) * (1.0 - 0.12 * dry) * (1.0 - 0.26 * worn),
            ];
            for (channel, gain) in vertex.color.iter_mut().zip(tone) {
                *channel *= gain;
            }
        }
        // The stand over that floor takes the toned vertices as its own.
        if sward_cards {
            turf_relief::push_cards(mesh, chunk_data, first, &locals, &turf);
        }
    }
    if let Some(mut corners) = crown {
        if !positive {
            corners.reverse();
        }
        for (corner, vertex) in corners.iter().zip(&mut mesh.vertices[first..]) {
            corner.shade(vertex, !chunk_data.manyfold_shell);
        }
    }
}

fn face_corner_ao(
    chunk_data: &GeneratedChunk,
    axis: usize,
    positive: bool,
    plane: i32,
    u0: i32,
    v0: i32,
    width: i32,
    height: i32,
) -> [f32; 4] {
    let u_axis = (axis + 1) % 3;
    let v_axis = (axis + 2) % 3;
    // Occluders sit on the air side of the face. Sampling the solid layer
    // underneath a flat surface falsely occludes it and exposes greedy seams.
    let outside_axis = if positive { plane } else { plane - 1 };

    let sample = |u_positive: bool, v_positive: bool| {
        let inside_u = if u_positive { u0 + width - 1 } else { u0 };
        let inside_v = if v_positive { v0 + height - 1 } else { v0 };
        let outside_u = if u_positive { u0 + width } else { u0 - 1 };
        let outside_v = if v_positive { v0 + height } else { v0 - 1 };

        let mut side_u = [0; 3];
        side_u[axis] = outside_axis;
        side_u[u_axis] = outside_u;
        side_u[v_axis] = inside_v;

        let mut side_v = [0; 3];
        side_v[axis] = outside_axis;
        side_v[u_axis] = inside_u;
        side_v[v_axis] = outside_v;

        let mut corner = [0; 3];
        corner[axis] = outside_axis;
        corner[u_axis] = outside_u;
        corner[v_axis] = outside_v;

        let side_u_occ = mesh_block_at(chunk_data, side_u).is_opaque() as i32;
        let side_v_occ = mesh_block_at(chunk_data, side_v).is_opaque() as i32;
        let corner_occ = mesh_block_at(chunk_data, corner).is_opaque() as i32;
        let occ: f32 = if side_u_occ == 1 && side_v_occ == 1 {
            1.0
        } else {
            0.6 * (side_u_occ + side_v_occ) as f32 + 0.15 * corner_occ as f32
        };
        1.0 - 0.65 * occ
    };

    let ao = [
        sample(false, false),
        sample(true, false),
        sample(true, true),
        sample(false, true),
    ];

    if positive {
        ao
    } else {
        [ao[3], ao[2], ao[1], ao[0]]
    }
}

/// Sets colour and flame lift on the corners of a flame quad. Flame vertices
/// carry their height above the flame base as `surface[3] = -2 - lift` (lift
/// 0 at the base, 1 at the tip). The shader reads it back to sway the tip and
/// time the licks, and every `< -1.5` flame test still matches.
fn shade_flame_corners(
    mesh: &mut ChunkMesh,
    first: usize,
    colors: [[f32; 3]; 4],
    lifts: [f32; 4],
) {
    for ((vertex, color), lift) in mesh.vertices[first..].iter_mut().zip(colors).zip(lifts) {
        vertex.color = color;
        vertex.surface[3] = -2.0 - lift.clamp(0.0, 1.0);
    }
}

fn push_face(
    vertices: &mut Vec<Vertex3>,
    indices: &mut Vec<u32>,
    quad: [[f32; 3]; 4],
    color: [f32; 3],
    normal: [f32; 3],
    surface: crate::material::SurfaceDetail,
    corner_ao: [f32; 4],
) {
    let base = vertices.len() as u32;
    for (index, p) in quad.into_iter().enumerate() {
        let ao = 1.0 - (1.0 - corner_ao[index]) * surface.ao_strength;
        vertices.push(Vertex3 {
            pos: p,
            color,
            normal,
            surface: [
                surface.roughness,
                surface.specular,
                surface.shader_key(),
                surface.detail_strength,
            ],
            ao_strength: ao,
        });
    }
    // Choose the AO diagonal instead of exposing a fixed triangular crease at
    // corners where two occluders meet.
    if corner_ao[0] + corner_ao[2] > corner_ao[1] + corner_ao[3] {
        indices.extend_from_slice(&[base, base + 1, base + 3, base + 1, base + 2, base + 3]);
    } else {
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
}

/// Leaves and wood are thin, porous volumes. Max-filtering them like terrain
/// turned a one-voxel trunk into an 8 m pillar and a crown into stacked cubes,
/// and the halves of a crown on either side of a LOD change no longer matched.
fn coarse_vegetation(block: BlockId) -> bool {
    block.is_leaf_cutout() || block == BlockId::Log
}

/// Chunk-local height (exclusive top) of the highest opaque terrain voxel in
/// each column, or `i32::MIN` when the column has none.
fn column_tops(chunk: &GeneratedChunk) -> [i32; (CHUNK_SIZE * CHUNK_SIZE) as usize] {
    let mut tops = [i32::MIN; (CHUNK_SIZE * CHUNK_SIZE) as usize];
    column_tops_into(chunk, &mut tops);
    tops
}

/// `column_tops` written into a caller buffer (reset first), for scratch reuse.
fn column_tops_into(chunk: &GeneratedChunk, tops: &mut [i32; (CHUNK_SIZE * CHUNK_SIZE) as usize]) {
    tops.fill(i32::MIN);
    for z in 0..CHUNK_SIZE {
        let mut unfinished = (1u64 << CHUNK_SIZE) - 1;
        let row_start = (z * CHUNK_SIZE) as usize;
        for y in (0..CHUNK_SIZE).rev() {
            // Scan the contiguous X row and drop columns as soon as their
            // first terrain voxel is found.
            let start = GeneratedChunk::local_index(CHUNK_PAD, y + CHUNK_PAD, z + CHUNK_PAD);
            let row = &chunk.blocks[start..start + CHUNK_SIZE as usize];
            let mut pending = unfinished;
            while pending != 0 {
                let x = pending.trailing_zeros() as usize;
                let b = row[x];
                if b != BlockId::Air && b.is_opaque() && !coarse_vegetation(b) {
                    tops[row_start + x] = y + 1;
                    unfinished &= !(1 << x);
                }
                pending &= pending - 1;
            }
            if unfinished == 0 {
                break;
            }
        }
    }
}

/// Median surface of an XZ coarse column, shared by all of its vertical cells.
fn terrain_median(tops: &[i32], x0: i32, z0: i32, step: i32) -> i32 {
    let mut seen = [0; 8 * 8];
    let mut len = 0;
    for dz in 0..step {
        for dx in 0..step {
            let (x, z) = (x0 + dx, z0 + dz);
            if (0..CHUNK_SIZE).contains(&x) && (0..CHUNK_SIZE).contains(&z) {
                let top = tops[(z * CHUNK_SIZE + x) as usize];
                if top != i32::MIN {
                    seen[len] = top;
                    len += 1;
                }
            }
        }
    }
    if len == 0 {
        return i32::MAX;
    }
    let (_, median, _) = seen[..len].select_nth_unstable(len / 2);
    *median
}

/// Surface block of the median column in a coarse footprint.
///
/// A coarse cell takes the highest opaque sample it holds. Cells above the
/// median are dropped, so the exposed cap is often a cell lying wholly under
/// the one-voxel turf, and slopes drew bands of Dirt where the median crossed
/// each cell level.
fn footprint_surface(chunk: &GeneratedChunk, tops: &[i32], x0: i32, z0: i32, step: i32) -> Option<BlockId> {
    let mut seen = [(0, 0, 0); 8 * 8];
    let mut len = 0;
    for dz in 0..step {
        for dx in 0..step {
            let (x, z) = (x0 + dx, z0 + dz);
            if (0..CHUNK_SIZE).contains(&x) && (0..CHUNK_SIZE).contains(&z) {
                let top = tops[(z * CHUNK_SIZE + x) as usize];
                if top != i32::MIN {
                    seen[len] = (top, x, z);
                    len += 1;
                }
            }
        }
    }
    if len == 0 {
        return None;
    }
    let (_, &mut (top, x, z), _) = seen[..len].select_nth_unstable_by_key(len / 2, |s| s.0);
    let b = chunk.blocks[GeneratedChunk::local_index(x + CHUNK_PAD, top - 1 + CHUNK_PAD, z + CHUNK_PAD)];
    (b.is_opaque() && !coarse_vegetation(b)).then_some(b)
}

#[cfg(test)]
fn terrain_reaches(tops: &[i32], x0: i32, z0: i32, step: i32, bottom: i32) -> bool {
    // The cell centre decides. A bottom test rounds every surface up to the next
    // cell boundary, which is the same bias as before, one cell tall.
    2 * bottom + step < terrain_median(tops, x0, z0, step).saturating_mul(2)
}

// At the bottom coarse cell, only the single halo layer below it is known.
fn bottom_halo_supports(chunk: &GeneratedChunk, x: i32, z: i32, step: i32) -> bool {
    (z..z + step).any(|z| {
        let start = GeneratedChunk::local_index(x + CHUNK_PAD, CHUNK_PAD - 1, z + CHUNK_PAD);
        chunk.blocks[start..start + step as usize]
            .iter()
            .copied()
            .any(|b| b.is_opaque() && !coarse_vegetation(b))
    })
}

/// Whether one voxel layer of a coarse cell is all terrain.
fn seam_slab_sealed(chunk: &GeneratedChunk, min: IVec3, step: i32, axis: usize, layer: i32) -> bool {
    // The tangential coordinates are inside the chunk, and the normal
    // coordinate is either on its edge or in the single-voxel halo.
    let mut local = min - chunk.origin();
    local[axis] = layer - chunk.origin()[axis];
    let base = GeneratedChunk::local_index(local.x, local.y, local.z);
    let size = PADDED_CHUNK_SIZE as usize;
    let (u, v) = match axis {
        0 => (size * size, size),
        1 => (size, 1),
        _ => (1, size * size),
    };
    (0..step).all(|du| {
        let row = base + du as usize * u;
        (0..step).all(|dv| {
            let b = chunk.blocks[row + dv as usize * v];
            b.is_opaque() && !coarse_vegetation(b)
        })
    })
}

/// Terrain keeps the highest opaque sample. Canopy needs a share of the cell,
/// excluding any voxels outside the padded halo.
fn coarse_cell(chunk: &GeneratedChunk, min: IVec3, step: i32) -> Option<BlockId> {
    let local = min - chunk.origin();
    let padded_limit = IVec3::splat(PADDED_CHUNK_SIZE);
    let lo = local.clamp(IVec3::ZERO, padded_limit);
    let hi = (local + IVec3::splat(step)).clamp(IVec3::ZERO, padded_limit);
    let size = hi - lo;
    if size.min_element() == 0 {
        return None;
    }
    scan_coarse_cell(chunk, lo, hi, step)
}

fn scan_coarse_cell(chunk: &GeneratedChunk, lo: IVec3, hi: IVec3, step: i32) -> Option<BlockId> {
    let size = hi - lo;
    let known = (size.x * size.y * size.z) as u32;
    let mut liquid = None;
    let (mut canopy, mut wood) = (0u32, 0u32);
    let mut canopy_block = None;
    // The last opaque sample in forward order wins. Scan backward so a
    // solid coarse cell finishes as soon as its surface material is found.
    for y in (lo.y..hi.y).rev() {
        for z in (lo.z..hi.z).rev() {
            let start = GeneratedChunk::local_index(lo.x, y, z);
            let row = &chunk.blocks[start..start + size.x as usize];
            for &sample in row.iter().rev() {
                if sample == BlockId::Air {
                    continue;
                }
                if sample == BlockId::PalmLeaves
                    && chunk.generator_version >= engine_voxel::PALM_SPECIES_GENERATOR {
                    continue;
                }
                if sample == BlockId::Log {
                    wood += 1;
                } else if coarse_vegetation(sample) {
                    canopy += 1;
                    canopy_block.get_or_insert(sample);
                } else if sample.is_opaque() {
                    return Some(sample);
                } else if sample.is_liquid() {
                    // Liquids keep the first sample in forward order.
                    liquid = Some(sample);
                }
            }
        }
    }
    // Coverage is at least 3/8 for canopy, or 1/step² for a trunk.
    if canopy > 0 && (canopy + wood) * 8 >= known * 3 {
        return canopy_block;
    }
    if wood * (step * step) as u32 >= known {
        return Some(BlockId::Log);
    }
    liquid
}

/// Coarse cells for distant chunks. Terrain cells are solid if any voxel in them
/// is, so cliffs stay sealed and clouds cannot show through the gaps a heightfield
/// leaves; vegetation uses coverage instead (see `coarse_cell`). Boundary faces
/// overlap the neighbour by a fraction of a cell, which hides LOD cracks without
/// a second full-resolution mesh.
#[cfg(test)]
pub fn coarsened_mesh(chunk: &GeneratedChunk, lod: u8) -> ChunkMesh {
    build_coarsened_mesh(chunk, lod, chunk.blocks.contains(&BlockId::Water))
}

pub(crate) fn coarsened_dry_mesh(chunk: &GeneratedChunk, lod: u8) -> ChunkMesh {
    // `--far-coarse-lod-bias`: past 64 m mesh one tier coarser (off by default).
    let biased = memory::far_coarse_lod(chunk, lod);
    let mut mesh = build_coarsened_mesh(chunk, biased, false);
    memory::compact_finished_mesh(&mut mesh);
    if biased != lod {
        memory::note_far_coarse_lod_biased(&mesh);
    }
    mesh
}

/// Deterministic size of one CPU mesh pass (headless `MeshRing`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MeshMeasure {
    pub chunks: u64,
    pub triangles: u64,
    pub vertex_bytes: u64,
    pub index_bytes: u64,
}

impl MeshMeasure {
    pub fn add(&mut self, other: MeshMeasure) {
        self.chunks += other.chunks;
        self.triangles += other.triangles;
        self.vertex_bytes += other.vertex_bytes;
        self.index_bytes += other.index_bytes;
    }
}

/// Generates each chunk from `cfg` and meshes it on the calling thread:
/// the exact planner at LOD 0, or the coarsened mesher at LOD 1 when `coarse`.
/// Reads generated terrain only, so edits never move the numbers.
/// Pushes each meshed chunk's report-only mesh wall time (ms, generation excluded)
/// onto `chunk_ms`; those times never feed a hash or the deterministic sizes.
pub fn measure(cfg: &engine_voxel::WorldSampleConfig, coords: &[IVec3], coarse: bool, chunk_ms: &mut Vec<f64>) -> MeshMeasure {
    measure_sized(cfg, coords, coarse, chunk_ms, &mut Vec::new())
}

/// `measure`, also pushing each meshed chunk's vertex + index bytes onto `chunk_bytes`
/// (read-only footprint spread for the headless chunk report).
pub fn measure_sized(cfg: &engine_voxel::WorldSampleConfig, coords: &[IVec3], coarse: bool, chunk_ms: &mut Vec<f64>, chunk_bytes: &mut Vec<u64>) -> MeshMeasure {
    let never = std::sync::atomic::AtomicBool::new(false);
    let mut out = MeshMeasure::default();
    for &coord in coords {
        let Some(chunk) = crate::world::generate_padded(cfg, coord, &never) else { continue };
        let started = std::time::Instant::now();
        let mesh = if coarse {
            build_coarsened_mesh(&chunk, 1, chunk.blocks.contains(&BlockId::Water))
        } else {
            match memory::MeshPlan::for_chunk(&chunk, &never, 0) {
                Some(plan) if plan.vertices > 0 => plan.build_lod(&chunk, 0),
                _ => ChunkMesh::empty(),
            }
        };
        chunk_ms.push(started.elapsed().as_secs_f64() * 1000.0);
        out.chunks += 1;
        out.triangles += mesh.indices.len() as u64 / 3;
        let vertex_bytes = (mesh.vertices.len() * std::mem::size_of::<Vertex3>()) as u64;
        let index_bytes = (mesh.indices.len() * std::mem::size_of::<u32>()) as u64;
        out.vertex_bytes += vertex_bytes;
        out.index_bytes += index_bytes;
        chunk_bytes.push(vertex_bytes + index_bytes);
    }
    out
}

fn build_coarsened_mesh(chunk: &GeneratedChunk, lod: u8, has_water: bool) -> ChunkMesh {
    // Report-only wall time for the coarse A/B; never feeds mesh contents.
    let started = std::time::Instant::now();
    let mesh = build_coarsened_mesh_inner(chunk, lod, has_water);
    memory::note_coarse_build(u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX));
    memory::note_coarse_resident(&mesh);
    mesh
}

fn build_coarsened_mesh_inner(chunk: &GeneratedChunk, lod: u8, has_water: bool) -> ChunkMesh {
    // `--coarse-seam-scratch-reuse` (off by default): build in this worker's
    // scratch buffers and return an exact-fit copy. Contents are identical.
    // `--coarse-mesh-scratch` (off by default): also reuse this worker's
    // coarse cell-occupancy grids. Output is identical and exact-fit.
    if memory::coarse_mesh_scratch_enabled() {
        return memory::build_with_coarse_seam_scratch(|mesh| {
            let (mut terrain, mut foliage) = COARSE_GRID_SCRATCH.with(|cell| cell.take());
            build_coarsened_with(chunk, lod, has_water, mesh, &mut terrain, &mut foliage);
            memory::note_coarse_grid_scratch(terrain.capacity() + foliage.capacity());
            let grid_bytes = (terrain.capacity() + foliage.capacity()) * std::mem::size_of::<BlockId>();
            COARSE_GRID_SCRATCH.with(|cell| cell.set((terrain, foliage)));
            memory::note_coarse_aux_scratch_held(grid_bytes + coarse_aux_scratch_bytes());
        });
    }
    if memory::coarse_seam_scratch_reuse_enabled() {
        // The per-chunk temporary coarse grids also come from this worker's
        // scratch (cleared, capacity kept). Output is identical.
        return memory::build_with_coarse_seam_scratch(|mesh| {
            let (mut terrain, mut foliage) = COARSE_GRID_SCRATCH.with(|cell| cell.take());
            build_coarsened_with(chunk, lod, has_water, mesh, &mut terrain, &mut foliage);
            memory::note_coarse_grid_scratch(terrain.capacity() + foliage.capacity());
            COARSE_GRID_SCRATCH.with(|cell| cell.set((terrain, foliage)));
        });
    }
    let mut mesh = ChunkMesh::empty();
    build_coarsened_into(chunk, lod, has_water, &mut mesh);
    mesh
}

thread_local! {
    /// Per-worker terrain and foliage coarse grids for `--coarse-mesh-scratch`.
    /// Bounded: each holds at most `(CHUNK_SIZE / 2)^3` cells.
    static COARSE_GRID_SCRATCH: std::cell::Cell<(Vec<BlockId>, Vec<BlockId>)> =
        const { std::cell::Cell::new((Vec::new(), Vec::new())) };
    /// Per-worker palm-frond segment list for `--coarse-mesh-scratch`.
    /// Bounded by the palms resident in one chunk.
    static COARSE_FROND_SCRATCH: std::cell::Cell<Vec<engine_worldgen::PalmSegment>> =
        const { std::cell::Cell::new(Vec::new()) };
}

fn build_coarsened_into(chunk: &GeneratedChunk, lod: u8, has_water: bool, mesh: &mut ChunkMesh) {
    build_coarsened_with(chunk, lod, has_water, mesh, &mut Vec::new(), &mut Vec::new());
}

fn build_coarsened_with(
    chunk: &GeneratedChunk,
    lod: u8,
    has_water: bool,
    mesh: &mut ChunkMesh,
    terrain: &mut Vec<BlockId>,
    foliage: &mut Vec<BlockId>,
) {
    let step = 1i32 << lod.clamp(1, 3);
    coarse_grid_into(chunk, step, terrain);
    let terrain: &[BlockId] = terrain;
    let canopy = canopy::Canopy::new_coarse(chunk);
    let frond_ao = BlockId::PalmLeaves.surface().ao_strength;
    if memory::coarse_mesh_scratch_enabled() {
        // `--coarse-mesh-scratch`: same segments, kept in this worker's list.
        let mut segments = COARSE_FROND_SCRATCH.with(|cell| cell.take());
        let before = segments.capacity();
        palm_fronds::resident_into(chunk, &mut segments);
        memory::note_coarse_frond_scratch(segments.capacity() <= before);
        for segment in segments.iter().copied() {
            palm_fronds::append(mesh, segment, chunk.voxel_meters, frond_ao);
        }
        segments.clear();
        COARSE_FROND_SCRATCH.with(|cell| cell.set(segments));
    } else {
        for segment in palm_fronds::resident(chunk) {
            palm_fronds::append(mesh, segment, chunk.voxel_meters, frond_ao);
        }
    }
    let terrain_first = mesh.vertices.len();
    append_coarsened_layer(chunk, step, terrain, false, &canopy, mesh);
    if let Some(macro_normals) = macro_normal::MacroNormals::new(chunk, step) {
        for vertex in &mut mesh.vertices[terrain_first..] {
            macro_normals.pack(vertex);
        }
    }
    if has_water {
        append_coarse_water_mesh(mesh, chunk);
    }
    // Terrain may simplify to eight-voxel cells. Applying that same grid to
    // thin trunks and crowns inflates trees into boxes and changes their
    // silhouette at every terrain LOD boundary. Keep one bounded forest grid.
    if step == 2 {
        append_coarsened_layer(chunk, 2, terrain, true, &canopy, mesh);
    } else if chunk.blocks.iter().copied().any(coarse_vegetation) {
        coarse_grid_into(chunk, 2, foliage);
        append_coarsened_layer(chunk, 2, foliage, true, &canopy, mesh);
    }
}

/// Fill `cells` (cleared first) with the chunk's coarse grid at `step`.
fn coarse_grid_into(chunk: &GeneratedChunk, step: i32, cells: &mut Vec<BlockId>) {
    let n = CHUNK_SIZE / step;
    cells.clear();
    cells.reserve((n * n * n) as usize);
    for y in 0..n {
        for z in 0..n {
            for x in 0..n {
                let lo = IVec3::new(x, y, z) * step + IVec3::splat(CHUNK_PAD);
                let hi = lo + IVec3::splat(step);
                cells.push(scan_coarse_cell(chunk, lo, hi, step).unwrap_or(BlockId::Air));
            }
        }
    }
}

fn append_coarsened_layer(
    chunk: &GeneratedChunk,
    step: i32,
    cells: &[BlockId],
    vegetation_only: bool,
    canopy: &canopy::Canopy,
    mesh: &mut ChunkMesh,
) {
    let in_layer = |b: BlockId| b != BlockId::Air && coarse_vegetation(b) == vegetation_only;
    if !cells.iter().copied().any(in_layer) {
        return;
    }
    let n = CHUNK_SIZE / step;
    let origin = chunk.chunk * CHUNK_SIZE;
    let flat_crowns = vegetation_only && memory::far_foliage_capped(chunk);
    // `--skip-far-coarse-seams`: outer-ring chunks leave out the seam skirts.
    let skip_seams = !vegetation_only && memory::far_coarse_seams_skipped(chunk);
    let mut skipped_skirts = 0usize;
    let index = |x: i32, y: i32, z: i32| ((y * n + z) * n + x) as usize;
    // `--coarse-mesh-scratch`: reuse this worker's layer occupancy grid.
    let reuse_layer = memory::coarse_mesh_scratch_enabled();
    let mut block = if reuse_layer {
        let mut held = COARSE_LAYER_SCRATCH.with(|cell| cell.take());
        memory::note_coarse_layer_scratch(held.capacity() >= cells.len());
        held.clear();
        held.resize(cells.len(), BlockId::Air);
        held
    } else {
        vec![BlockId::Air; cells.len()]
    };
    // `--coarse-mesh-scratch`: also reuse this worker's column-top buffer.
    let mut held_tops: Option<Box<ColumnTops>> = None;
    let local_tops: ColumnTops;
    let tops: Option<&ColumnTops> = if vegetation_only {
        None
    } else if reuse_layer {
        let held = COARSE_TOPS_SCRATCH.with(|cell| cell.take());
        memory::note_coarse_tops_scratch(held.is_some());
        let mut held = held.unwrap_or_else(|| Box::new([i32::MIN; (CHUNK_SIZE * CHUNK_SIZE) as usize]));
        column_tops_into(chunk, &mut held);
        Some(&**held_tops.insert(held))
    } else {
        local_tops = column_tops(chunk);
        Some(&local_tops)
    };
    for cz in 0..n {
        for cx in 0..n {
            let mut median_twice = None;
            for cy in 0..n {
                let id = index(cx, cy, cz);
                let b = cells[id];
                if !in_layer(b) {
                    continue;
                }
                let cell = IVec3::new(cx, cy, cz);
                let min = origin + cell * step;
                if vegetation_only
                    || b.is_liquid()
                    || 2 * cy * step + step < *median_twice.get_or_insert_with(|| {
                        // The solid layer always has tops; the fallback is unreachable.
                        tops.map_or(i32::MAX, |tops| {
                            terrain_median(tops, cx * step, cz * step, step).saturating_mul(2)
                        })
                    })
                    // The lower coarse cell already scanned this exact volume
                    // and prefers an opaque terrain block over every other sample.
                    || if cy == 0 {
                        !bottom_halo_supports(chunk, cx * step, cz * step, step)
                    } else {
                        let below = cells[index(cx, cy - 1, cz)];
                        !below.is_opaque() || coarse_vegetation(below)
                    }
                    || (0..3).any(|axis| {
                        let layer = match cell[axis] {
                            0 => 0,
                            c if c == n - 1 => CHUNK_SIZE - 1,
                            _ => return false,
                        };
                        seam_slab_sealed(chunk, min, step, axis, origin[axis] + layer)
                    })
                {
                    block[id] = b;
                }
            }
        }
    }
    if let Some(tops) = tops {
        for cz in 0..n {
            for cx in 0..n {
                let Some(cy) = (0..n).rev().find(|&cy| {
                    let b = block[index(cx, cy, cz)];
                    b != BlockId::Air && !b.is_liquid()
                }) else { continue };
                // A buried cap under a chunk-filling column belongs to the chunk above.
                let id = index(cx, cy, cz);
                if cy + 1 < n || terrain_median(tops, cx * step, cz * step, step) < CHUNK_SIZE {
                    if let Some(surface) = footprint_surface(chunk, tops, cx * step, cz * step, step) {
                        block[id] = surface;
                    }
                }
            }
        }
    }
    // The neighbour's median needs columns beyond the halo, so a seam face is
    // culled only when the halo slab is sealed: the neighbour then keeps that
    // cell by the rule above, and the two chunks cannot both skip the wall.
    // Crowns still continue across seams by coverage.
    let occupied = |own: BlockId, x: i32, y: i32, z: i32| -> bool {
        let cell = IVec3::new(x, y, z);
        if cell.cmpge(IVec3::ZERO).all() && cell.cmplt(IVec3::splat(n)).all() {
            let i = index(x, y, z);
            // The exact water sheet is transparent and may occupy only a
            // fraction of this cell. It cannot seal the ground below it.
            return !matches!(block[i], BlockId::Air | BlockId::Water);
        }
        let min = origin + cell * step;
        let outside = (0..3).find(|&axis| !(0..n).contains(&cell[axis]));
        let sealed = outside.is_some_and(|axis| {
            let layer = if cell[axis] < 0 { -1 } else { CHUNK_SIZE };
            seam_slab_sealed(chunk, min, step, axis, origin[axis] + layer)
        });
        sealed
            || (coarse_vegetation(own)
                && coarse_cell(chunk, min, step).is_some_and(coarse_vegetation))
    };
    let emit = |mesh: &mut ChunkMesh,
                x0: i32,
                y0: i32,
                z0: i32,
                x1: i32,
                y1: i32,
                z1: i32,
                x2: i32,
                y2: i32,
                z2: i32,
                x3: i32,
                y3: i32,
                z3: i32,
                material: BlockId,
                normal: [f32; 3]| {
        // Keep coarse walls and tops on the same grid plane. Moving only the
        // perimeter wall outward separates its top edge from the cap.
        let is_crown = crown_surface::applies(material);
        let locals = [[x0, y0, z0], [x1, y1, z1], [x2, y2, z2], [x3, y3, z3]];
        let quad = locals.map(|local| {
            let point = mesh_vertex(chunk, local);
            let corner = IVec3::from_array(local);
            // Far-foliage cap: crowns stay on the grid, as at LOD 0.
            if !is_crown || chunk.manyfold_shell || flat_crowns
                || crown_surface::on_chunk_rim(corner) {
                return point;
            }
            let sample = crown_surface::CrownCorner::sample(corner, step, |p| {
                let c = p / step;
                cells[index(c.x, c.y, c.z)]
            });
            let offset = sample.offset(corner, step, chunk.voxel_meters);
            (Vec3::from_array(point) + offset).to_array()
        });
        let face = FaceMaterial::from_block(material, origin + IVec3::new(x0, y0, z0))
            .crystal_tint(chunk, origin + (Vec3::new((x0+x2) as f32, (y0+y2) as f32, (z0+z2) as f32)
                * 0.5 - Vec3::from_array(normal) * 0.5).floor().as_ivec3());
        let first = mesh.vertices.len();
        push_face(
            &mut mesh.vertices,
            &mut mesh.indices,
            quad,
            face.color(),
            normal,
            material.surface(),
            [0.94; 4],
        );
        // The same world-space field as LOD 0, sampled at shared corners.
        let normal = Vec3::from_array(normal);
        for (local, vertex) in locals.into_iter().zip(&mut mesh.vertices[first..]) {
            let pos = Vec3::from_array(vertex.pos);
            vertex.surface[3] = canopy::Canopy::pack_sky(
                chunk.sky_visibility(pos, normal), canopy.visibility(pos + normal * 0.3));
            if is_crown {
                // The true one-voxel halo gives both LODs the same density at shared corners.
                let corner = crown_surface::CrownCorner::sample(IVec3::from_array(local), 1, |p| {
                    mesh_block_at(chunk, p.to_array())
                });
                corner.shade(vertex, !chunk.manyfold_shell);
            }
        }
    };
    for cz in 0..n {
        for cy in 0..n {
            for cx in 0..n {
                let id = index(cx, cy, cz);
                if block[id] == BlockId::Air {
                    continue;
                }
                let material = block[id];
                // Coarse-cell tops round a free water level up by as much as
                // one cell and invent boundary walls. Keep water on the shared
                // fine source surface; the coarse occupancy still occludes
                // solid faces exactly as before.
                if material == BlockId::Water {
                    continue;
                }
                let x = cx * step;
                let y = cy * step;
                let z = cz * step;
                let s = step;
                // Corner order is CCW when looking along the outward normal.
                // The previous lists were the reverse of that, so back-face
                // culling drew the inside of every coarse cell.
                let top_exposed = !occupied(material, cx, cy + 1, cz);
                let west = occupied(material, cx - 1, cy, cz);
                let east = occupied(material, cx + 1, cy, cz);
                let north = occupied(material, cx, cy, cz - 1);
                let south = occupied(material, cx, cy, cz + 1);
                if top_exposed {
                    emit(
                        mesh,
                        x,
                        y + s,
                        z,
                        x,
                        y + s,
                        z + s,
                        x + s,
                        y + s,
                        z + s,
                        x + s,
                        y + s,
                        z,
                        material,
                        [0.0, 1.0, 0.0],
                    );
                }
                if !occupied(material, cx, cy - 1, cz) {
                    emit(
                        mesh,
                        x,
                        y,
                        z + s,
                        x,
                        y,
                        z,
                        x + s,
                        y,
                        z,
                        x + s,
                        y,
                        z + s,
                        material,
                        [0.0, -1.0, 0.0],
                    );
                }
                if !east {
                    emit(
                        mesh,
                        x + s,
                        y,
                        z,
                        x + s,
                        y + s,
                        z,
                        x + s,
                        y + s,
                        z + s,
                        x + s,
                        y,
                        z + s,
                        material,
                        [1.0, 0.0, 0.0],
                    );
                }
                if !west {
                    emit(
                        mesh,
                        x,
                        y,
                        z + s,
                        x,
                        y + s,
                        z + s,
                        x,
                        y + s,
                        z,
                        x,
                        y,
                        z,
                        material,
                        [-1.0, 0.0, 0.0],
                    );
                }
                if !south {
                    emit(
                        mesh,
                        x + s,
                        y,
                        z + s,
                        x + s,
                        y + s,
                        z + s,
                        x,
                        y + s,
                        z + s,
                        x,
                        y,
                        z + s,
                        material,
                        [0.0, 0.0, 1.0],
                    );
                }
                if !north {
                    emit(
                        mesh,
                        x,
                        y,
                        z,
                        x,
                        y + s,
                        z,
                        x + s,
                        y + s,
                        z,
                        x + s,
                        y,
                        z,
                        material,
                        [0.0, 0.0, -1.0],
                    );
                }
                // Attach the lip to the actual top (y + s), on the shared
                // boundary plane. Starting at y or pushing it outward leaves
                // an open strip between the top and the curtain.
                // An emitted side already spans this exact plane. Add a lip
                // only where that side was culled. Crowns need no terrain lip.
                if skip_seams && top_exposed && !material.is_liquid() {
                    skipped_skirts += usize::from(cx == 0 && west) + usize::from(cx + 1 == n && east)
                        + usize::from(cz == 0 && north) + usize::from(cz + 1 == n && south);
                } else if top_exposed && !material.is_liquid() && !vegetation_only {
                    let drop = s as f32;
                    let hang = |vertices: &mut [Vertex3], drop: f32| {
                        let count = vertices.len();
                        if count >= 4 {
                            vertices[count - 4].pos[1] -= drop;
                            vertices[count - 3].pos[1] -= drop;
                        }
                    };
                    // The first two corners are the ones `hang` drops. They are
                    // the bottom edge, ordered so the skirt faces outward.
                    if cx == 0 && west {
                        emit(
                            mesh,
                            x,
                            y + s,
                            z,
                            x,
                            y + s,
                            z + s,
                            x,
                            y + s,
                            z + s,
                            x,
                            y + s,
                            z,
                            material,
                            [-1.0, 0.0, 0.0],
                        );
                        hang(&mut mesh.vertices, drop);
                    }
                    if cx + 1 == n && east {
                        emit(
                            mesh,
                            x + s,
                            y + s,
                            z + s,
                            x + s,
                            y + s,
                            z,
                            x + s,
                            y + s,
                            z,
                            x + s,
                            y + s,
                            z + s,
                            material,
                            [1.0, 0.0, 0.0],
                        );
                        hang(&mut mesh.vertices, drop);
                    }
                    if cz == 0 && north {
                        emit(
                            mesh,
                            x + s,
                            y + s,
                            z,
                            x,
                            y + s,
                            z,
                            x,
                            y + s,
                            z,
                            x + s,
                            y + s,
                            z,
                            material,
                            [0.0, 0.0, -1.0],
                        );
                        hang(&mut mesh.vertices, drop);
                    }
                    if cz + 1 == n && south {
                        emit(
                            mesh,
                            x,
                            y + s,
                            z + s,
                            x + s,
                            y + s,
                            z + s,
                            x + s,
                            y + s,
                            z + s,
                            x,
                            y + s,
                            z + s,
                            material,
                            [0.0, 0.0, 1.0],
                        );
                        hang(&mut mesh.vertices, drop);
                    }
                }
            }
        }
    }
    // Each skirt is one quad: four vertices, six indices.
    memory::note_coarse_seams_skipped(skipped_skirts * 4, skipped_skirts * 6);
    if reuse_layer {
        COARSE_LAYER_SCRATCH.with(|cell| cell.set(block));
        if let Some(held) = held_tops {
            COARSE_TOPS_SCRATCH.with(|cell| cell.set(Some(held)));
        }
    }
}

/// Bytes this worker keeps in its coarse layer, column-top, frond and water
/// scratch (report-only; each buffer is taken and put straight back).
fn coarse_aux_scratch_bytes() -> usize {
    let layer = COARSE_LAYER_SCRATCH.with(|cell| {
        let held = cell.take();
        let bytes = held.capacity() * std::mem::size_of::<BlockId>();
        cell.set(held);
        bytes
    });
    let tops = COARSE_TOPS_SCRATCH.with(|cell| {
        let held = cell.take();
        let bytes = if held.is_some() { std::mem::size_of::<ColumnTops>() } else { 0 };
        cell.set(held);
        bytes
    });
    let fronds = COARSE_FROND_SCRATCH.with(|cell| {
        let held = cell.take();
        let bytes = held.capacity() * std::mem::size_of::<engine_worldgen::PalmSegment>();
        cell.set(held);
        bytes
    });
    let water = COARSE_WATER_SCRATCH.with(|cell| {
        let held = cell.take();
        let bytes = held.as_ref().map_or(0, |(corners, heights)| {
            corners.capacity() * std::mem::size_of::<((i32, i32, i32), (glam::Vec2, [f32; 3]))>()
                + heights.capacity() * std::mem::size_of::<((i32, i32, i32), [f32; 2])>()
        });
        cell.set(held);
        bytes
    });
    layer + tops + fronds + water
}

/// Column tops for one chunk, `CHUNK_SIZE * CHUNK_SIZE` columns.
type ColumnTops = [i32; (CHUNK_SIZE * CHUNK_SIZE) as usize];

thread_local! {
    /// Per-worker layer occupancy grid for `--coarse-mesh-scratch`.
    /// Bounded: at most `(CHUNK_SIZE / 2)^3` cells.
    static COARSE_LAYER_SCRATCH: std::cell::Cell<Vec<BlockId>> = const { std::cell::Cell::new(Vec::new()) };
    /// Per-worker column-top buffer for `--coarse-mesh-scratch`. Fixed size.
    static COARSE_TOPS_SCRATCH: std::cell::Cell<Option<Box<ColumnTops>>> = const { std::cell::Cell::new(None) };
}

fn emit_oriented_box(
    mesh: &mut ChunkMesh,
    start: Vec3,
    end: Vec3,
    half_extent: f32,
    color: [f32; 3],
    surface: crate::material::SurfaceDetail,
) {
    let axis = end - start;
    let forward = axis.normalize_or_zero();
    if forward.length_squared() <= 1e-6 {
        return;
    }
    let helper = if forward.y.abs() > 0.92 {
        Vec3::X
    } else {
        Vec3::Y
    };
    let side_a = forward.cross(helper).normalize_or_zero() * half_extent;
    let side_b = forward.cross(side_a).normalize_or_zero() * half_extent;

    let s00 = start - side_a - side_b;
    let s10 = start + side_a - side_b;
    let s11 = start + side_a + side_b;
    let s01 = start - side_a + side_b;

    let e00 = end - side_a - side_b;
    let e10 = end + side_a - side_b;
    let e11 = end + side_a + side_b;
    let e01 = end - side_a + side_b;

    for quad in [
        [
            s00.to_array(),
            s10.to_array(),
            e10.to_array(),
            e00.to_array(),
        ],
        [
            s10.to_array(),
            s11.to_array(),
            e11.to_array(),
            e10.to_array(),
        ],
        [
            s11.to_array(),
            s01.to_array(),
            e01.to_array(),
            e11.to_array(),
        ],
        [
            s01.to_array(),
            s00.to_array(),
            e00.to_array(),
            e01.to_array(),
        ],
        [
            s01.to_array(),
            s11.to_array(),
            s10.to_array(),
            s00.to_array(),
        ],
        [
            e00.to_array(),
            e10.to_array(),
            e11.to_array(),
            e01.to_array(),
        ],
    ] {
        push_face(
            &mut mesh.vertices,
            &mut mesh.indices,
            quad,
            color,
            normal_from_quad(quad),
            surface,
            [1.0; 4],
        );
    }
}

fn torch_local_up(chunk: &GeneratedChunk, at: Vec3) -> Vec3 {
    // The shell field is spatial only; planets and hills share its coordinates.
    if !chunk.manyfold_shell && engine_worldgen::manyfold::shell_curve(chunk.generator_version).is_some() {
        return Vec3::Y;
    }
    let g = engine_worldgen::manyfold::acceleration_for(chunk.generator_version, at * chunk.voxel_meters);
    (-g).try_normalize().unwrap_or(Vec3::Y)
}

/// Offset in the flame's own axes. World up keeps the authored (x, height, z).
fn flame_offset(axis: Vec3, x: f32, y: f32, z: f32) -> Vec3 {
    if axis.dot(Vec3::Y) > 0.995 {
        return Vec3::new(x, y, z);
    }
    let side = axis.cross(if axis.z.abs() < 0.9 { Vec3::Z } else { Vec3::X }).normalize_or_zero();
    let binormal = side.cross(axis);
    side * x + axis * y + binormal * z
}

/// Shaft from the supporting face toward local up. `None` keeps the world-up mount.
fn gravity_torch_span(block: BlockId, up: Vec3) -> Option<(Vec3, Vec3, Vec3)> {
    let up = up.normalize_or_zero();
    if up.dot(Vec3::Y) > 0.995 {
        return None;
    }
    let support = block.torch_support_offset().map(|o| o.as_vec3()).unwrap_or(Vec3::NEG_Y);
    let floor = block.torch_shape() == BlockId::Torch || support.normalize_or_zero().dot(-up) > 0.7;
    if floor {
        let foot = Vec3::splat(0.5) - up * 0.44;
        let head = foot + up * 0.66;
        return Some((foot, head, head + up * 0.08));
    }
    let wall = support.normalize_or_zero();
    let foot = Vec3::splat(0.5) + wall * 0.42 - up * 0.08;
    let head = foot - wall * 0.16 + up * 0.40;
    Some((foot, head, head + (head - foot).normalize_or_zero() * 0.08))
}

pub(crate) fn placed_torch_flame(cell: IVec3, block: BlockId, scale: f32, generator: u32, manyfold: bool) -> glam::DVec3 {
    let up = if !manyfold && engine_worldgen::manyfold::shell_curve(generator).is_some() { Vec3::Y } else { (-engine_worldgen::manyfold::acceleration_for(generator, (cell.as_vec3() + Vec3::splat(0.5)) * scale))
        .try_normalize().unwrap_or(Vec3::Y) };
    let point = gravity_torch_span(block, up).map(|(_, _, flame)| flame).unwrap_or_else(|| match block.torch_shape() {
        BlockId::TorchWallNorth => Vec3::new(0.50, 0.70, 0.76) + Vec3::new(0.0, 0.40, -0.16).normalize() * 0.08,
        BlockId::TorchWallSouth => Vec3::new(0.50, 0.70, 0.24) + Vec3::new(0.0, 0.40, 0.16).normalize() * 0.08,
        BlockId::TorchWallWest => Vec3::new(0.76, 0.70, 0.50) + Vec3::new(-0.16, 0.40, 0.0).normalize() * 0.08,
        BlockId::TorchWallEast => Vec3::new(0.24, 0.70, 0.50) + Vec3::new(0.16, 0.40, 0.0).normalize() * 0.08,
        _ => Vec3::new(0.50, 0.80, 0.50),
    });
    let anchor = block.torch_anchor();
    (cell.as_dvec3() + anchor.as_dvec3()) * f64::from(scale) + (point - anchor).as_dvec3()
}

fn append_torch_mesh(mesh: &mut ChunkMesh, chunk_data: &GeneratedChunk, lod: u8, compact: bool, listed: Option<&[[i32; 3]]>) {
    let scan = || (0..CHUNK_SIZE).flat_map(|lz| (0..CHUNK_SIZE).flat_map(move |lx| (0..CHUNK_SIZE).map(move |ly| [lx, ly, lz])));
    let cells: Box<dyn Iterator<Item = [i32; 3]> + '_> = match listed {
        Some(list) => Box::new(list.iter().copied()),
        None => Box::new(scan()),
    };
    {
        {
            for local in cells {
                let block = mesh_block_at(chunk_data, local);
                if !block.is_torch() {
                    continue;
                }

                let world = world_pos_from_mesh_local(chunk_data, local);
                let base = world.as_vec3();
                let first_vertex = mesh.vertices.len();
                let mut surface = block.surface();
                // Keep the handle non-emissive; only the fuel and flames glow.
                surface.detail_strength = 0.0;
                let wood_color = prop_palette::OAK;
                let ember_color = [1.00, 0.44, 0.16];
                let flame_color = [1.00, 0.64, 0.26];
                let local_up = torch_local_up(chunk_data, base + Vec3::splat(0.5));
                let flame_axis = local_up;

                let (shaft_start, shaft_end, _) = if let Some((foot, head, flame)) = gravity_torch_span(block, local_up) {
                    (base + foot, base + head, base + flame)
                } else { match block.torch_shape() {
                    BlockId::Torch => (
                        base + Vec3::new(0.50, 0.06, 0.50),
                        base + Vec3::new(0.50, 0.72, 0.50),
                        base + Vec3::new(0.50, 0.80, 0.50),
                    ),
                    // Wall torches start almost flush with the supporting face and
                    // lean out only enough for the flame to clear the masonry. The
                    // previous mounts began 0.18 m from the wall, which read as a
                    // floating torch, especially beside thin voxel trims.
                    BlockId::TorchWallNorth => (
                        base + Vec3::new(0.50, 0.30, 0.92),
                        base + Vec3::new(0.50, 0.70, 0.76),
                        base + Vec3::new(0.50, 0.77, 0.73),
                    ),
                    BlockId::TorchWallSouth => (
                        base + Vec3::new(0.50, 0.30, 0.08),
                        base + Vec3::new(0.50, 0.70, 0.24),
                        base + Vec3::new(0.50, 0.77, 0.27),
                    ),
                    BlockId::TorchWallWest => (
                        base + Vec3::new(0.92, 0.30, 0.50),
                        base + Vec3::new(0.76, 0.70, 0.50),
                        base + Vec3::new(0.73, 0.77, 0.50),
                    ),
                    BlockId::TorchWallEast => (
                        base + Vec3::new(0.08, 0.30, 0.50),
                        base + Vec3::new(0.24, 0.70, 0.50),
                        base + Vec3::new(0.27, 0.77, 0.50),
                    ),
                    _ => continue,
                } };

                let axis = (shaft_end - shaft_start).normalize_or_zero();
                let flame_center = shaft_end + axis * 0.08;
                if compact || lod >= 2 {
                    emit_oriented_box(mesh, shaft_start, shaft_end, 0.035, wood_color, surface);
                }
                // Dense player builds must fit the minimum worker allowance.
                // Retain every handle and light position, replacing collar/ring
                // detail with a bounded emissive volume when the chunk exceeds its torch budget.
                if compact {
                    let mut flame = surface;
                    flame.detail_strength = -2.0;
                    let box_first = mesh.vertices.len();
                    emit_oriented_box(
                        mesh,
                        flame_center - flame_axis * 0.05,
                        flame_center + flame_axis * 0.20,
                        0.065,
                        flame_color,
                        flame,
                    );
                    // Lift the box by height so its top sways and its base stays put.
                    let box_bottom = flame_center - flame_axis * 0.05;
                    for vertex in &mut mesh.vertices[box_first..] {
                        let along = (Vec3::from_array(vertex.pos) - box_bottom).dot(flame_axis);
                        vertex.surface[3] = -2.0 - (along / 0.25).clamp(0.0, 1.0);
                    }
                    scale_torch_vertices(mesh, first_vertex, base, block, chunk_data.voxel_meters);
                    continue;
                }
                let mut metal = surface;
                metal.roughness = 0.38;
                metal.specular = 0.65;
                if lod < 2 {
                    if block.torch_shape() != BlockId::Torch {
                        let wall = block.torch_support_offset().unwrap().as_vec3();
                        let plate = base + Vec3::new(0.5, 0.38, 0.5) + wall * 0.475;
                        emit_oriented_box(
                            mesh,
                            plate - wall * 0.015,
                            plate + wall * 0.015,
                            0.105,
                            prop_palette::IRON,
                            metal,
                        );
                        emit_oriented_box(
                            mesh,
                            plate - wall * 0.02,
                            shaft_start + axis * 0.10,
                            0.028,
                            prop_palette::IRON,
                            metal,
                        );
                    }
                }
                if lod < 2 {
                    let helper=if axis.y.abs()>0.92 {Vec3::X} else {Vec3::Y};
                    let side=axis.cross(helper).normalize_or_zero();
                    let across=side.cross(axis).normalize_or_zero();
                    let length=(shaft_end-shaft_start).length();
                    for face in torch_flame::body(block.torch_tier().unwrap_or(0)).iter() {
                        let quad=face.corners.map(|p| {
                            let along=if p.y<0.72 {(p.y-0.72)*length/0.66} else {p.y-0.72};
                            (shaft_end+axis*along+side*p.x+across*p.z).to_array()
                        });
                        push_face(&mut mesh.vertices,&mut mesh.indices,quad,face.color,
                            normal_from_quad(quad),if face.metal {metal} else {surface},[1.0;4]);
                    }
                } else {
                    emit_oriented_box(mesh,shaft_end,flame_center,0.055,[0.18,0.105,0.065],surface);
                }
                let wick = torch_flame::wick();
                for (quads, color, is_wick) in [
                    (wick.as_slice(), ember_color, true),
                    (torch_flame::QUADS.as_slice(), flame_color, false),
                ] {
                    for local in quads {
                        let quad = local.map(|p| {
                            (flame_center + flame_offset(if is_wick { axis } else { flame_axis }, p.x, p.y, p.z)).to_array()
                        });
                        let first = mesh.vertices.len();
                        push_face(
                            &mut mesh.vertices, &mut mesh.indices, quad, color,
                            normal_from_quad(quad), surface, [1.0; 4],
                        );
                        for (vertex, &point) in mesh.vertices[first..].iter_mut().zip(local) {
                            let [x, z, tag] = torch_flame::fuel_surface(point, is_wick);
                            vertex.surface[0] = x;
                            vertex.surface[1] = z;
                            vertex.surface[3] = tag;
                        }
                    }
                }
                // Crossed spark quads rise from the sides of the fuel crown.
                let spark_hash = |spark: usize, k: f32| {
                    ((spark as f32 * 19.19 + k * 7.31 + base.x * 12.9898 + base.z * 78.233).sin()
                        * 43_758.547)
                        .fract()
                        .abs()
                };
                let mut spark_surface = surface;
                spark_surface.detail_strength = -4.0;
                for spark in 0..6 {
                    let seed = spark_hash(spark, 3.0);
                    let angle = (spark as f32 + seed * 0.4) * std::f32::consts::TAU / 6.0;
                    let center = flame_center + flame_offset(
                        flame_axis, angle.cos() * 0.066, 0.015, angle.sin() * 0.066,
                    );
                    for quad_kind in 0..2 {
                        let quad = torch_flame::spark_quad(quad_kind)
                            .map(|offset| (center + offset).to_array());
                        let quad_first = mesh.vertices.len();
                        push_face(
                            &mut mesh.vertices,
                            &mut mesh.indices,
                            quad,
                            torch_flame::SPARK_COLOR,
                            normal_from_quad(quad),
                            spark_surface,
                            [1.0; 4],
                        );
                        for (corner, vertex) in mesh.vertices[quad_first..].iter_mut().enumerate() {
                            vertex.ao_strength = (quad_kind * 4 + corner + 1) as f32 / 8.0;
                            vertex.surface[0] = seed;
                        }
                    }
                }
                scale_torch_vertices(mesh, first_vertex, base, block, chunk_data.voxel_meters);
            }
        }
    }
}

fn scale_torch_vertices(
    mesh: &mut ChunkMesh,
    first: usize,
    cell: Vec3,
    block: BlockId,
    scale: f32,
) {
    for vertex in &mut mesh.vertices[first..] {
        let local = Vec3::from_array(vertex.pos) - cell;
        vertex.pos = (block.torch_point_meters(cell, local, scale) / scale).to_array();
        if vertex.surface[3] < 0.0 {
            // Emissive parts can extend past their owning voxel at fine scales.
            // Store the offset back to the torch cell for the live flame lookup.
            let owner_offset = cell.as_ivec3() - Vec3::from_array(vertex.pos).floor().as_ivec3();
            let packed = owner_offset + IVec3::splat(8);
            // Integer part owns the extinguishing lookup; the fractional part
            // preserves the flame's local z coordinate. Never feed the packed
            // owner offset into the interpolated procedural fire field.
            let flame_z = if vertex.surface[3] > -3.5 {
                0.05 + 0.9 * ((vertex.surface[1] + 2.0) * 0.25).clamp(0.0, 1.0)
            } else { 0.0 };
            vertex.surface[1] = -1024.0 - (packed.x + 16 * packed.y + 256 * packed.z) as f32 - flame_z;
        }
    }
}

/// Level of a free water surface at voxel `p`: water with air directly above.
/// Submerged water (water above) returns `None`; its surface is the one above it.
fn free_water_level(f: water_motion::Fills, p: IVec3) -> Option<f32> {
    (f.is_water(p) && !f.is_water(p + IVec3::Y))
        .then(|| f.level(p))
}

/// Surface height above row `row`'s floor at lattice corner `(x, z)`: the mean
/// level of the free surfaces in the four voxel columns that touch the corner.
/// Every face sharing the corner computes the same value, so neighbouring
/// columns of different volume slope into each other instead of stepping in
/// 1/8 m terraces. Halo columns count, so chunks agree on their border corners.
fn water_corner_height(f: water_motion::Fills, x: i32, z: i32, row: i32) -> f32 {
    if let Some(ramp) = water_ramp_corner_height(f, x, z, row) {
        return ramp;
    }
    let (mut sum, mut count) = (0.0, 0u32);
    for (cx, cz) in [(x - 1, z - 1), (x, z - 1), (x - 1, z), (x, z)] {
        if let Some(level) = free_water_level(f, IVec3::new(cx, row, cz)) {
            sum += level;
            count += 1;
        }
    }
    if count == 0 {
        0.0
    } else {
        sum / count as f32
    }
}

/// Corner height above `row`'s floor where free surfaces one row apart meet,
/// so a one-voxel flow step meshes as a ramp instead of a vertical wall.
/// Columns are classified from rows `a..=a + 2` of the row pair alone, so both
/// cells at the corner compute the same height; at most one pair qualifies.
/// Deeper drops (waterfalls) return `None` and keep their wall.
fn water_ramp_corner_height(f: water_motion::Fills, x: i32, z: i32, row: i32) -> Option<f32> {
    let chunk = f.chunk;
    let water = |cx: i32, y: i32, cz: i32| f.is_water(IVec3::new(cx, y, cz));
    'pair: for a in [row - 1, row] {
        let (mut sum, mut count, mut low, mut high) = (0.0, 0u32, false, false);
        for (cx, cz) in [(x - 1, z - 1), (x, z - 1), (x - 1, z), (x, z)] {
            let top = if water(cx, a + 1, cz) {
                // Ramps join a continuous water column. A solid ledge or an
                // unsupported upper cell needs a separate spilling face.
                if !water(cx, a, cz) {
                    continue 'pair;
                }
                if water(cx, a + 2, cz) {
                    continue 'pair;
                }
                high = true;
                a + 1
            } else if water(cx, a, cz) {
                // Both fill views share the current blocks. Water that was
                // dry in the previous view leaves room for its old ramp.
                if !matches!(chunk.get_world(IVec3::new(cx, a + 1, cz)), BlockId::Air | BlockId::Water) {
                    continue 'pair;
                }
                low = true;
                a
            } else {
                continue;
            };
            let level = free_water_level(f, IVec3::new(cx, top, cz)).unwrap_or(0.0);
            sum += level + (top - row) as f32;
            count += 1;
        }
        if low && high {
            return Some(sum / count as f32);
        }
    }
    None
}

fn water_drain_rim(chunk: &GeneratedChunk, p: IVec3) -> bool {
    chunk.get_world(p) == BlockId::Water && chunk.get_world(p - IVec3::Y).is_opaque()
}

/// True when a free water surface sits one row above or below a neighbouring
/// free surface, which only the exact water mesher draws as a ramp. Both cells
/// test true, so a chunk whose partner cell lies in the halo still ramps.
pub(crate) fn has_water_flow_step(chunk: &GeneratedChunk, p: IVec3) -> bool {
    let water = |q: IVec3| chunk.get_world(q) == BlockId::Water;
    water(p)
        && !water(p + IVec3::Y)
        && [IVec3::X, -IVec3::X, IVec3::Z, -IVec3::Z].into_iter().any(|d| {
            let q = p + d;
            let lower = !water(q) && !chunk.get_world(q).is_opaque() && water(q - IVec3::Y);
            let upper = water(q) && water(q + IVec3::Y) && !water(q + IVec3::Y * 2);
            lower || upper
        })
}

/// Admission bound for exact water appended to a coarse solid mesh. A face
/// emits four vertices and six indices. Three times output bytes also covers
/// the old and new allocations overlapping during amortized Vec growth.
pub fn exact_water_mesh_bytes_upper_bound(chunk: &GeneratedChunk) -> usize {
    let row_stride = PADDED_CHUNK_SIZE as usize;
    let plane = row_stride * row_stride;
    let blocks = &chunk.blocks;
    let mut faces = 0usize;
    for y in 0..CHUNK_SIZE {
        for z in 0..CHUNK_SIZE {
            let start = GeneratedChunk::local_index(CHUNK_PAD, y + CHUNK_PAD, z + CHUNK_PAD);
            for i in start..start + CHUNK_SIZE as usize {
                if blocks[i] != BlockId::Water { continue; }
                // Each neighbor, including the cell above a side neighbor,
                // is within the one-voxel halo of this interior cell.
                let submerged = blocks[i + plane] == BlockId::Water;
                faces += usize::from(!submerged);
                faces += usize::from(blocks[i - plane].is_empty());
                if !submerged {
                    // A ramped free surface can rise above its voxel and need a
                    // wall on any side, including toward an opaque neighbour.
                    faces += 4;
                    // A draining surface can add one vertex and six indices.
                    if blocks[i - plane] == BlockId::Water
                        && [i + 1, i - 1, i + row_stride, i - row_stride].into_iter().any(|side| {
                            blocks[side] == BlockId::Water && blocks[side - plane].is_opaque()
                        })
                    {
                        faces += 1;
                    }
                    continue;
                }
                for side in [i + 1, i - 1, i + row_stride, i - row_stride] {
                    let neighbor = blocks[side];
                    if neighbor.is_opaque() { continue; }
                    // Two free surfaces share the exact same smoothed corner;
                    // a submerged neighbour reaches at least our top. Neither
                    // case emits an internal wall. Count possible flow steps.
                    if neighbor != BlockId::Water
                        || blocks[side + plane] != BlockId::Water
                    {
                        faces += 1;
                    }
                }
            }
        }
    }
    faces.saturating_mul(4 * std::mem::size_of::<Vertex3>() + 6 * std::mem::size_of::<u32>())
        .saturating_mul(3)
}

pub(crate) fn water_mesh(chunk: &GeneratedChunk) -> ChunkMesh {
    let mut mesh=ChunkMesh::empty();
    append_water_mesh(&mut mesh,chunk);
    memory::compact_finished_mesh(&mut mesh);
    mesh
}

fn append_water_mesh(mesh: &mut ChunkMesh, chunk: &GeneratedChunk) {
    append_water_mesh_skirts(mesh, chunk, false);
}

/// Water for an LOD build. `--far-coarse-lod-bias` (off by default) leaves out
/// the interior water-to-water walls at LOD 2 and above beyond 64 m. The tier
/// is the biased one, so a wet LOD 1 chunk past 64 m counts as LOD 2 here.
pub(crate) fn append_lod_water_mesh(mesh: &mut ChunkMesh, chunk: &GeneratedChunk, lod: u8) {
    let tier = memory::far_coarse_lod(chunk, lod);
    append_water_mesh_skirts(mesh, chunk, memory::far_water_skirts_skipped(chunk, tier));
}

/// Water mesh [(triangles, bytes)] with every wall, then with interior
/// water-to-water walls left out; for the headless A/B, touches no counters.
pub(crate) fn water_skirt_ab(chunk: &GeneratedChunk) -> [(u64, u64); 2] {
    let mut out = [(0u64, 0u64); 2];
    for (slot, skip) in out.iter_mut().zip([false, true]) {
        let mut mesh = ChunkMesh::empty();
        let mut skipped = 0usize;
        append_water_faces(&mut mesh, chunk, skip, &mut skipped);
        *slot = ((mesh.indices.len() / 3) as u64, memory::mesh_bytes(mesh.vertices.len(), mesh.indices.len()) as u64);
    }
    out
}

fn append_water_mesh_skirts(mesh: &mut ChunkMesh, chunk: &GeneratedChunk, skip_interior_skirts: bool) {
    let mut skipped_skirts = 0usize;
    append_water_faces(mesh, chunk, skip_interior_skirts, &mut skipped_skirts);
    memory::note_far_water_skirts_skipped(skipped_skirts);
}

/// Water rim-corner caches; cleared every row, so contents never carry over.
type WaterCornerMaps = (
    crate::fast_hash::FastMap<(i32, i32, i32), (glam::Vec2, [f32; 3])>,
    crate::fast_hash::FastMap<(i32, i32, i32), [f32; 2]>,
);

thread_local! {
    /// Per-worker water corner caches for coarse builds under `--coarse-mesh-scratch`.
    /// Bounded: holds at most one water layer's rim corners.
    static COARSE_WATER_SCRATCH: std::cell::Cell<Option<WaterCornerMaps>> = const { std::cell::Cell::new(None) };
}

/// Coarse-build water. `--coarse-mesh-scratch` (off by default) reuses this
/// worker's corner caches; faces are identical to `append_water_mesh`.
fn append_coarse_water_mesh(mesh: &mut ChunkMesh, chunk: &GeneratedChunk) {
    if !memory::coarse_mesh_scratch_enabled() {
        append_water_mesh(mesh, chunk);
        return;
    }
    let held = COARSE_WATER_SCRATCH.with(|cell| cell.take());
    memory::note_coarse_water_scratch(held.is_some());
    let (mut surface_corners, mut corner_heights) = held.unwrap_or_default();
    let mut skipped_skirts = 0usize;
    append_water_faces_with(mesh, chunk, false, &mut skipped_skirts, &mut surface_corners, &mut corner_heights);
    memory::note_far_water_skirts_skipped(skipped_skirts);
    surface_corners.clear();
    corner_heights.clear();
    COARSE_WATER_SCRATCH.with(|cell| cell.set(Some((surface_corners, corner_heights))));
}

fn append_water_faces(mesh: &mut ChunkMesh, chunk: &GeneratedChunk, skip_interior_skirts: bool, skipped_skirts: &mut usize) {
    let (mut surface_corners, mut corner_heights) = WaterCornerMaps::default();
    append_water_faces_with(mesh, chunk, skip_interior_skirts, skipped_skirts, &mut surface_corners, &mut corner_heights);
}

fn append_water_faces_with(
    mesh: &mut ChunkMesh,
    chunk: &GeneratedChunk,
    skip_interior_skirts: bool,
    skipped_skirts: &mut usize,
    surface_corners: &mut crate::fast_hash::FastMap<(i32, i32, i32), (glam::Vec2, [f32; 3])>,
    corner_heights: &mut crate::fast_hash::FastMap<(i32, i32, i32), [f32; 2]>,
) {
    const ROW: usize = PADDED_CHUNK_SIZE as usize;
    const PLANE: usize = ROW * ROW;
    // Corners of a unit cell in the order the top quad is emitted.
    const CELLS: [(i32, i32); 4] = [(0, 0), (0, 1), (1, 1), (1, 0)];
    let now = water_motion::Fills::now(chunk);
    let shown = water_motion::Fills::shown(chunk);
    let clock = chunk.water_motion.vertex_clock();
    let origin = chunk.chunk * CHUNK_SIZE;
    for y in 0..CHUNK_SIZE {
        surface_corners.clear();
        corner_heights.clear();
        // Top and side faces repeatedly ask for the same shared rim heights.
        // Keep at most the current row and the two adjoining rows of corners.
        let corner_heights = std::cell::RefCell::new(&mut *corner_heights);
        let height_at = |x, z, row| {
            *corner_heights.borrow_mut().entry((x, z, row)).or_insert_with(|| {
                let current = water_corner_height(now, x, z, row);
                [current, shown.map_or(current, |f| water_corner_height(f, x, z, row))]
            })
        };
        for z in 0..CHUNK_SIZE {
            let start = GeneratedChunk::local_index(1, y + 1, z + 1);
            let row = &chunk.blocks[start..start + CHUNK_SIZE as usize];
            for (x, &block) in row.iter().enumerate() {
                if block != BlockId::Water {
                    continue;
                }
                let p = origin + IVec3::new(x as i32, y, z);
                let index = start + x;
                let h = if chunk.blocks[index + PLANE] == BlockId::Water {
                    1.0
                } else {
                    free_water_height(chunk.water_fill(p))
                };
                // Surface height at a lattice corner. Submerged water is full height.
                let top_at = |frame: usize, cx: i32, cz: i32| {
                    if h >= 1.0 {
                        1.0
                    } else {
                        height_at(cx, cz, p.y)[frame]
                    }
                };
                // A free jet contracts below the lip. Both cells at a vertical
                // join use the same pair of rows, including across a chunk halo.
                let open_sides = |i: usize| [i - 1, i + 1, i - ROW, i + ROW].into_iter()
                    .all(|side| chunk.blocks[side] == BlockId::Air);
                let airborne = (h >= 1.0 || chunk.blocks[index - PLANE] == BlockId::Water)
                    && open_sides(index);
                let narrow_top = airborne && h >= 1.0 && open_sides(index + PLANE);
                let narrow_bottom = airborne && chunk.blocks[index - PLANE] == BlockId::Water
                    && open_sides(index - PLANE);
                let base = p.as_vec3();
                for (axis, stride) in [1, PLANE, ROW].into_iter().enumerate() {
                    for positive in [false, true] {
                        let mut offset = IVec3::ZERO;
                        offset[axis] = if positive { 1 } else { -1 };
                        let neighbor_index = if positive { index + stride } else { index - stride };
                        let neighbor = chunk.blocks[neighbor_index];
                        // Pull a spill away from the solid shaft wall and into
                        // the receiving water. A vertical face overlaps the rock.
                        let local_spill = axis != 1 && neighbor == BlockId::Air
                            && chunk.blocks[index - PLANE].is_opaque()
                            && chunk.blocks[neighbor_index - PLANE] == BlockId::Water;
                        let cascade_floor = if local_spill {
                            let receiving = p + offset - IVec3::Y;
                            Some(free_water_height(chunk.water_fill(receiving)) - 1.0)
                        } else if axis != 1 && neighbor == BlockId::Air
                            && chunk.blocks[index - PLANE].is_opaque()
                            && let Some(cfg) = chunk.flora_config
                            && p.y > cfg.water_level()
                            && let Some((bed, head)) = engine_worldgen::steady_water_column(&cfg, p.x, p.z)
                            && p.y > bed && (p.y as f32) < head
                            && let Some((_, pool)) = engine_worldgen::steady_water_column(
                                &cfg, p.x + offset.x, p.z + offset.z,
                            )
                            && pool < p.y as f32
                            // The padded row belongs to the chunk below. Its
                            // live voxel and fill are available even at the seam.
                            && pool.ceil() as i32 - 1 >= chunk.origin().y
                            && (pool.ceil() as i32..p.y).all(|y| {
                                chunk.get_world(IVec3::new(p.x + offset.x, y, p.z + offset.z)) == BlockId::Air
                            })
                            && chunk.get_world(IVec3::new(
                                p.x + offset.x, pool.ceil() as i32 - 1, p.z + offset.z,
                            )) == BlockId::Water
                        {
                            let receiving = IVec3::new(
                                p.x + offset.x, pool.ceil() as i32 - 1, p.z + offset.z,
                            );
                            Some((receiving.y - p.y) as f32
                                + free_water_height(chunk.water_fill(receiving)))
                        } else {
                            None
                        };
                        // Corners now, and where the previous mesh showed them.
                        let (rel, was): ([Vec3; 4], [Vec3; 4]) = if axis == 1 {
                            if positive {
                                // Water above: this voxel has no free surface.
                                if h >= 1.0 {
                                    continue;
                                }
                                let top = |frame| CELLS.map(|(i, j)| {
                                    Vec3::new(i as f32, top_at(frame, p.x + i, p.z + j), j as f32)
                                });
                                let rel = top(0);
                                (rel, shown.map_or(rel, |_| top(1)))
                            } else {
                                if !neighbor.is_empty() {
                                    continue;
                                }
                                let floor = CELLS.map(|(i, j)| Vec3::new(i as f32, 0.0, j as f32));
                                (floor, floor)
                            }
                        } else {
                            let above = chunk.blocks[neighbor_index + PLANE];
                            if neighbor.is_opaque() && above.is_opaque() {
                                continue;
                            }
                            // Far LOD bias: a wall between two water cells is a
                            // sub-cell step inside the body; drop it.
                            if skip_interior_skirts && neighbor == BlockId::Water {
                                *skipped_skirts += 1;
                                continue;
                            }
                            // The wall's foot is the neighbour's surface at the shared
                            // corners: its free level if it has one, the full voxel
                            // (or a ramp above it) if water sits above it, a lower
                            // neighbour's ramp where it rises into this row, and
                            // the floor if it is dry. Beside an opaque cell only a
                            // ramp risen above this voxel needs a wall.
                            let floor_at = |frame: usize, cx: i32, cz: i32| match neighbor {
                                n if n.is_opaque() => 1.0,
                                BlockId::Water if above != BlockId::Water => {
                                    height_at(cx, cz, p.y)[frame]
                                }
                                BlockId::Water
                                    if chunk.get_world(p + offset + IVec3::Y * 2)
                                        != BlockId::Water =>
                                {
                                    1.0 + height_at(cx, cz, p.y + 1)[frame]
                                }
                                BlockId::Water => 1.0,
                                BlockId::Air if let Some(floor) = cascade_floor => floor,
                                _ if chunk.blocks[neighbor_index - PLANE] == BlockId::Water => {
                                    (height_at(cx, cz, p.y - 1)[frame] - 1.0).max(0.0)
                                }
                                _ => 0.0,
                            };
                            let plane = if positive { 1 } else { 0 };
                            let (e0, e1) = if axis == 0 {
                                ((p.x + plane, p.z), (p.x + plane, p.z + 1))
                            } else {
                                ((p.x, p.z + plane), (p.x + 1, p.z + plane))
                            };
                            let wall = |frame| {
                                let (b0, b1) = (floor_at(frame, e0.0, e0.1), floor_at(frame, e1.0, e1.1));
                                let (t0, t1) = (top_at(frame, e0.0, e0.1), top_at(frame, e1.0, e1.1));
                                let pl = plane as f32;
                                let quad = if axis == 0 {
                                    [
                                        Vec3::new(pl, b0, 0.0),
                                        Vec3::new(pl, t0, 0.0),
                                        Vec3::new(pl, t1, 1.0),
                                        Vec3::new(pl, b1, 1.0),
                                    ]
                                } else {
                                    [
                                        Vec3::new(0.0, b0, pl),
                                        Vec3::new(1.0, b1, pl),
                                        Vec3::new(1.0, t1, pl),
                                        Vec3::new(0.0, t0, pl),
                                    ]
                                };
                                (quad, t0 <= b0 && t1 <= b1)
                            };
                            let (mut rel, shared) = wall(0);
                            if shared {
                                // Shared surface on both sides: no wall.
                                continue;
                            }
                            let mut was = shown.map_or(rel, |_| wall(1).0);
                            if let Some(floor) = cascade_floor.filter(|_| local_spill) {
                                let mouth = p + offset;
                                let along = if axis == 0 { IVec3::Z } else { IVec3::X };
                                let inset = (-floor * 0.35).min(0.25);
                                // Contributing edges of a shaft meet at the same
                                // inset corner. Open stretches keep a straight foot.
                                for (i, side) in [(0, -along), (if axis == 0 { 3 } else { 1 }, along)] {
                                    let mut inward = offset;
                                    if water_drain_rim(chunk, mouth + side) {
                                        inward -= side;
                                    }
                                    let shift = inward.as_vec3() * inset;
                                    rel[i] += shift;
                                    was[i] += shift;
                                }
                            }
                            (rel, was)
                        };
                        let (mut quad, was) = if positive {
                            (rel, was)
                        } else {
                            ([rel[3], rel[2], rel[1], rel[0]], [was[3], was[2], was[1], was[0]])
                        };
                        let first = mesh.vertices.len();
                        let shaped_jet = axis != 1 && (narrow_top || narrow_bottom);
                        if shaped_jet {
                            for corner in &mut quad {
                                if (narrow_top && corner.y >= 1.0) || (narrow_bottom && corner.y == 0.0) {
                                    corner.x = corner.x * 0.70 + 0.15;
                                    corner.z = corner.z * 0.70 + 0.15;
                                }
                            }
                        }
                        let normal = if local_spill || shaped_jet {
                            let a = (quad[1] - quad[0]).cross(quad[2] - quad[0]);
                            let b = (quad[2] - quad[0]).cross(quad[3] - quad[0]);
                            (a + b).normalize().to_array()
                        } else {
                            face_normal_from_axis(axis, positive)
                        };
                        push_face(
                            &mut mesh.vertices,
                            &mut mesh.indices,
                            quad.map(|c| (base + c).to_array()),
                            BlockId::Water.color(p),
                            normal,
                            BlockId::Water.surface(),
                            [1.0; 4],
                        );
                        if axis != 1 {
                            // Only wall vertices above their voxel floor are on the
                            // surface. A dry floor edge sits exactly at `base.y` and
                            // must stay put, while a wall top or a neighbour's
                            // water-level foot must follow the waves like the top.
                            for v in &mut mesh.vertices[first..] {
                                if v.pos[1] > base.y + 1e-4 {
                                    v.ao_strength = WATER_SURFACE_RIM_AO;
                                }
                            }
                        }
                        // Water sheets end at a dry bank and at the streaming
                        // handoff. Only aerate a wall with a confirmed receiver
                        // or a free jet, not an exposed side over empty space.
                        let falling = axis != 1
                            && neighbor.is_empty()
                            && (cascade_floor.is_some()
                                || airborne
                                || (chunk.blocks[index - PLANE] == BlockId::Water
                                    && chunk.blocks[neighbor_index - PLANE] == BlockId::Water));
                        for (v, (c, w)) in mesh.vertices[first..].iter_mut().zip(quad.iter().zip(&was)) {
                            let flow = if axis == 1 && positive {
                                let (cx, cz) = (p.x + c.x as i32, p.z + c.z as i32);
                                let (current, normal) = *surface_corners.entry((cx, cz, p.y)).or_insert_with(|| {
                                    let columns = [(cx - 1, cz - 1), (cx, cz - 1), (cx - 1, cz), (cx, cz)];
                                    let surface = columns.map(|(x, z)| now.column_surface(x, z, p.y));
                                    // Smooth the shared top, keeping large drops in the wall geometry.
                                    let rise = water_motion::corner_rise(surface, 1.0);
                                    let normal = Vec3::new(-rise.x, 1.0, -rise.y).normalize().to_array();
                                    if let Some(cfg) = chunk.flora_config
                                        && p.y > cfg.water_level()
                                    {
                                        let planned = columns.map(|(x, z)| {
                                            engine_worldgen::steady_water_column(&cfg, x, z)
                                                .filter(|(bed, head)| p.y > *bed && (*head - p.y as f32).abs() < 2.0)
                                                .map(|(_, head)| head)
                                        });
                                        let current = water_motion::corner_flow(planned);
                                        if let Some(head) = planned.into_iter().flatten().reduce(f32::max) {
                                            let downstream = engine_worldgen::geo::river_direction(
                                                &cfg, cfg.world_x(cx), cfg.world_z(cz), head * chunk.voxel_meters,
                                            );
                                            if downstream.length_squared() > 0.0 {
                                                let speed = current.dot(downstream).max(0.45);
                                                return (downstream * speed, normal);
                                            }
                                        }
                                        if current.length_squared() > 0.0 {
                                            return (current, normal);
                                        }
                                    }
                                    (water_motion::corner_flow(surface), normal)
                                });
                                v.normal = normal;
                                current
                            } else if falling {
                                glam::Vec2::new(0.0, -water_motion::FALL_SPEED)
                            } else {
                                glam::Vec2::ZERO
                            };
                            v.surface[0] = clock;
                            v.surface[1] = water_motion::pack(w.y - c.y, flow);
                        }
                        if axis == 1 && positive && chunk.blocks[index - PLANE] == BlockId::Water
                            && quad.iter().map(|v| v.y).sum::<f32>() * 0.25 > h + 1.0 / 32.0
                            && [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z].into_iter()
                                .any(|d| water_drain_rim(chunk, p + d))
                        {
                            // Keep the shared rim fixed, but pull the middle of
                            // the draining cell down to its actual fill height.
                            let mut center = mesh.vertices[first];
                            center.pos = (base + Vec3::new(0.5, h, 0.5)).to_array();
                            center.normal = Vec3::Y.to_array();
                            let old_height = shown.map_or(h, |f| {
                                if f.is_water(p) { f.level(p) }
                                else { was.iter().map(|v| v.y).sum::<f32>() * 0.25 }
                            });
                            center.surface[1] = water_motion::pack(old_height - h, glam::Vec2::ZERO);
                            mesh.vertices.push(center);
                            mesh.indices.truncate(mesh.indices.len() - 6);
                            let rim = first as u32;
                            let center = rim + 4;
                            for i in 0..4 {
                                mesh.indices.extend_from_slice(&[rim + i, rim + (i + 1) % 4, center]);
                            }
                        }
                    }
                }
            }
        }
    }
}

pub fn build_outline_vertices(block: IVec3, color: [f32; 4], expand: f32) -> Vec<LineVertex> {
    let x = block.x as f32 - expand;
    let y = block.y as f32 - expand;
    let z = block.z as f32 - expand;
    let s = 1.0 + 2.0 * expand;
    let p = [
        [x, y, z],
        [x + s, y, z],
        [x + s, y, z + s],
        [x, y, z + s],
        [x, y + s, z],
        [x + s, y + s, z],
        [x + s, y + s, z + s],
        [x, y + s, z + s],
    ];
    let edges = [
        (0, 1),
        (1, 2),
        (2, 3),
        (3, 0),
        (4, 5),
        (5, 6),
        (6, 7),
        (7, 4),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ];
    let mut out = Vec::new();
    for (a, b) in edges {
        out.push(LineVertex { pos: p[a], color });
        out.push(LineVertex { pos: p[b], color });
    }
    out
}

#[cfg(test)]
mod coarsened_winding {
    use super::*;
    use glam::Vec3;

    fn solid_chunk() -> GeneratedChunk {
        let count = (PADDED_CHUNK_SIZE * PADDED_CHUNK_SIZE * PADDED_CHUNK_SIZE) as usize;
        let mut chunk = GeneratedChunk::new(IVec3::ZERO, vec![BlockId::Air; count]);
        // Leave the one-voxel halo empty so the chunk shell is actually exposed.
        for z in 0..CHUNK_SIZE {
            for y in 0..CHUNK_SIZE {
                for x in 0..CHUNK_SIZE {
                    chunk.set_world(IVec3::new(x, y, z), BlockId::Stone);
                }
            }
        }
        chunk
    }

    #[test]
    fn coarsened_lod_faces_point_outward() {
        for lod in 1..=3 {
            let mesh = coarsened_mesh(&solid_chunk(), lod);
            assert!(mesh.indices.len() >= 3, "lod {lod} produced no triangles");
            let mut checked = 0u32;
            for tri in mesh.indices.chunks_exact(3) {
                let position = |index: u32| Vec3::from_array(mesh.vertices[index as usize].pos);
                let geometric = (position(tri[1]) - position(tri[0]))
                    .cross(position(tri[2]) - position(tri[0]));
                if geometric.length_squared() < 1e-8 {
                    continue;
                }
                let stored = Vec3::from_array(mesh.vertices[tri[0] as usize].normal);
                let align = geometric.normalize().dot(stored.normalize_or_zero());
                assert!(
                    align > 0.85,
                    "lod {lod} triangle is wound against its normal ({align})"
                );
                checked += 1;
            }
            assert!(checked > 0, "lod {lod} had no triangles with area");
        }
    }
}

#[cfg(test)]
mod coarse_vegetation_lod {
    use super::*;

    /// One broadleaf tree centred in an otherwise empty chunk on a stone floor.
    fn tree_chunk() -> GeneratedChunk {
        let count = (PADDED_CHUNK_SIZE * PADDED_CHUNK_SIZE * PADDED_CHUNK_SIZE) as usize;
        let mut chunk = GeneratedChunk::new(IVec3::ZERO, vec![BlockId::Air; count]);
        for z in -1..=CHUNK_SIZE {
            for x in -1..=CHUNK_SIZE {
                chunk.set_world(IVec3::new(x, 0, z), BlockId::Stone);
                let d = Vec3::new(x as f32 - 16.0, 0.0, z as f32 - 16.0).length();
                for y in 1..=CHUNK_SIZE {
                    if x == 16 && z == 16 && y <= 18 {
                        chunk.set_world(IVec3::new(x, y, z), BlockId::Log);
                    } else if d.hypot(y as f32 - 20.0) <= 5.5 {
                        chunk.set_world(IVec3::new(x, y, z), BlockId::Leaves);
                    }
                }
            }
        }
        chunk
    }

    fn face_area(mesh: &ChunkMesh, block_color: [f32; 3]) -> f32 {
        mesh.vertices
            .chunks_exact(4)
            .filter(|q| q[0].color == block_color)
            .map(|q| {
                let p = |i: usize| Vec3::from_array(q[i].pos);
                (p(1) - p(0)).cross(p(3) - p(0)).length()
            })
            .sum()
    }

    #[test]
    fn crowns_keep_their_size_and_trunks_survive() {
        let chunk = tree_chunk();
        let leaf_color = FaceMaterial::from_block(BlockId::Leaves, IVec3::ZERO).color();
        let full = face_area(&coarsened_mesh(&chunk, 1), leaf_color);
        // Area of a 5.5-voxel sphere is ~380; the old max filter grew lod 3 to
        // several times that.
        for lod in 1..=3 {
            let mesh = coarsened_mesh(&chunk, lod);
            let leaves = face_area(&mesh, leaf_color);
            println!("lod {lod}: leaf face area {leaves:.0} (lod 1 {full:.0})");
            assert!(
                leaves > 150.0 && leaves < 900.0,
                "lod {lod}: crown area {leaves}"
            );
            let has_wood = mesh
                .vertices
                .iter()
                .any(|v| v.color == FaceMaterial::from_block(BlockId::Log, IVec3::ZERO).color());
            assert!(has_wood || lod == 3, "lod {lod}: trunk vanished");
        }
    }
}

#[cfg(test)]
mod lod_speed {
    use super::*;
    use crate::fluid::VoxelScalePreset;
    use crate::world::{World, WorldType};
    use std::sync::atomic::AtomicBool;

    /// `cargo test --release lod_speed -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn coarsened_mesh_cost() {
        let cfg = World::with_seed(WorldType::Hills, VoxelScalePreset::OneMeter, 7).sample_config();
        let never = AtomicBool::new(false);
        let chunks: Vec<_> = (-3..3)
            .flat_map(|x| (-3..3).flat_map(move |z| (0..3).map(move |y| IVec3::new(x, y, z))))
            .map(|c| crate::world::generate_padded(&cfg, c, &never).unwrap())
            .filter(|c| c.blocks.iter().any(|b| b.is_opaque()))
            .collect();
        println!("{} solid chunks", chunks.len());
        for lod in 1..=3u8 {
            let start = std::time::Instant::now();
            let mut tris = 0;
            for c in &chunks {
                tris += coarsened_mesh(c, lod).indices.len() / 3;
            }
            let ms = start.elapsed().as_secs_f64() * 1e3 / chunks.len() as f64;
            println!("lod {lod}: {ms:.2} ms/chunk, {} tris/chunk", tris / chunks.len());
        }
    }
}

#[cfg(test)]
mod terrace_metric {
    use super::*;
    use crate::fluid::VoxelScalePreset;
    use crate::world::{World, WorldType};
    use std::sync::atomic::AtomicBool;

    /// `cargo test --release terrace_metric -- --ignored --nocapture`
    /// How far each LOD column's top sits from the true surface, in voxels.
    /// Stair-stepping shows up as a large mean and a bias above zero.
    #[test]
    #[ignore]
    fn lod_surface_error() {
        let cfg = World::with_seed(WorldType::Hills, VoxelScalePreset::OneMeter, 7).sample_config();
        let never = AtomicBool::new(false);
        for lod in 1..=3u8 {
            let step = 1i32 << lod;
            let (mut sum, mut abs_sum, mut n) = (0.0f32, 0.0f32, 0usize);
            for cz in -4..4 {
                for cx in -4..4 {
                for cy in 0..2 {
                    let chunk = crate::world::generate_padded(&cfg, IVec3::new(cx, cy, cz), &never).unwrap();
                    let origin = chunk.chunk * CHUNK_SIZE;
                    for z in 0..CHUNK_SIZE {
                        for x in 0..CHUNK_SIZE {
                            // True surface: highest opaque terrain voxel in this column.
                            let mut true_top = None;
                            for y in (0..CHUNK_SIZE).rev() {
                                let b = chunk.get_world(origin + IVec3::new(x, y, z));
                                if b.is_opaque() && !coarse_vegetation(b) {
                                    true_top = Some(y + 1);
                                    break;
                                }
                            }
                            // Surfaces on the chunk floor are owned by the chunk below.
                            let Some(true_top) = true_top.filter(|&t| t > 4) else { continue };
                            // Coarse surface: top of the highest solid coarse cell.
                            let cx0 = x / step;
                            let cz0 = z / step;
                            let mut coarse_top = None;
                            for cy in (0..CHUNK_SIZE / step).rev() {
                                let min = origin + IVec3::new(cx0 * step, cy * step, cz0 * step);
                                let tops = column_tops(&chunk);
                                if coarse_cell(&chunk, min, step)
                                    .filter(|b| b.is_liquid() || coarse_vegetation(*b) || terrain_reaches(&tops, cx0 * step, cz0 * step, step, cy * step))
                                    .is_some_and(|b| !coarse_vegetation(b))
                                {
                                    coarse_top = Some((cy + 1) * step);
                                    break;
                                }
                            }
                            let Some(coarse_top) = coarse_top else { continue };
                            let err = (coarse_top - true_top) as f32;
                            sum += err;
                            abs_sum += err.abs();
                            n += 1;
                        }
                    }
                }
            }
            }
            println!(
                "lod {lod}: {n} columns, bias {:+.2} vox, mean |err| {:.2} vox",
                sum / n as f32,
                abs_sum / n as f32
            );
        }
    }
}

#[cfg(test)]
mod water_depth_probe;
#[cfg(test)]
mod water_ramp_probe;
