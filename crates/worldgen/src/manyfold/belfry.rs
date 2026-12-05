//! The Belfry Beneath the Square: one persistent place, three fixed folds.
//! All dimensions and portal mouths are metres. Decoration never chooses routes.
use crate::{BlockId as B, ColumnSample, WorldSampleConfig};
use glam::{IVec3, Vec3};

/// Bounded Stillcourt expedition with rigid folds and a supported roof orchard.
pub const VERSION: u32 = 403;
pub const ARRIVAL: Vec3 = Vec3::new(-20.0, 40.0, -12.0);
pub const SOCKET: Vec3 = Vec3::new(65.2, 50.0, 12.0);
pub const CRADLE: Vec3 = Vec3::new(65.0, 50.0, 23.0);
pub const MARK: Vec3 = Vec3::new(-8.5, 41.5, 5.5);

pub fn enabled(version: u32) -> bool { version == VERSION }

#[derive(Clone, Copy)]
pub struct Mouth { pub center: Vec3, pub up: Vec3, pub normal: Vec3 }
#[derive(Clone, Copy)]
pub struct Fold { pub a: Mouth, pub b: Mouth, pub freight: bool }

pub fn folds() -> [Fold; 3] {
    let mouth = |center, up, normal| Mouth { center, up, normal };
    [
        Fold { a: mouth(Vec3::new(32.0, 41.6, 14.0), Vec3::Y, -Vec3::Z),
            b: mouth(Vec3::new(0.0, 29.6, -10.0), Vec3::Y, Vec3::Z), freight: false },
        Fold { a: mouth(Vec3::new(12.0, 29.6, 12.0), Vec3::Y, -Vec3::Z),
            b: mouth(Vec3::new(65.6, 76.0, -12.0), Vec3::X, Vec3::Z), freight: false },
        Fold { a: mouth(Vec3::new(65.6, 47.0, 5.0), Vec3::X, Vec3::Z),
            b: mouth(Vec3::new(-6.0, 41.6, -14.0), Vec3::Y, Vec3::Z), freight: true },
    ]
}

/// Orchard coordinates (across, height, along). A proper quarter turn, no scale.
pub fn orchard(p: Vec3) -> Vec3 { Vec3::new(64.0 - p.y, p.x - 64.0, p.z) }
pub fn from_orchard(p: Vec3) -> Vec3 { Vec3::new(64.0 + p.y, 64.0 - p.x, p.z) }

pub fn field(p: Vec3) -> Vec3 {
    if p.x > 48.0 && (32.0..100.0).contains(&p.y) && (-32.0..42.0).contains(&p.z) {
        -Vec3::X * 24.0
    } else { -Vec3::Y * 24.0 }
}

pub fn contains(p: Vec3) -> bool {
    p.is_finite() && p.x > -38.0 && p.x < 100.0 && p.y > 8.0 && p.y < 110.0
        && p.z > -40.0 && p.z < 80.0
}

fn inside(p: Vec3, lo: [f32; 3], hi: [f32; 3]) -> bool {
    p.cmpge(Vec3::from_array(lo)).all() && p.cmplt(Vec3::from_array(hi)).all()
}
fn floor(p: Vec3, x0: f32, x1: f32, z0: f32, z1: f32, y: f32) -> bool {
    inside(p, [x0, y - 2.0, z0], [x1, y, z1])
}

fn arch(p: Vec3, x: f32, y: f32, z: f32) -> Option<B> {
    let q = p - Vec3::new(x, y, z);
    if q.x.abs() < 3.0 && q.z.abs() < 0.5 && (0.0..5.0).contains(&q.y) {
        return Some(if q.x.abs() >= 2.0 || q.y >= 3.5 { B::Limestone } else { B::Air });
    }
    None
}

fn tree(p: Vec3, x: f32, z: f32, seed: u32) -> Option<B> {
    let q = p - Vec3::new(x, 0.0, z);
    if q.x.abs() < 0.5 && q.z.abs() < 0.5 && (0.0..5.0).contains(&q.y) { return Some(B::Log); }
    let height = 4.0 + (seed % 2) as f32;
    if (3.0..height + 2.0).contains(&q.y) && q.x.abs() + q.z.abs() < 3.5
        && q.x.abs() < 2.5 && q.z.abs() < 2.5 { return Some(B::Leaves); }
    None
}

