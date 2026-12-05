//! Read-only streaming and mesh memory counters for the `streaming` inspect
//! section. Updated once per frame by the streamer; never drives behaviour.
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

static BUDGET_USED: AtomicU64 = AtomicU64::new(0);
static CACHE_BYTES: AtomicU64 = AtomicU64::new(0);
static FADING_BYTES: AtomicU64 = AtomicU64::new(0);
static JOBS_SENT: AtomicU64 = AtomicU64::new(0);
static JOBS_COMPLETED: AtomicU64 = AtomicU64::new(0);
static LANE_FULL: AtomicU64 = AtomicU64::new(0);
static BACKLOG: AtomicU64 = AtomicU64::new(0);
static FRAMES: AtomicU64 = AtomicU64::new(0);
/// Largest backlog seen since start, so a fly test can show the queue rose
/// even when it has already drained by the time it is sampled.
static PEAK_BACKLOG: AtomicU64 = AtomicU64::new(0);
/// Frame number (1-based) of the last frame with a nonzero backlog; 0 = never.
/// Lets a fly test read how long ago the queue drained.
static LAST_BUSY_FRAME: AtomicU64 = AtomicU64::new(0);
/// Lane-full rejection total when the peak was last reset, so a run can read
/// its own rejections without the earlier session's.
static LANE_FULL_AT_RESET: AtomicU64 = AtomicU64::new(0);

/// Clears the backlog peak, busy marker and rejection baseline so one fly run
/// reads separately from the previous one. Render-side only.
pub fn reset_backlog_peak() {
    PEAK_BACKLOG.store(0, Ordering::Relaxed);
    LAST_BUSY_FRAME.store(0, Ordering::Relaxed);
    LANE_FULL_AT_RESET.store(LANE_FULL.load(Ordering::Relaxed), Ordering::Relaxed);
    let mut ring = JOB_RING.lock().unwrap_or_else(|e| e.into_inner());
    ring.next = 0;
    ring.filled = 0;
    JOBS_TIMED.store(0, Ordering::Relaxed);
    JOB_STAMPS_EVICTED.store(0, Ordering::Relaxed);
    JOB_VIEW_MIN.store(u64::MAX, Ordering::Relaxed);
    JOB_VIEW_MAX.store(0, Ordering::Relaxed);
    drop(ring);
    reset_upload_frames();
    reset_arena_peak();
}

/// Mesh bytes and buffer writes staged per upload drain (one per streamed
/// frame), and how many drains the per-frame upload budget stopped early.
const UPLOAD_WINDOW: usize = 256;
struct UploadRing {
    frames: [(u64, u32, bool); UPLOAD_WINDOW],
    next: usize,
    filled: usize,
}
static UPLOAD_RING: Mutex<UploadRing> =
    Mutex::new(UploadRing { frames: [(0, 0, false); UPLOAD_WINDOW], next: 0, filled: 0 });
static UPLOAD_RECORDED: AtomicU64 = AtomicU64::new(0);
static UPLOAD_CAPPED: AtomicU64 = AtomicU64::new(0);
static UPLOAD_PENDING: AtomicU64 = AtomicU64::new(0);

pub(super) fn note_upload_frame(bytes: usize, writes: usize, capped: bool, pending: usize) {
    UPLOAD_RECORDED.fetch_add(1, Ordering::Relaxed);
    if capped {
        UPLOAD_CAPPED.fetch_add(1, Ordering::Relaxed);
    }
    UPLOAD_PENDING.store(pending as u64, Ordering::Relaxed);
    let mut ring = UPLOAD_RING.lock().unwrap_or_else(|e| e.into_inner());
    let at = ring.next;
    ring.frames[at] = (bytes as u64, u32::try_from(writes).unwrap_or(u32::MAX), capped);
    ring.next = (at + 1) % UPLOAD_WINDOW;
    ring.filled = (ring.filled + 1).min(UPLOAD_WINDOW);
}

/// Capped drains split by stop cause: time/in-flight gate, count/geometry
/// budget, staging-belt credit. Cleared with the upload ring.
static UPLOAD_CAP_CAUSE: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

/// `cause` 0 means the drain was not cut; 1..=3 index `UPLOAD_CAP_CAUSE`.
pub(super) fn note_upload_cap_cause(cause: u8) {
    if let Some(slot) = usize::from(cause).checked_sub(1).and_then(|i| UPLOAD_CAP_CAUSE.get(i)) {
        slot.fetch_add(1, Ordering::Relaxed);
    }
}

fn reset_upload_frames() {
    let mut ring = UPLOAD_RING.lock().unwrap_or_else(|e| e.into_inner());
    ring.next = 0;
    ring.filled = 0;
    UPLOAD_RECORDED.store(0, Ordering::Relaxed);
    UPLOAD_CAPPED.store(0, Ordering::Relaxed);
    for slot in &UPLOAD_CAP_CAUSE {
        slot.store(0, Ordering::Relaxed);
    }
}

