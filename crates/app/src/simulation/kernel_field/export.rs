//! Kernel moves into the legacy world.
//!
//! The export is a comparison, not a log: each brick the step touched is read from the world
//! again and set beside the mirror. A powder the world has and the mirror lacks has left; one the
//! mirror has over empty space has arrived. Only those cells are written, an arrival only against
//! a departure of the same sim row, so the count of every block is what it was. Anything else
//! that differs is the world having changed under the mirror, and that brick is read again.
use super::super::residency::Residency;
use super::{Field, lens};
use crate::world::{BlockId as B, World};
use engine_sim::{BRICK_CELLS, Cell, brick_and_cell, split_voxel};
use glam::{IVec3, Vec3};

struct Departure {
    at: IVec3,
    block: B,
    /// Sim row of `block`. Several blocks can share one (Fallout runs as Ash).
    material: u8,
    /// False once the move was called off: the world keeps its block.
    kept: bool,
    /// An arrival carries this block on.
    taken: bool,
    /// Another powder takes this cell, so it is not cleared first.
    replaced: bool,
}

struct Arrival {
    at: IVec3,
    material: u8,
    /// Index of the departure in the same cell, when a powder was here.
    over: Option<usize>,
    /// The departure this arrival carries on, and its block; `None` once called off.
    from: Option<(usize, B)>,
}

/// Buffers of one export, kept between ticks.
#[derive(Default)]
pub(super) struct Plan {
    chunks: Vec<IVec3>,
    departures: Vec<Departure>,
    arrivals: Vec<Arrival>,
    /// Arrivals the world has no room for: a solid cell, or the player standing there.
    blocked: Vec<(IVec3, u8)>,
    edits: Vec<(IVec3, B)>,
    cells: Vec<IVec3>,
    /// Legacy water amounts the arrivals displaced, in worlds older than the environment model.
    wet: Vec<u8>,
}

fn overlaps(p: IVec3, body: (Vec3, Vec3)) -> bool {
    p.as_vec3().cmplt(body.1).all() && (p.as_vec3() + Vec3::ONE).cmpgt(body.0).all()
}

impl Field {
    fn mark_stale_at(&mut self, p: IVec3) {
        let (chunk, local) = split_voxel(p);
        self.mark_stale(chunk, brick_and_cell(local).0);
        self.stats.cancelled += 1;
    }

    /// Write what the kernel moved since the last export. False when a chunk's source was not
    /// ready or could not be made resident: nothing was written and the bricks stay queued.
    pub(super) fn export(&mut self, world: &mut World, sources: &mut Residency, body: (Vec3, Vec3)) -> bool {
        let mut plan = std::mem::take(&mut self.plan);
        plan.departures.clear();
        plan.arrivals.clear();
        plan.blocked.clear();
        let done = self.compare(&mut plan, world, sources, body) && self.write(&mut plan, world, sources);
        if done {
            self.unexported.clear();
        }
        self.plan = plan;
        done
    }

    /// Fill `plan` with the departures and arrivals of every queued brick.
    fn compare(&mut self, plan: &mut Plan, world: &World, sources: &mut Residency, body: (Vec3, Vec3)) -> bool {
        plan.chunks.clear();
        plan.chunks.extend(self.unexported.keys().copied());
        plan.chunks.sort_unstable_by_key(|c| (c.z, c.y, c.x));
        for &chunk in &plan.chunks {
            let live = self.interior(chunk);
            // A brick waiting to be read again is not the kernel's to speak for: the world wins.
            let mut mask = self.unexported.get(&chunk).copied().unwrap_or(0)
                & self.mirrored.get(&chunk).copied().unwrap_or(0)
                & !self.stale.get(&chunk).copied().unwrap_or(0);
            while mask != 0 {
                let brick = mask.trailing_zeros() as u8;
                mask &= mask - 1;
                let mut want = [Cell::EMPTY; BRICK_CELLS];
                if !lens::read_brick(world, sources, chunk, brick, live, &mut want) {
                    return false;
                }
                let have = self.store.brick_cells(chunk, brick);
                let data = sources.chunk_data(world, chunk);
                let mut stale = false;
                for (i, &seen) in want.iter().enumerate() {
                    let cell = have.map_or(Cell::EMPTY, |cells| cells[i]);
                    if cell == seen {
                        continue;
                    }
                    let Some(data) = data else {
                        stale = true;
                        continue;
                    };
                    let at = lens::cell_at(chunk, brick, i);
                    let leaving = lens::is_powder(seen);
                    let over = leaving.then(|| {
                        plan.departures.push(Departure {
                            at,
                            block: data.blocks[lens::block_index(brick, i)],
                            material: seen.material,
                            kept: true,
                            taken: false,
                            replaced: false,
                        });
                        plan.departures.len() - 1
                    });
                    if !lens::is_powder(cell) {
                        // Wall against empty space: an edit the mirror has not seen.
                        stale |= !leaving;
                    } else if leaving || (seen == Cell::EMPTY && !overlaps(at, body)) {
                        plan.arrivals.push(Arrival { at, material: cell.material, over, from: None });
                    } else {
                        plan.blocked.push((at, cell.material));
                        stale = true;
                    }
                }
                if stale {
                    self.mark_stale(chunk, brick);
                    self.stats.cancelled += 1;
                }
            }
        }
        true
    }

