//! Bounded asynchronous column planning. Erosion never runs on the frame thread.
use super::visibility::{ColumnRange, column_y_chunk_range};
use crate::world::WorldSampleConfig;
use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap, HashSet, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
const CAPACITY: usize = 64;
// Leave most waiting work in the priority queue, where movement can reorder it.
const MAX_IN_FLIGHT: usize = 8;
const BACKLOG: usize = 32768;
type Column = (i32, i32);
type PlanPriority = Reverse<(u64, Column)>;

fn priority(center: Column, lead: Column, column: Column) -> PlanPriority {
    let distance_sq = |origin: Column| {
        let dx = u64::from(origin.0.abs_diff(column.0));
        let dz = u64::from(origin.1.abs_diff(column.1));
        (dx * dx).saturating_add(dz * dz)
    };
    let ahead = (center.0.saturating_add(lead.0), center.1.saturating_add(lead.1));
    Reverse((distance_sq(center).min(distance_sq(ahead).saturating_add(1)), column))
}
#[cfg(test)]
#[path = "columns_tests.rs"]
mod tests;
#[derive(Clone, PartialEq, Eq)]
struct Interest {
    center: (i32, i32),
    radius: i32,
    supplemental: HashSet<(i32, i32)>,
}
impl Interest {
    fn contains(&self, c: (i32, i32)) -> bool {
        self.supplemental.contains(&c) || c.0.abs_diff(self.center.0).max(c.1.abs_diff(self.center.1)) <= self.radius as u32
    }
}
struct Job {
    epoch: u64,
    c: (i32, i32),
    cfg: WorldSampleConfig,
}
struct Done {
    epoch: u64,
    c: (i32, i32),
    range: Option<ColumnRange>,
    failed: bool,
}
/// One column plan, on a planner thread or a shared-pool worker. `None` when
/// the job belongs to an earlier epoch and needs no reply.
fn plan(job: &Job, epoch: &AtomicU64, interest: &Mutex<Interest>) -> Option<Done> {
    if job.epoch != epoch.load(Ordering::Relaxed) {
        return None;
    }
    // A teleport can leave a queue full of obsolete work. Skip it
    // before erosion; at most the currently running workers finish.
    let relevant = || interest.lock().unwrap_or_else(|e| e.into_inner()).contains(job.c);
    let result = relevant().then(|| std::panic::catch_unwind(|| column_y_chunk_range(job.c.0, job.c.1, &job.cfg)));
    let failed = matches!(result, Some(Err(_)));
    let range = result.and_then(Result::ok).filter(|_| relevant());
    Some(Done { epoch: job.epoch, c: job.c, range, failed })
}
pub(super) struct ColumnPlans {
    /// Result sender for shared-pool jobs when `VOXEL_JOB_POOL=1`.
    pooled: Option<mpsc::SyncSender<Done>>,
    ranges: HashMap<(i32, i32), ColumnRange>,
    pending: HashSet<(i32, i32)>,
    backlog: BinaryHeap<PlanPriority>,
    waiting: HashSet<(i32, i32)>,
    ready: VecDeque<Column>,
    cfg: Option<WorldSampleConfig>,
    epoch: Arc<AtomicU64>,
    interest: Arc<Mutex<Interest>>,
    tx: Option<mpsc::SyncSender<Job>>,
    rx: mpsc::Receiver<Done>,
    retry: Instant,
    center: Column,
    lead: Column,
}
impl ColumnPlans {
    pub(super) fn config(&self) -> Option<WorldSampleConfig> {
        self.cfg
    }

