//! One shared worker pool with job classes (ENG-JOB-10, slice 1).
//!
//! The dedicated pools (mesh, terrain, far terrain, globe) cannot lend idle
//! threads to each other. This pool runs boxed jobs of several classes on one
//! set of workers, and any free worker takes any class.
//!
//! Rules a caller can rely on:
//! - A job sends its own result, usually down a channel. Nothing may depend
//!   on which worker ran it or which job finished first: the owner applies
//!   results at its own fixed point (see `collect_finished_meshes`).
//! - `edit_reserve` workers are kept free of every class but edit-urgent, so
//!   a player edit never waits behind streaming work.
//! - The other classes share the `general` slots. A class with queued work is
//!   served up to its reserved share before any class borrows; shares nobody
//!   is using are lent out. A class passed over `PATIENCE` times goes next,
//!   so none starves even when the shares round badly on a small machine.
//! - Queues are bounded per class. `try_reserve` refuses instead of blocking,
//!   so the caller keeps its own reorderable backlog.
//! - Idle workers park on a condvar. No lock is held while a job runs.
//! - A job that panics is caught, counted and logged, and its worker carries
//!   on. A job whose owner waits for an answer must catch its own panic and
//!   report the failure (the mesh job does).
//! - A poisoned lock is recovered, not propagated. The guarded state is
//!   queues and counters, each changed in one step, so it is still valid
//!   after a panic and one bad job cannot take the pool down.
//!
//! One mutex guards the injector and the per-worker queues. Jobs here run for
//! milliseconds, so the lock sees a few thousand short holds a second;
//! per-queue locks would buy nothing until jobs get much smaller.
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// A unit of work. The box is the only allocation the pool makes per job.
pub type Job = Box<dyn FnOnce(&Worker<'_>) + Send + 'static>;

/// Job classes in priority order: a free worker looks at them top to bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// Remesh of a chunk the player just edited. Has its own reserved workers.
    EditUrgent = 0,
    /// Short network work with a latency bound.
    Network = 1,
    /// Chunk meshes near the camera.
    NearMesh = 2,
    /// Terrain generation.
    Generation = 3,
    /// Horizon and globe tiles.
    FarTerrain = 4,
    /// Checkpoints and region writes.
    Save = 5,
}

const CLASSES: usize = 6;
const ORDER: [Class; CLASSES] = [
    Class::EditUrgent, Class::Network, Class::NearMesh, Class::Generation, Class::FarTerrain, Class::Save,
];
const NAMES: [&str; CLASSES] = ["edit", "net", "mesh", "gen", "far", "save"];
const URGENT: usize = Class::EditUrgent as usize;
/// Reserved share of the general slots in sixteenths, by class. Edit-urgent
/// has reserved workers instead of a share.
const SHARE_16THS: [usize; CLASSES] = [0, 1, 6, 6, 2, 1];
/// General picks a class with queued work may lose before it goes first.
const PATIENCE: u32 = 8;
// Keep queues shallow so the owner's ranked backlog stays in charge of order.
// Both match the mesh channel this pool replaces.
const QUEUED_PER_SLOT: usize = 2;
const MAX_QUEUED: usize = 64;
const REPORT_EVERY: Duration = Duration::from_secs(2);

/// `VOXEL_JOB_POOL=1` moves near-mesh work onto the shared pool. Read once.
pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("VOXEL_JOB_POOL").as_deref() == Ok("1"))
}

/// The pool the chunk streamer last started, for owners outside the streamer
/// (far terrain). Weak, so it never keeps a replaced pool's workers alive.
static CURRENT: Mutex<std::sync::Weak<Pool>> = Mutex::new(std::sync::Weak::new());

/// Makes `pool` the one `current` returns.
pub fn publish(pool: &Arc<Pool>) {
    *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = Arc::downgrade(pool);
}

/// The published pool, or `None` before one starts or after it is dropped.
pub fn current() -> Option<Arc<Pool>> {
    CURRENT.lock().unwrap_or_else(|e| e.into_inner()).upgrade()
}

/// Why `try_reserve` gave no slot.
pub enum Refused {
    /// The class queue is at its bound. Try again next frame.
    Full,
    /// No worker is alive. The owner should replace the pool.
    Closed,
}

