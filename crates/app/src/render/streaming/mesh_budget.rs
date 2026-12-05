//! One heap allowance covers construction scratch and every completed result.
//! Workers reserve BEFORE allocating output; reservations survive world resets.
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
static LIMIT_MIB: AtomicUsize = AtomicUsize::new(256);
pub fn mesh_budget_mib() -> usize {
    LIMIT_MIB.load(Ordering::Relaxed)
}
pub fn set_mesh_budget_mib(value: usize) {
    LIMIT_MIB.store(value.clamp(160, 2048), Ordering::Relaxed);
}
#[derive(Default)]
struct State {
    used: usize,
    next_ticket: usize,
    waiters: VecDeque<(usize, usize)>,
    planning: usize,
}
/// Exact-LOD jobs that may plan at once. Each holds `PLANNING_BYTES` while it
/// waits to grow, so the count is bounded: four hold 96 MiB, which leaves
/// 64 MiB for the largest single mesh under the smallest allowed budget
/// (160 MiB). One planner made every exact mesh wait on a single thread.
const MIN_PLANNERS: usize = 4;
const _: () = assert!(MIN_PLANNERS * crate::mesh::PLANNING_BYTES + 64 * 1024 * 1024 <= 160 * 1024 * 1024);
/// Planner limit derived from the live byte budget, always leaving 64 MiB for
/// the largest single mesh. Equals four at the smallest budget (160 MiB).
fn planner_limit() -> usize {
    let limit = mesh_budget_mib() * 1024 * 1024;
    let byte_limit = (limit.saturating_sub(64 * 1024 * 1024) / crate::mesh::PLANNING_BYTES).max(MIN_PLANNERS);
    if PLANNER_CORE_CAP.load(Ordering::Relaxed) {
        byte_limit.min(MIN_PLANNERS.max(core_count().saturating_sub(1)))
    } else {
        byte_limit
    }
}
static PLANNER_CORE_CAP: AtomicBool = AtomicBool::new(false);
static CORES: AtomicUsize = AtomicUsize::new(0);
static PLANNING_PEAK: AtomicUsize = AtomicUsize::new(0);
pub fn set_mesh_planner_core_cap(on: bool) {
    PLANNER_CORE_CAP.store(on, Ordering::Relaxed);
}
pub fn mesh_planning_peak() -> usize {
    PLANNING_PEAK.load(Ordering::Relaxed)
}
// Measurement only: these counters never feed scheduling decisions.
static WAITS: AtomicU64 = AtomicU64::new(0);
static CANCELLED_WAITS: AtomicU64 = AtomicU64::new(0);
static WAIT_TOTAL_US: AtomicU64 = AtomicU64::new(0);
static WAIT_MAX_US: AtomicU64 = AtomicU64::new(0);
/// Cumulative mesh budget waits since start: count, cancellations while
/// waiting, total and longest wait in microseconds.
#[derive(Clone, Copy, Debug, Default)]
pub struct MeshWaitStats {
    pub waits: u64,
    pub cancelled_waits: u64,
    pub wait_total_us: u64,
    pub wait_max_us: u64,
    /// Subset of `waits` spent waiting for a planner slot (`begin_plan`)
    /// rather than for bytes, so planner count and byte budget can be told apart.
    pub plan_waits: u64,
    pub plan_wait_total_us: u64,
    /// Workers blocked on the budget right now, and the most at once since
    /// start: near the worker count means the budget, not cores, limits meshing.
    pub waiting_now: u64,
    pub waiting_peak: u64,
}
static PLAN_WAITS: AtomicU64 = AtomicU64::new(0);
static PLAN_WAIT_TOTAL_US: AtomicU64 = AtomicU64::new(0);
static WAITING_NOW: AtomicU64 = AtomicU64::new(0);
static WAITING_PEAK: AtomicU64 = AtomicU64::new(0);
pub fn mesh_wait_stats() -> MeshWaitStats {
    MeshWaitStats {
        waits: WAITS.load(Ordering::Relaxed),
        cancelled_waits: CANCELLED_WAITS.load(Ordering::Relaxed),
        wait_total_us: WAIT_TOTAL_US.load(Ordering::Relaxed),
        wait_max_us: WAIT_MAX_US.load(Ordering::Relaxed),
        plan_waits: PLAN_WAITS.load(Ordering::Relaxed),
        plan_wait_total_us: PLAN_WAIT_TOTAL_US.load(Ordering::Relaxed),
        waiting_now: WAITING_NOW.load(Ordering::Relaxed),
        waiting_peak: WAITING_PEAK.load(Ordering::Relaxed),
    }
}
/// Starts timing on the first wait; records once when the wait ends.
#[derive(Default)]
struct WaitClock(Option<Instant>);
impl WaitClock {
    /// `done` for a planner-slot wait: also counts it in the planner subset.
    fn done_plan(&mut self, cancelled: bool) {
        if let Some(start) = self.0 {
            let us = u64::try_from(start.elapsed().as_micros()).unwrap_or(u64::MAX);
            PLAN_WAITS.fetch_add(1, Ordering::Relaxed);
            PLAN_WAIT_TOTAL_US.fetch_add(us, Ordering::Relaxed);
        }
        self.done(cancelled);
    }
    fn waiting(&mut self) {
        if self.0.is_none() {
            self.0 = Some(Instant::now());
            let now = WAITING_NOW.fetch_add(1, Ordering::Relaxed).saturating_add(1);
            WAITING_PEAK.fetch_max(now, Ordering::Relaxed);
        }
    }
    fn done(&mut self, cancelled: bool) {
        let Some(start) = self.0.take() else { return };
        WAITING_NOW.fetch_sub(1, Ordering::Relaxed);
        let us = u64::try_from(start.elapsed().as_micros()).unwrap_or(u64::MAX);
        WAITS.fetch_add(1, Ordering::Relaxed);
        if cancelled {
            CANCELLED_WAITS.fetch_add(1, Ordering::Relaxed);
        }
        WAIT_TOTAL_US.fetch_add(us, Ordering::Relaxed);
        WAIT_MAX_US.fetch_max(us, Ordering::Relaxed);
        WINDOW_MAX_US.fetch_max(us, Ordering::Relaxed);
    }
}
impl Drop for WaitClock {
    // A return path that skips `done` must still leave the live gauge.
    fn drop(&mut self) {
        if self.0.take().is_some() {
            WAITING_NOW.fetch_sub(1, Ordering::Relaxed);
        }
    }
}
/// Longest wait since the last `take_window_max_us`, so a catch-up run can
/// report its own maximum. Measurement only.
static WINDOW_MAX_US: AtomicU64 = AtomicU64::new(0);
pub(super) fn take_window_max_us() -> u64 {
    WINDOW_MAX_US.swap(0, Ordering::Relaxed)
}
pub(super) fn peek_window_max_us() -> u64 {
    WINDOW_MAX_US.load(Ordering::Relaxed)
}
fn core_count() -> usize {
    let cached = CORES.load(Ordering::Relaxed);
    if cached != 0 {
        return cached;
    }
    let n = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    CORES.store(n, Ordering::Relaxed);
    n
}
#[derive(Default)]
pub(super) struct MeshBudget {
    state: Mutex<State>,
    available: Condvar,
}
pub(super) struct MeshLease {
    budget: Arc<MeshBudget>,
    bytes: usize,
}
pub(super) struct PlanningPermit(Arc<MeshBudget>);
impl Drop for PlanningPermit {
    fn drop(&mut self) {
        self.0
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .planning -= 1;
        self.0.available.notify_all();
    }
}
impl MeshBudget {
    // A bounded planner count avoids every worker retaining scratch while all
    // wait for a large output reservation. Mesh construction stays parallel.
    pub fn begin_plan(self: &Arc<Self>, cancelled: &AtomicBool) -> Option<PlanningPermit> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut clock = WaitClock::default();
        while state.planning >= planner_limit() {
            if cancelled.load(Ordering::Relaxed) {
                clock.done_plan(true);
                return None;
            }
            clock.waiting();
            state = self
                .available
                .wait_timeout(state, Duration::from_millis(25))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        if cancelled.load(Ordering::Relaxed) {
            clock.done_plan(true);
            return None;
        }
        clock.done_plan(false);
        state.planning += 1;
        PLANNING_PEAK.fetch_max(state.planning, Ordering::Relaxed);
        Some(PlanningPermit(self.clone()))
    }
    pub fn acquire(self: &Arc<Self>, bytes: usize, cancelled: &AtomicBool) -> Option<MeshLease> {
        self.acquire_retaining(bytes, 0, cancelled)
    }
    // `retained` is already charged to state.used, but cannot be reclaimed
    // while this request waits. Check the whole job against a changing cap.
    fn acquire_retaining(
        self: &Arc<Self>, bytes: usize, retained: usize, cancelled: &AtomicBool,
    ) -> Option<MeshLease> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let ticket = state.next_ticket;
        state.next_ticket = state.next_ticket.wrapping_add(1);
        state.waiters.push_back((ticket, bytes));
        let mut clock = WaitClock::default();
        loop {
            let limit = mesh_budget_mib() * 1024 * 1024;
            if cancelled.load(Ordering::Relaxed) || retained.saturating_add(bytes) > limit {
                state.waiters.retain(|&(queued_ticket, _)| queued_ticket != ticket);
                self.available.notify_all();
                clock.done(true);
                return None;
            }
            // Ordinary acquisitions stay FIFO. A lease waiting to grow may
            // hold bytes the head needs, so fitting growth may pass a blocked head.
            let fits = |requested| state.used.saturating_add(requested) <= limit;
            let Some(&(head_ticket, head_bytes)) = state.waiters.front() else {
                self.available.notify_all();
                return None;
            };
            let at_head = head_ticket == ticket;
            if fits(bytes) && (at_head || (retained != 0 && !fits(head_bytes))) {
                if at_head {
                    state.waiters.pop_front();
                } else {
                    state.waiters.retain(|&(queued_ticket, _)| queued_ticket != ticket);
                }
                state.used += bytes;
                self.available.notify_all();
                clock.done(false);
                return Some(MeshLease {
                    budget: Arc::clone(self),
                    bytes,
                });
            }
            clock.waiting();
            state = self
                .available
                .wait_timeout(state, Duration::from_millis(25))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
    pub fn used(&self) -> usize {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).used
    }
}
impl MeshLease {
    pub fn grow_to(&mut self, bytes: usize, cancelled: &AtomicBool) -> Option<()> {
        if bytes <= self.bytes {
            return Some(());
        }
        let mut extra = self.budget.acquire_retaining(bytes - self.bytes, self.bytes, cancelled)?;
        self.bytes += extra.bytes;
        extra.bytes = 0;
        Some(())
    }
    pub fn finish(&mut self, bytes: usize) {
        assert!(
            bytes <= self.bytes,
            "Mesh exceeded its conservative allocation reservation"
        );
        self.budget
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .used -= self.bytes - bytes;
        self.bytes = bytes;
        self.budget.available.notify_all();
    }
}
impl Drop for MeshLease {
    fn drop(&mut self) {
        self.budget
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .used -= self.bytes;
        self.budget.available.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, thread};
    static TEST_LIMIT: Mutex<()> = Mutex::new(());

