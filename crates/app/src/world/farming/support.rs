//! Neighbor updates for living plants, including untracked wild growth.
use super::{
    B, BED, Budget, DIRTY_LIMIT, IVec3, Item, ItemStack, MAX_WILD_DROPS, PLOTS_PER_STEP, Plot,
    Vec3, World, effects, forage, harvest_count, key, known, resident, table,
};
use std::collections::HashMap;

const FACES: [IVec3; 6] = [
    IVec3::X,
    IVec3::NEG_X,
    IVec3::Y,
    IVec3::NEG_Y,
    IVec3::Z,
    IVec3::NEG_Z,
];

static PLANTS: std::sync::LazyLock<HashMap<B, Vec<&'static table::Crop>>> =
    std::sync::LazyLock::new(|| {
        let mut plants = HashMap::<B, Vec<&table::Crop>>::new();
        for crop in table::CROPS.iter() {
            plants.entry(crop.sprout).or_default().push(crop);
            // Pumpkins and melons are freestanding fruit once grown.
            if crop.crop != crop.sprout && !crop.gourd && crop.tree.is_none() {
                plants.entry(crop.crop).or_default().push(crop);
            }
        }
        plants
    });

fn supports(crop: &table::Crop, offset: IVec3, block: B) -> bool {
    crop.planting.supports().contains(&offset)
        && (crop.grows_in(block)
            || (block == BED && crop.planting.is_soil())
            || (crop.stalk.is_some() && block == crop.crop && offset == IVec3::NEG_Y))
}

pub(super) fn unsupported(world: &World, p: IVec3, crop: &table::Crop) -> bool {
    super::planter::soil_chest(world, p, crop).is_none() && crop.planting
        .supports()
        .iter()
        .all(|&offset| known(world, p + offset).is_some_and(|block| !supports(crop, offset, block)))
}

pub(in crate::world) fn support_edited(world: &mut World, p: IVec3, old: B, new: B) {
    if old == B::Air || old == new || world.ca_view.is_some() {
        return;
    }
    for offset in FACES {
        let plant = p - offset;
        if !resident(world, plant) {
            continue;
        }
        if PLANTS.get(&world.get(plant)).is_some_and(|rows| {
            rows.iter()
                .any(|crop| supports(crop, offset, old) && !supports(crop, offset, new))
        }) && world.farming.queued_support_checks.insert(plant)
        {
            world.farming.support_checks.push_back(plant);
        }
    }
}

pub(super) fn service_checks(world: &mut World, budget: Budget) {
    let mut changed = Vec::new();
    for _ in 0..world.farming.support_checks.len().min(PLOTS_PER_STEP) {
        if !budget.has_time() || world.adventure.dirty_voxels.len() + changed.len() >= DIRTY_LIMIT {
            break;
        }
        let Some(p) = world.farming.support_checks.pop_front() else {
            break;
        };
        if !resident(world, p) {
            world.farming.support_checks.push_back(p);
            continue;
        }
        world.farming.queued_support_checks.remove(&p);
        let block = world.get(p);
        let plot = world.farming.plots.get(&key(p)).copied();
        let Some(rows) = PLANTS.get(&block) else {
            continue;
        };
        let crop = if let Some(plot) = plot {
            table::get(plot.crop).filter(|crop| crop.crop == block || crop.sprout == block)
        } else {
            // Shared sprout blocks can represent more than one crop. Give any
            // compatible support the benefit of the doubt for wild plants.
            rows.iter()
                .copied()
                .find(|crop| crop.crop == block)
                .or_else(|| rows.first().copied())
                .filter(|_| rows.iter().all(|crop| unsupported(world, p, crop)))
        };
        if let Some(crop) = crop
            && unsupported(world, p, crop)
            && matches!(
                break_plant(world, p, block, crop, plot, &mut changed),
                Err(effects::Failure::Deferred)
            )
            && world.farming.queued_support_checks.insert(p)
        {
            world.farming.support_checks.push_back(p);
        }
    }
    world.adventure.dirty_voxels.extend(changed);
}

pub(super) fn break_plant(
    world: &mut World,
    p: IVec3,
    block: B,
    crop: &table::Crop,
    plot: Option<Plot>,
    changed: &mut Vec<IVec3>,
) -> Result<(), effects::Failure> {
    let commit = effects::replace(world, p, block, forage::vacated(block))?;
    commit.publish_voxel(world, changed);
    world.farming.plots.remove(&key(p));

    let mature = block == crop.crop && plot.is_none_or(|plot| plot.stage >= crop.mature());
    if world.rules.mode.creative_tools() || (crop.planting == table::Planting::Grafted && !mature) {
        return Ok(());
    }
    let produce = crop.produce.filter(|_| mature);
    let count = plot
        .filter(|_| mature && !crop.gourd)
        .map_or(1, |plot| harvest_count(world.seed, p, &plot, crop));
    let item = produce.map_or(Item::Block(crop.crop), Item::Resource);
    let pos = (p.as_vec3() + Vec3::splat(0.5)) * world.voxel_scale.meters();
    let stacks = [
        ItemStack::new(item, count),
        ItemStack::new(
            Item::Block(crop.crop),
            u32::from(produce.is_some() && plot.is_some()),
        ),
    ];
    for stack in stacks.into_iter().filter(|stack| stack.count > 0) {
        if world.inventory.dropped.len() >= MAX_WILD_DROPS {
            break;
        }
        world
            .inventory
            .dropped
            .push(super::super::inventory::DroppedStack { pos, stack });
    }
    Ok(())
}
