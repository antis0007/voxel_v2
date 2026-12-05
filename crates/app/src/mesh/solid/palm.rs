//! Folded palm blades replace leaf cubes in the resident mesh. Each voxel
//! owns its geometry, so mining it or remeshing a chunk edge uses the same
//! one-cell halo as the rest of the terrain mesh.
use super::{BlockId, ChunkMesh, GeneratedChunk};
use crate::mesh::Vertex3;
use glam::{IVec3, Vec3};

pub(super) const VERTICES: usize = 18;
pub(super) const INDICES: usize = 48;

const AXES: [IVec3; 4] = [
    IVec3::X,
    IVec3::Z,
    IVec3::new(1, 0, 1),
    IVec3::new(1, 0, -1),
];

pub(super) fn append(
    mesh: &mut ChunkMesh,
    chunk: &GeneratedChunk,
    cell: IVec3,
    project: impl Fn(Vec3) -> Vec3,
) {
    let leaf = |offset| matches!(chunk.get_world(cell + offset), BlockId::PalmLeaves | BlockId::Log);
    let height = |step| [0, 1, -1].into_iter().find(|&y| leaf(step + IVec3::Y * y));
    // Match the blade to the neighbouring cells on its local frond. A sloping
    // neighbour takes the blade to the midpoint of the step across the grid.
    let (mut axis, mut from, mut to, mut best) = (AXES[0], None, None, 0);
    for step in AXES {
        let (before, after) = (height(-step), height(step));
        let score = 3 * i32::from(before.is_some()) + 3 * i32::from(after.is_some())
            + i32::from(before == Some(0)) + i32::from(after == Some(0));
        if score > best {
            (axis, from, to, best) = (step, before, after, score);
        }
    }
    let tangent = axis.as_vec3().normalize();
    let across = tangent.cross(Vec3::Y);
    let centre = cell.as_vec3() + Vec3::splat(0.5);
    let root = centre - axis.as_vec3() * 0.54 + Vec3::Y * from.unwrap_or(0) as f32 * 0.5;
    let tip = centre + axis.as_vec3() * 0.54 + Vec3::Y * to.unwrap_or(0) as f32 * 0.5;
    let slope = (tip - root).normalize();
    let top = across.cross(slope).normalize();
    let normals = [(top - across * 0.48).normalize(), top, (top + across * 0.48).normalize()];
    let tone = [0.91, 1.13, 0.95];
    // Carry the blade width across shared edges and taper at the free ends.
    let sections = [
        (root, if from.is_some() { 0.40 } else { 0.06 }),
        (centre, 0.49),
        (tip, if to.is_some() { 0.40 } else { 0.06 }),
    ];
    let block = BlockId::PalmLeaves;
    let surface = block.surface();
    let color = block.color(cell);
    for side in [1.0, -1.0] {
        let base = mesh.vertices.len() as u32;
        for (mid, half_width) in sections {
            let points = [mid - across * half_width, mid + Vec3::Y * (half_width * 0.46), mid + across * half_width];
            for ((point, normal), shade) in points.into_iter().zip(normals).zip(tone) {
                mesh.vertices.push(Vertex3 {
                    pos: project(point).to_array(),
                    normal: (normal * side).to_array(),
                    color: color.map(|value| value * shade),
                    surface: [surface.roughness, surface.specular, surface.shader_key(), surface.detail_strength],
                    ao_strength: surface.ao_strength,
                });
            }
        }
        for a in [0, 1, 3, 4] {
            for [i, j, k] in [[a, a + 1, a + 3], [a + 1, a + 4, a + 3]] {
                let [i, j, k] = if side > 0.0 { [i, j, k] } else { [i, k, j] };
                mesh.indices.extend([base + i, base + j, base + k]);
            }
        }
    }
}