    /// Pair arrivals with departures, write the pairs, check them, and put back what failed.
    fn write(&mut self, plan: &mut Plan, world: &mut World, sources: &mut Residency) -> bool {
        // A blocked powder stays where the world has it: call off the nearest departure of its row.
        for &(at, material) in &plan.blocked {
            let nearest = plan
                .departures
                .iter()
                .enumerate()
                .filter(|(_, d)| d.kept && d.material == material)
                .min_by_key(|(_, d)| (d.at - at).abs().element_sum())
                .map(|(i, _)| i);
            if let Some(i) = nearest {
                plan.departures[i].kept = false;
                self.mark_stale_at(plan.departures[i].at);
            }
        }
        // Each arrival carries on the next free departure of its row, which also names its block.
        let mut next = [0usize; 256];
        for arrival in &mut plan.arrivals {
            let row = &mut next[arrival.material as usize];
            while plan.departures.get(*row).is_some_and(|d| !d.kept || d.taken || d.material != arrival.material) {
                *row += 1;
            }
            if let Some(d) = plan.departures.get_mut(*row) {
                d.taken = true;
                arrival.from = Some((*row, d.block));
            }
        }
        // An arrival may only replace a powder that is itself leaving. Calling one off frees its
        // departure, which can strand another arrival, so repeat until nothing changes.
        loop {
            let mut changed = false;
            for arrival in &mut plan.arrivals {
                let Some((from, _)) = arrival.from else { continue };
                let stays = |i: usize| !plan.departures[i].kept || !plan.departures[i].taken;
                if arrival.over.is_some_and(stays) || !plan.departures[from].kept {
                    arrival.from = None;
                    plan.departures[from].taken = false;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        for i in 0..plan.arrivals.len() {
            match (plan.arrivals[i].from, plan.arrivals[i].over) {
                (Some(_), Some(over)) => plan.departures[over].replaced = true,
                (Some(_), None) => {}
                // The mirror holds a powder the world never had there.
                (None, _) => self.mark_stale_at(plan.arrivals[i].at),
            }
        }
        for i in 0..plan.departures.len() {
            // A powder the mirror lost without it turning up anywhere stays in the world.
            if plan.departures[i].kept && !plan.departures[i].taken {
                plan.departures[i].kept = false;
                self.mark_stale_at(plan.departures[i].at);
            }
        }
        // Cleared cells first, so displaced water has somewhere to go, then the arrivals.
        plan.edits.clear();
        plan.edits.extend(plan.departures.iter().filter(|d| d.kept && !d.replaced).map(|d| (d.at, B::Air)));
        let cleared = plan.edits.len();
        plan.edits.extend(plan.arrivals.iter().filter_map(|a| a.from.map(|(_, block)| (a.at, block))));
        if plan.edits.is_empty() {
            return true;
        }
        plan.cells.clear();
        plan.cells.extend(plan.edits.iter().map(|&(at, _)| at));
        if !sources.prepare(world, &plan.cells) {
            return false;
        }
        // Worlds older than the environment model keep water as eighths per cell, and the legacy
        // rule moved the water a grain displaced into the cell the grain left.
        plan.wet.clear();
        if !crate::world::environment::State::enabled(world.generator_version) {
            for &(at, _) in &plan.edits[cleared..] {
                if world.get(at) == B::Water {
                    plan.wet.push(world.water_volume(at));
                }
            }
        }
        world.set_many(&plan.edits);
        self.stats.moved += (plan.edits.len() - cleared) as u64;
        self.settle(plan, world, cleared);
        for (&(at, _), &volume) in plan.edits[..cleared].iter().zip(&plan.wet) {
            if world.get(at) == B::Air {
                world.set_water_volume(at, volume);
            }
        }
        true
    }

    /// `set_many` skips a cell it may not write (a seal, a machine, a full admission queue).
    /// Count what did not land and put it back, so no block is made or lost; then every brick
    /// of this export is read again.
    fn settle(&mut self, plan: &mut Plan, world: &mut World, cleared: usize) {
        let (clears, lands) = plan.edits.split_at(cleared);
        let stuck: Vec<usize> = (0..clears.len()).filter(|&i| !lens::passable(world.get(clears[i].0))).collect();
        let missing: Vec<usize> = (0..lands.len()).filter(|&i| world.get(lands[i].0) != lands[i].1).collect();
        if stuck.is_empty() && missing.is_empty() {
            return;
        }
        let lost_before = self.stats.lost;
        // The block each clear held, in clear order.
        let held: Vec<B> = plan.departures.iter().filter(|d| d.kept && !d.replaced).map(|d| d.block).collect();
        let mut spare: Vec<B> = stuck.iter().map(|&i| held[i]).collect();
        let mut free: Vec<usize> = (0..clears.len()).filter(|i| !stuck.contains(i)).collect();
        for &i in &missing {
            let block = lands[i].1;
            // A grain that neither left nor landed is simply still where it was.
            if let Some(k) = spare.iter().position(|&b| b == block) {
                spare.swap_remove(k);
                continue;
            }
            // Otherwise it left and did not land: back into a cell this export cleared.
            let home = free.iter().position(|&k| held[k] == block && {
                world.set(clears[k].0, block);
                world.get(clears[k].0) == block
            });
            match home {
                Some(k) => {
                    free.swap_remove(k);
                }
                None => self.stats.lost += 1,
            }
        }
        // A grain that landed while its old cell would not clear exists twice: take one back.
        for block in spare {
            let twin = (0..lands.len()).find(|i| !missing.contains(i) && lands[*i].1 == block && world.get(lands[*i].0) == block);
            match twin {
                Some(i) => world.set(lands[i].0, B::Air),
                None => self.stats.lost += 1,
            }
        }
        if self.stats.lost != lost_before {
            eprintln!("[kernel-powders] export could not restore {} cells", self.stats.lost - lost_before);
        }
        self.stats.cancelled += (stuck.len() + missing.len()) as u64;
        for (&chunk, &mask) in &self.unexported {
            *self.stale.entry(chunk).or_insert(0) |= mask;
        }
    }
}