fn upper(p: Vec3, seed: u32) -> Option<B> {
    // The recovery stair cuts through the terrace, with six metres of headroom.
    if inside(p, [-28.0, 24.0, -26.0], [-20.0, 48.0, 2.0]) {
        let top = 28.0 + ((p.z + 24.0) / 2.0).floor().clamp(0.0, 12.0);
        return Some(if p.y < top { B::StoneBricks } else { B::Air });
    }
    // One continuous marked wall can be seen from both floors and through the fold.
    if inside(p, [-9.0, 28.0, -6.0], [-8.0, 47.0, 10.0]) {
        if p.z.abs() < 2.0 && ((40.0..43.0).contains(&p.y) || (28.0..31.0).contains(&p.y)) {
            return Some(B::Air);
        }
        return Some(if (4.0..6.0).contains(&p.z) { B::LapisBrick } else { B::Limestone });
    }
    // An open central well reveals the real undersquare, not a second copy.
    let well = inside(p, [-8.0, 28.0, -6.0], [8.0, 48.0, 8.0]);
    if !well && floor(p, -24.0, 40.0, -22.0, 26.0, 40.0) { return Some(B::Limestone); }
    if !well && inside(p, [-24.0, 34.0, -22.0], [40.0, 38.0, 26.0]) { return Some(B::StoneBricks); }
    // Parapets around the well leave broad routes on all four sides.
    if (40.0..41.0).contains(&p.y)
        && ((p.x >= -9.0 && p.x < 9.0 && ((-7.0..-6.0).contains(&p.z) || (8.0..9.0).contains(&p.z)))
            || (p.z >= -6.0 && p.z < 8.0 && ((-9.0..-8.0).contains(&p.x) || (8.0..9.0).contains(&p.x)))) {
        return Some(B::StoneBricks);
    }
    // Two route walls: the north garden stays open; the near service plug is mineable.
    if (40.0..46.0).contains(&p.y) && (-6.0..26.0).contains(&p.z)
        && ((14.0..15.0).contains(&p.x) || (24.0..25.0).contains(&p.x)) {
        if (8.0..13.0).contains(&p.z) && p.y < 44.0 {
            return Some(if p.x < 15.0 { B::Limestone } else { B::Air });
        }
        return Some(B::Limestone);
    }
    for (x, z) in [(18.0, -15.0), (29.0, -15.0), (36.0, -5.0)] {
        if let Some(b) = tree(p - Vec3::Y * 40.0, x, z, seed) { return Some(b); }
        if floor(p, x - 3.0, x + 3.0, z - 3.0, z + 3.0, 40.0) { return Some(B::Grass); }
    }
    // Refuge canopy and work surfaces; the arrival shaft stays outside the furniture.
    if inside(p, [-23.0, 45.0, -19.0], [-15.0, 46.0, 9.0]) { return Some(B::Planks); }
    if (40.0..45.0).contains(&p.y) && ((-23.0..-22.0).contains(&p.x) || (-16.0..-15.0).contains(&p.x))
        && ((-19.0..-18.0).contains(&p.z) || (8.0..9.0).contains(&p.z)) { return Some(B::Log); }
    if inside(p, [-22.0, 40.0, 3.0], [-18.0, 41.0, 4.0]) { return Some(B::Planks); }
    if inside(p, [-22.0, 40.0, 6.0], [-20.0, 42.0, 7.0]) { return Some(B::Bookcase); }
    arch(p, 32.0, 40.0, 14.0).or_else(|| arch(p, -6.0, 40.0, -14.0))
}

fn roof(p: Vec3, seed: u32) -> Option<B> {
    let q = orchard(p);
    // Broad lower catching shelf and its ordinary staircase back to the orchard.
    if floor(q, -27.0, 27.0, -25.0, 37.0, -4.0) { return Some(B::StoneBricks); }
    if inside(q, [-26.0, -6.0, -24.0], [-21.0, 6.0, -12.0]) {
        let top = -4.0 + ((q.z + 22.0) / 2.0).floor().clamp(0.0, 4.0);
        return Some(if q.y < top { B::StoneBricks } else { B::Air });
    }
    if floor(q, -21.0, 23.0, -19.0, 33.0, 0.0) {
        return Some(if q.x < 6.0 && q.z > -4.0 { B::Grass } else { B::Limestone });
    }
    if (0.0..1.0).contains(&q.y) && ((q.x >= -21.0 && q.x < 23.0 && ((-19.0..-18.0).contains(&q.z) || (32.0..33.0).contains(&q.z)))
        || (q.z >= -18.0 && q.z < 32.0 && ((-21.0..-20.0).contains(&q.x) || (22.0..23.0).contains(&q.x)))) {
        return Some(B::StoneBricks);
    }
    for (x, z) in [(-13.0, 3.0), (-13.0, 18.0), (-3.0, 24.0), (-3.0, 5.0)] {
        if let Some(b) = tree(q, x, z, seed) { return Some(b); }
    }
    if let Some(b) = arch(q, -12.0, 0.0, -12.0).or_else(|| arch(q, 17.0, 0.0, 5.0)) { return Some(b); }
    // Freight throat: docking removes only these baseline copper shutter cells.
    if shutter(p) { return Some(B::CopperBlock); }
    if inside(q, [12.0, 0.0, 2.0], [23.0, 5.0, 14.0])
        && (q.x < 13.0 || q.x >= 22.0 || q.y >= 4.0) { return Some(B::StoneBricks); }
    if inside(q, [13.0, 0.0, 11.0], [15.0, 0.5, 13.0]) { return Some(B::CopperBlock); }
    // The belfry has four piers, a high open crown and a real side aisle around the guard.
    if inside(q, [7.0, 0.0, 17.0], [21.0, 14.0, 31.0]) {
        let pier = (q.x < 9.0 || q.x >= 19.0) && (q.z < 19.0 || q.z >= 29.0);
        if pier || (q.y >= 10.0 && q.y < 11.0) { return Some(B::Limestone); }
        if q.y >= 13.0 { return Some(B::CopperBlock); }
        if inside(q, [12.0, 7.0, 22.0], [16.0, 10.0, 26.0]) { return Some(B::CopperBlock); }
    }
    // An open slit overlooks an actual bounded cistern diorama beyond the orchard.
    if inside(q, [-21.0, 0.0, 32.0], [23.0, 8.0, 33.0]) && (q.x < 7.0 || q.x >= 20.0 || q.y >= 5.0) {
        return Some(B::Limestone);
    }
    None
}

