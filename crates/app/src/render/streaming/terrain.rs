//! Authoritative terrain generation shared with collision, picking and edits.
//! Bounded workers avoid a divergent GPU world generator.
use super::{
    ChunkKey, Gpu, MAX_GENERATING, apply_snapshot_edits_cubic,
};
use crate::mesh::GeneratedChunk;
use crate::world::{WorldSampleConfig, WorldSnapshot};
use glam::IVec3;
use std::collections::{HashMap, HashSet};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc,
};

struct Job {
    id: u64,
    key: ChunkKey,
    cfg: WorldSampleConfig,
    cancelled: Arc<AtomicBool>,
    seed_activity: bool,
    source: Option<Arc<super::ResidentChunk>>,
    /// Set by the worker before it checks `cancelled`; lets cancel-stale tell
    /// queued jobs (no buffers yet) from running ones.
    started: Arc<AtomicBool>,
}
struct Pending {
    key: ChunkKey,
    cancelled: Arc<AtomicBool>,
    seed_activity: bool,
    seed_only: bool,
    cached_seed_source: bool,
    /// Cancelled to make room for urgent near chunks; reported back as an
    /// empty result so the streamer requeues the key.
    stale: bool,
    /// Submit time of an ordinary job within `STALE_FAR_CHUNKS` of the player;
    /// measures near-chunk ready latency for the cancel-stale A/B.
    urgent_since: Option<std::time::Instant>,
    started: Arc<AtomicBool>,
    /// Cancelled stale before a worker started it: its admission slot and
    /// reservation are handed back at once instead of when it drains.
    reclaimed: bool,
}
/// Process-wide urgent ready latency since the override was last set:
/// [completed count, total microseconds, max microseconds].
static URGENT_READY: [std::sync::atomic::AtomicU64; 3] = [
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
];
/// [count, total_us, max_us] of urgent near chunks generated since the last
/// `set_cancel_stale`, plus [3] = far jobs reclaimed before a worker started them.
pub(crate) fn urgent_ready_latency() -> [u64; 4] {
    let [count, total, max] = [0, 1, 2].map(|i| URGENT_READY[i].load(Ordering::Relaxed));
    [count, total, max, RECLAIMED_STALE_TOTAL.load(Ordering::Relaxed)]
}
fn record_urgent_ready(since: std::time::Instant) {
    let us = u64::try_from(since.elapsed().as_micros()).unwrap_or(u64::MAX);
    URGENT_READY[0].fetch_add(1, Ordering::Relaxed);
    URGENT_READY[1].fetch_add(us, Ordering::Relaxed);
    URGENT_READY[2].fetch_max(us, Ordering::Relaxed);
    let bucket = usize::try_from(u64::BITS - us.leading_zeros()).unwrap_or(0).min(URGENT_HIST_BUCKETS - 1);
    URGENT_HIST[bucket].fetch_add(1, Ordering::Relaxed);
}
/// Log2 buckets of urgent ready latency: bucket b holds samples below 2^b us.
const URGENT_HIST_BUCKETS: usize = 32;
static URGENT_HIST: [std::sync::atomic::AtomicU64; URGENT_HIST_BUCKETS] =
    [const { std::sync::atomic::AtomicU64::new(0) }; URGENT_HIST_BUCKETS];
/// Upper bound (us, power of two) of the bucket holding the `per_mille`
/// quantile of urgent ready latency since the last reset; 0 with no samples.
fn urgent_ready_quantile_us(per_mille: u64) -> u64 {
    let counts: Vec<u64> = URGENT_HIST.iter().map(|c| c.load(Ordering::Relaxed)).collect();
    let total: u64 = counts.iter().sum();
    if total == 0 {
        return 0;
    }
    let rank = total.saturating_mul(per_mille).div_ceil(1000).max(1);
    let mut seen = 0u64;
    for (bucket, count) in counts.iter().enumerate() {
        seen = seen.saturating_add(*count);
        if seen >= rank {
            return 1u64.checked_shl(u32::try_from(bucket).unwrap_or(63)).unwrap_or(u64::MAX);
        }
    }
    u64::MAX
}
/// Chunk distance (Chebyshev) beyond which queued jobs may yield to urgent ones.
const STALE_FAR_CHUNKS: i32 = 4;
/// The `--terrain-cancel-stale` launch flag opts into cancelling far terrain
/// jobs while near chunks wait for admission. Off by default; the command line
/// is read once and cached.
pub(super) fn cancel_stale_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    match CANCEL_STALE_LIVE.load(Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => *ENABLED.get_or_init(|| std::env::args().skip(1).any(|a| a == "--terrain-cancel-stale")),
    }
}
/// `--terrain-ring-budget-ms <f32>` (or `=<f32>`) startup flag, read once: terrain GPU
/// stage budget for the adaptive outer fine-terrain ring cap. 0.0, absent or invalid
/// = off (the old path, every ring drawn). Clamped to 1000 ms.
/// A live override from the `terrain_cost_split` op wins over the launch flag.
pub(crate) fn terrain_ring_budget_ms() -> f32 {
    match RING_BUDGET_LIVE_BITS.load(Ordering::Relaxed) {
        u32::MAX => terrain_ring_budget_launch_ms(),
        bits => f32::from_bits(bits),
    }
}

/// Live ring budget (`u32::MAX` = follow the launch flag), as f32 bits.
static RING_BUDGET_LIVE_BITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);

