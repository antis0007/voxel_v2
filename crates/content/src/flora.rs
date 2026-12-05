//! Flora pack plant shapes and their selection bounds inside the cell.
//! Paddy and wetland plants may rise above their water cell; the cell above stays air.
use crate::BlockId as B;
use glam::{IVec3, Vec3};

/// One plant part in cell units; `color` overrides the block colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Part {
    pub lo: Vec3,
    pub hi: Vec3,
    pub color: Option<[f32; 3]>,
    /// Root, left edge, raised midrib, right edge and tip of a folded leaf.
    pub leaf: Option<[Vec3; 5]>,
    /// Drawn with the Leaves surface so it continues the canopy around it.
    pub canopy: bool,
}

const LEAF: [f32; 3] = [0.24, 0.46, 0.18];
const DARK_LEAF: [f32; 3] = [0.17, 0.34, 0.13];
const STEM: [f32; 3] = [0.30, 0.42, 0.18];
const WOOD: [f32; 3] = [0.42, 0.30, 0.18];

pub fn is_flora(b: B) -> bool {
    (B::Kelp as u16..=B::IronFern as u16).contains(&(b as u16)) && !matches!(b, B::Pumpkin | B::Melon)
        || b == B::CropHarvester
        || b == B::MobGrinder
        || matches!(b, B::ImpChunk | B::CoalBloom)
}

/// Plants that occupy a water cell: the mesher keeps the water around and over them.
pub fn is_submerged(b: B) -> bool {
    matches!(b, B::Kelp | B::Seagrass | B::WaterShoot | B::RiceCrop | B::Cattail)
}

/// Plants hung from the block above them.
pub fn hangs(b: B) -> bool {
    matches!(b, B::CaveVine | B::GlowBerries | B::SporeBlossom)
}

/// The item a broken flora cell drops outside a plot: bare sprouts give their seed.
pub fn canonical(b: B) -> B {
    match b {
        B::CaveVine => B::GlowBerries,
        B::BerryBush => B::SweetBerries,
        B::TrellisVine => B::Grapes,
        B::GourdVine => B::Pumpkin,
        B::WaterShoot => B::Seagrass,
        B::FruitBud => B::Leaves,
        _ => b,
    }
}

pub(crate) fn hash(p: IVec3, salt: u32) -> u32 {
    engine_core::hash::hash_u32(
        (p.x as u32).wrapping_mul(0x9e37_79b9)
            ^ (p.y as u32).wrapping_mul(0x85eb_ca6b)
            ^ (p.z as u32).wrapping_mul(0xc2b2_ae35)
            ^ salt.wrapping_mul(0x27d4_eb2f),
    )
}

pub(crate) fn unit(h: u32, bits: u32) -> f32 {
    (h >> bits & 0xFF) as f32 / 255.0
}

fn part(lo: [f32; 3], hi: [f32; 3], color: Option<[f32; 3]>) -> Part {
    Part { lo: Vec3::from_array(lo), hi: Vec3::from_array(hi), color, leaf: None, canopy: false }
}

/// Square column centred on (x, z).
fn post(x: f32, z: f32, w: f32, y0: f32, y1: f32, color: Option<[f32; 3]>) -> Part {
    let h = w * 0.5;
    part([x - h, y0, z - h], [x + h, y1, z + h], color)
}

