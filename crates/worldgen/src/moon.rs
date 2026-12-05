//! Surface of an airless moon: height and brightness, pure functions of seed and direction.
//!
//! Lava plains (maria) sit in broad basins and are dark and smooth; the
//! highlands around them carry rolling relief and ridges. Craters of six size
//! classes lie over both, each with its own age: young ones are deep and
//! sharp-rimmed with a bright apron of thrown rock, old ones shallow and worn.
use engine_core::hash::hash_u32;
use glam::{DVec3, IVec3};

/// Crater lattice spacing per level, in radians of arc; finer levels hold smaller craters.
const LEVELS: [f64; 6] = [0.6, 0.25, 0.08, 0.025, 0.008, 0.0025];
/// Share of lattice cells that hold a crater, per level.
const DENSITY: [f64; 6] = [0.55, 0.5, 0.6, 0.7, 0.7, 0.6];
/// Crater radius over lattice spacing: smallest and the span above it.
const SIZE_MIN: f64 = 0.15;
const SIZE_SPAN: f64 = 0.12;
/// Share by which a rim's outline wanders from a circle.
const WOBBLE: f64 = 0.10;

/// Height and look of the ground at one direction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Surface {
    /// Metres above the body's radius.
    pub height: f64,
    /// Brightness of the ground against plain highland regolith, 0.55 to 1.28.
    pub tone: f32,
    /// 0 on highland, 1 on a lava plain.
    pub maria: f32,
}

fn unit(seed: u32, level: u32, cell: IVec3, salt: u32) -> f64 {
    let mut h = hash_u32(seed ^ 0x6d6f_6f6e ^ level.wrapping_mul(0x9e37_79b9));
    for v in [cell.x, cell.y, cell.z] {
        h = hash_u32(h ^ v as u32);
    }
    f64::from(hash_u32(h ^ salt)) / f64::from(u32::MAX)
}

