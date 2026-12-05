//! Horizon occlusion: drop terrain chunks hidden behind nearer hills.
//!
//! The cave walk (`occlusion.rs`) cannot cull a valley behind a ridge: the
//! air above every ridge links all surface chunks. This pass treats the run
//! of *sealed* chunks under each column (no air path between any two faces,
//! so every straight ray through one hits an opaque block) as a solid slab
//! and keeps, per azimuth bin around the eye, the steepest slab top.
//!
//! A chunk is hidden when, in every bin it spans, it lies wholly beyond the
//! slab, its steepest ray slope is below the slab's, and the slab reaches down
//! past both the eye and the chunk. Any ray to it then crosses the slab
//! between its bottom and top, i.e. inside a sealed chunk.
//!
//! Only exact (LOD 0), settled meshes occlude; unknown chunks never do.
//! `VOXEL_HORIZON_CULL=1` turns it on, `=log` also prints counts. Flat
//! worlds only: bent planet chunks break the straight-column assumption.
use super::ChunkCache;
use crate::world::CHUNK_SIZE;
use glam::{IVec3, Vec2, Vec3};
use std::f32::consts::{PI, TAU};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU8, Ordering};

const BINS: usize = 2048;
/// Occluder footprints shrink (voxels) so one distance in the footprint holds
/// for every ray direction inside a bin, not only the sampled ones.
const SHRINK: f32 = 2.0;
/// Target footprints and tops grow by the draw sphere's torch/detail margin.
const GROW: f32 = 4.5;
const SIZE: f32 = CHUNK_SIZE as f32;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Off,
    On,
    Log,
}

/// Launch choice from `VOXEL_HORIZON_CULL`, read once.
fn env_mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("VOXEL_HORIZON_CULL").as_deref().map(str::trim) {
        Ok("1") | Ok("on") => Mode::On,
        Ok("log") => Mode::Log,
        _ => Mode::Off,
    })
}

/// Live override: 0 follows the env choice, 1 forces off, 2 forces on.
static LIVE: AtomicU8 = AtomicU8::new(0);

fn mode() -> Mode {
    match LIVE.load(Ordering::Relaxed) {
        1 => Mode::Off,
        2 if env_mode() == Mode::Log => Mode::Log,
        2 => Mode::On,
        _ => env_mode(),
    }
}

pub fn enabled() -> bool {
    mode() != Mode::Off
}

/// Switches the pass inside a running session; `None` returns to the env choice.
/// Counters are zeroed whenever the result is off so stale counts never show.
pub fn set_live(on: Option<bool>) {
    LIVE.store(
        match on {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        },
        Ordering::Relaxed,
    );
    if !enabled() {
        for slot in &COUNTS {
            slot.store(0, Ordering::Relaxed);
        }
    }
}

