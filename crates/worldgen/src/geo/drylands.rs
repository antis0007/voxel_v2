//! Generator 731 relief below the erosion tiles on Hills and Ridged ground.
//!
//! The planet solve and its 16 m detail tiles leave a hillside as a smooth
//! sheet. This stage adds what a walker reads on it, as pure functions of
//! position and the solved slope:
//!
//! - gullies and rills on every open slope, deepest in dry country where no
//!   turf heals them (the planet's `carve` kernel, on a level lattice);
//! - benches and cliffs where resistant beds of `strata` cross a rock slope;
//! - sandhills: vegetated dunes with bare crests and blowouts on semi-arid
//!   flats, after the Spirit Sands of Manitoba;
//! - hoodoos: capped pillars left standing in badland slopes, after Drumheller.
//!
//! Everything fades with the sample footprint, so the horizon and the voxels
//! describe the same ground.
use std::cell::Cell;
use std::f64::consts::TAU;

use engine_content::BlockId;
use engine_voxel::{WorldSampleConfig, WorldType};
use glam::DVec3;

use super::noise::{smoothstep, unit, value};
use super::planet::Planet;
use super::{SEA_M, detail, strata};
use crate::planetary::carve;

pub(crate) fn active(cfg: &WorldSampleConfig) -> bool {
    engine_voxel::uses_structural_relief(cfg.generator_version)
        && matches!(cfg.world_type, WorldType::Hills | WorldType::Ridged)
}

/// Lowland climate of a column as this stage reads it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Climate {
    /// 0 under a soil mantle, 1 in hot dry badland country.
    pub dry: f64,
    /// Strength of a sandhill field here, 0..1.
    pub sandhill: f64,
    /// Lowland wetness, 0..1.
    pub wet: f64,
    /// Structural lift of the beds, metres (`strata::fold`).
    pub fold: f64,
}

type ClimateKey = (u32, u32, u8, u32, u32);

thread_local! {
    /// Voxel loops walk y fastest, so one remembered column serves nearly every rock query.
    static LAST: Cell<Option<(ClimateKey, Climate)>> = const { Cell::new(None) };
}

pub(crate) fn climate(cfg: &WorldSampleConfig, wx: f32, wz: f32) -> Climate {
    let key = (cfg.seed, cfg.generator_version, cfg.world_type.code(), wx.to_bits(), wz.to_bits());
    if let Some((k, c)) = LAST.get() && k == key {
        return c;
    }
    let (heat, wet) = crate::landscape::lowland_climate(cfg, wx, wz);
    let (heat, wet, x, z) = (f64::from(heat), f64::from(wet), f64::from(wx), f64::from(wz));
    let field = value(x / 640.0, z / 640.0, cfg.seed ^ 0x0731_5a4e);
    let c = Climate {
        dry: smoothstep(0.58, 0.66, heat) * (1.0 - smoothstep(0.34, 0.44, wet)),
        sandhill: smoothstep(0.56, 0.68, field) * (1.0 - smoothstep(0.50, 0.60, wet)) * smoothstep(0.28, 0.38, heat),
        wet,
        fold: strata::fold(x, z),
    };
    LAST.set(Some((key, c)));
    c
}

/// Review probe (`examples/drylands_survey`): badland dryness and sandhill strength of a column, 0..1 each.
pub fn survey(cfg: &WorldSampleConfig, wx: f32, wz: f32) -> (f64, f64) {
    let c = climate(cfg, wx, wz);
    (c.dry, c.sandhill)
}

/// Prevailing wind of the world, unit, level.
fn downwind(seed: u32) -> DVec3 {
    let (sin, cos) = (unit(0, 0, seed ^ 0x0731_77d1) * TAU).sin_cos();
    DVec3::new(cos, 0.0, sin)
}

/// A long windward back, a short slip face, then a level interdune floor.
fn dune_profile(phase: f64) -> f64 {
    let t = phase.rem_euclid(1.0);
    let ease = |v: f64| v * v * (3.0 - 2.0 * v);
    if t < 0.68 { ease(t / 0.68) } else if t < 0.92 { 1.0 - ease((t - 0.68) / 0.24) } else { 0.0 }
}

