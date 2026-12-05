//! Automatic nearby collection, run only by the owning gameplay authority.
use super::{World, raycast_block};
use crate::player::Player;
#[cfg(test)]
use glam::Vec3;

pub fn tick(world: &mut World, player: &Player, dt: f32) {
    let dt = dt.clamp(0.0, 0.05);
    world.inventory.pickup_cooldown = (world.inventory.pickup_cooldown - dt).max(0.0);
    if dt == 0.0 || world.inventory.pickup_cooldown > 0.0 || world.adventure.is_dead() {
        return;
    }
    let scale = world.voxel_scale.meters();
    let feet = player.pos * scale;
    let height = super::PLAYER_HEIGHT * player.scale.max(0.1);
    let target = feet + player.up_dir() * (height * 0.45);
    // The grave is reclaimed even with the system later switched off, so no
    // gear is stranded; only new deaths stop filling it.
    if super::adventure::death::reclaim_grave(world, feet) { world.sync_from_inventory(); }
    let mut drops = std::mem::take(&mut world.inventory.dropped);
    if world.rules.systems.enabled("drop_merge") { merge_nearby(&mut drops); }
    if world.rules.systems.enabled("water_buoyancy") {
        crate::simulation::water_entities::float_drops(world, &mut drops, dt);
    }
    let mut collected = magnet(world, &mut drops, player, feet, target, scale);
    let mut awake = 0usize;
    drops.retain_mut(|drop| {
        // Distance to the body, not the camera, so a stack on the ground is
        // reachable while standing and behaves the same at every voxel scale.
        let nearest = feet + player.up_dir() * (drop.pos - feet).dot(player.up_dir()).clamp(0.0, height);
        if drop.pos.distance_squared(nearest) > 2.0_f32.powi(2)
            || !world.inventory.can_insert(super::inventory::ItemStack::new(drop.stack.item,1)) {
            return true;
        }
        // A force field that holds items keeps a stack on its own side of the edge.
        if field_blocks(world, drop.pos, target, scale) {
            return true;
        }
        let delta = drop.pos - target;
        let distance = delta.length();
        if distance > 0.01
            && raycast_block(world, target / scale, delta / distance, distance / scale).is_some() {
            return true;
        }
        if drop.pos.distance_squared(nearest) <= 0.85_f32.powi(2) {
            let (inserted, remaining) = world.inventory.try_insert(drop.stack);
            if inserted > 0 {
                world.inventory.notify_pickup(drop.stack.item, inserted);
                let receipts = &mut world.progression.pickup_receipts;
                if receipts.len() < crate::world::progression::MAX_PICKUP_RECEIPTS {
                    receipts.entry(drop.stack.item.encode_u32()).or_insert(inserted);
                }
                collected = true;
            }
            drop.stack.count = remaining;
            return remaining > 0;
        }
        // Drops past the awake cap stay put until the pile shrinks.
        awake += 1;
        if awake > DROP_AWAKE { return true; }
        drop.pos -= delta * (dt * 8.0 / distance.max(0.001)).min(1.0);
        true
    });
    world.inventory.dropped = drops;
    if collected { world.sync_from_inventory(); }
}

/// True when an up force field that holds items has its edge between a stack and
/// the collector (positions in metres). No fields: false, so collection is unchanged.
fn field_blocks(world: &World, drop: glam::Vec3, target: glam::Vec3, scale: f32) -> bool {
    use super::factory::forcefield::{Filter, blocks};
    if world.forcefields.is_empty() || scale <= 0.0 {
        return false;
    }
    blocks(world, (drop / scale).floor().as_ivec3(), (target / scale).floor().as_ivec3(), Filter::Item)
}

/// Reach of the charged utility attachment, in metres at every voxel scale.
const MAGNET_RANGE: f32 = 6.0;
/// Stored battery charge (J/250 units) spent per collected stack.
const MAGNET_COST: u32 = 20;

/// A charged portable battery held in the offhand collects one stack per
/// tick from beyond walking reach. The filter is the selected block. A filter
/// miss, a full inventory, a blocked line or too little charge leaves the
/// world stack untouched; only the inserted part leaves the world.
fn magnet(world: &mut World, drops: &mut Vec<super::inventory::DroppedStack>, player: &Player,
    feet: glam::Vec3, target: glam::Vec3, scale: f32) -> bool {
    use super::{factory::Kind, inventory::{Item, ItemStack}};
    if !world.rules.systems.enabled("automation") { return false; }
    let Some(Item::PowerKit(mut kit)) = world.inventory.offhand.as_ref().map(|s| s.item) else { return false };
    if kit.kind != Kind::Battery || kit.energy < MAGNET_COST { return false; }
    let filter = Item::Block(player.selected_block);
    // Planet `magnetic` (W08) widens the reach; the factor is exactly 1 by default.
    let reach = MAGNET_RANGE * world.adventure.location.planet_magnetic_factor();
    let found = drops.iter().position(|d| {
        let delta = d.pos - target;
        let distance = delta.length();
        d.stack.item == filter && d.pos.distance_squared(feet) <= reach.powi(2)
            && world.inventory.can_insert(ItemStack::new(d.stack.item, 1))
            && !field_blocks(world, d.pos, target, scale)
            && (distance <= 0.01 || raycast_block(world, target / scale, delta / distance, distance / scale).is_none())
    });
    let Some(i) = found else { return false };
    let (inserted, remaining) = world.inventory.try_insert(drops[i].stack);
    if inserted == 0 { return false; }
    world.inventory.notify_pickup(filter, inserted);
    kit.energy -= MAGNET_COST;
    if let Some(s) = world.inventory.offhand.as_mut() { s.item = Item::PowerKit(kit); }
    if remaining == 0 { drops.swap_remove(i); } else { drops[i].stack.count = remaining; }
    true
}

