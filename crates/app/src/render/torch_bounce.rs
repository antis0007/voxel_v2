//! One diffuse bounce from cached, directly lit voxel faces. The rays are
//! independent of the view and only read materialized voxel data.
use super::{ChunkCache, TorchLight};
use crate::world::{BlockId, World, WorldSampleConfig, chunk_coord_from_world_block};
use glam::{IVec3, Vec3};
use std::time::{Duration, Instant};

const SOURCES: usize = 3;
const FACES_PER_SOURCE: usize = 4;
pub(super) const CAPACITY: usize = SOURCES * FACES_PER_SOURCE;
const UPDATE_INTERVAL: Duration = Duration::from_millis(80);
const REACH: f32 = 5.0;

#[derive(Clone, Copy, Default)]
pub(super) struct Patch {
    // Surface center (metres) and represented area (m²).
    pub position: [f32; 4],
    // Outgoing linear diffuse radiance and axis-normal index.
    pub radiance: [f32; 4],
}

#[derive(Default)]
pub(super) struct Cache {
    scene: Option<WorldSampleConfig>,
    sampled: Option<Instant>,
    scene_revision: (u64, u64),
    sources: [Option<TorchLight>; SOURCES],
    patches: [Patch; CAPACITY],
    count: usize,
}

impl Cache {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn update(
        &mut self,
        world: &World,
        chunks: &ChunkCache,
        held: Option<TorchLight>,
        lights: &[TorchLight],
    ) -> &[Patch] {
        let scene = world.sample_config();
        if self.scene != Some(scene) {
            self.clear();
            self.scene = Some(scene);
        }
        let mut sources = [None; SOURCES];
        for (slot, light) in sources.iter_mut().zip(
            held.into_iter().chain(lights.iter().copied())
                .filter(|light| light.flame && light.strength > 0.02),
        ) {
            *slot = Some(light);
        }
        if sources[0].is_none() {
            self.count = 0;
            self.sources = sources;
            return &[];
        }

        // Never leave a patch illuminated by a removed light, even between
        // updates. Moving sources are retraced only after a meaningful move.
        let membership_changed = self.sources.iter().zip(sources).any(|(a, b)| match (*a, b) {
            (Some(a), Some(b)) if a.moving == b.moving =>
                !a.moving && a.position != b.position,
            (None, None) => false,
            _ => true,
        });
        let moved = self.sources.iter().zip(sources).any(|(a, b)| {
            matches!((*a, b), (Some(a), Some(b))
                if a.position.distance_squared(b.position) > 0.08 * 0.08
                    || (a.strength - b.strength).abs() > 0.08)
        });
        let revision = (world.revision(), chunks.gpu_mesh_revision);
        let now = Instant::now();
        let refresh = self.sampled.is_none_or(|t| now.duration_since(t) >= UPDATE_INTERVAL)
            && (moved || self.scene_revision != revision || self.count == 0);
        if membership_changed || refresh {
            self.sampled = Some(now);
            self.sources = sources;
            self.scene_revision = revision;
            self.count = 0;
            for light in sources.into_iter().flatten() {
                let end = self.count + FACES_PER_SOURCE;
                self.count += trace(world, chunks, light, &mut self.patches[self.count..end]);
            }
        }
        &self.patches[..self.count]
    }
}

const DIRECTIONS: [Vec3; 14] = [
    Vec3::NEG_Y, Vec3::Y, Vec3::X, Vec3::NEG_X, Vec3::Z, Vec3::NEG_Z,
    Vec3::new(1.0, -0.65, 0.0), Vec3::new(-1.0, -0.65, 0.0),
    Vec3::new(0.0, -0.65, 1.0), Vec3::new(0.0, -0.65, -1.0),
    Vec3::new(1.0, 0.5, 1.0), Vec3::new(-1.0, 0.5, 1.0),
    Vec3::new(1.0, 0.5, -1.0), Vec3::new(-1.0, 0.5, -1.0),
];