/// Dune height in metres on a full sandhill field, and how bare the sand is
/// (0 in a grassed hollow, 1 on a crest or in a blowout).
fn dunes(seed: u32, x: f64, z: f64, footprint: f64) -> (f64, f64) {
    let p = DVec3::new(x, 0.0, z);
    let wind = downwind(seed);
    let (mut height, mut crest) = (0.0, 0.0);
    for (wavelength, crest_m, salt) in [(118.0, 9.0, 0x0731_0d01_u32), (37.0, 3.2, 0x0731_0d02), (11.0, 0.55, 0x0731_0d03)] {
        let resolved = 1.0 - smoothstep(wavelength * 0.125, wavelength * 0.5, footprint);
        if resolved <= 0.0 { continue; }
        let (cos, sin) = carve::stripes(seed ^ salt, p, wind, wavelength);
        // Squared coherence: where the lattice phases cancel a crest ends
        // quietly instead of breaking off.
        let shape = (cos * cos + sin * sin) * dune_profile(sin.atan2(cos) / TAU);
        height += crest_m * resolved * shape;
        if wavelength > 30.0 { crest += shape * 0.5; }
    }
    // Wind scours hollows through the turf of a crest: blowouts.
    let blowout = smoothstep(0.62, 0.74, value(x / 31.0, z / 31.0, seed ^ 0x0731_b10f));
    let bare = smoothstep(0.42, 0.58, crest + 0.22 * (value(x / 9.0, z / 9.0, seed ^ 0x0731_b111) - 0.5)).max(blowout * smoothstep(0.2, 0.4, crest));
    (height - 1.6 * blowout * smoothstep(0.2, 0.5, crest), bare)
}

/// A hoodoo near a point: height of its pillar here, and whether this column is under the cap.
fn hoodoo(seed: u32, x: f64, z: f64) -> (f64, bool) {
    const CELL_M: f64 = 11.0;
    let (cx, cz) = ((x / CELL_M).floor() as i64, (z / CELL_M).floor() as i64);
    if unit(cx, cz, seed ^ 0x0731_40d0) > 0.16 { return (0.0, false); }
    // The pillar keeps clear of the cell edge, so no neighbour search is needed.
    let ox = (cx as f64 + 0.3 + 0.4 * unit(cx, cz, seed ^ 0x0731_40d1)) * CELL_M;
    let oz = (cz as f64 + 0.3 + 0.4 * unit(cx, cz, seed ^ 0x0731_40d2)) * CELL_M;
    let radius = 1.0 + 0.9 * unit(cx, cz, seed ^ 0x0731_40d3);
    let tall = 6.0 + 7.0 * unit(cx, cz, seed ^ 0x0731_40d4);
    let d = (x - ox).hypot(z - oz);
    // A straight shaft on a flared pedestal of the rock it was cut from.
    let shaft = 1.0 - smoothstep(radius * 0.8, radius + 0.35, d);
    let pedestal = (1.0 - smoothstep(radius, radius * 2.6, d)).powi(2);
    (tall * (0.80 * shaft + 0.20 * pedestal), d < radius)
}

/// Badland slopes that keep hoodoos, 0..1.
fn hoodoo_ground(dry: f64, slope: f64) -> f64 {
    smoothstep(0.5, 0.7, dry) * smoothstep(0.07, 0.12, slope) * (1.0 - smoothstep(0.50, 0.70, slope))
}

