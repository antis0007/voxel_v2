//! Whole bricks in and out, for a store that mirrors part of a larger world (the resident ring).
//! The caller owns the mirror: it imports the bricks of a chunk that changed outside, steps, and
//! reads back the bricks the tick touched. A child module so it sees the store's private fields.
use super::{BrickStore, NO_SLOT, PoolFull};
use crate::cell::{BRICK_CELLS, Cell};
use glam::IVec3;

impl BrickStore {
    /// Replace one brick with `cells` (cell-index order) and return whether any cell changed.
    /// Dirty masks are the caller's business: a first import must not wake anything, a changed
    /// one must. A brick that comes out all `EMPTY` is freed. On `PoolFull` nothing changed.
    pub fn import_brick(&mut self, chunk: IVec3, brick: u8, cells: &[Cell; BRICK_CELLS]) -> Result<bool, PoolFull> {
        let held = self.chunks.get(&chunk).map(|e| e.slots[brick as usize]).filter(|s| *s != NO_SLOT);
        if cells.iter().all(|c| *c == Cell::EMPTY) {
            let Some(slot) = held else { return Ok(false) };
            let changed = self.brick(slot).iter().any(|c| *c != Cell::EMPTY);
            let dirty = self.chunks.get(&chunk).map_or(0, |e| e.dirty) & !(1 << brick);
            self.set_dirty(chunk, dirty);
            let emptied = self.chunks.get_mut(&chunk).is_some_and(|entry| {
                entry.slots[brick as usize] = NO_SLOT;
                entry.stored() == 0
            });
            if emptied {
                self.chunks.remove(&chunk);
            }
            self.free.push(slot);
            return Ok(changed);
        }
        let slot = match held {
            Some(slot) => slot,
            None => self.ensure_brick(chunk, brick)?,
        };
        let stored = &mut self.pool[slot as usize * BRICK_CELLS..][..BRICK_CELLS];
        if stored == cells.as_slice() {
            return Ok(false);
        }
        stored.copy_from_slice(cells);
        Ok(true)
    }

    /// The brick's cells in cell-index order, or `None` when it is absent, which reads as all `EMPTY`.
    pub fn brick_cells(&self, chunk: IVec3, brick: u8) -> Option<&[Cell]> {
        match self.chunks.get(&chunk).map(|e| e.slots[brick as usize]) {
            Some(slot) if slot != NO_SLOT => Some(self.brick(slot)),
            _ => None,
        }
    }

    /// Chunks with a dirty brick, in no particular order, without building the dispatch list.
    pub fn awake_chunks(&self) -> &[IVec3] {
        &self.awake_chunks
    }

    /// The chunk's dirty mask, left as it is.
    pub fn dirty_mask(&self, chunk: IVec3) -> u64 {
        self.chunks.get(&chunk).map_or(0, |e| e.dirty)
    }
}
