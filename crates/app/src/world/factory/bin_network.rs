//! Bin controller: every bin within range acts as one combined inventory.
use super::{Kind, Node, bin, step};
use crate::world::World;
use crate::world::inventory::{Item, ItemStack};
use glam::IVec3;

/// Storage mode of the controller.
pub(crate) const MODE: u32 = 5;
/// Reach in metres, a cube around the controller.
pub(crate) const RANGE_M: i32 = 8;

pub(crate) fn is(node: &Node) -> bool {
    node.kind == Kind::Storage && node.mode == MODE
}

/// Controllers sharing one network with `at`: any enabled controller within
/// reach of a linked one joins, so every linked controller is an access point
/// to the same bins. With automation off only `at` itself serves.
pub(crate) fn linked(world: &World, at: IVec3) -> Vec<IVec3> {
    let mut out = vec![at];
    if !world.rules.systems.enabled("automation") {
        return out;
    }
    let reach = RANGE_M * step(world);
    let mut others: Vec<IVec3> = world
        .factory
        .nodes
        .iter()
        .filter(|(q, n)| **q != at && is(n) && n.enabled)
        .map(|(q, _)| *q)
        .collect();
    others.sort_by_key(|q| (q.y, q.z, q.x));
    let mut i = 0;
    while i < out.len() {
        let c = out[i];
        let (near, far): (Vec<IVec3>, Vec<IVec3>) =
            others.into_iter().partition(|q| (*q - c).abs().max_element() <= reach);
        out.extend(near);
        others = far;
        i += 1;
    }
    out
}

/// Player-facing reason a controller binding is not working, or None when it is.
/// Covers automation off, a disabled controller and a controller with no bins in reach.
pub(crate) fn binding_issue(world: &World, at: IVec3) -> Option<&'static str> {
    if !world.rules.systems.enabled("automation") {
        return Some("Automation is off: this controller serves only itself");
    }
    let Some(node) = world.factory.nodes.get(&at).filter(|n| is(n)) else {
        return Some("No bin controller here");
    };
    if !node.enabled {
        return Some("Controller is switched off");
    }
    if members(world, at).is_empty() {
        return Some("No bins within reach of this controller");
    }
    None
}

/// Read-only transceiver stub: same-dimension only, reuses controller reach.
pub(crate) fn transceiver_issue(world: &World, at: IVec3) -> Option<&'static str> {
    if let Some(issue) = binding_issue(world, at) {
        return Some(issue);
    }
    // Chained controllers extend reach by RANGE_M each; a link needs a second one.
    if linked(world, at).len() >= 2 {
        return None;
    }
    Some("No second controller linked: place another within reach to extend the link")
}

