//! Per-frame streaming budgets measured against frame time.
//!
//! Scheduling, meshing and upload limits are counts per frame. At 60 fps that
//! is hundreds of chunks a second; on a slow GPU at 5 fps the same limits let
//! through a twelfth as many, so moving terrain stayed full of holes (measured
//! on an Intel UHD 770: 18-46 near chunks missing every frame in the orbit
//! benchmark). Scaling the limits by the frame interval keeps chunks per
//! second close to constant down to 15 fps, while a 60 fps frame is unchanged.
//!
//! Completion/upload cap (ENG-REN-780M-03). Hypothesis: on integrated devices
//! with shared memory (Radeon 780M), frame-thread stalls come from draining
//! every finished mesh in one frame. Completion, GPU upload allocation and
//! mesh-budget release all land together after traversal or reentry.
//! `completion_cap` is a ceiling, not a quota: 16 per 60 fps frame, scaled
//! like the other limits, at least 1 so the queue always drains, and never
//! more than 64 however slow the frame. Leftover meshes wait in the existing
//! completion queue without blocking. Their mesh bytes stay accounted until
//! upload, so memory cannot grow; planner permits are already released by
//! then. Remaining hookup: the drain loop in `streaming.rs`.
//!
//! Capture plan, not yet run: fixture is the orbit benchmark plus a
//! traversal/reentry run, both with --benchmark-warmup=17
//! --benchmark-duration=10. Hardware: Radeon 780M. Budget: 160 MiB mesh
//! minimum. Record frame.stream_ms p95/p99, completions per frame and queue
//! depth before and after. No speedup is claimed until a 780M run exists.
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

/// The frame interval the base budgets were tuned for.
const BASE_MS: f32 = 1000.0 / 60.0;
/// Highest multiplier: 15 fps and slower get four 60 fps frames of budget.
const MAX_SCALE: usize = 4;
/// Longer intervals are hitches or loading stalls, not a steady frame rate.
const HITCH_MS: f32 = 250.0;
/// Smoothing weight of the newest interval.
const WEIGHT: f32 = 0.1;

#[derive(Default)]
pub(super) struct FramePace {
    last: Option<Instant>,
    smoothed_ms: f32,
}

impl FramePace {
    /// Call once per streamed frame.
    pub(super) fn tick(&mut self) {
        if STAGE_HIT.swap(false, Ordering::Relaxed) {
            STAGE_CAP_FRAMES.fetch_add(1, Ordering::Relaxed);
        }
        let now = Instant::now();
        if let Some(last) = self.last.replace(now) {
            let ms = now.duration_since(last).as_secs_f32() * 1000.0;
            if ms.is_finite() && ms < HITCH_MS {
                self.smoothed_ms = if self.smoothed_ms == 0.0 {
                    ms
                } else {
                    self.smoothed_ms + (ms - self.smoothed_ms) * WEIGHT
                };
            }
        }
    }

    /// Budget multiplier for the current frame rate, 1 at 60 fps or faster.
    pub(super) fn scale(&self) -> usize {
        if capped() {
            return 1;
        }
        scale_for(self.smoothed_ms, if rate_budget() { WEAK_MAX_SCALE } else { MAX_SCALE })
    }

    /// Most finished meshes to complete and upload this frame. A ceiling, not
    /// a quota: stop early when the queue is empty and leave the rest queued.
    pub(super) fn completion_cap(&self) -> usize {
        stage_completions().saturating_mul(self.scale()).clamp(1, MAX_COMPLETIONS)
    }
}

/// Default completions per 60 fps frame.
const BASE_COMPLETIONS: usize = 16;
/// Hard ceiling, so slow frames (up to 16x scale) cannot grow the drain without limit.
const MAX_COMPLETIONS: usize = 64;
/// Default wall-time cap of one capped streaming loop.
const STAGE_BUDGET_MS: f32 = 3.0;
const MIN_STAGE_MS: f32 = 1.0;
const MAX_STAGE_MS: f32 = 8.0;