#[derive(Clone, Copy, Default)]
pub struct UploadFrames {
    pub bytes_p50: u64,
    pub bytes_p95: u64,
    pub bytes_max: u64,
    pub writes_p95: u64,
    /// Drains stopped by the upload budget since start or the last peak reset.
    pub capped_frames: u64,
    /// `capped_frames` over `recorded`; 0 before any drain.
    pub capped_share: f64,
    /// Ready meshes still waiting after the latest drain.
    pub pending: u64,
    pub samples: u64,
    /// Drains recorded since the reset, including ones the ring overwrote.
    pub recorded: u64,
    /// Capped drains stopped by the frame-time / in-flight gate.
    pub capped_by_time: u64,
    /// Capped drains stopped by the per-frame mesh count or geometry budget.
    pub capped_by_count: u64,
    /// Capped drains stopped because the staging belt had no credit left.
    pub capped_by_staging: u64,
    /// Capped drains among the ring's `samples` (recent window, not lifetime).
    pub window_capped_frames: u64,
    /// Median bytes staged on capped drains in the window: the budget's
    /// effective per-frame ceiling during a fill; 0 when none were capped.
    pub capped_bytes_p50: u64,
    /// Median bytes staged on uncapped drains in the window.
    pub uncapped_bytes_p50: u64,
    /// `window_capped_frames` over `samples`; 0 before any drain.
    pub window_capped_share: f64,
    /// 99th percentile bytes per drain in the window (tail of a view fill).
    pub bytes_p99: u64,
    /// Most buffer writes in one drain in the window.
    pub writes_max: u64,
    /// Longest run of consecutive capped drains in the window: how many frames
    /// in a row a view fill stayed budget-limited.
    pub capped_streak_max: u64,
    /// Bytes staged across every drain in the window.
    pub window_bytes_total: u64,
}

/// Upload bytes/writes per frame percentiles; cleared by the peak reset.
pub fn upload_frames() -> UploadFrames {
    let window: Vec<(u64, u32, bool)> = {
        let ring = UPLOAD_RING.lock().unwrap_or_else(|e| e.into_inner());
        let start = (ring.next + UPLOAD_WINDOW - ring.filled) % UPLOAD_WINDOW;
        (0..ring.filled).map(|i| ring.frames[(start + i) % UPLOAD_WINDOW]).collect()
    };
    let (mut bytes, mut writes): (Vec<u64>, Vec<u64>) = window.iter().map(|&(b, w, _)| (b, u64::from(w))).unzip();
    let median = |capped: bool| {
        let mut v: Vec<u64> = window.iter().filter(|f| f.2 == capped).map(|f| f.0).collect();
        v.sort_unstable();
        v.get(v.len() / 2).copied().unwrap_or(0)
    };
    let window_capped_frames = window.iter().filter(|f| f.2).count() as u64;
    let (mut streak, mut capped_streak_max) = (0u64, 0u64);
    for f in &window {
        streak = if f.2 { streak + 1 } else { 0 };
        capped_streak_max = capped_streak_max.max(streak);
    }
    let window_bytes_total = window.iter().fold(0u64, |s, f| s.saturating_add(f.0));
    let capped_bytes_p50 = median(true);
    let uncapped_bytes_p50 = median(false);
    let recorded = UPLOAD_RECORDED.load(Ordering::Relaxed);
    let capped_frames = UPLOAD_CAPPED.load(Ordering::Relaxed);
    let mut out = UploadFrames {
        capped_frames,
        capped_share: if recorded == 0 { 0.0 } else { capped_frames as f64 / recorded as f64 },
        pending: UPLOAD_PENDING.load(Ordering::Relaxed),
        samples: bytes.len() as u64,
        recorded,
        capped_by_time: UPLOAD_CAP_CAUSE[0].load(Ordering::Relaxed),
        capped_by_count: UPLOAD_CAP_CAUSE[1].load(Ordering::Relaxed),
        capped_by_staging: UPLOAD_CAP_CAUSE[2].load(Ordering::Relaxed),
        window_capped_frames,
        capped_bytes_p50,
        uncapped_bytes_p50,
        capped_streak_max,
        window_bytes_total,
        ..UploadFrames::default()
    };
    if bytes.is_empty() {
        return out;
    }
    bytes.sort_unstable();
    writes.sort_unstable();
    let last = bytes.len() - 1;
    let at = |v: &[u64], i: usize| v.get(i.min(last)).copied().unwrap_or(0);
    out.bytes_p50 = at(&bytes, bytes.len() / 2);
    out.bytes_p95 = at(&bytes, bytes.len() * 95 / 100);
    out.bytes_max = at(&bytes, last);
    out.writes_p95 = at(&writes, writes.len() * 95 / 100);
    out.bytes_p99 = at(&bytes, bytes.len() * 99 / 100);
    out.writes_max = at(&writes, last);
    out.window_capped_share = window_capped_frames as f64 / bytes.len() as f64;
    out
}

/// Completed-job totals and frame seconds over the last `WINDOW` frames.
const WINDOW: usize = 120;
struct Ring {
    samples: [(u64, f32); WINDOW],
    next: usize,
    filled: usize,
}
static RING: Mutex<Ring> = Mutex::new(Ring { samples: [(0, 0.0); WINDOW], next: 0, filled: 0 });

/// Send-to-complete samples (microseconds) for every chunk mesh job.
const JOB_WINDOW: usize = 256;
static JOB_RING: Mutex<EditRing> = Mutex::new(EditRing { micros: [0; JOB_WINDOW], next: 0, filled: 0 });
static JOBS_TIMED: AtomicU64 = AtomicU64::new(0);
static JOB_VIEW_MIN: AtomicU64 = AtomicU64::new(u64::MAX);
static JOB_VIEW_MAX: AtomicU64 = AtomicU64::new(0);
/// Send stamps keyed by job id; bounded by `cap` so dropped jobs cannot grow it.
static JOB_STAMPS: Mutex<std::collections::VecDeque<(u64, std::time::Instant)>> =
    Mutex::new(std::collections::VecDeque::new());