/// Sets the live ring budget: `None` or a negative value follows the launch flag,
/// 0 turns the cap off, a positive value is the budget in ms (max 1000).
pub(crate) fn set_terrain_ring_budget_live(ms: Option<f32>) {
    let bits = match ms.filter(|v| v.is_finite() && *v >= 0.0) {
        None => u32::MAX,
        Some(v) => v.min(1000.0).to_bits(),
    };
    RING_BUDGET_LIVE_BITS.store(bits, Ordering::Relaxed);
}

/// True while a live ring budget replaces the launch flag.
pub(crate) fn terrain_ring_budget_live() -> bool {
    RING_BUDGET_LIVE_BITS.load(Ordering::Relaxed) != u32::MAX
}

/// The `--terrain-ring-budget-ms` launch value, read once (0 = off).
pub(crate) fn terrain_ring_budget_launch_ms() -> f32 {
    static MS: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *MS.get_or_init(|| {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let value = args.iter().enumerate().find_map(|(i, a)| match a.strip_prefix("--terrain-ring-budget-ms") {
            Some("") => args.get(i + 1).cloned(),
            Some(rest) => rest.strip_prefix('=').map(str::to_owned),
            None => None,
        });
        value.and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| v.is_finite() && *v > 0.0).map_or(0.0, |v| v.min(1000.0))
    })
}

/// `--terrain-cutout-range-m=<m>`: two-sided cutout (tuft) draws of the main
/// terrain list stop beyond this chunk-centre distance. 0 (default) = old path.
/// A live override from the `terrain_cost_split` op wins over the launch flag.
pub(crate) fn terrain_cutout_range_m() -> f32 {
    match CUTOUT_LIVE_BITS.load(Ordering::Relaxed) {
        u32::MAX => terrain_cutout_launch_m(),
        bits => f32::from_bits(bits),
    }
}

/// Live cutout range (`u32::MAX` = follow the launch flag), as f32 bits.
static CUTOUT_LIVE_BITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);

/// Sets the live cutout range: `None` or a negative value follows the launch flag,
/// 0 turns the cap off, a positive value caps at that many metres (max 100 km).
pub(crate) fn set_terrain_cutout_range_live(m: Option<f32>) {
    let bits = match m.filter(|v| v.is_finite() && *v >= 0.0) {
        None => u32::MAX,
        Some(v) => v.min(100_000.0).to_bits(),
    };
    CUTOUT_LIVE_BITS.store(bits, Ordering::Relaxed);
}

/// True while a live override replaces the launch flag.
pub(crate) fn terrain_cutout_range_live() -> bool {
    CUTOUT_LIVE_BITS.load(Ordering::Relaxed) != u32::MAX
}

/// The `--terrain-cutout-range-m` launch value, read once (0 = off).
pub(crate) fn terrain_cutout_launch_m() -> f32 {
    static M: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *M.get_or_init(|| {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let value = args.iter().enumerate().find_map(|(i, a)| match a.strip_prefix("--terrain-cutout-range-m") {
            Some("") => args.get(i + 1).cloned(),
            Some(rest) => rest.strip_prefix('=').map(str::to_owned),
            None => None,
        });
        value.and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| v.is_finite() && *v > 0.0).map_or(0.0, |v| v.min(100_000.0))
    })
}

/// `--terrain-translucent-range-m=<m>`: water draws of the main terrain list stop
/// beyond this chunk-centre distance. 0 (default) = old path and unchanged index
/// order. A live override from the `terrain_cost_split` op wins over the flag;
/// meshes uploaded while the range was 0 keep drawing their water.
pub(crate) fn terrain_translucent_range_m() -> f32 {
    match TRANSLUCENT_LIVE_BITS.load(Ordering::Relaxed) {
        u32::MAX => terrain_translucent_launch_m(),
        bits => f32::from_bits(bits),
    }
}

/// Live translucent range (`u32::MAX` = follow the launch flag), as f32 bits.
static TRANSLUCENT_LIVE_BITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);

/// Sets the live translucent range: `None` or a negative value follows the launch
/// flag, 0 turns the cap off, a positive value caps at that many metres (max 100 km).
/// When the water split turns on or off, resident terrain rebuilds once so meshes
/// uploaded before the change get (or drop) their separate water group.
pub(crate) fn set_terrain_translucent_range_live(m: Option<f32>) {
    let bits = match m.filter(|v| v.is_finite() && *v >= 0.0) {
        None => u32::MAX,
        Some(v) => v.min(100_000.0).to_bits(),
    };
    let was_split = terrain_translucent_range_m() > 0.0;
    TRANSLUCENT_LIVE_BITS.store(bits, Ordering::Relaxed);
    if was_split != (terrain_translucent_range_m() > 0.0) {
        TRANSLUCENT_REBUILDS.fetch_add(1, Ordering::Relaxed);
        crate::mesh::request_ground_detail_rebuild();
    }
}

/// Resident-terrain rebuilds asked by water-split toggles since start.
static TRANSLUCENT_REBUILDS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Rebuild requests from live water-range toggles; 0 while never toggled.
pub(crate) fn terrain_translucent_rebuilds() -> u32 {
    TRANSLUCENT_REBUILDS.load(Ordering::Relaxed)
}

/// True while a live override replaces the launch flag.
pub(crate) fn terrain_translucent_range_live() -> bool {
    TRANSLUCENT_LIVE_BITS.load(Ordering::Relaxed) != u32::MAX
}

/// The `--terrain-translucent-range-m` launch value, read once (0 = off).
pub(crate) fn terrain_translucent_launch_m() -> f32 {
    static M: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *M.get_or_init(|| {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let value = args.iter().enumerate().find_map(|(i, a)| match a.strip_prefix("--terrain-translucent-range-m") {
            Some("") => args.get(i + 1).cloned(),
            Some(rest) => rest.strip_prefix('=').map(str::to_owned),
            None => None,
        });
        value.and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| v.is_finite() && *v > 0.0).map_or(0.0, |v| v.min(100_000.0))
    })
}