/// Height this stage adds to solved ground at `top`. `calm` is 0 beside
/// channels and lakes, 1 on open slopes.
pub(super) fn relief(cfg: &WorldSampleConfig, pl: &Planet, x: f64, z: f64, top: f64, slope: f64, calm: f64, footprint: f64) -> f64 {
    if calm <= 0.0 { return 0.0; }
    let c = climate(cfg, x as f32, z as f32);
    let world = pl.checksum ^ u64::from(cfg.seed) ^ 0x4849_4c4c_0731_0000;
    let lattice = |lx: i64, _: i64, lz: i64| carve::cached_corner((world, lx, 0, lz), || {
        let (cx, cz) = (lx as f64 * carve::LATTICE_M, lz as f64 * carve::LATTICE_M);
        let d = carve::CONVERGENCE_STEP_M;
        let h = |x: f64, z: f64| pl.grid.bilinear(&pl.height, x, z) + detail::offset(pl, cfg.seed, x, z).min(0.0);
        let (east, west, north, south, here) = (h(cx + d, cz), h(cx - d, cz), h(cx, cz + d), h(cx, cz - d), h(cx, cz));
        if here < SEA_M + 1.0 { return carve::Corner::NONE; }
        carve::Corner {
            gradient: DVec3::new((east - west) / (2.0 * d), 0.0, (north - south) / (2.0 * d)),
            convergence: (east + west + north + south - 4.0 * here) / (d * d),
        }
    });
    let site = carve::Site { up: DVec3::Y, hard: 0.35 + 0.4 * c.dry, wet: c.wet, open: calm };
    let cut = carve::carve(cfg.seed, DVec3::new(x, 0.0, z), footprint, &site, lattice);
    // No turf heals a badland gully: it cuts to more than twice the depth.
    let mut delta = cut.delta_m * (0.75 + 1.5 * c.dry);
    let resolved = 1.0 - smoothstep(6.0, 24.0, footprint);
    if resolved > 0.0 {
        let exposed = smoothstep(0.40, 0.78, slope).max(c.dry * smoothstep(0.12, 0.36, slope));
        delta += strata::bench(top + delta + c.fold) * exposed * calm * resolved;
    }
    if c.sandhill > 0.0 {
        let level = 1.0 - smoothstep(0.22, 0.42, slope);
        delta += dunes(cfg.seed, x, z, footprint).0 * c.sandhill * level * calm;
    }
    let pillars = hoodoo_ground(c.dry, slope) * calm * (1.0 - smoothstep(1.0, 3.0, footprint));
    if pillars > 0.0 {
        delta += hoodoo(cfg.seed, x, z).0 * pillars;
    }
    delta
}

/// Surface and filler of a column whose biome chose `surface` and `filler`.
pub(crate) fn cover(cfg: &WorldSampleConfig, wx: f32, wz: f32, top_m: f32, slope: f32, surface: BlockId, filler: BlockId) -> (BlockId, BlockId) {
    let c = climate(cfg, wx, wz);
    let (x, z, slope) = (f64::from(wx), f64::from(wz), f64::from(slope));
    let s = f64::from(top_m) + c.fold;
    if hoodoo_ground(c.dry, slope) > 0.5 && hoodoo(cfg.seed, x, z).1 {
        // Caprock: the hard bed that sheltered the column under it.
        return (BlockId::Stone, BlockId::Sandstone);
    }
    if c.dry > 0.5 && slope > 0.14 {
        let rock = strata::rock(s, c.dry);
        return (rock, rock);
    }
    if surface == BlockId::Stone {
        let rock = strata::rock(s, c.dry);
        return (rock, rock);
    }
    let soil = matches!(surface, BlockId::Grass | BlockId::Dirt | BlockId::Sand | BlockId::Clay | BlockId::Gravel);
    if c.sandhill > 0.35 && soil && slope < 0.6 && f64::from(top_m) > SEA_M + 1.5 {
        let bare = dunes(cfg.seed, x, z, f64::from(cfg.voxel_meters())).1 * smoothstep(0.35, 0.6, c.sandhill);
        // Turf holds the hollows and backs of a sandhill outside true desert;
        // only crests and blowouts are open sand.
        let held = if c.dry < 0.5 { BlockId::Grass } else { surface };
        return (if bare > 0.5 { BlockId::Sand } else { held }, BlockId::Sand);
    }
    (surface, filler)
}

/// Bedrock of the bed through a voxel centre, in world metres.
pub(crate) fn bedrock(cfg: &WorldSampleConfig, meters: glam::Vec3) -> BlockId {
    let c = climate(cfg, meters.x, meters.z);
    strata::rock(f64::from(meters.y) + c.fold, c.dry)
}