/// Send stamps dropped by the cap before their job completed; nonzero means
/// the job percentiles miss the slowest jobs. Cleared by the peak reset.
static JOB_STAMPS_EVICTED: AtomicU64 = AtomicU64::new(0);

pub(super) fn note_sent(job_id: u64, cap: usize) {
    JOBS_SENT.fetch_add(1, Ordering::Relaxed);
    let mut stamps = JOB_STAMPS.lock().unwrap_or_else(|e| e.into_inner());
    while stamps.len() >= cap.max(1) {
        if stamps.pop_front().is_some() {
            JOB_STAMPS_EVICTED.fetch_add(1, Ordering::Relaxed);
        }
    }
    stamps.push_back((job_id, std::time::Instant::now()));
}
pub(super) fn note_completed(job_id: u64) {
    JOBS_COMPLETED.fetch_add(1, Ordering::Relaxed);
    let stamp = {
        let mut stamps = JOB_STAMPS.lock().unwrap_or_else(|e| e.into_inner());
        stamps.iter().position(|(id, _)| *id == job_id).and_then(|i| stamps.remove(i))
    };
    let Some((_, sent)) = stamp else { return };
    let micros = u64::try_from(sent.elapsed().as_micros()).unwrap_or(u64::MAX);
    let view = u64::try_from(crate::render::render_distance_settings().view_distance_chunks).unwrap_or(0);
    JOB_VIEW_MIN.fetch_min(view, Ordering::Relaxed);
    JOB_VIEW_MAX.fetch_max(view, Ordering::Relaxed);
    JOBS_TIMED.fetch_add(1, Ordering::Relaxed);
    let mut ring = JOB_RING.lock().unwrap_or_else(|e| e.into_inner());
    let at = ring.next;
    ring.micros[at] = micros;
    ring.next = (at + 1) % JOB_WINDOW;
    ring.filled = (ring.filled + 1).min(JOB_WINDOW);
}
pub(super) fn note_lane_full() {
    LANE_FULL.fetch_add(1, Ordering::Relaxed);
}

/// Per-chunk stage stamps from first request to GPU install. Render-side
/// timing only; remeshes without a request stamp are never counted.
pub(super) struct StageStamps {
    request: std::time::Instant,
    generated: Option<std::time::Instant>,
    meshed: Option<std::time::Instant>,
}
pub(super) const STAGE_STAMP_CAP: usize = 4096;
const STAGE_WINDOW: usize = 512;
struct StageRing {
    /// Microseconds for generate, mesh and upload wait.
    us: [[u32; 3]; STAGE_WINDOW],
    /// Completion time of each row, microseconds since `first`.
    done_us: [u64; STAGE_WINDOW],
    first: Option<std::time::Instant>,
    next: usize,
    filled: usize,
}
static STAGE_RING: Mutex<StageRing> = Mutex::new(StageRing {
    us: [[0; 3]; STAGE_WINDOW], done_us: [0; STAGE_WINDOW], first: None, next: 0, filled: 0,
});
static STAGE_DROPPED: AtomicU64 = AtomicU64::new(0);
type StageMap = crate::fast_hash::FastMap<super::ChunkKey, StageStamps>;

pub(super) fn stamp_request(map: &mut StageMap, key: super::ChunkKey, at: std::time::Instant, cached: bool) {
    if map.contains_key(&key) {
        return;
    }
    if map.len() >= STAGE_STAMP_CAP {
        STAGE_DROPPED.fetch_add(map.len() as u64, Ordering::Relaxed);
        map.clear();
    }
    map.insert(key, StageStamps { request: at, generated: cached.then_some(at), meshed: None });
}
pub(super) fn stamp_generated(map: &mut StageMap, key: super::ChunkKey, at: std::time::Instant) {
    if let Some(s) = map.get_mut(&key) {
        s.generated.get_or_insert(at.max(s.request));
    }
}
pub(super) fn stamp_meshed(map: &mut StageMap, key: super::ChunkKey, at: std::time::Instant) {
    if let Some(s) = map.get_mut(&key)
        && let Some(generated) = s.generated
    {
        s.meshed.get_or_insert(at.max(generated));
    }
}
/// Called where a mesh is installed; records and forgets the chunk's stamps.
pub(super) fn stamp_uploaded(map: &mut StageMap, key: super::ChunkKey, at: std::time::Instant) {
    let Some(s) = map.remove(&key) else { return };
    let (Some(generated), Some(meshed)) = (s.generated, s.meshed) else { return };
    note_chunk_stages(s.request, generated, meshed, at.max(meshed));
}
fn note_chunk_stages(request: std::time::Instant, generated: std::time::Instant,
    meshed: std::time::Instant, uploaded: std::time::Instant) {
    let us = |a: std::time::Instant, b: std::time::Instant| {
        u32::try_from(b.saturating_duration_since(a).as_micros()).unwrap_or(u32::MAX)
    };
    let row = [us(request, generated), us(generated, meshed), us(meshed, uploaded)];
    let mut ring = STAGE_RING.lock().unwrap_or_else(|e| e.into_inner());
    let first = *ring.first.get_or_insert(uploaded);
    let at = ring.next;
    ring.us[at] = row;
    ring.done_us[at] = u64::try_from(uploaded.saturating_duration_since(first).as_micros()).unwrap_or(u64::MAX);
    ring.next = (at + 1) % STAGE_WINDOW;
    ring.filled = (ring.filled + 1).min(STAGE_WINDOW);
}

