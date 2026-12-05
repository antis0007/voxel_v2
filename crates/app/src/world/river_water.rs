//! One-time initial stock for newly generated river cells; saved stocks win.
use super::*;
impl World {
    /// Call only for an existing water voxel. Empty or edited solid cells
    /// are never refilled by the steady river presentation.
    pub(crate) fn is_steady_surface_water(&self, p: IVec3) -> bool {
        let cfg = self.sample_config();
        p.y > cfg.water_level()
            && engine_worldgen::steady_water_column(&cfg, p.x, p.z)
                .is_some_and(|(bed, head)| p.y > bed && (p.y as f32) < head)
    }

    /// True when generation itself left `p` open (air). A generated river
    /// may only feed cells a player opened: air that was always beside a
    /// river that stands above its bank must not drain it without end.
    pub(crate) fn generated_air(&self, p: IVec3) -> bool {
        // Fast path: a resident cell outside its chunk's edit bounds is still
        // exactly what generation produced, so no worldgen sample is needed.
        // Loaded saves carry full-chunk bounds and take the sampled path.
        if let Some(chunk) = self.chunks.get(&chunk_coord_from_world_block(p)) {
            let local = p.rem_euclid(IVec3::splat(CHUNK_SIZE));
            let untouched = chunk.modified_bounds.is_none_or(|(lo, hi)|
                local.cmplt(lo).any() || local.cmpge(hi).any());
            if untouched {
                return chunk.blocks[ChunkData::local_index(p.x, p.y, p.z)] == BlockId::Air;
            }
        }
        self.sample_cache.borrow_mut().get(self.sample_config(), p) == BlockId::Air
    }

    pub(crate) fn generated_river_amounts(&self, c: IVec3, data: &ChunkData) -> Vec<(IVec3,u64)> {
        if self.generator_version < 79 || data.modified_bounds.is_some()
            || self.regions.view.records.contains_key(&c) { return Vec::new(); }
        let cfg = self.sample_config();
        let base = c * CHUNK_SIZE;
        data.blocks.iter().enumerate().filter_map(|(i, &b)| {
            if b != BlockId::Water { return None; }
            let p = base + IVec3::new((i % 32) as i32, (i / 1024) as i32, ((i / 32) % 32) as i32);
            engine_worldgen::river_water_amount(&cfg,p).map(|v|(p,v))
        }).collect()
    }
    pub(crate) fn install_river_amounts(&mut self, amounts: &[(IVec3,u64)]) {
        debug_assert!(self.environment.can_encode(amounts));
        let quantum = self.environment.quantum();
        for &(p,v) in amounts {
            let coarse = v.div_ceil(quantum) as u8;
            if coarse < 8 { self.water_levels.insert(p,coarse); }
            self.environment.encode_water(p,v);
            if !self.is_steady_surface_water(p) {
                self.activity.wake(p);
            }
        }
    }
}