/// Text read-model of the access points on the network of `at`: one line per
/// linked controller with position and on/off state, plus a binding issue.
/// Read-only; no access log is stored yet.
pub(crate) fn access_report(world: &World, at: IVec3) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(issue) = binding_issue(world, at) {
        lines.push(issue.to_string());
    } else if let Some(issue) = transceiver_issue(world, at) {
        lines.push(issue.to_string());
    }
    for q in linked(world, at) {
        let on = world.factory.nodes.get(&q).is_some_and(|n| n.enabled);
        lines.push(format!(
            "Access point at {}, {}, {}: {}",
            q.x,
            q.y,
            q.z,
            if on { "on" } else { "off" }
        ));
    }
    let points = linked(world, at);
    let off = points
        .iter()
        .filter(|q| !world.factory.nodes.get(q).is_some_and(|n| n.enabled))
        .count();
    if off > 0 {
        lines.push(format!("{off} of {} access points are off", points.len()));
    }
    let bins = members(world, at).len();
    let items: u64 = totals(world, at).iter().map(|s| u64::from(s.count)).sum();
    if points.len() >= 2 {
        let span = points.iter().map(|q| (*q - at).abs().max_element()).max().unwrap_or(0);
        lines.push(format!("Link reaches {} m from this controller", span / step(world).max(1)));
    }
    if points.len() >= 2 {
        lines.push(format!("Link chain of {} hops, same dimension only", points.len() - 1));
    }
    if points.len() >= 2 {
        let on = points.len() - off;
        lines.push(format!("{on} of {} chain links active for transfer", points.len()));
    }
    lines.push(format!("{} linked access points", linked(world, at).len()));
    lines.push(format!("Serves {bins} bins holding {items} items"));
    let empty = members(world, at)
        .iter()
        .filter(|q| world.factory.nodes.get(q).is_some_and(|n| n.bin_stock.is_none()))
        .count();
    lines.push(format!("{empty} empty bins free"));
    let room: u64 = members(world, at)
        .iter()
        .filter_map(|q| world.factory.nodes.get(q))
        .filter_map(|n| n.bin_stock.map(|s| u64::from(bin::room(n, s.item))))
        .sum();
    lines.push(format!("Room for {room} more items in filled bins"));
    lines.push(format!("{} kinds of item stored", totals(world, at).len()));
    let biggest = totals(world, at).iter().map(|s| s.count).max().unwrap_or(0);
    lines.push(format!("Largest stored amount of one item: {biggest}"));
    if let Some(least) = totals(world, at).iter().map(|s| s.count).min() {
        lines.push(format!("Smallest stored amount of one item: {least}"));
    }
    let all: u64 = totals(world, at).iter().map(|s| u64::from(s.count)).sum();
    lines.push(format!("{all} items stored in total"));
    let full = members(world, at)
        .iter()
        .filter_map(|q| world.factory.nodes.get(q))
        .filter(|n| n.bin_stock.is_some_and(|s| bin::room(n, s.item) == 0))
        .count();
    lines.push(format!("{full} bins full"));
    if bins > 0 && full == bins {
        lines.push("Every bin is full: no room to store more".to_string());
    }
    let filled = bins - empty;
    if filled > 0 {
        lines.push(format!("Average of {} items per filled bin", items / filled as u64));
    }
    if filled > 0 && items + room > 0 {
        lines.push(format!("Filled bins are {}% full", items * 100 / (items + room)));
    }
    let spread = totals(world, at)
        .iter()
        .filter(|s| {
            members(world, at)
                .iter()
                .filter_map(|q| world.factory.nodes.get(q))
                .filter(|n| n.bin_stock.is_some_and(|b| b.item == s.item))
                .count()
                > 1
        })
        .count();
    if spread > 0 {
        lines.push(format!("{spread} kinds of item spread over several bins"));
    }
    let fullest = members(world, at)
        .into_iter()
        .filter_map(|q| world.factory.nodes.get(&q).and_then(|n| n.bin_stock).map(|s| (s.count, q)))
        .max_by_key(|(count, q)| (*count, std::cmp::Reverse((q.y, q.z, q.x))));
    if let Some((count, q)) = fullest {
        lines.push(format!("Most stocked bin at {}, {}, {} holds {count}", q.x, q.y, q.z));
    }
    let emptiest = members(world, at)
        .into_iter()
        .filter_map(|q| world.factory.nodes.get(&q).and_then(|n| n.bin_stock).map(|s| (s.count, q)))
        .min_by_key(|(count, q)| (*count, q.y, q.z, q.x));
    if let Some((count, q)) = emptiest {
        lines.push(format!("Least stocked bin at {}, {}, {} holds {count}", q.x, q.y, q.z));
    }
    let nearly_full = members(world, at)
        .iter()
        .filter_map(|q| world.factory.nodes.get(q))
        .filter(|n| {
            n.bin_stock.is_some_and(|s| {
                let r = u64::from(bin::room(n, s.item));
                r > 0 && r * 10 <= u64::from(s.count)
            })
        })
        .count();
    if nearly_full > 0 {
        lines.push(format!("{nearly_full} bins nearly full"));
    }
    let open_bins = members(world, at)
        .iter()
        .filter_map(|q| world.factory.nodes.get(q))
        .filter(|n| n.bin_stock.is_some_and(|s| bin::room(n, s.item) > 0))
        .count();
    if open_bins > 0 {
        lines.push(format!("{open_bins} stocked bins have room left"));
    }
    if let Some(top) = totals(world, at).iter().max_by_key(|s| s.count) {
        lines.push(format!("Most stored item: {} x{}", top.item.name(), top.count));
    }
    if totals(world, at).len() > 1 {
        if let Some(low) = totals(world, at).iter().min_by_key(|s| s.count) {
            lines.push(format!("Least stored item: {} x{}", low.item.name(), low.count));
        }
    }
    let kinds = totals(world, at).len();
    if kinds > 1 {
        lines.push(format!("{kinds} kinds of item stored"));
    }
    let cap = items + room;
    if cap > 0 {
        lines.push(format!("Filled bins are {}% full", items * 100 / cap));
    }
    lines
}

/// Bins served by the controller at `at` and every controller linked to it,
/// nearest to `at` first, ties by position.
pub(crate) fn members(world: &World, at: IVec3) -> Vec<IVec3> {
    let reach = RANGE_M * step(world);
    let hubs = linked(world, at);
    let mut cells: Vec<IVec3> = world
        .factory
        .nodes
        .iter()
        .filter(|(q, n)| bin::is_bin(n) && hubs.iter().any(|h| (**q - *h).abs().max_element() <= reach))
        .map(|(q, _)| *q)
        .collect();
    cells.sort_by_key(|q| ((*q - at).abs().element_sum(), q.y, q.z, q.x));
    cells
}

/// Combined contents, one entry per item in nearest-first order.
pub(crate) fn totals(world: &World, at: IVec3) -> Vec<ItemStack> {
    let mut out: Vec<ItemStack> = Vec::new();
    for q in members(world, at) {
        let Some(stock) = world.factory.nodes.get(&q).and_then(|n| n.bin_stock) else { continue };
        match out.iter_mut().find(|s| s.item == stock.item) {
            Some(s) => s.count = s.count.saturating_add(stock.count),
            None => out.push(stock),
        }
    }
    out
}

