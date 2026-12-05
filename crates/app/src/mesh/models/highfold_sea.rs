//! A continuous sea beneath the Highfold. Fine tiles yield to published
//! water-level chunks (including edited empty chunks), never to CPU readiness.
use super::{Model, Vertex3};
use crate::{
    render::ChunkCache,
    world::{BlockId, World},
};
use glam::{IVec3, Vec3};

pub(super) fn draw(mesh: &mut Model, world: &World, eye: Vec3, chunks: &ChunkCache) {
    if world.world_type.realm() != Some(engine_voxel::RealmKind::Highfold) {
        return;
    }
    let vm = world.voxel_scale.meters();
    let tile = crate::world::CHUNK_SIZE as f32 * vm;
    let cx = (eye.x / tile).floor() as i32;
    let cz = (eye.z / tile).floor() as i32;
    let cy = ((engine_worldgen::highfold::SEA_M - vm) / tile).floor() as i32;
    let radius = (crate::render::render_distance_settings().view_distance_chunks + 3).max(16);
    let y = engine_worldgen::highfold::SEA_M / vm - crate::mesh::WATER_SURFACE_INSET;
    let mat = BlockId::Water.surface();
    let color = BlockId::Sand.color(IVec3::ZERO);
    let mut quad = |x: f32, z: f32, size: f32| {
        let points = [
            [x, y, z],
            [x, y, z + size],
            [x + size, y, z + size],
            [x + size, y, z],
        ];
        for i in [0, 1, 2, 0, 2, 3] {
            mesh.vertices.push(Vertex3 {
                pos: points[i],
                normal: [0.0, 1.0, 0.0],
                color,
                surface: [mat.roughness, mat.specular, mat.shader_key(), 26.0 / 16.0],
                ao_strength: 1.0,
            });
        }
    };
    for z in -radius..radius {
        for x in -radius..radius {
            let q = IVec3::new(cx + x, cy, cz + z);
            if chunks.published_revision(q).is_none() {
                quad(
                    (cx + x) as f32 * tile / vm,
                    (cz + z) as f32 * tile / vm,
                    tile / vm,
                );
            }
        }
    }
    // Four coarse bands share the exact fine perimeter; there is no radial
    // coverage approximation and no plane over a published edited chunk.
    let step = radius as f32 * tile;
    let reach = (8192.0 / step).ceil() as i32;
    for z in -reach..reach {
        for x in -reach..reach {
            if (-1..1).contains(&x) && (-1..1).contains(&z) {
                continue;
            }
            quad(
                (cx as f32 * tile + x as f32 * step) / vm,
                (cz as f32 * tile + z as f32 * step) / vm,
                step / vm,
            );
        }
    }
}
