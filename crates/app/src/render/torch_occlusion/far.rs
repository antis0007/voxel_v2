//! Sparse, exact wall masks around stationary lights outside the camera window.
use super::{
    CHUNK_SIZE, EXTINGUISHED_CAPACITY, EXTINGUISHED_OFFSET, FastMap, ResidentChunk, coarsen,
    opaque_lut, stamp,
};
use crate::render::{ChunkCache, TorchLight};
use engine_core::fast_hash::FastSet;
use glam::{IVec3, Vec3};
use std::sync::{Arc, Weak};

const PAGES: usize = 512;
const TABLE: usize = 1024;
const TABLE_OFFSET: usize = EXTINGUISHED_OFFSET + 4 + EXTINGUISHED_CAPACITY * 12;
const DATA_OFFSET: usize = TABLE_OFFSET + TABLE * 16;
const SOLID: usize = CHUNK_SIZE.pow(3) as usize / 32;
const COARSE: usize = (CHUNK_SIZE / 4).pow(3) as usize / 32;
const WORDS: usize = SOLID + COARSE;
pub(super) const BUFFER_SIZE: usize = DATA_OFFSET + PAGES * WORDS * 4;

struct Page {
    slot: usize,
    source: Weak<ResidentChunk>,
    mesh_source: Weak<ResidentChunk>,
}

#[derive(Default)]
pub(super) struct Pages {
    ranges: Vec<(IVec3, IVec3)>,
    wanted: FastSet<IVec3>,
    priority: Vec<IVec3>,
    pages: FastMap<IVec3, Page>,
    scratch: Vec<(IVec3, IVec3)>,
}

impl Pages {
    pub(super) fn update(
        &mut self,
        queue: &wgpu::Queue,
        buffer: &wgpu::Buffer,
        cache: &ChunkCache,
        lights: &[TorchLight],
        near_min: IVec3,
        near_max: IVec3,
        scale: f32,
    ) {
        let chunk_size = IVec3::splat(CHUNK_SIZE);
        self.scratch.clear();
        for light in lights.iter().filter(|light| !light.moving) {
            let centre = light.position / scale;
            let radius = Vec3::splat(light.radius / scale + 1.0);
            let min = (centre - radius).floor().as_ivec3();
            let max = (centre + radius).ceil().as_ivec3();
            if min.cmpge(near_min).all() && max.cmplt(near_max).all() {
                continue;
            }
            self.scratch
                .push((min.div_euclid(chunk_size), max.div_euclid(chunk_size)));
        }
        self.scratch
            .sort_unstable_by_key(|&(min, max)| (min.to_array(), max.to_array()));
        self.scratch.dedup();
        // The light list often stays fixed for hundreds of frames. Only revisit
        // candidate regions when a light or the camera window changes them.
        if self.scratch != self.ranges {
            std::mem::swap(&mut self.ranges, &mut self.scratch);
            self.wanted.clear();
            let mut candidates = FastMap::<IVec3, f32>::default();
            for &(min, max) in &self.ranges {
                let centre = (min.as_vec3() + max.as_vec3()) * 0.5;
                for y in min.y..=max.y {
                    for z in min.z..=max.z {
                        for x in min.x..=max.x {
                            let coord = IVec3::new(x, y, z);
                            let distance = coord.as_vec3().distance_squared(centre);
                            candidates
                                .entry(coord)
                                .and_modify(|best| *best = best.min(distance))
                                .or_insert(distance);
                        }
                    }
                }
            }
            let mut ranked: Vec<_> = candidates.into_iter().collect();
            let compare = |a: &(IVec3, f32), b: &(IVec3, f32)| {
                a.1.total_cmp(&b.1)
                    .then_with(|| a.0.to_array().cmp(&b.0.to_array()))
            };
            if ranked.len() > PAGES {
                ranked.select_nth_unstable_by(PAGES, compare);
                ranked.truncate(PAGES);
            }
            ranked.sort_unstable_by(compare);
            self.priority.clear();
            self.priority
                .extend(ranked.into_iter().map(|(coord, _)| coord));
            self.wanted.extend(self.priority.iter().copied());
        }

        let count = self.pages.len();
        self.pages.retain(|coord, page| {
            self.wanted.contains(coord)
                && (cache.cpu_chunks.contains_key(coord)
                    || cache.retains_shadow_source(*coord, &page.source)
                    || cache.retains_shadow_source(*coord, &page.mesh_source))
        });
        let mut changed = self.pages.len() != count;
        let mut used = [false; PAGES];
        for page in self.pages.values() {
            used[page.slot] = true;
        }
        let mut free = used
            .iter()
            .enumerate()
            .filter_map(|(i, &used)| (!used).then_some(i));
        let mut uploads = 0;
        for &coord in &self.priority {
            let Some(source) = cache.cpu_chunks.get(&coord) else {
                continue;
            };
            let previous = self.pages.get(&coord);
            if previous.is_some_and(|page| page.source.as_ptr() == Arc::as_ptr(source)) {
                continue;
            }
            // Do not spend a frame stamping a whole window after a teleport.
            if uploads == 16 {
                break;
            }
            let Some(slot) = previous.map(|page| page.slot).or_else(|| free.next()) else {
                break;
            };
            changed |= previous.is_none();
            let mut packed = [0u32; WORDS];
            let (solid, coarse) = packed.split_at_mut(SOLID);
            let base = coord * CHUNK_SIZE;
            source.with_dense(|source| stamp(
                solid,
                CHUNK_SIZE,
                base,
                coord,
                source,
                opaque_lut(),
                base,
                base + chunk_size,
            ));
            coarsen(solid, CHUNK_SIZE, coarse);
            queue.write_buffer(
                buffer,
                (DATA_OFFSET + slot * WORDS * 4) as u64,
                bytemuck::cast_slice(&packed),
            );
            self.pages.insert(
                coord,
                Page {
                    slot,
                    source: Arc::downgrade(source),
                    mesh_source: cache.shadow_mesh_source(coord),
                },
            );
            uploads += 1;
        }
        if !changed {
            return;
        }
        let mut table = [[0i32; 4]; TABLE];
        for (&coord, page) in &self.pages {
            let [x, y, z] = coord.to_array().map(|v| v as u32);
            let hash = x.wrapping_mul(0x9e37_79b1)
                ^ y.wrapping_mul(0x85eb_ca77)
                ^ z.wrapping_mul(0xc2b2_ae3d);
            let mut bucket = (hash ^ (hash >> 16)) as usize & (TABLE - 1);
            while table[bucket][3] != 0 {
                bucket = (bucket + 1) & (TABLE - 1);
            }
            table[bucket] = [coord.x, coord.y, coord.z, page.slot as i32 + 1];
        }
        queue.write_buffer(buffer, TABLE_OFFSET as u64, bytemuck::cast_slice(&table));
    }
}