fn orchard_bough(out: &mut Vec<Part>, p: IVec3, fruit: B) {
    // Orchard trees all grow ordinary Leaves around their fruiting cells. The
    // upper half is a Leaves-textured slab that meets the neighbouring leaf
    // cubes (a hair inside the cell so coplanar faces never fight); the fruit
    // hangs in the open lower half.
    let canopy = [0.30, 0.43, 0.25];
    let e = 0.004;
    let slab = |lo, hi, color| Part { canopy: true, ..part(lo, hi, Some(color)) };
    out.push(slab([e, 0.48, e], [1.0 - e, 1.0 - e, 1.0 - e], canopy));
    out.push(slab([0.13, 0.35, 0.17], [0.85, 0.49, 0.83], canopy.map(|c| c * 0.89)));

    for (i, (x, z)) in [(0.23, 0.28), (0.74, 0.36), (0.49, 0.76)].into_iter().enumerate() {
        let h = hash(p, 0xc1 + i as u32);
        let x = x + (unit(h, 0) - 0.5) * 0.08;
        let y = 0.21 + unit(h, 8) * 0.065;
        out.push(post(x, z, 0.035, y, 0.40, Some(WOOD)));
        match fruit {
            B::Apple => {
                let skin = [0.73, 0.12 + unit(h, 16) * 0.13, 0.07];
                out.push(post(x, z, 0.15, y - 0.14, y - 0.09, Some(skin.map(|c| c * 0.78))));
                out.push(post(x, z, 0.22, y - 0.095, y + 0.035, Some(skin)));
                out.push(post(x - 0.019, z, 0.17, y + 0.03, y + 0.065, Some(skin.map(|c| c * 1.13))));
            }
            B::Cherry => {
                let fork = Vec3::new(x, y + 0.058, z);
                for (dx, dy, skin) in [(-0.055, 0.0, [0.64, 0.055, 0.12]), (0.053, -0.037, [0.48, 0.035, 0.09])] {
                    let tip = Vec3::new(x + dx, y + dy, z);
                    leaf(out, fork, tip, 0.023, 0.0, STEM);
                    out.push(post(tip.x, z, 0.092, tip.y - 0.066, tip.y + 0.006, Some(skin)));
                    out.push(post(tip.x, z, 0.064, tip.y - 0.083, tip.y - 0.06, Some(skin)));
                }
            }
            B::Fig => {
                out.push(post(x, z, 0.066, y + 0.025, y + 0.098, Some([0.37, 0.38, 0.19])));
                out.push(post(x, z, 0.113, y - 0.016, y + 0.037, Some([0.41, 0.25, 0.34])));
                out.push(post(x, z, 0.16, y - 0.095, y - 0.008, Some([0.34, 0.18, 0.30])));
                out.push(post(x, z, 0.106, y - 0.128, y - 0.088, Some([0.27, 0.13, 0.25])));
            }
            _ => {
                let centre = Vec3::new(x, y, z);
                for petal in 0..5 {
                    let ray = shoot_direction(h, petal as f32 * std::f32::consts::TAU / 5.0);
                    leaf(out, centre, centre + ray * 0.072 - Vec3::Y * 0.018, 0.055, 0.012, [0.94, 0.79, 0.82]);
                }
                out.push(post(x, z, 0.035, y - 0.023, y + 0.008, Some([0.93, 0.73, 0.32])));
            }
        }
    }
}

fn leaf(out: &mut Vec<Part>, root: Vec3, tip: Vec3, width: f32, rise: f32, color: [f32; 3]) {
    let across = Vec3::Y.cross(tip - root).normalize_or(Vec3::X);
    let mid = root.lerp(tip, 0.45) + Vec3::Y * rise;
    let ridge = (tip - root).cross(across).normalize_or(Vec3::Y) * (width * 0.16);
    folded(out, [root, mid - across * width * 0.5, mid + ridge, mid + across * width * 0.5, tip], color);
}

fn folded(out: &mut Vec<Part>, points: [Vec3; 5], color: [f32; 3]) {
    let (lo, hi) = points.iter().fold((points[0], points[0]), |(lo, hi), &p| (lo.min(p), hi.max(p)));
    let margin = Vec3::splat(0.012);
    let upper = Vec3::new(1.0, hi.y.max(1.0), 1.0);
    let (lo, hi) = ((lo - margin).max(Vec3::ZERO), (hi + margin).min(upper));
    out.push(Part { leaf: Some(points), ..part(lo.to_array(), hi.to_array(), Some(color)) });
}

fn shoot_direction(h: u32, turn: f32) -> Vec3 {
    let angle = unit(h, 0) * std::f32::consts::TAU + turn;
    Vec3::new(angle.cos(), 0.0, angle.sin())
}

fn plant_root(h: u32) -> Vec3 {
    Vec3::new(0.44 + unit(h, 8) * 0.12, 0.012, 0.44 + unit(h, 16) * 0.12)
}

