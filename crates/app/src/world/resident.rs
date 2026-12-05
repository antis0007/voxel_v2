//! Resident edit allocations are accounted at mutation boundaries, not per frame.
use super::ChunkData;
use crate::fast_hash::FastMap;
use glam::IVec3;
use std::{
    ops::{Deref, DerefMut},
    sync::Arc,
};

fn bytes(c: &ChunkData) -> usize {
    c.blocks.len() * std::mem::size_of::<super::BlockId>()
        // Light can spread into this chunk without another block admission.
        + c.light.reserved_bytes()
        + c.torches.capacity() * (std::mem::size_of::<IVec3>() + 1) * 2
}
/// Heap bytes one resident edited chunk holds (same figure the edit total uses).
pub fn heap_bytes(c: &ChunkData) -> usize {
    bytes(c)
}
const SHARDS: usize = 64;
type Shard = FastMap<IVec3, Arc<ChunkData>>;
/// Edited-chunk map split into fixed shards; cloning copies shard handles and
/// a write copies only the touched shard when a snapshot still holds it.
pub type ShardList = Vec<Arc<Shard>>;
#[derive(Clone)]
pub struct ShardedChunks {
    shards: Arc<ShardList>,
}
impl Default for ShardedChunks {
    fn default() -> Self {
        Self { shards: Arc::new((0..SHARDS).map(|_| Arc::new(Shard::default())).collect()) }
    }
}
impl ShardedChunks {
    fn slot(c: &IVec3) -> usize {
        let h = (c.x as u32).wrapping_mul(73856093)
            ^ (c.y as u32).wrapping_mul(19349663)
            ^ (c.z as u32).wrapping_mul(83492791);
        (h >> 7) as usize % SHARDS
    }
    pub fn get(&self, c: &IVec3) -> Option<&Arc<ChunkData>> {
        self.shards[Self::slot(c)].get(c)
    }
    pub fn contains_key(&self, c: &IVec3) -> bool {
        self.shards[Self::slot(c)].contains_key(c)
    }
    pub fn len(&self) -> usize {
        self.shards.iter().map(|s| s.len()).sum()
    }
    pub fn is_empty(&self) -> bool {
        self.shards.iter().all(|s| s.is_empty())
    }
    pub fn iter(&self) -> impl Iterator<Item = (&IVec3, &Arc<ChunkData>)> {
        self.shards.iter().flat_map(|s| s.iter())
    }
    /// Read-only layout stats: (shards, non-empty shards, largest shard len, heap bytes of all edited chunks).
    pub fn layout_stats(&self) -> (usize, usize, usize, usize) {
        let non_empty = self.shards.iter().filter(|s| !s.is_empty()).count();
        let largest = self.shards.iter().map(|s| s.len()).max().unwrap_or(0);
        let heap = self.iter().map(|(_, c)| bytes(c)).sum();
        (self.shards.len(), non_empty, largest, heap)
    }
    /// Read-only snapshot sharing: (snapshot handles of the shard list, shards a snapshot still holds).
    /// A write copies exactly the shards counted in the second value, then that value drops.
    pub fn sharing_stats(&self) -> (usize, usize) {
        (Arc::strong_count(&self.shards), self.shards.iter().filter(|s| Arc::strong_count(s) > 1).count())
    }
    /// Read-only: edited chunks whose data Arc is also held by a snapshot (a write to them copies the chunk).
    pub fn shared_chunk_count(&self) -> usize {
        self.iter().filter(|(_, c)| Arc::strong_count(c) > 1).count()
    }
    pub fn keys(&self) -> impl Iterator<Item = &IVec3> {
        self.shards.iter().flat_map(|s| s.keys())
    }
    /// Identity of the shard list; changes on the first write after a clone.
    pub fn identity(&self) -> &Arc<ShardList> {
        &self.shards
    }
    pub fn ptr_eq(a: &Self, b: &Self) -> bool {
        Arc::ptr_eq(&a.shards, &b.shards)
    }
    fn shard_mut(&mut self, c: &IVec3) -> &mut Shard {
        let slot = Self::slot(c);
        Arc::make_mut(&mut Arc::make_mut(&mut self.shards)[slot])
    }
}
#[cfg(test)]
impl std::ops::Index<&IVec3> for ShardedChunks {
    type Output = Arc<ChunkData>;
    fn index(&self, c: &IVec3) -> &Self::Output {
        self.get(c).expect("edited chunk")
    }
}
#[cfg(test)]
impl ShardedChunks {
    pub fn clear(&mut self) {
        *self = Self::default();
    }
    /// Same contents in a fresh shard list (new identity).
    pub fn rebuilt(&self) -> Self {
        let mut out = Self::default();
        for (c, d) in self.iter() {
            out.insert(*c, d.clone());
        }
        out
    }
    pub fn values(&self) -> impl Iterator<Item = &Arc<ChunkData>> {
        self.iter().map(|(_, c)| c)
    }
    pub fn get_mut(&mut self, c: &IVec3) -> Option<&mut Arc<ChunkData>> {
        self.shard_mut(c).get_mut(c)
    }
    pub fn remove(&mut self, c: &IVec3) {
        self.shard_mut(c).remove(c);
    }
    pub fn insert(&mut self, c: IVec3, chunk: Arc<ChunkData>) {
        self.shard_mut(&c).insert(c, chunk);
    }
}
impl From<Shard> for ShardedChunks {
    fn from(map: Shard) -> Self {
        let mut out = Self::default();
        for (c, chunk) in map {
            out.shard_mut(&c).insert(c, chunk);
        }
        out
    }
}
#[derive(Default)]
pub struct ResidentEdits {
    chunks: ShardedChunks,
    bytes: usize,
}
impl Deref for ResidentEdits {
    type Target = ShardedChunks;
    fn deref(&self) -> &Self::Target {
        &self.chunks
    }
}
impl ResidentEdits {
    /// O(shards) shared handle; a later write copies only its own shard.
    pub fn shared(&self) -> ShardedChunks {
        self.chunks.clone()
    }
    pub fn allocation_bytes(&self) -> usize {
        self.bytes
    }
    pub fn insert(&mut self, c: IVec3, chunk: Arc<ChunkData>) {
        self.bytes += bytes(&chunk);
        if let Some(old) = self.chunks.shard_mut(&c).insert(c, chunk) {
            self.bytes -= bytes(&old);
        }
    }
    pub fn remove(&mut self, c: &IVec3) {
        if !self.chunks.contains_key(c) {
            return;
        }
        if let Some(old) = self.chunks.shard_mut(c).remove(c) {
            self.bytes -= bytes(&old);
        }
    }
    pub fn get_mut(&mut self, c: &IVec3) -> Option<Edit<'_>> {
        if !self.chunks.contains_key(c) {
            return None;
        }
        let chunk = self.chunks.shard_mut(c).get_mut(c)?;
        let previous = bytes(chunk);
        Some(Edit {
            chunk,
            total: &mut self.bytes,
            previous,
        })
    }
}
pub struct Edit<'a> {
    chunk: &'a mut Arc<ChunkData>,
    total: &'a mut usize,
    previous: usize,
}
impl Deref for Edit<'_> {
    type Target = Arc<ChunkData>;
    fn deref(&self) -> &Self::Target {
        self.chunk
    }
}
impl DerefMut for Edit<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.chunk
    }
}
impl Drop for Edit<'_> {
    fn drop(&mut self) {
        *self.total = *self.total - self.previous + bytes(self.chunk);
    }
}