/// `--terrain-detail-range-m=<m>`: chunk meshing skips ground-detail (blade and
/// detritus) geometry for chunks whose centre is farther than this from the
/// viewer chunk centre. 0 (default) = old path. A live override from the
/// `terrain_cost_split` op wins over the launch flag.
pub(crate) fn terrain_detail_range_m() -> f32 {
    match DETAIL_LIVE_BITS.load(Ordering::Relaxed) {
        u32::MAX => terrain_detail_launch_m(),
        bits => f32::from_bits(bits),
    }
}

/// Live detail range (`u32::MAX` = follow the launch flag), as f32 bits.
static DETAIL_LIVE_BITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);

/// Sets the live detail range: `None` or a negative value follows the launch
/// flag, 0 turns the cap off, a positive value caps at that many metres. A change
/// asks resident terrain to rebuild so the cap reaches meshes already built.
pub(crate) fn set_terrain_detail_range_live(m: Option<f32>) {
    let bits = match m.filter(|v| v.is_finite() && *v >= 0.0) {
        None => u32::MAX,
        Some(v) => v.min(100_000.0).to_bits(),
    };
    if DETAIL_LIVE_BITS.swap(bits, Ordering::Relaxed) != bits {
        crate::mesh::request_ground_detail_rebuild();
    }
}

/// True while a live override replaces the launch flag.
pub(crate) fn terrain_detail_range_live() -> bool {
    DETAIL_LIVE_BITS.load(Ordering::Relaxed) != u32::MAX
}

