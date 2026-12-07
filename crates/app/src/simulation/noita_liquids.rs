//! 3D Noita-style reactive liquid physics, density stratification, and live mixing.
//!
//! Operates purely on the active cellular frontier (O(active cells), zero heap
//! allocations per step) and reuses existing `BlockId` liquids (`Water`,
//! `SulfuricAcid`, `Lava`, `MoltenCopper`, `MoltenTin`, `MoltenBronze`,
//! `MoltenIron`, `MoltenSteel`, `MoltenGold`, plus buoyant `Steam`) so there is
//! zero chunk save-ABI breakage.
//!
//! Runtime A/B toggle: `VOXEL_NOITA_LIQUIDS=0` or `set_enabled(false)` restores
//! the legacy cellular liquid path immediately.

use std::collections::HashSet;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

use glam::IVec3;

use super::cellular::{admission, allowed};
use super::residency::Residency;
use crate::world::effects::dry_material_batch;
use crate::world::{BlockId as B, World, chunk_coord_from_world_block};

const HORIZONTAL: [IVec3; 4] = [IVec3::X, IVec3::Z, IVec3::NEG_X, IVec3::NEG_Z];
const NEIGHBORS_6: [IVec3; 6] = [
    IVec3::NEG_Y,
    IVec3::X,
    IVec3::NEG_X,
    IVec3::Z,
    IVec3::NEG_Z,
    IVec3::Y,
];

/// 0 = default/env, 1 = forced Legacy, 2 = forced Modern Noita Liquids.
static NOITA_LIQUIDS_OVERRIDE: AtomicU8 = AtomicU8::new(0);

fn default_enabled() -> bool {
    static ENV: OnceLock<bool> = OnceLock::new();
    *ENV.get_or_init(|| {
        std::env::var("VOXEL_NOITA_LIQUIDS")
            .ok()
            .map_or(true, |v| v.trim() != "0" && !v.trim().eq_ignore_ascii_case("false"))
    })
}

/// Whether 3D Noita-style reactive liquid mixing & stratification is enabled.
pub fn enabled() -> bool {
    match NOITA_LIQUIDS_OVERRIDE.load(Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => default_enabled(),
    }
}

/// Toggle 3D Noita-style reactive liquids at runtime for live A/B comparison.
pub fn set_enabled(on: bool) {
    NOITA_LIQUIDS_OVERRIDE.store(if on { 2 } else { 1 }, Ordering::Relaxed);
}

#[derive(Clone, Copy)]
struct LiquidProps {
    density: f32,
    /// Tick cadence (1 = every tick, higher = more viscous).
    move_period: u64,
    /// Lateral dispersion reach in cells for diagonal/side spreading.
    dispersion: i32,
}

#[inline]
fn liquid_props(b: B) -> Option<LiquidProps> {
    if !b.is_liquid() {
        return None;
    }
    let density = b.material().physics.density;
    let (move_period, dispersion) = match b {
        B::Water => (1, 4),
        B::SulfuricAcid => (2, 3),
        B::Lava => (6, 1),
        B::MoltenTin | B::MoltenCopper | B::MoltenBronze => (4, 2),
        B::MoltenIron | B::MoltenSteel | B::MoltenGold => (5, 1),
        _ => (3, 2),
    };
    Some(LiquidProps {
        density,
        move_period,
        dispersion,
    })
}

