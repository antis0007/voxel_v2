//! Generator 332: ground relief below the regional erosion grid, in body metres.
//! Fixed fields are progressively filtered, never rescaled with voxel size or
//! viewing distance. Eight lattice hashes also provide each band's gradient;
//! no neighbouring terrain queries, allocations, or erosion solves are needed.
use super::{geo, smooth, SEA};
use glam::DVec3;

const BANDS: [(f64, f64); 4] = [(6.0, 0.80), (3.0, 0.38), (1.5, 0.17), (0.75, 0.07)];

fn lattice(seed: u32, x: i64, y: i64, z: i64) -> f64 {
    let mut h = (x as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
        ^ (y as u64).wrapping_mul(0xc2b2_ae3d_27d4_eb4f)
        ^ (z as u64).wrapping_mul(0x1656_67b1_9e37_79f9)
        ^ u64::from(seed);
    h = (h ^ (h >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h = (h ^ (h >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    h ^= h >> 31;
    (h >> 11) as f64 * (2.0 / (1u64 << 53) as f64) - 1.0
}

/// C2 value noise and its analytic derivative in lattice units.
fn field(p: DVec3, seed: u32) -> (f64, DVec3) {
    let cell = p.floor();
    let t = p - cell;
    let fade = |v: f64| v * v * v * (v * (v * 6.0 - 15.0) + 10.0);
    let derivative = |v: f64| 30.0 * v * v * (v - 1.0) * (v - 1.0);
    let f = DVec3::new(fade(t.x), fade(t.y), fade(t.z));
    let d = DVec3::new(derivative(t.x), derivative(t.y), derivative(t.z));
    let mut value = 0.0;
    let mut gradient = DVec3::ZERO;
    for z in 0..2 {
        for y in 0..2 {
            for x in 0..2 {
                let sign = DVec3::new(x as f64, y as f64, z as f64) * 2.0 - DVec3::ONE;
                let weight = DVec3::new(
                    if x == 0 { 1.0 - f.x } else { f.x },
                    if y == 0 { 1.0 - f.y } else { f.y },
                    if z == 0 { 1.0 - f.z } else { f.z },
                );
                let n = lattice(seed, cell.x as i64 + x, cell.y as i64 + y, cell.z as i64 + z);
                value += n * weight.x * weight.y * weight.z;
                gradient += n * sign * d * DVec3::new(
                    weight.y * weight.z, weight.x * weight.z, weight.x * weight.y,
                );
            }
        }
    }
    (value, gradient)
}

pub(super) fn apply(seed: u32, p: DVec3, up: DVec3, footprint: f64, ground: &mut geo::Ground) {
    // Protect solved water, graded outlooks and the vertical world limits.
    if footprint >= BANDS[0].0 * 0.5 || ground.water_m.is_some()
        || ground.river_bedrock || ground.river_gravel || ground.deposit_m > 0.0 {
        return;
    }
    let height = f64::from(ground.top_m);
    let mask = smooth(SEA + 2.0, SEA + 7.0, height)
        * (1.0 - smooth(0.02, 0.25, f64::from(ground.riparian)))
        * (1.0 - f64::from(ground.outlook_clearing).clamp(0.0, 1.0))
        * (1.0 - smooth(492.0, 502.0, height));
    if mask <= 0.0 { return; }
    // Soil rounds small forms; exposed steep rock keeps stronger fractures.
    let exposed = (1.0 - f64::from(ground.sediment).clamp(0.0, 1.0))
        * smooth(0.06, 0.50, f64::from(ground.slope));
    let strength = mask * (0.32 + 0.68 * exposed);
    let mut delta = 0.0;
    let mut gradient = DVec3::ZERO;
    for (i, (wavelength, amplitude)) in BANDS.into_iter().enumerate() {
        let resolved = 1.0 - smooth(0.20, 0.50, footprint.max(0.0) / wavelength);
        // Shorter bands cannot resolve either. Skip their hashes entirely.
        if resolved <= 0.0 { break; }
        let (n, dn) = field(p / wavelength, seed.wrapping_add(332_001 + i as u32 * 101));
        let amplitude = amplitude * strength * resolved;
        delta += n * amplitude;
        gradient += dn * (amplitude / wavelength);
    }
    ground.top_m += delta as f32;
    // The parent stores slope magnitude, not direction. Combine local tangent
    // energy without issuing four expensive whole-world height queries.
    let tangent = gradient - up * gradient.dot(up);
    ground.slope = ground.slope.hypot(tangent.length() as f32);
}
