//! Report-only live mesh build timings for the streaming status. Wall time,
//! never hashed and never fed back into scheduling.
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Instant;

/// Accepted per-chunk build times kept for percentiles.
const ACCEPTED_CAP: usize = 256;
/// Builds finished by workers but not yet collected; older entries drop first.
const BUILT_CAP: usize = 1024;

struct Live {
    built: VecDeque<(u64, f32)>,
    accepted: VecDeque<f32>,
    window_start: Option<Instant>,
    window_count: u32,
    per_s: f32,
}

static LIVE: Mutex<Live> = Mutex::new(Live {
    built: VecDeque::new(),
    accepted: VecDeque::new(),
    window_start: None,
    window_count: 0,
    per_s: 0.0,
});

fn live() -> std::sync::MutexGuard<'static, Live> {
    LIVE.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Live {
    fn roll_window(&mut self, now: Instant) {
        let start = *self.window_start.get_or_insert(now);
        let secs = now.saturating_duration_since(start).as_secs_f32();
        if secs >= 1.0 {
            self.per_s = self.window_count as f32 / secs;
            self.window_count = 0;
            self.window_start = Some(now);
        }
    }
}

/// Worker side: a successful build of `job_id` took `ms`.
pub(super) fn note_built(job_id: u64, ms: f32) {
    let mut live = live();
    if live.built.len() >= BUILT_CAP {
        live.built.pop_front();
    }
    live.built.push_back((job_id, ms));
}

/// Collector side: the streamer accepted the finished mesh of `job_id`.
pub(super) fn note_accepted(job_id: u64) {
    let mut live = live();
    if let Some(i) = live.built.iter().position(|(id, _)| *id == job_id) {
        if let Some((_, ms)) = live.built.remove(i) {
            if live.accepted.len() >= ACCEPTED_CAP {
                live.accepted.pop_front();
            }
            live.accepted.push_back(ms);
        }
    }
    live.window_count = live.window_count.saturating_add(1);
    live.roll_window(Instant::now());
}

/// (p50, p95, max) ms over the last accepted builds, and meshes accepted per second.
pub fn summary() -> (f32, f32, f32, f32) {
    let mut live = live();
    live.roll_window(Instant::now());
    let ms: Vec<f64> = live.accepted.iter().map(|&v| v as f64).collect();
    let (p50, p95, max) = crate::headless::mesh_ms_stats(&ms);
    (p50 as f32, p95 as f32, max as f32, live.per_s)
}

/// Accepted build samples currently held in the ring (at most `ACCEPTED_CAP`).
pub fn sample_count() -> usize {
    live().accepted.len()
}
