//! Modular, O(1) catastrophic-hydrology & proglacial landform synthesizer.
//!
//! Brings four signature, high-drama player-scale geological provinces to planetary terrain
//! without global BFS passes, extra chunk memory, or save-ABI changes:
//!   1. Channeled Scablands & Box-Headed Coulees (Missoula / River Warren style):
//!      steep-walled paleo-spillways with stepped basalt cataract ledges and gravel bars.
//!   2. Giant Current Ripples:
//!      asymmetric 22 m wavelength gravel flood-dunes deposited downstream of bottlenecks.
//!   3. Proglacial Strandline Beach Ridges (Lake Agassiz Herman/Campbell beaches):
//!      sinuous 3-5 m stepped gravel-and-sand ridges contouring former lake plains.
//!   4. Glacial-Delta Parabolic Sand Dunes (Assiniboine Delta / Spirit Sands style):
//!      wind-sculpted crescent sand dunes sitting anomalously beside forest and prairie.
//!
//! Runtime & env toggle: `VOXEL_MEGAFLOOD_LANDFORMS=0` or `set_enabled(false)` disables it
//! immediately at zero cost.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

use engine_content::BlockId;
use glam::DVec3;

/// 0 = default/env, 1 = forced Off, 2 = forced On.
static MEGAFLOOD_OVERRIDE: AtomicU8 = AtomicU8::new(0);

fn default_enabled() -> bool {
    static ENV: OnceLock<bool> = OnceLock::new();
    *ENV.get_or_init(|| {
        std::env::var("VOXEL_MEGAFLOOD_LANDFORMS")
            .ok()
            .map_or(true, |v| v.trim() != "0" && !v.trim().eq_ignore_ascii_case("false"))
    })
}

/// Whether catastrophic-hydrology & proglacial player-scale landforms are active.
#[inline]
pub fn enabled() -> bool {
    match MEGAFLOOD_OVERRIDE.load(Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => default_enabled(),
    }
}

/// Toggle catastrophic-hydrology landforms at runtime for A/B comparison or performance scaling.
pub fn set_enabled(on: bool) {
    MEGAFLOOD_OVERRIDE.store(if on { 2 } else { 1 }, Ordering::Relaxed);
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MegafloodSample {
    /// Elevation delta in metres (+ deposit / dune / beach ridge, - carved coulee).
    pub delta_m: f32,
    /// Optional surface & filler block override when bedrock is scoured or dunes/bars deposit.
    pub surface: Option<(BlockId, BlockId)>,
    /// Vegetation density multiplier (0.0 on freshly scoured basalt / active sand slip-faces).
    pub veg_mult: f32,
}

#[inline]
fn smoothstep(a: f64, b: f64, x: f64) -> f64 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn hash3(ix: i32, iy: i32, iz: i32, seed: u32) -> f64 {
    let mut h = seed
        ^ (ix as u32).wrapping_mul(0x9e37_79b9)
        ^ (iy as u32).wrapping_mul(0x85eb_ca6b)
        ^ (iz as u32).wrapping_mul(0xc2b2_ae35);
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846c_a68b);
    h ^= h >> 16;
    f64::from(h) * (1.0 / f64::from(u32::MAX))
}

/// Fast O(1) trilinear value noise on 3D planet-surface coordinates (seamless across cube faces).
#[inline]
fn vnoise3(p: DVec3, seed: u32) -> f64 {
    let f = p.floor();
    let d = p - f;
    let u = d * d * (DVec3::splat(3.0) - d * 2.0);
    let ix = f.x as i32;
    let iy = f.y as i32;
    let iz = f.z as i32;
    let c000 = hash3(ix, iy, iz, seed);
    let c100 = hash3(ix + 1, iy, iz, seed);
    let c010 = hash3(ix, iy + 1, iz, seed);
    let c110 = hash3(ix + 1, iy + 1, iz, seed);
    let c001 = hash3(ix, iy, iz + 1, seed);
    let c101 = hash3(ix + 1, iy, iz + 1, seed);
    let c011 = hash3(ix, iy + 1, iz + 1, seed);
    let c111 = hash3(ix + 1, iy + 1, iz + 1, seed);
    let x00 = c000 + (c100 - c000) * u.x;
    let x10 = c010 + (c110 - c010) * u.x;
    let x01 = c001 + (c101 - c001) * u.x;
    let x11 = c011 + (c111 - c011) * u.x;
    let y0 = x00 + (x10 - x00) * u.y;
    let y1 = x01 + (x11 - x01) * u.y;
    y0 + (y1 - y0) * u.z
}