    pub fn new() -> Self {
        let (_, rx) = mpsc::sync_channel(1);
        Self {
            pooled: None,
            ranges: HashMap::new(),
            pending: HashSet::new(),
            backlog: BinaryHeap::new(),
            waiting: HashSet::new(),
            ready: VecDeque::new(),
            cfg: None,
            epoch: Arc::new(AtomicU64::new(0)),
            interest: Arc::new(Mutex::new(Interest {
                center: (0, 0),
                radius: 0,
                supplemental: HashSet::new(),
            })),
            tx: None,
            rx,
            retry: Instant::now(),
            center: (0, 0),
            lead: (0, 0),
        }
    }
    pub fn clear(&mut self) {
        self.lead = (0, 0);
        self.interest.lock().unwrap_or_else(|e| e.into_inner()).supplemental.clear();
        self.epoch.fetch_add(1, Ordering::Relaxed);
        self.ranges.clear();
        self.pending.clear();
        self.backlog.clear();
        self.waiting.clear();
        self.ready.clear();
    }
    pub fn set_interest(&mut self, center: (i32, i32), radius: i32) {
        let mut current = self.interest.lock().unwrap_or_else(|e| e.into_inner());
        if current.center == center && current.radius == radius.max(0) { return; }
        current.center = center;
        current.radius = radius.max(0);
        let next = current.clone();
        drop(current);
        self.retain(|&c, _| next.contains(c));
        if self.center != center {
            self.center = center;
            self.rebuild_backlog();
        }
    }
    pub fn set_lookahead(&mut self, lead: Column) {
        if self.lead != lead {
            self.lead = lead;
            self.rebuild_backlog();
        }
    }
    fn rebuild_backlog(&mut self) {
        self.backlog = self.waiting.iter()
            .map(|&c| priority(self.center, self.lead, c))
            .collect();
    }
    pub fn set_supplemental_interest(&mut self, supplemental: HashSet<(i32, i32)>) {
        let mut current = self.interest.lock().unwrap_or_else(|e| e.into_inner());
        if current.supplemental == supplemental { return; }
        current.supplemental = supplemental;
        let next = current.clone();
        drop(current);
        self.retain(|&c, _| next.contains(c));
    }
    pub fn begin(&mut self, cfg: WorldSampleConfig) {
        if self.cfg != Some(cfg) {
            self.clear();
            self.cfg = Some(cfg);
        }
        if self.tx.is_none() && Instant::now() >= self.retry {
            self.start();
        }
        if self.tx.is_none() {
            return;
        }
        let start = Instant::now();
        for _ in 0..CAPACITY {
            match self.rx.try_recv() {
                Ok(done) if done.epoch == self.epoch.load(Ordering::Relaxed) => {
                    self.pending.remove(&done.c);
                    let relevant = self.interest.lock().unwrap_or_else(|e| e.into_inner()).contains(done.c);
                    if !relevant {
                        continue;
                    }
                    if let Some(range) = done.range {
                        self.ranges.insert(done.c, range);
                        self.ready.push_back(done.c);
                    } else {
                        if self.waiting.insert(done.c) {
                            self.backlog.push(priority(self.center, self.lead, done.c));
                        }
                        if done.failed {
                            self.retry = Instant::now() + Duration::from_secs(1);
                        }
                    }
                }
                Ok(_) => {}
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.tx = None;
                    for c in self.pending.drain() {
                        if self.waiting.insert(c) {
                            self.backlog.push(priority(self.center, self.lead, c));
                        }
                    }
                    self.retry = Instant::now() + Duration::from_secs(2);
                    break;
                }
            }
            if start.elapsed() >= Duration::from_millis(1) {
                break;
            }
        }
        self.pump();
    }
    fn start(&mut self) {
        let (tx, jobs) = mpsc::sync_channel::<Job>(CAPACITY);
        let (done, rx) = mpsc::sync_channel(CAPACITY);
        // VOXEL_JOB_POOL=1 with a live pool: no thread starts here. `pump`
        // submits each column as a generation-class job (ENG-JOB-10). `tx`
        // stays set only as the "started" marker; nothing is sent on it.
        if crate::job_pool::enabled() && crate::job_pool::current().is_some() {
            self.pooled = Some(done);
            self.tx = Some(tx);
            self.rx = rx;
            return;
        }
        self.pooled = None;
        let jobs = Arc::new(Mutex::new(jobs));
        let count = std::thread::available_parallelism().map_or(1, |n| crate::low_spec::claim_background((n.get() / 4).clamp(1, 2), crate::low_spec::background_budget(n.get())));
        let mut started = 0;
        for i in 0..count {
            let jobs = Arc::clone(&jobs);
            let done = done.clone();
            let epoch = Arc::clone(&self.epoch);
            let interest = Arc::clone(&self.interest);
            match std::thread::Builder::new()
                .name(format!("column-plan-{i}"))
                .spawn(move || {
                    crate::low_spec::set_background_priority();
                    loop {
                        let job = jobs.lock().unwrap_or_else(|e| e.into_inner()).recv();
                        let Ok(job) = job else { break };
                        let Some(result) = plan(&job, &epoch, &interest) else { continue };
                        if done.send(result).is_err() {
                            break;
                        }
                    }
                }) {
                Ok(_) => started += 1,
                Err(e) => eprintln!("Column planner startup failed: {e}"),
            }
        }
        if started > 0 {
            self.tx = Some(tx);
            self.rx = rx;
        } else {
            self.retry = Instant::now() + Duration::from_secs(2);
        }
    }
    fn pump(&mut self) {
        if Instant::now() < self.retry {
            return;
        }
        let Some(tx) = &self.tx else { return };
        let Some(cfg) = self.cfg else { return };
        if let Some(done) = &self.pooled {
            let Some(pool) = crate::job_pool::current() else { return };
            while self.pending.len() < MAX_IN_FLIGHT {
                let Some(entry) = self.backlog.pop() else { break };
                let Reverse((_, c)) = entry;
                // A full class queue leaves the column in the backlog for a later frame.
                let Ok(slot) = pool.try_reserve(crate::job_pool::Class::Generation) else {
                    self.backlog.push(entry);
                    break;
                };
                let job = Job { epoch: self.epoch.load(Ordering::Relaxed), c, cfg };
                let (done, epoch, interest) = (done.clone(), Arc::clone(&self.epoch), Arc::clone(&self.interest));
                slot.submit(Box::new(move |_: &crate::job_pool::Worker<'_>| {
                    // Results are applied in `begin` on the frame thread, so the
                    // worker that ran this does not matter. At most MAX_IN_FLIGHT
                    // results exist, below the channel bound, so send cannot block.
                    if let Some(result) = plan(&job, &epoch, &interest) {
                        let _ = done.send(result);
                    }
                }));
                self.waiting.remove(&c);
                self.pending.insert(c);
            }
            return;
        }
        while self.pending.len() < MAX_IN_FLIGHT {
            let Some(entry) = self.backlog.pop() else {
                break;
            };
            let Reverse((_, c)) = entry;
            match tx.try_send(Job {
                epoch: self.epoch.load(Ordering::Relaxed),
                c,
                cfg,
            }) {
                Ok(()) => {
                    self.waiting.remove(&c);
                    self.pending.insert(c);
                }
                Err(mpsc::TrySendError::Full(_)) => {
                    self.backlog.push(entry);
                    break;
                }
                Err(mpsc::TrySendError::Disconnected(_)) => {
                    self.backlog.push(entry);
                    for c in self.pending.drain() {
                        if self.waiting.insert(c) {
                            self.backlog.push(priority(self.center, self.lead, c));
                        }
                    }
                    self.tx = None;
                    self.retry = Instant::now() + Duration::from_secs(2);
                    break;
                }
            }
        }
    }
    pub fn range(&mut self, c: (i32, i32)) -> Option<ColumnRange> {
        if let Some(r) = self.ranges.get(&c) {
            return Some(*r);
        }
        if !self.pending.contains(&c) && !self.waiting.contains(&c) && self.backlog.len() < BACKLOG
        {
            self.waiting.insert(c);
            self.backlog.push(priority(self.center, self.lead, c));
        }
        None
    }
    pub fn eye_underground(&self, eye_y: i32) -> bool {
        self.ranges.get(&self.center).is_some_and(|&(_, _, surface)| eye_y < surface)
    }

    pub fn surface_band(&self, column: Column, eye_y: i32) -> Option<std::ops::RangeInclusive<i32>> {
        let cfg = self.cfg?;
        let &(min, max, surface) = self.ranges.get(&column)?;
        let nearby = self.center.0.abs_diff(column.0).max(self.center.1.abs_diff(column.1)) <= 2;
        if matches!(cfg.world_type, engine_voxel::WorldType::Manyfold | engine_voxel::WorldType::Nether | engine_voxel::WorldType::Hall) || cfg.world_type.is_interior()
            || ((nearby || self.eye_underground(eye_y)) && eye_y <= surface.saturating_add(1))
        {
            return None;
        }
        let bottom = surface.max(min);
        (bottom <= max).then_some(bottom..=max)
    }

    pub fn is_planning(&self, column: Column) -> bool {
        self.cfg.is_some() && !self.ranges.contains_key(&column)
    }

    pub fn pop_completed(&mut self) -> Option<(Column, ColumnRange)> {
        while let Some(c) = self.ready.pop_front() {
            if let Some(&range) = self.ranges.get(&c) {
                return Some((c, range));
            }
        }
        None
    }
    pub fn retain(&mut self, mut keep: impl FnMut(&(i32, i32), &mut ColumnRange) -> bool) {
        self.ranges.retain(|c, r| keep(c, r));
        self.waiting.retain(|c| keep(c, &mut (0, 0, 0)));
        self.backlog.retain(|Reverse((_, c))| self.waiting.contains(c));
        self.ready.retain(|c| self.ranges.contains_key(c));
    }
}
