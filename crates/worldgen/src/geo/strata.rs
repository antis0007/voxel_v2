//! Generator 731 bedding of Hills and Ridged ground.
//!
//! Sedimentary beds were laid level and then folded. `fold` is that fold as a
//! height in metres, so `y + fold(x, z)` is the structural height of a point:
//! it is constant along a bed and beds dip wherever the fold has a gradient
//! (typically 25 degrees, up to about 45). Rock type, the benches resistant
//! beds hold on a slope and the bands the far shader paints are all read from
//! that one height, so a cliff, its ledges and its distant colour agree.
//!
//! `bedding_height` and `bedding_bands` in `world_shader.wgsl` repeat `fold`
//! and `bed` constant for constant; change both sides together. The fold has
//! no seed for that reason: the shader has none.
use engine_content::BlockId;

use super::noise::smoothstep;

/// Mean thickness of one formation and of one bed inside it, metres.
const FORMATION_M: f64 = 17.0;
const BED_M: f64 = 6.0;
/// Largest height a resistant formation adds or removes on an exposed slope.
/// Kept below the thinnest formation so the benched surface stays single valued.
const BENCH_M: f64 = 11.0;

/// Structural lift of the beds at a world point, metres.
pub fn fold(x: f64, z: f64) -> f64 {
    240.0 * (x / 610.0 + 1.3 * (z / 940.0).sin()).sin()
        + 80.0 * (z / 270.0 + x / 390.0 + 2.0).sin()
        + 14.0 * (x / 61.0 - z / 83.0).sin()
}

#[derive(Clone, Copy, Debug)]
pub struct Bed {
    /// 0 for a weak recessive formation, 1 for a massive cliff former.
    pub resist: f64,
    /// Position inside the formation, 0 at its base and 1 at its top.
    pub phase: f64,
    /// On the thin weak parting between two beds.
    pub parting: bool,
}

/// The bed at structural height `s`. Thickness is uneven because the height
/// is stretched along itself: formations run about 4 to 32 m.
pub fn bed(s: f64) -> Bed {
    let t = s + 8.0 * (s / 19.0).sin() + 3.0 * (s / 7.3 + 1.7).sin();
    let f = t / FORMATION_M;
    let unit = f.floor();
    let b = t / BED_M;
    let contact = (b + 0.5).floor();
    Bed {
        resist: (unit * 0.618_034 + 0.31).rem_euclid(1.0),
        phase: f - unit,
        parting: (b - contact).abs() < 0.13 && (contact * 0.754_878 + 0.11).rem_euclid(1.0) > 0.42,
    }
}

/// Height a fully exposed slope gains from differential erosion at structural
/// height `s`: a resistant formation stands as a cliff over a bench cut along
/// its base, a weak one keeps the plain slope. Zero at every formation contact.
pub fn bench(s: f64) -> f64 {
    let b = bed(s);
    (smoothstep(0.30, 0.70, b.phase) - b.phase) * BENCH_M * smoothstep(0.35, 0.75, b.resist)
}

/// Rock of the bed at structural height `s`. `dry` is 0 under a soil climate
/// and 1 in badlands, where weak mudstone and clay beds lie between sandstone
/// caps instead of limestone and grey stone.
pub fn rock(s: f64, dry: f64) -> BlockId {
    let b = bed(s);
    if dry > 0.5 {
        // Pale sandstone and grey claystone, with thin dark seams on the partings.
        if b.resist > 0.66 { BlockId::Sandstone }
        else if b.parting { BlockId::Mud }
        else if b.resist > 0.36 { BlockId::Clay }
        else { BlockId::Sandstone }
    } else if b.resist > 0.62 { BlockId::Limestone }
    else if b.resist > 0.38 || b.resist < 0.16 { BlockId::Stone }
    else { BlockId::Sandstone }
}
