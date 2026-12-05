//! Single-item bulk storage with an optional bottom outlet.
use super::{Kind, Node};
use crate::player::Player;
use crate::simulation::Budget;
use crate::world::inventory::{Item, ItemStack, SurvivalInventory, stacks};
use crate::world::{
    World,
    scanner::{Reach, policy},
};
use glam::IVec3;

pub(crate) const MODE: u32 = 3;
pub(crate) const MAX_TIER: u32 = 4;
pub(crate) const FACES: [IVec3; 4] = [IVec3::NEG_Z, IVec3::X, IVec3::Z, IVec3::NEG_X];

pub(crate) fn is_bin(node: &Node) -> bool {
    node.kind == Kind::Storage && node.mode == MODE
}

pub(crate) fn ejecting(node: &Node) -> bool {
    is_bin(node) && node.target == 1
}

pub(super) fn set_eject(node: &mut Node, enabled: bool) {
    node.target = u32::from(enabled);
    node.work_clock = 0.0;
}

pub(crate) fn name(tier: u32) -> &'static str {
    ["Basic Bin", "Advanced Bin", "Elite Bin", "Ultimate Bin", "Bulk Bin"][tier.min(MAX_TIER) as usize]
}

pub(crate) fn capacity(tier: u32) -> u32 {
    [4_096, 8_192, 32_768, 262_144, 4_194_304][tier.min(MAX_TIER) as usize]
}

pub(crate) fn color(tier: u32) -> [f32; 3] {
    [
        [0.23, 0.82, 0.39],
        [0.94, 0.26, 0.25],
        [0.27, 0.55, 1.0],
        [0.72, 0.35, 0.98],
        [0.96, 0.96, 0.99],
    ][tier.min(MAX_TIER) as usize]
}

pub(super) fn accepts(item: Item) -> bool {
    match item {
        Item::Block(block) => Item::canonical_block(block) == Some(block),
        _ => stacks::class(item) != stacks::StackClass::Unique,
    }
}

pub(crate) fn room(node: &Node, item: Item) -> u32 {
    if !accepts(item) || node.bin_stock.is_some_and(|stock| stock.item != item) {
        return 0;
    }
    capacity(node.upgrade).saturating_sub(node.bin_stock.map_or(0, |stack| stack.count))
}

pub(crate) fn insert(node: &mut Node, item: Item, count: u32) {
    if count != 0 {
        node.bin_stock = Some(ItemStack::new(
            item,
            node.bin_stock
                .map_or(0, |stack| stack.count)
                .saturating_add(count)
                .min(capacity(node.upgrade)),
        ));
    }
}

pub(super) fn remove(node: &mut Node, count: u32) {
    if let Some(mut stock) = node.bin_stock {
        stock.count = stock.count.saturating_sub(count);
        node.bin_stock = (stock.count > 0).then_some(stock);
    }
}

pub(super) fn deposit_held(node: &mut Node, slot: &mut Option<ItemStack>) {
    let Some(mut stack) = *slot else { return };
    let count = stack.count.min(room(node, stack.item));
    insert(node, stack.item, count);
    stack.count -= count;
    *slot = (stack.count > 0).then_some(stack);
}

/// Suppress held placement on a bin, and transfer only on a fresh press.
pub(crate) fn use_secondary(
    world: &mut World,
    player: &Player,
    cell: IVec3,
    slot: usize,
    pressed: bool,
    sneak: bool,
) -> bool {
    use crate::world::interaction::{self, Target};
    if world.get(cell) != Kind::Storage.block()
        || slot >= world.inventory.hotbar.len()
        || !interaction::actor_can_interact(world)
    {
        return false;
    }
    let at = super::anchor(cell, super::step(world));
    if !world.factory.nodes.get(&at).is_some_and(is_bin)
        || !matches!(interaction::target(world, player), Some(Target::Block(hit)) if hit == cell)
    {
        return false;
    }
    if pressed {
        let Some(node) = world.factory.nodes.get_mut(&at) else {
            return false;
        };
        if sneak {
            let enabled = !ejecting(node);
            set_eject(node, enabled);
            world.expedition.say(if enabled {
                "Auto-Eject On"
            } else {
                "Auto-Eject Off"
            });
        } else if world.inventory.hotbar[slot].is_some() {
            deposit_held(node, &mut world.inventory.hotbar[slot]);
            world.sync_from_inventory();
        } else if let Some(stock) = node.bin_stock {
            let count = stock.count.min(world.inventory.stack_limit(stock.item));
            world.inventory.hotbar[slot] = Some(ItemStack::new(stock.item, count));
            remove(node, count);
            world.sync_from_inventory();
        }
    }
    true
}

pub(super) fn click(node: &mut Node, inventory: &mut SurvivalInventory, single: bool) {
    if let Some(mut cursor) = inventory.cursor {
        let count =
            cursor
                .count
                .min(room(node, cursor.item))
                .min(if single { 1 } else { u32::MAX });
        insert(node, cursor.item, count);
        cursor.count -= count;
        inventory.cursor = (cursor.count > 0).then_some(cursor);
    } else if let Some(stock) = node.bin_stock {
        let count = stock.count.min(if single {
            1
        } else {
            inventory.stack_limit(stock.item)
        });
        inventory.cursor = Some(ItemStack::new(stock.item, count));
        remove(node, count);
    }
}

pub(super) fn eject(world: &mut World, pos: IVec3, node: &mut Node, size: i32, budget: Budget) {
    const INTERVAL: f32 = 1.0 / 3.0;
    if node.work_clock < INTERVAL || !budget.has_time() {
        return;
    }
    node.work_clock -= INTERVAL;
    let Some(stock) = node.bin_stock else { return };
    let limit = world.inventory.stack_limit(stock.item);
    let pulse = if node.upgrade >= MAX_TIER { stock.count.min(limit.saturating_mul(16)) } else { stock.count.min(limit) };
    let mut outgoing = ItemStack::new(stock.item, pulse);
    let original = outgoing.count;

    if let Some(below) = world
        .factory
        .nodes
        .get_mut(&(pos - IVec3::Y * size))
        .filter(|n| is_bin(n))
    {
        // Bulk tier moves several stacks per pulse into a bin below.
        let batch = if node.upgrade >= MAX_TIER { stock.count.min(limit.saturating_mul(16)) } else { outgoing.count };
        let moved = batch.min(room(below, stock.item));
        insert(below, stock.item, moved);
        remove(node, moved);
        return;
    }

    'footprint: for x in 0..size {
        for z in 0..size {
            if outgoing.count == 0 || !budget.has_time() {
                break 'footprint;
            }
            let chest = pos + IVec3::new(x, -1, z);
            let slots = world.get(chest).chest_slots();
            if slots == 0
                || world.ca_reservations.contains(&chest)
                || !world.block_data.can_store_chest(chest)
            {
                continue;
            }
            let rule = policy::get(world, chest);
            let mut contents = world.block_data.chest(chest);
            if contents.len() > slots {
                continue;
            }
            contents.resize(slots, None);
            let mut contents = [contents];
            let before = outgoing.count;
            policy::deposit(&mut contents, &[rule], &mut outgoing, limit, Reach::Smart);
            if outgoing.count < before {
                let [contents] = contents;
                world.block_data.set_chest(chest, contents);
            }
        }
    }
    remove(node, original - outgoing.count);
}