#[derive(Clone, Copy, Default)]
pub struct StagePercentiles {
    pub p50: f64,
    pub p95: f64,
}
#[derive(Clone, Copy, Default)]
pub struct ChunkStages {
    pub generate_ms: StagePercentiles,
    pub mesh_ms: StagePercentiles,
    pub upload_wait_ms: StagePercentiles,
    pub total_ms: StagePercentiles,
    pub chunks_per_s: f64,
    pub ring_fill: usize,
    pub ring_size: usize,
    pub generate_samples: usize,
    pub dropped: u64,
    /// Milliseconds since the newest ring row completed; None while empty.
    /// Lets a post-teleport read tell fresh samples from stale ones.
    pub last_sample_age_ms: Option<f64>,
}
fn stage_percentiles(mut v: Vec<u64>) -> StagePercentiles {
    if v.is_empty() {
        return StagePercentiles::default();
    }
    v.sort_unstable();
    let n = v.len();
    let pick = |p: usize| v.get((n * p / 100).min(n - 1)).copied().unwrap_or(0) as f64 / 1000.0;
    StagePercentiles { p50: pick(50), p95: pick(95) }
}
/// Stage percentiles over the last completed chunks (nearest rank).
pub fn chunk_stages() -> ChunkStages {
    let (rows, span, last_sample_age_ms): (Vec<[u32; 3]>, u64, Option<f64>) = {
        let ring = STAGE_RING.lock().unwrap_or_else(|e| e.into_inner());
        let start = (ring.next + STAGE_WINDOW - ring.filled) % STAGE_WINDOW;
        let rows = (0..ring.filled).map(|i| ring.us[(start + i) % STAGE_WINDOW]).collect();
        let last = (ring.next + STAGE_WINDOW - 1) % STAGE_WINDOW;
        let span = if ring.filled < 2 { 0 } else {
            ring.done_us[last].saturating_sub(ring.done_us[start])
        };
        let age = ring.first.filter(|_| ring.filled > 0).map(|first| {
            let done = first + std::time::Duration::from_micros(ring.done_us[last]);
            std::time::Instant::now().saturating_duration_since(done).as_secs_f64() * 1000.0
        });
        (rows, span, age)
    };
    let col = |i: usize| rows.iter().map(|r| u64::from(r[i])).collect::<Vec<_>>();
    let generate: Vec<u64> = col(0).into_iter().filter(|&g| g > 0).collect();
    let generate_samples = generate.len();
    ChunkStages {
        generate_ms: stage_percentiles(generate),
        mesh_ms: stage_percentiles(col(1)),
        upload_wait_ms: stage_percentiles(col(2)),
        total_ms: stage_percentiles(rows.iter().map(|r| r.iter().map(|&x| u64::from(x)).sum()).collect()),
        chunks_per_s: if span == 0 { 0.0 } else { (rows.len() - 1) as f64 * 1e6 / span as f64 },
        ring_fill: rows.len(),
        ring_size: STAGE_WINDOW,
        generate_samples,
        dropped: STAGE_DROPPED.load(Ordering::Relaxed),
        last_sample_age_ms,
    }
}

/// Edit-to-visible samples: microseconds from the first note of a player
/// edit to the GPU install of its rebuilt mesh. Render-side timing only.
const EDIT_WINDOW: usize = 256;
struct EditRing {
    micros: [u64; EDIT_WINDOW],
    next: usize,
    filled: usize,
}
static EDIT_RING: Mutex<EditRing> = Mutex::new(EditRing { micros: [0; EDIT_WINDOW], next: 0, filled: 0 });
static EDITS_SUPERSEDED: AtomicU64 = AtomicU64::new(0);
static EDITS_RECORDED: AtomicU64 = AtomicU64::new(0);

/// Smallest and largest view distance (chunks) in force when ring samples were
/// taken, so a short-view and a maximum-view run cannot mix unnoticed.
static SAMPLE_VIEW_MIN: AtomicU64 = AtomicU64::new(u64::MAX);
static SAMPLE_VIEW_MAX: AtomicU64 = AtomicU64::new(0);

