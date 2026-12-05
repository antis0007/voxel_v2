//! Rooted foliage silhouettes, collected while the solid mesher finds exposed faces.
use super::{ChunkMesh, GeneratedChunk, Vertex3};
use crate::{foliage, world::BlockId};
use glam::{IVec3, Vec3};

// One tapered blade in (width, length) coordinates. The same outline
// supplies the colour and shadow passes.
const OUTLINE: [(f32, f32); 6] = [
    (0.0, 0.0), (-0.82, 0.37), (-0.68, 0.69),
    (0.12, 1.0), (0.73, 0.62), (0.90, 0.33),
];
const VERTICES: usize = OUTLINE.len() * 2;
const INDICES: usize = (OUTLINE.len() - 2) * 6;
const MAX_SPRAYS: usize = 800;
const MAX_INTERIOR_BLADES: usize = 192;
const REDUCED_SPRAYS: usize = 240;
const REDUCED_INTERIOR_BLADES: usize = 64;
const CARDINAL: [IVec3; 6] = [IVec3::NEG_X, IVec3::X, IVec3::NEG_Y, IVec3::Y, IVec3::NEG_Z, IVec3::Z];

fn caps() -> (usize, usize) {
    match super::ground_detail::ground_detail() {
        super::ground_detail::GroundDetail::Full => (MAX_SPRAYS, MAX_INTERIOR_BLADES),
        super::ground_detail::GroundDetail::Reduced => (REDUCED_SPRAYS, REDUCED_INTERIOR_BLADES),
        super::ground_detail::GroundDetail::Off => (0, 0),
    }
}

struct Spray {
    hash: u32,
    cell: IVec3,
    axis: u8,
    positive: bool,
    block: BlockId,
    style: &'static foliage::Fringe,
    inside: bool,
}

#[derive(Default)]
pub(super) struct SprayPlan {
    items: Vec<Spray>,
    interior: Vec<Spray>,
    /// Chunk is past the far-foliage cap: keep solid leaf faces, drop sprays.
    far_capped: bool,
}

thread_local! {
    /// Per-worker spray staging reused under `--mesh-scratch-pool`.
    static SPRAY_SCRATCH: std::cell::Cell<Option<(Vec<Spray>, Vec<Spray>)>> = const { std::cell::Cell::new(None) };
}

/// Held spray staging above this many bytes is released instead of kept;
/// trimming keeps each list under twice its cap, so this covers a full chunk.
const SPRAY_SCRATCH_KEEP: usize = (4 * MAX_SPRAYS + 4 * MAX_INTERIOR_BLADES) * std::mem::size_of::<Spray>();

fn spray_bytes(v: &Vec<Spray>) -> usize {
    v.capacity() * std::mem::size_of::<Spray>()
}

impl Drop for SprayPlan {
    fn drop(&mut self) {
        if !super::memory::scratch_pool_enabled() {
            return;
        }
        let mut items = std::mem::take(&mut self.items);
        let mut interior = std::mem::take(&mut self.interior);
        items.clear();
        interior.clear();
        let bytes = spray_bytes(&items) + spray_bytes(&interior);
        if super::memory::note_foliage_scratch_kept(bytes, SPRAY_SCRATCH_KEEP) {
            SPRAY_SCRATCH.with(|s| s.set(Some((items, interior))));
        }
    }
}

fn hash(p: IVec3, face: u32) -> u32 {
    let mut h = (p.x as u32).wrapping_mul(0x9e37_79b9)
        ^ (p.y as u32).wrapping_mul(0x85eb_ca6b)
        ^ (p.z as u32).wrapping_mul(0xc2b2_ae35)
        ^ (face + 1).wrapping_mul(0x27d4_eb2f);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^ (h >> 12)
}

fn unit(h: u32, shift: u32) -> f32 {
    ((h >> shift) & 255) as f32 / 255.0
}

impl SprayPlan {
    /// A plan that drops its sprays at `finish` when `far_capped` is set.
    pub fn with_far_cap(far_capped: bool) -> Self {
        if !super::memory::scratch_pool_enabled() {
            return Self { items: Vec::new(), interior: Vec::new(), far_capped };
        }
        // Reused staging only: selection and output order are unchanged.
        let (mut items, mut interior) = SPRAY_SCRATCH.with(|s| s.take()).unwrap_or_default();
        super::memory::note_foliage_scratch_taken(spray_bytes(&items) + spray_bytes(&interior));
        items.clear();
        interior.clear();
        Self { items, interior, far_capped }
    }

    pub fn consider(&mut self, cell: IVec3, axis: usize, positive: bool, block: BlockId, scale: f32) {
        let (max_sprays, _) = caps();
        if max_sprays == 0 { return; }
        let Some(style) = foliage::fringe(block) else { return };
        let hash = hash(cell, axis as u32 * 2 + u32::from(positive));
        let density = if scale > 0.6 { 0.28 } else if scale > 0.3 { 0.25 } else { 0.21 };
        let density = if axis == 1 { density * 0.35 } else { density };
        if ((hash >> 22) as f32) >= density * 1024.0 {
            return;
        }
        self.items.push(Spray { hash, cell, axis: axis as u8, positive, block, style, inside: false });
        if self.items.len() >= 2 * max_sprays {
            Self::trim(&mut self.items, max_sprays);
        }
    }