/// The `--terrain-detail-range-m` launch value, read once (0 = off).
pub(crate) fn terrain_detail_launch_m() -> f32 {
    static M: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *M.get_or_init(|| {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let value = args.iter().enumerate().find_map(|(i, a)| match a.strip_prefix("--terrain-detail-range-m") {
            Some("") => args.get(i + 1).cloned(),
            Some(rest) => rest.strip_prefix('=').map(str::to_owned),
            None => None,
        });
        value.and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| v.is_finite() && *v > 0.0).map_or(0.0, |v| v.min(100_000.0))
    })
}
/// Live override from the engine `cull` op: 0 follows the launch flag, 1 off, 2 on.
static CANCEL_STALE_LIVE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Process-wide far jobs cancelled since the override was last set.
static CANCELLED_STALE_TOTAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Of those, jobs cancelled before a worker started them (slot reclaimed at once).
static RECLAIMED_STALE_TOTAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);/// Sets the live override (`None` returns to the launch flag) and clears the count.
pub(crate) fn set_cancel_stale(enabled: Option<bool>) {
    CANCEL_STALE_LIVE.store(match enabled { None => 0, Some(false) => 1, Some(true) => 2 }, Ordering::Relaxed);
    CANCELLED_STALE_TOTAL.store(0, Ordering::Relaxed);
    RECLAIMED_STALE_TOTAL.store(0, Ordering::Relaxed);
    for counter in URGENT_READY.iter().chain(URGENT_HIST.iter()) {
        counter.store(0, Ordering::Relaxed);
    }
}
/// [p95, p99] urgent ready latency bucket upper bounds (us) since the last
/// `set_cancel_stale`; 0 with no samples. Read-only, for the owner's A/B.
pub(crate) fn urgent_ready_quantiles() -> [u64; 2] {
    [urgent_ready_quantile_us(950), urgent_ready_quantile_us(990)]
}
/// (enabled, cancelled since the last `set_cancel_stale`).
pub(crate) fn cancel_stale_state() -> (bool, u64) {
    (cancel_stale_enabled(), CANCELLED_STALE_TOTAL.load(Ordering::Relaxed))
}
/// Cancel-stale victim pick shared by the live `cancel_stale_far` and the
/// headless check: up to `wanted` ids of jobs beyond `STALE_FAR_CHUNKS`,
/// farthest (Chebyshev) first, ties broken by higher id first.
fn stale_far_victims(live: &[(IVec3, u64)], center: IVec3, wanted: usize) -> Vec<u64> {
    let mut far: Vec<(i32, u64)> = live.iter()
        .filter(|(coord, _)| !is_urgent(*coord, center))
        .map(|&(coord, id)| ((coord - center).abs().max_element(), id))
        .collect();
    far.sort_unstable_by(|a, b| b.cmp(a));
    far.into_iter().take(wanted).map(|(_, id)| id).collect()
}
/// Headless replay of the cancel-stale pick on a fixed queue: jobs `id` at
/// chunk (id, 0, -id/2) for ids 0..=8 around the origin. Reports the pick for
/// `wanted` = 3 and for an oversized 20 (only far jobs may ever be picked).
pub(crate) fn cancel_stale_check() -> serde_json::Value {
    let live: Vec<(IVec3, u64)> = (0..=8i32)
        .map(|i| (IVec3::new(i, 0, -i / 2), u64::try_from(i).unwrap_or(0)))
        .collect();
    let picked = stale_far_victims(&live, IVec3::ZERO, 3);
    let all = stale_far_victims(&live, IVec3::ZERO, 20);
    let near_spared = all.iter().all(|id| live.iter().any(|&(c, j)| j == *id && !is_urgent(c, IVec3::ZERO)));
    serde_json::json!({"queued":live.len(),"far_chunks":STALE_FAR_CHUNKS,"picked":picked,
        "far_total":all.len(),"near_spared":near_spared})
}
/// True when `coord` is close enough to `center` to count as urgent.
pub(super) fn is_urgent(coord: IVec3, center: IVec3) -> bool {
    (coord - center).abs().max_element() <= STALE_FAR_CHUNKS
}
/// Live far-cap override from the engine `cull` op: -1 follows the launch flag.
static FAR_CAP_LIVE: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(-1);
/// [far admissions throttled, schedule passes under rising backpressure, last pacer waits seen].
static FAR_CAP_COUNTS: [std::sync::atomic::AtomicU64; 3] = [
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
];
/// `--stream-far-cap=<n>` (or `--stream-far-cap <n>`), read once: concurrent
/// non-urgent terrain jobs allowed while frame-pacer backpressure rises. 0 = off.
fn far_cap_launch() -> u32 {
    static CAP: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *CAP.get_or_init(|| {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let value = args.iter().enumerate().find_map(|(i, a)| match a.strip_prefix("--stream-far-cap") {
            Some("") => args.get(i + 1).cloned(),
            Some(rest) => rest.strip_prefix('=').map(str::to_owned),
            None => None,
        });
        value.and_then(|v| v.trim().parse::<u32>().ok()).unwrap_or(0)
    })
}
/// Configured far cap (0 = off), clamped so at least half of `MAX_GENERATING`
/// stays free for urgent chunks within `STALE_FAR_CHUNKS`.
pub(crate) fn stream_far_cap() -> usize {
    let raw = match FAR_CAP_LIVE.load(Ordering::Relaxed) {
        v if v >= 0 => usize::try_from(v).unwrap_or(0),
        _ => usize::try_from(far_cap_launch()).unwrap_or(0),
    };
    raw.min(MAX_GENERATING / 2)
}
/// Sets the live far cap (`None` follows the launch flag, 0 = off) and clears counters.
pub(crate) fn set_stream_far_cap(cap: Option<u32>) {
    FAR_CAP_LIVE.store(cap.map_or(-1, i64::from), Ordering::Relaxed);
    FAR_CAP_COUNTS[0].store(0, Ordering::Relaxed);
    FAR_CAP_COUNTS[1].store(0, Ordering::Relaxed);
}
/// The far cap to apply this schedule pass: `Some` only while the cap is on and
/// frame-pacer backpressure waits rose since the previous pass.
fn far_cap_this_pass() -> Option<usize> {
    let cap = stream_far_cap();
    if cap == 0 {
        return None;
    }
    let waits = crate::render::frame_pacer::backpressure_waits();
    let previous = FAR_CAP_COUNTS[2].swap(waits, Ordering::Relaxed);
    (waits > previous).then(|| {
        FAR_CAP_COUNTS[1].fetch_add(1, Ordering::Relaxed);
        cap
    })
}
/// Counts one far admission deferred by the far cap.
pub(super) fn note_far_throttled() {
    FAR_CAP_COUNTS[0].fetch_add(1, Ordering::Relaxed);
}
/// `{cap, launch, live, reserved_urgent, throttled, pressured_passes, active,
/// pacer_waits, pacer_waits_seen, max_generating, urgent_ready:{count, mean_us,
/// max_us, p95_us_le, p99_us_le}}` for reports; `urgent_ready` is the
/// acceptance observable (near-chunk latency since the last cull op).
pub(crate) fn stream_far_cap_report() -> serde_json::Value {
    let live = FAR_CAP_LIVE.load(Ordering::Relaxed);
    let [count, total_us, max_us, _] = urgent_ready_latency();
    let mean_us = total_us.checked_div(count).unwrap_or(0);
    let cap = stream_far_cap();
    serde_json::json!({
        "cap": cap, "launch": far_cap_launch(), "live": live >= 0,
        "active": cap > 0,
        "reserved_urgent": MAX_GENERATING - MAX_GENERATING / 2,
        "throttled": FAR_CAP_COUNTS[0].load(Ordering::Relaxed),
        "pressured_passes": FAR_CAP_COUNTS[1].load(Ordering::Relaxed),
        // A/B sanity: total pacer backpressure waits now vs. at the last
        // schedule check; 0 waits on a run means the cap never had a trigger.
        "pacer_waits": crate::render::frame_pacer::backpressure_waits(),
        "pacer_waits_seen": FAR_CAP_COUNTS[2].load(Ordering::Relaxed),
        "max_generating": MAX_GENERATING,
        "urgent_ready": {"count": count, "mean_us": mean_us, "max_us": max_us,
            "p95_us_le": urgent_ready_quantile_us(950), "p99_us_le": urgent_ready_quantile_us(990)},
    })
}
/// Discovery radius: positive chunk radius (Chebyshev) beyond which streamed
/// chunks skip the simulation-activity scan until they come within range.
/// 0 (default) keeps every chunk scanned. Live override from the engine `cull`
/// op; -1 follows the `--stream-discover-radius=N` launch flag.
static DISCOVER_RADIUS: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);
/// Launch radius parsed once from the command line (0 when absent or invalid).
fn discover_launch_radius() -> i32 {
    static LAUNCH: std::sync::OnceLock<i32> = std::sync::OnceLock::new();
    *LAUNCH.get_or_init(|| {
        std::env::args().skip(1)
            .filter_map(|a| a.strip_prefix("--stream-discover-radius=").and_then(|v| v.parse::<i32>().ok()))
            .last().filter(|&r| r > 0).unwrap_or(0)
    })
}
/// Process-wide [scanned, skipped, promoted, scan_us] since the radius was last set.
/// `promoted` counts later seed-only scans submitted while the gate is on,
/// i.e. deferred chunks caught up once they came within range. `scan_us` is
/// worker time spent inside `discover` (a profiling figure, never simulated).
static DISCOVER_COUNTS: [std::sync::atomic::AtomicU64; 4] = [
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
];
pub(crate) fn discover_radius() -> i32 {
    match DISCOVER_RADIUS.load(std::sync::atomic::Ordering::Relaxed) {
        r if r < 0 => discover_launch_radius(),
        r => r,
    }
}
/// Sets the discovery radius: `None` returns to the launch flag (so a `cull`
/// op tuning another knob no longer wipes it); `Some(r <= 0)` scans everything.
/// Resets the scanned/skipped counters so a probe reads only the new setting.
pub(crate) fn set_discover_radius(radius: Option<i32>) {
    let radius = radius.map_or(-1, |r| r.max(0));
    DISCOVER_RADIUS.store(radius, std::sync::atomic::Ordering::Relaxed);
    for c in &DISCOVER_COUNTS { c.store(0, std::sync::atomic::Ordering::Relaxed); }
    for c in &DISCOVER_DEFERRAL { c.store(0, std::sync::atomic::Ordering::Relaxed); }
    DISCOVER_EPOCH.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}