fn berry_bush(out: &mut Vec<Part>, p: IVec3, ripe: bool) {
    let h = hash(p, 0xbe);
    let root = plant_root(h);
    let spreading = h & 0x1000 != 0;
    let count = 3 + h % 3;
    out.push(post(root.x, root.z, 0.065, 0.0, 0.043, Some(WOOD)));
    for i in 0..count {
        let pick = hash(p, 0x87 + i);
        let dir = shoot_direction(h, std::f32::consts::TAU * i as f32 / count as f32);
        let reach = if spreading { 0.21 } else { 0.13 } + unit(pick, 8) * 0.065;
        let height = if spreading { 0.23 } else { 0.37 } + unit(pick, 16) * 0.24;
        let tip = root + dir * reach + Vec3::Y * height;
        leaf(out, root, tip, 0.045, 0.0, WOOD);
        for (along, side) in [(0.48, 0.85), (0.72, -0.63), (0.88, 0.26)] {
            let base = root.lerp(tip, along);
            let limb = (dir * 0.66 + Vec3::Y.cross(dir) * side) * 0.105;
            let pigment = 0.80 + 0.25 * unit(pick, 24) + along * 0.1;
            leaf(out, base, base + limb + Vec3::Y * 0.064, 0.14, 0.02, LEAF.map(|c| c * pigment));
        }
        if ripe && (pick & 3 != 0 || i == 0) {
            let joint = root.lerp(tip, 0.72);
            let berry = joint + dir * 0.054 - Vec3::Y * 0.058;
            leaf(out, joint, berry + Vec3::Y * 0.048, 0.014, 0.0, STEM);
            out.push(post(berry.x, berry.z, 0.068, berry.y, berry.y + 0.055, Some([0.68, 0.10, 0.13])));
        }
    }
}

fn lavender(out: &mut Vec<Part>, p: IVec3) {
    let h = hash(p, 0x1a);
    let root = plant_root(h);
    let spreading = h & 0x1000 != 0;
    let count = 3 + h % 4;
    out.push(post(root.x, root.z, 0.106, 0.0, 0.045, Some(STEM)));
    for i in 0..count {
        let pick = hash(p, 0x2e + i);
        let spacing = std::f32::consts::TAU * i as f32 / count as f32;
        let dir = shoot_direction(h, spacing + (unit(pick, 8) - 0.5) * 0.44);
        let cross = Vec3::Y.cross(dir);
        let base = root + dir * if spreading { 0.042 } else { 0.014 };
        let reach = if spreading { 0.20 } else { 0.10 } + unit(pick, 8) * 0.065;
        let height = if spreading { 0.23 } else { 0.38 } + unit(pick, 16) * 0.24;
        let tip = base + dir * reach + Vec3::Y * height;
        leaf(out, base, tip, 0.035, 0.0, [0.33, 0.42, 0.28]);
        for (along, side) in [(0.15, -0.60), (0.29, 0.80), (0.48, -0.34)] {
            let node = base.lerp(tip, along);
            let reach = (0.145 - along * 0.1) * (0.86 + unit(pick, 24) * 0.23);
            let end = node + (dir * 0.85 + cross * side) * reach + Vec3::Y * 0.08;
            leaf(out, node, end, 0.065 - along * 0.025, 0.017, [0.43, 0.51, 0.38]);
        }
        if pick & 7 != 0 || i == 0 {
            let bloom = [0.52, 0.42, 0.65].map(|c| c * (0.83 + 0.26 * unit(pick, 24)));
            let crown = tip + dir * 0.041 + Vec3::Y * (0.085 + 0.07 * unit(pick, 0));
            leaf(out, tip, crown, 0.073, 0.012, bloom);
            leaf(out, tip, crown - cross * 0.034 - Vec3::Y * 0.018, 0.047, 0.0, bloom.map(|c| c * 0.86));
        }
    }
}

fn agave(out: &mut Vec<Part>, p: IVec3) {
    let h = hash(p, 0xa9a);
    let root = plant_root(h);
    let compact = h & 0x8000 != 0;
    let count = 6 + h % 4;
    out.push(post(root.x, root.z, 0.118, 0.0, 0.06, Some(DARK_LEAF)));
    for i in 0..count {
        let pick = hash(p, 0x8e + i);
        let dir = shoot_direction(h, i as f32 * 2.40);
        let rank = i as f32 / count as f32;
        let reach = (0.16 + 0.20 * rank + 0.045 * unit(pick, 8))
            * if compact { 0.81 } else { 1.0 };
        let height = (0.52 - 0.35 * rank + 0.17 * unit(pick, 16))
            * if compact { 1.0 } else { 0.78 };
        let pigment = 0.77 + 0.30 * unit(pick, 24);
        let tint = if compact { [0.32, 0.50, 0.39] } else { [0.38, 0.50, 0.31] };
        leaf(out, root + Vec3::Y * 0.028, root + dir * reach + Vec3::Y * height,
            0.088 + 0.085 * rank, 0.048 + 0.065 * rank, tint.map(|c| c * pigment));
    }
}