struct State {
    /// Shared queues, one per class, oldest first.
    injector: [VecDeque<Job>; CLASSES],
    /// Slots handed out by `try_reserve` and not yet filled.
    promised: [usize; CLASSES],
    /// Per-worker queues of jobs forked by the job that worker is running.
    local: Vec<VecDeque<(Class, Job)>>,
    forked: usize,
    running: [usize; CLASSES],
    passed_over: [u32; CLASSES],
    live: usize,
    closed: bool,
    done: [u64; CLASSES],
    panics: u64,
    /// Time spent inside general-class jobs, for the use figure.
    busy: Duration,
    report_at: Instant,
    report_busy: Duration,
    /// Submit time of each `injector` entry, kept in lockstep. Measurement
    /// only: never read for scheduling.
    stamps: [VecDeque<Instant>; CLASSES],
    submitted: u64,
    peak_queued: usize,
    /// Last `WAIT_RING` queue waits in microseconds.
    waits: [u32; WAIT_RING],
    /// Class index of each `waits` entry, kept in lockstep.
    wait_class: [u8; WAIT_RING],
    waits_len: usize,
    waits_next: usize,
    started: Instant,
    workers: usize,
    /// Time and `busy` at the previous `snapshot`, for the windowed figure.
    snap_at: Instant,
    snap_busy: Duration,
}

const WAIT_RING: usize = 256;

/// Queue and worker readout for the `inspect jobs` section.
#[derive(Clone, Copy, Debug, Default)]
pub struct JobPoolStats {
    pub workers: usize,
    pub queued: usize,
    pub peak_queued: usize,
    pub submitted: u64,
    pub completed: u64,
    pub wait_ms_p50: f64,
    pub wait_ms_p95: f64,
    /// Time inside general-class jobs over pool lifetime times general slots.
    pub busy_fraction: f64,
    /// Same figure over the time since the previous snapshot only.
    pub busy_fraction_recent: f64,
    /// Length of that window in seconds.
    pub recent_s: f64,
    /// Jobs that panicked and were caught.
    pub panics: u64,
    /// Per-class readout in priority order (`class_name` gives the label).
    pub classes: [ClassStats; CLASSES],
}

/// One job class's share of the `inspect jobs` readout.
#[derive(Clone, Copy, Debug, Default)]
pub struct ClassStats {
    pub queued: usize,
    pub running: usize,
    pub completed: u64,
    /// Queue waits of this class within the shared wait ring.
    pub waits: usize,
    pub wait_ms_p95: f64,
    pub wait_ms_max: f64,
}

/// Short label of the class at priority index `i`, as in the text log.
pub fn class_name(i: usize) -> &'static str {
    NAMES.get(i).copied().unwrap_or("?")
}

