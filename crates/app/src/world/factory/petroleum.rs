//! Oil reservoirs (parity PK-20). A water pump in oil-well mode samples the
//! hidden reservoir under its 64 m cell. Presence and size come from a seeded
//! hash of the world seed and cell, so nothing shows on the map: a well is the
//! core sample. Every unit drawn is saved per reservoir, so a rebuilt well
//! does not refill it, and pressure (rate) falls as the reservoir drains.
use super::{CAPACITY, Node};
use crate::world::World;
use glam::IVec3;

pub const OIL_MODE: u32 = 1;
/// `crude_oil` row in assets/resources.ron (factory format 28).
pub const CRUDE_OIL: usize = 33;
/// Coke-oven oil products (parity A10-11), rows after crude in resources.ron.
pub const HEAVY_OIL: usize = 34;
pub const LIGHT_OIL: usize = 35;
pub const SULFUR: usize = 36;
pub const PLASTIC: usize = 37;
/// First coke-oven recipe that processes oil; these modes need automation on.
pub const OIL_OVEN_RECIPES: usize = 2;
/// Reservoir cell edge in metres.
const CELL_M: i32 = 64;
/// One cell in this many holds a reservoir.
const ODDS: u64 = 4;
const MIN_UNITS: u32 = 2_000;
pub const MAX_UNITS: u32 = 10_000;
/// Saved reservoir records are bounded like machine counts.
pub const MAX_RECORDS: usize = 4096;
/// Energy units per unit of crude lifted.
const LIFT_COST: u32 = 8;

fn mix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Reservoir cell holding the block column of a machine anchored at `p`.
pub fn cell(p: IVec3, size: i32) -> (i32, i32) {
    let edge = CELL_M * size.max(1);
    (p.x.div_euclid(edge), p.z.div_euclid(edge))
}

/// Total crude in a cell's reservoir, or None for barren rock.
pub fn reservoir(seed: u32, (x, z): (i32, i32)) -> Option<u32> {
    let h = mix(u64::from(seed) ^ mix((u64::from(x as u32) << 32) | u64::from(z as u32) ^ 0x6F69_6C00));
    (h % ODDS == 0).then(|| MIN_UNITS + ((h >> 16) % u64::from(MAX_UNITS - MIN_UNITS + 1)) as u32)
}

/// One lift cycle. Returns false when the well cannot lift this cycle.
pub(super) fn draw(world: &mut World, p: IVec3, n: &mut Node, size: i32, interval: f32) -> bool {
    if !world.rules.systems.enabled("automation") {
        n.status = "Automation off";
        return false;
    }
    let at = cell(p, size);
    let Some(capacity) = reservoir(world.seed, at) else {
        n.status = "Dry hole";
        return false;
    };
    let drawn = world.factory.oil_drawn.get(&at).copied().unwrap_or(0);
    if drawn >= capacity {
        n.status = "Reservoir depleted";
        return false;
    }
    if n.output[CRUDE_OIL] >= CAPACITY {
        let outlet = [IVec3::X, -IVec3::X, IVec3::Y, -IVec3::Y, IVec3::Z, -IVec3::Z].iter().any(|d| {
            world.factory.nodes.get(&(p + *d)).is_some_and(|m| m.enabled && m.kind == super::Kind::Pipe)
        });
        n.status = if outlet { "Output full" } else { "Pipes blocked: no room downstream" };
        return false;
    }
    if n.energy < LIFT_COST {
        n.status = "Needs cable / power";
        return false;
    }
    n.energy -= LIFT_COST;
    world.factory.stats.power(0, LIFT_COST);
    n.output[CRUDE_OIL] += 1;
    world.factory.stats.made(CRUDE_OIL, 1);
    world.factory.oil_drawn.insert(at, drawn + 1);
    // Pressure falls with the reservoir: the last quarter lifts at a quarter rate.
    let remaining = (capacity - drawn) as f32;
    n.work_clock -= interval * ((capacity as f32 / remaining).min(4.0) - 1.0);
    n.status = if remaining * 2.0 > capacity as f32 { "Pumping crude" } else { "Low pressure" };
    n.activity = 1.0;
    true
}