fn orchid(out: &mut Vec<Part>, p: IVec3) {
    let h = hash(p, 0x04c);
    let root = plant_root(h);
    for i in 0..4 {
        let pick = hash(p, 0xc0 + i);
        let dir = shoot_direction(h, i as f32 * 1.65);
        leaf(out, root, root + dir * (0.21 + 0.10 * unit(pick, 8)) + Vec3::Y * (0.11 + 0.10 * unit(pick, 16)),
            0.11, 0.045, LEAF);
    }
    let dir = shoot_direction(h, 0.4);
    let tip = root + dir * 0.11 + Vec3::Y * (0.41 + 0.20 * unit(h, 0));
    leaf(out, root, tip, 0.027, 0.02, STEM);
    for i in 0..5 {
        let ray = shoot_direction(h, i as f32 * 1.25);
        let pale = 0.80 + 0.17 * unit(h, 16);
        let color = [pale, 0.48 + 0.12 * unit(h, 8), 0.68 + 0.14 * unit(h, 24)];
        leaf(out, tip, tip + ray * (0.09 + 0.035 * (i % 2) as f32) + Vec3::Y * 0.05, 0.083, 0.018, color);
    }
    out.push(post(tip.x, tip.z, 0.047, tip.y, tip.y + 0.043, Some([0.94, 0.72, 0.35])));
}

mod cactus;
mod cave;
mod garden;
mod roots;
mod grapevine;
mod wetland;

/// Parts for a flora block at `p`, or `None` for any other block.
pub fn parts(b: B, p: IVec3) -> Option<Vec<Part>> {
    build_parts(b, p, None, true)
}

/// Draw attached crowns, stems and soil-supported root collars.
pub fn parts_in_world(b: B, p: IVec3, get: impl Fn(IVec3) -> B) -> Option<Vec<Part>> {
    let wall = if b == B::CocoaPod {
        [IVec3::Z, IVec3::NEG_Z, IVec3::X, IVec3::NEG_X].into_iter()
            .find(|&side| get(p + side) == B::Log)
    } else { None };
    let capped = b != B::Cactus || get(p + IVec3::Y) != B::Cactus;
    let mut parts = build_parts(b, p, wall, capped)?;
    roots::append(&mut parts, b, p, get(p - IVec3::Y));
    Some(parts)
}