fn trace(world: &World, chunks: &ChunkCache, light: TorchLight, out: &mut [Patch]) -> usize {
    let scale = world.voxel_scale.meters();
    let origin = light.position.as_dvec3() / f64::from(scale);
    let read = |p: IVec3| world.resident_block(p).or_else(|| {
        let coord = chunk_coord_from_world_block(p);
        chunks.cpu_chunks.get(&coord).map(|chunk| chunk.get_world(p))
    });
    let mut faces = [(IVec3::ZERO, IVec3::ZERO); DIRECTIONS.len()];
    let mut candidates = [(0.0_f32, IVec3::ZERO, IVec3::ZERO, Patch::default()); DIRECTIONS.len()];
    let mut len = 0;
    for direction in DIRECTIONS {
        let Some((cell, air)) = crate::world::raycast_loaded_block_precise(
            world, origin, direction, REACH.min(light.radius) / scale,
            |p| read(p).map(|block| if block.is_opaque() { block } else { BlockId::Air }),
        ) else { continue };
        let face = air - cell;
        if face.abs().element_sum() != 1 || faces[..len].contains(&(cell, face)) {
            continue;
        }
        let Some(block) = read(cell) else { continue };
        // Metals still occlude the ray. Their reflected energy belongs to the
        // specular path, outside this diffuse cache.
        if matches!(block, BlockId::CopperBlock | BlockId::TinBlock | BlockId::IronBlock
            | BlockId::BronzeBlock | BlockId::SteelBlock | BlockId::SteelPlate) {
            continue;
        }
        let n = face.as_vec3();
        let center = ((cell.as_dvec3() + 0.5 + n.as_dvec3() * 0.5) * f64::from(scale)).as_vec3();
        let to_light = light.position - center;
        let d2 = to_light.length_squared().max(0.01);
        let incidence = n.dot(to_light) / d2.sqrt();
        if incidence <= 0.0 { continue; }
        let cutoff = (1.0 - (d2 / light.radius.powi(2)).powi(2)).max(0.0);
        let incident = light.strength * cutoff * cutoff * incidence / (1.0 + 0.14 * d2);
        let albedo = Vec3::from_array(block.color(cell)).clamp(Vec3::ZERO, Vec3::ONE)
            .map(|c| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) });
        let radiance = albedo * Vec3::from_array(light.color) * (incident / std::f32::consts::PI);
        let axis = if face.x != 0 { 0 } else if face.y != 0 { 1 } else { 2 };
        let code = (axis * 2 + usize::from(face[axis] < 0)) as f32;
        let area = scale.powi(2).min(1.0);
        faces[len] = (cell, face);
        candidates[len] = (
            radiance.max_element() * area / (0.2 + d2 * 0.05),
            cell,
            face,
            Patch {
                position: (center + n * (scale * 0.035)).extend(area).to_array(),
                radiance: radiance.extend(code).to_array(),
            },
        );
        len += 1;
    }
    candidates[..len].sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
    let mut selected = [(IVec3::ZERO, IVec3::ZERO); FACES_PER_SOURCE];
    let mut count = 0;
    for &(_, cell, face, mut patch) in &candidates[..len] {
        // Nearby sample rays often land in the same floor patch. Keep one
        // representative before admitting a different part of the surface.
        if scale < 0.65 && selected[..count].iter().any(|&(other, normal)| {
            let offset = cell - other;
            normal == face && offset.dot(face) == 0 && offset.abs().max_element() <= 2
        }) {
            continue;
        }
        let Some(block) = read(cell) else { continue };
        // Enlarge a hit to a patch only where its neighbours have the same
        // exposed material and can see the flame. A single representative ray
        // can then carry their combined area to the receiver on the GPU.
        let tangents = if face.x != 0 { [IVec3::Y, IVec3::Z] }
            else if face.y != 0 { [IVec3::X, IVec3::Z] } else { [IVec3::X, IVec3::Y] };
        let mut area_cells = 1.0;
        if scale < 0.65 {
            for u in -1..=1 {
                for v in -1..=1 {
                    if u == 0 && v == 0 { continue; }
                    let neighbor = cell + tangents[0] * u + tangents[1] * v;
                    if read(neighbor) != Some(block)
                        || !read(neighbor + face).is_some_and(|b| !b.is_opaque())
                    {
                        continue;
                    }
                    let target = neighbor.as_dvec3() + 0.5 - origin;
                    if crate::world::raycast_loaded_block_precise(
                        world, origin, target.as_vec3(), target.length() as f32 + 0.02,
                        |p| read(p).map(|b| if b.is_opaque() { b } else { BlockId::Air }),
                    ).is_some_and(|(hit, previous)| hit == neighbor && previous - hit == face) {
                        area_cells += 1.0;
                    }
                }
            }
        }
        patch.position[3] = (area_cells * scale.powi(2)).min(1.0);
        out[count] = patch;
        selected[count] = (cell, face);
        count += 1;
        if count == out.len() { break; }
    }
    count
}
