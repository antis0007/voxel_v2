//! Deployer: a Storage mode that holds one durable tool and uses it on the
//! cell in front, like a player breaking that block (B-CREATE-07).
//!
//! The tool is `bin_stock`; its spent durability is `stock`, saved with it.
//! Wear moves with the tool between the player's inventory and the machine,
//! so loading and collecting never repairs it. Break progress (`phase`) is
//! not saved: an interrupted cycle restarts and spends nothing.
use super::{Kind, Node};
use crate::world::inventory::{DroppedStack, Item, ItemStack};
use crate::world::mining::{self, Tool};
use crate::world::progression::{Slot, table, wear::Entry};
use crate::world::{World, effects};
use glam::{IVec3, Vec3};
use std::collections::HashSet;

pub(crate) const MODE: u32 = 4;

pub(crate) fn is(node: &Node) -> bool {
    node.kind == Kind::Storage && node.mode == MODE
}

pub(crate) fn active(node: &Node) -> bool {
    is(node) && node.enabled && node.bin_stock.is_some()
}

/// A durable item with a mining row.
pub(crate) fn usable(item: Item) -> bool {
    Tool::of(item).is_some() && table::max_durability(item).is_some()
}

/// Remaining and maximum durability of the held tool.
pub(crate) fn durability(node: &Node) -> Option<(u32, u32)> {
    let max = table::max_durability(node.bin_stock?.item)?;
    Some((max.saturating_sub(node.stock), max))
}

pub(super) fn valid(node: &Node) -> bool {
    match node.bin_stock {
        None => node.stock == 0,
        Some(stack) => stack.count == 1
            && usable(stack.item)
            && table::max_durability(stack.item).is_some_and(|max| node.stock < max),
    }
}

/// Moves the held tool, with its wear, into an empty deployer.
pub(super) fn load(world: &mut World, node: &mut Node) {
    let hand = world.adventure.hand_slot;
    let Some(stack) = world.inventory.hotbar.get(hand).copied().flatten() else { return };
    if node.bin_stock.is_some() || !usable(stack.item) {
        world.expedition.say("Requires: Durable Tool");
        return;
    }
    let slot = Slot::Hotbar(hand as u8);
    world.progression.wear.reconcile(&world.inventory);
    let (left, max) = world.progression.wear.durability(&world.inventory, slot).unwrap_or((1, 1));
    world.inventory.hotbar[hand] = (stack.count > 1).then(|| ItemStack::new(stack.item, stack.count - 1));
    world.progression.wear.entries.retain(|e| e.slot != slot);
    node.bin_stock = Some(ItemStack::new(stack.item, 1));
    node.stock = max.saturating_sub(left);
    node.phase = 0.0;
    world.progression.wear.reconcile(&world.inventory);
    world.sync_from_inventory();
}

/// Returns the tool to the first empty hotbar or pack slot with its wear.
pub(super) fn collect(world: &mut World, node: &mut Node) {
    let Some(stack) = node.bin_stock else { return };
    let inv = &mut world.inventory;
    let slot = if let Some(i) = inv.hotbar.iter().position(Option::is_none) {
        inv.hotbar[i] = Some(stack);
        Slot::Hotbar(i as u8)
    } else if let Some(i) = inv.pack.iter().position(Option::is_none) {
        inv.pack[i] = Some(stack);
        Slot::Pack(i as u8)
    } else {
        world.expedition.say("Inventory Full");
        return;
    };
    let wear = &mut world.progression.wear;
    wear.entries.retain(|e| e.slot != slot);
    if node.stock > 0 {
        wear.entries.push(Entry { slot, item: stack.item, used: node.stock });
    }
    node.bin_stock = None;
    node.stock = 0;
    node.phase = 0.0;
    world.progression.wear.reconcile(&world.inventory);
    world.sync_from_inventory();
}

/// One service pass: advance the break on the cell in front and finish it.
pub(super) fn service(
    world: &mut World,
    p: IVec3,
    n: &mut Node,
    size: i32,
    blocks: &mut HashSet<IVec3>,
    chunks: &mut HashSet<IVec3>,
) {
    if !world.rules.systems.enabled("automation") {
        return;
    }
    let Some(stack) = n.bin_stock else {
        n.status = "No Tool";
        return;
    };
    let (Some(tool), Some(max)) = (Tool::of(stack.item), table::max_durability(stack.item)) else {
        n.status = "No Tool";
        return;
    };
    let target = p + n.facing * size;
    let block = world.get(target);
    // Only blocks that drop themselves: ores, crops and containers keep their own paths.
    if Item::canonical_block(block) != Some(block)
        || block.chest_tier().is_some()
        || Kind::from_block(block).is_some()
        || table::mined_xp(block) > 0
        || engine_content::thin::is_crop(block)
    {
        n.phase = 0.0;
        n.status = "Idle";
        return;
    }
    let rule = mining::survival_break_in(world, block, tool);
    if tool.class != Some(mining::requirement(block).0) || !rule.drops || rule.seconds <= 0.0 {
        n.phase = 0.0;
        n.status = "Wrong Tool";
        return;
    }
    n.phase += std::mem::take(&mut n.work_clock);
    n.activity = 1.0;
    if n.phase < rule.seconds {
        n.status = "Working";
        return;
    }
    let item = ItemStack::new(Item::Block(block), 1);
    let below = p - IVec3::Y;
    let chest = world.get(below).chest_tier().is_some().then_some(below);
    let mut slots = chest.map(|c| world.block_data.chest(c)).unwrap_or_default();
    if let Some(c) = chest {
        slots.resize(world.get(c).chest_slots(), None);
    }
    let stored = chest.is_some()
        && crate::world::farming::flowers::store(&mut slots, item, world.inventory.stack_limit(item.item)) == 0
        && chest.is_some_and(|c| world.block_data.ensure_chest(c));
    if !stored && world.inventory.dropped.len() >= 1024 {
        n.status = "Output Full";
        return;
    }
    let Ok(commit) = effects::replace(world, target, block, crate::world::farming::forage::vacated(block)) else {
        n.status = "Idle";
        return;
    };
    commit.publish(world, blocks, chunks);
    n.phase = 0.0;
    n.status = "Working";
    if let (true, Some(c)) = (stored, chest) {
        world.block_data.set_chest(c, slots);
    } else {
        let pos = (target.as_vec3() + Vec3::splat(0.5)) * world.voxel_scale.meters();
        world.inventory.dropped.push(DroppedStack { pos, stack: item });
    }
    if world.adventure.creative || world.rules.mode.creative_tools() {
        return;
    }
    n.stock += 1;
    if n.stock >= max {
        n.bin_stock = None;
        n.stock = 0;
        n.status = "Tool Broken";
    }
}
