//! Fixed steps on a simulation thread: `VOXEL_SIM_THREAD=1`. Off by default.
//!
//! The simulation thread owns the whole `Session` while a script runs. The
//! driver keeps the script, stamps each step with the tick it applies at and
//! sends it down one ordered queue. Only a grant (`RunTo`) lets a step run, so
//! the simulation thread never asks what time it is. After every step it
//! publishes a small immutable snapshot and adds the cells that changed to a
//! feed the driver drains. The queue order is the inline loop's order, so the
//! steps and the hash are the same. The window loop does not use this yet.
use super::{Budget, Scenario, Session, Step, WorldSimulation};
use crate::{player::Input, simulation::cpu_region};
use glam::{DVec3, IVec3, Vec3};
use std::{
    collections::HashSet,
    sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, mpsc},
    time::Instant,
};

/// The main thread's stack (`build.rs`), so a step that fits inline fits here.
const STACK_BYTES: usize = 8 << 20;

thread_local! {
    /// Set while a `TraceMatches` `.ron` reference runs, so it is the single-thread trace.
    static INLINE_ONLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `f` with the inline driver on this thread (the trace reference).
pub(super) fn inline<T>(f: impl FnOnce() -> T) -> T {
    let previous = INLINE_ONLY.with(|c| c.replace(true));
    let out = f();
    INLINE_ONLY.with(|c| c.set(previous));
    out
}

/// Read once: the driver must not change between steps.
pub(super) fn enabled() -> bool {
    if INLINE_ONLY.with(std::cell::Cell::get) {
        return false;
    }
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("VOXEL_SIM_THREAD").is_some_and(|v| v == "1"))
}

/// State at `tick`, after the commands applied so far. Copied out of the
/// session, so a reader never touches the world.
#[derive(Default)]
struct Snapshot {
    tick: u64,
    /// Voxel units, as `Player::precise_pos`.
    pos: DVec3,
    vel: Vec3,
    yaw: f32,
    pitch: f32,
    on_ground: bool,
    /// A command moved the player since the previous snapshot: do not blend across it.
    cut: bool,
    time_of_day: f32,
    day_index: u32,
    /// The world's published cellular view: shared, never copied.
    ca: Option<Arc<cpu_region::Snapshot>>,
}

impl Snapshot {
    fn of(s: &Session, cut: bool) -> Self {
        let p = &s.player;
        Self {
            tick: s.ticks,
            pos: p.precise_pos,
            vel: p.vel,
            yaw: p.yaw,
            pitch: p.pitch,
            on_ground: p.on_ground,
            cut,
            time_of_day: s.day_night.time_of_day(),
            day_index: s.day_night.day_index(),
            ca: s.world.ca_view.clone(),
        }
    }

    /// Bit equality, so a non-finite player still compares equal to itself.
    fn same(&self, other: &Self) -> bool {
        let bits = |s: &Self| {
            (s.tick, s.pos.to_array().map(f64::to_bits), s.vel.to_array().map(f32::to_bits),
                [s.yaw, s.pitch, s.time_of_day].map(f32::to_bits), s.on_ground, s.cut, s.day_index)
        };
        bits(self) == bits(other)
            && match (&self.ca, &other.ca) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
    }
}

struct Published {
    /// Newest last. Two, so a reader can blend from one to the next.
    last: [Arc<Snapshot>; 2],
    /// Publishes so far; a waiting reader watches this move.
    count: u64,
    /// Changed cells and chunks not yet taken, complete through `last[1]`.
    /// Edits cannot be blended, so none may be skipped: they queue here.
    blocks: Vec<IVec3>,
    chunks: Vec<IVec3>,
    /// The simulation thread stopped: script done, an error, or a panic.
    done: bool,
}

/// Where the two threads meet. The lock covers pointer and buffer swaps only,
/// never a step.
struct Board {
    state: Mutex<Published>,
    moved: Condvar,
}

