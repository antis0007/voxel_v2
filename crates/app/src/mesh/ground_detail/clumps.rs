//! Blade clump placement: how many clumps a turf column grows and which forms.
use super::{Blades, Column, Detail, GeneratedChunk, IVec3, Kind, Vec3, rehash};

const MAX_CLUMPS_PER_COLUMN: u32 = 4;

/// Turf reads as standing blades, not a flat textured top: open sward grows
/// ~1.3-4 clumps/m^2 and pockets fill to `MAX_CLUMPS_PER_COLUMN`. Scaling the
/// whole field keeps the authored contrast; the hash-ordered per-chunk index
/// cap (`MAX_CLUMP_INDICES`) still bounds cost and thins evenly.
const CARPET: f32 = 6.0;

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Tall-grass pockets on the 23 m sward mosaic, about a third of open turf.
fn pocket(c: &Column) -> f32 {
    c.pocket()
}

/// Blade clumps per square metre of turf. Contrast carries the read: a thin
/// open field, dense tall pockets, bare soil pockets, thinned shade, a
/// near-bare trunk ring and a lush light gap just outside each crown.
pub(super) fn clump_density(c: &Column, wet: f32, disturbance: f32, steps: f32) -> f32 {
    let open = 0.22 + 0.50 * c.meadow * c.local;
    let tall = pocket(c) * (1.6 + 1.6 * c.local);
    let lit = (open + tall) * (1.0 - c.bare) * (1.0 - 0.78 * c.shade) * (1.0 - 0.92 * c.root);
    CARPET * (lit + c.edge * 1.4 + wet * 0.6) * (1.0 - disturbance) * (1.0 - 0.35 * steps.min(1.0))
}

fn hash2(x: i32, z: i32, salt: u32) -> f32 {
    let h = rehash((x as u32).wrapping_mul(0x8da6_b343) ^ (z as u32).wrapping_mul(0xd816_3841), salt);
    (h & 65535) as f32 / 65535.0
}

/// Smooth seeded value noise on a `cell`-metre lattice, 0..1.
fn value_noise(x: f32, z: f32, cell: f32, salt: u32) -> f32 {
    let (u, v) = (x / cell, z / cell);
    let (i, j) = (u.floor(), v.floor());
    let (fx, fz) = (smoothstep(0.0, 1.0, u - i), smoothstep(0.0, 1.0, v - j));
    let (i, j) = (i as i32, j as i32);
    let a = hash2(i, j, salt) + (hash2(i + 1, j, salt) - hash2(i, j, salt)) * fx;
    let b = hash2(i, j + 1, salt) + (hash2(i + 1, j + 1, salt) - hash2(i, j + 1, salt)) * fx;
    a + (b - a) * fz
}

/// Clover patch weight 0..1 at a world position in metres: patches 0.5-3 m
/// across, favoured on moist, fertile, short sward, scarce in dry or shade.
pub(super) fn clover(x: f32, z: f32, c: &Column, wet: f32, fertility: f32) -> f32 {
    let patch = value_noise(x, z, 2.2, 0x0c10_7e12) * 0.65 + value_noise(x, z, 0.7, 0x51ab_0c3d) * 0.35;
    let favour = (0.35 + 0.45 * wet.min(1.0) + 0.50 * fertility)
        * (1.0 - pocket(c)) * (1.0 - c.dry * 0.8) * (1.0 - smoothstep(0.25, 0.6, c.shade));
    smoothstep(0.80 - 0.22 * favour, 0.86 - 0.22 * favour, patch)
}

fn clump_kind(c: &Column, wet: f32, h: u32) -> Blades {
    let roll = (h >> 20 & 255) as f32 / 255.0;
    let pick = |table: &[(f32, Blades)]| {
        let mut acc = 0.0;
        for &(w, b) in table {
            acc += w;
            if roll < acc {
                return b;
            }
        }
        table[table.len() - 1].1
    };
    use Blades::*;
    if c.shade > 0.45 {
        pick(&[(0.45, Weed), (0.40, Short), (0.15, Dense)])
    } else if c.edge > 0.4 {
        pick(&[(0.35, SeedHead), (0.45, Medium), (0.20, Bent)])
    } else if wet > 0.3 {
        pick(&[(0.6, Dense), (0.4, Medium)])
    } else if pocket(c) > 0.5 {
        let seed = 0.10 + 0.20 * c.dry;
        pick(&[(0.38, Medium), (0.32, Dense), (seed, SeedHead), (1.0, Bent)])
    } else {
        pick(&[(0.50, Short), (0.25, Bent), (0.15, Weed), (0.10, Dense)])
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn plan(
    chunk: &GeneratedChunk,
    out: &mut Vec<Detail>,
    p: IVec3,
    h: u32,
    column: &Column,
    wet: f32,
    disturbance: f32,
    steps: f32,
    fertility: f32,
) {
    let scale = chunk.voxel_meters;
    // Rich soil grows a thick tall sward, poor soil a thin short straw one.
    let rich = fertility.clamp(0.0, 1.0);
    let expected = clump_density(column, wet, disturbance, steps) * (0.35 + 1.15 * rich) * scale * scale;
    let growth = 0.70 + 0.55 * rich;
    let dry = column.dry.max((0.45 - rich).max(0.0) * 1.6).min(1.0);
    let fraction = (h >> 4 & 4095) as f32 / 4095.0;
    // The sward depth that lifts the turf mesh also sets how tall its blades
    // stand. Density already follows the same column fields.
    let depth = if crate::mesh::turf_relief::enabled() { column.sward_depth() } else { 0.45 };
    let growth = growth * (0.80 + 0.45 * depth);
    let count = ((expected + fraction).floor() as u32).min(MAX_CLUMPS_PER_COLUMN);
    for k in 0..count {
        let hk = rehash(h, k + 1);
        // Spread clumps over the cell; a single clump keeps clear of the
        // authored plant's usual spot near the cell centre.
        let at = Vec3::new(
            0.08 + (hk & 255) as f32 / 255.0 * 0.84,
            1.0,
            0.08 + (hk >> 8 & 255) as f32 / 255.0 * 0.84,
        );
        let top = p.as_vec3() + at;
        if chunk.sky_visibility(top, Vec3::Y) < 0.18 {
            continue;
        }
        let world = top * scale;
        let tussock = depth > 0.6 && column.shade < 0.45 && wet <= 0.3;
        let hollow = 1.0 - depth;
        let kind = if tussock && (hk >> 26) % 3 != 0 {
            if (hk >> 20 & 255) < 150 { Blades::Dense } else { Blades::Medium }
        } else if clover(world.x, world.z, column, wet, rich) * (0.7 + 0.5 * hollow) > (hk >> 24 & 255) as f32 / 255.0 {
            if (hk >> 12).is_multiple_of(4) { Blades::CloverFlower } else { Blades::Clover }
        } else {
            clump_kind(column, wet, hk)
        };
        out.push(Detail {
            p: top,
            hash: hk,
            kind: Kind::Clump(kind),
            color: [0.29, 0.27, 0.22],
            pigment: 0.95 + (hk >> 16 & 255) as f32 / 255.0 * 0.10,
            growth,
            dry,
        });
    }
}

#[cfg(test)]
pub(super) fn density_at(c: &Column) -> f32 {
    clump_density(c, 0.0, 0.0, 0.0)
}
