//! Completed inactive GPU LODs are reusable until their source/halo changes.
//! Both bytes and entries are capped, including zero-triangle chunk entries.
use super::{ChunkGpuMesh, ChunkKey};
use glam::IVec3;
use std::{collections::HashMap, time::Instant};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// Default coarse mesh cache limit; the live limit starts here.
pub(super) const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_ENTRIES: usize = 512;
static LIMIT_BYTES: AtomicUsize = AtomicUsize::new(MAX_BYTES);
static HITS: AtomicU64 = AtomicU64::new(0);
static MISSES: AtomicU64 = AtomicU64::new(0);
static EVICTIONS: AtomicU64 = AtomicU64::new(0);
/// 0 = not yet read; first access reads `VOXEL_LOD_CACHE_ENTRIES` once.
static LIMIT_ENTRIES: AtomicUsize = AtomicUsize::new(0);
static EVICT_COUNT: AtomicU64 = AtomicU64::new(0);
static EVICT_BYTES: AtomicU64 = AtomicU64::new(0);
const MIN_ENTRIES: usize = 256;
const MAX_ENTRY_LIMIT: usize = 8192;

/// Live coarse mesh cache entry limit (defaults to 512; env override read once).
pub fn cache_entry_limit() -> usize {
    let value = LIMIT_ENTRIES.load(Ordering::Relaxed);
    if value != 0 { return value; }
    let initial = std::env::var("VOXEL_LOD_CACHE_ENTRIES").ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .map_or(MAX_ENTRIES, |v| v.clamp(MIN_ENTRIES, MAX_ENTRY_LIMIT));
    match LIMIT_ENTRIES.compare_exchange(0, initial, Ordering::Relaxed, Ordering::Relaxed) {
        Ok(_) => initial,
        Err(current) => current,
    }
}
/// Sets the live entry limit, clamped to 256..=8192.
pub fn set_cache_entry_limit(value: usize) {
    LIMIT_ENTRIES.store(value.clamp(MIN_ENTRIES, MAX_ENTRY_LIMIT), Ordering::Relaxed);
}
/// Evictions split by cause: (entry-count caused, byte caused).
pub fn lod_cache_evictions_by_cause() -> (u64, u64) {
    (EVICT_COUNT.load(Ordering::Relaxed), EVICT_BYTES.load(Ordering::Relaxed))
}

/// Live coarse mesh cache byte limit (defaults to `MAX_BYTES`).
pub fn cache_limit_bytes() -> usize {
    LIMIT_BYTES.load(Ordering::Relaxed)
}
pub fn lod_cache_mib() -> usize {
    cache_limit_bytes() / (1024 * 1024)
}
/// Sets the live limit, clamped to 16..=512 MiB.
pub fn set_cache_limit_mib(value: usize) {
    LIMIT_BYTES.store(value.clamp(16, 512) * 1024 * 1024, Ordering::Relaxed);
}
/// Session counters: (hits, misses, evictions).
pub fn lod_cache_counters() -> (u64, u64, u64) {
    (HITS.load(Ordering::Relaxed), MISSES.load(Ordering::Relaxed), EVICTIONS.load(Ordering::Relaxed))
}
/// Zeroes the session counters so an out-and-back run at one limit starts clean.
pub fn reset_lod_cache_counters() {
    for counter in [&HITS, &MISSES, &EVICTIONS, &EVICT_COUNT, &EVICT_BYTES] { counter.store(0, Ordering::Relaxed); }
    if let Ok(mut start) = WINDOW_START.lock() { *start = Some(Instant::now()); }
}
/// Start of the current counter window (process start until the first reset).
static WINDOW_START: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
/// Seconds since the counter window started; the first call opens the window.
pub fn lod_cache_window_secs() -> f64 {
    let Ok(mut start) = WINDOW_START.lock() else { return 0.0; };
    start.get_or_insert_with(Instant::now).elapsed().as_secs_f64()
}
/// Evictions per minute over the counter window, split (total, by count, by bytes).
pub fn lod_cache_evictions_per_min() -> (f64, f64, f64) {
    let minutes = lod_cache_window_secs() / 60.0;
    if minutes <= 0.0 { return (0.0, 0.0, 0.0); }
    let (by_count, by_bytes) = lod_cache_evictions_by_cause();
    let total = EVICTIONS.load(Ordering::Relaxed);
    (total as f64 / minutes, by_count as f64 / minutes, by_bytes as f64 / minutes)
}
/// Hits over lookups, or 0 before any lookup.
pub fn lod_cache_hit_rate() -> f64 {
    let (hits, misses, _) = lod_cache_counters();
    let total = hits + misses;
    if total == 0 { 0.0 } else { hits as f64 / total as f64 }
}
fn count(hit: bool) {
    (if hit { &HITS } else { &MISSES }).fetch_add(1, Ordering::Relaxed);
}

#[derive(Default)]
pub(super) struct LodMeshCache {
    entries: HashMap<ChunkKey, (u64, Option<Instant>, ChunkGpuMesh)>,
    bytes: usize,
    clock: u64,
}