pub(super) fn note_edit_visible(micros: u64) {
    let view = u64::try_from(crate::render::render_distance_settings().view_distance_chunks).unwrap_or(0);
    SAMPLE_VIEW_MIN.fetch_min(view, Ordering::Relaxed);
    SAMPLE_VIEW_MAX.fetch_max(view, Ordering::Relaxed);
    EDITS_RECORDED.fetch_add(1, Ordering::Relaxed);
    let mut ring = EDIT_RING.lock().unwrap_or_else(|e| e.into_inner());
    let at = ring.next;
    ring.micros[at] = micros;
    ring.next = (at + 1) % EDIT_WINDOW;
    ring.filled = (ring.filled + 1).min(EDIT_WINDOW);
}
/// Stamp-to-first-dispatch wait of each shown edit, so p95 splits into queue
/// wait and mesh/upload time. Render-side only; cleared with the edit ring.
static EDIT_QUEUE_RING: Mutex<EditRing> = Mutex::new(EditRing { micros: [0; EDIT_WINDOW], next: 0, filled: 0 });
static EDITS_QUEUE_RECORDED: AtomicU64 = AtomicU64::new(0);
pub(super) fn note_edit_queue_wait(micros: u64) {
    EDITS_QUEUE_RECORDED.fetch_add(1, Ordering::Relaxed);
    let mut ring = EDIT_QUEUE_RING.lock().unwrap_or_else(|e| e.into_inner());
    let at = ring.next;
    ring.micros[at] = micros;
    ring.next = (at + 1) % EDIT_WINDOW;
    ring.filled = (ring.filled + 1).min(EDIT_WINDOW);
}
/// Lane-full hits of shown edits; cleared with the edit ring.
static EDITS_LANE_BLOCKED: AtomicU64 = AtomicU64::new(0);
static EDIT_LANE_FULL_HITS: AtomicU64 = AtomicU64::new(0);
pub(super) fn note_edit_lane_hits(hits: u16) {
    if hits > 0 {
        EDITS_LANE_BLOCKED.fetch_add(1, Ordering::Relaxed);
        EDIT_LANE_FULL_HITS.fetch_add(u64::from(hits), Ordering::Relaxed);
    }
}
/// An already-pending edited chunk was dirtied again; its first stamp stays.
pub(super) fn note_edit_superseded() {
    EDITS_SUPERSEDED.fetch_add(1, Ordering::Relaxed);
}
/// Edit marks removed before their mesh was shown (mark cap or expiry), so
/// they never reach the ring; a nonzero count means p95 is survivor-biased.
static EDITS_DROPPED: AtomicU64 = AtomicU64::new(0);
pub(super) fn note_edits_dropped(count: usize) {
    EDITS_DROPPED.fetch_add(count as u64, Ordering::Relaxed);
}
/// Edit marks still waiting for their mesh and the age of the oldest, sampled
/// at each edit dispatch; a nonzero count means the ring is not final yet.
static EDITS_PENDING: AtomicU64 = AtomicU64::new(0);
static OLDEST_PENDING_MICROS: AtomicU64 = AtomicU64::new(0);
pub(super) fn note_edits_pending(count: usize, oldest_micros: u64) {
    EDITS_PENDING.store(count as u64, Ordering::Relaxed);
    OLDEST_PENDING_MICROS.store(oldest_micros, Ordering::Relaxed);
}
/// Clears the edit-to-visible ring and the superseded count so a short-view
/// run and a maximum-view run can be read separately. Render-side only.
pub fn reset_edit_latency() {
    let mut ring = EDIT_RING.lock().unwrap_or_else(|e| e.into_inner());
    ring.next = 0;
    ring.filled = 0;
    drop(ring);
    {
        let mut queue = EDIT_QUEUE_RING.lock().unwrap_or_else(|e| e.into_inner());
        queue.next = 0;
        queue.filled = 0;
    }
    EDITS_QUEUE_RECORDED.store(0, Ordering::Relaxed);
    EDITS_SUPERSEDED.store(0, Ordering::Relaxed);
    EDITS_DROPPED.store(0, Ordering::Relaxed);
    EDITS_RECORDED.store(0, Ordering::Relaxed);
    EDITS_LANE_BLOCKED.store(0, Ordering::Relaxed);
    EDIT_LANE_FULL_HITS.store(0, Ordering::Relaxed);
    SAMPLE_VIEW_MIN.store(u64::MAX, Ordering::Relaxed);
    SAMPLE_VIEW_MAX.store(0, Ordering::Relaxed);
}

/// View distance range (chunks) over the current ring samples; `None` when
/// no sample has been taken since start or the last reset.
fn sample_view_range() -> Option<(u64, u64)> {
    let (lo, hi) = (SAMPLE_VIEW_MIN.load(Ordering::Relaxed), SAMPLE_VIEW_MAX.load(Ordering::Relaxed));
    (lo <= hi).then_some((lo, hi))
}

#[derive(Clone, Copy, Default)]
pub struct EditLatencyMs {
    pub p50: f64,
    pub p95: f64,
    pub max: f64,
    pub samples: u64,
    /// Third percentile alongside p50/p95, for the CPU intake's p99 column.
    pub p99: f64,
    /// Samples recorded since start or the last reset, including ones the
    /// 256-sample ring has overwritten; above `samples` means it wrapped.
    pub recorded: u64,
}

fn edit_latency() -> EditLatencyMs {
    ring_latency(&EDIT_RING, EDITS_RECORDED.load(Ordering::Relaxed))
}

/// Mesh job send-to-complete percentiles since start or the last peak reset.
fn job_latency() -> EditLatencyMs {
    ring_latency(&JOB_RING, JOBS_TIMED.load(Ordering::Relaxed))
}

