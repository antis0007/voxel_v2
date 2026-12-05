//! Generator 699: an item gate.
//!
//! One passage of a complex becomes a bronze climb that no jump or mantle
//! takes. Magnetic boots walk up the bronze, and the quest keeps a pair in a
//! cache on the near side (`quest::KeyKind::Boots`). Two shapes:
//!
//! - Step: a passage that rises a whole level loses its ramp. Its floor runs
//!   level to an open shaft, a bronze face stands as tall as the level above,
//!   and the upper floor starts at the top of the face.
//! - Barrier: a level passage keeps its floor and gains a bronze block across
//!   it, with a shaft on both sides and headroom over the crest. Dungeons
//!   descend, so most complexes only offer this shape.
//!
//! The same gate carries the quest layer (locks, keys, lectern) onto the
//! shared surface line, where the generator 294 preview no longer applies.
use super::{Complex, Corr};
use crate::BlockId as B;
use glam::Vec3;

pub const VERSION: u32 = 699;
/// Open shaft in front of a face, metres along the passage.
pub const SHAFT: f32 = 2.5;
/// Thickness of a step's bronze face.
pub const FACE: f32 = 1.0;
/// Length of a barrier's crest along the passage.
pub const TOP: f32 = 2.0;
/// Height of a barrier: jump (1.3 m) plus mantle reach (1.9 m) falls short.
pub const RISE: f32 = 4.5;
/// Smallest floor rise that makes a step.
pub const MIN_RISE: f32 = 4.0;
/// Shortest stepped leg: shaft, face and a landing at both ends.
pub const MIN_LEG: f32 = SHAFT + FACE + 2.0;
/// Shortest level leg that holds a barrier, both shafts and two landings.
pub const MIN_FLAT_LEG: f32 = 2.0 * SHAFT + TOP + 2.0;
/// How far a foot cache stands from the bronze, along the passage.
const CACHE_OFF: f32 = SHAFT - 0.7;
/// Half-width of the foot cache's plinth.
const CACHE_HALF: f32 = 0.4;

/// True when the quest layer and the climb run at this generator version.
pub fn active(version: u32) -> bool {
    version >= VERSION
}

/// A climb passage measured along its run, in metres past the near face.
pub struct Shape {
    pub step: bool,
    /// The lower floor.
    pub lo: f32,
    /// Top of the bronze: the upper floor of a step, the crest of a barrier.
    pub crest: f32,
    /// The bronze runs from zero to here.
    pub bronze: f32,
    /// The climb's own space ends here.
    pub end: f32,
    /// Ceiling of the shafts and of the space over the crest.
    pub roof: f32,
}

pub fn shape(k: &Corr) -> Option<Shape> {
    if !k.climb {
        return None;
    }
    let (lo, hi) = (k.fa.min(k.fb), k.fa.max(k.fb));
    Some(if hi - lo >= MIN_RISE {
        Shape { step: true, lo, crest: hi, bronze: FACE, end: FACE, roof: hi + k.h }
    } else {
        Shape { step: false, lo, crest: lo + RISE, bronze: TOP, end: TOP + SHAFT, roof: lo + RISE + k.h }
    })
}

/// Offset from the passage's centre line toward its +across wall, and the half-width.
fn across(k: &Corr, m: Vec3) -> (f32, f32) {
    if k.along_x { (m.z - (k.z0 + k.z1) * 0.5, (k.z1 - k.z0) * 0.5) } else { (m.x - (k.x0 + k.x1) * 0.5, (k.x1 - k.x0) * 0.5) }
}

/// Distance along the passage to the nearest foot cache. A step has one, at
/// its lower end. A barrier is met from either side, so it has one in each
/// shaft; the app pays the boots out once.
fn to_cache(s: &Shape, past: f32) -> f32 {
    let near = (past + CACHE_OFF).abs();
    if s.step { near } else { near.min((past - s.bronze - CACHE_OFF).abs()) }
}

/// True within reach of a foot cache's crate, for the quest lookup.
pub fn at_foot_cache(k: &Corr, p: Vec3) -> bool {
    let (Some(s), Some(past)) = (shape(k), k.past_cliff(p.x, p.z)) else { return false };
    let (off, half) = across(k, p);
    to_cache(&s, past) < 1.0 && off.abs() <= half && (p.y - s.lo - 0.5).abs() < 1.5
}

/// Blocks of the shafts, the bronze, the headroom and the foot cache; `None`
/// leaves the voxel to the passage.
pub fn block(c: &Complex, k: &Corr, m: Vec3, v: f32) -> Option<B> {
    let s = shape(k)?;
    let past = k.past_cliff(m.x, m.z)?;
    if !(-SHAFT..s.end).contains(&past) || m.y < s.lo || m.y >= s.roof {
        return None;
    }
    // A salvage crate on a plinth against one wall of a shaft.
    let (off, half) = across(k, m);
    if c.quest.foot_cache && to_cache(&s, past) < CACHE_HALF && (off - (half - CACHE_HALF - 0.1)).abs() < CACHE_HALF {
        let fy = m.y - s.lo;
        if fy < 0.5 {
            return Some(B::Cobblestone);
        }
        if fy < 0.5 + v {
            return Some(B::SalvageCrate);
        }
    }
    Some(if (0.0..s.bronze).contains(&past) && m.y < s.crest { B::BronzeBlock } else { B::Air })
}