impl Board {
    fn new(first: Snapshot) -> Self {
        let first = Arc::new(first);
        Self {
            state: Mutex::new(Published {
                last: [first.clone(), first],
                count: 0,
                blocks: Vec::new(),
                chunks: Vec::new(),
                done: false,
            }),
            moved: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Published> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sleeps until there is a publish past `seen` or the simulation thread stops.
    fn wait(&self, seen: u64) {
        let mut state = self.lock();
        while state.count == seen && !state.done {
            state = self.moved.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// What a frame would do: take the last two snapshots and the changes
    /// since the previous read. The caller's buffers go back for reuse.
    fn read(&self, blocks: &mut Vec<IVec3>, chunks: &mut Vec<IVec3>) -> ([Arc<Snapshot>; 2], u64, bool) {
        blocks.clear();
        chunks.clear();
        let mut state = self.lock();
        std::mem::swap(&mut state.blocks, blocks);
        std::mem::swap(&mut state.chunks, chunks);
        (state.last.clone(), state.count, state.done)
    }
}

/// The simulation thread's side of the board.
struct Publisher<'a> {
    board: &'a Board,
    /// The snapshot retired last publish; refilled in place once no reader holds it.
    spare: Arc<Snapshot>,
    blocks: Vec<IVec3>,
    chunks: Vec<IVec3>,
    cut: bool,
    /// Time spent publishing, for the report line only. It never reaches the session.
    nanos: u128,
}

impl Publisher<'_> {
    fn publish(&mut self, s: &mut Session) {
        let started = Instant::now();
        let fresh = Snapshot::of(s, std::mem::take(&mut self.cut));
        match Arc::get_mut(&mut self.spare) {
            Some(slot) => *slot = fresh,
            None => self.spare = Arc::new(fresh),
        }
        // The step only inserts into these sets, so emptying them here cannot change it.
        sorted_drain(&mut s.dirty_blocks, &mut self.blocks);
        sorted_drain(&mut s.dirty_chunks, &mut self.chunks);
        {
            let mut state = self.board.lock();
            state.last.swap(0, 1);
            std::mem::swap(&mut state.last[1], &mut self.spare);
            state.blocks.extend_from_slice(&self.blocks);
            state.chunks.extend_from_slice(&self.chunks);
            state.count += 1;
        }
        self.board.moved.notify_all();
        self.nanos += started.elapsed().as_nanos();
    }
}

/// Runs on a panic too, so the driver never waits on a thread that is gone.
impl Drop for Publisher<'_> {
    fn drop(&mut self) {
        self.board.lock().done = true;
        self.board.moved.notify_all();
    }
}

/// A hash set drains in a different order every run; sorted, the feed repeats.
fn sorted_drain(from: &mut HashSet<IVec3>, into: &mut Vec<IVec3>) {
    into.clear();
    into.extend(from.drain());
    into.sort_unstable_by_key(|p| (p.y, p.z, p.x));
}

enum Command<'a> {
    /// Apply once the session is at `tick`, before the step that leaves it.
    At { tick: u64, op: Op<'a> },
    /// Step until the session reaches this tick.
    RunTo(u64),
}

enum Op<'a> {
    /// Any step that does not advance: an edit, a teleport, a check.
    Step(usize, &'a Step),
    Hold(&'a Step),
    Release,
}

struct Finished {
    session: Session,
    failures: Vec<String>,
    steps: u64,
    publish_nanos: u128,
}

fn simulate(mut s: Session, commands: mpsc::Receiver<Command<'_>>, board: &Board) -> Result<Finished, String> {
    let mut out = Publisher {
        board,
        spare: Arc::new(Snapshot::default()),
        blocks: Vec::new(),
        chunks: Vec::new(),
        cut: false,
        nanos: 0,
    };
    let mut failures = Vec::new();
    let mut steps = 0u64;
    // Sleeps while the queue is empty and ends when the driver hangs up.
    for command in commands {
        match command {
            Command::RunTo(target) => {
                // `FrameSteps` > 1: one shared budget per group of steps,
                // restarted per command as `Session::advance` does per call.
                let mut frame_budget: Option<Budget> = None;
                let mut in_frame = 0u8;
                let mut waiting_since = Instant::now();
                while s.ticks < target {
                    // One step per call so a snapshot follows every step. The
                    // authority wait inside is the one the inline loop uses.
                    let step_began = Instant::now();
                    if s.frame_steps > 1 {
                        if in_frame >= s.frame_steps {
                            frame_budget = None;
                            in_frame = 0;
                        }
                        let group = *frame_budget.get_or_insert_with(|| crate::simulation::residency::frame_budget(&s.world));
                        // Same per-step quota (and grouped/split/starved counts) as the inline loop.
                        let budget = s.frame_step_budget(group, in_frame);
                        in_frame += 1;
                        let before = s.ticks;
                        s.tick_with(budget);
                        if s.sim.authority_error.is_none() && s.ticks == before {
                            // Same authority wait as `Session::advance`; wall time
                            // only bounds the wait, it never feeds the step.
                            if waiting_since.elapsed() >= std::time::Duration::from_secs(30) {
                                return Err("headless authority wait timed out without advancing its tick".into());
                            }
                            std::thread::sleep(std::time::Duration::from_millis(1));
                            continue;
                        }
                        waiting_since = Instant::now();
                    } else {
                        s.advance(1);
                    }
                    // Timing is reporting only; nothing in the step reads it.
                    crate::simulation::thread::end_headless_step(step_began);
                    if let Some(error) = &s.sim.authority_error {
                        return Err(error.clone());
                    }
                    out.publish(&mut s);
                    steps += 1;
                }
            }
            Command::At { tick, op } => {
                if s.ticks != tick {
                    return Err(format!("command stamped for tick {tick} reached the session at tick {}", s.ticks));
                }
                let before = s.player.precise_pos;
                match op {
                    Op::Step(index, step) => super::apply_step(&mut s, index, step, &mut failures)?,
                    Op::Hold(step) => super::hold_inputs(&mut s, step)?,
                    Op::Release => s.input = Input::default(),
                }
                out.cut |= s.player.precise_pos != before;
            }
        }
    }
    // Edits and moves after the last step still have to reach the reader.
    out.publish(&mut s);
    Ok(Finished { session: s, failures, steps, publish_nanos: out.nanos })
}

/// Runs the script on a simulation thread and hands the session back with the
/// failed checks, as the inline loop would have left them.
pub(super) fn run(s: Session, scenario: &Scenario) -> Result<(Session, Vec<String>), String> {
    let board = &Board::new(Snapshot::of(&s, false));
    let mut at = s.ticks;
    let began = Instant::now();
    super::LAST_FIRST_DIVERGE.store(u64::MAX, std::sync::atomic::Ordering::Relaxed);
    if let Ok(mut section) = super::LAST_FIRST_DIVERGE_SECTION.lock() {
        *section = "none";
    }
    let (queue, commands) = mpsc::channel();
    std::thread::scope(|scope| {
        let sim = std::thread::Builder::new()
            .name("simulation".into())
            .stack_size(STACK_BYTES)
            .spawn_scoped(scope, move || simulate(s, commands, board))
            .map_err(|e| format!("cannot start the simulation thread: {e}"))?;
        // The script is known up front, so every command is queued ahead of
        // its tick and none arrives late.
        let mut exhausted = false;
        for (index, step) in scenario.steps.iter().enumerate() {
            let ticks = match step {
                Step::Advance { ticks } | Step::Hold { ticks, .. } => *ticks,
                _ => 0,
            };
            let Some(end) = at.checked_add(u64::from(ticks)) else {
                exhausted = true;
                break;
            };
            let sent = match step {
                Step::Advance { .. } => queue.send(Command::RunTo(end)),
                Step::Hold { .. } => queue
                    .send(Command::At { tick: at, op: Op::Hold(step) })
                    .and_then(|()| queue.send(Command::RunTo(end)))
                    .and_then(|()| queue.send(Command::At { tick: end, op: Op::Release })),
                _ => queue.send(Command::At { tick: at, op: Op::Step(index, step) }),
            };
            // A closed queue means the simulation thread already stopped on an error.
            if sent.is_err() {
                break;
            }
            at = end;
        }
        drop(queue);

        // Consume snapshots until the simulation thread stops. A read costs
        // the same whatever a step costs.
        let (mut blocks, mut chunks) = (Vec::new(), Vec::new());
        let (mut seen, mut reads, mut changed, mut slowest) = (0u64, 0u64, [0usize; 2], 0u128);
        let newest = loop {
            board.wait(seen);
            let started = Instant::now();
            let ([_, newest], count, done) = board.read(&mut blocks, &mut chunks);
            slowest = slowest.max(started.elapsed().as_nanos());
            seen = count;
            reads += 1;
            changed[0] += blocks.len();
            changed[1] += chunks.len();
            if done {
                break newest;
            }
        };
        let finished = match sim.join() {
            Ok(result) => result?,
            Err(panic) => std::panic::resume_unwind(panic),
        };
        if exhausted {
            return Err("headless tick target exhausted".into());
        }
        if !newest.same(&Snapshot::of(&finished.session, newest.cut)) {
            return Err("the last published snapshot differs from the session".into());
        }
        let steps = u128::from(finished.steps.max(1));
        crate::simulation::thread::HEADLESS_FRAME_STEPS
            .store(finished.session.frame_steps as u64, std::sync::atomic::Ordering::Relaxed);
        // "none" claims the traces matched, so only a run that compared one may print it.
        let compared = scenario
            .steps
            .iter()
            .any(|step| matches!(step, Step::Expect(super::Check::TraceMatches { .. })));
        let first_diverge = match super::LAST_FIRST_DIVERGE.load(std::sync::atomic::Ordering::Relaxed) {
            _ if !compared => "not_compared".to_owned(),
            u64::MAX => "none".to_owned(),
            tick => tick.to_string(),
        };
        let diverge_section = if compared {
            super::LAST_FIRST_DIVERGE_SECTION.lock().map_or("none", |g| *g)
        } else {
            "not_compared"
        };
        // Tick-clocked edit switch and queue state, so off/on threaded runs differ visibly in the log.
        let tick_clocked = crate::simulation::tick_clocked_edits();
        let [edit_queued, edit_released, edit_tick, _] = crate::simulation::tick_clocked_edit_report();
        eprintln!(
            "[sim-thread] steps={} frame_steps={} publishes={seen} reads={reads} blocks={} chunks={} step_us_mean={} publish_ns_per_step={} read_ns_max={slowest} first_diverge={first_diverge} first_diverge_tick={first_diverge} first_diverge_section={diverge_section} first_diverging_tick={first_diverge} diverging_section={diverge_section} tick_clocked_edits={tick_clocked} edit_queued={edit_queued} edit_released={edit_released} edit_clock_tick={edit_tick}",
            finished.steps,
            finished.session.frame_steps,
            changed[0],
            changed[1],
            began.elapsed().as_micros() / steps,
            finished.publish_nanos / steps,
        );
        Ok((finished.session, finished.failures))
    })
}