    // Cancel and join even on a regression: a failing fault test must not leave
    // a worker holding a lease or waiting forever.
    fn bounded_attempt(grow: bool) {
        let budget = Arc::new(MeshBudget::default());
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_budget = budget.clone();
        let worker_cancelled = cancelled.clone();
        let (tx, rx) = mpsc::channel();
        let cap = mesh_budget_mib() * 1024 * 1024;
        let worker = thread::spawn(move || {
            let rejected = if grow {
                let mut lease = worker_budget.acquire(cap / 2 + 1, &worker_cancelled).unwrap();
                let rejected = lease.grow_to(cap + 1, &worker_cancelled).is_none();
                // A rejected growth must not release its still-live input.
                assert_eq!(worker_budget.used(), cap / 2 + 1);
                rejected
            } else {
                worker_budget.acquire(cap + 1, &worker_cancelled).is_none()
            };
            tx.send(rejected).unwrap();
        });
        let result = rx.recv_timeout(Duration::from_secs(1));
        cancelled.store(true, Ordering::Relaxed);
        worker.join().unwrap();
        assert_eq!(budget.used(), 0);
        assert!(budget.state.lock().unwrap().waiters.is_empty());
        assert_eq!(result.ok(), Some(true), "impossible reservation waited for cancellation");
        let next = budget.acquire(cap, &AtomicBool::new(false)).unwrap();
        assert_eq!(budget.used(), cap);
        drop(next);
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn oversized_reservation_releases_fifo_head() {
        let _guard = TEST_LIMIT.lock().unwrap();
        bounded_attempt(false);
    }

    #[test]
    fn oversized_growth_counts_retained_lease() {
        let _guard = TEST_LIMIT.lock().unwrap();
        bounded_attempt(true);
    }

    #[test]
    fn budget_contraction_rejects_waiting_growth_without_releasing_live_bytes() {
        let _guard = TEST_LIMIT.lock().unwrap();
        struct RestoreLimit(usize);
        impl Drop for RestoreLimit {
            fn drop(&mut self) { set_mesh_budget_mib(self.0); }
        }
        let _restore = RestoreLimit(mesh_budget_mib());
        set_mesh_budget_mib(256);
        let mib = 1024 * 1024;
        let budget = Arc::new(MeshBudget::default());
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut lease = budget.acquire(24 * mib, &cancelled).unwrap();
        let occupied = budget.acquire(232 * mib, &cancelled).unwrap();
        let worker_cancelled = cancelled.clone();
        let (tx, rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            let result = lease.grow_to(200 * mib, &worker_cancelled).is_none();
            tx.send(result).unwrap();
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while budget.state.lock().unwrap().waiters.is_empty()
            && std::time::Instant::now() < deadline {
            thread::sleep(Duration::from_millis(1));
        }
        let queued = !budget.state.lock().unwrap().waiters.is_empty();
        set_mesh_budget_mib(160);
        let result = rx.recv_timeout(Duration::from_secs(1));
        cancelled.store(true, Ordering::Relaxed);
        worker.join().unwrap();
        assert!(queued, "growth must start waiting before the cap contracts");
        assert_eq!(result.ok(), Some(true));
        assert_eq!(budget.used(), 232 * mib, "existing backing remains charged above the new cap");
        assert!(budget.state.lock().unwrap().waiters.is_empty());
        drop(occupied);
        assert_eq!(budget.used(), 0);
    }
}
