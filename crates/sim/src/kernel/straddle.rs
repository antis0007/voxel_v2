//! Face-crossing blocks of a phase on worker threads, with the same bytes as one thread.
//!
//! Blocks of one phase share no cell, so what a block reads and what the rule returns for it depend
//! on no other block. Two things do depend on order: which block gets the last free brick, and which
//! pool slot a new brick lands in. The phase is therefore split in two. Judging (read eight cells,
//! run the rule) takes the store by shared reference and runs on the workers. Committing (reserve,
//! write, wake) runs on the calling thread in listing order, through the same function the serial
//! path uses. No worker allocates a brick or writes a cell, and the commit order is the listing
//! order whichever worker judged which block.
use super::{ChunkCache, StepStats, block_spots, commit_straddling, resolve_slots, step_block};
use crate::cell::{BRICK_SIZE, BRICKS_PER_AXIS, BRICKS_PER_CHUNK, Cell};
use crate::store::{BrickStore, NO_SLOT};
use engine_core::floor_div;
use engine_core::reaction::SimRules;
use glam::IVec3;
use std::sync::atomic::{AtomicUsize, Ordering};

/// What the rule decided for one block that changed or is pending. Nothing is written yet.
pub(super) struct Verdict {
    pub anchor: IVec3,
    pub after: [Cell; 8],
    /// Bit `i` set: cell `i` differs from what was read.
    pub diff: u8,
    pub changed: bool,
    pub pending: bool,
}

/// Anchors a worker takes at a time. Small enough that a slow core holds back little work, large
/// enough that the shared counter is touched a few hundred times a phase.
const CLAIM: usize = 1024;

/// One axis of a block: the brick of its first cell, and for each of its two cells whether it lies in
/// the next brick and where it sits inside its brick.
fn split_axis(v: i32) -> (i32, [(usize, usize); 2]) {
    let (b0, b1) = (floor_div(v, BRICK_SIZE), floor_div(v + 1, BRICK_SIZE));
    (b0, [(0, (v - b0 * BRICK_SIZE) as usize), ((b1 - b0) as usize, (v + 1 - b1 * BRICK_SIZE) as usize)])
}

/// Pool slots of the 2×2×2 bricks starting at global brick `key`: every brick a block whose first
/// cell lies in `key` can touch. Index is `x + 2z + 4y`.
#[derive(Clone, Copy)]
struct Window {
    key: IVec3,
    slots: [u32; 8],
    /// No brick of the window is stored, so every cell read through it is `EMPTY`.
    absent: bool,
}

impl Window {
    /// A key no brick has: voxel coordinates are `i32`, so brick coordinates never reach `i32::MIN`.
    const UNSET: Self = Self { key: IVec3::MIN, slots: [NO_SLOT; 8], absent: true };

    fn load(store: &BrickStore, key: IVec3) -> Self {
        // The eight bricks lie in at most eight chunks and usually in one: look each chunk up once.
        let mut last: Option<(IVec3, Option<&[u32; BRICKS_PER_CHUNK]>)> = None;
        let slots = std::array::from_fn(|w| {
            let brick = key + IVec3::new((w & 1) as i32, (w >> 2) as i32, ((w >> 1) & 1) as i32);
            let per = BRICKS_PER_AXIS;
            let chunk = IVec3::new(floor_div(brick.x, per), floor_div(brick.y, per), floor_div(brick.z, per));
            let l = brick - chunk * per;
            let table = match last {
                Some((c, table)) if c == chunk => table,
                _ => {
                    let table = store.chunk_slots(chunk);
                    last = Some((chunk, table));
                    table
                }
            };
            table.map_or(NO_SLOT, |t| t[(l.x + per * (l.z + per * l.y)) as usize])
        });
        Self { key, slots, absent: slots == [NO_SLOT; 8] }
    }
}

/// Reads blocks from a store nothing is writing. A brick's face-crossing blocks start in the brick
/// or in a lower neighbour, so their windows differ in parity on some axis and each has its own
/// entry here; the next brick along reuses half of them.
struct Reader<'a> {
    store: &'a BrickStore,
    windows: [Window; 8],
    /// Whether eight `EMPTY` cells can be passed over without running the rule.
    empty_is_inert: bool,
}

impl<'a> Reader<'a> {
    fn new(store: &'a BrickStore, rules: &SimRules) -> Self {
        Self { store, windows: [Window::UNSET; 8], empty_is_inert: !rules.reactive(Cell::EMPTY.material) }
    }

