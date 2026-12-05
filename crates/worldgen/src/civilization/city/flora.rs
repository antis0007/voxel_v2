//! City planting at every voxel scale.
//!
//! All placement is in metres. One plant grows per `PLOT` of ground whatever the voxel
//! size, and its height is a length, so a 1 m world gets one block where a 25 cm world
//! gets a slim stem several voxels tall in the same spot. Finer scales add things that
//! have no room at 1 m (window boxes, trellis posts, produce on stalls); nothing moves.
use super::*;

/// Ground area that holds one plant.
const PLOT: f32 = 0.5;

fn roll(seed: u32, p: Vec2, size: f32) -> u32 {
    let c = (p / size).floor().as_ivec2();
    crate::hash_u32(seed ^ (c.x as u32).wrapping_mul(0x9e37_79b9) ^ (c.y as u32).wrapping_mul(0x85eb_ca6b))
}

/// Whether voxel `(p, v)` is inside the plant of its plot, `tall` metres high. The stem
/// is one voxel wide and sits on a hashed sub-cell, so rows do not line up like a grid.
fn stem(seed: u32, p: Vec2, v: f32, step: f32, tall: f32) -> bool {
    let size = PLOT.max(step);
    let slots = (size / step).round().max(1.0) as u32;
    let h = roll(seed ^ 0x51ee_d000, p, size);
    let local = (p / size - (p / size).floor()) * slots as f32;
    let at = (local.x as u32).min(slots - 1) == h % slots && (local.y as u32).min(slots - 1) == (h >> 4) % slots;
    at && v < (tall / step).ceil().max(1.0) * step
}

/// Picks a plant for the plot at `p` from `(block, height in metres)` with `one_in` odds.
fn scatter(seed: u32, p: Vec2, v: f32, step: f32, one_in: u32, kinds: &[(B, f32)]) -> B {
    let h = roll(seed, p, PLOT.max(step));
    if h % one_in != 0 {
        return B::Air;
    }
    let (block, tall) = kinds[((h >> 8) % kinds.len() as u32) as usize];
    if stem(seed, p, v, step, tall) { block } else { B::Air }
}

/// A round-crowned tree at `at` (metres from the tree base). Trunk and crown are lengths,
/// so the trunk is one block at 1 m and a 50 cm post at finer scales.
fn tree(seed: u32, at: Vec2, v: f32, step: f32, fruit: B) -> B {
    let height = 3.0 + (seed % 3) as f32 * 0.5;
    let crown = 2.0 + ((seed >> 4) % 3) as f32 * 0.3;
    let trunk = (0.25_f32).max(step * 0.5);
    let d = at.length();
    if d < trunk && v < height {
        return B::Log;
    }
    let lift = v - height;
    let r = (d * d + lift * lift * 1.4).sqrt();
    if r >= crown {
        return B::Air;
    }
    // Fruit hangs on the outer shell of the lower crown.
    let shell = r >= crown - step.max(0.5) && lift < 0.5;
    let h = crate::hash_u32(roll(seed, at, step.max(0.5)) ^ (v / step.max(0.5)) as u32);
    if shell && fruit != B::Air && h % 7 == 0 { fruit } else if h % 11 == 0 && shell { B::Air } else { B::Leaves }
}

/// A vacant house lot: kitchen garden, orchard, flower garden or vineyard. `m` is lot-local.
pub(super) fn garden(h: u32, m: Vec2, v: f32, step: f32) -> (B, B) {
    let edge = m.abs().max_element();
    if edge >= 3.6 {
        // Low hedge with a gap on each side.
        let gap = m.x.abs() < 0.8 || m.y.abs() < 0.8;
        return (B::Grass, if !gap && edge < 3.6 + step.max(0.4) && v < 1.0 { B::Bush } else { B::Air });
    }
    match (h >> 20) % 4 {
        0 => {
            // Kitchen garden: each metre-wide bed carries one vegetable.
            let bed = (m.y + 4.0).floor() as u32;
            let path = (m.y + 4.0).fract() >= 0.5_f32.max(step) && step < 1.0;
            let crop = [B::Cabbage, B::Tomato, B::Onion, B::Potato, B::Pumpkin, B::CarrotCrop, B::BeetCrop][((h >> 3).wrapping_add(bed) % 7) as usize];
            if path {
                return (B::Dirt, B::Air);
            }
            let tall = if crop == B::Tomato { 0.75 } else { 0.25 };
            (B::FungalSoil, if stem(h, m, v, step, tall) || step >= 1.0 && v < step { crop } else { B::Air })
        }
        1 => {
            let fruit = [B::Apple, B::Cherry, B::Fig][((h >> 3) % 3) as usize];
            // Four trees at 25 cm and 50 cm; one fills the lot at 1 m.
            let at = if step >= 1.0 { m } else { Vec2::new(m.x.abs() - 1.8, m.y.abs() - 1.8) };
            let block = tree(h ^ roll(h, m.signum(), 1.0), at, v, step, fruit);
            (B::Grass, if block == B::Air { scatter(h, m, v, step, 9, &[(B::Lavender, 0.25), (B::Bush, 0.5)]) } else { block })
        }
        2 => (B::Grass, scatter(h, m, v, step, 2, &[(B::Lavender, 0.5), (B::Orchid, 0.25), (B::BerryBush, 0.75), (B::Lavender, 0.25), (B::Bush, 0.5)])),
        _ => {
            // Vineyard rows two metres apart; posts only where a voxel can be a post.
            let row = (m.y + 4.0).rem_euclid(2.0) < step.max(0.5);
            if !row {
                return (B::Grass, B::Air);
            }
            let post = step <= 0.5 && (m.x + 4.0).rem_euclid(2.0) < step;
            let grapes = roll(h, Vec2::new(m.x, v * 7.0), step.max(0.5)) % 4 == 0 && v >= 0.5;
            (B::Dirt, if v >= 1.75 { B::Air } else if post { B::TimberPost } else if grapes { B::Grapes } else { B::TrellisVine })
        }
    }
}

