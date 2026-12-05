//! Report-only catch-up timer: how long the streaming backlog took to drain
//! after it last rose from zero (for example after a camera jump). Render-side
//! wall time only; simulation never reads it.
use std::sync::Mutex;
use std::time::Instant;

/// Consecutive zero-backlog frames that end a run.
const QUIET_FRAMES: u32 = 30;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CatchUpReport {
    pub ms: f32,
    pub frames: u32,
    pub chunks: u32,
    pub peak_upload_bytes: usize,
    pub active: bool,
    /// Largest view distance (chunks) seen during the run, so a timing can be
    /// matched to the view distance it was measured at.
    pub view_distance: i32,
    /// Largest backlog seen during the run (size of the jump being drained).
    pub peak_backlog: usize,
    /// Total bytes staged during the run, so throughput (bytes per ms) can be
    /// read next to the one-frame peak.
    pub upload_bytes: u64,
    /// Wall time from the run start to the first frame that staged a mesh
    /// (how long the hole stays empty after a jump); zero if none staged.
    pub first_chunk_ms: f32,
}

const EMPTY: CatchUpReport = CatchUpReport { ms: 0.0, frames: 0, chunks: 0, peak_upload_bytes: 0, active: false, view_distance: 0, peak_backlog: 0, upload_bytes: 0, first_chunk_ms: 0.0 };

fn first_chunk_ms(started: Option<Instant>, first: Option<Instant>) -> f32 {
    match (started, first) {
        (Some(s), Some(f)) => f.saturating_duration_since(s).as_secs_f32() * 1000.0,
        _ => 0.0,
    }
}

/// Bytes staged per millisecond of a run; zero when no time elapsed.
pub fn upload_bytes_per_ms(r: &CatchUpReport) -> f32 {
    if r.ms > 0.0 { r.upload_bytes as f32 / r.ms } else { 0.0 }
}

/// Mean wall time per busy frame of a run; zero when no frames ran.
pub fn ms_per_frame(r: &CatchUpReport) -> f32 {
    if r.frames > 0 { r.ms / r.frames as f32 } else { 0.0 }
}

struct Tracker {
    view_distance: i32,
    peak_backlog: usize,
    started: Option<Instant>,
    /// Time of the last frame that still had a backlog, so the 30 quiet
    /// frames do not count toward the run.
    last_busy: Option<Instant>,
    first_chunk: Option<Instant>,
    frames: u32,
    busy_frames: u32,
    chunks: u32,
    peak_upload_bytes: usize,
    upload_bytes: u64,
    quiet: u32,
    last: CatchUpReport,
    /// Finished runs since start, and the run before `last`, so two jumps
    /// can be compared for noise.
    runs: u32,
    previous: CatchUpReport,
    /// Cumulative mesh budget waits when the run started, and the waits of the
    /// last finished run. Measurement only.
    wait_base: super::mesh_budget::MeshWaitStats,
    last_waits: CatchUpWaits,
}

/// Mesh budget waits during one catch-up run: count, cancellations, total and
/// longest wait (microseconds) and waits per second of run time.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CatchUpWaits {
    pub waits: u64,
    pub cancelled: u64,
    pub total_us: u64,
    pub max_us: u64,
    pub per_s: f32,
}

fn waits_since(base: &super::mesh_budget::MeshWaitStats, max_us: u64, ms: f32) -> CatchUpWaits {
    let now = super::mesh_budget::mesh_wait_stats();
    let waits = now.waits.saturating_sub(base.waits);
    CatchUpWaits {
        waits,
        cancelled: now.cancelled_waits.saturating_sub(base.cancelled_waits),
        total_us: now.wait_total_us.saturating_sub(base.wait_total_us),
        max_us,
        per_s: if ms > 0.0 { waits as f32 / (ms / 1000.0) } else { 0.0 },
    }
}

/// Mesh budget waits of the live run while active, otherwise the last run.
pub fn catch_up_waits() -> CatchUpWaits {
    let t = TRACKER.lock().unwrap_or_else(|e| e.into_inner());
    match t.started {
        Some(s) => waits_since(&t.wait_base, super::mesh_budget::peek_window_max_us(), s.elapsed().as_secs_f32() * 1000.0),
        None => t.last_waits,
    }
}

/// Finished-run count and the run before the last one.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CatchUpHistory {
    pub runs: u32,
    pub previous: CatchUpReport,
}

/// Chunks delivered per millisecond of a run; zero when no time elapsed.
pub fn chunks_per_ms(r: &CatchUpReport) -> f32 {
    if r.ms > 0.0 { r.chunks as f32 / r.ms } else { 0.0 }
}