/// Stats of the published pool; all zero when no pool runs.
pub fn snapshot() -> JobPoolStats {
    let Some(pool) = current() else { return JobPoolStats::default() };
    let mut state = pool.shared.lock();
    let recent_s = state.snap_at.elapsed().as_secs_f64();
    let recent_busy = state.busy.saturating_sub(state.snap_busy).as_secs_f64();
    let recent_slots = recent_s * pool.shared.general as f64;
    let busy_fraction_recent = if recent_slots > 0.0 { (recent_busy / recent_slots).min(1.0) } else { 0.0 };
    state.snap_at = Instant::now();
    state.snap_busy = state.busy;
    let mut waits = state.waits[..state.waits_len].to_vec();
    waits.sort_unstable();
    let pct = |p: usize| -> f64 {
        if waits.is_empty() { return 0.0; }
        let i = ((waits.len() - 1) * p / 100).min(waits.len() - 1);
        waits.get(i).copied().unwrap_or(0) as f64 / 1000.0
    };
    let mut by_class: [Vec<u32>; CLASSES] = std::array::from_fn(|_| Vec::new());
    for (micros, class) in state.waits[..state.waits_len].iter().zip(&state.wait_class[..state.waits_len]) {
        if let Some(v) = by_class.get_mut(*class as usize) {
            v.push(*micros);
        }
    }
    let class_waits: [(usize, f64, f64); CLASSES] = by_class.map(|mut v| {
        v.sort_unstable();
        let p95 = v.get(v.len().saturating_sub(1) * 95 / 100).copied().unwrap_or(0);
        (v.len(), p95 as f64 / 1000.0, v.last().copied().unwrap_or(0) as f64 / 1000.0)
    });
    let life = state.started.elapsed().as_secs_f64() * pool.shared.general as f64;
    JobPoolStats {
        workers: state.workers,
        queued: state.injector.iter().map(VecDeque::len).sum::<usize>() + state.forked,
        peak_queued: state.peak_queued,
        submitted: state.submitted,
        completed: state.done.iter().sum(),
        wait_ms_p50: pct(50),
        wait_ms_p95: pct(95),
        busy_fraction: if life > 0.0 { (state.busy.as_secs_f64() / life).min(1.0) } else { 0.0 },
        busy_fraction_recent,
        recent_s,
        panics: state.panics,
        classes: std::array::from_fn(|i| ClassStats {
            queued: state.injector.get(i).map_or(0, VecDeque::len),
            running: state.running.get(i).copied().unwrap_or(0),
            completed: state.done.get(i).copied().unwrap_or(0),
            waits: class_waits.get(i).map_or(0, |c| c.0),
            wait_ms_p95: class_waits.get(i).map_or(0.0, |c| c.1),
            wait_ms_max: class_waits.get(i).map_or(0.0, |c| c.2),
        }),
    }
}

impl State {
    /// Records a new queue entry for the readout.
    fn stamp_push(&mut self, class: usize) {
        if let Some(q) = self.stamps.get_mut(class) {
            q.push_back(Instant::now());
        }
        self.submitted += 1;
        let queued = self.injector.iter().map(VecDeque::len).sum::<usize>() + self.forked;
        self.peak_queued = self.peak_queued.max(queued);
    }

    /// Records the wait of the entry just popped from `injector[class]`.
    fn stamp_pop(&mut self, class: usize) {
        let Some(at) = self.stamps.get_mut(class).and_then(VecDeque::pop_front) else { return };
        let micros = at.elapsed().as_micros().min(u32::MAX as u128) as u32;
        if let Some(slot) = self.waits.get_mut(self.waits_next) {
            *slot = micros;
        }
        if let Some(slot) = self.wait_class.get_mut(self.waits_next) {
            *slot = class.min(u8::MAX as usize) as u8;
        }
        self.waits_next = (self.waits_next + 1) % WAIT_RING;
        self.waits_len = (self.waits_len + 1).min(WAIT_RING);
    }
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    /// Workers that may run general classes at once.
    general: usize,
    share: [usize; CLASSES],
    bound: [usize; CLASSES],
    log: bool,
}

/// Owner handle. Dropping it lets the workers finish what is queued and exit.
pub struct Pool {
    shared: Arc<Shared>,
}

/// Room for one job in a class queue, held until `submit` or drop.
pub struct Slot<'a> {
    shared: &'a Shared,
    class: Class,
    filled: bool,
}

/// What a running job can see of the worker it is on.
pub struct Worker<'a> {
    shared: &'a Shared,
    index: usize,
    class: Class,
}