#[inline]
fn fbm2(p: DVec3, seed: u32) -> f64 {
    vnoise3(p, seed) * 0.65 + vnoise3(p * 2.07 + DVec3::splat(13.7), seed ^ 0x51a7_2311) * 0.35
}

/// Evaluate O(1) catastrophic-hydrology & proglacial landforms at planet point `body_m = dir * RADIUS_M`.
///
/// Never touches submerged ocean floors, active calderas, or river waterbeds (`water_present == true`)
/// so lakes and rivers stay watertight with zero floating water walls.
pub fn sample(
    seed: u32,
    body_m: DVec3,
    top_m: f64,
    sea_m: f64,
    slope: f64,
    footprint: f32,
    water_present: bool,
) -> MegafloodSample {
    if !enabled() || water_present || top_m <= sea_m + 3.0 || footprint > 28.0 {
        return MegafloodSample { delta_m: 0.0, surface: None, veg_mult: 1.0 };
    }
    let lod_fade = 1.0 - smoothstep(8.0, 26.0, f64::from(footprint));
    if lod_fade <= 0.001 {
        return MegafloodSample { delta_m: 0.0, surface: None, veg_mult: 1.0 };
    }

    let elev = top_m - sea_m;
    // Macro geological province selector (~2.4 km regions) so each landform appears in
    // coherent, recognizable landscapes rather than noisy clutter everywhere.
    let prov = fbm2(body_m / 2400.0, seed ^ 0x4d45_4741);

    // -------------------------------------------------------------------------
    // 1. Channeled Scablands, Box-Headed Coulees & Giant Current Ripples
    //    (elev 28..280 m uplands, Missoula / River Warren style)
    // -------------------------------------------------------------------------
    let scab_mask = smoothstep(0.56, 0.70, prov) * smoothstep(24.0, 48.0, elev) * (1.0 - smoothstep(240.0, 340.0, elev));
    if scab_mask > 0.01 {
        // Sinuous paleo-spillway coordinate (wavelength ~650 m, width ~85 m)
        let warp = (fbm2(body_m / 520.0, seed ^ 0x11aa_22bb) - 0.5) * 180.0;
        let flow_axis = body_m.x * 0.82 + body_m.z * 0.57;
        let cross_axis = -body_m.x * 0.57 + body_m.z * 0.82 + warp;
        let lane = ((cross_axis / 420.0).rem_euclid(1.0) - 0.5).abs() * 420.0;

        // Steep-walled box coulee profile (flat scoured floor, dramatic stepped basalt walls)
        let wall = 1.0 - smoothstep(24.0, 52.0, lane);
        if wall > 0.01 {
            // Stepped dry-falls / cataract ledges every ~260 m along the spillway
            let step_phase = (flow_axis / 260.0 + fbm2(body_m / 900.0, seed ^ 0x33cc) * 0.4).rem_euclid(1.0);
            let cataract = smoothstep(0.0, 0.14, step_phase);
            let depth = (11.0 + 9.0 * cataract) * wall * scab_mask;

            // Giant current ripples (22 m wavelength asymmetric gravel megadunes on the coulee floor)
            let floor_mask = 1.0 - smoothstep(14.0, 28.0, lane);
            let ripple_phase = (flow_axis / 22.0 + warp * 0.04).rem_euclid(1.0);
            // Asymmetric stoss (0..0.72 gentle rise) and lee (0.72..1.0 steep drop)
            let ripple = if ripple_phase < 0.72 {
                ripple_phase / 0.72
            } else {
                (1.0 - ripple_phase) / 0.28
            };
            let ripple_h = (ripple * 2.8 - 1.0) * floor_mask * scab_mask;

            let delta = (-depth + ripple_h) * lod_fade;
            let surface = if floor_mask > 0.55 {
                Some((BlockId::Gravel, BlockId::Basalt))
            } else if wall > 0.35 {
                Some((BlockId::Basalt, BlockId::Basalt))
            } else {
                None
            };
            return MegafloodSample {
                delta_m: delta as f32,
                surface,
                veg_mult: (1.0 - wall * 0.88) as f32,
            };
        }
    }

    // -------------------------------------------------------------------------
    // 2. Exposed Glacial-Delta Parabolic Sand Dunes (Assiniboine / Spirit Sands)
    //    (elev 10..95 m gentle plains, wind-sculpted crescent slip-faces)
    // -------------------------------------------------------------------------
    let dune_mask = (1.0 - smoothstep(0.24, 0.38, prov))
        * smoothstep(10.0, 22.0, elev)
        * (1.0 - smoothstep(80.0, 120.0, elev))
        * (1.0 - smoothstep(0.18, 0.36, slope));
    if dune_mask > 0.02 {
        let wind_u = body_m.x * 0.76 - body_m.z * 0.65;
        let wind_v = body_m.x * 0.65 + body_m.z * 0.76;
        let bow = (fbm2(body_m / 240.0, seed ^ 0x77dd_88ee) - 0.5) * 34.0;
        let crest_phase = ((wind_u + bow) / 56.0 + (wind_v * 0.018).sin() * 0.45).rem_euclid(1.0);
        // Parabolic dune profile: long windward ramp, sharp downwind slip face
        let profile = if crest_phase < 0.76 {
            smoothstep(0.0, 0.76, crest_phase)
        } else {
            1.0 - smoothstep(0.76, 1.0, crest_phase)
        };
        let height = (profile * 7.5 - 1.4) * dune_mask * lod_fade;
        let sandy = dune_mask * (0.45 + 0.55 * profile);
        return MegafloodSample {
            delta_m: height as f32,
            surface: (sandy > 0.38).then_some((BlockId::Sand, BlockId::Sandstone)),
            veg_mult: (1.0 - sandy * 0.85).clamp(0.12, 1.0) as f32,
        };
    }

    // -------------------------------------------------------------------------
    // 3. Abandoned Proglacial Beach Ridges / Strandlines (Lake Agassiz style)
    //    (continuous stepped gravel/sand ridges along ancient lake elevation contours)
    // -------------------------------------------------------------------------
    let strand_mask = smoothstep(0.36, 0.50, prov)
        * (1.0 - smoothstep(0.54, 0.64, prov))
        * smoothstep(8.0, 16.0, elev)
        * (1.0 - smoothstep(68.0, 92.0, elev))
        * (1.0 - smoothstep(0.14, 0.28, slope));
    if strand_mask > 0.02 {
        // Former lake high-stand elevations (e.g., Herman, Norcross, Campbell strandlines)
        let wobble = (fbm2(body_m / 600.0, seed ^ 0x9911_aa22) - 0.5) * 3.2;
        let e = elev + wobble;
        let ridge_band = |target: f64| {
            let d = (e - target).abs();
            (1.0 - smoothstep(0.0, 2.6, d)).powi(2)
        };
        let r = ridge_band(22.0).max(ridge_band(38.0)).max(ridge_band(56.0));
        if r > 0.04 {
            let lift = r * 3.8 * strand_mask * lod_fade;
            return MegafloodSample {
                delta_m: lift as f32,
                surface: (r * strand_mask > 0.42).then_some((BlockId::Gravel, BlockId::Sand)),
                veg_mult: (1.0 - r * 0.45) as f32,
            };
        }
    }

    MegafloodSample { delta_m: 0.0, surface: None, veg_mult: 1.0 }
}
