//! Small, versioned contact samples for thermoelectric generators whose
//! terrain is outside the resident world. The simulation source lane prepares
//! the data off-thread. Reading a contact never promotes its chunk.
use super::World;
use crate::{
    fast_hash::FastMap,
    simulation::{Budget, residency::Residency},
    world::{BlockId, ChunkData, WorldSampleConfig, chunk_coord_from_world_block},
};
use glam::IVec3;

const CONTACTS_PER_STEP: usize = 32;

#[derive(Default)]
pub(super) struct Contacts {
    identity: Option<(u64, WorldSampleConfig)>,
    samples: FastMap<IVec3, FastMap<IVec3, Sample>>,
    pending: Vec<IVec3>,
    cursor: usize,
    tick: u64,
}

struct Sample {
    block: BlockId,
    version: Option<u64>,
    used: u64,
}

fn version(world: &World, chunk: IVec3) -> Option<u64> {
    world.regions.view.records.get(&chunk).map(|record| record.version)
}

impl Contacts {
    pub(super) fn begin(&mut self, world: &World) {
        let identity = (world.regions.instance_id, world.sample_config());
        if self.identity.as_ref() != Some(&identity) {
            self.samples.clear();
            self.cursor = 0;
            self.identity = Some(identity);
        }
        self.tick = self.tick.wrapping_add(1);
        self.pending.clear();
    }

    pub(super) fn sample(&mut self, world: &World, p: IVec3) -> Option<BlockId> {
        let chunk = chunk_coord_from_world_block(p);
        if let Some(block) = world.resident_block(p) {
            self.remember(chunk, p, block, world.regions.terrain_version(chunk));
            return Some(block);
        }
        if let Some(entry) = self.samples.get_mut(&chunk).and_then(|cells| cells.get_mut(&p))
            .filter(|entry| entry.version == version(world, chunk))
        {
            entry.used = self.tick;
            return Some(entry.block);
        }
        self.pending.push(p);
        None
    }

    pub(super) fn end(&mut self) {
        // Keep the cache proportional to the currently enabled generators.
        self.samples.retain(|_, cells| {
            cells.retain(|_, entry| entry.used == self.tick);
            !cells.is_empty()
        });
    }

    pub(super) fn archive(&mut self, chunk: IVec3, version: u64, data: &ChunkData) {
        if let Some(cells) = self.samples.get_mut(&chunk) {
            // Terrain can change after the last factory tick, even in unrelated
            // cells of this chunk. Read the exact revision being evicted.
            for (&p, sample) in cells {
                sample.block = data.blocks[ChunkData::local_index(p.x, p.y, p.z)];
                sample.version = Some(version);
            }
        }
    }

    fn remember(&mut self, chunk: IVec3, p: IVec3, block: BlockId, version: Option<u64>) {
        self.samples.entry(chunk).or_default().insert(p, Sample { block, version, used: self.tick });
    }

    fn cached(&self, world: &World, chunk: IVec3, p: IVec3) -> Option<BlockId> {
        self.samples.get(&chunk)?.get(&p)
            .filter(|sample| sample.version == version(world, chunk)).map(|sample| sample.block)
    }

    pub(super) fn peek(&self, world: &World, p: IVec3) -> Option<BlockId> {
        world.resident_block(p).or_else(|| {
            if self.identity.as_ref() != Some(&(world.regions.instance_id, world.sample_config())) {
                return None;
            }
            self.cached(world, chunk_coord_from_world_block(p), p)
        })
    }

    fn service(&mut self, world: &World, sources: &mut Residency, budget: Budget) {
        if self.pending.is_empty()
            || self.identity.as_ref() != Some(&(world.regions.instance_id, world.sample_config()))
        {
            return;
        }
        for _ in 0..self.pending.len().min(CONTACTS_PER_STEP) {
            if self.pending.is_empty() || !budget.has_time() {
                break;
            }
            // Retry by rotation. An unavailable chunk cannot stall contacts
            // in a different region, even when several machines share a face.
            let index = self.cursor % self.pending.len();
            let p = self.pending[index];
            let chunk = chunk_coord_from_world_block(p);
            if world.resident_block(p).is_some() || self.cached(world, chunk, p).is_some() {
                self.pending.swap_remove(index);
                continue;
            }
            if let Some((block, _)) = sources.read(world, p) {
                self.remember(chunk, p, block, version(world, chunk));
                self.pending.swap_remove(index);
            } else {
                sources.request_passive(world, chunk);
                self.cursor = self.cursor.wrapping_add(1);
            }
        }
    }
}

pub(super) fn service(world: &mut World, sources: &mut Residency, budget: Budget) {
    if world.factory.thermal_contacts.pending.is_empty() || !budget.has_time() {
        return;
    }
    let mut contacts = std::mem::take(&mut world.factory.thermal_contacts);
    contacts.service(world, sources, budget);
    world.factory.thermal_contacts = contacts;
}
