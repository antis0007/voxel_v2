//! LOD admission preserves both visible endpoints within the bounded cache.
use super::{ChunkCache, ChunkKey, lod_cache};
use std::time::Instant;

impl ChunkCache {
    pub(super) fn lod_change_waits(&self, incoming: ChunkKey) -> bool {
        let Some(previous) = self.gpu_meshes.get(&incoming.coord) else { return false; };
        if previous.lod == incoming.lod || previous.lod_invariant
            || self.dirty_meshes.contains(&incoming.coord) {
            return false;
        }
        // An individually oversized endpoint cannot ever fit this cache.
        // Keep the existing direct-replacement path instead of deadlocking
        // player movement; no memory limit is relaxed to force a crossfade.
        if previous.bytes > lod_cache::cache_limit_bytes() { return false; }
        let now = Instant::now();
        if let Some((lod, started, _)) = previous.outgoing_lod
            && super::super::lod_transition_phase(started, now).is_some()
            && self.lod_meshes.get(ChunkKey { coord: incoming.coord, lod }).is_some()
            && lod != incoming.lod {
            // Two endpoints can reverse continuously. A third one must wait
            // or it would abruptly replace one half of the visible pattern.
            return true;
        }
        !self.lod_meshes.transition_fits(
            ChunkKey { coord: incoming.coord, lod: previous.lod }, previous.bytes, incoming, now,
        )
    }
}