/// Live pairwise chemical, thermal, and metallurgical reactions `(a, b) -> (new_a, new_b, chance_u8)`.
/// `chance_u8` is out of 255 (255 = immediate).
#[inline]
fn react_pair(a: B, b: B) -> Option<(B, B, u8)> {
    match (a, b) {
        // Live metallurgy: Molten Copper + Molten Tin alloys into Molten Bronze!
        (B::MoltenCopper, B::MoltenTin) | (B::MoltenTin, B::MoltenCopper) => {
            Some((B::MoltenBronze, B::MoltenBronze, 220))
        }
        // Carburizing: Molten Iron + CoalOre/Ash -> Molten Steel!
        (B::MoltenIron, B::CoalOre | B::Ash) => Some((B::MoltenSteel, B::Air, 140)),

        // Thermal quenching: Water + Lava -> Steam + Basalt/Stone
        (B::Water, B::Lava) => Some((B::Steam, B::Basalt, 230)),
        (B::Lava, B::Water) => Some((B::Basalt, B::Steam, 230)),
        (B::Lava, B::Ice) => Some((B::Basalt, B::Water, 200)),
        (B::Lava, B::SnowGrass | B::SnowLayer) => Some((B::Basalt, B::Steam, 210)),

        // Thermal quenching of molten metals into solid ingots/blocks + Steam
        (B::Water, B::MoltenCopper) | (B::MoltenCopper, B::Water) => {
            Some((B::Steam, B::CopperBlock, 235))
        }
        (B::Water, B::MoltenTin) | (B::MoltenTin, B::Water) => {
            Some((B::Steam, B::TinBlock, 235))
        }
        (B::Water, B::MoltenBronze) | (B::MoltenBronze, B::Water) => {
            Some((B::Steam, B::BronzeBlock, 235))
        }
        (B::Water, B::MoltenIron) | (B::MoltenIron, B::Water) => {
            Some((B::Steam, B::IronBlock, 235))
        }
        (B::Water, B::MoltenSteel) | (B::MoltenSteel, B::Water) => {
            Some((B::Steam, B::SteelBlock, 235))
        }
        (B::Water, B::MoltenGold) | (B::MoltenGold, B::Water) => {
            Some((B::Steam, B::GoldBlock, 235))
        }

        // Acid chemistry: exothermic neutralization & gentle dilution/dissolution
        (B::SulfuricAcid, B::Lava) | (B::Lava, B::SulfuricAcid) => {
            Some((B::Steam, B::Stone, 210))
        }
        (B::SulfuricAcid, B::Water) => Some((B::Water, B::Steam, 48)),
        (B::SulfuricAcid, B::Limestone | B::Sandstone) => Some((B::Steam, B::Air, 72)),

        // Hydrology: water slowly saturates ash into mud
        (B::Water, B::Ash) => Some((B::Water, B::Mud, 96)),

        _ => None,
    }
}

#[inline]
fn cell_hash(seed: u32, p: IVec3, tick: u64) -> u32 {
    engine_core::hash::hash_u32(
        seed ^ (p.x as u32).wrapping_mul(0x9e37_79b1)
            ^ (p.y as u32).wrapping_mul(0x85eb_ca77)
            ^ (p.z as u32).wrapping_mul(0xc2b2_ae3d)
            ^ (tick as u32).wrapping_mul(0x27d4_eb2d),
    )
}