fn ring_latency(source: &Mutex<EditRing>, recorded: u64) -> EditLatencyMs {
    let mut sorted: Vec<u64> = {
        let ring = source.lock().unwrap_or_else(|e| e.into_inner());
        let start = (ring.next + EDIT_WINDOW - ring.filled) % EDIT_WINDOW;
        (0..ring.filled).map(|i| ring.micros[(start + i) % EDIT_WINDOW]).collect()
    };
    if sorted.is_empty() {
        return EditLatencyMs { recorded, ..EditLatencyMs::default() };
    }
    sorted.sort_unstable();
    let last = sorted.len() - 1;
    let ms = |i: usize| sorted.get(i.min(last)).copied().unwrap_or(0) as f64 / 1000.0;
    EditLatencyMs {
        p50: ms(sorted.len() / 2),
        p95: ms(sorted.len() * 95 / 100),
        max: ms(last),
        samples: sorted.len() as u64,
        p99: ms(sorted.len() * 99 / 100),
        recorded,
    }
}

static LAST_FRAME: Mutex<Option<std::time::Instant>> = Mutex::new(None);
static ARENA_FILL: Mutex<super::arena::ArenaFill> = Mutex::new(super::arena::ArenaFill {
    capacity_bytes: 0, live_bytes: 0, free_bytes: 0, free_runs: 0, largest_free_bytes: 0,
});

/// Called once per frame with the mesh arena's fill readout. Read-only.
pub(super) fn update_arena(fill: super::arena::ArenaFill) {
    *ARENA_FILL.lock().unwrap_or_else(|e| e.into_inner()) = fill;
    ARENA_PEAK_CAPACITY.fetch_max(fill.capacity_bytes, Ordering::Relaxed);
    ARENA_PEAK_LIVE.fetch_max(fill.live_bytes, Ordering::Relaxed);
    // Non-negative f64 bit patterns order the same as the values.
    ARENA_PEAK_FRAG_BITS.fetch_max(fill.fragmentation().to_bits(), Ordering::Relaxed);
}

/// Highest arena capacity, live bytes and fragmentation seen since the last
/// backlog peak reset, so a fly run reads its own worst case. Read-only.
static ARENA_PEAK_CAPACITY: AtomicU64 = AtomicU64::new(0);
static ARENA_PEAK_LIVE: AtomicU64 = AtomicU64::new(0);
static ARENA_PEAK_FRAG_BITS: AtomicU64 = AtomicU64::new(0);

/// Peak mesh arena readings since the last reset.
#[derive(Clone, Copy, Debug, Default)]
pub struct ArenaPeak {
    pub capacity_bytes: u64,
    pub live_bytes: u64,
    pub fragmentation: f64,
}

pub fn arena_peak() -> ArenaPeak {
    ArenaPeak {
        capacity_bytes: ARENA_PEAK_CAPACITY.load(Ordering::Relaxed),
        live_bytes: ARENA_PEAK_LIVE.load(Ordering::Relaxed),
        fragmentation: f64::from_bits(ARENA_PEAK_FRAG_BITS.load(Ordering::Relaxed)),
    }
}

fn reset_arena_peak() {
    ARENA_PEAK_CAPACITY.store(0, Ordering::Relaxed);
    ARENA_PEAK_LIVE.store(0, Ordering::Relaxed);
    ARENA_PEAK_FRAG_BITS.store(0, Ordering::Relaxed);
}

/// Latest mesh arena fill readout (zeros before the first streamed frame).
pub fn arena_fill() -> super::arena::ArenaFill {
    *ARENA_FILL.lock().unwrap_or_else(|e| e.into_inner())
}

/// Called once per frame with the current byte readings. Render-side timing
/// only; simulation never reads these counters.
pub(super) fn update_frame(budget_used: usize, cache_bytes: usize, fading_bytes: usize, backlog: usize) {
    let frame_s = {
        let now = std::time::Instant::now();
        let mut last = LAST_FRAME.lock().unwrap_or_else(|e| e.into_inner());
        let dt = last.map_or(0.0, |t| now.duration_since(t).as_secs_f32());
        *last = Some(now);
        dt
    };
    BUDGET_USED.store(budget_used as u64, Ordering::Relaxed);
    CACHE_BYTES.store(cache_bytes as u64, Ordering::Relaxed);
    FADING_BYTES.store(fading_bytes as u64, Ordering::Relaxed);
    BACKLOG.store(backlog as u64, Ordering::Relaxed);
    PEAK_BACKLOG.fetch_max(backlog as u64, Ordering::Relaxed);
    let frame = FRAMES.fetch_add(1, Ordering::Relaxed).saturating_add(1);
    if backlog > 0 {
        LAST_BUSY_FRAME.store(frame, Ordering::Relaxed);
    }
    let completed = JOBS_COMPLETED.load(Ordering::Relaxed);
    let mut ring = RING.lock().unwrap_or_else(|e| e.into_inner());
    let at = ring.next;
    ring.samples[at] = (completed, frame_s.max(0.0));
    ring.next = (at + 1) % WINDOW;
    ring.filled = (ring.filled + 1).min(WINDOW);
}