/// Bumped by `set_discover_radius` so generators drop deferred coords from an older setting.
static DISCOVER_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// [caught_up, backlog, dropped]: deferred chunks later scanned, deferred chunks
/// still unscanned, and deferred chunks that left range before any scan.
static DISCOVER_DEFERRAL: [std::sync::atomic::AtomicU64; 3] = [
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
];
/// Upper bound on tracked deferred coords; past it new skips are counted but not tracked.
const DEFERRED_TRACK_CAP: usize = 65_536;
/// [caught_up, backlog, dropped] since the last `set_discover_radius`.
pub(crate) fn discover_deferral() -> [u64; 3] {
    [DISCOVER_DEFERRAL[0].load(std::sync::atomic::Ordering::Relaxed),
     DISCOVER_DEFERRAL[1].load(std::sync::atomic::Ordering::Relaxed),
     DISCOVER_DEFERRAL[2].load(std::sync::atomic::Ordering::Relaxed)]
}
/// [scanned, skipped, promoted, scan_us] since the last `set_discover_radius`.
pub(crate) fn discover_counts() -> [u64; 4] {
    [DISCOVER_COUNTS[0].load(std::sync::atomic::Ordering::Relaxed),
     DISCOVER_COUNTS[1].load(std::sync::atomic::Ordering::Relaxed),
     DISCOVER_COUNTS[2].load(std::sync::atomic::Ordering::Relaxed),
     DISCOVER_COUNTS[3].load(std::sync::atomic::Ordering::Relaxed)]
}
/// True when the simulation-activity scan may run for `coord`.
pub(super) fn within_discover_radius(coord: IVec3, center: IVec3) -> bool {
    let radius = discover_radius();
    radius == 0 || (coord - center).abs().max_element() <= radius
}
// Pending jobs include running arrays and completed results awaiting collection.
// Reserve this window from the CPU source budget before admission, rather than
// incorrectly counting CPU terrain workers as GPU residency (or zero bytes).
fn job_bytes() -> usize {
    (crate::mesh::PADDED_CHUNK_SIZE as usize).pow(3) * std::mem::size_of::<crate::world::BlockId>()
        + (crate::mesh::PADDED_CHUNK_SIZE as usize).pow(2) * std::mem::size_of::<i32>()
        + std::mem::size_of::<crate::world::activity::Mask>()
        + 1024
}
// Keep the FIFO shallow so newly urgent chunks can enter in distance order.
const QUEUED_PER_WORKER: usize = 2;
fn admission_room(window: usize, pending: usize, queued: usize, workers: usize) -> usize {
    window.saturating_sub(pending)
        .min((workers * QUEUED_PER_WORKER).saturating_sub(queued))
}
pub(super) fn reservation_bytes() -> usize {
    (super::residency::limits().0 / 4).min(MAX_GENERATING * job_bytes())
}
type Done = (
    u64,
    Option<GeneratedChunk>,
    Option<Box<crate::world::activity::Mask>>,
);
/// Where a terrain job runs: the dedicated landscape threads, or the shared
/// job pool as its generation class when `VOXEL_JOB_POOL=1` (ENG-JOB-10).
enum Lane {
    Dedicated(mpsc::SyncSender<Job>),
    Pooled(Arc<crate::job_pool::Pool>),
}
/// Runs one job. The result is applied by `collect_one` on the frame thread,
/// so nothing depends on which worker ran it.
fn run(job: Job) -> Done {
    // A job cancelled while queued returns at once and frees its slot.
    // SeqCst pairs with `cancel_stale_far`: either it sees `started` or we see `cancelled`.
    job.started.store(true, Ordering::SeqCst);
    if job.cancelled.load(Ordering::SeqCst) {
        return (job.id, None, None);
    }
    let chunk = if job.source.is_some() { None } else { std::panic::catch_unwind(|| {
        crate::world::generate_padded(&job.cfg, job.key.coord, &job.cancelled)
    })
    .ok()
    .flatten() };
    let activity = if job.seed_activity && !job.cancelled.load(Ordering::Relaxed) {
        let scan_start = std::time::Instant::now();
        let found = match &job.source {
            Some(source) => source.with_dense(crate::simulation::discover),
            None => chunk.as_ref().and_then(crate::simulation::discover),
        };
        let us = u64::try_from(scan_start.elapsed().as_micros()).unwrap_or(u64::MAX);
        DISCOVER_COUNTS[3].fetch_add(us, std::sync::atomic::Ordering::Relaxed);
        found
    } else { None };
    (job.id, chunk, activity)
}
/// Terrain worker count for a machine that also runs `mesh_workers` mesh
/// workers. The shared pool adds this many general slots for generation.
pub(super) fn planned_workers(mesh_workers: usize) -> usize {
    // Account for the mesh pool and leave headroom for the frame thread
    // and simulation. The byte reservation also bounds queued results.
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get());
    let budget = crate::low_spec::background_budget(threads);
    let automatic = crate::low_spec::terrain_workers_for(threads, mesh_workers, budget, crate::low_spec::explicit_budget());
    std::env::var("VOXEL_TERRAIN_WORKERS").ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|&count| count > 0)
        .unwrap_or(automatic)
        .min(threads.min(16))
        .min(budget.saturating_sub(mesh_workers).max(1))
        .min((reservation_bytes() / job_bytes()).max(1))
}
pub(super) struct TerrainGenerator {
    lane: Lane,
    completed: mpsc::SyncSender<Done>,
    receiver: mpsc::Receiver<Done>,
    pending: HashMap<u64, Pending>,
    seed_jobs: HashMap<IVec3, u64>,
    next_id: u64,
    queued: Arc<AtomicUsize>,
    workers: usize,
    cancelled_stale: u64,
    /// Ordinary jobs submitted with the activity scan.
    pub(super) discover_scanned: u64,
    /// Ordinary jobs whose scan was deferred by the discover radius.
    pub(super) discover_skipped: u64,
    /// Coords whose scan was deferred and not yet caught up (bounded).
    deferred: HashSet<IVec3>,
    deferred_epoch: u64,
}
impl TerrainGenerator {
    /// Records a deferred coord (`defer`) or a scan of it (`!defer`), then
    /// publishes the backlog. Drops entries from an older radius setting.
    fn track_deferred(&mut self, coord: IVec3, defer: bool) {
        let epoch = DISCOVER_EPOCH.load(std::sync::atomic::Ordering::Relaxed);
        if epoch != self.deferred_epoch {
            self.deferred.clear();
            self.deferred_epoch = epoch;
        }
        if defer {
            if self.deferred.len() < DEFERRED_TRACK_CAP { self.deferred.insert(coord); }
        } else if self.deferred.remove(&coord) {
            DISCOVER_DEFERRAL[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        DISCOVER_DEFERRAL[1].store(self.deferred.len() as u64, std::sync::atomic::Ordering::Relaxed);
    }
    pub(super) fn new(
        _device: &wgpu::Device,
        mesh_workers: usize,
        pool: Option<Arc<crate::job_pool::Pool>>,
    ) -> Self {
        let (sender, jobs) = mpsc::sync_channel::<Job>(MAX_GENERATING);
        let (completed, receiver) = mpsc::sync_channel(MAX_GENERATING);
        let jobs = Arc::new(Mutex::new(jobs));
        let queued = Arc::new(AtomicUsize::new(0));
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get());
        let count = planned_workers(mesh_workers);
        if let Some(pool) = pool {
            // No landscape threads: generation shares the pool's workers.
            println!("[stream-workers] terrain={count} (shared pool) mesh={mesh_workers} logical={threads} budget={} claimed={}", crate::low_spec::background_budget(threads), crate::low_spec::claimed_threads());
            return Self {
                lane: Lane::Pooled(pool),
                completed,
                receiver,
                pending: HashMap::new(),
                seed_jobs: HashMap::new(),
                next_id: 0,
                queued,
                workers: count,
                cancelled_stale: 0,
                discover_scanned: 0,
                discover_skipped: 0,
                deferred: HashSet::new(),
                deferred_epoch: 0,
            };
        }
        let budget = crate::low_spec::background_budget(threads);
        let total = count + mesh_workers;
        let count = crate::low_spec::claim_background(count, budget);
        println!("[stream-workers] terrain={count} mesh={mesh_workers} logical={threads} budget={budget} total={total} claimed={}", crate::low_spec::claimed_threads());
        crate::perf::session_log::event("stream-workers", format_args!("terrain={count} mesh={mesh_workers} logical={threads} budget={budget} total={total}"));
        let mut spawned = 0usize;
        for index in 0..count {
            let jobs = jobs.clone();
            let completed = completed.clone();
            let queued = queued.clone();
            if let Err(err) = std::thread::Builder::new()
                .name(format!("landscape-{index}"))
                .spawn(move || {
                    crate::low_spec::set_background_priority();
                    loop {
                        let job = jobs.lock().unwrap_or_else(|e| e.into_inner()).recv();
                        let Ok(job) = job else {
                            break;
                        };
                        queued.fetch_sub(1, Ordering::Relaxed);
                        if completed.send(run(job)).is_err() {
                            break;
                        }
                    }
                })
                .map(|_| spawned += 1)
            {
                eprintln!("[stream-workers] cannot start landscape worker {index}: {err}");
            }
        }
        Self {
            lane: Lane::Dedicated(sender),
            completed,
            receiver,
            pending: HashMap::new(),
            seed_jobs: HashMap::new(),
            next_id: 0,
            queued,
            workers: spawned,
            cancelled_stale: 0,
            discover_scanned: 0,
            discover_skipped: 0,
            deferred: HashSet::new(),
            deferred_epoch: 0,
        }
    }
    /// Cancels up to `wanted` far (> 4 chunk) ordinary terrain jobs so urgent
    /// near chunks blocked on admission get slots sooner. Farthest first.
    /// Returns how many were cancelled; callers gate on `cancel_stale_enabled`.
    pub(super) fn cancel_stale_far(&mut self, center: IVec3, wanted: usize) -> usize {
        if wanted == 0 {
            return 0;
        }
        let live: Vec<(IVec3, u64)> = self.pending.iter()
            .filter(|(_, job)| !job.seed_only && !job.stale && !job.cancelled.load(Ordering::Relaxed))
            .map(|(&id, job)| (job.key.coord, id))
            .collect();
        let mut count = 0usize;
        let mut reclaimed = 0usize;
        for id in stale_far_victims(&live, center, wanted) {
            if let Some(job) = self.pending.get_mut(&id) {
                job.cancelled.store(true, Ordering::SeqCst);
                job.stale = true;
                job.reclaimed = !job.started.load(Ordering::SeqCst);
                reclaimed += usize::from(job.reclaimed);
                count += 1;
            }
        }
        if count > 0 {
            self.cancelled_stale += count as u64;
            CANCELLED_STALE_TOTAL.fetch_add(count as u64, Ordering::Relaxed);
            let reclaimed_total = RECLAIMED_STALE_TOTAL.fetch_add(reclaimed as u64, Ordering::Relaxed) + reclaimed as u64;
            println!("[stream-workers] cancelled-stale={count} reclaimed={reclaimed} total={} reclaimed-total={reclaimed_total}", self.cancelled_stale);
        }
        count
    }
    /// Far-cap admission room this schedule pass: `None` while the cap is off or
    /// backpressure did not rise, else cap minus live non-urgent ordinary jobs.
    pub(super) fn far_cap_room(&self, center: IVec3) -> Option<usize> {
        let cap = far_cap_this_pass()?;
        let live = self.pending.values()
            .filter(|job| !job.seed_only && !job.cancelled.load(Ordering::Relaxed))
            .filter(|job| !is_urgent(job.key.coord, center))
            .count();
        Some(cap.saturating_sub(live))
    }
    /// Points a pooled generator at the pool that replaced a stopped one.
    /// Jobs still queued on the old pool are not rerun.
    pub(super) fn replace_pool(&mut self, pool: Arc<crate::job_pool::Pool>) {
        if let Lane::Pooled(current) = &mut self.lane {
            *current = pool;
        }
    }
    /// Never blocks. False when the lane is full or its workers are gone: the
    /// chunk stays unrequested and is rescheduled later.
    fn submit(&self, job: Job) -> bool {
        self.queued.fetch_add(1, Ordering::Relaxed);
        let sent = match &self.lane {
            Lane::Dedicated(sender) => sender.try_send(job).is_ok(),
            Lane::Pooled(pool) => match pool.try_reserve(crate::job_pool::Class::Generation) {
                Ok(slot) => {
                    let (completed, queued) = (self.completed.clone(), self.queued.clone());
                    slot.submit(Box::new(move |_: &crate::job_pool::Worker<'_>| {
                        queued.fetch_sub(1, Ordering::Relaxed);
                        // The receiver is gone only after the streamer is dropped.
                        let _ = completed.send(run(job));
                    }));
                    true
                }
                Err(_) => false,
            },
        };
        if !sent {
            self.queued.fetch_sub(1, Ordering::Relaxed);
        }
        sent
    }
    pub(super) fn available_slots(&self) -> usize {
        // Cancel-stale: queued jobs cancelled before start hold no buffers and
        // return at once, so their slots count as free now (off: always 0).
        let reclaimed = if cancel_stale_enabled() {
            self.pending.values().filter(|job| job.reclaimed).count()
        } else { 0 };
        admission_room(
            (reservation_bytes() / job_bytes()).min(super::generate_cap()),
            self.pending.len().saturating_sub(reclaimed),
            self.queued.load(Ordering::Relaxed).saturating_sub(reclaimed),
            self.workers,
        )
    }
    pub(super) fn buffer_bytes(&self) -> usize {
        // Cancel-stale: jobs reclaimed before a worker started them never
        // allocate, so their reservation is not resident (off: none reclaimed).
        let reclaimed = if cancel_stale_enabled() {
            self.pending.values().filter(|job| job.reclaimed).count()
        } else { 0 };
        self.pending.len().saturating_sub(reclaimed) * job_bytes()
    }
    pub(super) fn reset(&mut self) {
        self.seed_jobs.clear();
        for job in self.pending.values_mut() {
            job.cancelled.store(true, Ordering::Relaxed);
            job.stale = false;
            job.reclaimed = false;
        }
    }
    pub(super) fn retain_coords(&mut self, keep: impl Fn(&IVec3) -> bool) {
        for job in self.pending.values() {
            if !keep(&job.key.coord) {
                job.cancelled.store(true, Ordering::Relaxed);
            }
        }
        // Deferred scans for chunks that left range no longer count as backlog.
        if !self.deferred.is_empty() {
            let before = self.deferred.len();
            self.deferred.retain(|coord| keep(coord));
            let dropped = (before - self.deferred.len()) as u64;
            if dropped > 0 {
                DISCOVER_DEFERRAL[2].fetch_add(dropped, std::sync::atomic::Ordering::Relaxed);
                DISCOVER_DEFERRAL[1].store(self.deferred.len() as u64, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }
    /// Up to `limit` deferred coords now inside the discover radius, nearest
    /// first (ties by coord, so the order never depends on hashing). Empty
    /// when the gate is off, so the default path never reaches it.
    pub(super) fn deferred_in_range(&self, center: IVec3, limit: usize) -> Vec<IVec3> {
        if limit == 0 || self.deferred.is_empty() || discover_radius() <= 0
            || self.deferred_epoch != DISCOVER_EPOCH.load(std::sync::atomic::Ordering::Relaxed)
        { return Vec::new(); }
        let mut near: Vec<IVec3> = self.deferred.iter().copied()
            .filter(|&c| within_discover_radius(c, center)).collect();
        near.sort_unstable_by_key(|&c| ((c - center).abs().max_element(), c.x, c.y, c.z));
        near.truncate(limit);
        near
    }
    pub(super) fn invalidate_coords(&mut self, dirty: &HashSet<IVec3>) {
        for job in self.pending.values() {
            if dirty.contains(&job.key.coord) {
                job.cancelled.store(true, Ordering::Relaxed);
            }
        }
    }
    pub(super) fn schedule_many<I: IntoIterator<Item = (ChunkKey, bool)>>(
        &mut self,
        _gpu: &Gpu,
        keys: I,
        cfg: WorldSampleConfig,
        center: IVec3,
    ) {
        for (key, wanted_seed) in keys {
            // Far chunks defer the scan to the seed promotion pass once in range.
            let seed_activity = wanted_seed && within_discover_radius(key.coord, center);
            let id = self.next_id;
            self.next_id = self.next_id.wrapping_add(1);
            let cancelled = Arc::new(AtomicBool::new(false));
            let started = Arc::new(AtomicBool::new(false));
            if !self.submit(Job {
                id,
                key,
                cfg,
                cancelled: cancelled.clone(),
                seed_activity, source: None,
                started: started.clone(),
            }) {
                // Full lane: drop the admission; the chunk stays unrequested and is rescheduled later.
                continue;
            }
            if seed_activity {
                self.discover_scanned += 1;
                DISCOVER_COUNTS[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if discover_radius() > 0 { self.track_deferred(key.coord, false); }
            } else if wanted_seed {
                self.discover_skipped += 1;
                DISCOVER_COUNTS[1].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                self.track_deferred(key.coord, true);
            }
            self.pending.insert(
                id,
                Pending {
                    key,
                    cancelled,
                    seed_activity, seed_only: false, cached_seed_source: false,
                    stale: false,
                    urgent_since: is_urgent(key.coord, center).then(std::time::Instant::now),
                    started,
                    reclaimed: false,
                },
            );
        }
    }
    pub(super) fn seed_pending(&self, coord: IVec3) -> bool {
        self.seed_jobs.get(&coord).and_then(|id| self.pending.get(id))
            .is_some_and(|job| !job.cancelled.load(Ordering::Relaxed))
    }
    pub(super) fn schedule_seed(&mut self, key: ChunkKey, cfg: WorldSampleConfig, source: Option<Arc<super::ResidentChunk>>) {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        let cached_seed_source = source.is_some();
        let started = Arc::new(AtomicBool::new(false));
        if !self.submit(Job { id, key, cfg, cancelled: cancelled.clone(), seed_activity: true, source, started: started.clone() }) {
            return;
        }
        if discover_radius() > 0 {
            DISCOVER_COUNTS[2].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.track_deferred(key.coord, false);
        }
        self.pending.insert(id, Pending { key, cancelled, seed_activity: true, seed_only: true, cached_seed_source, stale: false, urgent_since: None, started, reclaimed: false });
        self.seed_jobs.insert(key.coord, id);
    }
    pub(super) fn collect_one(
        &mut self,
        snapshot: &WorldSnapshot,
        interested: impl Fn(IVec3) -> bool,
    ) -> Result<Option<(
        ChunkKey,
        Option<GeneratedChunk>,
        Option<Box<crate::world::activity::Mask>>,
        bool,
        bool,
    )>, mpsc::TryRecvError> {
        let (id, chunk, activity) = self.receiver.try_recv()?;
        let Some(job) = self.pending.remove(&id) else {
            return Ok(None);
        };
        // An old cancelled job may complete after a reset or a replacement.
        if self.seed_jobs.get(&job.key.coord) == Some(&id) {
            self.seed_jobs.remove(&job.key.coord);
        }
        if job.stale {
            // Hand the key back empty so the streamer clears and requeues it.
            return Ok(Some((job.key, None, None, false, job.seed_activity)));
        }
        if job.cancelled.load(Ordering::Relaxed) {
            return Ok(None);
        }
        if job.seed_only {
            return Ok((chunk.is_some() || job.cached_seed_source)
                .then_some((job.key, None, activity, true, job.seed_activity)));
        }
        if let (Some(since), true) = (job.urgent_since, chunk.is_some()) {
            record_urgent_ready(since);
        }
        let chunk = chunk
            .filter(|_| interested(job.key.coord) && snapshot.edits_ready(job.key.coord))
            .map(|mut chunk| {
                apply_snapshot_edits_cubic(&mut chunk, snapshot);
                chunk
            });
        Ok(Some((job.key, chunk, activity, false, job.seed_activity)))
    }
}
impl Drop for TerrainGenerator {
    fn drop(&mut self) {
        self.reset();
    }
}

#[cfg(test)]
mod admission_tests {
    use super::admission_room;

    #[test]
    fn running_jobs_do_not_allow_a_deep_fifo() {
        // Eight workers are busy, with their two queued jobs each already full.
        assert_eq!(admission_room(64, 24, 16, 8), 0);
        // A worker starts one queued job: admit exactly one replacement.
        assert_eq!(admission_room(64, 24, 15, 8), 1);
    }

    #[test]
    fn uncollected_results_still_consume_the_memory_window() {
        assert_eq!(admission_room(16, 16, 0, 8), 0);
        assert_eq!(admission_room(16, 15, 0, 8), 1);
        assert_eq!(admission_room(16, 20, 20, 8), 0);
    }
}