    pub fn consider_interior(&mut self, chunk: &GeneratedChunk, cell: IVec3, block: BlockId) {
        let (_, max_interior) = caps();
        if max_interior == 0 { return; }
        let Some(style) = foliage::fringe(block) else { return };
        let seed = hash(cell, 6);
        // Reject most cells before touching their neighbours. Give the sites
        // backed by wood first pick of the separate, fixed interior budget.
        if seed & 3 != 0 { return; }
        let neighbours = CARDINAL.map(|direction| chunk.get_world(cell + direction));
        let wood = neighbours.iter().any(|&near| matches!(near, BlockId::Log | BlockId::GloamingLog));
        let leaves = neighbours.iter().filter(|near| near.is_leaf_cutout()).count();
        if !wood && (seed & 7 != 0 || leaves < 3) { return; }
        let first = ((seed >> 3) % 6) as usize;
        for i in 0..2 {
            // The two blades grow across different axes from opposite
            // offsets in the occupied leaf cell.
            let face = (first + i * 3 + 1) % 6;
            let variation = hash(cell, 7 + i as u32);
            let rank = (variation & 0x7fff_ffff) | (u32::from(!wood) << 31);
            self.interior.push(Spray {
                hash: rank, cell, axis: (face / 2) as u8, positive: face % 2 != 0,
                block, style, inside: true,
            });
        }
        if self.interior.len() >= 2 * max_interior {
            Self::trim(&mut self.interior, max_interior);
        }
    }

    fn trim(sprays: &mut Vec<Spray>, limit: usize) {
        if limit == 0 {
            sprays.clear();
        } else if sprays.len() > limit {
            sprays.select_nth_unstable_by_key(limit, |spray| spray.hash);
            sprays.truncate(limit);
        }
    }

    pub fn finish(&mut self) {
        let (max_sprays, max_interior) = caps();
        Self::trim(&mut self.items, max_sprays);
        Self::trim(&mut self.interior, max_interior);
        if self.far_capped {
            // Selection ran as usual so the saving is exact; the solid
            // foliage faces are meshed elsewhere and stay.
            super::memory::note_foliage_skipped(self.vertices(), self.indices());
            self.items.clear();
            self.interior.clear();
        }
    }

    pub fn vertices(&self) -> usize {
        (self.items.len() + self.interior.len()) * VERTICES
    }

    pub fn indices(&self) -> usize {
        (self.items.len() + self.interior.len()) * INDICES
    }

    pub fn append(&self, mesh: &mut ChunkMesh, scale: f32, project: impl Fn(Vec3) -> Vec3) {
        for s in self.items.iter().chain(&self.interior) {
            let face = Vec3::from_array(super::face_normal_from_axis(s.axis as usize, s.positive));
            let u = if s.axis == 1 { Vec3::X } else { face.cross(Vec3::Y) };
            let v = face.cross(u);
            let yaw = unit(s.hash, 0) * std::f32::consts::TAU;
            let (sin, cos) = yaw.sin_cos();
            let across = u * cos + v * sin;
            let bend = face.cross(across);
            // Keep the blade in the crown shell with just the tip exposed.
            // A physical length limit keeps metre voxels from growing huge leaves.
            let length = if s.inside {
                (s.style.length_m / scale).min(0.85) * (0.88 + unit(s.hash, 8) * 0.17)
            } else {
                (s.style.length_m / scale).min(0.51) * (0.83 + unit(s.hash, 8) * 0.20)
            };
            let root_depth = if s.inside { -0.22 } else { 0.32 };
            let root = s.cell.as_vec3() + Vec3::splat(0.5) + face * root_depth
                + u * ((unit(s.hash, 11) - 0.5) * 0.28)
                + v * ((unit(s.hash, 14) - 0.5) * 0.28);
            let spread = if s.hash & 1 == 0 { -1.0 } else { 1.0 };
            let points = OUTLINE.map(|(x, y)| {
                project(root + length * (across * (x * s.style.width + y * y * 0.13 * spread)
                    + face * (y * (0.88 - 0.14 * y))
                    + bend * (y * 0.45 + y * y * s.style.curl)))
            });
            let normal = (points[1] - points[0]).cross(points[OUTLINE.len() - 1] - points[0])
                .normalize_or(face.cross(across));
            let color = s.block.color(s.cell);
            let surface = s.block.surface();
            // Keep the block key for species and tint, and reuse the synchronized
            // tuft wind path for the colour and shadow vertices.
            let key = (surface.material_id * 64 + crate::material::terrain_family::TUFT) as f32;
            for side in [1.0, -1.0] {
                let base = mesh.vertices.len() as u32;
                for (point, (x, y)) in points.into_iter().zip(OUTLINE) {
                    let shelter = if s.inside { 0.79 + y * 0.08 } else { 1.0 };
                    let shade = shelter
                        * (0.83 + 0.09 * y + 0.03 * x * spread + unit(s.hash, 20) * 0.07)
                        * if side > 0.0 { 1.0 } else { 0.94 };
                    mesh.vertices.push(Vertex3 {
                        pos: point.to_array(),
                        color: color.map(|channel| channel * shade),
                        normal: (normal * side).to_array(),
                        surface: [surface.roughness, y * length * scale * 0.55, key, 0.0],
                        ao_strength: 0.91,
                    });
                }
                for i in 1..OUTLINE.len() as u32 - 1 {
                    let edge = if side > 0.0 { [i, i + 1] } else { [i + 1, i] };
                    mesh.indices.extend([base, base + edge[0], base + edge[1]]);
                }
            }
        }
    }
}