/// A public green: a few shade trees, shrubs and flowers. `l` is block-local.
pub(super) fn green(bh: u32, l: Vec2, v: f32, step: f32) -> (B, B) {
    for k in 0..3u32 {
        let hk = crate::hash_u32(bh ^ k.wrapping_mul(0x9e37_79b9));
        let at = Vec2::new((hk % 9) as f32 - 4.0, ((hk >> 8) % 9) as f32 - 4.0);
        let block = tree(hk, l - at, v, step, B::Air);
        if block != B::Air {
            return (B::Grass, block);
        }
    }
    // A gravel walk crosses the green on both axes.
    if l.x.abs() < 0.75 || l.y.abs() < 0.75 {
        return (B::Gravel, B::Air);
    }
    (B::Grass, scatter(bh, l, v, step, 5, &[(B::Lavender, 0.25), (B::Bush, 0.75), (B::Orchid, 0.25), (B::BerryBush, 0.5), (B::Sapling, 0.5)]))
}

/// What grows against a house wall. `m` is house-local, in the first cell outside a wall
/// of half-width `half`; `along` runs along that wall and `window` marks its openings.
pub(super) fn wall(h: u32, m: Vec2, v: f32, step: f32, half: f32, height: f32, window: bool, door: bool) -> B {
    let (dx, dy) = (m.x.abs() - half, m.y.abs() - half);
    if door || (dx >= 0.0 && dy >= 0.0) || dx.max(dy) >= step.min(0.4) {
        return B::Air;
    }
    let on_x = dx >= 0.0;
    let face = if on_x { if m.x > 0.0 { 0 } else { 1 } } else if m.y > 0.0 { 2 } else { 3 };
    let along = if on_x { m.y } else { m.x };
    // Window boxes need a voxel thinner than the sill is tall.
    if window && step <= 0.5 && h % 4 != 3 {
        let sill = v.rem_euclid(STOREY);
        if (1.0 - step..1.0).contains(&sill) {
            return B::Planks;
        }
        if (1.0..1.0 + step).contains(&sill) {
            return [B::Lavender, B::Orchid, B::Lavender, B::Bush][(roll(h, Vec2::new(along, v), 0.5) % 4) as usize];
        }
        return B::Air;
    }
    // A creeper on one face of some houses, ragged at the top, never over an opening.
    if h % 3 != 0 || (h >> 6) % 4 != face || window {
        return B::Air;
    }
    let reach = (roll(h ^ 0x1ea_f000, Vec2::new(along, 0.0), 0.5_f32.max(step)) % 100) as f32 / 100.0 * height * 1.2;
    if v >= reach {
        return B::Air;
    }
    // The vine hangs on the face that looks at the wall.
    [B::VinesEast, B::VinesWest, B::VinesSouth, B::Vines][face as usize]
}

/// The graded shoulder outside the wall: meadow, or dune grass where the ground is sand.
pub(super) fn wild(seed: u32, q: Vec2, v: f32, step: f32, sandy: bool) -> B {
    if sandy {
        scatter(seed, q, v, step, 6, &[(B::SeaOats, 0.75), (B::SeaOats, 0.5), (B::Agave, 0.25)])
    } else {
        scatter(seed, q, v, step, 7, &[(B::Lavender, 0.25), (B::Bush, 0.5), (B::Orchid, 0.25), (B::BerryBush, 0.5)])
    }
}

/// Field crop for a farm block; one crop per block so the fields read as a patchwork.
pub(super) fn field_crop(bh: u32) -> (B, f32) {
    [(B::WheatCrop, 0.5), (B::CarrotCrop, 0.25), (B::BeetCrop, 0.25), (B::RiceCrop, 0.5),
     (B::Cabbage, 0.25), (B::Pumpkin, 0.25), (B::Potato, 0.25), (B::Tomato, 0.75)][((bh >> 4) % 8) as usize]
}

/// Produce laid out on a market counter.
pub(super) fn produce(seed: u32, p: Vec2, step: f32) -> B {
    let h = roll(seed, p, step.max(0.5));
    if h % 3 == 0 { B::Air } else { [B::Pumpkin, B::Melon, B::Cabbage, B::Apple, B::Tomato][((h >> 8) % 5) as usize] }
}