fn smooth(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Smooth value noise in 0..1 with unit lattice spacing.
fn noise(seed: u32, p: DVec3) -> f64 {
    let base = p.floor();
    let f = p - base;
    let u = f * f * f * (f * (f * 6.0 - DVec3::splat(15.0)) + DVec3::splat(10.0));
    let i = base.as_ivec3();
    let at = |x: i32, y: i32, z: i32| unit(seed, 0x6e6f, i + IVec3::new(x, y, z), 0);
    let lerp = |a: f64, b: f64, t: f64| a + (b - a) * t;
    lerp(
        lerp(lerp(at(0, 0, 0), at(1, 0, 0), u.x), lerp(at(0, 1, 0), at(1, 1, 0), u.x), u.y),
        lerp(lerp(at(0, 0, 1), at(1, 0, 1), u.x), lerp(at(0, 1, 1), at(1, 1, 1), u.x), u.y),
        u.z,
    )
}

/// Distance over radius where the rim apron reaches zero.
const REACH: f64 = 1.6;

/// Bowl below the datum inside the rim, raised rim falling off outside it; `x` is distance over radius.
fn profile(x: f64, depth: f64, rim: f64) -> f64 {
    if x < 1.0 {
        // The floor flattens once the bowl is a third deep, as on real simple craters.
        (depth * (x * x - 1.0)).max(-depth * 0.7) + rim
    } else {
        let t = ((REACH - x) / (REACH - 1.0)).clamp(0.0, 1.0);
        rim * t * t * (3.0 - 2.0 * t)
    }
}

/// Metres above the body's radius at unit direction `dir`, for a body of `radius_m`.
pub fn height(seed: u32, radius_m: f64, dir: DVec3) -> f64 {
    height_sampled(seed, radius_m, dir, 0.0)
}

/// Share of a feature `size_m` across that a mesh with `footprint_m` between
/// samples can carry: none at `least` samples, all of it at `full`.
fn resolved(size_m: f64, footprint_m: f64, least: f64, full: f64) -> f64 {
    if footprint_m <= 0.0 {
        return 1.0;
    }
    smooth((size_m / footprint_m - least) / (full - least))
}

// A crater needs about two samples across its radius to keep its shape. With
// fewer its far wall is one strip of triangles, which a low sun draws as a
// straight black bar. Its mark on the ground's brightness needs far less.
fn mark_weight(radius_m: f64, footprint_m: f64) -> f64 {
    resolved(radius_m, footprint_m, 0.3, 0.7)
}

fn crater_weight(radius_m: f64, footprint_m: f64) -> f64 {
    resolved(radius_m, footprint_m, 0.9, 2.0)
}

/// 0 on highland, 1 on a lava plain.
pub fn maria(seed: u32, dir: DVec3) -> f64 {
    let n = 0.6 * noise(seed ^ 0x6d61, dir * 1.7 + DVec3::splat(11.3))
        + 0.3 * noise(seed ^ 0x7269, dir * 4.1)
        + 0.1 * noise(seed ^ 0x6100, dir * 11.0)
        + 0.05 * (noise(seed ^ 0x6101, dir * 31.0) - 0.5)
        + 0.025 * (noise(seed ^ 0x6102, dir * 97.0) - 0.5);
    smooth((n - 0.575) / 0.045)
}

/// `height` for a mesh whose samples sit `footprint_m` apart. A zero footprint is `height` exactly.
pub fn height_sampled(seed: u32, radius_m: f64, dir: DVec3, footprint_m: f64) -> f64 {
    surface_sampled(seed, radius_m, dir, footprint_m).height
}

/// Height and look for a mesh whose samples sit `footprint_m` apart: relief
/// and craters the mesh cannot resolve fade out. A zero footprint is the walked ground.
pub fn surface_sampled(seed: u32, radius_m: f64, dir: DVec3, footprint_m: f64) -> Surface {
    let dir = dir.normalize_or(DVec3::Y);
    let plain = maria(seed, dir);
    let land = 1.0 - plain;
    // Broad swells, with the lava plains sunk into basins.
    let mut h = radius_m
        * 0.005
        * ((dir.x * 2.3 + 0.7).sin() * (dir.y * 1.9 - 0.4).sin() + 0.6 * (dir.z * 3.1 + 1.3).sin() * (dir.x * 2.7).cos())
        - radius_m * 0.007 * plain;
    // Rolling relief, each octave half the size of the last. Lava froze nearly flat.
    let (mut wavelength, mut amplitude, mut relief) = (0.14, radius_m * 0.0032, 0.0);
    for octave in 0..10u32 {
        let weight = resolved(wavelength * radius_m, footprint_m, 2.5, 5.5);
        if weight <= 0.0 {
            break;
        }
        relief += (noise(seed ^ (0x1000 + octave), dir / wavelength) * 2.0 - 1.0) * amplitude * weight;
        wavelength /= 2.07;
        amplitude *= 0.47;
    }
    h += relief * (0.18 + 0.82 * land);
    // Mountain ranges: ridged noise, only where a slow mask lets a range stand.
    let range = smooth((noise(seed ^ 0x726e, dir * 2.9 + DVec3::splat(5.0)) - 0.52) / 0.2) * land;
    if range > 0.0 {
        for (wavelength, amplitude) in [(0.09, 0.012), (0.035, 0.0045)] {
            let ridge = 1.0 - (noise(seed ^ 0x7264, dir / wavelength) * 2.0 - 1.0).abs();
            h += ridge * ridge * radius_m * amplitude * range * resolved(wavelength * radius_m, footprint_m, 2.5, 5.5);
        }
    }
    let mut tone = (1.0 + 0.14 * (noise(seed ^ 0x746f, dir * 6.0) - 0.5) + 0.08 * (noise(seed ^ 0x7470, dir * 23.0) - 0.5))
        * (1.0 - 0.24 * plain);
    for (level, (&spacing, &density)) in LEVELS.iter().zip(&DENSITY).enumerate() {
        if mark_weight(spacing * (SIZE_MIN + SIZE_SPAN) * radius_m, footprint_m) <= 0.0 {
            continue;
        }
        let level = level as u32;
        let base = (dir / spacing).floor().as_ivec3();
        for z in -1..=1 {
            for y in -1..=1 {
                for x in -1..=1 {
                    let cell = base + IVec3::new(x, y, z);
                    if unit(seed, level, cell, 0) > density {
                        continue;
                    }
                    let jitter = DVec3::new(unit(seed, level, cell, 1), unit(seed, level, cell, 2), unit(seed, level, cell, 3));
                    let point = (cell.as_dvec3() + jitter) * spacing;
                    // Only points near the sphere own a crater, independent of `dir`.
                    // Shell half-width plus the widest wobbled reach stays under one
                    // spacing, so each owner of a crater touching `dir` sits in the
                    // 3x3x3 neighbourhood.
                    if (point.length() - 1.0).abs() >= spacing * 0.5 {
                        continue;
                    }
                    let centre = point.normalize_or(DVec3::Y);
                    let size = spacing * (SIZE_MIN + SIZE_SPAN * unit(seed, level, cell, 4).powi(2));
                    let angle = dir.dot(centre).clamp(-1.0, 1.0).acos();
                    if angle >= size * REACH * (1.0 + WOBBLE) {
                        continue;
                    }
                    let r = size * radius_m;
                    let (weight, mark) = (crater_weight(r, footprint_m), mark_weight(r, footprint_m));
                    if mark <= 0.0 {
                        continue;
                    }
                    // The outline wanders: no rim is a compass circle.
                    let around = (dir - centre) / size;
                    let salt = hash_u32(cell.x as u32 ^ hash_u32(cell.y as u32 ^ hash_u32(cell.z as u32 ^ level)));
                    let wander = noise(seed ^ salt, around * 1.5) * 2.0 - 1.0;
                    let x = angle / size * (1.0 + WOBBLE * wander);
                    if x >= REACH {
                        continue;
                    }
                    // 0 is fresh, 1 is ancient: worn craters are shallow with low rims.
                    let age = unit(seed, level, cell, 5);
                    // Wide craters are shallow for their size.
                    let wide = (r / (radius_m * 0.02)).max(1.0);
                    let mut bowl = profile(x, r * (0.24 - 0.16 * age) * wide.powf(-0.45), r * (0.065 - 0.05 * age) * wide.powf(-0.3));
                    // Large craters rebound into a central peak.
                    if r > radius_m * 0.02 && x < 0.28 {
                        let t = 1.0 - x / 0.28;
                        bowl += r * 0.07 * (1.0 - 0.6 * age) * t * t;
                    }
                    h += bowl * weight;
                    // Seen from too far for the mesh to shape it, a crater is still a
                    // dark floor in a pale ring.
                    let ring = (1.0 - (x - 1.0).abs() / 0.25).max(0.0);
                    tone += mark * (1.0 - 0.6 * age) * (0.07 * ring - if x < 1.0 { 0.07 * (1.0 - x * x) } else { 0.0 });
                    // Young craters keep bright walls and a streaked apron of thrown rock.
                    let fresh = (1.0 - age / 0.3).max(0.0);
                    if fresh > 0.0 {
                        let streak = 0.5 + 0.5 * noise(seed ^ salt ^ 0x7261, around.normalize_or(DVec3::X) * 4.0);
                        let apron = ((REACH - x) / (REACH - 1.0)).clamp(0.0, 1.0);
                        tone += 0.18 * fresh * mark * if x < 1.0 { 0.35 + 0.65 * x } else { apron * apron * streak };
                    }
                }
            }
        }
    }
    Surface { height: h, tone: tone.clamp(0.55, 1.28) as f32, maria: plain as f32 }
}

/// A loose boulder resting on the ground.
#[derive(Clone, Copy, Debug)]
pub struct Rock {
    /// Unit direction from the body's centre.
    pub dir: DVec3,
    /// Half-width, metres.
    pub size_m: f64,
    /// Seed of its shape.
    pub shape: u32,
}

/// Rock lattice spacing, metres of ground.
const ROCK_CELL_M: f64 = 3.0;
/// Lattice level of rocks in `unit`, apart from the crater levels.
const ROCK_LEVEL: u32 = 9;

/// Boulders within `range_m` of ground distance from `centre`: thin everywhere, thick in boulder fields.
pub fn rocks_near(seed: u32, radius_m: f64, centre: DVec3, range_m: f64) -> Vec<Rock> {
    let spacing = ROCK_CELL_M / radius_m.max(1.0);
    let centre = centre.normalize_or(DVec3::Y);
    let reach = (range_m / ROCK_CELL_M).ceil() as i32 + 1;
    let limit = (range_m / radius_m.max(1.0)).powi(2);
    let base = (centre / spacing).floor().as_ivec3();
    let mut rocks = Vec::new();
    for z in -reach..=reach {
        for y in -reach..=reach {
            for x in -reach..=reach {
                let cell = base + IVec3::new(x, y, z);
                // Most of the cube is far from the sphere: reject before hashing.
                let mid = (cell.as_dvec3() + DVec3::splat(0.5)) * spacing;
                if (mid.length() - 1.0).abs() > spacing * 1.4 {
                    continue;
                }
                let jitter = DVec3::new(
                    unit(seed, ROCK_LEVEL, cell, 1),
                    unit(seed, ROCK_LEVEL, cell, 2),
                    unit(seed, ROCK_LEVEL, cell, 3),
                );
                let point = (cell.as_dvec3() + jitter) * spacing;
                if (point.length() - 1.0).abs() >= spacing * 0.5 {
                    continue;
                }
                let dir = point.normalize_or(DVec3::Y);
                if dir.distance_squared(centre) > limit {
                    continue;
                }
                let field = smooth((noise(seed ^ 0x626f, dir * (radius_m / 45.0)) - 0.45) / 0.3);
                if unit(seed, ROCK_LEVEL, cell, 0) > 0.04 + 0.5 * field * field {
                    continue;
                }
                rocks.push(Rock {
                    dir,
                    size_m: 0.14 + 1.5 * unit(seed, ROCK_LEVEL, cell, 4).powi(5),
                    shape: hash_u32(seed ^ hash_u32(cell.x as u32 ^ hash_u32(cell.y as u32 ^ hash_u32(cell.z as u32)))),
                });
            }
        }
    }
    rocks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn height_is_deterministic_and_bounded() {
        for i in 0..2_000 {
            let t = i as f64 * 0.731;
            let dir = DVec3::new(t.sin() * (t * 0.37).cos(), (t * 0.37).sin(), t.cos() * (t * 0.37).cos());
            let h = height(7, 4_000.0, dir);
            assert_eq!(h, height(7, 4_000.0, dir));
            assert!(h.abs() < 600.0, "height {h} at {dir}");
        }
    }

    #[test]
    fn surface_is_continuous_at_walking_scale() {
        let a = DVec3::new(0.3, 0.8, -0.5).normalize();
        let step = 0.5 / 4_000.0;
        let mut worst: f64 = 0.0;
        for i in 0..4_000 {
            let p = (a + DVec3::new(i as f64 * step, 0.0, i as f64 * step * 0.3)).normalize();
            let q = (a + DVec3::new((i + 1) as f64 * step, 0.0, (i + 1) as f64 * step * 0.3)).normalize();
            worst = worst.max((height(3, 4_000.0, p) - height(3, 4_000.0, q)).abs());
        }
        assert!(worst < 0.6, "half-metre step changed height by {worst} m");
    }

    #[test]
    fn crater_floor_sits_below_its_rim() {
        let profile_floor = profile(0.0, 10.0, 2.0);
        let rim = profile(1.0, 10.0, 2.0);
        assert!(profile_floor < rim && profile(REACH, 10.0, 2.0) == 0.0);
    }

    #[test]
    fn coarse_samples_drop_small_craters_only() {
        let dir = DVec3::new(0.2, 0.9, 0.1).normalize();
        assert_eq!(height_sampled(7, 4_000.0, dir, 0.0), height(7, 4_000.0, dir));
        // The finest craters are 1.5 m in radius: half-metre rings carry them whole.
        assert_eq!(crater_weight(LEVELS[5] * SIZE_MIN * 4_000.0, 0.5), 1.0);
        assert_eq!(crater_weight(LEVELS[5] * (SIZE_MIN + SIZE_SPAN) * 4_000.0, 4.0), 0.0);
        assert_eq!(crater_weight(LEVELS[1] * SIZE_MIN * 4_000.0, 40.0), 1.0);
        assert!(rocks_near(7, 4_000.0, dir, 60.0).iter().all(|r| r.dir.distance(dir) * 4_000.0 <= 60.5));
    }

    #[test]
    fn seeds_differ() {
        let dir = DVec3::new(0.2, 0.9, 0.1).normalize();
        let differs = (0..16).any(|s| (height(s, 4_000.0, dir) - height(s + 1, 4_000.0, dir)).abs() > 0.5);
        assert!(differs);
    }
}