impl LodMeshCache {
    fn trim(&mut self, limit: usize, entries: usize, protect_fades: bool) {
        if self.bytes <= limit && self.entries.len() <= entries { return; }
        let now = Instant::now();
        // Usually one replacement is enough. Keep that path allocation-free
        // and linear; reserve sorting for an actual batch of evictions.
        let first = self.entries.iter().filter_map(|(&key, (used, end, _))| {
            let fading = end.is_some_and(|end| end > now);
            (!protect_fades || !fading).then_some(((fading, *used), key))
        }).min_by_key(|&(rank, _)| rank);
        let Some((_, key)) = first else { return; };
        self.evict_for(key, entries);
        if self.bytes <= limit && self.entries.len() <= entries { return; }
        // Sort once per eviction batch. Repeated minimum scans made a large
        // budget reduction quadratic on the frame thread.
        let mut victims: Vec<_> = self.entries.iter().filter_map(|(&key, (used, end, _))| {
            let fading = end.is_some_and(|end| end > now);
            (!protect_fades || !fading).then_some(((fading, *used), key))
        }).collect();
        victims.sort_unstable_by_key(|&(rank, _)| rank);
        for (_, key) in victims {
            if self.bytes <= limit && self.entries.len() <= entries { break; }
            self.evict_for(key, entries);
        }
    }

    /// Hard device-memory limit; only this path may interrupt a live fade.
    pub fn trim_to(&mut self, limit: usize) {
        self.trim(limit, cache_entry_limit(), false);
    }

    /// Evicts one entry, attributing it to the entry cap when over count.
    fn evict_for(&mut self, key: ChunkKey, entries: usize) {
        let by_count = self.entries.len() > entries;
        if self.evict(key).is_some() {
            (if by_count { &EVICT_COUNT } else { &EVICT_BYTES }).fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Normal streaming pressure must not remove geometry still being drawn.
    pub fn trim_inactive_to(&mut self, limit: usize) {
        self.trim(limit, cache_entry_limit(), true);
    }

    pub fn fading_bytes(&self) -> usize {
        let now = Instant::now();
        self.entries.values().filter(|(_, end, _)| end.is_some_and(|end| end > now))
            .map(|(_, _, mesh)| mesh.bytes).sum()
    }

    pub fn transition_fits(&self, previous: ChunkKey, bytes: usize, incoming: ChunkKey, now: Instant) -> bool {
        let mut held_bytes = bytes;
        let mut held_entries = 1;
        for (&key, (_, end, mesh)) in &self.entries {
            if key != previous && key != incoming && end.is_some_and(|end| end > now) {
                held_bytes += mesh.bytes;
                held_entries += 1;
            }
        }
        held_bytes <= cache_limit_bytes() && held_entries <= cache_entry_limit()
    }
    pub fn bytes(&self) -> usize {
        self.bytes
    }
    pub fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }

    pub fn get(&self, key: ChunkKey) -> Option<&ChunkGpuMesh> {
        let mesh = self.entries.get(&key).map(|(_, _, mesh)| mesh);
        count(mesh.is_some());
        mesh
    }

    pub(super) fn keys(&self) -> impl Iterator<Item = ChunkKey> + '_ {
        self.entries.keys().copied()
    }

    pub fn take(&mut self, key: ChunkKey) -> Option<ChunkGpuMesh> {
        let mesh = self.remove(key);
        count(mesh.is_some());
        mesh
    }

    fn remove(&mut self, key: ChunkKey) -> Option<ChunkGpuMesh> {
        let (_, _, mesh) = self.entries.remove(&key)?;
        self.bytes -= mesh.bytes;
        Some(mesh)
    }

    fn evict(&mut self, key: ChunkKey) -> Option<ChunkGpuMesh> {
        let mesh = self.remove(key);
        if mesh.is_some() { EVICTIONS.fetch_add(1, Ordering::Relaxed); }
        mesh
    }

    pub fn remember(&mut self, coord: IVec3, mesh: ChunkGpuMesh, fade_until: Option<Instant>) {
        let key = ChunkKey {
            coord,
            lod: mesh.lod,
        };
        drop(self.remove(key));
        let limit = cache_limit_bytes();
        if mesh.bytes > limit {
            return;
        }
        let max_entries = cache_entry_limit();
        self.trim(limit - mesh.bytes, max_entries - 1, true);
        // An optional reusable mesh cannot steal another column's live fade.
        // Transition callers check admission before replacing their old mesh.
        if self.entries.len() >= max_entries || self.bytes + mesh.bytes > limit { return; }
        self.clock = self.clock.wrapping_add(1);
        self.bytes += mesh.bytes;
        self.entries.insert(key, (self.clock, fade_until, mesh));
    }

    pub fn retain(&mut self, keep: impl Fn(IVec3) -> bool) {
        self.entries.retain(|key, (_, _, mesh)| {
            if keep(key.coord) {
                true
            } else {
                self.bytes -= mesh.bytes;
                false
            }
        });
    }
}