/// Live completion base; 0 means "not set yet, use the environment seed".
static COMPLETIONS: AtomicUsize = AtomicUsize::new(0);
/// Live stage budget as f32 bits; 0 means "not set yet, use the environment seed".
static STAGE_MS_BITS: AtomicU32 = AtomicU32::new(0);
/// Set when `stage_spent` returns true; folded into the counter once per frame.
static STAGE_HIT: AtomicBool = AtomicBool::new(false);
static STAGE_CAP_FRAMES: AtomicU64 = AtomicU64::new(0);

fn env_completions() -> usize {
    static SEED: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *SEED.get_or_init(|| {
        std::env::var("AXIOM_STREAM_COMPLETIONS").ok().and_then(|v| v.trim().parse::<usize>().ok())
            .map_or(BASE_COMPLETIONS, |n| n.clamp(1, MAX_COMPLETIONS))
    })
}

fn env_stage_ms() -> f32 {
    static SEED: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *SEED.get_or_init(|| {
        std::env::var("AXIOM_STREAM_STAGE_MS").ok().and_then(|v| v.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite())
            .map_or(STAGE_BUDGET_MS, |v| v.clamp(MIN_STAGE_MS, MAX_STAGE_MS))
    })
}

/// Current completion base per 60 fps frame (1..=64, default 16).
pub(crate) fn stage_completions() -> usize {
    match COMPLETIONS.load(Ordering::Relaxed) {
        0 => env_completions(),
        n => n,
    }
}

/// Current stage wall-time cap in ms (1.0..=8.0, default 3.0).
pub(crate) fn stage_ms() -> f32 {
    match STAGE_MS_BITS.load(Ordering::Relaxed) {
        0 => env_stage_ms(),
        bits => f32::from_bits(bits),
    }
}

/// Live override of the stage limits; `None` returns each to its startup value.
pub(crate) fn set_stage(completions: Option<usize>, stage_ms: Option<f32>) {
    COMPLETIONS.store(completions.map_or(0, |n| n.clamp(1, MAX_COMPLETIONS)), Ordering::Relaxed);
    let bits = stage_ms.filter(|v| v.is_finite()).map_or(0, |v| v.clamp(MIN_STAGE_MS, MAX_STAGE_MS).to_bits());
    STAGE_MS_BITS.store(bits, Ordering::Relaxed);
}

/// Live quiet-source re-pack switch, default off (engine `cull` op `repack`).
static REPACK: AtomicBool = AtomicBool::new(false);
/// Last observed mesh sources: packed, dense, bytes; plus re-packs this session.
static SOURCES_PACKED: AtomicUsize = AtomicUsize::new(0);
static SOURCES_DENSE: AtomicUsize = AtomicUsize::new(0);
static SOURCES_BYTES: AtomicUsize = AtomicUsize::new(0);
static SOURCES_REPACKED: AtomicU64 = AtomicU64::new(0);

/// `None` leaves the switch unchanged.
pub(crate) fn set_repack(on: Option<bool>) {
    if let Some(on) = on { REPACK.store(on, Ordering::Relaxed); }
}
pub(crate) fn repack() -> bool { REPACK.load(Ordering::Relaxed) }
pub(crate) fn note_sources(packed: usize, dense: usize, bytes: usize, repacked: u64) {
    SOURCES_PACKED.store(packed, Ordering::Relaxed);
    SOURCES_DENSE.store(dense, Ordering::Relaxed);
    SOURCES_BYTES.store(bytes, Ordering::Relaxed);
    SOURCES_REPACKED.fetch_add(repacked, Ordering::Relaxed);
}
/// (packed, dense, repacked, bytes) of the resident mesh sources.
pub(crate) fn sources() -> (usize, usize, u64, usize) {
    (SOURCES_PACKED.load(Ordering::Relaxed), SOURCES_DENSE.load(Ordering::Relaxed),
        SOURCES_REPACKED.load(Ordering::Relaxed), SOURCES_BYTES.load(Ordering::Relaxed))
}

/// Streamed frames in which some stage stopped early on its time cap.
pub(crate) fn stage_cap_frames() -> u64 { STAGE_CAP_FRAMES.load(Ordering::Relaxed) }

