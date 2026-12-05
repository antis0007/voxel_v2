//! The spun drum's stair voxels share one cylinder, the way the Manyfold
//! shell's do (`engine_worldgen::manyfold::ShellCurve`): the mesher pins the
//! stair corners onto it and the walking body treats the hull as that cylinder,
//! so the floor curves instead of stepping. Blocks are untouched.
use super::{config, Habitat};
use crate::world::World;
use glam::{DVec3, IVec3, Vec3};
use std::sync::{atomic::{AtomicUsize, Ordering}, RwLock};

/// Pinned band and the edge where the pin meets the unmoved mesh, in voxels.
/// A stair corner lies within half a cell diagonal of the cylinder.
const FLAT: f32 = 0.72;
const SKIN: f32 = 1.05;
/// The endcap rim shares the hull's corners, so the span includes both ends.
const END_SLACK_M: f32 = 0.01;
/// Feet rest this far inside the cylinder, metres.
const CONTACT_M: f32 = 0.02;

/// Inner face of one drum hull. The axis runs along +X from `centre`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Drum {
    /// Axis point at the cabin-side endcap, metres.
    pub centre: DVec3,
    pub radius: f32,
    pub length: f32,
    pub shell: f32,
    /// Other faces pinned round: the outer hull and a wheel roof's two faces.
    /// Zero is unused. Only the mesh reads these; the body walks `radius`.
    pub skins: [f32; 3],
}

/// Squared axis distances of every pinned band of one drum.
pub struct Band([std::ops::Range<f32>; 4]);

impl Band {
    pub fn contains(&self, squared: &f32) -> bool { self.0.iter().any(|band| band.contains(squared)) }
}

impl Drum {
    pub fn of(h: &Habitat) -> Self {
        Self {
            centre: h.origin.as_dvec3() + DVec3::new(11.0, f64::from(h.radius()), 0.0),
            radius: h.radius(),
            length: h.length(),
            shell: config().shell_m as f32,
            skins: {
                let roof = h.bore.and_then(|b| b.roof());
                [h.radius() + config().shell_m as f32, roof.unwrap_or(0.0),
                    roof.map_or(0.0, |roof| roof - super::geometry::ROOF_SHELL_M)]
            },
        }
    }

    /// `point` in metres from the axis start; x runs along the axis.
    pub fn local(self, point: DVec3) -> Vec3 { (point - self.centre).as_vec3() }

    pub fn spans(self, along: f32) -> bool {
        (-END_SLACK_M..=self.length + END_SLACK_M).contains(&along)
    }

    fn faces(self) -> [f32; 4] { [self.radius, self.skins[0], self.skins[1], self.skins[2]] }

    /// Squared axis distances of the only bands where mesh vertices move.
    pub fn band(self, voxel_m: f32) -> Band {
        Band(self.faces().map(|face| if face > 0.0 {
            (face - SKIN * voxel_m).max(0.0).powi(2)..(face + SKIN * voxel_m).powi(2)
        } else { 0.0..0.0 }))
    }

    /// Whether a point this far along the axis and this far off it is moved.
    pub fn bends(self, rel: Vec3, voxel_m: f32) -> bool {
        self.spans(rel.x) && self.band(voxel_m).contains(&(rel.y * rel.y + rel.z * rel.z))
    }

    /// Move a point onto the cylinder when it sits in the stair band.
    pub fn project(self, point: DVec3, voxel_m: f32) -> DVec3 {
        let rel = self.local(point);
        let r = rel.y.hypot(rel.z);
        if r < 0.2 || !self.spans(rel.x) { return point; }
        // Faces stand at least two metres apart, so the nearest is the only one in reach.
        let face = self.faces().into_iter().filter(|&face| face > 0.0)
            .min_by(|a, b| (r - a).abs().total_cmp(&(r - b).abs())).unwrap_or(self.radius);
        let curved = face + pin_offset(r - face, voxel_m);
        self.centre + Vec3::new(rel.x, rel.y / r * curved, rel.z / r * curved).as_dvec3()
    }

    /// A cell centre inside the hull wall, which collision reads as the cylinder.
    pub fn hull(self, cell_centre: DVec3) -> bool {
        let rel = self.local(cell_centre);
        let off = rel.y.hypot(rel.z) - self.radius;
        self.spans(rel.x) && off > 0.0 && off < self.shell
    }

