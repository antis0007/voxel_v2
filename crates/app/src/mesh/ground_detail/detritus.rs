//! Seeded forest-floor debris owned by its supporting terrain column.
use super::{
    B, Blades, ChunkMesh, Column, Detail, GeneratedChunk, IVec3, Kind, Vec3, Vertex3,
    blades::LITTER_RADIUS, plant_anchor, rehash,
};

pub(super) const VERTICES: usize = 2 * 24;
pub(super) const INDICES: usize = 2 * 36;
const MAX_LITTER_CLUSTERS: u32 = 5;

fn roll(seed: u32) -> f32 {
    (seed & 65535) as f32 / 65536.0
}

fn endpoints(hash: u32, growth: f32) -> [(Vec3, Vec3); 2] {
    let angle = roll(hash.rotate_left(16)) * std::f32::consts::TAU;
    let (sin, cos) = angle.sin_cos();
    let long = Vec3::new(cos, 0.0, sin);
    let spread = 0.45 + 0.45 * roll(hash);
    let side = if hash & 1 == 0 { spread } else { -spread };
    let joint = long * ((roll(hash.rotate_left(8)) - 0.5) * 0.22);
    let fork = joint + (long * (1.0 - spread * 0.5) + Vec3::Y.cross(long) * side) * 0.16;
    [
        (long * (-0.28 * growth), long * (0.28 * growth)),
        (joint * growth, fork * growth),
    ]
}

pub(super) fn forest_floor(b: B) -> bool {
    matches!(b, B::Grass | B::Dirt | B::GroveMoss | B::FungalSoil)
}

/// The largest debris reaches at most one cell outside its owner, even at
/// quarter-metre scale. Check the whole footprint, including diagonal cells.
pub(super) fn supported(chunk: &GeneratedChunk, ground: IVec3, x: f32, z: f32, radius: f32) -> bool {
    let lo_x = (x - radius).floor() as i32;
    let hi_x = (x + radius).floor() as i32;
    let lo_z = (z - radius).floor() as i32;
    let hi_z = (z + radius).floor() as i32;
    for dz in lo_z..=hi_z {
        for dx in lo_x..=hi_x {
            if dx == 0 && dz == 0 {
                continue;
            }
            let floor = ground + IVec3::new(dx, 0, dz);
            if !forest_floor(chunk.get_world(floor)) || chunk.get_world(floor + IVec3::Y) != B::Air
            {
                return false;
            }
        }
    }
    true
}

pub(super) fn plan(
    chunk: &GeneratedChunk,
    out: &mut Vec<Detail>,
    p: IVec3,
    hash: u32,
    c: &Column,
    wet: f32,
    disturbance: f32,
    steps: f32,
) {
    if wet >= 0.7 || disturbance >= 0.4 || steps >= 0.75 {
        return;
    }
    let scale = chunk.voxel_meters;
    let shedding = c.leaf_fall.max(c.needles);
    let density =
        (1.75 * shedding + 1.15 * c.root * shedding + 1.35 * c.rainforest + 0.65 * c.needles)
            * (0.40 + 1.25 * c.local)
            * (1.0 - disturbance - 0.55 * wet)
            * (1.0 - steps);
    let litter = rehash(hash, 77);
    let count = ((density * scale * scale + roll(litter)).floor() as u32).min(MAX_LITTER_CLUSTERS);
    for i in 0..count {
        let h = rehash(litter, i + 1);
        let x = 0.30 + roll(h) * 0.40;
        let z = 0.30 + roll(h.rotate_left(16)) * 0.40;
        if !supported(chunk, p, x, z, LITTER_RADIUS / scale) {
            continue;
        }
        let (kind, color, growth) =
            if roll(h.rotate_left(7)) * (c.needles + c.leaf_fall) < c.needles {
                (Blades::Needles, [0.40, 0.30, 0.20], 0.75 + 0.35 * c.local)
            } else if c.rainforest > 0.4 {
                (Blades::Litter, [0.27, 0.25, 0.12], 0.95 + 0.15 * c.colony)
            } else {
                (Blades::Litter, [0.58, 0.33, 0.14], 0.62 + 0.35 * c.colony)
            };
        out.push(Detail {
            p: p.as_vec3() + Vec3::new(x, 1.0, z),
            hash: h,
            kind: Kind::Clump(kind),
            color,
            pigment: 0.91 + 0.15 * c.dry - 0.20 * wet,
            growth,
            dry: 0.0,
        });
    }

    let h = rehash(hash, 10_919);
    let growth = 0.68 + roll(h) * 0.52;
    if steps <= 0.25
        && wet < 0.35
        && c.wood_fall > 0.34
        && roll(h.rotate_left(7)) < 0.12 + c.wood_fall * 0.40 + c.local * 0.23
        && plant_anchor(p, scale, 2.6, 92_923)
        && supported(chunk, p, 0.5, 0.5, 0.31 * growth / scale)
    {
        out.push(Detail {
            p: p.as_vec3() + Vec3::new(0.5, 1.0, 0.5),
            hash: h,
            kind: Kind::Deadwood,
            color: [0.36, 0.25, 0.16],
            pigment: 1.0,
            growth,
            dry: 0.0,
        });
    }
}

pub(super) fn append(mesh: &mut ChunkMesh, d: &Detail, scale: f32) {
    for (index, (a, b)) in endpoints(d.hash, d.growth).into_iter().enumerate() {
        let axis = (b - a).normalize();
        let side = axis.cross(Vec3::Y);
        let radius = (0.024 - index as f32 * 0.010) * d.growth;
        let rim = [
            side + Vec3::Y,
            -side + Vec3::Y,
            -side - Vec3::Y,
            side - Vec3::Y,
        ];
        let lift = Vec3::Y * radius;
        let start = rim.map(|q| d.p + (a + lift + q * radius) / scale);
        let end = rim.map(|q| d.p + (b + lift + q * radius * 0.55) / scale);
        for i in 0..4 {
            let next = (i + 1) % 4;
            quad(mesh, [start[i], end[i], end[next], start[next]], d.color);
        }
        let endgrain = [0.54, 0.40, 0.27];
        quad(mesh, start, endgrain);
        quad(mesh, [end[3], end[2], end[1], end[0]], endgrain);
    }
}

fn quad(mesh: &mut ChunkMesh, points: [Vec3; 4], color: [f32; 3]) {
    let normal = (points[1] - points[0])
        .cross(points[2] - points[0])
        .normalize();
    let index = mesh.vertices.len() as u32;
    mesh.vertices.extend(points.map(|p| Vertex3 {
        pos: p.to_array(),
        color,
        normal: normal.to_array(),
        surface: [0.91, 0.04, 5.0, 0.0],
        ao_strength: 0.87,
    }));
    mesh.indices
        .extend([index, index + 1, index + 2, index, index + 2, index + 3]);
}
