//! Background thread that loads or bakes requested globe tiles.

use super::bake::{BakeCursor, TileData, bake_tile};
use super::cache::TileCache;
use super::tile::TileId;
use engine_core::Budget;
use engine_voxel::WorldSampleConfig;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::Duration;

/// Partial bakes kept for resumption; evict one least-complete tile at the cap.
const MAX_PARTIAL: usize = 32;
/// A real tile needs about 200 turns; a bake past this is stuck and would starve the queue.
const MAX_TURNS: u32 = 4_096;

pub struct Worker {
    requests: Sender<Vec<TileId>>,
    results: Receiver<TileData>,
    pending: RefCell<VecDeque<TileData>>,
    alive: Arc<AtomicBool>,
    bake_nanos: Arc<AtomicU64>,
    /// Set when turns run on the shared job pool instead of a thread.
    pooled: Option<Arc<Pooled>>,
}

pub(crate) fn tile_bytes(t: &TileData) -> usize {
    t.height_m.len() * 2 + t.material.len() + t.water.len() + t.climate.len() * 4 + t.normals.len() * 2
}

impl Worker {
    /// Spawns a worker that bakes with `bake_tile`, one budgeted turn per call.
    pub fn spawn(cfg: WorldSampleConfig, cache: TileCache, budget_per_turn: Duration) -> Worker {
        let mut partial: HashMap<TileId, (TileData, BakeCursor)> = HashMap::new();
        let bake_nanos = Arc::new(AtomicU64::new(0));
        let counter = bake_nanos.clone();
        let bake = move |cfg: &WorldSampleConfig, id: TileId| {
            if !partial.contains_key(&id) && partial.len() >= MAX_PARTIAL {
                // Camera turns must not throw away every nearly finished tile.
                if let Some(victim) = partial.iter().min_by_key(|(key, (_, cursor))| (cursor.next_sample, **key)).map(|(key, _)| *key) {
                    partial.remove(&victim);
                }
            }
            let (data, cursor) =
                partial.entry(id).or_insert_with(|| (TileData::empty(id), BakeCursor::default()));
            // Wall time on the worker thread only; it feeds the bake_ms stat, never a decision.
            let start = std::time::Instant::now();
            let done = bake_tile(cfg, id, data, cursor, Budget::wall(budget_per_turn));
            counter.fetch_add(start.elapsed().as_nanos() as u64, Ordering::Relaxed);
            if done { partial.remove(&id).map(|(d, _)| d) } else { None }
        };
        let mut worker = Worker::spawn_with(cfg, bake, cache);
        worker.bake_nanos = bake_nanos;
        worker
    }

    /// Returns and clears the bake wall time accumulated since the last call.
    pub fn take_bake_nanos(&self) -> u64 {
        self.bake_nanos.swap(0, Ordering::Relaxed)
    }

    /// Spawns a worker around `bake`, which returns `None` until a tile completes.
    pub fn spawn_with(
        cfg: WorldSampleConfig,
        bake: impl FnMut(&WorldSampleConfig, TileId) -> Option<TileData> + Send + 'static,
        cache: TileCache,
    ) -> Worker {
        let (requests, request_rx) = channel::<Vec<TileId>>();
        let (result_tx, results) = channel();
        let alive = Arc::new(AtomicBool::new(true));
        let flag = alive.clone();
        let mut turns = Turns {
            cfg,
            bake: Box::new(bake),
            cache,
            requests: request_rx,
            results: result_tx,
            queue: VecDeque::new(),
            current: None,
        };
        let bake_nanos = Arc::new(AtomicU64::new(0));
        if crate::job_pool::enabled() {
            // On the shared pool no thread starts here: each bake turn runs as
            // a far-terrain job and borrows whatever worker is idle.
            let pooled = Arc::new(Pooled {
                turns: Mutex::new(turns),
                scheduled: AtomicBool::new(false),
                work: AtomicBool::new(false),
                alive: flag,
            });
            return Worker { requests, results, pending: RefCell::new(VecDeque::new()), alive, bake_nanos, pooled: Some(pooled) };
        }
        let spawned = std::thread::Builder::new().name("globe-bake".into()).spawn(move || {
            // A panicking bake must not take the game down; the globe just stops refining.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&mut turns)));
            flag.store(false, Ordering::Release);
        });
        if spawned.is_err() {
            alive.store(false, Ordering::Release);
        }
        Worker { requests, results, pending: RefCell::new(VecDeque::new()), alive, bake_nanos, pooled: None }
    }

    /// Replaces the queue with `ids`, deduplicated in the caller's nearest-first order.
    pub fn request(&self, ids: &[TileId]) {
        let mut seen = HashSet::new();
        let queue: Vec<TileId> = ids.iter().copied().filter(|t| seen.insert(*t)).collect();
        let _ = self.requests.send(queue);
        if let Some(pooled) = &self.pooled {
            pooled.work.store(true, Ordering::Release);
            pooled.kick();
        }
    }

