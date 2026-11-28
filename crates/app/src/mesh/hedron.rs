//! Reconstruct the authored cut through the editable voxel samples.
use super::{BlockId, CHUNK_SIZE, ChunkMesh, GeneratedChunk, Vertex3};
use engine_worldgen::hedrons::{Hedron, column};
use glam::{IVec3, Vec3};

/// `surface[3]` of a cut vertex. world_shader.wgsl marks the cut (HEDRON_CUT_FLAG) from kind 22 with this value; a raw
/// crystal cube carries its material's detail strength (0.32) there, so the two never collide.
const CUT_TAG: f32 = 1.0;

/// The finishing pass in memory.rs packs sky visibility into every other vertex's `surface[3]`; a cut keeps its tag.
pub(super) fn is_cut(vertex: &Vertex3) -> bool {
    vertex.surface[3] == CUT_TAG && vertex.surface[2] % 64.0 == 22.0
}

pub(super) fn site(chunk: &GeneratedChunk, p: IVec3) -> Option<Hedron> {
    let h = column(chunk.material_config.as_ref()?, p.x, p.z)?;
    (h.material(p, chunk.voxel_meters) == Some(BlockId::Crystal)).then_some(h)
}

pub(super) fn enqueue(chunk: &GeneratedChunk, p: IVec3, cubes: &mut Vec<IVec3>) {
    let first = chunk.chunk * CHUNK_SIZE;
    for x in -1..=0 {
        for y in -1..=0 {
            for z in -1..=0 {
                let corner = p + IVec3::new(x, y, z);
                let local = corner - first;
                if local.min_element() >= 0 && local.max_element() < CHUNK_SIZE {
                    cubes.push(corner);
                }
            }
        }
    }
}

pub(super) fn append(
    mesh: &mut ChunkMesh, chunk: &GeneratedChunk, cubes: &[IVec3], project: impl Fn(Vec3) -> Vec3,
) {
    let Some(cfg) = chunk.material_config.as_ref() else { return };
    const TETS: [[usize; 4]; 6] = [[0,1,3,7], [0,3,2,7], [0,2,6,7], [0,6,4,7], [0,4,5,7], [0,5,1,7]];
    let material = BlockId::Crystal.surface();
    let vm = chunk.voxel_meters;
    for &corner in cubes {
        let cells: [IVec3; 8] = std::array::from_fn(|i| corner
            + IVec3::new((i & 1) as i32, ((i >> 1) & 1) as i32, (i >> 2) as i32));
        let Some((source, h)) = cells.iter().find_map(|&p| {
            if chunk.get_world(p) != BlockId::Crystal { return None; }
            site(chunk, p).map(|h| (p, h))
        }) else { continue };
        let Some(color) = crate::world::adventure::hedrons::voxel_tint(cfg, source) else { continue };
        let points = cells.map(|p| p.as_vec3() + Vec3::splat(0.5));
        let distance = cells.map(|p| h.surface_distance(p, vm, chunk.get_world(p) == BlockId::Crystal));
        if distance.iter().all(|d| *d > 0.0) || distance.iter().all(|d| *d < 0.0) { continue; }
        let edge = |a: usize, b: usize| points[a].lerp(points[b], distance[a] / (distance[a] - distance[b]));
        let mut triangle = |mut points: [Vec3; 3], toward: Vec3| {
            let normal = (points[1] - points[0]).cross(points[2] - points[0]).normalize_or_zero();
            if normal == Vec3::ZERO { return; }
            let normal = if normal.dot(toward) < 0.0 { points.swap(1, 2); -normal } else { normal };
            let first = mesh.vertices.len() as u32;
            for p in points {
                mesh.vertices.push(Vertex3 {
                    pos: project(p).to_array(), normal: normal.to_array(), color,
                    // Kind 22 uses this lane to distinguish the cut from a crystal cube.
                    surface: [material.roughness, material.specular, material.shader_key(), CUT_TAG],
                    ao_strength: material.ao_strength,
                });
            }
            mesh.indices.extend([first, first + 1, first + 2]);
        };
        // Mirror the tetrahedra into the crystal's absolute-coordinate octant.
        // Its max(|x|,|z|) ridges then follow tetrahedron faces, instead of
        // manufacturing a row of tiny bevels that multiply inside refraction.
        let octant = (corner.as_vec3() + Vec3::ONE).cmplt(h.centre(vm) / vm);
        let mirror = usize::from(octant.x) | (usize::from(octant.y) << 1) | (usize::from(octant.z) << 2);
        for tet in TETS.map(|tet| tet.map(|i| i ^ mirror)) {
            let mut inside = [0; 4];
            let mut outside = [0; 4];
            let (mut n, mut m) = (0, 0);
            for i in tet {
                if distance[i] < 0.0 { inside[n] = i; n += 1; }
                else { outside[m] = i; m += 1; }
            }
            if n == 0 || n == 4 { continue; }
            let toward = points[outside[0]] - points[inside[0]];
            match n {
                1 => triangle([edge(inside[0], outside[0]), edge(inside[0], outside[1]), edge(inside[0], outside[2])], toward),
                2 => {
                    let a = edge(inside[0], outside[0]);
                    let b = edge(inside[0], outside[1]);
                    let c = edge(inside[1], outside[1]);
                    let d = edge(inside[1], outside[0]);
                    triangle([a, b, c], toward);
                    triangle([a, c, d], toward);
                }
                _ => triangle([edge(inside[0], outside[0]), edge(inside[1], outside[0]), edge(inside[2], outside[0])], toward),
            }
        }
    }
}