/// Run-to-run noise between two finished runs: `|a.ms - b.ms|` as a percent of
/// the larger. `None` unless both runs took time at the same view distance, so
/// two jumps at different distances are never compared.
pub fn ms_spread_pct(a: &CatchUpReport, b: &CatchUpReport) -> Option<f32> {
    if a.active || b.active || a.view_distance != b.view_distance {
        return None;
    }
    let hi = a.ms.max(b.ms);
    if a.ms <= 0.0 || b.ms <= 0.0 || !hi.is_finite() {
        return None;
    }
    Some((a.ms - b.ms).abs() / hi * 100.0)
}

pub fn catch_up_history() -> CatchUpHistory {
    let t = TRACKER.lock().unwrap_or_else(|e| e.into_inner());
    CatchUpHistory { runs: t.runs, previous: t.previous }
}

static TRACKER: Mutex<Tracker> = Mutex::new(Tracker {
    view_distance: 0,
    peak_backlog: 0,
    started: None,
    last_busy: None,
    first_chunk: None,
    frames: 0,
    busy_frames: 0,
    chunks: 0,
    peak_upload_bytes: 0,
    upload_bytes: 0,
    quiet: 0,
    last: EMPTY,
    runs: 0,
    previous: EMPTY,
    wait_base: super::mesh_budget::MeshWaitStats { waits: 0, cancelled_waits: 0, wait_total_us: 0, wait_max_us: 0, plan_waits: 0, plan_wait_total_us: 0, waiting_now: 0, waiting_peak: 0 },
    last_waits: CatchUpWaits { waits: 0, cancelled: 0, total_us: 0, max_us: 0, per_s: 0.0 },
});

/// Called once per streamer upload pass with the current backlog
/// (`requested + generating + meshing + pending_schedule`), meshes staged this
/// pass and bytes staged this pass.
pub fn note_frame(backlog: usize, chunks: usize, upload_bytes: usize, view_distance: i32) {
    let mut t = TRACKER.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    if t.started.is_none() {
        if backlog == 0 {
            return;
        }
        t.started = Some(now);
        t.last_busy = Some(now);
        t.first_chunk = None;
        t.frames = 0;
        t.busy_frames = 0;
        t.chunks = 0;
        t.peak_upload_bytes = 0;
        t.upload_bytes = 0;
        t.quiet = 0;
        t.view_distance = view_distance;
        t.peak_backlog = 0;
        t.wait_base = super::mesh_budget::mesh_wait_stats();
        let _ = super::mesh_budget::take_window_max_us();
    }
    t.view_distance = t.view_distance.max(view_distance);
    t.peak_backlog = t.peak_backlog.max(backlog);
    t.frames = t.frames.saturating_add(1);
    t.chunks = t.chunks.saturating_add(u32::try_from(chunks).unwrap_or(u32::MAX));
    if chunks > 0 && t.first_chunk.is_none() {
        t.first_chunk = Some(now);
    }
    t.peak_upload_bytes = t.peak_upload_bytes.max(upload_bytes);
    t.upload_bytes = t.upload_bytes.saturating_add(upload_bytes as u64);
    if backlog == 0 {
        t.quiet += 1;
    } else {
        t.quiet = 0;
        t.last_busy = Some(now);
        t.busy_frames = t.frames;
    }
    if t.quiet >= QUIET_FRAMES {
        let ms = match (t.started, t.last_busy) {
            (Some(s), Some(b)) => b.saturating_duration_since(s).as_secs_f32() * 1000.0,
            _ => 0.0,
        };
        t.previous = t.last;
        t.runs = t.runs.saturating_add(1);
        t.last = CatchUpReport {
            ms,
            frames: t.busy_frames,
            chunks: t.chunks,
            peak_upload_bytes: t.peak_upload_bytes,
            active: false,
            view_distance: t.view_distance,
            peak_backlog: t.peak_backlog,
            upload_bytes: t.upload_bytes,
            first_chunk_ms: first_chunk_ms(t.started, t.first_chunk),
        };
        t.last_waits = waits_since(&t.wait_base, super::mesh_budget::take_window_max_us(), ms);
        t.started = None;
        t.last_busy = None;
        t.first_chunk = None;
    }
}

/// Live run while active, otherwise the last finished run.
pub fn catch_up_snapshot() -> CatchUpReport {
    let t = TRACKER.lock().unwrap_or_else(|e| e.into_inner());
    match t.started {
        Some(s) => CatchUpReport {
            ms: s.elapsed().as_secs_f32() * 1000.0,
            frames: t.frames,
            chunks: t.chunks,
            peak_upload_bytes: t.peak_upload_bytes,
            active: true,
            view_distance: t.view_distance,
            peak_backlog: t.peak_backlog,
            upload_bytes: t.upload_bytes,
            first_chunk_ms: first_chunk_ms(t.started, t.first_chunk),
        },
        None => t.last,
    }
}