/// Stores what fits of `slot`: bins already holding the item first, then empty bins.
fn deposit(world: &mut World, at: IVec3, slot: &mut Option<ItemStack>, fill_empty: bool) {
    let cells = members(world, at);
    for empty_pass in [false, true] {
        if empty_pass && !fill_empty {
            return;
        }
        for q in &cells {
            let Some(stack) = slot.as_mut() else { return };
            let Some(n) = world.factory.nodes.get_mut(q) else { continue };
            if n.bin_stock.is_none() != empty_pass {
                continue;
            }
            let moved = stack.count.min(bin::room(n, stack.item));
            bin::insert(n, stack.item, moved);
            stack.count -= moved;
            if stack.count == 0 {
                *slot = None;
            }
        }
    }
}

/// Removes up to `count` of `item`, nearest bins first; returns the amount removed.
fn withdraw(world: &mut World, at: IVec3, item: Item, count: u32) -> u32 {
    let (plan, got) = match plan_withdraw(world, at, item, count) {
        Ok(p) => (p, count),
        Err(short) => (plan_upto(world, at, item, count), count - short),
    };
    for (q, take) in plan {
        if let Some(n) = world.factory.nodes.get_mut(&q) {
            bin::remove(n, take);
        }
    }
    got
}

/// Removes up to `count` of `item` for a machine request; returns the amount removed.
pub(crate) fn take(world: &mut World, at: IVec3, item: Item, count: u32) -> u32 {
    withdraw(world, at, item, count)
}

/// Stores `count` of `item` for a machine request; returns what did not fit.
pub(super) fn give(world: &mut World, at: IVec3, item: Item, count: u32) -> u32 {
    let mut slot = (count > 0).then(|| ItemStack::new(item, count));
    deposit(world, at, &mut slot, true);
    slot.map_or(0, |s| s.count)
}

fn plan_upto(world: &World, at: IVec3, item: Item, count: u32) -> Vec<(IVec3, u32)> {
    let mut left = count;
    let mut plan = Vec::new();
    for q in members(world, at) {
        if left == 0 {
            break;
        }
        let Some(stock) = world.factory.nodes.get(&q).and_then(|n| n.bin_stock).filter(|s| s.item == item) else { continue };
        let take = stock.count.min(left);
        if take > 0 {
            plan.push((q, take));
            left -= take;
        }
    }
    plan
}

/// Read-only plan: how much to take from each member, or the shortfall.
pub(crate) fn plan_withdraw(world: &World, at: IVec3, item: Item, count: u32) -> Result<Vec<(IVec3, u32)>, u32> {
    let plan = plan_upto(world, at, item, count);
    let got: u32 = plan.iter().map(|(_, t)| *t).sum();
    if got >= count { Ok(plan) } else { Err(count - got) }
}

/// Panel click: a cursor stack goes in; an empty cursor takes a stack (or one) of entry `index`.
pub(super) fn click(world: &mut World, at: IVec3, index: u16, single: bool) {
    if world.inventory.cursor.is_some() {
        let mut cursor = world.inventory.cursor.take();
        deposit(world, at, &mut cursor, true);
        world.inventory.cursor = cursor;
        return;
    }
    let Some(stack) = totals(world, at).get(index as usize).copied() else { return };
    let want = if single { 1 } else { world.inventory.stack_limit(stack.item) };
    let got = withdraw(world, at, stack.item, want.min(stack.count));
    world.inventory.cursor = (got > 0).then(|| ItemStack::new(stack.item, got));
}

/// Held hotbar stack goes into the network.
pub(super) fn deposit_held(world: &mut World, at: IVec3) {
    let hand = world.adventure.hand_slot;
    let Some(mut slot) = world.inventory.hotbar.get(hand).copied() else { return };
    deposit(world, at, &mut slot, true);
    if let Some(dst) = world.inventory.hotbar.get_mut(hand) {
        *dst = slot;
    }
}

/// Pack items move into bins that already hold them. Resources keep their own
/// legacy ledger, so they stay with the crate quick stack.
pub(super) fn quick_stack(world: &mut World, at: IVec3) -> u32 {
    let held: Vec<Item> = totals(world, at).iter().map(|s| s.item).collect();
    let mut moved = 0;
    for item in held {
        if matches!(item, Item::Resource(_)) {
            continue;
        }
        let room: u32 = members(world, at)
            .iter()
            .filter_map(|q| world.factory.nodes.get(q))
            .filter(|n| n.bin_stock.is_some_and(|s| s.item == item))
            .map(|n| bin::room(n, item))
            .fold(0, u32::saturating_add);
        let taken = world.inventory.take_from_pack(item, room);
        let mut slot = (taken > 0).then(|| ItemStack::new(item, taken));
        // Room was measured on these same bins, so the matching pass takes all of it.
        deposit(world, at, &mut slot, false);
        if slot.is_some() {
            deposit(world, at, &mut slot, true);
        }
        debug_assert!(slot.is_none(), "network quick stack overflow");
        moved += taken;
    }
    moved
}
