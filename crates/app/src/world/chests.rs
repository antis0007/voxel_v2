//! Presentation state only. Canonical contents remain in block_data and the scanner.
use super::{BlockId, World, block_data};
use glam::{IVec3, Vec3};
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Debug)]
pub struct Chest {
    pub tier: u8,
    pub facing: u8,
    pub lid: f32,
}

#[derive(Clone, Debug, Default)]
pub struct State {
    pub cells: BTreeMap<block_data::Key, Chest>,
    /// Session-only: the chest cell following the player. Never saved.
    pub carried: Option<IVec3>,
}

pub fn lid_curve(t: f32) -> f32 { 1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3) }

pub fn step(world: &mut World, open: Option<IVec3>, viewer: Vec3, dt: f32) {
    let scale = world.voxel_scale.meters();
    let range = 65.0 / scale;
    let low = ((viewer.x - range).floor() as i32, i32::MIN, i32::MIN);
    let high = ((viewer.x + range).ceil() as i32, i32::MAX, i32::MAX);
    let mut previous = std::mem::take(&mut world.chests.cells);
    for (&key, entry) in world.block_data.entries.range(low..=high) {
        if !matches!(entry, block_data::Entry::Chest(_)) { continue; }
        let p = IVec3::new(key.0, key.1, key.2);
        if p.as_vec3().distance_squared(viewer) > range * range
            || !world.chunks.contains_key(&super::chunk_coord_from_world_block(p)) { continue; }
        let Some(tier) = world.get(p).chest_tier() else { continue; };
        let mut chest = previous.remove(&key).unwrap_or(Chest { tier, facing: 0, lid: 0.0 });
        chest.tier = tier;
        let target = if open == Some(p) { 1.0 } else { 0.0 };
        let amount = dt.clamp(0.0, 0.1) / 0.25;
        chest.lid += (target - chest.lid).clamp(-amount, amount);
        world.chests.cells.insert(key, chest);
    }
}

/// Moves the chest at `cell` to the empty cell `dest`, record first so nothing spills.
/// Returns the Slowness level its load costs, or `None` when the move cannot land.
fn relocate(world: &mut World, cell: IVec3, dest: IVec3,
    blocks: &mut HashSet<IVec3>, chunks: &mut HashSet<IVec3>) -> Option<u8> {
    let block = world.get(cell);
    if block.chest_tier().is_none() || block == BlockId::Bookcase { return None; }
    let resident = world.admit_edit_chunk(super::chunk_coord_from_world_block(cell))
        && world.admit_edit_chunk(super::chunk_coord_from_world_block(dest));
    if !resident || world.get(dest) != BlockId::Air || !world.block_data.can_store_chest(dest) {
        return None;
    }
    let slots = world.block_data.chest(cell);
    let filled = slots.iter().flatten().count();
    let record = world.block_data.entries.remove(&block_data::key(cell));
    world.set_many(&[(cell, BlockId::Air), (dest, block)]);
    if world.get(dest) != block {
        // The edit did not land: keep the contents with whichever cell still holds the chest.
        if world.get(cell) == block {
            if let Some(record) = record { world.block_data.entries.insert(block_data::key(cell), record); }
        } else {
            world.set(cell, block);
            world.block_data.set_chest(cell, slots);
        }
        return None;
    }
    world.block_data.set_chest(dest, slots);
    for p in [cell, dest] {
        blocks.insert(p);
        super::mark_chunk_and_neighbors_dirty(chunks, p);
    }
    Some(if filled * 2 > block.chest_slots() { 2 } else { 1 })
}

/// Seconds of Slowness refreshed on each carried step.
const CARRY_SLOW_SECONDS: f32 = 1.5;
/// A carried chest left this far behind (blocked or unloaded) is set down where it is.
const CARRY_SNAP_BLOCKS: f32 = 4.0;

/// Sneak-use lifts a chest, or sets down the one already carried. The chest stays
/// a real block that trails one cell behind the player, so saves need no new state.
pub(crate) fn toggle_carry(world: &mut World, cell: IVec3) -> bool {
    if world.chests.carried.take().is_some() {
        world.expedition.say("Chest set down");
        return true;
    }
    let block = world.get(cell);
    if block.chest_tier().is_none() || block == BlockId::Bookcase { return false; }
    world.chests.carried = Some(cell);
    world.expedition.say("Chest lifted · Sneak-use to set down");
    true
}

/// Fixed step: follows the player at feet height; a fuller chest slows more.
pub(crate) fn carry_tick(world: &mut World, feet: Vec3, forward: Vec3,
    blocks: &mut HashSet<IVec3>, chunks: &mut HashSet<IVec3>) {
    let Some(cell) = world.chests.carried else { return };
    if world.get(cell).chest_tier().is_none() || world.adventure.health <= 0.0 {
        world.chests.carried = None;
        return;
    }
    let behind = Vec3::new(forward.x, 0.0, forward.z).normalize_or_zero() * 1.2;
    let target = (feet - behind).floor().as_ivec3();
    let distance = (cell.as_vec3() + Vec3::splat(0.5)).distance(feet);
    if target == cell { return; }
    if distance > CARRY_SNAP_BLOCKS {
        world.chests.carried = None;
        world.expedition.say("Chest set down");
        return;
    }
    let player_cell = feet.floor().as_ivec3();
    if target == player_cell || target == player_cell + IVec3::Y { return; }
    if let Some(level) = relocate(world, cell, target, blocks, chunks) {
        world.chests.carried = Some(target);
        world.progression.effects.add(super::progression::effects::Kind::Slowness, CARRY_SLOW_SECONDS, level);
    }
}