pub struct StreamingSnapshot {
    pub budget_used: u64,
    pub budget_mib: u64,
    pub cache_bytes: u64,
    pub fading_bytes: u64,
    pub jobs_sent: u64,
    pub jobs_completed: u64,
    pub lane_full_rejections: u64,
    pub backlog: u64,
    pub peak_backlog: u64,
    pub planning_peak: u64,
    /// Cumulative mesh budget waits (measurement only).
    pub mesh_waits: super::mesh_budget::MeshWaitStats,
    pub frames: u64,
    pub jobs_per_s: f64,
    pub edit_latency_ms: EditLatencyMs,
    pub edits_superseded: u64,
    /// Stamp-to-first-dispatch part of `edit_latency_ms` (queue wait only).
    pub edit_queue_ms: EditLatencyMs,
    pub edits_dropped: u64,
    pub edits_pending: u64,
    pub oldest_pending_edit_ms: f64,
    pub edit_sample_view_chunks: Option<(u64, u64)>,
    /// Shown edits that found the mesh lane full at least once before dispatch,
    /// and the total lane-full hits across them.
    pub edits_lane_blocked: u64,
    pub edit_lane_full_hits: u64,
    /// Frames since the backlog was last nonzero; `None` if never busy since
    /// start or the last peak reset. 0 means still busy on the latest frame.
    pub frames_since_backlog: Option<u64>,
    /// Lane-full rejections since start or the last peak reset.
    pub lane_full_since_reset: u64,
    /// Every mesh job's send-to-complete time; cleared by the peak reset.
    pub job_ms_p50: f64,
    pub job_ms_p95: f64,
    pub job_ms_max: f64,
    pub job_samples: u64,
    pub job_ms_p99: f64,
    /// Jobs timed since the reset, including ones the ring overwrote.
    pub job_recorded: u64,
    pub job_stamps_evicted: u64,
    pub job_sample_view_chunks: Option<(u64, u64)>,
    /// Streamed frames in which a stage stopped on its time cap.
    pub stage_cap_frames: u64,
    /// Cave visibility walks started, cut by the time budget, cut by the cone
    /// limit, and cells dequeued by the latest walk.
    pub occlusion_walks: u64,
    pub occlusion_walks_time_cut: u64,
    pub occlusion_walks_cell_cut: u64,
    pub occlusion_cells_visited_last: u64,
    pub occlusion_walk_budget_us: u32,
    /// Topology rebuilds that skipped cave culling because the box was too large.
    pub occlusion_oversize_boxes: u64,
}

/// Pending band request: the near radius in voxels as f32 bits; 0 = none.
/// Set by the `residency` inspect section, served once by the next streamed
/// frame, so the per-chunk walk never runs unless somebody asked.
static BAND_REQUEST_BITS: AtomicU64 = AtomicU64::new(0);
static BAND_SUMMARY: Mutex<Option<BandSummary>> = Mutex::new(None);

/// Count, total, mean and p95 bytes for one kind of per-chunk storage in one band.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BandStat {
    pub chunks: u64,
    pub total: u64,
    pub mean: f64,
    pub p95: u64,
}

/// Per-chunk bytes split into chunks near the streaming center and beyond.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BandSummary {
    pub near_voxels: f32,
    pub frame: u64,
    pub voxel: [BandStat; 2],
    pub mesh: [BandStat; 2],
    pub arena: [BandStat; 2],
    /// Visible-set radius (chunks) and whether it had reached view distance
    /// when served, so readings at two view distances can be told apart.
    pub expansion_radius_chunks: i32,
    pub fully_expanded: bool,
    /// View distance setting (chunks) when served; a reading taken before a
    /// live view-distance change shows the old value here.
    pub view_distance_chunks: i32,
}

/// Asks the streamer for a band summary on its next frame. Read-only.
pub fn request_residency_bands(near_voxels: f32) {
    let near = if near_voxels.is_finite() && near_voxels > 0.0 { near_voxels } else { 64.0 };
    BAND_REQUEST_BITS.store(u64::from(near.to_bits()), Ordering::Relaxed);
}

/// Latest served band summary; `None` before any streamed frame served one.
pub fn residency_bands() -> Option<BandSummary> {
    *BAND_SUMMARY.lock().unwrap_or_else(|e| e.into_inner())
}

/// Nearest-rank p95 of the sizes (sorts in place); zeros for an empty band.
pub(super) fn band_stat(sizes: &mut [u64]) -> BandStat {
    if sizes.is_empty() {
        return BandStat::default();
    }
    sizes.sort_unstable();
    let total = sizes.iter().fold(0u64, |a, &b| a.saturating_add(b));
    let n = sizes.len();
    let rank = (n * 95).div_ceil(100).clamp(1, n);
    let p95 = sizes.get(rank - 1).copied().unwrap_or(0);
    BandStat { chunks: n as u64, total, mean: total as f64 / n as f64, p95 }
}

