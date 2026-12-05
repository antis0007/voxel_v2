//! The moon as a walkable voxel realm.
//!
//! The ground is the heightfield of `moon`, the same one the ground mesh draws
//! from space. A voxel world is flat, so the sphere is laid out as six charts,
//! one per cube face, side by side along x. A chart keeps angles even from its
//! centre to its edges (arc metres along both axes) and runs on past the edge
//! of its face, so the ground continues in view there; a body past the edge is
//! still on this chart, standing on ground that another chart also shows.
use crate::{BlockId, ColumnSample, WorldSampleConfig, moon};
use glam::{DVec3, IVec3, Vec3};

/// Radius of the body, metres; `star_systems.ron` gives the moon the same.
pub const RADIUS_M: f64 = 4_000.0;
/// Index of `moon` among the bodies of `star_systems.ron`. The ground mesh
/// seeds the heightfield with it, so the realm must too.
pub const BODY: u16 = 2;
/// World height of the body's mean radius, metres.
pub const DATUM_M: f32 = 192.0;
/// Distance between chart centres along x, metres.
pub const FACE_SPACING_M: f64 = 16_384.0;
/// A chart runs this many radians from its centre; a face ends at a quarter turn's half.
const CHART_REACH: f64 = 1.2;
/// Loose regolith over the rock, metres.
const REGOLITH_M: f32 = 2.0;

/// Seed of the moon's heightfield for a world seed.
pub fn body_seed(seed: u32) -> u32 {
    seed ^ u32::from(BODY)
}

/// Outward normal and the two in-plane axes of a cube face.
fn axes(face: usize) -> (DVec3, DVec3, DVec3) {
    match face {
        0 => (DVec3::X, DVec3::Z, DVec3::Y),
        1 => (DVec3::NEG_X, DVec3::NEG_Z, DVec3::Y),
        2 => (DVec3::Y, DVec3::X, DVec3::Z),
        3 => (DVec3::NEG_Y, DVec3::X, DVec3::NEG_Z),
        4 => (DVec3::Z, DVec3::NEG_X, DVec3::Y),
        _ => (DVec3::NEG_Z, DVec3::X, DVec3::Y),
    }
}

/// Unit direction from the body's centre under realm metres `(x, z)`.
pub fn dir_at(x_m: f64, z_m: f64) -> DVec3 {
    let face = (x_m / FACE_SPACING_M).round().clamp(0.0, 5.0);
    let (n, a, b) = axes(face as usize);
    let angle = |metres: f64| (metres / RADIUS_M).clamp(-CHART_REACH, CHART_REACH).tan();
    (n + a * angle(x_m - face * FACE_SPACING_M) + b * angle(z_m)).normalize()
}

/// Realm metres `(x, z)` over body direction `dir`, on the chart of the face it points through.
pub fn chart_at(dir: DVec3) -> (f64, f64) {
    let dir = dir.normalize_or(DVec3::X);
    let face = (0..6).max_by(|&i, &j| dir.dot(axes(i).0).total_cmp(&dir.dot(axes(j).0))).unwrap_or(0);
    let (n, a, b) = axes(face);
    let along = dir.dot(n).max(1e-6);
    (face as f64 * FACE_SPACING_M + (dir.dot(a) / along).atan() * RADIUS_M, (dir.dot(b) / along).atan() * RADIUS_M)
}

/// Ground height in world metres and lava-plain share at realm metres `(x, z)`.
pub fn ground(seed: u32, x_m: f32, z_m: f32) -> (f32, f32) {
    let surface = moon::surface_sampled(body_seed(seed), RADIUS_M, dir_at(f64::from(x_m), f64::from(z_m)), 0.0);
    (DATUM_M + surface.height as f32, surface.maria)
}

pub fn column(cfg: &WorldSampleConfig, x: i32, z: i32) -> ColumnSample {
    let vm = cfg.voxel_meters();
    let (top, maria) = ground(cfg.seed, (x as f32 + 0.5) * vm, (z as f32 + 0.5) * vm);
    ColumnSample {
        deposit_m: 0.0,
        deposit_bed_surface: BlockId::Ash,
        height: cfg.blocks_for_height(top),
        surface: BlockId::Ash,
        filler: if maria > 0.5 { BlockId::Basalt } else { BlockId::Stone },
        vegetation_density: 0.0,
        cave: Default::default(),
    }
}

pub fn block(cfg: &WorldSampleConfig, p: IVec3) -> BlockId {
    let vm = cfg.voxel_meters();
    let m = (p.as_vec3() + Vec3::splat(0.5)) * vm;
    BlockColumn::new(cfg, m.x, m.z).block(m.y)
}

/// One column of the realm: the heightfield is read once, then any height is a comparison.
pub(crate) struct BlockColumn {
    top: f32,
    maria: f32,
}

impl BlockColumn {
    pub(crate) fn new(cfg: &WorldSampleConfig, x: f32, z: f32) -> Self {
        let (top, maria) = ground(cfg.seed, x, z);
        Self { top, maria }
    }

    pub(crate) fn block(&self, y: f32) -> BlockId {
        if y >= self.top {
            BlockId::Air
        } else if y >= self.top - REGOLITH_M * (1.0 - 0.5 * self.maria) {
            // Lava plains are younger, so their dust is thinner.
            BlockId::Ash
        } else if self.maria > 0.5 {
            BlockId::Basalt
        } else {
            BlockId::Stone
        }
    }
}

/// Feet position in voxels over body direction `dir`.
pub fn feet(cfg: &WorldSampleConfig, dir: DVec3) -> Vec3 {
    let vm = cfg.voxel_meters();
    let (x, z) = chart_at(dir);
    let cell = IVec3::new((x as f32 / vm).floor() as i32, 0, (z as f32 / vm).floor() as i32);
    let top = column(cfg, cell.x, cell.z).height;
    Vec3::new(cell.x as f32 + 0.5, (top + 1) as f32 + 0.02 / vm, cell.z as f32 + 0.5)
}

/// Feet position in voxels for an arrival with no landing site: the middle of the first chart.
pub fn spawn(cfg: &WorldSampleConfig) -> Vec3 {
    feet(cfg, DVec3::X)
}