pub fn shutter(p: Vec3) -> bool {
    inside(orchard(p), [13.0, 0.0, 8.0], [22.0, 4.0, 9.0])
}

pub fn block(cfg: &WorldSampleConfig, cell: IVec3) -> B {
    let p = (cell.as_vec3() + Vec3::splat(0.5)) * cfg.voxel_meters();
    if !inside(p, [-30.0, 20.0, -30.0], [96.0, 104.0, 76.0]) { return B::Air; }
    // The Hall return shaft uses the existing crossing interaction and save path.
    if inside(p, [-21.0, 39.0, -13.0], [-19.0, 40.0, -11.0]) { return B::LightlessShaft; }
    if let Some(b) = roof(p, cfg.seed) { return b; }
    if let Some(b) = upper(p, cfg.seed) { return b; }
    if let Some(b) = arch(p, 0.0, 28.0, -10.0).or_else(|| arch(p, 12.0, 28.0, 12.0)) { return b; }
    if floor(p, -30.0, 82.0, -30.0, 40.0, 28.0) { return B::StoneBricks; }
    // Low screens let the undersquare guardian be avoided along the outer gallery.
    if inside(p, [4.0, 28.0, -3.0], [5.0, 31.0, 7.0]) { return B::Limestone; }
    if inside(p, [18.0, 28.0, -3.0], [19.0, 31.0, 7.0]) { return B::Limestone; }
    if inside(p, [50.0, 20.0, 44.0], [94.0, 22.0, 74.0]) { return B::StoneBricks; }
    if inside(p, [50.0, 22.0, 44.0], [94.0, 23.0, 74.0]) { return B::Water; }
    for x in [54.0, 70.0, 86.0] {
        if inside(p, [x, 22.0, 52.0], [x + 4.0, 35.0 + (x - 54.0) * 0.2, 57.0]) { return B::Limestone; }
    }
    for at in lights() {
        if inside(p, at.to_array(), (at + Vec3::ONE).to_array()) { return B::AmberCap; }
    }
    B::Air
}

pub fn lights() -> [Vec3; 7] {
    [Vec3::new(-18.0, 44.0, -5.0), Vec3::new(30.0, 44.0, 12.0),
        Vec3::new(-10.0, 31.0, 5.0), Vec3::new(10.0, 31.0, 10.0),
        from_orchard(Vec3::new(-10.0, 3.0, -10.0)), from_orchard(Vec3::new(10.0, 3.0, 20.0)),
        from_orchard(Vec3::new(20.0, 3.0, 12.0))]
}

pub fn column(cfg: &WorldSampleConfig) -> ColumnSample {
    ColumnSample { deposit_m: 0.0, deposit_bed_surface: B::Stone, height: cfg.blocks_for_height(40.0),
        surface: B::Limestone, filler: B::StoneBricks, vegetation_density: 0.0, cave: Default::default() }
}

pub fn bands(cfg: &WorldSampleConfig, cx: i32, cz: i32) -> [(f32, f32); 2] {
    let width = 32.0 * cfg.voxel_meters();
    let x = cx as f32 * width;
    let z = cz as f32 * width;
    if x + width <= -30.0 || x >= 96.0 || z + width <= -30.0 || z >= 76.0 { return [(1.0, 0.0); 2]; }
    if x + width > 58.0 { [(20.0, 104.0), (1.0, 0.0)] } else { [(20.0, 48.0), (1.0, 0.0)] }
}

pub fn shortcut_cells(cfg: &WorldSampleConfig) -> Vec<(IVec3, B)> {
    let mut cells = Vec::new();
    let scale = cfg.voxel_meters();
    let lo = (Vec3::new(64.0, 42.0, 8.0) / scale).floor().as_ivec3();
    let hi = (Vec3::new(68.0, 51.0, 9.0) / scale).ceil().as_ivec3();
    for z in lo.z..hi.z { for y in lo.y..hi.y { for x in lo.x..hi.x {
        let cell = IVec3::new(x,y,z);
        if shutter((cell.as_vec3() + Vec3::splat(0.5)) * scale) { cells.push((cell, B::CopperBlock)); }
    } } }
    cells
}