/// Serves a pending band request from the cache; no-op without one.
/// Reads sizes only and changes no residency or mesh state.
pub(super) fn serve_band_request(cache: &super::ChunkCache) {
    let bits = BAND_REQUEST_BITS.swap(0, Ordering::Relaxed);
    if bits == 0 {
        return;
    }
    let near_voxels = f32::from_bits(bits as u32);
    let center = cache.center_chunk;
    let size = super::CHUNK_SIZE as f32;
    let is_near = |coord: glam::IVec3| ((coord - center).as_vec3() * size).length() <= near_voxels;
    let mut voxel: [Vec<u64>; 2] = [Vec::new(), Vec::new()];
    for (&coord, source) in &cache.cpu_chunks {
        voxel[usize::from(!is_near(coord))].push(source.allocation_bytes() as u64);
    }
    let mut mesh: [Vec<u64>; 2] = [Vec::new(), Vec::new()];
    let mut arena: [Vec<u64>; 2] = [Vec::new(), Vec::new()];
    for (&coord, gpu) in &cache.gpu_meshes {
        let band = usize::from(!is_near(coord));
        mesh[band].push(gpu.bytes as u64);
        if let Some(lease) = &gpu.alloc {
            let r = lease.range();
            arena[band].push(r.vertex_bytes.saturating_add(r.index_bytes));
        }
    }
    let [vn, vf] = &mut voxel;
    let [mn, mf] = &mut mesh;
    let [an, af] = &mut arena;
    let summary = BandSummary {
        near_voxels,
        frame: FRAMES.load(Ordering::Relaxed),
        voxel: [band_stat(vn), band_stat(vf)],
        mesh: [band_stat(mn), band_stat(mf)],
        arena: [band_stat(an), band_stat(af)],
        expansion_radius_chunks: cache.expansion_radius,
        fully_expanded: cache.fully_expanded,
        view_distance_chunks: i32::try_from(crate::render::render_distance_settings().view_distance_chunks)
            .unwrap_or(i32::MAX),
    };
    *BAND_SUMMARY.lock().unwrap_or_else(|e| e.into_inner()) = Some(summary);
}

pub fn streaming_snapshot() -> StreamingSnapshot {
    let jobs_per_s = {
        let ring = RING.lock().unwrap_or_else(|e| e.into_inner());
        if ring.filled < 2 {
            0.0
        } else {
            let newest = (ring.next + WINDOW - 1) % WINDOW;
            let oldest = (ring.next + WINDOW - ring.filled) % WINDOW;
            // Time from the oldest sample to the newest excludes the oldest frame.
            let mut seconds = 0.0f64;
            let mut i = (oldest + 1) % WINDOW;
            for _ in 1..ring.filled {
                seconds += f64::from(ring.samples[i].1);
                i = (i + 1) % WINDOW;
            }
            let jobs = ring.samples[newest].0.saturating_sub(ring.samples[oldest].0);
            if seconds > 0.0 { jobs as f64 / seconds } else { 0.0 }
        }
    };
    let jobs = job_latency();
    let (job_lo, job_hi) = (JOB_VIEW_MIN.load(Ordering::Relaxed), JOB_VIEW_MAX.load(Ordering::Relaxed));
    let walks = super::occlusion::walk_counters();
    StreamingSnapshot {
        job_ms_p50: jobs.p50,
        job_ms_p95: jobs.p95,
        job_ms_max: jobs.max,
        job_samples: jobs.samples,
        job_ms_p99: jobs.p99,
        job_recorded: jobs.recorded,
        job_stamps_evicted: JOB_STAMPS_EVICTED.load(Ordering::Relaxed),
        job_sample_view_chunks: (job_lo <= job_hi).then_some((job_lo, job_hi)),
        budget_used: BUDGET_USED.load(Ordering::Relaxed),
        budget_mib: super::mesh_budget_mib() as u64,
        cache_bytes: CACHE_BYTES.load(Ordering::Relaxed),
        fading_bytes: FADING_BYTES.load(Ordering::Relaxed),
        jobs_sent: JOBS_SENT.load(Ordering::Relaxed),
        jobs_completed: JOBS_COMPLETED.load(Ordering::Relaxed),
        lane_full_rejections: LANE_FULL.load(Ordering::Relaxed),
        backlog: BACKLOG.load(Ordering::Relaxed),
        peak_backlog: PEAK_BACKLOG.load(Ordering::Relaxed),
        planning_peak: super::mesh_planning_peak() as u64,
        mesh_waits: super::mesh_budget::mesh_wait_stats(),
        frames: FRAMES.load(Ordering::Relaxed),
        jobs_per_s,
        edit_latency_ms: edit_latency(),
        edits_superseded: EDITS_SUPERSEDED.load(Ordering::Relaxed),
        edit_queue_ms: ring_latency(&EDIT_QUEUE_RING, EDITS_QUEUE_RECORDED.load(Ordering::Relaxed)),
        edits_dropped: EDITS_DROPPED.load(Ordering::Relaxed),
        edits_pending: EDITS_PENDING.load(Ordering::Relaxed),
        oldest_pending_edit_ms: OLDEST_PENDING_MICROS.load(Ordering::Relaxed) as f64 / 1000.0,
        edit_sample_view_chunks: sample_view_range(),
        edits_lane_blocked: EDITS_LANE_BLOCKED.load(Ordering::Relaxed),
        edit_lane_full_hits: EDIT_LANE_FULL_HITS.load(Ordering::Relaxed),
        frames_since_backlog: match LAST_BUSY_FRAME.load(Ordering::Relaxed) {
            0 => None,
            busy => Some(FRAMES.load(Ordering::Relaxed).saturating_sub(busy)),
        },
        lane_full_since_reset: LANE_FULL.load(Ordering::Relaxed)
            .saturating_sub(LANE_FULL_AT_RESET.load(Ordering::Relaxed)),
        stage_cap_frames: super::frame_pace::stage_cap_frames(),
        occlusion_walks: walks[0],
        occlusion_walks_time_cut: walks[1],
        occlusion_walks_cell_cut: walks[2],
        occlusion_cells_visited_last: walks[3],
        occlusion_walk_budget_us: super::occlusion::walk_budget_micros(),
        occlusion_oversize_boxes: super::occlusion::oversize_boxes(),
    }
}