/// `--upload-budget-kb=N` startup flag, parsed once: chunk mesh bytes staged per
/// 60 fps frame (scaled by the frame pace). 0 or absent keeps the count/geometry caps only.
pub(super) fn upload_budget_bytes() -> usize {
    upload_budget_effective_kib().saturating_mul(1024)
}
/// Budget the `low_power_terrain` preference applies (0 = none). Used only when the
/// slider and flag leave the budget off; never saved, so the slider value stays untouched.
static UPLOAD_BUDGET_PREF_KB: AtomicUsize = AtomicUsize::new(0);
pub(super) fn set_upload_budget_pref_kib(kib: usize) {
    UPLOAD_BUDGET_PREF_KB.store(kib.min(UPLOAD_BUDGET_MAX_KIB), Ordering::Relaxed);
}
/// Budget actually used by the drain: slider/flag value, else the adaptive
/// `--adaptive-upload-budget` cap, else the preference fallback.
pub(super) fn upload_budget_effective_kib() -> usize {
    match upload_budget_kib() {
        0 => match crate::render::frame_pacer::adaptive_upload_budget_kib() {
            0 => UPLOAD_BUDGET_PREF_KB.load(Ordering::Relaxed),
            kib => kib,
        },
        kib => kib,
    }
}
/// Live override from the settings slider; `usize::MAX` means "use the startup flag".
static UPLOAD_BUDGET_LIVE_KB: AtomicUsize = AtomicUsize::new(usize::MAX);
/// Largest live upload budget accepted (64 MiB per frame).
pub(super) const UPLOAD_BUDGET_MAX_KIB: usize = 64 * 1024;
/// Upload byte budget in KiB per 60 fps frame: the live value when set, else the flag.
pub(super) fn upload_budget_kib() -> usize {
    match UPLOAD_BUDGET_LIVE_KB.load(Ordering::Relaxed) {
        usize::MAX => upload_budget_launch().0,
        live => live,
    }
}
/// Startup flag value in KiB and which spelling set it, parsed once:
/// `--upload-budget-kb=N` or its alias `--terrain-upload-budget-kb=N`
/// (first match wins; `"none"` when absent, which keeps the old unlimited path).
pub(super) fn upload_budget_launch() -> (usize, &'static str) {
    static LAUNCH: std::sync::OnceLock<(usize, &'static str)> = std::sync::OnceLock::new();
    *LAUNCH.get_or_init(|| std::env::args()
        .find_map(|a| {
            let (v, flag) = if let Some(v) = a.strip_prefix("--upload-budget-kb=") { (v, "upload-budget-kb") }
                else if let Some(v) = a.strip_prefix("--terrain-upload-budget-kb=") { (v, "terrain-upload-budget-kb") }
                else { return None };
            v.trim().parse::<usize>().ok().map(|kb| (kb, flag))
        })
        .unwrap_or((0, "none")))
}
/// Sets the live budget (0 = off), clamped to `UPLOAD_BUDGET_MAX_KIB`.
pub(super) fn set_upload_budget_kib(kib: usize) {
    UPLOAD_BUDGET_LIVE_KB.store(kib.min(UPLOAD_BUDGET_MAX_KIB), Ordering::Relaxed);
}
/// True when the slider (not the startup flag) chose the budget.
pub(super) fn upload_budget_live() -> bool {
    UPLOAD_BUDGET_LIVE_KB.load(Ordering::Relaxed) != usize::MAX
}
static UPLOAD_BYTES_LAST: AtomicUsize = AtomicUsize::new(0);
static UPLOAD_DEFERRED: AtomicUsize = AtomicUsize::new(0);
static UPLOAD_DEFERRED_PEAK: AtomicUsize = AtomicUsize::new(0);
/// Records one upload drain: bytes staged and meshes the byte budget carried over.
pub(super) fn note_upload_budget(bytes: usize, deferred: usize) {
    UPLOAD_BYTES_LAST.store(bytes, Ordering::Relaxed);
    UPLOAD_DEFERRED.store(deferred, Ordering::Relaxed);
    UPLOAD_DEFERRED_PEAK.fetch_max(deferred, Ordering::Relaxed);
}
/// Byte-budget stop test shared by the live drain and `budget_check`: true when a
/// budget is set, something already staged, and this mesh would push the frame over.
pub(super) fn budget_over(byte_budget: usize, staged: usize, staged_bytes: usize, bytes: usize) -> bool {
    byte_budget != 0 && staged != 0 && staged_bytes.saturating_add(bytes) > byte_budget
}
/// Headless replay of the budgeted drain on a fixed nearest-first queue: 12 meshes of
/// 256 KiB, the first 2 within 64 m, at 1024 KiB vs 0, plus the aged pass after
/// `AGED_RUN_FRAMES` deferring drains. Uses `budget_over`, `aged_due` and the near
/// exemption; no counters touched, no GPU needed.
fn budget_check() -> serde_json::Value {
    const QUEUE: usize = 12;
    const MESH: usize = 256 * 1024;
    const NEAR: usize = 2;
    // `defer_run` = consecutive deferring drains before this one; the aged pass
    // lets one extra mesh through once per drain, as in the live path.
    let drain = |budget: usize, defer_run: usize| {
        let (mut staged, mut bytes, mut aged_used) = (0usize, 0usize, false);
        for index in 0..QUEUE {
            if budget_over(budget, staged, bytes, MESH) && index >= NEAR {
                if aged_used || !aged_due(defer_run) { break; }
                aged_used = true;
            }
            staged += 1;
            bytes += MESH;
        }
        (staged, QUEUE - staged, bytes)
    };
    let (staged, deferred, bytes) = drain(1024 * 1024, 0);
    let (uncapped, uncapped_deferred, _) = drain(0, 0);
    // Refilled queue drained every frame: frames before the aged pass starts.
    let (aged_staged, aged_deferred, _) = drain(1024 * 1024, AGED_RUN_FRAMES);
    let (pre_aged_staged, _, _) = drain(1024 * 1024, AGED_RUN_FRAMES - 1);
    let aged_first_frame = (0..=AGED_RUN_FRAMES * 2).find(|&run| drain(1024 * 1024, run).0 > staged);
    let pass = staged == 4 && deferred == 8 && uncapped == QUEUE && uncapped_deferred == 0
        && pre_aged_staged == 4 && aged_staged == 5 && aged_deferred == 7
        && aged_first_frame == Some(AGED_RUN_FRAMES);
    serde_json::json!({"budget_kib":1024,"queue":QUEUE,"mesh_kib":MESH / 1024,"staged":staged,
        "deferred":deferred,"staged_kib":bytes / 1024,"uncapped_staged":uncapped,
        "uncapped_deferred":uncapped_deferred,"pre_aged_staged":pre_aged_staged,
        "aged_staged":aged_staged,"aged_deferred":aged_deferred,"aged_first_frame":aged_first_frame,
        "pass":pass})
}
static UPLOAD_NEAR_EXEMPT: AtomicUsize = AtomicUsize::new(0);
/// Counts a mesh over the byte budget that still uploads because it lies
/// within 64 m of the centre chunk; returns `near` unchanged.
pub(super) fn note_near_exempt(near: bool) -> bool {
    if near { UPLOAD_NEAR_EXEMPT.fetch_add(1, Ordering::Relaxed); }
    near
}
/// Process-wide meshes that passed the byte budget through the 64 m exemption.
pub(super) fn upload_near_exempt() -> usize { UPLOAD_NEAR_EXEMPT.load(Ordering::Relaxed) }
/// `[upload_bytes_last_frame, upload_deferred, upload_deferred_peak, budget_bytes]`.
pub(super) fn upload_budget_counters() -> [usize; 4] {
    [UPLOAD_BYTES_LAST.load(Ordering::Relaxed), UPLOAD_DEFERRED.load(Ordering::Relaxed),
        UPLOAD_DEFERRED_PEAK.load(Ordering::Relaxed), upload_budget_bytes()]
}

/// Upload drain telemetry: frame count, peak drain time (µs), current and longest
/// run of consecutive frames that carried meshes over. Read-only, no behaviour change.
static DRAIN_FRAMES: AtomicUsize = AtomicUsize::new(0);
static DRAIN_PEAK_US: AtomicUsize = AtomicUsize::new(0);
static DEFER_RUN: AtomicUsize = AtomicUsize::new(0);
static DEFER_RUN_PEAK: AtomicUsize = AtomicUsize::new(0);
/// Records one drain's wall time and whether the byte budget deferred any mesh.
pub(super) fn note_upload_drain(ms: f32, deferred: usize) {
    DRAIN_FRAMES.fetch_add(1, Ordering::Relaxed);
    let us = if ms.is_finite() && ms > 0.0 { (ms * 1000.0).min(1.0e9) as usize } else { 0 };
    DRAIN_PEAK_US.fetch_max(us, Ordering::Relaxed);
    if let Ok(mut window) = DRAIN_WINDOW.lock() {
        let bytes = UPLOAD_BYTES_LAST.load(Ordering::Relaxed);
        window.push(us.min(u32::MAX as usize) as u32, bytes.min(u32::MAX as usize) as u32,
            upload_budget_bytes() != 0);
    }
    AGED_THIS_FRAME.store(false, Ordering::Relaxed);
    if us >= DRAIN_HITCH_US {
        DRAIN_HITCHES.fetch_add(1, Ordering::Relaxed);
        let run = DRAIN_HITCH_RUN.fetch_add(1, Ordering::Relaxed).saturating_add(1);
        DRAIN_HITCH_RUN_PEAK.fetch_max(run, Ordering::Relaxed);
    } else {
        DRAIN_HITCH_RUN.store(0, Ordering::Relaxed);
    }
    if deferred == 0 {
        DEFER_RUN.store(0, Ordering::Relaxed);
    } else {
        let run = DEFER_RUN.fetch_add(1, Ordering::Relaxed).saturating_add(1);
        DEFER_RUN_PEAK.fetch_max(run, Ordering::Relaxed);
    }
}
/// Drain wall time (µs) counted as an upload hitch; consecutive hitching
/// drains form a run. Read-only telemetry for the p95/p99 + hitch-run A/B.
const DRAIN_HITCH_US: usize = 4000;
static DRAIN_HITCHES: AtomicUsize = AtomicUsize::new(0);
static DRAIN_HITCH_RUN: AtomicUsize = AtomicUsize::new(0);
static DRAIN_HITCH_RUN_PEAK: AtomicUsize = AtomicUsize::new(0);
/// Consecutive deferring drains after which the byte budget lets one extra
/// mesh through per frame, so the carried-over ring cannot back up forever.
const AGED_RUN_FRAMES: usize = 60;
static AGED_THIS_FRAME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static AGED_PASSES: AtomicUsize = AtomicUsize::new(0);
/// Aging rule shared by the live drain and `budget_check`: true once the budget
/// has deferred for `AGED_RUN_FRAMES` drains in a row.
fn aged_due(defer_run: usize) -> bool { defer_run >= AGED_RUN_FRAMES }
/// True (once per drain) when the budget has deferred for `AGED_RUN_FRAMES`
/// drains in a row; only consulted on the opt-in byte budget path.
pub(super) fn aged_pass() -> bool {
    if !aged_due(DEFER_RUN.load(Ordering::Relaxed)) || AGED_THIS_FRAME.swap(true, Ordering::Relaxed) {
        return false;
    }
    AGED_PASSES.fetch_add(1, Ordering::Relaxed);
    true
}
/// Samples kept for the rolling upload-drain percentiles.
const DRAIN_WINDOW_LEN: usize = 256;
/// Fixed ring of the last drains: (wall µs, staged bytes). Read-only telemetry.
/// `on` marks drains that ran with the byte budget active (A/B in one session).
struct DrainWindow { us: [u32; DRAIN_WINDOW_LEN], bytes: [u32; DRAIN_WINDOW_LEN], on: [bool; DRAIN_WINDOW_LEN], next: usize, len: usize }
impl DrainWindow {
    fn push(&mut self, us: u32, bytes: u32, on: bool) {
        let slot = self.next % DRAIN_WINDOW_LEN;
        self.us[slot] = us;
        self.bytes[slot] = bytes;
        self.on[slot] = on;
        self.next = (slot + 1) % DRAIN_WINDOW_LEN;
        self.len = (self.len + 1).min(DRAIN_WINDOW_LEN);
    }
}
static DRAIN_WINDOW: std::sync::Mutex<DrainWindow> = std::sync::Mutex::new(DrainWindow {
    us: [0; DRAIN_WINDOW_LEN], bytes: [0; DRAIN_WINDOW_LEN], on: [false; DRAIN_WINDOW_LEN], next: 0, len: 0 });
/// 99th percentile (nearest rank) of the first `len` samples; 0 when empty.
fn p99(samples: &[u32]) -> u32 { percentile(samples, 99) }
/// Nearest-rank `pct` percentile; 0 when empty.
fn percentile(samples: &[u32], pct: usize) -> u32 {
    if samples.is_empty() { return 0; }
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    let rank = (sorted.len() * pct.min(100)).div_ceil(100).saturating_sub(1).min(sorted.len() - 1);
    sorted.get(rank).copied().unwrap_or(0)
}
/// p95 drain ms over the window, split `{all, on, off}` by budget state.
fn drain_window_p95() -> serde_json::Value {
    let Ok(window) = DRAIN_WINDOW.lock() else { return serde_json::Value::Null };
    let len = window.len.min(DRAIN_WINDOW_LEN);
    let pick = |want: Option<bool>| {
        let us: Vec<u32> = (0..len)
            .filter(|&slot| want.is_none() || window.on.get(slot).copied() == want)
            .map(|slot| window.us.get(slot).copied().unwrap_or(0))
            .collect();
        f64::from(percentile(&us, 95)) / 1000.0
    };
    serde_json::json!({"all":pick(None),"on":pick(Some(true)),"off":pick(Some(false))})
}
/// (window samples, p99 drain ms, p99 staged KiB) over the last `DRAIN_WINDOW_LEN` drains.
fn drain_window_p99() -> (usize, f64, f64) {
    let Ok(window) = DRAIN_WINDOW.lock() else { return (0, 0.0, 0.0) };
    let len = window.len.min(DRAIN_WINDOW_LEN);
    let us = window.us.get(..len).map_or(0, p99);
    let bytes = window.bytes.get(..len).map_or(0, p99);
    (len, f64::from(us) / 1000.0, f64::from(bytes) / 1024.0)
}
/// Window drains split by budget state: `{on, off}` each `{samples, p99_ms, p99_kib}`.
fn drain_window_ab() -> serde_json::Value {
    let Ok(window) = DRAIN_WINDOW.lock() else { return serde_json::Value::Null };
    let len = window.len.min(DRAIN_WINDOW_LEN);
    let side = |want: bool| {
        let mut us = Vec::with_capacity(len);
        let mut bytes = Vec::with_capacity(len);
        // Walk oldest to newest so hitch runs follow drain order; a drain of the
        // other budget state ends the run.
        let start = if len < DRAIN_WINDOW_LEN { 0 } else { window.next % DRAIN_WINDOW_LEN };
        let (mut hitches, mut run, mut run_peak) = (0usize, 0usize, 0usize);
        for i in 0..len {
            let slot = (start + i) % DRAIN_WINDOW_LEN;
            if window.on.get(slot).copied() == Some(want) {
                let sample = window.us.get(slot).copied().unwrap_or(0);
                us.push(sample);
                bytes.push(window.bytes.get(slot).copied().unwrap_or(0));
                if sample as usize >= DRAIN_HITCH_US {
                    hitches += 1;
                    run += 1;
                    run_peak = run_peak.max(run);
                } else {
                    run = 0;
                }
            } else {
                run = 0;
            }
        }
        let p99_us = p99(&us);
        let p95_us = percentile(&us, 95);
        (serde_json::json!({"samples":us.len(),"p99_ms":f64::from(p99_us) / 1000.0,
            "p95_ms":f64::from(p95_us) / 1000.0,
            "hitch_share":if us.is_empty() { 0.0 } else { hitches as f64 / us.len() as f64 },
            "p99_kib":f64::from(p99(&bytes)) / 1024.0,"hitches":hitches,"hitch_run_peak":run_peak}),
            us.len(), p99_us, p95_us)
    };
    let (on, on_samples, on_us, on_p95) = side(true);
    let (off, off_samples, off_us, off_p95) = side(false);
    let (verdict, saving_ms) = drain_ab_verdict(on_samples, on_us, off_samples, off_us);
    let (p95_verdict, p95_saving_ms) = drain_ab_verdict(on_samples, on_p95, off_samples, off_p95);
    serde_json::json!({"on":on,"off":off,"verdict":verdict,"saving_ms":saving_ms,
        "p95_verdict":p95_verdict,"p95_saving_ms":p95_saving_ms,
        "min_samples":DRAIN_AB_MIN_SAMPLES})
}

/// Drains each budget side needs before `budget_ab.verdict` leaves `insufficient`.
const DRAIN_AB_MIN_SAMPLES: usize = 32;
/// Read-only verdict for the budget on/off drain A/B: `capped_cheaper` when the
/// budgeted p99 drain is lower, `uncapped_cheaper` when higher, `even` on a tie;
/// `saving_ms` is off minus on p99 (0 while `insufficient`).
fn drain_ab_verdict(on_samples: usize, on_us: u32, off_samples: usize, off_us: u32) -> (&'static str, f64) {
    if on_samples < DRAIN_AB_MIN_SAMPLES || off_samples < DRAIN_AB_MIN_SAMPLES {
        return ("insufficient", 0.0);
    }
    let saving_ms = (f64::from(off_us) - f64::from(on_us)) / 1000.0;
    let verdict = match on_us.cmp(&off_us) {
        std::cmp::Ordering::Less => "capped_cheaper",
        std::cmp::Ordering::Greater => "uncapped_cheaper",
        std::cmp::Ordering::Equal => "even",
    };
    (verdict, saving_ms)
}

/// Near (within 64 m) and outer bytes staged by the last drain, plus the
/// largest outer share seen. Read-only telemetry for the near-first A/B.
static SPLIT_NEAR_LAST: AtomicUsize = AtomicUsize::new(0);
static SPLIT_OUTER_LAST: AtomicUsize = AtomicUsize::new(0);
static SPLIT_OUTER_PEAK: AtomicUsize = AtomicUsize::new(0);
static SPLIT_NEAR_TOTAL: AtomicU64 = AtomicU64::new(0);
static SPLIT_OUTER_TOTAL: AtomicU64 = AtomicU64::new(0);
/// Records one drain's near/outer byte split; `near` is clamped to `total`.
pub(super) fn note_upload_split(near: usize, total: usize) {
    let near = near.min(total);
    let outer = total - near;
    SPLIT_NEAR_LAST.store(near, Ordering::Relaxed);
    SPLIT_OUTER_LAST.store(outer, Ordering::Relaxed);
    SPLIT_OUTER_PEAK.fetch_max(outer, Ordering::Relaxed);
    SPLIT_NEAR_TOTAL.fetch_add(near as u64, Ordering::Relaxed);
    SPLIT_OUTER_TOTAL.fetch_add(outer as u64, Ordering::Relaxed);
}

/// `{frames, peak_ms, window, p99_ms, p99_kib, deferred_run, deferred_run_peak, near/outer split}` for the `culling` inspect section.
pub(super) fn upload_drain_counters() -> serde_json::Value {
    let (window, p99_ms, p99_kib) = drain_window_p99();
    let near_total = SPLIT_NEAR_TOTAL.load(Ordering::Relaxed);
    let outer_total = SPLIT_OUTER_TOTAL.load(Ordering::Relaxed);
    let all = near_total.saturating_add(outer_total);
    let near_share = if all == 0 { 0.0 } else { near_total as f64 / all as f64 };
    serde_json::json!({"frames":DRAIN_FRAMES.load(Ordering::Relaxed),
        "near_kib_last":SPLIT_NEAR_LAST.load(Ordering::Relaxed) as f64 / 1024.0,
        "outer_kib_last":SPLIT_OUTER_LAST.load(Ordering::Relaxed) as f64 / 1024.0,
        "outer_kib_peak":SPLIT_OUTER_PEAK.load(Ordering::Relaxed) as f64 / 1024.0,
        "near_byte_share":near_share,
        "peak_ms":DRAIN_PEAK_US.load(Ordering::Relaxed) as f64 / 1000.0,
        "window":window,"p99_ms":p99_ms,"p99_kib":p99_kib,"budget_ab":drain_window_ab(),
        "budget_check":budget_check(),
        "deferred_run":DEFER_RUN.load(Ordering::Relaxed),
        "deferred_run_peak":DEFER_RUN_PEAK.load(Ordering::Relaxed),
        "aged_passes":AGED_PASSES.load(Ordering::Relaxed),"aged_run_frames":AGED_RUN_FRAMES,
        "p95_ms":drain_window_p95(),"hitch_ms":DRAIN_HITCH_US as f64 / 1000.0,
        "hitches":DRAIN_HITCHES.load(Ordering::Relaxed),
        "hitch_run":DRAIN_HITCH_RUN.load(Ordering::Relaxed),
        "hitch_run_peak":DRAIN_HITCH_RUN_PEAK.load(Ordering::Relaxed)})
}

/// Weak GPUs always use the per-second rate budget; AXIOM_STREAM_RATE=1 opts
/// every GPU in. Off by default for strong GPUs.
fn rate_budget() -> bool {
    static RATE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::low_spec::weak() || *RATE.get_or_init(|| std::env::var_os("AXIOM_STREAM_RATE").is_some_and(|v| v != "0"))
}

/// Weak GPUs keep chunks per second constant down to about 4 fps (rate budget,
/// bounded per frame by the 4 ms stage ceiling in `stage_spent`).
const WEAK_MAX_SCALE: usize = 16;

/// Debug switch: slow frames may not raise stream budgets above 1x (bounded
/// per-frame stream cost). On by default; AXIOM_STREAM_CAP=0 turns it off.
fn capped() -> bool {
    static CAPPED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CAPPED.get_or_init(|| std::env::var_os("AXIOM_STREAM_CAP").map_or(true, |v| v != "0"))
}

static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
static FRAME_START_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static SHARED_HIT_FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static SHARED_HIT_THIS_FRAME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
const SHARED_STAGE_MS: f32 = 4.0;

/// Saves the frame start for the shared stream deadline.
pub(super) fn begin_stream_frame() {
    let epoch = EPOCH.get_or_init(Instant::now);
    FRAME_START_NS.store(epoch.elapsed().as_nanos() as u64, Ordering::Relaxed);
    SHARED_HIT_THIS_FRAME.store(false, Ordering::Relaxed);
}

/// True when the switch is on and 4 ms have passed since `begin_stream_frame`.
fn shared_spent() -> bool {
    if !crate::world::systems::Systems::active().enabled("stream_shared_deadline") {
        return false;
    }
    let Some(epoch) = EPOCH.get() else { return false };
    let now = epoch.elapsed().as_nanos() as u64;
    let spent = (now.saturating_sub(FRAME_START_NS.load(Ordering::Relaxed)) as f32) / 1.0e6 >= SHARED_STAGE_MS;
    if spent && !SHARED_HIT_THIS_FRAME.swap(true, Ordering::Relaxed) {
        SHARED_HIT_FRAMES.fetch_add(1, Ordering::Relaxed);
    }
    spent
}

pub(super) fn shared_hit_frames() -> u64 { SHARED_HIT_FRAMES.load(Ordering::Relaxed) }

/// True once a capped stage has used its live budget (default 3 ms); always
/// false when the switch is off. The rate budget keeps its fixed 4 ms ceiling.
pub(super) fn stage_spent(start: Instant) -> bool {
    let shared = shared_spent();
    let spent = if shared {
        true
    } else if rate_budget() {
        start.elapsed().as_secs_f32() * 1000.0 >= 4.0
    } else {
        capped() && start.elapsed().as_secs_f32() * 1000.0 >= stage_ms()
    };
    if spent {
        STAGE_HIT.store(true, Ordering::Relaxed);
    }
    spent
}

fn scale_for(frame_ms: f32, max: usize) -> usize {
    if !frame_ms.is_finite() || frame_ms <= BASE_MS {
        return 1;
    }
    ((frame_ms / BASE_MS).floor() as usize).clamp(1, max)
}

