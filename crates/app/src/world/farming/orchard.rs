//! A tilled bed marks a planted tree for automatic harvesting. Track only
//! cells growth actually committed, so the harvester leaves neighboring
//! woodland and player-placed timber alone.
use super::{BED, DIRTY_LIMIT, Key, MAX_PLOTS, Plot, World, effects, key, known, resident, sidecar::Reader, table};
use crate::world::{
    BlockId as B,
    inventory::{Item, ItemStack},
    scanner::{Reach, policy},
};
use anyhow::{Result, ensure};
use glam::IVec3;
use std::collections::{BTreeMap, HashMap};

const MAX_TREES: usize = 256;
const MAX_CELLS_PER_TREE: usize = 1024;

#[derive(Clone, Debug, Default)]
pub(super) struct Orchard {
    trees: BTreeMap<Key, Vec<(IVec3, B)>>,
    owners: HashMap<IVec3, IVec3>,
}

impl Orchard {
    pub(super) fn has_room(&self) -> bool {
        self.trees.len() < MAX_TREES
    }

    pub(super) fn record(&mut self, root: IVec3, cells: Vec<(IVec3, B)>) {
        if cells.len() > MAX_CELLS_PER_TREE {
            return;
        }
        for &(cell, _) in &cells {
            self.owners.insert(cell, root);
        }
        self.trees.insert(key(root), cells);
    }

    pub(super) fn edited(&mut self, cell: IVec3) {
        let Some(root) = self.owners.remove(&cell) else { return };
        if cell == root {
            if let Some(cells) = self.trees.remove(&key(root)) {
                for (cell, _) in cells {
                    self.owners.remove(&cell);
                }
            }
        } else if let Some(cells) = self.trees.get_mut(&key(root))
            && let Some(index) = cells.iter().position(|&(p, _)| p == cell)
        {
            cells.remove(index);
        }
    }

    pub(super) fn encode(&self, out: &mut Vec<u8>) {
        if self.trees.is_empty() {
            return;
        }
        out.extend_from_slice(b"ORC1");
        out.extend_from_slice(&(self.trees.len() as u32).to_le_bytes());
        for (&(x, y, z), cells) in &self.trees {
            for coord in [x, y, z] {
                out.extend_from_slice(&coord.to_le_bytes());
            }
            out.extend_from_slice(&(cells.len() as u32).to_le_bytes());
            let root = IVec3::new(x, y, z);
            for &(cell, block) in cells {
                out.extend((cell - root).to_array().map(|delta| delta as i8 as u8));
                out.push(u8::from(block == B::Leaves));
            }
        }
    }

    pub(super) fn decode(reader: &mut Reader<'_>, coord_limit: i32) -> Result<Self> {
        let count = reader.u32()? as usize;
        ensure!(count <= MAX_TREES, "Too many orchard trees");
        let mut orchard = Self::default();
        for _ in 0..count {
            let root = IVec3::new(reader.u32()? as i32, reader.u32()? as i32, reader.u32()? as i32);
            ensure!(root.to_array().iter().all(|v| v.unsigned_abs() < (coord_limit - 32) as u32),
                "Orchard tree outside the world");
            let count = reader.u32()? as usize;
            ensure!((1..=MAX_CELLS_PER_TREE).contains(&count), "Invalid orchard tree size");
            let mut cells = Vec::with_capacity(count);
            for index in 0..count {
                let x = reader.u8()? as i8 as i32;
                let y = reader.u8()? as i8 as i32;
                let z = reader.u8()? as i8 as i32;
                let delta = IVec3::new(x, y, z);
                let block = match reader.u8()? {
                    0 if x == 0 && z == 0 && (0..16).contains(&y) => B::Log,
                    1 if x.abs() <= 6 && z.abs() <= 6 && (1..=21).contains(&y) => B::Leaves,
                    _ => anyhow::bail!("Invalid orchard tree cell"),
                };
                let cell = root + delta;
                ensure!((index == 0) == (delta == IVec3::ZERO), "Invalid orchard root order");
                ensure!(orchard.owners.insert(cell, root).is_none(), "Overlapping orchard trees");
                cells.push((cell, block));
            }
            orchard.trees.insert(key(root), cells);
        }
        Ok(orchard)
    }
}

/// One tree per pulse. Reserve space for the whole log yield before touching
/// the tree. If a voxel edit is deferred, pay for committed cells and retry
/// the remaining cells on a later pulse before replanting the root.
pub(super) fn harvest(world: &mut World, at: IVec3, chest: IVec3, radius: i32, radius2: f32,
    changed: &mut Vec<IVec3>,
) {
    let Some((crop, _)) = table::by_seed(B::Sapling) else { return };
    if world.farming.plots.len() >= MAX_PLOTS || !resident(world, chest) {
        return;
    }
    let room = DIRTY_LIMIT.saturating_sub(world.adventure.dirty_voxels.len() + changed.len());
    let low = (at.x - radius, i32::MIN, i32::MIN);
    let high = (at.x + radius, i32::MAX, i32::MAX);
    let Some((&(x, y, z), cells)) = world.farming.orchard.trees.range(low..=high)
        .find(|&(&(x, y, z), cells)| {
            let root = IVec3::new(x, y, z);
            (root - at).as_vec3().length_squared() <= radius2
                && cells.len() <= room
                && known(world, root - IVec3::Y) == Some(BED)
                && cells.iter().all(|&(p, b)| resident(world, p) && world.get(p) == b)
        })
    else { return };
    let root = IVec3::new(x, y, z);
    let log = Item::Block(B::Log);
    let logs = cells.iter().filter(|&&(_, block)| block == B::Log).count() as u32;
    let cuts: Vec<_> = cells.iter().rev().filter(|&&(p, _)| p != root)
        .map(|&(p, _)| (p, B::Air)).collect();
    let rules = [policy::get(world, chest)];
    let mut slots = [world.block_data.chest(chest)];
    slots[0].resize(world.get(chest).chest_slots(), None);
    let stack_limit = world.inventory.stack_limit(log);
    let mut planned = ItemStack::new(log, logs);
    policy::deposit(&mut slots.clone(), &rules, &mut planned, stack_limit, Reach::Smart);
    if planned.count != 0 || !world.block_data.ensure_chest(chest) {
        return;
    }

    let mut cut = 0;
    world.set_many_committed(&cuts, |p, old, _| {
        changed.push(p);
        cut += u32::from(old == B::Log);
    });
    if world.farming.orchard.trees.get(&key(root)).is_some_and(|cells| cells.len() == 1)
        && let Ok(commit) = effects::replace(world, root, B::Log, B::Sapling)
    {
        commit.publish_voxel(world, changed);
        world.farming.plots.insert(key(root), Plot::new(crop, world.farming.clock));
        cut += 1;
    }
    if cut > 0 {
        let mut stack = ItemStack::new(log, cut);
        policy::deposit(&mut slots, &rules, &mut stack, stack_limit, Reach::Smart);
        debug_assert_eq!(stack.count, 0);
        let [slots] = slots;
        world.block_data.set_chest(chest, slots);
    }
}
