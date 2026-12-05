//! Fixed-size cache for procedural collision and picking queries. Edited chunks
//! are read first by World and never enter this cache.
use super::{BlockId, WorldSampleConfig};
use engine_worldgen::{ColumnSample, sample_block_in_column, sample_column};
use glam::{IVec2, IVec3};

const CAPACITY: usize = 16_384;
const COLUMN_CAPACITY: usize = 2048;

pub(super) struct SampleCache {
    config: Option<WorldSampleConfig>,
    entries: Box<[Option<(IVec3, BlockId)>]>,
    columns: Box<[Option<(IVec2, ColumnSample)>]>,
}

impl Default for SampleCache {
    fn default() -> Self {
        Self {
            config: None,
            entries: vec![None; CAPACITY].into_boxed_slice(),
            columns: vec![None; COLUMN_CAPACITY].into_boxed_slice(),
        }
    }
}

impl SampleCache {
    pub fn get(&mut self, config: WorldSampleConfig, position: IVec3) -> BlockId {
        self.set_config(config);
        let slot = Self::block_slot(position);
        if let Some((cached, block)) = self.entries[slot] && cached == position {
            return block;
        }
        if position.y < config.min_world_y() || position.y >= config.max_world_y() {
            return BlockId::Air;
        }
        let key = IVec2::new(position.x, position.z);
        let hash = (key.x as u32).wrapping_mul(0x8da6b343)
            ^ (key.y as u32).wrapping_mul(0xcb1ab31f);
        let column_slot = (hash ^ (hash >> 16)) as usize & (COLUMN_CAPACITY - 1);
        let column = match self.columns[column_slot] {
            Some((cached, column)) if cached == key => column,
            _ => {
                let column = sample_column(&config, key.x, key.y);
                self.columns[column_slot] = Some((key, column));
                column
            }
        };
        let block = sample_block_in_column(&config, position, column);
        self.entries[slot] = Some((position, block));
        block
    }

    pub fn get_or_sample(
        &mut self,
        config: WorldSampleConfig,
        position: IVec3,
        sample: impl FnOnce() -> BlockId,
    ) -> BlockId {
        self.set_config(config);
        let slot = Self::block_slot(position);
        if let Some((cached, block)) = self.entries[slot]
            && cached == position {
                return block;
            }
        let block = sample();
        self.entries[slot] = Some((position, block));
        block
    }

    fn set_config(&mut self, config: WorldSampleConfig) {
        if self.config != Some(config) {
            self.entries.fill(None);
            self.columns.fill(None);
            self.config = Some(config);
        }
    }

    fn block_slot(position: IVec3) -> usize {
        let hash = (position.x as u32).wrapping_mul(0x8da6b343)
            ^ (position.y as u32).wrapping_mul(0xd8163841)
            ^ (position.z as u32).wrapping_mul(0xcb1ab31f);
        (hash ^ (hash >> 16)) as usize & (CAPACITY - 1)
    }
}