impl Pool {
    /// Starts `general + edit_reserve` workers. At most `general` of them run
    /// non-urgent classes at once; edit-urgent may use every worker.
    pub fn start(general: usize, edit_reserve: usize) -> std::io::Result<Self> {
        let general = general.max(1);
        let workers = general + edit_reserve;
        let queued = (general * QUEUED_PER_SLOT).min(MAX_QUEUED);
        let mut bound = [queued; CLASSES];
        bound[URGENT] = edit_reserve.max(1);
        let mut share = [0; CLASSES];
        for class in 1..CLASSES {
            share[class] = (general * SHARE_16THS[class] / 16).max(1);
        }
        let now = Instant::now();
        let pool = Self {
            shared: Arc::new(Shared {
                state: Mutex::new(State {
                    injector: std::array::from_fn(|class| VecDeque::with_capacity(bound[class])),
                    promised: [0; CLASSES],
                    local: (0..workers).map(|_| VecDeque::new()).collect(),
                    forked: 0,
                    running: [0; CLASSES],
                    passed_over: [0; CLASSES],
                    live: workers,
                    closed: false,
                    done: [0; CLASSES],
                    panics: 0,
                    busy: Duration::ZERO,
                    report_at: now + REPORT_EVERY,
                    report_busy: Duration::ZERO,
                    stamps: std::array::from_fn(|class| VecDeque::with_capacity(bound[class])),
                    submitted: 0,
                    peak_queued: 0,
                    waits: [0; WAIT_RING],
                    wait_class: [0; WAIT_RING],
                    waits_len: 0,
                    waits_next: 0,
                    started: now,
                    workers,
                    snap_at: now,
                    snap_busy: Duration::ZERO,
                }),
                wake: Condvar::new(),
                general,
                share,
                bound,
                log: std::env::var("VOXEL_JOB_POOL_LOG").as_deref() == Ok("1"),
            }),
        };
        for index in 0..workers {
            let shared = Arc::clone(&pool.shared);
            // On failure `pool` drops here, which stops the workers already started.
            std::thread::Builder::new()
                .name(format!("job-{index}"))
                .spawn(move || {
                    crate::low_spec::set_background_priority();
                    work(&shared, index)
                })?;
        }
        println!("[job-pool] workers={workers} general={general} edit_reserve={edit_reserve}");
        Ok(pool)
    }

    /// Claims room for one job, or says why not. Never blocks. Reserving
    /// first lets the caller keep its payload when the queue is full.
    pub fn try_reserve(&self, class: Class) -> Result<Slot<'_>, Refused> {
        let index = class as usize;
        let mut state = self.shared.lock();
        if state.live == 0 {
            return Err(Refused::Closed);
        }
        if state.injector[index].len() + state.promised[index] >= self.shared.bound[index] {
            return Err(Refused::Full);
        }
        state.promised[index] += 1;
        Ok(Slot { shared: &self.shared, class, filled: false })
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.shared.lock().closed = true;
        self.shared.wake.notify_all();
    }
}

impl Slot<'_> {
    pub fn submit(mut self, job: Job) {
        self.filled = true;
        let index = self.class as usize;
        let mut state = self.shared.lock();
        state.promised[index] = state.promised[index].saturating_sub(1);
        state.injector[index].push_back(job);
        state.stamp_push(index);
        let wake = index == URGENT || self.shared.has_general_room(&state);
        drop(state);
        if wake {
            self.shared.wake.notify_one();
        }
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        if !self.filled {
            let index = self.class as usize;
            let mut state = self.shared.lock();
            state.promised[index] = state.promised[index].saturating_sub(1);
        }
    }
}