fn build_parts(b: B, p: IVec3, wall: Option<IVec3>, capped: bool) -> Option<Vec<Part>> {
    if !is_flora(b) && !crate::thin::is_crop(b)
        && !matches!(b, B::Sapling | B::BambooShoot | B::Sugarcane | B::SugarcaneShoot) {
        return None;
    }
    let mut out = Vec::with_capacity(16);
    let o = &mut out;
    match b {
        B::Kelp | B::Seagrass | B::WaterShoot => wetland::submerged(o, p, b),
        B::Cattail | B::SeaOats | B::RiceCrop => wetland::reeds(o, p, b),
        B::LilyPad => wetland::lily(o, p),
        B::MangrovePropagule | B::MangroveRoots => wetland::mangrove(o, p, b),
        B::BerryBush | B::SweetBerries => berry_bush(o, p, b == B::SweetBerries),
        B::FruitBud | B::Apple | B::Cherry | B::Fig => orchard_bough(o, p, b),
        B::CocoaPod => {
            let stem = wall.map_or_else(|| post(0.5, 0.5, 0.046, 0.66, 1.0, Some(WOOD)), |wall| {
                let a = crate::thin::turn(Vec3::new(0.475, 0.65, 0.49), wall);
                let c = crate::thin::turn(Vec3::new(0.525, 0.70, 1.0), wall);
                part(a.min(c).to_array(), a.max(c).to_array(), Some(WOOD))
            });
            o.push(stem);
            o.push(post(0.5, 0.5, 0.17, 0.57, 0.702, Some([0.63, 0.38, 0.16])));
            o.push(post(0.5, 0.5, 0.245, 0.36, 0.609, None));
            o.push(post(0.5, 0.5, 0.151, 0.285, 0.391, Some([0.53, 0.29, 0.12])));
        }
        B::TrellisVine | B::Grapes => grapevine::build(o, p, b == B::Grapes),
        B::Tomato => garden::tomato(o, p),
        B::Potato | B::Onion | B::Cabbage | B::CarrotCrop | B::BeetCrop | B::CropShoot => garden::greens(o, p, b),
        B::WheatCrop => garden::wheat(o, p),
        B::GourdVine => garden::gourd(o, p),
        B::Sapling => garden::sapling(o, p),
        B::BambooShoot | B::Sugarcane | B::SugarcaneShoot => garden::cane(o, p, b),
        B::Lavender => lavender(o, p),
        B::Orchid => orchid(o, p),
        B::Cactus => cactus::build(o, p, capped),
        B::Agave => agave(o, p),
        B::CaveVine | B::GlowBerries => cave::vines(o, p, b == B::GlowBerries),
        B::Dripleaf => cave::dripleaf(o, p),
        B::SporeBlossom | B::ManaFlower | B::CollectorFlower => cave::flower(o, p, b),
        B::IronFern => cave::fern(o, p),
        B::CropHarvester => {
            // Post, cross arm and a hanging blade: reads as a tool, not a plant.
            o.push(post(0.5, 0.5, 0.14, 0.0, 0.9, Some(WOOD)));
            o.push(part([0.1, 0.78, 0.44], [0.9, 0.88, 0.56], Some(WOOD)));
            o.push(part([0.1, 0.48, 0.47], [0.18, 0.78, 0.53], None));
            o.push(part([0.82, 0.48, 0.47], [0.9, 0.78, 0.53], None));
            o.push(post(0.5, 0.5, 0.3, 0.0, 0.08, Some([0.34, 0.34, 0.36])));
        }
        B::MobGrinder => {
            // Stone base, an axle and two crossed blades at waist height.
            o.push(post(0.5, 0.5, 0.36, 0.0, 0.12, Some([0.34, 0.34, 0.36])));
            o.push(post(0.5, 0.5, 0.08, 0.12, 0.7, Some(WOOD)));
            o.push(part([0.06, 0.52, 0.46], [0.94, 0.58, 0.54], None));
            o.push(part([0.46, 0.62, 0.06], [0.54, 0.68, 0.94], None));
        }
        B::ImpChunk => {
            // A low lump of hide with a darker ridge.
            o.push(part([0.3, 0.0, 0.32], [0.7, 0.18, 0.68], Some([0.48, 0.20, 0.16])));
            o.push(part([0.38, 0.18, 0.4], [0.62, 0.26, 0.6], Some([0.30, 0.12, 0.10])));
        }
        B::CoalBloom => {
            // Green stem holding a dark, faceted pod.
            o.push(post(0.5, 0.5, 0.06, 0.0, 0.55, Some(STEM)));
            o.push(part([0.36, 0.5, 0.36], [0.64, 0.78, 0.64], Some([0.12, 0.11, 0.10])));
            o.push(part([0.28, 0.28, 0.44], [0.5, 0.34, 0.56], Some(LEAF)));
        }
        _ => return None,
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_flora_block_has_parts_inside_its_column() {
        for &b in crate::ALL_BLOCK_IDS.iter().filter(|&&b| is_flora(b)) {
            for p in [IVec3::ZERO, IVec3::new(-77, -5, 1 << 20), IVec3::new(1 << 20, 300, -(1 << 20))] {
                let parts = parts(b, p).unwrap_or_default();
                assert!(!parts.is_empty(), "{b:?}");
                for part in parts {
                    assert!(part.lo.cmplt(part.hi).all(), "{b:?} {part:?}");
                    assert!(part.lo.cmpge(Vec3::splat(-1e-4)).all(), "{b:?} {part:?}");
                    let top = if matches!(b, B::Cattail | B::RiceCrop) { 2.0 } else { 1.0 };
                    assert!(part.hi.x <= 1.0001 && part.hi.z <= 1.0001 && part.hi.y <= top, "{b:?} {part:?}");
                }
            }
        }
        assert!(!is_flora(B::Pumpkin) && !is_flora(B::Melon) && !is_flora(B::SulfuricAcid));
    }
}