    /// Returns finished tiles up to `max_bytes`, at least one if any are ready.
    pub fn drain(&self, max_bytes: usize) -> Vec<TileData> {
        if let Some(pooled) = &self.pooled {
            // Retries a turn the pool had no room for. Does nothing when idle.
            pooled.kick();
        }
        let mut pending = self.pending.borrow_mut();
        while let Ok(t) = self.results.try_recv() {
            pending.push_back(t);
        }
        let mut out = Vec::new();
        let mut bytes = 0;
        while let Some(t) = pending.front() {
            let size = tile_bytes(t);
            // Always pass one tile so a cap below a tile's size cannot stall delivery.
            if !out.is_empty() && bytes + size > max_bytes {
                break;
            }
            bytes += size;
            out.extend(pending.pop_front());
        }
        out
    }

    pub fn alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }
}

/// Everything the bake loop owns. One thread at a time steps it.
struct Turns {
    cfg: WorldSampleConfig,
    bake: Box<dyn FnMut(&WorldSampleConfig, TileId) -> Option<TileData> + Send>,
    cache: TileCache,
    requests: Receiver<Vec<TileId>>,
    results: Sender<TileData>,
    queue: VecDeque<TileId>,
    /// Front tile already known to miss the cache, with its turn count.
    current: Option<(TileId, u32)>,
}

enum Step {
    /// Did one turn; call again.
    More,
    /// Queue is empty; nothing to do until the next request.
    Idle,
    /// The owner is gone.
    Closed,
}

impl Turns {
    /// One turn of the bake loop. Never blocks.
    fn step(&mut self) -> Step {
        // Newest selection wins; checking between turns lets it preempt a half-baked tile.
        loop {
            match self.requests.try_recv() {
                Ok(q) => self.queue = q.into(),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Step::Closed,
            }
        }
        let Some(&id) = self.queue.front() else { return Step::Idle };
        let turns = match self.current {
            Some((cur, turns)) if cur == id => turns,
            _ => {
                if let Some(data) = self.cache.load(id) {
                    self.queue.pop_front();
                    return if self.results.send(data).is_err() { Step::Closed } else { Step::More };
                }
                0
            }
        };
        if turns >= MAX_TURNS {
            eprintln!("[globe] bake gave up on {id:?}");
            self.queue.pop_front();
            self.current = None;
            return Step::More;
        }
        self.current = Some((id, turns + 1));
        if let Some(data) = (self.bake)(&self.cfg, id) {
            self.cache.store(&data);
            self.queue.pop_front();
            self.current = None;
            if self.results.send(data).is_err() {
                return Step::Closed;
            }
        }
        Step::More
    }
}

fn run(turns: &mut Turns) {
    loop {
        match turns.step() {
            Step::More => {}
            Step::Closed => return,
            Step::Idle => match turns.requests.recv() {
                Ok(q) => turns.queue = q.into(),
                Err(_) => return,
            },
        }
    }
}

/// The bake loop as shared-pool jobs (`VOXEL_JOB_POOL=1`): one turn per job,
/// at most one job queued or running at a time, so turns stay in order.
struct Pooled {
    turns: Mutex<Turns>,
    /// A turn job is queued or running.
    scheduled: AtomicBool,
    /// There may be work: set by a request, cleared by a turn that found none.
    work: AtomicBool,
    alive: Arc<AtomicBool>,
}

impl Pooled {
    /// Queues one turn if there is work and none is queued. When the pool has
    /// no room or is not started yet, `work` stays set and `drain` retries.
    fn kick(self: &Arc<Self>) {
        if !self.work.load(Ordering::Acquire) || !self.alive.load(Ordering::Acquire) {
            return;
        }
        if self.scheduled.swap(true, Ordering::AcqRel) {
            return;
        }
        let slot_pool = crate::job_pool::current();
        let slot = slot_pool.as_ref().and_then(|pool| pool.try_reserve(crate::job_pool::Class::FarTerrain).ok());
        let Some(slot) = slot else {
            self.scheduled.store(false, Ordering::Release);
            return;
        };
        let this = Arc::clone(self);
        slot.submit(Box::new(move |_: &crate::job_pool::Worker<'_>| {
            // Cleared first, so a request that lands during the turn is kept.
            this.work.store(false, Ordering::Release);
            // A panicking bake must not take the game down; the globe just stops refining.
            let step = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                this.turns.lock().unwrap_or_else(|e| e.into_inner()).step()
            }));
            match step {
                Ok(Step::More) => this.work.store(true, Ordering::Release),
                Ok(Step::Idle) => {}
                Ok(Step::Closed) | Err(_) => this.alive.store(false, Ordering::Release),
            }
            this.scheduled.store(false, Ordering::Release);
            this.kick();
        }));
    }
}

#[cfg(test)]
#[path = "worker_tests.rs"]
mod tests;
