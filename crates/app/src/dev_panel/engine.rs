//! Typed, bounded workbench commands. Humans and agents use the same native
//! validation, revision checks, inspection and reversible preview state.
use crate::{material_studio, mesh::models::voxel_asset, player::Player, world::{self, DayNightCycle, World}};
use serde_json::{Value, json};
use super::machine;
use std::{collections::BTreeMap, path::PathBuf, sync::Mutex};

mod forging_review;
pub(crate) use forging_review::forge_review_active;

static CAPTURE: Mutex<Option<PathBuf>> = Mutex::new(None);
/// Path of the last `capture` request, read by `light_terms` for its speckle count.
static LAST_CAPTURE_PATH: Mutex<Option<PathBuf>> = Mutex::new(None);
/// Frames still to draw before a queued capture is handed to the GPU (`capture_switch_ab`
/// settle_frames); zero for every other capture, so they keep the next-frame behaviour.
static CAPTURE_SETTLE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Session override a `capture_switch_ab` run found on its switch before forcing it, so
/// `compare` puts that back instead of clearing it. Kept until `compare` for that switch.
static AB_PRIOR: Mutex<Option<(String, Option<bool>)>> = Mutex::new(None);
fn ab_prior_label(prior: Option<bool>) -> &'static str {
    match prior { None => "none", Some(true) => "on", Some(false) => "off" }
}
pub fn take_capture() -> Option<PathBuf> {
    let mut pending = CAPTURE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if pending.is_some() {
        use std::sync::atomic::Ordering;
        let left = CAPTURE_SETTLE.load(Ordering::Relaxed);
        if left > 0 {
            CAPTURE_SETTLE.store(left - 1, Ordering::Relaxed);
            return None;
        }
        if CAPTURE_IDLE_WAIT.load(Ordering::Relaxed) {
            let waited = CAPTURE_IDLE_WAITED.fetch_add(1, Ordering::Relaxed) + 1;
            let idle = capture_scene_idle();
            if !idle && waited < CAPTURE_IDLE_CAP { return None; }
            CAPTURE_IDLE_WAIT.store(false, Ordering::Relaxed);
            CAPTURE_IDLE_REACHED.store(idle, Ordering::Relaxed);
        }
    }
    pending.take()
}
/// `saved_scene_capture` `wait_idle`: after the fixed settle, hold the capture until terrain
/// streaming is quiet and first-frame pipeline prewarm is done, or `CAPTURE_IDLE_CAP` frames.
static CAPTURE_IDLE_WAIT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static CAPTURE_IDLE_WAITED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static CAPTURE_IDLE_REACHED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
const CAPTURE_IDLE_CAP: u32 = 600;
/// Last `saved_scene_capture` result for a label from its `<label>.json` sidecar: metrics
/// [dark quartile luma, median luma, grey lift, edge speckle] and the 9 arguments, if valid.
fn read_scene_baseline(sidecar: &std::path::Path) -> Option<([f32; 4], Option<[f64; 9]>)> {
    let bytes = std::fs::read(sidecar).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let metrics: Vec<f32> = value.get("metrics")?.as_array()?.iter()
        .filter_map(|v| v.as_f64().map(|f| f as f32)).collect();
    let metrics: [f32; 4] = metrics.try_into().ok()?;
    let args = value.get("arguments").and_then(|a| a.as_array()).and_then(|a| {
        let v: Vec<f64> = a.iter().filter_map(serde_json::Value::as_f64).collect();
        <[f64; 9]>::try_from(v).ok()
    });
    Some((metrics, args))
}
/// Two read-only capture analyses agree bit for bit (luma, grey lift, speckle, pixel count).
fn same_capture_metrics(a: &crate::render::CaptureMetricsView, b: &crate::render::CaptureMetricsView) -> bool {
    a.dark_quartile_median_luma == b.dark_quartile_median_luma && a.median_luma == b.median_luma
        && a.grey_lift_ratio.to_bits() == b.grey_lift_ratio.to_bits()
        && a.edge_speckle_rate.to_bits() == b.edge_speckle_rate.to_bits() && a.pixels == b.pixels
}
fn capture_scene_idle() -> bool {
    if crate::render::catch_up_snapshot().active { return false; }
    !crate::render::pipeline_cache::prewarm_pipelines()
        || crate::render::pipeline_cache::report()["prewarm_tier0_pending"].as_u64().is_none_or(|n| n == 0)
}
/// `frame_style` requests: the frame loop owns the HUD switch, the model build reads the hands switch.
static HUD_REQUEST: Mutex<Option<bool>> = Mutex::new(None);
pub fn take_hud() -> Option<bool> { HUD_REQUEST.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() }
static HANDS_HIDDEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn hands_hidden() -> bool { HANDS_HIDDEN.load(std::sync::atomic::Ordering::Relaxed) }
/// `weather_set` asks the frame loop to rebuild the drawn cloud field at once, as a world load does.
static WEATHER_REBUILD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn take_weather_rebuild() -> bool { WEATHER_REBUILD.swap(false, std::sync::atomic::Ordering::Relaxed) }
/// Material table revision last written to the GPU terrain buffer, and that upload's µs.
static MATERIAL_GPU_REVISION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static MATERIAL_GPU_UPLOAD_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Called by the terrain material table after an in-place re-upload.
pub fn note_material_upload(revision: u64, upload_us: u64) {
    MATERIAL_GPU_REVISION.store(revision, std::sync::atomic::Ordering::Relaxed);
    MATERIAL_GPU_UPLOAD_US.store(upload_us, std::sync::atomic::Ordering::Relaxed);
}
/// GPU table state; the upload lands on the next frame, so `in_sync` is false
/// right after an accepted reload and true once the renderer rewrote the buffer.
fn material_gpu_state() -> serde_json::Value {
    let gpu = MATERIAL_GPU_REVISION.load(std::sync::atomic::Ordering::Relaxed);
    let live = engine_content::material_table_revision();
    serde_json::json!({"gpu_revision":gpu,"live_revision":live,"in_sync":gpu == live,
        "gpu_upload_ms":MATERIAL_GPU_UPLOAD_US.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1000.0})
}
/// `--asset-dev-dir <path>` (or `--asset-dev-dir=<path>`) launch flag, parsed once.
/// Development-only source directory for live table reloads.
fn asset_dev_dir_flag() -> Option<&'static std::path::Path> {
    static DIR: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let mut args = std::env::args();
        while let Some(a) = args.next() {
            if a == "--asset-dev-dir" { return args.next().map(PathBuf::from); }
            if let Some(v) = a.strip_prefix("--asset-dev-dir=") { return Some(PathBuf::from(v)); }
        }
        None
    }).as_deref()
}
static PORTAL_CROSS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn take_portal_cross() -> bool {
    PORTAL_CROSS.swap(false, std::sync::atomic::Ordering::Relaxed)
}
/// Pending command view request from the `residents` op: (open, selected resident).
static COMMAND_VIEW: Mutex<Option<(bool, Option<u32>)>> = Mutex::new(None);
pub fn take_command_view() -> Option<(bool, Option<u32>)> {
    COMMAND_VIEW.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take()
}

/// Latest frame-time summary from the running game, published at the UI snapshot
/// cadence (5 Hz) and only while the bridge is open. Never feeds simulation.
static LIVE_PERF: Mutex<Option<(std::time::Instant, Value)>> = Mutex::new(None);
fn cpu_stages(c: &crate::perf::CpuFrameStats) -> [(&'static str, f32); 10] {
    [("ui", c.ui_ms), ("gameplay", c.gameplay_ms), ("snapshot", c.snapshot_ms), ("streaming", c.streaming_ms),
        ("horizon", c.horizon_ms), ("globe", c.globe_ms), ("culling", c.culling_ms), ("lights", c.torch_ms),
        ("weather", c.weather_ms), ("render", c.render_ms)]
}
fn gpu_passes(r: &crate::render::RenderFrameStats) -> [(&'static str, f32); 10] {
    [("shadow", r.gpu_shadow_ms), ("terrain", r.gpu_terrain_ms), ("indirect", r.gpu_indirect_ms),
        ("cloud_raymarch", r.gpu_cloud_raymarch_ms), ("cloud_temporal", r.gpu_cloud_temporal_ms), ("sky", r.gpu_sky_ms),
        ("sky_probe", r.gpu_sky_probe_ms), ("cloud_composite", r.gpu_cloud_composite_ms),
        ("postprocess", r.gpu_postprocess_ms), ("ui", r.gpu_ui_ms)]
}
fn stage_ms(stages: &[(&'static str, f32)]) -> Value {
    Value::Object(stages.iter().map(|&(name, ms)| (name.to_string(), json!((ms * 100.0).round() / 100.0))).collect())
}
/// The three largest averaged costs, CPU stages and GPU passes together, so a
/// slow session names its own cause. `cpu.render` includes waiting on the GPU.
fn largest_costs(snapshot: &crate::perf::PerfSnapshot) -> Vec<String> {
    let mut all: Vec<(String, f32)> = cpu_stages(&snapshot.cpu_avg).iter().map(|&(n, ms)| (format!("cpu.{n}"), ms)).collect();
    if snapshot.render_avg.gpu_timestamps_supported {
        all.extend(gpu_passes(&snapshot.render_avg).iter().map(|&(n, ms)| (format!("gpu.{n}"), ms)));
    }
    all.sort_by(|a, b| b.1.total_cmp(&a.1));
    all.iter().take(3).map(|(name, ms)| format!("{name} {ms:.2} ms")).collect()
}
/// Gameplay and streaming sub-stages since the previous publish, in ms per
/// frame, largest first. Splits `cpu.gameplay` and `cpu.streaming`.
fn stage_costs(fps: f32) -> Value {
    let (seconds, mut stages) = crate::gameplay_trace::take_stages();
    let frames = (seconds * f64::from(fps)).max(1.0);
    stages.sort_by(|a, b| b.1.total_cmp(&a.1));
    Value::Object(stages.into_iter().take(10)
        .map(|(name, ms)| (name, json!((ms / frames * 100.0).round() / 100.0))).collect())
}
pub fn publish_perf(snapshot: &crate::perf::PerfSnapshot) {
    let (c, s) = (&snapshot.counters_latest, &snapshot.chunk_latest);
    let value = json!({
        "samples": snapshot.sample_count, "frames_since_mark": snapshot.frames_since_mark,
        "fps_avg": snapshot.fps_avg, "fps_1p_low": snapshot.fps_1p_low,
        "frame_ms": {"avg": snapshot.frame_ms_avg, "p50": snapshot.frame_ms_p50, "p95": snapshot.frame_ms_p95,
            "p99": snapshot.frame_ms_p99, "max": snapshot.frame_ms_max},
        "cpu_gameplay_ms_avg": snapshot.cpu_avg.gameplay_ms,
        "resolution": snapshot.resolution, "adapter": snapshot.adapter_summary,
        "view_distance_chunks": snapshot.render_settings.view_distance_chunks,
        "largest": largest_costs(snapshot),
        "stages_ms": stage_costs(snapshot.fps_avg),
        "megastructure_rebuilds": crate::world::orbital::megastructures::rebuilds(),
        "megastructure_vertices": crate::world::orbital::megastructures::vertices_emitted(),
        "megastructure_rebuilds_total": crate::world::orbital::megastructures::rebuild_totals().0,
        "megastructure_sky_builds_total": crate::world::orbital::megastructures::rebuild_totals().1,
        "megastructure_rebuilds_per_600": crate::world::orbital::megastructures::rebuilds_per_600(
            crate::world::orbital::megastructures::rebuild_totals().0, crate::world::orbital::megastructures::rebuild_totals().1),
        "cpu_ms_avg": stage_ms(&cpu_stages(&snapshot.cpu_avg)),
        "gpu_ms_avg": if snapshot.render_avg.gpu_timestamps_supported { stage_ms(&gpu_passes(&snapshot.render_avg)) } else { Value::Null },
        "scene": {"draw_chunks": c.draw_chunks, "terrain_triangles": c.terrain_triangles, "lights": c.nearby_torches,
            "shadow_draws": snapshot.render_latest.shadow_draw_calls, "shadow_redraw": snapshot.render_latest.shadow_redraw,
            "visible_missing": c.visible_missing, "near_missing": c.near_missing},
        "streaming": {"pending": s.pending_schedule, "parked_offscreen": s.parked_offscreen, "generating": s.generating,
            "meshing": s.meshing, "ready_chunks": s.ready_chunks, "ready_meshes": s.ready_meshes,
            "cpu_mib": s.cpu_resident_bytes >> 20, "gpu_mib": s.gpu_resident_bytes >> 20,
            "cpu_evictions": s.cpu_evictions, "gpu_evictions": s.gpu_evictions,
            "mesh_ms_p50": s.mesh_ms_p50, "mesh_ms_p95": s.mesh_ms_p95, "mesh_ms_max": s.mesh_ms_max,
            "meshes_per_s": s.meshes_per_s},
    });
    let tail = slow_tail(snapshot);
    if let Ok(mut slot) = LIVE_PERF.lock() { *slot = Some((std::time::Instant::now(), value)); }
    if let Ok(mut slot) = LIVE_TAIL.lock() { *slot = Some(tail); }
}
/// Slow-tail attribution published beside LIVE_PERF; returned only for `{"op":"perf","tail":true}`.
static LIVE_TAIL: Mutex<Option<Value>> = Mutex::new(None);
/// 60 Hz frame budget used for `over_two_budgets`.
const FRAME_BUDGET_MS: f32 = 1000.0 / 60.0;
/// CPU stage averages over frames at or above p95 of the same rolling window
/// that feeds `frame_ms`. Reads the tracker's existing per-frame history, so
/// nothing is stored per frame here; it runs at the 5 Hz publish.
fn slow_tail(snapshot: &crate::perf::PerfSnapshot) -> Value {
    let threshold = snapshot.frame_ms_p95;
    let mut sums = cpu_stages(&crate::perf::CpuFrameStats::default());
    let gpu_on = snapshot.render_avg.gpu_timestamps_supported;
    let mut gpu_sums = gpu_passes(&crate::render::RenderFrameStats::default());
    let mut stream_sums = [("upload", 0.0f32), ("resident_upload", 0.0f32)];
    let (mut frames, mut over_two, mut tail_total) = (0usize, 0usize, 0.0f32);
    let mut worst: Option<&crate::perf::PerfSample> = None;
    for sample in &snapshot.history {
        let total = sample.cpu.total_ms.max(0.0);
        if total > FRAME_BUDGET_MS * 2.0 { over_two += 1; }
        if snapshot.history.len() < 2 || total < threshold { continue; }
        if worst.is_none_or(|w| total > w.cpu.total_ms) { worst = Some(sample); }
        frames += 1;
        tail_total += total;
        for (sum, (_, ms)) in sums.iter_mut().zip(cpu_stages(&sample.cpu)) { sum.1 += ms.max(0.0); }
        if gpu_on {
            for (sum, (_, ms)) in gpu_sums.iter_mut().zip(gpu_passes(&sample.render)) { sum.1 += ms.max(0.0); }
        }
        stream_sums[0].1 += sample.render.stream_upload_ms.max(0.0);
        stream_sums[1].1 += sample.cpu.resident_upload_wall_ms.max(0.0);
    }
    let denom = frames.max(1) as f32;
    gpu_sums.sort_by(|a, b| b.1.total_cmp(&a.1));
    let avg_map = |prefix: &str, items: &[(&'static str, f32)]| -> Value {
        Value::Object(items.iter().map(|&(n, ms)| (format!("{prefix}.{n}"), json!((ms / denom * 100.0).round() / 100.0))).collect())
    };
    let gpu_tail = if gpu_on { avg_map("gpu", &gpu_sums[..5]) } else { Value::Null };
    let stream_tail = avg_map("stream", &stream_sums);
    sums.sort_by(|a, b| b.1.total_cmp(&a.1));
    let top = &sums[..5];
    let round = |v: f32| json!((v * 100.0).round() / 100.0);
    let stages = Value::Object(top.iter().map(|&(n, ms)| (format!("cpu.{n}"), round(ms / denom))).collect());
    let share = Value::Object(top.iter().map(|&(n, ms)| {
        (format!("cpu.{n}"), if tail_total > 0.0 { round(ms / tail_total) } else { json!(0.0) })
    }).collect());
    let dominant = top.first().filter(|_| frames > 0).map(|&(n, _)| json!(format!("cpu.{n}"))).unwrap_or(Value::Null);
    // Tail average minus whole-window average per CPU stage: the stage that grows in
    // slow frames, which a large steady stage (cpu.render) would otherwise mask.
    let mut excess: Vec<(&'static str, f32)> = sums.iter().filter_map(|&(n, ms)| {
        let avg = cpu_stages(&snapshot.cpu_avg).iter().find(|s| s.0 == n).map_or(0.0, |s| s.1.max(0.0));
        Some((n, ms / denom - avg)).filter(|_| frames > 0)
    }).collect();
    excess.sort_by(|a, b| b.1.total_cmp(&a.1));
    let excess_map = Value::Object(excess.iter().take(3).map(|&(n, ms)| (format!("cpu.{n}"), round(ms))).collect());
    let dominant_excess = excess.first().filter(|e| e.1 > 0.0).map_or(Value::Null, |&(n, _)| json!(format!("cpu.{n}")));
    // Single slowest frame of the tail: its own top-3 CPU stages, so one hitch is not hidden by the average.
    let worst_frame = worst.map(|w| {
        let mut st = cpu_stages(&w.cpu);
        st.sort_by(|a, b| b.1.total_cmp(&a.1));
        json!({"frame_ms": round(w.cpu.total_ms.max(0.0)),
            "stages_ms": Value::Object(st[..3].iter().map(|&(n, ms)| (format!("cpu.{n}"), round(ms.max(0.0)))).collect())})
    }).unwrap_or(Value::Null);
    json!({"frames": frames, "threshold_ms": round(threshold), "frame_ms_avg": round(tail_total / denom),
        "over_two_budgets": over_two, "budget_ms": round(FRAME_BUDGET_MS),
        "stages_ms_avg": stages, "share_of_tail": share,
        "gpu_ms_avg": gpu_tail, "stream_ms_avg": stream_tail,
        "dominant": dominant, "worst_frame": worst_frame,
        "excess_over_avg_ms": excess_map, "dominant_excess": dominant_excess})
}
/// Frame-time summary of the window that a `perf` mark closed, so the next
/// window (after changing a live limit) can be compared in the same session.
static PREV_WINDOW: Mutex<Option<Value>> = Mutex::new(None);
/// Slow-tail summary of the window a `perf` mark closed; shown under
/// `slow_tail.previous` with `slow_tail.delta` only for `tail: true`.
static PREV_TAIL: Mutex<Option<Value>> = Mutex::new(None);
/// Headline slow-tail fields kept across a mark; `None` when the tail is empty.
fn tail_summary(tail: &Value) -> Option<Value> {
    if tail.get("frames").and_then(Value::as_u64).unwrap_or(0) == 0 { return None; }
    let pick = |k: &str| tail.get(k).cloned().unwrap_or(Value::Null);
    Some(json!({"frames": pick("frames"), "threshold_ms": pick("threshold_ms"), "frame_ms_avg": pick("frame_ms_avg"),
        "over_two_budgets": pick("over_two_budgets"), "dominant": pick("dominant"), "dominant_excess": pick("dominant_excess")}))
}
/// Current minus previous for the numeric headline fields that the row's acceptance check moves.
fn tail_delta(cur: &Value, prev: &Value) -> Value {
    let d = |k: &str| match (cur.get(k).and_then(Value::as_f64), prev.get(k).and_then(Value::as_f64)) {
        (Some(c), Some(p)) => json!(((c - p) * 100.0).round() / 100.0),
        _ => Value::Null,
    };
    json!({"threshold_ms": d("threshold_ms"), "frame_ms_avg": d("frame_ms_avg"), "over_two_budgets": d("over_two_budgets"),
        "dominant_changed": cur.get("dominant") != prev.get("dominant")})
}
/// p50/p95/p99 and frame counts of one published perf value; `None` before any frame.
fn window_summary(value: &Value) -> Option<Value> {
    let ms = value.get("frame_ms")?;
    Some(json!({"p50": ms.get("p50")?, "p95": ms.get("p95")?, "p99": ms.get("p99")?,
        "samples": value.get("samples")?, "frames_since_mark": value.get("frames_since_mark")?}))
}
/// Same-session A/B passes: closed windows filed under side "a" or "b".
/// `current` is the side the open window belongs to (set by the mark that opened it).
/// `skipped_short` counts closed windows not filed because they held fewer frames than `min_frames`.
struct AbPasses { current: Option<usize>, sides: [Vec<[f64; 3]>; 2], skipped_short: u64 }
static AB_PASSES: Mutex<AbPasses> = Mutex::new(AbPasses { current: None, sides: [Vec::new(), Vec::new()], skipped_short: 0 });
/// Passes kept per side; older passes drop first.
const AB_MAX_PASSES: usize = 16;
fn median(values: &mut [f64]) -> Option<f64> {
    if values.is_empty() { return None; }
    values.sort_by(|a, b| a.total_cmp(b));
    let mid = values.len() / 2;
    Some(if values.len() % 2 == 0 { (values[mid - 1] + values[mid]) / 2.0 } else { values[mid] })
}
/// Per-side median p50/p95/p99 across filed passes and the b minus a delta.
fn ab_summary(ab: &AbPasses) -> Value {
    let round = |v: Option<f64>| v.map_or(Value::Null, |v| json!((v * 100.0).round() / 100.0));
    let med = |side: usize, k: usize| median(&mut ab.sides[side].iter().map(|p| p[k]).collect::<Vec<_>>());
    // Pass-to-pass p95 range within one side: the noise floor an A/A run must stay inside.
    let spread = |s: usize| {
        let p95 = ab.sides[s].iter().map(|p| p[1]);
        if ab.sides[s].len() < 2 { return None; }
        let (lo, hi) = p95.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| (lo.min(v), hi.max(v)));
        Some(hi - lo)
    };
    let side = |s: usize| json!({"passes": ab.sides[s].len(), "p50": round(med(s, 0)), "p95": round(med(s, 1)),
        "p99": round(med(s, 2)), "p95_spread_ms": round(spread(s))});
    let delta = |k: usize| med(1, k).zip(med(0, k)).map(|(b, a)| b - a);
    let noise = spread(0).zip(spread(1)).map(|(a, b)| a.max(b));
    let within_noise = delta(1).zip(noise).map(|(d, n)| d.abs() <= n);
    json!({"open_side": ab.current.map(|s| ["a", "b"][s]), "a": side(0), "b": side(1),
        "delta_b_minus_a_ms": {"p50": round(delta(0)), "p95": round(delta(1)), "p99": round(delta(2))},
        "noise_p95_ms": round(noise), "p95_delta_within_noise": within_noise, "skipped_short": ab.skipped_short})
}
fn perf_report(tail: bool, mark: bool, side: Option<&str>, min_frames: Option<u64>) -> Result<Value, String> {
    if min_frames.is_some() && !mark { return Err("perf min_frames needs mark: true".into()); }
    let next_side = match side {
        None | Some("none") => None,
        Some("a") => Some(0usize),
        Some("b") => Some(1usize),
        Some("reset") => None,
        Some(other) => return Err(format!("Unknown perf side `{other}`; use a, b, none or reset")),
    };
    if side.is_some() && !mark { return Err("perf side needs mark: true".into()); }
    if mark {
        // Keep the closing window's summary for later deltas, then clear on the next frame.
        let closing = LIVE_PERF.lock().ok().and_then(|s| s.as_ref().and_then(|(_, v)| window_summary(v)));
        let saved = closing.is_some();
        if let Ok(mut prev) = PREV_WINDOW.lock() { *prev = closing.clone(); }
        let closing_tail = LIVE_TAIL.lock().ok().and_then(|t| t.as_ref().and_then(tail_summary));
        if let Ok(mut prev) = PREV_TAIL.lock() { *prev = closing_tail; }
        let mut ab_reply = Value::Null;
        let mut filed = "none";
        if let Ok(mut ab) = AB_PASSES.lock() {
            let point = closing.as_ref().and_then(|c| {
                let f = |k: &str| c.get(k).and_then(Value::as_f64);
                Some([f("p50")?, f("p95")?, f("p99")?])
            });
            // Frames in the closing window: since the last mark, or the whole window before any mark.
            let frames = closing.as_ref().and_then(|c| c.get("frames_since_mark").and_then(Value::as_u64)
                .or_else(|| c.get("samples").and_then(Value::as_u64))).unwrap_or(0);
            if side == Some("reset") {
                *ab = AbPasses { current: None, sides: [Vec::new(), Vec::new()], skipped_short: 0 };
            } else if let Some(open) = ab.current {
                match point {
                    None => filed = "no_window",
                    Some(_) if min_frames.is_some_and(|m| frames < m) => { filed = "short"; ab.skipped_short += 1; }
                    Some(point) => {
                        let passes = &mut ab.sides[open];
                        if passes.len() >= AB_MAX_PASSES { passes.remove(0); }
                        passes.push(point);
                        filed = ["a", "b"][open];
                    }
                }
            }
            ab.current = next_side;
            ab_reply = ab_summary(&ab);
        }
        crate::perf::request_window_mark();
        return Ok(json!({"marked": true, "previous_saved": saved, "previous_window": closing, "ab": ab_reply, "filed": filed,
            "note": "Rolling frame window clears on the next frame; read perf again once perf.frames_since_mark is large enough"}));
    }
    let slot = LIVE_PERF.lock().map_err(|_| "Performance state is unavailable".to_string())?;
    let (at, value) = slot.as_ref().ok_or("No frames measured yet; wait for a world to render")?;
    let mut reply = json!({"perf": value, "age_ms": at.elapsed().as_millis() as u64,
        "scope": "Rolling frame history of this session on this hardware; one observation, not a controlled A/B"});
    let previous = PREV_WINDOW.lock().ok().and_then(|p| p.clone());
    if let (Some(prev), Some(cur), Some(obj)) = (previous, window_summary(value), reply.as_object_mut()) {
        let delta = |k: &str| -> Value {
            match (cur.get(k).and_then(Value::as_f64), prev.get(k).and_then(Value::as_f64)) {
                (Some(c), Some(p)) => json!(((c - p) * 100.0).round() / 100.0),
                _ => Value::Null,
            }
        };
        obj.insert("delta_ms".into(), json!({"p50": delta("p50"), "p95": delta("p95"), "p99": delta("p99")}));
        obj.insert("previous_window".into(), prev);
    }
    if let (Ok(ab), Some(obj)) = (AB_PASSES.lock(), reply.as_object_mut()) {
        if ab.current.is_some() || ab.sides.iter().any(|s| !s.is_empty()) { obj.insert("ab".into(), ab_summary(&ab)); }
    }
    if tail {
        let mut tail_value = LIVE_TAIL.lock().ok().and_then(|t| t.clone()).unwrap_or(Value::Null);
        let prev_tail = PREV_TAIL.lock().ok().and_then(|p| p.clone());
        if let (Some(prev), Some(obj)) = (prev_tail, tail_value.as_object_mut()) {
            obj.insert("delta".into(), tail_delta(&Value::Object(obj.clone()), &prev));
            obj.insert("previous".into(), prev);
        }
        if let Some(obj) = reply.as_object_mut() { obj.insert("slow_tail".into(), tail_value); }
    }
    Ok(reply)
}

#[derive(serde::Deserialize)]
struct RigidSpawn { #[serde(default)] cells: Vec<[i32; 3]>, #[serde(default)] velocity: [f32; 3] }
#[derive(serde::Deserialize)]
struct RigidGrip { cell: [i32; 3], target: [f32; 3] }
#[derive(serde::Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    PortalCross,
    /// Read-only: pulse edge counter. Reply: pulse_edges.
    PulseProbe {},
    /// Read-only: factory bases. Optional `base_id` selects one base.
    /// Reply: base_count, base_id, found, subworld, member_count, anchor, subworld_count.
    BasesProbe { #[serde(default)] base_id: Option<u32> },
    /// Read-only: factory production stats; `window` is "minute" (default) or "hour".
    /// Reply: window, starved, blocked, worst_kind, worst_ticks.
    StatsProbe { #[serde(default)] window: Option<String> },
    /// Read-only: ore browser rows (all, as dev builds show). Reply: ore_di, rows (first 32).
    RecordsProbe {},
    /// Read-only: turtle upgrade lookup for a held tool.
    /// Reply: tool, behaviour, step_cost.
    TurtleProbe { #[serde(default)] tool: Option<String> },
    /// Read-only: scratch transit::Lift stepped at 20 Hz after latching `calls` (floors 0/1).
    /// Reply: pos, call, status, pressure_used, steps, travel_seconds.
    LiftProbe { #[serde(default)] calls: Vec<u8>, #[serde(default)] pressure: Option<f32>, #[serde(default)] obstructed: Option<bool>, #[serde(default)] steps: Option<u32> },
    /// Read-only: rider conduit at `pos`, else the lowest-position rider.
    /// Reply: found, pos, kind, rider_count, primary_kind.
    RiderProbe { #[serde(default)] pos: Option<[i32; 3]>, #[serde(default)] add_kind: Option<String> },
    /// Read-only: farm freight cart state.
    /// Reply: attachment, seed_stock, coupled, cargo, progress, market.
    FreightProbe { #[serde(default)] couple: bool, #[serde(default)] hitch: Option<u8> },
    /// Read-only: farm plot at `pos` (else the lowest-position plot) from the live World.
    /// Reply: found, pos, crop, stage, age_ticks, rolled, plot_count, clock.
    PlotProbe { #[serde(default)] pos: Option<[i32; 3]>, #[serde(default)] harvester: Option<[i32; 3]>, #[serde(default)] plant: Option<u8> },
    /// Read-only: survival mining of the block at `pos` (default 0,40,0) with Item::Tool(`tool`) or the hand.
    /// Reply: pos, block, tool_class, tool_tier, required_class, required_tier, break_seconds, drops, mining_factor.
    MiningProbe { #[serde(default)] pos: Option<[i32; 3]>, #[serde(default)] tool: Option<u8> },
    /// Read-only: construction crew. Reply: enabled, crew_size, members, spirits, constructors, with_task, cargo, planks, magic, capacity.
    CrewProbe { #[serde(default)] summon: Option<bool> },
    /// Read-only (optional `set` toggles the all-hook-cargo switch): per hook size whether freight is carried.
    /// Reply: all_hook_cargo, hooks[{size, cargo, width_m, hub_mass_kg}].
    OrbitalHookCargo { #[serde(default)] set: Option<bool> },
    /// Read-only: modular station graph from assets/station_modules.ron (loaded on the spot, session state is not touched).
    /// `ticks` pressure steps (default 0, max 100000) run on that copy. Reply: enabled, loaded, error, modules, joints, lowest_pressure, leak, divider.
    StationProbe { #[serde(default)] ticks: Option<u32> },
    /// Read-only: converts world position `pos` (default origin) to chunk plus fixed-point offset and back. Reply: chunk, off, local, round_trip, rel_to_origin_chunk.
    FixedPosProbe { #[serde(default)] pos: Option<[f64; 3]>, #[serde(default)] origin: Option<[i32; 3]>, #[serde(default)] delta: Option<[f32; 3]> },
    /// Read-only: orbital receiver ledger and view. Reply: placed, intact, stage, due, cargo_ready, status, recovery_status, shipment_spent, recovery_spent, can_order, can_collect, can_deploy.
    OrbitalReceiverProbe {},
    /// Read-only: live skyhook line state. Reply: hooks[{size,nodes,tip,max_stretch_ratio}], count.
    SkyhookDynamics {},
    /// Read-only: derives a key from `secret_byte` (default 7), signs a challenge, issues and checks a cert. No world state read.
    /// Reply: fingerprint, public_hex, is_fingerprint, verify_ok, verify_other_challenge, account_id, cert_present, policy_present, cert_ok, cert_expired_ok, cert_wrong_key_ok.
    IdentityProbe { #[serde(default)] secret_byte: Option<u8> },
    /// Read-only: evaluates engine_core::time budgets. Reply: quota, spent, has_units, has_units_next, zero_quota_has_units, unbounded_has_time, unbounded_child_has_time, default_quota.
    UnitBudgetProbe { #[serde(default)] quota: Option<u32>, #[serde(default)] spent: Option<u32> },
    /// Read-only: live plane store (x,y,z default 0; `plane` default Aspect) plus a local selftest of presence mask, on-demand allocation and release.
    /// Reply: enabled, rule_count, bytes_used, budget_bytes, plane_count, brick_mask, plane_present, brick_count, value, selftest_absent_before, selftest_present_after, selftest_released.
    PlaneProbe { #[serde(default)] plane: Option<String>, #[serde(default)] x: Option<i32>, #[serde(default)] y: Option<i32>, #[serde(default)] z: Option<i32> },
    /// Read-only: drives netcode chunk_pace from `batches` (default 0) recorded samples of `chunks` chunks taking `nanos` ns each batch.
    /// Reply: avg_ns_per_chunk, desired, interval, window, unacked, max_unacked, second_interval, window_rule_default.
    ChunkPace { #[serde(default)] budget_ns: Option<u64>, #[serde(default)] peers: Option<u32>, #[serde(default)] queued: Option<u32>,
        #[serde(default)] batches: Option<u32>, #[serde(default)] chunks: Option<u32>, #[serde(default)] nanos: Option<u64> },
    /// Read-only: headless sim-thread switch (`VOXEL_SIM_THREAD=1`) and the step thread report.
    /// Reply: sim_thread_env, sim_thread_enabled, steps.
    SimThreadProbe {},
    /// Read-only: evaluates a wand cast block for `slots` (up to 4 spell ids) under `budget` (default 0 = off).
    /// Reply: truncated, actions, mana_cost, budget_default.
    CastEvalProbe { #[serde(default)] wand: Option<u32>, #[serde(default)] slots: Option<Vec<u32>>, #[serde(default)] budget: Option<u32> },
    /// Read-only: ripple field state. Reply: cells, peak_m, revision, empty, column_limit, max_columns, cut.
    RippleProbe {},
    /// Read-only: storm bucket index vs full storm walk on `samples` (default 256, max 4096) fibonacci-sphere points.
    /// Reply: storm_count, cells, used_cells, longest_list, entries, samples, mismatches, max_delta, max_bucket_len.
    StormIndexProbe { #[serde(default)] seed: Option<u32>, #[serde(default)] days: Option<f64>, #[serde(default)] samples: Option<u32> },
    /// Read-only: dungeon purpose table (gate 696) and whether `generator` (default current) enables it.
    /// Reply: version, active, rows, kinds, shapes, purposes, strip_widths, strip_heights, clear_clutter, sizes.
    PurposeProbe { #[serde(default)] generator: Option<u32> },
    /// Reports water/thermal quota and counted cellular work; toggles settled cool-gas conduction skip when `cool_gas_skip` is given and hydrostatic head pre-check when `fast_pressure_head` is given; `reset_counters` zeroes hydrostatic skip/BFS counters.
    /// Reply: water_cell_quota, quota_active, cellular_steps, cells_stepped, peak_cells_in_step, budget_exhausted_steps, fast_pressure_head, fast_pressure_head_skips, fast_pressure_head_bfs, fast_pressure_head_pref_roundtrip, cool_gas_skip, cool_gas_skips.
    WaterProbe { #[serde(default)] low_power: Option<bool>, #[serde(default)] near_lane_eighths: Option<u32>, #[serde(default)] near_radius_m: Option<u32>, #[serde(default)] catch_up_cap: Option<u32>, #[serde(default)] cool_gas_skip: Option<bool>, #[serde(default)] far_half_rate: Option<bool>, #[serde(default)] thermal_far_half_rate: Option<bool>, #[serde(default)] fast_pressure_head: Option<bool>, #[serde(default)] thermal_idle_stagger: Option<bool>, #[serde(default)] thermal_cell_quota: Option<u32>, #[serde(default)] reset_counters: bool, #[serde(default)] probe_deep_pool: bool, #[serde(default)] probe_thermal_stagger: bool, #[serde(default)] probe_skips: bool, #[serde(default)] cellular_far_half: Option<bool>, #[serde(default)] probe_ice_melt: bool, #[serde(default)] warm_air_melt: Option<bool>, #[serde(default)] thermal_step_quota: Option<bool> },
    /// Sets the granular (sand/gravel/ash/fallout) per-tick cell quota when `quota` is given (0 = unlimited)
    /// and/or toggles settled-grain diagonal slope skip when `slope_skip` is given.
    /// Reply: granular_cell_quota, granular_cells_last_tick, granular_cells_deferred, granular_slope_skip, granular_slope_skips.
    /// `drainage_budget` caps drained water cells per step (0 = unbounded); reply adds
    /// drainage_budget, drainage_cells_last_tick, drainage_cells_deferred, drainage_round_robin.
    /// `drainage_round_robin` toggles the tick-seeded rotating window over budgeted cells (default off).
    GranularQuota { #[serde(default)] quota: Option<u32>, #[serde(default)] slope_skip: Option<bool>, #[serde(default)] drainage_budget: Option<u32>, #[serde(default)] drainage_round_robin: Option<bool>, #[serde(default)] film_settle: Option<bool>, #[serde(default)] fluid_step_quota: Option<bool>, #[serde(default)] fixed_env_quota: Option<bool>, #[serde(default)] probe_fluid_quota: Option<u64>, #[serde(default)] tiered_far_env: Option<bool>, #[serde(default)] tiered_fluid_cadence: Option<bool>, #[serde(default)] env_sim_quota: Option<u32>, water_transfer_quota: Option<u32>, trace_ticks: Option<u32>, env_far_prune: Option<bool>, #[serde(default)] cellular_outer_quota: Option<bool>, #[serde(default)] far_fluid_stride: Option<bool> },
    /// Read-only: drops a seeded column of matter through one fine sub-brick (`seed` default 1, `steps` default 120, max 2048).
    /// Reply: steps, cells_moved, occupied_before, occupied_after, digest.
    FineBricksProbe { #[serde(default)] seed: Option<u64>, #[serde(default)] steps: Option<u32> },
    /// Read-only: feeds a governor 600 ticks with a single cut every 10 ticks (`narrow_after` default 1 = old path, clamped 1..=8).
    /// Reply: narrow_after, narrowings, final_radius_m.
    /// Read-only: runs the FineJobs promote queue on a seeded 32x8x32 mixed patch (`seed` 1, `steps` 240 max 2048, `radius` 8..=48 default 24, `capacity` 512).
    /// Reply: steps, radius, attempted, promoted, demoted, outside_radius, pool_blocked, pending, fine_blocks, fine_free_slots, digest, deterministic, peak_pending, peak_pending_le_capacity, peak_tick_attempts, tick_attempts_le_max, request_refused, refusals_only_when_full, hysteresis, first_demote_tick, demote_respects_hysteresis, fine_pool_capacity, cap32{capacity,request_refused,peak_pending,pending,refuses_when_stepped,peak_le_cap,refusals_only_when_full,deterministic,pool_conserved}, matter{solid_before,liquid_before,solid_after,liquid_after,solid_conserved,seeded_nonzero,jobs_only{promoted,demoted,solid_conserved,liquid_conserved}}, pool_conserved, pool_pressure{pool,pool_blocked,fine_blocks,free_slots,conserved,within_pool,blocks_when_full,pending_le_capacity}.
    FineJobsProbe { #[serde(default)] seed: Option<u64>, #[serde(default)] steps: Option<u32>, #[serde(default)] radius: Option<u32>, #[serde(default)] capacity: Option<usize> },
    FineGovernorProbe { #[serde(default)] seed: Option<u64>, #[serde(default)] steps: Option<u32>, #[serde(default)] budget_cells: Option<u32>, #[serde(default)] narrow_after: Option<u32> },
    /// Read-only: the explain_recall gate (VOXEL_EXPLAIN_RECALL env or explain_recall.pref); `enabled` is ignored.
    /// Reply: pref_on, env_set, file_set, recall_active.
    ExplainRecallProbe { #[serde(default)] enabled: Option<bool> },
    /// Read-only: walks a fresh footstep Tracker `metres` (default 10, max 1000) at the walk-phase rate; `crouch` halves gain.
    /// Reply: step_spacing_m, steps, first_gain, expected_steps.
    /// Read-only: wand move-clip switch (`VOXEL_WAND_MOVE_CLIP`) and the stored move pose.
    /// Reply: move_clip_enabled, move_pose_present, move_pose_offset, move_pose_pitch.
    ViewmodelObserve {},
    FootstepProbe { #[serde(default)] metres: Option<f32>, #[serde(default)] crouch: Option<bool> },
    /// Read-only: night kill drops for species `kind` (default 0) as if killed `burning` (default false), mirroring night.rs kill_method_yields.
    /// Reply: kill_method_yields, kind, known, burning, has_cooked, cooked, drops [{item, min, max, swapped}].
    GroundMeshProbe { #[serde(default)] shapes: Option<u32> },
    /// Read-only near-field surface census (mesh::surface_capture) within `radius_m` (default 16, max 64) of the player.
    /// Reply: radius_m, radius_cells, columns, unloaded, top, riser_face, bedrock_beds, pairs, treads, risers, riser_milli,
    /// ..., bedrock_runs, bedrock_thickest (longest exposed run per block), bedrock_max_run.
    /// `generated` (default false) reads unloaded cells via World::get (edits + generator), radius capped at 96 cells.
    SurfaceCaptureProbe { #[serde(default)] radius_m: Option<u8>, #[serde(default)] bedrock: Vec<String>, #[serde(default)] ignore: Vec<String>, #[serde(default)] generated: bool },
    /// Read-only: vents near `x`,`z` (metres, default 0) at game time `time_s` (default 0), as volcanism::tick sees them.
    /// Reply: planet, nearby, active, erupting, lava_vents, max_vents_per_step, lava_per_step, reach_m, eruption_epoch_s, eruption_s.
    PlanetClimate { #[serde(default)] celsius: Option<f64>, #[serde(default)] heat01: Option<f64> },
    VolcanoProbe { #[serde(default)] x: Option<f32>, #[serde(default)] z: Option<f32>, #[serde(default)] time_s: Option<f64> },
    KillDropProbe { #[serde(default)] kind: Option<u32>, #[serde(default)] burning: Option<bool> },
    /// Read-only far-voxel memory: enabled, ring, columns, chunks, tree_kib, bytes_per_chunk, center,
    /// per_step [{step, chunks}] bucketed by assets/far_regions.ron distance (zeros when VOXEL_FAR_VOXELS is off).
    /// Optional `front_to_back` true/false forces the far-voxel nearest-first upload for A/B; null keeps the launch flag.
    /// Optional `instance_cap` true/false forces the nearest-512 far-voxel draw cap; null keeps the launch flag.
    /// `instance_cap_ab_reset` true clears the cap off/on GPU A/B samples first.
    FarVoxelStats { #[serde(default)] front_to_back: Option<bool>, #[serde(default)] instance_cap: Option<bool>, #[serde(default)] instance_cap_ab_reset: bool },
    /// Read-only: loads assets/far_regions.ron; `dist` (chunks, default 0), `current` step (default 0), `hysteresis` (default 0).
    /// Reply: rule_count, steps, desired_far_step (0 when no step applies).
    /// Read-only: ambient the genetics analyzer at `position` would sample, with `local` (default false) forcing the VOXEL_ANALYZER_LOCAL_AMBIENT path.
    /// Reply: local, env_local, temp_c, light, humidity_per_mille, is_analyzer.
    AnalyzerProbe { position: [i32; 3], #[serde(default)] local: Option<bool> },
    FarRegionProbe { #[serde(default)] dist: Option<u32>, #[serde(default)] current: Option<u8>, #[serde(default)] hysteresis: Option<u32> },
    /// Read-only: smeltery material_for(solid) where `solid` is a block name in RON form (default "Iron"... any B variant).
    /// Reply: solid, found, material_index, material_id.
    SmelteryProbe { #[serde(default)] solid: Option<String> },
    /// Read-only: assembles a tool from `materials` (one id per part) for `schema` (default "sword").
    /// Reply: schema, ok, error, traits [{effect,stacks}], resonant, blade_damage, rule_count.
    ToolTraitProbe { #[serde(default)] schema: Option<String>, #[serde(default)] materials: Option<Vec<String>>, #[serde(default)] bank_index: Option<usize> },
    /// Read-only: assets/landmarks.ron rows, optionally only `site_id`. Reply: count, rows[{site_id,width_m,night_glow,color}].
    LandmarkProbe { #[serde(default)] site_id: Option<String> },
    /// Read-only: thin-block support helpers. Request: wall_solid (default true), cells_from_anchor (default 0), anchored_below (default false).
    /// Reply: ladder_supported, plate_span_left (null when out of span), ladder_max_hang, plate_max_span.
    ThinProbe { #[serde(default)] wall_solid: Option<bool>, #[serde(default)] cells_from_anchor: Option<u32>, #[serde(default)] anchored_below: Option<bool> },
    /// Read-only: captured log lines (bounded ring), optionally only `target`; `emit` writes a probe line first when `emit` is set. Reply: count, lines.
    LogProbe { #[serde(default)] target: Option<String>, #[serde(default)] emit: Option<String>, #[serde(default)] level: Option<String> },
    /// Read-only: materials carrying a reaction tag. Reply: tag, count, material_ids (max 64).
    ReactionProbe { #[serde(default)] tag: Option<String> },
    /// Read-only: fence link mask from shaped::links on a virtual neighbourhood (no chunks needed).
    /// `neighbor` air|fence|cobble|stairs (default fence) fills the facings in `sides` (indices 0..4, default all). Reply: links, mask, linked, boxes.
    FenceLinkProbe { #[serde(default)] neighbor: Option<String>, #[serde(default)] sides: Option<Vec<u8>>, #[serde(default)] fence: Option<String> },
    /// Read-only: performer voice settings. Reply: max_voices, steal_policy.
    PerformProbe {},
    /// Read-only: save header label. Reply: magic, save_version.
    SaveMagicProbe {},
    /// Observes live preferences; optional `wand_deck_marks` / `near_fine_first` set those first.
    /// Reply: wand_deck_marks, near_fine_first, coarse_within_64m, near_fine_radius_m, near_selftest_adjacent, near_selftest_far.
    /// Optional `near_detail` ("Full" | "Reduced" | "Off") sets the ground detail level (no remesh).
    PrefProbe { #[serde(default)] wand_deck_marks: Option<bool>, #[serde(default)] near_fine_first: Option<bool>, #[serde(default)] near_detail: Option<String>, #[serde(default)] near_detail_reset: Option<bool> },
    /// Read-only: conversions.ron row `row` (default 0) run on `available` input units (default 0).
    /// Reply: rows, label, consumable, product, batches, produced, remainder.
    ConversionProbe { #[serde(default)] available: Option<u32>, #[serde(default)] row: Option<u32> },
    /// Read-only: VOXEL_CA_REGION CPU region readout.
    /// Reply: env_switch, loaded, last_region_step_present, tick, hash, applied_sequence.
    CaRegionProbe {},
    /// Read-only: audio mixer globals (no request fields).
    /// Reply: sink, mixer_level, master_volume, volume, underruns, status.
    MixerProbe {},
    /// Read-only: entity_anim table. Optional kind (default "default"), pos [x,y,z], clip+bone+tick for a pose.
    /// Reply: kind, found, clips, variants, variant_index, variant_name, pose.
    EntityAnim { #[serde(default)] kind: String, #[serde(default)] pos: [i32; 3], #[serde(default)] clip: Option<String>,
        #[serde(default)] bone: Option<String>, #[serde(default)] tick: Option<u32> },
    /// Read-only: authored resident records. Optional `id` (default 3).
    /// Reply: id, name, record_count, titles, voices, graph_nodes, graph_enabled, waterworks, generator_version.
    ResidentRecords { #[serde(default)] id: Option<u32> },
    /// Read-only: brewing stand fuel rule. Reply: fuel_item, fuel_brews, system_enabled, needs_fuel.
    BrewingFuelProbe {},
    /// Read-only: advancement state. Optional `id` selects one advancement.
    /// Reply: level, xp, unlocked_count, total, unlocked_ids (max 64), found, id, met, progress, target, reward_xp, unlocked.
    AdvancementProbe { #[serde(default)] id: Option<String> },
    /// Read-only: vacuum boiling rules and the fate of water at `celsius` (default sunlit_c) under `pressure_pa` (default sealed_pressure_pa).
    /// Reply: sun_axis, sunlit_c, shaded_c, sealed_pressure_pa, max_changes, sublimate_below_pa, orbit_axes, orbit_period_turns, celsius, pressure_pa, vapour_pressure_pa, fate.
    /// Read-only: orbital booking state. Reply: booking_channels_env, booking_status ([x,y] or null), booking_label (string or null).
    OrbitalProbe {},
    /// Observes the orbital chart sample budget; optional `on` sets the deterministic flag first.
    /// Reply: deterministic, mode, samples_per_step, evaluated, deferred.
    OrbitalChartBudget { #[serde(default)] on: Option<bool> },
    BoilingProbe { #[serde(default)] celsius: Option<f64>, #[serde(default)] pressure_pa: Option<f64> },
    /// Read-only: hell gate state. Reply: world_type, nether, enabled, focused, health, feet_y_m, in_focus_zone, gate_floor_m.
    HellGateProbe {},
    /// Read-only: megastructure kinds and detail tuning. `slant_m` (default 0) feeds detail_level.
    /// Reply: far_tier_switch, far_detail, vertices_emitted, hull_range_lengths, slant_m, kinds[{name,altitude_m,bound_m,length_m,detail,prev_far_tier}].
    /// The reply adds megastructure_rebuilds (piece assets built by the latest sky build),
    /// rebuilds_total and sky_builds_total.
    MegastructureProbe { #[serde(default)] slant_m: Option<f64> },
    /// Read-only: powered crater numbers for a swing at charge `fraction` (default 1.0).
    /// Reply: base_radius_m, powered_radius_m, cell_budget, drain_per_cell, cost, battery_energy, charged.
    CraterProbe { #[serde(default)] fraction: Option<f32> },
    /// Read-only: a fresh charged-swing accumulator held for `hold_s`, optionally released.
    /// Reply: full_s, min_fraction, hold_s, fraction, display, released, radius_m.
    ChargeProbe { #[serde(default)] hold_s: Option<f32>, #[serde(default)] release: Option<bool>, #[serde(default)] barrel: Option<u32> },
    /// Read-only: look-target and prompt at the player, optional block/shelf at `pos`.
    /// Reply: target, prompt{title,action}, block, shelf_item.
    InteractProbe { #[serde(default)] pos: Option<[i32; 3]> },
    /// Food by display name `food`; `give` inserts one first, `eat` eats it.
    /// Reply: found, eaten, hunger, returns, has_returns, count_before, count_after.
    ItemLedger { #[serde(default)] limit: Option<usize> },
    FoodProbe { #[serde(default)] food: String, #[serde(default)] give: bool, #[serde(default)] eat: bool },
    /// Read-only: farming quarter job state. Reply: found, completed, residents, housing_demand, lot_count, occupied_lots, market_cover_lots, frontage_lots, paused.
    QuarterProbe {},
    /// Read-only: field_ops.ron row `row` (default 0) shape/cost evaluator.
    /// Reply: found, rows_loaded, row, id, cells, cost_mj, period, shape.
    FieldProbe { #[serde(default)] row: Option<usize> },
    /// Read-only: goals.ron row by `id` (else by `row` index, default 0) and its giver text.
    /// Reply: found, rows_loaded, row, id, title, giver, has_giver, done, givers.
    GoalGiver { #[serde(default)] id: Option<String>, #[serde(default)] row: Option<usize> },
    /// Read-only: painted stockpile zones. Reply: empty, count, max_zones, stockpile, zones[{id,min,max,priority,filter}].
    ZoneLayerProbe {},
    /// Read-only: scratch vm Display (not in World) runs a program that stores 7 in local 0 then faults on an empty stack.
    /// Reply: fault, locals0, rollback, steps.
    VmProbe { #[serde(default)] fault_rollback: Option<bool>, #[serde(default)] fault: Option<bool> },
    /// Read-only: scratch train (not in World): stops, arrive, step `ticks`, optional rail collapse then rerail.
    /// Reply: phase, derailed, stop, next, reserved, finished_at.
    TrainProbe { #[serde(default)] stops: Option<Vec<u32>>, #[serde(default)] dwell: Option<u32>, #[serde(default)] ticks: Option<u32>,
        #[serde(default)] collapse: Option<bool>, #[serde(default)] rerail: Option<bool>,
        #[serde(default)] blocked: Option<bool>, #[serde(default)] rival_station: Option<u32> },
    /// Read-only: elven exchange offer quote and stock left (same math as the trade panel).
    /// Reply: offer, units, paid, received, left_in_stock.
    ExchangeProbe { #[serde(default)] offer: Option<String>, #[serde(default)] units: Option<u32>, #[serde(default)] buys: Option<u32> },
    /// Read-only: transmutation table convert() with every table item known.
    /// Reply: rows, from, to, count, made, leftover_value (null when not convertible).
    TransmuteProbe { #[serde(default)] from: Option<String>, #[serde(default)] to: Option<String>, #[serde(default)] count: Option<u32> },
    /// Read-only: boiler node at `pos`, else the lowest-position boiler-mode generator.
    /// Reply: found, pos, enabled, status, mode, flow, burn, water, separator_water_mg, active, exhaust.
    BoilerProbe { #[serde(default)] pos: Option<[i32; 3]> },
    /// Read-only: factory script limits and installed programs; optional `src` is parsed only.
    /// Reply: limits_loaded, max_installed, fuel_per_tick, installed, parse_ok, parse_nodes, scripts.
    ScriptProbe { #[serde(default)] src: Option<String> },
    /// Read-only: recipe blocker of the node at `pos`, else the lowest-position node with one.
    /// Not gated by the automation system. Reply: found, pos, kind, missing, has_process.
    RecipeProbe { #[serde(default)] pos: Option<[i32; 3]> },
    /// Read-only: coke oven / blast furnace controller at `pos`, else the lowest-position one.
    /// Reply: found, pos, kind, formed, mode, temperature, working_temperature, controllers.
    MultiblockProbe { #[serde(default)] pos: Option<[i32; 3]> },
    /// Read-only: isotope separator (gas tank mode 11) at `pos`, else the lowest-position one.
    /// Reply: found, pos, status, recipe, mode, row_count, separators.
    IsotopeProbe { #[serde(default)] pos: Option<[i32; 3]> },
    /// Read-only: pack the portable-capable node at `pos` (else the lowest-position one) as a kit, without removing it.
    /// Reply: found, pos, packable, error, kind, energy, upgrade, mode, limit, is_tank, header, payload, roundtrip.
    PortableProbe { #[serde(default)] pos: Option<[i32; 3]> },
    /// Read-only: induction node at `pos`, else the lowest-position formed induction cell.
    /// Reply: found, pos, kind, formed, energy, store_cap, store_rate, pool, formed_cells.
    /// Optional `link_to` [x,y,z] (with `owner`, `frequency`, `want`) first calls wireless_cell_link from `pos`; reply adds `link`.
    InductionProbe {
        #[serde(default)] pos: Option<[i32; 3]>,
        #[serde(default)] link_to: Option<[i32; 3]>,
        #[serde(default)] owner: Option<u64>,
        #[serde(default)] frequency: Option<u32>,
        #[serde(default)] want: Option<u32>,
        /// When true, bind_pylon(pos, link_to, owner, frequency) before linking.
        #[serde(default)] bind: Option<bool>,
    },
    /// Read-only: steam turbine (GasGenerator mode 1) node at `pos`, else the first active one.
    /// Reply: found,pos,kind,enabled,status,mode,upgrade,water,separator_water_mg,condensate_mg,layouts,active.
    TurbineProbe { #[serde(default)] pos: Option<[i32; 3]> },
    /// Read-only: build guide for the multiblock controller at `pos` (size default 3).
    /// Reply: found, pos, size, status, missing, cells[{pos,brick}] (first 64).
    GuideProbe { pos: [i32; 3], #[serde(default)] size: Option<i32> },
    /// Read-only: exhaust duct routing rules for a duct `mode` and per-species mass `exhaust` (6).
    /// Reply: mode, accepts (per species bool), passes (gate open).
    RoutingProbe { #[serde(default)] mode: u32, #[serde(default)] exhaust: [u32; 6] },
    /// Read-only: villager trade state from world.travel. Reply: villager, tier, trades_done, rows_used [[row,uses]], villagers_traded.
    TravelInspect { #[serde(default)] villager: u32 },
    /// Read-only: fixed-step turret trial (turret.ron rules) on given candidates [id,[x,y,z],hostile].
    /// Reply: shots, targets, ammo_left, first_tick.
    TurretProbe { #[serde(default)] from: [i32; 3], #[serde(default)] ammo: u32, #[serde(default)] hostile_only: bool, #[serde(default)] candidates: Vec<(u64, [i32; 3], bool)>, #[serde(default)] ticks: u32 },
    /// Read-only: runs an in-memory headless measurement (or named scenario under assets/scenarios). Reply: ticks, hash, failures, trace_len, step_time, checkpoint, travel, trace.
    HeadlessObserve { #[serde(default)] scenario: Option<String>, #[serde(default)] step_ticks: u32, #[serde(default)] checkpoint: bool, #[serde(default)] travel: bool, #[serde(default)] trace_path: Option<String>, #[serde(default)] region_ticks: u32, #[serde(default)] shark_ticks: u32, #[serde(default)] shark_start: [f32; 3], #[serde(default)] shark_prey: Vec<[f32; 3]>, #[serde(default)] resume_ticks: u32 },
    /// Read-only: round-trips claim rules through rules_to_text/rules_from_text on a copy. Optional `text` replaces the live rules as input.
    /// Reply: rules_text, rule_count, round_trip_equal, text_stable.
    ClaimsRoundtripProbe { #[serde(default)] text: Option<String>, #[serde(default)] cell: Option<[i32; 3]>, #[serde(default)] actor: Option<String> },
    /// Runs a small in-memory headless scenario (own world; live game untouched). Reply: ticks, hash, failures, frame_steps, trace_len, generate{chunks,skipped,content_hash}, edit_fanout{edits,dirty_chunks}.
    HeadlessProof { #[serde(default)] radius_chunks: u8, #[serde(default)] passes: u8, #[serde(default)] edits: u16, #[serde(default)] edit_radius: u8, #[serde(default)] frame_steps: u8, #[serde(default)] ticks: u32, #[serde(default)] shark_ticks: u32, #[serde(default)] shark_start: [f32; 3], #[serde(default)] shark_prey: Vec<[f32; 3]> },
    /// Read-only: composed shader source sizes and fingerprints. Reply: input_count, composed[{name,bytes,fingerprint}].
    ShaderSourcesProbe {},
    /// Read-only startup ledger. Reply: backend, seeded_bytes, saved_bytes, pipelines, pipelines_ms_total,
    /// slowest[{label,ms}] (up to 8), time_to_first_frame_ms (from GPU device creation; null until a world frame).
    Startup {},
    /// Read-only: sums the last 120 shadow frames. Reply: capacity, frames, frames_drawing, whole_draws, staged_draws,
    /// patched_draws, cascades[{cascade,whole_draws,staged_draws,patched_draws}], causes{force,mesh,coverage_handoff,
    /// receivers_uncovered,wind,refit}, reset. `reset: true` clears the ring after reading.
    /// `cascade_radius_cull: bool` sets the opt-in far-chunk shadow cull before reading (omitted = unchanged).
    ShadowStats { #[serde(default)] reset: Option<bool>, #[serde(default)] cascade_radius_cull: Option<bool>, #[serde(default)] caster_distance_cap: Option<bool>, #[serde(default)] terrain_max_dist_m: Option<u32>, #[serde(default)] terrain_max_dist_from_layer: Option<u32>, #[serde(default)] terrain_max_dist_pages: Option<bool>, #[serde(default)] far_subsurface_cull: Option<bool>, #[serde(default)] far_cascade_dirty_gate: Option<bool>, #[serde(default)] far_cascade_dirty_gate_beyond_64m: Option<bool> },
    /// Terrain GPU cost split: `frames` (1..600) starts N full then N 1x1-scissor frames; without it, reports.
    /// Reply: active, started, done, drawing, cancelled, frames, full_samples, vertex_only_samples, full_ms_avg,
    /// full_ms_p95, vertex_only_ms_avg, vertex_only_ms_p95, fill_ms, triangles, draws, view_distance.
    /// `split_prepass: true` adds N unscissored frames timed to the prepass end; adds prepass_samples,
    /// prepass_missing, prepass_ms_avg, prepass_ms_p95, color_ms_avg (full minus prepass).
    /// `low_power_terrain: bool` sets the "Faster distant terrain" preference live (not saved)
    /// before the reply, so `terrain_savers` can be A/B'd from one session.
    /// `far_shadow_cadence: N` sets the far shadow cascade cadence live (1..=8, not saved).
    /// `prepass_auto: bool` sets the `terrain_prepass_auto` preference live (not saved) and
    /// adds the `prepass_auto` report to the reply, for interleaved on/auto A/B runs.
    TerrainCostSplit { #[serde(default)] frames: Option<u32>, #[serde(default)] split_prepass: bool, #[serde(default)] cutout_range_m: Option<f32>, #[serde(default)] ring_budget_ms: Option<f32>, #[serde(default)] low_power_terrain: Option<bool>, #[serde(default)] detail_range_m: Option<f32>, #[serde(default)] translucent_range_m: Option<f32>, #[serde(default)] front_to_back: Option<bool>, #[serde(default)] far_shadow_cadence: Option<u8>, #[serde(default)] prepass_auto: Option<bool>, #[serde(default)] prepass_auto_hold: Option<bool>, #[serde(default)] indirect_cadence: Option<bool>, #[serde(default)] prepass_cutoff: Option<bool>, #[serde(default)] prepass_cutoff_chunks: Option<u32>, far_min_indices: Option<i64>, #[serde(default)] near_depth_prepass_only: Option<bool>, #[serde(default)] horizon_cull: Option<bool> },
    /// Read-only: recomposes modules from VOXEL_SHADER_DEV_DIR and validates each on the CPU (naga); pipelines untouched.
    /// Reply: supported, dir, modules, failed[{name,message}], read_errors, elapsed_ms; without the dir: supported=false, error.
    ShaderCheck {},
    /// Read-only: structure language table audit. Reply: ok, families, finding_count, findings[<=16 strings], truncated.
    StructureLanguageAudit {},
    /// Read-only: world generator version and the pinned golden digest rows. Reply: generator, current_default, pin_rows, pinned_versions; with include_unpinned also unpinned_versions, unpinned_count.
    GoldenProbe { #[serde(default)] include_unpinned: bool },
    /// Read-only: blueprint files with content hashes. Reply: count, shown, entries[{name,hash,bytes,size}].
    BlueprintLibrary {},
    /// Read-only: reliquary records. Reply: count, shown, records[{site,kind,state,boss_defeated}], boss_defeated, area_gates.
    ReliquaryProbe { #[serde(default)] site: Option<[i32; 3]> },
    /// Read-only: multiplayer anchor rotation. Reply: enabled, anchor_index, anchor_id.
    AnchorProbe { #[serde(default)] ids: Vec<u64>, #[serde(default)] tick: u64 },
    /// Optionally lights TNT at `ignite`, steps tnt fuses `steps` fixed steps (max 2000).
    /// Reply: ignited, fuses_lit, max_fuses, queued_blast_cells, debris_bodies, volume_bodies.
    TntProbe { #[serde(default)] ignite: Option<[i32; 3]>, #[serde(default)] steps: u16 },
    /// Read-only: startup natural-swarm switch (`VOXEL_NATURAL_SWARMS=1`).
    /// Reply: natural_swarms_env, natural_swarms_enabled.
    SwarmProbe {},
    /// Loaded residents and guard posts; optionally post, release, or open the command view.
    Residents {
        #[serde(default)] post: Option<(u32, [f32; 3])>,
        #[serde(default)] release: Option<u32>,
        #[serde(default)] view: Option<bool>,
        #[serde(default)] select: Option<u32>,
    },
    Describe { #[serde(default)] system: Option<String> },
    Inspect { #[serde(default)] sections: Vec<String> },
    Survey { radius_m: f32 },
    Tune { revision: u64, values: BTreeMap<String, Value> },
    /// Live horizon occlusion switch: true/false override, null returns to the env choice.
    /// `stream_completions` (1..64) and `stream_stage_ms` (1..8) set the live
    /// streaming stage limits; omitted or null returns each to its startup value.
    Cull { revision: u64, #[serde(default)] horizon: Option<bool>,
        #[serde(default)] stream_completions: Option<usize>, #[serde(default)] stream_stage_ms: Option<f32>,
        /// Cave-walk time budget in microseconds (500..16000); omitted returns to 3000.
        #[serde(default)] walk_budget_us: Option<u32>,
        /// Live GPU frustum cull: true/false override, null or omitted returns to `VOXEL_GPU_CULL`.
        #[serde(default)] gpu_cull: Option<bool>,
        /// Live GPU cull check readback (counts GPU vs CPU visible): null or omitted returns to `VOXEL_GPU_CULL=check`.
        #[serde(default)] gpu_cull_check: Option<bool>,
        /// Live GPU horizon cull (needs the GPU cull): null or omitted returns to `--gpu-horizon-cull`.
        #[serde(default)] gpu_horizon_cull: Option<bool>,
        /// Re-pack long-quiet edited mesh sources (default off); omitted leaves it unchanged.
        #[serde(default)] repack: Option<bool>,
        /// Live far-region governor switch; null or omitted returns to the `far_governor` preference.
        #[serde(default)] far_governor: Option<bool>,
        /// Live compacted terrain count draws (needs `--indirect-compact` at launch); null or omitted returns to the launch switch.
        #[serde(default)] compact: Option<bool>,
        /// Terrain screen-size cull in pixels (needs the GPU cull); null or omitted turns it off.
        #[serde(default)] min_proj_px: Option<f32>,
        /// Live `--terrain-cull-min-px` equivalent (diameter px, 64 m near floor); wins over `min_proj_px` when set.
        #[serde(default)] min_diameter_px: Option<f32>,
        /// Chunk radius beyond which streamed chunks skip the activity scan; null or omitted scans all.
        #[serde(default)] discover_radius: Option<i32>,
        /// Cancel far terrain jobs while near chunks wait for slots; null or omitted follows the launch flag.
        #[serde(default)] cancel_stale: Option<bool>,
        /// Synthetic far governor feed `[stage_ms, frames]` (frames capped at 20000); needs the governor on.
        #[serde(default)] far_governor_feed: Option<(f32, u32)>,
        /// Coarse terrain ring start bias (4-chunk steps, 0..=8); null or omitted returns to the `terrain_coarse_ring_bias` preference.
        #[serde(default)] coarse_ring_bias: Option<u32>,
        /// Far terrain job cap under rising frame backpressure (0 = off, max 32); null or omitted follows `--stream-far-cap`.
        #[serde(default)] stream_far_cap: Option<u32> },
    Material { revision: u64, family: usize, tint: [f32; 3], roughness: Option<f32>, reflectance: Option<f32> },
    Model { revision: u64, asset: String, text: String },
    Undo { revision: u64 },
    Reset { revision: u64 },
    Vitals { mana: Option<f32>, health: Option<f32>, hunger: Option<f32> },
    Text { key: String, #[serde(default)] locale: Option<String> },
    Perks { xp: Option<u32>, buy: Option<u8> },
    Camera { position_m: [f64; 3], yaw: Option<f32>, pitch: Option<f32> },
    Walk { seconds: Option<f32>, yaw: Option<f32>, #[serde(default)] jump: bool,
        #[serde(default)] avoid_hazards: bool },
    Hands { #[serde(default)] swap: bool, #[serde(default)] equip_torch: bool },
    /// Inspect the expedition or press the ordinary weight-use action once.
    Manyfold { #[serde(default)] use_weight: bool },
    ForgeReview { #[serde(default)] material: Option<String> },
    Time { fraction: f32 },
    /// Session-only view distance / LOD override; every field optional, never saved.
    View { #[serde(default)] view_distance_chunks: Option<i32>,
        #[serde(default)] lod_start_chunks: Option<i32>,
        #[serde(default)] lod_levels: Option<u8>,
        /// Restore the settings seen by the first `view` call this session.
        #[serde(default)] revert: bool,
        /// File the open perf window under the current settings and start a new one, without a change.
        #[serde(default)] close: bool,
        /// Empty the sweep table before anything else this call.
        #[serde(default)] clear: bool,
        /// Sweep driver: once the live window is settled, file it (if this distance is a missing
        /// 8/16/32/64 target) or move to the next missing target; otherwise change nothing.
        #[serde(default)] advance: bool },
    /// `metrics` (default off): analyse an already saved capture of this name read-only
    /// (shadow luma, grey lift, edge speckle) instead of refusing it as existing.
    /// `compare` (with `metrics`): a second saved capture name; the reply adds its metrics and
    /// the deltas (compare minus name) for before/after scene checks. Both files are read-only.
    /// `region` `[x, y, width, height]` (with `metrics`) limits the analysis to that pixel rectangle.
    /// `reference` + `compare` `lifted`|`speckled`: before/after against a built-in variant pattern.
    /// `reference` (with `metrics`): analyse a fixed built-in 8x8 test pattern instead of a file
    /// (works headless; expected median 128, dark quartile 32, grey lift 0.25, speckle 1/36).
    Capture { name: String, #[serde(default)] metrics: bool, #[serde(default)] compare: Option<String>,
        #[serde(default)] region: Option<[u32; 4]>, #[serde(default)] reference: bool,
        /// Optional 0..=1 cover for `stats.overcast_shadow_tint` (read-only; default = staged sky).
        #[serde(default)] cloud_cover: Option<f32> },
    /// Read-only (needs `--capture-ice-overcast-metrics`): overcast shadow-floor ratio and ice-edge
    /// speckle density for `before` and optional `after`. `reference:true` reads built-in patterns
    /// (names: none, lifted, speckled, tinted, edge_speckled, iced, ice_speckled); else saved capture names.
    CaptureOvercastIceMetrics { #[serde(default)] before: Option<String>, #[serde(default)] after: Option<String>,
        #[serde(default)] reference: bool, #[serde(default)] cloud_cover: Option<f32> },
    /// Overwritten downscaled live frame (`captures/_live.png`) for the editor viewport.
    Frame { #[serde(default)] max_width: Option<u32> },
    /// Picture style for dev captures: show or hide the HUD and the first-person hands. Omitted fields keep their state.
    FrameStyle { #[serde(default)] hud: Option<bool>, #[serde(default)] hands: Option<bool> },
    /// Where the sun and moon stand for the player: bearing (degrees, 0 north, 90 east) and elevation,
    /// from the same lighting the renderer uses.
    SkyState {},
    /// Read-only light terms from the frame lighting last uploaded (linear) plus an isolated-pixel
    /// count on the last `capture` image (luma off its 3x3 median by more than 0.25).
    LightTerms {},
    /// A/B capture with a `VOXEL_*` switch forced off then on, one phase per call so frames run
    /// between them: `a` (switch off, queue `a.png`), `b` (switch on, queue `b.png`), `compare`
    /// (clear the override, compare both images under `target/axiom-dev/ab-capture`; also adds
    /// read-only `metrics_a`/`metrics_b`/`metrics_delta` shadow luma, grey lift and edge speckle),
    /// `status` (read-only poll) or `cancel` (drop a queued A/B capture and restore the switch).
    CaptureSwitchAb { switch: String, #[serde(default)] phase: String, #[serde(default)] settle_frames: u32,
        #[serde(default)] position_m: Option<[f64; 3]>, #[serde(default)] yaw: Option<f32>, #[serde(default)] pitch: Option<f32> },
    /// Pinned-scene capture on the loaded save, one phase per call: `queue` (pose `[x,y,z,yaw,pitch]`
    /// in m/radians, `hour` 0..24, `cloud_cover` 0..1, `label`; pins hour and cover, queues
    /// `target/captures/<label>.png` after `settle_frames` (default 120, max 600)), `result` (shadow
    /// luma / edge speckle metrics, settle frames, generator, `repeat` delta against the last result
    /// with the same label; restores hour and cover) or `release`. `wait_idle` (default false) also
    /// holds the capture after the settle until streaming is quiet and prewarm is done, or 600 frames.
    SavedSceneCapture { #[serde(default)] phase: String, #[serde(default)] save: String, #[serde(default)] label: String,
        #[serde(default)] pose: Option<[f64; 5]>, #[serde(default)] hour: Option<f32>, #[serde(default)] cloud_cover: Option<f32>,
        #[serde(default)] settle_frames: Option<u32>, #[serde(default)] wait_idle: bool },
    /// Sets a weather preset (clear, partly, overcast, storm, winter) and rebuilds the drawn cloud
    /// field at once; the chat `weather` command leaves the field to refresh over many seconds.
    WeatherSet { weather: String },
    /// Rolling frame-time percentiles from the live session.
    /// `tail: true` adds `slow_tail` (CPU stages of frames at or above p95,
    /// `dominant` top stage, `worst_frame` top-3 stages of the slowest frame, and
    /// `excess_over_avg_ms`/`dominant_excess`: stages that grow most in the tail vs the window average;
    /// after a `mark`, `previous`/`delta` compare threshold, over_two_budgets and dominant with the closed window).
    /// `min_frames` (with `mark`): a closing A/B window with fewer frames is not filed (`filed: "short"`).
    Perf { #[serde(default)] tail: bool, #[serde(default)] mark: bool, #[serde(default)] side: Option<String>, #[serde(default)] min_frames: Option<u64> },
    /// Realm layout editor (Gilded Cave): `action` describe, set, reset, reroll, save, export, view.
    Layout { #[serde(default = "describe_action")] action: String, #[serde(default)] values: BTreeMap<String, Value>,
        #[serde(default)] seed: Option<u32>, #[serde(default)] view: Option<String> },
    Spells { #[serde(default = "default_tier")] tier: u32 },
    /// Read-only content probe: field filter evaluation and material table size.
    Observe { #[serde(default)] filter: Option<engine_content::FieldFilter>, #[serde(default)] owner: bool },
    /// Read-only: runs `sequence::advance` once from the given progress, stock and conditions.
    Sequence { #[serde(default)] id: String, #[serde(default)] progress: usize, #[serde(default)] stock: u32,
        #[serde(default)] input_ready: bool, #[serde(default)] output_room: bool, #[serde(default)] powered: bool,
        #[serde(default)] arena_lit: bool, #[serde(default)] arena_sealed: bool, #[serde(default)] boss_engaged: bool,
        #[serde(default)] sigil_attuned: bool, #[serde(default)] research_met: bool, #[serde(default)] contained: bool,
        #[serde(default)] signal: i32, #[serde(default)] boss_tier: u8,
        #[serde(default)] plate_entities: u8, #[serde(default)] plate_weight: u32 },
    /// Industry state; optional setup: `seed` [x,y,z,chemical] sets a tank's chemical (clamped), `draw` [mode,amount]
    /// draws from storage tanks, `deposit` [owner,x,y,z,amount] moves essence into the soul store.
    /// Read-only quarry footprint probe: builds a quarry node at `position` (shape code, width, length, target depth, mode, facing
    /// code 0..3 = +X,-X,+Z,-Z) and reports cells `included` by Shape::includes (first 65536 cells), `limit`, `face_budget`, and
    /// `at` (includes() for each `cells` entry).
    /// Reply also carries run{reviewSave (folder or null), readOnly, files (null or {open,now,unchanged}),
    /// scene{feet_m,yaw,pitch,day,time_of_day,cloud_coverage}} for a `--review-save` launch.
    StorageState {},
    /// Read-only: aspect tags for `name` (tags, primals) plus plane manager state when `planes` is true.
    AspectState { #[serde(default, alias = "target", alias = "item", alias = "block")] name: String, #[serde(default)] planes: bool },
    QuarryProbe { #[serde(default)] position: [i32; 3], #[serde(default)] shape: u8, #[serde(default)] width: u8,
        #[serde(default)] length: u8, #[serde(default)] target: u32, #[serde(default)] mode: u32, #[serde(default)] facing: u8,
        #[serde(default)] cells: Vec<[i32; 3]>, #[serde(default)] live: bool, #[serde(default)] ticks: u32,
        #[serde(default)] kind: Option<String> },
    /// Read-only chip production probe: operations table (optional `name` substring filter) + live stock/jobs/orders/research.
    ProductionProbe { #[serde(default)] name: String, #[serde(default)] give: std::collections::BTreeMap<String, u32>, #[serde(default)] start: Option<(String, [i32; 3])> },
    /// Read-only bin controller probe at `position`: access report `lines`, `members`, stored `stacks`, `stored_total`.
    BinNetwork { #[serde(default)] position: [i32; 3], #[serde(default)] resource: Option<u8>, #[serde(default)] count: u32, #[serde(default)] take: bool, #[serde(default)] give: u32 },
    /// Rigid-body probe: optional `spawn` {cells:[[x,y,z]],velocity:[x,y,z]} calls add_debris (stone cells);
    /// optional `sleep_flood_stagger` toggles the sleeping flood-check stagger at runtime, `reset_counters` zeroes probe/skip counters,
    /// `probe_sleep_stagger` runs an isolated sleeping-body + adjacent-water wake check;
    /// replies `spawned`, `count`, `max_bodies`, `volume_bodies`, `structural_env_off`, `structural_shared`, `support_visits`, `sleep_flood_stagger`, `sleep_flood_skips`, `sleep_flood_probes`, optional `sleep_probe`, `bodies` (up to 8).
    /// Grab tool: optional `grip` {cell:[x,y,z],target:[x,y,z]} takes hold of the body owning `cell` and pulls that voxel to `target`
    /// (voxel coordinates); optional `release` [x,y,z] lets go with that throw velocity in voxels per second. Replies `gripped` (the
    /// call took hold) and `grip` {cell,target} or null.
    RigidProbe {
        #[serde(default)] spawn: Option<RigidSpawn>,
        #[serde(default)] grip: Option<RigidGrip>,
        #[serde(default)] release: Option<[f32; 3]>,
        #[serde(default)] sleep_flood_stagger: Option<bool>,
        #[serde(default)] reset_counters: bool,
        #[serde(default)] probe_sleep_stagger: bool,
        /// Live rigid per-tick quotas `[contacts, fractures]` (0 = unlimited, the default path).
        #[serde(default)] rigid_quota: Option<[u32; 2]>,
        /// Live `--rigid-step-budget` override (0 = unlimited, the default path).
        #[serde(default)] step_budget: Option<u32>,
        /// Live `--rigid-contact-budget` override (absent keeps the startup value).
        #[serde(default)] contact_budget: Option<bool>,
        /// Live `--rigid-far-contact-quota` override (0 = unlimited, the default path).
        #[serde(default)] far_contact_quota: Option<u32>,
        /// Live `--rigid-far-sleep` override (absent keeps the startup value).
        #[serde(default)] far_sleep: Option<bool>,
        /// Live `--rigid-far-substep-cap` override (absent keeps the startup value).
        #[serde(default)] far_substep_cap: Option<bool>,
    },
    /// Read-only host limits (join refusal, command, edit and chunk caps). Replies `limits` object.
    /// Reply also carries latch_presses (VOXEL_MP_LATCH_PRESSES state).
    MultiplayerProbe {},
    /// Wildlife probe: optional `clear`, then `zone` ([centre],radius<=64; max 16) adds a suppression zone.
    /// Replies `systems`, `zones`, `point_suppressed`, `passive_loaded`, `passive_suppressed`, `kind`, `hearing_m`, `sight_m`, `alert_m`.
    /// Steps `ticks` (default 600, max 6000) fixed adventure ticks; reply: ticks, hostile, passive, nav_gravity_ms, nav_wildlife_ms, per_tick_ms.
    NavigationProbe { #[serde(default)] ticks: Option<u32> },
    WildlifeProbe { #[serde(default)] kind: Option<u32>, #[serde(default)] zone: Option<([i32; 3], u32)>,
        #[serde(default)] clear: Option<bool>, #[serde(default)] point: Option<[f32; 3]> },
    /// Read-only zone grid probe (assets/zones.ron): optional `from`/`to` [x,z] and `step`. Replies `enabled`,
    /// `cell`, `cols`, `rows`, `parent`, `from_owner`, `to_owner`, `crossing`, `hand_off` (off|none|sealed|error),
    /// `redeem_first`, `redeem_replay`, `redeem_wrong_zone`.
    ZoneProbe { #[serde(default)] from: Option<[i32; 2]>, #[serde(default)] to: Option<[i32; 2]>, #[serde(default)] step: Option<u64> },
    /// Read-only low-spec state for a logical thread count `threads` (default 8). Replies `active`, `weak`,
    /// `threads`, `background_budget`, `reserved_threads`.
    /// Optional `mesh_workers` (default 2) adds `terrain_workers_cap`, the low-spec bound on terrain workers.
    KernelPoolState {},
    /// Read-only wind table row for `speed` m/s (default 10). Replies `speed`, `bed`, `force`, `rows`.
    WindScaleProbe { #[serde(default)] speed: Option<f32> },
    /// Read-only: fills a scratch brick store with `material` (default 1) over a 16^3 box, steps the integer kernel `steps` (default 4, max 64) ticks.
    /// Reply: blocks, skipped_blocks, changed_blocks, skip_fraction_pct, repeat_equal (a second run gives the same stats).
    /// Read-only: dam_break_200k scenario on its own store. Reply: steps, warmup, p50/p95/max_us, awake_bricks, changed_blocks, digest.
    DamBreakProbe { #[serde(default)] steps: Option<u32>, #[serde(default)] warmup: Option<u32>, #[serde(default)] wall: Option<u8>, #[serde(default)] liquid: Option<u8> },
    KernelSkipProbe { #[serde(default)] material: Option<u8>, #[serde(default)] steps: Option<u32>, #[serde(default)] seed: Option<u32> },
    /// Read-only: scratch brick store of `capacity` (default 4, max 64) bricks; writes one cell into `capacity`+1 distinct chunks.
    /// Reply: capacity, free_before, in_use_before, accepted, pool_full_seen, in_use_after, free_after, chunk_count.
    BrickPoolStats { #[serde(default)] capacity: Option<u32> },
    /// Read-only: fills chunk 0 of a scratch BrickStore with ground below `ground_y` (default 12, max 32), as the bricks bench does.
    /// Reply: ground_y, capacity, bricks_in_use, free_bricks, chunk_count, filled_cells, sample_below, sample_above.
    BrickObserve { #[serde(default)] ground_y: Option<i32> },
    LowSpecProbe { #[serde(default)] threads: Option<usize>, #[serde(default)] mesh_workers: Option<usize> },
    LowSpecPresetProbe { #[serde(default)] near_ground_detail_m: Option<u32>, #[serde(default)] weak_sim_quota: Option<bool>,
        #[serde(default)] apply_quota: Option<bool>, #[serde(default)] apply_ground_detail: Option<bool>,
        #[serde(default)] restore: Option<bool> },
    /// Assembled-body probe: optional `kind`+`origin`+`cells` spawn, `drive` blocks, `ticks` steps (open ground),
    /// `fire` [fuel,oxygen,want] dragon breath, `missile` {fuel,guided,hull,target,ticks}. Replies `spawned`, `bodies`, `configs`, `fire`, `missile`.
    BodyProbe { #[serde(default)] kind: Option<String>, #[serde(default)] origin: [i32; 3], #[serde(default)] cells: Vec<[i32; 3]>,
        #[serde(default)] drive: Option<i32>, #[serde(default)] ticks: u32, #[serde(default)] fire: Option<[i32; 3]>,
        #[serde(default)] missile: Option<[i32; 5]>, #[serde(default)] assemble: Option<[i32; 3]> },
    /// Read-only genetics probe for the individual `seed`: optional ambient temp_c, humidity (per mille), light, flower.
    /// Replies `seed`, `evidence` (per trait), `yield_bonus`, `trait_count`.
    Genetics { #[serde(default)] seed: u64, #[serde(default)] temp_c: i32, #[serde(default)] humidity: u32,
        #[serde(default)] light: u32, #[serde(default)] flower: bool },
    /// Enchanting observer: optional `station` [x,y,z], `mode`, `action` "bind" (runs the table's bind). Replies `table_level`,
    /// `is_table`, `binding`, `crystal_cost`, `xp_cost`, `payout_xp`, `bound`, `xp`, `held_mode`.
    Enchant { #[serde(default)] station: [i32; 3], #[serde(default)] mode: u32, #[serde(default)] action: Option<String> },
    IndustryProbe { #[serde(default)] kelvin: f32, #[serde(default)] seed: Option<[i64; 4]>,
        #[serde(default)] draw: Option<[u32; 2]>, #[serde(default)] deposit: Option<[i64; 5]> },
    /// Read-only ports probe: domains/conduit/channel_look for `kind`, node_names/edges at `position`,
    /// `vars` [(name,value)] + `script` (run_script, script_actions) + `expr` (parse/eval, transfer_allowed).
    LinkProbe { #[serde(default)] src: [i32; 3], #[serde(default)] dst: [i32; 3], #[serde(default)] owner: u64, #[serde(default)] frequency: u32,
        #[serde(default)] colors: Option<[u8; 3]>, #[serde(default)] src_stored: u32, #[serde(default)] dst_stored: u32, #[serde(default)] dst_cap: u32,
        #[serde(default)] edges: Vec<[[i32; 3]; 2]>, #[serde(default)] requests: Vec<(u64, u32)>, #[serde(default)] cap: u32,
        /// [durability, energy, cooldown_ticks]: two warp_travel jumps src->dst at ticks 0 and 1.
        #[serde(default)] warp: Option<[u32; 3]>,
        /// [resource, want, range]: color_linked_transfer between live factory nodes at src/dst using `colors`.
        #[serde(default)] hop: Option<[u32; 3]> },
    /// Read-only transmission observer. `transmitters`/`receivers` are owner-tagged endpoints [x,y,z] at `owner`+`frequency`
    /// (reply own_endpoint_count). `orb` [ox,oy,oz,px,py,pz] + `res`/`want`/`actor`/`bound_owner` runs live orb_deposit;
    /// `modem` [sx,sy,sz,dx,dy,dz] + `msg` runs live modem_post into a scratch inbox.
    /// Read-only factory snapshot: autocraft registration/queue and node count.
    FactoryState {},
    /// Read-only: autocraft plan over a given stock. Reply: ok, steps[{item,runs,ticks,machine}], reserved, error.
    PlanProbe { item: String, #[serde(default)] count: u32, #[serde(default)] stock: std::collections::BTreeMap<String, u32>, #[serde(default)] simulate: u32 },
    /// Read-only: builds a scratch cpu_region::Region from the world (origin defaults to the player cell),
    /// sets prelaunch and the wait streak, and returns Region::summary() plus origin and stall_bound.
    CaRegionState { #[serde(default)] origin: Option<[i32; 3]>, #[serde(default)] prelaunch: bool, #[serde(default)] waits: u32 },
    TransmissionState { #[serde(default)] owner: u64, #[serde(default)] frequency: u32,
        #[serde(default)] transmitters: Vec<[i32; 3]>, #[serde(default)] receivers: Vec<[i32; 3]>,
        #[serde(default)] orb: Option<[i32; 6]>, #[serde(default)] res: u32, #[serde(default)] want: u32,
        #[serde(default)] actor: u64, #[serde(default)] bound_owner: u64,
        #[serde(default)] modem: Option<[i32; 6]>, #[serde(default)] msg: String },
    InventoryProbe { #[serde(default)] alias: String, #[serde(default)] item_alias: String,#[serde(default)] codes: String, #[serde(default)] distance: Option<i32> },
    ActivityState,
    /// Read-only: industry config snapshot (pylon_link period/rate/enabled, species, fuels, captures).
    IndustryConfig,
    /// Read-only: world generator gates from voxel config for `generator` (0 = the live world's). Reply: generator, weighted_deposits, gate, world_generator.
    GateProbe { #[serde(default)] generator: u32 },
    /// Read-only: comfort preferences. Reply: camera_motion_percent, fov_effects_percent, flash_percent, zoom_toggle, sprint_toggle, sneak_toggle, safe_palette, machine_hover_card. Optional request `machine_hover_card` sets that pref first.
    Comfort { #[serde(default)] machine_hover_card: Option<bool>, #[serde(default)] report_ripples: Option<bool> },
    /// Read-only viewmodel clips and moving-item sway probe.
    /// Read-only: wand attachment kick from rapid-fire heat. Optional `heat` (0..1) sets it first.
    /// Reply: heat, kick_m (heat*0.004), rapid_fire_heat.
    ViewmodelProbe { #[serde(default)] heat: Option<f32> },
    /// Read-only (optional `set` toggles the comfort flag): dimmed wand colour at a mana level.
    /// Reply: low_mana_wand_dim, input_rgb, dimmed_rgb, changed.
    WandDimProbe { #[serde(default)] set: Option<bool>, #[serde(default)] mana: Option<f32>, #[serde(default)] max_mana: Option<f32>, #[serde(default)] colour: Option<[f32; 3]> },
    /// Read-only chest I/O state of the machine at `pos`: found, kind, enabled, mode, chest_feeder, processor,
    /// has_output, output_total, output_full_units, adjacent_chests, transfer_limit, interval.
    ChestIoProbe { #[serde(default)] pos: [i32; 3] },
    /// Read-only: runs the activation-crystal comparator on `inputs` ([cell id, level] pairs) with `threshold` (default 1).
    /// Reply: fired (cell ids), level (0-15), mana_level (live mana clamped 0-15, 0 without a world).
    ChipActionProbe { #[serde(default)] inputs: Vec<[u32; 2]>, #[serde(default)] threshold: Option<u8> },
    /// Sets WAND_DRAW_BUDGET (0 = unlimited), optionally simulates `build`; reports budget and draws of the last cast.
    /// Reply: cut_short, message, budget, draws, simulated, budget_set, within_budget, unlimited, remaining, over_budget.
    WandDraw { #[serde(default)] budget: Option<u32>, #[serde(default)] build: Option<super::wand_lab::Build> },
    /// Read-only spell table row by `id` (default 0): name, cost, class, unlock, palette, rows, built_in, found.
    SpellDef { #[serde(default)] id: u32 },
    /// Read-only: cast_hold clip and the wand_cast_hold_sway preference. Optional `t` sample time, `sway` sets the preference.
    /// Reply: wand_cast_hold_sway, has_cast_hold, duration, looped, keys, sample_t, offset, offset_len, rotation.
    CastHoldProbe { #[serde(default)] t: Option<f32>, #[serde(default)] sway: Option<bool> },
    /// Read-only: the rapid_fire recoil clip from viewmodel_clips.ron.
    /// Reply: found, duration, looped, impact, keys, last_key_t.
    RapidFireClipProbe { #[serde(default)] t: Option<f32> },
    /// Read-only: live bosses (optionally only enemy kind id `kind`). Reply: bosses[{kind,phase,health,health_max,position}].
    BossProbe { #[serde(default)] kind: Option<u32> },
    ClipsProbe { #[serde(default)] clip: Option<String>, #[serde(default)] t: Option<f32>, #[serde(default)] moving_item_sway: Option<bool> },
    /// Read-only crop climate probe at `position` for crop table row `row`: reply `rows`, `crop_climate_enabled`, `mean_c`, `day_index`, `warm_enough`, `in_season`, `grow_c`, `seasons`.
    CropProbe { #[serde(default)] position: [i32; 3], #[serde(default)] row: usize },
    /// Read-only: background save service state of an idle service (active, pending, applying, manual, failed, busy, status).
    SaveState,
    /// Read-only: frame rules (deny_tags, faces) and optional `can_camouflage(solid, tags)` / `face_slot(split, face)` evaluation.
    FrameRules { #[serde(default)] solid: Option<bool>, #[serde(default)] tags: Vec<String>, #[serde(default)] split: Option<String>, #[serde(default)] face: usize },
    /// Read-only: spell rows by id (`ids`): reply `spells` [{id,found,element,burst}] and `stacked` burst of all ids.
    SpellProbe { #[serde(default)] ids: Vec<u32> },
    /// Read-only: PlanetConstants of planet `planet` (default "home"): serde-default fields and temp/pressure at `height_m`.
    ClimateProbe { #[serde(default)] planet: String, #[serde(default)] height_m: f64 },
    /// Read-only: the live world's ground climate at column `x`,`z` (default 0) and height `y` (default 64).
    /// Reply: position, mean_c, season_mean_c, swing_c, hemisphere, has_season.
    ClimateField { #[serde(default)] x: i32, #[serde(default)] y: Option<i32>, #[serde(default)] z: i32 },
    /// Read-only: the live world's soil order at voxel column `x`,`z` (default 0), as planet_lab's soil layer reads it.
    /// Reply: position, has_table, order, order_name, sand, silt, clay, organic_pct, ph.
    SoilField { #[serde(default)] x: i32, #[serde(default)] z: i32 },
    /// Read-only: share of evenly spread planet samples whose surface is land (not water).
    /// Reply: samples, land, land_share, top_min_m, top_max_m, top_mean_m, relief_m, ocean,
    /// ocean_share, ocean_max_depth_m, ocean_depth_sum_m, ocean_mean_depth_m.
    LandShareProbe { #[serde(default)] samples: Option<u32> },
    /// Read-only Planet relief stats around column (`x`,`z`): radius 64..=512 m, step 2..=16 m.
    /// With `seed`, samples a scratch Planet config (1 m voxels, `generator` or the current
    /// generator) so no world needs to be loaded; otherwise the loaded Planet world.
    PlanetTerrainProbe { #[serde(default)] radius_m: Option<u32>, #[serde(default)] step_m: Option<u32>,
        #[serde(default)] x: i32, #[serde(default)] z: i32,
        #[serde(default)] seed: Option<u32>, #[serde(default)] generator: Option<u32>,
        /// Optional second generator sampled on the same seed and grid; reply adds
        /// `baseline` stats and `delta` (probe minus baseline) for gate before/after checks.
        #[serde(default)] baseline: Option<u32>,
        /// Also sample the grid with outcrop ribs forced off and on (gate 740
        /// only, this probe only); reply adds `ribs_ab` {off, on, delta}.
        #[serde(default)] ribs_ab: bool,
        /// Also sample the grid with fault-block rotation forced off and on
        /// (gate 740 only, this probe only); reply adds `rotation_ab` {off, on, delta}.
        #[serde(default)] rotation_ab: bool,
        /// Also sample the grid with low-hill ledges forced off and on (gate 737
        /// only, this probe only); reply adds `ledges_ab` {off, on, delta}.
        #[serde(default)] ledges_ab: bool,
        /// Also sample the grid with strike joints forced off and on (gate 740
        /// only, this probe only); reply adds `joints_ab` {off, on, delta}.
        #[serde(default)] joints_ab: bool,
        /// Also sample the grid with fault-aligned benches forced off and on
        /// (gate 740 only, this probe only); reply adds `fault_bench_ab` {off, on, delta}.
        #[serde(default)] fault_bench_ab: bool,
        /// Also sample the grid with the resistant-cap bench snap forced off and
        /// on (tilted strata only, this probe only); reply adds `cap_snap_ab` {off, on, delta}.
        #[serde(default)] cap_snap_ab: bool,
        /// Also sample the grid with gate 740's scarp/dip-slope bench facing
        /// forced off and on (this probe only); reply adds `facing_ab` {off, on, delta}.
        #[serde(default)] facing_ab: bool,
        /// Also sample the grid with the fault crush-zone recess forced off and
        /// on (gate 740 only, this probe only); reply adds `fault_recess_ab` {off, on, delta}.
        #[serde(default)] fault_recess_ab: bool,
        /// Also sample the grid with channel bed incision forced off and on
        /// (gate 737+, this probe only); reply adds `bed_incision_ab` {off, on, delta}.
        #[serde(default)] bed_incision_ab: bool,
        /// Also sample the grid with bed incision on and strike-aligned
        /// incision forced off and on (gate 737+ with tilted strata, this
        /// probe only); reply adds `strike_incision_ab` {off, on, delta}.
        #[serde(default)] strike_incision_ab: bool,
        /// Also sample the grid with water-gap notches forced off and on
        /// (gate 737+ with tilted strata, this probe only); reply adds
        /// `water_gap_ab` {off, on, delta, notched_columns, mean_notch_m}.
        #[serde(default)] water_gap_ab: bool,
        /// Also sample the grid with soft-bed recesses forced off and on
        /// (gate 740 only, this probe only); reply adds `soft_recess_ab` {off, on, delta}.
        #[serde(default)] soft_recess_ab: bool,
        /// Also sample the grid with bed-contact knickpoints forced off and on
        /// (gate 737+, this probe only); reply adds `knickpoints_ab` {centre, off, on, delta}.
        #[serde(default)] knickpoints_ab: bool,
        /// Also sample the grid with the scarp/dip bench asymmetry forced off
        /// and on (gate 736+, this probe only); reply adds `scarp_asym_ab` {off, on, delta}.
        #[serde(default)] scarp_asym_ab: bool,
        /// Also sample the grid with the along-strike fold plunge forced off
        /// and on (gate 736+, this probe only); reply adds `fold_plunge_ab` {off, on, delta}.
        #[serde(default)] fold_plunge_ab: bool,
        /// Also sample the grid with the gate 737 foothill bridge forced off and
        /// on (this probe only); reply adds `foothill_bridge_ab` {off, on, delta}.
        #[serde(default)] foothill_bridge_ab: bool,
        /// Also sample the grid with the gate 737 bed-thickness cycle forced off
        /// and on (this probe only); reply adds `bed_cycle_ab` {off, on, delta}.
        #[serde(default)] bed_cycle_ab: bool,
        /// Also sample the grid with the gate 736 seeded bed-thickness warp forced
        /// off and on (this probe only); reply adds `bed_thickness_ab` {off, on, delta}.
        #[serde(default)] bed_thickness_ab: bool,
        /// Also sample the grid with the gate 740 soft-bed undercut forced off
        /// and on (gate 736+, this probe only); reply adds `undercut_ab` {off, on, delta}.
        #[serde(default)] undercut_ab: bool,
        /// Also sample the grid with the steep-limb drag folds forced off and
        /// on (gate 736+, this probe only); reply adds `drag_folds_ab` {off, on, delta}.
        #[serde(default)] drag_folds_ab: bool,
        /// Also sample the grid with per-bed riser resistance forced off and on
        /// (gate 736+, this probe only); reply adds `bed_resistance_ab` {off, on, delta}.
        #[serde(default)] bed_resistance_ab: bool,
        /// Also sample the grid with the 4.5 m fine bedding partings forced off
        /// and on (gate 736+, this probe only); reply adds `fine_partings_ab` {off, on, delta}.
        #[serde(default)] fine_partings_ab: bool,
        /// Also sample the grid with dip-slope cross-joint block stepping forced
        /// off and on (gate 736+, this probe only); reply adds `dip_joints_ab` {off, on, delta}.
        #[serde(default)] dip_joints_ab: bool,
        /// Also sample the grid with the `tilted_boudinage_ledges` pinch-and-swell
        /// forced off and on (gate 736+, this probe only); reply adds `boudinage_ledges_ab` {off, on, delta}.
        #[serde(default)] boudinage_ledges_ab: bool,
        /// Also sample the grid with restraining-bend push-ups forced off and on
        /// (gate 736+, this probe only); reply adds `restraining_pushups_ab` {off, on, delta}.
        #[serde(default)] restraining_pushups_ab: bool,
        /// Also sample the grid with the `tilted_detachment_core` crest-core bulge
        /// forced off and on (gate 736+, this probe only); reply adds `detachment_core_ab` {off, on, delta}.
        #[serde(default)] detachment_core_ab: bool,
        /// Also sample the grid with `--tilted-domino-blocks` rotated fault blocks
        /// forced off and on (gate 736+, this probe only); reply adds `domino_blocks_ab`
        /// {off, on, delta, scarp_share}.
        #[serde(default)] domino_blocks_ab: bool,
        /// Also sample the grid with `--tilted-overturned-limbs` frontal-hinge
        /// steepening forced off and on (gate 736+, this probe only); reply adds
        /// `overturned_limbs_ab` {off, on, delta, hinge_share}.
        #[serde(default)] overturned_limbs_ab: bool,
        /// Also sample the grid with `--tilted-oblique-ramps` transfer-zone
        /// benches forced off and on (gate 736+, this probe only); reply adds
        /// `oblique_ramps_ab` {off, on, delta}.
        #[serde(default)] oblique_ramps_ab: bool,
        /// Also sample the grid with the `--tilted-inverted-buttress` footwall step
        /// forced off and on (gate 736+, this probe only); reply adds `inverted_buttress_ab`
        /// {off, on, delta, riser_share}.
        #[serde(default)] inverted_buttress_ab: bool,
        /// Also sample the grid with `--tilted-en-echelon-folds` fold pods forced
        /// off and on (gate 736+, this probe only); reply adds `en_echelon_folds_ab`
        /// {off, on, delta, core_share}.
        #[serde(default)] en_echelon_folds_ab: bool,
        /// Also sample the grid with the 1-3 m bed-quantized micro-steps forced
        /// off and on (gate 736+, this probe only); reply adds `fine_steps_ab` {off, on, delta}.
        #[serde(default)] fine_steps_ab: bool,
        /// Same-grid A/B with `--tilted-thrust-asymmetry` forced off and on
        /// (gate 736+, this probe only); reply adds `thrust_asym_ab` {off, on, delta}.
        #[serde(default)] thrust_asym_ab: bool,
        /// Same-grid A/B with `--tilted-ramp-flat` forced off and on
        /// (gate 736+, this probe only); reply adds `ramp_flat_ab` {off, on, delta}.
        #[serde(default)] ramp_flat_ab: bool,
        /// Same-grid A/B with `--tilted-pop-up-wedge` forced off and on
        /// (gate 736+, this probe only); reply adds `pop_up_wedge_ab` {off, on, delta}.
        #[serde(default)] pop_up_wedge_ab: bool,
        /// Same-grid A/B with `--tilted-crestal-grabens` forced off and on
        /// (gate 736+, this probe only); reply adds `crestal_grabens_ab` {off, on, delta}.
        #[serde(default)] crestal_grabens_ab: bool,
        /// Same-grid A/B with `--tilted-duplex-horses` forced off and on
        /// (gate 736+, this probe only); reply adds `duplex_horses_ab` {off, on, delta}.
        #[serde(default)] duplex_horses_ab: bool,
        /// Same-grid A/B with `--tilted-monocline-flexure` forced off and on
        /// (gate 736+, this probe only); reply adds `monocline_ab` {off, on, delta}.
        #[serde(default)] monocline_ab: bool,
        /// Same-grid A/B with `--tilted-backthrust-steps` forced off and on
        /// (gate 736+, this probe only); reply adds `backthrust_ab` {off, on, delta}.
        #[serde(default)] backthrust_ab: bool,
        /// Same-grid A/B with `--tilted-relay-ramp` forced off and on
        /// (gate 736+, this probe only); reply adds `relay_ramp_ab` {off, on, delta}.
        #[serde(default)] relay_ramp_ab: bool,
        /// Same-grid A/B with `--tilted-unconformity-cap` forced off and on
        /// (gate 736+, this probe only); reply adds `unconformity_cap_ab`
        /// {off, on, delta, contact_share}.
        #[serde(default)] unconformity_cap_ab: bool,
        /// Same-grid A/B with `--tilted-rollover-faults` forced off and on
        /// (gate 736+, this probe only); reply adds `rollover_faults_ab` {off, on, delta}.
        #[serde(default)] rollover_faults_ab: bool,
        /// Same-grid A/B with `--tilted-thrust-window` forced off and on
        /// (gate 736+, this probe only); reply adds `thrust_window_ab` {off, on, delta}.
        #[serde(default)] thrust_window_ab: bool,
        /// Same-grid A/B with `--tilted-piercement-domes` forced off and on
        /// (gate 736+, this probe only); reply adds `piercement_domes_ab` {off, on, delta}.
        #[serde(default)] piercement_domes_ab: bool,
        /// Same-grid A/B with `--tilted-triangle-zone` forced off and on (gate
        /// 736+, this probe only); reply adds `triangle_zone_ab` {off, on, delta, wedged_evaluations}.
        #[serde(default)] triangle_zone_ab: bool,
        /// Same-grid A/B with `--tilted-fault-propagation-forelimb` forced off and
        /// on (gate 736+, this probe only); reply adds `fault_propagation_ab`
        /// {off, on, delta, steepened_evaluations}.
        #[serde(default)] fault_propagation_ab: bool,
        /// Same-grid A/B with `--tilted-klippe-outliers` forced off and on
        /// (gate 736+, this probe only); reply adds `klippe_outliers_ab`
        /// {off, on, delta, lifted_evaluations}.
        #[serde(default)] klippe_outliers_ab: bool,
        /// Same-grid A/B with `--tilted-perched-synclines` forced off and on
        /// (gate 736+, this probe only); reply adds `perched_synclines_ab`
        /// {off, on, delta, moved_evaluations}.
        #[serde(default)] perched_synclines_ab: bool,
        /// Same-grid A/B with `--tilted-flower-structures` forced off and on
        /// (gate 736+, this probe only); reply adds `flower_structures_ab`
        /// {off, on, delta, lifted_evaluations, peak_lift_m, within_bound}.
        #[serde(default)] flower_structures_ab: bool,
        /// Same-grid A/B with `--tilted-axial-cleavage` forced off and on
        /// (gate 736+, this probe only); reply adds `axial_cleavage_ab`
        /// {off, on, delta, off_band_evaluations, on_band_evaluations}.
        #[serde(default)] axial_cleavage_ab: bool,
        /// Same-grid A/B with the `tilted_flatiron_facets` system forced off and
        /// on (gate 736+, this probe only); reply adds `flatiron_facets_ab` {off, on, delta}.
        #[serde(default)] flatiron_facets_ab: bool,
        /// Same-grid A/B with `--tilted-flatiron-fold-facets` forced off and on
        /// (gate 736+, this probe only); reply adds `flatiron_fold_facets_ab` {off, on, delta}.
        #[serde(default)] flatiron_fold_facets_ab: bool,
        /// Same-grid A/B with `--tilted-parasitic-folds` forced off and on
        /// (gate 736+, this probe only); reply adds `parasitic_folds_ab`
        /// {off, on, delta, moved_evaluations}.
        #[serde(default)] parasitic_folds_ab: bool,
        /// Same-grid A/B with `--tilted-breached-anticline` forced off and on
        /// (gate 736+, this probe only); reply adds `breached_anticline_ab`
        /// {off, on, delta, breached_evals}.
        #[serde(default)] breached_anticline_ab: bool,
        /// Same-grid A/B with `--tilted-chevron-hinges` forced off and on
        /// (gate 736+, this probe only); reply adds `chevron_hinges_ab` {off, on, delta}.
        #[serde(default)] chevron_hinges_ab: bool,
        /// Same-grid A/B with `--tilted-tear-faults` forced off and on
        /// (gate 736+, this probe only); reply adds `tear_faults_ab` {off, on, delta}.
        #[serde(default)] tear_faults_ab: bool,
        /// Same-grid A/B with `--tilted-kink-bands` forced off and on
        /// (gate 736+, this probe only); reply adds `kink_bands_ab` {off, on, delta}.
        #[serde(default)] kink_bands_ab: bool,
        /// Same-grid A/B with `--tilted-imbricate-splay` forced off and on
        /// (gate 736+, this probe only); reply adds `imbricate_splay_ab` {off, on, delta}.
        #[serde(default)] imbricate_splay_ab: bool,
        /// Same-grid A/B with `--tilted-listric-rollover` forced off and on
        /// (gate 736+, this probe only); reply adds `listric_rollover_ab` {off, on, delta}.
        #[serde(default)] listric_rollover_ab: bool,
        /// Same-grid A/B with `--tilted-box-folds` forced off and on
        /// (gate 736+, this probe only); reply adds `box_folds_ab` {off, on, delta}.
        #[serde(default)] box_folds_ab: bool,
        /// Same-grid A/B with `--tilted-scarp-notches` forced off and on
        /// (gate 737+, this probe only); reply adds `scarp_notches_ab` {off, on, delta, notched}.
        #[serde(default)] scarp_notches_ab: bool,
        /// Same-grid A/B with scarp notches on and `--scarp-contrast-notches`
        /// forced off and on (gate 737+, this probe only); reply adds
        /// `scarp_contrast_notches_ab` {off, on, delta, notched}.
        #[serde(default)] scarp_contrast_notches_ab: bool,
        /// Same-grid A/B with `--tilted-bed-thickness-warp` forced off and on
        /// (gate 736+, this probe only); reply adds `bed_thickness_warp_ab` {off, on, delta}.
        #[serde(default)] bed_thickness_warp_ab: bool,
        /// Same-grid A/B with `--fine-relief-micro-ledges` forced off and on
        /// (gate 736+, this probe only); reply adds `micro_ledges_ab` {off, on, delta}.
        #[serde(default)] micro_ledges_ab: bool,
        /// Same-grid A/B with `--fine-relief-slump-steps` forced off and on
        /// (gate 736+, this probe only); reply adds `slump_steps_ab` {off, on, delta, term}.
        #[serde(default)] slump_steps_ab: bool,
        /// Same-grid A/B with `--fine-relief-joint-clefts` forced off and on
        /// (gate 736+, this probe only); reply adds `joint_clefts_ab` {off, on, delta, term}.
        #[serde(default)] joint_clefts_ab: bool,
        /// Same-grid A/B with `--fine-relief-glacial-whalebacks` forced off and on
        /// (gate 736+, this probe only); reply adds `glacial_whalebacks_ab` {off, on, delta, term}.
        #[serde(default)] glacial_whalebacks_ab: bool,
        /// Same-grid A/B with `--tilted-cross-fold` forced off and on
        /// (gate 736+, this probe only); reply adds `cross_fold_ab` {off, on, delta}.
        #[serde(default)] cross_fold_ab: bool,
        /// Same-grid A/B with `--tilted-fault-throw` forced off and on
        /// (gate 736+, this probe only); reply adds `fault_throw_ab` {off, on, delta}.
        #[serde(default)] fault_throw_ab: bool,
        /// Same-grid A/B with the gate-740 interbed ledge forced off and on
        /// (this probe only); reply adds `interbed_ledge_ab` {off, on, delta}.
        #[serde(default)] interbed_ledge_ab: bool,
        /// Move to the nearest deterministic 30-80 m low-hill pose (generator 736
        /// seek, 256 m rings) before probing; reply adds `pose` {x, z, sought}.
        #[serde(default)] seek_low_hill: bool },
    /// Arcane pile observer: a scratch pile (no world needed) takes optional start values, runs
    /// `ticks` 0.25 s factory ticks with demand draining the buffer to `drain_to`, and is read back.
    /// Read-only: `waters` -> moderator_weight per water amount (pile moderation by neighbouring tanks).
    ModeratorProbe { #[serde(default)] waters: Vec<u32> },
    /// Read-only: node_candidate(seed, cell, one_in) and sphere shell cell count. Reply: strength, one_in, shell_cells, shell_complete.
    /// Read-only: balance-scaled power numbers (cable, transformer, machine speed, generator output).
    PowerBalance { #[serde(default)] steps: Option<u32>, #[serde(default)] output: Option<u32> },
    /// Read-only altar layout check: first cell missing its piece, plus tier upgrade cost.
    /// `pieces` overlays [x,y,z,"name"] cells; other cells read the factory node kind (lowercase).
    /// Read-only primer examples, gate routes and their live/seeded text. `seed` defaults to the world seed.
    Overview { #[serde(default)] seed: Option<u64> },
    AltarCheck { #[serde(default)] tier: Option<u32>, #[serde(default)] origin: Option<[i32; 3]>, #[serde(default)] size: Option<i32>,
        #[serde(default)] pieces: Vec<(i32, i32, i32, String)> },
    /// Read-only: runs a signal graph. nodes: [[gate_id,[inputs],arg]...], inputs: levels, steps. Reply: outputs, trace_last, steps, node_count.
    SignalObserve { #[serde(default)] nodes: Vec<(String, Vec<u16>, u8)>, #[serde(default)] inputs: Vec<u8>, #[serde(default)] steps: Option<u32>, #[serde(default)] start: Option<u64> },
    FieldEmitter { #[serde(default)] seed: Option<u64>, #[serde(default)] cell: [i32; 3], #[serde(default)] one_in: Option<u32>, #[serde(default)] radius: Option<f32> },
    BiomeProbe { #[serde(default)] seeds: Vec<u64> },
    /// Read-only, no world: the installed datapack hash, display-block specs by `displays` block name,
    /// and a laser reactor run (`reactor` def, `reactor_ticks` steps, coolant on while `cooled`).
    ContentProbe { #[serde(default)] displays: Vec<String>, #[serde(default)] reactor: Option<engine_content::LaserReactorDef>,
        #[serde(default)] reactor_ticks: u32, #[serde(default)] cooled: bool },
    /// Read-only: loaded site rows, optionally one `site` id, with seeded cell rolls for `cells`.
    BiomeVariantProbe { #[serde(default)] family: Option<String> },
    SiteProbe { #[serde(default)] site: Option<String>, #[serde(default)] seed: u64, #[serde(default)] cells: Vec<(i32, i32)> },
    PileProbe { #[serde(default)] heat: u32, #[serde(default)] fuel: u32, #[serde(default)] water: u32,
        #[serde(default)] energy: u32, #[serde(default)] adjacent: u32, #[serde(default)] ticks: u32,
        #[serde(default)] drain_to: Option<u32> },
    /// Power observer: per `cells` entry the measured cable network and water volume (microlitres);
    /// `set_water` [x,y,z,microlitres] first writes one cell's water. `gauge` formats a signal gauge.
    HabitatState { #[serde(default)] receiver: Option<u32>, #[serde(default)] ticks: u32 },
    /// Read-only: EMP tower reagent effect; `chemical` overrides the tank on a scratch value.
    /// Reply: found, chemical, reagent, radius, drain_bonus, drain_per_tick.
    EmpProbe { cell: [i32; 3], #[serde(default)] chemical: Option<u32> },
    PowerProbe { #[serde(default)] cells: Vec<[i32; 3]>, #[serde(default)] set_water: Option<[i64; 4]>, #[serde(default)] gauge: Option<[u32; 3]> },
    Ports { #[serde(default)] kind: Option<String>, #[serde(default)] beam: bool, #[serde(default)] position: Option<[i32; 3]>,
        #[serde(default)] vars: Vec<(String, i64)>, #[serde(default)] script: String, #[serde(default)] expr: String },
    Wand { build: super::wand_lab::Build, #[serde(default)] equip: bool },
    /// Any solo chat command, e.g. `/give`, `/time`, `/gamemode`, `/summon`.
    Command { line: String },
    /// World systems (assets/systems.ron): lists them, or switches `set` live and saves the world sidecar.
    Systems { #[serde(default)] set: BTreeMap<String, bool> },
    /// Fills an inclusive box of voxel cells with one block.
    Fill { min: [i32; 3], max: [i32; 3], block: world::BlockId },
    /// Block and Aspect-plane value at a cell. `feed_aspect` first adds that amount to the
    /// Aspect plane there (dropped while the `planes` rule is off or the budget is full).
    /// `plane_replay` steps two copies of the plane store that many fixed ticks (at most 4000)
    /// and reports whether they match; the live store is not changed.
    /// `plane` names another plane from `assets/planes.ron` (default Aspect): the feed and the
    /// `plane_value` reply then use that plane. An unknown name feeds nothing (`plane_known` false).
    /// `crop_stages` then takes what a crop at that cell gaining that many growth stages would
    /// use from the Fertility plane (`plane_crop_drawn` in the reply; 0 while the rule is off).
    Probe { position: [i32; 3], #[serde(default)] feed_aspect: u8, #[serde(default)] plane_replay: u32, #[serde(default)] plane: Option<String>, #[serde(default)] crop_stages: u8 },
    /// Star-system bodies relative to the player; with `go`, stands the player
    /// `height_m` above that body's ground on `side` (day, noon, night, far, near).
    Bodies { #[serde(default)] go: Option<String>, #[serde(default = "default_body_height")] height_m: f64,
        #[serde(default = "default_body_side")] side: String, #[serde(default)] table: bool },
    /// Mana hedrons within `radius_m`, with the cells a capture frame needs.
    Hedrons { #[serde(default = "default_hedron_radius")] radius_m: f32 },
    /// Read-only: chest at `position` (block data entry, tier, presentation lid/facing) and the carried chest cell.
    ChestProbe { position: [i32; 3], #[serde(default)] sneak_use: bool, #[serde(default)] carry_ticks: u8, #[serde(default)] forward: Option<[f32; 3]> },
    /// Read-only: stack slots stored in the block data chest entry at `position`.
    BlockDataProbe { position: [i32; 3] },
    /// Read-only sandbox state; optional `heat_integer` switches the integer heat lattice on/off first.
    SandboxObserve { #[serde(default)] heat_integer: Option<bool> },
    RunePreview { text: String, #[serde(default)] wand: Option<u32> },
    /// Read the region error slot; optionally poison its mutex and report an error first.
    RegionErrors { #[serde(default)] poison: bool, #[serde(default)] report: Option<String> },
    /// Read-only chip-action observer: the reactor_containment hint a Manufacture of `recipe` at `position` would give, plus the last expedition message.
    Chi { #[serde(default)] recipe: u8, #[serde(default)] position: [i32; 3] },
    /// Plants a mature mana flower at `position`, drops `feed` of the item it eats beside it
    /// and runs `pulses` two-second flower beats; reports items eaten and where the mana went.
    ManaFlower { position: [i32; 3], #[serde(default)] feed: u32, #[serde(default = "one")] pulses: u32 },
    /// Creatures within `radius_m` of the player, nearest first (at most 64).
    Enemies { #[serde(default = "default_machine_radius")] radius_m: f32 },
    /// Read-only: bestiary/legacy row, resists, death pool and seeded loot rolls for one kind.
    Bestiary { kind: u32, #[serde(default)] name: Option<String>, #[serde(default)] slots: Vec<u32> },
    /// Summons `count` creatures at `position_m` (default 3 m ahead), with optional affixes and element hits.
    SpawnEnemy { kind: String, #[serde(default)] position_m: Option<[f32; 3]>, #[serde(default = "one")] count: u32,
        #[serde(default)] affixes: Vec<String>, #[serde(default)] elements: Vec<String>, #[serde(default)] health: Option<f32> },
    /// Removes creatures within `radius_m` of the player, or all of them.
    ClearEnemies { #[serde(default)] radius_m: Option<f32> },
    /// Machine kinds with their ids and capability flags.
    MachineKinds,
    /// Read-only crash record state: uptime_s, frames, report preview (no file written).
    CrashLog,
    /// Queue an in-session terrain shader reload from VOXEL_SHADER_DEV_DIR; returns the last outcome.
    /// `shader_reload` is the same op; the composed source is validated on the CPU before queueing.
    /// `include_shadow` (default false) also swaps the live shadow pipelines instead of needing a restart.
    #[serde(alias = "shader_reload")]
    ReloadShaders {
        #[serde(default)]
        include_shadow: bool,
    },
    /// Re-read one content table from VOXEL_ASSET_DEV_DIR (`name`: "radiation" or "spells"); keeps the old table on error.
    /// `revert`: put the built-in table back instead (reads no file, needs no dev dir).
    ReloadTable { name: String, #[serde(default)] revert: bool, #[serde(default)] kind: Option<String> },
    /// Read-only process VOXEL_* dev switches; optional `names` filter.
    Switches { #[serde(default)] names: Vec<String> },
    /// Read-only: clip queued by the last `/emote` (not drained).
    EmoteState,
    /// Read-only: is target/verify/record.json fresh for the HEAD tree (what `--verify-fresh` checks).
    VerifyFresh,
    /// Read-only: worker-isolation check state (ENG-ARCH-18); env is read, never set.
    ObserveMain,
    /// Read-only: validate an appearance against the bundled catalog and report ids + hash.
    AppearanceState { #[serde(default)] head: u8, #[serde(default)] body: u8, #[serde(default)] accessory: u8, #[serde(default)] primary: u8, #[serde(default)] secondary: u8 },
    /// Read-only: seeded hash and byte length of the multiplayer save-mark gameplay text.
    GameplayMark,
    /// Read-only: drives a fresh per-peer Pacer with synthetic frames (no wall clock); replies its counters.
    PacingProbe { #[serde(default)] rate: Option<f64>, #[serde(default)] frames: Option<u32>, #[serde(default)] message_bytes: Option<usize>, #[serde(default)] room: Option<usize> },
    /// Read-only: runs keys (photo_mode, toggle_hud, escape) through the photo-mode key logic.
    ProfileProbe { #[serde(default)] count: Option<u32> },
    SessionProbe { #[serde(default)] tick: Option<u64> },
    /// `budget_cells` (debug) caps water cells per step when the session sets no cap; 0 restores the wall-clock budget.
    /// `counted_debt` (optional) sets the default-off counted cellular debt rule; reply reports `counted_debt` and `work.debt_cells`.
    CellularDebt { #[serde(default)] budget_cells: Option<u32>, #[serde(default)] counted_debt: Option<bool> },
    /// Read-only: replica digest repair switch state.
    ReplicationProbe {},
    /// Read-only: FNV-64 terrain and gameplay digests plus the formatted `digest_line`.
    DigestProbe { #[serde(default)] tick: Option<u64>, #[serde(default)] chunks: Vec<([i32; 3], Vec<u16>)>, #[serde(default)] gameplay_text: Option<String> },
    /// Read-only: live region stream and save state. Reply: regions{dirty,dirty_limit,backlog_full,pending,write_queue,write_failures,next_version},
    /// io{reads,writes,read_bytes,write_bytes}, save_version, resident_chunks.
    RegionState {},
    /// Read-only: the caster's active ritual circle state.
    CircleProbe {},
    /// Read-only: the published encounter placement plan (sites, actor slots, affixes).
    EncounterPlacement {},
    /// Read-only night state: caps, night bodies, looting ranks of the held tool; `position` adds `lit`.
    NightProbe { #[serde(default)] position: Option<[f32; 3]> },
    /// Read-only: run a sample controller program from assets/controller_samples.ron.
    ControllerVmProbe { #[serde(default)] name: String, #[serde(default)] program: Option<String> },
    /// Read-only: burrower noise level, burrow bodies and queued sound cues.
    BurrowerProbe {
        /// Optional: make a noise at this level (0..1) before reading.
        #[serde(default)]
        noise: Option<f32>,
    },
    /// Read-only: combat/boss music mood the soundscape would pick at the player's eye.
    MusicMoodProbe {},
    /// Read-only: chisel variant group for a material (default "Oak planks"). Reply: material, variant_count, shapes, index, cycled, shape_name.
    /// `uses`: chisel a reserved probe cell that many times through the session store; reply adds used_index, stored_index, expected_index. chisel_craftable: a recipe outputs the Chisel.
    ChiselProbe { #[serde(default)] material: Option<String>, #[serde(default)] index: Option<u8>, #[serde(default)] uses: Option<u8> },
    /// Read-only: one seeded resident crowd day (engine_civ crowd). Params seed (1), residents (200, max WAKE_CAP*8), regions (12).
    /// Reply: seed, residents, regions, samples[{tick,idle,walk,work,rest,total}], peak_wakes, rows_hash, crowd_day_line, stable.
    CrowdDay { #[serde(default)] seed: Option<u64>, #[serde(default)] residents: Option<u32>, #[serde(default)] regions: Option<u16> },
    /// Guidebook events, unlocked/locked pages; optional record then evaluate.
    GuidebookProbe { #[serde(default)] event: Option<String>, #[serde(default)] count: Option<u32>, #[serde(default)] page: Option<String> },
    /// Read-only: boss arena phase and actions for the given lit/sealed/engaged/tokens state (defaults false/false/false/no gate).
    BossState { #[serde(default)] lit: bool, #[serde(default)] sealed: bool, #[serde(default)] engaged: bool, #[serde(default)] tokens: Option<u32>, #[serde(default)] defeated: Option<Vec<u32>> },
    /// Read-only: held blade stats; with head/bind/grip/mods reports the legacy blade for those parts instead.
    BladeProbe { #[serde(default)] head: Option<u8>, #[serde(default)] bind: Option<u8>, #[serde(default)] grip: Option<u8>, #[serde(default)] mods: Option<u8>, #[serde(default)] conductive: Option<bool> },
    InterestProbe {},
    /// Read-only: cumulative water-step counters and activity tick.
    WaterStats {},
    /// Read-only: edited-chunk map shard layout and heap bytes.
    ResidentStats {},
    /// Read-only: CPU bytes per edited resident chunk and GPU mesh bytes per chunk by LOD, computed on request.
    /// `reset_build_counters` zeroes the mesh build telemetry (sizes, timings, scratch peak) after the reply.
    /// `scratch_pool` (optional) switches the mesh scratch pool on/off for later builds before replying.
    ChunkMemory { #[serde(default)] reset_build_counters: bool, #[serde(default)] scratch_pool: Option<bool>, #[serde(default)] shrink_slack: Option<bool>, #[serde(default)] ground_detail_distance_lod: Option<bool>, #[serde(default)] distance_lod_ab_radius: Option<u8>, #[serde(default)] far_crown_ab_radius: Option<u8>, #[serde(default)] skip_far_ground_detail: Option<bool>, #[serde(default)] far_coarse_lod_ab_radius: Option<u8>, #[serde(default)] far_coarse_lod_bias: Option<bool> },
    /// Saves and reloads server files in a scratch directory; reports disk state.
    ServerFiles { #[serde(default)] max_players: Option<usize>, #[serde(default)] pvp: Option<bool> },
    /// Read-only: lobby server browse rate-limit, idle timeout and endpoint policy decisions.
    LobbyServerState { #[serde(default)] browses: Option<u32>, #[serde(default)] gap_ms: Option<u64>, #[serde(default)] idle_ms: Option<u64> },
    /// Read-only: guardian drop roll (pure function) for a site, slot and menace tier.
    HabitatObserve { #[serde(default)] cell: Option<[i32; 3]>, #[serde(default)] night: Option<bool>, #[serde(default)] danger: Option<u8>, #[serde(default)] roll: Option<u32>, #[serde(default)] kind: Option<u32> },
    DiscoveryDropRoll { site: [i32; 3],#[serde(default)] slot: u32, #[serde(default)] menace: u8 },
    /// Read-only: world_actions reach rule for an eye (metres) and cell at a voxel scale.
    WorldActionsProbe { #[serde(default)] eye: Option<[f32; 3]>, #[serde(default)] cell: Option<[i32; 3]>, #[serde(default)] scale_m: Option<f32>, #[serde(default)] claim: Option<[[i32; 3]; 2]> },
    /// Read-only: automatic quality governor switch state.
    QualityProbe { #[serde(default)] limit_mib: Option<u32> },
    /// Read-only: detmath switch state and sin/cos/tan/exp/atan2 at an angle (radians).
    DetmathProbe { #[serde(default)] angle: Option<f32> },
    PowderLiquidProbe {},
    ContactProbe {},
    /// Read-only: keyed preferences version check on `text` (default: a file this build writes). Reply: supported, found, newer, round_trip_found.
    KeyedVersion { #[serde(default)] text: String },
    WorldContextProbe { #[serde(default)] seed: Option<u32>, #[serde(default)] count: Option<u64> },
    PhotoModeProbe { #[serde(default)] keys: Vec<String>, #[serde(default)] show_hud: Option<bool>, #[serde(default)] freeze: bool },
    /// Read-only, no device: presses pad buttons `press` (names) then samples sticks `left`/`right`
    /// ([x,y], +y up); replies edges, nav keys and shaped look.
    PadProbe { #[serde(default)] press: Vec<String>, #[serde(default)] left: [f32; 2], #[serde(default)] right: [f32; 2] },
    /// Read-only, no world: gear table lookup for `gear` (vision, rad protection) and the dose after
    /// `steps` fixed steps of `rate` radiation at that protection (`dose_step`).
    /// Read-only, no world: drones.ron classes (optionally the one named `class`), widgets, station, roboport.
    Drone { #[serde(default)] class: String },
    /// Read-only, no world: `decay_step` (isotopes [id,half_life_ticks,decay_to?]) run `steps` times from `tick`
    /// over `lots` [isotope,lots], plus `rtg_milliwatts` (rtg [isotope,mw_per_lot]). Reply: moved, lots, rtg_mw_before/after.
    /// Read-only: live radiation state. Reply: found, enabled, tick, sources, atoms, heat_mw, ledger_period, reach_cells, safe_dose, rows, reloads, unchanged_reloads, reverts.
    RadWorldProbe {},
    RadiationProbe { #[serde(default)] isotopes: Vec<(String, u64, Option<String>)>, #[serde(default)] rtg: Vec<(String, u32)>, #[serde(default)] lots: Vec<(String, u32)>, #[serde(default)] seed: u64, #[serde(default)] tick: u64, #[serde(default)] steps: u32 },
    GearState { #[serde(default)] gear: String, #[serde(default)] rate: u8, #[serde(default)] steps: u32 },
    WireProbe { #[serde(default)] pos: [f32; 3], #[serde(default)] yaw: f32, #[serde(default)] swing: f32, #[serde(default)] seed: u64, #[serde(default)] cases: u32 },
    /// Live world: optionally run factory action `act` ("quick_stack"|"collect") at `position`, then read
    /// expedition message, node counts. Reply: acted, message, nodes, storage_nodes.
    FactoryAct { #[serde(default)] position: [i32; 3], #[serde(default)] act: String },
    SidesProbe { #[serde(default)] position: [i32; 3], #[serde(default)] face: Option<u8>, #[serde(default)] role: Option<u8>, #[serde(default)] channel: Option<u8> },
    /// Read-only perf route manifest env and first_ready_frame.
    Route,
    /// Read-only: adventure navigation cache (route_len, goal, refresh, flow_enabled, reach_m, goal_safe_floor, next).
    NavObserve,
    /// Read-only prep station table (assets/prep.ron); `input` filters by item debug name substring.
    /// Reply: cooking_enabled, total, rows[{input,tools,heat,output,count}] (at most 40).
    /// Read-only parser/landmark probe. Reply: word, verb, transitivity, function, parsed{verb,noun}|null, roll, landmark{name,history,function}|null, landmark_text, landmark_total.
    DescriptionProbe { #[serde(default)] word: String, #[serde(default)] text: String, #[serde(default)] nouns: Vec<String>, #[serde(default)] roll: f32 },
    PrepState { #[serde(default)] input: String, #[serde(default)] tool: String, #[serde(default)] heated: bool },
    /// Read-only politics state. Reply: loss_score, standing[[site,value]], closed[], relations, campaigns, grievances[[a,b,n]].
    PoliticsState,
    /// Read-only tool workshop probe: bank tool modifiers, reforge dry-run, loot dry-roll `[seed, tier]`.
    /// Reply: tools, tool{id,schema,xp,durability_left,modifiers}|null, reforge{ok,error,modifiers,paid}|null, loot{tier,sockets,gems,rolled,schema,rarity,modifiers}|null.
    ToolWorkshopProbe { #[serde(default)] tool: Option<u16>, #[serde(default)] reforge: bool, #[serde(default)] loot: Option<[u32; 2]>,
        /// Builds a fresh ToolAssembly from schema + material ids (no bank needed); reply `built`.
        #[serde(default)] schema: Option<String>, #[serde(default)] materials: Vec<String> },
    /// Read-only hazard state: dark_seconds, lit, lumen_helm, realm, creative, breath.
    HazardProbe,
    /// Read-only player state: roll_spent, hunger, seated, seat, feet, vel.
    PlayerProbe,
    /// Read-only join-baseline pin. Reply: pinned_chunks, has_chunks, water_levels_empty, ca_view.
    RealmProbe,
    /// Read-only proximity voice mix for a speaker `offset_m` from the player (default [4,0,0]);
    /// `samples` > 0 also renders that many test-tone samples through a throwaway bus (max 480).
    /// `rules_proximity_voice: false` reports the mix as if the switch were off.
    VoiceProbe { #[serde(default)] offset_m: Option<[f32; 3]>, #[serde(default)] samples: u32,
        #[serde(default)] rules_proximity_voice: Option<bool> },
    /// Full machine state at a cell, or the machine the player looks at.
    /// Genetics analyzer (GasTank mode 12) adds `analyzer` {state idle|running|done|unpowered|paused|blocked,
    /// blocked reason, progress, steps} and, once done with a specimen, `alleles` [{locus, alleles [a, b],
    /// dominant, expressed, value, zygosity}]. Both are omitted when genetics_analyzer or kinetic_rigs is off.
    Machine { #[serde(default)] position: Option<[i32; 3]> },
    /// Machines within `radius_m` of the player, nearest first (at most 64).
    EntityTransportState { #[serde(default)] ticks: u32, #[serde(default)] spawn: u32, #[serde(default)] resource: u8, #[serde(default)] count: u32, #[serde(default)] position: Option<[f32; 3]> },
    PickupDrops { #[serde(default)] spawn: u32, #[serde(default)] resource: u8, #[serde(default)] count: u32, #[serde(default)] position: Option<[f32; 3]> },
    Machines { #[serde(default = "default_machine_radius")] radius_m: f32, #[serde(default)] kind: Option<String> },
    /// Places a machine without a kit, like review fixtures.
    PlaceMachine { position: [i32; 3], kind: String, #[serde(default)] facing: Option<[i32; 3]>,
        #[serde(default)] mode: Option<u32>, #[serde(default)] enabled: Option<bool> },
    /// Places a multiblock controller with its complete brick shell behind it (`into`, default +x).
    PlaceShell { position: [i32; 3], kind: String, #[serde(default)] into: Option<[i32; 3]> },
    /// Configures a placed machine and stocks its buffers for a test.
    SetMachine { position: [i32; 3], #[serde(default)] mode: Option<u32>, #[serde(default)] target: Option<u32>,
        #[serde(default)] enabled: Option<bool>, #[serde(default)] recipe: Option<i64>,
        #[serde(default)] filter: Option<i64>, #[serde(default)] energy: Option<u32>,
        #[serde(default)] input: BTreeMap<String, u32>, #[serde(default)] clear_output: bool,
        #[serde(default)] upgrade: Option<u32>, #[serde(default)] water: Option<u32> },
    /// Fast-forwards power and machine service by fixed steps; returns changed fields per cell.
    StepFactory { ticks: u32, #[serde(default)] probe: Vec<[i32; 3]> },
    /// One call: optionally place `kind`, apply `set`, step `ticks`, return the end state and changes.
    MachineTest { position: [i32; 3], #[serde(default)] kind: Option<String>, #[serde(default)] facing: Option<[i32; 3]>,
        #[serde(default)] set: Setup, #[serde(default)] ticks: u32, #[serde(default)] probe: Vec<[i32; 3]> },
    /// Steps the factory `ticks` fixed steps twice from one captured start and compares hashes of `sections`.
    /// `log` (optional) also runs a cellular-kernel action log straight vs. checkpoint-and-resume.
    Replay { ticks: u32, #[serde(default)] sections: Vec<String>, #[serde(default)] log: Option<String> },
}

/// Machine configuration shared by `set_machine` and `machine_test`. Recipe/filter -1 clears.
#[derive(serde::Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Setup {
    #[serde(default)] mode: Option<u32>, #[serde(default)] target: Option<u32>, #[serde(default)] enabled: Option<bool>,
    #[serde(default)] recipe: Option<i64>, #[serde(default)] filter: Option<i64>, #[serde(default)] energy: Option<u32>,
    #[serde(default)] input: BTreeMap<String, u32>, #[serde(default)] clear_output: bool,
    /// Drive or cell level 0..=2, and stored water units, for tests that need them.
    #[serde(default)] upgrade: Option<u32>, #[serde(default)] water: Option<u32>,
    /// Recipe name encoded as a pattern template; sets an assembler's target.
    #[serde(default)] pattern: Option<String>,
    /// Pair this induction cell with another as a wireless pylon link (frequency 1).
    #[serde(default)] pylon_to: Option<[i32; 3]>,
    /// Start an autocraft job (item, count) against `autocraft_stock` (raw names from assets/autocraft.ron).
    #[serde(default)] autocraft: Option<(String, u32)>,
    #[serde(default)] autocraft_stock: BTreeMap<String, u32>,
    /// Cancel the running autocraft job; the step reply's `autocraft_last` lists the stock returned.
    #[serde(default)] autocraft_cancel: bool,
    #[serde(default)] pattern_reserve: bool,
    /// Drop the waiting autocraft request at this index (0 = oldest); the running job is untouched.
    #[serde(default)] autocraft_cancel_waiting: Option<usize>,
    /// Plan `autocraft` against the bins behind this bin controller instead of `autocraft_stock`.
    #[serde(default)] autocraft_bins: bool,
    /// Test stock for a bin: (resource, count) replaces what the bin holds.
    #[serde(default)] bin_stock: Option<(String, u32)>,
    /// Generator port mask: bit 0 intake, bit 1 output, bit 2 monitor.
    #[serde(default)] ports: Option<u8>,
}

fn place(w: &mut World, position: [i32; 3], kind: &str, facing: Option<[i32; 3]>) -> Result<glam::IVec3, String> {
    let kind = machine::kind_named(kind).ok_or(format!("Unknown machine kind {kind}; see machine_kinds"))?;
    let facing = facing.map(glam::IVec3::from_array);
    if facing.is_some_and(|f| f.abs().element_sum() != 1) { return Err("facing must be one unit axis".into()); }
    let cell = glam::IVec3::from_array(position);
    let node = world::factory::fixture_place(w, cell, kind).ok_or("placement failed")?;
    if let Some(f) = facing { node.facing = f; }
    Ok(cell)
}

fn configure(w: &mut World, cell: glam::IVec3, s: Setup) -> Result<(), String> {
    let anchor = world::factory::probe(w, cell).ok_or_else(|| format!("no machine at {:?}", cell.to_array()))?.pos;
    let mut stocked = Vec::with_capacity(s.input.len());
    for (key, count) in &s.input { stocked.push((machine::resource_named(key).ok_or(format!("Unknown resource {key}"))?, *count)); }
    let node = w.factory.nodes.get_mut(&anchor).ok_or("machine vanished")?;
    if let Some(v) = s.mode { node.mode = v; }
    if let Some(v) = s.target { node.target = v; }
    if let Some(name) = &s.pattern {
        let template = world::inventory::PatternTemplate::from_code(name)
            .or_else(|| world::inventory::PatternTemplate::encode(name)).ok_or(format!("Unknown recipe {name}"))?;
        if template.plan(1, |_| 0).is_ok() { return Err(format!("pattern {name} has no inputs")); }
        let target = template.assembler_target().ok_or("pattern recipe missing")?;
        if s.pattern_reserve && let Err(short) = template.reserve(1, &mut w.inventory) {
            return Err(format!("pattern {name} short of {} input kinds", short.len()));
        }
        w.factory.nodes.get_mut(&anchor).ok_or("machine vanished")?.target = target;
    }
    let node = w.factory.nodes.get_mut(&anchor).ok_or("machine vanished")?;
    if let Some(v) = s.enabled { node.enabled = v; }
    if let Some(v) = s.recipe { node.recipe = usize::try_from(v).ok(); }
    if let Some(v) = s.filter { node.filter = usize::try_from(v).ok(); }
    if let Some(v) = s.energy { node.energy = v; }
    if let Some(v) = s.upgrade { node.upgrade = v.min(2); }
    if let Some(v) = s.water { node.water = v.min(world::factory::extraction::water_capacity(node.kind, node.upgrade)); }
    if let Some(v) = s.ports { node.ports = v & 0b111; }
    for (index, count) in stocked { node.input[index] = count; }
    if s.clear_output { node.output = [0; world::factory::RESOURCE_COUNT]; }
    if let Some(to) = s.pylon_to {
        let dst = world::factory::probe(w, glam::IVec3::from_array(to)).ok_or("no machine at pylon_to")?.pos;
        w.factory.bind_pylon(anchor, dst, 0, 1);
    }
    if s.autocraft_cancel && !world::factory::cancel_autocraft(w) { return Err("no autocraft job to cancel".into()); }
    if let Some(index) = s.autocraft_cancel_waiting
        && !world::factory::cancel_autocraft_waiting(w, index) { return Err(format!("no waiting autocraft request {index}")); }
    if let Some((key, count)) = &s.bin_stock {
        let index = machine::resource_named(key).and_then(|i| u8::try_from(i).ok()).ok_or(format!("Unknown resource {key}"))?;
        let node = w.factory.nodes.get_mut(&anchor).ok_or("machine vanished")?;
        if !world::factory::bin::is_bin(node) { return Err("bin_stock needs a bin (Storage, mode 3)".into()); }
        let count = (*count).min(world::factory::bin::capacity(node.upgrade));
        node.bin_stock = (count > 0).then(|| world::inventory::ItemStack::new(world::inventory::Item::Resource(index), count));
    }
    if let Some((item, count)) = &s.autocraft {
        if s.autocraft_bins {
            world::factory::request_autocraft_from_bins(w, anchor, item, *count).map_err(|e| format!("autocraft refused: {e}"))?;
        } else {
            let mut stock = s.autocraft_stock.clone();
            world::factory::request_autocraft(w, &mut stock, item, *count).map_err(|e| format!("autocraft refused: {e}"))?;
        }
    }
    Ok(())
}

fn report(w: &World, cell: glam::IVec3) -> Result<Value, String> {
    world::factory::probe(w, cell).map(|p| machine::json_for(w, &p)).ok_or_else(|| "chunk not resident".into())
}

/// Steps the factory and returns, per cell, the end state of the first cell and `{field: [before, after]}` changes.
fn step_report(w: &mut World, player: &Player, ticks: u32, cells: &[glam::IVec3]) -> Result<Value, String> {
    if ticks == 0 || ticks > machine::MAX_STEPS { return Err(format!("ticks 1..{}", machine::MAX_STEPS)); }
    if cells.len() > 16 { return Err("at most 16 probe cells".into()); }
    let read = |w: &World| -> Vec<Value> { cells.iter().map(|c| world::factory::probe(w, *c).map_or(Value::Null, |p| machine::json(&p))).collect() };
    let before = read(w);
    machine::step(w, player, ticks);
    let after = read(w);
    let changes: serde_json::Map<_, _> = cells.iter().zip(before.iter().zip(&after))
        .map(|(c, (a, b))| (format!("{} {} {}", c.x, c.y, c.z), machine::delta(a, b))).collect();
    let mut out = json!({"s": ticks as f32 * crate::simulation::STEP_SECONDS, "changes": changes});
    if let Some(first) = after.first() { out["end"] = first.clone(); }
    if let Some((item, count, step, steps, left, reserved)) = world::factory::autocraft_status(w) {
        out["autocraft"] = json!({"item": item, "count": count, "step": step, "steps": steps, "left": left, "reserved": reserved});
        if let Some((bound, blocked)) = world::factory::autocraft_blocked(w) {
            out["autocraft"]["bound"] = json!(bound);
            out["autocraft"]["blocked"] = json!(blocked);
        }
    }
    let waiting = world::factory::autocraft_waiting(w);
    if waiting > 0 {
        out["autocraft_waiting"] = json!(waiting);
        out["autocraft_queue"] = json!(world::factory::autocraft_waiting_list(w).iter().map(|(item, _)| *item).collect::<Vec<_>>());
    }
    if let Some(bins) = cells.first().and_then(|c| world::factory::autocraft_bin_stock(w, *c)) {
        out["autocraft_bins"] = json!(bins);
    }
    if let Some(view) = cells.first().and_then(|c| world::factory::autocraft_view(w, *c)) {
        out["autocraft_menu"] = json!({"items": view.items, "job": view.job.map(|j| j.0), "last": view.last, "queue_open": view.queue_open});
    }
    if let Some((state, item, count, step, returned)) = world::factory::autocraft_last(w) {
        out["autocraft_last"] = json!({"state": state, "item": item, "count": count, "step": step, "returned": returned});
        if let Some((stored, unstored)) = world::factory::autocraft_stored(w) {
            out["autocraft_last"]["stored"] = json!(stored);
            out["autocraft_last"]["unstored"] = json!(unstored);
        }
    }
    if let Some((ticks, lit, row, hash)) = world::factory::signal_display_status(w) {
        out["signal_display"] = json!({"ticks": ticks, "lit_cells": lit, "lit_row": row, "hash": format!("{hash:016x}")});
        if let Some((rows, inputs)) = world::factory::signal_display_rows(w) {
            let programs: serde_json::Map<_, _> = rows.into_iter()
                .map(|(id, lit, row)| (id.to_string(), json!({"lit_cells": lit, "lit_row": row}))).collect();
            out["signal_display"]["programs"] = Value::Object(programs);
            out["signal_display"]["machines"] = json!(inputs[0]);
            out["signal_display"]["machines_on"] = json!(inputs[1]);
            out["signal_display"]["machines_charged"] = json!(inputs[2]);
        }
        if let Some(outs) = world::factory::signal_display_outputs(w) {
            let outputs: serde_json::Map<_, _> = outs.into_iter()
                .map(|(id, level, lamp, gauge)| (id.to_string(), json!({"level": level, "lamp": lamp, "gauge": gauge}))).collect();
            out["signal_display"]["outputs"] = Value::Object(outputs);
        }
        if let Some(regs) = world::factory::signal_display_registers(w) {
            let registers: serde_json::Map<_, _> = regs.into_iter()
                .map(|(id, count, set)| (id.to_string(), json!({"count": count, "set": set}))).collect();
            out["signal_display"]["registers"] = Value::Object(registers);
        }
    }
    Ok(out)
}
/// Upper bound on `replay` ticks per run; the op runs them twice.
const REPLAY_MAX_TICKS: u32 = machine::MAX_STEPS;
/// Larger final views are replaced by their size and section names.
const REPLAY_SUMMARY_BYTES: usize = 16 * 1024;
const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;

/// FNV-1a 64: stable across processes and builds, unlike std's seeded hasher.
fn fnv1a(hash: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(hash, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// Seeded FNV-1a over the sorted resident chunk coordinates: (count, hash). No timings.
fn residency_digest(w: &World) -> (usize, u64) {
    let mut coords = w.chunks.keys().map(|c| [c.x, c.y, c.z]).collect::<Vec<_>>();
    coords.sort_unstable();
    let h = coords.iter().flatten().fold(FNV_OFFSET ^ (w.seed as u64), |h, v| fnv1a(h, &v.to_le_bytes()));
    (coords.len(), h)
}

fn factory_bytes(w: &World) -> Vec<u8> {
    let mut bytes = Vec::new();
    w.factory.encode_format(&mut bytes, world::factory::FACTORY_FORMAT);
    bytes
}

/// Replaces the factory with a decoded snapshot, exactly as loading a save does.
fn restore_factory(w: &mut World, bytes: &[u8]) -> Result<(), String> {
    let mut words = bytes.chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let size = world::factory::step(w);
    w.factory = world::factory::Factory::decode(
        &mut || words.next().ok_or_else(|| anyhow::anyhow!("factory snapshot ended early")), size, world::factory::FACTORY_FORMAT)
        .map_err(|e| format!("Replay: factory snapshot did not decode: {e}"))?;
    Ok(())
}

/// Runs the same fixed-step factory advance twice from one captured factory state.
/// Hashes cover the chosen inspect sections' JSON plus the factory's saved state.
fn replay(w: &mut World, player: &Player, clock: &DayNightCycle, ticks: u32, sections: &[String]) -> Result<Value, String> {
    if ticks == 0 || ticks > REPLAY_MAX_TICKS { return Err(format!("Replay: ticks 1..{REPLAY_MAX_TICKS}")); }
    let defaults = ["world".to_string(), "civilization".to_string()];
    let sections = if sections.is_empty() { &defaults[..] } else { sections };
    // Validate the sections before touching the factory.
    inspect(w, player, clock, sections)?;
    let start = factory_bytes(w);
    let hex = |h: u64| format!("{h:016x}");
    let run = |w: &mut World| -> Result<(String, String, Value, (usize, u64)), String> {
        restore_factory(w, &start)?;
        let before = inspect(w, player, clock, sections)?;
        machine::step(w, player, ticks);
        let after = inspect(w, player, clock, sections)?;
        let end = fnv1a(fnv1a(FNV_OFFSET, after.to_string().as_bytes()), &factory_bytes(w));
        Ok((hex(fnv1a(FNV_OFFSET, before.to_string().as_bytes())), hex(end), after, residency_digest(w)))
    };
    let (start_a, hash_a, _, res_a) = run(w)?;
    let (start_b, hash_b, summary, res_b) = run(w)?;
    // Resident-set digest at the end of each run, always reported (independent of `sections`).
    let residency = json!({"chunks_a":res_a.0,"chunks_b":res_b.0,"hash_a":hex(res_a.1),"hash_b":hex(res_b.1),"same":res_a == res_b});
    let restored = start_a == start_b;
    let size = summary.to_string().len();
    let summary = if size > REPLAY_SUMMARY_BYTES {
        json!({"truncated":true,"bytes":size,"sections":summary.as_object().map(|m| m.keys().cloned().collect::<Vec<_>>())})
    } else { summary };
    let mut note = String::from("Approximate restore: only the factory is rewound, through its save codec (in-flight pipe packets and cached networks are dropped, as on load; both runs start from that decoded state). Voxel edits by drills and quarries, inventory refunds, dropped items and other systems the factory tick touches are not rewound. Only factory power, tank-hosted machines and machine service step; the day clock does not advance. The world is left at the end of run b.");
    if !restored { note.push_str(" The chosen sections differed at the start of run b, so a mismatch may come from the incomplete restore rather than nondeterminism."); }
    Ok(json!({"ticks":ticks,"s":ticks as f32 * crate::simulation::STEP_SECONDS,"hash_a":hash_a,"hash_b":hash_b,"same":hash_a == hash_b,
        "start_a":start_a,"start_b":start_b,"restored":restored,"sections":sections,"summary":summary,"note":note,"residency":residency}))
}

fn default_machine_radius() -> f32 { 32.0 }
fn default_hedron_radius() -> f32 { 256.0 }
fn default_body_height() -> f64 { 2.0 }
fn default_body_side() -> String { "day".into() }
fn one() -> u32 { 1 }

fn named<T: Copy + std::fmt::Debug>(all: &[T], name: &str, what: &str) -> Result<T, String> {
    all.iter().copied().find(|v| format!("{v:?}").eq_ignore_ascii_case(name))
        .ok_or_else(|| format!("{what}: one of {all:?}"))
}

fn enemy_report(e: &world::adventure::Enemy, at: glam::Vec3) -> Value {
    let s = &e.status;
    let mut out = json!({"kind":e.kind,"name":world::adventure::enemy_name(e.kind),
        "passive":world::adventure::wildlife::passive(e.kind),
        "position_m":e.pos.to_array(),"distance_m":e.pos.distance(at),"health":e.health});
    let affixes: Vec<_> = e.affixes.list().into_iter().map(|a| a.name()).collect();
    if !affixes.is_empty() { out["affixes"] = json!(affixes); }
    if e.shield > 0.0 { out["shield"] = json!(e.shield); }
    for (key, v) in [("burn", s.burn), ("poison", s.poison), ("shock", s.shock), ("wet", s.wet)] {
        if v > 0.0 { out[key] = json!(v); }
    }
    out
}
fn default_tier() -> u32 { 3 }

struct Snapshot {
    tuning: world::ambience::Tuning,
    materials: Option<material_studio::Palette>,
    models: voxel_asset::Previews,
    lod_cache_mib: usize,
    horizon_live: Option<bool>,
    lod_cache_entries: usize,
    /// Occlusion walk budget, so `undo` reverts a `cull` walk_budget_us change.
    walk_budget_us: u32,
    /// Mesh eviction headroom percent, so `undo` reverts a tune change.
    mesh_evict_headroom_pct: usize,
}
impl Snapshot {
    fn current() -> Self { Self { tuning: world::ambience::tuning(), materials: material_studio::preview_palette(), models: voxel_asset::previews(), lod_cache_mib: crate::render::lod_cache_mib(), horizon_live: crate::render::horizon_live(), lod_cache_entries: crate::render::cache_entry_limit(), walk_budget_us: crate::render::walk_budget_micros(), mesh_evict_headroom_pct: crate::render::mesh_evict_headroom_pct() } }
    fn restore(self) {
        crate::render::set_mesh_evict_headroom_pct(self.mesh_evict_headroom_pct);
        crate::render::set_walk_budget_micros(Some(self.walk_budget_us));
        crate::render::set_cache_limit_mib(self.lod_cache_mib);
        crate::render::set_cache_entry_limit(self.lod_cache_entries);
        crate::render::set_horizon_live(self.horizon_live);
        let _ = world::ambience::tune(self.tuning);
        material_studio::set_preview_palette(self.materials);
        voxel_asset::restore_previews(self.models);
    }
}

#[derive(Default)]
pub struct Engine {
    revision: u64,
    undo: Vec<Snapshot>,
    world_root: Option<std::sync::Arc<PathBuf>>,
    walk: Option<Walk>,
}

struct Walk {
    stop_at: std::time::Instant,
    progress_at: std::time::Instant,
    start: glam::Vec3,
    checkpoint: glam::Vec3,
    status: &'static str,
    jump: bool,
    avoid_hazards: bool,
}

/// Read a short, already-resident column in front of the player's feet.
/// Occlusion walks and time cuts since the last `cull` budget change.
fn walks_since_budget() -> serde_json::Value {
    let [w, t] = crate::render::walk_counters_since_budget();
    json!({"walks":w,"time_cut":t,"time_cut_share":if w == 0 { 0.0 } else { t as f64 / w as f64 },
        "last_walk":crate::render::last_walk_outcome()})
}

fn walk_hazard(world: &World, player: &Player) -> bool {
    use glam::Vec3Swizzles as _;
    if !player.on_ground { return false; }
    let scale = world.voxel_scale.meters();
    let ahead = player.forward_dir().xz().normalize_or_zero();
    let cell = (player.pos + glam::Vec3::new(ahead.x, 0.0, ahead.y) * (1.8 / scale))
        .floor().as_ivec3();
    for down in 0..=(4.0 / scale).ceil() as i32 {
        let Some(block) = world.resident_block(cell - glam::IVec3::Y * down) else { return false; };
        if block == world::BlockId::Lava { return true; }
        if block.is_solid() || block == world::BlockId::Water { return false; }
    }
    true
}

impl Engine {
    pub fn walk_input(&mut self, world: &World, player: &Player) -> Option<bool> {
        use glam::Vec3Swizzles as _;
        let walk = self.walk.as_mut().filter(|walk| walk.status == "walking")?;
        let now = std::time::Instant::now();
        let feet = player.pos * world.voxel_scale.meters();
        if walk.checkpoint.xz().distance(feet.xz()) >= 0.65 {
            walk.checkpoint = feet;
            walk.progress_at = now;
        }
        if world.adventure.is_dead() {
            walk.status = "dead";
        } else if now >= walk.stop_at {
            walk.status = "elapsed";
        } else if walk.avoid_hazards && walk_hazard(world, player) {
            walk.status = "hazard";
        } else if now.duration_since(walk.progress_at).as_secs_f32() >= 2.0 {
            walk.status = "stalled";
        }
        (walk.status == "walking").then_some(walk.jump)
    }

    pub fn bind(&mut self, world: Option<&World>) {
        let next = world.map(|w| w.regions.view.root.clone());
        let changed = self.world_root.as_ref().is_some_and(|old|
            next.as_ref().is_none_or(|new| !std::sync::Arc::ptr_eq(old,new)));
        if changed {
            let _ = world::ambience::tune(Default::default());
            material_studio::set_preview_palette(None);
            voxel_asset::restore_previews(Default::default());
            self.undo.clear();
            self.walk = None;
            self.revision += 1;
        }
        self.world_root = next;
    }
    pub fn handle(&mut self, source: &str, world: Option<&mut World>, player: &mut Player, clock: &mut DayNightCycle) -> Value {
        let result = serde_json::from_str::<Request>(source).map_err(|e| e.to_string())
            .and_then(|r| self.execute(r, world, player, clock));
        match result {
            Ok(data) => json!({"ok":true,"protocol":1,"revision":self.revision,"data":data}),
            Err(error) => json!({"ok":false,"protocol":1,"revision":self.revision,"error":error}),
        }
    }

    fn check_revision(&self, revision: u64) -> Result<(), String> {
        if revision != self.revision { return Err(format!("Revision conflict: expected {}, received {revision}; inspect before applying", self.revision)); }
        Ok(())
    }
    fn changed(&mut self, before: Snapshot) {
        self.undo.push(before);
        if self.undo.len() > 16 { self.undo.remove(0); }
        self.revision += 1;
    }

    fn execute(&mut self, request: Request, world: Option<&mut World>, player: &mut Player, clock: &mut DayNightCycle) -> Result<Value, String> {
        if let Request::Describe { system } = &request { return describe(system.as_deref()); }
        if let Request::Perf { tail, mark, side, min_frames } = &request { return perf_report(*tail, *mark, side.as_deref(), *min_frames); }
        if let Request::Spells { tier } = &request { return Ok(super::wand_lab::catalog(*tier)); }
        if let Request::SpellDef { id } = &request {
            use world::adventure::spell_defs as sp;
            let d = sp::def(*id);
            return Ok(json!({"id":id,"found":d.is_some(),"name":d.map(|d| d.name),"cost":d.map(|d| d.cost),"class":d.map(|d| format!("{:?}", d.class)),"unlock":d.map(|d| format!("{:?}", d.unlock)),"palette":d.map(|d| format!("{:?}", d.palette)),"rows":sp::SPELLS.len(),"built_in":sp::built_in_live()}));
        }
        if let Request::Wand { build, equip: false } = &request { return super::wand_lab::simulate(build); }
        if let Request::WandDraw { budget, build } = &request {
            use std::sync::atomic::Ordering::Relaxed;
            use world::adventure::wands as wd;
            if let Some(b) = budget { wd::WAND_DRAW_BUDGET.store(*b, Relaxed); wd::CAST_CUT_SHORT.store(false, Relaxed); }
            let sim = match build { Some(b) => Some(super::wand_lab::simulate(b)?), None => None };
            let cut_short = wd::CAST_CUT_SHORT.load(Relaxed);
            return Ok(json!({"cut_short": cut_short, "message": if cut_short { "Cast cut short: draw limit reached" } else { "" }, "budget": wd::WAND_DRAW_BUDGET.load(Relaxed), "draws": wd::LAST_CAST_DRAWS.load(Relaxed), "simulated": sim.is_some(), "budget_set": budget.is_some(), "within_budget": wd::WAND_DRAW_BUDGET.load(Relaxed) == 0 || wd::LAST_CAST_DRAWS.load(Relaxed) <= wd::WAND_DRAW_BUDGET.load(Relaxed), "unlimited": wd::WAND_DRAW_BUDGET.load(Relaxed) == 0, "remaining": wd::WAND_DRAW_BUDGET.load(Relaxed).saturating_sub(wd::LAST_CAST_DRAWS.load(Relaxed)), "over_budget": wd::WAND_DRAW_BUDGET.load(Relaxed) != 0 &&wd::LAST_CAST_DRAWS.load(Relaxed) > wd::WAND_DRAW_BUDGET.load(Relaxed)}));
        }
        if let Request::MachineKinds = &request { return Ok(json!({"cols": "id name flags(p powered,r processor,s structural,x excavates)", "kinds": machine::kinds()})); }
        if let Request::CrashLog = &request { return Ok(crate::crash_log::observe()); }
        if let Request::FrameRules { solid, tags, split, face } = &request {
            use engine_content::frames as fr;
            let faces: Vec<Value> = fr::RULES.faces.iter().map(|f| json!({"split":f.split,"name":f.name,"first_faces":f.first_faces})).collect();
            let refs: Vec<&str> = tags.iter().map(String::as_str).collect();
            return Ok(json!({"deny_tags":fr::RULES.deny_tags,"deny_count":fr::RULES.deny_tags.len(),"face_count":faces.len(),"faces":faces,
                "can_camouflage":solid.map(|s| fr::can_camouflage(s, &refs)),
                "face_slot":split.as_deref().map(|s| fr::face_slot(s, *face))}));
        }
        if let Request::ReloadShaders { include_shadow } = &request {
            let include_shadow = *include_shadow;
            // Dev-loop timing only; never feeds simulation.
            let started = std::time::Instant::now();
            // `indirect_cull`: the terrain cull/compaction compute swaps live (GpuCull::reload, error scope, old kept on failure).
            const SWAPPED: [&str; 9] = ["terrain", "props", "fluids", "post", "sky", "ui", "lines", "entities", "indirect_cull"];
            // Passes the reload never swaps; shadow is validated below but only applies after a restart.
            const REBUILD_REQUIRED: [&str; 4] = ["shadow", "far_voxels", "clouds", "atmosphere"];
            const VALIDATED_ONLY: [&str; 1] = ["shadow"];
            const PASS_NAMES: [&str; 9] = ["terrain", "terrain_filtered", "sky", "sky_filtered", "post", "ui", "lines", "entities", "shadow"];
            // Rebuild-only passes mapped to their `shader_check` module; checked but never block the swap.
            const REBUILD_CHECK: [(&str, &str); 4] = [("far_voxels", "far_voxels"), ("clouds", "cloud_dev"),
                ("atmosphere", "atmosphere_lut"), ("indirect_cull", "gpu_cull")];
            let validate = |source: &str| -> Result<(), String> {
                use wgpu::naga;
                let module = naga::front::wgsl::parse_str(source).map_err(|e| e.emit_to_string(source))?;
                naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
                    .validate(&module).map(|_| ()).map_err(|e| e.emit_to_string(source))
            };
            let mut rebuild_check = serde_json::Map::new();
            let dev_dir = std::env::var("VOXEL_SHADER_DEV_DIR").ok();
            if let Ok((_, modules, read_errors)) = crate::shader_sources::dev_check_modules(dev_dir.as_deref()) {
                for (pass, module_name) in REBUILD_CHECK {
                    let outcome = match modules.iter().find(|(name, _)| *name == module_name) {
                        Some((_, source)) => validate(source).err().map(|e| e.chars().take(1000).collect::<String>()),
                        None => Some(format!("module {module_name} not composed")),
                    };
                    rebuild_check.insert(pass.into(), json!({"ok":outcome.is_none(),"error":outcome}));
                }
                if !read_errors.is_empty() {
                    rebuild_check.insert("read_errors".into(), json!(read_errors));
                }
            }
            if std::env::var_os("VOXEL_SHADER_DEV_DIR").is_some() {
                // Same composition the reload uses; a bad edit is refused here and the old pipelines stay.
                let mut failure: Option<(String, &str)> = None;
                for pass in 0..9u8 {
                    let composed = match pass {
                        0 => crate::shader_sources::reload_dev(false),
                        1 => crate::shader_sources::reload_dev(true),
                        2 => crate::shader_sources::reload_dev_sky(false),
                        3 => crate::shader_sources::reload_dev_sky(true),
                        4 => crate::shader_sources::reload_dev_post(),
                        5 => crate::shader_sources::reload_dev_ui(),
                        6 => crate::shader_sources::reload_dev_line(),
                        7 => crate::shader_sources::reload_dev_posed(),
                        _ => crate::shader_sources::reload_dev_shadow(),
                    };
                    let checked = composed.and_then(|source| validate(&source));
                    if let Err(error) = checked {
                        let name = PASS_NAMES.get(usize::from(pass)).copied().unwrap_or("unknown");
                        failure = Some((error.chars().take(2000).collect(), name));
                        break;
                    }
                }
                if let Some((error, failed_pass)) = failure {
                    return Ok(json!({"accepted":false,"validated":false,"error":error,"failed_pass":failed_pass,"swaps":SWAPPED,
                        "rebuild_required":REBUILD_REQUIRED,"validated_only":VALIDATED_ONLY,"rebuild_check":rebuild_check,
                        "elapsed_ms":started.elapsed().as_secs_f64() * 1000.0}));
                }
            }
            let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
            // Opt-in live shadow swap: queued before the reload so the same frame picks it up.
            let shadow_queued = include_shadow && std::env::var_os("VOXEL_SHADER_DEV_DIR").is_some();
            if shadow_queued {
                crate::render::request_shadow_reload();
            }
            return Ok(match crate::render::request_shader_reload() {
                Err(error) => json!({"accepted":false,"error":error,"swaps":SWAPPED,"rebuild_required":REBUILD_REQUIRED,
                    "validated_only":VALIDATED_ONLY,"dev_dir_set":false,
                    "cull_source_reloaded":crate::render::cull_source_reloaded(),"pending":crate::render::shader_reload_pending(),
                    "include_shadow":include_shadow,"shadow_queued":false}),
                Ok(last) => json!({"accepted":true,"validated":true,"applies":"next frame","elapsed_ms":elapsed_ms,
                    "dev_dir_set":true,"pending":crate::render::shader_reload_pending(),
                    "include_shadow":include_shadow,"shadow_queued":shadow_queued,
                    "shadow_swapped":last.as_ref().map(|r| r.shadow_swapped),
                    "shadow_reload_ms":last.as_ref().map(|r| r.shadow_reload_ms),
                    "shadow_error":last.as_ref().and_then(|r| r.shadow_error.clone()),
                    "swaps":SWAPPED,"rebuild_required":REBUILD_REQUIRED,"validated_only":VALIDATED_ONLY,"rebuild_check":rebuild_check,
                    "watch":crate::render::shader_watch_enabled(),
                    "cull_source_reloaded":crate::render::cull_source_reloaded(),"last":last.map(|r| json!({
                    "ok":r.ok,"reload_ms":r.reload_ms,"error":r.error,"reloads":r.reloads,
                    "post_ok":r.post_ok,"post_error":r.post_error,
                    "sky_ok":r.sky_ok,"sky_error":r.sky_error,
                    "ui_ok":r.ui_ok,"ui_error":r.ui_error,
                    "line_ok":r.line_ok,"line_error":r.line_error,
                    "entity_ok":r.entity_ok,"entity_error":r.entity_error,"entity_live":r.entity_live,
                    "shadow_swapped":r.shadow_swapped,"shadow_reload_ms":r.shadow_reload_ms,"shadow_error":r.shadow_error,
                    "cull_ok":r.cull_ok,"cull_error":r.cull_error,"cull_live":r.cull_live,"cull_reload_ms":r.cull_reload_ms}))}),
            });
        }
        if let Request::ShaderCheck {} = &request {
            // Dev-loop timing only; never feeds simulation.
            let started = std::time::Instant::now();
            // Inputs composed from built-in constants: a dev-dir typo there is not caught.
            let unchecked = crate::shader_sources::dev_check_unchecked();
            let unchecked_count = unchecked.len();
            return Ok(match crate::shader_sources::dev_check_modules(crate::dev_switches::get("VOXEL_SHADER_DEV_DIR")) {
                Err(error) => json!({"supported":false,"error":error,"modules":0,"failed":[],
                    "checks":crate::shader_sources::DEV_CHECK_NAMES,
                    "unchecked_inputs":unchecked,"unchecked_count":unchecked_count}),
                Ok((dir, modules, read_errors)) => {
                    let failed: Vec<Value> = modules.iter().filter_map(|(name, source)| {
                        // CPU parse + validate through wgpu's naga: headless-safe, creates no GPU objects.
                        use wgpu::naga;
                        naga::front::wgsl::parse_str(source).map_err(|e| e.emit_to_string(source)).and_then(|module|
                            naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
                                .validate(&module).map(|_| ()).map_err(|e| e.emit_to_string(source))).err().map(|message| json!({"name":name,"message":message.chars().take(2000).collect::<String>()}))
                    }).collect();
                    json!({"supported":true,"dir":dir,"modules":modules.len(),"failed":failed,"read_errors":read_errors,
                        "checks":crate::shader_sources::DEV_CHECK_NAMES,
                        "unchecked_inputs":unchecked,"unchecked_count":unchecked_count,
                        "elapsed_ms":started.elapsed().as_secs_f64() * 1000.0})
                }
            });
        }
        if let Request::ReloadTable { name, revert, kind } = &request {
            use world::industry::radiation as rad;
            let live = || { let t = rad::table(); json!({"safe_dose":t.safe_dose,"harm_above":t.harm_above,"reach_cells":t.reach_cells,"ledger_period":t.ledger_period,"built_in":rad::built_in_live()}) };
            if name == "materials" {
                // Re-parse assets/materials.ron; the renderer re-uploads its table on the new revision.
                let before = engine_content::material_table_revision();
                let gate = engine_content::material_live_reload_on();
                let path = asset_dev_dir_flag().map(|dir| dir.join("materials.ron"))
                    .or_else(|| std::env::var_os("VOXEL_ASSET_DEV_DIR").map(|dir| std::path::Path::new(&dir).join("materials.ron")))
                    .unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/materials.ron"));
                // Ice heat factors read by the fixed step, before and after this reload.
                let ice_heat = || { let i = crate::simulation::heat::of(world::BlockId::Ice); json!({"melt_c":i.melt_c,"fusion_k":i.fusion_k,"conductance":i.conductance}) };
                let ice_before = ice_heat();
                let started = std::time::Instant::now();
                let outcome = if *revert { engine_content::revert_material_table() } else { engine_content::reload_material_table(&path) };
                // Refresh the lock-free heat slots from the swapped-in table so the next fixed
                // step melts with the new rows. The heat table is process-wide: solo worlds only.
                let (thermal_changed, thermal_error) = match (&outcome, world.is_some()) {
                    (Ok(_), true) => match crate::simulation::heat::reload_from_defs(&engine_content::material_table_live()) {
                        Ok(n) => (Some(n), None),
                        Err(e) => (None, Some(e)),
                    },
                    (Ok(_), false) => (None, Some("Heat slots refresh needs an open solo world".to_string())),
                    _ => (None, None),
                };
                let (used, cap, left) = engine_content::material_reload_budget();
                let budget = json!({"parses_used":used,"reload_cap":cap,"reloads_left":left});
                return Ok(match outcome {
                    Ok((revision, count)) => json!({"name":name,"accepted":true,"reverted":*revert,"unchanged":revision == before,"gate":gate,"revision_before":before,"revision":revision,
                        "material_count":count,"reload_ms":started.elapsed().as_secs_f64() * 1000.0,
                        "thermal_slots_changed":thermal_changed,"thermal_error":thermal_error,
                        "thermal_generation":crate::simulation::heat::table_generation(),
                        "thermal_slot_count":crate::simulation::heat::slot_count(),
                        "ice_heat_before":ice_before,"ice_heat_after":ice_heat(),
                        "changed_rows":engine_content::material_rows_changed(),"gpu":material_gpu_state(),"budget":budget}),
                    Err(error) => json!({"name":name,"accepted":false,"reverted":false,"gate":gate,"revision_before":before,"revision":before,
                        "material_count":engine_content::material_table_live().len(),
                        "thermal_generation":crate::simulation::heat::table_generation(),
                        "thermal_slot_count":crate::simulation::heat::slot_count(),
                        "ice_heat_before":ice_before,"ice_heat_after":ice_heat(),
                        "changed_rows":engine_content::material_rows_changed(),"gpu":material_gpu_state(),"budget":budget,"error":error}),
                });
            }
            if name == "heat" {
                use crate::simulation::heat;
                let live = || { let i = heat::of(world::BlockId::Ice); json!({"ice_melt_c":i.melt_c,"ice_fusion_k":i.fusion_k,"ice_conductance":i.conductance}) };
                // The heat table is process-wide: refuse in hosted, joined and loading sessions.
                if world.is_none() {
                    return Ok(json!({"name":name,"accepted":false,"refused":"no_solo_world","live":live(),"error":"Heat table reload needs an open solo world; hosted, joined and loading sessions are refused"}));
                }
                if *revert {
                    return Ok(json!({"name":name,"accepted":false,"live":live(),"error":"Heat table revert is not supported; reload the built-in file instead"}));
                }
                let Some(dir) = std::env::var_os("VOXEL_ASSET_DEV_DIR") else {
                    return Ok(json!({"name":name,"accepted":false,"live":live(),"error":"Table reload needs VOXEL_ASSET_DEV_DIR set to <repo>/assets"}));
                };
                let before = live();
                return Ok(match heat::reload(&std::path::Path::new(&dir).join("materials.ron")) {
                    Ok(changed) => json!({"name":name,"accepted":true,"changed":changed,"before":before,"live":live()}),
                    Err(error) => json!({"name":name,"accepted":false,"live":before,"error":error}),
                });
            }
            if name == "recipes" {
                use world::inventory as inv;
                let live = || json!({"rows":inv::all_recipes().len(),"first":inv::all_recipes().first().map(|r| r.name)});
                let base = || json!({"name":name,"file":inv::datapack::RECIPES_FILE,"reloads":inv::recipe_reloads(),"reload_cap":inv::RECIPE_RELOAD_CAP,"unchanged_skips":inv::recipe_unchanged_reloads()});
                let with = |mut v: Value, extra: Value| { if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) { o.extend(e.clone()); } v };
                // Recipe tables are process-wide like the spell table: refuse outside a solo world.
                let Some(w) = world.as_deref() else {
                    return Ok(with(base(), json!({"accepted":false,"refused":"no_solo_world","live":live(),"error":"Recipe table reload needs an open solo world; hosted, joined and loading sessions are refused"})));
                };
                if *revert {
                    return Ok(with(base(), json!({"accepted":false,"live":live(),"error":"Recipe table revert is not supported; reload the built-in file instead"})));
                }
                let Some(dir) = std::env::var_os("VOXEL_ASSET_DEV_DIR") else {
                    return Ok(with(base(), json!({"accepted":false,"live":live(),"error":"Table reload needs VOXEL_ASSET_DEV_DIR set to <repo>/assets"})));
                };
                let in_use: Vec<u32> = w.factory.nodes.values()
                    .filter(|n| n.kind == world::factory::Kind::Assembler && n.target > 0).map(|n| n.target).collect();
                let before = live();
                let outcome = inv::reload_recipes_from(std::path::Path::new(&dir), &in_use);
                return Ok(match outcome {
                    Ok(changed) => with(base(), json!({"accepted":true,"changed":changed,"in_use":in_use.len(),"before":before,"live":live()})),
                    Err(error) => with(base(), json!({"accepted":false,"in_use":in_use.len(),"live":before,"error":error})),
                });
            }
            if name == "spells" {
                use world::adventure::spell_defs as sp;
                let live = || { let d = sp::def(0); json!({"spell":0,"name":d.map(|d| d.name),"cost":d.map(|d| d.cost),"rows":sp::SPELLS.len(),"built_in":sp::built_in_live()}) };
                let base = || json!({"name":name,"reloadable":["radiation","spells","machines","recipes"],"file":sp::RELOAD_FILE,"reloads":sp::reloads(),"reload_cap":sp::RELOAD_CAP,"unchanged_skips":sp::unchanged_reloads(),"reverts":sp::reverts()});
                let with = |mut v: Value, extra: Value| { if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) { o.extend(e.clone()); } v };
                // main.rs passes no world in hosted or joined sessions (and while loading or in menus).
                // The spell table is process-wide, so a swap there would desync peers: refuse.
                if world.is_none() {
                    return Ok(with(base(), json!({"accepted":false,"refused":"no_solo_world","live":live(),"error":"Spell table reload needs an open solo world; hosted, joined and loading sessions are refused"})));
                }
                if *revert {
                    let before = live();
                    let changed = sp::revert_to_built_in();
                    return Ok(with(base(), json!({"accepted":true,"revert":true,"changed":changed,"before":before,"live":live()})));
                }
                let Some(dir) = std::env::var_os("VOXEL_ASSET_DEV_DIR") else {
                    return Ok(with(base(), json!({"accepted":false,"live":live(),"error":"Table reload needs VOXEL_ASSET_DEV_DIR set to <repo>/assets"})));
                };
                let before = live();
                let start = std::time::Instant::now();
                let outcome = sp::reload_from(std::path::Path::new(&dir));
                let reload_ms = start.elapsed().as_secs_f64() * 1000.0;
                return Ok(match outcome {
                    Ok(changed) => with(base(), json!({"accepted":true,"changed":changed,"reload_ms":reload_ms,"before":before,"live":live()})),
                    Err(error) => with(base(), json!({"accepted":false,"reload_ms":reload_ms,"live":before,"error":error})),
                });
            }
            if name == "machines" {
                use world::factory::catalog as mc;
                // Optional `kind` picks which live row the reply shows (default: the first kind).
                let shown = match kind.as_deref() {
                    None => world::factory::Kind::ALL[0],
                    Some(k) => match world::factory::Kind::ALL.iter().copied().find(|c| format!("{c:?}") == k) {
                        Some(c) => c,
                        None => return Ok(json!({"accepted":false,"name":name,"error":format!("unknown machine kind `{k}`")})),
                    },
                };
                let live = || { let d = mc::live_def(shown); json!({"kind":format!("{:?}", d.kind),"name":d.name,"yield_count":d.yield_count,"recipe":d.recipe,"rows":world::factory::Kind::COUNT,"built_in":mc::built_in_live(),
                    // Whole live row, so a reload of any one field (accepts, upgrade_cost, powered...) is visible.
                    "row":serde_json::to_value(d).unwrap_or(Value::Null)}) };
                let base = || json!({"name":name,"file":mc::RELOAD_FILE,"reloads":mc::reloads(),"reload_cap":mc::RELOAD_CAP,"unchanged_skips":mc::unchanged_reloads(),"reverts":mc::reverts(),"attempts":mc::attempts(),"attempt_cap":mc::ATTEMPT_CAP,"reloadable":["radiation","spells","machines","recipes"]});
                let with = |mut v: Value, extra: Value| { if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) { o.extend(e.clone()); } v };
                // The machine table is process-wide: refuse outside a solo world so peers never desync.
                let Some(w) = world.as_deref() else {
                    return Ok(with(base(), json!({"accepted":false,"refused":"no_solo_world","live":live(),"error":"Machine table reload needs an open solo world; hosted, joined and loading sessions are refused"})));
                };
                // Placed machines whose kind row the swap changed: they run the new row from the next fixed step.
                let placed_affected = |rows: &[String]| w.factory.nodes.values().filter(|n| rows.contains(&format!("{:?}", n.kind))).count();
                let placed = w.factory.nodes.len();
                let rows_before = mc::live_rows();
                if *revert {
                    let before = live();
                    let changed = mc::revert_to_embedded();
                    let rows = mc::changed_rows(rows_before);
                    return Ok(with(base(), json!({"accepted":true,"revert":true,"changed":changed,"changed_row_count":rows.len(),"placed":placed,"placed_affected":placed_affected(&rows),"changed_rows":rows,"before":before,"live":live()})));
                }
                let Some(dir) = asset_dev_dir_flag() else {
                    return Ok(with(base(), json!({"accepted":false,"changed_row_count":0,"placed":placed,"placed_affected":0,"live":live(),"error":"Machine table reload needs the --asset-dev-dir <repo>/assets launch flag"})));
                };
                let before = live();
                let start = std::time::Instant::now();
                let outcome = mc::reload_from(dir);
                let reload_ms = start.elapsed().as_secs_f64() * 1000.0;
                return Ok(match outcome {
                    Ok(changed) => { let rows = mc::changed_rows(rows_before); with(base(), json!({"accepted":true,"changed":changed,"reload_ms":reload_ms,"changed_row_count":rows.len(),"placed":placed,"placed_affected":placed_affected(&rows),"changed_rows":rows,"before":before,"live":live()})) },
                    Err(error) => with(base(), json!({"accepted":false,"reload_ms":reload_ms,"placed":placed,"placed_affected":0,"live":before,"error":error})),
                });
            }
            if name != "radiation" {
                return Ok(json!({"accepted":false,"name":name,"reloadable":["radiation","spells","machines","recipes"],"error":format!("unknown table `{name}`; reloadable: radiation, spells, machines, recipes")}));
            }
            if *revert {
                let before = live();
                let changed = rad::revert_to_embedded();
                return Ok(json!({"accepted":true,"revert":true,"changed":changed,"name":name,"reloads":rad::reloads(),"reverts":rad::reverts(),"reload_cap":rad::RELOAD_CAP,"before":before,"live":live()}));
            }
            let Some(dir) = std::env::var_os("VOXEL_ASSET_DEV_DIR") else {
                return Ok(json!({"accepted":false,"name":name,"reloadable":["radiation","spells","machines","recipes"],"file":rad::RELOAD_FILE,"reloads":rad::reloads(),"reload_cap":rad::RELOAD_CAP,"unchanged_skips":rad::unchanged_reloads(),"live":live(),"error":"Table reload needs VOXEL_ASSET_DEV_DIR set to <repo>/assets"}));
            };
            let before = live();
            let outcome = rad::reload_from(std::path::Path::new(&dir));
            return Ok(match outcome {
                Ok(changed) => json!({"accepted":true,"changed":changed,"name":name,"file":rad::RELOAD_FILE,"reloads":rad::reloads(),"reload_cap":rad::RELOAD_CAP,"unchanged_skips":rad::unchanged_reloads(),"before":before,"live":live()}),
                Err(error) => json!({"accepted":false,"name":name,"file":rad::RELOAD_FILE,"reloads":rad::reloads(),"reload_cap":rad::RELOAD_CAP,"unchanged_skips":rad::unchanged_reloads(),"live":before,"error":error}),
            });
        }
        if let Request::EmoteState = &request {
            let clip = crate::local_commands::peek_emote_clip();
            let rows: Vec<_> = crate::local_commands::emote_clip_rows().into_iter().take(64)
                .map(|(id, clip)| json!({"id":id,"clip":clip})).collect();
            let (hp_on, hp_t) = crate::mesh::models::wand_pose::emote_hand_pose_state();
            return Ok(json!({"hand_pose":{"enabled":hp_on,"elapsed_ticks":hp_t},"clip":clip,"queued":clip.is_some(),"row_count":rows.len(),"has_clip":rows.iter().any(|r| !r["clip"].is_null()),"clip_count":rows.iter().filter(|r| !r["clip"].is_null()).count(),"clip_rows":rows}));
        }
        if let Request::Switches { names } = &request { return Ok(crate::dev_switches::observe(names)); }
        if let Request::PacingProbe { rate, frames, message_bytes, room } = &request {
            use crate::multiplayer::pacing::{Lane, Pacer, BULK_BYTES_PER_SECOND};
            let mut pacer = Pacer::new(rate.unwrap_or(BULK_BYTES_PER_SECOND).clamp(1.0, 1.0e9));
            let msg = (*message_bytes).unwrap_or(880).clamp(1, 1 << 20);
            let start = std::time::Instant::now();
            for f in 0..(*frames).unwrap_or(60).min(10_000) {
                let now = start + std::time::Duration::from_millis(u64::from(f) * 16);
                let mut r = (*room).unwrap_or(usize::MAX);
                let _ = pacer.drain(now, &mut r, |lane| Ok(Some(if lane == Lane::Image { msg } else { msg })));
            }
            pacer.note_realtime(64);
            pacer.note_reject();
            let c = pacer.counters();
            return Ok(json!({
                "bytes_sent": c.bytes_sent, "messages_sent": c.messages_sent, "deferred": c.deferred,
                "bytes_total": c.bytes_sent.iter().sum::<u64>(), "messages_total": c.messages_sent.iter().sum::<u64>(),
                "total_with_realtime": c.bytes_sent.iter().sum::<u64>() + c.realtime_bytes,
                "deferred_total": c.deferred.iter().sum::<u64>(),
                "lanes": (0..c.bytes_sent.len()).map(|i| json!({"lane": i, "bytes": c.bytes_sent[i], "messages": c.messages_sent.get(i).copied().unwrap_or(0), "deferred": c.deferred.get(i).copied().unwrap_or(0)})).collect::<Vec<_>>(),
                "peers": crate::multiplayer::pacing::peer_snapshot().iter().map(|(id, p)| json!({"peer": id, "bytes": p.bytes_sent.iter().sum::<u64>() + p.realtime_bytes, "messages": p.messages_sent.iter().sum::<u64>() + p.realtime_messages, "deferred": p.deferred.iter().sum::<u64>(), "corrections": p.corrections, "rejects": p.rejects})).collect::<Vec<_>>(),
                "realtime_bytes": c.realtime_bytes, "realtime_messages": c.realtime_messages, "corrections": c.corrections, "rejects": c.rejects,
            }));
        }
        if let Request::CaptureOvercastIceMetrics { before, after, reference, cloud_cover } = &request {
            if !crate::render::ice_overcast_metrics_enabled() {
                return Err("capture_overcast_ice_metrics needs the --capture-ice-overcast-metrics launch flag".into());
            }
            if cloud_cover.is_some_and(|c| !(0.0..=1.0).contains(&c)) { return Err("cloud_cover must be between 0 and 1".into()); }
            let valid = |n: &str| !n.is_empty() && n.len() <= 48 && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
            let stats = |name: Option<&str>| -> Result<crate::render::CaptureStats, String> {
                let s = if *reference {
                    let v = name.filter(|n| *n != "none");
                    crate::render::reference_capture_stats(v, None).ok_or_else(|| "Unknown reference pattern".to_string())?
                } else {
                    let n = name.ok_or_else(|| "before names a saved capture".to_string())?;
                    if !valid(n) { return Err("Capture name: 1..48 letters, digits, hyphens or underscores".into()); }
                    crate::render::capture_stats(&world::storage::output_directory("captures").join(format!("{n}.png")), None)?
                };
                Ok(s.with_cloud_cover(*cloud_cover))
            };
            let pick = |s: &crate::render::CaptureStats| json!({"overcast_shadow_floor_ratio":s.overcast_shadow_floor_ratio,
                "shadow_p10_luma":s.shadow_p10_luma,"p50_luma":s.p50_luma,"cloud_cover":s.cloud_cover,
                "ice_edge_speckle_density":s.ice_edge_speckle_density,"bright_boundary_pixels":s.bright_boundary_pixels});
            let a = stats(before.as_deref())?;
            let deterministic = stats(before.as_deref()).map(|again| pick(&again)) == Ok(pick(&a));
            let Some(after) = after else { return Ok(json!({"before":pick(&a),"deterministic":deterministic})); };
            let b = stats(Some(after.as_str()))?;
            return Ok(json!({"before":pick(&a),"after":pick(&b),"deterministic":deterministic,"delta":{
                "overcast_shadow_floor_ratio":b.overcast_shadow_floor_ratio - a.overcast_shadow_floor_ratio,
                "ice_edge_speckle_density":b.ice_edge_speckle_density - a.ice_edge_speckle_density}}));
        }
        if let Request::GameplayMark = &request {
            let Some(w) = world else { return Err("gameplay_mark needs a loaded world".into()); };
            let (hash, bytes) = crate::multiplayer::gameplay::save_mark(w, player, clock).map_err(|e| e.to_string())?;
            let (hash2, bytes2) = crate::multiplayer::gameplay::save_mark(w, player, clock).map_err(|e| e.to_string())?;
            return Ok(json!({"hash":hash,"bytes":bytes,"stable":hash==hash2&&bytes==bytes2,"nonempty":bytes>0,"hash_hex":format!("{hash:x}"),"hash_nonzero":hash!=0,"bytes_kib":(bytes as u64).div_ceil(1024),"hash_low32":hash&0xffff_ffff,"hash_high32":hash>>32,"hash_odd":hash&1==1,"bytes_even":bytes%2==0}));
        }
        if let Request::RegionState {} = &request {
            let Some(w) = world.as_deref() else { return Err("region_state needs a loaded world".into()); };
            let io = w.regions.view.io_stats();
            return Ok(json!({"regions": w.regions.observe_state(),
                "io": {"reads": io.reads, "writes": io.writes, "read_bytes": io.read_bytes, "write_bytes": io.write_bytes},
                "save_version": world::storage::SAVE_VERSION, "resident_chunks": w.chunks.len()}));
        }
        if let Request::DigestProbe { tick, chunks, gameplay_text } = &request {
            use crate::multiplayer::digest as d;
            let live_chunks: Vec<(glam::IVec3, Vec<u16>)> = if chunks.is_empty() {
                world.as_deref().map_or_else(Vec::new, |w| {
                    let mut coords: Vec<glam::IVec3> = w.chunks.keys().copied().collect();
                    coords.sort_unstable_by_key(|c| (c.x, c.y, c.z));
                    coords.into_iter().take(64).filter_map(|c| {
                        let ch = w.chunks.get(&c)?;
                        Some((c, ch.blocks.iter().map(|b| b.as_u32() as u16).collect()))
                    }).collect()
                })
            } else {
                chunks.iter().take(32)
                    .map(|(c, cells)| (glam::IVec3::from_array(*c), cells.iter().copied().take(4096).collect()))
                    .collect()
            };
            let terrain = d::terrain_digest(live_chunks.iter().map(|(c, cells)| (*c, cells.as_slice())));
            let terrain_rev = d::terrain_digest(live_chunks.iter().rev().map(|(c, cells)| (*c, cells.as_slice())));
            let gp_text = match gameplay_text {
                Some(s) => s.chars().take(4096).collect::<String>(),
                None => match world.as_deref() {
                    Some(w) => crate::multiplayer::gameplay::capture_text(w, player, clock).map_err(|e| e.to_string())?,
                    None => String::new(),
                },
            };
            let gameplay = d::gameplay_digest(gp_text.as_bytes());
            let t = tick.unwrap_or_else(|| world.as_deref().map_or(0, |w| w.activity.tick));
            let line = d::digest_line(t, terrain, gameplay);
            let flag_enabled = std::env::args().any(|a| a == "--multiplayer-digest");
            return Ok(json!({
                "tick": t, "terrain": format!("{terrain:016x}"), "gameplay": format!("{gameplay:016x}"),
                "gameplay_bytes": gp_text.len(), "chunk_count": live_chunks.len(),
                "order_independent": terrain == terrain_rev, "line": line, "flag_enabled": flag_enabled,
            }));
        }
        if let Request::ObserveMain = &request {
            let args: Vec<String> = std::env::args().collect();
            let flag = |name: &str| args.iter().position(|a| a == name).and_then(|p| args.get(p + 1)).cloned();
            let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
            let marker = crate::worker_boundary::find_marker(manifest);
            let inputs = crate::worker_boundary::BoundaryInputs {
                worker_tree: flag("--worker-tree").map(std::path::PathBuf::from),
                manifest: manifest.to_path_buf(),
                shared_root: marker.clone(),
                offline: args.iter().any(|a| a == "--offline"),
                proxies: flag("--worker-proxy").into_iter().collect(),
            };
            let worker_set = inputs.worker_tree.is_some();
            let verdict = crate::worker_boundary::check(&inputs);
            return Ok(json!({
                "worker_env": crate::worker_boundary::WORKER_ENV,
                "worker_set": worker_set,
                "shared_marker": marker.is_some(),
                "check_ok": verdict.is_ok(),
                "check_error": verdict.err().unwrap_or_default(),
            }));
        }
        if let Request::AppearanceState { head, body, accessory, primary, secondary } = &request {
            use crate::multiplayer::appearance::{Appearance, PartCatalog};
            let cat = PartCatalog::bundled();
            let raw = Appearance { head: *head, body: *body, accessory: *accessory, primary: *primary, secondary: *secondary };
            let v = raw.validate(&cat);
            return Ok(json!({
                "head": v.head, "body": v.body, "accessory": v.accessory,
                "primary": v.primary, "secondary": v.secondary,
                "hash": v.hash().to_string(), "changed": v != raw,
                "catalog": {"heads": cat.heads, "bodies": cat.bodies, "accessories": cat.accessories, "palettes": cat.palettes},
            }));
        }
        if let Request::VerifyFresh = &request {
            let (fresh, record_tree, head_tree, reason) = crate::headless::verify_fresh_status();
            return Ok(json!({"fresh": fresh, "record_tree": record_tree, "head_tree": head_tree, "reason": reason}));
        }
        if let Request::SwarmProbe {} = &request {
            let raw = std::env::var_os("VOXEL_NATURAL_SWARMS").map(|v| v.to_string_lossy().chars().take(16).collect::<String>());
            return Ok(json!({"natural_swarms_env": raw, "natural_swarms_enabled": raw.as_deref() == Some("1")}));
        }
        if let Request::HeadlessProof { radius_chunks, passes, edits, edit_radius, frame_steps, ticks, shark_ticks, shark_start, shark_prey } = &request {
            let mut v = crate::headless::proof_run(*radius_chunks, *passes, *edits, *edit_radius, *frame_steps, *ticks)?;
            if *shark_ticks > 0 {
                let shark = crate::headless::proof_shark(*shark_start, shark_prey, *shark_ticks)?;
                if let Some(o) = v.as_object_mut() { o.insert("shark_trial".into(), shark); }
            }
            return Ok(v);
        }
        if let Request::HeadlessObserve { scenario, step_ticks, checkpoint, travel, trace_path, region_ticks, shark_ticks, shark_start, shark_prey, resume_ticks } = &request {
            if let Some(name) = scenario {
                if name.is_empty() || name.contains('/') || name.contains('\\') || name.contains("..") {
                    return Err("scenario must be a plain filename under assets/scenarios".to_string());
                }
                let file = if name.ends_with(".ron") { name.clone() } else { format!("{name}.ron") };
                let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/scenarios").join(file);
                let loaded = crate::headless::load(&path.to_string_lossy())?;
                let outcome = crate::headless::run_scenario(&loaded)?;
                return serde_json::from_str::<serde_json::Value>(&outcome.json())
                    .map_err(|e| format!("scenario json: {e}"));
            }
            let mut v = crate::headless::proof_observe(*step_ticks, *checkpoint, *travel, trace_path.as_deref(), *region_ticks, *resume_ticks)?;
            if *shark_ticks > 0 {
                let shark = crate::headless::proof_shark(*shark_start, shark_prey, *shark_ticks)?;
                if let Some(o) = v.as_object_mut() { o.insert("shark_trial".into(), shark); }
            }
            return Ok(v);
        }
        if let Request::CaRegionProbe {} = &request {
            let env = crate::dev_switches::is("VOXEL_CA_REGION", "1");
            let snap = crate::simulation::WorldSimulation::last_region_readout();
            return Ok(json!({"env_switch": env, "loaded": world.is_some(),
                "last_region_step_present": snap.is_some(),
                "tick": snap.map(|s| s.0), "hash": snap.map(|s| s.1), "applied_sequence": snap.map(|s| s.2)}));
        }
        if let Request::GranularQuota { quota, slope_skip, drainage_budget, drainage_round_robin, film_settle, fluid_step_quota, fixed_env_quota, probe_fluid_quota, tiered_far_env, tiered_fluid_cadence, env_sim_quota, water_transfer_quota, trace_ticks, env_far_prune, cellular_outer_quota, far_fluid_stride } = &request {
            // Session toggle for `--far-fluid-stride` (ORed with the flag); omitted = unchanged.
            if let Some(on) = far_fluid_stride {
                crate::simulation::set_far_fluid_stride(*on);
            }
            // Overrides `--cellular-outer-quota` for later fixed ticks; omitted = unchanged.
            if let Some(on) = cellular_outer_quota {
                crate::simulation::set_cellular_outer_quota(*on);
            }
            // Overrides `--env-far-prune` for later steps; omitted = unchanged.
            if let Some(on) = env_far_prune {
                crate::simulation::set_env_far_prune(*on);
            }
            // Live per-tick water transfer quota override (0 = unbounded); omitted = unchanged.
            if let Some(n) = water_transfer_quota {
                crate::simulation::set_water_transfer_quota(*n);
            }
            if let Some(cells) = env_sim_quota {
                crate::simulation::set_env_sim_quota(*cells);
            }
            if let Some(on) = tiered_fluid_cadence {
                crate::simulation::set_tiered_fluid_cadence(*on);
            }
            if let Some(on) = tiered_far_env {
                crate::simulation::set_tiered_far_environment_cadence(*on);
            }
            // Synthetic quota-off/on A/B (own chunk, fixed ticks); leaves live counters untouched.
            let fluid_quota_ab = probe_fluid_quota.map(|t| {
                let p = crate::simulation::probe_fluid_quota_ab(t);
                json!({"ticks": p.ticks, "water_cells_start": p.water_cells_start, "volume_start": p.volume_start,
                    "volume_off": p.volume_off, "volume_on": p.volume_on, "peak_cells_on": p.peak_cells_on,
                    "capped_ticks_on": p.capped_ticks_on, "hash_off": p.hash_off, "hash_on_a": p.hash_on_a,
                    "hash_on_b": p.hash_on_b, "repeat_same": p.hash_on_a == p.hash_on_b,
                    "drain_peak_on": p.drain_peak_on, "drain_deferred_on": p.drain_deferred_on,
                    "drain_live_kept": p.drain_live_kept,
                    // Caps from the row: 2048 water cells and 512 drainage cells per grouped tick.
                    "cells_cap_held": p.peak_cells_on <= crate::simulation::FLUID_STEP_CELLS as u64,
                    "drain_cap_held": p.drain_peak_on <= u64::from(crate::simulation::FLUID_STEP_DRAINAGE_CELLS),
                    "drain_rotated": p.drain_deferred_on > 0,
                    "volume_kept": p.volume_off == p.volume_start && p.volume_on == p.volume_start,
                    "steady_same": p.hash_off == p.hash_on_a})
            });
            if let Some(on) = fixed_env_quota {
                crate::simulation::set_fixed_env_quota(*on);
            }
            if let Some(on) = fluid_step_quota {
                crate::simulation::set_fluid_step_quota(*on);
            }
            if let Some(on) = film_settle {
                crate::simulation::set_drainage_film_settle(*on);
            }
            if let Some(n) = quota {
                crate::simulation::set_granular_cell_quota(*n);
            }
            if let Some(on) = drainage_round_robin {
                crate::simulation::set_drainage_round_robin(*on);
            }
            if let Some(n) = drainage_budget {
                crate::simulation::set_cellular_drainage_budget(*n);
            }
            if let Some(on) = slope_skip {
                crate::simulation::set_granular_slope_skip(*on);
            }
            // Mirror the world system now so the reply reflects a `systems` set before the next tick.
            if let Some(w) = world.as_deref() {
                crate::simulation::set_fixed_sand_quota(w.rules.systems.enabled("fixed_sand_quota"));
                crate::simulation::set_drainage_quota_system(w.rules.systems.enabled("cellular_drainage_quota_enabled"));
            }
            let (drained_total, deferred_total, budget_steps) = crate::simulation::drainage_totals();
            let tiered_far_env_phase = {
                let (samples, aligned, repeat_same, phases, far_cells) = crate::simulation::tiered_far_env_phase_check(
                    world.as_deref().map_or(0, |w| u64::from(w.seed)));
                json!({"samples": samples, "aligned": aligned, "repeat_same": repeat_same, "phases": phases, "far_cells": far_cells})
            };
            // Synthetic soil reschedule A/B (fixed grid, 4800 steps); leaves live counters untouched.
            let tiered_far_env_schedule_ab = {
                let [near, far, off, on, far_off, far_on, digest_a, digest_b] = crate::simulation::tiered_far_env_schedule_ab(
                    world.as_deref().map_or(0, |w| u64::from(w.seed)), 4800);
                json!({"near_cells": near, "far_cells": far, "solves_off": off, "solves_on": on,
                    "far_solves_off": far_off, "far_solves_on": far_on, "near_solves_same": off - far_off == on - far_on,
                    "repeat_same": digest_a == digest_b})
            };
            let water_transfer_live = {
                let (peak, admitted, deferred, covers, same, hook_same) = crate::simulation::water_transfer_quota_live_check(3, 10, 8);
                json!({"max_admitted_per_tick": peak, "admitted": admitted, "deferred": deferred,
                    "covers_all": covers, "repeat_same": same, "fixed_hook_same": hook_same})
            };
            let env_sim_quota_schedule = {
                let q = match crate::simulation::env_sim_quota() { 0 => 256, q => q };
                let [peak, near, far, far_odd, near_wait, carries, a, b] =
                    crate::simulation::env_sim_quota_schedule_ab(q, 1200);
                json!({"quota": q, "peak_per_step": peak, "near_solves": near,
                    "far_solves": far, "far_odd_solves": far_odd, "max_near_wait": near_wait,
                    "carried_steps": carries, "repeat_same": a == b})
            };
            let granular_live = {
                let (peak, admitted, deferred, saturated, same) = crate::simulation::granular_quota_live_check(3, 10, 8);
                json!({"max_admitted_per_tick": peak, "admitted": admitted, "deferred": deferred,
                    "saturated_ticks": saturated, "repeat_same": same})
            };
            let granular_wake_order = {
                let (sorted, tail, admitted, deferred, same) = crate::simulation::granular_wake_order_check(16, 64);
                json!({"sorted": sorted, "deferred_after_admitted": tail, "admitted": admitted,
                    "deferred": deferred, "repeat_same": same})
            };
            // Opt-in (`trace_ticks`): in-world sand run, cap 2/tick, 4-step vs 1-step trace diff.
            let granular_trace = match trace_ticks {
                Some(t) => crate::headless::granular_quota_trace_check(*t).unwrap_or_else(|e| json!({"ran": false, "error": e})),
                None => serde_json::Value::Null,
            };
            return Ok(json!({"granular_cell_quota": crate::simulation::granular_cell_quota(),
                "drainage_cells_total": drained_total,
                "drainage_deferred_total": deferred_total,
                "drainage_budget_steps": budget_steps,
                "drainage_idle_steps": crate::simulation::drainage_idle_steps(),
                "drainage_feed_deferred_total": crate::simulation::drainage_feed_deferred_total(),
                "drainage_legacy_deferred_total": crate::simulation::drainage_legacy_deferred_total(),
                "granular_cells_last_tick": crate::simulation::granular_cells_last_tick(),
                "granular_cells_deferred": crate::simulation::granular_cells_deferred(),
                "granular_slope_skip": crate::simulation::granular_slope_skip_enabled(),
                "fixed_sand_quota": crate::simulation::fixed_sand_quota_active(),
                "granular_quota_flag": crate::simulation::granular_quota_flag(),
                "granular_quota_tick_keyed": crate::simulation::granular_quota_tick_keyed(),
                "fixed_env_quota": crate::simulation::fixed_env_quota_enabled(),
                "env_sim_quota": crate::simulation::env_sim_quota(),
                "env_sim_quota_far_deferrals": crate::simulation::env_sim_quota_stats().0,
                "env_sim_quota_peak": crate::simulation::env_sim_quota_stats().1,
                "env_sim_quota_carries": crate::simulation::env_sim_quota_carry_stats().0,
                "env_sim_quota_peak_step_us": crate::simulation::env_sim_quota_carry_stats().1,
                "env_sim_quota_reclaimed_slots": crate::simulation::env_sim_quota_reclaimed_slots(),
                // Synthetic quota schedule (fixed grid, 1200 steps); leaves live counters untouched.
                "env_sim_quota_schedule_ab": env_sim_quota_schedule,
                "tiered_far_env":crate::simulation::tiered_far_environment_cadence_enabled(),
                "tiered_far_env_pulls": crate::simulation::tiered_far_env_pulls(),
                "tiered_far_env_catchups": crate::simulation::tiered_far_env_catchups(),
                "tiered_far_env_drains": crate::simulation::tiered_far_env_drains().0,
                "tiered_far_env_drain_pending": crate::simulation::tiered_far_env_drains().1,
                "tiered_far_env_reschedules": crate::simulation::tiered_far_env_reschedules(),
                "tiered_far_env_phase": tiered_far_env_phase,
                "tiered_far_env_schedule_ab": tiered_far_env_schedule_ab,
                "tiered_far_env_solves": crate::simulation::tiered_far_env_solves(),
                "env_cost_tier_off": crate::simulation::env_cost_by_tier_mode().0,
                "env_cost_tier_on": crate::simulation::env_cost_by_tier_mode().1,
                "env_events_last_tick": crate::simulation::env_events_last_tick(),
                "env_events_total": crate::simulation::env_quota_totals().0,
                "env_budget_cuts_total": crate::simulation::env_quota_totals().1,
                "env_cost_us_last": crate::simulation::env_step_cost_us().0,
                "env_cost_us_peak": crate::simulation::env_step_cost_us().1,
                "env_cost_us_total": crate::simulation::env_step_cost_us().2,
                "env_far_prune": crate::simulation::env_far_prune_enabled(),
                "env_far_prune_near_active": crate::simulation::env_far_prune_stats().0,
                "env_far_prune_far_active": crate::simulation::env_far_prune_stats().1,
                "env_far_pruned_total": crate::simulation::env_far_prune_stats().2,
                "env_far_parked_now": crate::simulation::env_far_parked_stats().0,
                "env_far_released_total": crate::simulation::env_far_parked_stats().1,
                "env_far_parked_digest": crate::simulation::env_far_parked_digest(),
                // [us, updates] accumulated with --env-far-prune off / on.
                "env_cost_far_prune_off": crate::simulation::env_cost_by_far_prune_mode().0,
                "env_cost_far_prune_on": crate::simulation::env_cost_by_far_prune_mode().1,
                "env_quota_saturated_total": crate::simulation::env_quota_saturated(),
                "env_source_deferrals_total": crate::simulation::env_source_deferrals(),
                "granular_effective_quota": crate::simulation::granular_effective_quota(),
                "granular_deferred_total": crate::simulation::granular_deferred_total(),
                "granular_saturated_ticks": crate::simulation::granular_saturated_ticks(),
                "granular_peak_per_tick": crate::simulation::granular_peak_per_tick(),
                // Real admission path, cap 3, 10 grains/tick, 8 ticks; quota statics restored after.
                "granular_live": granular_live,
                // Real wake sort + admission, cap 16 over 64 hashed grains in one tick.
                "granular_wake_order": granular_wake_order,
                "granular_trace": granular_trace,
                "water_transfer_quota": crate::simulation::water_transfer_quota(),
                "water_transfer_quota_flag": crate::simulation::water_transfer_quota_flag(),
                "water_transfer_deferred_total": crate::simulation::water_transfer_deferred_total(),
                "water_transfer_admitted_total": crate::simulation::water_transfer_admitted_stats().0,
                "water_transfer_peak_admitted": crate::simulation::water_transfer_admitted_stats().1,
                // Cellular step wall time while the water transfer quota is on (measurement only).
                "water_transfer_step_us_p95": ({
                    let (steps, p95_us) = crate::simulation::water_transfer_step_us_p95();
                    json!({"steps": steps, "p95_us": p95_us})
                }),
                "water_transfer_rr_covers_all": crate::simulation::water_transfer_quota_rr_check().0,
                "water_transfer_rr_capped": crate::simulation::water_transfer_quota_rr_check().1,
                // Real admission path, cap 3, 10 attempts/tick, 8 ticks; quota statics restored after.
                "water_transfer_live": water_transfer_live,
                "fluid_step_quota": crate::simulation::fluid_step_quota_flag(),
                "fluid_step_quota_active": crate::simulation::fluid_step_quota_active(),
                "fluid_grouped_steps": crate::simulation::fluid_grouped_steps(),
                "fluid_quota_frames": crate::simulation::fluid_quota_frames(),
                "fluid_rotated_deferred": crate::simulation::fluid_rotated_deferred(),
                "fluid_capped_ticks": crate::simulation::fluid_quota_tick_report().0,
                "fluid_quota_peak_cells": crate::simulation::fluid_quota_tick_report().1,
                // Grouped catch-up frame cost [frames, total_us, peak_us, ticks], quota off / on.
                "grouped_cost_quota_off": crate::simulation::grouped_frame_cost_report()[0],
                "grouped_cost_quota_on": crate::simulation::grouped_frame_cost_report()[1],
                "fluid_quota_ab": fluid_quota_ab,
                "tiered_fluid_cadence": crate::simulation::tiered_fluid_cadence_flag(),
                // Two-tier far stride (`--far-fluid-stride`): switch, deferred cell steps, and the
                // seeded 16-tick check [32 m steps, 96 m steps, 200 m steps, repeat identical].
                "far_fluid_stride": crate::simulation::far_fluid_stride_enabled(),
                "far_fluid_stride_deferred": crate::simulation::far_fluid_stride_deferred(),
                "far_fluid_stride_check": crate::simulation::far_fluid_stride_check(),
                // Deferred split [64..128 m stride 4, >128 m stride 8] since startup.
                "far_fluid_stride_tiers": crate::simulation::far_fluid_stride_tiers(),
                // Stepped with the stride on [within 64 m, beyond 64 m on stride tick] and far skip permille.
                "far_fluid_stride_stepped": crate::simulation::far_fluid_stride_stepped(),
                "far_fluid_stride_skip_permille": crate::simulation::far_fluid_stride_skip_permille(),
                // Seeded 32-tick parity/hash check [near visits, near stepped, far visits,
                // far stepped, admission hash, repeat identical]; near stepped == near visits.
                "far_fluid_stride_parity": crate::simulation::far_fluid_stride_parity(),
                // Live decisions since toggle [order-free hash, near visits, near deferred (0), latest tick].
                "far_fluid_stride_live": crate::simulation::far_fluid_stride_live(),
                // Synthetic 64-tick flow [near line identical off/on, conserved, far steps off,
                // far steps on, far line hash, repeat identical].
                "far_fluid_stride_flow": crate::simulation::far_fluid_stride_flow(),
                // Fluid pass CPU, report only: [[passes, total us, peak us, cells]] stride off, on.
                "far_fluid_stride_cost": crate::simulation::far_fluid_stride_cost(),
                // Real-step 48-tick A/B: [near pool same off/on, far visits off, far visits on,
                // far deferred on, pools hash on, repeat same, live counters restored].
                "far_fluid_stride_real_ab": crate::simulation::far_fluid_stride_real_ab(),
                // [near stepped, far stepped, far deferred] water cells since the toggle was set.
                "tiered_fluid_totals": crate::simulation::tiered_fluid_totals(),
                // Off-phase far cells deferred without the far-window lock (subset of far deferred).
                "tiered_fluid_lockless_defers": crate::simulation::tiered_fluid_lockless_defers(),
                // Fluid pass cost [passes, total_us, peak_us, cells], cadence off / on (report only).
                "tiered_fluid_cost_off": crate::simulation::tiered_fluid_cost_report()[0],
                "tiered_fluid_cost_on": crate::simulation::tiered_fluid_cost_report()[1],
                // Seeded far-tier schedule check (report only, no chunks needed).
                "tiered_fluid_phase": ({
                    let (samples, once, repeat_same, phases) = crate::simulation::tiered_fluid_phase_check(
                        world.as_deref().map_or(0, |w| w.seed));
                    json!({"samples": samples, "once_per_stride": once, "repeat_same": repeat_same, "phases": phases})
                }),
                // Seeded far-tier quota replay through the live admission rule (report only).
                "tiered_fluid_quota": ({
                    let (cells, admitted, deferred, peak, repeat_same) = crate::simulation::tiered_fluid_quota_check(
                        world.as_deref().map_or(0, |w| w.seed));
                    json!({"cells": cells, "admitted": admitted, "deferred": deferred, "peak_tick": peak,
                        "quota": crate::simulation::TIERED_FAR_CELLS, "repeat_same": repeat_same})
                }),
                // Rotating far quota window: over-quota far cells are not starved (report only).
                "tiered_fluid_starve": ({
                    let (cells, starved, repeat_same) = crate::simulation::tiered_fluid_starve_check();
                    json!({"cells": cells, "starved": starved, "repeat_same": repeat_same})
                }),
                // Per-phase far windows vs one shared window across stride phases (report only).
                "tiered_fluid_phase_starve": ({
                    let (cells, starved, shared, repeat_same) = crate::simulation::tiered_fluid_phase_starve_check();
                    json!({"cells": cells, "starved": starved, "starved_shared": shared, "repeat_same": repeat_same})
                }),
                // Far windows restart on a rewound tick or new seed: replay order matches (report only).
                "tiered_fluid_rewind": ({
                    let (cells, same, same_old, restarts, rewinds) = crate::simulation::tiered_fluid_rewind_check();
                    json!({"cells": cells, "same": same, "same_old_rule": same_old, "restarts": restarts, "live_rewinds": rewinds})
                }),
                "drainage_film_settle": crate::simulation::drainage_film_settle_flag(),
                "drainage_film_report": crate::simulation::drainage_film_report(),
                "granular_slope_skips": crate::simulation::granular_slope_skips(),
                "drainage_budget": crate::simulation::cellular_drainage_budget(),
                "drainage_cells_last_tick": crate::simulation::drainage_cells_last_tick(),
                "drainage_cells_deferred": crate::simulation::drainage_cells_deferred(),
                "drainage_cells_peak": crate::simulation::drainage_cells_peak(),
                "drainage_step_quota": crate::simulation::drainage_step_quota_flag(),
                // (closed budgeted steps, p95 admitted cells per step), no clock involved.
                "drainage_step_cells_p95": crate::simulation::drainage_step_cells_p95(),
                // Cellular step wall time while a drainage budget is on (measurement only).
                "drainage_step_us_p95": ({
                    let (steps, p95_us) = crate::simulation::drainage_step_us_p95();
                    json!({"steps": steps, "p95_us": p95_us})
                }),
                // Seeded wake-burst replay of the 256-cell quota queue, 1 vs 4 steps per frame (report only).
                "drainage_quota_carry": ({
                    let (cells, ticks, peak, frames_same, repeat_same, ordered) = crate::simulation::drainage_quota_carry_check(
                        world.as_deref().map_or(0, |w| w.seed));
                    json!({"cells": cells, "ticks": ticks, "peak_tick": peak, "quota": crate::simulation::DRAINAGE_CELL_QUOTA,
                        "frames_one_four_same": frames_same, "repeat_same": repeat_same, "ordered": ordered})
                }),
                // `cellular_drainage_quota_enabled` world system: stepped / deferred / peak per tick for the tick caller.
                "drainage_quota_system": ({
                    let (stepped, deferred, peak, near) = crate::simulation::drainage_quota_report();
                    let (window_ticks, window_stepped, window_backlog) = crate::simulation::drainage_window_work();
                    json!({"on": crate::simulation::drainage_quota_system(),
                        "window_ticks": window_ticks, "window_max_stepped": window_stepped, "window_max_backlog": window_backlog,
                        "cells_per_tick": crate::simulation::drainage_system_cells(),
                        "cells_per_tick_source": if crate::world::systems::def("cellular_drainage_quota_enabled").and_then(|d| d.max_cells_per_tick).is_some() { "systems.ron" } else { "default" },
                        "near_m": crate::simulation::DRAINAGE_NEAR_M,
                        "stepped_last_tick": stepped, "deferred_backlog": deferred, "peak_tick": peak, "near_admitted": near})
                }),
                // Seeded backlog replay of the system rule: near-first, far 3/4 share, rotating cursor (report only).
                "drainage_quota_system_check": ({
                    let (cells, ticks, peak, far_peak, near_wait, far_wait, repeat_same) = crate::simulation::drainage_quota_system_check(
                        world.as_deref().map_or(0, |w| w.seed));
                    json!({"cells": cells, "ticks": ticks, "peak_tick": peak, "far_peak_tick": far_peak,
                        "near_wait_max": near_wait, "far_wait_max": far_wait, "repeat_same": repeat_same})
                }),
                // `--cellular-outer-quota`: live outer-ring counters plus a seeded replay of its rule (report only).
                "cellular_outer_quota": ({
                    let (on, seen, stepped, deferred) = crate::simulation::cellular_outer_quota_report();
                    let (cells, ticks, outer_peak, inner_wait, outer_wait, repeat_same) = crate::simulation::cellular_outer_quota_check(
                        world.as_deref().map_or(0, |w| w.seed));
                    let (inner_now, inner_last, outer_peak_live, cost) = crate::simulation::cellular_outer_quota_live();
                    let (deferred_tick, deferred_last_tick) = crate::simulation::cellular_outer_quota_deferred_tick();
                    let side = |s: [u64; 4]| json!({"passes": s[0], "total_us": s[1], "peak_us": s[2], "cells": s[3],
                        "mean_us": if s[0] == 0 { 0.0 } else { s[1] as f64 / s[0] as f64 }});
                    json!({"on": on, "outer_cells_per_tick": crate::simulation::CELLULAR_OUTER_CELLS,
                        "cost_off": side(cost[0]), "cost_on": side(cost[1]),
                        "outer_seen_last_tick": seen, "outer_stepped_tick": stepped, "outer_deferred_total": deferred,
                        "outer_deferred_tick": deferred_tick, "outer_deferred_last_tick": deferred_last_tick,
                        "inner_stepped_tick": inner_now, "inner_stepped_last_tick": inner_last, "outer_peak_live": outer_peak_live,
                        "inner_transfer_bypass": crate::simulation::cellular_outer_inner_bypass(),
                        "inner_budget_bypass": crate::simulation::cellular_outer_inner_budget_bypass(),
                        "outer_budget_refunds": crate::simulation::cellular_outer_budget_refunds(),
                        "check": {"cells": cells, "ticks": ticks, "outer_peak_tick": outer_peak,
                            "inner_wait_max": inner_wait, "outer_wait_max": outer_wait, "repeat_same": repeat_same}})
                }),
                "drainage_round_robin": crate::simulation::drainage_round_robin()}));
        }
        if let Request::WaterProbe { low_power, near_lane_eighths, near_radius_m, catch_up_cap, cool_gas_skip, far_half_rate, thermal_far_half_rate, fast_pressure_head, thermal_idle_stagger, thermal_cell_quota, reset_counters, probe_deep_pool, probe_thermal_stagger, probe_skips, cellular_far_half, probe_ice_melt, warm_air_melt, thermal_step_quota } = &request {
            if let Some(on) = low_power {
                crate::simulation::apply_low_power(*on);
            }
            if let Some(on) = thermal_step_quota {
                // Session switch for the per-tick thermal cell quota (default off, same as `--thermal-step-quota`).
                crate::simulation::set_thermal_step_quota(*on);
            }
            if let Some(on) = warm_air_melt {
                // Live session switch for the warm-air melt film boost (default off).
                crate::simulation::heat::set_warm_air_melt(*on);
            }
            if let Some(on) = cellular_far_half {
                // Standalone A/B toggle (applied after the preset): the shared-parity far rule alone.
                crate::simulation::set_cellular_far_half(*on);
            }
            if let Some(on) = thermal_far_half_rate {
                crate::simulation::set_thermal_far_half_rate(*on);
            }
            if let Some(n) = near_lane_eighths {
                crate::simulation::set_near_lane_eighths(*n);
            }
            if let Some(n) = near_radius_m {
                crate::simulation::set_near_radius_m(*n);
            }
            if let Some(n) = catch_up_cap {
                crate::simulation::set_cellular_catch_up_cap(*n);
            }
            if let Some(on) = cool_gas_skip {
                crate::simulation::set_cool_gas_skip(*on);
            }
            if let Some(on) = far_half_rate {
                crate::simulation::set_far_half_rate(*on);
            }
            if let Some(on) = fast_pressure_head {
                crate::simulation::set_fast_pressure_head(*on);
            }
            if let Some(on) = thermal_idle_stagger {
                crate::simulation::set_thermal_idle_stagger(*on);
            }
            if let Some(q) = thermal_cell_quota {
                crate::simulation::set_thermal_cell_quota(*q);
            }
            if *reset_counters {
                crate::simulation::reset_fast_pressure_head_counters();
                crate::simulation::reset_thermal_idle_stagger_skips();
                crate::simulation::reset_granular_slope_skips();
                crate::simulation::reset_cool_gas_skips();
                crate::simulation::reset_cellular_far_skips();
            }
            let skip_probes = if *probe_skips {
                Some((crate::simulation::probe_granular_slope_skip(), crate::simulation::probe_cool_gas_skip()))
            } else {
                None
            };
            let deep_pool = if *probe_deep_pool {
                Some(crate::simulation::probe_deep_water_pressure_head())
            } else {
                None
            };
            let thermal_stagger = if *probe_thermal_stagger {
                Some(crate::simulation::probe_thermal_idle_stagger())
            } else {
                None
            };
            let q = crate::simulation::water_cell_quota();
            let w = crate::simulation::WorldSimulation::last_work();
            let tq = crate::simulation::thermal_cell_quota();
            let per_tick_quota = {
                let r = crate::simulation::water_per_tick_quota_report();
                let k = crate::simulation::water_per_tick_quota_keys();
                json!({"steps": r[0], "at_quota": r[1], "peak_cells": r[2], "allowance": r[3],
                    "last_tick": k[0], "peak_grouped_steps": k[1]})
            };
            let meltwater_gain = {
                let (ice, water) = (crate::simulation::heat::of(crate::world::BlockId::Ice), crate::simulation::heat::of(crate::world::BlockId::Water));
                let base = crate::simulation::heat::conductance_with_delta(ice, water, 25.0);
                if base > 0.0 { crate::simulation::heat::conductance_liquid_film(ice, water, 25.0, 2.5) / base } else { 0.0 }
            };
            let mut out = json!({"water_cell_quota": q, "quota_active": q > 0,
                "thermal_cell_quota": tq, "thermal_quota_active": tq > 0,
                "warm_ice_scanned": crate::simulation::warm_ice_counters().0,
                "warm_ice_enrolled": crate::simulation::warm_ice_counters().1,
                "warm_ice_edit_enrolled": crate::simulation::warm_ice_counters().2,
                "warm_ice_edit_enrol": crate::simulation::warm_ice_edit_enrol(),
                "warm_ice_front_enrolled": crate::simulation::warm_ice_counters().3,
                "melt_front_enrol": crate::simulation::melt_front_enrol(),
                "freeze_surface_water": crate::simulation::heat::freeze_surface_water_enabled(),
                "frozen_cells": crate::simulation::freeze_stats().frozen_cells,
                "freeze_ticks": crate::simulation::freeze_stats().freeze_ticks,
                "freeze_enrolled": crate::simulation::freeze_stats().enrolled,
                "ambient_ice_sweep": crate::simulation::ambient_ice_sweep(),
                "ice_thaw": world.as_ref().is_some_and(|w| w.rules.systems.enabled("ice_thaw")),
                "water_quota_per_tick": world.as_ref().is_some_and(|w| w.rules.systems.enabled("water_quota_per_tick")),
                "per_tick_quota": per_tick_quota,
                "sweep_enrolled": crate::simulation::freeze_stats().sweep_enrolled,
                "meltwater_convection": crate::simulation::heat::meltwater_convection_enabled(),
                "meltwater_boosted_faces": crate::simulation::heat::meltwater_boosted_faces(),
                "exposed_air_film": crate::simulation::heat::exposed_film_enabled(),
                "exposed_air_film_rule": world.as_ref().is_some_and(|w| w.rules.systems.enabled("exposed_air_film")),
                "natural_convection_film_rule": world.as_ref().is_some_and(|w| w.rules.systems.enabled("natural_convection_film")),
                "natural_convection_film_faces": crate::simulation::heat::natural_convection_film_faces(),
                "natural_convection_scale_25c": crate::simulation::heat::natural_convection_scale(25.0),
                "natural_convection_scale_cold": crate::simulation::heat::natural_convection_scale(-5.0),
                "meltwater_boost_25c": crate::simulation::heat::meltwater_film_boost(Some(0.0), 25.0),
                "meltwater_boost_cold": crate::simulation::heat::meltwater_film_boost(Some(0.0), -1.0),
                "meltwater_conductance_gain": meltwater_gain,
                "weak_sim_quota": crate::low_spec::weak_sim_quota(),
                "thermal_cell_quota_pref_roundtrip": crate::preferences::Preferences::from_keyed("thermal_cell_quota = 512").thermal_cell_quota == 512 && crate::preferences::Preferences::default().thermal_cell_quota == 0,
                "thermal_cells_last_tick": crate::simulation::thermal_cells_last_tick(),
                "thermal_cells_deferred": crate::simulation::thermal_cells_deferred(),
                "thermal_step_us_last": crate::simulation::thermal_step_us().0,
                "thermal_step_us_peak": crate::simulation::thermal_step_us().1,
                "thermal_step_timed_ticks": crate::simulation::thermal_step_us().2,
                "thermal_step_us_p95": crate::simulation::thermal_step_us_p95().0,
                "thermal_step_p95_samples": crate::simulation::thermal_step_us_p95().1,
                "thermal_step_p95_index_check": crate::simulation::thermal_step_p95_index_check(),
                "thermal_step_quota": crate::simulation::thermal_step_quota(),
                "thermal_step_quota_cells": crate::simulation::thermal_step_quota_cells(),
                "thermal_step_quota_default_cells": crate::simulation::THERMAL_STEP_QUOTA_CELLS,
                "thermal_step_quota_arg_parse": crate::simulation::parse_thermal_step_quota_arg("512") == Some(512)
                    && crate::simulation::parse_thermal_step_quota_arg("--fly").is_none(),
                "thermal_effective_quota": crate::simulation::effective_thermal_cell_quota(),
                "thermal_step_quota_sphere_check": crate::simulation::thermal_step_quota_sphere_check(),
                "thermal_far_window_check": crate::simulation::thermal_far_window_check(),
                "thermal_far_window_len": crate::simulation::thermal_far_window_len(),
                "thermal_far_window_budget_check": crate::simulation::thermal_far_window_budget_check(),
                "thermal_far_window_near_cells": crate::simulation::thermal_far_window_near_budget().0,
                "thermal_far_window_budget": crate::simulation::thermal_far_window_near_budget().1,
                "thermal_near_stepped": crate::simulation::thermal_near_priority_counters().0,
                "thermal_far_stepped": crate::simulation::thermal_near_priority_counters().1,
                "thermal_far_deferred": crate::simulation::thermal_near_priority_counters().2 + crate::simulation::thermal_near_priority_counters().3,
                "thermal_near_stepped_last_tick": crate::simulation::thermal_near_priority_last_tick().0,
                "thermal_far_stepped_last_tick": crate::simulation::thermal_near_priority_last_tick().1,
                "thermal_far_deferred_last_tick": crate::simulation::thermal_near_priority_last_tick().2,
                "thermal_near_tick_roll_check": crate::simulation::thermal_near_tick_roll_check(),
                "thermal_near_last_tick_within_quota": crate::simulation::thermal_near_last_tick_within_quota(),
                "cellular_steps": w.cellular_steps, "cells_stepped": w.cells_stepped,
                "peak_cells_in_step": w.peak_cells_in_step, "budget_exhausted_steps": w.budget_exhausted_steps,
                "cellular_debt_us": crate::simulation::WorldSimulation::last_cellular_debt_us(),
                "fast_pressure_head": crate::simulation::fast_pressure_head_enabled(),
                "fast_pressure_head_skips": crate::simulation::fast_pressure_head_skips(),
                "fast_pressure_head_bfs": crate::simulation::fast_pressure_head_bfs(),
                "fast_pressure_head_pref_roundtrip": crate::preferences::Preferences::from_keyed("fast_pressure_head = true").fast_pressure_head && !crate::preferences::Preferences::default().fast_pressure_head,
                "thermal_idle_stagger": crate::simulation::thermal_idle_stagger_enabled(),
                "thermal_idle_stagger_skips": crate::simulation::thermal_idle_stagger_skips(),
                "thermal_idle_stagger_pref_roundtrip": crate::preferences::Preferences::from_keyed("thermal_idle_stagger = true").thermal_idle_stagger && !crate::preferences::Preferences::default().thermal_idle_stagger,
                "catch_up_cap": crate::simulation::cellular_catch_up_cap(),
                "low_power": crate::simulation::low_power_enabled(),
                "low_power_pref_roundtrip": crate::preferences::Preferences::from_keyed("low_power_sim = true").low_power_sim && !crate::preferences::Preferences::default().low_power_sim,
                "far_half_rate": crate::simulation::far_half_rate_enabled(),
                "far_chunk_skips": crate::simulation::far_chunk_skips(),
                "cellular_far_half": crate::simulation::cellular_far_half_enabled(),
                "cellular_far_skips": crate::simulation::cellular_far_skips(),
                "cellular_far_rule": crate::simulation::probe_cellular_far_rule(),
                "thermal_far_half_rate": crate::simulation::thermal_far_half_rate_enabled(),
                "thermal_far_skips": crate::simulation::thermal_far_skips(),
                "near_lane_eighths": crate::simulation::near_lane_eighths(),
                "near_radius_m": crate::simulation::near_radius_m(),
                "near_served": crate::simulation::NEAR_SERVED.load(std::sync::atomic::Ordering::Relaxed),
                "fair_served": crate::simulation::FAIR_SERVED.load(std::sync::atomic::Ordering::Relaxed),
                "catch_up_deferred": crate::simulation::catch_up_deferred(),
                "cool_gas_skip": crate::simulation::cool_gas_skip_enabled(),
                "cool_gas_skips": crate::simulation::cool_gas_skips(),
                "warm_air_melt": crate::simulation::heat::warm_air_melt_enabled(),
                "warm_air_boosted_steps": crate::simulation::heat::warm_air_boosted_steps(),
                "thermal_convection": crate::simulation::heat::thermal_convection_enabled(),
                "convective_air_film": crate::simulation::heat::convective_air_film_enabled(),
                "convective_air_film_faces": crate::simulation::heat::convective_air_film_faces(),
                "weather_air_film": crate::simulation::heat::weather_air_film_enabled(),
                "weather_air_film_faces": crate::simulation::heat::weather_air_film_faces(),
                "weather_air_film_melts": crate::simulation::heat::weather_air_film_melts(),
                "weather_air_film_sheltered": crate::simulation::heat::weather_air_film_sheltered(),
                "rain_melt": crate::simulation::heat::rain_melt_enabled(),
                "rain_film_faces": crate::simulation::heat::rain_film_faces(),
                "rain_film_melts": crate::simulation::heat::rain_film_melts(),
                "meltwater_wakes": crate::simulation::heat::meltwater_wakes(),
                "warm_water_ice_melt": crate::simulation::heat::warm_water_ice_melt_enabled(),
                "warm_water_contact_faces": crate::simulation::heat::warm_water_contact_faces(),
                "warm_water_melts": crate::simulation::heat::warm_water_melts(),
                "storm_ice_wake": crate::simulation::heat::storm_ice_wake_enabled(),
                "storm_ice_wakes": crate::simulation::heat::storm_ice_wakes(),
                "solar_thaw": crate::simulation::heat::solar_thaw_enabled(),
                "solar_faces": crate::simulation::heat::solar_faces(),
                "solar_melted_cells": crate::simulation::heat::solar_melts()});
            if let Some(p) = deep_pool {
                out["deep_pool"] = json!({
                    "fast_pressure_head": p.fast_pressure_head,
                    "still_skips": p.still_skips,
                    "still_bfs": p.still_bfs,
                    "still_updates": p.still_updates,
                    "outlet_skips": p.outlet_skips,
                    "outlet_bfs": p.outlet_bfs,
                    "outlet_updates": p.outlet_updates,
                });
            }
            if *probe_skips {
                let f = crate::simulation::probe_cellular_far_ab(48);
                out["cellular_far_ab"] = json!({"ticks": f.ticks, "cells_off": f.cells_off, "cells_on": f.cells_on,
                    "skips_on": f.skips_on, "volume_start": f.volume_start, "volume_off": f.volume_off, "volume_on": f.volume_on,
                    "volume_equal": f.volume_off == f.volume_on, "same_hash": f.hash_on_a == f.hash_on_b});
            }
            if *probe_ice_melt {
                let m = crate::simulation::probe_warm_ice_melt();
                out["ice_melt"] = json!({"ticks_run": m.ticks_run, "enrolled": m.enrolled,
                    "enrolled_tick": m.enrolled_tick, "temp_c_at_400": m.temp_c_at_400,
                    "melt_ticks": m.melt_ticks, "melted_into_water": m.melted_into_water});
                // Placed 2x2x2 cube: edit-queue enrolment vs scan only (one line each).
                let melt = |on: bool| {
                    let e = crate::simulation::probe_edited_ice_melt(2, 4_000, on);
                    json!({"edit_enrol": e.edit_enrol, "cells": e.cells, "ticks_run": e.ticks_run,
                        "enrolled_by_edit": e.enrolled_by_edit, "melted": e.melted,
                        "first_melt_tick": e.first_melt_tick, "last_melt_tick": e.last_melt_tick,
                        "line": format!("[ice-melt] edit_enrol {on} cells {} melted {} first {:?} last {:?}",
                            e.cells, e.melted, e.first_melt_tick, e.last_melt_tick)})
                };
                let (on, off) = (melt(true), melt(false));
                // A/B verdict: edit enrolment melts the whole cube sooner than the scan alone
                // (an off run that never finishes counts as the full tick budget).
                let last = |v: &serde_json::Value| v["last_melt_tick"].as_u64();
                let budget = off["ticks_run"].as_u64().unwrap_or(0).max(on["ticks_run"].as_u64().unwrap_or(0));
                let on_done = on["melted"] == on["cells"];
                let off_last = if off["melted"] == off["cells"] { last(&off).unwrap_or(budget) } else { budget };
                let on_last = if on_done { last(&on) } else { None };
                out["ice_melt_edit"] = json!({"on": on, "off": off,
                    "on_all_melted": on_done,
                    "saved_ticks": on_last.map(|t| off_last.saturating_sub(t)),
                    "edit_faster": on_last.is_some_and(|t| t < off_last)});
                // Convection-scaled air film A/B on the same cube (edit enrol on both runs).
                let prev_conv = crate::simulation::heat::thermal_convection_enabled();
                let conv_run = |c: bool| {
                    crate::simulation::heat::set_thermal_convection(c);
                    let e = crate::simulation::probe_edited_ice_melt(2, 4_000, true);
                    (e.melted == e.cells, e.last_melt_tick, e.ticks_run)
                };
                let (c_off, c_on) = (conv_run(false), conv_run(true));
                crate::simulation::heat::set_thermal_convection(prev_conv);
                let tick_of = |r: (bool, Option<u64>, u64)| if r.0 { r.1.map_or(r.2, |t| t) } else { r.2 };
                out["ice_melt_convection"] = json!({"enabled": prev_conv,
                    "multiplier_still": crate::simulation::heat::convection_multiplier(0.0),
                    "multiplier_25k": crate::simulation::heat::convection_multiplier(25.0),
                    "multiplier_max": crate::simulation::heat::convection_multiplier(1.0e6),
                    "off_all_melted": c_off.0, "on_all_melted": c_on.0,
                    "off_last_melt_tick": c_off.1, "on_last_melt_tick": c_on.1,
                    "on_not_slower": tick_of(c_on) <= tick_of(c_off)});
                // Row acceptance: one 1 m ice cell at 25 C, convection off / on / on again.
                let wakes0 = crate::simulation::heat::meltwater_wakes();
                let conv_single = |c: bool| {
                    crate::simulation::heat::set_thermal_convection(c);
                    let m = crate::simulation::probe_warm_ice_melt();
                    (m.melt_ticks, m.melted_into_water)
                };
                let (cs_off, cs_on, cs_again) = (conv_single(false), conv_single(true), conv_single(true));
                crate::simulation::heat::set_thermal_convection(prev_conv);
                out["ice_melt_convection_single"] = json!({
                    "off_melt_ticks": cs_off.0, "on_melt_ticks": cs_on.0, "on_again_melt_ticks": cs_again.0,
                    "off_melted": cs_off.1, "on_melted": cs_on.1,
                    "deterministic": cs_on == cs_again,
                    "meltwater_wakes_delta": crate::simulation::heat::meltwater_wakes().saturating_sub(wakes0),
                    "line": format!("[ice-melt] convection 1m@25C off {:?} on {:?}", cs_off.0, cs_on.0)});
                // Meltwater convection A/B: 1 m ice on 25 C water, world system off / on / on.
                let prev_mw = crate::simulation::heat::meltwater_convection_enabled();
                crate::simulation::heat::set_meltwater_convection(false);
                let (mw_off, mw_on, mw_again) = (
                    crate::simulation::probe_meltwater_ice_melt(false),
                    crate::simulation::probe_meltwater_ice_melt(true),
                    crate::simulation::probe_meltwater_ice_melt(true),
                );
                crate::simulation::heat::set_meltwater_convection(prev_mw);
                out["ice_melt_meltwater"] = json!({
                    "off_melt_ticks": mw_off.0, "on_melt_ticks": mw_on.0,
                    "off_boosted_faces": mw_off.1, "on_boosted_faces": mw_on.1,
                    "on_faster": matches!((mw_off.0, mw_on.0), (Some(a), Some(b)) if b < a) || (mw_off.0.is_none() && mw_on.0.is_some()),
                    "deterministic": mw_on == mw_again,
                    "line": format!("[ice-melt] meltwater 1m on 25C water off {:?} on {:?}", mw_off.0, mw_on.0)});
                // Wet-face-scaled film A/B: 1 m ice sunk in 25 C water (5 wet faces):
                // off / flat 2.5x world system / scaled film (launch flag) twice.
                crate::simulation::heat::set_meltwater_convection(false);
                let sf0 = crate::simulation::heat::meltwater_scaled_faces();
                let (ws_off, ws_flat) = (
                    crate::simulation::probe_meltwater_scaled_ice_melt(0),
                    crate::simulation::probe_meltwater_scaled_ice_melt(1),
                );
                let sf1 = crate::simulation::heat::meltwater_scaled_faces();
                let ws_scaled = crate::simulation::probe_meltwater_scaled_ice_melt(2);
                let sf2 = crate::simulation::heat::meltwater_scaled_faces();
                let ws_again = crate::simulation::probe_meltwater_scaled_ice_melt(2);
                crate::simulation::heat::set_meltwater_convection(prev_mw);
                let faster = |a: Option<u64>, b: Option<u64>| matches!((a, b), (Some(a), Some(b)) if b < a) || (a.is_none() && b.is_some());
                out["ice_melt_meltwater_scaled"] = json!({
                    "off_melt_ticks": ws_off.0, "flat_melt_ticks": ws_flat.0, "scaled_melt_ticks": ws_scaled.0,
                    "off_boosted_faces": ws_off.1, "flat_boosted_faces": ws_flat.1, "scaled_boosted_faces": ws_scaled.1,
                    "off_flat_scaled_film_faces": sf1.saturating_sub(sf0), "scaled_film_faces": sf2.saturating_sub(sf1),
                    "scaled_enabled": crate::simulation::heat::meltwater_scaled_enabled(),
                    "scaled_faster_than_off": faster(ws_off.0, ws_scaled.0),
                    "scaled_faster_than_flat": faster(ws_flat.0, ws_scaled.0),
                    "deterministic": ws_scaled == ws_again,
                    "line": format!("[ice-melt] meltwater scaled 1m in 25C water off {:?} flat {:?} scaled {:?}", ws_off.0, ws_flat.0, ws_scaled.0)});
                // Natural-convection film A/B: 1 m ice in 25 C still air, world rule off / on / on.
                let (nc_off, nc_on, nc_again) = (
                    crate::simulation::probe_natural_convection_ice_melt(false, 40_000),
                    crate::simulation::probe_natural_convection_ice_melt(true, 40_000),
                    crate::simulation::probe_natural_convection_ice_melt(true, 40_000),
                );
                out["ice_melt_natural_convection"] = json!({
                    "off_melt_ticks": nc_off.0, "on_melt_ticks": nc_on.0,
                    "off_boosted_faces": nc_off.1, "on_boosted_faces": nc_on.1,
                    "off_reach_melt_c_ticks": nc_off.2, "on_reach_melt_c_ticks": nc_on.2,
                    "off_latent_ticks": nc_off.0.zip(nc_off.2).map(|(m, r)| m.saturating_sub(r)),
                    "on_latent_ticks": nc_on.0.zip(nc_on.2).map(|(m, r)| m.saturating_sub(r)),
                    "on_reaches_melt_c_faster": matches!((nc_off.2, nc_on.2), (Some(a), Some(b)) if b <= a) || (nc_off.2.is_none() && nc_on.2.is_some()),
                    "on_faster": matches!((nc_off.0, nc_on.0), (Some(a), Some(b)) if b < a) || (nc_off.0.is_none() && nc_on.0.is_some()),
                    "on_bounded": nc_on.0.is_some(),
                    "deterministic": nc_on == nc_again,
                    "line": format!("[ice-melt] natural film 1m@25C air off {:?} on {:?}", nc_off.0, nc_on.0)});
                // Warm-water contact A/B: same wet ice, warmWaterIceMelt off / on / on (switch restored).
                let (ww_off, ww_on, ww_again) = (
                    crate::simulation::heat::probe_warm_water_ice_melt(false),
                    crate::simulation::heat::probe_warm_water_ice_melt(true),
                    crate::simulation::heat::probe_warm_water_ice_melt(true),
                );
                out["ice_melt_warm_water"] = json!({
                    "off_melt_ticks": ww_off.0, "on_melt_ticks": ww_on.0,
                    "off_contact_faces": ww_off.1, "on_contact_faces": ww_on.1,
                    "on_faster": matches!((ww_off.0, ww_on.0), (Some(a), Some(b)) if b < a) || (ww_off.0.is_none() && ww_on.0.is_some()),
                    "deterministic": ww_on == ww_again,
                    "line": format!("[ice-melt] warm water 1m on 25C water off {:?} on {:?}", ww_off.0, ww_on.0)});
                // Shaded ice wake A/B: 1 m ice buried in stone at 25 C, switch off / on / on.
                let (sw_off, sw_on, sw_again) = (
                    crate::simulation::probe_shaded_ice_wake(false),
                    crate::simulation::probe_shaded_ice_wake(true),
                    crate::simulation::probe_shaded_ice_wake(true),
                );
                out["ice_melt_shaded_wake"] = json!({
                    "enabled": crate::simulation::heat::shaded_ice_wake_enabled(),
                    "woken_total": crate::simulation::shaded_ice_woken(),
                    "off_melt_ticks": sw_off.0, "on_melt_ticks": sw_on.0, "on_again_melt_ticks": sw_again.0,
                    "off_enrolled_tick": sw_off.1, "on_enrolled_tick": sw_on.1,
                    "on_melted": sw_on.2,
                    "deterministic": sw_on == sw_again,
                    "line": format!("[ice-melt] shaded wake 1m in stone at 25C off {:?} on {:?}", sw_off.0, sw_on.0)});
                // Shaded overhang A/B: 1 m ice in open air under a stone roof, 25 C.
                let (so_off, so_on, so_again) = (
                    crate::simulation::probe_shaded_overhang_ice_wake(false),
                    crate::simulation::probe_shaded_overhang_ice_wake(true),
                    crate::simulation::probe_shaded_overhang_ice_wake(true),
                );
                out["ice_melt_shaded_overhang"] = json!({
                    "off_melt_ticks": so_off.0, "on_melt_ticks": so_on.0, "on_again_melt_ticks": so_again.0,
                    "off_enrolled_tick": so_off.1, "on_enrolled_tick": so_on.1,
                    "on_melted": so_on.2,
                    "deterministic": so_on == so_again,
                    "line": format!("[ice-melt] shaded overhang 1m at 25C off {:?} on {:?}", so_off.0, so_on.0)});
                // Ground-contact block A/B: 2x2x2 ice on a stone floor under a stone roof, 25 C.
                let (sf_off, sf_on, sf_again) = (
                    crate::simulation::probe_shaded_floor_block_ice_wake(false),
                    crate::simulation::probe_shaded_floor_block_ice_wake(true),
                    crate::simulation::probe_shaded_floor_block_ice_wake(true),
                );
                out["ice_melt_shaded_floor_block"] = json!({
                    "cells": 8,
                    "off_liquefied_ticks": sf_off.0, "on_liquefied_ticks": sf_on.0, "on_again_liquefied_ticks": sf_again.0,
                    "off_all_enrolled_tick": sf_off.1, "on_all_enrolled_tick": sf_on.1,
                    "on_all_water": sf_on.2,
                    "deterministic": sf_on == sf_again,
                    "line": format!("[ice-melt] shaded floor block 2x2x2 at 25C off {:?} on {:?}", sf_off.0, sf_on.0)});
                // Warm-air melt film boost A/B on the same cube.
                let prev_warm = crate::simulation::heat::warm_air_melt_enabled();
                let warm_run = |on: bool| {
                    crate::simulation::heat::set_warm_air_melt(on);
                    let e = crate::simulation::probe_edited_ice_melt(2, 4_000, true);
                    (e.melted == e.cells, e.last_melt_tick, e.ticks_run)
                };
                let (w_off, w_on) = (warm_run(false), warm_run(true));
                // One 1 m ice cell at 25 C: melt tick count off, on, and on again.
                let single = |on: bool| {
                    crate::simulation::heat::set_warm_air_melt(on);
                    let b0 = crate::simulation::heat::warm_air_boosted_steps();
                    let m = crate::simulation::probe_warm_ice_melt();
                    (m.melt_ticks, m.melted_into_water, crate::simulation::heat::warm_air_boosted_steps().saturating_sub(b0))
                };
                let (s1_off, s1_on, s1_again) = (single(false), single(true), single(true));
                crate::simulation::heat::set_warm_air_melt(prev_warm);
                out["ice_melt_warm_air_single"] = json!({
                    "off_melt_ticks": s1_off.0, "on_melt_ticks": s1_on.0, "on_again_melt_ticks": s1_again.0,
                    "off_melted": s1_off.1, "on_melted": s1_on.1,
                    "off_boosted_steps": s1_off.2, "on_boosted_steps": s1_on.2,
                    "deterministic": s1_on == s1_again,
                    "line": format!("[ice-melt] warm_air 1m@25C off {:?} on {:?}", s1_off.0, s1_on.0)});
                // --thermal-phase-priority A/B on one 1 m ice cell at 25 C (warm-air boost off).
                let prev_phase = crate::simulation::thermal_phase_priority();
                crate::simulation::heat::set_warm_air_melt(false);
                let phase = |on: bool| {
                    crate::simulation::set_thermal_phase_priority(on);
                    let m = crate::simulation::probe_warm_ice_melt();
                    (m.melt_ticks, m.melted_into_water, crate::simulation::thermal_phase_priority_cells_last_tick())
                };
                let reserve0 = crate::simulation::thermal_phase_priority_reserve_saved();
                let (pp_off, pp_on, pp_again) = (phase(false), phase(true), phase(true));
                let reserve_saved = crate::simulation::thermal_phase_priority_reserve_saved().saturating_sub(reserve0);
                crate::simulation::set_thermal_phase_priority(prev_phase);
                crate::simulation::heat::set_warm_air_melt(prev_warm);
                out["ice_melt_phase_priority_single"] = json!({"enabled": prev_phase,
                    "off_melt_ticks": pp_off.0, "on_melt_ticks": pp_on.0, "on_again_melt_ticks": pp_again.0,
                    "off_melted": pp_off.1, "on_melted": pp_on.1, "on_last_tick_cells": pp_on.2,
                    "reserve_saved_cells": reserve_saved,
                    "deterministic": pp_on == pp_again,
                    "line": format!("[ice-melt] phase_priority 1m@25C off {:?} on {:?}", pp_off.0, pp_on.0)});
                // Contended A/B: 2x2x2 cube at 25 C under a 2-cell thermal quota, so the
                // reserve has to win the shared budget; off, on, on again.
                let prev_quota_pp = crate::simulation::thermal_cell_quota();
                crate::simulation::heat::set_warm_air_melt(false);
                crate::simulation::set_thermal_cell_quota(2);
                let cube = |on: bool| {
                    crate::simulation::set_thermal_phase_priority(on);
                    let r0 = crate::simulation::thermal_phase_priority_reserve_saved();
                    let e = crate::simulation::probe_edited_ice_melt(2, 8_000, true);
                    (e.melted == e.cells, e.first_melt_tick, e.last_melt_tick, e.melted,
                        crate::simulation::thermal_phase_priority_reserve_saved().saturating_sub(r0))
                };
                let bypass0 = crate::simulation::thermal_phase_priority_skips_bypassed();
                let catchup0 = crate::simulation::thermal_phase_priority_catchup_steps();
                let (pq_off, pq_on, pq_again) = (cube(false), cube(true), cube(true));
                let skips_bypassed = crate::simulation::thermal_phase_priority_skips_bypassed().saturating_sub(bypass0);
                let catchup_steps = crate::simulation::thermal_phase_priority_catchup_steps().saturating_sub(catchup0);
                crate::simulation::set_thermal_cell_quota(prev_quota_pp);
                crate::simulation::set_thermal_phase_priority(prev_phase);
                crate::simulation::heat::set_warm_air_melt(prev_warm);
                out["ice_melt_phase_priority_quota"] = json!({"quota": 2, "cells": 8,
                    "off_all_melted": pq_off.0, "on_all_melted": pq_on.0,
                    "off_first_melt_tick": pq_off.1, "on_first_melt_tick": pq_on.1,
                    "off_last_melt_tick": pq_off.2, "on_last_melt_tick": pq_on.2,
                    "off_melted": pq_off.3, "on_melted": pq_on.3, "on_reserve_saved_cells": pq_on.4,
                    "on_far_skips_bypassed": skips_bypassed,
                    "on_catchup_steps": catchup_steps,
                    "deterministic": pq_on == pq_again,
                    "line": format!("[ice-melt] phase_priority 2x2x2@25C quota 2 off {:?} on {:?}", pq_off.2, pq_on.2)});
                // --thermal-exposed-film A/B (warm-air boost off): one 1 m cell (6 air
                // faces, 2.75x) and a 2x2x2 cube (3 air faces per cell, 1.7x); off, on, on again.
                let prev_film = crate::simulation::heat::exposed_film_enabled();
                crate::simulation::heat::set_warm_air_melt(false);
                let film_single = |on: bool| {
                    crate::simulation::heat::set_exposed_film(on);
                    let f0 = crate::simulation::heat::exposed_film_faces();
                    let m = crate::simulation::probe_warm_ice_melt();
                    (m.melt_ticks, m.melted_into_water,
                        crate::simulation::heat::exposed_film_faces().wrapping_sub(f0))
                };
                let (fs_off, fs_on, fs_again) = (film_single(false), film_single(true), film_single(true));
                let film_cube = |on: bool| {
                    crate::simulation::heat::set_exposed_film(on);
                    let f0 = crate::simulation::heat::exposed_film_faces();
                    let e = crate::simulation::probe_edited_ice_melt(2, 8_000, true);
                    (e.melted == e.cells, e.first_melt_tick, e.last_melt_tick, e.melted,
                        crate::simulation::heat::exposed_film_faces().wrapping_sub(f0))
                };
                let (fc_off, fc_on, fc_again) = (film_cube(false), film_cube(true), film_cube(true));
                // Buried ice with one air face: the film needs two, so on == off.
                let film_one = |on: bool| {
                    crate::simulation::heat::set_exposed_film(on);
                    let f0 = crate::simulation::heat::exposed_film_faces();
                    let r = crate::simulation::heat::probe_one_face_ice_melt();
                    (r.0, r.2, crate::simulation::heat::exposed_film_faces().wrapping_sub(f0))
                };
                let (fo_off, fo_on) = (film_one(false), film_one(true));
                crate::simulation::heat::set_exposed_film(prev_film);
                crate::simulation::heat::set_warm_air_melt(prev_warm);
                out["ice_melt_exposed_film"] = json!({"enabled": prev_film,
                    "single_off_melt_ticks": fs_off.0, "single_on_melt_ticks": fs_on.0,
                    "single_off_melted": fs_off.1, "single_on_melted": fs_on.1,
                    "single_off_film_faces": fs_off.2, "single_on_film_faces": fs_on.2,
                    "cube_off_all_melted": fc_off.0, "cube_on_all_melted": fc_on.0,
                    "cube_off_first_melt_tick": fc_off.1, "cube_on_first_melt_tick": fc_on.1,
                    "cube_off_last_melt_tick": fc_off.2, "cube_on_last_melt_tick": fc_on.2,
                    "cube_off_film_faces": fc_off.4, "cube_on_film_faces": fc_on.4,
                    "one_face_off_melt_tick": fo_off.0, "one_face_on_melt_tick": fo_on.0,
                    "one_face_off_melted": fo_off.1, "one_face_on_melted": fo_on.1,
                    "one_face_on_film_faces": fo_on.2, "one_face_identical": fo_off == fo_on,
                    "deterministic": fs_on == fs_again && fc_on == fc_again,
                    "line": format!("[ice-melt] exposed_film 1m off {:?} on {:?}; 2x2x2 off {:?} on {:?}",
                        fs_off.0, fs_on.0, fc_off.2, fc_on.2)});
                // Keep-melting-ice-awake A/B on one 1 m ice cell at 25 C (warm-air boost off).
                let prev_keep = crate::simulation::sandbox::keep_melting_ice_awake();
                crate::simulation::heat::set_warm_air_melt(false);
                let keep = |on: bool| {
                    crate::simulation::sandbox::set_keep_melting_ice_awake(on);
                    let k0 = crate::simulation::melting_ice_kept_awake();
                    let m = crate::simulation::probe_warm_ice_melt();
                    (m.melt_ticks, m.melted_into_water, crate::simulation::melting_ice_kept_awake().saturating_sub(k0))
                };
                let (ka_off, ka_on, ka_again) = (keep(false), keep(true), keep(true));
                crate::simulation::sandbox::set_keep_melting_ice_awake(prev_keep);
                crate::simulation::heat::set_warm_air_melt(prev_warm);
                out["ice_melt_keep_awake_single"] = json!({"enabled": prev_keep,
                    "off_melt_ticks": ka_off.0, "on_melt_ticks": ka_on.0, "on_again_melt_ticks": ka_again.0,
                    "off_melted": ka_off.1, "on_melted": ka_on.1,
                    "off_kept_awake": ka_off.2, "on_kept_awake": ka_on.2,
                    "deterministic": ka_on == ka_again,
                    "line": format!("[ice-melt] keep_awake 1m@25C off {:?} on {:?}", ka_off.0, ka_on.0)});
                // --ice-multiface-melt A/B at 25 C (warm-air boost off): exposed 1 m cell
                // (6 warm faces, 2.25x) vs recessed ice with one air face (1x); off, on, on again.
                let prev_multi = crate::simulation::sandbox::ice_multiface_melt();
                crate::simulation::heat::set_warm_air_melt(false);
                let multi_exposed = |on: bool| {
                    crate::simulation::sandbox::set_ice_multiface_melt(on);
                    let m = crate::simulation::probe_warm_ice_melt();
                    (m.melt_ticks, m.melted_into_water)
                };
                let (mf_off, mf_on, mf_again) = (multi_exposed(false), multi_exposed(true), multi_exposed(true));
                let multi_recessed = |on: bool| {
                    crate::simulation::sandbox::set_ice_multiface_melt(on);
                    let r = crate::simulation::heat::probe_one_face_ice_melt();
                    (r.0, r.2)
                };
                let (mr_off, mr_on, mr_again) = (multi_recessed(false), multi_recessed(true), multi_recessed(true));
                crate::simulation::sandbox::set_ice_multiface_melt(prev_multi);
                crate::simulation::heat::set_warm_air_melt(prev_warm);
                out["ice_melt_multiface"] = json!({"enabled": prev_multi,
                    "exposed_scale": crate::simulation::sandbox::ice_multiface_scale(6),
                    "recessed_scale": crate::simulation::sandbox::ice_multiface_scale(1),
                    // Film scale for 0..=6 warm gas faces (edge ice 2-3, corner 3-4, exposed 6).
                    "scale_by_faces": (0..=6u32).map(crate::simulation::sandbox::ice_multiface_scale).collect::<Vec<f32>>(),
                    "exposed_off_melt_ticks": mf_off.0, "exposed_on_melt_ticks": mf_on.0,
                    "exposed_off_melted": mf_off.1, "exposed_on_melted": mf_on.1,
                    "exposed_faster": matches!((mf_off.0, mf_on.0), (Some(a), Some(b)) if b < a) || (mf_off.0.is_none() && mf_on.0.is_some()),
                    "recessed_off_melt_ticks": mr_off.0, "recessed_on_melt_ticks": mr_on.0,
                    "recessed_off_melted": mr_off.1, "recessed_on_melted": mr_on.1,
                    "deterministic": mf_on == mf_again && mr_on == mr_again,
                    "line": format!("[ice-melt] multiface 25C exposed off {:?} on {:?}; recessed off {:?} on {:?}",
                        mf_off.0, mf_on.0, mr_off.0, mr_on.0)});
                // Free-convection air film A/B on one 1 m ice cell at 25 C (warm-air boost off).
                let prev_cfilm = crate::simulation::heat::convective_air_film_enabled();
                crate::simulation::heat::set_warm_air_melt(false);
                let cfilm = |on: bool| {
                    crate::simulation::heat::set_convective_air_film(on);
                    let f0 = crate::simulation::heat::convective_air_film_faces();
                    let m = crate::simulation::probe_warm_ice_melt();
                    (m.melt_ticks, m.melted_into_water, crate::simulation::heat::convective_air_film_faces().saturating_sub(f0))
                };
                let (cf_off, cf_on, cf_again) = (cfilm(false), cfilm(true), cfilm(true));
                crate::simulation::heat::set_convective_air_film(prev_cfilm);
                crate::simulation::heat::set_warm_air_melt(prev_warm);
                let (ice_h, air_h) = (crate::simulation::heat::of(engine_content::BlockId::Ice), crate::simulation::heat::of(engine_content::BlockId::Air));
                crate::simulation::heat::set_convective_air_film(true);
                let mult_25 = crate::simulation::heat::free_convection_multiplier(air_h, ice_h, 25.0);
                let mult_cold = crate::simulation::heat::free_convection_multiplier(air_h, ice_h, -25.0);
                crate::simulation::heat::set_convective_air_film(prev_cfilm);
                out["ice_melt_convective_air_film_single"] = json!({"enabled": prev_cfilm,
                    "off_melt_ticks": cf_off.0, "on_melt_ticks": cf_on.0, "on_again_melt_ticks": cf_again.0,
                    "off_melted": cf_off.1, "on_melted": cf_on.1,
                    "off_boosted_faces": cf_off.2, "on_boosted_faces": cf_on.2,
                    "deterministic": cf_on == cf_again,
                    "multiplier_25k": mult_25, "multiplier_cold_air": mult_cold,
                    "line": format!("[ice-melt] convective_air_film 1m@25C off {:?} on {:?}", cf_off.0, cf_on.0)});
                // Weather air film A/B (`--thermal-convective-film`) on one 1 m ice
                // cell at 25 C, still air vs full wind + rain; other boosts off.
                let prev_wfilm = crate::simulation::heat::weather_air_film_enabled();
                crate::simulation::heat::set_warm_air_melt(false);
                crate::simulation::heat::set_convective_air_film(false);
                let wfilm = |on: bool, wind: f32, rain: f32| {
                    crate::simulation::heat::set_weather_air_film(on);
                    let f0 = crate::simulation::heat::weather_air_film_faces();
                    let m = crate::simulation::probe_warm_ice_melt_air(wind, rain);
                    (m.melt_ticks, m.melted_into_water, crate::simulation::heat::weather_air_film_faces().saturating_sub(f0))
                };
                let melts0 = crate::simulation::heat::weather_air_film_melts();
                let (wf_off, wf_still) = (wfilm(false, 1.0, 1.0), wfilm(true, 0.0, 0.0));
                let melts_off_still = crate::simulation::heat::weather_air_film_melts().saturating_sub(melts0);
                let melts1 = crate::simulation::heat::weather_air_film_melts();
                let (wf_on, wf_again) = (wfilm(true, 1.0, 1.0), wfilm(true, 1.0, 1.0));
                let melts_on = crate::simulation::heat::weather_air_film_melts().saturating_sub(melts1);
                // Split: wind alone and rain alone, so the owner can see each share.
                let (wf_wind, wf_rain) = (wfilm(true, 1.0, 0.0), wfilm(true, 0.0, 1.0));
                // Roofed: stone on top keeps rain off the ice; rain-only must match still.
                let roofed = |wind: f32, rain: f32| {
                    crate::simulation::heat::set_weather_air_film(true);
                    let f0 = crate::simulation::heat::weather_air_film_faces();
                    let m = crate::simulation::probe_warm_ice_melt_air_roofed(wind, rain, true);
                    (m.melt_ticks, m.melted_into_water, crate::simulation::heat::weather_air_film_faces().saturating_sub(f0))
                };
                let (rf_still, rf_rain) = (roofed(0.0, 0.0), roofed(0.0, 1.0));
                // Cave: ice below the weather line; full wind + rain must match still air.
                crate::simulation::heat::set_weather_air_film(true);
                let (cv_f0, cv_s0) = (crate::simulation::heat::weather_air_film_faces(), crate::simulation::heat::weather_air_film_sheltered());
                let cv = crate::simulation::probe_warm_ice_melt_air_cave(1.0, 1.0);
                let cv_faces = crate::simulation::heat::weather_air_film_faces().saturating_sub(cv_f0);
                let cv_sheltered = crate::simulation::heat::weather_air_film_sheltered().saturating_sub(cv_s0);
                // Warm-rain film A/B (`--thermal-rain-melt`): one 1 m ice cell at
                // 25 C, full rain vs dry air, weather film off.
                crate::simulation::heat::set_weather_air_film(false);
                let prev_rain = crate::simulation::heat::rain_melt_enabled();
                let rain_run = |on: bool, rain: f32, roofed: bool| {
                    crate::simulation::heat::set_rain_melt(on);
                    let f0 = crate::simulation::heat::rain_film_faces();
                    let m = crate::simulation::probe_warm_ice_melt_air_roofed(0.0, rain, roofed);
                    (m.melt_ticks, m.melted_into_water, crate::simulation::heat::rain_film_faces().saturating_sub(f0))
                };
                let rmelts0 = crate::simulation::heat::rain_film_melts();
                let (rm_off, rm_dry) = (rain_run(false, 1.0, false), rain_run(true, 0.0, false));
                let rmelts_off_dry = crate::simulation::heat::rain_film_melts().saturating_sub(rmelts0);
                let rmelts1 = crate::simulation::heat::rain_film_melts();
                let rm_on = rain_run(true, 1.0, false);
                let rmelts_rain = crate::simulation::heat::rain_film_melts().saturating_sub(rmelts1);
                let rmelts2 = crate::simulation::heat::rain_film_melts();
                let (rm_again, rm_roofed) = (rain_run(true, 1.0, false), rain_run(true, 1.0, true));
                let rmelts_roofed = crate::simulation::heat::rain_film_melts().saturating_sub(rmelts2).saturating_sub(rmelts_rain);
                // Half rain intensity: the film scales with the local rain share.
                let rm_half = rain_run(true, 0.5, false);
                crate::simulation::heat::set_rain_melt(prev_rain);
                out["ice_melt_rain_film"] = json!({"enabled": prev_rain,
                    "off_rain_melt_ticks": rm_off.0, "dry_melt_ticks": rm_dry.0, "rain_melt_ticks": rm_on.0,
                    "off_melted": rm_off.1, "dry_melted": rm_dry.1, "rain_melted": rm_on.1, "roofed_melt_ticks": rm_roofed.0,
                    "off_faces": rm_off.2, "dry_faces": rm_dry.2, "rain_faces": rm_on.2, "roofed_faces": rm_roofed.2,
                    "off_dry_film_melts": rmelts_off_dry, "rain_film_melts": rmelts_rain, "roofed_film_melts": rmelts_roofed,
                    "deterministic": rm_on == rm_again, "off_matches_dry": rm_off.0 == rm_dry.0,
                    "rain_faster": rm_on.0.zip(rm_dry.0).is_some_and(|(r, d)| r < d),
                    "half_rain_melt_ticks": rm_half.0,
                    "intensity_scaled": rm_on.0.zip(rm_half.0).zip(rm_dry.0).is_some_and(|((r, h), d)| r <= h && h < d),
                    "multiplier_half_rain": crate::simulation::heat::rain_film_multiplier_on(ice_h, 25.0, 0.5),
                    "multiplier_full_rain": crate::simulation::heat::rain_film_multiplier_on(ice_h, 25.0, 1.0),
                    "multiplier_cold_air": crate::simulation::heat::rain_film_multiplier_on(ice_h, -5.0, 1.0),
                    "line": format!("[ice-melt] rain_film 1m@25C dry {:?} rain {:?}", rm_dry.0, rm_on.0)});
                // Wind-forced film A/B (`thermal_wind_convection` rule on a scratch world):
                // one open 1 m ice cell at 25 C, calm vs full wind share; other films off.
                let (prev_w_warm, prev_w_cfilm, prev_w_wfilm) = (crate::simulation::heat::warm_air_melt_enabled(),
                    crate::simulation::heat::convective_air_film_enabled(), crate::simulation::heat::weather_air_film_enabled());
                crate::simulation::heat::set_warm_air_melt(false);
                crate::simulation::heat::set_convective_air_film(false);
                crate::simulation::heat::set_weather_air_film(false);
                let wc = |wind: f32, on: bool| crate::simulation::probe_wind_convection_ice_melt(wind, on).melt_ticks;
                let wfb = crate::simulation::heat::wind_film_boosted_steps;
                let b0 = wfb();
                let (wc_off, wc_calm) = (wc(1.0, false), wc(0.0, true));
                let b1 = wfb();
                let (wc_breezy, wc_again) = (wc(1.0, true), wc(1.0, true));
                let b2 = wfb();
                let (wc_boost_calm, wc_boost_breezy) = (b1.wrapping_sub(b0), b2.wrapping_sub(b1));
                let wc_cave = crate::simulation::probe_wind_convection_ice_melt_cave(1.0).melt_ticks;
                // Half wind share (6 m/s, 2x film): graded speed scaling, calm >= half >= full.
                let wc_half = wc(0.5, true);
                // Roofed ice: the roof blocks rain only, so wind still speeds the melt.
                let (wc_roof_calm, wc_roof_breezy) = (crate::simulation::probe_wind_convection_ice_melt_roofed(0.0).melt_ticks,
                    crate::simulation::probe_wind_convection_ice_melt_roofed(1.0).melt_ticks);
                crate::simulation::heat::set_weather_air_film(prev_w_wfilm);
                crate::simulation::heat::set_convective_air_film(prev_w_cfilm);
                crate::simulation::heat::set_warm_air_melt(prev_w_warm);
                out["ice_melt_wind_convection"] = json!({"enabled": crate::simulation::heat::thermal_wind_convection_enabled(),
                    "off_breezy_melt_ticks": wc_off, "calm_melt_ticks": wc_calm, "breezy_melt_ticks": wc_breezy,
                    "deterministic": wc_breezy == wc_again, "off_matches_calm": wc_off == wc_calm,
                    "cave_breezy_melt_ticks": wc_cave, "cave_matches_calm": wc_cave == wc_calm,
                    "half_breezy_melt_ticks": wc_half,
                    "boosted_steps_off_and_calm": wc_boost_calm, "boosted_steps_breezy": wc_boost_breezy,
                    "boost_only_when_breezy": wc_boost_calm == 0 && wc_boost_breezy > 0,
                    "roofed_calm_melt_ticks": wc_roof_calm, "roofed_breezy_melt_ticks": wc_roof_breezy,
                    "roofed_breezy_faster": wc_roof_breezy.zip(wc_roof_calm).is_some_and(|(b, c)| b < c),
                    "graded": wc_calm.zip(wc_half).zip(wc_breezy).is_some_and(|((c, h), b)| c > h && h > b),
                    "multiplier_half_wind": crate::simulation::heat::wind_film_multiplier(crate::simulation::heat::wind_share_to_mps(0.5)),
                    "breezy_faster": wc_breezy.zip(wc_calm).is_some_and(|(b, c)| b < c),
                    "multiplier_full_wind": crate::simulation::heat::wind_film_multiplier(crate::simulation::heat::wind_share_to_mps(1.0)),
                    "line": format!("[ice-melt] wind_convection 1m@25C calm {:?} breezy {:?}", wc_calm, wc_breezy)});
                // Condensation A/B (`--ice-condensation-melt`): 1 m ice at 25 C calm air.
                let (cd_off, cd_off_faces) = crate::simulation::probe_condensation_ice_melt(false);
                let (cd_on, cd_on_faces) = crate::simulation::probe_condensation_ice_melt(true);
                let (cd_again, _) = crate::simulation::probe_condensation_ice_melt(true);
                out["ice_melt_condensation"] = json!({"off_melt_ticks": cd_off, "on_melt_ticks": cd_on,
                    "off_faces": cd_off_faces, "on_faces": cd_on_faces, "deterministic": cd_on == cd_again,
                    "on_faster": cd_on.zip(cd_off).is_some_and(|(a, b)| a < b)});
                // Face-count control: roofed ice (5 air faces) and the gain at or below 0 C.
                let (cr_off, cr_off_faces) = crate::simulation::probe_condensation_ice_melt_roofed(false);
                let (cr_on, cr_on_faces) = crate::simulation::probe_condensation_ice_melt_roofed(true);
                let gain = |a: f32, f: u32| crate::simulation::ice_condensation_gain_c(a, f, 1.0);
                out["ice_melt_condensation_faces"] = json!({"roofed_off_melt_ticks": cr_off, "roofed_on_melt_ticks": cr_on,
                    "roofed_off_faces": cr_off_faces, "roofed_on_faces": cr_on_faces,
                    "roofed_on_faster": cr_on.zip(cr_off).is_some_and(|(a, b)| a < b),
                    "roofed_slower_than_open": cr_on.zip(cd_on).is_some_and(|(r, o)| r >= o),
                    "gain_ratio_5_of_6": gain(25.0, 5) / gain(25.0, 6).max(f32::MIN_POSITIVE),
                    "gain_at_0c": gain(0.0, 6), "gain_at_minus_5c": gain(-5.0, 6), "gain_no_faces": gain(25.0, 0)});
                // Subzero control: -5 C air condenses nothing, so on must equal off.
                let (cz_off, cz_off_faces) = crate::simulation::probe_condensation_ice_melt_subzero(false);
                let (cz_on, cz_on_faces) = crate::simulation::probe_condensation_ice_melt_subzero(true);
                out["ice_melt_condensation_subzero"] = json!({"off_melt_ticks": cz_off, "on_melt_ticks": cz_on,
                    "off_faces": cz_off_faces, "on_faces": cz_on_faces, "on_matches_off": cz_on == cz_off});
                // Non-ice control: a 25 C stone cell must not take the condensation gain.
                let (cn_off, cn_off_faces) = crate::simulation::probe_condensation_non_ice(false);
                let (cn_on, cn_on_faces) = crate::simulation::probe_condensation_non_ice(true);
                out["ice_melt_condensation_non_ice"] = json!({"off_temp_c": cn_off, "on_temp_c": cn_on,
                    "off_faces": cn_off_faces, "on_faces": cn_on_faces, "on_matches_off": cn_on.to_bits() == cn_off.to_bits()});
                // Wet-melt ramp A/B (`--thermal-wet-melt-ramp`): 1 m ice at 25 C calm air.
                let (wm_off, wm_off_faces) = crate::simulation::probe_wet_melt_ramp_ice_melt(false);
                let (wm_on, wm_on_faces) = crate::simulation::probe_wet_melt_ramp_ice_melt(true);
                let (wm_again, _) = crate::simulation::probe_wet_melt_ramp_ice_melt(true);
                out["ice_melt_wet_melt_ramp"] = json!({"enabled": crate::simulation::heat::thermal_wet_melt_ramp_enabled(),
                    "off_melt_ticks": wm_off, "on_melt_ticks": wm_on, "off_faces": wm_off_faces, "on_faces": wm_on_faces,
                    "deterministic": wm_on == wm_again, "on_not_slower": wm_on.zip(wm_off).is_some_and(|(a, b)| a <= b)});
                // Same A/B in 6 m/s wind: the weather-film branch carries the ramp.
                let (ww_off, ww_off_faces) = crate::simulation::probe_wet_melt_ramp_ice_melt_windy(false);
                let (ww_on, ww_on_faces) = crate::simulation::probe_wet_melt_ramp_ice_melt_windy(true);
                out["ice_melt_wet_melt_ramp_windy"] = json!({"off_melt_ticks": ww_off, "on_melt_ticks": ww_on,
                    "off_faces": ww_off_faces, "on_faces": ww_on_faces,
                    "on_not_slower": ww_on.zip(ww_off).is_some_and(|(a, b)| a <= b)});
                // Same A/B under rain: the rain-washed top face carries the ramp.
                let (wr_off, wr_off_faces) = crate::simulation::probe_wet_melt_ramp_ice_melt_rainy(false);
                let (wr_on, wr_on_faces) = crate::simulation::probe_wet_melt_ramp_ice_melt_rainy(true);
                out["ice_melt_wet_melt_ramp_rainy"] = json!({"off_melt_ticks": wr_off, "on_melt_ticks": wr_on,
                    "off_faces": wr_off_faces, "on_faces": wr_on_faces,
                    "on_not_slower": wr_on.zip(wr_off).is_some_and(|(a, b)| a <= b)});
                // Corner boost A/B (`thermal_ice_corner_boost`): one-face vs open ice at 25 C.
                let (cb_one_off, cb_open_off, cb_steps_off) = crate::simulation::probe_ice_corner_boost(false);
                let (cb_one_on, cb_open_on, cb_steps_on) = crate::simulation::probe_ice_corner_boost(true);
                let (_, cb_open_again, _) = crate::simulation::probe_ice_corner_boost(true);
                let (cb5_off, cb5_steps_off) = crate::simulation::probe_ice_corner_boost_five_face(false);
                let (cb5_on, cb5_steps_on) = crate::simulation::probe_ice_corner_boost_five_face(true);
                let cb_speedup = |on: Option<u64>, off: Option<u64>| {
                    on.zip(off).filter(|&(a, _)| a > 0).map(|(a, b)| b as f64 / a as f64)
                };
                out["ice_melt_corner_boost_five_face"] = json!({
                    "off_melt_ticks": cb5_off, "on_melt_ticks": cb5_on,
                    "boosted_steps_off": cb5_steps_off, "boosted_steps_on": cb5_steps_on,
                    "on_faster": cb5_on.zip(cb5_off).is_some_and(|(a, b)| a < b),
                    "speedup": cb_speedup(cb5_on, cb5_off),
                    "one_face_vs_five_face_on": cb_one_on.zip(cb5_on).is_some_and(|(a, b)| b < a)});
                out["ice_melt_corner_boost"] = json!({
                    "one_face_off_melt_ticks": cb_one_off, "one_face_on_melt_ticks": cb_one_on,
                    "open_off_melt_ticks": cb_open_off, "open_on_melt_ticks": cb_open_on,
                    "boosted_steps_off": cb_steps_off, "boosted_steps_on": cb_steps_on,
                    "deterministic": cb_open_on == cb_open_again,
                    "one_face_unchanged": cb_one_on == cb_one_off,
                    "open_on_faster": cb_open_on.zip(cb_open_off).is_some_and(|(a, b)| a < b),
                    "boost_1_face": crate::simulation::heat::air_exposure_face_boost(1),
                    "boost_3_faces": crate::simulation::heat::air_exposure_face_boost(3),
                    "boost_5_faces": crate::simulation::heat::air_exposure_face_boost(5)});
                // Cold-air shedding A/B (`--thermal-cold-air-shedding`): 1 m ice at 25 C calm air.
                let (cs_off, cs_off_faces) = crate::simulation::probe_cold_air_shed_ice_melt(false);
                let (cs_on, cs_on_faces) = crate::simulation::probe_cold_air_shed_ice_melt(true);
                let (cs_again, _) = crate::simulation::probe_cold_air_shed_ice_melt(true);
                out["ice_melt_cold_air_shed"] = json!({"enabled": crate::simulation::heat::cold_air_shed_enabled(),
                    "off_melt_ticks": cs_off, "on_melt_ticks": cs_on, "off_faces": cs_off_faces, "on_faces": cs_on_faces,
                    "deterministic": cs_on == cs_again,
                    "world_rule": crate::simulation::heat::cold_air_shed_world(),
                    "mode": crate::simulation::heat::cold_air_shed_mode(),
                    "not_slower": cs_on.zip(cs_off).is_some_and(|(a, b)| a <= b),
                    "line": format!("[ice-melt] cold_air_shed 1m@25C off {:?} on {:?}", cs_off, cs_on)});
                // Trapped control: ice at the bottom of a stone well has no open spill path.
                let (cw_off, cw_off_faces) = crate::simulation::probe_cold_air_shed_ice_melt_well(false);
                let (cw_on, cw_on_faces) = crate::simulation::probe_cold_air_shed_ice_melt_well(true);
                out["ice_melt_cold_air_shed"]["well"] = json!({"off_melt_ticks": cw_off, "on_melt_ticks": cw_on,
                    "off_faces": cw_off_faces, "on_faces": cw_on_faces, "on_matches_off": cw_on == cw_off});
                // Block-light melt A/B (`--thermal-block-light-melt`): ice in -1 C air, light 14 vs 10.
                let bl = crate::simulation::probe_block_light_melt();
                out["ice_melt_block_light"] = json!({"enabled": bl.enabled,
                    "off_melt_ticks": bl.off_melt_ticks, "lit_melt_ticks": bl.lit_melt_ticks, "dark_melt_ticks": bl.dark_melt_ticks,
                    "lit_warmed_cells": bl.lit_warmed_cells, "dark_warmed_cells": bl.dark_warmed_cells, "lit_melted": bl.lit_melted,
                    "deterministic": bl.lit_melt_ticks == bl.lit_again_melt_ticks,
                    "lit_melts": bl.lit_melt_ticks.is_some(), "off_melts": bl.off_melt_ticks.is_some(),
                    "face_lit_melt_ticks": bl.face_lit_melt_ticks, "face_lit_melts": bl.face_lit_melt_ticks.is_some(),
                    "torch_off_enrolled": bl.torch_off_enrolled, "torch_on_enrolled": bl.torch_on_enrolled,
                    "torch_off_melt_ticks": bl.torch_off_melt_ticks, "torch_on_melt_ticks": bl.torch_on_melt_ticks,
                    "torch_on_melts": bl.torch_on_melt_ticks.is_some()});
                // Warm-substrate melt A/B (`warm_substrate_ice_melt`): 3x3 sheltered ice on 25 C stone.
                let ws0 = crate::simulation::heat::substrate_warmed_steps();
                let ws_off = crate::simulation::probe_warm_substrate_melt(false);
                let ws1 = crate::simulation::heat::substrate_warmed_steps();
                let ws_on = crate::simulation::probe_warm_substrate_melt(true);
                let ws2 = crate::simulation::heat::substrate_warmed_steps();
                let ws_again = crate::simulation::probe_warm_substrate_melt(true);
                // Same box with dirt ground: conductivity scaling against stone.
                let ws_dirt = crate::simulation::probe_warm_substrate_melt_on(true, crate::world::BlockId::Dirt);
                let ws_dirt_off = crate::simulation::probe_warm_substrate_melt_on(false, crate::world::BlockId::Dirt);
                out["ice_melt_warm_substrate_dirt"] = json!({"on_melt_ticks": ws_dirt.0, "on_ice_left": ws_dirt.1,
                    "off_melt_ticks": ws_dirt_off.0, "off_ice_left": ws_dirt_off.1,
                    "stone_on_melt_ticks": ws_on.0,
                    "line": format!("[ice-melt] warm substrate 3x3 on 25C dirt off {:?} on {:?}", ws_dirt_off, ws_dirt)});
                // Frozen control: -2 C stone with the switch on must add no gain.
                let wf0 = crate::simulation::heat::substrate_warmed_steps();
                let ws_frozen = crate::simulation::probe_warm_substrate_melt_at(true, crate::world::BlockId::Stone, -2.0);
                let wf1 = crate::simulation::heat::substrate_warmed_steps();
                out["ice_melt_warm_substrate_frozen"] = json!({"on_melt_ticks": ws_frozen.0, "on_ice_left": ws_frozen.1,
                    "on_warmed_steps": wf1.saturating_sub(wf0), "no_gain": wf1 == wf0 && ws_frozen.1 == 9,
                    "line": format!("[ice-melt] warm substrate 3x3 on -2C stone on {:?}", ws_frozen)});
                out["ice_melt_warm_substrate"] = json!({"enabled": crate::simulation::heat::warm_substrate_enabled(),
                    "off_melt_ticks": ws_off.0, "off_ice_left": ws_off.1, "off_warmed_steps": ws1.saturating_sub(ws0),
                    "on_melt_ticks": ws_on.0, "on_ice_left": ws_on.1, "on_warmed_steps": ws2.saturating_sub(ws1),
                    "deterministic": ws_on == ws_again,
                    "line": format!("[ice-melt] warm substrate 3x3 on 25C stone off {:?} on {:?}", ws_off, ws_on)});
                crate::simulation::heat::set_weather_air_film(prev_wfilm);
                crate::simulation::heat::set_convective_air_film(prev_cfilm);
                crate::simulation::heat::set_warm_air_melt(prev_warm);
                out["ice_melt_weather_air_film"] = json!({"enabled": prev_wfilm,
                    "off_melt_ticks": wf_off.0, "still_melt_ticks": wf_still.0, "on_melt_ticks": wf_on.0, "on_again_melt_ticks": wf_again.0,
                    "off_melted": wf_off.1, "on_melted": wf_on.1,
                    "off_boosted_faces": wf_off.2, "still_boosted_faces": wf_still.2, "on_boosted_faces": wf_on.2,
                    "deterministic": wf_on == wf_again,
                    "off_still_film_melts": melts_off_still, "on_film_melts": melts_on,
                    "wind_only_melt_ticks": wf_wind.0, "rain_only_melt_ticks": wf_rain.0,
                    "wind_only_melted": wf_wind.1, "rain_only_melted": wf_rain.1,
                    "wind_only_boosted_faces": wf_wind.2, "rain_only_boosted_faces": wf_rain.2,
                    "roofed_still_melt_ticks": rf_still.0, "roofed_rain_only_melt_ticks": rf_rain.0,
                    "roofed_rain_only_boosted_faces": rf_rain.2, "roofed_rain_matches_still": rf_still == rf_rain,
                    "cave_melt_ticks": cv.melt_ticks, "cave_melted": cv.melted_into_water,
                    "cave_boosted_faces": cv_faces, "cave_sheltered_steps": cv_sheltered,
                    "cave_matches_still": cv.melt_ticks == wf_still.0 && cv_faces == 0,
                    "flat_open_to_weather": crate::simulation::climate::Climate::flat(25.0).open_to_weather(glam::IVec3::ZERO),
                    "multiplier_wind_only": crate::simulation::heat::weather_film_multiplier_on(ice_h, 25.0, 1.0, 0.0),
                    "multiplier_rain_only": crate::simulation::heat::weather_film_multiplier_on(ice_h, 25.0, 0.0, 1.0),
                    "multiplier_full": crate::simulation::heat::weather_film_multiplier_on(ice_h, 25.0, 1.0, 1.0),
                    "multiplier_cold_air": crate::simulation::heat::weather_film_multiplier_on(ice_h, -5.0, 1.0, 1.0),
                    "line": format!("[ice-melt] weather_air_film 1m@25C off {:?} still {:?} wind+rain {:?}", wf_off.0, wf_still.0, wf_on.0)});
                out["ice_melt_warm_air"] = json!({"enabled": prev_warm,
                    "boost_25c": crate::simulation::heat::warm_air_film_boost(25.0, 0.0),
                    "boost_5c": crate::simulation::heat::warm_air_film_boost(5.0, 0.0),
                    "boost_max": crate::simulation::heat::warm_air_film_boost(1.0e6, 0.0),
                    "off_all_melted": w_off.0, "on_all_melted": w_on.0,
                    "off_last_melt_tick": w_off.1, "on_last_melt_tick": w_on.1,
                    "on_not_slower": tick_of(w_on) <= tick_of(w_off)});
                // Solar thaw A/B on the same cube at 25 C, noon.
                let prev_solar = crate::simulation::heat::solar_thaw_enabled();
                let solar_run = |on: bool| {
                    crate::simulation::heat::set_solar_thaw(on);
                    let e = crate::simulation::probe_edited_ice_melt(2, 4_000, true);
                    (e.melted == e.cells, e.last_melt_tick, e.ticks_run, e.melted)
                };
                let faces0 = crate::simulation::heat::solar_faces();
                let s_off = solar_run(false);
                let faces1 = crate::simulation::heat::solar_faces();
                let s_on = solar_run(true);
                let faces2 = crate::simulation::heat::solar_faces();
                let s_again = solar_run(true);
                let faces3 = crate::simulation::heat::solar_faces();
                // Same cube with the switch on at midnight: no sun, so no solar faces.
                let night = crate::simulation::probe_edited_ice_melt_at(2, 4_000, true, 0.0);
                let faces4 = crate::simulation::heat::solar_faces();
                crate::simulation::heat::set_solar_thaw(prev_solar);
                let f_night = faces4.wrapping_sub(faces3);
                let (f_off, f_on, f_again) = (faces1.wrapping_sub(faces0), faces2.wrapping_sub(faces1), faces3.wrapping_sub(faces2));
                let solar_tick = |r: (bool, Option<u64>, u64, u32)| tick_of((r.0, r.1, r.2));
                let ice = crate::simulation::heat::of(engine_content::BlockId::Ice);
                out["ice_melt_solar"] = json!({"enabled": prev_solar,
                    "off_melted": s_off.3, "on_melted": s_on.3,
                    "off_all_melted": s_off.0, "on_all_melted": s_on.0,
                    "off_last_melt_tick": s_off.1, "on_last_melt_tick": s_on.1,
                    "on_not_slower": solar_tick(s_on) <= solar_tick(s_off),
                    "on_again_last_melt_tick": s_again.1, "on_again_melted": s_again.3,
                    "deterministic": s_on == s_again && f_on == f_again,
                    "off_faces": f_off, "on_faces": f_on, "on_again_faces": f_again,
                    "night_faces": f_night, "night_melted": night.melted,
                    "night_last_melt_tick": night.last_melt_tick,
                    "night_matches_off": f_night == 0 && (night.melted == s_off.3)
                        && night.last_melt_tick == s_off.1,
                    "line": format!("[ice-melt] solar 2x2x2@25C off {:?}/{} on {:?}/{} faces {f_on}",
                        s_off.1, s_off.3, s_on.1, s_on.3),
                    "gain_off_switch": crate::simulation::heat::solar_film_gain(ice, 25.0, true)});
                // One sunlit 1 m ice cell at 25 C, noon: melt tick off, on, on again.
                let single_solar = |on: bool| {
                    crate::simulation::heat::set_solar_thaw(on);
                    let f0 = crate::simulation::heat::solar_faces();
                    let m0 = crate::simulation::heat::solar_melts();
                    let e = crate::simulation::probe_edited_ice_melt_at(1, 4_000, true, 0.5);
                    (e.last_melt_tick, e.melted, crate::simulation::heat::solar_faces().wrapping_sub(f0),
                        crate::simulation::heat::solar_melts().wrapping_sub(m0))
                };
                let (ss_off, ss_on, ss_again) = (single_solar(false), single_solar(true), single_solar(true));
                // Same cell, switch on, full overcast: gain x0.25, so between off and clear.
                crate::simulation::heat::set_solar_thaw(true);
                let oc = crate::simulation::probe_edited_ice_melt_cloud(1, 4_000, 1.0);
                let oc_again = crate::simulation::probe_edited_ice_melt_cloud(1, 4_000, 1.0);
                // Same cell, switch on, clear early morning (hour 0.3): low sun thins the gain.
                let mf0 = crate::simulation::heat::solar_faces();
                let morning = crate::simulation::probe_edited_ice_melt_at(1, 4_000, true, 0.3);
                let mf1 = crate::simulation::heat::solar_faces();
                let morning_again = crate::simulation::probe_edited_ice_melt_at(1, 4_000, true, 0.3);
                let mf2 = crate::simulation::heat::solar_faces();
                // Same cell, switch on, clear noon at full northern latitude:
                // midsummer (day 7, x1) and midwinter (day 17, x0.5).
                let summer = crate::simulation::probe_edited_ice_melt_season(1, 4_000, 7);
                let winter = crate::simulation::probe_edited_ice_melt_season(1, 4_000, 17);
                let winter_again = crate::simulation::probe_edited_ice_melt_season(1, 4_000, 17);
                // Direct solar shortwave (solar thaw off): one 1 m ice cell at
                // 25 C noon, switch off, clear, overcast (cloud 1), clear again.
                crate::simulation::heat::set_solar_thaw(false);
                let prev_sw = crate::simulation::sandbox::ice_solar_shortwave_melt();
                crate::simulation::sandbox::set_ice_solar_shortwave_melt(false);
                let sw_off = crate::simulation::probe_edited_ice_melt_cloud(1, 4_000, 0.0);
                crate::simulation::sandbox::set_ice_solar_shortwave_melt(true);
                let sw_c0 = crate::simulation::heat::solar_shortwave_counters();
                let sw_clear = crate::simulation::probe_edited_ice_melt_cloud(1, 4_000, 0.0);
                let sw_c1 = crate::simulation::heat::solar_shortwave_counters();
                let sw_overcast = crate::simulation::probe_edited_ice_melt_cloud(1, 4_000, 1.0);
                let sw_again = crate::simulation::probe_edited_ice_melt_cloud(1, 4_000, 0.0);
                crate::simulation::sandbox::set_ice_solar_shortwave_melt(prev_sw);
                crate::simulation::heat::set_solar_thaw(prev_solar);
                let sw_tick = |t: Option<u64>| t.unwrap_or(u64::MAX);
                out["ice_solar_shortwave"] = json!({
                    "off_melt_tick": sw_off.last_melt_tick, "off_melted": sw_off.melted,
                    "clear_melt_tick": sw_clear.last_melt_tick, "clear_melted": sw_clear.melted,
                    "overcast_melt_tick": sw_overcast.last_melt_tick, "overcast_melted": sw_overcast.melted,
                    "clear_warmed_steps": sw_c1.0.wrapping_sub(sw_c0.0),
                    "clear_sun_melts": sw_c1.1.wrapping_sub(sw_c0.1),
                    "clear_faster_than_off": sw_tick(sw_clear.last_melt_tick) < sw_tick(sw_off.last_melt_tick),
                    "overcast_between": sw_tick(sw_clear.last_melt_tick) <= sw_tick(sw_overcast.last_melt_tick)
                        && sw_tick(sw_overcast.last_melt_tick) <= sw_tick(sw_off.last_melt_tick),
                    "deterministic": sw_clear.last_melt_tick == sw_again.last_melt_tick,
                    "gain_clear_k": crate::simulation::heat::solar_shortwave_ice_gain(15, 0.0, 25.0, 0.0),
                    "gain_overcast_k": crate::simulation::heat::solar_shortwave_ice_gain(15, 1.0, 25.0, 0.0)});
                // Longwave sky (no sun): one shaded 1 m ice cell at 25 C,
                // midnight, switch off, on, on again.
                let prev_lw = crate::simulation::heat::longwave_sky_melt_enabled();
                crate::simulation::heat::set_longwave_sky_melt(false);
                let lw_off = crate::simulation::probe_edited_ice_melt_at(1, 8_000, true, 0.0);
                crate::simulation::heat::set_longwave_sky_melt(true);
                let lw_c0 = crate::simulation::heat::longwave_sky_counters();
                let lw_on = crate::simulation::probe_edited_ice_melt_at(1, 8_000, true, 0.0);
                let lw_c1 = crate::simulation::heat::longwave_sky_counters();
                let lw_again = crate::simulation::probe_edited_ice_melt_at(1, 8_000, true, 0.0);
                // Sky gate control: same cube in a closed stone room, switch on.
                let lw_i0 = crate::simulation::heat::longwave_sky_counters();
                let lw_indoor = crate::simulation::probe_edited_ice_melt_indoor(1, 8_000);
                let lw_i1 = crate::simulation::heat::longwave_sky_counters();
                // Melted-count check: shaded 2x2x2 cube at 25 C midnight, on then off.
                let lw_cube_on = crate::simulation::probe_edited_ice_melt_at(2, 8_000, true, 0.0);
                crate::simulation::heat::set_longwave_sky_melt(false);
                let lw_cube_off = crate::simulation::probe_edited_ice_melt_at(2, 8_000, true, 0.0);
                crate::simulation::heat::set_longwave_sky_melt(prev_lw);
                let lw_ice = crate::simulation::heat::of(engine_content::BlockId::Ice);
                out["ice_longwave_sky"] = json!({"enabled": prev_lw,
                    "off_melt_tick": lw_off.last_melt_tick, "off_melted": lw_off.melted,
                    "on_melt_tick": lw_on.last_melt_tick, "on_melted": lw_on.melted,
                    "on_warmed_steps": lw_c1.0.wrapping_sub(lw_c0.0),
                    "on_sky_melts": lw_c1.1.wrapping_sub(lw_c0.1),
                    "on_not_slower": sw_tick(lw_on.last_melt_tick) <= sw_tick(lw_off.last_melt_tick),
                    "deterministic": lw_on.last_melt_tick == lw_again.last_melt_tick && lw_on.melted == lw_again.melted,
                    "indoor_melt_tick": lw_indoor.last_melt_tick, "indoor_melted": lw_indoor.melted,
                    "indoor_warmed_steps": lw_i1.0.wrapping_sub(lw_i0.0),
                    "indoor_sky_gated": lw_i1.0 == lw_i0.0,
                    "cube_cells": lw_cube_on.cells,
                    "cube_off_melted": lw_cube_off.melted, "cube_on_melted": lw_cube_on.melted,
                    "cube_off_melt_tick": lw_cube_off.last_melt_tick,
                    "cube_on_melt_tick": lw_cube_on.last_melt_tick,
                    "cube_on_not_fewer": lw_cube_on.melted >= lw_cube_off.melted,
                    "gain_k_at_0c": crate::simulation::heat::longwave_sky_gain(lw_ice, 0.0, 25.0),
                    "gain_k_at_ambient": crate::simulation::heat::longwave_sky_gain(lw_ice, 25.0, 25.0)});
                // Ambient radiation (no sun, no sky needed): same shaded cell,
                // switch off, on, on again.
                let prev_ar = crate::simulation::heat::ambient_radiation_enabled();
                crate::simulation::heat::set_ambient_radiation(false);
                let ar_off = crate::simulation::probe_edited_ice_melt_at(1, 8_000, true, 0.0);
                crate::simulation::heat::set_ambient_radiation(true);
                let ar_c0 = crate::simulation::heat::ambient_radiation_counters();
                let ar_on = crate::simulation::probe_edited_ice_melt_at(1, 8_000, true, 0.0);
                let ar_c1 = crate::simulation::heat::ambient_radiation_counters();
                let ar_again = crate::simulation::probe_edited_ice_melt_at(1, 8_000, true, 0.0);
                // Indoor: the same cell inside a closed stone room (no open sky).
                let ar_in_c0 = crate::simulation::heat::ambient_radiation_counters();
                let ar_in_on = crate::simulation::probe_edited_ice_melt_indoor(1, 8_000);
                let ar_in_c1 = crate::simulation::heat::ambient_radiation_counters();
                let ar_in_again = crate::simulation::probe_edited_ice_melt_indoor(1, 8_000);
                crate::simulation::heat::set_ambient_radiation(false);
                let ar_in_off = crate::simulation::probe_edited_ice_melt_indoor(1, 8_000);
                crate::simulation::heat::set_ambient_radiation(prev_ar);
                out["ice_ambient_radiation"] = json!({"enabled": prev_ar,
                    "off_melt_tick": ar_off.last_melt_tick, "off_melted": ar_off.melted,
                    "on_melt_tick": ar_on.last_melt_tick, "on_melted": ar_on.melted,
                    "on_warmed_steps": ar_c1.0.wrapping_sub(ar_c0.0),
                    "on_radiative_melts": ar_c1.1.wrapping_sub(ar_c0.1),
                    "on_heat_milli_k": ar_c1.2.wrapping_sub(ar_c0.2),
                    "on_not_slower": sw_tick(ar_on.last_melt_tick) <= sw_tick(ar_off.last_melt_tick),
                    "deterministic": ar_on.last_melt_tick == ar_again.last_melt_tick && ar_on.melted == ar_again.melted,
                    "gain_k_at_0c_six_faces": crate::simulation::heat::ambient_radiation_gain(lw_ice, 0.0, 25.0, 6),
                    "gain_k_at_ambient": crate::simulation::heat::ambient_radiation_gain(lw_ice, 25.0, 25.0, 6),
                    "indoor_off_melt_tick": ar_in_off.last_melt_tick, "indoor_off_melted": ar_in_off.melted,
                    "indoor_on_melt_tick": ar_in_on.last_melt_tick, "indoor_on_melted": ar_in_on.melted,
                    "indoor_warmed_steps": ar_in_c1.0.wrapping_sub(ar_in_c0.0),
                    "indoor_heat_milli_k": ar_in_c1.2.wrapping_sub(ar_in_c0.2),
                    "indoor_not_slower": sw_tick(ar_in_on.last_melt_tick) <= sw_tick(ar_in_off.last_melt_tick),
                    "indoor_deterministic": ar_in_on.last_melt_tick == ar_in_again.last_melt_tick && ar_in_on.melted == ar_in_again.melted});
                let tick_or_max = |t: Option<u64>| t.unwrap_or(u64::MAX);
                out["ice_melt_solar_morning"] = json!({
                    "morning_melt_tick": morning.last_melt_tick, "morning_melted": morning.melted,
                    "morning_faces": mf1.wrapping_sub(mf0),
                    "deterministic": morning.last_melt_tick == morning_again.last_melt_tick
                        && morning.melted == morning_again.melted
                        && mf1.wrapping_sub(mf0) == mf2.wrapping_sub(mf1),
                    "not_faster_than_noon": tick_or_max(morning.last_melt_tick) >= tick_or_max(ss_on.0),
                    "not_slower_than_off": tick_or_max(morning.last_melt_tick) <= tick_or_max(ss_off.0),
                    "line": format!("[ice-melt] solar 1m@25C morning {:?} noon {:?} off {:?}",
                        morning.last_melt_tick, ss_on.0, ss_off.0)});
                out["ice_melt_solar_season"] = json!({
                    "summer_melt_tick": summer.last_melt_tick, "winter_melt_tick": winter.last_melt_tick,
                    "summer_melted": summer.melted, "winter_melted": winter.melted,
                    "deterministic": winter.last_melt_tick == winter_again.last_melt_tick && winter.melted == winter_again.melted,
                    "summer_matches_noon": summer.last_melt_tick == ss_on.0,
                    "winter_not_faster_than_summer": tick_or_max(winter.last_melt_tick) >= tick_or_max(summer.last_melt_tick),
                    "winter_not_slower_than_off": tick_or_max(winter.last_melt_tick) <= tick_or_max(ss_off.0),
                    "line": format!("[ice-melt] solar 1m@25C noon summer {:?} winter {:?} off {:?}",
                        summer.last_melt_tick, winter.last_melt_tick, ss_off.0)});
                out["ice_melt_solar_overcast"] = json!({
                    "overcast_melt_tick": oc.last_melt_tick, "overcast_melted": oc.melted,
                    "deterministic": oc.last_melt_tick == oc_again.last_melt_tick && oc.melted == oc_again.melted,
                    "not_faster_than_clear": tick_or_max(oc.last_melt_tick) >= tick_or_max(ss_on.0),
                    "not_slower_than_off": tick_or_max(oc.last_melt_tick) <= tick_or_max(ss_off.0),
                    "line": format!("[ice-melt] solar 1m@25C noon overcast {:?} clear {:?} off {:?}",
                        oc.last_melt_tick, ss_on.0, ss_off.0)});
                out["ice_melt_solar_single"] = json!({
                    "off_melt_tick": ss_off.0, "on_melt_tick": ss_on.0, "on_again_melt_tick": ss_again.0,
                    "off_melted": ss_off.1, "on_melted": ss_on.1, "on_faces": ss_on.2, "off_faces": ss_off.2,
                    "off_solar_melted": ss_off.3, "on_solar_melted": ss_on.3, "on_again_solar_melted": ss_again.3,
                    "deterministic": ss_on == ss_again,
                    "on_not_slower": ss_on.0.map_or(u64::MAX, |t| t) <= ss_off.0.map_or(u64::MAX, |t| t),
                    "line": format!("[ice-melt] solar 1m@25C noon off {:?} on {:?} faces {}", ss_off.0, ss_on.0, ss_on.2)});
                // Ambient surface melt A/B: one 1 m ice cell at 25 C, off, on, on again.
                let prev_amb = crate::simulation::heat::ambient_melt_enabled();
                let amb_run = |on: bool| {
                    crate::simulation::heat::set_ambient_melt(on);
                    let (t0, m0) = crate::simulation::heat::ambient_melt_counters();
                    let e = crate::simulation::probe_edited_ice_melt(1, 4_000, true);
                    let (t1, m1) = crate::simulation::heat::ambient_melt_counters();
                    (e.last_melt_tick, e.melted, t1.wrapping_sub(t0), m1.wrapping_sub(m0))
                };
                let (am_off, am_on, am_again) = (amb_run(false), amb_run(true), amb_run(true));
                crate::simulation::heat::set_ambient_melt(prev_amb);
                out["ice_melt_ambient_single"] = json!({"enabled": prev_amb,
                    "off_melt_tick": am_off.0, "on_melt_tick": am_on.0, "on_again_melt_tick": am_again.0,
                    "off_melted": am_off.1, "on_melted": am_on.1,
                    "off_gain_ticks": am_off.2, "on_gain_ticks": am_on.2,
                    "off_ambient_melted": am_off.3, "on_ambient_melted": am_on.3,
                    "deterministic": am_on == am_again,
                    "gain_25c_at_0c": crate::simulation::heat::ambient_surface_gain(Some(0.0), 25.0, 0.0),
                    "line": format!("[ice-melt] ambient 1m@25C off {:?} on {:?} gain_ticks {}", am_off.0, am_on.0, am_on.2)});
                // Ambient boundary A/B: unrecorded air neighbours held at the climate ambient.
                let prev_bnd = crate::simulation::heat::ambient_boundary_enabled();
                let bnd_run = |on: bool| {
                    crate::simulation::heat::set_ambient_boundary(on);
                    let f0 = crate::simulation::heat::ambient_boundary_faces();
                    let e = crate::simulation::probe_edited_ice_melt(1, 4_000, true);
                    (e.last_melt_tick, e.melted, crate::simulation::heat::ambient_boundary_faces().wrapping_sub(f0))
                };
                let (bd_off, bd_on, bd_again) = (bnd_run(false), bnd_run(true), bnd_run(true));
                // Late switch: off for 400 scratch ticks (air chills), then on; reclaims count.
                let late_run = || {
                    crate::simulation::heat::set_ambient_boundary(false);
                    crate::simulation::heat::set_ambient_boundary_probe_on_tick(Some(400));
                    let r0 = crate::simulation::heat::ambient_boundary_reclaim_count();
                    let e = crate::simulation::probe_edited_ice_melt(1, 4_000, true);
                    crate::simulation::heat::set_ambient_boundary_probe_on_tick(None);
                    (e.last_melt_tick, e.melted, crate::simulation::heat::ambient_boundary_reclaim_count().wrapping_sub(r0))
                };
                let (late, late_again) = (late_run(), late_run());
                // Saved world system path: session switch off, scratch world rule on.
                crate::simulation::heat::set_ambient_boundary(false);
                crate::simulation::heat::set_ambient_boundary_probe_rule(true);
                let rf0 = crate::simulation::heat::ambient_boundary_faces();
                let rule_e = crate::simulation::probe_edited_ice_melt(1, 4_000, true);
                let rule_run = (rule_e.last_melt_tick, rule_e.melted,
                    crate::simulation::heat::ambient_boundary_faces().wrapping_sub(rf0));
                crate::simulation::heat::set_ambient_boundary_probe_rule(false);
                out["ice_melt_ambient_boundary_rule"] = json!({"melt_tick": rule_run.0, "melted": rule_run.1,
                    "faces": rule_run.2, "matches_session": rule_run == bd_on,
                    "line": format!("[ice-melt] boundary rule {:?} session {:?}", rule_run.0, bd_on.0)});
                crate::simulation::heat::set_ambient_boundary(prev_bnd);
                out["ice_melt_ambient_boundary_late"] = json!({"switch_tick": 400,
                    "melt_tick": late.0, "melted": late.1, "reclaimed": late.2, "deterministic": late == late_again,
                    "not_slower_than_off": late.0.map_or(u64::MAX, |t| t) <= bd_off.0.map_or(u64::MAX, |t| t),
                    "line": format!("[ice-melt] boundary late@400 {:?} reclaimed {}", late.0, late.2)});
                out["ice_melt_ambient_boundary"] = json!({"enabled": prev_bnd,
                    "off_melt_tick": bd_off.0, "on_melt_tick": bd_on.0, "off_melted": bd_off.1, "on_melted": bd_on.1,
                    "off_faces": bd_off.2, "on_faces": bd_on.2, "deterministic": bd_on == bd_again,
                    "on_not_slower": bd_on.0.map_or(u64::MAX, |t| t) <= bd_off.0.map_or(u64::MAX, |t| t),
                    "line": format!("[ice-melt] boundary 1m@25C off {:?} on {:?} faces {}", bd_off.0, bd_on.0, bd_on.2)});
                // Air relax A/B: recorded air on melting ice relaxes toward the ambient.
                let prev_relax = crate::simulation::heat::air_relax_enabled();
                let relax_run = |on: bool| {
                    crate::simulation::heat::set_air_relax(on);
                    let f0 = crate::simulation::heat::air_relax_faces();
                    let s0 = crate::simulation::heat::air_relax_still_faces();
                    let e = crate::simulation::probe_edited_ice_melt(1, 4_000, true);
                    (e.last_melt_tick, e.melted, crate::simulation::heat::air_relax_faces().wrapping_sub(f0),
                        crate::simulation::heat::air_relax_still_faces().wrapping_sub(s0))
                };
                let (ar_off, ar_on, ar_again) = (relax_run(false), relax_run(true), relax_run(true));
                crate::simulation::heat::set_air_relax(prev_relax);
                out["ice_melt_air_relax"] = json!({"enabled": prev_relax,
                    "off_melt_ticks": ar_off.0, "on_melt_ticks": ar_on.0, "off_melted": ar_off.1, "on_melted": ar_on.1,
                    "off_faces": ar_off.2, "on_faces": ar_on.2, "deterministic": ar_on == ar_again,
                    "off_still_faces": ar_off.3, "on_still_faces": ar_on.3,
                    "relax": crate::simulation::heat::AIR_AMBIENT_RELAX,
                    "on_not_slower": ar_on.0.map_or(u64::MAX, |t| t) <= ar_off.0.map_or(u64::MAX, |t| t),
                    "line": format!("[ice-melt] air relax 1m@25C off {:?} on {:?} faces {}", ar_off.0, ar_on.0, ar_on.2)});
                // Same switch on an edited 2x2x2 cube (every cell borders air).
                let amb_cube = |on: bool| {
                    crate::simulation::heat::set_ambient_melt(on);
                    let (t0, m0) = crate::simulation::heat::ambient_melt_counters();
                    let e = crate::simulation::probe_edited_ice_melt(2, 4_000, true);
                    let (t1, m1) = crate::simulation::heat::ambient_melt_counters();
                    (e.first_melt_tick, e.last_melt_tick, e.melted, e.cells, t1.wrapping_sub(t0), m1.wrapping_sub(m0))
                };
                let (ac_off, ac_on, ac_again) = (amb_cube(false), amb_cube(true), amb_cube(true));
                crate::simulation::heat::set_ambient_melt(prev_amb);
                let ac_tick = |t: Option<u64>| t.map_or(u64::MAX, |t| t);
                out["ice_melt_ambient_cube"] = json!({"enabled": prev_amb, "cells": ac_on.3, "max_ticks": 4_000,
                    "off_first_melt_tick": ac_off.0, "off_last_melt_tick": ac_off.1, "off_melted": ac_off.2,
                    "on_first_melt_tick": ac_on.0, "on_last_melt_tick": ac_on.1, "on_melted": ac_on.2,
                    "on_all_melted": ac_on.2 == ac_on.3, "off_gain_ticks": ac_off.4, "on_gain_ticks": ac_on.4,
                    "off_ambient_melted": ac_off.5, "on_ambient_melted": ac_on.5,
                    "on_not_slower": ac_on.2 >= ac_off.2 && ac_tick(ac_on.1) <= ac_tick(ac_off.1),
                    "deterministic": ac_on == ac_again,
                    "line": format!("[ice-melt] ambient 2x2x2@25C off {:?}/{} on {:?}..{:?}/{} gain_ticks {}",
                        ac_off.1, ac_off.2, ac_on.0, ac_on.1, ac_on.2, ac_on.4)});
                // Melt-front enrolment A/B: 3x3x3 cube at 25 C, scan-only enrolment, on twice.
                let prev_front = crate::simulation::melt_front_enrol();
                let front_sized = |on: bool, size: i32| {
                    crate::simulation::set_melt_front_enrol(on);
                    let before = crate::simulation::warm_ice_counters().3;
                    let e = crate::simulation::probe_edited_ice_melt(size, 4_000, false);
                    let fronted = crate::simulation::warm_ice_counters().3.wrapping_sub(before);
                    (e.melted == e.cells, e.last_melt_tick, e.ticks_run, e.melted, fronted)
                };
                let front_run = |on: bool| front_sized(on, 3);
                let (fr_off, fr_on, fr_again) = (front_run(false), front_run(true), front_run(true));
                // 4x4x4 cube: eight interior cells no surface sample can reach first.
                let (fb_off, fb_on, fb_again) = (front_sized(false, 4), front_sized(true, 4), front_sized(true, 4));
                // Row acceptance cube: 8 cells (2x2x2) at 25 C, scan-only, off/on/on.
                let (f2_off, f2_on, f2_again) = (front_sized(false, 2), front_sized(true, 2), front_sized(true, 2));
                // Same 4x4x4 front-on run under a tight per-tick thermal quota (4 cells).
                let prev_quota = crate::simulation::thermal_cell_quota();
                crate::simulation::set_thermal_cell_quota(4);
                let fq_before = crate::simulation::warm_ice_counters().3;
                let fq = crate::simulation::probe_edited_ice_melt(4, 8_000, false);
                let fq_front = crate::simulation::warm_ice_counters().3.wrapping_sub(fq_before);
                crate::simulation::set_thermal_cell_quota(prev_quota);
                crate::simulation::set_melt_front_enrol(prev_front);
                out["ice_melt_front_quota"] = json!({"quota": 4, "cells": fq.cells, "melted": fq.melted,
                    "all_melted": fq.melted == fq.cells, "last_melt_tick": fq.last_melt_tick,
                    "front_enrolled": fq_front, "used_max": fq.quota_used_max,
                    "deferred_max": fq.quota_deferred_max, "cap_held": fq.quota_used_max <= 4,
                    "unlimited_last_melt_tick": fb_on.1,
                    "line": format!("[ice-melt] front 4x4x4@25C quota 4: {:?}/{} used_max {} deferred_max {} enrolled {fq_front}",
                        fq.last_melt_tick, fq.melted, fq.quota_used_max, fq.quota_deferred_max)});
                // Ambient ice sweep A/B: unedited 2x2x2 cube at 25 C, no scan, no edit enrol.
                let sweep_run = |on: bool| {
                    let before = crate::simulation::freeze_stats().sweep_enrolled;
                    let e = crate::simulation::probe_ambient_ice_sweep(2, 4_000, on);
                    let n = crate::simulation::freeze_stats().sweep_enrolled.wrapping_sub(before);
                    (e.first_melt_tick, e.last_melt_tick, e.melted, e.cells, n)
                };
                let (sw_off, sw_on, sw_again) = (sweep_run(false), sweep_run(true), sweep_run(true));
                out["ice_ambient_sweep"] = json!({"enabled": crate::simulation::ambient_ice_sweep(),
                    "cells": sw_on.3, "max_ticks": 4_000,
                    "off_first_melt_tick": sw_off.0, "off_last_melt_tick": sw_off.1, "off_melted": sw_off.2,
                    "on_first_melt_tick": sw_on.0, "on_last_melt_tick": sw_on.1, "on_melted": sw_on.2,
                    "on_all_melted": sw_on.2 == sw_on.3, "on_sweep_enrolled": sw_on.4, "off_sweep_enrolled": sw_off.4,
                    "deterministic": sw_on == sw_again,
                    "line": format!("[ice-melt] sweep 2x2x2@25C off {:?}/{} on {:?}..{:?}/{} enrolled {}",
                        sw_off.1, sw_off.2, sw_on.0, sw_on.1, sw_on.2, sw_on.4)});
                // Same cube with the sweep over the game's 96-cell box (sparse hits).
                let gb_before = crate::simulation::freeze_stats().sweep_enrolled;
                let gb = crate::simulation::probe_ambient_ice_sweep_game_box(2, 8_000);
                let gb_n = crate::simulation::freeze_stats().sweep_enrolled.wrapping_sub(gb_before);
                out["ice_ambient_sweep_game_box"] = json!({"radius": 48, "cells": gb.cells, "max_ticks": 8_000,
                    "first_melt_tick": gb.first_melt_tick, "last_melt_tick": gb.last_melt_tick,
                    "melted": gb.melted, "all_melted": gb.melted == gb.cells, "sweep_enrolled": gb_n,
                    "line": format!("[ice-melt] sweep 96-box 2x2x2@25C {:?}..{:?}/{} enrolled {gb_n}",
                        gb.first_melt_tick, gb.last_melt_tick, gb.melted)});
                // Rule ice_thaw turns on the sweep, edit enrol and melt front together.
                let c = crate::simulation::warm_ice_counters();
                out["ice_thaw_rule"] = json!({"enabled": world.as_ref().is_some_and(|w| w.rules.systems.enabled("ice_thaw")),
                    "off_melted": sw_off.2, "on_melted": gb.melted, "on_last_melt_tick": gb.last_melt_tick,
                    "deterministic": sw_on == sw_again,
                    "warm_ice_scanned": c.0, "warm_ice_enrolled": c.1, "warm_ice_edit_enrolled": c.2, "warm_ice_front_enrolled": c.3});
                let front_tick = |r: (bool, Option<u64>, u64, u32, u64)| tick_of((r.0, r.1, r.2));
                out["ice_melt_front"] = json!({"enabled": prev_front, "cells": 27,
                    "off_melted": fr_off.3, "on_melted": fr_on.3,
                    "off_all_melted": fr_off.0, "on_all_melted": fr_on.0,
                    "off_last_melt_tick": fr_off.1, "on_last_melt_tick": fr_on.1,
                    "off_front_enrolled": fr_off.4, "on_front_enrolled": fr_on.4,
                    "on_not_slower": front_tick(fr_on) <= front_tick(fr_off),
                    "deterministic": fr_on == fr_again,
                    "line": format!("[ice-melt] front 3x3x3@25C off {:?}/{} on {:?}/{} enrolled {}",
                        fr_off.1, fr_off.3, fr_on.1, fr_on.3, fr_on.4)});
                out["ice_melt_front_2"] = json!({"cells": 8,
                    "off_melted": f2_off.3, "on_melted": f2_on.3,
                    "off_all_melted": f2_off.0, "on_all_melted": f2_on.0,
                    "off_last_melt_tick": f2_off.1, "on_last_melt_tick": f2_on.1,
                    "off_ticks_run": f2_off.2, "on_ticks_run": f2_on.2,
                    "off_front_enrolled": f2_off.4, "on_front_enrolled": f2_on.4,
                    "on_not_slower": front_tick(f2_on) <= front_tick(f2_off),
                    "deterministic": f2_on == f2_again,
                    "line": format!("[ice-melt] front 2x2x2@25C off {:?}/{} on {:?}/{} enrolled {}",
                        f2_off.1, f2_off.3, f2_on.1, f2_on.3, f2_on.4)});
                out["ice_melt_front_4"] = json!({"cells": 64, "interior": 8,
                    "off_melted": fb_off.3, "on_melted": fb_on.3,
                    "off_all_melted": fb_off.0, "on_all_melted": fb_on.0,
                    "off_last_melt_tick": fb_off.1, "on_last_melt_tick": fb_on.1,
                    "off_front_enrolled": fb_off.4, "on_front_enrolled": fb_on.4,
                    "on_not_slower": front_tick(fb_on) <= front_tick(fb_off),
                    "deterministic": fb_on == fb_again,
                    "line": format!("[ice-melt] front 4x4x4@25C off {:?}/{} on {:?}/{} enrolled {}",
                        fb_off.1, fb_off.3, fb_on.1, fb_on.3, fb_on.4)});
                // Sub-zero surface freezing A/B: open water at -15 C, twice on for determinism.
                let prev_freeze = crate::simulation::heat::freeze_surface_water_enabled();
                let freeze_run = |on: bool, covered: bool| {
                    crate::simulation::heat::set_freeze_surface_water(on);
                    let f = crate::simulation::probe_cold_water_freeze(covered, 60_000);
                    json!({"enrolled": f.enrolled, "frozen": f.frozen, "freeze_ticks": f.freeze_ticks, "ticks_run": f.ticks_run,
                        "pond_first_step_enrolled": f.pond_first_step_enrolled})
                };
                let before = crate::simulation::freeze_stats();
                let (f_off, f_on, f_again, f_covered) =
                    (freeze_run(false, false), freeze_run(true, false), freeze_run(true, false), freeze_run(true, true));
                // Pond scale: 576 open cells at -15 C, more than one step's cap.
                let pond_run = |on: bool| {
                    crate::simulation::heat::set_freeze_surface_water(on);
                    crate::simulation::probe_cold_water_pond_freeze(60_000)
                };
                let (p_off, p_on, p_again) = (pond_run(false), pond_run(true), pond_run(true));
                let pond_json = |p: &crate::simulation::ColdPondFreezeProbe| json!({
                    "cells": p.cells, "ticks_run": p.ticks_run, "max_enrolled_per_step": p.max_enrolled_per_step,
                    "all_enrolled_tick": p.all_enrolled_tick, "frozen": p.frozen,
                    "first_freeze_tick": p.first_freeze_tick, "last_freeze_tick": p.last_freeze_tick});
                let after = crate::simulation::freeze_stats();
                crate::simulation::heat::set_freeze_surface_water(prev_freeze);
                out["water_freeze_pond"] = json!({"off": pond_json(&p_off), "on": pond_json(&p_on),
                    "deterministic": p_on == p_again, "cap_held": p_on.max_enrolled_per_step <= 256});
                out["water_freeze"] = json!({"enabled": prev_freeze,
                    "off": f_off, "on": f_on, "on_again": f_again, "covered": f_covered,
                    "deterministic": f_on == f_again,
                    "frozen_cells": after.frozen_cells.saturating_sub(before.frozen_cells),
                    "freeze_ticks": after.freeze_ticks.saturating_sub(before.freeze_ticks),
                    "enrolled": after.enrolled.saturating_sub(before.enrolled)});
            }
            if let Some(t) = thermal_stagger {
                out["thermal_stagger"] = json!({
                    "thermal_idle_stagger": t.thermal_idle_stagger,
                    "ticks": t.ticks,
                    "settled_skips": t.settled_skips,
                    "hot_skips": t.hot_skips,
                    "fire_skips": t.fire_skips,
                    "phase_skips": t.phase_skips,
                });
            }
            if let Some((g, c)) = skip_probes {
                let line = |name: &str, ticks: u64, skips: u64, off: u64, on: u64, equal: bool| {
                    format!("{name}: ticks {ticks}, skips {skips}, visited off {off} on {on}, equal {equal}")
                };
                out["granular_slope_probe"] = json!({"ticks": g.ticks, "skips": g.skips,
                    "visited_off": g.visited_off, "visited_on": g.visited_on, "equal": g.equal,
                    "line": line("granular slope skip", g.ticks, g.skips, g.visited_off, g.visited_on, g.equal)});
                out["cool_gas_probe"] = json!({"ticks": c.ticks, "skips": c.skips,
                    "visited_off": c.visited_off, "visited_on": c.visited_on, "equal": c.equal,
                    "line": line("cool gas skip", c.ticks, c.skips, c.visited_off, c.visited_on, c.equal)});
                let t = crate::simulation::probe_thermal_quota();
                out["thermal_quota_probe"] = json!({"quota": t.quota, "cells": t.cells,
                    "used_first": t.used_first, "deferred_first": t.deferred_first,
                    "pending_after_first": t.pending_after_first, "used_second": t.used_second,
                    "deferred_second": t.deferred_second, "equal": t.equal,
                    "near_stepped": t.near_first[0], "outer_stepped": t.near_first[1],
                    "outer_rotated": t.near_first[2], "outer_share_deferred": t.near_first[3],
                    "near_equal": t.near_equal,
                    "timed_ticks": t.timed_ticks, "timer_restored": t.timer_restored});
            }
            // Sleep stamps follow the low-power preset; same sync the fixed step runs.
            if let Some(w) = world {
                w.activity.sync_low_power(crate::simulation::low_power_enabled());
                out["sleep_stamps"] = json!(w.activity.sleep_stamps);
                out["stamp_cap"] = json!(if w.activity.stamp_cap == 0 { world::activity::MAX_SLEPT } else { w.activity.stamp_cap });
                out["cells_slept"] = json!(w.activity.sleep.cells_slept);
            }
            return Ok(out);
        }
        if let Request::SimThreadProbe {} = &request {
            let raw = std::env::var_os("VOXEL_SIM_THREAD").map(|v| v.to_string_lossy().chars().take(16).collect::<String>());
            return Ok(json!({"sim_thread_env": raw, "sim_thread_enabled": raw.as_deref() == Some("1"),
                "frame_steps": crate::simulation::thread::HEADLESS_FRAME_STEPS.load(std::sync::atomic::Ordering::Relaxed),
                "frame_steps_max": 8,
                "frame_steps_min": 1,
                "grouped_budget": crate::simulation::thread::HEADLESS_FRAME_STEPS.load(std::sync::atomic::Ordering::Relaxed) > 1,
                "frame_steps_in_range": (1..=8).contains(&crate::simulation::thread::HEADLESS_FRAME_STEPS.load(std::sync::atomic::Ordering::Relaxed)),
                "per_step_unbounded": crate::simulation::thread::HEADLESS_FRAME_STEPS.load(std::sync::atomic::Ordering::Relaxed) <= 1,
                "group_size": crate::simulation::thread::HEADLESS_FRAME_STEPS.load(std::sync::atomic::Ordering::Relaxed).clamp(1, 8),
                "frame_steps_clamped_matches": crate::simulation::thread::HEADLESS_FRAME_STEPS.load(std::sync::atomic::Ordering::Relaxed).clamp(1, 8) == crate::simulation::thread::HEADLESS_FRAME_STEPS.load(std::sync::atomic::Ordering::Relaxed),
                "grouped_xor_unbounded": (crate::simulation::thread::HEADLESS_FRAME_STEPS.load(std::sync::atomic::Ordering::Relaxed) > 1)
                    != (crate::simulation::thread::HEADLESS_FRAME_STEPS.load(std::sync::atomic::Ordering::Relaxed) <= 1),
                "diverge_trace_compared": crate::headless::LAST_TRACE_COMPARED.load(std::sync::atomic::Ordering::Relaxed),
                "first_diverging_tick": match crate::headless::LAST_FIRST_DIVERGE.load(std::sync::atomic::Ordering::Relaxed) {
                    u64::MAX => serde_json::Value::Null, t => json!(t) },
                "diverging_section": crate::headless::LAST_FIRST_DIVERGE_SECTION.lock().map_or("all", |g| *g),
                "stage_diverge": crate::headless::stage_diverge_probe(),
                "steps": crate::simulation::thread::report()}));
        }
        if let Request::InterestProbe {} = &request {
            return Ok(crate::multiplayer::interest_probe());
        }
        if let Request::DiscoveryDropRoll { site, slot, menace } = &request {
            let s = glam::IVec3::new(site[0], site[1], site[2]);
            let salt = world::adventure::discovery::drop_roll(s, *slot, *menace);
            let hits = (0..100u32).filter(|&i| world::adventure::discovery::drop_roll(s, i, *menace).is_some()).count();
            let repeatable = salt == world::adventure::discovery::drop_roll(s, *slot, *menace);
            return Ok(json!({"dropped": salt.is_some(), "salt": salt, "repeatable": repeatable,
                "menace_clamped": world::adventure::discovery::drop_roll(s, *slot, 200) == world::adventure::discovery::drop_roll(s, *slot, 3),
                "menace3_ge_menace0": (0..100u32).filter(|&i| world::adventure::discovery::drop_roll(s, i, 3).is_some()).count()
                    >= (0..100u32).filter(|&i| world::adventure::discovery::drop_roll(s, i, 0).is_some()).count(),"hits_per_100_slots": hits, "menace": (*menace).min(3),
                "hits_monotonic": (|h: &dyn Fn(u8) -> usize| h(0) <= h(1) && h(1) <= h(3))(&|m: u8| (0..100u32).filter(|&i| world::adventure::discovery::drop_roll(s, i, m).is_some()).count()),
                "hits_le_100": hits <= 100,
                "slot_hit_matches_dropped": salt.is_some() == world::adventure::discovery::drop_roll(s, *slot, *menace).is_some(),
                "hits_menace2": (0..100u32).filter(|&i| world::adventure::discovery::drop_roll(s, i, 2).is_some()).count(),
                "hits_menace1": (0..100u32).filter(|&i| world::adventure::discovery::drop_roll(s, i, 1).is_some()).count(),
                "hits_menace0": (0..100u32).filter(|&i| world::adventure::discovery::drop_roll(s, i, 0).is_some()).count(),
                "hits_menace3": (0..100u32).filter(|&i| world::adventure::discovery::drop_roll(s, i, 3).is_some()).count()}));
        }
        if let Request::WorldActionsProbe { eye, cell, scale_m, claim } = &request {
            let scale = scale_m.filter(|s| s.is_finite() && *s > 0.0).unwrap_or(1.0);
            let e = eye.unwrap_or([0.0; 3]);
            let c = cell.unwrap_or([0; 3]);
            let ok = crate::world_actions::reach_check(scale, glam::Vec3::from(e), glam::IVec3::from(c));
            let claim_result = claim.map(|[a, b]| {
                let (a, b) = (glam::IVec3::from(a), glam::IVec3::from(b));
                match crate::multiplayer::actions::claim_shape_check(a.min(b), a.max(b), glam::Vec3::from(e), scale) {
                    Ok(()) => "ok",
                    Err(m) => m,
                }
            });
            let claim_cells = claim.map(|[a, b]| {
                let (a, b) = (glam::IVec3::from(a).as_i64vec3(), glam::IVec3::from(b).as_i64vec3());
                let s = a.max(b) - a.min(b) + glam::I64Vec3::ONE;
                s.x.saturating_mul(s.y).saturating_mul(s.z)
            });
            return Ok(json!({"max_reach_m": crate::world_actions::max_reach_m(), "scale_m": scale, "in_reach": ok, "claim_result": claim_result, "claim_cells": claim_cells, "claim_ok": claim_result.map(|r| r == "ok"), "claim_reject": claim_result.filter(|r| *r != "ok")}));
        }
        if let Request::DetmathProbe { angle } = &request {
            use crate::simulation::detmath as dm;
            let a = angle.filter(|v| v.is_finite() && v.abs() <= 3.0).unwrap_or(0.5);
            let q = dm::quat_from_scaled_axis(glam::Vec3::new(0.0, a, 0.0));
            let e = dm::to_euler_xyz(q);
            let mut rot_hash: u64 = 0xcbf29ce484222325;
            for b in [q.x, q.y, q.z, q.w, e.0, e.1, e.2, dm::sin(a), dm::cos(a), dm::tan(a)] {
                for byte in b.to_bits().to_le_bytes() {
                    rot_hash = (rot_hash ^ byte as u64).wrapping_mul(0x100000001b3);
                }
            }
            return Ok(json!({
                "enabled": dm::enabled(), "angle": a,
                "sin": dm::sin(a), "cos": dm::cos(a), "tan": dm::tan(a),
                "exp_neg": dm::exp(-a.abs()), "atan2": dm::atan2(a, 1.0),
                "sin_err": (dm::sin(a) - a.sin()).abs(),
                "repeatable": dm::sin(a).to_bits() == dm::sin(a).to_bits() && dm::quat_from_scaled_axis(glam::Vec3::new(0.0, a, 0.0)).w.to_bits() == q.w.to_bits(),
                "sin_odd": dm::sin(-a).to_bits() == (-dm::sin(a)).to_bits(),
                "cos_even": dm::cos(-a).to_bits() == dm::cos(a).to_bits(),
                "quat_unit_err": (q.length() - 1.0).abs(),
                "pyth_err": (dm::sin(a) * dm::sin(a) + dm::cos(a) * dm::cos(a) - 1.0).abs(),
                "tan_ratio_err": (dm::tan(a) - dm::sin(a) / dm::cos(a)).abs(),
                "atan2_err": (dm::atan2(a, 1.0) - a.atan2(1.0)).abs(),
                "atan2_odd": dm::atan2(-a, 1.0).to_bits() == (-dm::atan2(a, 1.0)).to_bits(),
                "quat": [q.x, q.y, q.z, q.w], "euler": [e.0, e.1, e.2],
                "rot_hash": format!("{rot_hash:016x}"),
                "bits": format!("{:08x}{:08x}", dm::sin(a).to_bits(), q.w.to_bits()),
            }));
        }
        if let Request::QualityProbe { limit_mib } = &request {
            let limit = limit_mib.unwrap_or(1024).min(1 << 20);
            let mut drain_gov = crate::quality::Governor::default();
            let mut drain_steps = 0u32;
            while drain_steps < 64 && drain_gov.force_next().is_some() {
                drain_steps += 1;
            }
            return Ok(json!({"auto_enabled": crate::quality::auto_enabled(), "limit_mib": limit,
                "memory_fit_chunks": crate::quality::memory_fit_chunks(limit as usize),
                "steps_total": crate::quality::Governor::default().remaining(),
                "memory_fit_chunks_min": crate::quality::memory_fit_chunks(0),
                "fit_monotonic": crate::quality::memory_fit_chunks(limit as usize) >= crate::quality::memory_fit_chunks(0),
                "memory_fit_chunks_max": crate::quality::memory_fit_chunks(1 << 20),
                "fit_range_ok": crate::quality::memory_fit_chunks(1 << 20) >= crate::quality::memory_fit_chunks(limit as usize),
                "drain_steps": drain_steps,
                "drain_remaining": drain_gov.remaining(),
                "drain_complete": drain_gov.remaining() == 0,
                "drain_matches_total": drain_steps as usize == crate::quality::Governor::default().remaining(),
                "first_notice": crate::quality::Governor::default().force_next().map(|s| s.notice()).unwrap_or("")}));
        }
        if let Request::ProfileProbe { count } = &request {
            return Ok(crate::multiplayer::profiles::probe(count.unwrap_or(3) as usize));
        }
        if let Request::KeyedVersion { text } = &request {
            let text: String = text.chars().take(8 * 1024).collect();
            let (supported, found, newer) = crate::preferences::Preferences::keyed_version_probe(&text);
            let own = crate::preferences::Preferences::default().to_keyed();
            let (_, round_trip_found, _) = crate::preferences::Preferences::keyed_version_probe(&own);
            return Ok(json!({"supported": supported, "found": found, "newer": newer, "round_trip_found": round_trip_found}));
        }
        if let Request::ContactProbe {} = &request {
            let (warm_enabled, cache_len, cache_cap) = crate::simulation::rigid::contact::warm_probe();
            return Ok(json!({"warm_enabled": warm_enabled, "cache_len": cache_len, "cache_cap": cache_cap}));
        }
        if let Request::WorldContextProbe { seed, count } = &request {
            let n = count.unwrap_or(1).min(200);
            let (mut len, mut present, mut cap) = crate::world::context_registry_touch(None);
            for i in 0..n {
                let s = seed.map(|s| s.wrapping_add(i as u32));
                (len, present, cap) = crate::world::context_registry_touch(s);
            }
            return Ok(json!({"registry_len": len, "seed_present": present, "cap": cap, "inserted": if seed.is_some() { n } else { 0 }}));
        }
        if let Request::ServerFiles { max_players, pvp } = &request {
            return Ok(crate::multiplayer::server_files::observe_round_trip(max_players.unwrap_or(7), pvp.unwrap_or(true)));
        }
        if let Request::LobbyServerState { browses, gap_ms, idle_ms } = &request {
            use engine_net::lobby::policy::{BROWSES_PER_SECOND, BrowseBudget, EndpointPolicy, IDLE_TIMEOUT, PROBE_TIMEOUT, idle_expired};
            let browses = browses.unwrap_or(9).clamp(1, 64);
            let gap_ms = gap_ms.unwrap_or(0);
            let idle_ms = idle_ms.unwrap_or(30_000);
            let anchor = std::time::Instant::now();
            let mut budget = BrowseBudget::new(anchor);
            let (mut allowed, mut refused) = (0u32, 0u32);
            for i in 0..browses {
                let now = anchor + std::time::Duration::from_millis(u64::from(i).saturating_mul(gap_ms));
                if budget.allow(now) { allowed += 1; } else { refused += 1; }
            }
            let closes = refused > 0 && idle_expired(std::time::Duration::from_millis(idle_ms));
            let policy = EndpointPolicy::from_env();
            let env = std::env::var("LOBBY_ENDPOINT_POLICY").ok();
            return Ok(json!({
                "policy": policy.name(),
                "env": env,
                "allowed": allowed,
                "refused": refused,
                "closes": closes,
                "idle_timeout_ms": IDLE_TIMEOUT.as_millis() as u64,
                "browses_per_second": BROWSES_PER_SECOND,
                "probe_timeout_ms": PROBE_TIMEOUT.as_millis() as u64,
                "world": world.is_some(),
            }));
        }
        if let Request::ResidentStats {} = &request {
            let Some(w) = world.as_ref() else { return Err("Load a world first".to_string()); };
            let (shards, non_empty, largest, heap) = w.chunks.layout_stats();
            let (list_handles, shared_shards) = w.chunks.sharing_stats();
            return Ok(json!({"shards": shards, "non_empty_shards": non_empty, "largest_shard_chunks": largest,
                "list_handles": list_handles, "shared_shards": shared_shards,
                "shared_chunks": w.chunks.shared_chunk_count(),
                "empty_shards": shards.saturating_sub(non_empty),
                "shared_shard_percent": (shared_shards * 100) / shards.max(1),
                "heap_bytes_per_chunk": heap / w.chunks.len().max(1),
                "unshared_chunks": w.chunks.len().saturating_sub(w.chunks.shared_chunk_count()),
                "mean_chunks_per_shard_x100": (w.chunks.len() * 100) / non_empty.max(1),
                "unshared_shards": shards.saturating_sub(shared_shards),
                "shared_chunk_percent": (w.chunks.shared_chunk_count() * 100) / w.chunks.len().max(1),
                "edited_chunks": w.chunks.len(), "heap_bytes": heap, "allocation_bytes": w.chunks.allocation_bytes()}));
        }
        if let Request::ChunkMemory { reset_build_counters, scratch_pool, shrink_slack, ground_detail_distance_lod, distance_lod_ab_radius, far_crown_ab_radius, skip_far_ground_detail, far_coarse_lod_ab_radius, far_coarse_lod_bias } = &request {
            if let Some(on) = far_coarse_lod_bias {
                crate::mesh::set_far_coarse_lod_bias_override(*on);
            }
            if let Some(on) = skip_far_ground_detail {
                crate::mesh::set_skip_far_ground_detail_override(*on);
            }
            if let Some(on) = ground_detail_distance_lod {
                crate::mesh::set_ground_detail_distance_lod_override(*on);
            }
            if let Some(on) = scratch_pool {
                crate::mesh::set_scratch_pool_override(*on);
            }
            if let Some(on) = shrink_slack {
                crate::mesh::set_shrink_slack_override(*on);
            }
            let Some(w) = world.as_ref() else { return Err("Load a world first".to_string()); };
            fn spread(sorted: &[usize]) -> (usize, usize, usize, usize) {
                let at = |q: usize| sorted.get((sorted.len().saturating_sub(1) * q).div_ceil(100)).copied().unwrap_or(0);
                (at(50), at(95), sorted.last().copied().unwrap_or(0), sorted.iter().sum())
            }
            // CPU: edited chunks the world holds; generated chunks are regenerated, not stored here.
            let mut cpu: Vec<usize> = Vec::with_capacity(w.chunks.len());
            let (mut light_total, mut uniform, mut indexed, mut dense, mut packed_total) = (0usize, 0usize, 0usize, 0usize, 0usize);
            // Dense block array bytes the edited chunks hold now (the packing baseline).
            let mut dense_block_total = 0usize;
            for (_, c) in w.chunks.iter() {
                cpu.push(crate::world::edited_chunk_heap_bytes(c));
                light_total += c.light.reserved_bytes();
                dense_block_total += c.blocks.len() * std::mem::size_of::<world::BlockId>();
                // What the dense array would pack to; counted here, never stored.
                match engine_voxel::PackedBlocks::pack(&c.blocks[..]) {
                    engine_voxel::PackedBlocks::Uniform { .. } => uniform += 1,
                    engine_voxel::PackedBlocks::Indexed { palette, words, .. } => {
                        indexed += 1;
                        packed_total += palette.len() * std::mem::size_of::<world::BlockId>() + words.len() * 8;
                    }
                    engine_voxel::PackedBlocks::Dense(b) => { dense += 1; packed_total += b.len() * std::mem::size_of::<world::BlockId>(); }
                }
            }
            cpu.sort_unstable();
            let (c50, c95, cmax, ctotal) = spread(&cpu);
            // GPU: last streamer snapshot (None until a frame ran after the first request).
            let gpu = crate::render::chunk_mesh_memory();
            let mut gpu_sizes: Vec<usize> = gpu.iter().flatten().map(|m| m.1).collect();
            gpu_sizes.sort_unstable();
            let (g50, g95, _, gtotal) = spread(&gpu_sizes);
            let mut by_lod = serde_json::Map::new();
            for (lod, bytes) in gpu.iter().flatten() {
                let e = by_lod.entry(lod.to_string()).or_insert_with(|| json!({"meshes": 0u64, "bytes": 0u64}));
                e["meshes"] = json!(e["meshes"].as_u64().unwrap_or(0) + 1);
                e["bytes"] = json!(e["bytes"].as_u64().unwrap_or(0) + *bytes as u64);
            }
            // Mean bytes per mesh in each LOD bucket (read-only, from the counts above).
            for e in by_lod.values_mut() {
                let (n, b) = (e["meshes"].as_u64().unwrap_or(0), e["bytes"].as_u64().unwrap_or(0));
                e["bytes_per_mesh"] = json!(b.checked_div(n).unwrap_or(0));
            }
            // Near (LOD 0) vs coarsened (LOD >= 1) uploaded mesh bytes, same key names as headless
            // `chunk_report.near_mesh` / `coarse_mesh` (read-only; null until a frame snapshot exists).
            let tier_json = |near: bool| -> Value {
                let Some(list) = gpu.as_ref() else { return Value::Null };
                let mut sizes: Vec<usize> = list.iter().filter(|m| (m.0 == 0) == near).map(|m| m.1).collect();
                sizes.sort_unstable();
                let (p50, p95, max, total) = spread(&sizes);
                json!({"meshes": sizes.len(), "bytes_total": total, "p50_bytes": p50, "p95_bytes": p95, "max_bytes": max,
                    "bytes_per_mesh": total.checked_div(sizes.len()).unwrap_or(0)})
            };
            let (near_mesh, coarse_mesh) = (tier_json(true), tier_json(false));
            // Coarse per-mesh bytes over near per-mesh bytes, in thousandths; null without both tiers.
            fn near_coarse_milli(near: &Value, coarse: &Value) -> Value {
                let per = |v: &Value| v.get("bytes_per_mesh").and_then(Value::as_u64).filter(|n| *n > 0);
                match (per(near), per(coarse)) { (Some(n), Some(c)) => json!(c.saturating_mul(1000) / n), _ => Value::Null }
            }
            let resident = cpu.len();
            let mean_cpu = ctotal.checked_div(resident).unwrap_or(0);
            let mean_gpu = gtotal.checked_div(gpu_sizes.len()).unwrap_or(0);
            // Streamer-resident CPU sources (generated + edited), same request-only snapshot as the meshes.
            let sources = crate::render::chunk_source_memory();
            let mut src_sizes: Vec<usize> = sources.iter().flatten().map(|s| s.1).collect();
            src_sizes.sort_unstable();
            let (s50, s95, smax, stotal) = spread(&src_sizes);
            let src_packed = sources.iter().flatten().filter(|s| s.0).count();
            let streamer_source_bytes = json!({"measured": sources.is_some(), "sources": src_sizes.len(), "packed": src_packed,
                "dense": src_sizes.len() - src_packed, "p50": s50, "p95": s95, "max": smax, "total": stotal,
                "mean": stotal.checked_div(src_sizes.len()).unwrap_or(0)});
            // Water volume maps and transient waves (the extra term `ring_chunk_memory` adds per chunk).
            let (water_chunks, water_level_bytes, wave_cells, wave_bytes) = w.water_levels.heap_bytes_summary();
            let water_bytes = json!({"chunks": water_chunks, "level_bytes": water_level_bytes,
                "level_bytes_per_chunk": water_level_bytes.checked_div(water_chunks).unwrap_or(0),
                "wave_cells": wave_cells, "wave_bytes": wave_bytes, "total": water_level_bytes + wave_bytes});
            // One summed figure: edited voxels (incl. light), streamer sources, GPU meshes and water.
            // Edited chunks can also be streamer sources, so `sum` is an upper bound, not a dedupe.
            let water_total = water_level_bytes + wave_bytes;
            let memory_sum = ctotal + stotal + gtotal + water_total;
            let chunk_count = resident.max(src_sizes.len()).max(gpu_sizes.len());
            let memory_totals = json!({"edited_voxels": ctotal, "edited_blocks_only": ctotal.saturating_sub(light_total),
                "streamer_sources": stotal, "gpu_mesh": gtotal, "water": water_total, "sum": memory_sum,
                "chunk_count": chunk_count, "sum_per_chunk": memory_sum.checked_div(chunk_count).unwrap_or(0),
                "gpu_measured": gpu.is_some(), "sources_measured": sources.is_some()});
            // CPU mesh output built since start: live vs unused capacity (scratch pool A/B).
            let (built, pooled, mesh_live, mesh_slack) = crate::mesh::built_mesh_memory();
            let (build_us, copy_us) = crate::mesh::built_mesh_micros();
            let (ms50, ms95, ms_max, _) = crate::render::live_mesh_summary();
            let (scratch_held, scratch_peak, scratch_drops) = crate::mesh::scratch_pool_memory();
            let (b50, b95, q50, q95) = crate::mesh::built_mesh_quantiles();
            let build_quantiles = json!({"bucket": "pow2_upper_bound", "build_p50": b50, "build_p95": b95, "copy_p50": q50, "copy_p95": q95});
            let mesh_build_bytes = json!({"scratch_pool": crate::mesh::scratch_pool_enabled(), "built": built, "pooled": pooled,
                "scratch_held_bytes": scratch_held, "scratch_peak_bytes": scratch_peak, "scratch_drops": scratch_drops,
                "scratch_shrinks": crate::mesh::scratch_pool_shrinks(),
                "foliage_scratch": ({
                    let (reuses, fresh, drops, held) = crate::mesh::foliage_scratch_counts();
                    json!({"reuses": reuses, "fresh": fresh, "drops": drops, "held_bytes": held})
                }),
                "shrink_slack": crate::mesh::shrink_slack_enabled(), "slack_shrinks": crate::mesh::shrink_slack_count(),
                "slack_reclaimed_bytes": crate::mesh::shrink_slack_reclaimed_bytes(),
                "far_foliage_threshold_m": crate::mesh::far_foliage_threshold_m(),
                "far_canopy_thinning": ({
                    let (halve_m, halved_chunks) = crate::mesh::far_canopy_thinning_state();
                    json!({"halve_m": halve_m, "halved_chunks": halved_chunks})
                }),
                "far_coarse_seams": ({
                    let (sv, si, sb, sc) = crate::mesh::far_coarse_seams_skipped_counts();
                    json!({"enabled": crate::mesh::skip_far_coarse_seams(), "ring_chunks": crate::mesh::FAR_COARSE_SEAM_CHUNKS,
                        "skipped_vertices": sv, "skipped_indices": si, "skipped_bytes": sb, "skipped_chunks": sc})
                }),
                "far_coarse_lod_bias": ({
                    let (bc, bb) = crate::mesh::far_coarse_lod_bias_counts();
                    let (ws, wb, wc) = crate::mesh::far_water_skirts_skipped_counts();
                    let (bt, tpc, bpc) = crate::mesh::far_coarse_lod_bias_per_chunk();
                    json!({"enabled": crate::mesh::far_coarse_lod_bias_enabled(), "bias_m": crate::mesh::FAR_COARSE_LOD_BIAS_M,
                        "biased_chunks": bc, "biased_bytes": bb,
                        "biased_triangles": bt, "triangles_per_chunk": tpc, "bytes_per_chunk": bpc,
                        "water_skirts_skipped": ws, "water_skirt_bytes": wb, "water_skirt_chunks": wc})
                }),
                // Same-chunk A/B: streamed LOD 1 vs the one-tier-coarser biased LOD 2; only on request.
                "far_coarse_lod_ab": (match far_coarse_lod_ab_radius {
                    Some(r) => {
                        let centre = crate::world::chunk_coord_from_world_block(player.pos.floor().as_ivec3());
                        let (n, t, b) = crate::mesh::far_coarse_lod_bias_ab(&w.sample_config(), centre, i32::from(*r));
                        json!({"chunks": n, "base_lod": 1, "biased_lod": 2,
                            "base_triangles": t[0], "biased_triangles": t[1], "base_bytes": b[0], "biased_bytes": b[1],
                            "base_triangles_per_chunk": t[0].checked_div(n).unwrap_or(0), "biased_triangles_per_chunk": t[1].checked_div(n).unwrap_or(0),
                            "base_bytes_per_chunk": b[0].checked_div(n).unwrap_or(0), "biased_bytes_per_chunk": b[1].checked_div(n).unwrap_or(0),
                            "saved_bytes": b[0].saturating_sub(b[1]), "biased_not_larger": t[1] <= t[0] && b[1] <= b[0],
                            "water": ({
                                let (wn, wt, wb) = crate::mesh::far_water_skirts_ab(&w.sample_config(), centre, i32::from(*r));
                                json!({"wet_chunks": wn, "all_triangles": wt[0], "skipped_triangles": wt[1],
                                    "all_bytes": wb[0], "skipped_bytes": wb[1], "saved_bytes": wb[0].saturating_sub(wb[1]),
                                    "skipped_not_larger": wt[1] <= wt[0] && wb[1] <= wb[0]})
                            }),
                            // Second tier: streamed LOD 2 vs the biased LOD 3.
                            "lod2": ({
                                let (n2, t2, b2) = crate::mesh::far_coarse_lod_bias_ab_from(&w.sample_config(), centre, i32::from(*r), 2);
                                json!({"chunks": n2, "base_lod": 2, "biased_lod": 3,
                                    "base_triangles": t2[0], "biased_triangles": t2[1], "base_bytes": b2[0], "biased_bytes": b2[1],
                                    "saved_bytes": b2[0].saturating_sub(b2[1]), "biased_not_larger": t2[1] <= t2[0] && b2[1] <= b2[0]})
                            })})
                    }
                    None => Value::Null,
                }),
                "skip_far_ground_detail": ({
                    let (ev, ei, eb, near) = crate::mesh::far_ground_detail_saved_estimate();
                    let (far_us, near_us) = crate::mesh::far_ground_detail_plan_micros();
                    json!({"enabled": crate::mesh::skip_far_ground_detail_enabled(),
                        "skip_m": crate::mesh::FAR_GROUND_DETAIL_SKIP_M, "skipped_chunks": crate::mesh::far_ground_detail_skipped_chunks(),
                        "est_saved_vertices": ev, "est_saved_indices": ei, "est_saved_bytes": eb, "near_sample_chunks": near,
                        "plan_us_skipped_mean": far_us, "plan_us_full_mean": near_us})
                }),
                "ground_detail_distance_lod": ({
                    let (lb, lt, ls) = crate::mesh::ground_detail_distance_lod_counts();
                    json!({"enabled": crate::mesh::ground_detail_distance_lod_enabled(),
                        "saved_bytes": lb, "thinned_chunks": lt, "skipped_chunks": ls,
                        "full_chunks": crate::mesh::ground_detail_distance_lod_full_chunks(),
                        "refills": crate::mesh::ground_detail_distance_lod_refills(),
                        "sheds": crate::mesh::ground_detail_distance_lod_sheds(),
                        "unbuilt_chunks": crate::mesh::ground_detail_distance_lod_unbuilt(),
                        "saved_bytes_per_lod_chunk": lb.checked_div(lt.saturating_add(
                            ls.saturating_sub(crate::mesh::ground_detail_distance_lod_unbuilt()))).unwrap_or(0)})
                }),
                // Same-chunk tier A/B from generated terrain; only computed on request.
                "distance_lod_ab": (match distance_lod_ab_radius {
                    Some(r) => {
                        let centre = crate::world::chunk_coord_from_world_block(player.pos.floor().as_ivec3());
                        let (n, b) = crate::mesh::ground_detail_distance_lod_tier_bytes(&w.sample_config(), centre, i32::from(*r));
                        json!({"chunks": n, "full_bytes": b[0], "thinned_bytes": b[1], "bare_bytes": b[2],
                            "full_per_chunk": b[0].checked_div(n).unwrap_or(0), "thinned_per_chunk": b[1].checked_div(n).unwrap_or(0),
                            "thinned_saved_bytes": b[0].saturating_sub(b[1]), "bare_saved_bytes": b[0].saturating_sub(b[2])})
                    }
                    None => Value::Null,
                }),
                "far_foliage_skipped_bytes": crate::mesh::far_foliage_skipped().0,
                "far_foliage_skipped_chunks": crate::mesh::far_foliage_skipped().1,
                "far_foliage_refills": crate::mesh::far_foliage_refills(),
                "thin_far_crown_surface": crate::mesh::thin_far_crown_surface_enabled(),
                "far_crown_surface_m": crate::mesh::FAR_CROWN_SURFACE_M,
                "far_crown_thinned_bytes": crate::mesh::far_crown_thinned_counts().0,
                "far_crown_thinned_chunks": crate::mesh::far_crown_thinned_counts().1,
                "far_crown_sheds": crate::mesh::far_crown_sheds(),
                "far_crown_tiers": ({
                    let (sb, sn, fb, fn_) = crate::mesh::far_crown_tier_split();
                    let (sv, fv) = crate::mesh::far_crown_tier_vertices();
                    let (su, fu) = crate::mesh::far_crown_tier_micros();
                    json!({"sculpted_bytes_per_chunk": sb, "sculpted_meshes": sn,
                        "flat_bytes_per_chunk": fb, "flat_meshes": fn_,
                        "sculpted_chunk_vertices": sv, "flat_chunk_vertices": fv,
                        "sculpted_us_per_chunk": su, "flat_us_per_chunk": fu})
                }),
                // Same-chunk crown A/B (sculpted <64 m vs flat >64 m); only on request.
                "far_crown_ab": (match far_crown_ab_radius {
                    Some(r) => {
                        let centre = crate::world::chunk_coord_from_world_block(player.pos.floor().as_ivec3());
                        let (n, b, us, solid) = crate::mesh::far_crown_tier_ab(&w.sample_config(), centre, i32::from(*r));
                        json!({"chunks": n, "sculpted_bytes": b[0], "flat_bytes": b[1],
                            "sculpted_per_chunk": b[0].checked_div(n).unwrap_or(0), "flat_per_chunk": b[1].checked_div(n).unwrap_or(0),
                            "flat_saved_bytes": b[0].saturating_sub(b[1]),
                            "sculpted_us_per_chunk": us[0].checked_div(n).unwrap_or(0), "flat_us_per_chunk": us[1].checked_div(n).unwrap_or(0),
                            "sculpted_chunk_vertices": solid[0][0].checked_div(n).unwrap_or(0), "flat_chunk_vertices": solid[1][0].checked_div(n).unwrap_or(0),
                            "sculpted_chunk_bytes": solid[0][1].checked_div(n).unwrap_or(0), "flat_chunk_bytes": solid[1][1].checked_div(n).unwrap_or(0)})
                    }
                    None => Value::Null,
                }),
                "far_foliage_split": ({
                    let (cb, cu, cn, fb, fu, fn_) = crate::mesh::far_foliage_split();
                    json!({"capped_bytes_per_chunk": cb, "capped_us_per_chunk": cu, "capped_meshes": cn,
                        "full_bytes_per_chunk": fb, "full_us_per_chunk": fu, "full_meshes": fn_})
                }),
                "build_us_total": build_us, "copy_us_total": copy_us,
                "build_us_per_mesh": build_us.checked_div(built).unwrap_or(0),
                "build_us_quantiles": build_quantiles,
                "live_mesh_ms": {"samples": crate::render::live_mesh_samples(), "p50": ms50, "p95": ms95, "max": ms_max},
                "live_bytes": mesh_live, "slack_bytes": mesh_slack,
                "live_bytes_per_mesh": mesh_live.checked_div(built).unwrap_or(0),
                "slack_bytes_per_mesh": mesh_slack.checked_div(built).unwrap_or(0),
                "slack_bytes_per_resident_chunk": mesh_slack.checked_div(resident as u64).unwrap_or(0),
                "counters_reset": *reset_build_counters,
                // Same pooled vs non-pooled split as headless `--report-mesh-memory` (read-only).
                "pooled_split": serde_json::from_str::<serde_json::Value>(&crate::mesh::mesh_memory_snapshot().json()).unwrap_or(serde_json::Value::Null)});
            if *reset_build_counters {
                crate::mesh::reset_built_mesh_counters();
            }
            // Settings the figures were taken at, so view 16 / view 64 rows are self-describing.
            let vs = crate::render::render_distance_settings();
            let ring_side = (i64::from(vs.view_distance_chunks.max(0)) * 2 + 1) as usize;
            let ring_columns = ring_side * ring_side;
            let view = json!({"view_distance_chunks": vs.view_distance_chunks, "lod_start_chunks": vs.lod_start_chunks,
                "lod_levels": vs.lod_levels, "ring_columns": ring_columns,
                "sum_per_ring_column": memory_sum.checked_div(ring_columns).unwrap_or(0)});
            // Far-voxel tree beyond the view ring (zeros when far voxels are off); kept out of `totals.sum`.
            let far_voxel_bytes = match ron::from_str::<engine_voxel::FarRegionTable>(include_str!("../../assets/far_regions.ron")) {
                Ok(table) => {
                    let f = crate::render::far_voxels::snapshot(&table);
                    let tree_bytes = f.tree_kib * 1024;
                    json!({"enabled": f.enabled, "chunks": f.chunks, "columns": f.columns, "tree_bytes": tree_bytes,
                        "bytes_per_chunk": f.bytes_per_chunk, "sum_with_far": memory_sum + tree_bytes})
                }
                Err(e) => json!({"error": format!("far_regions.ron: {e}")}),
            };
            // Streamer residency counter vs the terrain budget, and how many meshes fit it at the
            // measured mean (read-only atomics; zeros headless, `fit` null without a mesh snapshot).
            let gpu_residency = {
                let rs = crate::render::gpu_residency_status();
                let limit_bytes = rs.limit_mib.saturating_mul(1024 * 1024);
                json!({"automatic": rs.automatic, "limit_mib": rs.limit_mib, "resident_mib": rs.resident_mib,
                    "headroom_mib": rs.limit_mib.saturating_sub(rs.resident_mib), "deferred": rs.deferred,
                    "snapshot_mib": gtotal / (1024 * 1024),
                    "meshes_fit_at_mean": if mean_gpu == 0 { Value::Null } else { json!(limit_bytes / mean_gpu) }})
            };
            let stream_snap = crate::render::streaming_snapshot();
            // Same process-wide mesh build counters as headless `chunk_report` (read-only; zeros when nothing meshed).
            let (built, pooled, built_live, built_slack) = crate::mesh::built_mesh_memory();
            let (build_p50, build_p95, copy_p50, copy_p95) = crate::mesh::built_mesh_quantiles();
            let (built_micros, copy_micros) = crate::mesh::built_mesh_micros();
            let mesh_builds = json!({"meshes_built": built, "meshes_pooled": pooled,
                "build_mean_us": built_micros.checked_div(built).unwrap_or(0), "build_p50_us": build_p50, "build_p95_us": build_p95,
                "copy_mean_us": copy_micros.checked_div(pooled).unwrap_or(0), "copy_p50_us": copy_p50, "copy_p95_us": copy_p95,
                "live_bytes_per_build": built_live.checked_div(built).unwrap_or(0),
                "slack_bytes_per_build": built_slack.checked_div(built).unwrap_or(0)});
            // Same key names as headless `--report-chunk-memory` `chunk_report` (read-only; remesh ms from the
            // live mesh ring, null when no build was sampled, e.g. headless).
            let live_samples = crate::render::live_mesh_samples();
            let ms_or_null = |v: f32| if live_samples == 0 { Value::Null } else { json!((f64::from(v) * 1000.0).round() / 1000.0) };
            // Before/after pairing: the previous call's bytes per resident chunk and view settings
            // (read-only bookkeeping; `previous` is null on the first call of the session).
            let per_resident = ctotal.saturating_add(gtotal).checked_div(resident).unwrap_or(0);
            let previous = {
                // Near/coarse bytes per uploaded mesh are paired too (null when that tier had no snapshot).
                type Last = (usize, usize, i64, i64, Option<u64>, Option<u64>);
                static LAST: std::sync::Mutex<Option<Last>> = std::sync::Mutex::new(None);
                let per_mesh = |v: &Value| v.get("bytes_per_mesh").and_then(Value::as_u64);
                let now: Last = (per_resident, resident, i64::from(vs.view_distance_chunks), i64::from(vs.lod_start_chunks),
                    per_mesh(&near_mesh), per_mesh(&coarse_mesh));
                let prior = match LAST.lock() {
                    Ok(mut last) => last.replace(now),
                    Err(poisoned) => poisoned.into_inner().replace(now),
                };
                let delta = |was: Option<u64>, is: Option<u64>| was.zip(is).map_or(Value::Null, |(a, b)| json!(b as i64 - a as i64));
                match prior {
                    Some((bytes, chunks, view, lod, near_was, coarse_was)) => json!({"bytes_per_resident_chunk": bytes, "resident_chunks": chunks,
                        "view_distance_chunks": view, "lod_start_chunks": lod,
                        "delta_bytes_per_resident_chunk": per_resident as i64 - bytes as i64,
                        "near_bytes_per_mesh": near_was, "coarse_bytes_per_mesh": coarse_was,
                        "delta_near_bytes_per_mesh": delta(near_was, now.4), "delta_coarse_bytes_per_mesh": delta(coarse_was, now.5),
                        "settings_changed": view != now.2 || lod != now.3}),
                    None => Value::Null,
                }
            };
            let chunk_report = json!({"resident_chunks": resident, "bytes_per_chunk_cpu": mean_cpu,
                "meshed_chunks": gpu_sizes.len(), "bytes_per_chunk_gpu": mean_gpu,
                "remesh_queue_depth": stream_snap.backlog, "remesh_queue_peak": stream_snap.peak_backlog,
                "remesh_p50_ms": ms_or_null(ms50), "remesh_p95_ms": ms_or_null(ms95), "remesh_samples": live_samples,
                "upload_pending": crate::render::upload_frames().pending,
                "residency_limit_bytes": crate::simulation::residency::byte_limit(),
                "edited_chunks": resident, "cpu_bytes_total": ctotal, "cpu_p50_bytes": c50, "cpu_p95_bytes": c95,
                "cpu_max_bytes": cmax, "near_mesh": near_mesh, "coarse_mesh": coarse_mesh,
                // View settings the bytes were taken at, so view-64 before/after runs can be paired.
                "view_distance_chunks": vs.view_distance_chunks, "lod_start_chunks": vs.lod_start_chunks,
                "coarse_to_near_milli": near_coarse_milli(&near_mesh, &coarse_mesh),
                // CPU block bytes plus GPU mesh bytes over resident chunks; `at_view_64` marks the target view.
                "bytes_per_resident_chunk": per_resident,
                "at_view_64": vs.view_distance_chunks == 64, "previous": previous});
            return Ok(json!({"resident_chunks": resident, "mesh_build_bytes": mesh_build_bytes, "view": view,
                "mesh_builds": mesh_builds, "chunk_report": chunk_report,
                "far_voxel_bytes": far_voxel_bytes, "gpu_residency": gpu_residency,
                "cpu_bytes": {"p50": c50, "p95": c95, "max": cmax, "total": ctotal,
                    "by_packing": {"dense_now": resident, "would_be_uniform": uniform, "would_be_indexed": indexed, "would_be_dense": dense,
                        "packed_block_bytes": packed_total, "dense_block_bytes": dense_block_total,
                        "packed_saved_bytes": dense_block_total.saturating_sub(packed_total),
                        "packed_to_dense_milli": if dense_block_total == 0 { Value::Null } else { json!(packed_total.saturating_mul(1000) / dense_block_total) }}},
                "light_bytes_total": light_total,
                "gpu_mesh_bytes": {"measured": gpu.is_some(), "meshes": gpu_sizes.len(), "by_lod": by_lod, "p50": g50, "p95": g95, "total": gtotal},
                "bytes_per_chunk_mean": mean_cpu + mean_gpu, "cpu_bytes_per_chunk_mean": mean_cpu, "gpu_bytes_per_mesh_mean": mean_gpu,
                "streamer_source_bytes": streamer_source_bytes, "water_bytes": water_bytes,
                // Same backlog triple as headless `--report-mesh-memory` (read-only).
                "streaming_backlog": {"edited_chunks": w.chunks.len(), "dirty_regions": w.regions.dirty_count(),
                    "pending_regions": w.regions.pending(),
                    // Read-only render queue depths (zeros headless: nothing meshes or uploads).
                    "mesh_backlog": stream_snap.backlog, "mesh_backlog_peak": stream_snap.peak_backlog,
                    "edits_pending": stream_snap.edits_pending, "upload_pending": crate::render::upload_frames().pending,
                    // Same cap as headless `chunk_report.residency_limit_bytes` (read-only constant).
                    "residency_limit_bytes": crate::simulation::residency::byte_limit()},
                "totals": memory_totals}));
        }
        if let Request::StormIndexProbe { seed, days, samples } = &request {
            let seed = seed.unwrap_or(1);
            let params = crate::world::weather_params(seed, None);
            let time = crate::world::WEATHER_SPIN_UP + crate::world::weather_model_time(days.unwrap_or(1.0).clamp(0.0, 400.0));
            let sky = engine_worldgen::sphere::CloudSky::at(seed, params.axis, params.year_fraction, time);
            let n = samples.unwrap_or(256).clamp(1, 4096);
            let (mut mismatches, mut max_delta, mut max_bucket) = (0u32, 0.0f64, 0usize);
            for i in 0..n {
                let y = 1.0 - 2.0 * (f64::from(i) + 0.5) / f64::from(n);
                let r = (1.0 - y * y).max(0.0).sqrt();
                let a = f64::from(i) * 2.399_963_229_728_653;
                let p = glam::DVec3::new(r * a.cos(), y, r * a.sin());
                let (full, bucket) = sky.storm_share_full_walk(p);
                let delta = (sky.storm_share(p) - full).abs();
                if delta > 1e-12 { mismatches += 1; }
                max_delta = max_delta.max(delta);
                max_bucket = max_bucket.max(bucket);
            }
            let (cells, used, longest, entries) = sky.index_stats();
            // Weather column quota plan (pure in seed and clock), replayed twice for determinism.
            let plan_sum = |clock: u64| {
                let p = crate::simulation::storms::quota_plan(seed, clock, 1.0);
                let near_max = p.near.iter().map(|(o, _)| o.x.abs().max(o.z.abs())).max().unwrap_or(0);
                let far_min = p.far.iter().map(|(o, _)| o.x.abs().max(o.z.abs())).min().unwrap_or(i32::MAX);
                (p.near.len(), p.far_visited, p.deferred, near_max, far_min, p.far.iter().map(|(o, c)| (o.x, o.z, *c)).collect::<Vec<_>>())
            };
            let a: Vec<_> = (0..16u64).map(plan_sum).collect();
            let same = a == (0..16u64).map(plan_sum).collect::<Vec<_>>();
            let near_max_m = a.iter().map(|t| t.3).max().unwrap_or(0);
            let far_min_m = a.iter().map(|t| t.4).min().unwrap_or(i32::MAX);
            let (qn, qf, qd, qus) = crate::simulation::storms::storms_column_quota_stats();
            // Round-robin coverage: every far ring column is visited once per full sweep.
            let p0 = crate::simulation::storms::quota_plan(seed, 0, 1.0);
            let far_total = p0.far_total as usize;
            let cap = (p0.far_visited as usize).max(1);
            let sweep_steps = far_total.div_ceil(cap);
            let mut seen = vec![false; far_total];
            for clock in 0..sweep_steps as u64 {
                let p = crate::simulation::storms::quota_plan(seed, clock, 1.0);
                for j in 0..u64::from(p.far_visited) {
                    if let Some(s) = seen.get_mut(((p.far_first + j) % far_total.max(1) as u64) as usize) { *s = true; }
                }
            }
            let covered = seen.iter().filter(|s| **s).count();
            let (w_mean, w_max, w_on, w_done, w_pending) = crate::simulation::storms::storm_step_window();
            let step_window = json!({"mean_us": w_mean, "max_us": w_max, "quota_on": w_on, "windows": w_done,
                "pending_steps": w_pending, "window_steps": 1200});
            return Ok(json!({"storm_count": sky.storms().len(), "cells": cells, "used_cells": used, "longest_list": longest,
                "entries": entries, "samples": n, "mismatches": mismatches, "max_delta": max_delta, "max_bucket_len": max_bucket,
                "column_quota": {"enabled": crate::simulation::storms::storms_column_quota_enabled(),
                    "far_cap": crate::simulation::storms::QUOTA_FAR_CAP, "plan_same": same,
                    "plan_near_per_step": a.first().map_or(0, |t| t.0), "plan_far_visited": a.first().map_or(0, |t| t.1),
                    "plan_deferred": a.first().map_or(0, |t| t.2), "plan_near_max_m": near_max_m, "plan_far_min_m": far_min_m,
                    "near_processed": qn, "far_processed": qf, "deferred": qd, "step_us": qus,
                    "far_scanned": crate::simulation::storms::storms_column_quota_far_scanned(),
                    "dirty_cut": crate::simulation::storms::storms_column_quota_dirty_cut(),
                    "step_window": step_window,
                    "sweep": {"far_total": far_total, "steps": sweep_steps, "covered": covered,
                        "full": covered == far_total && far_total > 0}}}));
        }
        if let Request::CastEvalProbe { wand, slots, budget } = &request {
            let mut s = [0u32; 4];
            for (d, v) in s.iter_mut().zip(slots.iter().flatten()) { *d = *v; }
            let (truncated, actions, mana, before) = crate::world::adventure::wands::probe_cast_eval(wand.unwrap_or(0), s, budget.unwrap_or(0));
            return Ok(json!({"truncated": truncated, "actions": actions, "mana_cost": mana, "budget_default": before}));
        }
        if let Request::RippleProbe {} = &request {
            let Some(w) = world.as_ref() else { return Err("Load a world first".to_string()); };
            let limit = crate::fluid::ripples::column_limit();
            return Ok(json!({"cells": w.ripples.len(), "peak_m": w.ripples.peak_height(), "revision": w.ripples.render_revision(),
                "empty": w.ripples.is_empty(), "column_limit": limit, "max_columns": crate::fluid::ripples::MAX_COLUMNS,
                "cut": limit < crate::fluid::ripples::MAX_COLUMNS, "cpu_cuts": crate::quality::cpu_cuts_enabled(), "ripples_cut_seen": crate::quality::ripples_cut_seen()}));
        }
        if let Request::WaterStats {} = &request {
            let Some(w) = world.as_ref() else { return Err("Load a world first".to_string()); };
            let s = w.activity.water_stats;
            // Voxel data bytes over the radius-2 ring around the player (same walk as headless ChunkMemory).
            let centre = crate::world::chunk_coord_from_world_block(player.pos.floor().as_ivec3());
            let (chunks, bytes, edited, max) = crate::world::ring_chunk_memory(w, centre, 2);
            // Per-chunk spread and single-block count (same walk as headless ChunkMemory::with_spread).
            let stats = w.resident_chunk_stats(centre, 2);
            let mut sizes: Vec<u64> = stats.iter().map(|s| s.0).collect();
            sizes.sort_unstable();
            let at = |q: usize| sizes.get((sizes.len().saturating_sub(1) * q).div_ceil(100)).copied().unwrap_or(0);
            let single = stats.iter().filter(|s| s.1).count();
            let mut reply = json!({"moved_ul": s.moved_ul, "stepped_cells": s.stepped_cells, "settled_cells": s.settled_cells, "tick": w.activity.tick,
                "memory": {"chunks": chunks, "bytes": bytes, "bytes_per_chunk": bytes.checked_div(chunks).unwrap_or(0), "edited_chunks": edited, "max_chunk_bytes": max,
                    "p50": at(50), "p95": at(95), "max": sizes.last().copied().unwrap_or(0), "ring_chunks": stats.len(), "single_block_chunks": single}});
            if crate::comfort::report_ripples() {
                if let Some(o) = reply.as_object_mut() {
                    o.insert("ripple_cells".into(), json!(w.ripples.len()));
                    o.insert("ripple_peak_m".into(), json!(w.ripples.peak_height()));
                    o.insert("ripple_revision".into(), json!(w.ripples.render_revision()));
                    o.insert("ripple_empty".into(), json!(w.ripples.is_empty()));
                }
            }
            return Ok(reply);
        }
        if let Request::CellularDebt { budget_cells, counted_debt } = &request {
            if let Some(on) = counted_debt { crate::simulation::set_counted_debt(*on); }
            if let Some(c) = budget_cells {
                let cap = if *c == 0 { 0 } else { (*c).clamp(1, 1 << 20) };
                crate::simulation::DEBUG_UNIT_BUDGET.store(cap, std::sync::atomic::Ordering::Relaxed);
            }
            let debug_cap = crate::simulation::DEBUG_UNIT_BUDGET.load(std::sync::atomic::Ordering::Relaxed);
            let (pending, tick) = world.as_ref().map_or((0, 0), |w| (w.activity.pending(), w.activity.tick));
            let (stepped, settled) = world.as_ref().map_or((0, 0), |w| (w.activity.water_stats.stepped_cells, w.activity.water_stats.settled_cells));
            let moved = world.as_ref().map_or(0, |w| w.activity.water_stats.moved_ul);
            let wc = crate::simulation::WorldSimulation::last_work();
            let work_json = json!({"cellular_steps": wc.cellular_steps, "cells_stepped": wc.cells_stepped, "budget_exhausted_steps": wc.budget_exhausted_steps, "peak_cells_in_step": wc.peak_cells_in_step, "bodies_stepped": wc.bodies_stepped, "thermal_cells": wc.thermal_cells, "budget_cells": debug_cap, "debt_cells": wc.debt_cells, "cellular_far_skips": crate::simulation::cellular_far_skips()});
            return Ok(json!({"cellular_far_half": crate::simulation::cellular_far_half_enabled(), "water_moved_ul": moved, "water_cells_touched": stepped + settled, "loaded": world.is_some(), "counted_debt": crate::simulation::counted_debt_enabled(),"cellular_debt_us": crate::simulation::WorldSimulation::last_cellular_debt_us(), "activity_pending": pending, "activity_tick": tick, "water_stepped_cells": stepped, "water_settled_cells": settled, "work": work_json}));
        }
        if let Request::PowderLiquidProbe {} = &request {
            // Mirrors the cellular powder rule: a powder swaps with a non-Water liquid of lower density.
            let powders = [world::BlockId::Sand, world::BlockId::Gravel, world::BlockId::Ash, world::BlockId::Fallout];
            let mut liquids = Vec::new();
            let mut swappable = Vec::new();
            for i in 0..world::BlockId::COUNT as u32 {
                let b = world::BlockId::from_u32(i);
                let ph = &b.material().physics;
                if b == world::BlockId::Air || b == world::BlockId::Water || ph.matter_state != engine_content::MatterState::Liquid { continue; }
                liquids.push(json!({"block": format!("{b:?}"), "density": ph.density}));
                let lighter = powders.iter().filter(|p| ph.density < p.material().physics.density).count();
                if lighter > 0 { swappable.push(format!("{b:?}")); }
            }
            let sand = world::BlockId::Sand.material().physics.density;
            let lightest = liquids.iter().filter_map(|l| l["density"].as_f64()).fold(f64::INFINITY, f64::min);
            let gravel = world::BlockId::Gravel.material().physics.density;
            return Ok(json!({"sand_density": sand, "gravel_density": gravel, "water_density": world::BlockId::Water.material().physics.density, "liquid_count": liquids.len(), "lightest_liquid_density": if lightest.is_finite() { json!(lightest) } else { Value::Null },
                "swappable_count": swappable.len(), "swappable": swappable,
                "powders": powders.iter().map(|p| json!({"block": format!("{p:?}"), "density": p.material().physics.density})).collect::<Vec<_>>(), "liquids": liquids.into_iter().take(24).collect::<Vec<_>>()}));
        }
        if let Request::SessionProbe { tick } = &request {
            return Ok(crate::multiplayer::record::probe(tick.unwrap_or(3)));
        }
        if let Request::PhotoModeProbe { keys, show_hud, freeze } = &request {
            use crate::keybinds::{PhotoKey, PhotoState, photo_key};
            let mut s = PhotoState { show_hud: show_hud.unwrap_or(true), freeze: *freeze };
            let mut steps = Vec::new();
            for k in keys.iter().take(64) {
                let key = match k.as_str() {
                    "photo_mode" => PhotoKey::PhotoMode,
                    "toggle_hud" => PhotoKey::ToggleHud,
                    "escape" => PhotoKey::Escape,
                    other => return Err(format!("unknown key {other}; use photo_mode, toggle_hud or escape")),
                };
                let (next, shot) = photo_key(s, key);
                s = next;
                steps.push(json!({"key": k, "show_hud": s.show_hud, "freeze": s.freeze, "shot": shot}));
            }
            return Ok(json!({"show_hud": s.show_hud, "freeze": s.freeze, "steps": steps}));
        }
        if let Request::PadProbe { press, left, right } = &request {
            let mut buttons = Vec::new();
            for n in press {
                buttons.push(named(crate::keybinds::PadButton::ALL, n, "press")?);
            }
            let (edges, look) = crate::gamepad::probe(&buttons, glam::Vec2::from(*left), glam::Vec2::from(*right));
            let nav: Vec<String> = edges.iter().filter(|e| e.1)
                .filter_map(|e| crate::gamepad::nav_event(e.0)).map(|k| format!("{k:?}")).collect();
            let edges: Vec<Value> = edges.iter().map(|e| json!({"button":format!("{:?}", e.0),"pressed":e.1})).collect();
            return Ok(json!({"edges":edges,"nav":nav,"look":[look.x,look.y]}));
        }
        if let Request::Comfort { machine_hover_card, report_ripples } = &request {
            use crate::comfort as c;
            if let Some(on) = report_ripples { c::set_report_ripples(*on); }
            if let Some(on) = machine_hover_card { c::set_machine_hover_card(*on); }
            let s = c::success_colour(egui::Color32::from_rgb(0, 255, 0));
            let success_rgb = [s.r(), s.g(), s.b()];
            return Ok(json!({"camera_motion_percent": c::camera_motion_percent(), "fov_effects_percent": c::fov_effects_percent(),
                "flash_percent": c::flash_percent(), "zoom_toggle": c::zoom_toggle(), "sprint_toggle": c::sprint_toggle(),
                "sneak_toggle": c::sneak_toggle(), "safe_palette": c::safe_palette(),
                "camera_motion_scale": c::camera_motion(), "fov_effects_scale": c::fov_effects(), "flash_scale": c::flash_scale(),
                "success_rgb": success_rgb, "machine_hover_card": c::machine_hover_card(), "report_ripples": c::report_ripples()}));
        }
        if let Request::ChestIoProbe { pos } = &request {
            let Some(w) = world.as_deref() else { return Err("No world loaded".to_string()); };
            return Ok(world::factory::chest_io::snapshot(w, glam::IVec3::from_array(*pos)));
        }
        if let Request::ChipActionProbe { inputs, threshold } = &request {
            let snap: Vec<(u32, u8)> = inputs.iter().take(64).map(|p| (p[0], p[1].min(255) as u8)).collect();
            let (fired, level) = world::factory::chips::activate(&snap, threshold.unwrap_or(1));
            let mana_level = world.as_deref().map_or(0, |w| w.adventure.mana.clamp(0.0, 15.0) as u8);
            return Ok(json!({"fired": fired, "level": level, "mana_level": mana_level, "inputs_used": snap.len(), "threshold": threshold.unwrap_or(1)}));
        }
        if let Request::WandDimProbe { set, mana, max_mana, colour } = &request {
            use crate::comfort as c;
            if let Some(on) = set { c::set_low_mana_wand_dim(*on); }
            let rgb = colour.unwrap_or([1.0, 0.2, 0.2]);
            let dimmed = c::dim_spell_for_mana(rgb, mana.unwrap_or(0.0), max_mana.unwrap_or(100.0));
            return Ok(json!({"low_mana_wand_dim": c::low_mana_wand_dim(), "input_rgb": rgb, "dimmed_rgb": dimmed, "changed": dimmed != rgb}));
        }
        if let Request::ViewmodelProbe { heat } = &request {
            if let Some(h) = heat.filter(|v| v.is_finite()) { player.viewmodel.heat = h.clamp(0.0, 1.0); }
            let h = player.viewmodel.heat;
            return Ok(json!({"heat": h, "kick_m": ((h * 0.004) as f64 * 1e6).round() / 1e6, "rapid_fire_heat": crate::comfort::rapid_fire_heat()}));
        }
        if let Request::CastHoldProbe { t, sway } = &request {
            if let Some(on) = sway {
                crate::comfort::set_wand_cast_hold_sway(*on);
            }
            let on = crate::comfort::wand_cast_hold_sway();
            return Ok(match crate::player::viewmodel::clips::cast_hold_clip() {
                Some(c) => {
                    let at = t.filter(|v| v.is_finite()).unwrap_or(c.duration * 0.5);
                    let pose = c.sample(at);
                    json!({
                        "wand_cast_hold_sway": on, "has_cast_hold": true, "duration": c.duration, "looped": c.looped,
                        "keys": c.keys.len(), "sample_t": at, "offset": pose.offset.to_array(),
                        "offset_len": pose.offset.length(), "rotation": pose.rotation.to_array(),
                    })
                }
                None => json!({"wand_cast_hold_sway": on, "has_cast_hold": false}),
            });
        }
        if let Request::RapidFireClipProbe { t } = &request {
            return Ok(match crate::player::viewmodel::clips::rapid_fire_clip() {
                Some(c) => {
                    let at = t.filter(|v| v.is_finite()).unwrap_or(c.duration * 0.5);
                    let pose = c.sample(at);
                    json!({
                        "found": true, "duration": c.duration, "looped": c.looped, "impact": c.impact,
                        "keys": c.keys.len(), "last_key_t": c.keys.last().map(|k| k.t),
                        "sample_t": at, "offset": pose.offset.to_array(), "offset_len": pose.offset.length(),
                        "rotation": pose.rotation.to_array(),
                        "first_key_offset": c.keys.first().map(|k| k.offset),
                        "first_key_t": c.keys.first().map(|k| k.t),
                        "last_key_offset": c.keys.last().map(|k| k.offset),
                        "first_key_turn": c.keys.first().map(|k| k.turn),
                        "last_key_turn": c.keys.last().map(|k| k.turn),
                        "keys_sorted": c.keys.windows(2).all(|w| w[0].t <= w[1].t),
                        "all_keys_finite": c.keys.iter().all(|k| k.t.is_finite() && k.offset.iter().all(|v| v.is_finite())),
                        "max_key_offset_len": c.keys.iter().map(|k| glam::Vec3::from(k.offset).length()).fold(0.0f32, f32::max),
                        "keys_within_duration": c.keys.iter().all(|k| k.t <= c.duration + 1e-4),
                    })
                }
                None => json!({"found": false}),
            });
        }
        if let Request::ClipsProbe { clip, t, moving_item_sway } = &request {
            use crate::player::viewmodel::clips;
            if let Some(on) = moving_item_sway {
                crate::comfort::set_moving_item_sway(*on);
            }
            let sway = crate::comfort::moving_item_sway();
            let clip_info = |c: &clips::Clip, sample_t: Option<f32>| {
                let at = sample_t.filter(|v| v.is_finite()).unwrap_or(c.duration * 0.5);
                let pose = c.sample(at);
                json!({
                    "duration": c.duration, "looped": c.looped, "impact": c.impact, "keys": c.keys.len(),
                    "sample_t": at, "offset": pose.offset.to_array(), "offset_len": pose.offset.length(),
                    "rotation": pose.rotation.to_array(),
                })
            };
            let walk = clips::move_clip(false).map(|c| clip_info(c, *t));
            let sprint = clips::move_clip(true).map(|c| clip_info(c, *t));
            let selected = clip.as_deref().map(|name| {
                let found = match name {
                    "walk" => clips::move_clip(false),
                    "sprint" => clips::move_clip(true),
                    other => clips::Name::parse(other).map(clips::Name::clip),
                };
                found.map_or(Value::Null, |c| clip_info(c, *t))
            });
            let live_pose = player.viewmodel.pose(clips::MeleeStyle::Weapon);
            return Ok(json!({
                "moving_item_sway": sway, "has_walk": walk.is_some(), "has_sprint": sprint.is_some(),
                "walk": walk, "sprint": sprint, "selected": selected,
                "live_pose": {"offset": live_pose.offset.to_array(), "rotation": live_pose.rotation.to_array(), "strike": live_pose.strike},
                "viewmodel_speed": player.viewmodel.speed,
            }));
        }
        if let Request::Drone { class } = &request { return Ok(world::factory::drone::class_summary(class)); }
        if let Request::GearState { gear, rate, steps } = &request {
            let protect = crate::world::factory::gear_rad_protect(gear);
            let mut dose = 0u32;
            for _ in 0..(*steps).min(100_000) { dose = engine_content::factory_defs::dose_step(dose, *rate, protect); }
            let vision = crate::world::factory::gear_vision(gear).map(|v| format!("{v:?}"));
            return Ok(json!({"gear": gear, "rad_protect_pct": protect, "vision": vision, "dose": dose}));
        }
        if let Request::WireProbe { pos, yaw, swing, seed, cases } = &request {
            use engine_netcode::scoreboard as sb;
            let (pose_bytes, pose_tag, pose_roundtrip_equal) = crate::multiplayer::pose_wire_probe(*pos, *yaw, *swing);
            let base = sb::encode(&[sb::Change::Score { id: 0, player: 1, value: 5 }]);
            let n = if *cases == 0 { 256 } else { (*cases).min(4096) };
            let (mut ok, mut err, mut panics) = (0u32, 0u32, 0u32);
            for i in 0..u64::from(n) {
                let mut z = (*seed ^ i).wrapping_add(0x9E37_79B9_7F4A_7C15);
                z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                let h = z ^ (z >> 31);
                let buf: Vec<u8> = if i % 2 == 0 {
                    let mut b = base.clone();
                    if !b.is_empty() { let at = (h % b.len() as u64) as usize; b[at] ^= ((h >> 8) as u8).max(1); }
                    b
                } else {
                    (0..(h % 64)).map(|k| (h.rotate_left(k as u32 * 5) >> 3) as u8).collect()
                };
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sb::apply_flush(&mut sb::Board::default(), &buf).is_ok()));
                match r { Ok(true) => ok += 1, Ok(false) => err += 1, Err(_) => panics += 1 }
            }
            let binary_flag = std::env::args().any(|a| a == "--net-binary-poses");
            return Ok(json!({"pose_bytes": pose_bytes, "pose_tag": pose_tag, "pose_roundtrip_equal": pose_roundtrip_equal,
                "binary_flag": binary_flag, "flush_cases": n, "flush_ok": ok, "flush_err": err, "flush_panics": panics}));
        }
        if let Request::RadWorldProbe {} = &request {
            let t = crate::world::industry::radiation::table();
            return Ok(match world.as_ref() {
                Some(w) => json!({"found": true, "enabled": w.rules.systems.enabled("radiation_decay"),
                    "tick": w.industry.radiation.tick, "sources": w.industry.radiation.sources.len(),
                    "atoms": w.industry.radiation.atoms(), "heat_mw": w.industry.heat_mw,
                    "ledger_period": t.ledger_period, "reach_cells": t.reach_cells, "safe_dose": t.safe_dose,
                    "rows": t.rows.len(),
                    "reloads": crate::world::industry::radiation::reloads(),
                    "unchanged_reloads": crate::world::industry::radiation::unchanged_reloads(),
                    "reverts": crate::world::industry::radiation::reverts()}),
                None => json!({"found": false}),
            });
        }
        if let Request::RadiationProbe { isotopes, rtg, lots, seed, tick, steps } = &request {
            use engine_sim::radiation as r;
            let irows: Vec<r::IsotopeRow> = isotopes.iter().map(|(id, h, to)| r::IsotopeRow { id: id.clone(), half_life_ticks: *h, decay_to: to.clone() }).collect();
            let rrows: Vec<r::RtgRow> = rtg.iter().map(|(i, m)| r::RtgRow { isotope: i.clone(), mw_per_lot: *m }).collect();
            let mut state: Vec<r::WasteLot> = lots.iter().take(64).map(|(i, n)| r::WasteLot { isotope: i.clone(), lots: *n }).collect();
            let before = r::rtg_milliwatts(&rrows, &state);
            let mut moved = 0u32;
            for s in 0..(*steps).min(100_000) { moved = moved.saturating_add(r::decay_step(&irows, &mut state, *seed, tick.saturating_add(s as u64))); }
            let after = r::rtg_milliwatts(&rrows, &state);
            let out: Vec<serde_json::Value> = state.iter().map(|l| json!({"isotope": l.isotope, "lots": l.lots})).collect();
            return Ok(json!({"moved": moved, "lots": out, "rtg_mw_before": before, "rtg_mw_after": after, "steps": steps}));
        }
        if let Request::NavObserve = &request {
            return Ok(match world.as_ref() {
                Some(w) => w.adventure.nav_observe(w),
                None => json!({"error": "no world"}),
            });
        }
        if let Request::Route = &request { return Ok(crate::perf::route::observe(world.as_ref().map(|w| w.chunks.len()))); }
        if let Request::DescriptionProbe { word, text, nouns, roll } = &request {
            use engine_content::descriptions as d;
            let ns: Vec<&str> = nouns.iter().map(String::as_str).collect();
            let verb = d::canonical_verb(word);
            let parsed = d::parse_command(text, &ns).map(|(v, n)| json!({"verb": v, "noun": n}));
            let lm = d::landmark_template(*roll).map(|t| json!({"name": t.name, "history": t.history, "function": t.function}));
            return Ok(json!({
                "word": word, "verb": verb,
                "transitivity": verb.and_then(d::verb_transitivity).map(|t| format!("{t:?}")),
                "function": verb.and_then(d::verb_function),
                "parsed": parsed, "roll": roll, "landmark": lm,
                "landmark_text": d::landmark_text(*roll), "landmark_total": d::landmark_count(),
            }));
        }
        if let Request::PrepState { input, tool, heated } = &request {
            use crate::world::stations::prep as prep_mod;
            let tool_item = prep_mod::PREP.rows.iter().flat_map(|r| r.tools.iter()).find(|t| format!("{t:?}") == *tool).copied();
            let resolved = if input.is_empty() { Value::Null } else {
                prep_mod::PREP.rows.iter().map(|r| r.input).find(|i| format!("{i:?}") == *input)
                    .and_then(|i| prep_mod::resolve(i, tool_item, *heated))
                    .map(|r| json!({"output": format!("{:?}", r.output), "count": r.count, "heat": r.heat}))
                    .unwrap_or(Value::Null)
            };
            let cooking = world.as_ref().map(|w| w.rules.systems.enabled("cooking"));
            // Same cause try_prep would report, without touching inventory.
            let block = if input.is_empty() { Value::Null } else {
                let item = prep_mod::PREP.rows.iter().map(|r| r.input).find(|i| format!("{i:?}") == *input);
                let cause = match item {
                    _ if cooking == Some(false) => Some(prep_mod::PrepBlock::Disabled),
                    None => Some(prep_mod::PrepBlock::NoRecipe),
                    Some(i) if prep_mod::resolve(i, tool_item, *heated).is_some() => None,
                    Some(i) if !*heated && prep_mod::resolve(i, tool_item, true).is_some() => Some(prep_mod::PrepBlock::NeedsHeat),
                    Some(_) => Some(prep_mod::PrepBlock::NoRecipe),
                };
                cause.map(|c| json!(c.message())).unwrap_or(Value::Null)
            };
            let rows: Vec<Value> = crate::world::stations::prep::PREP.rows.iter()
                .filter(|r| input.is_empty() || format!("{:?}", r.input).contains(input.as_str()))
                .take(40)
                .map(|r| json!({"input": format!("{:?}", r.input), "tools": r.tools.iter().map(|t| format!("{t:?}")).collect::<Vec<_>>(),
                    "heat": r.heat, "output": format!("{:?}", r.output), "count": r.count}))
                .collect();
            return Ok(json!({"cooking_enabled": cooking, "total": crate::world::stations::prep::PREP.rows.len(), "matched": rows.len(),
                "heated_rows": crate::world::stations::prep::PREP.rows.iter().filter(|r| r.heat).count(), "resolved": resolved, "block": block, "rows": rows}));
        }
        if let Request::Observe { filter, owner } = &request {
            use engine_content::FieldActor::{Body, Mob, Player, Projectile};
            let f = filter.unwrap_or_default();
            let allows = |a| engine_content::field_filter_allows(&f, a, *owner);
            let profile = if crate::BENCHMARK_PROFILE_INTEGRATED.load(std::sync::atomic::Ordering::Relaxed) { "integrated" } else { "default" };
            let full_profile = profile == "integrated" && crate::low_spec::bench_full_profile();
            return Ok(json!({"benchmark_profile":profile,"benchmark_full_profile":full_profile,"field_filter":{"open":f.is_open(),
                "allows":{"body":allows(Body),"mob":allows(Mob),"player":allows(Player),"projectile":allows(Projectile)}},
                "materials":engine_content::MATERIAL_TABLE.len(),
                "render":{"terrain_prepass":crate::render::terrain_prepass() as u8,"integrated_gpu":crate::render::integrated_gpu()}}));
        }
        if let Request::SidesProbe { position, face, role, channel } = &request {
            use crate::world::factory::sides as sd;
            let Some(w) = world else { return Err("sides_probe needs a world".into()) };
            let at = glam::IVec3::from_array(*position);
            let mut changed = false;
            if let (Some(f), Some(r)) = (face, role) { changed = sd::set_face(w, at, *f, *r); }
            if let (Some(f), Some(c)) = (face, channel) {
                changed |= w.factory.nodes.get_mut(&at).is_some_and(|n| sd::select_channel(n, *f, *c));
            }
            let Some(n) = w.factory.nodes.get(&at) else { return Ok(json!({"found": false, "changed": changed})) };
            let faces: Vec<Value> = (0..6).map(|i| json!({"name": sd::FACE_NAME[i], "role": sd::ROLE_NAME[sd::role(n, i) as usize],
                "channel": sd::channel(n, i), "sorter_locked": sd::sorter_locked(n, i),
                "in_blocked": sd::face_block_reason(n, i, false), "out_blocked": sd::face_block_reason(n, i, true),
                "side_open": w.factory.side_open(at, i)})).collect();
            return Ok(json!({"found": true, "changed": changed, "conduit": n.kind.conduit(), "target_bits": n.target as u32, "faces_bits": n.faces, "faces": faces}));
        }
        if let Request::FactoryAct { position, act } = &request {
            let Some(w) = world else { return Err("factory_act needs a world".into()) };
            let at = glam::IVec3::from_array(*position);
            let acted = match act.as_str() {
                "quick_stack" => { crate::world::factory::action(w, at.as_vec3(), crate::world::factory::Action::QuickStack(at)); true }
                "collect" => { crate::world::factory::action(w, at.as_vec3(), crate::world::factory::Action::Collect(at)); true }
                _ => false,
            };
            let storage = w.factory.nodes.values().filter(|n| n.kind == crate::world::factory::Kind::Storage).count();
            return Ok(json!({"acted": acted, "message": w.expedition.message, "nodes": w.factory.nodes.len(), "storage_nodes": storage}));
        }
        if let Request::PowerBalance { steps, output } = &request {
            use crate::world::factory::power as p;
            return Ok(json!({
                "machine_steps": p::machine_steps(steps.unwrap_or(10)),
                "generator_output": p::generator_output(output.unwrap_or(100)),
                "cable_capacity": [p::cable_capacity(0), p::cable_capacity(1), p::cable_capacity(2)],
                "cable_loss_permille": [p::cable_loss_permille(0), p::cable_loss_permille(1), p::cable_loss_permille(2)],
                "transformer_rate": [p::transformer_rate(0), p::transformer_rate(1), p::transformer_rate(2)],
                "battery_capacity": [p::battery_capacity(0), p::battery_capacity(1), p::battery_capacity(2)],
                "battery_rate": [p::battery_rate(0), p::battery_rate(1), p::battery_rate(2)],
                "transformer_loss_permille": p::TRANSFORMER_LOSS_PERMILLE,
                "machine_steps_per_100": p::machine_steps(100),
                "flux_for_100_units": p::units_to_flux(100),
                "bridge_mode": p::BRIDGE_MODE,
                "flux_for_1_unit": p::units_to_flux(1),
                "flux_for_10_units": p::units_to_flux(10),
                "flux_for_1000_units": p::units_to_flux(1000),
                "transformer_loss_per_1000": 1000u32 * p::TRANSFORMER_LOSS_PERMILLE / 1000,
                "flux_per_unit_roundtrip":p::flux_to_units(p::units_to_flux(output.unwrap_or(100)))
            }));
        }
        if let Request::Overview { seed } = &request {
            use world::factory::overview as ov;
            let Some(w) = world.as_ref() else { return Err("Load a world first".to_string()); };
            let seed = seed.unwrap_or(w.seed as u64);
            let cap = |s: String| -> String { s.chars().take(160).collect() };
            let examples_total = ov::primer_examples().len();
            let gate_routes_total = ov::gate_routes().len();
            let examples: Vec<Value> = ov::primer_examples().into_iter().take(8).map(|e| json!({
                "title": cap(e.title), "layout": cap(e.layout), "status": cap(e.status), "cause": cap(e.cause), "next": cap(e.next)
            })).collect();
            let gate_routes: Vec<Value> = ov::gate_routes().into_iter().take(8).map(|g| json!({
                "gate": cap(g.gate),
                "routes": g.routes.into_iter().take(8).map(|r| json!({"class": cap(r.class), "how": cap(r.how)})).collect::<Vec<_>>()
            })).collect();
            return Ok(json!({
                "seed": seed,
                "examples": examples,
                "examples_total": examples_total,
                "gate_routes_total": gate_routes_total,
                "primer_live": ov::primer_live(w).map(cap),
                "primer_text": ov::primer_text(seed).map(cap),
                "gate_routes": gate_routes,
                "gate_route_text": ov::gate_route_text(seed).map(cap)
            }));
        }
        if let Request::AltarCheck { tier, origin, size, pieces } = &request {
            let tier = tier.unwrap_or(1);
            let o = origin.unwrap_or([0, 0, 0]);
            let size = size.unwrap_or(1).clamp(1, 64);
            let overlay: Vec<(glam::IVec3, String)> = pieces.iter().take(256).map(|(x, y, z, s)| (glam::IVec3::new(*x, *y, *z), s.clone())).collect();
            let wref = world.as_ref();
            let missing = world::factory::multiblock::altar_tier_check(tier, glam::IVec3::from_array(o), size, |p| {
                if let Some((_, s)) = overlay.iter().find(|(c, _)| *c == p) { return Some(s.clone()); }
                wref.and_then(|w| w.factory.nodes.get(&p)).map(|n| format!("{:?}", n.kind).to_lowercase())
            });
            let (cost, burst) = world::factory::multiblock::altar_upgrade(tier);
            return Ok(json!({
                "tier": tier,
                "complete": missing.is_none(),
                "missing_cell": missing.as_ref().map(|(p, _)| p.to_array()),
                "missing_piece": missing.as_ref().map(|(_, s)| s.clone()),
                "rune_cost": cost,
                "damage_mul": burst.damage_mul,
                "extra_pellets": burst.extra_pellets
            }));
        }
        if let Request::SignalObserve { nodes, inputs, steps, start } = &request {
            let n = steps.unwrap_or(1).clamp(1, 256);
            let start = start.unwrap_or(0);
            return match world::factory::signal::observe_rows(nodes, inputs, n, start) {
                Ok((outputs, trace)) => Ok(json!({"outputs": outputs, "trace_last": trace, "steps": n, "start": start, "node_count": nodes.len()})),
                Err(e) => Err(format!("signal graph rejected: {e:?}")),
            };
        }
        if let Request::FieldEmitter { seed, cell, one_in, radius } = &request {
            use crate::world::factory::field_emitter as fe;
            let seed = seed.unwrap_or_else(|| world.as_ref().map_or(0, |w| w.seed as u64));
            let one_in = one_in.unwrap_or(64);
            let mut shell = Vec::new();
            let complete = fe::surface_cells(fe::FieldShape::Sphere(radius.unwrap_or(4.0).clamp(0.0, 16.0)), &mut shell, engine_core::time::UnitBudget { quota: 512 });
            return Ok(json!({"seed": seed, "one_in": one_in, "strength": fe::node_candidate(seed, *cell, one_in), "shell_cells": shell.len(), "shell_complete": complete}));
        }
        if let Request::ModeratorProbe { waters } = &request {
            let w: Vec<u32> = waters.iter().take(32).map(|&x| world::factory::moderator_weight(x)).collect();
            return Ok(json!({"weights":w,"sum":w.iter().sum::<u32>()}));
        }
        if let Request::BiomeVariantProbe { family } = &request {
            let table = engine_content::biomes::biome_table();
            let mut rows: Vec<Value> = Vec::new();
            for f in table.families.iter().filter(|f| family.as_deref().map_or(true, |id| id == f.id)) {
                for v in &f.variants {
                    if rows.len() >= 24 { break; }
                    rows.push(json!({"family":f.id,"id":v.id,"weight":v.weight,"plants":v.plants,"plant_cover":v.plant_cover,
                        "surface":v.surface,"apron":v.structure_palette}));
                }
            }
            return Ok(json!({"family_count":table.families.len(),"variant_count":rows.len(),"variants":rows,
                "gate":engine_content::biomes::biome_table().families.len()}));
        }
        if let Request::SiteProbe { site, seed, cells } = &request {
            let all = engine_content::sites::sites();
            let rows: Vec<Value> = all.iter().filter(|s| site.as_deref().map_or(true, |id| id == s.id)).take(16).map(|s| {
                let rolls: Vec<bool> = cells.iter().take(32).map(|&(cx, cz)| engine_content::sites::site_in_cell(s, *seed, cx, cz)).collect();
                json!({"id":s.id,"gate":s.gate,"biomes":s.biomes,"spacing_chunks":s.spacing_chunks,"rooms":s.rooms.len(),
                    "spawner_rooms":s.rooms.iter().filter(|r| r.spawner).count(),"levels":s.levels,"room_budget":s.room_budget,
                    "max_per_world":s.max_per_world,"min_depth_m":s.min_depth_m,"portal_frame_slots":s.portal_frame_slots,
                    "level_plan":engine_content::sites::level_plan(s, *seed),"rolls":rolls,
                    "portal_frame_filled_pct":s.portal_frame_filled_pct,
                    "frames_filled":cells.iter().take(32).map(|&(cx, cz)| engine_content::sites::portal_frames(s, *seed, cx, cz).iter().filter(|&&f| f).count() as u32).collect::<Vec<u32>>(),
                    "capped_count":engine_content::sites::capped_cells(s, *seed, 64).len()})
            }).collect();
            return Ok(json!({"site_count":all.len(),"sites":rows}));
        }
        if let Request::ContentProbe { displays, reactor, reactor_ticks, cooled } = &request {
            use engine_content::{Accident, LaserReactorState, ReactorPhase};
            let specs: Vec<Value> = displays.iter().take(16).map(|b| match engine_content::display_spec(b) {
                Some(d) => json!({"block":d.block,"w":d.w,"h":d.h,"palette":d.palette,"max_writes_per_step":d.max_writes_per_step}),
                None => json!({"block":b,"spec":null}),
            }).collect();
            let run = reactor.as_ref().map(|def| {
                let mut st = LaserReactorState { phase: ReactorPhase::Ignite, tick: 0, heat_k: 0.0 };
                let (mut energy, mut accidents) = (0u64, Vec::<String>::new());
                for _ in 0..(*reactor_ticks).min(5000) {
                    let (e, a) = def.step(&mut st, *cooled);
                    energy += u64::from(e);
                    if a != Accident::None && accidents.len() < 8 { accidents.push(format!("{a:?}")); }
                }
                json!({"energy_j":energy,"accidents":accidents,"phase":format!("{:?}", st.phase),"tick":st.tick,"heat_k":st.heat_k})
            }).unwrap_or(Value::Null);
            return Ok(json!({"pack_hash":world::inventory::datapack::pack_hash(),"displays":specs,"reactor":run}));
        }
        if let Request::BiomeProbe { seeds } = &request {
            let wrecks: Vec<Value> = seeds.iter().take(16).map(|&s| match engine_content::biomes::wreck_cargo_for(s) {
                Some((c, stacks, mass)) => json!({"seed":s,"id":c.id,"owner":c.owner,"salvage_claim":c.salvage_claim,
                    "mass":mass,"stacks":stacks.iter().map(|(i, n)| json!([i, n])).collect::<Vec<_>>()}),
                None => json!({"seed":s,"id":null}),
            }).collect();
            return Ok(json!({"wreck_table_rows":engine_content::biomes::wreck_cargo_table().len(),
                "biome_families":engine_content::biomes::biome_table().families.len(),"wrecks":wrecks}));
        }
        if let Request::PileProbe { heat, fuel, water, energy, adjacent, ticks, drain_to } = &request {
            use world::factory::pile;
            let mut n = world::factory::Node::new(world::factory::Kind::Generator);
            n.mode = 1;
            n.enabled = true;
            n.progress = (*heat).min(pile::MAX_HEAT);
            n.input[pile::FUEL] = (*fuel).min(4096);
            n.water = (*water).min(1 << 20);
            n.energy = (*energy).min(2000);
            let mut last = None;
            let mut melted = false;
            let mut melt_tick: Option<u32> = None;
            let mut ticks_run = 0u32;
            for i in 0..(*ticks).min(4000) {
                if let Some(d) = drain_to { n.energy = n.energy.min(*d); }
                let o = pile::step_adjacent(&mut n, (*adjacent).min(4));
                ticks_run = i + 1;
                melted |= o == pile::Outcome::Meltdown;
                last = Some(o);
                if o == pile::Outcome::Meltdown { melt_tick = Some(i); break; }
            }
            let r = pile::readout(&n);
            return Ok(json!({"heat":n.progress,"max_heat":pile::MAX_HEAT,"warn_heat":pile::WARN_HEAT,"fuel":n.input[pile::FUEL],
                "burn":n.burn,"energy":n.energy,"water":n.water,"steam":n.exhaust[crate::world::industry::STEAM],
                "enabled":n.enabled,"melted_down":melted,"ticks_run":ticks_run,"melt_tick":melt_tick,"breached":pile::breach_on_meltdown(&n),
                "status":if melted { pile::Outcome::Meltdown.status() } else { last.map_or("none", pile::Outcome::status) },
                "rod_insertion":pile::rod_insertion(&n),"cooling_mode":pile::cooling_mode(&n),
                "ports":{"power":pile::power_port(&n),"temperature":pile::temperature_port(&n),"steam":pile::steam_port(&n),
                    "readout_temperature":r.temperature,"readout_fuel":r.fuel,"readout_coolant":r.coolant,"coolant_lost":r.coolant_lost}}));
        }
        if let Request::IndustryConfig = &request {
            return Ok(crate::world::industry::config::snapshot());
        }
        if let Request::SaveState = &request {
            return Ok(world::storage::SaveService::new().json_state());
        }
        if let Request::SpellProbe { ids } = &request {
            use crate::world::adventure::spell_defs as sd;
            let ids = &ids[..ids.len().min(32)];
            let b = |m: engine_content::spells::BurstMod| json!({"damage_mul":m.damage_mul,"speed_mul":m.speed_mul,"spread_add":m.spread_add,"extra_pellets":m.extra_pellets});
            let spells: Vec<_> = ids.iter().map(|&id| match sd::def(id) {
                Some(d) => json!({"id":id,"found":true,"element":d.element.map(|e| format!("{e:?}")),"burst":b(d.burst)}),
                None => json!({"id":id,"found":false,"element":null,"burst":null}),
            }).collect();
            return Ok(json!({"spells":spells,"stacked":b(sd::stacked_burst(ids))}));
        }
        if let Request::ClimateProbe { planet, height_m } = &request {
            let id = if planet.is_empty() { "home" } else { planet.as_str() };
            let p = engine_content::climate::planet(id).ok_or(format!("No planet {id}"))?;
            return Ok(json!({"id":p.id,"gravity_ms2":p.gravity_ms2,"surface_pressure_kpa":p.surface_pressure_kpa,"surface_temp_k":p.surface_temp_k,
                "lapse_k_per_km":p.lapse_k_per_km,"tropopause_m":p.tropopause_m,"molar_mass_g_per_mol":p.molar_mass_g_per_mol,"face_edge_m":p.face_edge_m,
                "day_length_s":p.day_length_s,"radiation":p.radiation,"mana":p.mana,"magnetic":p.magnetic,
                "height_m":height_m,"temp_k":p.temp_at(*height_m),"pressure_kpa":p.pressure_at(*height_m)}));
        }
        if let Request::ClimateField { x, y, z } = &request {
            let Some(w) = world.as_deref() else { return Err("No world loaded".into()) };
            let p = glam::IVec3::new(*x, y.unwrap_or(64), *z);
            let s = w.sandbox.climate.season_at(p);
            return Ok(json!({"position":[p.x,p.y,p.z],"mean_c":w.sandbox.climate.mean_c(p),"has_season":s.is_some(),
                "season_mean_c":s.map(|s| s.mean_c),"swing_c":s.map(|s| s.swing_c),"hemisphere":s.map(|s| s.hemisphere),"day_index":w.sandbox.climate.day_index()}));
        }
        if let Request::LandShareProbe { samples } = &request {
            let Some(w) = world.as_deref() else { return Err("No world loaded".into()) };
            let cfg = w.sample_config();
            let n = samples.unwrap_or(256).clamp(1, 1024);
            let golden = std::f64::consts::PI * (3.0 - 5.0_f64.sqrt());
            let vm = f64::from(cfg.voxel_meters());
            let mut land = 0u32;
            let mut deep = 0.0f64;
            let mut deepest = 0.0f64;
            let (mut lo, mut hi, mut sum) = (f64::INFINITY, f64::NEG_INFINITY, 0.0f64);
            for i in 0..n {
                let y = 1.0 - 2.0 * (f64::from(i) + 0.5) / f64::from(n);
                let r = (1.0 - y * y).max(0.0).sqrt();
                let a = golden * f64::from(i);
                let dir = glam::DVec3::new(r * a.cos(), y, r * a.sin());
                let p = engine_core::cube_sphere::atlas::from_body(dir * engine_core::cube_sphere::atlas::RADIUS_M);
                let (_, _, g) = engine_worldgen::planetary::orbital_surface(&cfg, (p.x / vm).floor() as i32, (p.z / vm).floor() as i32, 64.0);
                if !g.water_m.is_some_and(|wm| wm > g.top_m) { land += 1; } else if let Some(wm) = g.water_m { deep += f64::from(wm - g.top_m); deepest = deepest.max(f64::from(wm - g.top_m)); }
                let t = f64::from(g.top_m);
                lo = lo.min(t);
                hi = hi.max(t);
                sum += t;
            }
            return Ok(json!({"samples":n,"land":land,"land_share":f64::from(land) / f64::from(n),
                "top_min_m":lo,"top_max_m":hi,"top_mean_m":sum / f64::from(n),"relief_m":hi - lo,
                "ocean":n - land,"ocean_share":f64::from(n - land) / f64::from(n),
                "ocean_max_depth_m":deepest,"ocean_depth_sum_m":deep,
                "ocean_mean_depth_m":if n > land { deep / f64::from(n - land) } else { 0.0 }}));
        }
        if let Request::PlanetTerrainProbe { radius_m, step_m, x, z, seed, generator, baseline, ribs_ab, rotation_ab, ledges_ab, joints_ab, fault_bench_ab, cap_snap_ab, facing_ab, fault_recess_ab, bed_incision_ab, strike_incision_ab, water_gap_ab, soft_recess_ab, knickpoints_ab, scarp_asym_ab, fold_plunge_ab, foothill_bridge_ab, bed_cycle_ab, bed_thickness_ab, undercut_ab,drag_folds_ab, bed_resistance_ab, fine_partings_ab, dip_joints_ab, boudinage_ledges_ab, restraining_pushups_ab, detachment_core_ab, domino_blocks_ab, overturned_limbs_ab, oblique_ramps_ab,inverted_buttress_ab, en_echelon_folds_ab, fine_steps_ab, thrust_asym_ab, ramp_flat_ab, pop_up_wedge_ab, crestal_grabens_ab, duplex_horses_ab, monocline_ab, backthrust_ab, relay_ramp_ab, unconformity_cap_ab, rollover_faults_ab, thrust_window_ab, piercement_domes_ab, triangle_zone_ab, fault_propagation_ab, klippe_outliers_ab, flatiron_facets_ab, flatiron_fold_facets_ab, parasitic_folds_ab, breached_anticline_ab,chevron_hinges_ab, tear_faults_ab, kink_bands_ab, imbricate_splay_ab, listric_rollover_ab, box_folds_ab, scarp_notches_ab, scarp_contrast_notches_ab,bed_thickness_warp_ab,micro_ledges_ab, slump_steps_ab, joint_clefts_ab, glacial_whalebacks_ab, cross_fold_ab, fault_throw_ab, interbed_ledge_ab, perched_synclines_ab, flower_structures_ab, axial_cleavage_ab, seek_low_hill } = &request {
            let cfg = match seed {
                Some(seed) => engine_voxel::WorldSampleConfig {
                    generator_version: generator.unwrap_or(engine_voxel::CURRENT_GENERATOR_VERSION),
                    seed: *seed, world_type: engine_voxel::WorldType::Planet,
                    voxel_scale: engine_core::VoxelScalePreset::OneMeter, planet: None,
                },
                None => {
                    let Some(w) = world.as_deref() else { return Err("No world loaded".into()) };
                    w.sample_config()
                }
            };
            if !cfg.is_planet() { return Err("Planet terrain probe needs a Planet world".into()) }
            let sought = if *seek_low_hill { engine_worldgen::planetary::low_hill_pose(&cfg, *x, *z) } else { None };
            let (px, pz) = sought.unwrap_or((*x, *z));
            let (x, z) = (&px, &pz);
            let radius = radius_m.unwrap_or(64).clamp(64, 512);
            let step = step_m.unwrap_or(4).clamp(2, 16);
            let vm = cfg.voxel_meters().max(0.01);
            let rv = ((radius as f32 / vm).round() as i32).max(1);
            let sv = ((step as f32 / vm).round() as i32).max(1);
            let p = engine_worldgen::planetary::terrain_probe(&cfg, *x, *z, rv, sv);
            let mut reply = json!({"position":[x,z],"radius_m":radius,"step_m":step,"samples":p.samples,
                "scratch":seed.is_some(),"generator":cfg.generator_version,
                "riser_fraction":p.riser_fraction,"drainage_density":p.drainage_density,
                "exposed_bed_variety":p.exposed_bed_variety,"median_slope":p.median_slope,
                "single_bed_risers":p.single_bed_risers,"face_bands":p.face_bands,
                "ledge_column_share":p.ledge_column_share,
                "joint_stepped_benches":p.joint_stepped_benches,"rib_column_share":p.rib_column_share,
                "marker_bed_hits":p.marker_bed_hits,
                "scarp_samples":p.scarp_samples,"scarp_bare_fraction":p.scarp_bare_fraction});
            if *ribs_ab {
                reply["ribs_ab"] = match engine_worldgen::planetary::rib_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"face_bands":t.face_bands,
                            "rib_column_share":t.rib_column_share,"low_hill_riser_fraction":t.low_hill_riser_fraction,
                            "low_hill_bed_variety":t.low_hill_bed_variety});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "face_bands":on.face_bands - off.face_bands,
                            "low_hill_riser_fraction":on.low_hill_riser_fraction - off.low_hill_riser_fraction,
                            "identical":on == off}})
                    }
                };
            }
            if *rotation_ab {
                reply["rotation_ab"] = match engine_worldgen::planetary::rotation_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on, (rx, rz))) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"face_bands":t.face_bands,
                            "single_bed_risers":t.single_bed_risers});
                        json!({"applies":true,"centre":[rx, rz],"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "face_bands":on.face_bands - off.face_bands,
                            "identical":on == off}})
                    }
                };
            }
            if *ledges_ab {
                reply["ledges_ab"] = match engine_worldgen::planetary::ledges_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on, (lx, lz))) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"low_hill_samples":t.low_hill_samples,
                            "low_hill_riser_fraction":t.low_hill_riser_fraction,"low_hill_bed_variety":t.low_hill_bed_variety,
                            "riser_fraction":t.riser_fraction,"exposed_bed_variety":t.exposed_bed_variety,
                            "high_columns":t.high_columns,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"centre":[lx, lz],"off":s(&off),"on":s(&on),"delta":{
                            "low_hill_riser_fraction":on.low_hill_riser_fraction - off.low_hill_riser_fraction,
                            "low_hill_bed_variety":i64::from(on.low_hill_bed_variety) - i64::from(off.low_hill_bed_variety),
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "high_identical":on.high_columns == off.high_columns && on.high_digest == off.high_digest,
                            "identical":on == off}})
                    }
                };
            }
            if *joints_ab {
                reply["joints_ab"] = match engine_worldgen::planetary::joints_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"face_bands":t.face_bands,
                            "joint_stepped_benches":t.joint_stepped_benches});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "face_bands":on.face_bands - off.face_bands,
                            "joint_stepped_benches":i64::from(on.joint_stepped_benches) - i64::from(off.joint_stepped_benches),
                            "identical":on == off}})
                    }
                };
            }
            if *fault_bench_ab {
                reply["fault_bench_ab"] = match engine_worldgen::planetary::fault_bench_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"face_bands":t.face_bands,
                            "high_columns":t.high_columns,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "face_bands":on.face_bands - off.face_bands,
                            "identical":on == off}})
                    }
                };
            }
            if *cap_snap_ab {
                reply["cap_snap_ab"] = match engine_worldgen::planetary::cap_snap_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "resistant_cap_benches":t.resistant_cap_benches,
                            "single_bed_risers":t.single_bed_risers,"face_bands":t.face_bands});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "resistant_cap_benches":on.resistant_cap_benches - off.resistant_cap_benches,
                            "single_bed_risers":on.single_bed_risers - off.single_bed_risers,
                            "identical":on == off}})
                    }
                };
            }
            if *facing_ab {
                reply["facing_ab"] = match engine_worldgen::planetary::facing_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "scarp_samples":t.scarp_samples,"face_bands":t.face_bands,
                            "single_bed_risers":t.single_bed_risers});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "face_bands":on.face_bands - off.face_bands,
                            "single_bed_risers":on.single_bed_risers - off.single_bed_risers,
                            "identical":on == off}})
                    }
                };
            }
            if *fault_recess_ab {
                reply["fault_recess_ab"] = match engine_worldgen::planetary::fault_recess_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "drainage_density":t.drainage_density,"low_hill_riser_fraction":t.low_hill_riser_fraction,
                            "fault_recess_samples":t.fault_recess_samples});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "drainage_density":on.drainage_density - off.drainage_density,
                            "low_hill_riser_fraction":on.low_hill_riser_fraction - off.low_hill_riser_fraction,
                            "fault_recess_samples":i64::from(on.fault_recess_samples) - i64::from(off.fault_recess_samples),
                            "identical":on == off}})
                    }
                };
            }
            if *soft_recess_ab {
                reply["soft_recess_ab"] = match engine_worldgen::planetary::soft_recess_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false,"switch_on":engine_worldgen::planetary::tilted_soft_recess_on()}),
                    Some((off, on, (ccx, ccz))) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "drainage_density":t.drainage_density,"low_hill_riser_fraction":t.low_hill_riser_fraction,
                            "soft_recess_samples":t.soft_recess_samples,
                            "high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"centre":[ccx, ccz],
                            "switch_on":engine_worldgen::planetary::tilted_soft_recess_on(),
                            "high_digest_changed":on.high_digest != off.high_digest,
                            "off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "drainage_density":on.drainage_density - off.drainage_density,
                            "low_hill_riser_fraction":on.low_hill_riser_fraction - off.low_hill_riser_fraction,
                            "soft_recess_samples":i64::from(on.soft_recess_samples) - i64::from(off.soft_recess_samples),
                            "identical":on == off}})
                    }
                };
            }
            if *knickpoints_ab {
                reply["knickpoints_ab"] = match engine_worldgen::planetary::knickpoints_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on, (ccx, ccz))) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "low_hill_riser_fraction":t.low_hill_riser_fraction,
                            "contact_riser_share":t.contact_riser_share,
                            "contact_bench_samples":t.contact_bench_samples,
                            "contact_riser_samples":t.contact_riser_samples,
                            "low_hill_samples":t.low_hill_samples,
                            "micro_step_density":t.micro_step_density,
                            "high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"centre":[ccx, ccz],
                            "high_digest_changed":on.high_digest != off.high_digest,
                            "contact_riser_samples_delta":i64::from(on.contact_riser_samples) - i64::from(off.contact_riser_samples),
                            "micro_step_density_delta":on.micro_step_density - off.micro_step_density,
                            "off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "low_hill_riser_fraction":on.low_hill_riser_fraction - off.low_hill_riser_fraction,
                            "contact_riser_share":on.contact_riser_share - off.contact_riser_share,
                            "identical":on == off}})
                    }
                };
            }
            if *scarp_asym_ab {
                reply["scarp_asym_ab"] = match engine_worldgen::planetary::scarp_asymmetry_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on, (scarp, dip))) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"single_bed_risers":t.single_bed_risers,
                            "high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"off":s(&off),"on":s(&on),
                            "scarp_samples":scarp,"dip_samples":dip,"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "single_bed_risers":on.single_bed_risers - off.single_bed_risers,
                            "identical":on == off}})
                    }
                };
            }
            if *drag_folds_ab {
                reply["drag_folds_ab"] = match engine_worldgen::planetary::drag_folds_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *bed_resistance_ab {
                reply["bed_resistance_ab"] = match engine_worldgen::planetary::bed_resistance_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *dip_joints_ab {
                reply["dip_joints_ab"] = match engine_worldgen::planetary::dip_joints_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest),
                            "joint_stepped_benches":t.joint_stepped_benches,
                            "dip_notch":{"benches":t.dip_notch.benches,"in_band":t.dip_notch.in_band,
                                "tall":t.dip_notch.tall,"cut":t.dip_notch.cut,
                                "riser_max_m":f64::from(t.dip_notch.riser_max_dm) / 10.0}});
                        // Terrain identity ignores the gate tally (it differs by design).
                        let terrain = |t: &engine_worldgen::planetary::TerrainProbe| engine_worldgen::planetary::TerrainProbe {
                            dip_notch: Default::default(), ..t.clone() };
                        json!({"applies":true,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":terrain(&on) == terrain(&off)}})
                    }
                };
            }
            if *boudinage_ledges_ab {
                reply["boudinage_ledges_ab"] = match engine_worldgen::planetary::boudinage_ledges_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest),
                            "scarp_samples":t.scarp_samples,"scarp_bare_fraction":t.scarp_bare_fraction,
                            "slope_variance":t.slope_variance,"slope_skew":t.slope_skew});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "scarp_bare_fraction":on.scarp_bare_fraction - off.scarp_bare_fraction,
                            "slope_variance":on.slope_variance - off.slope_variance,
                            "identical":on == off}})
                    }
                };
            }
            if *restraining_pushups_ab {
                reply["restraining_pushups_ab"] = match engine_worldgen::planetary::restraining_pushups_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest),
                            "slope_variance":t.slope_variance});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "slope_variance":on.slope_variance - off.slope_variance,
                            "identical":on == off}})
                    }
                };
            }
            if *detachment_core_ab {
                reply["detachment_core_ab"] = match engine_worldgen::planetary::detachment_core_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *domino_blocks_ab {
                reply["domino_blocks_ab"] = match engine_worldgen::planetary::domino_blocks_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on, scarp_share)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"scarp_share":scarp_share,"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *overturned_limbs_ab {
                reply["overturned_limbs_ab"] = match engine_worldgen::planetary::overturned_limbs_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on, hinge_share)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"hinge_share":hinge_share,"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *oblique_ramps_ab {
                reply["oblique_ramps_ab"] = match engine_worldgen::planetary::oblique_ramps_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *inverted_buttress_ab {
                reply["inverted_buttress_ab"] = match engine_worldgen::planetary::inverted_buttress_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on, riser_share)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"riser_share":riser_share,"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *en_echelon_folds_ab {
                reply["en_echelon_folds_ab"] = match engine_worldgen::planetary::en_echelon_folds_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on, core_share)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"core_share":core_share,"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *fine_partings_ab {
                reply["fine_partings_ab"] = match engine_worldgen::planetary::fine_partings_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *fine_steps_ab {
                reply["fine_steps_ab"] = match engine_worldgen::planetary::fine_steps_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"micro_step_density":t.micro_step_density,
                            "high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "micro_step_density":on.micro_step_density - off.micro_step_density,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *thrust_asym_ab {
                reply["thrust_asym_ab"] = match engine_worldgen::planetary::thrust_asymmetry_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"slope_skew":t.slope_skew,
                            "high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "slope_skew":on.slope_skew - off.slope_skew,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *duplex_horses_ab {
                reply["duplex_horses_ab"] = match engine_worldgen::planetary::duplex_horses_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *monocline_ab {
                reply["monocline_ab"] = match engine_worldgen::planetary::monocline_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *backthrust_ab {
                reply["backthrust_ab"] = match engine_worldgen::planetary::backthrust_steps_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "face_bands":t.face_bands,"low_hill_riser_fraction":t.low_hill_riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"switch_on":engine_worldgen::planetary::tilted_backthrust_steps_on(),
                            "off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "face_bands":on.face_bands - off.face_bands,
                            "low_hill_riser_fraction":on.low_hill_riser_fraction - off.low_hill_riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *relay_ramp_ab {
                reply["relay_ramp_ab"] = match engine_worldgen::planetary::relay_ramp_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false,"switch_on":engine_worldgen::planetary::tilted_relay_ramp_on()}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "face_bands":t.face_bands,"low_hill_riser_fraction":t.low_hill_riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"switch_on":engine_worldgen::planetary::tilted_relay_ramp_on(),
                            "off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "face_bands":on.face_bands - off.face_bands,
                            "low_hill_riser_fraction":on.low_hill_riser_fraction - off.low_hill_riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *rollover_faults_ab {
                reply["rollover_faults_ab"] = match engine_worldgen::planetary::rollover_faults_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false,"switch_on":engine_worldgen::planetary::tilted_rollover_faults_on()}),
                    Some((off, on, centre)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "face_bands":t.face_bands,"low_hill_riser_fraction":t.low_hill_riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"switch_on":engine_worldgen::planetary::tilted_rollover_faults_on(),
                            "centre":[centre.0, centre.1],"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "face_bands":on.face_bands - off.face_bands,
                            "low_hill_riser_fraction":on.low_hill_riser_fraction - off.low_hill_riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *thrust_window_ab {
                reply["thrust_window_ab"] = match engine_worldgen::planetary::thrust_window_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false,"switch_on":engine_worldgen::planetary::tilted_thrust_window_on()}),
                    Some((off, on, windowed, deepest)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "face_bands":t.face_bands,"exposed_bed_variety":t.exposed_bed_variety,
                            "high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"switch_on":engine_worldgen::planetary::tilted_thrust_window_on(),
                            "windowed_evaluations":windowed,
                            "deepest_window_drop_m":deepest,
                            "off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "face_bands":on.face_bands - off.face_bands,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *piercement_domes_ab {
                reply["piercement_domes_ab"] = match engine_worldgen::planetary::piercement_domes_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false,"switch_on":engine_worldgen::planetary::tilted_piercement_domes_on()}),
                    Some((off, on, domed)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "face_bands":t.face_bands,"exposed_bed_variety":t.exposed_bed_variety,
                            "high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"switch_on":engine_worldgen::planetary::tilted_piercement_domes_on(),
                            "domed_evaluations":domed,"grid_hit_dome":domed > 0,
                            "off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "face_bands":on.face_bands - off.face_bands,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *triangle_zone_ab {
                reply["triangle_zone_ab"] = match engine_worldgen::planetary::triangle_zone_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false,"switch_on":engine_worldgen::planetary::tilted_triangle_zone_on()}),
                    Some((off, on, wedged)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "face_bands":t.face_bands,"exposed_bed_variety":t.exposed_bed_variety,
                            "median_slope":t.median_slope,"slope_variance":t.slope_variance,"slope_skew":t.slope_skew,
                            "foothill_samples":t.foothill_samples,"foothill_riser_fraction":t.foothill_riser_fraction,
                            "foothill_bed_variety":t.foothill_bed_variety,
                            "high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"switch_on":engine_worldgen::planetary::tilted_triangle_zone_on(),
                            "wedged_evaluations":wedged,"grid_hit_wedge":wedged > 0,
                            "off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "median_slope":on.median_slope - off.median_slope,
                            "slope_variance":on.slope_variance - off.slope_variance,
                            "slope_skew":on.slope_skew - off.slope_skew,
                            "foothill_riser_fraction":on.foothill_riser_fraction - off.foothill_riser_fraction,
                            "foothill_bed_variety":i64::from(on.foothill_bed_variety) - i64::from(off.foothill_bed_variety),
                            "face_bands":on.face_bands - off.face_bands,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *fault_propagation_ab {
                reply["fault_propagation_ab"] = match engine_worldgen::planetary::fault_propagation_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false,"switch_on":engine_worldgen::planetary::tilted_fault_propagation_forelimb_on()}),
                    Some((off, on, steepened, centre, stage, (evals, peak))) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "face_bands":t.face_bands,"exposed_bed_variety":t.exposed_bed_variety,
                            "median_slope":t.median_slope,"slope_variance":t.slope_variance,
                            "high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"switch_on":engine_worldgen::planetary::tilted_fault_propagation_forelimb_on(),
                            "centre":[centre.0, centre.1],"search_stage":stage,
                            "steepened_evaluations":steepened,"grid_hit_forelimb":steepened > 0,
                            "forelimb_evaluations":evals,"peak_shift_m":peak,
                            "steepened_share":if evals > 0 { steepened as f64 / evals as f64 } else { 0.0 },
                            "off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "median_slope":on.median_slope - off.median_slope,
                            "face_bands":on.face_bands - off.face_bands,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *klippe_outliers_ab {
                reply["klippe_outliers_ab"] = match engine_worldgen::planetary::klippe_outliers_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false,"switch_on":engine_worldgen::planetary::tilted_klippe_outliers_on()}),
                    Some((off, on, lifted)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "face_bands":t.face_bands,"exposed_bed_variety":t.exposed_bed_variety,
                            "median_slope":t.median_slope,"slope_variance":t.slope_variance,
                            "high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"switch_on":engine_worldgen::planetary::tilted_klippe_outliers_on(),
                            "lifted_evaluations":lifted,"grid_hit_outlier":lifted > 0,
                            "off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "median_slope":on.median_slope - off.median_slope,
                            "face_bands":on.face_bands - off.face_bands,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *flower_structures_ab {
                let sweep = engine_worldgen::planetary::flower_structures_sweep(&cfg, *x, *z, rv, sv, f64::from(vm)).map(|w| json!({
                    "sites":w.sites,"sites_hit":w.sites_hit,"riser_up_sites":w.riser_up,"bed_up_sites":w.bed_up,
                    "mean_riser_delta_hit":w.mean_riser_delta_hit,"mean_bed_delta_hit":w.mean_bed_delta_hit,
                    "peak_lift_m":w.peak_lift_m,"within_bound":w.peak_lift_m <= 65.0}));
                reply["flower_structures_ab"] = match engine_worldgen::planetary::flower_structures_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false,"switch_on":engine_worldgen::planetary::tilted_flower_structures_on()}),
                    Some((off, on, lifted, peak)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "face_bands":t.face_bands,"exposed_bed_variety":t.exposed_bed_variety,
                            "median_slope":t.median_slope,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"switch_on":engine_worldgen::planetary::tilted_flower_structures_on(),
                            "lifted_evaluations":lifted,"peak_lift_m":peak,"within_bound":peak <= 65.0,"sweep":sweep,
                            "off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "median_slope":on.median_slope - off.median_slope,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *perched_synclines_ab {
                reply["perched_synclines_ab"] = match engine_worldgen::planetary::perched_synclines_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false,"switch_on":engine_worldgen::planetary::tilted_perched_synclines_on()}),
                    Some((off, on, moved, (peak_lift, peak_erosion))) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "face_bands":t.face_bands,"exposed_bed_variety":t.exposed_bed_variety,
                            "median_slope":t.median_slope,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"switch_on":engine_worldgen::planetary::tilted_perched_synclines_on(),
                            "moved_evaluations":moved,"peak_keel_lift_m":peak_lift,"peak_crest_erosion_m":peak_erosion,
                            "within_bound":peak_lift <= 36.0 && peak_erosion <= 36.0,
                            "off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "median_slope":on.median_slope - off.median_slope,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *flatiron_facets_ab {
                reply["flatiron_facets_ab"] = match engine_worldgen::planetary::flatiron_facets_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false,"switch_on":engine_worldgen::planetary::tilted_flatiron_facets_on()}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "face_bands":t.face_bands,"exposed_bed_variety":t.exposed_bed_variety,
                            "high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"switch_on":engine_worldgen::planetary::tilted_flatiron_facets_on(),
                            "off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "face_bands":on.face_bands - off.face_bands,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *flatiron_fold_facets_ab {
                reply["flatiron_fold_facets_ab"] = match engine_worldgen::planetary::flatiron_fold_facets_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false,"switch_on":engine_worldgen::planetary::tilted_flatiron_fold_facets_on()}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "face_bands":t.face_bands,"median_slope":t.median_slope,
                            "exposed_bed_variety":t.exposed_bed_variety,
                            "high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"switch_on":engine_worldgen::planetary::tilted_flatiron_fold_facets_on(),
                            "off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "face_bands":on.face_bands - off.face_bands,
                            "median_slope":on.median_slope - off.median_slope,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *parasitic_folds_ab {
                reply["parasitic_folds_ab"] = match engine_worldgen::planetary::parasitic_folds_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false,"switch_on":engine_worldgen::tilted_parasitic_folds_on()}),
                    Some((off, on, moved)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "face_bands":t.face_bands,"exposed_bed_variety":t.exposed_bed_variety,
                            "high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"switch_on":engine_worldgen::tilted_parasitic_folds_on(),
                            "moved_evaluations":moved,"grid_hit_limb":moved > 0,
                            "off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "face_bands":on.face_bands - off.face_bands,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *breached_anticline_ab {
                reply["breached_anticline_ab"] = match engine_worldgen::planetary::breached_anticline_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false,"switch_on":engine_worldgen::planetary::tilted_breached_anticline_on()}),
                    Some((off, on, breached)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "face_bands":t.face_bands,"exposed_bed_variety":t.exposed_bed_variety,
                            "high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"switch_on":engine_worldgen::planetary::tilted_breached_anticline_on(),
                            "breached_evals":breached,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "face_bands":on.face_bands - off.face_bands,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *unconformity_cap_ab {
                reply["unconformity_cap_ab"] = match engine_worldgen::planetary::unconformity_cap_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false,"switch_on":engine_worldgen::planetary::tilted_unconformity_cap_on()}),
                    Some((off, on, contact_share)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"switch_on":engine_worldgen::planetary::tilted_unconformity_cap_on(),
                            "off":s(&off),"on":s(&on),"contact_share":contact_share,"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *crestal_grabens_ab {
                reply["crestal_grabens_ab"] = match engine_worldgen::planetary::crestal_grabens_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false,"switch_on":engine_worldgen::planetary::tilted_crestal_grabens_on()}),
                    Some((off, on, centre)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"switch_on":engine_worldgen::planetary::tilted_crestal_grabens_on(),"centre":[centre.0, centre.1],"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "high_digest_changed":on.high_digest != off.high_digest,
                            "identical":on == off}})
                    }
                };
            }
            if *ramp_flat_ab {
                reply["ramp_flat_ab"] = match engine_worldgen::planetary::ramp_flat_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *pop_up_wedge_ab {
                reply["pop_up_wedge_ab"] = match engine_worldgen::planetary::pop_up_wedge_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on, centre)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"centre":[centre.0, centre.1],"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "high_digest_changed":on.high_digest != off.high_digest,
                            "identical":on == off}})
                    }
                };
            }
            if *chevron_hinges_ab {
                reply["chevron_hinges_ab"] = match engine_worldgen::planetary::chevron_hinges_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on, centre, fold_hits, search)) => {
                        // Hinges sharpen fold crests, so also report the 75-120 m
                        // foothill band where most crests outcrop.
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest),
                            "foothill_samples":t.foothill_samples,"foothill_riser_fraction":t.foothill_riser_fraction,
                            "foothill_bed_variety":t.foothill_bed_variety});
                        json!({"applies":true,"centre":[centre.0, centre.1],"fold_hits":fold_hits,"search":search,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "foothill_riser_fraction":on.foothill_riser_fraction - off.foothill_riser_fraction,
                            "foothill_bed_variety":i64::from(on.foothill_bed_variety) - i64::from(off.foothill_bed_variety),
                            "high_digest_changed":on.high_digest != off.high_digest,
                            "identical":on == off}})
                    }
                };
            }
            if *tear_faults_ab {
                reply["tear_faults_ab"] = match engine_worldgen::planetary::tear_faults_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on, centre)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"centre":[centre.0, centre.1],"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *imbricate_splay_ab {
                reply["imbricate_splay_ab"] = match engine_worldgen::planetary::imbricate_splay_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on, centre)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"centre":[centre.0, centre.1],"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "high_digest_changed":on.high_digest != off.high_digest,
                            "identical":on == off}})
                    }
                };
            }
            if *box_folds_ab {
                reply["box_folds_ab"] = match engine_worldgen::planetary::box_folds_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on, centre)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"centre":[centre.0, centre.1],"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "high_digest_changed":on.high_digest != off.high_digest,
                            "identical":on == off}})
                    }
                };
            }
            if *listric_rollover_ab {
                reply["listric_rollover_ab"] = match engine_worldgen::planetary::listric_rollover_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on, centre)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"centre":[centre.0, centre.1],"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "high_digest_changed":on.high_digest != off.high_digest,
                            "identical":on == off}})
                    }
                };
            }
            if *scarp_notches_ab {
                reply["scarp_notches_ab"] = match engine_worldgen::planetary::scarp_notches_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on, notched)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"notched":notched,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "high_digest_changed":on.high_digest != off.high_digest,
                            "identical":on == off}})
                    }
                };
            }
            if *scarp_contrast_notches_ab {
                reply["scarp_contrast_notches_ab"] = match engine_worldgen::planetary::scarp_contrast_notches_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on, notched, tally)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest)});
                        let [deepened, shallowed, unchanged, unsampled] = tally;
                        json!({"applies":true,"notched":notched,"contrast":{"deepened":deepened,"shallowed":shallowed,
                            "unchanged":unchanged,"unsampled":unsampled},"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "high_digest_changed":on.high_digest != off.high_digest,
                            "identical":on == off}})
                    }
                };
            }
            if *bed_thickness_warp_ab {
                reply["bed_thickness_warp_ab"] = match engine_worldgen::planetary::bed_thickness_warp_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "high_digest_changed":on.high_digest != off.high_digest,
                            "identical":on == off}})
                    }
                };
            }
            if *kink_bands_ab {
                reply["kink_bands_ab"] = match engine_worldgen::planetary::kink_bands_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on, centre)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"centre":[centre.0, centre.1],"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "high_digest_changed":on.high_digest != off.high_digest,
                            "identical":on == off}})
                    }
                };
            }
            if *glacial_whalebacks_ab {
                reply["glacial_whalebacks_ab"] = match engine_worldgen::planetary::glacial_whalebacks_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on, centre)) => {
                        let st = engine_worldgen::planetary::glacial_whalebacks_last_stats();
                        let term = json!({"glaciated":st.glaciated,"active":st.active,
                            "active_fraction":st.active_fraction(),"mean_abs_m":st.mean_abs_m(),"max_abs_m":st.max_abs_m});
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "median_slope":t.median_slope,"slope_variance":t.slope_variance});
                        let skew = |on: bool| {
                            let (sx, sz) = engine_worldgen::planetary::glacial_whalebacks_slope_skew(&cfg, centre.0, centre.1, rv, sv, on);
                            json!({"x":sx,"z":sz,"max_abs":sx.abs().max(sz.abs())})
                        };
                        let (skew_off, skew_on) = (skew(false), skew(true));
                        let asym_gain = skew_on["max_abs"].as_f64().unwrap_or(0.0) - skew_off["max_abs"].as_f64().unwrap_or(0.0);
                        json!({"applies":true,"centre":[centre.0, centre.1],"off":s(&off),"on":s(&on),"term":term,
                            "slope_skew":{"off":skew_off,"on":skew_on},"delta":{
                            "median_slope":on.median_slope - off.median_slope,
                            "slope_variance":on.slope_variance - off.slope_variance,
                            "asymmetry":asym_gain,
                            "identical":on == off}})
                    }
                };
            }
            if *micro_ledges_ab {
                reply["micro_ledges_ab"] = match engine_worldgen::planetary::micro_ledges_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on, centre)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "median_slope":t.median_slope,"exposed_bed_variety":t.exposed_bed_variety,
                            "slope_variance":t.slope_variance});
                        json!({"applies":true,"centre":[centre.0, centre.1],"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "median_slope":on.median_slope - off.median_slope,
                            "slope_variance":on.slope_variance - off.slope_variance,
                            "identical":on == off}})
                    }
                };
            }
            if *slump_steps_ab {
                reply["slump_steps_ab"] = match engine_worldgen::planetary::slump_steps_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on, centre)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "median_slope":t.median_slope,"slope_variance":t.slope_variance});
                        let st = engine_worldgen::planetary::slump_steps_last_stats();
                        json!({"applies":true,"centre":[centre.0, centre.1],"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "median_slope":on.median_slope - off.median_slope,
                            "slope_variance":on.slope_variance - off.slope_variance,
                            "identical":on == off},
                            "term":{"evaluated":st.evaluated,"active":st.active,"capped":st.capped,
                                "active_fraction":st.active_fraction(),"mean_abs_m":st.mean_abs_m(),
                                "max_abs_m":st.max_abs_m,"cap_m":0.9,
                                "footprint_zero":st.footprint_zero,"ground_zero":st.ground_zero,
                                "raised_fraction":st.raised_fraction(),"mean_weight":st.mean_weight(),
                                "fine_live_fraction":st.fine_live_fraction(),"fine_share":st.fine_share(),
                                "capped_fraction":st.capped_fraction(),"near_field_fraction":st.near_field_fraction(),
                                "switch_on":engine_worldgen::planetary::fine_relief_slump_steps_enabled()}})
                    }
                };
            }
            if *joint_clefts_ab {
                reply["joint_clefts_ab"] = match engine_worldgen::planetary::joint_clefts_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on, centre)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "median_slope":t.median_slope,"slope_variance":t.slope_variance});
                        let st = engine_worldgen::planetary::joint_clefts_last_stats();
                        let (fs, nc, nm, hc, hm) = engine_worldgen::planetary::joint_clefts_footprint_check(&cfg, centre.0, centre.1, rv, sv);
                        let (ns, [(go, ro), (gn, rn)]) = engine_worldgen::planetary::joint_clefts_near_roughness(&cfg, centre.0, centre.1);
                        json!({"applies":true,"centre":[centre.0, centre.1],"off":s(&off),"on":s(&on),
                            "near64":{"samples":ns,"off":{"mean_abs_gradient":go,"riser_fraction":ro},
                                "on":{"mean_abs_gradient":gn,"riser_fraction":rn},
                                "gradient_gain":gn - go,"riser_gain":rn - ro},
                            "footprint":{"samples":fs,"near_changed":nc,"near_max_abs_m":nm,
                                "horizon_changed":hc,"horizon_max_abs_m":hm},"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "median_slope":on.median_slope - off.median_slope,
                            "slope_variance":on.slope_variance - off.slope_variance,
                            "identical":on == off},
                            "term":{"evaluated":st.evaluated,"active":st.active,"capped":st.capped,
                                "active_fraction":st.active_fraction(),"mean_abs_m":st.mean_abs_m(),
                                "max_abs_m":st.max_abs_m,"cap_m":engine_worldgen::planetary::JOINT_CLEFT_CAP_M}})
                    }
                };
            }
            if *cross_fold_ab {
                reply["cross_fold_ab"] = match engine_worldgen::planetary::cross_fold_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *fault_throw_ab {
                reply["fault_throw_ab"] = match engine_worldgen::planetary::fault_throw_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *axial_cleavage_ab {
                reply["axial_cleavage_ab"] = match engine_worldgen::planetary::axial_cleavage_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false,"switch_on":engine_worldgen::planetary::tilted_axial_cleavage_on()}),
                    Some((off, on, off_band, on_band, centre, search)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "face_bands":t.face_bands,"exposed_bed_variety":t.exposed_bed_variety,
                            "median_slope":t.median_slope,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"switch_on":engine_worldgen::planetary::tilted_axial_cleavage_on(),
                            "off_band_evaluations":off_band,"on_band_evaluations":on_band,
                            "centre":[centre.0, centre.1],"search":search,
                            "off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "face_bands":on.face_bands - off.face_bands,
                            "identical":on == off}})
                    }
                };
            }
            if *interbed_ledge_ab {
                reply["interbed_ledge_ab"] = match engine_worldgen::planetary::interbed_ledge_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"ledge_column_share":t.ledge_column_share,
                            "interbed_ledge_reach":t.interbed_ledge_reach,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "ledge_column_share":on.ledge_column_share - off.ledge_column_share,
                            "identical":on == off}})
                    }
                };
            }
            if *fold_plunge_ab {
                reply["fold_plunge_ab"] = match engine_worldgen::planetary::fold_plunge_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest)});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *foothill_bridge_ab {
                reply["foothill_bridge_ab"] = match engine_worldgen::planetary::foothill_bridge_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest),
                            "foothill_samples":t.foothill_samples,"foothill_riser_fraction":t.foothill_riser_fraction,
                            "foothill_bed_variety":t.foothill_bed_variety});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "foothill_riser_fraction":on.foothill_riser_fraction - off.foothill_riser_fraction,
                            "foothill_bed_variety":i64::from(on.foothill_bed_variety) - i64::from(off.foothill_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *bed_cycle_ab {
                reply["bed_cycle_ab"] = match engine_worldgen::planetary::bed_thickness_cycle_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest),
                            "face_bands":t.face_bands,"low_hill_samples":t.low_hill_samples,
                            "low_hill_riser_fraction":t.low_hill_riser_fraction,"low_hill_bed_variety":t.low_hill_bed_variety});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "face_bands":on.face_bands - off.face_bands,
                            "low_hill_riser_fraction":on.low_hill_riser_fraction - off.low_hill_riser_fraction,
                            "low_hill_bed_variety":i64::from(on.low_hill_bed_variety) - i64::from(off.low_hill_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *undercut_ab {
                reply["undercut_ab"] = match engine_worldgen::planetary::undercut_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest),
                            "face_bands":t.face_bands});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "face_bands":on.face_bands - off.face_bands,
                            "identical":on == off}})
                    }
                };
            }
            reply["fault_contacts_per_km"] = json!(engine_worldgen::planetary::fault_contacts_per_km(&cfg, *x, *z));
            if *bed_thickness_ab {
                reply["bed_thickness_ab"] = match engine_worldgen::planetary::bed_thickness_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety,"high_digest":format!("{:016x}", t.high_digest),
                            "face_bands":t.face_bands});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "face_bands":on.face_bands - off.face_bands,
                            "identical":on == off}})
                    }
                };
            }
            if *bed_incision_ab {
                reply["bed_incision_ab"] = match engine_worldgen::planetary::bed_incision_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "drainage_density":t.drainage_density,"median_slope":t.median_slope,
                            "incised_columns":t.bed_incision_samples,"mean_cut_m":t.bed_incision_mean_m,
                            "bare_floor_columns":t.bed_incision_bare_samples,
                            "bank_wall_columns":t.bed_incision_wall_samples});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"delta":{
                            "riser_fraction":on.riser_fraction - off.riser_fraction,
                            "drainage_density":on.drainage_density - off.drainage_density,
                            "incised_columns":i64::from(on.bed_incision_samples) - i64::from(off.bed_incision_samples),
                            "bare_floor_columns":i64::from(on.bed_incision_bare_samples) - i64::from(off.bed_incision_bare_samples),
                            "bank_wall_columns":i64::from(on.bed_incision_wall_samples) - i64::from(off.bed_incision_wall_samples),
                            "identical":on == off}})
                    }
                };
            }
            if *strike_incision_ab {
                reply["strike_incision_ab"] = match engine_worldgen::planetary::strike_incision_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"drainage_density":t.drainage_density,
                            "incised_columns":t.bed_incision_samples,"mean_cut_m":t.bed_incision_mean_m,
                            "bare_floor_columns":t.bed_incision_bare_samples,"exposed_bed_variety":t.exposed_bed_variety});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"delta":{
                            "drainage_density":on.drainage_density - off.drainage_density,
                            "mean_cut_m":on.bed_incision_mean_m - off.bed_incision_mean_m,
                            "bare_floor_columns":i64::from(on.bed_incision_bare_samples) - i64::from(off.bed_incision_bare_samples),
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety),
                            "identical":on == off}})
                    }
                };
            }
            if *water_gap_ab {
                reply["water_gap_ab"] = match engine_worldgen::planetary::water_gap_notches_ab_probe(&cfg, *x, *z, rv, sv) {
                    None => json!({"applies":false}),
                    Some((off, on, notched, mean, bare, tiers)) => {
                        let s = |t: &engine_worldgen::planetary::TerrainProbe| json!({"riser_fraction":t.riser_fraction,
                            "exposed_bed_variety":t.exposed_bed_variety});
                        json!({"applies":true,"off":s(&off),"on":s(&on),"notched_columns":notched,"mean_notch_m":mean,
                            "bare_notched_columns":bare,"tier_columns":tiers,
                            "stepped_tiers":tiers.iter().filter(|&&c| c > 0).count(),
                            "delta":{"riser_fraction":on.riser_fraction - off.riser_fraction,
                            "exposed_bed_variety":i64::from(on.exposed_bed_variety) - i64::from(off.exposed_bed_variety)},
                            "identical":on == off})
                    }
                };
            }
            if let Some(base_gen) = baseline {
                let base_cfg = engine_voxel::WorldSampleConfig { generator_version: *base_gen, ..cfg.clone() };
                let b = engine_worldgen::planetary::terrain_probe(&base_cfg, *x, *z, rv, sv);
                reply["baseline"] = json!({"generator":base_gen,"samples":b.samples,
                    "riser_fraction":b.riser_fraction,"drainage_density":b.drainage_density,
                    "exposed_bed_variety":b.exposed_bed_variety,"median_slope":b.median_slope,
                    "single_bed_risers":b.single_bed_risers,"face_bands":b.face_bands,
                    "marker_bed_hits":b.marker_bed_hits,
                    "scarp_samples":b.scarp_samples,"scarp_bare_fraction":b.scarp_bare_fraction});
                reply["delta"] = json!({"riser_fraction":p.riser_fraction - b.riser_fraction,
                    "drainage_density":p.drainage_density - b.drainage_density,
                    "exposed_bed_variety":i64::from(p.exposed_bed_variety) - i64::from(b.exposed_bed_variety),
                    "median_slope":p.median_slope - b.median_slope,
                    "single_bed_risers":p.single_bed_risers - b.single_bed_risers,
                    "face_bands":p.face_bands - b.face_bands,
                    "marker_bed_hits":i64::from(p.marker_bed_hits) - i64::from(b.marker_bed_hits),
                    "scarp_bare_fraction":p.scarp_bare_fraction - b.scarp_bare_fraction,
                    "identical":p == b});
                reply["baseline"]["low_hill"] = json!({"samples":b.low_hill_samples,
                    "riser_fraction":b.low_hill_riser_fraction,"bed_variety":b.low_hill_bed_variety});
                reply["delta"]["low_hill"] = json!({
                    "riser_fraction":p.low_hill_riser_fraction - b.low_hill_riser_fraction,
                    "bed_variety":i64::from(p.low_hill_bed_variety) - i64::from(b.low_hill_bed_variety)});
                reply["delta"]["high_identical"] = json!(p.high_columns == b.high_columns && p.high_digest == b.high_digest);
            }
            reply["low_hill"] = json!({"samples":p.low_hill_samples,
                "riser_fraction":p.low_hill_riser_fraction,"bed_variety":p.low_hill_bed_variety});
            reply["high"] = json!({"columns":p.high_columns,"digest":format!("{:016x}", p.high_digest)});
            if *seek_low_hill {
                reply["pose"] = json!({"x":px,"z":pz,"sought":sought.is_some()});
                reply["above_sea"] = json!({"min":p.above_sea_min_m,"max":p.above_sea_max_m});
            }
            return Ok(reply);
        }
        if let Request::SoilField { x, z } = &request {
            let Some(w) = world.as_deref() else { return Err("No world loaded".into()) };
            let cfg = w.sample_config();
            return Ok(match engine_worldgen::soil::soil_at(&cfg, *x, *z) {
                Some(s) => json!({"position":[x,z],"has_table":true,"order":s.order,"order_name":s.order_name,
                    "sand":s.sand,"silt":s.silt,"clay":s.clay,"organic_pct":s.organic_pct,"ph":s.ph}),
                None => json!({"position":[x,z],"has_table":false}),
            });
        }
        if let Request::CropProbe { position, row } = &request {
            let Some(w) = world.as_deref() else { return Err("No world loaded".into()) };
            let rows = world::farming::table::CROPS.len();
            let crop = world::farming::table::CROPS.get(*row).ok_or(format!("No crop row {row}; {rows} rows"))?;
            let c = w.sandbox.climate.mean_c(glam::IVec3::from_array(*position));
            let day = w.sandbox.climate.day_index();
            return Ok(json!({"rows":rows,"row":row,"crop_climate_enabled":w.rules.systems.enabled("crop_climate"),
                "mean_c":c,"day_index":day,"warm_enough":crop.warm_enough(c),"in_season":crop.in_season(day),"stages":crop.stages,"mature":crop.mature(),
                "stalled":w.rules.systems.enabled("crop_climate") && !(crop.warm_enough(c) && crop.in_season(day)),
                "growing":!w.rules.systems.enabled("crop_climate") || (crop.warm_enough(c) && crop.in_season(day)),                "grow_c":crop.grow_c.unwrap_or(world::farming::table::GROW_C),"seasons":crop.seasons}));
        }
        if let Request::ActivityState = &request {
            let Some(w) = world else { return Err("No world loaded".into()) };
            // Same sync the fixed step runs, so the reply reflects a just-changed low-power preset.
            w.activity.sync_low_power(crate::simulation::low_power_enabled());
            let s = w.activity.summary();
            let mut chunks: Vec<[i32; 3]> = w.activity.active_chunks().map(|c| c.to_array()).collect();
            chunks.sort_unstable();
            let chunks_truncated = chunks.len() > 16;
            chunks.truncate(16);
            return Ok(json!({"chunks":chunks,"chunks_truncated":chunks_truncated,"active_chunks":s[0],"pending":s[1],"deferred_regions":s[2],"overflow_regions":s[3],
                "overflow_bits":s[4],"recovery":s[5]==1,"sweep":s[6]==1,"slept":s[7],"max_chunk_work":s[8],
                "sleep_stamps":w.activity.sleep_stamps,"cells_slept":w.activity.sleep.cells_slept,
                "cells_woken":w.activity.sleep.cells_woken,"wake_gap_ticks_max":w.activity.sleep.wake_gap_ticks_max,
                "stamps_evicted":w.activity.sleep.stamps_evicted,"last_sleep_tick":w.activity.sleep.last_sleep_tick,
                "last_wake_tick":w.activity.sleep.last_wake_tick,"last_wake_gap":w.activity.sleep.last_wake_gap,
                "last_wake_after_sleep":w.activity.sleep.last_wake_after_sleep,
                "exact_gap":w.activity.sleep.last_wake_gap
                    == w.activity.sleep.last_wake_tick.saturating_sub(w.activity.sleep.last_wake_after_sleep),
                "has_deferred":w.activity.has_deferred(),"tick":w.activity.tick}));
        }
        if let Request::Ports { kind, beam, position, vars, script, expr } = &request {
            use world::factory::ports as fp;
            let names = |ds: Vec<fp::Domain>| ds.into_iter().map(fp::Domain::name).collect::<Vec<_>>();
            let mut out = json!({"domains": names(fp::Domain::TYPED.to_vec())});
            if let Some(name) = kind {
                let k = machine::kind_named(name).ok_or(format!("Unknown machine kind {name}; see machine_kinds"))?;
                out["kind"] = json!({"supports": names(fp::Domain::TYPED.into_iter().filter(|d| fp::supports(k, *d)).collect()),
                    "names": fp::names(k), "conduit": fp::conduit(k).map(fp::Domain::name),
                    "channel_look": format!("{:?}", fp::channel_look(k, *beam))});
            }
            if let (Some(p), Some(w)) = (position, world.as_deref()) {
                out["node"] = json!(w.factory.nodes.get(&glam::IVec3::from_array(*p)).map(|n|
                    json!({"names": fp::node_names(n), "edges": names(fp::node_edges(n))})));
            }
            let mut store = fp::VarStore::default();
            let full = vars.iter().take(fp::VarStore::MAX_VARS + 1).any(|(n, v)| !store.set(n, *v));
            out["vars_full"] = json!(full);
            if !script.is_empty() {
                let script: String = script.chars().take(2000).collect();
                out["script"] = match fp::run_script(&mut store, &script, 64) {
                    Ok(n) => json!({"ran": n}),
                    Err(line) => json!({"bad_line": line}),
                };
                out["actions"] = match fp::script_actions(&store, &script, 16) {
                    Ok(a) => json!(a.iter().map(|a| format!("{a:?}")).collect::<Vec<_>>()),
                    Err(line) => json!({"bad_line": line}),
                };
                out["vars"] = json!(["a", "b", "c", "x", "y", "n"].iter().map(|n| (n.to_string(), store.get(n))).collect::<std::collections::BTreeMap<_, _>>());
            }
            if !expr.is_empty() {
                let parsed = fp::parse_expr(expr);
                out["expr"] = json!({"parsed": parsed.is_some(),
                    "value": parsed.as_ref().map(|e| e.eval(&|n| store.get(n))),
                    "transfer": match fp::transfer_allowed(parsed.as_ref(), &|n| store.get(n)) { Ok(()) => "allowed".to_string(), Err(r) => r.to_string() }});
            }
            return Ok(out);
        }
        let w = world.ok_or("Open a connected solo world; hosted, joined and cellular sessions are excluded")?;
        if let Request::HazardProbe = &request {
            let realm = w.world_type.realm().map(|r| format!("{r:?}")).unwrap_or_default();
            return Ok(json!({"dark_seconds":player.dark_seconds,
                "lit":crate::player::hazards::lit(player, w, glam::IVec3::ZERO),
                "lumen_helm":w.inventory.has_lumen_helm(),"realm":realm,
                "creative":w.adventure.creative,"breath":player.breath(),
                "water_depth_m":player.deep_water.depth_m,"water_kpa":player.deep_water.pressure_kpa,
                "water_c":player.deep_water.temperature_c,"water_light":player.deep_water.light,
                "crushing":player.deep_water.crushing,"trench":player.deep_water.trench,
                "air_seconds":player.air_seconds,"underwater":player.underwater,
                "pending_damage":player.pending_damage,
                "pending_cause":player.pending_cause.map(|c| format!("{c:?}")),
                "fall_ward_seconds":player.fall_ward_seconds,
                "health":w.adventure.health}));
        }
        if let Request::RealmProbe = &request {
            return Ok(crate::multiplayer::realm::pin_summary(w));
        }
        if let Request::PlayerProbe = &request {
            let seat = player.seat.map(|s| json!([s.x, s.y, s.z]));
            return Ok(json!({"roll_spent":player.roll_spent,"hunger":w.adventure.hunger,
                "seated":player.seated,"seat":seat,
                "on_ground":player.on_ground,"sprinting":player.sprinting,
                "flying":player.flying,"swimming":player.swimming,"crouch_t":player.crouch_t,
                "jump_tap_timer":player.jump_tap_timer,"jump_was_down":player.jump_was_down,
                "health":w.adventure.health,"creative":w.adventure.creative,
                "air_seconds":player.air_seconds,"yaw":player.yaw,"pitch":player.pitch,
                "water_impact":player.water_impact,"water_exit":player.water_exit,
                "fall_ward_seconds":player.fall_ward_seconds,"underwater":player.underwater,
                "feet":[player.precise_pos.x,player.precise_pos.y,player.precise_pos.z],
                "vel":[player.vel.x,player.vel.y,player.vel.z]}));
        }
        if let Request::VoiceProbe { offset_m, samples, rules_proximity_voice } = &request {
            use crate::soundscape::voice;
            let o = offset_m.unwrap_or([4.0, 0.0, 0.0]);
            let listener = glam::Vec3::new(player.precise_pos.x as f32, player.precise_pos.y as f32, player.precise_pos.z as f32);
            let speaker = listener + glam::Vec3::new(o[0], o[1], o[2]);
            let switch = w.rules.systems.enabled("proximity_voice");
            let off = *rules_proximity_voice == Some(false);
            let mix = if off { None } else { voice::mix(w, listener, speaker) };
            let distance = listener.distance(speaker);
            let rendered = if *samples > 0 {
                let n = (*samples).min(480) as usize;
                let tone: Vec<i16> = (0..n).map(|i| if (i / 8) % 2 == 0 { 8000 } else { -8000 }).collect();
                let mut bus = voice::VoiceBus::default();
                bus.push(1, distance, &tone);
                let mut out = vec![0.0f32; n];
                bus.render(w, listener, &[(1, speaker)], &mut out);
                let peak = out.iter().fold(0.0f32, |m, v| m.max(v.abs()));
                Some(json!({"samples":n,"peak":peak,"streams":bus.streams.len()}))
            } else { None };
            return Ok(json!({"switch_on":switch,"heard":mix.is_some(),"distance_m":distance,
                "gain":mix.map(|m| m.gain),"muffle":mix.map(|m| m.muffle),
                "range_m":voice::VOICE_RANGE_M,"rendered":rendered}));
        }
        match request {
            Request::CaptureOvercastIceMetrics { .. } | Request::FrameRules { .. } | Request::WaterStats {} | Request::ResidentStats {} | Request::ChunkMemory { .. } | Request::RadWorldProbe {} | Request::DetmathProbe { .. } | Request::ServerFiles { .. } | Request::LobbyServerState { .. } | Request::HazardProbe | Request::PlayerProbe | Request::RealmProbe | Request::VoiceProbe { .. } | Request::SaveState | Request::SpellProbe { .. } | Request::ClimateProbe { .. } | Request::ClimateField { .. } | Request::SoilField { .. } | Request::LandShareProbe { .. } | Request::PlanetTerrainProbe { .. } => unreachable!(),
            Request::Describe { .. } | Request::EmoteState | Request::Perf { .. } | Request::Comfort { .. } | Request::ChestIoProbe { .. } | Request::ChipActionProbe { .. } | Request::WandDimProbe { .. } | Request::ClipsProbe { .. } | Request::RapidFireClipProbe { .. } | Request::CastHoldProbe { .. } | Request::ViewmodelProbe { .. } | Request::WandDraw { .. } | Request::SpellDef { .. } | Request::Spells { .. } | Request::Observe { .. } | Request::Wand { equip: false, .. }
                | Request::MachineKinds | Request::CrashLog | Request::ReloadShaders { .. } | Request::ShaderCheck {} | Request::ReloadTable { .. } | Request::Switches { .. } | Request::PadProbe { .. } | Request::VerifyFresh | Request::ObserveMain | Request::AppearanceState { .. } | Request::GameplayMark | Request::DigestProbe { .. } | Request::PacingProbe { .. } | Request::PhotoModeProbe { .. } | Request::ProfileProbe { .. } | Request::SessionProbe { .. } | Request::CellularDebt { .. } | Request::InterestProbe {} | Request::DiscoveryDropRoll { .. } | Request::WorldActionsProbe { .. } | Request::QualityProbe { .. } | Request::DetmathProbe { .. } |Request::PowderLiquidProbe {} | Request::WorldContextProbe { .. } | Request::ContactProbe {} | Request::KeyedVersion { .. } | Request::Drone { .. } | Request::GearState { .. } | Request::WireProbe { .. } | Request::RadiationProbe { .. } | Request::FactoryAct { .. } | Request::SidesProbe { .. } | Request::Route | Request::NavObserve | Request::PrepState { .. } | Request::DescriptionProbe { .. } | Request::ActivityState | Request::IndustryConfig | Request::CropProbe { .. } | Request::Ports { .. } | Request::PileProbe { .. } | Request::ContentProbe { .. } | Request::ModeratorProbe { .. } | Request::FieldEmitter { .. } | Request::PowerBalance { .. } | Request::Overview { .. } | Request::AltarCheck { .. } | Request::SignalObserve { .. } | Request::BiomeProbe { .. } | Request::BiomeVariantProbe { .. } | Request::SiteProbe { .. } => unreachable!(),
            Request::InventoryProbe { alias, item_alias, codes, distance } => {
                let recipe = world::inventory::recipe_by_alias(if item_alias.is_empty() { &alias } else { &item_alias });
                let wireless = distance.zip(recipe).map(|(d, r)| {
                    let stores = [(glam::IVec3::new(d.clamp(-4096, 4096), 0, 0), ())];
                    json!({"range":world::inventory::WIRELESS_RANGE,
                        "missing_kinds":world::inventory::missing_ingredients_wireless(r, &stores, |_, _| 0).len()})
                });
                let parsed = world::inventory::PatternTemplate::from_codes(&codes.chars().take(4096).collect::<String>());
                Ok(json!({"alias":alias,
                    "codes":{"parsed":parsed.len(),"roundtrip":world::inventory::PatternTemplate::to_codes(&parsed)},
                    "recipe":recipe.map(|r| json!({"name":r.name,"ingredient_kinds":r.ingredients.len()})),
                    "wireless":wireless,
                    "recipe_found":recipe.is_some(),
                    "output_display_name":recipe.map(|r| r.name.chars().take(80).collect::<String>()),
                    "output_stats_line":recipe.map(|r| r.output.item.stats_line().chars().take(200).collect::<String>()),
                    "output_codex":recipe.map(|r| r.output.item.codex().chars().take(400).collect::<String>()),
                    "output_has_prose":recipe.map(|r| !r.output.item.description().is_empty()),
                    "output_description":recipe.map(|r| r.output.item.description().chars().take(400).collect::<String>()),
                    "output_description_len":recipe.map(|r| r.output.item.description().chars().count()),
                    "output_description_empty":recipe.map(|r| r.output.item.description().is_empty()),
                    "output_description_lines":recipe.map(|r| r.output.item.description().lines().count()),
                    "output_description_words":recipe.map(|r| r.output.item.description().split_whitespace().count()),
                    "output_description_sentences":recipe.map(|r| r.output.item.description().split_terminator(['.', '!', '?']).filter(|s| !s.trim().is_empty()).count()),
                    "can_craft":recipe.map(|r| world::inventory::missing_ingredients(r, |i| w.inventory.count_item(i)).is_empty()),
                    "missing_now":recipe.map(|r| world::inventory::missing_ingredients(r, |i| w.inventory.count_item(i)).len()),
                    "missing_total":recipe.map(|r| world::inventory::missing_ingredients(r, |i| w.inventory.count_item(i)).iter().map(|&(_, n)| n as u64).sum::<u64>()),
                    "output_name":recipe.map(|r| format!("{:?}", r.output.item).chars().take(80).collect::<String>()),
                    "output_count":recipe.map(|r| r.output.count),
                    "ingredient_total":recipe.map(|r| r.ingredients.iter().map(|&(_, n)| n as u64).sum::<u64>()),
                    "held_total":recipe.map(|r| r.ingredients.iter().map(|&(i, _)| w.inventory.count_item(i) as u64).sum::<u64>()),
                    "accessory_slots":world::inventory::accessory_slots().count(),
                    "save_version":world::storage::SAVE_VERSION,
                    "journal_len":w.inventory.journal.len(),
                    "slots":{"hotbar_filled":w.inventory.hotbar.iter().flatten().count(),
                        "pack_filled":w.inventory.pack.iter().flatten().count(),
                        "pack_len":w.inventory.pack.len(),
                        "overflow_stacks":w.inventory.overflow.len(),
                        "craft_grid_filled":w.inventory.craft_grid.iter().flatten().count(),
                        "accessories_filled":w.inventory.accessories.iter().flatten().count(),
                        "equipment_filled":w.inventory.equipment.iter().flatten().count(),
                        "cursor_held":w.inventory.cursor.is_some(),
                        "offhand_held":w.inventory.offhand.is_some()}}))
            }
            Request::LinkProbe { src, dst, owner, frequency, colors, src_stored, dst_stored, dst_cap, edges, requests, cap, warp, hop } => {
                use world::factory::transmission as tx;
                let v = |p: [i32; 3]| glam::IVec3::new(p[0], p[1], p[2]);
                let frequency = colors.map_or(frequency, tx::color_frequency);
                let a = tx::LinkEndpoint { owner, frequency, pos: v(src) };
                let b = tx::LinkEndpoint { owner, frequency, pos: v(dst) };
                let (mut s, mut d) = (src_stored, dst_stored);
                let t = tx::apply_transfer(&a, &b, &mut s, &mut d, dst_cap);
                let travel = match tx::price_travel(&a, &b) {
                    Ok(c) => json!({"cost":c}),
                    Err(e) => json!({"refusal":format!("{e:?}")}),
                };
                let reqs: Vec<(u64, u32)> = requests.into_iter().take(32).collect();
                let admitted = tx::admit_transfers(&reqs, cap);
                let edges: Vec<(glam::IVec3, glam::IVec3)> = edges.into_iter().take(256).map(|e| (v(e[0]), v(e[1]))).collect();
                let warp = warp.map(|[dur, mut en, cool]| {
                    let dur = dur.min(u16::MAX as u32) as u16;
                    let mk = |ep| tx::WarpStone { ep, durability: dur, ready_tick: 0 };
                    let (mut sa, db) = (mk(a), mk(b));
                    let mut jump = |now: u64, sa: &mut tx::WarpStone, en: &mut u32| match tx::warp_travel(sa, &db, now, en, u64::from(cool)) {
                        Ok(c) => json!({"cost":c}),
                        Err(e) => json!({"refusal":format!("{e:?}")}),
                    };
                    let first = jump(0, &mut sa, &mut en);
                    let second = jump(1, &mut sa, &mut en);
                    let g = tx::global_waypoint(frequency, a.pos, dur);
                    json!({"waypoint_owner":g.ep.owner,"waypoint_shared":g.ep.owner == tx::SHARED_WAYPOINT_OWNER,
                        "first":first,"second":second,"durability":sa.durability,"energy":en,"ready_tick":sa.ready_tick})
                });
                let hop = hop.map(|[res, want, range]| {
                    let r = w.factory.color_linked_transfer(v(src), v(dst), owner, colors.unwrap_or([0; 3]),
                        (res as usize).min(64), want, range.min(4096) as i32, 0);
                    match r { Ok(n) => json!({"moved":n}), Err(e) => json!({"refusal":format!("{e:?}")}) }
                });
                Ok(json!({"hop":hop,"warp":warp,"transfer":{"sent":t.sent,"delivered":t.delivered,"lost":t.lost,"src_after":s,"dst_after":d},
                    "travel":travel,
                    "admitted":admitted,
                    "recursive":tx::LinkNetwork::has_recursive_route(&edges)}))
            }
            Request::TransmissionState { owner, frequency, transmitters, receivers, orb, res, want, actor, bound_owner, modem, msg } => {
                use world::factory::transmission as tx;
                let v = |p: [i32; 3]| glam::IVec3::new(p[0], p[1], p[2]);
                let ep = |p: &[i32; 3]| tx::LinkEndpoint { owner, frequency, pos: v(*p) };
                let net = tx::LinkNetwork {
                    transmitters: transmitters.iter().take(256).map(ep).collect(),
                    receivers: receivers.iter().take(256).map(ep).collect(),
                };
                let orb_r = orb.map(|o| {
                    let moved = w.factory.orb_deposit(v([o[0], o[1], o[2]]), v([o[3], o[4], o[5]]), bound_owner, actor,
                        (res as usize).min(64), want);
                    json!({"moved":moved})
                });
                let modem_r = modem.map(|m| {
                    let mut inbox: Vec<String> = Vec::new();
                    let mut sent = 0u32;
                    let r = w.factory.modem_post(v([m[0], m[1], m[2]]), v([m[3], m[4], m[5]]), owner, frequency,
                        &msg[..msg.len().min(256)], &mut inbox, &mut sent);
                    match r {
                        Ok(()) => json!({"ok":true,"inbox":inbox,"sent":sent}),
                        Err(e) => json!({"ok":false,"refusal":format!("{e:?}"),"inbox":inbox,"sent":sent}),
                    }
                });
                let pairs: Vec<(glam::IVec3, glam::IVec3)> = net.transmitters.iter().zip(net.receivers.iter())
                    .map(|(a, b)| (a.pos, b.pos)).collect();
                Ok(json!({"own_endpoint_count":tx::own_endpoint_count(&net, owner, frequency),
                    "paired_recursive":tx::LinkNetwork::has_recursive_route(&pairs),
                    "paired_edges":pairs.len(),
                    "self_loop_edges":pairs.iter().filter(|(a, b)| a == b).count(),
                    "unpaired_count":net.transmitters.len().abs_diff(net.receivers.len()),
                    "balanced":net.transmitters.len() == net.receivers.len(),
                    "distinct_nodes":pairs.iter().flat_map(|&(a, b)| [a.to_array(), b.to_array()])
                        .collect::<std::collections::BTreeSet<_>>().len(),
                    "duplicate_edges":pairs.len() - pairs.iter().map(|&(a, b)| (a.to_array(), b.to_array()))
                        .collect::<std::collections::BTreeSet<_>>().len(),
                    "mutual_edges":pairs.iter().filter(|(a, b)| a != b && pairs.contains(&(*b, *a))).count(),
                    "transmitter_count":net.transmitters.len(),"receiver_count":net.receivers.len(),
                    "orb":orb_r,"modem":modem_r}))
            }
            Request::BladeProbe { head, bind, grip, mods, conductive } => {
                let custom = head.is_some() || bind.is_some() || grip.is_some() || mods.is_some() || conductive.is_some();
                let mut b = if custom {
                    world::adventure::blade::Blade::legacy(head.unwrap_or(0), bind.unwrap_or(0), grip.unwrap_or(0), mods.unwrap_or(0))
                } else { w.adventure.blade.clone() };
                if let Some(c) = conductive { b.conductive = c; }
                Ok(json!({"hypothetical": custom, "damage": b.damage, "sweep": b.sweep, "speed": b.speed,
                    "edge": b.edge.map(|e| format!("{e:?}")), "hit_damage": b.hit_damage, "hit_mana": b.hit_mana,
                    "hit_heal": b.hit_heal, "finisher_stagger": b.finisher_stagger,
                    "armed": b.armed, "heavy": b.heavy, "conductive": b.conductive}))
            }
            Request::HabitatObserve { cell, night, danger, roll, kind } => {
                let c = glam::IVec3::from(cell.unwrap_or([0; 3]));
                let mut ctx = world::adventure::habitat::Context::at(&*w, c, night.unwrap_or(false), false);
                ctx.danger = danger.unwrap_or(0).min(3);
                let rows = &*world::adventure::habitat::ROWS;
                let admitted = rows.iter().filter(|(_, h)| h.admits(&ctx)).count();
                let r = roll.unwrap_or(0);
                let pick = world::adventure::habitat::pick(&ctx, r, |_| true);
                let mutation = kind.and_then(|k| world::adventure::habitat::mutation(k, r));
                Ok(json!({
                    "realm": format!("{:?}", ctx.realm), "biome": ctx.biome.map(|b| format!("{b:?}")),
                    "night": ctx.night, "danger": ctx.danger, "rows": rows.len(), "admitted": admitted,
                    "pick": pick, "mutation": mutation.map(|m| json!({"chance": m.chance, "health_pct": m.health_pct, "damage_pct": m.damage_pct})),
                }))
            }
            Request::CircleProbe {} => Ok(w.adventure.circles.probe_json()),
            Request::EncounterPlacement {} => Ok(w.adventure.encounter_placement_json()),
            Request::NightProbe { position } => Ok(w.adventure.night_probe_json(&*w, position)),
            Request::ControllerVmProbe { name, program } => {
                #[derive(serde::Deserialize)]
                struct Sample { name: String, program: String }
                let source = match program {
                    Some(p) if p.len() <= 8192 => p,
                    Some(_) => return Err("controller program too long".into()),
                    None => {
                        let rows: Vec<Sample> = ron::from_str(include_str!("../../../../assets/controller_samples.ron"))
                            .map_err(|e| format!("controller_samples.ron: {e}"))?;
                        rows.into_iter().find(|r| r.name == name).ok_or("unknown controller sample")?.program
                    }
                };
                let text = crate::simulation::controller_vm::run_file(&source)?;
                let mut parts = text.splitn(5, '\u{1f}');
                let count: usize = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                let outcome = parts.next().unwrap_or("").to_string();
                let steps: usize = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                let stack: Vec<i64> = parts.next().unwrap_or("").split(',').filter_map(|s| s.parse().ok()).collect();
                let actions: Vec<&str> = parts.next().unwrap_or("").lines().collect();
                Ok(json!({"name": name, "outcome": outcome, "steps": steps, "action_count": count, "stack": stack, "actions": actions}))
            }
            Request::BurrowerProbe { noise } => {
                if let Some(n) = noise.filter(|n| n.is_finite()) {
                    w.adventure.probe_noise(n);
                }
                Ok(w.adventure.burrower_probe_json())
            }
            Request::BossProbe { kind } => {
                let list: Vec<_> = w.adventure.enemies.iter()
                    .filter(|e| e.health > 0.0 && world::adventure::is_boss(e.kind) && kind.is_none_or(|k| k == e.kind))
                    .take(8)
                    .map(|e| {
                        let max = world::adventure::enemy_health(e.kind).max(1.0);
                        let eye = player.pos;
                        let to = e.pos - eye;
                        let dist = to.length();
                        let target_visible = dist <= f32::EPSILON || world::raycast_block(&*w, eye, to / dist, dist).is_none();
                        json!({"kind": e.kind, "target_visible": target_visible, "target_distance": dist,
                            "phase": engine_content::adventure_defs::boss_phase(e.health / max),
                            "health": e.health, "health_max": max, "position": e.pos.to_array(),
                            "id": e.id, "tell": e.tell, "slow": e.slow, "home": e.home.to_array(),
                            "home_distance": e.pos.distance(e.home),
                            "site": e.site.to_array(), "slot": e.slot, "phase_timer": e.phase, "ticks_in_phase": e.phase,
                            "health_fraction": e.health / max})
                    }).collect();
                let names: Vec<String> = w.adventure.enemies.iter()
                    .filter(|e| e.health > 0.0 && world::adventure::is_boss(e.kind) && kind.is_none_or(|k| k == e.kind))
                    .take(8)
                    .map(|e| world::adventure::bestiary::species(e.kind).map(|s| s.name.to_string()).unwrap_or_default())
                    .collect();
                Ok(json!({"count": list.len(), "bosses": list, "names": names}))
            }
            Request::BossState { lit, sealed, engaged, tokens, defeated } => {
                let what_if = defeated.map(|d| w.adventure.area_gate_what_if(&*w, &d[..d.len().min(64)]));
                let t = tokens.unwrap_or(u32::MAX);
                let (phase, actions) = world::adventure::bosses::phase_actions(lit, sealed, engaged, t);
                let live = w.adventure.enemies.iter().filter(|e| e.health > 0.0).count();
                Ok(json!({"phase": phase, "actions": actions, "lit": lit, "sealed": sealed, "engaged": engaged, "live_enemies": live,
                    "bosses": world::adventure::live_bosses(&w.adventure.enemies).iter()
                        .map(|(k, h, m, p)| json!({"kind": k, "health": h, "max_health": m, "phase": p})).collect::<Vec<_>>(),
                    "live_bosses": world::adventure::live_bosses(&w.adventure.enemies).len(),
                    "area_gates": w.adventure.area_gate_json(&*w), "gate_what_if": what_if}))
            }
            Request::GuidebookProbe { event, count, page } => {
                let pages = world::guidebook::pages();
                let gb = &mut w.adventure.guidebook;
                if let Some(e) = event.as_deref() { gb.record(e, count.unwrap_or(1)); }
                let fresh = gb.evaluate(pages);
                let locked: Vec<&str> = pages.iter().filter(|p| !gb.unlocked.contains(&p.id)).map(|p| p.id.as_str()).collect();
                let page_state = page.as_deref().map(|id| match gb.open(pages, id) {
                    Ok(p) => json!({"id": id, "unlocked": true, "title": p.title}),
                    Err(line) => json!({"id": id, "unlocked": false, "message": line}),
                });
                Ok(json!({"events": gb.events, "unlocked": gb.unlocked, "locked": locked,
                    "newly_unlocked": fresh, "page_count": pages.len(), "page": page_state}))
            }
            // CHECKPOINT: the app manifest does not link engine_civ, so this arm cannot compile yet.
            // To restore: add `engine_civ = { path = "../civ" }` to crates/app/Cargo.toml, delete this
            // stub arm and uncomment the arm below (body unchanged).
            Request::CrowdDay { seed, residents, regions } => {
                use crate::crowd;
                let seed = seed.unwrap_or(1);
                let cap = (crowd::WAKE_CAP * 8) as u32;
                let residents = residents.unwrap_or(200).min(cap);
                let regions = regions.unwrap_or(12).max(1);
                let graph = crowd::ring_graph(regions, 4);
                let run = || {
                    let mut rows = crowd::seeded_rows(seed, residents, regions);
                    crowd::day_summary(&mut rows, &graph, &crowd::Schedule::default(), &[3000, 7500, 18000])
                };
                let (a, b) = (run(), run());
                let samples: Vec<_> = a.samples.iter().map(|(t, c)| json!({
                    "tick": t, "idle": c[0], "walk": c[1], "work": c[2], "rest": c[3],
                    "total": c.iter().sum::<u32>()})).collect();
                Ok(json!({"seed": seed, "residents": residents, "regions": regions, "samples": samples,
                    "peak_wakes": a.peak_wakes, "rows_hash": a.hash,
                    "crowd_day_line": crowd::crowd_day_line(seed, &a), "stable": a == b}))
            }
            Request::ChiselProbe { material, index, uses } => {
                let m = material.as_deref().unwrap_or("Oak planks");
                let i = index.unwrap_or(0);
                let n_uses = uses.unwrap_or(0);
                // Reserved cell far outside any world; cleared before and after so it never lingers.
                let probe_cell = [i32::MIN, i32::MIN, i32::MIN];
                world::chisel::clear_cell(probe_cell);
                // Session store size (0 after a world is built or loaded: `chisel::forget_all`).
                let stored_cells = world::chisel::stored_count();
                let used_index = (0..n_uses).fold(0u8, |_, _| world::chisel::use_chisel(probe_cell, m));
                let stored_index = world::chisel::shape_index(probe_cell, m);
                let stored_cells_with_probe = world::chisel::stored_count();
                // What the look-at panel would show for this cell once `chisel_shapes` is on.
                let look_shape = world::chisel::stored_shape(probe_cell, m);
                // One sneak use afterwards steps back a shape (wraps from plain to the last).
                let back_index = world::chisel::use_chisel_dir(probe_cell, m, true);
                // A block edit on the cell (`World::set_many`) forgets its shape.
                world::chisel::forget_edited([probe_cell]);
                let stored_after_edit = world::chisel::shape_index(probe_cell, m);
                world::chisel::clear_cell(probe_cell);
                let count = u32::from(world::chisel::variant_count(m).max(1));
                let expected_index = u32::from(n_uses) % count;
                Ok(json!({
                    "uses": n_uses, "used_index": used_index, "stored_index": stored_index,
                    "stored_cells": stored_cells, "stored_cells_with_probe": stored_cells_with_probe,
                    "look_shape": look_shape, "stored_after_edit": stored_after_edit, "back_index": back_index,
                    "expected_index": expected_index, "used_shape_name": world::chisel::shape_name(m, stored_index),
                    // Status line a held-chisel cut shows for the stored index (`chisel::status_text`).
                    "status_text": world::chisel::status_text(m, stored_index),
                    "material": m, "variant_count": world::chisel::variant_count(m),
                    "shapes": world::chisel::shapes_for(m), "index": i,
                    "shape_count": world::chisel::shapes_for(m).len(),
                    "has_shapes": !world::chisel::shapes_for(m).is_empty(),
                    "shapes_unique": (|| { let s = world::chisel::shapes_for(m); let mut d = s.clone(); d.sort(); d.dedup(); d.len() == s.len() })(),
                    "cycle_wraps": (|| { let n = world::chisel::shapes_for(m).len(); n == 0 || (0..n as u8).fold(i, |c, _| world::chisel::cycle(m, c)) == i })(),
                    "shapes_enabled": world::chisel::shapes_enabled(),
                    "chisel_craftable": world::inventory::all_recipes().iter().any(|r| r.output.item == world::chisel::CHISEL),
                    // Uses before the chisel breaks (one per cut, `chisel::use_held`).
                    "chisel_max_durability": world::progression::table::max_durability(world::chisel::CHISEL),
                    "cycled_twice": world::chisel::cycle(m, world::chisel::cycle(m, i)),
                    "cycled_in_range": (|| { let n = world::chisel::shapes_for(m).len(); n == 0 || usize::from(world::chisel::cycle(m, i)) < n })(),
                    "index_in_range": (|| { let n = world::chisel::shapes_for(m).len(); n == 0 || usize::from(i) < n })(),
                    "shapes_sorted_stable": (|| { let s = world::chisel::shapes_for(m); s == world::chisel::shapes_for(m) })(),
                    "cycled": world::chisel::cycle(m, i), "shape_name": world::chisel::shape_name(m, i)}))
            }
            Request::MusicMoodProbe {} => {
                let eye = player.eye(w.voxel_scale);
                let boss = world::adventure::boss_music_phase(&w.adventure.enemies, eye, 40.0);
                let combat = w.adventure.enemies.iter().any(|e| e.health > 0.0 && e.pos.distance_squared(eye) < 400.0);
                let mood = match boss {
                    Some(p) => ["Boss1", "Boss2", "Boss3"][usize::from(p).min(2)],
                    None if combat => "Combat",
                    None => "ambient",
                };
                Ok(json!({"mood":mood,"boss_phase":boss,"combat":combat,"boss_radius_m":40.0,"combat_radius_m":20.0}))
            }
            Request::FineJobsProbe { seed, steps, radius, capacity } => {
                use engine_core::material::{MovementClass, SIM_MATERIAL_ROWS, SimMaterial};
                use engine_core::reaction::{ReactionTable, SimRules};
                use engine_sim::{Cell, FineJob, FineJobs, FineRegion, MatterStore};
                let seed = seed.unwrap_or(1);
                let steps = steps.unwrap_or(240).min(2048);
                let radius = radius.unwrap_or(24).clamp(8, 48);
                let capacity = capacity.unwrap_or(512).min(65_536);
                const FINE_POOL: u64 = 4096;
                // Matter totals over the seeded patch: (solid, liquid) volume, a uniform block counting as 64 fine cells.
                let patch_matter = |m: &MatterStore| -> Result<(u64, u64), String> {
                    let (mut solid, mut liquid) = (0u64, 0u64);
                    for y in 0..8i32 {
                        for z in 0..32i32 {
                            for x in 0..32i32 {
                                let p = glam::IVec3::new(x, y, z);
                                for i in 0..64i32 {
                                    let local = glam::IVec3::new(i % 4, i / 16, (i / 4) % 4);
                                    let c = m.fine_cell(p, local).map_err(|_| "matter".to_string())?;
                                    match c.material { 1 => solid += u64::from(c.volume), 3 => liquid += u64::from(c.volume), _ => {} }
                                }
                            }
                        }
                    }
                    Ok((solid, liquid))
                };
                let run_pool_cap = |seed: u64, radius: u32, pool: u64, capacity: usize, ca: bool| -> Result<[u64; 16], String> {
                    let mut tab = [SimMaterial::INERT; SIM_MATERIAL_ROWS];
                    tab[1] = SimMaterial { class: MovementClass::Solid, density: 260_000, ..SimMaterial::INERT };
                    tab[3] = SimMaterial { class: MovementClass::Liquid, density: 100_000, flow: 255, ..SimMaterial::INERT };
                    let rules = SimRules::new(tab, ReactionTable::default());
                    let mut m = MatterStore::new(1024, pool as u32);
                    let mut blocks = Vec::new();
                    for y in 0..8i32 {
                        for z in 0..32i32 {
                            for x in 0..32i32 {
                                let mut h = seed ^ (x as u64) << 1 ^ (z as u64) << 9 ^ (y as u64) << 17;
                                h = (h ^ (h >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                                h = (h ^ (h >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
                                h ^= h >> 31;
                                let p = glam::IVec3::new(x, y, z);
                                let cell = match h % 4 {
                                    0 => Cell::filled(1),
                                    1 => Cell { volume: 32, ..Cell::filled(3) },
                                    _ => continue,
                                };
                                m.replace_block(p, cell).map_err(|_| "seed".to_string())?;
                                blocks.push(p);
                            }
                        }
                    }
                    let (solid0, liquid0) = patch_matter(&m)?;
                    let mut jobs = FineJobs::new(capacity);
                    let region = FineRegion { center: glam::IVec3::new(16, 4, 16), radius };
                    let (mut att, mut pro, mut dem, mut out, mut blk) = (0u64, 0u64, 0u64, 0u64, 0u64);
                    let mut cursor = 0usize;
                    // Per-tick bounds: queue high-water mark and worst single-tick attempts.
                    let (mut peak_pending, mut peak_attempts) = (0u64, 0u64);
                    // Admission refusals: `request` returns false only when the queue is full.
                    let mut refused = 0u64;
                    // Hysteresis: first tick any demote landed (0 = never).
                    let mut first_demote = 0u64;
                    for tick in 1..=steps {
                        // Disturb a rotating window of blocks each tick.
                        for _ in 0..64 {
                            if blocks.is_empty() { break; }
                            let p = blocks[cursor % blocks.len()];
                            cursor += 1;
                            if !jobs.request(p, FineJob::Promote) { refused += 1; }
                        }
                        peak_pending = peak_pending.max(jobs.pending() as u64);
                        let s = jobs.run(&mut m, tick, region, engine_core::Budget::UNBOUNDED);
                        peak_attempts = peak_attempts.max(s.attempted as u64);
                        peak_pending = peak_pending.max(jobs.pending() as u64);
                        att += s.attempted as u64; pro += s.promoted as u64; dem += s.demoted as u64;
                        out += s.outside_radius as u64; blk += s.pool_blocked as u64;
                        if first_demote == 0 && s.demoted > 0 { first_demote = u64::from(tick); }
                        if ca { m.step(&rules, seed as u32, tick, region, engine_core::Budget::UNBOUNDED); }
                    }
                    let (solid1, liquid1) = patch_matter(&m)?;
                    let mut d: u64 = 0xcbf2_9ce4_8422_2325;
                    for y in 0..8i32 {
                        for z in 0..32i32 {
                            for x in 0..32i32 {
                                let c = m.fine_cell(glam::IVec3::new(x, y, z), glam::IVec3::ZERO).map_err(|_| "digest".to_string())?;
                                d = (d ^ u64::from(c.material) ^ (u64::from(c.volume) << 8)).wrapping_mul(0x100_0000_01b3);
                            }
                        }
                    }
                    Ok([att, pro, dem, out, blk, jobs.pending() as u64, m.fine_blocks() as u64 * 1_000_000 + m.fine_free_slots() as u64, d, peak_pending, peak_attempts, refused, first_demote, solid0, liquid0, solid1, liquid1])
                };
                let run_pool = |seed: u64, radius: u32, pool: u64| run_pool_cap(seed, radius, pool, capacity, true);
                let run_at_seed = |seed: u64, radius: u32| run_pool(seed, radius, FINE_POOL);
                // Cap-32 queue: 64 requests per tick into a 32-slot queue must refuse,
                // never exceed 32 pending, and stay deterministic across two runs.
                const SMALL_CAP: usize = 32;
                let c32 = run_pool_cap(seed, radius, FINE_POOL, SMALL_CAP, true)?;
                let c32b = run_pool_cap(seed, radius, FINE_POOL, SMALL_CAP, true)?;
                // Jobs-only run (no CA step): promote/demote alone must conserve every material exactly.
                let jo = run_pool_cap(seed, radius, FINE_POOL, capacity, false)?;
                let run_at = |radius: u32| run_at_seed(seed, radius);
                // Pool pressure: a 64-slot fine pool must refuse promotes (pool_blocked) yet
                // still conserve slots and never exceed its capacity.
                const SMALL_POOL: u64 = 64;
                let tight = run_pool(seed, radius, SMALL_POOL)?;
                let tight_in_use = tight[6] / 1_000_000;
                let tight_free = tight[6] % 1_000_000;
                let a = run_at(radius)?;
                let b = run_at(radius)?;
                let narrow = run_at(8)?;
                let wide = run_at(48)?;
                let steps_zero_ok = steps == 0 || a[0] > 0;
                // Attempts legitimately differ by radius (promoted blocks become demote
                // jobs and leave the queue; outside-radius promotes stay queued), so
                // check the per-run attempt cap instead of equality.
                let cap = u64::from(steps) * FineJobs::MAX_ATTEMPTS as u64;
                let attempts_within_cap = narrow[0] <= cap && wide[0] <= cap && a[0] <= cap;
                // A different seed must yield a different patch (hash actually drives the run).
                let seed_sensitive = run_at_seed(seed.wrapping_add(1), radius)?[7] != a[7];
                Ok(json!({"attempts_nonzero_when_stepped":steps_zero_ok,"attempts_within_cap":attempts_within_cap,"r48_outside_le_r8":wide[3] <= narrow[3],"r48_pending_le_capacity":wide[5] <= capacity as u64,"r8_pending_le_capacity":narrow[5] <= capacity as u64,"radius_sweep":{"r8":{"promoted":narrow[1],"outside_radius":narrow[3]},"r48":{"promoted":wide[1],"outside_radius":wide[3]},
                        "r8_pool_blocked":narrow[4],"r48_pool_blocked":wide[4],"r8_pending":narrow[5],"r48_pending":wide[5],
                        "r8_fine_blocks":narrow[6] / 1_000_000,"r48_fine_blocks":wide[6] / 1_000_000,"r8_demoted":narrow[2],"r48_demoted":wide[2],
                        "r8_attempted":narrow[0],"r48_attempted":wide[0],"r8_free_slots":narrow[6] % 1_000_000,"r48_free_slots":wide[6] % 1_000_000,
                        "digests_differ":narrow[7] != wide[7],"r8_digest":format!("{:016x}", narrow[7]),"r48_digest":format!("{:016x}", wide[7]),
                        "narrow_defers_more":narrow[3] >= wide[3],"narrow_promotes_fewer":narrow[1] <= wide[1]},
                    "steps":steps,"radius":radius,"capacity":capacity,"attempted":a[0],"promoted":a[1],"demoted":a[2],
                    "outside_radius":a[3],"pool_blocked":a[4],"pending":a[5],"fine_blocks":a[6] / 1_000_000,"fine_free_slots":a[6] % 1_000_000,
                    "digest":format!("{:016x}", a[7]),"deterministic":a == b,
                    "pending_le_capacity":a[5] <= capacity as u64,"seed_sensitive":seed_sensitive,
                    "peak_pending":a[8],"peak_pending_le_capacity":a[8] <= capacity as u64,
                    "peak_tick_attempts":a[9],"tick_attempts_le_max":a[9] <= FineJobs::MAX_ATTEMPTS as u64,
                    // Refusals happen only at a full queue: any refusal implies the peak reached capacity.
                    "request_refused":a[10],"refusals_only_when_full":a[10] == 0 || a[8] >= capacity as u64,
                    // Hysteresis: promotes start at tick 1, so a demote job cannot land before tick 1 + HYSTERESIS.
                    "hysteresis":FineJobs::HYSTERESIS,"first_demote_tick":a[11],
                    "demote_respects_hysteresis":a[11] == 0 || a[11] > u64::from(FineJobs::HYSTERESIS),
                    // Pool accounting: in-use + free slots must equal the fixed pool (4096) at every radius.
                    "fine_pool_capacity":FINE_POOL,
                    "cap32":{"capacity":SMALL_CAP,"request_refused":c32[10],"peak_pending":c32[8],"pending":c32[5],
                        "refuses_when_stepped":steps == 0 || c32[10] > 0,"peak_le_cap":c32[8] <= SMALL_CAP as u64,
                        "refusals_only_when_full":c32[10] == 0 || c32[8] >= SMALL_CAP as u64,
                        "deterministic":c32 == c32b,"pool_conserved":c32[6] / 1_000_000 + c32[6] % 1_000_000 == FINE_POOL},
                    "matter":{"solid_before":a[12],"liquid_before":a[13],"solid_after":a[14],"liquid_after":a[15],
                        "solid_conserved":a[12] == a[14],"seeded_nonzero":a[12] > 0 && a[13] > 0,
                        "jobs_only":{"promoted":jo[1],"demoted":jo[2],"solid_conserved":jo[12] == jo[14],"liquid_conserved":jo[13] == jo[15]}},
                    "pool_conserved":([&a, &narrow, &wide].iter().all(|r| r[6] / 1_000_000 + r[6] % 1_000_000 == FINE_POOL)),
                    "pool_pressure":{"pool":SMALL_POOL,"pool_blocked":tight[4],"fine_blocks":tight_in_use,"free_slots":tight_free,
                        "conserved":tight_in_use + tight_free == SMALL_POOL,"within_pool":tight_in_use <= SMALL_POOL,
                        "blocks_when_full":tight[4] > 0 || tight[1] < SMALL_POOL,"pending_le_capacity":tight[5] <= capacity as u64}}))
            }
            Request::FineGovernorProbe { seed, steps, budget_cells, narrow_after } => {
                use engine_core::material::{MovementClass, SIM_MATERIAL_ROWS, SimMaterial};
                use engine_core::reaction::{ReactionTable, SimRules};
                use engine_sim::{Cell, FineGovernor, MatterStore};
                let seed = seed.unwrap_or(1);
                let steps = steps.unwrap_or(300).min(2048);
                let run = || -> Result<(Vec<(u32, u32)>, u32, u64, u32, u32, u32), String> {
                    let mut tab = [SimMaterial::INERT; SIM_MATERIAL_ROWS];
                    tab[1] = SimMaterial { class: MovementClass::Solid, density: 260_000, ..SimMaterial::INERT };
                    tab[3] = SimMaterial { class: MovementClass::Liquid, density: 100_000, flow: 255, ..SimMaterial::INERT };
                    let rules = SimRules::new(tab, ReactionTable::default());
                    let mut m = MatterStore::new(1024, 4096);
                    for z in -1..41 {
                        for x in -1..51 {
                            m.replace_block(glam::IVec3::new(x, 0, z), Cell::filled(1)).map_err(|_| "floor".to_string())?;
                            if x == -1 || x == 50 || z == -1 || z == 40 {
                                m.replace_block(glam::IVec3::new(x, 1, z), Cell::filled(1)).map_err(|_| "ring".to_string())?;
                            }
                        }
                    }
                    let blocks: Vec<glam::IVec3> = (0..2000).map(|i| glam::IVec3::new(i % 50, 1, i / 50)).collect();
                    for &p in &blocks {
                        m.replace_block(p, Cell { volume: 32, ..Cell::filled(3) }).map_err(|_| "layer".to_string())?;
                        m.promote(p, 0).map_err(|_| "promote".to_string())?;
                    }
                    let mut gov = FineGovernor::with_narrow_after(narrow_after.unwrap_or(1));
                    let (mut samples, mut cut, mut deferred, mut nar, mut wid) = (Vec::new(), 0u32, 0u64, 0u32, 0u32);
                    for tick in 1..=steps {
                        for &p in &blocks {
                            m.wake_fine(p);
                        }
                        let budget = match budget_cells {
                            Some(n) => engine_core::Budget::wall(std::time::Duration::from_micros(u64::from(n))),
                            None => engine_core::Budget::UNBOUNDED,
                        };
                        let stats = m.step(&rules, seed as u32, tick, gov.region(glam::IVec3::new(25, 1, 20)), budget);
                        cut += u32::from(stats.fine.truncated);
                        deferred += u64::from(stats.fine.deferred);
                        let before = gov.level();
                        gov.observe(&stats.fine);
                        nar += u32::from(gov.level() > before);
                        wid += u32::from(gov.level() < before);
                        if tick % 30 == 0 {
                            samples.push((tick, gov.radius()));
                        }
                    }
                    Ok((samples, cut, deferred, gov.radius(), nar, wid))
                };
                let a = run()?;
                let b = run()?;
                // Wall-clock budgets are not reproducible; the unbounded path is.
                let deterministic = a == b;
                let radius_by_tick: Vec<_> = a.0.iter().map(|(t, r)| json!({"tick":t,"radius_m":r})).collect();
                Ok(json!({"steps":steps,"radius_by_tick":radius_by_tick,"truncated_ticks":a.1,"deferred_total":a.2,
                    "final_radius_m":a.3,"narrow_after":narrow_after.unwrap_or(1).clamp(1, 8),"narrowings":a.4,"widenings":a.5,"deterministic":deterministic,
                    "budget_unit":"microseconds of wall clock (no cell-counted Budget exists)"}))
            }
            Request::FineBricksProbe { seed, steps } => {
                use engine_sim::{Cell, FINE_CELLS, FINE_SIZE, FineStore};
                let steps = steps.unwrap_or(120).min(2048);
                let mut h = seed.unwrap_or(1) ^ 0x9E37_79B9_7F4A_7C15;
                let mut next = || {
                    h ^= h << 13;
                    h ^= h >> 7;
                    h ^= h << 17;
                    h
                };
                let block = glam::IVec3::ZERO;
                let mut store = FineStore::new(1);
                if store.promote(block, Cell::EMPTY, 0).is_err() {
                    return Err("fine store refused the sample block".to_string());
                }
                let at = |x: i32, y: i32, z: i32| glam::IVec3::new(x, y, z);
                let (cx, cz) = ((next() % 4) as i32, (next() % 4) as i32);
                let height = 1 + (next() % 3) as i32;
                for k in 0..height {
                    let y = FINE_SIZE - 1 - k;
                    store.set(block, at(cx, y, cz), Cell::filled(1 + (next() % 5) as u8), 0);
                }
                let count = |s: &FineStore| s.cells(block).map_or(0, |c| c.iter().filter(|c| c.volume > 0).count());
                let occupied_before = count(&store);
                let mut cells_moved = 0u64;
                for tick in 0..steps {
                    for y in 1..FINE_SIZE {
                        for z in 0..FINE_SIZE {
                            for x in 0..FINE_SIZE {
                                let Some(cells) = store.cells(block) else { break };
                                let idx = |p: glam::IVec3| (p.x + FINE_SIZE * (p.z + FINE_SIZE * p.y)) as usize;
                                let (here, below) = (cells[idx(at(x, y, z))], cells[idx(at(x, y - 1, z))]);
                                if here.volume > 0 && below.volume == 0 {
                                    store.set(block, at(x, y - 1, z), here, tick + 1);
                                    store.set(block, at(x, y, z), Cell::EMPTY, tick + 1);
                                    cells_moved += 1;
                                }
                            }
                        }
                    }
                }
                let mut digest = 0xcbf2_9ce4_8422_2325u64;
                if let Some(cells) = store.cells(block) {
                    for c in cells.iter().take(FINE_CELLS) {
                        for b in [c.material, c.volume] {
                            digest = (digest ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
                        }
                    }
                }
                Ok(json!({"steps": steps, "cells_moved": cells_moved, "occupied_before": occupied_before,
                    "occupied_after": count(&store), "digest": digest.to_string()}))
            }
            Request::ReplicationProbe {} => {
                let (inv, exp) = crate::multiplayer::replica_digests(w);
                Ok(json!({"repair_enabled": crate::multiplayer::replica_repair_enabled(),
                    "digests_present": inv.is_some() && exp.is_some(),
                    "digest_count": inv.is_some() as u8 + exp.is_some() as u8,
                    "digests_differ": inv.is_some() && exp.is_some() && inv != exp,
                    "digests_equal": inv.is_some() && inv == exp,
                    "digests_absent": inv.is_none() && exp.is_none(),
                    "digests_one_sided": inv.is_some() != exp.is_some(),
                    "digests_consistent": inv == exp,
                    "inventory_digest": inv.map(|d| d.to_string()), "expedition_digest": exp.map(|d| d.to_string())}))
            }
            Request::EmpProbe { cell, chemical } => {
                let p = world::factory::emp::emp_probe(&*w, glam::IVec3::from_array(cell), chemical);
                Ok(match p {
                    Some((c, r, radius, bonus, drain)) => json!({"found":true,"chemical":c,"reagent":r,"radius":radius,"drain_bonus":bonus,"drain_per_tick":drain}),
                    None => json!({"found":false}),
                })
            }
            Request::PowerProbe { cells, set_water, gauge } => {
                use world::factory::power as fpw;
                let gauge_r = gauge.map(|[s, m, t]| json!({"text":fpw::fmt_signal_gauge(s, m),"lit":fpw::signal_lamp_lit(s, t)}));
                let wrote = set_water.map(|[x, y, z, v]| {
                    w.set_water_microlitres(glam::IVec3::new(x as i32, y as i32, z as i32), v.max(0) as u64)
                });
                let list: Vec<Value> = cells.iter().take(16).map(|c| {
                    let p = glam::IVec3::from_array(*c);
                    let grid = w.factory.grid(p).map(|g| json!({"energized":g.energized,"generation":g.generation,"load":g.load,
                        "battery_flow":g.battery_flow,"stored":g.stored,"capacity":g.capacity,"machines":g.machines,
                        "generators":g.generators,"batteries":g.batteries,"tier":g.tier,"throughput":g.throughput}))
                        .unwrap_or(Value::Null);
                    json!({"cell":c,"water_microlitres":w.water_microlitres(p),"water_fill":w.water_fill(p),"grid":grid})
                }).collect();
                Ok(json!({"wrote":wrote,"cells":list,"node_count":w.factory.nodes.len(),"gauge":gauge_r,
                    "machine_steps_100":fpw::machine_steps(100)}))
            }
            Request::FactoryState {} => {
                Ok(json!({"autocraft_enabled":w.rules.systems.enabled("autocraft"),
                    "autocraft_active":w.factory.autocraft.is_some(),
                    "autocraft_waiting":w.factory.autocraft_waiting.len(),
                    "autocraft_max_count":world::factory::AUTOCRAFT_MAX_COUNT,
                    "pile_geometry":w.factory.pile_geometry,
                    "node_count":w.factory.nodes.len()}))
            }
            Request::PlanProbe { item, count, stock, simulate } => {
                let rows = world::factory::autocraft::load();
                Ok(match world::factory::autocraft::plan_checked(&rows, &stock, &item, count.max(1)) {
                    Ok(p) => {
                        use world::factory::autocraft as ac;
                        let mut sim = Value::Null;
                        if simulate > 0 {
                            let mut st = stock.clone();
                            let requested = ac::request(&mut st, &item, count.max(1));
                            let stock_after = json!(st);
                            sim = json!({"requested":requested.is_ok(),"stock_after":stock_after});
                            if let Ok(job) = requested {
                                let mut slot = Some(job);
                                let mut last = None;
                                let mut ran = 0u32;
                                while ran < simulate.min(200_000) && slot.is_some() {
                                    let due = slot.as_ref().and_then(|j| ac::machine_due(j)).map(|_| true);
                                    ac::tick_job(&mut slot, &mut last, due);
                                    ran += 1;
                                }
                                sim = json!({"requested":true,"stock_after":stock_after,"ticks":ran,"finished":slot.is_none(),"outcome":last.map(|o| format!("{o:?}"))});
                            }
                        }
                        json!({"ok":true,"steps":p.steps.iter().take(64).map(|s| json!({"item":s.item,"runs":s.runs,"ticks":s.ticks,"machine":s.machine})).collect::<Vec<_>>(),
                        "step_count":p.steps.len(),"total_runs":p.steps.iter().map(|s| u64::from(s.runs)).sum::<u64>(),
                        "total_ticks":p.steps.iter().map(|s| u64::from(s.ticks).saturating_mul(u64::from(s.runs))).sum::<u64>(),
                        "reserved":p.reserved,"error":Value::Null,"sim":sim,"table_rows":rows.len(),
                        "unbounded_steps":p.steps.len() > 64,
                        "max_step_ticks":p.steps.iter().map(|s| s.ticks).max().unwrap_or(0),
                        "max_step_runs":p.steps.iter().map(|s| s.runs).max().unwrap_or(0),
                        "distinct_machines":p.steps.iter().map(|s| format!("{:?}", s.machine)).collect::<std::collections::BTreeSet<_>>().len(),
                        "final_item_planned":p.steps.last().is_some_and(|s| s.item == item),
                        "all_runs_positive":p.steps.iter().all(|s| s.runs > 0),
                        "all_ticks_positive":p.steps.iter().all(|s| s.ticks > 0),
                        "distinct_items":p.steps.iter().map(|s| s.item.as_str()).collect::<std::collections::BTreeSet<_>>().len()})
                    }
                    Err(e) => json!({"ok":false,"steps":[],"table_rows":rows.len(),"error":format!("{e:?}")}),
                })
            }
            Request::CaRegionState { origin, prelaunch, waits } => {
                use crate::simulation::cpu_region as cpr;
                let at = origin.map_or_else(|| player.pos.floor().as_ivec3(), glam::IVec3::from_array);
                let mut r = cpr::Region::import(w, at)?;
                r.set_prelaunch(prelaunch);
                r.stats.streak = waits;
                let mut v = serde_json::from_str::<Value>(&format!("{{{}}}", r.summary())).map_err(|e| e.to_string())?;
                if let Value::Object(m) = &mut v {
                    m.insert("origin".into(), json!(at.to_array()));
                    m.insert("stall_bound".into(), json!(cpr::PRELAUNCH_MAX_STALL_PLAYER_STEPS));
                }
                Ok(v)
            }
            Request::StorageState {} => Ok(json!({
                "save_version":world::storage::SAVE_VERSION,
                "strong_digest_enabled":world::storage::strong_digest_enabled(),
                "magic":world::storage::current_magic_text(),
                "digest_trailer_len":36,
                "run":{"reviewSave":world::storage::review_directory().map(|d| d.display().to_string()),
                    "readOnly":world::storage::read_only(),
                    "outputDir":world::storage::output_directory("captures").display().to_string(),
                    "files":world::storage::review_prints().map(|(open, now)| json!({
                        "open":{"files":open.files,"bytes":open.bytes,"hash":format!("{:016x}", open.hash)},
                        "now":{"files":now.files,"bytes":now.bytes,"hash":format!("{:016x}", now.hash)},
                        "unchanged":open == now})),
                    // The live scene, so a review run can confirm it opened at the saved pose, time and sky.
                    "scene":{"feet_m":(player.pos * w.voxel_scale.meters()).to_array(),"yaw":player.yaw,"pitch":player.pitch,
                        "day":clock.day_index(),"time_of_day":clock.time_of_day(),
                        "cloud_coverage":clock.cloud_controls().coverage}}})),
            Request::AspectState { name, planes } => {
                let mut out = serde_json::Map::new();
                out.insert("primal_count".into(), json!(0));
                out.insert("op".into(), json!("aspect_state"));
                out.insert("declared".into(), json!(true));
                out.insert("aspects_bytes".into(), json!(engine_content::aspects::ASPECTS_RON.len()));
                out.insert("aspects_error".into(), Value::Null);
                let tr = engine_content::aspects::table_result();
                if let Err(e) = &tr { out.insert("aspects_error".into(), json!(e)); }
                if let Ok(t) = tr {
                    let tags: Vec<Value> = t.tags_of(&name).iter().map(|(a, n)| json!({"aspect":a,"amount":n})).collect();
                    let totals = t.primal_totals(&name);
                    let primals: serde_json::Map<String, Value> = t.primals.iter().cloned().zip(totals.iter().map(|n| json!(n))).collect();
                    out.insert("name".into(), json!(name));
                    out.insert("tags".into(), json!(tags));
                    out.insert("primals".into(), Value::Object(primals));
                    out.insert("primal_count".into(), json!(t.primals.len()));
                    out.insert("tag_count".into(), json!(tags.len()));
                    out.insert("primal_sum".into(), json!(totals.iter().map(|n| *n as i64).sum::<i64>()));
                    out.insert("tag_amount_sum".into(), json!(tags.iter().filter_map(|v| v["amount"].as_i64()).sum::<i64>()));
                    out.insert("has_tags".into(), json!(!tags.is_empty()));
                    out.insert("tag_aspects".into(), json!(tags.iter().filter_map(|v| v["aspect"].as_str().map(str::to_string)).collect::<Vec<_>>()));
                    out.insert("primal_names".into(), json!(t.primals.clone()));
                    out.insert("compound_count".into(), json!(t.compounds.len()));
                    out.insert("compound_parents".into(), json!(t.compounds.iter().take(32).map(|c| json!({"name":c.name,"parents":c.parents})).collect::<Vec<_>>()));
                    out.insert("compounds".into(), json!(t.compounds.iter().take(64).map(|c| c.name.clone()).collect::<Vec<_>>()));
                }
                if planes {
                    let p = &w.planes;
                    out.insert("planes".into(), json!({"enabled":p.enabled,"rule_count":p.rule_count(),
                        "fed":p.fed(),"spread":p.spread(),"budget_bytes":p.budget_bytes(),"total":p.total(),"digest":p.digest()}));
                }
                Ok(Value::Object(out))
            }
            Request::QuarryProbe { position, shape, width, length, target, mode, facing, cells, live, ticks, kind } => {
                use world::factory::quarry as q;
                let mut live_state = Value::Null;
                if live {
                    let cell = match kind { Some(k) => place(w, position, &k, None)?, None => glam::IVec3::from_array(position) };
                    let anchor = world::factory::probe(w, cell).ok_or("no machine at position")?.pos;
                    let node = w.factory.nodes.get_mut(&anchor).ok_or("machine vanished")?;
                    node.quarry.shape = q::Shape::from_code(shape).ok_or("unknown shape code (0..7)")?;
                    node.quarry.width = width;
                    node.quarry.length = length;
                    node.target = target;
                    node.mode = mode;
                    if ticks > 0 {
                        if ticks > machine::MAX_STEPS { return Err(format!("ticks 0..{}", machine::MAX_STEPS)); }
                        machine::step(w, player, ticks);
                    }
                    live_state = world::factory::probe(w, cell).map_or(Value::Null, |p| machine::json(&p));
                    let dug = w.factory.nodes.get(&anchor).map(|n| n.excavation);
                    let live_mode = w.factory.nodes.get(&anchor).map(|n| (n.mode, n.target));
                    if let Value::Object(m) = &mut live_state {
                        m.insert("excavation".into(), json!(dug));
                        m.insert("mode".into(), json!(live_mode.map(|x| x.0)));
                        m.insert("target".into(), json!(live_mode.map(|x| x.1)));
                        let fb = w.factory.nodes.get(&anchor).and_then(q::face_budget);
                        m.insert("live_face_budget".into(), json!(fb));
                        m.insert("live_width".into(), json!(w.factory.nodes.get(&anchor).map(|n| n.quarry.width)));
                        m.insert("live_length".into(), json!(w.factory.nodes.get(&anchor).map(|n| n.quarry.length)));
                        m.insert("live_shape".into(), json!(w.factory.nodes.get(&anchor).map(|n| n.quarry.shape.code())));
                        m.insert("live_facing".into(), json!(w.factory.nodes.get(&anchor).map(|n| n.facing.to_array())));
                    }
                }
                let mut n = world::factory::Node::new(world::factory::Kind::Quarry);
                n.quarry.shape = q::Shape::from_code(shape).ok_or("unknown shape code (0..7)")?;
                n.quarry.width = width;
                n.quarry.length = length;
                n.target = target;
                n.mode = mode;
                n.facing = [glam::IVec3::X, glam::IVec3::NEG_X, glam::IVec3::Z, glam::IVec3::NEG_Z][usize::from(facing.min(3))];
                let size = world::factory::step(w);
                let path = q::Path::new(glam::IVec3::from_array(position), &n, size);
                if path.width <= 0 || path.length <= 0 || path.depth <= 0 { return Err("quarry footprint is empty".into()); }
                let limit = path.limit();
                let included = (0..limit.min(65536)).filter(|&i| path.includes(path.cell(i))).count();
                let at: Vec<bool> = cells.iter().take(64).map(|c| path.includes(glam::IVec3::from_array(*c))).collect();
                Ok(json!({"shape":shape,"origin":path.origin.to_array(),"width":path.width,"length":path.length,"depth":path.depth,
                    "limit":limit,"included":included,"face_budget":q::face_budget(&n),"budget_stop":q::face_budget(&n).map(|b| b.min(included as u32)),"at":at,"live":live_state}))
            }
            Request::RigidProbe { spawn, grip, release, sleep_flood_stagger, reset_counters, probe_sleep_stagger, rigid_quota, step_budget, contact_budget, far_contact_quota, far_sleep, far_substep_cap } => {
                if let Some(on) = far_substep_cap {
                    crate::simulation::rigid::set_rigid_far_substep_cap(on);
                }
                if let Some(on) = far_sleep {
                    crate::simulation::rigid::set_rigid_far_sleep(on);
                }
                if let Some(n) = far_contact_quota {
                    crate::simulation::rigid::contact::set_rigid_far_contact_quota(n);
                }
                if let Some(on) = contact_budget {
                    crate::simulation::rigid::set_rigid_contact_budget(on);
                }
                if let Some(q) = rigid_quota {
                    crate::low_spec::restore_rigid_quota((q[0], q[1]));
                }
                if let Some(b) = step_budget {
                    crate::simulation::rigid::set_rigid_step_budget(b);
                }
                if let Some(on) = sleep_flood_stagger {
                    crate::simulation::rigid::set_sleep_flood_stagger(on);
                }
                if reset_counters {
                    crate::simulation::rigid::reset_sleep_flood_counters();
                    crate::simulation::rigid::reset_tick_time();
                    crate::simulation::rigid::fracture::reset_rigid_fracture_quota_peaks();
                    crate::simulation::rigid::contact::reset_rigid_far_quota_cursor();
                    crate::simulation::rigid::reset_far_substep_clamps();
                }
                let sleep_probe = if probe_sleep_stagger {
                    Some(crate::simulation::rigid::probe_sleep_flood_stagger())
                } else {
                    None
                };
                let mut spawned = Value::Null;
                if let Some(s) = spawn {
                    let cells: Vec<(glam::IVec3, world::BlockId)> = s.cells.iter().take(64)
                        .map(|c| (glam::IVec3::from_array(*c), world::BlockId::Stone)).collect();
                    let origin = cells.first().map_or(glam::IVec3::ZERO, |c| c.0);
                    spawned = json!(w.sandbox.add_debris(origin, &cells, glam::Vec3::from_array(s.velocity)));
                }
                let gripped = grip.map(|g| w.sandbox.grip_at(glam::IVec3::from_array(g.cell), glam::Vec3::from_array(g.target)));
                if let Some(throw) = release {
                    let scale = w.voxel_scale.meters();
                    w.sandbox.release_grip(glam::Vec3::from_array(throw), scale);
                }
                let bodies: Vec<Value> = w.sandbox.bodies.iter().take(8).map(|b| json!({
                    "origin":b.origin.to_array(),"cells":b.occupied.len(),"position":b.position.to_array(),
                    "velocity":b.velocity.to_array(),"angular":b.angular.to_array(),"felled_tree":b.felled_tree,"settle_time":b.settle_time})).collect();
                let total_cells: usize = w.sandbox.bodies.iter().map(|b| b.occupied.len()).sum();
                let moving = w.sandbox.bodies.iter().filter(|b| b.velocity.length_squared() > 1e-4 || b.angular.length_squared() > 1e-4).count();
                let mut out = json!({"spawned":spawned,"count":w.sandbox.bodies.len(),"total_cells":total_cells,"moving_bodies":moving,
                    "max_speed":w.sandbox.bodies.iter().map(|b| b.velocity.length()).fold(0.0f32, f32::max),
                    "max_bodies":crate::simulation::sandbox::MAX_BODIES,"volume_bodies":w.sandbox.volume_bodies.len(),
                    "structural_env_off":std::env::var_os("AXIOM_STRUCTURAL").is_some_and(|v| v == "0"),
                    "structural_shared":std::env::var_os("AXIOM_STRUCTURAL_SHARED").is_some_and(|v| v == "1"),
                    "support_visits":crate::simulation::WorldSimulation::last_work().support_visits,
                    "sleep_flood_stagger":crate::simulation::rigid::sleep_flood_stagger_enabled(),
                    "sleep_flood_skips":crate::simulation::rigid::sleep_flood_skips(),
                    "sleep_flood_probes":crate::simulation::rigid::sleep_flood_probes(),"bodies":bodies,
                    "gripped":gripped,"grip":w.sandbox.grip.map(|g| json!({"cell":g.cell.to_array(),"target":g.target.to_array()}))});
                if let Some(p) = sleep_probe {
                    out["sleep_probe"] = json!({
                        "sleep_flood_stagger": p.sleep_flood_stagger,
                        "dry_skips": p.dry_skips,
                        "dry_probes": p.dry_probes,
                        "dry_still_asleep": p.dry_still_asleep,
                        "water_woke": p.water_woke,
                        "water_wake_ticks": p.water_wake_ticks,
                    });
                }
                // Last-tick rigid counters (the same values `MeasureRigid` prints; report only).
                let c = crate::simulation::rigid::counters();
                out["counters"] = json!({"bodies":c.bodies,"awake":c.awake,"contacts":c.contacts,
                    "flood_checks_skipped":c.flood_checks_skipped,"loose_captures":c.loose_captures,
                    "loose_dropped":c.loose_dropped,"loose_pending":w.loose_checks.len(),"loose_rule":w.rules.loose_blocks_fall,
                    "rigid_sleeping_count":c.rigid_sleeping_count,"rigid_contacts_deferred":c.rigid_contacts_deferred,
                    "far_contact_cap":crate::simulation::rigid::far_contact_cap_enabled(),
                    // `--rigid-far-contact-quota`: quota, last-tick near / far solved / far deferred bodies, cursor.
                    "far_quota":{"quota":crate::simulation::rigid::contact::rigid_far_contact_quota(),
                        "near_bodies":crate::simulation::rigid::contact::rigid_far_quota_stats()[0],
                        "far_solved_bodies":crate::simulation::rigid::contact::rigid_far_quota_stats()[1],
                        "far_deferred_bodies":crate::simulation::rigid::contact::rigid_far_quota_stats()[2],
                        "cursor":crate::simulation::rigid::contact::rigid_far_quota_cursor(),
                        "pairs_deferred":crate::simulation::rigid::contact::rigid_far_quota_pairs()[0],
                        "pairs_deferred_total":crate::simulation::rigid::contact::rigid_far_quota_pairs()[1],
                        "planned_ticks":crate::simulation::rigid::contact::rigid_far_quota_replay()[0],
                        "plan_digest":format!("{:016x}", crate::simulation::rigid::contact::rigid_far_quota_replay()[1]),
                        // Report-only wall µs of quota-planned ticks since the last reset.
                        "tick_us":{"last":crate::simulation::rigid::contact::rigid_far_quota_tick_us()[0],
                            "peak":crate::simulation::rigid::contact::rigid_far_quota_tick_us()[1],
                            "mean":crate::simulation::rigid::contact::rigid_far_quota_tick_us()[2]}},
                    "rigid_contacts_capped":c.rigid_contacts_capped,"rigid_step_substeps":c.rigid_step_substeps,
                    "rigid_step_budget":c.rigid_step_budget,"rigid_settle_sleeps":c.rigid_settle_sleeps,
                    "rigid_contacts_capped_total":c.rigid_contacts_capped_total,
                    "rigid_settle_sleeps_total":c.rigid_settle_sleeps_total});
                let (clamp_last, clamp_total) = crate::simulation::rigid::rigid_far_substep_clamps();
                let (saved_last, saved_total) = crate::simulation::rigid::rigid_far_substeps_saved();
                let (cap_us_last, cap_us_peak) = crate::simulation::rigid::rigid_tick_us();
                let (near_last, near_total) = crate::simulation::rigid::rigid_near_full_sweeps();
                // Off/on A/B window since reset_counters: compare these between a cap-off and a cap-on run.
                let (win_ticks, win_substeps, win_us) = crate::simulation::rigid::rigid_far_substep_window();
                let win_div = win_ticks.max(1) as f64;
                out["far_substep_cap_window"] = json!({"ticks":win_ticks,"substeps_total":win_substeps,
                    "tick_us_total":win_us,"substeps_per_tick":win_substeps as f64 / win_div,
                    "tick_us_mean":win_us as f64 / win_div});
                // Off/on verdict: the window before the last reset against the current one.
                let (win_cap, win_mixed) = crate::simulation::rigid::rigid_far_substep_window_cap();
                let current = (win_ticks, win_substeps, win_us, win_cap, win_mixed);
                let baseline = crate::simulation::rigid::rigid_far_substep_baseline();
                out["far_substep_cap_window"]["cap_on"] = json!(win_cap);
                out["far_substep_cap_window"]["mixed"] = json!(win_mixed);
                out["far_substep_cap_ab"] = json!({
                    "min_ticks":crate::simulation::rigid::FAR_SUBSTEP_AB_MIN_TICKS,
                    "has_baseline":baseline.is_some(),
                    "baseline":baseline.map(|b| json!({"ticks":b.0,"substeps_total":b.1,"tick_us_total":b.2,"cap_on":b.3,"mixed":b.4})),
                    "verdict":baseline.map_or("need_off_and_on_windows", |b| crate::simulation::rigid::far_substep_ab_verdict(b, current))});
                // Near fidelity: swept substeps within 64 m should match between equal-length off/on windows.
                let (near_base, near_cur) = crate::simulation::rigid::rigid_near_window_substeps();
                out["far_substep_cap_ab"]["near_substeps"] = json!({"baseline":near_base,"current":near_cur});
                out["far_substep_cap_ab"]["near_fidelity"] = json!(baseline.map_or("need_off_and_on_windows", |b|
                    crate::simulation::rigid::far_substep_near_fidelity((b.0, b.3, b.4, near_base), (win_ticks, win_cap, win_mixed, near_cur))));
                // Near state: hash of pre-step state of bodies within 64 m; equal for repeated runs from one start.
                let (hash_base, hash_cur) = crate::simulation::rigid::rigid_near_window_hash();
                out["far_substep_cap_ab"]["near_hash"] = json!({"baseline":format!("{hash_base:016x}"),"current":format!("{hash_cur:016x}")});
                out["far_substep_cap_ab"]["near_state"] = json!(baseline.map_or("need_off_and_on_windows", |b|
                    crate::simulation::rigid::far_substep_near_state((b.0, b.3, b.4, hash_base), (win_ticks, win_cap, win_mixed, hash_cur))));
                out["far_substep_cap"] = json!({"enabled":crate::simulation::rigid::rigid_far_substep_cap_enabled(),
                    "near_full_sweeps_last_tick":near_last,"near_full_sweeps_total":near_total,
                    "clamps_last_tick":clamp_last,"clamps_total":clamp_total,"substeps_last_tick":c.rigid_step_substeps,
                    "substeps_saved_last_tick":saved_last,"substeps_saved_total":saved_total,
                    "tick_us":{"last":cap_us_last,"peak":cap_us_peak}});
                let (far_last, far_total) = crate::simulation::rigid::rigid_far_settle_sleeps();
                let (tick_us_last, tick_us_peak) = crate::simulation::rigid::rigid_tick_us();
                out["far_sleep"] = json!({"enabled":crate::simulation::rigid::rigid_far_sleep_enabled(),
                    "world_rule":w.rules.systems.enabled("rigid_far_sleep_gate"),
                    "active":c.awake,"sleeping":c.rigid_sleeping_count,"sleeps_last_tick":far_last,
                    "sleeps_total":far_total,"contact_skips_last_tick":crate::simulation::rigid::rigid_sleep_contact_skips(),
                    "sleeping_pair_skips":{"last":crate::simulation::rigid::rigid_sleeping_pair_skips().0,"total":crate::simulation::rigid::rigid_sleeping_pair_skips().1},
                    "hysteresis_holds":{"last":crate::simulation::rigid::rigid_far_hysteresis_holds().0,"total":crate::simulation::rigid::rigid_far_hysteresis_holds().1},"step_us":{"last":tick_us_last,"peak":tick_us_peak}});
                out["contact_budget"] = json!({"enabled":crate::simulation::rigid::rigid_contact_budget_enabled(),
                    "pairs_per_tick":crate::simulation::rigid::rigid_contact_budget_pairs(),
                    "far_sleep_bodies_last_tick":crate::simulation::rigid::rigid_far_sleep_bodies(),
                    // Applied per-tick pair cap (0 = unlimited) and last-tick solved/deferred/carried pairs.
                    "applied_pairs_per_tick":crate::simulation::rigid::applied_quotas().0,
                    "pairs_solved_last_tick":crate::simulation::rigid::contact::rigid_contacts_last_tick(),
                    "pairs_deferred_last_tick":crate::simulation::rigid::contact::rigid_contacts_deferred(),
                    "pairs_carried_last_tick":crate::simulation::rigid::contact::rigid_contacts_carried(),
                    // Bit-level body state hash (hex) for comparing repeated headless replays.
                    "state_hash":format!("{:016x}", crate::simulation::rigid::rigid_state_hash(&w.sandbox.bodies))});
                // System `bounded_fracture_budget`: shard drain counters; drain_us is wall time, report only.
                let fb = crate::simulation::rigid::fracture::budget_report();
                out["fracture_budget"] = json!({"enabled":w.rules.systems.enabled("bounded_fracture_budget"),
                    "shards_per_tick":crate::simulation::rigid::fracture::SHARDS_PER_TICK,
                    "spawned_last":c.fracture_spawned,"deferred_last":c.fracture_deferred,
                    "deferred_peak":c.fracture_deferred_peak,"queued":fb.queued,"drains":fb.drains,
                    "spawned_total":fb.spawned_total,"drain_us_last":fb.drain_us_last,"drain_us_peak":fb.drain_us_peak,
                    "queue_cap":fb.queue_cap,"dropped_last":fb.dropped_last,"dropped_total":fb.dropped_total,
                    "stale_last":fb.stale_last,"stale_total":fb.stale_total,
                    "wait_last":fb.wait_last,"wait_peak":fb.wait_peak,
                    "max_wait_drains":crate::simulation::rigid::fracture::MAX_WAIT_DRAINS,
                    "aged_last":fb.aged_last,"aged_total":fb.aged_total,
                    // Drain-order fold (hex); equal across repeat seeded runs = deterministic priority.
                    "order_hash_last":format!("{:016x}", fb.order_hash_last),
                    // Peak bodies per drain and bodies past the 16-shard cap (last split overshoot).
                    "spawned_peak":fb.spawned_peak,"overshoot_total":fb.overshoot_total,
                    // Overshoot not yet repaid; the next drain's cap is 16 minus this.
                    "debt":fb.debt});
                let (quota_contacts, quota_fractures) = crate::low_spec::rigid_quotas();
                out["rigid_quota"] = json!({"contacts":quota_contacts,"fractures":quota_fractures,
                    "contacts_last_tick":crate::simulation::rigid::contact::rigid_contacts_last_tick(),
                    "contacts_deferred":crate::simulation::rigid::contact::rigid_contacts_deferred(),
                    "contacts_carried":crate::simulation::rigid::contact::rigid_contacts_carried(),
                    "fractures_last_tick":crate::simulation::rigid::fracture::rigid_fractures_last_tick(),
                    "fractures_deferred":crate::simulation::rigid::fracture::rigid_fractures_deferred(),
                    "fractures_carried":crate::simulation::rigid::fracture::rigid_fractures_carried(),
                    "fractures_skipped":crate::simulation::rigid::fracture::rigid_fractures_skipped(),
                    "min_fracture_speed":crate::simulation::rigid::fracture::MIN_FRACTURE_SPEED});
                // Row telemetry names: per-tick fracture checks/deferred (last + peak since
                // reset_counters, deterministic) and rigid step wall time (report only).
                let (fx_peak, fx_def_peak, fx_ticks) = crate::simulation::rigid::fracture::rigid_fracture_quota_peaks();
                let (step_us_last, step_us_peak) = crate::simulation::rigid::rigid_tick_us();
                out["fracture_quota"] = json!({"quota":crate::simulation::rigid::fracture::rigid_fracture_quota(),
                    "max_per_tick":crate::simulation::rigid::fracture::MAX_FRACTURE_CHECKS_PER_TICK,
                    "fracture_checks_per_tick":crate::simulation::rigid::fracture::rigid_fractures_last_tick(),
                    "fracture_checks_peak":fx_peak,
                    "fracture_deferred_count":crate::simulation::rigid::fracture::rigid_fractures_deferred(),
                    "fracture_deferred_peak":fx_def_peak,"quota_ticks":fx_ticks,
                    "rigid_step_us":step_us_last,"rigid_step_us_peak":step_us_peak,
                    // Drain check: sites still queued, longest carry (drains) and whether the queue emptied.
                    "fracture_queued":fb.queued,"fracture_wait_peak":fb.wait_peak,"drained":fb.queued == 0});
                // Bit-exact FNV-1a over every body's state in body order, so two capped
                // runs of the same scenario can be compared for identical traces.
                let mut trace: u64 = 0xcbf2_9ce4_8422_2325;
                let mut mix = |v: u32| {
                    for byte in v.to_le_bytes() {
                        trace = (trace ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
                    }
                };
                for b in &w.sandbox.bodies {
                    mix(b.occupied.len() as u32);
                    for v in b.position.to_array().into_iter().chain(b.velocity.to_array()).chain(b.angular.to_array()) {
                        mix(v.to_bits());
                    }
                    mix(b.settle_time.to_bits());
                }
                // Low 53 bits keep the value exact as a JSON number.
                out["rigid_quota"]["trace_hash"] = json!(trace & ((1u64 << 53) - 1));
                out["rigid_quota"]["trace_bodies"] = json!(w.sandbox.bodies.len());
                // System deterministic_rigid_quota: quotas the last tick applied and report-only tick time.
                let (applied_contacts, applied_fractures) = crate::simulation::rigid::applied_quotas();
                let (tick_us_last, tick_us_peak) = crate::simulation::rigid::rigid_tick_us();
                out["rigid_quota"]["fixed"] = json!(w.rules.systems.enabled("deterministic_rigid_quota"));
                // System fixed_step_sim_quota: same per-step caps for every 120 Hz step in a FrameSteps group.
                out["rigid_quota"]["fixed_step_sim_quota"] = json!(w.rules.systems.enabled("fixed_step_sim_quota"));
                // False when the window loop keeps a frame's grouped steps together (no wall-deadline split).
                out["rigid_quota"]["frame_deadline_split"] = json!(crate::simulation::frame_steps_wall_split(w));
                out["rigid_quota"]["applied_contacts"] = json!(applied_contacts);
                out["rigid_quota"]["applied_fractures"] = json!(applied_fractures);
                out["rigid_quota"]["tick_us_last"] = json!(tick_us_last);
                out["rigid_quota"]["tick_us_peak"] = json!(tick_us_peak);
                Ok(out)
            }
            Request::Genetics { seed, temp_c, humidity, light, flower } => {
                let amb = engine_content::genetics::Ambient { temp_c, humidity_per_mille: humidity, light, flower };
                let (ev, bonus) = engine_content::genetics::probe_for(seed, &amb).ok_or_else(|| "genetics table unavailable".to_string())?;
                let evidence: Vec<Value> = ev.iter().take(32).map(|e| json!({"trait":e.trait_name,"first":e.first,"second":e.second,
                    "dominant":e.dominant,"value":e.value,"homozygous":e.homozygous})).collect();
                let homozygous_count = ev.iter().filter(|e| e.homozygous).count();
                Ok(json!({"seed":seed,"trait_count":ev.len(),"yield_bonus":bonus,"homozygous_count":homozygous_count,
                    "heterozygous_count":ev.len() - homozygous_count,"evidence_truncated":ev.len() > 32,"evidence_shown":evidence.len(),
                    "no_dominant_count":ev.iter().filter(|e| e.dominant.is_empty()).count(),
                    "distinct_trait_count":ev.iter().map(|e| e.trait_name.as_str()).collect::<std::collections::BTreeSet<_>>().len(),
                    "dominant_count":ev.iter().filter(|e| !e.dominant.is_empty()).count(),
                    "has_yield_bonus":bonus != 0,"has_homozygous":homozygous_count > 0,"evidence":evidence}))
            }
            Request::PoliticsState => Ok(world::travel::civilization::politics::observe(w)),
            Request::ToolWorkshopProbe { tool, reforge, loot, schema, materials } => {
                use world::tool_workshop as tw;
                let bank = &w.adventure.tool_bank;
                let found = tool.and_then(|id| bank.get(usize::from(id)).map(|t| (id, t)));
                let tool_json = found.map_or(Value::Null, |(id, t)| json!({"id":id,"schema":t.schema,"xp":t.xp,
                    "durability_left":t.durability_left,"modifiers":t.modifiers,
                    "handle_flammability":t.handle_flammability().ok(),"burns":t.burns().ok(),"floats":t.floats().ok(),
                    "assembly_error":t.burns().err().map(|e| e.to_string())}));
                let reforge_json = match (reforge, found) {
                    (true, Some((id, t))) => {
                        let mut inv = w.inventory.clone();
                        Some(match tw::prepare_reforge(t, &mut inv, id) {
                            Ok((next, paid)) => json!({"ok":true,"error":null,"modifiers":next.modifiers,"paid":paid}),
                            Err(e) => json!({"ok":false,"error":e,"modifiers":[],"paid":false}),
                        })
                    }
                    (true, None) => Some(json!({"ok":false,"error":"Unknown Tool","modifiers":[],"paid":false})),
                    _ => None,
                };
                let loot_json = loot.map(|[seed, tier]| {
                    let row = tw::LOOT.iter().find(|r| r.tier == tier);
                    let (sockets, gems) = row.map_or((0, Vec::new()), |r| (r.sockets, r.gems.clone()));
                    match tw::roll_loot_gear(seed, tier) {
                        Some((g, rarity)) => json!({"tier":tier,"sockets":sockets,"gems":gems,"rolled":true,
                            "schema":g.schema,"rarity":rarity,"modifiers":g.modifiers}),
                        None => json!({"tier":tier,"sockets":sockets,"gems":gems,"rolled":false,
                            "schema":null,"rarity":null,"modifiers":[]}),
                    }
                });
                let built_json = schema.map(|s| {
                    let ids: Vec<engine_tools::MaterialId> = materials.into_iter().map(engine_tools::MaterialId).collect();
                    match engine_tools::ToolAssembly::new(&s, &ids) {
                        Ok(a) => json!({"ok":true,"schema":s,"part_count":a.parts.len(),"modifier_count":a.modifiers.len(),"xp":a.xp,"level":a.level,"modifiers":a.modifiers,"handle_flammability":a.handle_flammability().ok(),
                            "part_materials":a.parts.iter().map(|(_, m)| m.0.clone()).collect::<Vec<_>>(),
                            "part_kinds":a.parts.iter().map(|(k, _)| format!("{k:?}")).collect::<Vec<_>>(),
                            "distinct_materials":a.parts.iter().map(|(_, m)| m.0.as_str()).collect::<std::collections::BTreeSet<_>>().len(),
                            "burns":a.burns().ok(),"floats":a.floats().ok(),"mean_density":a.mean_density().ok(),
                            "assembly_error":a.burns().err().map(|e| e.to_string())}),
                        Err(e) => json!({"ok":false,"schema":s,"part_count":0,"modifier_count":0,"handle_flammability":null,"burns":null,"floats":null,
                            "mean_density":null,"assembly_error":e.to_string()}),
                    }
                });
                Ok(json!({"tools":bank.len(),"tool":tool_json,"reforge":reforge_json,"loot":loot_json,"built":built_json}))
            }
            Request::Enchant { station, mode, action } => {
                let pos = glam::IVec3::from_array(station);
                let bound = match action.as_deref() {
                    None => None,
                    Some("bind") => Some(world::adventure::enchanting::bind(w, pos, mode)),
                    Some("strip") => Some(world::adventure::enchanting::strip(w, pos)),
                    Some(other) => return Err(format!("unknown enchant action {other}")),
                };
                Ok(world::adventure::enchanting::probe(w, pos, mode, bound))
            }
            Request::DamBreakProbe { steps, warmup, wall, liquid } => {
                let rules = &*engine_content::SIM_RULES;
                let (steps, warmup) = (steps.unwrap_or(120).clamp(1, 600), warmup.unwrap_or(10).min(600));
                let d = engine_sim::DamBreak {
                    origin: glam::IVec3::new(0, 1, 0),
                    reservoir: engine_sim::DAM_BREAK_200K,
                    wall: wall.unwrap_or(1),
                    liquid: liquid.unwrap_or(2),
                    release_tick: 1,
                };
                let mut store = engine_sim::BrickStore::new(d.capacity());
                d.build(&mut store).map_err(|_| "brick pool full".to_owned())?;
                let log = d.actions();
                let mut times: Vec<u64> = Vec::new();
                let (mut awake, mut changed) = (0u64, 0u64);
                let (mut peak_awake, mut last_awake) = (0u32, 0u32);
                let (mut blocks_total, mut skipped_total, mut settled_step) = (0u64, 0u64, -1i64);
                for tick in 0..warmup + steps {
                    let start = std::time::Instant::now();
                    let st = engine_sim::run_log(&mut store, rules, 0xda4b, &log, tick..tick + 1)
                        .map_err(|_| "brick pool full".to_owned())?;
                    let us = start.elapsed().as_micros() as u64;
                    if tick >= warmup {
                        times.push(us);
                        for s in &st {
                            blocks_total += u64::from(s.blocks);
                            skipped_total += u64::from(s.skipped_blocks);
                            if s.changed_blocks == 0 && settled_step < 0 { settled_step = i64::from(tick - warmup); }
                            peak_awake = peak_awake.max(s.active_bricks);
                            last_awake = s.active_bricks;
                            awake += u64::from(s.active_bricks);
                            changed += u64::from(s.changed_blocks);
                        }
                    }
                }
                times.sort_unstable();
                let q = |f: f64| times.get(((times.len() - 1) as f64 * f) as usize).copied().unwrap_or(0);
                let digest = engine_sim::RegionDigest::of(&store).total();
                let mut again = engine_sim::BrickStore::new(d.capacity());
                d.build(&mut again).map_err(|_| "brick pool full".to_owned())?;
                engine_sim::run_log(&mut again, rules, 0xda4b, &log, 0..warmup + steps)
                    .map_err(|_| "brick pool full".to_owned())?;
                let repeat_same = engine_sim::RegionDigest::of(&again).total() == digest;
                Ok(json!({"repeat_same":repeat_same,"steps":steps,"warmup":warmup,"p50_us":q(0.5),"p95_us":q(0.95),"p99_us":q(0.99),"p90_us":q(0.9),"p75_us":q(0.75),"p25_us":q(0.25),"iqr_us":q(0.75).saturating_sub(q(0.25)),"p10_us":q(0.1),"samples":times.len(),"min_us":q(0.0),"max_us":q(1.0),
                    "total_us":times.iter().sum::<u64>(),"mean_us":times.iter().sum::<u64>() / (times.len().max(1) as u64),
                    "awake_bricks":awake,"peak_awake_bricks":peak_awake,"last_awake_bricks":last_awake,"blocks":blocks_total,"skipped_blocks":skipped_total,"first_quiet_step":settled_step,"changed_blocks":changed,"bricks":store.bricks_in_use(),
                    "digest":format!("{digest:016x}")}))
            }
            Request::KernelSkipProbe { material, steps, seed } => {
                let rules = &*engine_content::SIM_RULES;
                let (steps, seed) = (steps.unwrap_or(4).min(64), seed.unwrap_or(1));
                let cell = engine_sim::Cell::filled(material.unwrap_or(1));
                let log = [engine_sim::Action { tick: 0, lo: glam::IVec3::ZERO, hi: glam::IVec3::splat(15), cell }];
                let run = || -> Result<Vec<engine_sim::StepStats>, String> {
                    let mut store = engine_sim::BrickStore::new(64);
                    engine_sim::run_log(&mut store, rules, seed, &log, 0..steps).map_err(|_| "brick pool full".to_owned())
                };
                let a = run()?;
                let b = run()?;
                let (mut blocks, mut skipped, mut changed) = (0u64, 0u64, 0u64);
                let (mut stalled, mut peak_active) = (0u64, 0u32);
                for s in &a {
                    stalled += u64::from(s.stalled_blocks);
                    peak_active = peak_active.max(s.active_bricks);
                    blocks += u64::from(s.blocks);
                    skipped += u64::from(s.skipped_blocks);
                    changed += u64::from(s.changed_blocks);
                }
                Ok(json!({"blocks":blocks,"skipped_blocks":skipped,"changed_blocks":changed,
                    "stalled_blocks":stalled,"peak_active_bricks":peak_active,"steps":steps,"seed":seed,
                    "per_step_skipped":a.iter().map(|s| s.skipped_blocks).collect::<Vec<_>>(),
                    "per_step_blocks":a.iter().map(|s| s.blocks).collect::<Vec<_>>(),
                    "per_step_changed":a.iter().map(|s| s.changed_blocks).collect::<Vec<_>>(),
                    "per_step_active_bricks":a.iter().map(|s| s.active_bricks).collect::<Vec<_>>(),
                    "per_step_stalled":a.iter().map(|s| s.stalled_blocks).collect::<Vec<_>>(),
                    "first_skip_step":a.iter().position(|s| s.skipped_blocks > 0).map_or(-1, |i| i as i64),
                    "steps_with_skip":a.iter().filter(|s| s.skipped_blocks > 0).count(),
                    "last_active_bricks":a.last().map_or(0, |s| s.active_bricks),
                    "skip_fraction_pct":if blocks == 0 { 0 } else { skipped * 100 / blocks },"repeat_equal":a == b}))
            }
            Request::BrickObserve { ground_y } => {
                let gy = ground_y.unwrap_or(12).clamp(0, 32);
                let mut store = engine_sim::BrickStore::new(64);
                let mut filled = 0u32;
                let mut refused = 0u32;
                for x in 0..32 { for y in 0..gy { for z in 0..32 {
                    match store.set(glam::IVec3::ZERO, glam::IVec3::new(x, y, z), engine_sim::Cell::filled(1)) {
                        Ok(()) => filled += 1,
                        Err(_) => refused += 1,
                    }
                } } }
                let below = store.get(glam::IVec3::ZERO, glam::IVec3::new(0, (gy - 1).max(0), 0)) != engine_sim::Cell::EMPTY;
                let above = store.get(glam::IVec3::ZERO, glam::IVec3::new(0, gy.min(31), 0)) != engine_sim::Cell::EMPTY;
                let dirty_bricks = store.take_all_dirty().len();
                Ok(json!({"dirty_bricks":dirty_bricks,"ground_y":gy,"capacity":store.capacity(),"bricks_in_use":store.bricks_in_use(),
                    "free_bricks":store.free_bricks(),"chunk_count":store.chunk_count(),
                    "filled_cells":filled,"refused":refused,"sample_below":below,"sample_above":above}))
            }
            Request::BrickPoolStats { capacity } => {
                let cap = capacity.unwrap_or(4).clamp(1, 64);
                let mut store = engine_sim::BrickStore::new(cap);
                let (free_before, in_use_before) = (store.free_bricks(), store.bricks_in_use());
                let cell = engine_sim::Cell::filled(1);
                let (mut accepted, mut full) = (0u32, false);
                for i in 0..=cap as i32 {
                    match store.set(glam::IVec3::new(i, 0, 0), glam::IVec3::ZERO, cell) {
                        Ok(()) => accepted += 1,
                        Err(_) => full = true,
                    }
                }
                let (in_use_after, free_after, chunk_count) = (store.bricks_in_use(), store.free_bricks(), store.chunk_count());
                // Reclaim: empty one brick (still dirty, so not reclaimable), then put it to sleep and retry.
                let empty_ok = store.set(glam::IVec3::ZERO, glam::IVec3::ZERO, engine_sim::Cell::EMPTY).is_ok();
                let awake_blocked = store.set(glam::IVec3::new(cap as i32 + 1, 0, 0), glam::IVec3::ZERO, cell).is_err();
                let dirty_taken = store.take_all_dirty().len();
                let reclaim_ok = store.set(glam::IVec3::new(cap as i32 + 1, 0, 0), glam::IVec3::ZERO, cell).is_ok();
                let full_again = store.set(glam::IVec3::new(cap as i32 + 2, 0, 0), glam::IVec3::ZERO, cell).is_err();
                Ok(json!({"full_again_after_reclaim":full_again,"capacity":store.capacity(),"free_before":free_before,"in_use_before":in_use_before,
                    "accepted":accepted,"pool_full_seen":full,"in_use_after":in_use_after,
                    "in_use_pct_after":in_use_after * 100 / (store.capacity() as usize).max(1),
                    "free_pct_after":free_after * 100 / (store.capacity() as usize).max(1),
                    "free_after":free_after,"chunk_count":chunk_count,"chunk_count_end":store.chunk_count(),
                    "free_pct_end":store.free_bricks() * 100 / (store.capacity() as usize).max(1),
                    "in_use_pct_end":store.bricks_in_use() * 100 / (store.capacity() as usize).max(1),
                    "capacity_end":store.capacity(),
                    "empty_write_ok":empty_ok,"dirty_blocks_reclaim":awake_blocked,"dirty_taken":dirty_taken,
                    "reclaim_after_sleep_ok":reclaim_ok,"in_use_end":store.bricks_in_use(),"free_end":store.free_bricks(),
                    "conserved":store.bricks_in_use() + store.free_bricks() == store.capacity() as usize}))
            }
            Request::WindScaleProbe { speed } => {
                let table = engine_content::wind_scale::wind_scale();
                let s = speed.filter(|v| v.is_finite()).unwrap_or(10.0);
                let r = table.row(s);
                Ok(json!({"speed":s,"bed":r.bed,"force":r.force,"rows":table.rows.len()}))
            }
            Request::KernelPoolState {} => {
                let (pool_on, threads) = engine_sim::kernel_pool::state();
                let (ordered, panic_isolated) = engine_sim::kernel_pool::selftest();
                Ok(json!({"pool_on":pool_on,"threads":threads,"selftest_ordered":ordered,"selftest_panic_isolated":panic_isolated}))
            }
            Request::LowSpecProbe { threads, mesh_workers } => {
                let t = threads.unwrap_or(8).clamp(1, 256);
                let mesh = mesh_workers.unwrap_or(2).min(t);
                let budget = crate::low_spec::background_budget(t);
                let cap = budget.saturating_sub(mesh).max(1);
                Ok(json!({"active":crate::low_spec::active(),"weak":crate::low_spec::weak(),
                    "threads":t,"background_budget":budget,"reserved_threads":t.saturating_sub(budget),
                    "mesh_workers":mesh,"terrain_workers_cap":cap,"planet_cover_side":crate::render::planet_cover_side(),
                    "integrated_gpu":crate::render::integrated_gpu(),"weak_reason":crate::low_spec::weak_reason(),
                    "cloud_scale_1080p":crate::render::effective_cloud_render_scale(1920, 1080),
                    "cloud_scale_720p":crate::render::effective_cloud_render_scale(1280, 720),
                    "cloud_scale_4k":crate::render::effective_cloud_render_scale(3840, 2160),
                    "wind_shadow_interval":crate::render::shadow::wind_shadow_interval(),
                    "shadow_trace_layers":crate::render::shadow::last_trace_bits().0,
                    "shadow_trace_causes":crate::render::shadow::last_trace_bits().1,
                    "shadow_drawn_frames":crate::render::shadow::drawn_totals().0,
                    "shadow_drawn_layers":crate::render::shadow::drawn_totals().1,
                    "near_shadows":crate::low_spec::near_shadows(),
                    "near_shadow_range_m":crate::low_spec::NEAR_SHADOW_RANGE_M,
                    "near_shadow_map_size":crate::low_spec::NEAR_SHADOW_MAP_SIZE,
                    "shadows_enabled":crate::render::shadow::enabled(),
                    "shadow_range_m":crate::render::shadow::near_range_m(),
                    "shadow_map_size":crate::render::shadow::shadow_map_size(),
                    "reserves_threads":budget < t,"terrain_cap_fits_budget":cap + mesh <= budget.max(mesh + 1)}))
            }
            Request::LowSpecPresetProbe { near_ground_detail_m, weak_sim_quota, apply_quota, apply_ground_detail, restore } => {
                let quotas_before = (crate::simulation::water_cell_quota(),
                    crate::simulation::granular_cell_quota(), crate::simulation::thermal_cell_quota());
                let sim_quota_before = crate::low_spec::weak_sim_quota();
                let rigid_before = crate::low_spec::rigid_quotas();
                let ground_level_before = crate::mesh::ground_detail();
                if let Some(on) = apply_quota {
                    crate::low_spec::apply_sim_quota(on);
                }
                let live_near = u32::from(crate::mesh::near_ground_detail_m());
                let near = near_ground_detail_m.unwrap_or(live_near).min(4096);
                let ground_detail_before = format!("{:?}", crate::mesh::ground_detail());
                // Opt-in: install the minimum preset's ground detail for `near` (no remesh; headless has no chunks).
                if apply_ground_detail == Some(true) {
                    crate::low_spec::apply_preset_ground_detail(near);
                }
                let quota = weak_sim_quota.unwrap_or_else(crate::low_spec::weak_sim_quota);
                let preview = crate::preferences::Preferences { near_ground_detail_m: near, weak_sim_quota: quota, ..Default::default() };
                let line: String = crate::low_spec::preset_line("minimum", "probe", crate::low_spec::preset_auto(), false, &preview)
                    .chars().take(400).collect();
                let applied = crate::low_spec::preset_preferences(&preview);
                let weak_json = |integrated: bool| {
                    let w = crate::low_spec::weak_profile_preview(&preview, integrated);
                    json!({"view":w.view,"lod":w.lod,"render_scale":w.render_scale,"clouds":w.clouds,
                        "indirect_lighting":w.indirect_lighting,"ground_detail":format!("{:?}", w.ground_detail),
                        "weak_sim_quota":w.weak_sim_quota})
                };
                let cores = std::thread::available_parallelism().map_or(0, |n| n.get());
                let gpu_integrated = crate::render::integrated_gpu();
                let (suggested, suggested_reason) = crate::low_spec::suggested(cores, gpu_integrated);
                let (cap_w, cap_g, cap_t) = crate::low_spec::WEAK_SIM_CAPS;
                let (live_w, live_g, live_t) = (crate::simulation::water_cell_quota(),
                    crate::simulation::granular_cell_quota(), crate::simulation::thermal_cell_quota());
                let (cap_rc, cap_rf) = crate::low_spec::WEAK_RIGID_CAPS;
                let (live_rc, live_rf) = crate::low_spec::rigid_quotas();
                let live_ground_detail = format!("{:?}", crate::mesh::ground_detail());
                let live_sim_quota = crate::low_spec::weak_sim_quota();
                // Opt-in: undo this call's applies after reading, so later scenario steps see the old state.
                let restored = restore == Some(true);
                if restored {
                    crate::low_spec::restore_sim_quota(sim_quota_before, quotas_before);
                    crate::low_spec::restore_rigid_quota(rigid_before);
                    crate::mesh::set_ground_detail(ground_level_before, false);
                }
                let restored_ok = restored && crate::low_spec::weak_sim_quota() == sim_quota_before
                    && crate::mesh::ground_detail() == ground_level_before
                    && crate::simulation::water_cell_quota() == quotas_before.0
                    && crate::simulation::granular_cell_quota() == quotas_before.1
                    && crate::simulation::thermal_cell_quota() == quotas_before.2
                    && crate::low_spec::rigid_quotas() == rigid_before;
                Ok(json!({"active":crate::low_spec::active(),"weak":crate::low_spec::weak(),
                    "restore":restore,"restored":restored_ok,
                    "weak_caps":{"water":cap_w,"granular":cap_g,"thermal":cap_t,
                        "rigid":{"contacts":cap_rc,"fractures":cap_rf}},
                    "live_quotas":{"water":live_w,"granular":live_g,"thermal":live_t,
                        "rigid":{"contacts":live_rc,"fractures":live_rf,
                            "contacts_last_tick":crate::simulation::rigid::contact::rigid_contacts_last_tick(),
                            "contacts_deferred":crate::simulation::rigid::contact::rigid_contacts_deferred(),
                            "contacts_carried":crate::simulation::rigid::contact::rigid_contacts_carried(),
                            "fractures_last_tick":crate::simulation::rigid::fracture::rigid_fractures_last_tick(),
                            "fractures_deferred":crate::simulation::rigid::fracture::rigid_fractures_deferred(),
                            "fractures_carried":crate::simulation::rigid::fracture::rigid_fractures_carried()}},
                    "apply_quota":apply_quota,"apply_ground_detail":apply_ground_detail,
                    "ground_detail_before":ground_detail_before,
                    "quotas_before":{"water":quotas_before.0,"granular":quotas_before.1,"thermal":quotas_before.2,
                        "rigid":{"contacts":rigid_before.0,"fractures":rigid_before.1}},
                    "caps_in_force":live_sim_quota && live_w == cap_w && live_g == cap_g && live_t == cap_t,
                    "rigid_caps_in_force":live_sim_quota && live_rc == cap_rc && live_rf == cap_rf,
                    "preset_auto":crate::low_spec::preset_auto(),"preset_applied":crate::low_spec::preset_applied(),
                    "live_weak_sim_quota":live_sim_quota,
                    "live_ground_detail":live_ground_detail,
                    "live_near_ground_detail_m":live_near,
                    "preview_near_ground_detail_m":near,
                    "preview_ground_detail":format!("{:?}", crate::low_spec::preset_ground_detail(near)),
                    "preview_weak_sim_quota":quota,"preview_preset_line":line,
                    "weak_first_run":{"integrated":weak_json(true),"discrete":weak_json(false)},
                    "suggested":suggested,"suggested_reason":suggested_reason,"integrated_gpu":gpu_integrated,
                    "env_preset_set":crate::low_spec::env_preset_set(),
                    "suggested_would_apply":crate::low_spec::suggested_would_apply(suggested),
                    "near_shadows":crate::low_spec::near_shadows(),
                    "lean":{"resolved":crate::low_spec::lean_resolved().is_some(),"low":crate::low_spec::lean_low(),
                        "early":crate::low_spec::lean_early(),"stale":crate::low_spec::lean_stale(),
                        "paths":crate::low_spec::lean_resolved().map(|l| json!({"terrain_prepass":l.terrain_prepass,
                            "cloud_lean_march":l.cloud_lean_march,"terrain_lean":l.terrain_lean,
                            "horizon_merge":l.horizon_merge,"cave_water_fast":l.cave_water_fast}))},
                    "applied":{"view":applied.view,"lod":applied.lod,"render_scale":applied.render_scale,
                        "clouds":applied.clouds,"fxaa":applied.fxaa,"indirect_lighting":applied.indirect_lighting,
                        "ground_detail":format!("{:?}", applied.ground_detail),
                        "near_ground_detail_m":applied.near_ground_detail_m,"weak_sim_quota":applied.weak_sim_quota,
                        "vsync":applied.vsync,"atmosphere":applied.atmosphere,"levels":applied.levels,
                        "horizon_m":applied.horizon_m,"cloud_scale":applied.cloud_scale,
                        "width":applied.width,"height":applied.height}}))
            }
            Request::MultiplayerProbe {} => {
                let limits: serde_json::Map<String, Value> = crate::multiplayer::host_limits().iter()
                    .map(|&(k, v)| (k.to_string(), json!(v))).collect();
                let lim = |k: &str| limits.get(k).and_then(Value::as_u64).unwrap_or(0) as usize;
                let (ec, bb) = (lim("max_join_edited_chunks"), lim("max_join_baseline_bytes"));
                let (mb_cap, mb_rate) = crate::multiplayer::move_bucket_probe();
                let (lp_cycle, lp_interact) = crate::multiplayer::latch_press_probe();
                Ok(json!({"latch_presses":crate::multiplayer::latch_presses(),"latched_cycle":lp_cycle,"latched_interact":lp_interact,"limits":limits,"move_bucket_capacity_m":mb_cap,"move_refill_m_per_s":mb_rate,
                    "move_full_refill_s":if mb_rate > 0.0 { mb_cap / mb_rate } else { 0.0 },
                    "join_empty":crate::multiplayer::join_refusal_text(0, 0),
                    "join_at_limit":crate::multiplayer::join_refusal_text(ec, bb),
                    "join_chunks_over":crate::multiplayer::join_refusal_text(ec + 1, 0),
                    "join_bytes_over":crate::multiplayer::join_refusal_text(0, bb + 1)}))
            }
            Request::ZoneProbe { from, to, step } => {
                use engine_net::zone as z;
                let (on, grid) = z::parse_zones(include_str!("../../../../assets/zones.ron")).ok_or("zones.ron unparsable")?;
                let (f, t) = (from.unwrap_or([0, 0]), to.unwrap_or([0, 0]));
                let id = |o: Option<z::ZoneId>| o.map(|i| i.0 as i64).unwrap_or(-1);
                let cross = grid.crossing((f[0], f[1]), (t[0], t[1]));
                let key = [7u8; 32];
                let now = step.unwrap_or(0);
                let (mut ho, mut r1, mut r2, mut r3) = ("off", "n/a".to_string(), "n/a".to_string(), "n/a".to_string());
                if z::zones_enabled() {
                    match z::hand_off(&key, &grid, 1, (f[0], f[1]), (t[0], t[1]), now, vec![1, 2, 3]) {
                        None => ho = "none",
                        Some(Err(e)) => { ho = "error"; r1 = format!("{e:?}"); }
                        Some(Ok(tk)) => {
                            ho = "sealed";
                            let mut red = z::Redeemed::default();
                            r1 = format!("{:?}", red.redeem(&key, &tk, tk.to_zone, now));
                            r2 = format!("{:?}", red.redeem(&key, &tk, tk.to_zone, now));
                            r3 = format!("{:?}", z::verify(&key, &tk, z::ZoneId(tk.to_zone.0.wrapping_add(1)), now));
                        }
                    }
                }
                Ok(json!({"enabled":on,"switch":z::zones_enabled(),"cell":grid.cell,"cols":grid.cols,"rows":grid.rows,
                    "parent":id(grid.parent),"from_owner":id(grid.owner_of(f[0], f[1])),"to_owner":id(grid.owner_of(t[0], t[1])),
                    "crossing":cross.is_some(),"cross_from":id(cross.map(|c| c.0)),"cross_to":id(cross.map(|c| c.1)),
                    "hand_off":ho,"redeem_first":r1,"redeem_replay":r2,"redeem_wrong_zone":r3}))
            }
            Request::NavigationProbe { ticks } => {
                let n = ticks.unwrap_or(600).min(6000);
                crate::gameplay_trace::reset_totals();
                for _ in 0..n {
                    world::adventure::tick(w, player, crate::simulation::STEP_SECONDS, false, false, false);
                }
                let hostile = w.adventure.enemies.iter().filter(|e| e.hostile()).count();
                let passive = w.adventure.enemies.iter().filter(|e| world::adventure::wildlife::passive(e.kind)).count();
                let totals = crate::gameplay_trace::totals();
                let get = |k: &str| totals.iter().find(|(s, _)| s == k).map(|t| t.1).unwrap_or(0.0);
                let (g, wl) = (get("nav.gravity"), get("nav.wildlife"));
                let per = |v: f64| if n == 0 { 0.0 } else { v / n as f64 };
                let trace = if std::env::var_os("VOXEL_GAMEPLAY_TRACE").is_some() { "on" } else { "off" };
                Ok(json!({"trace":trace,"ticks":n,"hostile":hostile,"passive":passive,"nav_gravity_ms":g,"nav_wildlife_ms":wl,
                    "per_tick_ms":{"nav_gravity":per(g),"nav_wildlife":per(wl),"total":per(g + wl)},
                    "timings_recorded":trace == "on","mobs":hostile + passive,
                    "per_mob_tick_ms":if hostile + passive == 0 { 0.0 } else { per(g + wl) / (hostile + passive) as f64 },
                    "stages":totals.iter().filter(|(s, _)| s.starts_with("nav.")).take(16).map(|(s, ms)| json!({"stage":s,"ms":ms,"per_tick_ms":per(*ms)})).collect::<Vec<_>>()}))
            }
            Request::WildlifeProbe { kind, zone, clear, point } => {
                if clear == Some(true) { w.adventure.wildlife.suppression.clear(); }
                if let Some((c, r)) = zone {
                    if w.adventure.wildlife.suppression.len() >= 16 { return Err("at most 16 zones; send clear:true".into()); }
                    w.adventure.wildlife.suppression.push((c, r.min(64)));
                }
                let k = kind.unwrap_or(16);
                let (hear, sight, alert) = world::adventure::wildlife::senses(w, k);
                let st = &w.adventure.wildlife;
                let p = point.map(glam::Vec3::from_array);
                let sup = |e: &world::adventure::Enemy| st.suppressed(e.pos);
                let passive: Vec<_> = w.adventure.enemies.iter().filter(|e| world::adventure::wildlife::passive(e.kind)).collect();
                Ok(json!({"systems":{"wildlife":w.rules.systems.enabled("wildlife"),"automation":w.rules.systems.enabled("automation")},
                    "zones":st.suppression.iter().map(|&(c, r)| json!([c[0], c[1], c[2], r])).collect::<Vec<_>>(),
                    "point_suppressed":p.map(|p| st.suppressed(p)).unwrap_or(false),
                    "passive_loaded":passive.len(),"passive_suppressed":passive.iter().filter(|e| sup(e)).count(),
                    "regrowing":st.regrow_len(),"regrowth_enabled":w.rules.systems.enabled("wildlife_regrowth"),
                    "kind":k,"hearing_m":hear,"sight_m":sight,"alert_m":alert}))
            }
            Request::BodyProbe { kind, origin, cells, drive, ticks, fire, missile, assemble } => {
                use world::body as bd;
                let mut spawned = Value::Null;
                let assembled = assemble.map(|seed| {
                    let mut bodies = std::mem::take(&mut w.bodies);
                    let made = bodies.assemble("contraption", seed, |p| w.solid(glam::IVec3::from_array(p)));
                    w.bodies = bodies;
                    match made { Ok((id, n)) => json!({"ok":true,"id":id,"cells":n}), Err(e) => json!({"ok":false,"error":e}) }
                }).unwrap_or(Value::Null);
                if let Some(k) = kind.as_deref() {
                    let cells: Vec<[i32; 3]> = if cells.is_empty() { vec![[0, 0, 0]] } else { cells.into_iter().take(64).collect() };
                    let id = w.bodies.spawn(k, origin, cells, Vec::new());
                    if let (Some(id), Some(blocks)) = (id, drive) { w.bodies.drive_by(id, blocks); }
                    spawned = json!(id);
                }
                for _ in 0..ticks.min(2000) { w.bodies.step(true, |_| false); }
                let list: Vec<Value> = w.bodies.bodies.iter().take(8).map(|b| json!({
                    "id":b.id,"kind":b.kind,"origin":b.origin,"cells":b.cells.len(),"pos":b.state.pos,"speed":b.state.speed,
                    "travelled":b.state.travelled,"blocked":b.blocked,"goal":format!("{:?}", b.goal)})).collect();
                let configs: Vec<Value> = bd::configs().iter().take(16).map(|c| json!({
                    "kind":c.kind,"max_speed":c.max_speed,"max_cells":c.max_cells,"cargo_slots":c.cargo_slots,
                    "capabilities":c.capabilities.iter().map(|x| format!("{x:?}")).collect::<Vec<_>>()})).collect();
                let fire = fire.map(|[f, o, want]| {
                    let (mut f, mut o) = (f, o);
                    let k = kind.as_deref().unwrap_or("dragon");
                    let made = bd::fire_breath(k, &mut f, &mut o, want);
                    json!({"flame":made,"fuel_left":f,"oxygen_left":o})
                }).unwrap_or(Value::Null);
                let missile = missile.map(|[fuel, guided, hull, target, n]| {
                    let Some(cfg) = bd::config_for("missile") else { return json!({"error":"no missile row"}) };
                    let mut m = bd::MissileState::launch(fuel, guided != 0, hull);
                    let mut fault = bd::MissileFault::None;
                    for _ in 0..n.clamp(0, 5000) { fault = m.step(&cfg, target); }
                    json!({"fault":format!("{fault:?}"),"pos":m.body.pos,"speed":m.body.speed,"fuel":m.fuel,"hull":m.hull})
                }).unwrap_or(Value::Null);
                Ok(json!({"spawned":spawned,"count":w.bodies.bodies.len(),"bodies":list,"configs":configs,"fire":fire,"missile":missile,"assembled":assembled}))
            }
            Request::BinNetwork { position, resource, count, take, give } => {
                use world::factory::bin_network as bn;
                let at = glam::IVec3::from_array(position);
                let given = match (give, resource) {
                    (g, Some(r)) if g > 0 => {
                        let item = world::inventory::Item::Resource(r);
                        match w.factory.nodes.get_mut(&at).filter(|n| world::factory::bin::is_bin(n)) {
                            Some(n) => {
                                let put = world::factory::bin::room(n, item).min(g);
                                world::factory::bin::insert(n, item, put);
                                json!(put)
                            }
                            None => Value::Null,
                        }
                    }
                    _ => Value::Null,
                };
                let lines: Vec<String> = bn::access_report(w, at).into_iter().take(24).collect();
                let totals = bn::totals(w, at);
                let stored_total: u64 = totals.iter().map(|s| u64::from(s.count)).sum();
                let plan = resource.map(|r| match bn::plan_withdraw(w, at, world::inventory::Item::Resource(r), count) {
                    Ok(p) => json!({"ok":true,"bins":p.len(),"taken":p.iter().map(|(_, n)| u64::from(*n)).sum::<u64>()}),
                    Err(short) => json!({"ok":false,"short":short}),
                }).unwrap_or(Value::Null);
                let taken = match (take, resource) {
                    (true, Some(r)) => json!(bn::take(w, at, world::inventory::Item::Resource(r), count)),
                    _ => Value::Null,
                };
                let bin = w.factory.nodes.get(&at).filter(|n| world::factory::bin::is_bin(n)).map(|n| json!({
                    "count":n.bin_stock.as_ref().map_or(0, |s| s.count),
                    "capacity":world::factory::bin::capacity(n.upgrade),
                    "upgrade":n.upgrade,
                    "ejecting":world::factory::bin::ejecting(n),
                    "item":n.bin_stock.as_ref().map(|s| format!("{:?}", s.item)),
                    "free":world::factory::bin::capacity(n.upgrade).saturating_sub(n.bin_stock.as_ref().map_or(0, |s| s.count))}));
                let totals_list: Vec<Value> = totals.iter().take(8).map(|s| json!({"item":format!("{:?}", s.item),"count":s.count})).collect();
                Ok(json!({"position":position,"totals":totals_list,"bin":bin.unwrap_or(Value::Null),"lines":lines,"members":bn::members(w, at).len(),
                    "stacks":totals.len(),"stored_total":stored_total,"withdraw_plan":plan,"taken":taken,"given":given}))
            }
            Request::ProductionProbe { name, give, start } => {
                use world::factory::chips::production as cp;
                let p = std::sync::Arc::make_mut(&mut w.factory.chips.production);
                for s in cp::Supply::ALL.iter() {
                    if let Some(n) = give.get(s.name()) {
                        let slot = &mut p.stock[*s as usize];
                        *slot = slot.saturating_add((*n).min(100_000));
                    }
                }
                let started = start.map(|(op, at)| {
                    let q = op.to_lowercase();
                    match cp::OPERATIONS.iter().position(|o| o.name.to_lowercase() == q) {
                        Some(i) => std::sync::Arc::make_mut(&mut w.factory.chips.production)
                            .start_unpaid((at[0], at[1], at[2]), i as u8).map(|()| i).map_err(|e| e.to_string()),
                        None => Err("unknown operation".to_string()),
                    }
                });
                let started = match started { Some(Ok(i)) => json!({"ok":true,"index":i}), Some(Err(e)) => json!({"ok":false,"error":e}), None => Value::Null };
                let p = &w.factory.chips.production;
                let needle = name.to_lowercase();
                let pairs = |s: &[(cp::Supply, u32)]| -> Vec<Value> { s.iter().map(|(k, n)| json!([k.name(), n])).collect() };
                let operations: Vec<Value> = cp::OPERATIONS.iter().enumerate()
                    .filter(|(_, o)| needle.is_empty() || o.name.to_lowercase().contains(&needle)).take(64)
                    .map(|(i, o)| json!({"index":i,"name":o.name,"raw_kinds":o.raw.len(),"inputs":pairs(o.inputs),"outputs":pairs(o.outputs),
                        "seconds":o.seconds,"power":o.power,"research":p.research.get(&(i as u8)).copied().unwrap_or(0)})).collect();
                let stock: serde_json::Map<String, Value> = cp::Supply::ALL.iter().map(|s| (s.name().to_string(), json!(p.stock[*s as usize]))).collect();
                Ok(json!({"total":cp::OPERATIONS.len(),"matched":operations.len(),"operations":operations,"stock":stock,"started":started,
                    "job_list":p.jobs.iter().take(16).map(|j| json!({"site":[j.site.0,j.site.1,j.site.2],"recipe":j.recipe,
                        "name":cp::OPERATIONS.get(j.recipe as usize).map(|o| o.name).unwrap_or(""),"remaining":j.remaining})).collect::<Vec<_>>(),
                    "jobs":p.jobs.len(),"orders":p.orders.len(),"lots":p.lots.len(),"voided":p.voided,"voided_energy":p.voided_energy}))
            }
            Request::IndustryProbe { kelvin, seed, draw, deposit } => {
                use world::factory::industry as fi;
                let at = |a: &[i64]| glam::IVec3::new(a[0].clamp(-1 << 30, 1 << 30) as i32, a[1].clamp(-1 << 30, 1 << 30) as i32, a[2].clamp(-1 << 30, 1 << 30) as i32);
                let mut seeded = Value::Null;
                if let Some(s) = seed {
                    seeded = json!(match w.factory.nodes.get_mut(&at(&s)) {
                        Some(n) if fi::chemical_tank(n) => { n.chemical = (s[3].clamp(0, u32::MAX as i64) as u32).min(fi::chemical_capacity(n)); n.chemical }
                        _ => return Err("seed: no chemical tank at position".into()),
                    });
                }
                let drawn = draw.map(|[m, a]| fi::storage_draw_chemical(&mut w.factory, m, a));
                let mut deposited = Value::Null;
                if let Some(d) = deposit {
                    let owner = d[0].max(0) as u64;
                    let amount = d[4].clamp(0, u32::MAX as i64) as u32;
                    let mut soul = std::mem::take(&mut w.industry.soul);
                    deposited = json!(w.factory.nodes.get_mut(&at(&d[1..])).map(|n| soul.deposit(owner, n, amount)));
                    w.industry.soul = soul;
                }
                let idx = fi::storage_index(&w.factory);
                let tanks: Vec<Value> = w.factory.nodes.iter().filter(|(_, n)| n.kind == world::factory::Kind::GasTank).take(32)
                    .map(|(p, n)| json!({"pos":[p.x,p.y,p.z],"mode":n.mode,"chemical":n.chemical,"gas":n.exhaust.iter().sum::<u32>(),
                        "threshold":fi::pressure_threshold(n)})).collect();
                Ok(json!({"seeded":seeded,"drawn":drawn,"deposited":deposited,
                    "soul":{"capacity":w.industry.soul.capacity,"stock":w.industry.soul.stock.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>()},
                    "storage":{"items":idx.items,"fluid_units":idx.fluid_units,"chemical_free":idx.chemical_free,
                        "chemicals":idx.chemicals.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>()},
                    "plasma_release_cells":fi::plasma_release_cells(kelvin),"heat_mw":w.industry.heat_mw,"tanks":tanks}))
            }
            Request::Residents { post, release, view, select } => {
                let mut result = None;
                if let Some(id) = release { result = Some(world::travel::release_guard(w, id).then_some("released").ok_or("not a guard")); }
                if let Some((id, at)) = post { result = Some(world::travel::post_guard(w, id, glam::Vec3::from_array(at)).map(|()| "posted")); }
                if let Some(open) = view {
                    *COMMAND_VIEW.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some((open, select));
                }
                let residents: Vec<Value> = world::adventure::wildlife::vehicle::resident_feet(w).into_iter().map(|(id, feet)| json!({
                    "id": id, "name": world::travel::trades::name(id), "feet_m": feet.to_array(),
                    "status": crate::egui_ui::command_view::status(w, id),
                    "post_m": w.travel.guard_posts.get(&id).map(|p| p.to_array()),
                })).collect();
                Ok(json!({"result": result.map(|r| r.map_err(str::to_owned)), "player_feet_m": (player.pos * w.voxel_scale.meters()).to_array(),
                    "guards": w.travel.guard_posts.len(), "max_guards": world::travel::MAX_GUARDS, "residents": residents,
                    "scope": "Live roster; post/release use the same orders as the trade page and command view"}))
            }
            Request::HabitatState { receiver, ticks } => {
                let feet = player.pos * w.voxel_scale.meters();
                if let Some(id) = receiver {
                    let at = w.habitats.sources.iter().find(|s| s.id == id).and_then(|s| s.pos);
                    if let Some(at) = at { world::habitats::action(w, at, world::habitats::Action::Receiver(id)); }
                }
                let n = ticks.min(600);
                for _ in 0..n { world::habitats::tick(w, feet, 0.05); }
                let sources: Vec<Value> = w.habitats.sources.iter().take(8).map(|s| json!({
                    "id": s.id, "family": s.family.name(), "pos_m": s.pos.map(|p| p.to_array()),
                    "resident": s.resident.is_some(), "receiver": s.receiver, "automatic": s.automatic,
                    "reserve": s.reserve, "mana": s.mana, "charge": s.charge, "feed": s.feed,
                    "development": s.development, "products": s.products, "births": s.births,
                    "deaths": s.deaths, "blocker": s.blocker, "emitter": s.emitter, "emit_ticks": s.emit_ticks,
                    "harvested": s.harvested, "xp": s.xp, "feed_used": s.feed_used, "mana_made": s.mana_made,
                    "mana_used": s.mana_used, "xp_made": s.xp_made, "parent": s.parent, "product_clock": s.product_clock,
                })).collect();
                Ok(json!({"marine_release_allowed": world::habitats::marine_spawns_released(), "ticked": n,
                    "source_count": w.habitats.sources.len(), "truncated": w.habitats.sources.len() > 8,
                    "resident_count": w.habitats.sources.iter().filter(|s| s.resident.is_some()).count(),
                    "reserve_count": w.habitats.sources.iter().filter(|s| s.reserve).count(),
                    "emitter_count": w.habitats.sources.iter().filter(|s| s.emitter).count(),
                    "automatic_count": w.habitats.sources.iter().filter(|s| s.automatic).count(),
                    "birth_total": w.habitats.sources.iter().map(|s| s.births as u64).sum::<u64>(),
                    "death_total": w.habitats.sources.iter().map(|s| s.deaths as u64).sum::<u64>(),
                    "mana_total": w.habitats.sources.iter().map(|s| s.mana as u64).sum::<u64>(),
                    "harvested_total": w.habitats.sources.iter().map(|s| s.harvested as u64).sum::<u64>(),
                    "xp_made_total": w.habitats.sources.iter().map(|s| s.xp_made as u64).sum::<u64>(),
                    "receiver_count": w.habitats.sources.iter().filter(|s| s.receiver).count(), "xp": w.habitats.xp, "lantern": w.habitats.lantern,
                    "sources": sources}))
            }
            Request::GateProbe { generator } => {
                let g = if generator == 0 { w.generator_version } else { generator };
                Ok(json!({"generator":g,"world_generator":w.generator_version,
                    "weighted_deposits":engine_voxel::uses_weighted_deposits(g),
                    "realm_landmarks":engine_voxel::is_realm_landmark_generator(g),
                    "realm_landscapes":g >= engine_voxel::REALM_LANDSCAPES_GENERATOR,
                    "realm_ecology":g >= engine_voxel::REALM_ECOLOGY_GENERATOR,
                    "realm_archipelago":g >= engine_voxel::REALM_ARCHIPELAGO_GENERATOR,
                    "hell_vertical":g >= engine_voxel::HELL_VERTICAL_GENERATOR,
                    "romantic_realms":g >= engine_voxel::ROMANTIC_REALMS_GENERATOR,
                    "astral_dungeons":g >= engine_voxel::PLANET_ASTRAL_DUNGEONS_GENERATOR,
                    "rooted_vegetation":g >= engine_voxel::ROOTED_VEGETATION_GENERATOR,
                    "riverside_trails":g >= engine_voxel::PLANET_RIVERSIDE_TRAILS_GENERATOR,
                    "lived_in_villages":g >= engine_voxel::LIVED_IN_VILLAGES_GENERATOR,
                    "watershed_walks":g >= engine_voxel::PLANET_WATERSHED_WALKS_GENERATOR,
                    "city_districts":g >= engine_voxel::CITY_DISTRICTS_GENERATOR,
                    "anchor_suburbs":g >= engine_voxel::ANCHOR_SUBURBS_GENERATOR,
                    "biome_variants":g >= engine_voxel::BIOME_VARIANTS_GENERATOR,
                    "biome_variant_flora":g >= engine_voxel::BIOME_VARIANT_FLORA_GENERATOR,
                    "metre_flora":g >= engine_voxel::METRE_FLORA_GENERATOR,
                    "watchtower":g >= engine_voxel::WATCHTOWER_GENERATOR,
                    "road_web":g >= engine_voxel::ROAD_WEB_GENERATOR,
                    "vine_curtains":g >= engine_voxel::VINE_CURTAIN_GENERATOR,
                    "short_history":g >= engine_voxel::SHORT_HISTORY_GENERATOR,
                    "player_scale_forms":g >= engine_voxel::PLAYER_SCALE_FORMS_GENERATOR,
                    "seated_rivers":g >= engine_voxel::SEATED_RIVERS_GENERATOR,
                    "soil_profiles":g >= engine_voxel::SOIL_PROFILES_GENERATOR,
                    "slender_conifers":g >= engine_voxel::SLENDER_CONIFERS_GENERATOR,
                    "weighted_deposits":g >= engine_voxel::WEIGHTED_DEPOSIT_GENERATOR,
                    "dungeon_purpose":g >= engine_worldgen::dungeon::v2::purpose::VERSION,
                    "dungeon_purpose_rows":engine_worldgen::dungeon::v2::purpose::row_count(),
                    "dungeon_purpose_kinds":engine_worldgen::dungeon::v2::purpose::row_kinds(),
                    "dungeon_purpose_shapes":engine_worldgen::dungeon::v2::purpose::row_shapes(),
                    "dungeon_purpose_texts":engine_worldgen::dungeon::v2::purpose::row_purposes(),
                    "dungeon_purpose_strip_widths":engine_worldgen::dungeon::v2::purpose::row_strip_widths(),
                    "dungeon_purpose_strip_heights":engine_worldgen::dungeon::v2::purpose::row_strip_heights(),
                    "dungeon_purpose_clear_clutter":engine_worldgen::dungeon::v2::purpose::row_clear_clutter(),
                    "dungeon_purpose_sizes":engine_worldgen::dungeon::v2::purpose::row_sizes(),
                    "gate":engine_voxel::WEIGHTED_DEPOSIT_GENERATOR}))
            }
            Request::ForgeReview { material } => forging_review::run(w, player, material.as_deref()),
            Request::Manyfold { use_weight } => {
                if w.world_type != world::WorldType::Manyfold { return Err("Open a Manyfold world".into()); }
                let used = use_weight && crate::manyfold::use_weight(w, player, true);
                let cfg = w.sample_config();
                let shutter = engine_worldgen::manyfold::shortcut_cells_cached(&cfg);
                let remaining = shutter.iter().filter(|&&(cell, _)| w.get(cell).is_solid()).count();
                Ok(json!({"generator":w.generator_version, "used":used,
                    "hint":crate::manyfold::hint(w, player), "weight":w.manyfold_weight,
                    "feet_m":(player.pos*w.voxel_scale.meters()).to_array(), "up":player.up_dir().to_array(),
                    "socket_m":engine_worldgen::manyfold::socket(&cfg).map(|v|v.to_array()),
                    "shutter_cells_remaining":remaining,
                    "folds":crate::manyfold::maze_portal::shown(w, player.pos*w.voxel_scale.meters()).portals,
                    "scope":"Live shared weight state and ordinary interaction; no synthetic delivery"}))
            }
            Request::Machine { position } => {
                let cell = match position {
                    Some(p) => glam::IVec3::from_array(p),
                    None => look_cell(w, player).ok_or("Machine: no block in reach; pass position")?,
                };
                let probe = world::factory::probe(w, cell).ok_or_else(|| format!("Machine: none at {:?}", cell.to_array()))?;
                Ok(machine::json_for(w, &probe))
            }
            Request::EntityTransportState { ticks, spawn, resource, count, position } => {
                let at = position.map_or(player.pos, glam::Vec3::from_array);
                for _ in 0..spawn.min(16) {
                    w.inventory.dropped.push(world::inventory::DroppedStack { pos: at, stack: world::inventory::ItemStack::new(world::inventory::Item::Resource(resource), count.clamp(1, 1000)) });
                }
                for _ in 0..ticks.min(1200) { world::entity_transport::tick(w, crate::simulation::STEP_SECONDS); }
                Ok(world::entity_transport::observe(w, 12))
            }
            Request::PickupDrops { spawn, resource, count, position } => {
                let at = position.map_or(player.pos, glam::Vec3::from_array);
                for _ in 0..spawn.min(64) {
                    w.inventory.dropped.push(world::inventory::DroppedStack { pos: at, stack: world::inventory::ItemStack::new(world::inventory::Item::Resource(resource), count.clamp(1, 1000)) });
                }
                let list: Vec<Value> = w.inventory.dropped.iter().take(24).map(|d| json!({"item":d.stack.item.name(),"count":d.stack.count,"pos":[d.pos.x,d.pos.y,d.pos.z]})).collect();
                Ok(json!({"count":w.inventory.dropped.len(),"total_items":w.inventory.dropped.iter().map(|d| d.stack.count as u64).sum::<u64>(),
                    "offhand_held":w.inventory.offhand.is_some(),"pickup_cooldown":w.inventory.pickup_cooldown,"drops":list}))
            }
            Request::Machines { radius_m, kind } => {
                bounded(radius_m, 1.0, 512.0, "machine radius metres")?;
                let kind = kind.map(|k| machine::kind_named(&k).ok_or(format!("Unknown machine kind {k}; see machine_kinds"))).transpose()?;
                let scale = w.voxel_scale.meters();
                Ok(machine::nearby(w, player.pos.floor().as_ivec3(), (radius_m / scale).ceil() as i32, kind))
            }
            Request::PlaceMachine { position, kind, facing, mode, enabled } => {
                let cell = place(w, position, &kind, facing)?;
                configure(w, cell, Setup { mode, enabled, ..Setup::default() })?;
                report(w, cell)
            }
            Request::PlaceShell { position, kind, into } => {
                let controller = machine::kind_named(&kind).ok_or(format!("Unknown machine kind {kind}; see machine_kinds"))?;
                let brick = world::factory::multiblock::brick_kind(controller).ok_or("Not a multiblock controller")?;
                let into = into.map_or(glam::IVec3::X, glam::IVec3::from_array);
                if into.y != 0 || into.abs().element_sum() != 1 { return Err("into must be one horizontal unit axis".into()); }
                let cell = glam::IVec3::from_array(position);
                let size = world::factory::step(w);
                world::factory::fixture_place(w, cell, controller).ok_or("placement failed")?;
                let bricks = world::factory::multiblock::shell(controller, cell, into, size);
                for c in &bricks { world::factory::fixture_place(w, *c, brick).ok_or("brick placement failed")?; }
                Ok(json!({"at": position, "bricks": bricks.len()}))
            }
            Request::SetMachine { position, mode, target, enabled, recipe, filter, energy, input, clear_output, upgrade, water } => {
                let cell = glam::IVec3::from_array(position);
                configure(w, cell, Setup { mode, target, enabled, recipe, filter, energy, input, clear_output, upgrade, water, pattern: None, pylon_to: None, ..Setup::default() })?;
                report(w, cell)
            }
            Request::StepFactory { ticks, probe } => {
                let cells: Vec<_> = probe.into_iter().map(glam::IVec3::from_array).collect();
                step_report(w, player, ticks, &cells)
            }
            Request::MachineTest { position, kind, facing, set, ticks, probe } => {
                let cell = match kind { Some(kind) => place(w, position, &kind, facing)?, None => glam::IVec3::from_array(position) };
                configure(w, cell, set)?;
                let mut cells = vec![cell];
                cells.extend(probe.into_iter().map(glam::IVec3::from_array));
                if ticks == 0 { return report(w, cell); }
                step_report(w, player, ticks, &cells)
            }
            Request::Replay { ticks, sections, log } => replay(w, player, clock, ticks, &sections).and_then(|mut reply| {
                if let Some(path) = log { reply["checkpoint"] = crate::headless::replay_check_json(&path)?; }
                Ok(reply)
            }),
            Request::Wand { build, equip: true } => {
                let mut report = super::wand_lab::simulate(&build)?;
                report["equipped"] = super::wand_lab::equip(w, &build)?;
                Ok(report)
            }
            Request::Inspect { sections } => inspect(w, player, clock, &sections),
            Request::Survey { radius_m } => {
                bounded(radius_m, 4.0, 2048.0, "survey radius metres")?;
                let scale = w.voxel_scale.meters();
                let cfg = w.sample_config();
                let centre = player.pos.floor().as_ivec3();
                let reach = (radius_m / scale).round() as i32;
                let sites = [(0,0),(0,-1),(1,0),(0,1),(-1,0),(1,-1),(1,1),(-1,1),(-1,-1)]
                    .map(|(dx,dz)| {
                        let x = centre.x + dx * reach;
                        let z = centre.z + dz * reach;
                        let biome = engine_worldgen::pocket_biome(&cfg, cfg.world_x(x), cfg.world_z(z))
                            .unwrap_or_else(|| world::landscape::sample(&cfg,x,z).biome);
                        let y = w.terrain_height_at(x,z);
                        json!({"surface_m":[(x as f32+0.5)*scale,(y as f32+1.0)*scale,(z as f32+0.5)*scale],
                            "biome":format!("{biome:?}")})
                    });
                Ok(json!({"radius_m":radius_m,"sites":sites,
                    "scope":"Nine generated surface samples; not collision clearance or a measured local ambience probe"}))
            }
            Request::Tune { revision, mut values } => {
                self.check_revision(revision)?;
                if values.is_empty() || values.len() > 8 { return Err("Choose 1..8 tuning fields".into()); }
                let before = Snapshot::current();
                let lod_reset = match values.remove("lod_cache_reset_counters") {
                    Some(v) => v.as_bool().ok_or("lod_cache_reset_counters must be true or false")?,
                    None => false,
                };
                let edit_reset = match values.remove("streaming_reset_edit_latency") {
                    Some(v) => v.as_bool().ok_or("streaming_reset_edit_latency must be true or false")?,
                    None => false,
                };
                let peak_key = values.remove("streaming_reset_backlog_peak");
                let peak_reset = match peak_key {
                    Some(ref v) => v.as_bool().ok_or("streaming_reset_backlog_peak must be true or false")?,
                    None => false,
                };
                if peak_reset { crate::render::reset_backlog_peak(); }
                if peak_key.is_some() && values.is_empty() && !edit_reset && !lod_reset {
                    let s = crate::render::streaming_snapshot();
                    return Ok(json!({"applied":"live","scope":"session","backlog_peak_reset":peak_reset,
                        "peak_backlog":s.peak_backlog,"lane_full_since_reset":s.lane_full_since_reset,
                        "job_samples":s.job_samples,"job_recorded":s.job_recorded,
                        "job_stamps_evicted":s.job_stamps_evicted}));
                }
                let orbital_units = match values.remove("orbital_pass_unit_budget") {
                    Some(v) => Some(v.as_bool().ok_or("orbital_pass_unit_budget must be true or false")?),
                    None => None,
                };
                let orbital_reset = match values.remove("orbital_pass_reset_counters") {
                    Some(v) => v.as_bool().ok_or("orbital_pass_reset_counters must be true or false")?,
                    None => false,
                };
                // Drive N chart refreshes from the player at the current clock (max 512),
                // so headless runs can compare counters without a rendered frame.
                let orbital_drive = match values.remove("orbital_pass_drive") {
                    Some(v) => Some(v.as_u64().ok_or("orbital_pass_drive must be a whole number")?.min(512)),
                    None => None,
                };
                // With the drive: step a copied clock one fixed tick per call (per-tick quota resets each call).
                let orbital_drive_ticks = match values.remove("orbital_pass_drive_ticks") {
                    Some(v) => v.as_bool().ok_or("orbital_pass_drive_ticks must be true or false")?,
                    None => false,
                };
                let orbital_repeat = match values.remove("orbital_pass_repeat_check") {
                    Some(v) => Some(v.as_u64().ok_or("orbital_pass_repeat_check must be a whole number")?.clamp(1, 512)),
                    None => None,
                };
                // Also accepted with the repeat check: both runs then step one fixed tick per call.
                if orbital_drive_ticks && orbital_drive.is_none() && orbital_repeat.is_none() {
                    return Err("orbital_pass_drive_ticks needs orbital_pass_drive or orbital_pass_repeat_check".into());
                }
                let all_hook_cargo = match values.remove("orbital_all_hook_cargo") {
                    Some(v) => Some(v.as_bool().ok_or("orbital_all_hook_cargo must be true or false")?),
                    None => None,
                };
                if let Some(on) = all_hook_cargo { world::orbital::dynamics::set_all_hook_cargo(on); }
                if let Some(on) = orbital_units { world::orbital::passes::set_orbital_pass_unit_budget(on); }
                if orbital_reset { world::orbital::passes::reset_pass_stats(); }
                // Frame-rate A/B: N stepped ticks at one refresh per tick vs several per tick.
                let orbital_frame_check = match values.remove("orbital_pass_frame_check") {
                    Some(v) => Some(v.as_u64().ok_or("orbital_pass_frame_check must be a whole number")?.clamp(1, 512)),
                    None => None,
                };
                if let Some(ticks) = orbital_frame_check {
                    if values.is_empty() && !edit_reset && !lod_reset && orbital_drive.is_none() && orbital_repeat.is_none() {
                        let check = world::orbital::passes::frame_rate_check(w, clock, player.pos, ticks);
                        let run = |r: &(u64, u64, u64, u64, u64, u64), t: &(u64, u64, u64, u64)| json!({"evaluated":r.0,
                            "deferred":r.1,"refreshes":r.2,"cursor":r.4,"digest":format!("{:016x}", r.5),
                            "max_per_tick":t.0,"ticks":t.1,"saturated":t.2,"chart_ticks":t.3});
                        return Ok(json!({"applied":"live","scope":"session","ticks":ticks,
                            "refreshes_per_tick":[1, world::orbital::passes::FRAME_CHECK_REFRESHES],
                            "world_switch":w.rules.systems.enabled(world::orbital::passes::SYSTEM_ID),
                            "budget_mode":world::orbital::passes::pass_stats().2,"same_chart":check.same_chart(),
                            "slow":run(&check.runs[0], &check.ticks[0]),"fast":run(&check.runs[1], &check.ticks[1])}));
                    }
                    return Err("orbital_pass_frame_check must be sent on its own (with orbital_pass_unit_budget at most)".into());
                }
                if let Some(calls) = orbital_repeat {
                    if values.is_empty() && !edit_reset && !lod_reset && orbital_drive.is_none() {
                        let check = world::orbital::passes::repeat_check(w, clock, player.pos, calls, orbital_drive_ticks);
                        let run = |r: &(u64, u64, u64, u64, u64, u64)| json!({"evaluated":r.0,"deferred":r.1,
                            "refreshes":r.2,"max_per_call":r.3,"cursor":r.4,"digest":format!("{:016x}", r.5)});
                        let tick = |t: &(u64, u64, u64, u64)| json!({"max":t.0,"ticks":t.1,"saturated":t.2,"chart_ticks":t.3});
                        return Ok(json!({"applied":"live","scope":"session","calls":calls,"stepped":orbital_drive_ticks,
                            "budget_mode":world::orbital::passes::pass_stats().2,"same":check.same(),
                            "first":run(&check.runs[0]),"second":run(&check.runs[1]),
                            "per_tick":{"first":tick(&check.ticks[0]),"second":tick(&check.ticks[1]),
                                "quota":world::orbital::passes::PASS_UNITS_PER_CALL}}));
                    }
                    return Err("orbital_pass_repeat_check must be sent on its own (with orbital_pass_unit_budget at most)".into());
                }
                let mut drive_reply = None;
                if let Some(calls) = orbital_drive {
                    let w: &World = w;
                    let mut entries = Vec::new();
                    if orbital_drive_ticks {
                        entries = world::orbital::passes::forecast_stepped(w, clock, player.pos, calls);
                    } else {
                        for _ in 0..calls { entries = world::orbital::passes::forecast(w, clock, player.pos); }
                    }
                    // Same digest as inspect orbital_passes.chart_digest, so a drive reply and a later inspect agree.
                    let digest = world::orbital::passes::chart_digest(&entries);
                    drive_reply = Some((calls, entries.len(), format!("{digest:016x}"),
                        world::orbital::passes::pending(w)));
                }
                if (orbital_units.is_some() || all_hook_cargo.is_some() || orbital_reset || drive_reply.is_some()) && values.is_empty() && !edit_reset && !lod_reset {
                    let (evaluated, deferred, mode) = world::orbital::passes::pass_stats();
                    let (refreshes, max_per_call) = world::orbital::passes::pass_call_stats();
                    let mut reply = json!({"applied":"live","scope":"session","budget_mode":mode,
                        "evaluated":evaluated,"deferred":deferred,"refreshes":refreshes,"max_per_call":max_per_call,
                        "cursor":world::orbital::passes::pass_cursor(w),
                        "all_hook_cargo":world::orbital::dynamics::all_hook_cargo()});
                    let (max_per_tick, per_tick_quota, ticks, last_tick) = world::orbital::passes::pass_tick_stats();
                    reply["per_tick"] = json!({"max":max_per_tick,"quota":per_tick_quota,"ticks":ticks,"last":last_tick,
                        "saturated":world::orbital::passes::pass_saturated_ticks(),
                        "chart_ticks":world::orbital::passes::pass_chart_ticks().0,
                        "charts_done":world::orbital::passes::pass_chart_ticks().1});
                    if let Some((calls, count, digest, pending)) = drive_reply {
                        reply["drive"] = json!({"calls":calls,"entries":count,"digest":digest,"pending":pending,
                            "stepped":orbital_drive_ticks});
                    }
                    return Ok(reply);
                }
                if edit_reset {
                    crate::render::reset_edit_latency();
                    if values.is_empty() {
                        let s = crate::render::streaming_snapshot();
                        return Ok(json!({"applied":"live","scope":"session","edit_latency_reset":true,
                            "edit_latency_samples":s.edit_latency_ms.samples,"edits_superseded":s.edits_superseded,
                            "edits_dropped":s.edits_dropped}));
                    }
                }
                if lod_reset {
                    crate::render::reset_lod_cache_counters();
                    if values.is_empty() {
                        return Ok(json!({"applied":"live","scope":"session","lod_cache_mib":crate::render::lod_cache_mib(),"counters_reset":true}));
                    }
                }
                if let Some(v) = values.remove("mesh_near_guard") {
                    // true/false overrides VOXEL_MESH_EVICT_NEAR_GUARD for the session; null follows the switch.
                    let on = if v.is_null() { None } else {
                        Some(v.as_bool().ok_or("mesh_near_guard must be true, false or null")?)
                    };
                    crate::render::set_mesh_near_guard(on);
                    if values.is_empty() {
                        return Ok(json!({"applied":"live","scope":"session","near_guard":crate::render::mesh_near_guard_on()}));
                    }
                }
                if let Some(v) = values.remove("mesh_evict_reset_counters") {
                    if v.as_bool().ok_or("mesh_evict_reset_counters must be true or false")? {
                        crate::render::reset_mesh_eviction_counters();
                    }
                    if values.is_empty() {
                        let (evictions, returns) = crate::render::mesh_eviction_counters();
                        return Ok(json!({"applied":"live","scope":"session","mesh_evictions":evictions,
                            "mesh_returns":returns,"mesh_evict_passes":crate::render::mesh_evict_passes(),"near_evicted":crate::render::mesh_near_evicted(),
                            "near_guard":crate::render::mesh_near_guard_on(),"near_guard_passes":crate::render::mesh_near_guard_passes(),
                            "near_spared":crate::render::mesh_near_spared(),
                            "near_guard_check":crate::render::mesh_near_guard_check()}));
                    }
                }
                if let Some(v) = values.remove("coarse_lod_ring_chunks") {
                    // Session override of `--coarse-lod-ring-chunks` (0..=32, 64 m floor still applies); null restores it.
                    let chunks = if v.is_null() { None } else {
                        Some(v.as_u64().and_then(|n| u32::try_from(n).ok()).ok_or("coarse_lod_ring_chunks must be 0..32 or null")?)
                    };
                    crate::render::set_terrain_coarse_ring_chunks_live(chunks);
                    if values.is_empty() {
                        return Ok(json!({"applied":"live","scope":"session","coarse_ring":crate::render::terrain_coarse_ring_counters()}));
                    }
                }
                if let Some(v) = values.remove("adaptive_coarse_ring") {
                    // Session override of `--adaptive-coarse-ring` (frame-pacer pull-in, 64 m floor kept); null restores it.
                    let on = if v.is_null() { None } else { Some(v.as_bool().ok_or("adaptive_coarse_ring must be true, false or null")?) };
                    crate::render::set_adaptive_coarse_ring_live(on);
                    if values.is_empty() {
                        return Ok(json!({"applied":"live","scope":"session","coarse_ring":crate::render::terrain_coarse_ring_counters()}));
                    }
                }
                if let Some(v) = values.remove("adaptive_far_voxel_budget") {
                    // Session override of `--adaptive-far-voxel-budget` (restarts at tier 0); null restores the flag.
                    let on = if v.is_null() { None } else { Some(v.as_bool().ok_or("adaptive_far_voxel_budget must be true, false or null")?) };
                    crate::render::set_adaptive_far_voxel_budget_live(on);
                    if values.is_empty() {
                        return Ok(json!({"applied":"live","scope":"session","adaptive_budget":crate::render::far_voxels::adaptive_budget_report()}));
                    }
                }
                if let Some(v) = values.remove("adaptive_far_voxel_tier") {
                    // Session pin of the far-voxel tier (0..=2) for per-tier A/B; null unpins.
                    let tier = if v.is_null() { None } else { Some(v.as_u64().and_then(|t| u32::try_from(t).ok()).ok_or("adaptive_far_voxel_tier must be 0, 1, 2 or null")?) };
                    crate::render::set_adaptive_far_voxel_tier_pin(tier)?;
                    if values.is_empty() {
                        return Ok(json!({"applied":"live","scope":"session","adaptive_budget":crate::render::far_voxels::adaptive_budget_report()}));
                    }
                }
                if let Some(v) = values.remove("adaptive_far_voxel_ab_reset") {
                    // Clears the per-tier GPU A/B arms (ms and samples) for a clean same-session A/B.
                    if v.as_bool().ok_or("adaptive_far_voxel_ab_reset must be true or false")? {
                        crate::render::reset_adaptive_far_voxel_ab();
                    }
                    if values.is_empty() {
                        return Ok(json!({"applied":"live","scope":"session","adaptive_budget":crate::render::far_voxels::adaptive_budget_report()}));
                    }
                }
                if let Some(v) = values.remove("adaptive_far_voxel_replay") {
                    // Read-only replay of the far-voxel tier hysteresis over smoothed GPU ms samples.
                    let arr = v.as_array().ok_or("adaptive_far_voxel_replay must be an array of ms numbers")?;
                    let samples: Vec<f32> = arr.iter().map(|x| x.as_f64().map(|f| f as f32).ok_or("adaptive_far_voxel_replay entries must be numbers")).collect::<Result<_, _>>()?;
                    // Optional [inner, outer] chunk ring; else the live ring. Adds outer radius per tier.
                    let ring = match values.remove("adaptive_far_voxel_replay_ring") {
                        None | Some(Value::Null) => None,
                        Some(r) => {
                            let pair = r.as_array().filter(|a| a.len() == 2).and_then(|a| Some((a[0].as_i64()?, a[1].as_i64()?)))
                                .filter(|&(i, o)| (0..=1024).contains(&i) && i < o && o <= 1024)
                                .ok_or("adaptive_far_voxel_replay_ring must be [inner, outer] chunks with 0 <= inner < outer <= 1024")?;
                            Some((pair.0 as i32, pair.1 as i32))
                        }
                    };
                    if values.is_empty() {
                        let mut replay = crate::render::adaptive_far_voxel_replay(&samples);
                        let outer = crate::render::far_voxels::budget_outer_by_tier(ring);
                        let final_outer = replay.get("final_tier").and_then(Value::as_u64)
                            .and_then(|t| outer.get("outer_by_tier")?.get(t as usize).cloned()).unwrap_or(Value::Null);
                        if let Some(map) = replay.as_object_mut() {
                            map.insert("final_outer".into(), final_outer);
                            map.insert("budget_ring".into(), outer);
                        }
                        return Ok(json!({"applied":"replay","scope":"none","far_voxel_replay":replay}));
                    }
                }
                if let Some(v) = values.remove("adaptive_indirect_terrain_range") {
                    // Session override of `--adaptive-indirect-terrain-range` (cap back to 64 chunks, A/B cleared); null restores the flag.
                    let on = if v.is_null() { None } else { Some(v.as_bool().ok_or("adaptive_indirect_terrain_range must be true, false or null")?) };
                    crate::render::set_adaptive_indirect_range_live(on);
                    if values.is_empty() {
                        return Ok(json!({"applied":"live","scope":"session","adaptive_range":crate::render::adaptive_indirect_range_report()}));
                    }
                }
                if let Some(v) = values.remove("adaptive_indirect_terrain_cap") {
                    // Session pin of the range cap (32..=64 chunks, steps of 4; null unpins, cap back to 64, A/B cleared).
                    let pin = if v.is_null() { None } else { Some(v.as_u64().and_then(|n| u32::try_from(n).ok()).ok_or("adaptive_indirect_terrain_cap must be a chunk count or null")?) };
                    crate::render::set_adaptive_indirect_range_pin(pin)?;
                    if values.is_empty() {
                        return Ok(json!({"applied":"live","scope":"session","adaptive_range":crate::render::adaptive_indirect_range_report()}));
                    }
                }
                if let Some(v) = values.remove("adaptive_indirect_terrain_budget_hz") {
                    // Session budget refresh for the range cap (30..=360 Hz; null restores the startup flag; cap restarts, A/B cleared).
                    let hz = if v.is_null() { None } else { Some(v.as_u64().and_then(|n| u32::try_from(n).ok()).ok_or("adaptive_indirect_terrain_budget_hz must be a refresh rate or null")?) };
                    crate::render::set_adaptive_indirect_range_budget_hz(hz)?;
                    if values.is_empty() {
                        return Ok(json!({"applied":"live","scope":"session","adaptive_range":crate::render::adaptive_indirect_range_report()}));
                    }
                }
                if let Some(v) = values.remove("shadow_wind_throttle") {
                    // Session override of `--shadow-wind-throttle`; null restores the flag.
                    let on = if v.is_null() { None } else { Some(v.as_bool().ok_or("shadow_wind_throttle must be true, false or null")?) };
                    crate::render::set_shadow_wind_throttle_live(on);
                    if values.is_empty() {
                        return Ok(json!({"applied":"live","scope":"session","wind_throttle":crate::render::shadow_wind_throttle_report()}));
                    }
                }
                if let Some(v) = values.remove("shadow_single_cascade_budget") {
                    // Session override of `--shadow-single-cascade-budget`; null restores the flag.
                    let on = if v.is_null() { None } else { Some(v.as_bool().ok_or("shadow_single_cascade_budget must be true, false or null")?) };
                    crate::render::shadow::set_single_cascade_budget_live(on);
                    if values.is_empty() {
                        return Ok(json!({"applied":"live","scope":"session","single_cascade_budget":crate::render::shadow::single_cascade_budget_report()}));
                    }
                }
                if let Some(v) = values.remove("shadow_adaptive_cascades") {
                    // Session override of `--adaptive-shadow-cascades`; null restores the flag.
                    let on = if v.is_null() { None } else { Some(v.as_bool().ok_or("shadow_adaptive_cascades must be true, false or null")?) };
                    crate::render::shadow::set_adaptive_cascades_live(on);
                    if values.is_empty() {
                        return Ok(json!({"applied":"live","scope":"session","adaptive_cascades":crate::render::shadow::adaptive_cascades_report()}));
                    }
                }
                if let Some(v) = values.remove("terrain_ring_sort") {
                    // Session toggle: terrain draws sorted by (distance ring, arena page); default off.
                    crate::render::set_terrain_ring_sort(v.as_bool().ok_or("terrain_ring_sort must be true or false")?);
                    if values.is_empty() {
                        return Ok(json!({"applied":"live","scope":"session","indirect":crate::render::indirect_run_stats()}));
                    }
                }
                if let Some(v) = values.remove("indirect_runs_reset") {
                    if v.as_bool().ok_or("indirect_runs_reset must be true or false")? {
                        crate::render::reset_indirect_run_stats();
                    }
                    if values.is_empty() {
                        return Ok(json!({"applied":"live","scope":"session","indirect":crate::render::indirect_run_stats()}));
                    }
                }
                if let Some(v) = values.remove("mesh_evict_headroom_pct") {
                    let pct = v.as_u64().filter(|n| *n <= 25)
                        .ok_or("mesh_evict_headroom_pct must be a whole number 0..25")? as usize;
                    crate::render::set_mesh_evict_headroom_pct(pct);
                    if values.is_empty() {
                        self.changed(before);
                        return Ok(json!({"applied":"live","scope":"session","mesh_evict_headroom_pct":crate::render::mesh_evict_headroom_pct()}));
                    }
                }
                if let Some(v) = values.remove("lod_cache_entries") {
                    let n = v.as_u64().filter(|n| (256..=8192).contains(n))
                        .ok_or("lod_cache_entries must be a whole number 256..8192")? as usize;
                    crate::render::set_cache_entry_limit(n);
                    if values.is_empty() {
                        self.changed(before);
                        return Ok(json!({"applied":"live","scope":"session","lod_cache_entry_limit":crate::render::cache_entry_limit()}));
                    }
                }
                if let Some(v) = values.remove("megastructure_far_detail") {
                    let on = v.as_bool().ok_or("megastructure_far_detail must be true or false")?;
                    world::orbital::megastructures::set_far_detail(on);
                    if values.is_empty() {
                        // Per-structure choice from the same orbit state the sky mesh uses,
                        // so headless runs can see the switch without a rendered frame.
                        let mega = world::orbital::megastructures::contacts(w.world_type==crate::world::WorldType::Planet, w.seed, clock, player.pos);
                        let structures: Vec<Value> = mega.iter().map(|c| {
                            let hull = world::orbital::megastructures::contact_detail(c) == world::orbital::megastructures::DetailLevel::Hull;
                            json!({"kind":c.site.kind.name(),"slant_m":c.distance_m.round(),"length_m":c.site.kind.length_m(),
                                "bearing_deg":c.bearing,"elevation_deg":(c.elevation_deg*10.0).round()/10.0,"sunlight":c.site.sunlight,
                                "detail":if hull {"hull"} else {"full"}})
                        }).collect();
                        let hull_count = structures.iter().filter(|s| s["detail"] == "hull").count();
                        let (full_vertices, far_vertices) = crate::mesh::models::megastructure_vertex_counts(w, clock, player.pos);
                        return Ok(json!({"applied":"live","scope":"session","megastructure_far_detail":world::orbital::megastructures::far_detail(),
                            "megastructure_vertices":world::orbital::megastructures::vertices_emitted(),
                            "megastructure_vertices_full":full_vertices,"megastructure_vertices_far":far_vertices,
                            "hull_range_lengths":world::orbital::megastructures::HULL_RANGE_LENGTHS,
                            "structures_above_limb":structures.len(),"structures_hull":hull_count,"structures":structures}));
                    }
                }
                let lod_mib = match values.remove("lod_cache_mib") {
                    Some(v) => Some(v.as_u64().filter(|m| (16..=512).contains(m))
                        .ok_or("lod_cache_mib must be a whole number 16..512")? as usize),
                    None => None,
                };
                if let Some(mib) = lod_mib {
                    if values.is_empty() {
                        crate::render::set_cache_limit_mib(mib);
                        self.changed(before);
                        return Ok(json!({"applied":"live","scope":"session","lod_cache_mib":crate::render::lod_cache_mib()}));
                    }
                }
                let mut candidate = serde_json::to_value(before.tuning).map_err(|e| format!("Tuning encode failed: {e}"))?;
                for (key, value) in values {
                    let field = candidate.get_mut(&key).ok_or_else(|| format!("Unknown tuning field: {key}; describe ambience for supported fields"))?;
                    *field = value;
                }
                let candidate = serde_json::from_value(candidate).map_err(|e| format!("Invalid tuning: {e}"))?;
                world::ambience::tune(candidate)?;
                if let Some(mib) = lod_mib { crate::render::set_cache_limit_mib(mib); }
                self.changed(before);
                Ok(json!({"applied":"live","scope":"session","tuning":candidate,"lod_cache_mib":crate::render::lod_cache_mib()}))
            }
            Request::Cull { revision, horizon, stream_completions, stream_stage_ms, walk_budget_us, gpu_cull, gpu_cull_check, gpu_horizon_cull, repack, min_proj_px, min_diameter_px, discover_radius, cancel_stale, far_governor, compact, far_governor_feed, coarse_ring_bias, stream_far_cap } => {
                self.check_revision(revision)?;
                let before = Snapshot::current();
                crate::render::set_stream_far_cap(stream_far_cap);
                crate::render::set_far_governor_live(far_governor);
                crate::render::set_terrain_coarse_ring_bias_live(coarse_ring_bias);
                let fed = far_governor_feed.map(|(ms, frames)| crate::render::feed_far_governor(ms, frames)).unwrap_or(0);
                crate::render::set_indirect_compact_live(compact);
                crate::render::set_stream_discover_radius(discover_radius);
                crate::render::set_stream_cancel_stale(cancel_stale);
                crate::render::set_horizon_live(horizon);
                crate::render::set_gpu_cull_live(gpu_cull);
                crate::render::set_gpu_cull_check_live(gpu_cull_check);
                crate::render::set_gpu_horizon_cull_live(gpu_horizon_cull);
                crate::render::set_terrain_cull_live_thresholds(min_proj_px, min_diameter_px);
                crate::render::set_stream_stage(stream_completions, stream_stage_ms);
                crate::render::set_walk_budget_micros(walk_budget_us);
                crate::render::set_stream_repack(repack);
                self.changed(before);
                let (completions, stage_ms) = crate::render::stream_stage();
                let (disc_r, [disc_s, disc_k, disc_p, disc_us]) = crate::render::stream_discover_state();
                let [disc_caught, disc_backlog, disc_dropped] = crate::render::stream_discover_deferral();
                let discover = json!({"radius":disc_r,"scanned":disc_s,"skipped":disc_k,"promoted":disc_p,"scan_us":disc_us,
                    "caught_up":disc_caught,"backlog":disc_backlog,"dropped":disc_dropped});
                Ok(json!({"applied":"live","scope":"session","horizon_live":crate::render::horizon_live(),
                    "gpu_cull_live":crate::render::gpu_cull_live(),
                    "stream_completions":completions,"stream_stage_ms":stage_ms,"repack":crate::render::stream_repack(),
                    "walk_budget_us":crate::render::walk_budget_micros(),
                    "walks_since_budget":crate::render::walk_counters_since_budget()[0],
                    "last_walk":crate::render::last_walk_outcome(),
                    "discover":discover,
                    "cancel_stale":{"enabled":crate::render::stream_cancel_stale_state().0,
                        "cancelled":crate::render::stream_cancel_stale_state().1,
                        "reclaimed":crate::render::stream_urgent_ready_latency()[3],
                        "urgent_ready":{"count":crate::render::stream_urgent_ready_latency()[0],
                            "total_us":crate::render::stream_urgent_ready_latency()[1],
                            "max_us":crate::render::stream_urgent_ready_latency()[2],
                            "p95_us_le":crate::render::stream_urgent_ready_quantiles()[0],
                            "p99_us_le":crate::render::stream_urgent_ready_quantiles()[1]},
                        "check":crate::render::stream_cancel_stale_check()},
                    "compact":crate::render::indirect_compact_state(),
                    "far_governor_fed":fed,
                    "stream_far_cap":crate::render::stream_far_cap_report(),
                    "terrain_screen_cull":crate::render::terrain_screen_cull_telemetry(),
                    "culling":crate::render::cull_counters()}))
            }
            Request::Material { revision, family, tint, roughness, reflectance } => {
                self.check_revision(revision)?;
                if !material_studio::families().iter().any(|(id,_)| *id == family) { return Err("Unknown terrain family; describe materials for IDs".into()); }
                for v in tint { bounded(v, 0.0, 2.0, "tint")?; }
                if let Some(v) = roughness { bounded(v, 0.08, 1.0, "roughness")?; }
                if let Some(v) = reflectance { bounded(v, 0.0, 1.0, "reflectance")?; }
                let before = Snapshot::current();
                let mut palette = material_studio::snapshot();
                palette.tints[family][..3].copy_from_slice(&tint);
                if let Some(v) = roughness { palette.tints[family][3] = v; }
                if let Some(v) = reflectance { palette.properties[family][0] = v; }
                material_studio::set_preview_palette(Some(palette));
                self.changed(before);
                Ok(json!({"applied":"live","scope":"session","family":family,"tint":palette.tints[family],"properties":palette.properties[family]}))
            }
            Request::Model { revision, asset, text } => {
                self.check_revision(revision)?;
                let before = Snapshot::current();
                let voxels = voxel_asset::preview(&asset, &text)?;
                self.changed(before);
                Ok(json!({"applied":"live","scope":"session","asset":asset,"voxels":voxels}))
            }
            Request::Undo { revision } => {
                self.check_revision(revision)?;
                self.undo.pop().ok_or("No preview to undo")?.restore();
                self.revision += 1;
                Ok(json!({"applied":"live","remaining_undo":self.undo.len(),"tuning":world::ambience::tuning(),"lod_cache_mib":crate::render::lod_cache_mib()}))
            }
            Request::Reset { revision } => {
                self.check_revision(revision)?;
                let before = Snapshot::current();
                world::ambience::tune(Default::default())?;
                crate::render::set_cache_limit_mib(64);
                crate::render::set_cache_entry_limit(512);
                crate::render::set_horizon_live(None);
                crate::render::set_gpu_cull_live(None);
                crate::render::set_gpu_cull_check_live(None);
                crate::render::set_gpu_horizon_cull_live(None);
                crate::render::set_terrain_min_proj_px(None);
                crate::render::set_stream_discover_radius(None);
                crate::render::set_stream_cancel_stale(None);
                crate::render::set_far_governor_live(None);
                crate::render::set_terrain_coarse_ring_bias_live(None);
                crate::render::set_terrain_coarse_ring_chunks_live(None);
                crate::render::set_adaptive_coarse_ring_live(None);
                crate::render::set_adaptive_far_voxel_budget_live(None);
                let _ = crate::render::set_adaptive_far_voxel_tier_pin(None);
                let _ = crate::render::set_adaptive_indirect_range_pin(None);
                let _ = crate::render::set_adaptive_indirect_range_budget_hz(None);
                crate::render::set_adaptive_indirect_range_live(None);
                crate::render::set_shadow_wind_throttle_live(None);
                crate::render::shadow::set_adaptive_cascades_live(None);
                crate::render::set_indirect_compact_live(None);
                crate::render::set_stream_stage(None, None);
                crate::render::set_walk_budget_micros(None);
                material_studio::set_preview_palette(None);
                voxel_asset::restore_previews(Default::default());
                self.changed(before);
                Ok(json!({"applied":"live","scope":"session","tuning":world::ambience::tuning()}))
            }
            Request::Text { key, locale } => {
                let text = crate::text::lookup(&key, locale.as_deref());
                Ok(json!({"key":key,"locale":locale,"text":text,"found":text.is_some(),"chars":text.map_or(0, |t| t.chars().count())}))
            }
            Request::Vitals { mana, health, hunger } => {
                if w.adventure.is_dead() { return Err("Respawn before setting vitals".into()); }
                if mana.is_none() && health.is_none() && hunger.is_none() { return Err("Choose mana, health or hunger fractions".into()); }
                for (name, value) in [("mana",mana),("health",health),("hunger",hunger)] {
                    if let Some(v) = value { bounded(v, if name == "health" {0.01} else {0.0}, 1.0, name)?; }
                }
                if let Some(v) = mana { w.adventure.mana = w.adventure.max_mana() * v; }
                if let Some(v) = health { w.adventure.health = w.adventure.max_health() * v; }
                if let Some(v) = hunger { w.adventure.hunger = v * 100.0; }
                inspect(w, player, clock, &["player".into()])
            }
            Request::Perks { xp, buy } => {
                use world::progression::perks;
                if let Some(v) = xp { w.progression.xp = v; }
                let bought = buy.map(|i| perks::buy(&mut w.progression, usize::from(i)));
                let rows: Vec<Value> = perks::TABLE.perks.iter().enumerate().take(32).map(|(i, p)| json!({
                    "index": i, "name": p.name, "cost_xp": p.cost_xp, "requires": p.requires,
                    "exclusive_group": p.exclusive_group, "drain_pct": p.drain_pct, "xp_pct": p.xp_pct,
                    "unlocked": w.progression.perks >> i & 1 == 1,
                })).collect();
                let mask = w.progression.perks;
                Ok(json!({"xp": w.progression.xp, "mask": mask, "valid_mask": perks::valid_mask(), "bought": bought,
                    "total_drain_pct": perks::total_pct(mask, |p| p.drain_pct),
                    "total_xp_pct": perks::total_pct(mask, |p| p.xp_pct), "rows": rows}))
            }
            Request::Camera { position_m, yaw, pitch } => {
                if !w.rules.mode.flight() { return Err("Camera placement requires creative or spectator mode".into()); }
                if position_m.iter().any(|v| !v.is_finite() || v.abs() > 10_000_000.0) { return Err("Camera position must be finite and within 10000000 m".into()); }
                if let Some(v) = yaw { bounded(v, -std::f32::consts::TAU, std::f32::consts::TAU, "yaw radians")?; }
                if let Some(v) = pitch { bounded(v, -1.55, 1.55, "pitch radians")?; }
                player.precise_pos = glam::DVec3::from_array(position_m) / f64::from(w.voxel_scale.meters());
                player.pos = player.precise_pos.as_vec3();
                player.vel = glam::Vec3::ZERO;
                player.anchor = None;
                player.gravity_frame = glam::Quat::IDENTITY;
                if let Some(v) = yaw { player.yaw = v; }
                if let Some(v) = pitch { player.pitch = v; }
                world::ambience::refresh(w, player);
                crate::render::arm_view_fill();
                inspect(w, player, clock, &["player".into(),"location".into()])
            }
            Request::Walk { seconds, yaw, jump, avoid_hazards } => {
                use glam::Vec3Swizzles as _;
                let feet = player.pos * w.voxel_scale.meters();
                if let Some(seconds) = seconds {
                    bounded(seconds, 0.25, 12.0, "walk seconds")?;
                    if self.walk.as_ref().is_some_and(|walk| walk.status == "walking"
                        && std::time::Instant::now() < walk.stop_at) {
                        return Err("A walk is already active".into());
                    }
                    if let Some(yaw) = yaw {
                        bounded(yaw, -std::f32::consts::TAU, std::f32::consts::TAU, "yaw radians")?;
                        player.yaw = yaw;
                    }
                    let now = std::time::Instant::now();
                    self.walk = Some(Walk { stop_at: now + std::time::Duration::from_secs_f32(seconds),
                        progress_at: now, start: feet, checkpoint: feet, status: "walking", jump, avoid_hazards });
                } else if let Some(walk) = self.walk.as_mut().filter(|walk| walk.status == "walking"
                    && std::time::Instant::now() >= walk.stop_at) {
                    walk.status = "elapsed";
                }
                Ok(self.walk.as_ref().map_or_else(|| json!({"status":"idle"}), |walk| json!({
                    "status":walk.status, "start_m":walk.start.to_array(), "feet_m":feet.to_array(),
                    "advance_m":walk.start.xz().distance(feet.xz())
                })))
            }
            Request::Hands { swap, equip_torch } => {
                let slot = w.adventure.hand_slot;
                if equip_torch {
                    let torch = world::inventory::Item::Block(world::BlockId::Torch);
                    let source = w.inventory.pick_into_hotbar(torch, slot)
                        .ok_or("No standing torch in inventory")?;
                    if source != slot {
                        w.inventory.swap_slot_with_hotbar(world::inventory::SlotAddr::Hotbar(source), slot);
                    }
                }
                if swap {
                    w.inventory.swap_slot_with_hotbar(world::inventory::SlotAddr::Offhand, slot);
                }
                if swap || equip_torch {
                    w.sync_from_inventory();
                }
                let held = |stack: Option<world::inventory::ItemStack>| stack
                    .and_then(|s| s.item.placeable_block());
                Ok(json!({"slot":slot, "main_block":held(w.inventory.hotbar.get(slot).copied().flatten()),
                    "offhand_block":held(w.inventory.offhand)}))
            }
            Request::Layout { action, values, seed, view } => {
                if values.len() > 256 { return Err("Layout: at most 256 fields per request".into()); }
                let result = super::gilded_layout::handle(w, player, &action, &values, seed, view.as_deref());
                if action == "view" { world::ambience::refresh(w, player); }
                result
            }
            Request::Time { fraction } => {
                bounded(fraction, 0.0, 1.0, "day fraction")?;
                clock.set_time_of_day(fraction);
                Ok(json!({"time_of_day":clock.time_of_day()}))
            }
            Request::View { view_distance_chunks, lod_start_chunks, lod_levels, revert, close, clear, advance } => {
                static VIEW_LAUNCH: Mutex<Option<crate::render::RenderDistanceSettings>> = Mutex::new(None);
                static VIEW_SWEEP: Mutex<Vec<Value>> = Mutex::new(Vec::new());
                let previous = crate::render::render_distance_settings();
                let launch = *VIEW_LAUNCH.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get_or_insert(previous);
                if revert && (view_distance_chunks.is_some() || lod_start_chunks.is_some() || lod_levels.is_some()) {
                    return Err("view: revert takes no other fields".into());
                }
                if advance && (revert || close || clear || view_distance_chunks.is_some()) {
                    return Err("view: advance takes only lod_start_chunks and lod_levels".into());
                }
                let mut advance_action = "none";
                let (view_distance_chunks, close) = if advance {
                    let live = LIVE_PERF.lock().ok().and_then(|s| s.as_ref().map(|(_, v)| v.clone()));
                    let settled = live.as_ref().is_some_and(|v| {
                        v.pointer("/streaming/pending").and_then(Value::as_u64) == Some(0)
                            && v.pointer("/scene/visible_missing").and_then(Value::as_u64).is_none_or(|m| m == 0)
                    });
                    let done: Vec<i64> = VIEW_SWEEP.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter()
                        .filter(|e| e.get("settled") == Some(&Value::Bool(true)))
                        .filter_map(|e| e.pointer("/settings/view_distance_chunks").and_then(Value::as_i64)).collect();
                    let missing: Vec<i64> = [8i64, 16, 32, 64].into_iter().filter(|t| !done.contains(t)).collect();
                    let current = i64::from(previous.view_distance_chunks);
                    if !settled {
                        advance_action = "waiting";
                        (None, false)
                    } else if missing.contains(&current) {
                        advance_action = "filed";
                        (None, true)
                    } else if let Some(t) = missing.first() {
                        advance_action = "moved";
                        (i32::try_from(*t).ok(), false)
                    } else {
                        advance_action = "complete";
                        (None, false)
                    }
                } else { (view_distance_chunks, close) };
                let mut next = if revert { launch } else { previous };
                if let Some(v) = view_distance_chunks { next.view_distance_chunks = v; }
                if let Some(v) = lod_start_chunks { next.lod_start_chunks = v; }
                if let Some(v) = lod_levels { next.lod_levels = v; }
                crate::render::set_render_distance_settings(next);
                let effective = crate::render::render_distance_settings();
                let row = |s: crate::render::RenderDistanceSettings| json!({"view_distance_chunks":s.view_distance_chunks,
                    "lod_start_chunks":s.lod_start_chunks,"lod_levels":s.lod_levels});
                // Sweep table: on a change, file the closing frame window under the settings it ran at.
                let mut filed = false;
                let mut cleared = 0usize;
                if clear {
                    let mut sweep = VIEW_SWEEP.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    cleared = sweep.len();
                    sweep.clear();
                }
                if previous != effective || close {
                    let closing = LIVE_PERF.lock().ok().and_then(|s| s.as_ref().map(|(_, v)| v.clone()));
                    if let Some(value) = closing {
                        if let Some(summary) = window_summary(&value) {
                            let mut sweep = VIEW_SWEEP.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                            if sweep.len() >= 16 { sweep.remove(0); }
                            let pending = value.pointer("/streaming/pending").cloned().unwrap_or(Value::Null);
                            let missing = value.pointer("/scene/visible_missing").cloned().unwrap_or(Value::Null);
                            // A window filed while chunks still stream measures fill cost, not steady state.
                            let settled = pending.as_u64() == Some(0) && missing.as_u64().is_none_or(|m| m == 0);
                            sweep.push(json!({"settings":row(previous),"window":summary,
                                "largest":value.get("largest").cloned().unwrap_or(Value::Null),
                                "streaming_pending":pending,"visible_missing":missing,"settled":settled}));
                            filed = true;
                        }
                    }
                    crate::perf::request_window_mark();
                }
                let sweep = VIEW_SWEEP.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
                let unsettled = sweep.iter().filter(|e| e.get("settled") == Some(&Value::Bool(false))).count();
                // Row target table: latest settled window per view distance, and which of 8/16/32/64 still lack one.
                let mut by_distance: Vec<Value> = Vec::new();
                for e in sweep.iter().rev().filter(|e| e.get("settled") == Some(&Value::Bool(true))) {
                    let d = e.pointer("/settings/view_distance_chunks").cloned().unwrap_or(Value::Null);
                    if by_distance.iter().any(|b| b.get("view_distance_chunks") == Some(&d)) { continue; }
                    by_distance.push(json!({"view_distance_chunks":d,
                        "p95":e.pointer("/window/p95").cloned().unwrap_or(Value::Null),
                        "p99":e.pointer("/window/p99").cloned().unwrap_or(Value::Null),
                        "largest":e.get("largest").cloned().unwrap_or(Value::Null)}));
                }
                by_distance.sort_by_key(|b| b.get("view_distance_chunks").and_then(Value::as_i64).unwrap_or(i64::MAX));
                let targets_missing: Vec<i64> = [8i64, 16, 32, 64].into_iter()
                    .filter(|t| !by_distance.iter().any(|b| b.get("view_distance_chunks").and_then(Value::as_i64) == Some(*t)))
                    .collect();
                // Compare the nearest and farthest settled distances: p95/p99 growth ratio.
                let ratio = |key: &str| -> Value {
                    let (Some(near), Some(far)) = (by_distance.first(), by_distance.last()) else { return Value::Null };
                    if by_distance.len() < 2 { return Value::Null; }
                    match (near.get(key).and_then(Value::as_f64), far.get(key).and_then(Value::as_f64)) {
                        (Some(n), Some(f)) if n > 0.0 => json!(f / n),
                        _ => Value::Null,
                    }
                };
                let compare = json!({
                    "near_chunks":by_distance.first().and_then(|b| b.get("view_distance_chunks").cloned()).unwrap_or(Value::Null),
                    "far_chunks":by_distance.last().and_then(|b| b.get("view_distance_chunks").cloned()).unwrap_or(Value::Null),
                    "p95_ratio":ratio("p95"),"p99_ratio":ratio("p99")});
                let next_target = targets_missing.first().copied();
                // Live settle state of the current window, so a sweep can poll `view` alone before closing it.
                let live = LIVE_PERF.lock().ok().and_then(|s| s.as_ref().map(|(_, v)| v.clone()));
                let live_pending = live.as_ref().and_then(|v| v.pointer("/streaming/pending").cloned()).unwrap_or(Value::Null);
                let live_missing = live.as_ref().and_then(|v| v.pointer("/scene/visible_missing").cloned()).unwrap_or(Value::Null);
                let live_settled = live_pending.as_u64() == Some(0) && live_missing.as_u64().is_none_or(|m| m == 0);
                // A window just opened by this request has no frames yet, so it is never ready to close.
                let close_ready = live_settled && previous == effective && !close;
                Ok(json!({"live_pending":live_pending,"live_visible_missing":live_missing,"live_settled":live_settled,
                    "live_measured":live.is_some(),"close_ready":close_ready,"advance":advance_action,
                    "sweep_compare":compare,"sweep_next_target":next_target,"sweep_complete":targets_missing.is_empty(),
                    "sweep_unsettled":unsettled,"sweep_by_distance":by_distance,"sweep_targets_missing":targets_missing,"previous":row(previous),"requested":row(next),"effective":row(effective),
                    "launch":row(launch),"reverted":revert,"sweep_filed":filed,"sweep":sweep,"sweep_len":sweep.len(),
                    "closed":close,"cleared":cleared,
                    "clamped":next != effective,"changed":previous != effective,"saved":false,
                    "note":"Session only; preferences are not written. Wait for inspect streaming.pending to reach 0 before perf"}))
            }
            Request::Systems { set } => {
                let mut rules = w.rules;
                for (id, on) in &set {
                    if !rules.systems.set(id, *on) { return Err(format!("Systems: unknown system {id:?}; see op systems")); }
                }
                if !set.is_empty() { w.set_rules(rules); }
                let rows: Vec<Value> = world::systems::catalog().iter().map(|d| json!({"id":d.id,"label":d.label,
                    "on":w.rules.systems.enabled(&d.id),"requires":d.requires,"tabs":d.tabs,"parity":d.parity,"offered":d.offered})).collect();
                Ok(json!({"systems":rows,"source":"assets/systems.ron","sidecar":world::systems::FILE,
                    "discipline":w.rules.systems.discipline().id(),
                    "reach":w.rules.systems.discipline().declared_reach(),
                    "note":"Live switch for prototyping; players choose systems once, on the new-world screen"}))
            }
            Request::Command { line } => {
                if !line.starts_with('/') || line.len() > 200 { return Err("Command: a chat command starting with / and at most 200 characters".into()); }
                let (action, replies) = crate::local_commands::command(&line, w, player, clock);
                Ok(json!({"replies":replies,"needs_ui":!matches!(action, crate::egui_ui::UiAction::None),
                    "scope":"Solo grammar; needs_ui marks a command whose effect is applied by the game window, not here"}))
            }
            Request::TntProbe { ignite, steps } => {
                let ignited = ignite.map(|p| world::block_data::tnt::ignite(w, glam::IVec3::from_array(p)));
                let mut blocks = std::collections::HashSet::new();
                let mut chunks = std::collections::HashSet::new();
                for _ in 0..steps.min(2000) {
                    world::block_data::tnt::tick(w, glam::Vec3::ZERO, &mut blocks, &mut chunks, engine_core::Budget::UNBOUNDED);
                }
                Ok(json!({"ignited":ignited,"fuses_lit":w.block_data.fuses.len(),
                    "max_fuses":world::block_data::tnt::MAX_FUSES,
                    "queued_blast_cells":w.block_data.blasts.len(),
                    "debris_bodies":w.sandbox.bodies.len(),"volume_bodies":w.sandbox.volume_bodies.len()}))
            }
            Request::SwarmProbe {} => Ok(json!({"natural_swarms_enabled": false})),
            Request::AnchorProbe { ids, tick } => {
                let on = crate::multiplayer::anchor_rotation_enabled();
                let i = if on { crate::multiplayer::rotate_anchor(&ids, tick) } else { 0 };
                let ri = crate::multiplayer::rotate_anchor(&ids, tick);
                Ok(json!({"enabled": on, "anchor_index": i, "anchor_id": ids.get(i).copied(), "rotation_index": ri, "rotation_id": ids.get(ri).copied(), "count": ids.len(), "empty": ids.is_empty(), "tick": tick, "rotation_in_range": ids.is_empty() || ri < ids.len(), "anchor_matches_rotation": !on || i == ri, "anchor_in_range": ids.is_empty() || i < ids.len(), "disabled_is_zero": on || i == 0, "all_distinct": ids.iter().collect::<std::collections::HashSet<_>>().len() == ids.len(),"distinct": ids.iter().collect::<std::collections::HashSet<_>>().len()}))
            }
            Request::ReliquaryProbe { site } => Ok(w.adventure.reliquary_probe_json(&*w, site)),
            Request::BlueprintLibrary {} => {
                let rows = crate::world::blueprint::library::listing(&crate::world::blueprint::library::directory()).unwrap_or_default();
                let entries: Vec<_> = rows.iter().take(24).map(|r| json!({"name": r.name, "hash": format!("{:016x}", r.hash), "bytes": r.bytes, "size": [r.size.x, r.size.y, r.size.z]})).collect();
                let verify_empty_rejected = rows.iter().all(|r| !crate::world::blueprint::library::verify(r, &[]));
                Ok(json!({"count": rows.len(), "shown": entries.len(), "verify_empty_rejected": verify_empty_rejected, "total_bytes": rows.iter().map(|r| r.bytes as u64).sum::<u64>(), "distinct_hashes": rows.iter().map(|r| r.hash).collect::<std::collections::HashSet<_>>().len(), "max_bytes": rows.iter().map(|r| r.bytes as u64).max().unwrap_or(0), "truncated": rows.len() > entries.len(), "hashes_distinct": rows.iter().map(|r| r.hash).collect::<std::collections::HashSet<_>>().len() == rows.len(), "empty": rows.is_empty(), "zero_byte_count": rows.iter().filter(|r| r.bytes == 0).count(), "named_count": rows.iter().filter(|r| !r.name.is_empty()).count(), "names_distinct": rows.iter().map(|r| r.name.as_str()).collect::<std::collections::HashSet<_>>().len() == rows.len(), "entries": entries}))
            }
            Request::StructureLanguageAudit {} => {
                let rows = engine_worldgen::structure_language::load();
                let families = rows.len();
                let family_ids: Vec<String> = rows.iter().take(16).map(|f| f.id.clone()).collect();
                let family_kinds: Vec<u32> = rows.iter().take(16).map(|f| f.kind).collect();
                let family_palettes: Vec<String> = rows.iter().take(16).map(|f| f.palette.clone()).collect();
                let family_height_bands: Vec<[f32; 2]> = rows.iter().take(16).map(|f| [f.min_height_m, f.max_height_m]).collect();
                let family_skylines: Vec<String> = rows.iter().take(16).map(|f| f.skyline.clone()).collect();
                let family_landmarks: Vec<String> = rows.iter().take(16).map(|f| f.landmark.clone()).collect();
                let family_landmark_visible_from_m: Vec<f32> = rows.iter().take(16).map(|f| f.landmark_visible_from_m).collect();
                let findings = engine_worldgen::structure_language::audit();
                let shown: Vec<String> = findings.iter().take(16).map(|f| f.chars().take(160).collect()).collect();
                Ok(json!({"ok": findings.is_empty(), "families": families, "family_height_bands": family_height_bands, "family_skylines": family_skylines, "family_landmarks": family_landmarks, "family_landmark_visible_from_m": family_landmark_visible_from_m, "family_ids": family_ids, "family_kinds": family_kinds, "family_palettes": family_palettes, "finding_count": findings.len(), "truncated": findings.len() > shown.len(), "findings": shown}))
            }
            Request::ShadowStats { reset, cascade_radius_cull, caster_distance_cap, terrain_max_dist_m, terrain_max_dist_from_layer, terrain_max_dist_pages, far_subsurface_cull, far_cascade_dirty_gate, far_cascade_dirty_gate_beyond_64m } => {
                // Live (not saved) A/B of --shadow-far-cascade-dirty-gate; the report's
                // shadow_gpu_ms_smoothed follows whichever state is active.
                if let Some(on) = far_cascade_dirty_gate {
                    crate::render::shadow::set_shadow_far_cascade_dirty_gate(on);
                }
                if let Some(on) = far_cascade_dirty_gate_beyond_64m {
                    crate::render::shadow::set_shadow_far_dirty_gate_beyond_64m(on);
                }
                // Live (not saved) override of --shadow-far-subsurface-cull for one-session view-64 A/B;
                // mesh height ranges exist only when the flag was set at launch.
                if let Some(on) = far_subsurface_cull {
                    crate::render::shadow::set_far_subsurface_cull_live(Some(on));
                }
                // Live (not saved) A/B of the --shadow-terrain-max-dist flags; 0 m turns the cutoff off.
                if let Some(m) = terrain_max_dist_m {
                    crate::render::shadow::set_terrain_max_dist_m(m.min(100_000));
                }
                if let Some(layer) = terrain_max_dist_from_layer {
                    crate::render::shadow::set_terrain_max_dist_from_layer(layer);
                }
                if let Some(on) = terrain_max_dist_pages {
                    crate::render::shadow::set_terrain_max_dist_pages(on);
                }
                if let Some(on) = cascade_radius_cull {
                    crate::render::shadow::set_cascade_radius_cull(on);
                }
                if let Some(on) = caster_distance_cap {
                    crate::render::shadow::set_caster_distance_cap(on);
                }
                Ok(crate::render::shadow::shadow_stats(reset == Some(true)))
            }
            Request::TerrainCostSplit { frames, split_prepass, cutout_range_m, ring_budget_ms, low_power_terrain, detail_range_m, translucent_range_m, front_to_back, far_shadow_cadence, prepass_auto, prepass_auto_hold, indirect_cadence, prepass_cutoff, prepass_cutoff_chunks, far_min_indices, near_depth_prepass_only, horizon_cull } => {
                // Session override of `--terrain-horizon-cull` / `--gpu-horizon-cull` (unsaved).
                if let Some(on) = horizon_cull {
                    crate::render::terrain_cost_split::set_terrain_horizon_cull_live(Some(on));
                }
                // Session override of `--near-depth-prepass-only` (unsaved), so one run can A/B it.
                if let Some(on) = near_depth_prepass_only {
                    crate::render::set_near_depth_prepass_only_live(Some(on));
                }
                // Far sparse-chunk cull threshold for this session: negative = follow
                // --terrain-far-min-indices, 0 = off, positive = minimum indices past 64 m.
                if let Some(n) = far_min_indices {
                    crate::render::terrain_cost_split::set_far_min_indices_live(n);
                }
                // Live A/B of the `terrain_prepass_cutoff` preference (written only if prefs save later) and its
                // range (0 = default 28 chunks, else clamped 4..=64).
                if let Some(on) = prepass_cutoff {
                    crate::render::set_terrain_prepass_cutoff(on);
                }
                if let Some(n) = prepass_cutoff_chunks {
                    crate::render::set_terrain_prepass_cutoff_range_live(n);
                }
                // Live A/B override of `--adaptive-indirect-cadence` (unsaved, until restart).
                if let Some(on) = indirect_cadence {
                    crate::render::terrain_cost_split::set_indirect_cadence_live(on);
                }
                // Live A/B override of the `terrain_prepass_auto` preference (not saved).
                if let Some(on) = prepass_auto {
                    crate::render::set_terrain_prepass_auto(on);
                }
                // Dev hold: auto keeps its choice and runs no trial windows (default false).
                if let Some(on) = prepass_auto_hold {
                    crate::render::terrain_cost_split::set_prepass_auto_hold(on);
                }
                // Live A/B override of `--shadow-far-cascade-cadence` (clamped 1..=8).
                if let Some(n) = far_shadow_cadence {
                    crate::render::shadow::set_far_cascade_cadence(n);
                }
                // A/B override of `--terrain-front-to-back` for the next run.
                if let Some(on) = front_to_back {
                    crate::render::set_terrain_front_to_back(on);
                }
                if let Some(on) = low_power_terrain {
                    crate::render::set_low_power_terrain(on);
                }
                // Negative = follow --terrain-detail-range-m, 0 = off, positive = cap metres.
                if let Some(m) = detail_range_m {
                    crate::render::set_terrain_detail_range_live((m >= 0.0).then_some(m));
                }
                let mut reply = crate::render::terrain_cost_split::request(
                    frames, crate::render::render_distance_settings().view_distance_chunks, split_prepass, cutout_range_m, ring_budget_ms, translucent_range_m);
                if let (Some(_), Some(obj)) = (prepass_auto.or(prepass_auto_hold), reply.as_object_mut()) {
                    obj.insert("prepass_auto".to_string(), crate::render::terrain_prepass_auto_report());
                }
                // Effective depth-prepass range for the view-64 A/B of `--near-depth-prepass-only`
                // (0 = every chunk takes the prepass, the default path). Report-only.
                if let Some(obj) = reply.as_object_mut() {
                    let chunks = crate::render::terrain_prepass_range_chunks();
                    obj.insert("prepass_range".to_string(), json!({
                        "chunks": chunks,
                        "metres": chunks as i64 * crate::world::CHUNK_SIZE as i64,
                        "near_only": crate::render::near_depth_prepass_only(),
                        "near_only_source": crate::render::near_depth_prepass_only_source(),
                        "near_only_chunks": crate::render::NEAR_DEPTH_PREPASS_CHUNKS,
                        "near_only_centre_m": crate::render::NEAR_DEPTH_PREPASS_M,
                        "skipped_last_frame": crate::render::prepass_skipped_chunks(),
                        // A cap > 0 always takes the direct path ("multidraw" only when uncapped);
                        // "none" = no prepass frame yet.
                        "last_path": crate::render::prepass_last_path(),
                        "range_applied": crate::render::prepass_range_applied(),
                        // The cap disables multidraw (indirect lists hold every chunk), so the
                        // capped path is direct; true = multidraw was available but given up.
                        "multidraw_forfeited": crate::render::prepass_multidraw_forfeited(),
                    }));
                }
                Ok(reply)
            }
            Request::Startup {} => Ok(crate::render::pipeline_cache::report()),
            Request::ShaderSourcesProbe {} => {
                let globe = crate::shader_sources::globe_shader_source();
                let far = crate::shader_sources::far_voxels_shader_source();
                let (world_src, sky, cloud, composite, temporal) = (
                    crate::shader_sources::world_shader_source(), crate::shader_sources::sky_shader_source(),
                    crate::shader_sources::cloud_shader_source(), crate::shader_sources::cloud_composite_shader_source(),
                    crate::shader_sources::cloud_temporal_shader_source());
                let rows = [("gpu_cull", crate::shader_sources::GPU_CULL_SHADER), ("globe", globe.as_str()), ("far_voxels", far.as_str()),
                    ("world", world_src.as_str()), ("sky", sky.as_str()), ("cloud", cloud.as_str()),
                    ("cloud_composite", composite.as_str()), ("cloud_temporal", temporal.as_str()),
                    ("postprocess", crate::shader_sources::POSTPROCESS_SHADER)];
                let composed: Vec<Value> = rows.iter().map(|(n, s)| json!({"name": n, "bytes": s.len(),
                    "fingerprint": format!("{:016x}", crate::shader_sources::source_fingerprint(s))})).collect();
                let total_bytes: usize = rows.iter().map(|(_, s)| s.len()).sum();
                let all_nonempty = rows.iter().all(|(_, s)| !s.is_empty());
                let distinct_fingerprints = rows.iter().map(|(_, s)| crate::shader_sources::source_fingerprint(s)).collect::<std::collections::HashSet<_>>().len();
                Ok(json!({"input_count": crate::shader_sources::shader_input_paths().count(), "composed_count": rows.len(),
                    "distinct_fingerprints": distinct_fingerprints,
                    "all_distinct": distinct_fingerprints == rows.len(),
                    "all_have_entry": rows.iter().all(|(_, s)| s.contains("@vertex") || s.contains("@compute")),
                    "render_have_fragment": rows.iter().filter(|(_, s)| s.contains("@vertex")).all(|(_, s)| s.contains("@fragment")),
                    "compute_count": rows.iter().filter(|(_, s)| s.contains("@compute")).count(),
                    "render_count": rows.iter().filter(|(_, s)| s.contains("@vertex")).count(),
                    "total_bytes": total_bytes, "all_nonempty": all_nonempty, "composed": composed}))
            }
            Request::GoldenProbe { include_unpinned } => {
                let golden_text = include_str!("../../../worldgen/tests/golden_digests.ron");
                let unpinned = if include_unpinned.clone() { Some(engine_worldgen::unpinned_versions(world::CURRENT_GENERATOR_VERSION, golden_text)) } else { None };
                let rows: Vec<&str> = golden_text.lines()
                    .map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("//") && !l.starts_with('#')).collect();
                let mut versions: Vec<u32> = rows.iter().filter_map(|l| l.split_whitespace().find_map(|t| t.strip_prefix('v').and_then(|n| n.parse().ok()))).collect();
                versions.sort_unstable();
                versions.dedup();
                let mut reply = json!({"generator": w.generator_version, "current_default": world::CURRENT_GENERATOR_VERSION,
                    "pin_rows": rows.len(), "pinned_versions": versions.into_iter().take(64).collect::<Vec<_>>()});
                if let (Some(u), Some(obj)) = (unpinned, reply.as_object_mut()) {
                    obj.insert("unpinned_count".to_string(), json!(u.len()));
                    obj.insert("unpinned_versions".to_string(), json!(u.into_iter().take(128).collect::<Vec<_>>()));
                }
                Ok(reply)
            }
            Request::HeadlessObserve { .. } => Err("headless_observe is handled before dispatch".to_string()),
            Request::HeadlessProof { .. } => Err("headless_proof is handled before dispatch".to_string()),
            Request::ClaimsRoundtripProbe { text, cell, actor } => {
                let mut src = crate::world::claims::Claims::default();
                match text {
                    Some(t) => src.rules_from_text(t.as_str()),
                    None => src.rules = w.claims.rules.clone(),
                }
                let out = src.rules_to_text();
                let mut back = crate::world::claims::Claims::default();
                back.rules_from_text(&out);
                let shown: String = out.chars().take(2048).collect();
                let allowed = cell.map(|c| {
                    src.actor = actor.clone();
                    src.allows(glam::IVec3::from_array(c))
                });
                Ok(json!({"rules_text": shown, "rule_count": src.rules.len(), "allowed": allowed,
                    "back_rule_count": back.rules.len(), "text_lines": out.lines().count(), "text_len": out.len(), "has_rules": !src.rules.is_empty(), "counts_match": back.rules.len() == src.rules.len(), "allowed_matches_back": cell.map(|c| { back.actor = actor.clone(); back.allows(glam::IVec3::from_array(c)) == src.allows(glam::IVec3::from_array(c)) }), "text_truncated": out.chars().count() > 2048, "text_lines_match_rules": out.lines().count() >= src.rules.len(),
                    "live_rule_count": w.claims.rules.len(), "live_journal_len": w.claims.journal.len(),
                    "round_trip_equal": back.rules == src.rules, "text_stable": back.rules_to_text() == out}))
            }
            Request::BasesProbe { base_id } => {
                let list = &w.factory.bases.list;
                let b = match base_id {
                    Some(id) => list.iter().find(|b| b.id == id),
                    None => list.first(),
                };
                Ok(json!({"base_count": list.len(), "base_id": b.map(|b| b.id), "found": b.is_some(),
                    "subworld": b.and_then(|b| b.subworld), "member_count": b.map_or(0, |b| b.members.len()),
                    "anchor": b.map(|b| b.anchor.to_array()),
                    "subworld_count": list.iter().filter(|b| b.subworld.is_some()).count(),
                    "members": b.map_or_else(Vec::new, |b| b.members.iter().take(32).map(|m| m.to_array()).collect::<Vec<_>>()),
                    "base_ids": list.iter().take(64).map(|b| b.id).collect::<Vec<_>>()}))
            }
            Request::RecordsProbe {} => {
                let rows: Vec<_> = crate::world::stats::ore_browser(&[], true)
                    .take(32).map(|r| json!({"item": r.item, "where_found": r.where_found})).collect();
                let ore_di = crate::world::stats::ore_browser(&[], true).count();
                Ok(json!({"ore_di": ore_di, "rows": rows,
                    "unlocked_bits": w.stats.unlocked.count_ones(),
                    "stats_sum": w.stats.stats.iter().sum::<u64>(),
                    "stat_values": w.stats.stats.iter().take(64).collect::<Vec<_>>(),
                    "unlocked_mask": w.stats.unlocked,
                    "rows_truncated": ore_di > 32,
                    "stats_nonzero": w.stats.stats.iter().filter(|v| **v != 0).count(),
                    "unlocked_count": w.stats.unlocked.count_ones(),
                    "stats_max": w.stats.stats.iter().copied().max().unwrap_or(0),
                    "unlocked_indices": (0..64u32).filter(|i| w.stats.unlocked >> i & 1 == 1).collect::<Vec<_>>(),
                    "stat_count": crate::world::stats::Stat::COUNT,
                    "advancement_count": crate::world::stats::advancements::table().len()}))
            }
            Request::AdvancementProbe { id } => {
                let table = crate::world::stats::advancements::table();
                let level = w.progression.level();
                let ids: Vec<&str> = table.iter().enumerate()
                    .filter(|(i, _)| *i < 64 && w.stats.unlocked >> *i & 1 == 1)
                    .map(|(_, a)| a.id.as_str()).collect();
                let idx = id.as_deref().and_then(crate::world::stats::advancements::index_of);
                let one = idx.and_then(|i| table.get(i).map(|a| (i, a)));
                let (progress, target) = one.map_or((0, 0), |(_, a)| a.trigger.progress(&w.stats, level));
                Ok(json!({"level": level, "xp": w.progression.xp,
                    "unlocked_count": w.stats.unlocked.count_ones(), "total": table.len(),
                    "unlocked_reward_xp_total": table.iter().enumerate()
                        .filter(|(i, _)| *i < 64 && w.stats.unlocked >> *i & 1 == 1)
                        .map(|(_, a)| u64::from(a.reward_xp)).sum::<u64>(),
                    "locked_count": table.len().saturating_sub(w.stats.unlocked.count_ones() as usize),
                    "table_exceeds_mask": table.len() > 64,
                    "met_locked_count": table.iter().enumerate()
                        .filter(|(i, a)| *i < 64 && w.stats.unlocked >> *i & 1 == 0 && a.trigger.met(&w.stats, level)).count(),
                    "all_unlocked": !table.is_empty() && table.len() <= 64
                        && w.stats.unlocked.count_ones() as usize == table.len(),
                    "first_locked_id": table.iter().enumerate()
                        .find(|(i, _)| *i < 64 && w.stats.unlocked >> *i & 1 == 0).map(|(_, a)| a.id.as_str()),
                    "first_met_locked_id": table.iter().enumerate()
                        .find(|(i, a)| *i < 64 && w.stats.unlocked >> *i & 1 == 0 && a.trigger.met(&w.stats, level))
                        .map(|(_, a)| a.id.as_str()),
                    "met_locked_reward_xp_total": table.iter().enumerate()
                        .filter(|(i, a)| *i < 64 && w.stats.unlocked >> *i & 1 == 0 && a.trigger.met(&w.stats, level))
                        .map(|(_, a)| u64::from(a.reward_xp)).sum::<u64>(),
                    "unlocked_ids": ids, "id": id, "found": one.is_some(),
                    "met": one.is_some_and(|(_, a)| a.trigger.met(&w.stats, level)),
                    "progress": progress, "target": target,
                    "reward_xp": one.map_or(0, |(_, a)| a.reward_xp),
                    "unlocked": one.is_some_and(|(i, _)| i < 64 && w.stats.unlocked >> i & 1 == 1)}))
            }
            Request::StatsProbe { window } => {
                let hour = window.as_deref() == Some("hour");
                let (starved, blocked, kind, ticks) = w.factory.stats.stall_readout(hour);
                let (s, span) = w.factory.stats.window(hour);
                Ok(json!({"window": if hour { "hour" } else { "minute" }, "starved": starved,
                    "charged": s.charged, "discharged": s.discharged, "converted": s.converted, "span": span,
                    "blocked": blocked, "worst_kind": kind, "worst_ticks": ticks,
                    "generated": s.generated, "drawn": s.drawn, "delivered": s.delivered,
                    "leaked": s.leaked, "kits": s.kits}))
            }
            Request::RiderProbe { pos, add_kind } => {
                let mut added = None;
                if let (Some(p), Some(name)) = (pos, add_kind.as_deref()) {
                    let k = machine::kind_named(name).ok_or(format!("Unknown machine kind {name}; see machine_kinds"))?;
                    added = Some(w.factory.add_rider(glam::IVec3::from_array(p), k));
                }
                let f = &w.factory;
                let key = match pos {
                    Some(p) => Some(glam::IVec3::from_array(p)),
                    None => f.riders.keys().copied().min_by_key(|k| k.to_array()),
                };
                let kind = key.and_then(|k| f.rider_kind(k));
                let mut list: Vec<_> = f.riders.iter().map(|(p, n)| (p.to_array(), format!("{:?}", n.kind), (n.input.iter().sum::<u32>(), n.output.iter().sum::<u32>()))).collect();
                list.sort();
                let riders: Vec<_> = list.into_iter().take(16).map(|(p, k, (inp, out))| json!({"pos": p, "kind": k,
                    "input_total": inp, "output_total": out,
                    "primary": f.nodes.get(&glam::IVec3::from_array(p)).map(|n| format!("{:?}", n.kind))})).collect();
                Ok(json!({"riders": riders, "added": added, "found": kind.is_some(), "pos": key.map(|k| k.to_array()),
                    "kind": kind.map(|k| format!("{k:?}")), "rider_count": f.riders.len(), "riders_truncated": f.riders.len() > 16,
                    "primary_kind": key.and_then(|k| f.nodes.get(&k)).map(|n| format!("{:?}", n.kind))}))
            }
            Request::FreightProbe { couple, hitch } => {
                let coupled_now = if couple { crate::world::farming::freight::couple(w) } else { false };
                let hitch_result = hitch.map(|c| {
                    let eye = player.eye(w.voxel_scale);
                    match crate::world::farming::freight::hitch(w, c, eye) {
                        Ok(()) => json!({"ok": true}),
                        Err(e) => json!({"ok": false, "error": e}),
                    }
                });
                let (attachment, seed_stock, coupled, cargo, progress, market) = crate::world::farming::freight::snapshot(w);
                Ok(json!({"attachment": attachment, "seed_stock": seed_stock, "coupled": coupled,
                    "cargo": cargo, "progress": progress, "market": market, "coupled_now": coupled_now, "hitch": hitch_result,
                    "automation_on": w.rules.systems.enabled("automation")}))
            }
            Request::OrbitalHookCargo { set } => {
                use world::orbital::{dynamics, skyhook};
                if let Some(on) = set { dynamics::set_all_hook_cargo(on); }
                let hooks: Vec<_> = skyhook::Size::ALL.iter().map(|&s| json!({
                    "size": s.name(), "cargo": dynamics::has_cargo(s),
                    "width_m": dynamics::hook_width_m(s), "hub_mass_kg": dynamics::hook_hub_mass_kg(s)})).collect();
                Ok(json!({"all_hook_cargo": dynamics::all_hook_cargo(), "hooks": hooks}))
            }
            Request::CrewProbe { summon } => {
                let summoned = if summon.unwrap_or(false) {
                    let eye = player.eye(w.voxel_scale);
                    Some(match crate::world::farming::jobs::crew::summon_spirits(w, eye) {
                        Ok(n) => json!({"ok": true, "count": n}),
                        Err(e) => json!({"ok": false, "error": e}),
                    })
                } else { None };
                let mut v = crate::world::farming::jobs::crew::probe(w);
                if let (Some(s), Some(o)) = (summoned, v.as_object_mut()) { o.insert("summoned".into(), s); }
                Ok(v)
            }
            Request::PlaneProbe { plane, x, y, z } => {
                use engine_sim::{Plane, PlaneStore};
                let p = plane.as_deref().and_then(Plane::from_name).unwrap_or(Plane::Aspect);
                let (x, y, z) = (x.unwrap_or(0), y.unwrap_or(0), z.unwrap_or(0));
                let (brick, _) = engine_sim::PlaneManager::locate(x, y, z);
                let pm = &w.planes;
                let mut st = PlaneStore::new(1 << 20);
                let absent = !st.mask(7).has(Plane::Mana);
                let alloc_ok = st.ensure(7, Plane::Mana).is_ok();
                let present = alloc_ok && st.mask(7).has(Plane::Mana);
                st.release(7, Plane::Mana);
                let released = !st.mask(7).has(Plane::Mana) && st.bytes_used() == 0;
                let mut tiny = PlaneStore::new(0);
                let over_budget_refused = tiny.ensure(7, Plane::Mana).is_err() && tiny.bytes_used() == 0;
                let mut twice = PlaneStore::new(1 << 20);
                let first_ok = twice.ensure(3, Plane::Mana).is_ok();
                let b1 = twice.bytes_used();
                let second_ok = twice.ensure(3, Plane::Mana).is_ok();
                let ensure_idempotent = first_ok && second_ok && twice.bytes_used() == b1;
                twice.release(3, Plane::Mana);
                twice.release(3, Plane::Mana);
                let release_idempotent = twice.bytes_used() == 0 && !twice.mask(3).has(Plane::Mana);
                let mut empty = PlaneStore::new(1 << 20);
                empty.release(9, Plane::Mana);
                let release_absent_noop = empty.bytes_used() == 0 && !empty.mask(9).has(Plane::Mana);
                let mut zero = PlaneStore::new(0);
                let zero_budget_refused = zero.ensure(1, Plane::Mana).is_err() && zero.bytes_used() == 0;
                let mut two = PlaneStore::new(1 << 20);
                let two_ok = two.ensure(5, Plane::Mana).is_ok() && two.ensure(5, Plane::Aspect).is_ok();
                two.release(5, Plane::Mana);
                let planes_independent = two_ok && !two.mask(5).has(Plane::Mana) && two.mask(5).has(Plane::Aspect);
                two.release(5, Plane::Aspect);
                let all_released = two.bytes_used() == 0 && two.mask(5).0 == 0;
                let mut bw = PlaneStore::new(1 << 20);
                let bw_ok = bw.ensure(2, Plane::Mana).is_ok() && bw.ensure(4, Plane::Mana).is_ok() && bw.ensure(4, Plane::Aspect).is_ok();
                let bricks_with_counts = bw_ok && bw.bricks_with(Plane::Mana).count() == 2 && bw.bricks_with(Plane::Aspect).count() == 1;
                Ok(json!({"selftest_bricks_with_counts":bricks_with_counts,"selftest_all_released":all_released,"selftest_planes_independent":planes_independent,"selftest_zero_budget_refused":zero_budget_refused,"selftest_release_absent_noop":release_absent_noop,"selftest_release_idempotent":release_idempotent,"selftest_ensure_idempotent":ensure_idempotent,"selftest_over_budget_refused":over_budget_refused,"plane":format!("{p:?}"),"enabled":pm.enabled,"rule_count":pm.rule_count(),
                    "bytes_used":pm.store.bytes_used(),"budget_bytes":pm.budget_bytes(),"plane_count":Plane::COUNT,
                    "brick_mask":pm.store.mask(brick).0,"plane_present":pm.store.mask(brick).has(p),
                    "brick_count":pm.store.bricks_with(p).count(),"value":pm.sample_at(x, y, z, p),
                    "selftest_absent_before":absent,"selftest_present_after":present,"selftest_released":released}))
            }
            Request::UnitBudgetProbe { quota, spent } => {
                use engine_core::time as t;
                let q = quota.unwrap_or(512) as usize;
                let s = spent.unwrap_or(0) as usize;
                let b = t::UnitBudget { quota: q };
                Ok(json!({"quota": q, "spent": s, "has_units": b.has_units(s), "has_units_next": b.has_units(s.saturating_add(1)),
                    "zero_quota_has_units": t::UnitBudget::default().has_units(0),
                    "unbounded_has_time": t::Budget::UNBOUNDED.has_time(),
                    "unbounded_child_has_time": t::Budget::UNBOUNDED.child(std::time::Duration::ZERO).has_time(),
                    "default_quota": t::UnitBudget::default().quota}))
            }
            Request::ChunkPace { budget_ns, peers, queued, batches, chunks, nanos } => {
                use engine_netcode::chunk_pace as cp;
                let mut pace = cp::ChunkPace::default();
                for _ in 0..batches.unwrap_or(0).min(10_000) { pace.record(chunks.unwrap_or(8), nanos.unwrap_or(2_000_000).saturating_mul(u64::from(chunks.unwrap_or(8)))); }
                let want = pace.desired(budget_ns.unwrap_or(7_000_000));
                let mut sender = cp::ChunkSender::default();
                let interval = sender.interval(queued.unwrap_or(100) as usize);
                let second = sender.interval(queued.unwrap_or(100) as usize);
                let (_, unacked, max_unacked) = sender.snapshot();
                let rule = cp::WindowRule { base: 1, max: 8, total_cap: 32 };
                let window = cp::window(&rule, peers.unwrap_or(1), want);
                Ok(json!({"avg_ns_per_chunk": pace.ns_per_chunk().round(), "desired": want, "interval": interval,
                    "window": window, "unacked": unacked, "max_unacked": max_unacked, "second_interval": second,
                    "window_rule_default": cp::window(&cp::WindowRule::default(), peers.unwrap_or(1), want)}))
            }
            Request::IdentityProbe { secret_byte } => {
                use engine_net::identity as id;
                let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
                let key = id::PlayerKey::from_bytes([secret_byte.unwrap_or(7); 32]);
                let other = id::PlayerKey::from_bytes([secret_byte.unwrap_or(7).wrapping_add(1); 32]);
                let public = key.public();
                let world = engine_net::protocol::WorldIdentity { seed: 1, generator: 1, cell_mm: 100, content: [0; 32] };
                let (c1, c2) = ([1u8; 32], [2u8; 32]);
                let sig = key.sign_introduce(&c1, &world);
                let auth = id::PlayerKey::from_bytes([99; 32]);
                let policy = id::AccountPolicy { authority: auth.public(), require_cert: true };
                let account = id::AccountId([5; 32]);
                let cert = id::issue_cert(&auth, account, public, 1, 10, 20);
                let got = id::verify_cert(&policy, &cert, &public, 15);
                Ok(json!({"fingerprint": key.fingerprint(), "public_hex": hex(&public),
                    "is_fingerprint": id::is_fingerprint(&key.fingerprint()),
                    "verify_ok": id::verify_introduce(&public, &c1, &world, &sig),
                    "verify_other_challenge": id::verify_introduce(&public, &c2, &world, &sig),
                    "account_id": got.map(|a| hex(&a.0)),
                    "cert_present": true, "policy_present": true, "cert_ok": got == Some(account),
                    "cert_expired_ok": id::verify_cert(&policy, &cert, &public, 21).is_some(),
                    "cert_wrong_key_ok": id::verify_cert(&policy, &cert, &other.public(), 15).is_some()}))
            }
            Request::OrbitalReceiverProbe {} => {
                let v = crate::world::orbital::receiver::view(w, clock, player);
                let r = &w.orbital.receiver;
                Ok(json!({"placed": r.anchor.is_some(), "intact": crate::world::orbital::receiver::intact(w),
                    "stage": r.stage, "due": r.due(), "cargo_ready": v.cargo_ready, "status": v.status,
                    "recovery_status": v.recovery_status, "shipment_spent": v.shipment_spent,
                    "recovery_spent": v.recovery_spent, "can_order": v.can_order,
                    "can_collect": v.can_collect, "can_deploy": v.can_deploy,
                    "mark_spent_env": std::env::var("VOXEL_MARK_SPENT_RECEIVER").is_ok_and(|v| v == "1")}))
            }
            Request::SkyhookDynamics {} => {
                let d = &w.orbital.dynamics;
                let rows: Vec<serde_json::Value> = d.line_report(w.seed, d.time_seconds().unwrap_or(0.0)).iter()
                    .map(|r| json!({"size": format!("{:?}", r.hook.size), "nodes": r.nodes,
                        "tip": [r.tip.x, r.tip.y, r.tip.z], "max_stretch_ratio": r.max_stretch_ratio})).collect();
                let contacts: Vec<serde_json::Value> = world::orbital::skyhook::physical_contacts(w.seed, clock, player.pos, d).iter()
                    .map(|c| json!({"size": format!("{:?}", c.hook.size), "tip": [c.tip.x, c.tip.y, c.tip.z],
                        "tip_altitude_m": c.tip_altitude_m, "hub_elevation_deg": c.hub_elevation_deg,
                        "next_port_cusp_s": c.next_port_cusp_s})).collect();
                Ok(json!({"count": rows.len(), "hooks": rows, "contacts": contacts}))
            }
            Request::FixedPosProbe { pos, origin, delta } => {
                let origin = origin.unwrap_or([0, 0, 0]);
                let p = pos.unwrap_or([0.0; 3]);
                if p.iter().any(|v| !v.is_finite()) {
                    return Err("pos must be finite".to_string());
                }
                let mut f = engine_core::coords::ChunkFixedPos::from_world_f64(p);
                if let Some(d) = delta {
                    if d.iter().any(|v| !v.is_finite()) {
                        return Err("delta must be finite".to_string());
                    }
                    f.add_vec3(glam::Vec3::from_array(d));
                }
                let unit = engine_core::coords::FIXED_UNITS_PER_VOXEL as f64;
                let local: Vec<f64> = f.off.iter().map(|o| *o as f64 / unit).collect();
                Ok(json!({"chunk": f.chunk, "off": f.off, "local": local,
                    "round_trip": f.to_world_f64(),
                    "round_trip_err": f.to_world_f64().iter().zip(p.iter()).map(|(a, b)| (a - b).abs()).fold(0.0f64, f64::max),
                    "rel_to_origin_chunk": f.to_vec3_rel(origin).to_array()}))
            }
            Request::StationProbe { ticks } => {
                let enabled = crate::world::orbital::modules::enabled();
                match crate::world::orbital::modules::load() {
                    Ok(mut c) => {
                        for _ in 0..ticks.unwrap_or(0).min(100_000) { c.graph.tick_pressure(c.leak); }
                        Ok(json!({"enabled": enabled, "loaded": true, "modules": c.graph.modules.len(),
                            "joints": c.graph.joint_count(), "lowest_pressure": c.graph.lowest_pressure(),
                            "leak": c.leak, "divider": c.divider}))
                    }
                    Err(e) => Ok(json!({"enabled": enabled, "loaded": false, "error": e})),
                }
            }
            Request::ZoneLayerProbe {} => {
                let (stockpile, zs) = w.farming.zone_report();
                let zones: Vec<_> = zs.iter().take(8).map(|(id, min, max, priority, filter)| {
                    json!({"id": id, "min": min, "max": max, "priority": priority, "filter": filter})
                }).collect();
                Ok(json!({"empty": zs.is_empty(), "count": zs.len(), "max_zones": 8, "stockpile": stockpile, "zones": zones}))
            }
            Request::FieldProbe { row } => {
                let rows = &*crate::world::field::FIELDS;
                let r = row.unwrap_or(0);
                Ok(match rows.get(r) {
                    Some(d) => json!({"found": true, "rows_loaded": rows.len(), "row": r, "id": d.id,
                        "cells": crate::world::field::cells(d.shape, glam::IVec3::ZERO, 0).len(),
                        "cost_mj": crate::world::field::cost_mj(d), "period": d.period,
                        "shape": format!("{:?}", d.shape)}),
                    None => json!({"found": false, "rows_loaded": rows.len(), "row": r}),
                })
            }
            Request::GoalGiver { id, row } => {
                let rows = &*crate::world::goals::GOALS;
                let givers = rows.iter().filter(|g| g.giver.is_some()).count();
                let at = match &id {
                    Some(id) => rows.iter().position(|g| &g.id == id),
                    None => Some(row.unwrap_or(0)),
                };
                Ok(match at.and_then(|i| rows.get(i).map(|g| (i, g))) {
                    Some((i, g)) => json!({"found": true, "rows_loaded": rows.len(), "row": i, "id": g.id,
                        "title": g.title, "giver": g.giver, "has_giver": g.giver.is_some(),
                        "done": w.goals.completed.contains(&g.id), "givers": givers}),
                    None => json!({"found": false, "rows_loaded": rows.len(), "givers": givers}),
                })
            }
            Request::QuarterProbe {} =>Ok(match w.farming.quarter_state() {
                Some(q) => json!({"found": true, "completed": q.completed, "residents": q.residents,
                    "housing_demand": q.housing_demand, "lot_count": q.lots.len(),
                    "occupied_lots": q.lots.iter().filter(|l| l.occupied).count(),
                    "market_cover_lots": q.lots.iter().filter(|l| l.market_cover).count(),
                    "frontage_lots": q.lots.iter().filter(|l| l.frontage).count(),
                    "roof_access_lots": q.lots.iter().filter(|l| l.roof_access).count(),
                    "max_complexity": q.lots.iter().map(|l| l.complexity).max().unwrap_or(0),
                    "traditions": q.lots.iter().map(|l| l.tradition).collect::<std::collections::BTreeSet<_>>().len(),
                    "has_frontier": q.frontier.is_some(),
                    "has_layout": q.layout.is_some(), "status": q.status,
                    "lots": q.lots.iter().map(|l| json!({"tradition": l.tradition, "complexity": l.complexity,
                        "layer": l.layer, "occupied": l.occupied, "market_cover": l.market_cover,
                        "frontage": l.frontage, "variant": l.variant, "roof_access": l.roof_access})).collect::<Vec<_>>(),
                    "cultures": crate::world::farming::jobs::quarter::traditions().map(|rows| {
                        let used: std::collections::BTreeSet<usize> = q.lots.iter().map(|l| l.tradition).collect();
                        used.into_iter().filter_map(|i| rows.get(i)).map(|t| {
                            let n = q.lots.iter().filter(|l| rows.get(l.tradition).is_some_and(|r| r.name == t.name)).count() as u32;
                            json!({"name": t.name, "lots": n,
                                "needs": crate::world::farming::jobs::quarter::culture_demand(t, q.residents as u32).into_iter().map(|(i, c)| json!({"item": i, "per_day": c})).collect::<Vec<_>>(),
                                "offers": t.offers.iter().map(|g| g.item.clone()).collect::<Vec<_>>(),
                                "balance": crate::world::farming::jobs::quarter::culture_balance(t, q.residents as u32)})
                        }).collect::<Vec<_>>()
                    }).unwrap_or_default(),
                    "culture_count": q.lots.iter().map(|l| l.tradition).collect::<std::collections::BTreeSet<_>>().len(),
                    "needs_total": crate::world::farming::jobs::quarter::traditions().map(|rows| {
                        let used: std::collections::BTreeSet<usize> = q.lots.iter().map(|l| l.tradition).collect();
                        used.into_iter().filter_map(|i| rows.get(i))
                            .map(|t| crate::world::farming::jobs::quarter::culture_demand(t, q.residents as u32).len()).sum::<usize>()
                    }).unwrap_or(0),
                    "offers_total": crate::world::farming::jobs::quarter::traditions().map(|rows| {
                        let used: std::collections::BTreeSet<usize> = q.lots.iter().map(|l| l.tradition).collect();
                        used.into_iter().filter_map(|i| rows.get(i)).map(|t| t.offers.len()).sum::<usize>()
                    }).unwrap_or(0),
                    "vacant_lots": q.lots.iter().filter(|l| !l.occupied).count(),
                    "occupied_lots": q.lots.iter().filter(|l| l.occupied).count(),
                    "paused": q.paused, "origin": q.origin}),
                None => json!({"found": false}),
            }),
            Request::MiningProbe { pos, tool } => {
                let p = pos.unwrap_or([0, 40, 0]);
                let block = w.get(glam::IVec3::new(p[0], p[1], p[2]));
                let held = tool.map(crate::world::inventory::Item::Tool);
                let t = crate::world::mining::tool_for_world(w, held);
                let b = crate::world::mining::survival_break_in(w, block, t);
                let (class, tier) = crate::world::mining::requirement(block);
                Ok(json!({"pos": p, "block": format!("{:?}", block),
                    "tool_class": t.class.map(|c| format!("{:?}", c)),
                    "tool_tier": t.tier,
                    "required_class": format!("{:?}", class), "required_tier": tier,
                    "break_seconds": b.seconds, "drops": b.drops,
                    "mining_factor": w.progression.effects.mining_factor(),
                    "auto_repair_max": w.adventure.tool_bank.iter()
                        .map(|t| engine_tools::modifiers::stat(t, "auto_repair", 0.0)).fold(0.0f32, f32::max),
                    "auto_repair_rows": engine_tools::modifiers::ROWS.iter()
                        .filter(|r| r.effects.iter().any(|e| e.stat == "auto_repair")).count(),
                    "modifier_rows": engine_tools::modifiers::ROWS.len(),
                    "tool_bank_len": w.adventure.tool_bank.len(),
                    "tier_sufficient": t.tier >= tier,
                    "has_drops": b.drops,
                    "class_matches": t.class.map(|c| format!("{:?}", c)) == Some(format!("{:?}", class)),
                    "instant_break": b.seconds <= 0.0,
                    "break_ticks": (b.seconds * 120.0).ceil()}))
            }
            Request::PlotProbe { pos, harvester, plant } => {
                let pos = pos.or(plant.map(|_| [0, 40, 0]));
                if let (Some(crop), Some(p)) = (plant, pos) {
                    if crate::world::farming::table::get(crop).is_some() {
                        let clock = w.farming.clock;
                        w.farming.plots.insert((p[0], p[1], p[2]), crate::world::farming::Plot::new(crop, clock));
                    }
                }
                let feed = harvester.map(|h| {
                    let at = glam::IVec3::new(h[0], h[1], h[2]);
                    let chest = [glam::IVec3::X, glam::IVec3::NEG_X, glam::IVec3::Z, glam::IVec3::NEG_Z, glam::IVec3::Y, glam::IVec3::NEG_Y]
                        .into_iter().map(|d| at + d).find(|&q| w.get(q).chest_tier().is_some());
                    let adjacent = [glam::IVec3::X, glam::IVec3::NEG_X, glam::IVec3::Z, glam::IVec3::NEG_Z, glam::IVec3::Y, glam::IVec3::NEG_Y]
                        .into_iter().filter(|&d| w.get(at + d).chest_tier().is_some()).count();
                    json!({"automation_on": w.rules.systems.enabled("automation"),
                        "block": format!("{:?}", w.get(at)),
                        "chest": chest.map(|c| [c.x, c.y, c.z]),
                        "chest_tier": chest.and_then(|c| w.get(c).chest_tier()).map(|t| format!("{:?}", t)),
                        "adjacent_chests": adjacent,
                        "plots_within_4": w.farming.plots.keys()
                            .filter(|k| (k.0 - at.x).abs() <= 4 && (k.1 - at.y).abs() <= 4 && (k.2 - at.z).abs() <= 4).count(),
                        "ripe_within_4": w.farming.plots.keys()
                            .filter(|k| (k.0 - at.x).abs() <= 4 && (k.1 - at.y).abs() <= 4 && (k.2 - at.z).abs() <= 4)
                            .filter(|k| crate::world::farming::harvester::growth_query(w, glam::IVec3::new(k.0, k.1, k.2)).is_some()).count(),
                        "dropped": w.inventory.dropped.len()})
                });
                let plots = &w.farming.plots;
                let found = match pos {
                    Some(p) => plots.get_key_value(&(p[0], p[1], p[2])),
                    None => plots.iter().next(),
                };
                let clock = w.farming.clock;
                let reading = found.and_then(|(k, _)| crate::world::farming::agronomy::read(w, glam::IVec3::new(k.0, k.1, k.2), None));
                Ok(json!({"found": found.is_some(), "pos": found.map(|(k, _)| [k.0, k.1, k.2]),
                    "stalled": reading.map(|r| r.stalled), "ready": reading.map(|r| r.ready),
                    "limit": reading.and_then(|r| r.limit).map(|l| format!("{:?}", l)),
                    "eta_days": reading.and_then(|r| r.eta_days),
                    "growth": reading.map(|r| r.growth),
                    "moisture": reading.map(|r| format!("{:?}", r.soil.moisture)),
                    "tilled": reading.map(|r| r.soil.tilled),
                    "crop_climate_on": w.rules.systems.enabled("crop_climate"),
                    "crop": found.map(|(_, p)| p.crop), "stage": found.map(|(_, p)| p.stage),
                    "age_ticks": found.map(|(_, p)| clock.saturating_sub(p.planted)),
                    "rolled": found.map(|(_, p)| p.rolled),
                    "plot_count": plots.len(), "clock": clock, "feed": feed,
                    "ripe_total": plots.keys().take(4096)
                        .filter(|k| crate::world::farming::harvester::growth_query(w, glam::IVec3::new(k.0, k.1, k.2)).is_some()).count(),
                    "harvestable": found.map(|(k, _)| {
                        crate::world::farming::harvester::growth_query(w, glam::IVec3::new(k.0, k.1, k.2))
                            .map(|(_, s, cells, after)| json!({"count": s.count, "cells": cells.len(), "after": format!("{:?}", after)}))
                    })}))
            }
            Request::TrainProbe { stops, dwell, ticks, collapse, rerail, blocked, rival_station } => {
                use crate::world::factory::train::{Phase, Reservations, Stop, Train};
                let d = dwell.unwrap_or(2).min(1000);
                let schedule: Vec<Stop> = stops.unwrap_or_else(|| vec![1, 2]).into_iter().take(16)
                    .map(|station| Stop { station, dwell_ticks: d }).collect();
                let mut t = Train { id: 1, schedule, next: 0, phase: Phase::Travelling };
                let mut res = Reservations::default();
                if let Some(s) = rival_station { res.try_hold(s, 99); }
                if !collapse.unwrap_or(false) { t.arrive(); }
                let mut finished = Vec::new();
                for i in 0..ticks.unwrap_or(0).min(10_000) {
                    if let Some(s) = t.step_with_rails(&mut res, collapse.unwrap_or(false) && i == 0, blocked.unwrap_or(false)) {
                        finished.push(s);
                    }
                }
                if rerail.unwrap_or(false) { t.rerail(); }
                Ok(json!({"phase": format!("{:?}", t.phase), "derailed": t.phase == Phase::Derailed,
                    "stop": t.schedule.get(t.next).map(|s| s.station), "next": t.next,
                    "reserved": res.0.iter().map(|(s, h)| json!([s, h])).collect::<Vec<_>>(),
                    "schedule_len": t.schedule.len(), "finished_count": finished.len(),
                    "dwell_left": match t.phase { Phase::Dwelling(n) => Some(n), _ => None },
                    "waiting": t.phase == Phase::Waiting, "train_id": t.id,
                    "schedule": t.schedule.iter().map(|s| json!([s.station, s.dwell_ticks])).collect::<Vec<_>>(),
                    "reservation_count": res.0.len(), "ticks_run": ticks.unwrap_or(0).min(10_000),
                    "holds_reservation": res.0.iter().any(|(_, h)| *h == t.id),
                    "next_station_holder": t.schedule.get(t.next).and_then(|s| res.0.iter().find(|(st, _)| **st == s.station).map(|(_, h)| *h)),
                    "finished_at": finished}))
            }
            Request::ScriptProbe { src } => {
                use crate::world::factory::script;
                let lim = script::limits();
                let parsed = src.as_deref().map(script::parse_text);
                let scripts: Vec<_> = w.factory.scripts.iter().take(16).map(|s| json!({
                    "origin": s.origin, "nodes": s.program.code.len(), "ticks": s.ticks,
                    "requests": s.requests, "fault": s.vm.fault.map(|f| format!("{f:?}"))})).collect();
                Ok(json!({"limits_loaded": lim.is_some(),
                    "max_installed": lim.map(|l| l.max_installed),
                    "fuel_per_tick": lim.map(|l| l.fuel_per_tick),
                    "max_run_ticks": lim.map(|l| l.max_run_ticks),
                    "reach_cells": lim.map(|l| l.reach_cells),
                    "max_src_bytes": lim.map(|l| l.max_src_bytes),
                    "max_actions_per_tick": lim.map(|l| l.max_actions_per_tick),
                    "max_expr_depth": lim.map(|l| l.max_expr_depth),
                    "max_stmts": lim.map(|l| l.max_stmts),
                    "installed": w.factory.scripts.len(),
                    "parse_ok": parsed.as_ref().map(|r| r.is_ok()),
                    "parse_nodes": parsed.as_ref().and_then(|r| r.as_ref().ok()).map(|p| p.code.len()),
                    "scripts": scripts}))
            }
            Request::PulseProbe {} =>Ok(json!({"pulse_edges": w.factory.pulse_edges})),
            Request::BoilerProbe { pos } => {
                use crate::world::factory::industry::boiler;
                let nodes = &w.factory.nodes;
                let key = match pos {
                    Some(p) => Some(glam::IVec3::from_array(p)),
                    None => nodes.iter().filter(|(_, n)| boiler::active(n)).map(|(k, _)| *k).min_by_key(|k| k.to_array()),
                };
                match key.and_then(|k| nodes.get(&k).map(|n| (k, n))) {
                    Some((k, n)) => {
                        let mut v = boiler::probe(n);
                        v["found"] = json!(true);
                        v["pos"] = json!(k.to_array());
                        Ok(v)
                    }
                    None => Ok(json!({"found": false, "active": false})),
                }
            }
            Request::MultiblockProbe { pos } => {
                use crate::world::factory::{multiblock, Kind};
                let nodes = &w.factory.nodes;
                let is_ctl = |k: Kind| matches!(k, Kind::CokeOven | Kind::BlastFurnace);
                let controllers = nodes.values().filter(|n| is_ctl(n.kind)).count();
                let key = match pos {
                    Some(p) => Some(glam::IVec3::from_array(p)),
                    None => nodes.iter().filter(|(_, n)| is_ctl(n.kind)).map(|(k, _)| *k).min_by_key(|k| k.to_array()),
                };
                match key.and_then(|k| nodes.get(&k).filter(|n| is_ctl(n.kind)).map(|n| (k, n))) {
                    Some((k, n)) => Ok(json!({"found": true, "pos": k.to_array(), "kind": format!("{:?}", n.kind),
                        "formed": n.formed, "mode": n.mode, "temperature": multiblock::temperature(n),
                        "working_temperature": multiblock::working_temperature(n.kind, n.mode as u32),
                        "controllers": controllers})),
                    None => Ok(json!({"found": false, "controllers": controllers})),
                }
            }
            Request::RecipeProbe { pos } => {
                use crate::world::factory::recipes;
                let nodes = &w.factory.nodes;
                let name = |i: usize| engine_content::factory_resources::NAMES.get(i).map_or("?", |s| *s).to_string();
                let key = match pos {
                    Some(p) => Some(glam::IVec3::from_array(p)),
                    None => nodes.iter().filter(|(_, n)| recipes::missing_summary(n, name).is_some()).map(|(k, _)| *k).min_by_key(|k| k.to_array()),
                };
                match key.and_then(|k| nodes.get(&k).map(|n| (k, n))) {
                    Some((k, n)) => Ok(json!({"found": true, "pos": k.to_array(), "kind": format!("{:?}", n.kind),
                        "has_process": n.process().is_some(), "missing": recipes::missing_summary(n, name),
                        "recipe": n.recipe, "mode": n.mode,
                        "output_full": recipes::missing_summary(n, name).map_or(false, |m| m.contains("output full")),
                        "blocked": recipes::missing_summary(n, name).is_some(),
                        "status": format!("{}", n.status), "enabled": n.enabled,
                        "ticks": n.process().map(|p| p.ticks), "power": n.process().map(|p| p.power),
                        "output_name": n.process().map(|p| name(p.output.0)),
                        "output_amount": n.process().map(|p| p.output.1)})),
                    None => Ok(json!({"found": false, "node_count": nodes.len(),
                        "process_nodes": nodes.values().filter(|n| n.process().is_some()).count(),
                        "missing_nodes": nodes.values().filter(|n| recipes::missing_summary(n, name).is_some()).count(),
                        "output_full_nodes": nodes.values().filter(|n| recipes::missing_summary(n, name).map_or(false, |m| m.contains("output full"))).count(),
                        "disabled_process_nodes": nodes.values().filter(|n| n.process().is_some() && !n.enabled).count()})),
                }
            }
            Request::PortableProbe { pos } => {
                use crate::world::factory::portable::PowerKit;
                let nodes = &w.factory.nodes;
                let key = match pos {
                    Some(p) => Some(glam::IVec3::from_array(p)),
                    None => nodes.iter().filter(|(_, n)| PowerKit::supports(n.kind)).map(|(k, _)| *k).min_by_key(|k| k.to_array()),
                };
                match key.and_then(|k| nodes.get(&k).map(|n| (k, n))) {
                    Some((k, n)) => Ok(match PowerKit::from_node(n) {
                        Ok(Some(kit)) => {
                            let (header, payload) = kit.encode();
                            json!({"found": true, "pos": k.to_array(), "packable": true, "kind": format!("{:?}", kit.kind),
                                "energy": kit.energy, "upgrade": kit.upgrade, "mode": kit.mode, "limit": kit.limit,
                                "is_tank": kit.is_tank(), "header": header, "payload": payload,
                                "roundtrip": PowerKit::decode(header, payload).ok() == Some(kit)})
                        }
                        Ok(None) => json!({"found": true, "pos": k.to_array(), "packable": false, "kind": format!("{:?}", n.kind)}),
                        Err(e) => json!({"found": true, "pos": k.to_array(), "packable": false, "error": format!("{e}")}),
                    }),
                    None => Ok(json!({"found": false})),
                }
            }
            Request::IsotopeProbe { pos } => {
                use crate::world::factory::isotope;
                let nodes = &w.factory.nodes;
                let separators = nodes.values().filter(|n| isotope::tank(n)).count();
                let row_count = isotope::table().rows.len();
                let key = match pos {
                    Some(p) => Some(glam::IVec3::from_array(p)),
                    None => nodes.iter().filter(|(_, n)| isotope::tank(n)).map(|(k, _)| *k).min_by_key(|k| k.to_array()),
                };
                match key.and_then(|k| nodes.get(&k).map(|n| (k, n))) {
                    Some((k, n)) => {
                        let row = isotope::table().rows.get(n.recipe.unwrap_or(0));
                        Ok(json!({"found": true, "pos": k.to_array(), "status": format!("{}", n.status),
                        "recipe": n.recipe, "mode": n.mode, "row_count": row_count, "separators": separators,
                        "energy": n.energy as f64, "enabled": n.enabled, "progress": n.progress, "kind": format!("{:?}", n.kind),
                        "is_separator": isotope::tank(n), "row_found": row.is_some(),
                        "total_separator_energy": nodes.values().filter(|n| isotope::tank(n)).map(|n| n.energy as f64).sum::<f64>(),
                        "row_name": row.map(|r| r.name.clone()), "row_ticks": row.map(|r| r.ticks),
                        "row_power": row.map(|r| r.power), "row_loss": row.map(|r| r.loss)}))
                    }
                    None => Ok(json!({"found": false, "row_count": row_count, "separators": separators,
                        "enabled_separators": nodes.values().filter(|n| isotope::tank(n) && n.enabled).count(),
                        "total_separator_energy": nodes.values().filter(|n| isotope::tank(n)).map(|n| n.energy as f64).sum::<f64>(),
                        "row_names": isotope::table().rows.iter().take(32).map(|r| r.name.clone()).collect::<Vec<_>>()})),
                }
            }
            Request::InductionProbe { pos, link_to, owner, frequency, want, bind } => {
                use crate::world::factory::Kind;
                let mut link = serde_json::Value::Null;
                if let (Some(src), Some(dst)) = (pos, link_to) {
                    if bind == Some(true) {
                        w.factory.bind_pylon(glam::IVec3::from_array(src), glam::IVec3::from_array(dst),
                            owner.unwrap_or(0), frequency.unwrap_or(0));
                    }
                    link = match w.factory.wireless_cell_link(
                        glam::IVec3::from_array(src), glam::IVec3::from_array(dst),
                        owner.unwrap_or(0), frequency.unwrap_or(0), want.unwrap_or(0),
                    ) {
                        Ok(t) => json!({"ok": true, "sent": t.sent, "delivered": t.delivered, "lost": t.lost}),
                        Err(e) => json!({"ok": false, "refusal": format!("{:?}", e)}),
                    };
                }
                let nodes = &w.factory.nodes;
                let formed_cells = nodes.values().filter(|n| n.kind == Kind::InductionCell && n.formed).count();
                let key = match pos {
                    Some(p) => Some(glam::IVec3::from_array(p)),
                    None => nodes.iter().filter(|(_, n)| n.kind == Kind::InductionCell && n.formed).map(|(k, _)| *k).min_by_key(|k| k.to_array()),
                };
                match key.and_then(|k| nodes.get(&k).map(|n| (k, n))) {
                    Some((k, n)) => Ok(json!({"found": true, "link": link, "pos": k.to_array(), "kind": format!("{:?}", n.kind),
                        "formed": n.formed, "energy": n.energy, "store_cap": n.store_cap, "store_rate": n.store_rate,
                        "pool": n.pool.map(|p| p.to_array()), "formed_cells": formed_cells,
                        "port_count": nodes.values().filter(|n| n.kind == Kind::InductionPort).count(),
                        "unformed_cells": nodes.values().filter(|n| n.kind == Kind::InductionCell && !n.formed).count(),
                        "total_cell_energy": nodes.values().filter(|n| n.kind == Kind::InductionCell).map(|n| n.energy as f64).sum::<f64>(),
                        "cell_count": nodes.values().filter(|n| n.kind == Kind::InductionCell).count()})),
                    None => Ok(json!({"found": false, "link": link, "formed_cells": formed_cells,
                        "port_count": nodes.values().filter(|n| n.kind == Kind::InductionPort).count(),
                        "unformed_cells": nodes.values().filter(|n| n.kind == Kind::InductionCell && !n.formed).count(),
                        "total_cell_energy": nodes.values().filter(|n| n.kind == Kind::InductionCell).map(|n| n.energy as f64).sum::<f64>(),
                        "cell_count": nodes.values().filter(|n| n.kind == Kind::InductionCell).count()})),
                }
            }
            Request::TurbineProbe { pos } => {
                use crate::world::factory::industry::turbine;
                let nodes = &w.factory.nodes;
                let key = match pos {
                    Some(p) => Some(glam::IVec3::from_array(p)),
                    None => nodes.iter().filter(|(_, n)| turbine::active(n)).map(|(k, _)| *k).min_by_key(|k| k.to_array()),
                };
                match key.and_then(|k| nodes.get(&k).map(|n| (k, n))) {
                    Some((k, n)) => {
                        let mut v = turbine::probe(n);
                        v["found"] = json!(true);
                        v["pos"] = json!(k.to_array());
                        Ok(v)
                    }
                    None => Ok(json!({"found": false, "active": false})),
                }
            }
            Request::GuideProbe { pos, size } => {
                use crate::world::factory::guide;
                let anchor = glam::IVec3::from_array(pos);
                let size = size.unwrap_or(3).clamp(1, 16);
                if !w.factory.nodes.contains_key(&anchor) {
                    Ok(json!({"found": false, "pos": pos}))
                } else {
                    let cells = guide::guide_cells(&w.factory, anchor, size);
                    let (formed, kind, found_n, needed_n) = w.factory.nodes.get(&anchor)
                        .map_or((false, String::new(), 0, 0), |n| (n.formed, n.kind.name().to_string(), n.structure.0, n.structure.1));
                    Ok(json!({"found": true, "pos": pos, "size": size,
                        "formed": formed, "kind": kind, "bricks_found": found_n, "bricks_needed": needed_n,
                        "status": guide::status(&w.factory, anchor, size),
                        "missing": cells.len(), "complete": cells.is_empty(),
                        "cells": cells.iter().take(64)
                            .map(|c| json!({"pos": c.pos.to_array(), "brick": format!("{:?}", c.brick)}))
                            .collect::<Vec<_>>()}))
                }
            }
            Request::TravelInspect { villager } => {
                let t = &w.travel;
                let rows: Vec<[u32; 2]> = t.used.iter()
                    .filter(|((v, _), _)| *v == villager)
                    .take(64)
                    .map(|((_, r), n)| [*r as u32, *n as u32])
                    .collect();
                Ok(json!({"villager": villager, "tier": t.tier(villager),
                    "trades_done": t.trades_done.get(&villager).copied().unwrap_or(0),
                    "rows_used": rows, "villagers_traded": t.trades_done.len(),
                    "guard_posts": t.guard_posts.len(),
                    "max_guards": world::travel::MAX_GUARDS,
                    "rows_used_count": rows.len(),
                    "no_guards": t.guard_posts.is_empty(),
                    "untraded": !t.trades_done.contains_key(&villager),
                    "no_rows_used": rows.is_empty(),
                    "has_trades_done": t.trades_done.get(&villager).copied().unwrap_or(0) > 0,
                    "guards_full": t.guard_posts.len() >= world::travel::MAX_GUARDS as usize}))
            }
            Request::RoutingProbe { mode, exhaust } => {
                let (accepts, passes) = crate::world::factory::industry::routing::duct_probe(mode, exhaust);
                Ok(json!({"mode": mode, "accepts": accepts, "passes": passes}))
            }
            Request::TurretProbe { from, ammo, hostile_only, candidates, ticks } => {
                use crate::world::factory::turret::{trial, Candidate, Filter};
                let cands: Vec<Candidate> = candidates.iter().take(64)
                    .map(|(id, p, hostile)| Candidate { id: *id, pos: glam::IVec3::from_array(*p), hostile: *hostile })
                    .collect();
                let filter = if hostile_only { Filter::HostileOnly } else { Filter::Any };
                match trial(glam::IVec3::from_array(from), ammo, filter, &cands, ticks.min(100_000)) {
                    Some((shots, left)) => Ok(json!({"shots": shots.len(),
                        "targets": shots.iter().take(64).map(|(_, id)| *id).collect::<Vec<_>>(),
                        "ammo_left": left, "first_tick": shots.first().map(|(t, _)| *t)})),
                    None => Err("turret.ron did not parse".to_string()),
                }
            }
            Request::LiftProbe { calls, pressure, obstructed, steps } => {
                use crate::world::factory::transit::Lift;
                let mut lift = Lift::default();
                for f in calls.iter().take(4) {
                    lift.call_to(*f);
                }
                let p = pressure.unwrap_or(10.0);
                let ob = obstructed.unwrap_or(false);
                let n = steps.unwrap_or(60).min(3600);
                let mut used = 0.0f32;
                let mut status = "Waiting for a call";
                for _ in 0..n {
                    let (u, s) = lift.step(1.0 / 20.0, p, ob);
                    used += u;
                    status = s;
                }
                Ok(json!({"pos": lift.pos, "call": lift.call, "status": status, "pressure_used": used, "steps": n,
                    "travel_seconds": Lift::TRAVEL_SECONDS}))
            }
            Request::TurtleProbe { tool } => {
                let (b, cost) = crate::world::factory::turtle::behaviour_for(tool.as_deref());
                let tools: Vec<&str> = crate::world::factory::turtle::table().upgrades.iter().map(|u| u.tool.as_str()).collect();
                let known = tool.as_deref().is_some_and(|t| tools.contains(&t));
                Ok(json!({"tool": tool, "behaviour": format!("{b:?}"), "step_cost": cost, "known": known, "tool_count": tools.len(), "known_tools": tools,
                    "upgrade_costs": crate::world::factory::turtle::table().upgrades.iter().map(|u| u.step_cost).collect::<Vec<u32>>(),
                    "upgrade_behaviours": crate::world::factory::turtle::table().upgrades.iter().map(|u| format!("{:?}", u.behaviour)).collect::<Vec<String>>(),
                    "base_cargo_slots": crate::world::factory::turtle::table().base_cargo_slots,
                    "felling_tools": crate::world::factory::turtle::table().upgrades.iter().filter(|u| format!("{:?}", u.behaviour) == "Felling").count(),
                    "mining_tools": crate::world::factory::turtle::table().upgrades.iter().filter(|u| format!("{:?}", u.behaviour) == "Mining").count()}))
            }
            Request::ExchangeProbe { offer, units, buys } => {
                let id = offer.as_deref().unwrap_or("mana_for_energy");
                let units = units.unwrap_or(1);
                let mut st = crate::world::factory::transmission::OfferState::default();
                let stock_before = crate::world::factory::transmission::exchange_stock_left(id, &st, 0);
                let (paid, received) = crate::world::factory::transmission::exchange_offer(id, units, &mut st, 0);
                let mut total_paid = paid;
                let mut total_received = received;
                for _ in 1..buys.unwrap_or(1).min(64) {
                    let (p, r) = crate::world::factory::transmission::exchange_offer(id, units, &mut st, 0);
                    total_paid = total_paid.saturating_add(p);
                    total_received = total_received.saturating_add(r);
                }
                let left = crate::world::factory::transmission::exchange_stock_left(id, &st, 0);
                let ids = crate::world::factory::transmission::exchange_offer_ids();
                Ok(json!({"offer": id, "units": units, "paid": paid, "received": received, "left_in_stock": left, "stock_before": stock_before,
                    "total_paid": total_paid, "total_received": total_received,
                    "buys_done": buys.unwrap_or(1).clamp(1, 64), "buys_capped": buys.unwrap_or(1) > 64,
                    "offer_count": ids.len(), "stock_per_unit_paid": if received > 0 { paid / received.max(1) } else { 0 },
                    "stock_exhausted": left == 0, "average_received_per_buy": total_received / buys.unwrap_or(1).clamp(1, 64) as u32, "average_paid_per_buy": total_paid / buys.unwrap_or(1).clamp(1, 64) as u32, "stock_used": stock_before.saturating_sub(left),
                    "known": ids.iter().any(|i| i == id), "offer_ids": ids}))
            }
            Request::TransmuteProbe { from, to, count } => {
                use crate::world::factory::transmute as tm;
                let rows = tm::load();
                let mut known = tm::Known::default();
                for r in &rows {
                    known.learn(&rows, &r.item);
                }
                let first = rows.first().map(|r| r.item.clone()).unwrap_or_default();
                let from = from.unwrap_or_else(|| first.clone());
                let to = to.unwrap_or(first);
                let count = count.unwrap_or(1);
                let res = tm::convert(&rows, &known, &from, &to, count);
                let val = |n: &str| rows.iter().find(|r| r.item == n).map(|r| r.value);
                // Round trip: converting back must never return more than was paid.
                let round_trip = res.and_then(|(made, _)| tm::convert(&rows, &known, &to, &from, made)).map(|r| r.0);
                let items: Vec<&str> = rows.iter().take(32).map(|r| r.item.as_str()).collect();
                Ok(json!({"rows": rows.len(), "from": from, "to": to, "count": count,
                    "made": res.map(|r| r.0), "leftover_value": res.map(|r| r.1),
                    "from_value": val(&from), "to_value": val(&to), "known": known.0.len(),
                    "round_trip_back": round_trip, "round_trip_profit": round_trip.map(|b| b > count),
                    "items": items}))
            }
            Request::VmProbe { fault_rollback, fault } => {
                use crate::world::factory::vm;
                let mut table = vm::table().clone();
                table.fault_rollback = fault_rollback.unwrap_or(table.fault_rollback);
                let mut code = vec![vm::Op::Push(7), vm::Op::Store(0), vm::Op::Drop];
                if fault.unwrap_or(false) { code.push(vm::Op::Drop); }
                let program = vm::Program { abi: vm::VM_ABI, code };
                let mut display = vm::Display::default();
                let steps = display.tick_counted(&table, &program, 0, 0, [0, 0]);
                Ok(json!({"fault": display.fault.map(|f| format!("{f:?}")), "locals0": display.vm.locals[0],
                    "rollback": table.fault_rollback, "steps": steps,
                    "abi": vm::VM_ABI, "max_steps": vm::MAX_STEPS, "locals_len": display.vm.locals.len(),
                    "program_len": program.code.len(), "faulted": display.fault.is_some(),
                    "default_rollback": vm::table().fault_rollback, "resume_pc": display.vm.pc,
                    "cells_lit": display.cells.iter().filter(|c| **c != 0).count(),
                    "locals_nonzero": display.vm.locals.iter().filter(|v| **v != 0).count(),
                    "cells_len": display.cells.len(), "validates": program.check(&table).is_ok(),
                    "max_locals": vm::MAX_LOCALS, "locals_max": display.vm.locals.iter().copied().max().map(i64::from).unwrap_or(0), "locals_sum": display.vm.locals.iter().map(|v| i64::from(*v)).sum::<i64>()}))
            }
            Request::BoilingProbe { celsius, pressure_pa } => Ok(crate::world::orbital::habitat::boiling_snapshot(celsius, pressure_pa)),
            Request::OrbitalChartBudget { on } => {
                if let Some(on) = on { crate::world::orbital::passes::set_deterministic_chart_budget(on); }
                let (deterministic, samples) = crate::world::orbital::passes::chart_budget_state();
                let (evaluated, deferred, mode) = crate::world::orbital::passes::pass_stats();
                Ok(json!({"deterministic":deterministic,"mode":mode,"samples_per_step":samples,
                    "evaluated":evaluated,"deferred":deferred}))
            }
            Request::OrbitalProbe {} => {
                let status = w.orbital.booking_status();
                Ok(json!({"booking_channels_env": crate::world::orbital::booking_channels_enabled(),
                    "has_booking_status": status.is_some(),
                    "has_booking": w.orbital.booking.is_some(),
                    "booking_cell": w.orbital.booking.map(|b| json!([b.cell.x, b.cell.y])),
                    "booking_day": w.orbital.booking.map(|b| b.day),
                    "booking_time": w.orbital.booking.map(|b| b.time),
                    "booking_status": status.map(|(c, _)| json!([c.x, c.y])),
                    "booking_label": status.map(|(_, l)| l)}))
            }
            Request::ConversionProbe { available, row } => {
                let rows = engine_content::conversions::table().unwrap_or(&[]);
                match rows.get(row.unwrap_or(0) as usize) {
                    Some(c) => {
                        let (batches, produced, remainder) = c.run_batches(available.unwrap_or(0));
                        Ok(json!({"rows": rows.len(), "label": c.label, "consumable": c.consumable,
                            "product": c.product, "batches": batches, "produced": produced, "remainder": remainder,
                            "consumed": available.unwrap_or(0).saturating_sub(remainder),
                            "conserved": remainder <= available.unwrap_or(0),
                            "consumed_per_batch": c.consumed, "yield_units": c.yield_units,
                            "interrupt_refund_rule": c.remainder,
                            "refund_if_interrupted_at_0": c.refund_on_interrupt(0),
                            "labels": rows.iter().take(16).map(|r| r.label.as_str()).collect::<Vec<_>>()}))
                    }
                    None => Err(format!("no conversion row (table has {})", rows.len())),
                }
            }
            Request::PrefProbe { wand_deck_marks, near_fine_first, near_detail, near_detail_reset } => {
                if let Some(on) = wand_deck_marks {
                    crate::comfort::set_wand_deck_marks(on);
                }
                if near_detail_reset == Some(true) {
                    crate::mesh::reset_near_detail_counters();
                }
                if let Some(name) = near_detail.as_deref() {
                    let level = crate::mesh::GroundDetail::ALL.into_iter()
                        .find(|l| l.label().eq_ignore_ascii_case(name.trim()))
                        .ok_or_else(|| format!("near_detail must be Full, Reduced or Off, got {name:?}"))?;
                    crate::mesh::set_ground_detail(level, false);
                }
                if let Some(on) = near_fine_first {
                    crate::render::set_near_fine_first(on);
                }
                let d = crate::preferences::Preferences::default();
                let o = glam::IVec3::ZERO;
                let r = crate::render::NEAR_FINE_RADIUS_M;
                let scales = [1.0f32, 0.5, 0.25];
                let near_adjacent = scales.iter().all(|&v| crate::render::chunk_within_m(o, glam::IVec3::X, v, r));
                let near_far = scales.iter().any(|&v| crate::render::chunk_within_m(o, glam::IVec3::new(1000, 0, 0), v, r));
                Ok(json!({"wand_deck_marks": crate::comfort::wand_deck_marks(),
                    "near_fine_first": crate::render::near_fine_first(),
                    "near_detail": crate::mesh::ground_detail().label(),
                    "near_detail_forced": crate::mesh::ground_detail_forced(),
                    "near_detail_default": d.ground_detail.label(),
                    "turf_relief": crate::mesh::turf_relief_on(),
                    "near_detail_vertices": crate::mesh::near_detail_vertices(),
                    "near_detail_meshes": crate::mesh::near_detail_by_level().iter().map(|l| l.1).sum::<u64>(),
                    "turf_relief_vertices": crate::mesh::turf_relief_vertices(),
                    "coarse_within_64m": crate::render::coarse_within_64m(),
                    "near_fine_radius_m": r,
                    "near_selftest_adjacent": near_adjacent,
                    "near_selftest_far": near_far,
                    "low_mana_wand_dim": crate::comfort::low_mana_wand_dim(),
                    "wand_failed_cast_pose": crate::comfort::wand_failed_cast_pose(),
                    "wand_recoil_by_cost": crate::comfort::wand_recoil_by_cost(),
                    "wand_cast_hold_sway": crate::comfort::wand_cast_hold_sway(),
                    "default_wand_deck_marks": d.wand_deck_marks,
                    "default_low_mana_wand_dim": d.low_mana_wand_dim,
                    "default_wand_failed_cast_pose": d.wand_failed_cast_pose,
                    "default_wand_recoil_by_cost": d.wand_recoil_by_cost,
                    "default_wand_cast_hold_sway": d.wand_cast_hold_sway,
                    "all_live_match_default": crate::comfort::wand_deck_marks() == d.wand_deck_marks
                        && crate::comfort::low_mana_wand_dim() == d.low_mana_wand_dim
                        && crate::comfort::wand_failed_cast_pose() == d.wand_failed_cast_pose
                        && crate::comfort::wand_recoil_by_cost() == d.wand_recoil_by_cost
                        && crate::comfort::wand_cast_hold_sway() == d.wand_cast_hold_sway}))
            }
            Request::SaveMagicProbe {} =>Ok(json!({"magic": world::storage::current_magic_text(),
                "save_version": world::storage::SAVE_VERSION,
                "magic_len": world::storage::current_magic_text().len(),
                "magic_is_ascii": world::storage::current_magic_text().is_ascii(),
                "magic_nonempty": !world::storage::current_magic_text().trim().is_empty(),
                "magic_has_no_nul": !world::storage::current_magic_text().contains('\0'),
                "magic_has_no_newline": !world::storage::current_magic_text().contains('\n'),
                "magic_has_no_space": !world::storage::current_magic_text().contains(' '),
                "magic_has_no_tab": !world::storage::current_magic_text().contains('\t'),
                "magic_has_no_cr": !world::storage::current_magic_text().contains('\r')})),
            Request::CaRegionProbe {} => Ok(json!({"env_switch": false})),
            Request::ResidentRecords { id } => {
                let rid = id.unwrap_or(3);
                let recs = world::travel::residents::records(rid);
                Ok(json!({"id": rid, "name": world::travel::residents::name(rid),
                    "record_count": recs.len(),
                    "titles": recs.iter().take(16).map(|r| r.title.as_str()).collect::<Vec<_>>(),
                    "voices": world::travel::residents::voice_count(),
                    "graph_nodes": world::travel::residents::graph_len(),
                    "graph_enabled": world::travel::residents::graph_enabled(),
                    "waterworks": world::travel::residents::waterworks(w, rid),
                    "conversation": world::travel::residents::conversation(w, rid, None),
                    "has_records": !recs.is_empty(),
                    "has_conversation": world::travel::residents::conversation(w, rid, None).is_some(),
                    "fernwake_active": engine_worldgen::fernwake::active(&w.sample_config()),
                    "generator_version": w.generator_version}))
            }
            Request::PerformProbe {} => {
                let (max_voices, steal_policy) = crate::audio::perform_probe();
                Ok(json!({"max_voices": max_voices, "steal_policy": steal_policy}))
            }
            Request::MixerProbe {} => Ok(json!({"sink": crate::audio::sink_kind(),
                "mixer_level": crate::audio::mixer_level(),
                "master_volume": crate::audio::master_volume(),
                "music_duck": crate::audio::music_duck(),
                "volume": crate::audio::volume(),
                "underruns": crate::audio::underruns(),
                "status": crate::audio::status()})),
            Request::EntityAnim { kind, pos, clip, bone, tick } => {
                let kind = if kind.is_empty() { "default".to_string() } else { kind };
                let p = glam::IVec3::new(pos[0], pos[1], pos[2]);
                let anim = engine_content::entity_anim::find(&kind);
                let count = anim.map_or(0, |a| a.variants.len());
                let pose = match (clip.as_deref(), bone.as_deref()) {
                    (Some(c), Some(b)) => engine_content::entity_anim::pose(&kind, c, b, tick.unwrap_or(0))
                        .map(|r| json!([r.0, r.1, r.2])),
                    _ => None,
                };
                Ok(json!({"kind": kind, "found": anim.is_some(),
                    "clips": anim.map_or(0, |a| a.clips.len()),
                    "variants": count,
                    "variant_index": engine_content::entity_anim::variant_index(&kind, p, count),
                    "variant_name": engine_content::entity_anim::variant_name(&kind, p),
                    "pose": pose}))
            }
            Request::ThinProbe { wall_solid, cells_from_anchor, anchored_below } => {
                let cells = cells_from_anchor.unwrap_or(0);
                Ok(json!({
                    "ladder_supported": engine_content::thin::ladder_supported(wall_solid.unwrap_or(true), cells),
                    "plate_span_left": engine_content::thin::plate_span_left(anchored_below.unwrap_or(false), cells),
                    "ladder_supported_past_max": engine_content::thin::ladder_supported(false, engine_content::thin::LADDER_MAX_HANG.saturating_add(1)),
                    "plate_span_left_at_max": engine_content::thin::plate_span_left(true, engine_content::thin::PLATE_MAX_SPAN),
                    "ladder_supported_at_max": engine_content::thin::ladder_supported(false, engine_content::thin::LADDER_MAX_HANG),
                    "plate_span_left_past_max": engine_content::thin::plate_span_left(true, engine_content::thin::PLATE_MAX_SPAN.saturating_add(1)),
                    "ladder_supported_wall_past_max": engine_content::thin::ladder_supported(true, engine_content::thin::LADDER_MAX_HANG.saturating_add(1)),
                    "plate_span_left_unanchored_at_max": engine_content::thin::plate_span_left(false, engine_content::thin::PLATE_MAX_SPAN),
                    "ladder_max_hang": engine_content::thin::LADDER_MAX_HANG,
                    "plate_max_span": engine_content::thin::PLATE_MAX_SPAN}))
            }
            Request::LandmarkProbe { site_id } => {
                let rows: Vec<_> = engine_content::landmarks::landmarks().iter()
                    .filter(|l| site_id.as_ref().is_none_or(|s| *s == l.site_id))
                    .take(64)
                    .map(|l| json!({"site_id": l.site_id, "width_m": l.width_m, "height_m": l.height_m, "min_range_m": l.min_range_m, "max_range_m": l.max_range_m, "night_glow": l.night_glow, "color": [l.color.0, l.color.1, l.color.2]}))
                    .collect();
                let widest_max_m = rows.iter().filter_map(|r| r["max_range_m"].as_u64()).max().unwrap_or(0);
                let nearest_min_m = rows.iter().filter_map(|r| r["min_range_m"].as_u64()).min().unwrap_or(0);
                let tallest_m = rows.iter().filter_map(|r| r["height_m"].as_u64()).max().unwrap_or(0);
                let night_glow_count = rows.iter().filter(|r| r["night_glow"].as_bool() == Some(true)).count();
                Ok(json!({"count": rows.len(), "night_glow_count": night_glow_count, "tallest_m": tallest_m, "widest_max_m": widest_max_m, "nearest_min_m": nearest_min_m, "found": !rows.is_empty(), "rows": rows, "beacons_on": crate::render::horizon::landmark_beacons(),
                    "total": engine_content::landmarks::landmarks().len()}))
            }
            Request::LogProbe { target, emit, level } => {
                let mut emit_enabled = serde_json::Value::Null;
                let ring_before = engine_content::logging::captured().len();
                let emit_truncated = emit.as_ref().is_some_and(|t| t.chars().count() > 200);
                if let Some(text) = emit {
                    let text = text.chars().take(200).collect::<String>();
                    let lv = match level.as_deref() {
                        Some("error") => engine_content::logging::Level::Error,
                        Some("warn") => engine_content::logging::Level::Warn,
                        Some("debug") => engine_content::logging::Level::Debug,
                        _ => engine_content::logging::Level::Info,
                    };
                    emit_enabled = json!(engine_content::logging::enabled(lv, "log_probe"));
                    match level.as_deref() {
                        Some("error") => engine_content::log_error!("log_probe", "{}", text),
                        Some("warn") => engine_content::log_warn!("log_probe", "{}", text),
                        Some("debug") => engine_content::log_debug!("log_probe", "{}", text),
                        _ => engine_content::log_info!("log_probe", "{}", text),
                    }
                }
                let lines: Vec<String> = engine_content::logging::captured().into_iter()
                    .filter(|l| target.as_ref().is_none_or(|t| l.starts_with(&format!("[{t}] "))))
                    .rev().take(20).collect();
                let ring_full = engine_content::logging::captured().len() >= engine_content::logging::CAPTURE_CAP;
                Ok(json!({"ring_full": ring_full, "emit_truncated": emit_truncated, "count": lines.len(),"lines": lines, "ring_total": engine_content::logging::captured().len(), "max_level": engine_content::logging::max_level_name(), "emit_enabled": emit_enabled, "ring_added": engine_content::logging::captured().len() as i64 - ring_before as i64, "ring_cap": engine_content::logging::CAPTURE_CAP, "last_line": engine_content::logging::captured().last().cloned()}))
            }
            Request::ReactionProbe { tag } => {
                let tag = tag.unwrap_or_default();
                let ids = engine_content::reactions::tagged_materials(&tag);
                let shown: Vec<u8> = ids.iter().copied().take(64).collect();
                let (valid, rows, tag_rows) = engine_content::reactions::shipped_row_counts();
                Ok(json!({"tag": tag, "count": ids.len(), "material_ids": shown, "table_valid": valid, "rows": rows, "tag_rows": tag_rows}))
            }
            Request::FenceLinkProbe { neighbor, sides, fence } => {
                use engine_content::shaped;
                let center = match fence.as_deref().unwrap_or("plank") {
                    "plank" => world::BlockId::PlankFence,
                    "brick" => world::BlockId::BrickFence,
                    "cobble" => world::BlockId::CobbleFence,
                    other => return Err(format!("fence must be plank|brick|cobble, got {other}")),
                };
                let nb = match neighbor.as_deref().unwrap_or("fence") {
                    "air" => world::BlockId::Air,
                    "fence" => world::BlockId::PlankFence,
                    "cobble" => world::BlockId::Cobblestone,
                    "stairs" => world::BlockId::PlankStairs,
                    "brick" => world::BlockId::StoneBricks,
                    "planks" => world::BlockId::Planks,
                    "slab" => world::BlockId::PlankSlab,
                    "brick_fence" => world::BlockId::BrickFence,
                    "cobble_fence" => world::BlockId::CobbleFence,
                    other => return Err(format!("neighbor must be air|fence|cobble|stairs|brick|planks|slab|brick_fence|cobble_fence, got {other}")),
                };
                let sel: Vec<u8> = sides.unwrap_or_else(|| vec![0, 1, 2, 3]);
                let origin = glam::IVec3::ZERO;
                let get = |p: glam::IVec3| {
                    let hit = shaped::FACINGS.iter().enumerate().any(|(i, &d)| origin + d == p && sel.contains(&(i as u8)));
                    if hit { nb } else { world::BlockId::Air }
                };
                let mask = shaped::links(center, origin, get);
                let bx = shaped::boxes(center, origin, mask);
                let boxes = bx.len();
                let extents: Vec<[f32; 6]> = bx.iter().take(8).map(|(a, b)| [a.x, a.y, a.z, b.x, b.y, b.z]).collect();
                Ok(json!({"links": mask, "mask": format!("{mask:04b}"), "linked": mask.count_ones(), "boxes": boxes, "extents": extents, "fence": format!("{center:?}"), "neighbor": format!("{nb:?}"), "sides": sel, "unlinked": 4 - mask.count_ones().min(4),
                    "max_extent_y": bx.iter().map(|(_, b)| b.y).fold(0.0f32, f32::max),
                    "max_extent_x": bx.iter().map(|(_, b)| b.x).fold(0.0f32, f32::max),
                    "max_extent_z": bx.iter().map(|(_, b)| b.z).fold(0.0f32, f32::max),
                    "linked_sides": (0..4u8).filter(|i| mask & (1 << i) != 0).collect::<Vec<u8>>()}))
            }
            Request::ViewmodelObserve {} => {
                let pose = crate::mesh::models::wand_pose::move_pose_observed();
                Ok(json!({"move_clip_enabled": crate::dev_switches::is_set("VOXEL_WAND_MOVE_CLIP"),
                    "move_pose_present": pose.is_some(),
                    "move_pose_offset": pose.map(|p| p.0), "move_pose_pitch": pose.map(|p| p.1)}))
            }
            Request::FootstepProbe { metres, crouch } => {
                use crate::soundscape::footsteps::{Gait, Tracker, STEP_SPACING_M};
                let metres = metres.filter(|m| m.is_finite()).unwrap_or(10.0).clamp(0.0, 1000.0);
                let crouching = crouch.unwrap_or(false);
                let mut tracker = Tracker::default();
                let (mut steps, mut first_gain) = (0u32, None::<f32>);
                let frames = (metres * 20.0) as u32;
                for i in 0..=frames {
                    let phase = (i as f32 / 20.0 * 2.3).rem_euclid(2.0 * std::f32::consts::PI);
                    let gait = Gait { phase, on_ground: true, flying: false, swimming: false, crouch: if crouching { 1.0 } else { 0.0 } };
                    if let Some((gain, _)) = tracker.advance(gait) {
                        steps += 1;
                        first_gain.get_or_insert(gain);
                    }
                }
                Ok(json!({"step_spacing_m": STEP_SPACING_M, "steps": steps, "first_gain": first_gain,
                    "expected_steps": (metres / STEP_SPACING_M).floor()}))
            }
            Request::ExplainRecallProbe { enabled: _ } => {
                let (env_set, file_set) = crate::world::adventure::fieldcraft::explain_recall_sources();
                let pref_on = crate::world::adventure::fieldcraft::explain_recall_on();
                Ok(json!({"pref_on": pref_on, "env_set": env_set, "file_set": file_set,
                    "recall_active": pref_on}))
            }
            Request::WaterProbe { .. } => Ok(json!({})),
            Request::GranularQuota { .. } => Ok(json!({})),
            Request::RippleProbe {} => Ok(json!({})),
            Request::CastEvalProbe { .. } => Ok(json!({})),
            Request::StormIndexProbe { .. } => Ok(json!({})),
            Request::PurposeProbe { generator } => {
                use engine_worldgen::dungeon::v2::purpose as p;
                let g = generator.unwrap_or(0);
                Ok(json!({"version": p::VERSION, "generator": g, "active": p::active(g), "rows": p::row_count(),
                    "kinds": p::row_kinds(), "shapes": p::row_shapes(), "purposes": p::row_purposes(),
                    "strip_widths": p::row_strip_widths(), "strip_heights": p::row_strip_heights(),
                    "clear_clutter": p::row_clear_clutter(), "sizes": p::row_sizes()}))
            }
            Request::SimThreadProbe {} => Ok(json!({"sim_thread_enabled": std::env::var_os("VOXEL_SIM_THREAD").is_some_and(|v| v == "1"),
                "steps": crate::simulation::thread::report()})),
            Request::PlanetClimate { celsius, heat01 } => {
                use engine_worldgen::planet_climate::{celsius_of_heat01, heat01_of_celsius};
                let c = celsius.filter(|v| v.is_finite()).unwrap_or(15.0);
                let h = heat01.filter(|v| v.is_finite()).unwrap_or(0.5);
                let h_of_c = heat01_of_celsius(c);
                let back = celsius_of_heat01(h_of_c);
                let c_of_h = celsius_of_heat01(h);
                let back_h = heat01_of_celsius(c_of_h);
                Ok(json!({"celsius":c,"heat01":h,"heat01_of_celsius":h_of_c,"celsius_round_trip":back,
                    "celsius_delta":(back-c).abs(),"celsius_of_heat01":c_of_h,"heat01_round_trip":back_h,
                    "heat01_delta":(back_h-h).abs()}))
            }
            Request::VolcanoProbe { x, z, time_s } => {
                let r = crate::world::volcanism::probe(w, glam::Vec3::new(x.unwrap_or(0.0), 0.0, z.unwrap_or(0.0)), time_s.unwrap_or(0.0));
                Ok(json!({"planet":r.0,"nearby":r.1,"active":r.2,"erupting":r.3,"lava_vents":r.3.min(crate::world::volcanism::MAX_LAVA_VENTS),
                    "max_vents_per_step":crate::world::volcanism::MAX_LAVA_VENTS,"lava_per_step":crate::world::volcanism::LAVA_PER_STEP,
                    "reach_m":crate::world::volcanism::REACH_M,"eruption_epoch_s":crate::world::volcanism::ERUPTION_EPOCH_S,"eruption_s":crate::world::volcanism::ERUPTION_S}))
            }
            Request::GroundMeshProbe { shapes } => {
                let (faces, inward, outward) = crate::planet::ground_mesh::winding_report(shapes.unwrap_or(32).min(512));
                Ok(json!({"faces":faces,"inward":inward,"outward":outward}))
            }
            Request::SurfaceCaptureProbe { radius_m, bedrock, ignore, generated } => {
                let radius_m = radius_m.unwrap_or(16);
                if radius_m > 64 { return Err(format!("radius_m {radius_m} exceeds 64")); }
                let resolve = |names: &[String]| -> Result<Vec<crate::material::BlockId>, String> {
                    names.iter().take(64).map(|n| crate::material::ALL_BLOCK_IDS.iter().copied()
                        .find(|id| format!("{id:?}") == *n).ok_or_else(|| format!("unknown block `{n}`"))).collect()
                };
                let (bedrock, ignore) = (resolve(&bedrock)?, resolve(&ignore)?);
                let cell_m = w.voxel_scale.meters().max(1e-3);
                let mut radius_cells = (f32::from(radius_m) / cell_m).floor() as i32;
                if generated { radius_cells = radius_cells.min(96); }
                // Same cell centre as headless `feet()`: metres to voxel cells.
                let feet = (player.pos / cell_m).floor().as_ivec3();
                let read = |p: glam::IVec3| if generated { Some(w.get(p)) } else { w.resident_block(p) };
                let cap = crate::mesh::surface_capture(&read, feet, radius_cells, &bedrock, &ignore);
                let mut reply: Value = serde_json::from_str(&cap.json()).map_err(|e| format!("surface json: {e}"))?;
                if let Some(obj) = reply.as_object_mut() {
                    obj.insert("radius_m".into(), json!(radius_m));
                    obj.insert("radius_cells".into(), json!(radius_cells));
                    obj.insert("generated".into(), json!(generated));
                }
                Ok(reply)
            }
            Request::KillDropProbe { kind, burning } => {
                let kind = kind.unwrap_or(0);
                let burning = burning.unwrap_or(false);
                let rule = w.rules.systems.enabled("kill_method_yields");
                let sp = world::adventure::bestiary::species(kind);
                let swap = burning && rule;
                let drops: Vec<Value> = sp.map(|s| s.drops.iter().take(16).map(|d| {
                    let swapped = swap && s.cooked.is_some() && matches!(d.item, world::inventory::Item::Food(_));
                    let shown = if swapped { s.cooked.unwrap_or(d.item) } else { d.item };
                    json!({"item": format!("{:?}", shown), "min": d.min, "max": d.max, "swapped": swapped})
                }).collect()).unwrap_or_default();
                Ok(json!({"kill_method_yields": rule, "kind": kind, "known": sp.is_some(), "burning": burning,
                    "has_cooked": sp.is_some_and(|s| s.cooked.is_some()),
                    "cooked": sp.and_then(|s| s.cooked).map(|c| format!("{:?}", c)),
                    "drops": drops}))
            }
            Request::AnalyzerProbe { position, local } => {
                let p = glam::IVec3::from_array(position);
                let env_local = crate::dev_switches::is("VOXEL_ANALYZER_LOCAL_AMBIENT", "1");
                let use_local = local.unwrap_or(env_local);
                let a = world::industry::analyzer_ambient(w, p, use_local);
                let is_analyzer = w.factory.nodes.get(&p).is_some_and(world::factory::industry::analyzer_tank);
                Ok(json!({"local": use_local, "env_local": env_local, "temp_c": a.temp_c, "light": a.light,
                    "humidity_per_mille": a.humidity_per_mille, "is_analyzer": is_analyzer}))
            }
            Request::FarVoxelStats { front_to_back, instance_cap, instance_cap_ab_reset } => {
                if instance_cap_ab_reset {
                    crate::render::far_voxels::reset_instance_cap_ab();
                }
                if front_to_back.is_some() {
                    crate::render::far_voxels::set_front_to_back_override(front_to_back);
                }
                if instance_cap.is_some() {
                    crate::render::far_voxels::set_instance_cap_override(instance_cap);
                }
                let table = ron::from_str::<engine_voxel::FarRegionTable>(include_str!("../../assets/far_regions.ron")).map_err(|e| format!("far_regions.ron: {e}"))?;
                let s = crate::render::far_voxels::snapshot(&table);
                Ok(json!({"enabled": s.enabled, "ring": s.ring.map(|(inner, outer)| [inner, outer]),
                    "columns": s.columns, "chunks": s.chunks, "tree_kib": s.tree_kib, "bytes_per_chunk": s.bytes_per_chunk,
                    "center": s.center, "step_rows": table.steps.len(),
                    "adaptive_budget": crate::render::far_voxels::adaptive_budget_report(),
                    "front_to_back": crate::render::far_voxels::front_to_back_report(),
                    "per_step": s.per_step.iter().map(|(step, chunks)| json!({"step": step, "chunks": chunks})).collect::<Vec<_>>()}))
            }
            Request::FarRegionProbe { dist, current, hysteresis } => {
                let table = ron::from_str::<engine_voxel::FarRegionTable>(include_str!("../../assets/far_regions.ron")).map_err(|e| format!("far_regions.ron: {e}"))?;
                let desired = table.step_for_distance(dist.unwrap_or(0), current.unwrap_or(0), hysteresis.unwrap_or(0));
                Ok(json!({"rule_count": table.steps.len(),
                    "steps": table.steps.iter().map(|s| json!({"step": s.step, "min_chunk_dist": s.min_chunk_dist, "stride_log2": s.stride_log2})).collect::<Vec<_>>(),
                    "desired_far_step": desired,
                    "max_step": table.steps.iter().map(|s| s.step).max(),
                    "min_chunk_dist_max": table.steps.iter().map(|s| s.min_chunk_dist).max(),
                    "dist_sorted": table.steps.windows(2).all(|p| p[0].min_chunk_dist <= p[1].min_chunk_dist),
                    "stride_log2_max": table.steps.iter().map(|s| s.stride_log2).max(),
                    "first_min_chunk_dist": table.steps.first().map(|s| s.min_chunk_dist),
                    "step_sorted": table.steps.windows(2).all(|p| p[0].step <= p[1].step),
                    "stride_sorted": table.steps.windows(2).all(|p| p[0].stride_log2 <= p[1].stride_log2),
                    "unique_steps": table.steps.iter().map(|s| s.step).collect::<std::collections::HashSet<_>>().len(),
                    "min_step": table.steps.iter().map(|s| s.step).min(),
                    "desired_in_table": table.steps.iter().any(|s| s.step == desired),
                    "desired_stride_log2": table.steps.iter().find(|s| s.step == desired).map(|s| s.stride_log2),
                    "min_stride_log2": table.steps.iter().map(|s| s.stride_log2).min(),
                    "desired_min_chunk_dist": table.steps.iter().find(|s| s.step == desired).map(|s| s.min_chunk_dist),
                    "last_min_chunk_dist": table.steps.last().map(|s| s.min_chunk_dist),
                    "low_spec_steps": table.low_spec.len(), "low_spec_hysteresis": table.low_spec_hysteresis(),
                    "low_spec_desired": table.step_for_distance_in(true, dist.unwrap_or(0), current.unwrap_or(0), hysteresis.unwrap_or(0))}))
            }
            Request::SmelteryProbe { solid } => {
                let name = solid.clone().unwrap_or_default();
                let block = ron::from_str::<crate::world::BlockId>(&name).ok();
                let index = block.and_then(crate::world::smeltery::material_for);
                let id = index.and_then(|i| engine_tools::MATERIALS.get(i as usize)).map(|m| m.id.clone());
                Ok(json!({"solid": name, "parsed": block.is_some(), "found": index.is_some(),
                    "material_index": index, "material_id": id, "material_count": engine_tools::MATERIALS.len(),
                    "index_in_range": index.is_some_and(|i| (i as usize) < engine_tools::MATERIALS.len()),
                    "unique_material_ids": engine_tools::MATERIALS.iter().map(|m| m.id.as_str()).collect::<std::collections::HashSet<_>>().len(),
                    "trait_rule_count": engine_tools::TRAITS.len(),
                    "has_materials": !engine_tools::MATERIALS.is_empty(),
                    "has_trait_rules": !engine_tools::TRAITS.is_empty(),
                    "part_kind_count": engine_tools::PARTS.part_kinds.len(),
                    "schema_count": engine_tools::PARTS.schemas.len(),
                    "first_material_id": engine_tools::MATERIALS.first().map(|m| m.id.clone()),
                    "last_material_id": engine_tools::MATERIALS.last().map(|m| m.id.clone())}))
            }
            Request::ToolTraitProbe { schema, materials, bank_index } => {
                let schema = schema.clone().unwrap_or_else(|| "sword".to_owned());
                let ids: Vec<engine_tools::MaterialId> =
                    materials.clone().unwrap_or_default().into_iter().map(engine_tools::MaterialId).collect();
                let built = if let Some(i) = bank_index {
                    match w.adventure.tool_bank.get(i) {
                        Some(t) => t.traits().map(|tr| (t.clone(), tr)),
                        None => return Ok(json!({"schema": schema, "ok": false, "error": "bank_index out of range",
                            "bank_len": w.adventure.tool_bank.len(), "rule_count": engine_tools::TRAITS.len(),
                            "traits": [], "resonant": false, "blade_damage": null})),
                    }
                } else {
                    engine_tools::ToolAssembly::new(&schema, &ids).and_then(|t| t.traits().map(|tr| (t, tr)))
                };
                Ok(match built {
                    Ok((tool, traits)) => {
                        let resonant = traits.iter().any(|t| t.effect == engine_tools::TraitEffect::Resonant);
                        let damage = world::adventure::blade::Blade::assembled(&tool, 0).damage;
                        json!({"schema": schema, "ok": true, "error": null, "rule_count": engine_tools::TRAITS.len(),
                            "bank_len": w.adventure.tool_bank.len(), "from_bank": bank_index.is_some(),
                            "traits": traits.iter().map(|t| json!({"effect": format!("{:?}", t.effect), "stacks": t.stacks})).collect::<Vec<_>>(),
                            "trait_count": traits.len(), "total_stacks": traits.iter().map(|t| t.stacks as u32).sum::<u32>(),
                            "resonant_stacks": traits.iter().filter(|t| t.effect == engine_tools::TraitEffect::Resonant).map(|t| t.stacks as u32).sum::<u32>(),
                            "bank_resonant_count": w.adventure.tool_bank.iter().filter(|t| t.traits().map(|v| v.iter().any(|x| x.effect == engine_tools::TraitEffect::Resonant)).unwrap_or(false)).count(),
                            "request_material_count": ids.len(),
                            "distinct_effect_count": traits.iter().map(|t| format!("{:?}", t.effect)).collect::<std::collections::HashSet<_>>().len(),
                            "resonant": resonant, "blade_damage": damage})
                    }
                    Err(e) => json!({"schema": schema, "ok": false, "error": format!("{e:?}"), "rule_count": engine_tools::TRAITS.len(),
                        "bank_len": w.adventure.tool_bank.len(), "from_bank": bank_index.is_some(),
                        "traits": [], "resonant": false, "blade_damage": null}),
                })
            }
            Request::BrewingFuelProbe {} => {
                let b = &*world::stations::table::BREWING;
                Ok(json!({"fuel_item": b.fuel.map(|i| format!("{i:?}")), "fuel_brews": b.fuel_brews,
                    "system_enabled": w.rules.systems.enabled("brewing_fuel"),
                    "needs_fuel": world::stations::brewing::needs_fuel(w)}))
            }
            Request::InteractProbe { pos } => {
                let target = world::interaction::target(w, player).map(|t| format!("{t:?}"));
                let prompt = world::interaction::prompt(w, player, 0, clock)
                    .map(|p| json!({"title": p.title, "action": p.action}));
                let cell = pos.map(glam::IVec3::from_array);
                let block = cell.map(|c| format!("{:?}", w.get(c)));
                let stack = cell.and_then(|c| world::block_data::shelf_stack(w, c));
                let shelf = stack.map(|s| s.item.name().to_string());
                let shelf_count = stack.map(|s| s.count).unwrap_or(0);
                Ok(json!({"target": target, "prompt": prompt, "block": block, "shelf_item": shelf, "shelf_count": shelf_count,
                    "has_prompt": prompt.is_some(), "has_target": target.is_some(), "shelf_present": stack.is_some(),
                    "feet_m": [player.pos.x * w.voxel_scale.meters(), player.pos.y * w.voxel_scale.meters(), player.pos.z * w.voxel_scale.meters()],
                    "has_cell": cell.is_some()}))
            }
            Request::ItemLedger { limit } => Ok(w.item_ledger.observe(limit.unwrap_or(16).min(24))),
            Request::FoodProbe { food, give, eat } => {
                let kind = world::inventory::FoodKind::ALL.iter().copied().find(|k| k.name() == food);
                let Some(kind) = kind else {
                    return Ok(json!({"found": false, "eaten": false}));
                };
                let item = world::inventory::Item::Food(kind);
                if give {
                    let _ = w.inventory.try_insert(world::inventory::ItemStack::new(item, 1));
                }
                let count_before = w.inventory.count_item(item);
                let eaten = if eat { w.eat_food(kind, None) } else { false };
                let returns = world::inventory::food::get(kind).and_then(|r| r.returns).map(|i| i.name().to_string());
                Ok(json!({"found": true, "eaten": eaten, "hunger": w.adventure.hunger,
                    "returns": returns, "has_returns": returns.is_some(),
                    "foods_with_returns": world::inventory::FoodKind::ALL.iter()
                        .filter(|k| world::inventory::food::get(**k).is_some_and(|r| r.returns.is_some())).count(),
                    "count_before": count_before, "count_after": w.inventory.count_item(item)}))
            }
            Request::CraterProbe { fraction } => {
                let base = world::mining::charge::radius_m(fraction.unwrap_or(1.0).clamp(0.0, 1.0));
                let wide = base + world::mining::crater::POWERED_BONUS_M;
                let budget = world::mining::crater::cell_budget(wide);
                let cost = budget as u32 * world::mining::crater::POWER_PER_CELL;
                let energy = world::mining::crater::carried_energy(w);
                Ok(json!({"base_radius_m": base, "powered_radius_m": wide, "cell_budget": budget,
                    "drain_per_cell": world::mining::crater::POWER_PER_CELL, "cost": cost,
                    "base_cell_budget": world::mining::crater::cell_budget(base),
                    "bonus_m": world::mining::crater::POWERED_BONUS_M,
                    "base_cost": world::mining::crater::cell_budget(base) as u32 * world::mining::crater::POWER_PER_CELL,
                    "battery_energy": energy, "charged": energy >= cost}))
            }
            Request::ChargeProbe { hold_s, release, barrel } => {
                let hold = hold_s.filter(|v| v.is_finite()).unwrap_or(0.0).clamp(0.0, 10.0);
                let mut c = world::mining::charge::Charge::default();
                c.tick(true, hold);
                let (fraction, display) = (c.fraction(), c.display());
                let released = if release.unwrap_or(false) { c.tick(false, 0.0) } else { None };
                let shot = barrel.and_then(|b| world::mining::charge::cannon_shot(b >= 2, b, (fraction * 8.0).round() as u32));
                Ok(json!({"cannon_range_voxels": shot.map(|s| s.range_voxels), "cannon_recoil_milli": shot.map(|s| s.recoil_milli),
                    "cannon_recoil_clamped": shot.map(|s| (s.recoil_milli as f32 / 1000.0).min(12.0)), "full_s": world::mining::charge::FULL_S, "min_fraction": world::mining::charge::MIN_FRACTION,
                    "hold_s": hold, "fraction": fraction, "display": display, "released": released,
                    "radius_m": released.map(world::mining::charge::radius_m)}))
            }
            Request::MegastructureProbe { slant_m } => {
                use world::orbital::megastructures as mg;
                let (rebuilds_total, sky_builds_total) = mg::rebuild_totals();
                let slant = slant_m.unwrap_or(0.0);
                let kinds: Vec<_> = [mg::Kind::Foundry, mg::Kind::TwinHabitat, mg::Kind::MirrorArray, mg::Kind::DeadRelay]
                    .iter().map(|k| json!({"name": k.name(), "altitude_m": k.altitude_m(), "bound_m": k.bound_m(),
                        "length_m": k.length_m(),
                        "detail": format!("{:?}", mg::detail_level(slant, k.length_m())),
                        "prev_far_tier": mg::prev_far_tier(*k)})).collect();
                let names = ["full", "medium", "coarse"];
                let per_kind = crate::mesh::models::megastructure_lod_tier_vertex_counts(&*clock);
                let tier_kinds: Vec<_> = per_kind.iter()
                    .map(|(k, [f, m, c])| json!({"name": k.name(), "full": f, "medium": m, "coarse": c})).collect();
                let totals: [usize; 3] = per_kind.iter().fold([0; 3], |[a, b, c], (_, [f, m, d])| [a + f, b + m, c + d]);
                let last: serde_json::Map<String, Value> = mg::lod_emitted().iter().zip(names)
                    .map(|((s, v), n)| (n.to_string(), json!({"structures": s, "vertices": v, "indices": v}))).collect();
                let lod = json!({"switch": mg::LOD_SWITCH, "enabled": mg::lod_switch(),
                    "medium_from_m": mg::LOD_MEDIUM_FROM_M, "coarse_from_m": mg::LOD_COARSE_FROM_M,
                    "tier_at_slant": names.get(mg::lod_slot(mg::lod_level(slant))).copied().unwrap_or("full"),
                    "kind_vertices": tier_kinds, "total_full": totals[0], "total_medium": totals[1], "total_coarse": totals[2],
                    "last_build": last});
                Ok(json!({"lod": lod, "far_tier_switch": mg::far_tier_switch(), "far_detail": mg::far_detail(),
                    "vertices_emitted": mg::vertices_emitted(), "hull_range_lengths": mg::HULL_RANGE_LENGTHS,
                    "slant_m": slant, "kinds": kinds,
                    "megastructure_rebuilds": mg::rebuilds(), "rebuilds_total": rebuilds_total,
                    "sky_builds_total": sky_builds_total,
                    "rebuilds_per_600": mg::rebuilds_per_600(rebuilds_total, sky_builds_total)}))
            }
            Request::HellGateProbe {} => {
                let cfg = w.sample_config();
                let feet = player.pos * w.voxel_scale.meters();
                let in_focus_zone = engine_worldgen::hell_gate::focus(&cfg, feet);
                let gate_floor_m = engine_worldgen::hell_gate::floor(&cfg, engine_worldgen::hell_gate::center(&cfg, feet));
                Ok(json!({"world_type": format!("{:?}", cfg.world_type),
                    "nether": format!("{:?}", cfg.world_type) == "Nether",
                    "enabled": engine_worldgen::hell_gate::enabled(&cfg),
                    "focused": world::hell_gate::focused(w, player),
                    "health": w.adventure.health,
                    "feet_y_m": player.pos.y * w.voxel_scale.meters(),
                    "in_focus_zone": in_focus_zone,
                    "gate_floor_m": gate_floor_m}))
            }
            Request::PortalCross => {
                if !w.rules.mode.creative_tools() {
                    return Err("Portal review requires Creative mode".into());
                }
                if !world::hall_gate::usable(w, player) && !world::hell_gate::focused(w, player) {
                    return Err("No usable portal at the player".into());
                }
                PORTAL_CROSS.store(true, std::sync::atomic::Ordering::Relaxed);
                Ok(json!({"status":"queued"}))
            }
            Request::Fill { min, max, block } => {
                let (lo, hi) = (glam::IVec3::from_array(min), glam::IVec3::from_array(max));
                if lo.cmpgt(hi).any() { return Err("Fill: min must not exceed max on any axis".into()); }
                let size = (hi - lo + glam::IVec3::ONE).as_i64vec3();
                let cells = size.x * size.y * size.z;
                if cells > 4096 { return Err(format!("Fill: {cells} cells; at most 4096 per request")); }
                let mut edits = Vec::with_capacity(cells as usize);
                for y in lo.y..=hi.y { for z in lo.z..=hi.z { for x in lo.x..=hi.x {
                    edits.push((glam::IVec3::new(x, y, z), block));
                } } }
                w.set_many(&edits);
                let placed = edits.iter().filter(|(p, _)| w.get(*p) == block).count();
                Ok(json!({"cells":cells,"now_block":placed,"block":format!("{block:?}"),
                    "scope":"Voxel cells; cells in unloaded chunks stay unchanged and are not counted in now_block"}))
            }
            Request::Probe { position, feed_aspect, plane_replay, plane, crop_stages } => {
                let p = glam::IVec3::from_array(position);
                let scale = w.voxel_scale.meters();
                let chosen = match plane.as_deref() {
                    None => Some(engine_sim::Plane::Aspect),
                    Some(name) => engine_sim::Plane::from_name(name),
                };
                let refused = chosen.is_some_and(|c| w.planes.feed(p.x, p.y, p.z, c, feed_aspect).is_err());
                let crop_drawn = w.plane_crop_draw(p, crop_stages);
                let replay = (plane_replay > 0).then(|| {
                    let r = w.planes.replay(plane_replay);
                    json!({"steps":r.steps,"same":r.same,"changed":r.changed,"digest":format!("{:016x}", r.digest),
                        "total_before":r.total_before,"total_after":r.total_after,
                        "peak_bytes":r.peak_bytes,"within_budget":r.within_budget})
                });
                Ok(json!({"position":position,"block":format!("{:?}", w.get(p)),"plane_replay":replay,
                    "plane_feed_refused":refused,"plane_crop_drawn":crop_drawn,"plane_bytes":w.planes.store.bytes_used(),"plane_fed":w.planes.fed(),
                    "plane_budget":w.planes.budget_bytes(),"plane_spread":w.planes.spread(),
                    "plane_digest":format!("{:016x}", w.planes.digest()),
                    "plane":chosen.map(|c| format!("{c:?}")),"plane_known":chosen.is_some(),
                    "plane_has_rule":chosen.is_some_and(|c| w.planes.rules[c as usize].is_some()),
                    "plane_value":chosen.map_or(0, |c| w.planes.sample_at(p.x, p.y, p.z, c)),
                    "plane_wet":w.plane_wet(p),"plane_fertile":w.plane_fertile(p),
                    "aspect_plane":w.planes.sample_at(p.x, p.y, p.z, engine_sim::Plane::Aspect),
                    "centre_m":((p.as_vec3() + glam::Vec3::splat(0.5)) * scale).to_array()}))
            }
            Request::Bodies { go, height_m, side, table } => {
                if let Some(id) = &go {
                    if !(0.0..=50_000.0).contains(&height_m) { return Err("height_m: expected 0..50000".into()); }
                    crate::planet::bodies::go(w, player, id, height_m, &side)?;
                }
                let rows = if table { crate::planet::bodies::table() } else { crate::planet::bodies::report(w, player) };
                let bodies: Vec<_> = rows.into_iter().map(|b| json!({
                    "id":b.id,"kind":b.kind,"radius_m":b.radius_m,"soi_m":b.soi_m,"surface_gravity":b.surface_gravity,
                    "distance_m":b.distance_m,"altitude_m":b.altitude_m,"drawn_as":b.drawn_as,"anchored":b.anchored})).collect();
                Ok(json!({"bodies":bodies,"moved_to":go,
                    "scope":"Planet worlds only. drawn_as mesh: planet/ground_mesh.rs covers the body; sky disc: celestial_bodies.wgsl. The anchor follows on the next fixed step"}))
            }
            Request::Sequence { id, progress, stock, input_ready, output_room, powered, arena_lit, arena_sealed,
                boss_engaged, sigil_attuned, research_met, contained, signal, boss_tier, plate_entities, plate_weight } => {
                use world::factory::chips::sequence as seq;
                let all = seq::sequences();
                let ids: Vec<&str> = all.iter().map(|s| s.id.as_str()).collect();
                let Some(s) = all.iter().find(|s| s.id == id) else {
                    return Err(format!("Unknown sequence id; known: {}", ids.join(", ")));
                };
                if progress >= s.steps.len() { return Err("progress: past the last step".into()); }
                let c = seq::Conditions { input_ready, output_room, powered, arena_lit, arena_sealed, boss_engaged,
                    sigil_attuned, research_met, contained, signal, boss_tier, plate_entities, plate_weight };
                let mut left = stock;
                let (next, note) = seq::advance(s, progress, &mut left, c);
                Ok(json!({"id":s.id,"steps":s.steps.len(),"step_action":s.steps[progress].action,
                    "step_condition":s.steps[progress].condition,"progress":next,"advanced":next != progress,
                    "note":note,"stock":left}))
            }
            Request::Chi { recipe, position } => {
                use world::factory::chips::sequence as seq;
                let all = seq::sequences();
                let Some(s) = all.iter().find(|s| s.id == "reactor_containment") else { return Err("reactor_containment sequence missing".into()); };
                let site = glam::IVec3::from_array(position);
                let c = seq::Conditions { powered: w.factory.nodes.get(&site).is_none_or(|n| n.enabled),
                    research_met: w.factory.chips.production.demonstrated(recipe, 3), ..Default::default() };
                let mut stock = 0;
                let (p0, m0) = seq::advance(s, 0, &mut stock, c);
                let forcefields = w.rules.systems.enabled("forcefields");
                let contained = world::factory::forcefield::contained(w, site, world::factory::forcefield::Filter::Heat);
                let (p2, m2) = if m0.is_none() && forcefields {
                    let c = seq::Conditions { contained, ..Default::default() };
                    seq::advance(s, 2, &mut stock, c)
                } else { (2, None) };
                let msg: String = w.expedition.message.chars().take(200).collect();
                Ok(json!({"id":s.id,"steps":s.steps.len(),"progress":p0,"advanced":p0 != 0,"last_msg":m0,
                    "research_met":c.research_met,"forcefields":forcefields,"contained_heat":contained,
                    "third_progress":p2,"third_msg":m2,"stock":stock,"expedition_message":msg}))
            }
            Request::RegionErrors { poison, report } => {
                if poison { w.regions.view.probe_poison_error(); }
                if let Some(m) = report { w.regions.view.probe_report(&m); }
                Ok(json!({"error":w.regions.view.error(),"poisoned":w.regions.view.error_poisoned(),
                    "pending":w.regions.pending(),"backlog_full":w.regions.backlog_full(),
                    "dirty_chunks":w.regions.dirty_count(),"dirty_limit":w.regions.dirty_limit(),"write_batch_max":crate::world::regions::write_batch_max()}))
            }
            Request::RunePreview { text, wand } => {
                let held = wand.unwrap_or(w.adventure.wand as u32);
                let table = &crate::world::adventure::runes::TABLE;
                Ok(match table.compile(&text) {
                    Ok(p) => {
                        let (cm, cu, ps) = p.for_caster(1.0, 1.0);
                        json!({"ok":true,"error":null,"canonical":p.text,"mana":p.mana,"upkeep":p.upkeep,
                            "caster_mana":cm,"caster_upkeep":cu,"power_scale":ps,"tier":p.tier,"circle":p.circle,
                            "missing":p.circle_missing(table),"wand":held,"needs_held_wand":p.circle && held == 0})
                    }
                    Err(e) => json!({"ok":false,"error":e.message,"canonical":null,"mana":null,"upkeep":null,
                        "caster_mana":null,"caster_upkeep":null,"power_scale":null,"tier":null,"circle":null,
                        "missing":null,"wand":held,"needs_held_wand":null}),
                })
            }
            Request::SandboxObserve { heat_integer } => {
                if let Some(on) = heat_integer { w.sandbox.heat_integer = on; }
                Ok(json!({"heat_integer":w.sandbox.heat_integer,"heat_cells":w.sandbox.cells.len(),
                    "volume_bodies_enabled":w.sandbox.volume_bodies_enabled,
                    "volume_bodies":w.sandbox.volume_bodies.len(),"bodies":w.sandbox.bodies.len(),
                    "body_cursor":w.sandbox.body_cursor,"fire_lights":w.sandbox.fire_lights.len(),
                    "volume_resting_bodies":w.sandbox.volume_bodies.iter().filter(|b| b.sleep_ticks > 0).count(),
                    "volume_max_sleep_ticks":w.sandbox.volume_bodies.iter().map(|b| b.sleep_ticks).max().unwrap_or(0),
                    "hot_cells":w.sandbox.cells.values().filter(|c| c.temperature > 100.0).count(),
                    "max_temperature":w.sandbox.cells.values().map(|c| c.temperature).fold(0.0f32, f32::max),
                    "min_temperature":w.sandbox.cells.values().map(|c| c.temperature).fold(0.0f32, f32::min),
                    "max_bodies":crate::simulation::sandbox::MAX_BODIES}))
            }
            Request::BlockDataProbe { position } => {
                let slots = world::block_data::chest_slots(w, glam::IVec3::from_array(position));
                let list: Vec<serde_json::Value> = slots.iter().flatten().take(64).map(|s| {
                    s.as_ref().map(|s| json!({"item":format!("{:?}", s.item),"count":s.count})).unwrap_or(serde_json::Value::Null)
                }).collect();
                let filled = list.iter().filter(|v| !v.is_null()).count();
                Ok(json!({"position":position,"has_entry":slots.is_some(),"slots":list,
                    "slot_count":slots.as_ref().map(|s| s.len()),"filled":filled,
                    "scope":"Read-only"}))
            }
            Request::ChestProbe { position, sneak_use, carry_ticks, forward } => {
                let used = if sneak_use { Some(world::chests::toggle_carry(w, glam::IVec3::from_array(position))) } else { None };
                let mut moved = 0u32;
                let mut dirty_blocks = std::collections::HashSet::new();
                let mut dirty_chunks = std::collections::HashSet::new();
                for _ in 0..carry_ticks.min(32) {
                    let before = w.chests.carried;
                    world::chests::carry_tick(w, player.pos, glam::Vec3::from_array(forward.unwrap_or([0.0, 0.0, 1.0])), &mut dirty_blocks, &mut dirty_chunks);
                    if w.chests.carried != before { moved += 1; }
                }
                let slowness_level = w.progression.effects.level(world::progression::effects::Kind::Slowness);
                let carried_cell = w.chests.carried.map(|c| json!([c.x, c.y, c.z]));
                let key = (position[0], position[1], position[2]);
                let has_entry = matches!(w.block_data.entries.get(&key), Some(world::block_data::Entry::Chest(_)));
                let tier = w.get(glam::IVec3::from_array(position)).chest_tier();
                let shown = w.chests.cells.get(&key);
                let carried = w.chests.carried.map(|c| json!([c.x, c.y, c.z]));
                Ok(json!({"position":position,"has_entry":has_entry,"tier":tier,
                    "presented":shown.is_some(),"facing":shown.map(|c| c.facing),"lid":shown.map(|c| c.lid),
                    "carried":carried,"carried_here":w.chests.carried == Some(glam::IVec3::from_array(position)),
                    "chest_entries":w.block_data.entries.values().filter(|e| matches!(e, world::block_data::Entry::Chest(_))).count(),
                    "is_chest_block":tier.is_some(),"carry_active":w.chests.carried.is_some(),"slowed":slowness_level > 0,
                    "carried_tier":w.chests.carried.and_then(|c| w.get(c).chest_tier()),
                    "sneak_used":used,"moves":moved,"slowness_level":slowness_level,"carried_cell":carried_cell,
                    "scope":"Read-only unless sneak_use/carry_ticks (<=32, at player feet, forward) is set; presentation cells exist only near a viewer"}))
            }
            Request::Hedrons { radius_m } => {
                bounded(radius_m, 16.0, 2048.0, "hedron radius metres")?;
                let at = player.pos * w.voxel_scale.meters();
                let found: Vec<_> = world::adventure::hedrons::report(w, at, radius_m).into_iter().map(|h| json!({
                    "element":h.element,"centre_m":h.centre_m,"distance_m":h.distance_m,"captured":h.captured,
                    "pylon_block":h.pylon_block,"pylon_cells":h.pylon_cells,"mana_per_second":h.mana_per_second})).collect();
                Ok(json!({"hedrons":found,"supply_here":world::adventure::hedrons::supply(w, at, None),
                    "scope":"pylon_cells are the voxel cells a capture frame needs; fill them with pylon_block"}))
            }
            Request::ManaFlower { position, feed, pulses } => {
                use world::farming::{flowers, table};
                if !(1..=600).contains(&pulses) { return Err("pulses: expected 1..600".into()); }
                if feed > 4096 { return Err("feed: at most 4096 items".into()); }
                let (index, crop) = table::by_seed(world::BlockId::ManaFlower).ok_or("crops.ron has no mana flower row")?;
                let Some(table::Aura::Mana { feed: Some(food), .. }) = crop.aura else { return Err("The mana flower row has no feed".into()) };
                let p = glam::IVec3::from_array(position);
                if !w.chunks.contains_key(&world::chunk_coord_from_world_block(p)) { return Err("Position is not in a loaded chunk".into()); }
                if w.farming.plots.len() >= world::farming::MAX_PLOTS { return Err("Plot limit reached".into()); }
                w.set(p, crop.crop);
                let mut plot = world::farming::Plot::new(index, w.farming.clock);
                plot.stage = crop.mature();
                w.farming.plots.insert((p.x, p.y, p.z), plot);
                let scale = w.voxel_scale.meters();
                let centre = (p.as_vec3() + glam::Vec3::splat(0.5)) * scale;
                if feed > 0 {
                    w.inventory.dropped.push(world::inventory::DroppedStack { pos: centre, stack: world::inventory::ItemStack::new(food.item, feed) });
                }
                let loose = |w: &world::World| w.inventory.dropped.iter().filter(|d| d.stack.item == food.item && d.pos.distance(centre) <= food.reach_metres).map(|d| d.stack.count).sum::<u32>();
                let mana_before = w.adventure.mana;
                let feet = player.pos * scale;
                let (mut eaten, mut stored, mut to_player) = (0u32, 0u32, 0.0f32);
                for _ in 0..pulses {
                    let r = flowers::pulse(w, feet, true);
                    eaten += r.eaten;
                    stored += r.stored;
                    to_player += r.to_player;
                }
                Ok(json!({"item":food.item.name(),"mana_per_item":food.mana_per_item,"pulses":pulses,"seconds":pulses * 2,
                    "eaten":eaten,"left_loose":loose(w),"stored_in_receivers":stored,"to_player":to_player,
                    "player_mana":[mana_before, w.adventure.mana],"player_distance_m":feet.distance(centre),
                    "scope":"Runs the live flower pass; every mature flower in the world takes part, not only this one"}))
            }
            Request::Enemies { radius_m } => {
                bounded(radius_m, 1.0, 2048.0, "enemy radius metres")?;
                let at = player.pos * w.voxel_scale.meters();
                let mut near: Vec<_> = w.adventure.enemies.iter().filter(|e| e.pos.distance(at) <= radius_m).collect();
                near.sort_by(|a, b| a.pos.distance(at).total_cmp(&b.pos.distance(at)));
                Ok(json!({"count":near.len(),"enemies":near.iter().take(64).map(|e| enemy_report(e, at)).collect::<Vec<_>>()}))
            }
            Request::SpawnEnemy { kind, position_m, count, affixes, elements, health } => {
                use world::adventure::status::{Affix as A, Element as E};
                if !(1..=32).contains(&count) { return Err("count: expected 1..32".into()); }
                let (id, label) = world::adventure::species_named(&kind).ok_or("Unknown creature")?;
                let all_affixes = [A::Fiery, A::Frostbound, A::Static, A::Toxic, A::Volatile, A::Armored, A::Regenerating, A::Swift, A::Warded];
                let affixes = affixes.iter().map(|n| named(&all_affixes, n, "affix")).collect::<Result<Vec<_>, _>>()?;
                let elements = elements.iter().map(|n| named(&[E::Fire, E::Frost, E::Shock, E::Toxic, E::Wet], n, "element")).collect::<Result<Vec<_>, _>>()?;
                let at = player.pos * w.voxel_scale.meters();
                let ahead = (player.forward_dir() * glam::Vec3::new(1.0, 0.0, 1.0)).normalize_or_zero();
                let base = position_m.map(glam::Vec3::from_array).unwrap_or(at + ahead * 3.0);
                let side = ahead.cross(glam::Vec3::Y);
                let mut spawned = Vec::new();
                for i in 0..count {
                    // Fan out sideways so a group does not overlap.
                    let offset = side * (((i + 1) / 2) as f32 * 1.5 * if i % 2 == 0 { 1.0 } else { -1.0 });
                    if world::adventure::summon(w, id, base + offset).is_err() { continue; }
                    let Some(e) = w.adventure.enemies.last_mut() else { continue };
                    for a in &affixes { e.affixes = e.affixes.with(*a); }
                    if let Some(h) = health { e.health = h.max(0.01); }
                    for el in &elements { let _ = e.status.apply(*el, e.affixes); }
                    spawned.push(enemy_report(e, at));
                }
                Ok(json!({"label":label,"spawned":spawned.len(),"enemies":spawned,
                    "scope":"Blocked spots are skipped; elements are applied as one hit each"}))
            }
            Request::Bestiary { kind, name, slots } => {
                use world::adventure::bestiary as b;
                if slots.len() > 16 { return Err("slots: at most 16".into()); }
                let sp = b::species(kind);
                let lg = b::legacy(kind);
                let rolls: Vec<Value> = slots.iter().map(|&slot| {
                    sp.and_then(|s| b::roll_table(s.pool, w.seed, slot))
                        .map_or(Value::Null, |(item, n)| json!({"slot":slot,"item":format!("{item:?}"),"count":n}))
                }).collect();
                let named = name.as_ref().map(|q| {
                    world::adventure::species_named(q)
                        .map_or(Value::Null, |(k, l)| json!({"query":q,"kind":k,"label":l}))
                });
                Ok(json!({
                    "kind":kind,
                    "row":if sp.is_some() {json!("species")} else if lg.is_some() {json!("legacy")} else {Value::Null},
                    "name":sp.map(|s| s.name.to_string()).or_else(|| lg.and_then(|l| l.name.clone())),
                    "health":sp.map(|s| s.health).or_else(|| lg.and_then(|l| l.health)),
                    "flying":sp.map(|s| s.flying).or_else(|| lg.map(|l| l.flying)),
                    "tall":sp.map(|s| s.tall).or_else(|| lg.map(|l| l.tall)),
                    "brawler":lg.map(|l| l.brawler),
                    "body_height":lg.map(|l| l.body_height),
                    "body_half_width":lg.map(|l| l.body_half_width),
                    "resist":sp.and_then(|s| s.resist),
                    "element_resist":sp.and_then(|s| s.element_resist),
                    "role":sp.map(|s| format!("{:?}", s.role)),
                    "shears":sp.map(|s| s.shear.is_some()),
                    "lays":sp.map(|s| s.lays.is_some()),
                    "drops":sp.map_or(0, |s| s.drops.len()),
                    "pool_entries":sp.map_or(0, |s| s.pool.len()),
                    "rolls":rolls,
                    "rolls_hit":rolls.iter().filter(|r| !r.is_null()).count(),
                    "rolls_total":rolls.len(),
                    "rolls_miss":rolls.iter().filter(|r| r.is_null()).count(),
                    "has_element_resist":sp.is_some_and(|s| s.element_resist.is_some()),
                    "has_legacy_row":lg.is_some(),
                    "has_pool":sp.is_some_and(|s| !s.pool.is_empty()),
                    "named":named.unwrap_or(Value::Null),
                }))
            }
            Request::ClearEnemies { radius_m } => {
                let at = player.pos * w.voxel_scale.meters();
                let before = w.adventure.enemies.len();
                w.adventure.enemies.retain(|e| radius_m.is_some_and(|r| e.pos.distance(at) > r));
                Ok(json!({"removed":before - w.adventure.enemies.len(),"left":w.adventure.enemies.len()}))
            }
            Request::RegionState {} => {
                let io = w.regions.view.io_stats();
                Ok(json!({"regions": w.regions.observe_state(),
                    "io": {"reads": io.reads, "writes": io.writes, "read_bytes": io.read_bytes, "write_bytes": io.write_bytes},
                    "save_version": world::storage::SAVE_VERSION, "resident_chunks": w.chunks.len()}))
            }
            Request::Capture { name, metrics, compare, region, reference, cloud_cover } => {
                if cloud_cover.is_some_and(|c| !(0.0..=1.0).contains(&c)) { return Err("cloud_cover must be between 0 and 1".into()); }
                if cloud_cover.is_some() && !metrics { return Err("cloud_cover needs metrics:true".into()); }
                let ref_stats = |v: Option<&str>| crate::render::reference_capture_stats(v, region).map(|s| s.with_cloud_cover(cloud_cover));
                let file_stats = |p: &std::path::Path| crate::render::capture_stats(p, region).map(|s| s.with_cloud_cover(cloud_cover));
                let valid =|n: &str| !n.is_empty() && n.len() <= 48 && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
                if !valid(&name) { return Err("Capture name: 1..48 letters, digits, hyphens or underscores".into()); }
                if reference {
                    if !metrics { return Err("reference needs metrics:true".into()); }
                    // A region only limits the stats rect speckle count (8x8 pattern); metrics stay whole-image.
                    if region.is_some_and(|[_, _, rw, rh]| rw == 0 || rh == 0) { return Err("region width and height must be at least 1".into()); }
                    let m = crate::render::analyze_reference_capture(None).ok_or_else(|| "Reference pattern has no pixels".to_string())?;
                    macro_rules! set { ($m:expr) => { json!({"dark_quartile_median_luma":$m.dark_quartile_median_luma,
                        "median_luma":$m.median_luma,"grey_lift_ratio":$m.grey_lift_ratio,"edge_speckle_rate":$m.edge_speckle_rate,"pixels":$m.pixels}) } }
                    if let Some(variant) = &compare {
                        let b = crate::render::analyze_reference_capture(Some(variant.as_str()))
                            .ok_or_else(|| "Reference compare: lifted, speckled, tinted, edge_speckled, iced or ice_speckled".to_string())?;
                        let again = crate::render::analyze_reference_capture(Some(variant.as_str()));
                        let deterministic = again.is_some_and(|c| c.dark_quartile_median_luma == b.dark_quartile_median_luma
                            && c.median_luma == b.median_luma && c.grey_lift_ratio.to_bits() == b.grey_lift_ratio.to_bits()
                            && c.edge_speckle_rate.to_bits() == b.edge_speckle_rate.to_bits());
                        let (sa, sb) = (ref_stats(None), ref_stats(Some(variant.as_str())));
                        let stats_deterministic = ref_stats(Some(variant.as_str())).map(|s| s.to_json()) == sb.map(|s| s.to_json());
                        return Ok(json!({"status":"reference_compared","metrics_requested":true,"compare":variant,
                            "stats":sa.map(|s| s.to_json()),"compare_stats":sb.map(|s| s.to_json()),
                            "stats_delta":sa.zip(sb).map(|(a, b)| a.delta_json(&b)),"stats_deterministic":stats_deterministic,
                            "deterministic":deterministic,"metrics":set!(m),"compare_metrics":set!(b),"delta":{
                                "dark_quartile_median_luma":i32::from(b.dark_quartile_median_luma) - i32::from(m.dark_quartile_median_luma),
                                "median_luma":i32::from(b.median_luma) - i32::from(m.median_luma),
                                "grey_lift_ratio":b.grey_lift_ratio - m.grey_lift_ratio,
                                "edge_speckle_rate":b.edge_speckle_rate - m.edge_speckle_rate}}));
                    }
                    let stats = ref_stats(None).map(|s| s.to_json());
                    let stats_deterministic = ref_stats(None).map(|s| s.to_json()) == stats;
                    return Ok(json!({"status":"reference","metrics_requested":true,"region":region,"metrics":set!(m),"stats":stats,
                        "stats_deterministic":stats_deterministic}));
                }
                if let Some([_, _, rw, rh]) = region {
                    if !metrics { return Err("region needs metrics:true".into()); }
                    if rw == 0 || rh == 0 { return Err("region width and height must be at least 1".into()); }
                }
                if let Some(other) = &compare {
                    if !metrics { return Err("compare needs metrics:true".into()); }
                    if !valid(other) { return Err("Compare name: 1..48 letters, digits, hyphens or underscores".into()); }
                }
                if metrics {
                    let dir = world::storage::output_directory("captures");
                    let saved = dir.join(format!("{name}.png"));
                    if let Some(other) = &compare {
                        let after = dir.join(format!("{other}.png"));
                        if !saved.exists() || !after.exists() {
                            return Err(format!("compare needs both saved captures: {} {}",
                                if saved.exists() { "" } else { name.as_str() }, if after.exists() { "" } else { other.as_str() }));
                        }
                        let (a, b) = (crate::render::analyze_saved_capture(&saved, region)?, crate::render::analyze_saved_capture(&after, region)?);
                        let (sa, sb) = (file_stats(&saved)?, file_stats(&after)?);
                        // Read-only re-analysis of both files: the before/after numbers must repeat bit for bit.
                        let deterministic = same_capture_metrics(&a, &crate::render::analyze_saved_capture(&saved, region)?)
                            && same_capture_metrics(&b, &crate::render::analyze_saved_capture(&after, region)?);
                        macro_rules! set { ($m:expr) => { json!({"dark_quartile_median_luma":$m.dark_quartile_median_luma,
                            "median_luma":$m.median_luma,"grey_lift_ratio":$m.grey_lift_ratio,"edge_speckle_rate":$m.edge_speckle_rate,"pixels":$m.pixels}) } }
                        return Ok(json!({"capture":saved,"compare":after,"status":"compared","metrics_requested":true,"region":region,
                            "stats":sa.to_json(),"compare_stats":sb.to_json(),"stats_delta":sa.delta_json(&sb),
                            "stats_deterministic":file_stats(&after)?.to_json() == sb.to_json(),"deterministic":deterministic,
                            "metrics":set!(a),"compare_metrics":set!(b),"delta":{
                                "dark_quartile_median_luma":i32::from(b.dark_quartile_median_luma) - i32::from(a.dark_quartile_median_luma),
                                "median_luma":i32::from(b.median_luma) - i32::from(a.median_luma),
                                "grey_lift_ratio":b.grey_lift_ratio - a.grey_lift_ratio,
                                "edge_speckle_rate":b.edge_speckle_rate - a.edge_speckle_rate}}));
                    }
                    if saved.exists() {
                        let m = crate::render::analyze_saved_capture(&saved, region)?;
                        let stats = file_stats(&saved)?.to_json();
                        let stats_deterministic = file_stats(&saved)?.to_json() == stats;
                        let deterministic = same_capture_metrics(&m, &crate::render::analyze_saved_capture(&saved, region)?);
                        return Ok(json!({"capture":saved,"status":"analyzed","metrics_requested":true,"region":region,"stats":stats,
                            "stats_deterministic":stats_deterministic,"deterministic":deterministic,"metrics":{
                            "dark_quartile_median_luma":m.dark_quartile_median_luma,"median_luma":m.median_luma,
                            "grey_lift_ratio":m.grey_lift_ratio,"edge_speckle_rate":m.edge_speckle_rate,"pixels":m.pixels}}));
                    }
                }
                let mut pending = CAPTURE.lock().map_err(|_| "Capture state unavailable".to_string())?;
                if pending.is_some() { return Err("A capture is already queued".into()); }
                let directory = world::storage::output_directory("captures");
                std::fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
                let path = directory.join(format!("{name}.png"));
                if path.exists() { return Err("Capture exists; choose a new name".into()); }
                *pending = Some(path.clone());
                *LAST_CAPTURE_PATH.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(path.clone());
                if metrics {
                    return Ok(json!({"capture":path,"status":"queued","metrics_requested":true,
                        "metrics":"pending: repeat this capture name with metrics once it is saved"}));
                }
                Ok(json!({"capture":path,"status":"queued"}))
            }
            Request::FrameStyle { hud, hands } => {
                if let Some(show) = hud {
                    *HUD_REQUEST.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(show);
                }
                if let Some(show) = hands {
                    HANDS_HIDDEN.store(!show, std::sync::atomic::Ordering::Relaxed);
                }
                Ok(json!({"hud_requested":hud,"hands":!hands_hidden(),"scope":"session; the HUD follows on the next frame"}))
            }
            Request::SavedSceneCapture { phase, save, label, pose, hour, cloud_cover, settle_frames, wait_idle } => {
                // Hour, cover and settle frames held while a capture is pinned; restored by result/release.
                static SCENE_PRIOR: Mutex<Option<(f32, crate::world::CloudControls, u32, String)>> = Mutex::new(None);
                // Player pose before the first queue, put back by result/release so an autosave never
                // records the capture pose (precise position, yaw, pitch, anchor, gravity frame).
                type ScenePose = (glam::DVec3, f32, f32, Option<crate::planet::influence::Anchor>, glam::Quat);
                static SCENE_POSE: Mutex<Option<ScenePose>> = Mutex::new(None);
                // Arguments of the held capture [x,y,z,yaw,pitch,hour,cover,settle,wait_idle], so the
                // repeat check can say whether two runs under one label really used the same arguments.
                static SCENE_ARGS: Mutex<Option<[f64; 9]>> = Mutex::new(None);
                // Autosave switch before the first queue; autosave stays off while a capture is
                // held so the pinned hour, cover and pose never reach a save. Restored by result/release.
                static SCENE_AUTOSAVE: Mutex<Option<bool>> = Mutex::new(None);
                let restore = |clock: &mut DayNightCycle, player: &mut Player| {
                    SCENE_ARGS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
                    if let Some(enabled) = SCENE_AUTOSAVE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() {
                        world::storage::set_autosave_enabled(enabled);
                    }
                    let prior = SCENE_PRIOR.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
                    if let Some((p, yaw, pitch, anchor, frame)) = SCENE_POSE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() {
                        player.precise_pos = p;
                        player.pos = p.as_vec3();
                        player.vel = glam::Vec3::ZERO;
                        player.yaw = yaw;
                        player.pitch = pitch;
                        player.anchor = anchor;
                        player.gravity_frame = frame;
                        crate::render::arm_view_fill();
                    }
                    crate::world::set_clock_pin(None);
                    if let Some((t, c, _, _)) = &prior {
                        clock.set_time_of_day(*t);
                        clock.set_cloud_controls(*c);
                        WEATHER_REBUILD.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    prior.is_some()
                };
                match phase.as_str() {
                    "queue" | "" => {
                        if !(save.is_empty() || save == "current") {
                            return Err("save: only the loaded save (\"current\") is captured; load the save first".into());
                        }
                        if label.is_empty() || label.len() > 48 || !label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
                            return Err("label: 1..48 letters, digits, hyphens or underscores".into());
                        }
                        let hour = hour.ok_or("hour: required, 0..24")?;
                        bounded(hour, 0.0, 24.0, "hour")?;
                        let cover = cloud_cover.ok_or("cloud_cover: required, 0..1")?;
                        bounded(cover, 0.0, 1.0, "cloud_cover")?;
                        let settle = settle_frames.unwrap_or(120);
                        if settle > 600 { return Err("settle_frames: expected 0..=600".into()); }
                        let [x, y, z, yaw, pitch] = pose.ok_or("pose: required [x,y,z,yaw,pitch]")?;
                        if [x, y, z].iter().any(|v| !v.is_finite() || v.abs() > 10_000_000.0) { return Err("pose position must be finite and within 10000000 m".into()); }
                        let (yaw, pitch) = (yaw as f32, pitch as f32);
                        bounded(yaw, -std::f32::consts::TAU, std::f32::consts::TAU, "yaw radians")?;
                        bounded(pitch, -1.55, 1.55, "pitch radians")?;
                        let mut pending = CAPTURE.lock().map_err(|_| "Capture state unavailable".to_string())?;
                        if pending.is_some() { return Err("A capture is already queued".into()); }
                        let directory = world::storage::output_directory("captures");
                        std::fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
                        let path = directory.join(format!("{label}.png"));
                        if path.exists() { std::fs::remove_file(&path).map_err(|e| e.to_string())?; }
                        {
                            let mut prior = SCENE_PRIOR.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                            let (t, c) = prior.as_ref().map_or((clock.time_of_day(), clock.cloud_controls()), |p| (p.0, p.1));
                            *prior = Some((t, c, settle, label.clone()));
                            let mut pose_prior = SCENE_POSE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                            if pose_prior.is_none() {
                                *pose_prior = Some((player.precise_pos, player.yaw, player.pitch, player.anchor, player.gravity_frame));
                            }
                            let mut autosave_prior = SCENE_AUTOSAVE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                            if autosave_prior.is_none() {
                                *autosave_prior = Some(world::storage::autosave_enabled());
                            }
                            world::storage::set_autosave_enabled(false);
                            *SCENE_ARGS.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some([x, y, z, f64::from(yaw), f64::from(pitch),
                                f64::from(hour), f64::from(cover), f64::from(settle), if wait_idle { 1.0 } else { 0.0 }]);
                        }
                        player.precise_pos = glam::DVec3::new(x, y, z) / f64::from(w.voxel_scale.meters());
                        player.pos = player.precise_pos.as_vec3();
                        player.vel = glam::Vec3::ZERO;
                        player.anchor = None;
                        player.gravity_frame = glam::Quat::IDENTITY;
                        player.yaw = yaw;
                        player.pitch = pitch;
                        world::ambience::refresh(w, player);
                        crate::render::arm_view_fill();
                        let fraction = (hour / 24.0).rem_euclid(1.0);
                        crate::world::set_clock_pin(Some(fraction));
                        clock.set_time_of_day(fraction);
                        let mut controls = clock.cloud_controls();
                        controls.coverage = cover;
                        clock.set_cloud_controls(controls);
                        WEATHER_REBUILD.store(true, std::sync::atomic::Ordering::Relaxed);
                        CAPTURE_SETTLE.store(settle, std::sync::atomic::Ordering::Relaxed);
                        CAPTURE_IDLE_WAITED.store(0, std::sync::atomic::Ordering::Relaxed);
                        CAPTURE_IDLE_REACHED.store(false, std::sync::atomic::Ordering::Relaxed);
                        CAPTURE_IDLE_WAIT.store(wait_idle, std::sync::atomic::Ordering::Relaxed);
                        *pending = Some(path.clone());
                        Ok(json!({"phase":"queue","status":"queued","capture":path,"label":label,"settle_frames":settle,
                            "wait_idle":wait_idle,"idle_cap_frames":if wait_idle { CAPTURE_IDLE_CAP } else { 0 },
                            "baseline_file":path.with_extension("json"),
                            "baseline_present":read_scene_baseline(&path.with_extension("json")).is_some(),
                            "time_of_day":clock.time_of_day(),"pinned":crate::world::clock_pin().is_some(),
                            "coverage":clock.cloud_controls().coverage,"generator":w.generator_version,
                            "autosave_held":SCENE_AUTOSAVE.lock().map(|a| a.is_some()).unwrap_or(false),
                            "autosave_on":world::storage::autosave_enabled(),
                            "feet_m":[x, y, z],"yaw":player.yaw,"pitch":player.pitch,
                            "notes":"call result after the capture is written; the hour stays pinned until result or release"}))
                    }
                    "result" => {
                        let held = SCENE_PRIOR.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
                        let Some((_, _, settle, held_label)) = held else { return Err("result: no saved_scene_capture queued".into()); };
                        let args = *SCENE_ARGS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                        let queued = CAPTURE.lock().map(|p| p.is_some()).unwrap_or(false);
                        let path = world::storage::output_directory("captures").join(format!("{held_label}.png"));
                        if queued || !path.exists() {
                            return Ok(json!({"phase":"result","status":"pending","queued":queued,"label":held_label,"arguments":args,
                                "settle_left":CAPTURE_SETTLE.load(std::sync::atomic::Ordering::Relaxed),
                            "idle_waiting":CAPTURE_IDLE_WAIT.load(std::sync::atomic::Ordering::Relaxed),
                            "idle_waited_frames":CAPTURE_IDLE_WAITED.load(std::sync::atomic::Ordering::Relaxed)}));
                        }
                        let m = crate::render::analyze_saved_capture(&path, None)?;
                        let restored = restore(clock, player);
                        world::ambience::refresh(w, player);
                        // Repeat check: compare with the last result under the same label (same
                        // arguments expected); relative delta per metric, floor 1e-3 for near-zero rates.
                        type SceneLast = (String, [f32; 4], Option<[f64; 9]>);
                        static SCENE_LAST: Mutex<Option<SceneLast>> = Mutex::new(None);
                        let now = [f32::from(m.dark_quartile_median_luma), f32::from(m.median_luma), m.grey_lift_ratio, m.edge_speckle_rate];
                        let previous = {
                            let mut last = SCENE_LAST.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                            let prev = last.as_ref().filter(|(l, _, _)| *l == held_label).map(|(_, v, a)| (*v, *a));
                            *last = Some((held_label.clone(), now, args));
                            prev
                        };
                        // Baseline sidecar `<label>.json`: lets a run after a rebuild (new process)
                        // compare with the run before it. Only target/captures is written.
                        let sidecar = path.with_extension("json");
                        let (previous, baseline) = match previous {
                            Some(p) => (Some(p), "memory"),
                            None => match read_scene_baseline(&sidecar) {
                                Some(p) => (Some(p), "file"),
                                None => (None, "none"),
                            },
                        };
                        let record = json!({"label":held_label,"metrics":now,"arguments":args,"generator":w.generator_version});
                        let baseline_written = serde_json::to_vec_pretty(&record).ok()
                            .is_some_and(|bytes| std::fs::write(&sidecar, bytes).is_ok());
                        let repeat = previous.map(|(p, prev_args)| {
                            let pct = p.iter().zip(now.iter())
                                .map(|(a, b)| (a - b).abs() / a.abs().max(b.abs()).max(1e-3) * 100.0)
                                .fold(0.0_f32, f32::max);
                            let same_arguments = prev_args.is_some() && prev_args == args;
                            json!({"runs":2,"max_delta_pct":pct,"within_half_pct":pct <= 0.5,"previous":p,
                                "same_arguments":same_arguments,"comparable":same_arguments && pct <= 0.5})
                        }).unwrap_or_else(|| json!({"runs":1,"notes":"queue and result again with the same label and arguments"}));
                        Ok(json!({"phase":"result","status":"captured","capture":path,"label":held_label,"repeat":repeat,"arguments":args,
                            "baseline":baseline,"baseline_file":sidecar,"baseline_written":baseline_written,
                            "settle_frames":settle,"generator":w.generator_version,"restored":restored,
                            "idle_waited_frames":CAPTURE_IDLE_WAITED.load(std::sync::atomic::Ordering::Relaxed),
                            "idle_reached":CAPTURE_IDLE_REACHED.load(std::sync::atomic::Ordering::Relaxed),"metrics":{
                            "dark_quartile_median_luma":m.dark_quartile_median_luma,"median_luma":m.median_luma,
                            "grey_lift_ratio":m.grey_lift_ratio,"edge_speckle_rate":m.edge_speckle_rate,"pixels":m.pixels}}))
                    }
                    "release" => {
                        let cancelled = CAPTURE.lock().map(|mut p| p.take().is_some()).unwrap_or(false);
                        CAPTURE_SETTLE.store(0, std::sync::atomic::Ordering::Relaxed);
                        CAPTURE_IDLE_WAIT.store(false, std::sync::atomic::Ordering::Relaxed);
                        let restored = restore(clock, player);
                        world::ambience::refresh(w, player);
                        Ok(json!({"phase":"release","restored":restored,"cancelled":cancelled,
                            "autosave_held":SCENE_AUTOSAVE.lock().map(|a| a.is_some()).unwrap_or(false),
                            "pinned":crate::world::clock_pin().is_some(),"time_of_day":clock.time_of_day(),
                            "feet_m":(player.precise_pos * f64::from(w.voxel_scale.meters())).to_array()}))
                    }
                    _ => Err("phase: expected queue, result or release".into()),
                }
            }
            Request::WeatherSet { weather } => {
                let preset = crate::world::WeatherPreset::from_name(&weather)
                    .ok_or("weather: expected clear, partly, overcast, storm or winter")?;
                clock.set_weather_preset(preset);
                WEATHER_REBUILD.store(true, std::sync::atomic::Ordering::Relaxed);
                let c = clock.cloud_controls();
                Ok(json!({"weather":weather.to_ascii_lowercase(),"coverage":c.coverage,"cumulonimbus":c.cumulonimbus,
                    "scope":"session; the cloud field rebuilds on the next frame"}))
            }
            Request::SkyState {} => {
                let eye = (player.pos * w.voxel_scale.meters()).as_dvec3();
                let planet = w.world_type == crate::world::WorldType::Planet;
                let light = if planet {
                    crate::planet::lighting(clock, clock.cloud_controls(), eye, crate::planet::tick_of(clock))
                } else {
                    clock.lighting()
                };
                let tenth = |v: f32| (v * 10.0).round() / 10.0;
                let stands = |d: glam::Vec3| json!({"bearing_deg":tenth(d.x.atan2(-d.z).to_degrees().rem_euclid(360.0)),
                    "elevation_deg":tenth(d.y.clamp(-1.0, 1.0).asin().to_degrees())});
                Ok(json!({"sun":stands(light.sun_dir),"moon":stands(light.moon_dir),
                    "day":clock.day_index(),"time_of_day":clock.time_of_day(),
                    "local_time":crate::planet::local_time(w.world_type, eye, clock),
                    "source":if planet {"planet rails"} else {"day clock"}}))
            }
            Request::LightTerms {} => {
                let capture = LAST_CAPTURE_PATH.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
                let speckle = match &capture {
                    Some(path) if path.exists() => match image::open(path) {
                        Ok(img) => {
                            let rgb = img.to_rgb32f();
                            let (px, mpx) = speckle_count(&rgb);
                            json!({"speckle_px":px,"speckle_per_mpx":mpx,"capture":path})
                        }
                        Err(e) => json!({"speckle_px":null,"speckle_per_mpx":null,"capture":path,"capture_error":e.to_string()}),
                    },
                    Some(path) => json!({"speckle_px":null,"speckle_per_mpx":null,"capture":path,"capture_error":"capture not written yet"}),
                    None => json!({"speckle_px":null,"speckle_per_mpx":null,"capture":null,"capture_error":"no capture this session"}),
                };
                let mut reply = match crate::render::last_uploaded_lighting() {
                    Some((l, c)) => {
                        let luma = |v: [f32; 3]| 0.2126 * v[0] + 0.7152 * v[1] + 0.0722 * v[2];
                        let scale = |v: [f32; 3], s: f32| [v[0] * s, v[1] * s, v[2] * s];
                        let sun = scale(l.sun_color, l.sun_intensity);
                        let moon = scale(l.moon_color, l.moon_intensity);
                        let direct = [sun[0] + moon[0], sun[1] + moon[1], sun[2] + moon[2]];
                        let ambient = l.ambient_color;
                        let (d, a) = (luma(direct).max(0.0), luma(ambient).max(0.0));
                        let total = d + a;
                        let ratio = |x: f32| if total > 1e-6 { x / total } else { 0.0 };
                        let hi = ambient.iter().copied().fold(f32::MIN, f32::max);
                        let lo = ambient.iter().copied().fold(f32::MAX, f32::min);
                        let ambient_saturation = if hi > 1e-6 { (hi - lo) / hi } else { 0.0 };
                        json!({"uploaded":true,
                            "weather":{"coverage":c.coverage,"density":c.density,"cumulonimbus":c.cumulonimbus},
                            "sun_rgb":sun,"moon_rgb":moon,"ambient_rgb":ambient,
                            "shadow_floor":ratio(a),"direct_fraction":ratio(d),"ambient_saturation":ambient_saturation,
                            "exposure":l.exposure,"daylight":l.daylight,
                            "notes":"linear as uploaded; shadow_floor = ambient share of direct+ambient luma (light left in full shadow)"})
                    }
                    None => json!({"uploaded":false,"weather":null,"sun_rgb":null,"ambient_rgb":null,"shadow_floor":null,
                        "direct_fraction":null,"ambient_saturation":null,"notes":"no frame lighting uploaded yet"}),
                };
                if let (Some(r), Some(s)) = (reply.as_object_mut(), speckle.as_object()) {
                    r.extend(s.clone());
                }
                Ok(reply)
            }
            Request::CaptureSwitchAb { switch, phase, settle_frames, position_m, yaw, pitch } => {
                if !switch.starts_with("VOXEL_") || switch.len() > 64 || !switch.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                    return Err("switch: a VOXEL_ name of up to 64 letters, digits or underscores".into());
                }
                if settle_frames > 600 { return Err("settle_frames: expected 0..=600".into()); }
                let directory = PathBuf::from("target/axiom-dev/ab-capture");
                match phase.as_str() {
                    "a" | "b" | "b_same" => {
                        // b_same writes b.png with the switch still off: the control run that must show zero changed pixels.
                        let on = phase == "b";
                        let mut pending = CAPTURE.lock().map_err(|_| "Capture state unavailable".to_string())?;
                        if pending.is_some() { return Err("A capture is already queued".into()); }
                        std::fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
                        let path = directory.join(if phase == "a" { "a.png" } else { "b.png" });
                        if let Some(p) = position_m {
                            if p.iter().any(|v| !v.is_finite() || v.abs() > 10_000_000.0) { return Err("position_m must be finite and within 10000000 m".into()); }
                        }
                        if let Some(v) = yaw { bounded(v, -std::f32::consts::TAU, std::f32::consts::TAU, "yaw radians")?; }
                        if let Some(v) = pitch { bounded(v, -1.55, 1.55, "pitch radians")?; }
                        if path.exists() { std::fs::remove_file(&path).map_err(|e| e.to_string())?; }
                        // A fresh run starts at `a`: drop an old b.png so compare never pairs it with the new a.png.
                        let stale_b = directory.join("b.png");
                        if phase == "a" && stale_b.exists() { std::fs::remove_file(&stale_b).map_err(|e| e.to_string())?; }
                        // Same pose on both phases: set the camera before the switch so a and b frame the same view.
                        let posed = position_m.is_some() || yaw.is_some() || pitch.is_some();
                        if let Some(p) = position_m {
                            player.precise_pos = glam::DVec3::from_array(p) / f64::from(w.voxel_scale.meters());
                            player.pos = player.precise_pos.as_vec3();
                            player.vel = glam::Vec3::ZERO;
                            player.anchor = None;
                            player.gravity_frame = glam::Quat::IDENTITY;
                        }
                        if let Some(v) = yaw { player.yaw = v; }
                        if let Some(v) = pitch { player.pitch = v; }
                        if position_m.is_some() {
                            world::ambience::refresh(w, player);
                            crate::render::arm_view_fill();
                        }
                        let prior = {
                            let mut saved = AB_PRIOR.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                            match saved.as_ref() {
                                Some((name, prior)) if *name == switch => *prior,
                                _ => {
                                    let found = crate::dev_switches::overrides().into_iter()
                                        .find(|(k, _)| *k == switch).map(|(_, v)| v);
                                    *saved = Some((switch.clone(), found));
                                    found
                                }
                            }
                        };
                        crate::dev_switches::set_override(&switch, Some(on))?;
                        CAPTURE_SETTLE.store(settle_frames, std::sync::atomic::Ordering::Relaxed);
                        *pending = Some(path.clone());
                        let feet = player.precise_pos * f64::from(w.voxel_scale.meters());
                        Ok(json!({"phase":phase,"switch":switch,"switch_on":on,"capture":path,"status":"queued",
                            "prior_override":ab_prior_label(prior),
                            "settle_frames":settle_frames,"settle_held":settle_frames > 0,"posed":posed,"feet_m":feet.to_array(),
                            "yaw":player.yaw,"pitch":player.pitch,
                            "notes":"the capture is taken after settle_frames drawn frames; wait for it before the next phase"}))
                    }
                    "compare" => {
                        let prior = {
                            let mut saved = AB_PRIOR.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                            match saved.take() {
                                Some((name, prior)) if name == switch => prior,
                                other => { *saved = other; None }
                            }
                        };
                        crate::dev_switches::set_override(&switch, prior)?;
                        let load = |name: &str| -> Result<image::Rgb32FImage, String> {
                            let path = directory.join(name);
                            if !path.exists() { return Err(format!("{name} not written yet")); }
                            image::open(&path).map(|i| i.to_rgb32f()).map_err(|e| e.to_string())
                        };
                        let (a, b) = (load("a.png"), load("b.png"));
                        let mut reply = json!({"phase":"compare","switch":switch,"restored":true,
                            "restored_to":ab_prior_label(prior),
                            "a":ab_image_stats(a.as_ref().ok()),"b":ab_image_stats(b.as_ref().ok()),
                            "a_error":a.as_ref().err(),"b_error":b.as_ref().err()});
                        if let (Ok(a), Ok(b), Some(r)) = (&a, &b, reply.as_object_mut()) {
                            r.extend(ab_delta(a, b).as_object().cloned().unwrap_or_default());
                        }
                        // Light and speckle deltas (b minus a) from the per-image counters.
                        let field = |side: &str, key: &str| reply.get(side).and_then(|s| s.get(key)).and_then(Value::as_f64);
                        let delta = |key: &str| field("b", key).zip(field("a", key)).map(|(b, a)| b - a);
                        let (luma_delta, speckle_delta) = (delta("shadowed_mean_luma"), delta("speckle_px"));
                        let identical = reply.get("changed_px").and_then(Value::as_u64).map(|c| c == 0);
                        if let Some(r) = reply.as_object_mut() {
                            r.insert("shadowed_mean_luma_delta".into(), json!(luma_delta));
                            r.insert("speckle_px_delta".into(), json!(speckle_delta));
                            r.insert("identical".into(), json!(identical));
                        }
                        // Read-only shadow luma / grey lift / edge speckle for both images (b minus a).
                        let metrics_a = crate::render::analyze_saved_capture(&directory.join("a.png"), None);
                        let metrics_b = crate::render::analyze_saved_capture(&directory.join("b.png"), None);
                        if let (Ok(ma), Ok(mb), Some(r)) = (&metrics_a, &metrics_b, reply.as_object_mut()) {
                            let set = |m: &crate::render::CaptureMetricsView| json!({"dark_quartile_median_luma":m.dark_quartile_median_luma,
                                "median_luma":m.median_luma,"grey_lift_ratio":m.grey_lift_ratio,"edge_speckle_rate":m.edge_speckle_rate,"pixels":m.pixels});
                            r.insert("metrics_a".into(), set(ma));
                            r.insert("metrics_b".into(), set(mb));
                            r.insert("metrics_delta".into(), json!({
                                "dark_quartile_median_luma":i32::from(mb.dark_quartile_median_luma) - i32::from(ma.dark_quartile_median_luma),
                                "median_luma":i32::from(mb.median_luma) - i32::from(ma.median_luma),
                                "grey_lift_ratio":mb.grey_lift_ratio - ma.grey_lift_ratio,
                                "edge_speckle_rate":mb.edge_speckle_rate - ma.edge_speckle_rate}));
                        }
                        Ok(reply)
                    }
                    "status" => {
                        // Read-only poll: whether the queued capture has been written, so a run waits before the next phase.
                        let queued = CAPTURE.lock().map(|p| p.is_some()).unwrap_or(false);
                        let settle_left = CAPTURE_SETTLE.load(std::sync::atomic::Ordering::Relaxed);
                        let current = crate::dev_switches::overrides().into_iter()
                            .find(|(k, _)| *k == switch).map(|(_, v)| v);
                        let held = AB_PRIOR.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
                            .as_ref().filter(|(name, _)| *name == switch).map(|(_, prior)| *prior);
                        Ok(json!({"phase":"status","switch":switch,"queued":queued,
                            "settle_left":if queued { settle_left } else { 0 },
                            "a_written":directory.join("a.png").exists(),"b_written":directory.join("b.png").exists(),
                            "override":ab_prior_label(current),"run_open":held.is_some(),
                            "prior_override":held.map(ab_prior_label),
                            "notes":"queued false means the last a/b capture was handed to the GPU; run_open means compare has not restored the switch yet"}))
                    }
                    "cancel" => {
                        // Abandons a run: drops a still-queued A/B capture (never another op's capture) and
                        // restores the switch to the override found before the run, without comparing.
                        let dropped = {
                            let mut pending = CAPTURE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                            let ours = pending.as_ref().is_some_and(|p| p.starts_with(&directory));
                            if ours {
                                *pending = None;
                                CAPTURE_SETTLE.store(0, std::sync::atomic::Ordering::Relaxed);
                            }
                            ours
                        };
                        let prior = {
                            let mut saved = AB_PRIOR.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                            match saved.take() {
                                Some((name, prior)) if name == switch => Some(prior),
                                other => { *saved = other; None }
                            }
                        };
                        if let Some(prior) = prior { crate::dev_switches::set_override(&switch, prior)?; }
                        Ok(json!({"phase":"cancel","switch":switch,"dropped_capture":dropped,
                            "restored":prior.is_some(),"restored_to":prior.map(ab_prior_label),
                            "notes":"restored false means no open run held this switch; its override was left as is"}))
                    }
                    _ => Err("phase: expected a, b, b_same, status, compare or cancel".into()),
                }
            }
            Request::Frame { max_width } => {
                let max_width = max_width.unwrap_or(640);
                if !(160..=1280).contains(&max_width) {
                    return Err("max_width: expected 160..=1280".into());
                }
                let directory = world::storage::output_directory("captures");
                std::fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
                let path = directory.join(crate::render::LIVE_FRAME_NAME);
                let mut queued = CAPTURE.lock().map_err(|_| "Capture state unavailable".to_string())?;
                let (snap, started) = crate::render::begin_live_frame(max_width);
                if !started {
                    return Ok(json!({
                        "frame": path,
                        "seq": snap.seq,
                        "width": snap.width,
                        "height": snap.height,
                        "format": "png",
                        "pending": true
                    }));
                }
                if queued.is_some() {
                    crate::render::cancel_live_frame(&path);
                    return Err("A capture is already queued".into());
                }
                *queued = Some(path.clone());
                Ok(json!({
                    "frame": path,
                    "seq": snap.seq,
                    "width": snap.width,
                    "height": snap.height,
                    "format": "png",
                    "pending": false
                }))
            }
        }
    }
}

/// Pixels whose luma differs from their 3x3 median by more than 0.25 (edges use the in-bounds
/// neighbours), and that count per megapixel.
fn speckle_count(rgb: &image::Rgb32FImage) -> (u64, f64) {
    let (w, h) = rgb.dimensions();
    if w == 0 || h == 0 { return (0, 0.0); }
    let luma: Vec<f32> = rgb.pixels().map(|p| 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]).collect();
    let mut count = 0u64;
    let mut window = [0.0f32; 9];
    for y in 0..h {
        for x in 0..w {
            let mut n = 0;
            for dy in -1i64..=1 {
                for dx in -1i64..=1 {
                    let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                    if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 { continue; }
                    if let Some(v) = luma.get(ny as usize * w as usize + nx as usize) { window[n] = *v; n += 1; }
                }
            }
            let cell = &mut window[..n];
            cell.sort_by(|a, b| a.total_cmp(b));
            let median = cell.get(n / 2).copied().unwrap_or(0.0);
            let centre = luma.get(y as usize * w as usize + x as usize).copied().unwrap_or(0.0);
            if (centre - median).abs() > 0.25 { count += 1; }
        }
    }
    (count, count as f64 * 1_000_000.0 / (w as f64 * h as f64))
}

fn ab_luma(p: &image::Rgb<f32>) -> f32 { 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2] }

/// Per-image A/B stats: shadowed pixels are luma below 0.2; speckle from `speckle_count`.
fn ab_image_stats(rgb: Option<&image::Rgb32FImage>) -> serde_json::Value {
    let Some(rgb) = rgb else { return json!({"exists":false}); };
    let (mut n, mut sum) = (0u64, 0.0f64);
    for p in rgb.pixels() {
        let l = ab_luma(p);
        if l < 0.2 { n += 1; sum += l as f64; }
    }
    let (px, mpx) = speckle_count(rgb);
    json!({"exists":true,"width":rgb.width(),"height":rgb.height(),"shadowed_px":n,
        "shadowed_mean_luma":if n > 0 { sum / n as f64 } else { 0.0 },"speckle_px":px,"speckle_per_mpx":mpx})
}

/// Changed pixels (luma differs by more than 1/255) and mean absolute luma delta over the image.
fn ab_delta(a: &image::Rgb32FImage, b: &image::Rgb32FImage) -> serde_json::Value {
    if a.dimensions() != b.dimensions() {
        return json!({"changed_px":null,"mean_abs_luma_delta":null,"delta_error":"image sizes differ"});
    }
    let (mut changed, mut sum, mut total) = (0u64, 0.0f64, 0u64);
    for (pa, pb) in a.pixels().zip(b.pixels()) {
        let d = (ab_luma(pa) - ab_luma(pb)).abs();
        if d > 1.0 / 255.0 { changed += 1; }
        sum += d as f64;
        total += 1;
    }
    json!({"changed_px":changed,"mean_abs_luma_delta":if total > 0 { sum / total as f64 } else { 0.0 }})
}

fn bounded(value: f32, lo: f32, hi: f32, name: &str) -> Result<(), String> {
    if value.is_finite() && (lo..=hi).contains(&value) { Ok(()) } else { Err(format!("{name}: expected {lo}..{hi}")) }
}

fn describe_action() -> String { "describe".into() }

fn describe(system: Option<&str>) -> Result<Value, String> {
    let controls = [
        ("natural_density_max","Mana density ceiling",1.05,1.95,"x",0.05),
        ("mana_recovery_max","Mana regeneration cap",1.0,12.0,"x",0.5),
        ("health_recovery_max","Health regeneration cap",1.0,6.0,"x",0.25),
        ("particles","Particle density",0.0,2.0,"x",0.1),
        ("mist","Local mist",0.0,2.0,"x",0.1),
        ("colour_grade","Local colour",0.0,2.0,"x",0.1),
        ("transition_speed","Transition speed",0.1,6.0,"1/s",0.1),
    ].map(|(key,label,min,max,unit,step)| json!({"key":key,"label":label,"type":"number","min":min,"max":max,"unit":unit,"step":step}));
    let all = json!({
        "ambience":{"mode":"live","scope":"session","source":"crates/app/src/world/ambience.rs","controls":controls,
            "switches":[{"key":"sparkles","label":"Sparkles","type":"boolean"}],"values":world::ambience::tuning()},
        "materials":{"mode":"live","scope":"session","source":"crates/app/src/material_studio.rs","families":material_studio::families(),
            "tint_range":[0.0,2.0],"roughness_range":[0.08,1.0],"reflectance_range":[0.0,1.0]},
        "models":{"mode":"live","scope":"session","source":"crates/app/src/mesh/models/voxel_asset.rs",
            "format":"size 8 8 8 or size 16 16 16 text voxels","max_bytes":16384,"loaded_assets":voxel_asset::loaded_assets(),
            "limits":"Factory voxel assets loaded in the scene; rigged GLB, collision and new block IDs require rebuild"},
        "engine":{"protocol":1,"build_version":env!("CARGO_PKG_VERSION"),"undo_limit":16,
            "megastructure":{"tune_key":"megastructure_far_detail","label":"Megastructure far detail","default":false,
                "far_detail":world::orbital::megastructures::far_detail(),"vertices_emitted":world::orbital::megastructures::vertices_emitted()},
            "lod_cache":{"tune_key":"lod_cache_mib","min":16,"max":512,"default":64,"mib":crate::render::lod_cache_mib(),
                "hits":crate::render::lod_cache_counters().0,"misses":crate::render::lod_cache_counters().1,
                "evictions":crate::render::lod_cache_counters().2,"hit_rate":crate::render::lod_cache_hit_rate(),
                "reset_key":"lod_cache_reset_counters",
                "entries":{"tune_key":"lod_cache_entries","min":256,"max":8192,"default":512,"limit":crate::render::cache_entry_limit(),
                    "evicted_by_count":crate::render::lod_cache_evictions_by_cause().0,"evicted_by_bytes":crate::render::lod_cache_evictions_by_cause().1}},
            "sections":["world","player","location","look","machine","tuning","models","objectives","culling","residency","streaming","memory"],
            "residency":"integers only, no timings: resident_chunks, coords_hash (seeded FNV-1a over sorted chunk coords, hex), pending_changed_cells, dirty_regions; replay-safe. Also bands_near_m (64) and bands {near_voxels, served_frame, near|far: {voxel|mesh|arena: {chunks,total_bytes,mean_bytes,p95_bytes}}} from the last streamed frame after a request (null until served; read twice)",
            "operations":["frame_rules","conversion_probe","perform_probe","entity_anim","resident_records","mixer_probe","ca_region_probe","resident_stats","chunk_memory","item_ledger","rad_world_probe","text","description_probe","politics_state","tool_workshop_probe","prep_state","drone","describe","inspect","survey","tune","cull","material","model","undo","reset","vitals","perks","camera","walk","hands","time","view","capture","frame","frame_style","sky_state","weather_set","spells","spell_def","reload_table","wand","perf",
                "command","systems","fill","probe","bodies","hedrons","chest_probe","block_data_probe","tnt_probe","sandbox_observe","rune_preview","region_errors","chi","enemies","spawn_enemy","clear_enemies","bestiary","machine_kinds","machine","machines","place_machine","place_shell","set_machine","step_factory","machine_test","replay","layout","residents","habitat_state","observe","sequence","industry_probe","production_probe","quarry_probe","storage_state","aspect_state","bin_network","rigid_probe","body_probe","multiplayer_probe, wildlife_probe, zone_probe","low_spec_probe","low_spec_preset_probe","kernel_pool_state", "wind_scale_probe","kernel_skip_probe","brick_pool_stats","brick_observe","inventory_probe","pickup_drops","entity_transport_state","link_probe","transmission_state","factory_state", "plan_probe", "ca_region_state","activity_state","industry_config","gate_probe","crop_probe","save_state","climate_probe","climate_field","soil_field","land_share_probe","spell_probe","power_probe","emp_probe","ports","genetics","enchant","pile_probe","content_probe","moderator_probe","biome_probe","site_probe","biome_variant_probe","crash_log","emote_state","gear_state", "wire_probe","radiation_probe","factory_act","sides_probe","field_emitter","power_balance","altar_check","overview","signal_observe","route","nav_observe","hazard_probe","player_probe","realm_probe","profile_probe","replication_probe", "digest_probe", "region_state", "circle_probe","encounter_placement","night_probe","burrower_probe","music_mood_probe","chisel_probe", "guidebook_probe", "boss_state","blade_probe", "interest_probe","boiling_probe","brewing_fuel_probe","advancement_probe","vm_probe","sim_thread_probe","purpose_probe", "ripple_probe", "cast_eval_probe","storm_index_probe","water_probe", "explain_recall_probe", "footstep_probe", "viewmodel_observe","kill_drop_probe","ground_mesh_probe","volcano_probe","planet_climate","far_region_probe","far_voxel_stats","analyzer_probe","smeltery_probe","tool_trait_probe","log_probe","reaction_probe","fence_link_probe","thin_probe","landmark_probe","save_magic_probe","pref_probe","turret_probe","hell_gate_probe","megastructure_probe","crater_probe","charge_probe","boss_probe","interact_probe","food_probe","exchange_probe", "turtle_probe", "lift_probe","train_probe","transmute_probe","headless_observe","claims_roundtrip_probe", "bases_probe","stats_probe", "records_probe","rider_probe", "freight_probe", "quarter_probe","field_probe","goal_giver", "zone_layer_probe", "plot_probe","mining_probe","crew_probe", "station_probe", "fixed_pos_probe","orbital_receiver_probe","identity_probe", "chunk_pace","unit_budget_probe","plane_probe","pulse_probe","routing_probe","travel_inspect","induction_probe","boiler_probe","script_probe", "recipe_probe","multiblock_probe", "isotope_probe","portable_probe","turbine_probe", "guide_probe", "headless_proof","shader_sources_probe","shader_check","structure_language_audit", "golden_probe", "anchor_probe","reliquary_probe", "blueprint_library","swarm_probe","discovery_drop_roll","habitat_observe","world_actions_probe", "quality_probe","detmath_probe","session_probe","cellular_debt", "water_stats","server_files","powder_liquid_probe","world_context_probe","contact_probe","keyed_version","voice_probe", "comfort","clips_probe","rapid_fire_clip_probe","cast_hold_probe","viewmodel_probe","wand_dim_probe","chest_io_probe","chip_action_probe","wand_draw","switches","pad_probe","verify_fresh","observe_main","appearance_state","gameplay_mark","pacing_probe","photo_mode_probe","profile_probe","lobby_server_state","orbital_chart_budget","navigation_probe","orbital_probe"],
            "layout":{"actions":["describe","set","reset","reroll","save","export","view"],"world":"gilded",
                "set":"values {field: number | bool | \"#rrggbb\"}; resident chunks regenerate","reroll":"seed: shapes from another seed, light kept",
                "save":"writes the world sidecar gilded_layout.ron","view":"view: review camera name (creative or spectator)"},
            "machines":{"machine_test":"position, kind? (places), facing?, set {mode,target,enabled,recipe,filter (-1 clears),energy,upgrade,water,input {resource:count},clear_output}, ticks, probe? -> end state + changed fields",
                "max_ticks":machine::MAX_STEPS,"step_s":crate::simulation::STEP_SECONDS,"report":"defaults omitted; off=disabled",
                "resources":engine_content::factory_resources::NAMES.as_slice()},
            "replay":{"request":"ticks 1..max_ticks, sections? (inspect names, default world + civilization; reply always adds residency {chunks_a,chunks_b,hash_a,hash_b,same}), log? (assets/scenarios/replay/*.ron: adds checkpoint {steps,equal,mismatches,checkpoint_bytes,first_divergent_step,steps_per_s})","max_ticks":REPLAY_MAX_TICKS,
                "reply":"hash_a, hash_b, same, start_a/start_b + restored, summary (run b final view), note",
                "scope":"factory steps twice from one save-codec factory snapshot; voxels, inventory and clock are not rewound"},
            "wand":{"build":{"tier":"1..3","mode":"0 ordered,1 twin,2 trigger,3 rapid,4/5 grimoire","rank":"0..20","seed":"found-wand seed, 0 crafted","slots":"spell ids, 8 = empty","rare":"bitmask, omitted = all found","health":"0.01..1","foe_visible":"bool"},
                "equip":"mints the build into an empty hotbar slot of the open world","world_required":"equip only"},
            "survey":{"radius_m":[4,2048],"samples":9,"scope":"generated terrain; local flora and structures require visiting"},
            "walk":{"avoid_hazards":true,"scope":"optional stop for visible lava or a drop in resident terrain"},
            "manyfold":{"use_weight":"optional boolean; presses the ordinary pickup/throw action once", "scope":"weight, socket, shutter and active fixed folds"},
            "rebuild_required":["new block IDs","new native behavior","embedded catalogs","rigged model topology"],
            "docs":"tools/axiom-dev/ENGINE_WORKBENCH.md"}
    });
    match system { Some(name) => all.get(name).cloned().ok_or_else(|| "System must be ambience, materials, models or engine".into()), None => Ok(all) }
}

fn inspect(w: &mut World, player: &Player, clock: &DayNightCycle, sections: &[String]) -> Result<Value, String> {
    let defaults = ["player".into(),"location".into()];
    let sections = if sections.is_empty() { &defaults[..] } else { sections };
    if sections.len() > 9 || sections.iter().any(|s| !["world","player","location","look","machine","tuning","models","objectives","civilization","checks","culling","jobs","residency","streaming","render_telemetry","pipelines","memory"].contains(&s.as_str())) {
        return Err("Choose up to nine sections from describe engine".into());
    }
    world::ambience::refresh(w, player);
    let a = &w.adventure;
    let scale = w.voxel_scale.meters();
    // Fixed-camera review scenes set the render pose directly, like precise_eye.
    let feet = if player.precise_pos.as_vec3() == player.pos { player.precise_pos } else { player.pos.as_dvec3() };
    let mut out = serde_json::Map::new();
    for section in sections {
        let value = match section.as_str() {
            "world" => json!({"seed":w.seed,"generator":w.generator_version,"freight_ledger_residual":w.orbital.dynamics.ledger_residual(),"kind":format!("{:?}",w.world_type),"voxel_m":scale,
                "mode":w.rules.mode.label(),"time_of_day":clock.time_of_day(),"day":clock.day_index(),"resident_chunks":w.chunks.len(),
                "machines":w.factory.nodes.len(),"waste_lots":w.industry.radiation.sources.len(),"failure_ledger":w.factory.chips.production.with_voided(w.factory.stats.ledger.report(w.factory.stats.cooling.len())),"assembled_bodies":w.bodies.bodies.len(),"blocked_bodies":w.bodies.blocked_count(),"driven_bodies":w.bodies.driven_count(),"enemies":a.enemies.len(),"projectiles":a.projectiles.len(),
                "radiation":{"enabled":w.rules.systems.enabled("radiation_decay"),"tick":w.industry.radiation.tick,
                    "sources":w.industry.radiation.sources.len(),"atoms":w.industry.radiation.atoms(),
                    "heat_mw":w.industry.heat_mw,"heat_mw_ticks_per_energy":world::industry::radiation::table().mw_ticks_per_energy,
                    "heat_charge_cap":world::industry::radiation::table().charge_cap,
                    "exposed_chunks":w.industry.nuclear.exposure.len(),"exposure_peak":w.industry.nuclear.peak(),
                    "exposure_period":world::industry::radiation::table().ledger_period,                    "exposure_here":w.industry.nuclear.at(world::industry::radiation::player_chunk(player)),
                    "exposure_harm_above":world::industry::radiation::table().harm_above,
                    "exposure_harm_period":world::industry::radiation::table().harm_period,
                    "exposure_harm_milli":world::industry::radiation::table().harm_milli,
                    "exposure_gear_cut_percent":world::industry::radiation::table().gear_cut_percent,
                    "gear_tier_rows":world::industry::radiation::table().gear.len(),
                    "exposure_harm_worn_milli":world::industry::radiation::harm_milli_worn(w),
                    "dose_gear_cut_percent":world::industry::radiation::table().dose_gear_cut_percent,
                    "dose_gear_cut_worn_percent":world::industry::radiation::dose_gear_cut_worn(w),                    "dose_hurt_worn_milli":world::industry::radiation::dose_hurt_milli_worn(w,w.industry.dose),
                    "dose":w.industry.dose,"safe_dose":world::industry::radiation::table().safe_dose,"reach_cells":world::industry::radiation::table().reach_cells,
                    "plane_spread_cells":world::industry::radiation::table().spread_cells,
                    "radiation_table_built_in":world::industry::radiation::built_in_live()},
                "dimensions":{"enabled":w.rules.systems.enabled("dimensions"),"flags":w.dimensions.flags,"save_version":world::storage::SAVE_VERSION,
                    "can_enter":world::adventure::dimension_can_enter(w),
                    "planet":{"mana_factor":a.location.planet_mana_factor(),"hazard_factor":a.location.planet_hazard_factor(),"magnetic_factor":a.location.planet_magnetic_factor(),
                        "day_rate":world::ambience::planet_day_rate(w),"gravity_factor":world::ambience::dimension_gravity_factor(w)}},
                "gallery_exit_m":(w.world_type.realm() == Some(engine_voxel::RealmKind::Lightless)
                    && w.generator_version == engine_worldgen::lightless::ARRIVAL_GALLERY_GENERATOR)
                    .then(|| engine_worldgen::lightless::gallery_exit(w.seed)).flatten().map(|p| p.to_array())}),
            "player" => json!({"feet_m":(feet * f64::from(scale)).to_array(),"yaw":player.yaw,"pitch":player.pitch,
                "grounded":player.on_ground,"flying":player.flying,"underwater":player.underwater,
                "health":a.health,"health_max":a.max_health(),"mana":a.mana,"mana_max":a.max_mana(),"hunger":a.hunger,"thirst":a.thirst,
                "steps":crate::simulation::thread::report()}),
            "location" => {
                let density = a.mana_density();
                a.location.reading().map_or(json!({"ready":false,"density":density}), |s| json!({"ready":true,"name":s.place.name,
                    "sample_m":s.position.to_array(),"density":density,"mana_regen_x":world::ambience::mana_recovery(density),
                    "health_regen_x":world::ambience::health_recovery(density),"poison_hp_s":world::adventure::affinity::poison_dps(density),
                    "vitality":s.place.vitality,"sparkles":s.place.sparkles,"sparkles_enabled":world::ambience::tuning().sparkles,
                    "particle_scale":world::ambience::tuning().particles,"motes":s.place.motes,"drift":s.place.drift,
                    "mist":s.place.mist,"sky":s.around.sky,"cave":s.around.underground,"water":s.around.water,
                    "water_motion":s.around.water_motion,"flora":s.around.flora,"shielded":a.location.shielded}))
            }
            "orbital_passes" => {
                let (evaluated, deferred, mode) = world::orbital::passes::pass_stats();
                let (refreshes, max_per_call) = world::orbital::passes::pass_call_stats();
                json!({"evaluated":evaluated,"deferred":deferred,"budget_mode":mode,
                    "refreshes":refreshes,"max_per_call":max_per_call,
                    "cursor":world::orbital::passes::pass_cursor(w),
                    "chart_digest":format!("{:016x}", world::orbital::passes::live_chart_digest(w)),
                    "pending":world::orbital::passes::pending(w),
                    "units_per_call":world::orbital::passes::PASS_UNITS_PER_CALL,
                    "max_per_tick":world::orbital::passes::pass_tick_stats().0,
                    "units_per_tick":world::orbital::passes::pass_tick_stats().1,
                    "ticks":world::orbital::passes::pass_tick_stats().2,
                    "last_tick":world::orbital::passes::pass_tick_stats().3,
                    "saturated_ticks":world::orbital::passes::pass_saturated_ticks(),
                    "chart_ticks":world::orbital::passes::pass_chart_ticks().0,
                    "charts_done":world::orbital::passes::pass_chart_ticks().1,
                    "world_switch":w.rules.systems.enabled(world::orbital::passes::SYSTEM_ID),
                    "refresh_source":if world::orbital::passes::tick_driven(w) {"tick"} else {"frame"},
                    "tick_refreshes":world::orbital::passes::pass_tick_driven(),
                    "clock_free":mode != "timed",
                    "switch_key":"orbital_pass_unit_budget","reset_key":"orbital_pass_reset_counters"})
            }
            "streaming" => {
                let s = crate::render::streaming_snapshot();
                let chunks = w.chunks.len() as u64;
                let (built, pooled, live, slack) = crate::mesh::built_mesh_memory();
                let mesh_capacity = json!({"scratch_pool":crate::mesh::scratch_pool_enabled(),"built":built,
                    "pooled":pooled,"live_bytes":live,"slack_bytes":slack,
                    "slack_bytes_per_mesh":slack.checked_div(built).unwrap_or(0)});
                let io = w.regions.view.io_stats();
                let region_io = json!({"reads":io.reads,"writes":io.writes,"read_bytes":io.read_bytes,
                    "write_bytes":io.write_bytes,"read_ms_p50":io.read_ms_p50,"read_ms_p95":io.read_ms_p95,
                    "write_ms_p50":io.write_ms_p50,"write_ms_p95":io.write_ms_p95});
                let (armed, ms, frames, fill_chunks, rate) = crate::render::view_fill_snapshot();
                let (fill_view, missing_start, missing_now) = crate::render::view_fill_detail();
                let (near_ms, near_frames, first_upload_ms) = crate::render::view_fill_near();
                let (timed_out, timeout_ms) = crate::render::view_fill_timeout();
                let fill = json!({"armed":armed,"ms":ms,"frames":frames,"chunks":fill_chunks,"chunks_per_s":rate,
                    "view_distance_chunks":fill_view,"missing_start":missing_start,"missing_now":missing_now,
                    "near_ms":near_ms,"near_frames":near_frames,"timed_out":timed_out,"timeout_ms":timeout_ms,
                    "first_upload_ms":first_upload_ms,
                    "previous":crate::render::view_fill_previous().map(|(p_ms, p_chunks, p_rate, p_view, p_done)| json!({
                        "ms":p_ms,"chunks":p_chunks,"chunks_per_s":p_rate,"view_distance_chunks":p_view,"completed":p_done,
                        "delta_ms":ms - p_ms,
                        "near_ms":crate::render::view_fill_previous_near().map_or(-1.0, |n| n.0),
                        "frames":crate::render::view_fill_previous_near().map_or(0, |n| n.1),
                        "first_upload_ms":crate::render::view_fill_previous_near().map_or(-1.0, |n| n.2),
                        "timed_out":crate::render::view_fill_previous_near().is_some_and(|n| n.3),
                        "missing_start":crate::render::view_fill_previous_missing().map_or(-1, |m| m.0),
                        "near_frames":crate::render::view_fill_previous_missing().map_or(0, |m| m.1),
                        "ms_per_missing_chunk":crate::render::view_fill_previous_missing().map_or(-1.0, |m| m.2)}))});
                let (mesh_p50, mesh_p95, mesh_max, meshes_per_s) = crate::render::live_mesh_summary();
                let live_mesh = json!({"p50_ms":mesh_p50,"p95_ms":mesh_p95,"max_ms":mesh_max,
                    "meshes_per_s":meshes_per_s,"samples":crate::render::live_mesh_samples(),
                    "near_detail_vertices":crate::mesh::near_detail_vertices(),
                    "near_detail":crate::mesh::ground_detail().label(),
                    "near_detail_forced":crate::mesh::ground_detail_forced(),
                    "near_detail_by_level":crate::mesh::GroundDetail::ALL.iter().zip(crate::mesh::near_detail_by_level())
                        .zip(crate::mesh::near_detail_micros_by_level())
                        .map(|((l, (v, m)), us)| (l.label().to_string(), json!({"vertices":v,"meshes":m,
                            "detail_ms":us as f64 / 1000.0,
                            "avg_detail_us":if m == 0 { 0.0 } else { us as f64 / m as f64 }})))
                        .collect::<serde_json::Map<String, serde_json::Value>>(),
                    "turf_relief":crate::mesh::turf_relief_on(),
                    "turf_relief_vertices":crate::mesh::turf_relief_vertices()});
                let c = crate::render::catch_up_snapshot();
                let hist = crate::render::catch_up_history();
                let p = hist.previous;
                let previous = json!({"ms":p.ms,"frames":p.frames,"chunks":p.chunks,
                    "peak_upload_bytes":p.peak_upload_bytes,
                    "chunks_per_ms":crate::render::chunks_per_ms(&p),"view_distance":p.view_distance,
                    "peak_backlog":p.peak_backlog,"upload_bytes":p.upload_bytes,
                    "upload_bytes_per_ms":crate::render::upload_bytes_per_ms(&p),
                    "ms_per_frame":crate::render::ms_per_frame(&p),"first_chunk_ms":p.first_chunk_ms});
                let catch_up = json!({"ms":c.ms,"frames":c.frames,"chunks":c.chunks,
                    "peak_upload_bytes":c.peak_upload_bytes,"active":c.active,
                    "upload_bytes":c.upload_bytes,
                    "upload_bytes_per_ms":crate::render::upload_bytes_per_ms(&c),
                    "ms_per_frame":crate::render::ms_per_frame(&c),
                    "first_chunk_ms":c.first_chunk_ms,
                    "chunks_per_ms":crate::render::chunks_per_ms(&c),
                    "view_distance":c.view_distance,"peak_backlog":c.peak_backlog,
                    "runs":hist.runs,"previous":previous,
                    // Noise between the last two runs at one view distance; 0 when not comparable.
                    "comparable":crate::render::ms_spread_pct(&c, &p).is_some(),
                    "ms_spread_pct":crate::render::ms_spread_pct(&c, &p).unwrap_or(0.0)});
                let (src_packed, src_dense, src_repacked, src_bytes) = crate::render::stream_sources();
                let sources = json!({"packed":src_packed,"dense":src_dense,"repacked":src_repacked,
                    "bytes":src_bytes,"repack":crate::render::stream_repack()});
                let out = json!({"sources":sources,"live_mesh":live_mesh,"region_io":region_io,"budget_used_bytes":s.budget_used,"budget_mib":s.budget_mib,"lod_cache_bytes":s.cache_bytes,
                    "fading_bytes":s.fading_bytes,"jobs_sent":s.jobs_sent,"jobs_completed":s.jobs_completed,
                    "lane_full_rejections":s.lane_full_rejections,"backlog":s.backlog,"peak_backlog":s.peak_backlog,
                    "drained":s.backlog == 0,"frames":s.frames,
                    "coarse_ring":crate::render::terrain_coarse_ring_counters(),
                    "fill":fill,
                    "catch_up":catch_up,
                    "mesh_evictions":crate::render::mesh_eviction_counters().0,
                    "mesh_returns":crate::render::mesh_eviction_counters().1,
                    "mesh_evict_headroom_pct":crate::render::mesh_evict_headroom_pct(),
                    "mesh_evict_passes":crate::render::mesh_evict_passes(),
                    "near_evicted":crate::render::mesh_near_evicted(),
                    "near_guard":crate::render::mesh_near_guard_on(),
                    "near_guard_passes":crate::render::mesh_near_guard_passes(),
                    "near_spared":crate::render::mesh_near_spared(),
                    "frames_since_backlog":s.frames_since_backlog,"lane_full_since_reset":s.lane_full_since_reset,
                    "stage_cap_frames":s.stage_cap_frames,
                    "occlusion_walk":{"walks":s.occlusion_walks,"time_cut":s.occlusion_walks_time_cut,
                        "cell_cut":s.occlusion_walks_cell_cut,"cells_visited_last":s.occlusion_cells_visited_last,
                        "budget_us":s.occlusion_walk_budget_us,"oversize_boxes":s.occlusion_oversize_boxes,
                        // Shares of all walks cut short; 0 before any walk ran.
                        "time_cut_share":if s.occlusion_walks == 0 { 0.0 } else { s.occlusion_walks_time_cut as f64 / s.occlusion_walks as f64 },
                        "cell_cut_share":if s.occlusion_walks == 0 { 0.0 } else { s.occlusion_walks_cell_cut as f64 / s.occlusion_walks as f64 },
                        // Since the last `cull` budget change, for before/after comparison.
                        "since_budget":walks_since_budget()},
                    "stream_completions":crate::render::stream_stage().0,
                    "stream_stage_ms":crate::render::stream_stage().1,
                    "backlog_peak_reset_key":"streaming_reset_backlog_peak",
                    "budget_fraction":if s.budget_mib == 0 { 0.0 } else { s.budget_used as f64 / (s.budget_mib * 1024 * 1024) as f64 },
                    "jobs_per_s":s.jobs_per_s,"planning_peak":s.planning_peak,"resident_chunks":chunks,
                    "job_ms_p50":s.job_ms_p50,"job_ms_p95":s.job_ms_p95,"job_ms_max":s.job_ms_max,
                    "job_samples":s.job_samples,
                    "job_ms_p99":s.job_ms_p99,"job_recorded":s.job_recorded,
                    "job_stamps_evicted":s.job_stamps_evicted,
                    "job_sample_view_chunks":s.job_sample_view_chunks.map(|(lo, hi)| json!({"min":lo,"max":hi})),
                    "edit_latency_ms":{"p50":s.edit_latency_ms.p50,"p95":s.edit_latency_ms.p95,
                        "max":s.edit_latency_ms.max,"samples":s.edit_latency_ms.samples,
                        "p99":s.edit_latency_ms.p99,"recorded":s.edit_latency_ms.recorded,
                        "ring_wrapped":s.edit_latency_ms.recorded > s.edit_latency_ms.samples},
                    "edit_queue_ms":{"p50":s.edit_queue_ms.p50,"p95":s.edit_queue_ms.p95,
                        "max":s.edit_queue_ms.max,"samples":s.edit_queue_ms.samples,
                        "p99":s.edit_queue_ms.p99,"recorded":s.edit_queue_ms.recorded,
                        "ring_wrapped":s.edit_queue_ms.recorded > s.edit_queue_ms.samples},
                    // Share of the edit-to-visible p95 spent waiting for dispatch.
                    "edit_queue_share_p95":if s.edit_latency_ms.p95 > 0.0 { (s.edit_queue_ms.p95 / s.edit_latency_ms.p95).min(1.0) } else { 0.0 },
                    "edits_superseded":s.edits_superseded,"edits_dropped":s.edits_dropped,
                    "edits_lane_blocked":s.edits_lane_blocked,"edit_lane_full_hits":s.edit_lane_full_hits,
                    "edits_pending":s.edits_pending,"oldest_pending_edit_ms":s.oldest_pending_edit_ms,
                    "edit_latency_reset_key":"streaming_reset_edit_latency",
                    "edit_sample_view_chunks":s.edit_sample_view_chunks.map(|(lo, hi)| json!({"min":lo,"max":hi})),
                    "edit_samples_mixed_view":s.edit_sample_view_chunks.is_some_and(|(lo, hi)| lo != hi),
                    "view_distance_chunks":crate::render::render_distance_settings().view_distance_chunks,
                    "mesh_bytes_per_chunk":(s.budget_used + s.cache_bytes).checked_div(chunks).unwrap_or(0),
                    "mesh_capacity":mesh_capacity,
                    "lod_cache_entry_limit":crate::render::cache_entry_limit(),
                    "evicted_by_count":crate::render::lod_cache_evictions_by_cause().0,
                    "evicted_by_bytes":crate::render::lod_cache_evictions_by_cause().1,
                    "lod_cache_window_s":crate::render::lod_cache_window_secs(),
                    "lod_cache_hit_rate":crate::render::lod_cache_hit_rate(),
                    "evictions_per_min":{"total":crate::render::lod_cache_evictions_per_min().0,
                        "by_count":crate::render::lod_cache_evictions_per_min().1,
                        "by_bytes":crate::render::lod_cache_evictions_per_min().2}});
                let mut out = out;
                let u = crate::render::upload_frames();
                if let Some(map) = out.as_object_mut() {
                    map.insert("upload".into(), json!({"bytes_p50":u.bytes_p50,"bytes_p95":u.bytes_p95,
                        "bytes_max":u.bytes_max,"writes_p95":u.writes_p95,"capped_frames":u.capped_frames,
                        "capped_share":u.capped_share,"pending":u.pending,"samples":u.samples,"recorded":u.recorded,
                        "capped_by":{"time":u.capped_by_time,"count":u.capped_by_count,"staging":u.capped_by_staging},
                        "window_capped_frames":u.window_capped_frames,"capped_bytes_p50":u.capped_bytes_p50,
                        "uncapped_bytes_p50":u.uncapped_bytes_p50,"window_capped_share":u.window_capped_share,
                        "bytes_p99":u.bytes_p99,"writes_max":u.writes_max,
                        "capped_streak_max":u.capped_streak_max,"window_bytes_total":u.window_bytes_total}));
                    map.insert("upload_reset_key".into(), json!("streaming_reset_backlog_peak"));
                    let a = crate::render::arena_fill();
                    map.insert("arena".into(), json!({"capacity_bytes":a.capacity_bytes,"live_bytes":a.live_bytes,
                        "free_runs":a.free_runs,"largest_free_bytes":a.largest_free_bytes,
                        "fragmentation":a.fragmentation(),
                        "capacity_bytes_per_resident_chunk":a.capacity_bytes.checked_div(chunks as u64).unwrap_or(0)}));
                    let p = crate::render::arena_peak();
                    map.insert("arena_peak".into(), json!({"capacity_bytes":p.capacity_bytes,
                        "live_bytes":p.live_bytes,"fragmentation":p.fragmentation,
                        "reset_key":"streaming_reset_backlog_peak"}));
                }
                out
            }
            "machine" => look_cell(w, player).and_then(|c| world::factory::probe(w, c)).map_or(Value::Null, |p| machine::json(&p)),
            "look" => world::raycast_block(w,player.eye(w.voxel_scale),player.forward_dir(),8.0/scale)
                .map_or(Value::Null, |(p,_)| json!({"cell":p.to_array(),"block":w.get(p).display_name(),"solid":w.get(p).is_solid()})),
            "tuning" => serde_json::to_value(world::ambience::tuning()).unwrap_or(Value::Null),
            "models" => json!({"loaded":voxel_asset::loaded_assets(),"overridden":voxel_asset::previews().keys().collect::<Vec<_>>()}),
            "civilization" => json!({
                "generated": engine_worldgen::civilization::enabled(&w.sample_config()),
                "community": world::farming::jobs::communities::report(w),
                "citizen_jobs": engine_content::citizen_jobs::builtin().map(|c| c.jobs.len()).unwrap_or(0),
                "citizen_assigned": engine_content::citizen_jobs::builtin().map(|c| engine_content::citizen_jobs::assign_jobs(&c, 1, 3, 7).len()).unwrap_or(0),
                "citizen_on_shift_noon": engine_content::citizen_jobs::builtin().map(|c| engine_content::citizen_jobs::on_shift_count(&c, 6000)).unwrap_or(0),
                "citizen_home_jobs_tier3": engine_content::citizen_jobs::builtin().map(|c| engine_content::citizen_jobs::home_jobs(&c, 3, 7).len()).unwrap_or(0),
                "citizen_on_shift_night": engine_content::citizen_jobs::builtin().map(|c| engine_content::citizen_jobs::on_shift_count(&c, 20000)).unwrap_or(0),
                "theurgy_tiers":engine_content::reputation::TIERS.iter().filter(|t| t.faction == "theurgy").count(),
                "theurgy_to_next_at_30": engine_content::reputation::points_to_next("theurgy", 30),
                "theurgy_tier_at_30": engine_content::reputation::tier_name("theurgy", 30),
                "theurgy_advanced_min": engine_content::reputation::min_for_unlock("theurgy", "rituals_advanced"),
                "theurgy_unlocks_at_75": engine_content::reputation::unlock_count("theurgy", 75),
                "theurgy_advanced_at_25":engine_content::reputation::unlocked("theurgy", 25, "rituals_advanced"),
                "theurgy_advanced_at_75": engine_content::reputation::unlocked("theurgy", 75, "rituals_advanced"),
                "theurgy_start_tier":engine_content::reputation::tier_for("theurgy", 0).map(|t| t.tier.clone()).unwrap_or_default(),
                "dimensions": if w.rules.systems.enabled("automation") {
                    engine_content::dimension_defs().iter().map(|d| json!({"id":d.id,"parent":d.parent,"face_edge_m":d.face_edge_m,"gravity":((d.gravity as f64) * 1000.0).round() / 1000.0,"seed":engine_content::dimension_seed(w.seed as u64, &d.id)})).collect::<Vec<_>>()
                } else { Vec::new() },
                "inserter_variants": if w.rules.systems.enabled("automation") {
                    engine_content::inserter_rows().iter().map(|r| json!({"id":r.id,"reach":r.reach,"per_move":engine_content::inserter_move(r, u32::MAX, u32::MAX),"period_steps":r.period_steps,"filter_slots":r.filter_slots,"move_source3_room1":engine_content::inserter_move(r, 3, 1),"competing_reserved_cap5":({ let mut held = std::collections::BTreeMap::new(); let a = engine_content::inserter_reserve(&mut held, 0, 5, r.stack); engine_content::inserter_reserve(&mut held, 0, 5, r.stack) + a }),"filter_pass_unlisted":engine_content::inserter_filter_allows(r, &[1], 2)})).collect::<Vec<_>>()
                } else { Vec::new() },
                "job_reservation_probe": if w.rules.systems.enabled("automation") {
                    let mut r = engine_content::job_reservation::JobReservations::default();
                    let a = r.reserve_cell(1, (0, 0, 0));
                    let b = r.reserve_cell(2, (0, 0, 0));
                    let m = r.reserve_material(1, 5, 3);
                    let back = r.cancel(1);
                    let again = r.cancel(1).len();
                    let c = r.reserve_cell(2, (0, 0, 0));
                    json!({"first_cell":a,"conflict_refused":!b,"material_held":m,"returned":back.iter().map(|x| x.1).sum::<u32>(),"second_cancel_empty":again == 0,"cell_free_after_cancel":c})
                } else { Value::Null },
                "iota_probe": if w.rules.systems.enabled("automation") {
                    use engine_content::vm::Iota;
                    let v = Iota::Vec3([1, 2, 3]).add(&Iota::Vec3([4, 5, 6]));
                    let l = Iota::List(vec![Iota::Num(1)]).add(&Iota::List(vec![Iota::Entity(7)])).map(|i| i.depth());
                    let bad = Iota::Num(1).add(&Iota::Null).is_err();
                    use engine_content::vm::{run_iota, IotaOp};
                    let prog = run_iota(&[IotaOp::Push(Iota::Num(2)), IotaOp::Dup, IotaOp::Add, IotaOp::Push(Iota::Num(3)), IotaOp::Add]);
                    let prog_top = match prog.as_ref().ok().and_then(|s| s.0.last()) { Some(Iota::Num(n)) => *n, _ => -1 };
                    let prog_bad = run_iota(&[IotaOp::Add]).is_err();
                    let eq_top = |a: i32, b: i32| match run_iota(&[IotaOp::Push(Iota::Num(a)), IotaOp::Push(Iota::Num(b)), IotaOp::Eq]).ok().and_then(|s| s.0.last().cloned()) { Some(Iota::Num(n)) => n, _ => -1 };
                    let (iota_eq_same, iota_eq_diff) = (eq_top(4, 4), eq_top(4, 5));
                    json!({"iota_eq_same":iota_eq_same,"iota_eq_diff":iota_eq_diff,"vec_sum":match v { Ok(Iota::Vec3(a)) => a.to_vec(), _ => Vec::new() },"list_depth":l.unwrap_or(99),"mismatch_rejected":bad,"program_top":prog_top,"program_underflow":prog_bad})
                } else { Value::Null },
                "fortress_loot": if w.rules.systems.enabled("automation") {
                    let l = engine_content::fortress_loot();
                    json!({"rod_chance_permille":l.blaze_rod_chance_permille,"looting_bonus_permille":l.looting_bonus_permille,"eyes_to_open_portal":l.eyes_to_open_portal,"rod_at_hash0_looting0":l.rod_drops(0,0),"portal_opens_11":l.portal_opens(11),"portal_opens_12":l.portal_opens(12)})
                } else { Value::Null },
            }),
            "checks" => {
                // Fixed-context d20 rolls: same world seed, actor 0, tick 0 always repeat.
                let table = &*world::progression::check::TABLE;
                let ctx = world::progression::check::Ctx { world_seed: w.seed as u64, actor: 0, tick: 0, site: 0 };
                let rows = table.checks.iter().filter_map(|c| {
                    let r = world::progression::check::resolve(table, &w.progression, &c.id, ctx)?;
                    Some((c.id.clone(), json!({"die":r.die,"roll":r.roll,"bonus":r.bonus,"dc":r.dc,"margin":r.margin,"success":r.success})))
                }).collect::<serde_json::Map<_, _>>();
                // Same ctx twice must match; ticks 0..16 must not all give one roll.
                let first = table.checks.first().map(|c| c.id.as_str());
                let at = |tick: u64| first.and_then(|id| world::progression::check::resolve(table, &w.progression, id, world::progression::check::Ctx { tick, ..ctx }));
                let repeatable = at(0) == at(0);
                let sweep = (0..16u64).filter_map(|t| at(t).map(|r| r.roll)).collect::<Vec<_>>();
                let varies = sweep.windows(2).any(|p| p[0] != p[1]);
                json!({"count":rows.len(),"rolls":rows,"repeatable":repeatable,"sweep":sweep,"varies":varies})
            }
            "objectives" => {
                let view = w.goals.view();
                json!({"current":view.current.as_ref().map(|r| json!({"title":r.title,"action":r.action})),
                    "step":view.rows.iter().position(|r| !r.done).map_or(view.rows.len(), |i| i + 1),
                    "total":view.rows.len(),"done":view.rows.iter().filter(|r| r.done).count(),
                    "rows":view.rows.iter().map(|r| json!({"title":r.title,"done":r.done})).collect::<Vec<_>>(),
                    "completed":w.goals.completed})
            }
            "culling" => {
                let mut v = crate::render::cull_counters();
                v["prepass_auto"] = crate::render::terrain_prepass_auto_report();
                let resident = w.chunks.len();
                v["resident_chunks"] = json!(resident);
                // The row's acceptance number: drawn-to-resident ratio (0 when nothing is resident).
                let drawn = v["drawn"].as_f64().unwrap_or(0.0);
                v["drawn_per_resident"] = json!(if resident == 0 { 0.0 } else { drawn / resident as f64 });
                let tested = v["tested"].as_f64().unwrap_or(0.0);
                v["rejected_per_tested"] = json!(if tested <= 0.0 { 0.0 } else {
                    (v["outside"].as_f64().unwrap_or(0.0) + v["horizon_hidden"].as_f64().unwrap_or(0.0)) / tested });
                v["indirect"] = crate::render::indirect_run_stats();
                v
            }
            "render_telemetry" => crate::render::render_telemetry(),
            "pipelines" => crate::render::pipeline_timings(),
            "memory" => {
                // Read-only: resident chunks, CPU mesh bytes per built mesh, GPU mesh
                // bytes per chunk from the last served residency bands (null headless),
                // and pipeline cache counters. Changes no counter or state.
                let (resident, _) = residency_digest(w);
                let snap = crate::mesh::mesh_memory_snapshot();
                let (live_per, slack_per) = snap.per_mesh();
                let (held, peak, _) = crate::mesh::scratch_pool_memory();
                let gpu = crate::render::residency_bands().map(|b| json!({"served_frame":b.frame,
                    "near":{"chunks":b.mesh[0].chunks,"mean_bytes":b.mesh[0].mean,"p95_bytes":b.mesh[0].p95},
                    "far":{"chunks":b.mesh[1].chunks,"mean_bytes":b.mesh[1].mean,"p95_bytes":b.mesh[1].p95}}));
                // Ask the next streamed frame for fresh per-chunk GPU bands (same 64 m
                // split as `inspect residency`), so a repeat `inspect memory` reports GPU
                // bytes without a separate residency call. Changes no world state.
                let gpu_state = if gpu.is_some() { "served" } else { "requested" };
                crate::render::request_residency_bands(64.0 / scale.max(f32::EPSILON));
                // Before/after pairing: builds and bytes per mesh added since the previous
                // `inspect memory` call (read-only bookkeeping; null on the first call).
                // Pipeline counters ride along so a pipeline change shows its own
                // compiles and compile ms between two calls.
                let pipes = crate::render::pipeline_cache::memory_summary();
                let pipe_compiled = pipes["compiled"].as_u64().unwrap_or(0);
                let pipe_reused = pipes["prewarm_reused"].as_u64().unwrap_or(0);
                let pipe_ms = pipes["compile_ms_total"].as_f64().unwrap_or(0.0);
                static LAST: std::sync::Mutex<Option<(crate::mesh::MeshMemorySnapshot, usize, u64, u64, f64)>> = std::sync::Mutex::new(None);
                let now = (snap, resident, pipe_compiled, pipe_reused, pipe_ms);
                let prior = match LAST.lock() {
                    Ok(mut last) => last.replace(now),
                    Err(poisoned) => poisoned.into_inner().replace(now),
                };
                let since_previous = prior.map_or(Value::Null, |(before, chunks_before, compiled_before, reused_before, ms_before)| {
                    let d = snap.since(&before);
                    let (d_live, d_slack) = d.per_mesh();
                    json!({"resident_chunks_before":chunks_before,
                        "delta_resident_chunks":resident as i64 - chunks_before as i64,
                        "built":d.built,"live_bytes_per_mesh":d_live,"slack_bytes_per_mesh":d_slack,
                        "delta_live_bytes_per_mesh":live_per as i64 - before.per_mesh().0 as i64,
                        "pipelines_compiled":pipe_compiled.saturating_sub(compiled_before),
                        "pipelines_reused":pipe_reused.saturating_sub(reused_before),
                        "pipeline_compile_ms":(((pipe_ms - ms_before).max(0.0)) * 1000.0).round() / 1000.0})
                });
                json!({"resident_chunks":resident,
                    "cpu_mesh":{"built":snap.built,"live_bytes_per_mesh":live_per,"slack_bytes_per_mesh":slack_per,
                        "scratch_held_bytes":held,"scratch_peak_bytes":peak,
                        "pooled_meshes":snap.pooled_meshes,
                        "unpooled_meshes":snap.built.saturating_sub(snap.pooled_meshes)},
                    "gpu_mesh":gpu,
                    "gpu_mesh_state":gpu_state,
                    "since_previous":since_previous,
                    "pipeline_cache":pipes})
            }
            "residency" => {
                // Wall-clock-free digest of the resident set, so replay can compare it.
                let (count, h) = residency_digest(w);
                // Per-chunk bytes by band: requested here, served by the next
                // streamed frame (null until one runs; headless never serves it).
                const BAND_NEAR_M: f32 = 64.0;
                crate::render::request_residency_bands(BAND_NEAR_M / scale.max(f32::EPSILON));
                let stat = |s: &crate::render::BandStat| json!({"chunks":s.chunks,"total_bytes":s.total,"mean_bytes":s.mean,"p95_bytes":s.p95});
                let view_now = i64::try_from(crate::render::render_distance_settings().view_distance_chunks).unwrap_or(-1);
                let bands = crate::render::residency_bands().map(|b| json!({"near_voxels":b.near_voxels,"served_frame":b.frame,
                    "expansion_radius_chunks":b.expansion_radius_chunks,"fully_expanded":b.fully_expanded,
                    "view_distance_chunks":b.view_distance_chunks,
                    // Baseline-ready: served at the current view distance after expansion finished.
                    "baseline_ready":b.fully_expanded && i64::from(b.view_distance_chunks) == view_now,
                    "near":{"voxel":stat(&b.voxel[0]),"mesh":stat(&b.mesh[0]),"arena":stat(&b.arena[0])},
                    "far":{"voxel":stat(&b.voxel[1]),"mesh":stat(&b.mesh[1]),"arena":stat(&b.arena[1])}}));
                json!({"resident_chunks":count,"coords_hash":format!("{h:016x}"),
                    "pending_changed_cells":w.pending_changed_cells(),"dirty_regions":w.regions.dirty_count(),
                    "bands_near_m":BAND_NEAR_M,"view_distance_chunks":view_now,"bands":bands})
            }
            "jobs" => {
                // Shared job pool readout; all zero when no pool runs (VOXEL_JOB_POOL unset).
                let s = crate::job_pool::snapshot();
                json!({"workers":s.workers,"queued":s.queued,"peak_queued":s.peak_queued,"submitted":s.submitted,
                    "completed":s.completed,"wait_ms_p50":s.wait_ms_p50,"wait_ms_p95":s.wait_ms_p95,"busy_fraction":s.busy_fraction,
                    "panics":s.panics,"busy_fraction_recent":s.busy_fraction_recent,"recent_s":s.recent_s,
                    "classes":s.classes.iter().enumerate().map(|(i, c)| json!({"class":crate::job_pool::class_name(i),
                        "queued":c.queued,"running":c.running,"completed":c.completed,
                        "waits":c.waits,"wait_ms_p95":c.wait_ms_p95,"wait_ms_max":c.wait_ms_max})).collect::<Vec<_>>()})
            }
            _ => unreachable!(),
        };
        let mut value = value;
        // Added outside the `json!` above: that literal is at the macro recursion limit.
        if section == "streaming" || section == "jobs" {
            // Mesh budget waits since start; measurement only, never fed to scheduling.
            let m = crate::render::streaming_snapshot().mesh_waits;
            if let Some(o) = value.as_object_mut() {
                o.insert("mesh_budget_waits".into(), json!({"waits":m.waits,"cancelled":m.cancelled_waits,
                    "total_us":m.wait_total_us,"max_us":m.wait_max_us,
                    "mean_us":if m.waits == 0 { 0.0 } else { m.wait_total_us as f64 / m.waits as f64 },
                    "planner_waits":m.plan_waits,"planner_total_us":m.plan_wait_total_us,
                    "bytes_waits":m.waits.saturating_sub(m.plan_waits),
                    "bytes_total_us":m.wait_total_us.saturating_sub(m.plan_wait_total_us),
                    "waiting_now":m.waiting_now,"waiting_peak":m.waiting_peak,
                    "budget_mib":crate::render::mesh_budget_mib(),"planning_peak":crate::render::mesh_planning_peak()}));
                // Waits during the live (or last) catch-up run, next to `catch_up`.
                let w = crate::render::catch_up_waits();
                o.insert("catch_up_mesh_waits".into(), json!({"waits":w.waits,"cancelled":w.cancelled,
                    "total_us":w.total_us,"max_ms":w.max_us as f64 / 1000.0,"per_s":w.per_s}));
                if section == "jobs" {
                    // Request-to-drawable stage latency over the last 512 first-time chunks; render side only.
                    let c = crate::render::chunk_stages();
                    let pct = |p: crate::render::StagePercentiles| json!({"p50":p.p50,"p95":p.p95});
                    o.insert("chunk_stages".into(), json!({"generate_ms":pct(c.generate_ms),"mesh_ms":pct(c.mesh_ms),
                        "upload_wait_ms":pct(c.upload_wait_ms),"total_ms":pct(c.total_ms),"chunks_per_s":c.chunks_per_s,
                        "ring_fill":c.ring_fill,"ring_size":c.ring_size,"generate_samples":c.generate_samples,
                        "dropped":c.dropped}));
                    // Acceptance check in one place: total p95 must cover the sum of the stage p50s.
                    let p50_sum = c.generate_ms.p50 + c.mesh_ms.p50 + c.upload_wait_ms.p50;
                    if let Some(s) = o.get_mut("chunk_stages").and_then(|v| v.as_object_mut()) {
                        s.insert("stage_p50_sum_ms".into(), p50_sum.into());
                        s.insert("total_p95_covers_stages".into(), (c.total_ms.p95 + 1e-9 >= p50_sum).into());
                        s.insert("has_samples".into(), (c.ring_fill > 0).into());
                        s.insert("last_sample_age_ms".into(), c.last_sample_age_ms.map_or(Value::Null, Value::from));
                    }
                }
            }
        }
        if section == "world" {
            if let Some(r) = value.get_mut("radiation").and_then(|r| r.as_object_mut()) {
                r.insert("field_dose_here".into(), world::industry::radiation::field_dose_here(w, player).into());
                r.insert("field_dose_around".into(), world::industry::radiation::field_dose_around(w, player).to_vec().into());
                let rise = world::industry::radiation::field_dose_rise(w, player).and_then(|(i, _)| world::industry::radiation::RISE_NAME.get(i).copied());
                r.insert("field_dose_rise".into(), rise.unwrap_or("").into());
                r.insert("field_dose_overlay_cells".into(), world::industry::radiation::field_dose_cells(w, player).len().into());
                r.insert("dose_sight_tier".into(), world::industry::radiation::table().sight_tier.map(|t| format!("{t:?}")).unwrap_or_default().into());
                r.insert("dose_sight_worn".into(), world::industry::radiation::dose_sight(w).into());
                r.insert("heat_share_neighbours".into(), world::industry::radiation::table().share_neighbours.into());
                r.insert("sealed_tier".into(), world::industry::radiation::table().sealed_tier.map(|t| format!("{t:?}")).unwrap_or_default().into());
                r.insert("sealed_worn".into(), world::industry::radiation::sealed_worn(w).into());
                r.insert("beam_period".into(), world::industry::radiation::table().beam.period.into());
                r.insert("beam_rings".into(), w.industry.nuclear.beams.len().into());
                r.insert("beam_laps_peak".into(), w.industry.nuclear.beam_peak().into());
                let sealed = world::industry::radiation::table().sealed_tier;
                let craftable = world::inventory::all_recipes().iter().filter(|x| matches!(x.output.item, world::inventory::Item::Armor(_, t) if Some(t) == sealed)).count();
                r.insert("sealed_recipes".into(), craftable.into());
            }
        }
        out.insert(section.clone(),value);
    }
    Ok(Value::Object(out))
}

fn look_cell(w: &World, player: &Player) -> Option<glam::IVec3> {
    let scale = w.voxel_scale.meters();
    world::raycast_block(w, player.eye(w.voxel_scale), player.forward_dir(), 8.0 / scale).map(|(p, _)| p)
}