/// Attempt one 3D Noita-style liquid interaction, density stratification swap, or
/// viscous multi-liquid flow step for active cell `p` containing `b`.
///
/// Returns `Some(changed_cells)` if this module handled the cell, or `None` to
/// let the caller's existing drainage/thermal step run.
pub(super) fn step_reactive_liquid(
    sources: &mut Residency,
    world: &mut World,
    p: IVec3,
    b: B,
    visited: &mut HashSet<IVec3, impl std::hash::BuildHasher>,
    blocks: &mut HashSet<IVec3>,
    chunks: &mut HashSet<IVec3>,
) -> Option<usize> {
    if !enabled() {
        return None;
    }

    // Buoyant gas: Steam rises through air and bubbles up through liquids, dissipating cleanly.
    if b == B::Steam {
        return step_steam(sources, world, p, visited, blocks, chunks);
    }

    let props = liquid_props(b)?;
    let tick = world.activity.tick;
    let h = cell_hash(world.seed, p, tick);

    // 1. Live chemical / thermal / alloying reactions with 6-connected neighbors.
    let owner = chunk_coord_from_world_block(p);
    let start_dir = (h as usize) % NEIGHBORS_6.len();
    for step_i in 0..NEIGHBORS_6.len() {
        let offset = NEIGHBORS_6[(start_dir + step_i) % NEIGHBORS_6.len()];
        let q = p + offset;
        if !allowed(world, q) {
            continue;
        }
        if !sources.request_for(world, chunk_coord_from_world_block(q), owner) {
            continue;
        }
        let Some((nb, _)) = sources.read(world, q) else {
            continue;
        };
        if nb == b || nb == B::Air {
            continue;
        }
        if let Some((out_a, out_b, chance)) = react_pair(b, nb) {
            if ((h >> 8) & 0xFF) as u8 > chance {
                world.activity.wake(p);
                return Some(0);
            }
            if !admission(world, p, q) || !sources.prepare(world, &[p, q]) {
                world.activity.wake(p);
                return Some(0);
            }
            if world.get(p) == b && world.get(q) == nb {
                if dry_material_batch(world, &[(p, out_a), (q, out_b)], blocks, chunks).is_ok() {
                    visited.insert(p);
                    visited.insert(q);
                    return Some(2);
                }
            }
        }
    }

    // Respect per-liquid viscosity cadence for movement/stratification.
    if props.move_period > 1 && (tick.wrapping_add((h & 7) as u64) % props.move_period) != 0 {
        world.activity.wake(p);
        return None;
    }

    let down = p - IVec3::Y;
    if !allowed(world, down) {
        return None;
    }
    if !sources.request_for(world, chunk_coord_from_world_block(down), owner) {
        world.activity.wake(p);
        return Some(0);
    }

    // 2. Vertical 3D density stratification: denser liquid sinks beneath lighter liquid!
    if let Some((below, _)) = sources.read(world, down) {
        if below != b {
            if let Some(below_props) = liquid_props(below) {
                if props.density > below_props.density + 50.0 {
                    if admission(world, p, down) && sources.prepare(world, &[p, down]) {
                        if world.get(p) == b && world.get(down) == below {
                            if dry_material_batch(world, &[(p, below), (down, b)], blocks, chunks).is_ok() {
                                visited.insert(p);
                                visited.insert(down);
                                return Some(2);
                            }
                        }
                    }
                    world.activity.wake(p);
                    return Some(0);
                }
            }
        }
    }

    // 3. Diagonal & lateral flow for non-water liquids (Water continues using exact drainage).
    if b == B::Water {
        return None;
    }

    // Direct fall into Air for molten metals / lava / acid
    if let Some((below, _)) = sources.read(world, down) {
        if below == B::Air {
            if admission(world, p, down) && sources.prepare(world, &[p, down]) {
                if world.get(p) == b && world.get(down) == B::Air {
                    if dry_material_batch(world, &[(p, B::Air), (down, b)], blocks, chunks).is_ok() {
                        visited.insert(p);
                        visited.insert(down);
                        return Some(2);
                    }
                }
            }
            world.activity.wake(p);
            return Some(0);
        }
    }

    // Diagonal downward cascade into Air or lighter liquid
    let phase = (h as usize) & 3;
    for i in 0..4 {
        let d = HORIZONTAL[(phase + i) & 3];
        let diag = down + d;
        if !allowed(world, diag) {
            continue;
        }
        if !sources.request_for(world, chunk_coord_from_world_block(diag), owner) {
            continue;
        }
        if let Some((nb, _)) = sources.read(world, diag) {
            let can_displace = nb == B::Air
                || liquid_props(nb).is_some_and(|np| props.density > np.density + 50.0);
            if can_displace {
                if admission(world, p, diag) && sources.prepare(world, &[p, diag]) {
                    if world.get(p) == b && world.get(diag) == nb {
                        if dry_material_batch(world, &[(p, nb), (diag, b)], blocks, chunks).is_ok() {
                            visited.insert(p);
                            visited.insert(diag);
                            return Some(2);
                        }
                    }
                }
                world.activity.wake(p);
                return Some(0);
            }
        }
    }

    // Lateral viscosity-bounded dispersion (spreads into Air up to `dispersion` range)
    for step_dist in 1..=props.dispersion.min(2) {
        let d = HORIZONTAL[(phase + step_dist as usize) & 3];
        let side = p + d;
        if !allowed(world, side) {
            continue;
        }
        if !sources.request_for(world, chunk_coord_from_world_block(side), owner) {
            continue;
        }
        if let Some((nb, _)) = sources.read(world, side) {
            if nb == B::Air {
                if admission(world, p, side) && sources.prepare(world, &[p, side]) {
                    if world.get(p) == b && world.get(side) == B::Air {
                        if dry_material_batch(world, &[(p, B::Air), (side, b)], blocks, chunks).is_ok() {
                            visited.insert(p);
                            visited.insert(side);
                            return Some(2);
                        }
                    }
                }
                world.activity.wake(p);
                return Some(0);
            }
        }
    }

    None
}

fn step_steam(
    sources: &mut Residency,
    world: &mut World,
    p: IVec3,
    visited: &mut HashSet<IVec3, impl std::hash::BuildHasher>,
    blocks: &mut HashSet<IVec3>,
    chunks: &mut HashSet<IVec3>,
) -> Option<usize> {
    let tick = world.activity.tick;
    let h = cell_hash(world.seed, p, tick);
    if tick % 2 != 0 {
        world.activity.wake(p);
        return Some(0);
    }
    // Natural condensation / dissipation so steam plumes vanish gracefully.
    if (h & 0xFF) < 22 {
        if sources.prepare(world, &[p]) && world.get(p) == B::Steam {
            let _ = dry_material_batch(world, &[(p, B::Air)], blocks, chunks);
            visited.insert(p);
            return Some(1);
        }
        return Some(0);
    }
    let up = p + IVec3::Y;
    let owner = chunk_coord_from_world_block(p);
    if allowed(world, up) && sources.request_for(world, chunk_coord_from_world_block(up), owner) {
        if let Some((above, _)) = sources.read(world, up) {
            if above == B::Air || above.is_liquid() {
                if admission(world, p, up) && sources.prepare(world, &[p, up]) {
                    if world.get(p) == B::Steam && world.get(up) == above {
                        if dry_material_batch(world, &[(p, above), (up, B::Steam)], blocks, chunks).is_ok() {
                            visited.insert(p);
                            visited.insert(up);
                            return Some(2);
                        }
                    }
                }
            }
        }
    }
    Some(0)
}
