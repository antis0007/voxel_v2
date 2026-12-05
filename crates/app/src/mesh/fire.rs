//! Resident fire silhouettes with shared edges between adjacent cells.
use super::{BlockId, ChunkMesh, GeneratedChunk, Vertex3};
use glam::{IVec3, Vec2, Vec3};
use std::sync::LazyLock;

static LEGACY_REVIEW: LazyLock<bool> =
    LazyLock::new(|| std::env::var_os("VOXEL_REVIEW_LEGACY_FIRE").is_some());
static DETAILED_REVIEW: LazyLock<bool> =
    LazyLock::new(|| std::env::var_os("VOXEL_REVIEW_DETAILED_FIRE").is_some());

pub(super) fn budget() -> (usize, usize) {
    if *DETAILED_REVIEW { (75, 414) } else { (9, 36) }
}

pub(super) fn enabled(lod: u8) -> bool {
    lod < 2 && !*LEGACY_REVIEW
}

fn fire_hash(cell: IVec3) -> u32 {
    let mut hash = (cell.x as u32).wrapping_mul(0x9e37_79b9)
        ^ (cell.y as u32).wrapping_mul(0x85eb_ca6b)
        ^ (cell.z as u32).wrapping_mul(0xc2b2_ae35);
    hash = (hash ^ (hash >> 16)).wrapping_mul(0x7feb_352d);
    hash ^ (hash >> 15)
}

pub(super) fn append(mesh: &mut ChunkMesh, chunk: &GeneratedChunk, cell: IVec3, project: impl Fn(Vec3) -> Vec3) {
    let neighbors = [IVec3::NEG_Z, IVec3::X, IVec3::Z, IVec3::NEG_X]
        .map(|side| chunk.get_world(cell + side) == BlockId::Fire);
    if neighbors.into_iter().any(|burning| burning) {
        append_connected(mesh, chunk, cell, neighbors, project);
        return;
    }
    if !*DETAILED_REVIEW {
        append_compact(mesh, cell, project);
        return;
    }
    let hash = fire_hash(cell);
    let seed = (hash & 1023) as f32 / 1024.0;
    let variation = ((hash >> 10) & 255) as f32 / 255.0;
    let origin = cell.as_vec3() + Vec3::new(0.5, 0.0, 0.5);
    // Three independently phased tongues for a standalone fire.
    for tongue in 0..3 {
        let phase = (seed + tongue as f32 * 0.381966).fract();
        let angle = phase * std::f32::consts::TAU;
        let offset = Vec3::new(angle.cos(), 0.0, angle.sin()) * if tongue == 0 { 0.0 } else { 0.24 };
        let height = if tongue == 0 { 1.08 } else { 0.73 + 0.24 * variation };
        let width = if tongue == 0 { 0.27 } else { 0.18 };
        append_tongue(mesh, origin + offset, phase, height, width, &project);
    }
}

fn append_compact(mesh: &mut ChunkMesh, cell: IVec3, project: impl Fn(Vec3) -> Vec3) {
    let hash = fire_hash(cell);
    let phase = (hash & 1023) as f32 / 1024.0;
    let variation = ((hash >> 10) & 255) as f32 / 255.0;
    let (sin, cos) = (phase * std::f32::consts::TAU).sin_cos();
    let facing = Vec2::new(cos, sin);
    let flank = Vec2::new(-sin, cos);
    let height = 0.76 + 0.16 * variation;
    let shoulder = 0.32 + 0.12 * variation;
    let mut points = [Vec3::ZERO; 8];
    for (i, direction) in [Vec2::X, Vec2::new(-0.5, 0.866), Vec2::new(-0.5, -0.866)]
        .into_iter().enumerate()
    {
        let radial = facing * direction.x + flank * direction.y;
        points[i] = Vec3::new(radial.x * 0.47, 0.008, radial.y * 0.47);
        points[i + 3] = Vec3::new(
            radial.x * 0.33 + facing.x * 0.035, shoulder + direction.y * 0.075,
            radial.y * 0.33 + facing.y * 0.035,
        );
    }
    points[6] = Vec3::new(-facing.x * 0.18, height, -facing.y * 0.18);
    let tip = facing * 0.24 - flank * 0.10;
    points[7] = Vec3::new(tip.x, height * 0.73, tip.y);
    let base = mesh.vertices.len() as u32;
    let origin = cell.as_vec3() + Vec3::new(0.5, 0.0, 0.5);
    let material = BlockId::Fire.surface();
    for point in points {
        mesh.vertices.push(Vertex3 {
            pos: project(origin + point).to_array(),
            color: [1.0, 0.32, 0.025],
            normal: Vec3::new(point.x, 0.12, point.z).normalize().to_array(),
            surface: [1.0, point.y, material.shader_key(), 4.0 + phase],
            ao_strength: material.ao_strength,
        });
    }
    const FACES: [u32; 36] = [
        0, 1, 2, 0, 3, 4, 0, 4, 1, 1, 4, 5, 1, 5, 2, 2, 5, 3, 2, 3, 0,
        3, 6, 4, 4, 6, 5, 5, 7, 3, 3, 7, 6, 6, 7, 5,
    ];
    mesh.indices.extend(FACES.map(|i| base + i));
}