impl Worker<'_> {
    /// Queues a follow-up of the running job on this worker's own queue, in
    /// the same class. The worker takes it next; an idle worker may steal it.
    /// The caller bounds how many it forks.
    // First user is the far-terrain block fan-out (migration step 3).
    #[allow(dead_code)]
    pub fn fork(&self, job: Job) {
        let mut state = self.shared.lock();
        if self.class == Class::EditUrgent {
            // Urgent follow-ups stay visible to the reserved workers.
            state.injector[URGENT].push_back(job);
            state.stamp_push(URGENT);
        } else {
            state.local[self.index].push_back((self.class, job));
            state.forked += 1;
            state.submitted += 1;
        }
        let wake = self.class == Class::EditUrgent || self.shared.has_general_room(&state);
        drop(state);
        if wake {
            self.shared.wake.notify_one();
        }
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        // See the module note on poisoning.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// True while another general-class job may start. When it is false a
    /// parked worker could not take new general work, so nobody is woken for
    /// it: the worker that frees the slot looks at the queues itself.
    fn has_general_room(&self, state: &State) -> bool {
        state.running[URGENT + 1..].iter().sum::<usize>() < self.general
    }

    /// Blocks until this worker has a job, or returns `None` once the pool is
    /// closed and drained.
    fn next(&self, index: usize) -> Option<(Class, Job)> {
        let mut state = self.lock();
        loop {
            if let Some((class, job)) = self.pick(&mut state, index) {
                state.running[class as usize] += 1;
                return Some((class, job));
            }
            if state.closed && state.forked == 0 && state.injector.iter().all(VecDeque::is_empty) {
                // Parked workers saw queued work at close; tell them it is gone.
                self.wake.notify_all();
                return None;
            }
            state = self.wake.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn pick(&self, state: &mut State, index: usize) -> Option<(Class, Job)> {
        if let Some(job) = state.injector[URGENT].pop_front() {
            state.stamp_pop(URGENT);
            return Some((Class::EditUrgent, job));
        }
        // The workers beyond `general` stay free for the next edit.
        if !self.has_general_room(state) {
            return None;
        }
        // Newest first: finish what this worker's last job started.
        if let Some(entry) = state.local[index].pop_back() {
            state.forked = state.forked.saturating_sub(1);
            return Some(entry);
        }
        if let Some(class) = self.choose(state)
            && let Some(job) = state.injector[class].pop_front()
        {
            state.stamp_pop(class);
            return Some((ORDER[class], job));
        }
        if state.forked == 0 {
            return None;
        }
        // Nothing queued for anyone: take the oldest fork of a busy worker.
        let workers = state.local.len();
        for step in 1..workers {
            if let Some(entry) = state.local[(index + step) % workers].pop_front() {
                state.forked = state.forked.saturating_sub(1);
                return Some(entry);
            }
        }
        None
    }

    /// Picks the general class to serve next: one that has waited too long,
    /// else one below its reserved share, else the highest priority.
    fn choose(&self, state: &mut State) -> Option<usize> {
        let waiting = |class: usize| !state.injector[class].is_empty();
        let mut general = URGENT + 1..CLASSES;
        let pick = general.clone().find(|&class| waiting(class) && state.passed_over[class] >= PATIENCE)
            .or_else(|| general.clone().find(|&class| waiting(class) && state.running[class] < self.share[class]))
            .or_else(|| general.find(|&class| waiting(class)))?;
        for class in URGENT + 1..CLASSES {
            if class == pick {
                state.passed_over[class] = 0;
            } else if !state.injector[class].is_empty() {
                state.passed_over[class] += 1;
            }
        }
        Some(pick)
    }

    fn finished(&self, class: Class, spent: Duration, panicked: bool) {
        let index = class as usize;
        let mut state = self.lock();
        state.running[index] = state.running[index].saturating_sub(1);
        state.done[index] += 1;
        if index != URGENT {
            state.busy += spent;
        }
        if panicked {
            state.panics += 1;
            eprintln!("[job-pool] a {} job panicked; its worker continues", NAMES[index]);
        }
        if !self.log {
            return;
        }
        let now = Instant::now();
        if now < state.report_at {
            return;
        }
        let window = REPORT_EVERY + now.duration_since(state.report_at);
        let busy = state.busy - state.report_busy;
        state.report_at = now + REPORT_EVERY;
        state.report_busy = state.busy;
        let (done, panics) = (state.done, state.panics);
        let queued: [usize; CLASSES] = std::array::from_fn(|class| state.injector[class].len());
        drop(state);
        // Jobs still running are counted in the window they finish in.
        let used = 100.0 * busy.as_secs_f64() / (window.as_secs_f64() * self.general as f64);
        println!(
            "[job-pool] use={used:.0}% general={} window_ms={} done={done:?} queued={queued:?} panics={panics} classes={NAMES:?}",
            self.general, window.as_millis(),
        );
    }
}

/// Marks a worker gone however its thread ends.
struct Leaving<'a>(&'a Shared);

impl Drop for Leaving<'_> {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        state.live = state.live.saturating_sub(1);
        // A worker only leaves early if the pool itself panicked. Say so:
        // once none is left `try_reserve` reports `Closed` and the owner
        // replaces the pool and requeues its work.
        if !state.closed {
            eprintln!("[job-pool] a worker stopped; {} left", state.live);
        }
        drop(state);
        self.0.wake.notify_all();
    }
}

fn work(shared: &Shared, index: usize) {
    let _leaving = Leaving(shared);
    while let Some((class, job)) = shared.next(index) {
        let started = Instant::now();
        let worker = Worker { shared, index, class };
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&worker)));
        shared.finished(class, started.elapsed(), outcome.is_err());
    }
}