/// Drops examined per tick for merging; keeps the pairwise pass bounded.
const MERGE_SCAN: usize = 128;

/// Most drops that move toward the player per tick; the rest sleep in place.
pub const DROP_AWAKE: usize = 256;

/// Folds co-located drops of the same item into one stack up to its stack
/// limit. Counts are conserved: overflow stays on the source drop.
fn merge_nearby(drops: &mut Vec<super::inventory::DroppedStack>) {
    // Newest drops first, so a pile past the scan limit still merges.
    let len = drops.len();
    if len > MERGE_SCAN { merge_range(drops, len - MERGE_SCAN, len); }
    merge_range(drops, 0, len.min(MERGE_SCAN));
    drops.retain(|d| d.stack.count > 0);
}

fn merge_range(drops: &mut [super::inventory::DroppedStack], start: usize, n: usize) {
    for i in start..n {
        if drops[i].stack.count == 0 { continue; }
        let limit = drops[i].stack.item.max_stack();
        for j in (i + 1)..n {
            if drops[i].stack.count >= limit { break; }
            let (a, b) = drops.split_at_mut(j);
            let (into, from) = (&mut a[i], &mut b[0]);
            if from.stack.count == 0 || from.stack.item != into.stack.item
                || from.pos.distance_squared(into.pos) > 0.5_f32.powi(2) { continue; }
            let moved = from.stack.count.min(limit - into.stack.count);
            into.stack.count += moved;
            from.stack.count -= moved;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{fluid::VoxelScalePreset, world::{WorldType,BlockId,inventory::{SurvivalInventory,Item,ItemStack,DroppedStack}}};

    fn scene(scale:VoxelScalePreset) -> (World,Player) {
        let mut w=World::with_seed(WorldType::Superflat,scale,7);
        w.inventory=SurvivalInventory::empty();w.inventory.voxel_m=scale.meters();
        let mut p=Player::new();p.pos=Vec3::new(8.0,300.0,8.0)/scale.meters();
        (w,p)
    }

    #[test]
    fn walking_over_drops_collects_at_every_voxel_scale() {
        for scale in [VoxelScalePreset::OneMeter,VoxelScalePreset::HalfMeter,VoxelScalePreset::QuarterMeter] {
            let (mut w,p)=scene(scale);let item=Item::Block(BlockId::Stone);
            w.inventory.dropped.push(DroppedStack{pos:p.pos*scale.meters()+Vec3::new(0.4,0.2,0.0),stack:ItemStack::new(item,3)});
            tick(&mut w,&p,1.0/120.0);
            assert!(w.inventory.dropped.is_empty());assert_eq!(w.inventory.count_item(item),3);
        }
    }

    #[test]
    fn partial_pickup_keeps_overflow_and_throw_grace_prevents_recollection() {
        let (mut w,p)=scene(VoxelScalePreset::OneMeter);let item=Item::Block(BlockId::Stone);
        for slot in w.inventory.hotbar.iter_mut().chain(w.inventory.pack.iter_mut()) {*slot=Some(ItemStack::new(Item::Resource(0),64));}
        let limit=w.inventory.stack_limit(item);w.inventory.hotbar[0]=Some(ItemStack::new(item,limit-2));
        w.inventory.dropped.push(DroppedStack{pos:p.pos+Vec3::new(0.4,0.2,0.0),stack:ItemStack::new(item,5)});
        w.inventory.pickup_cooldown=0.6;tick(&mut w,&p,0.05);
        assert_eq!(w.inventory.dropped[0].stack.count,5);
        w.inventory.pickup_cooldown=0.0;tick(&mut w,&p,0.05);
        assert_eq!(w.inventory.count_item(item),limit);assert_eq!(w.inventory.dropped[0].stack.count,3);
    }

    #[test]
    fn nearby_drops_do_not_cross_a_solid_wall() {
        let (mut w,p)=scene(VoxelScalePreset::HalfMeter);let item=Item::Block(BlockId::Stone);
        let at=p.pos*0.5+Vec3::new(1.6,0.81,0.0);
        w.set(glam::IVec3::new(18,601,16),BlockId::Stone);
        w.inventory.dropped.push(DroppedStack{pos:at,stack:ItemStack::new(item,2)});
        tick(&mut w,&p,0.05);
        assert_eq!(w.inventory.dropped[0].pos,at);assert_eq!(w.inventory.count_item(item),0);
    }
}