/// Live override, `None` when following the env choice.
pub fn live() -> Option<bool> {
    match LIVE.load(Ordering::Relaxed) {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

/// Whether the launch env turned the pass on.
pub fn env_enabled() -> bool {
    env_mode() != Mode::Off
}

/// Last draw list build: chunks offered to `Horizon::hides`, hidden, drawn, builds.
static COUNTS: [AtomicU32; 4] = [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)];

/// Overwrites the counters once per draw list build that built a horizon.
pub(super) fn record_frame(tested: usize, hidden: usize, drawn: usize) {
    for (slot, n) in COUNTS.iter().zip([tested, hidden, drawn]) {
        slot.store(u32::try_from(n).unwrap_or(u32::MAX), Ordering::Relaxed);
    }
    COUNTS[3].fetch_add(1, Ordering::Relaxed);
}

/// `[tested, hidden, drawn, builds]`; builds counts draw lists that ran the horizon pass.
pub fn last_frame() -> [u32; 4] {
    COUNTS.each_ref().map(|c| c.load(Ordering::Relaxed))
}

pub fn log_enabled() -> bool {
    mode() == Mode::Log
}

#[derive(Clone, Copy)]
struct Bin {
    /// (slab top - eye y) / `dist`; NEG_INFINITY when nothing occludes.
    slope: f32,
    /// Horizontal distance where every ray in the bin is inside the slab.
    dist: f32,
    /// Slab bottom (voxels).
    floor: f32,
}

const EMPTY: Bin = Bin { slope: f32::NEG_INFINITY, dist: 0.0, floor: 0.0 };

pub(super) struct Horizon {
    eye: Vec3,
    bins: Vec<Bin>,
}

/// Bin of an azimuth in radians, any range.
fn bin_of(angle: f32) -> i64 {
    ((angle + PI) / TAU * BINS as f32).floor() as i64
}

fn wrap(bin: i64) -> usize {
    bin.rem_euclid(BINS as i64) as usize
}

fn bin_angle(bin: i64) -> f32 {
    bin as f32 / BINS as f32 * TAU - PI
}

/// Azimuth range of a rectangle seen from `eye`, unwrapped around its centre.
/// `None` when the eye is inside (or on) it.
fn extent(eye: Vec2, lo: Vec2, hi: Vec2) -> Option<(f32, f32)> {
    if eye.x >= lo.x && eye.x <= hi.x && eye.y >= lo.y && eye.y <= hi.y {
        return None;
    }
    let centre = (lo + hi) * 0.5 - eye;
    let base = centre.y.atan2(centre.x);
    let (mut a, mut b) = (f32::INFINITY, f32::NEG_INFINITY);
    for corner in [lo, Vec2::new(hi.x, lo.y), hi, Vec2::new(lo.x, hi.y)] {
        let d = corner - eye;
        let mut rel = d.y.atan2(d.x) - base;
        rel -= (rel / TAU).round() * TAU;
        a = a.min(rel);
        b = b.max(rel);
    }
    Some((base + a, base + b))
}

/// Entry and exit distance of the ray from `eye` along `angle` through the
/// rectangle, if it hits.
fn ray_span(eye: Vec2, angle: f32, lo: Vec2, hi: Vec2) -> Option<(f32, f32)> {
    let dir = Vec2::new(angle.cos(), angle.sin());
    let (mut near, mut far) = (0.0f32, f32::INFINITY);
    for axis in 0..2 {
        let (o, d, l, h) = (eye[axis], dir[axis], lo[axis], hi[axis]);
        if d.abs() < 1e-9 {
            if o < l || o > h {
                return None;
            }
            continue;
        }
        let (t0, t1) = ((l - o) / d, (h - o) / d);
        near = near.max(t0.min(t1));
        far = far.min(t0.max(t1));
    }
    (near <= far).then_some((near, far))
}

fn footprint(coord: IVec3, margin: f32) -> (Vec2, Vec2) {
    let lo = Vec2::new(coord.x as f32 * SIZE, coord.z as f32 * SIZE);
    (lo - Vec2::splat(margin), lo + Vec2::splat(SIZE + margin))
}

/// A settled exact chunk with no air path between two distinct faces.
fn sealed(cache: &ChunkCache, coord: IVec3) -> bool {
    let Some(mesh) = cache.gpu_meshes.get(&coord) else { return false };
    if mesh.lod != 0 || mesh.outgoing_lod.is_some() {
        return false;
    }
    let Some(visibility) = mesh.connectivity.as_ref() else { return false };
    let links = visibility.links;
    !(0..6).any(|a| (a + 1..6).any(|b| links.connects(a, b)))
}

impl Horizon {
    pub(super) fn build(cache: &ChunkCache, eye: Vec3) -> Self {
        Self::build_within(cache, eye, None)
    }

    /// `build`, but with `max_m` set only columns whose footprint comes within
    /// `max_m` metres (horizontal) of the eye act as occluders. Fewer occluders
    /// can only hide fewer chunks, so the cull stays conservative.
    pub(super) fn build_within(cache: &ChunkCache, eye: Vec3, max_m: Option<f32>) -> Self {
        let mut bins = vec![EMPTY; BINS];
        let eye2 = Vec2::new(eye.x, eye.z);
        let mut ys: Vec<i32> = Vec::new();
        for (_, members) in cache.published_column_members() {
            if let (Some(max_m), Some(first)) = (max_m, members.first()) {
                let (lo, hi) = footprint(IVec3::new(first.x, 0, first.z), 0.0);
                if eye2.clamp(lo, hi).distance(eye2) > max_m {
                    continue;
                }
            }
            // Topmost contiguous sealed run whose bottom is at or below the eye.
            ys.clear();
            ys.extend(members.iter().filter(|&&c| sealed(cache, c)).map(|c| c.y));
            if ys.is_empty() {
                continue;
            }
            ys.sort_unstable();
            let Some(&any) = members.first() else { continue };
            let (mut best, mut run_lo) = (None, ys[0]);
            for i in 0..ys.len() {
                if i > 0 && ys[i] != ys[i - 1] + 1 {
                    run_lo = ys[i];
                }
                if run_lo as f32 * SIZE <= eye.y {
                    best = Some((run_lo, ys[i]));
                }
            }
            let Some((bottom, top)) = best else { continue };
            let column = IVec3::new(any.x, 0, any.z);
            let (lo, hi) = footprint(column, -SHRINK);
            let Some((a, b)) = extent(eye2, lo, hi) else { continue };
            let (top_y, floor) = ((top + 1) as f32 * SIZE, bottom as f32 * SIZE);
            // Only bins wholly inside the angular extent.
            for bin in (bin_of(a) + 1)..bin_of(b) {
                let mut dist = 0.0f32;
                let mut exit = f32::INFINITY;
                let mut hit = true;
                for t in [0.0, 0.5, 1.0] {
                    match ray_span(eye2, bin_angle(bin) + t * TAU / BINS as f32, lo, hi) {
                        Some((n, f)) => {
                            dist = dist.max(n);
                            exit = exit.min(f);
                        }
                        None => hit = false,
                    }
                }
                if !hit || dist > exit || dist <= 1.0 {
                    continue;
                }
                let slope = (top_y - eye.y) / dist;
                let slot = &mut bins[wrap(bin)];
                if slope > slot.slope {
                    *slot = Bin { slope, dist, floor };
                }
            }
        }
        Self { eye, bins }
    }

    pub(super) fn hides(&self, coord: IVec3) -> bool {
        let eye2 = Vec2::new(self.eye.x, self.eye.z);
        let (lo, hi) = footprint(coord, GROW);
        let Some((a, b)) = extent(eye2, lo, hi) else { return false };
        let near = eye2.clamp(lo, hi).distance(eye2);
        let far = [lo, Vec2::new(hi.x, lo.y), hi, Vec2::new(lo.x, hi.y)]
            .into_iter()
            .map(|c| c.distance(eye2))
            .fold(0.0f32, f32::max);
        let (bottom, top) = (coord.y as f32 * SIZE, (coord.y + 1) as f32 * SIZE + GROW);
        let rise = top - self.eye.y;
        let slope = if rise > 0.0 { rise / near.max(1e-3) } else { rise / far.max(1e-3) };
        (bin_of(a)..=bin_of(b)).all(|bin| {
            let slab = self.bins[wrap(bin)];
            slab.slope.is_finite() && near > slab.dist && bottom >= slab.floor && slope < slab.slope
        })
    }

    /// `hides`, but only for chunks whose footprint lies wholly beyond `min_m` horizontally.
    pub(super) fn hides_beyond(&self, coord: IVec3, min_m: f32) -> bool {
        let eye2 = Vec2::new(self.eye.x, self.eye.z);
        let (lo, hi) = footprint(coord, 0.0);
        eye2.clamp(lo, hi).distance(eye2) > min_m && self.hides(coord)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extent_wraps_across_the_negative_x_axis() {
        let eye = Vec2::ZERO;
        let (a, b) = extent(eye, Vec2::new(-40.0, -4.0), Vec2::new(-30.0, 4.0)).unwrap();
        assert!(b > a && b - a < 0.5, "{a} {b}");
        assert!(extent(eye, Vec2::splat(-1.0), Vec2::splat(1.0)).is_none());
    }

    #[test]
    fn ray_span_hits_a_box_ahead_only() {
        let (n, f) = ray_span(Vec2::ZERO, 0.0, Vec2::new(10.0, -1.0), Vec2::new(20.0, 1.0)).unwrap();
        assert!((n - 10.0).abs() < 1e-4 && (f - 20.0).abs() < 1e-4);
        assert!(ray_span(Vec2::ZERO, PI, Vec2::new(10.0, -1.0), Vec2::new(20.0, 1.0)).is_none());
    }
}