fn append_tongue(mesh: &mut ChunkMesh, origin: Vec3, phase: f32, height: f32, width: f32, project: &impl Fn(Vec3) -> Vec3) {
    let material = BlockId::Fire.surface();
    let angle = phase * std::f32::consts::TAU;
    let facing = Vec2::new(angle.cos(), angle.sin());
    let base = mesh.vertices.len() as u32;
    let cross = Vec2::new(-facing.y, facing.x);
    for (level, radius) in [(0.0, 0.69), (0.25, 1.0), (0.55, 0.75), (0.79, 0.39), (1.0, 0.02)] {
        let bend = (facing * 0.22 + cross * (phase - 0.5) * 0.32) * level * level;
        for side in 0..5 {
            let a = side as f32 * std::f32::consts::TAU / 5.0;
            let radial = facing * a.cos() + cross * a.sin();
            let xz = (facing * a.cos() + cross * a.sin() * (0.42 + phase * 0.20))
                * width * radius + bend;
            let point = Vec3::new(xz.x, 0.008 + level * height, xz.y);
            mesh.vertices.push(Vertex3 {
                pos: project(origin + point).to_array(),
                color: [1.0, 0.32, 0.025],
                normal: Vec3::new(radial.x, 0.12, radial.y).normalize().to_array(),
                surface: [height, level, material.shader_key(), 3.0 + phase],
                ao_strength: material.ao_strength,
            });
        }
    }
    for ring in 0..4u32 {
        for side in 0..5u32 {
            let a = base + ring * 5 + side;
            let b = base + ring * 5 + (side + 1) % 5;
            mesh.indices.extend([a, a + 5, b + 5, a, b + 5, b]);
        }
    }
    for side in 1..4u32 {
        mesh.indices.extend([base, base + side, base + side + 1]);
        mesh.indices.extend([base + 20, base + 21 + side, base + 20 + side]);
    }
}

// Adjacent burning cells share boundary heights and omit hidden side walls.
fn append_connected(mesh: &mut ChunkMesh, chunk: &GeneratedChunk, cell: IVec3,
    neighbors: [bool; 4], project: impl Fn(Vec3) -> Vec3) {
    let detailed = *DETAILED_REVIEW;
    let tag = if detailed { 2.0 } else { 4.0 };
    let base = mesh.vertices.len() as u32;
    let material = BlockId::Fire.surface();
    let corners = [IVec3::ZERO, IVec3::X, IVec3::X + IVec3::Z, IVec3::Z];
    for ring in 0..2 {
        for corner in corners {
            let key = fire_hash(cell + corner);
            let phase = (key & 1023) as f32 / 1024.0;
            let height = if ring == 0 {
                0.008
            } else {
                let around = [IVec3::ZERO, IVec3::NEG_X, IVec3::NEG_X + IVec3::NEG_Z, IVec3::NEG_Z]
                    .map(|offset| chunk.get_world(cell + corner + offset) == BlockId::Fire);
                let joins = (0..4).filter(|&i| around[i] && around[(i + 1) % 4]).count();
                let (bottom, spread) = match (detailed, joins) {
                    (true, 0) => (0.018, 0.034),
                    (true, 1) => (0.054, 0.075),
                    (true, _) => (0.12, 0.11),
                    (false, 0) => (0.10, 0.14),
                    (false, 1) => (0.36, 0.23),
                    (false, _) => (0.61, 0.26),
                };
                bottom + phase * spread
            };
            let point = (cell + corner).as_vec3() + Vec3::Y * height;
            mesh.vertices.push(Vertex3 {
                pos: project(point).to_array(), color: [1.0, 0.32, 0.025],
                normal: Vec3::Y.to_array(),
                surface: [0.0, height, material.shader_key(), tag + phase],
                ao_strength: material.ao_strength,
            });
        }
    }
    let crest = fire_hash(cell + IVec3::Y);
    let phase = (crest & 1023) as f32 / 1024.0;
    let height = if detailed { 0.14 + phase * 0.12 } else { 0.86 + phase * phase * 1.18 };
    let x = 0.26 + ((crest >> 10) & 255) as f32 * (0.48 / 255.0);
    let z = 0.26 + ((crest >> 18) & 255) as f32 * (0.48 / 255.0);
    mesh.vertices.push(Vertex3 {
        pos: project(cell.as_vec3() + Vec3::new(x, height, z)).to_array(),
        color: [1.0, 0.32, 0.025], normal: Vec3::Y.to_array(),
        surface: [if detailed { 0.0 } else { 1.0 }, height, material.shader_key(), tag + phase],
        ao_strength: material.ao_strength,
    });
    for side in 0..4u32 {
        let next = (side + 1) % 4;
        mesh.indices.extend([base + 4 + side, base + 8, base + 4 + next]);
        if !neighbors[side as usize] {
            mesh.indices.extend([base + side, base + 4 + side, base + 4 + next,
                base + side, base + 4 + next, base + next]);
        }
    }
    if detailed {
        // Start inside the shared bed so the root stays attached to the fuel.
        let origin = cell.as_vec3() + Vec3::new(x, 0.045, z);
        let height = 0.81 + phase * 1.15;
        let width = 0.29 - phase * 0.10;
        append_tongue(mesh, origin, phase, height, width, &project);
    }
}