    /// Run the rule on one block; `None` when it neither changed nor is pending.
    fn judge(&mut self, rules: &SimRules, seed: u32, phase_counter: u32, anchor: IVec3) -> Option<Verdict> {
        let ((bx, xs), (by, ys), (bz, zs)) = (split_axis(anchor.x), split_axis(anchor.y), split_axis(anchor.z));
        let key = IVec3::new(bx, by, bz);
        let entry = &mut self.windows[((bx & 1) | (bz & 1) << 1 | (by & 1) << 2) as usize];
        if entry.key != key {
            *entry = Window::load(self.store, key);
        }
        let window = *entry;
        if window.absent && self.empty_is_inert {
            return None;
        }
        let size = BRICK_SIZE as usize;
        let before: [Cell; 8] = std::array::from_fn(|i| {
            let ((sx, cx), (sy, cy), (sz, cz)) = (xs[i & 1], ys[i >> 2], zs[(i >> 1) & 1]);
            match window.slots[sx | sz << 1 | sy << 2] {
                NO_SLOT => Cell::EMPTY,
                slot => self.store.cell_in_slot(slot, cx + size * (cz + size * cy)),
            }
        });
        let mut after = before;
        let outcome = step_block(rules, &mut after, seed, phase_counter, anchor);
        if !(outcome.changed || outcome.pending) {
            return None;
        }
        let diff = if outcome.changed { (0..8).fold(0, |m, i| m | u8::from(after[i] != before[i]) << i) } else { 0 };
        Some(Verdict { anchor, after, diff, changed: outcome.changed, pending: outcome.pending })
    }
}

/// One worker's verdicts, and where each claim it took ends in them. Claims ascend.
#[derive(Default)]
struct Batch {
    verdicts: Vec<Verdict>,
    /// (claim, end of that claim's verdicts)
    claims: Vec<(usize, usize)>,
}

/// Take claims off the shared counter until none are left. Which claims a worker gets depends on
/// timing; what it finds in each does not.
fn judge_claims(store: &BrickStore, rules: &SimRules, seed: u32, phase_counter: u32, anchors: &[IVec3], next: &AtomicUsize) -> Batch {
    let mut batch = Batch::default();
    let mut reader = Reader::new(store, rules);
    loop {
        let claim = next.fetch_add(1, Ordering::Relaxed);
        let start = claim.saturating_mul(CLAIM);
        let Some(part) = anchors.get(start..anchors.len().min(start.saturating_add(CLAIM))).filter(|p| !p.is_empty()) else { return batch };
        batch.verdicts.extend(part.iter().filter_map(|&anchor| reader.judge(rules, seed, phase_counter, anchor)));
        batch.claims.push((claim, batch.verdicts.len()));
    }
}

/// Step every face-crossing block in `anchors` with `workers` threads (the caller's included).
pub(super) fn run(
    store: &mut BrickStore,
    cache: &mut ChunkCache,
    rules: &SimRules,
    seed: u32,
    phase_counter: u32,
    anchors: &[IVec3],
    workers: usize,
    stats: &mut StepStats,
) {
    stats.blocks += anchors.len() as u32;
    let next = AtomicUsize::new(0);
    let batches: Vec<Batch> = {
        let (shared, next) = (&*store, &next);
        if crate::kernel_pool::use_pool() {
            let tasks: Vec<Box<dyn FnOnce() -> Batch + Send + '_>> = (0..workers)
                .map(|_| Box::new(move || judge_claims(shared, rules, seed, phase_counter, anchors, next)) as Box<dyn FnOnce() -> Batch + Send + '_>)
                .collect();
            // A lost batch would drop moves on some runs and not others: fail loudly.
            crate::kernel_pool::run(tasks)
                .into_iter()
                .map(|b| b.unwrap_or_else(|| panic!("straddle worker panicked")))
                .collect()
        } else { std::thread::scope(|scope| {
            let handles: Vec<_> = (1..workers)
                .map(|_| scope.spawn(move || judge_claims(shared, rules, seed, phase_counter, anchors, next)))
                .collect();
            let mut batches = vec![judge_claims(shared, rules, seed, phase_counter, anchors, next)];
            for handle in handles {
                // A lost batch would drop moves on some runs and not others: pass the panic on.
                batches.push(handle.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)));
            }
            batches
        }) }
    };
    // Where each claim's verdicts are: (batch, start, end). Walking this in claim order is listing order.
    let mut order = vec![(0, 0, 0); anchors.len().div_ceil(CLAIM)];
    for (b, batch) in batches.iter().enumerate() {
        let mut start = 0;
        for &(claim, end) in &batch.claims {
            order[claim] = (b, start, end);
            start = end;
        }
    }
    for (b, start, end) in order {
        for verdict in &batches[b].verdicts[start..end] {
            let spots = block_spots(verdict.anchor);
            let slots = resolve_slots(store, cache, &spots);
            commit_straddling(store, cache, &spots, slots, &verdict.after, verdict.diff, verdict.changed, verdict.pending, stats);
        }
    }
}
