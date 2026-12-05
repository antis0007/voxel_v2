//! Per-world handle that releases that world's process-wide plan caches on drop.
//! Plans are pure functions of (seed, cfg): purging only costs a rebuild.

use std::sync::{Arc, Mutex};

use crate::WorldSampleConfig;

/// Seed -> (live handles, released since last handle).
static LIVE: Mutex<Vec<(u32, u32, bool)>> = Mutex::new(Vec::new());

pub struct WorldContext {
    seed: u32,
    tracked: bool,
}

impl WorldContext {
    /// `tracked == false` makes the handle inert (drop is a no-op).
    pub fn new(cfg: &WorldSampleConfig, tracked: bool) -> Arc<Self> {
        if tracked {
            let mut live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
            match live.iter_mut().find(|e| e.0 == cfg.seed) {
                Some(e) => { e.1 += 1; e.2 = false; }
                None => {
                    // Bound the registry: forget the oldest released seeds past 64 entries.
                    while live.len() >= 64 {
                        match live.iter().position(|e| e.2) {
                            Some(i) => { live.remove(i); }
                            None => break,
                        }
                    }
                    live.push((cfg.seed, 1, false));
                }
            }
        }
        Arc::new(Self { seed: cfg.seed, tracked })
    }
}

impl Drop for WorldContext {
    fn drop(&mut self) {
        if !self.tracked { return; }
        let last = {
            let mut live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
            match live.iter_mut().find(|e| e.0 == self.seed) {
                Some(e) => { e.1 = e.1.saturating_sub(1); if e.1 == 0 { e.2 = true; true } else { false } }
                None => false,
            }
        };
        if last { release_world(self.seed); }
    }
}

/// True once every tracked handle for `seed` has dropped.
pub(crate) fn is_released(seed: u32) -> bool {
    LIVE.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|e| e.0 == seed && e.2)
}

/// Purge the plan caches for `seed`, in fixed order: planet, civilization, valley.
pub fn release_world(seed: u32) {
    crate::geo::purge_planets(seed);
    crate::civilization::purge(seed);
    crate::valley::purge(seed);
}
