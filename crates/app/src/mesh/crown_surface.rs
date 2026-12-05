//! Shape and shade the leaf shell from occupancy shared by adjoining faces.
use super::BlockId;
use glam::{IVec3, Vec3};

const CROSSINGS: [[f32; 3]; 256] = crossing_centres();

pub(super) fn applies(block: BlockId) -> bool {
    block.is_leaf_cutout() && block != BlockId::PalmLeaves
}

/// Distance tier for crown faces: true when this chunk should mesh its leaf
/// shell as flat greedy patches instead of one sculpted quad per voxel face.
/// The far-foliage cap already flattens crowns; `--thin-far-crown-surface`
/// does the same beyond 64 m without dropping leaf sprays. Off by default.
pub(super) fn flatten_far(chunk: &super::GeneratedChunk, far_foliage: bool) -> bool {
    far_foliage || super::memory::far_crown_thinned(chunk)
}

pub(super) struct CrownCorner {
    leaves: u8,
    touches_other_block: bool,
    touches_wood: bool,
}

impl CrownCorner {
    fn outward(&self) -> Vec3 {
        let mask = self.leaves;
        Vec3::new(
            (mask & 0x55).count_ones() as f32 - (mask & 0xaa).count_ones() as f32,
            (mask & 0x33).count_ones() as f32 - (mask & 0xcc).count_ones() as f32,
            (mask & 0x0f).count_ones() as f32 - (mask & 0xf0).count_ones() as f32,
        )
    }

    pub fn sample(corner: IVec3, step: i32, block_at: impl Fn(IVec3) -> BlockId) -> Self {
        let mut sample = Self {
            leaves: 0,
            touches_other_block: false,
            touches_wood: false,
        };
        for i in 0..8 {
            let block = block_at(corner + (octant(i) - IVec3::ONE) * step);
            if applies(block) {
                sample.leaves |= 1 << i;
            } else if block != BlockId::Air {
                sample.touches_other_block = true;
                sample.touches_wood |= matches!(block, BlockId::Log | BlockId::GloamingLog);
            }
        }
        sample
    }

    pub fn offset(&self, corner: IVec3, step: i32, voxel_meters: f32) -> Vec3 {
        // Fine voxels already describe the crown. Averaging their corners a
        // second time melts the small steps into rounded, inflated lobes.
        // Keep their authored lattice; coarse worlds retain the existing relief.
        let shape_gain = ((voxel_meters - 0.5) * 2.0).clamp(0.0, 1.0);
        if shape_gain == 0.0 || on_chunk_rim(corner) || self.touches_other_block {
            return Vec3::ZERO;
        }
        let offset = Vec3::from_array(CROSSINGS[self.leaves as usize]) * step as f32;
        let relief = if step == 1 {
            // Opposing octants give a shared outward direction even when all
            // crossing centres lie on the same plane. Bend that plane at its
            // existing corners so neighbouring leaf faces still meet exactly.
            let key = (corner.x as u32).wrapping_mul(0x9e37_79b9)
                ^ (corner.y as u32).wrapping_mul(0x85eb_ca6b)
                ^ (corner.z as u32).wrapping_mul(0xc2b2_ae35);
            let hash = (key ^ (key >> 16)).wrapping_mul(0x7feb_352d);
            let variation = (hash >> 24) as f32 * (0.16 / 255.0) - 0.08;
            self.outward() * variation
        } else {
            Vec3::ZERO
        };
        // Stay on the same side of each face's texture-plane rounding boundary.
        (offset + relief).clamp(Vec3::splat(-0.44), Vec3::splat(0.44)) * shape_gain
    }

    pub fn shade(&self, vertex: &mut super::Vertex3, smooth_normal: bool) {
        // Adjacent faces share the same occupancy at a corner. Using its
        // gradient for lighting keeps sunlight and paint from following the
        // axis-aligned voxel face boundaries through a continuous blade.
        if smooth_normal && let Some(normal) = self.outward().try_normalize() {
            vertex.normal = normal.to_array();
        }
        // Shared corners grade from an isolated tip to a buried corner.
        // Touching a log also gives full support, even around a thin twig.
        let level = if self.touches_wood {
            6
        } else {
            self.leaves.count_ones().saturating_sub(1).min(6)
        };
        // The magnitude of surface.y stores one two-unit band per density
        // level, plus the original specular gain in [0, 1].
        // The world vertex shader removes the density before resolving specular.
        vertex.surface[1] = -(2.0 + 2.0 * level as f32 + vertex.surface[1].clamp(0.0, 1.0));
    }
}

pub(super) fn on_chunk_rim(corner: IVec3) -> bool {
    // Fine and reduced meshes use different occupancy. Their shared rim,
    // including corners along the edge of a support block, stays on the grid.
    corner.min_element() == 0 || corner.max_element() == super::CHUNK_SIZE
}

const fn octant(index: i32) -> IVec3 {
    IVec3::new(index & 1, (index >> 1) & 1, index >> 2)
}

// Average the midpoints of the twelve edges between adjacent cell centres.
// Coplanar patterns cancel out. Bake the 256 configurations at compile time.
const fn crossing_centres() -> [[f32; 3]; 256] {
    let mut offsets = [[0.0; 3]; 256];
    let mut mask = 1;
    while mask < 255 {
        let mut sum = [0; 3];
        let mut count = 0;
        let mut axis = 1;
        while axis < 8 {
            let mut i = 0;
            while i < 8 {
                if i & axis == 0 && ((mask >> i) ^ (mask >> (i | axis))) & 1 != 0 {
                    let a = octant(i);
                    let b = octant(i | axis);
                    sum[0] += a.x + b.x - 1;
                    sum[1] += a.y + b.y - 1;
                    sum[2] += a.z + b.z - 1;
                    count += 1;
                }
                i += 1;
            }
            axis <<= 1;
        }
        let scale = 0.50 / count as f32;
        offsets[mask] = [sum[0] as f32 * scale, sum[1] as f32 * scale, sum[2] as f32 * scale];
        mask += 1;
    }
    offsets
}
