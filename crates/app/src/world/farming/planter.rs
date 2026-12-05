//! Planter chest: a soil-sown crop set on a chest that holds a soil block it
//! accepts grows from that bounded soil instead of the ground. Each growth stage
//! spends one biomass from the chest, so the chest's nutrients run out. Light,
//! water and temperature still come from the crop cell, as for a field plot. With automation on,
//! a ripe single-cell crop is reaped into the same chest and replanted; a full
//! chest leaves it ripe in place.
use super::flowers::store;
use super::sapling::BIOMASS;
use super::table::Crop;
use super::{Plot, World};
use crate::world::effects;
use crate::world::inventory::Item;
use glam::IVec3;

/// The chest under `p` when it holds a soil block `crop` accepts.
pub(super) fn soil_chest(world: &World, p: IVec3, crop: &Crop) -> Option<IVec3> {
    if !crop.planting.is_soil() {
        return None;
    }
    let c = p - IVec3::Y;
    if !super::resident(world, c) {
        return None;
    }
    world.get(c).chest_tier()?;
    world.block_data.chest(c).iter().flatten()
        .any(|s| s.count > 0 && matches!(s.item, Item::Block(b) if crop.soil.contains(&b) || b == super::BED))
        .then_some(c)
}

/// Spends one biomass per stage gained since `before`; returns the stage paid for.
pub(super) fn feed(world: &mut World, chest: IVec3, before: u8, after: u8) -> u8 {
    let mut want = after.saturating_sub(before);
    if want == 0 {
        return after;
    }
    let mut slots = world.block_data.chest(chest);
    let mut paid = 0u8;
    for slot in slots.iter_mut() {
        let Some(s) = slot.as_mut() else { continue };
        if s.item != BIOMASS {
            continue;
        }
        let take = s.count.min(u32::from(want));
        s.count -= take;
        paid += take as u8;
        want -= take as u8;
        if s.count == 0 {
            *slot = None;
        }
        if want == 0 {
            break;
        }
    }
    if paid > 0 {
        world.block_data.set_chest(chest, slots);
    }
    before + paid
}

/// Reaps the ripe crop at `p` into `chest` and replants it.
pub(super) fn reap(world: &mut World, p: IVec3, chest: IVec3, changed: &mut Vec<IVec3>) {
    if !world.rules.systems.enabled("automation") {
        return;
    }
    let Some((plot, stack, cells, after)) = super::harvester::growth_query(world, p) else { return };
    // Stalks and gourds spill past the pot; the harvester still works those.
    if cells != [p] {
        return;
    }
    let mut slots = world.block_data.chest(chest);
    slots.resize(world.get(chest).chest_slots(), None);
    if store(&mut slots, stack, world.inventory.stack_limit(stack.item)) != 0 || !world.block_data.ensure_chest(chest) {
        return;
    }
    let Ok(commit) = effects::replace(world, p, world.get(p), after) else { return };
    commit.publish_voxel(world, changed);
    world.block_data.set_chest(chest, slots);
    let now = world.farming.clock;
    world.farming.plots.insert(super::key(p), Plot::new(plot.crop, now));
}