    /// Whether a ball at `point` presses through the cylinder into the cell
    /// spanning `lo..hi`. Everything is in metres.
    pub fn stops(self, point: DVec3, ball: f32, lo: DVec3, hi: DVec3) -> bool {
        let rel = self.local(point);
        let r = rel.y.hypot(rel.z);
        if r < 0.2 || r + ball <= self.radius - CONTACT_M { return false; }
        // The cell blocks only where it stands on the ball's own radius line.
        let dir = Vec3::new(0.0, rel.y / r, rel.z / r);
        let (lo, hi) = (self.local(lo), self.local(hi));
        let mut near = 0.0f32;
        let mut far = r + self.shell + 2.0;
        if rel.x < lo.x || rel.x > hi.x { return false; }
        for axis in 1..3 {
            if dir[axis].abs() < 1e-8 {
                if lo[axis] > 0.0 || hi[axis] < 0.0 { return false; }
                continue;
            }
            let (a, b) = (lo[axis] / dir[axis], hi[axis] / dir[axis]);
            near = near.max(a.min(b));
            far = far.min(a.max(b));
            if near > far { return false; }
        }
        true
    }
}

fn pin_offset(offset: f32, voxel_m: f32) -> f32 {
    let (flat, skin) = (FLAT * voxel_m, SKIN * voxel_m);
    let a = offset.abs();
    if a <= flat { return 0.0; }
    if a >= skin { return offset; }
    let t = (a - flat) / (skin - flat);
    let s = t * t * (3.0 - 2.0 * t);
    // s * a meets the unmoved mesh with a matching slope.
    offset.signum() * s * a
}

/// The built drum whose hull `point` (metres) stands in or beside.
pub fn at(world: &World, point: DVec3) -> Option<Drum> {
    world.orbital.habitats.habitats.iter().filter(|h| h.ready).map(Drum::of).find(|d| {
        let rel = d.local(point);
        d.spans(rel.x) && rel.y.hypot(rel.z) < d.radius + d.shell + 2.0
    })
}

// Mesh workers read the drums without a `World`. Chunk sources are generated
// long before a habitat is registered beside them, so the drum cannot ride on
// the chunk the way the Manyfold flag does.
static PUBLISHED: RwLock<Vec<Drum>> = RwLock::new(Vec::new());
static COUNT: AtomicUsize = AtomicUsize::new(0);

/// Hands the current drums to the mesher. Unit tests keep meshes straight so
/// one test's habitat cannot bend another test's chunk.
pub(super) fn publish(habitats: &[Habitat]) {
    // `VOXEL_REVIEW_FLAT_DRUM=1` keeps the stairs for a before/after capture.
    static FLAT_REVIEW: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if cfg!(test) || *FLAT_REVIEW.get_or_init(|| std::env::var_os("VOXEL_REVIEW_FLAT_DRUM").is_some()) { return; }
    if habitats.is_empty() && COUNT.load(Ordering::Relaxed) == 0 { return; }
    let drums: Vec<Drum> = habitats.iter().map(Drum::of).collect();
    let Ok(mut published) = PUBLISHED.write() else { return };
    if *published != drums {
        COUNT.store(drums.len(), Ordering::Relaxed);
        *published = drums;
    }
}

/// The drum whose stair band can reach `chunk`, for the mesher.
pub fn for_chunk(chunk: IVec3, voxel_m: f32) -> Option<Drum> {
    if COUNT.load(Ordering::Relaxed) == 0 { return None; }
    let size = f64::from(crate::world::CHUNK_SIZE as f32 * voxel_m);
    let lo = chunk.as_dvec3() * size;
    let published = PUBLISHED.read().ok()?;
    published.iter().copied().find(|d| {
        let reach = f64::from(d.radius + d.shell + SKIN * voxel_m);
        let (a, b) = (lo - d.centre, lo + DVec3::splat(size) - d.centre);
        a.x <= f64::from(d.length + END_SLACK_M) && b.x >= -f64::from(END_SLACK_M)
            && a.y <= reach && b.y >= -reach && a.z <= reach && b.z >= -reach
    })
}
