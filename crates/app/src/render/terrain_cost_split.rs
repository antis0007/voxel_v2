//! `terrain_cost_split` dev op: splits the terrain GPU stage into a vertex-bound
//! and a pixel-bound part. For N frames the terrain passes draw normally, then
//! for N frames under a 1x1 px scissor (same vertex work, almost no fragments).
//! Samples come from the existing terrain timestamp query and are matched to
//! their phase by render frame id. Idle by default: no run, no scissor. The run
//! changes no world state or preference and is cancelled while no world draws.
use serde_json::{Value, json};
use std::sync::Mutex;

const MAX_FRAMES: u32 = 600;
/// Unscissored frames between the phases.
const SETTLE_FRAMES: u64 = 12;
/// Frames after the last phase frame to wait for late readbacks.
const DRAIN_FRAMES: u64 = 60;

struct Run {
    frames: u32,
    /// Render frame id of the first full-phase frame, fixed on the next drawn frame.
    first_frame: Option<u64>,
    full: Vec<f32>,
    vertex_only: Vec<f32>,
    draws: usize,
    indices: usize,
    /// Opaque chunks the depth prepass drew (all of them when the range cap is 0).
    prepass_chunks: usize,
    /// Chunks the GPU screen-size cull dropped (`VOXEL_TERRAIN_MIN_PROJ_PX`).
    screen_culled: usize,
    /// Cutout draws the main list left out (`--terrain-cutout-range-m`), full phase.
    skipped_cutout: u32,
    /// Tuft indices those skipped draws held, full phase.
    skipped_cutout_indices: u32,
    /// Water draws the main list started past (`--terrain-translucent-range-m`), full phase.
    skipped_translucent: u32,
    /// Water indices those skipped draws held, full phase.
    skipped_translucent_indices: u32,
    /// Detail-range skip total when the run started, and the skips since then
    /// as of the last full-phase frame (`--terrain-detail-range-m`).
    detail_skips_start: u64,
    skipped_detail: u64,
    /// `built_mesh_memory()` (meshes built, live bytes) when the run started, so
    /// the reply shows mesh bytes built during this run for a detail-range A/B.
    mesh_build_start: (u64, u64),
    view_distance: i32,
    cancelled: Option<&'static str>,
    done: bool,
    /// Opt-in third phase: N unscissored frames whose terrain interval ends at the
    /// depth prepass, so the sample is prepass-only time (default off: two phases).
    split_prepass: bool,
    prepass_only: Vec<f32>,
    /// A prepass-phase frame drew no depth prepass, so its sample is not prepass-only.
    prepass_missing: bool,
    /// Water range active when the run started (0 = off), for the A/B below.
    translucent_range_m: f32,
    /// `--terrain-front-to-back` state when the run started.
    front_to_back: bool,
    /// Cutout range active when the run started (0 = off), for the cutout A/B.
    cutout_range_m: f32,
    /// Ground-detail range active when the run started (0 = off), for the detail A/B.
    detail_range_m: f32,
    /// Live near-terrain cap when the run started (0 = full view), for the near-cap A/B.
    near_cap: u32,
    /// Depth prepass range when the run started (0 = every chunk), for the prepass-cap A/B.
    prepass_range: u32,
}

static RUN: Mutex<Option<Run>> = Mutex::new(None);

/// Terrain GPU baseline (ms) at view 64 that the prepass range cap must beat.
const PREPASS_CAP_TARGET_MS: f64 = 29.5;

/// Far sparse-chunk cull (`--terrain-far-min-indices`): threshold, applying pass, chunks
/// skipped last cull pass, and `full_ms_drop` = 29.5 ms baseline minus this run (positive = cheaper).
fn far_min_indices_report(full_avg: Option<f64>) -> Value {
    use crate::render::streaming::gpu_cull as cull;
    let round = |v: f64| (v * 1000.0).round() / 1000.0;
    json!({
        "min_indices": cull::far_min_indices(), "near_m": 64, "path": cull::far_min_indices_path(),
        "source": cull::far_min_indices_source(), "flag_min_indices": cull::far_min_indices_flag(),
        "skipped_chunks": cull::last_far_min_skipped(),
        "skipped_indices": cull::last_far_min_skipped_indices(), "baseline_full_ms": PREPASS_CAP_TARGET_MS,
        "full_ms_drop": full_avg.map(|f| round(PREPASS_CAP_TARGET_MS - f)),
    })
}

/// Horizon occlusion cull (`--terrain-horizon-cull`): switch state, chunks hidden last
/// draw list build (`horizon_culled`), and `full_ms_drop` = 29.5 ms baseline minus this run.
/// `drawn_indices` (the run's submitted indices) gives `hidden_index_share`, the
/// fraction of draw + prepass index work the horizon pass removed; null without a run.
fn horizon_cull_report(full_avg: Option<f64>, drawn_indices: Option<usize>) -> Value {
    let round = |v: f64| (v * 1000.0).round() / 1000.0;
    let gpu = crate::render::frame_pacer::gpu_horizon_cull_report();
    let [tested, hidden_indices, builds] = crate::render::streaming::gpu_cull::terrain_horizon_stats();
    let hidden_index_share = drawn_indices.and_then(|drawn| {
        let total = hidden_indices.saturating_add(u64::try_from(drawn).unwrap_or(u64::MAX));
        (total > 0).then(|| round(hidden_indices as f64 / total as f64))
    });
    json!({
        "flag": crate::render::streaming::gpu_horizon_cull_flag(),
        "active": crate::render::streaming::gpu_horizon_cull_active(),
        "live": crate::render::streaming::gpu_horizon_cull_live(),
        "cpu_far_active": crate::render::streaming::gpu_cull::terrain_horizon_active(),
        "cpu_far_with_gpu_cull": crate::render::streaming::gpu_cull::terrain_horizon_with_gpu_cull(),
        "cpu_far_min_m": crate::render::streaming::gpu_cull::TERRAIN_HORIZON_MIN_M,
        "cpu_far_occluder_max_m": crate::render::streaming::gpu_cull::TERRAIN_HORIZON_OCCLUDER_MAX_M,
        "horizon_culled": gpu.get("culled").cloned().unwrap_or(Value::Null),
        "horizon_tested": tested,
        "hidden_indices": hidden_indices,
        "hidden_index_share": hidden_index_share,
        "horizon_builds": builds,
        "baseline_full_ms": PREPASS_CAP_TARGET_MS,
        "full_ms_drop": full_avg.map(|f| round(PREPASS_CAP_TARGET_MS - f)),
    })
}

/// Session override of the horizon cull from the `terrain_cost_split` op; `None`
/// returns to the launch flag.
pub(crate) fn set_terrain_horizon_cull_live(on: Option<bool>) {
    crate::render::set_gpu_horizon_cull_live(on);
}

/// Session threshold for the far sparse-chunk cull from the `terrain_cost_split` op:
/// negative = follow `--terrain-far-min-indices`, 0 = off, positive = minimum indices past 64 m.
pub(crate) fn set_far_min_indices_live(min_indices: i64) {
    let live = (min_indices >= 0).then(|| u32::try_from(min_indices).unwrap_or(u32::MAX));
    crate::render::streaming::gpu_cull::set_far_min_indices_live(live);
}

/// The last finished run before the current one: (prepass range, full-phase avg ms,
/// prepass chunks, draws). Lets a range 0 vs 12 pair report the drop.
static PREPASS_CAP_BASELINE: Mutex<Option<(u32, f32, usize, usize)>> = Mutex::new(None);

/// Prepass-cap A/B: previous finished run's range, full-phase avg, prepass chunks and
/// draws beside this run's. `under_target` compares this run with the 29.5 ms baseline;
/// `draws_same` is the acceptance check that the cap drew the same draw count.
fn prepass_cap_ab(run: &Run, full_avg: &Value) -> Value {
    let baseline = *PREPASS_CAP_BASELINE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let round = |v: f64| (v * 1000.0).round() / 1000.0;
    let under_target = full_avg.as_f64().map(|f| f < PREPASS_CAP_TARGET_MS);
    let Some((base_range, base_ms, base_chunks, base_draws)) = baseline else {
        return json!({ "baseline": false, "range_chunks": run.prepass_range, "prepass_chunks": run.prepass_chunks,
            "draws": run.draws, "target_ms": PREPASS_CAP_TARGET_MS, "under_target": under_target });
    };
    let signed = |a: usize, b: usize| i64::try_from(a).unwrap_or(i64::MAX).saturating_sub(i64::try_from(b).unwrap_or(i64::MAX));
    json!({
        "baseline": true, "baseline_range_chunks": base_range,
        "baseline_full_ms_avg": round(f64::from(base_ms)),
        "baseline_prepass_chunks": base_chunks, "baseline_draws": base_draws,
        "range_chunks": run.prepass_range, "range_differs": base_range != run.prepass_range,
        "full_ms_avg": full_avg,
        "full_ms_drop": full_avg.as_f64().map(|f| round(f64::from(base_ms) - f)),
        "prepass_chunks": run.prepass_chunks, "prepass_chunks_drop": signed(base_chunks, run.prepass_chunks),
        "draws": run.draws, "draws_same": base_draws == run.draws,
        "target_ms": PREPASS_CAP_TARGET_MS, "under_target": under_target,
    })
}

/// The last finished run before the current one: (live near cap, full-phase avg ms,
/// triangles, draws). Lets `VOXEL_NEAR_CAP_OFF` on/off runs report the drop.
static NEAR_CAP_BASELINE: Mutex<Option<(u32, f32, usize, usize)>> = Mutex::new(None);

/// Near-cap A/B: previous finished run's cap, full-phase avg, triangles and draws
/// beside this run's; `*_drop` is baseline minus current (positive = cheaper),
/// meaningful when `cap_differs` is true.
fn near_cap_ab(run: &Run, full_avg: &Value) -> Value {
    let baseline = *NEAR_CAP_BASELINE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let triangles = run.indices / 3;
    let Some((base_cap, base_ms, base_tris, base_draws)) = baseline else {
        return json!({ "baseline": false, "cap_chunks": run.near_cap, "triangles": triangles, "draws": run.draws });
    };
    let round = |v: f64| (v * 1000.0).round() / 1000.0;
    let signed = |a: usize, b: usize| i64::try_from(a).unwrap_or(i64::MAX).saturating_sub(i64::try_from(b).unwrap_or(i64::MAX));
    json!({
        "baseline": true, "baseline_cap_chunks": base_cap,
        "baseline_full_ms_avg": round(f64::from(base_ms)),
        "baseline_triangles": base_tris, "baseline_draws": base_draws,
        "cap_chunks": run.near_cap, "cap_differs": base_cap != run.near_cap,
        "full_ms_avg": full_avg,
        "full_ms_drop": full_avg.as_f64().map(|f| round(f64::from(base_ms) - f)),
        "triangles": triangles, "triangles_drop": signed(base_tris, triangles),
        "draws": run.draws, "draws_drop": signed(base_draws, run.draws),
    })
}

/// Shadow GPU stage ms for the frames of the current run (both phases), so the
/// far-cascade cadence's stage cost sits beside its skip count.
static SHADOW_MS: Mutex<Vec<f32>> = Mutex::new(Vec::new());

fn shadow_lock() -> std::sync::MutexGuard<'static, Vec<f32>> {
    SHADOW_MS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Feed one completed shadow-stage GPU sample; kept only while a run draws.
pub(crate) fn record_shadow(shadow_ms: f32) {
    crate::render::frame_pacer::record_gpu_shadow_ms(shadow_ms, crate::render::shadow::terrain_max_dist_m() != 0);
    let drawing = lock().as_ref().is_some_and(|r| !r.done && r.cancelled.is_none() && r.first_frame.is_some());
    let mut samples = shadow_lock();
    if drawing && shadow_ms.is_finite() && samples.len() < (MAX_FRAMES as usize) * 3 {
        samples.push(shadow_ms);
    }
}

/// Far-cadence report plus the run's shadow-stage ms (avg/p95 over its frames).
fn far_shadow_report() -> Value {
    let mut reply = crate::render::shadow::far_cascade_cadence_report();
    let samples = shadow_lock();
    let (avg, p95) = avg_p95(&samples);
    if let Some(map) = reply.as_object_mut() {
        map.insert("shadow_samples".into(), json!(samples.len()));
        map.insert("shadow_ms_avg".into(), avg);
        map.insert("shadow_ms_p95".into(), p95);
    }
    reply
}

/// Indirect-lighting GPU stage ms for the frames of the current run, beside the
/// gather cadence's skip count.
static INDIRECT_MS: Mutex<Vec<f32>> = Mutex::new(Vec::new());

fn indirect_lock() -> std::sync::MutexGuard<'static, Vec<f32>> {
    INDIRECT_MS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Feed one completed indirect-stage GPU sample; kept only while a run draws.
pub(crate) fn record_indirect(frame_id: u64, indirect_ms: f32) {
    let drawing = lock().as_ref().is_some_and(|r| !r.done && r.cancelled.is_none() && r.first_frame.is_some());
    let cap = (MAX_FRAMES as usize) * 3;
    let mut samples = indirect_lock();
    if drawing && indirect_ms.is_finite() && samples.len() < cap {
        samples.push(indirect_ms);
        // Cadence flag only: split by whether that frame ran the gather.
        if let Some(ran) = crate::render::indirect::gather_ran_on(frame_id) {
            let mut split = indirect_split_lock();
            let side = if ran { &mut split.0 } else { &mut split.1 };
            if side.len() < cap {
                side.push(indirect_ms);
            }
        }
    }
}

/// Indirect-stage ms split by frame kind while the cadence flag is on:
/// (frames that ran gather + compose, compose-only frames).
static INDIRECT_SPLIT: Mutex<(Vec<f32>, Vec<f32>)> = Mutex::new((Vec::new(), Vec::new()));

fn indirect_split_lock() -> std::sync::MutexGuard<'static, (Vec<f32>, Vec<f32>)> {
    INDIRECT_SPLIT.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Cadence flag as it stood when the current run started.
static INDIRECT_RUN_FLAG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Previous run's (cadence flag, indirect-stage ms avg, samples) for a same-session A/B.
static INDIRECT_BASELINE: Mutex<Option<(bool, f64, usize)>> = Mutex::new(None);

/// At run start: keep the finished run's indirect avg as the A/B baseline
/// (only when it has samples) and record the new run's flag.
fn mark_indirect_baseline(samples: &[f32]) {
    use std::sync::atomic::Ordering::Relaxed;
    if !samples.is_empty() {
        let avg = samples.iter().map(|&v| f64::from(v)).sum::<f64>() / samples.len() as f64;
        *INDIRECT_BASELINE.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some((INDIRECT_RUN_FLAG.load(Relaxed), avg, samples.len()));
    }
    INDIRECT_RUN_FLAG.store(crate::render::indirect::adaptive_indirect_cadence(), Relaxed);
}

/// Live, unsaved override of `--adaptive-indirect-cadence` for same-session A/B.
pub(crate) fn set_indirect_cadence_live(on: bool) {
    crate::render::indirect::set_adaptive_indirect_cadence_live(Some(on));
}

/// Gather-cadence report plus the run's indirect-stage ms (avg/p95 over its
/// frames) and, with the flag, the gather-frame vs compose-only split and the
/// estimated per-frame saving (gather pass ms x skipped share). Estimates only.
fn indirect_cadence_report() -> Value {
    let mut reply = crate::render::indirect::cadence_report();
    let samples = indirect_lock();
    let (avg, p95) = avg_p95(&samples);
    let split = indirect_split_lock();
    let (gather_avg, gather_p95) = avg_p95(&split.0);
    let (compose_avg, compose_p95) = avg_p95(&split.1);
    let total = split.0.len() + split.1.len();
    let gather_pass_ms = match (gather_avg.as_f64(), compose_avg.as_f64()) {
        (Some(g), Some(c)) => Some((g - c).max(0.0)),
        _ => None,
    };
    let skipped_share = (total > 0).then(|| split.1.len() as f64 / total as f64);
    let round = |v: f64| json!((v * 1000.0).round() / 1000.0);
    // Owner-facing reading of the run: flag off, no pressure-driven skips,
    // too few samples to split, or the estimated saving sign.
    let verdict = if !crate::render::indirect::adaptive_indirect_cadence()
        && !crate::render::indirect::indirect_stationary_reuse()
        && !crate::render::indirect::pacer_half_rate_diffuse_gather()
    {
        "flag_off"
    } else if split.1.is_empty() {
        "no_pressure"
    } else if split.0.is_empty() || gather_pass_ms.is_none() {
        "insufficient_samples"
    } else if gather_pass_ms.zip(skipped_share).is_some_and(|(g, s)| g * s > 0.0) {
        "saves"
    } else {
        "no_saving"
    };
    if let Some(map) = reply.as_object_mut() {
        map.insert("verdict".into(), json!(verdict));
        map.insert("indirect_samples".into(), json!(samples.len()));
        map.insert("indirect_ms_avg".into(), avg.clone());
        map.insert("indirect_ms_p95".into(), p95);
        map.insert("split".into(), json!({
            "gather_frames": split.0.len(), "compose_only_frames": split.1.len(),
            "gather_frame_ms_avg": gather_avg, "gather_frame_ms_p95": gather_p95,
            "compose_only_ms_avg": compose_avg, "compose_only_ms_p95": compose_p95,
            "gather_pass_ms_est": gather_pass_ms.map_or(Value::Null, round),
            "skipped_share": skipped_share.map_or(Value::Null, round),
            "saved_ms_per_frame_est": gather_pass_ms.zip(skipped_share).map_or(Value::Null, |(g, s)| round(g * s)),
        }));
        // Half-rate flag: this run's skipped gathers beside the diffuse gather
        // GPU ms (gather frames minus compose-only frames). Estimates only.
        if let Some(half) = map.get_mut("pacer_half_rate").and_then(Value::as_object_mut) {
            let run_skipped = half.get("run").and_then(|r| r.get("skipped")).and_then(Value::as_u64).unwrap_or(0);
            half.insert("gpu".into(), json!({
                "run_skipped": run_skipped,
                "gather_frame_ms_avg": gather_avg,
                "compose_only_ms_avg": compose_avg,
                "gather_pass_ms_est": gather_pass_ms.map_or(Value::Null, round),
                "saved_ms_total_est": gather_pass_ms.map_or(Value::Null, |g| round(g * run_skipped as f64)),
            }));
        }
        // Same-session A/B: previous run's avg against this run's, valid only
        // when the two runs used opposite cadence flags.
        let run_flag = INDIRECT_RUN_FLAG.load(std::sync::atomic::Ordering::Relaxed);
        let baseline = *INDIRECT_BASELINE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let ab = match baseline {
            Some((flag, base_avg, base_samples)) => json!({
                "run_flag": run_flag, "baseline_flag": flag, "baseline_samples": base_samples,
                "baseline_ms_avg": round(base_avg), "comparable": flag != run_flag,
                "delta_ms": avg.as_f64().filter(|_| flag != run_flag).map_or(Value::Null, |a| round(a - base_avg)),
            }),
            None => json!({ "run_flag": run_flag, "comparable": false, "delta_ms": Value::Null }),
        };
        map.insert("ab".into(), ab);
    }
    reply
}

/// The last finished run before the current one: (front-to-back on, pixel-bound fill ms).
static FRONT_TO_BACK_BASELINE: Mutex<Option<(bool, f32)>> = Mutex::new(None);

/// Front-to-back A/B: this run's flag and pixel-bound ms (full minus vertex-only)
/// beside the previous finished run's; `fill_ms_drop` is baseline minus current
/// (positive = cheaper), meaningful when the two flags differ.
fn front_to_back_report(run: &Run, fill: &Value) -> Value {
    use super::streaming::indirect_draws::{FRONT_TO_BACK_RINGS, FRONT_TO_BACK_RING_M};
    let baseline = *FRONT_TO_BACK_BASELINE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut reply = json!({
        "enabled": run.front_to_back,
        "live": super::streaming::indirect_draws::front_to_back_on(),
        "rings": FRONT_TO_BACK_RINGS, "ring_m": FRONT_TO_BACK_RING_M,
        "fill_ms": fill, "baseline": baseline.is_some(),
    });
    if let (Some((base_on, base_fill)), Some(map)) = (baseline, reply.as_object_mut()) {
        let drop = fill.as_f64().map(|f| ((f64::from(base_fill) - f) * 1000.0).round() / 1000.0);
        map.insert("baseline_enabled".into(), json!(base_on));
        map.insert("baseline_fill_ms".into(), json!((f64::from(base_fill) * 1000.0).round() / 1000.0));
        map.insert("fill_ms_drop".into(), json!(drop));
    }
    reply
}

/// The last finished run before the current one: (water range m, full-phase avg ms).
/// Lets two runs at different `translucent_range_m` report the full-phase drop.
static TRANSLUCENT_BASELINE: Mutex<Option<(f32, f32)>> = Mutex::new(None);

/// Water-range A/B: the previous finished run's range and full-phase avg beside
/// this run's, and `full_ms_drop` (baseline minus current; positive = cheaper).
fn translucent_ab(run: &Run, full_avg: &Value) -> Value {
    let baseline = *TRANSLUCENT_BASELINE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some((base_range, base_ms)) = baseline else {
        return json!({ "baseline": false, "range_m": run.translucent_range_m });
    };
    let drop = full_avg.as_f64().map(|f| ((f64::from(base_ms) - f) * 1000.0).round() / 1000.0);
    json!({
        "baseline": true, "baseline_range_m": base_range,
        "baseline_full_ms_avg": (f64::from(base_ms) * 1000.0).round() / 1000.0,
        "range_m": run.translucent_range_m, "full_ms_avg": full_avg, "full_ms_drop": drop,
    })
}

/// The last finished run before the current one: (cutout range m, full-phase
/// avg ms, pixel-bound fill ms if a vertex phase ran).
static CUTOUT_BASELINE: Mutex<Option<(f32, f32, Option<f32>)>> = Mutex::new(None);

/// Cutout-range A/B: previous finished run's range, full-phase avg and fill ms
/// beside this run's; `*_drop` is baseline minus current (positive = cheaper),
/// meaningful when `range_differs` is true.
fn cutout_ab(run: &Run, full_avg: &Value, fill: &Value) -> Value {
    let baseline = *CUTOUT_BASELINE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let round = |v: f64| (v * 1000.0).round() / 1000.0;
    let Some((base_range, base_ms, base_fill)) = baseline else {
        return json!({ "baseline": false, "range_m": run.cutout_range_m, "skipped_draws": run.skipped_cutout });
    };
    let full_drop = full_avg.as_f64().map(|f| round(f64::from(base_ms) - f));
    let fill_drop = match (base_fill, fill.as_f64()) {
        (Some(b), Some(f)) => json!(round(f64::from(b) - f)),
        _ => Value::Null,
    };
    json!({
        "baseline": true, "baseline_range_m": base_range,
        "baseline_full_ms_avg": round(f64::from(base_ms)),
        "baseline_fill_ms": base_fill.map(|b| round(f64::from(b))),
        "range_m": run.cutout_range_m, "range_differs": base_range != run.cutout_range_m,
        "skipped_draws": run.skipped_cutout,
        "full_ms_avg": full_avg, "full_ms_drop": full_drop, "fill_ms": fill, "fill_ms_drop": fill_drop,
    })
}

/// The last finished run before the current one, for the ground-detail A/B.
#[derive(Clone, Copy)]
struct DetailBaseline { range_m: f32, full_ms: f32, vertex_ms: Option<f32>, triangles: usize, bytes_per_mesh: u64 }
static DETAIL_BASELINE: Mutex<Option<DetailBaseline>> = Mutex::new(None);

/// Live mesh bytes per chunk mesh built since `start` (0 when none were built).
fn bytes_per_mesh_since(start: (u64, u64)) -> u64 {
    let (built, _, live, _) = crate::mesh::built_mesh_memory();
    live.saturating_sub(start.1).checked_div(built.saturating_sub(start.0)).unwrap_or(0)
}

/// Detail-range A/B: previous finished run's range, full/vertex-only ms,
/// triangles and live bytes per built mesh beside this run's; `*_drop` is
/// baseline minus current (positive = cheaper), meaningful when `range_differs`.
fn detail_range_ab(run: &Run, full_avg: &Value, vertex_avg: &Value) -> Value {
    let baseline = *DETAIL_BASELINE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let round = |v: f64| (v * 1000.0).round() / 1000.0;
    let triangles = run.indices / 3;
    let bytes = bytes_per_mesh_since(run.mesh_build_start);
    let Some(b) = baseline else {
        return json!({ "baseline": false, "range_m": run.detail_range_m, "triangles": triangles, "bytes_per_mesh": bytes });
    };
    let vertex_drop = match (b.vertex_ms, vertex_avg.as_f64()) {
        (Some(base), Some(v)) => json!(round(f64::from(base) - v)),
        _ => Value::Null,
    };
    json!({
        "baseline": true, "baseline_range_m": b.range_m,
        "range_m": run.detail_range_m, "range_differs": b.range_m != run.detail_range_m,
        "baseline_full_ms_avg": round(f64::from(b.full_ms)),
        "full_ms_avg": full_avg, "full_ms_drop": full_avg.as_f64().map(|f| round(f64::from(b.full_ms) - f)),
        "baseline_vertex_only_ms_avg": b.vertex_ms.map(|v| round(f64::from(v))),
        "vertex_only_ms_avg": vertex_avg, "vertex_only_ms_drop": vertex_drop,
        "baseline_triangles": b.triangles, "triangles": triangles,
        "triangles_drop": i64::try_from(b.triangles).unwrap_or(i64::MAX).saturating_sub(i64::try_from(triangles).unwrap_or(i64::MAX)),
        "baseline_bytes_per_mesh": b.bytes_per_mesh, "bytes_per_mesh": bytes,
        "bytes_per_mesh_drop": i64::try_from(b.bytes_per_mesh).unwrap_or(i64::MAX).saturating_sub(i64::try_from(bytes).unwrap_or(i64::MAX)),
    })
}

fn lock() -> std::sync::MutexGuard<'static, Option<Run>> {
    RUN.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Run {
    fn vertex_range(&self, first: u64) -> std::ops::Range<u64> {
        let start = first + u64::from(self.frames) + SETTLE_FRAMES;
        start..start + u64::from(self.frames)
    }

    /// Prepass-only phase after the vertex phase; empty unless `split_prepass`.
    fn prepass_range(&self, first: u64) -> std::ops::Range<u64> {
        let start = self.vertex_range(first).end + SETTLE_FRAMES;
        let len = if self.split_prepass { u64::from(self.frames) } else { 0 };
        start..start + len
    }

    fn last_phase_end(&self, first: u64) -> u64 {
        if self.split_prepass { self.prepass_range(first).end } else { self.vertex_range(first).end }
    }
}

/// Called after `scissor_frame` for the same frame. True when the terrain
/// timestamp interval should end at the depth prepass (prepass-only sample).
/// `has_prepass` false during the phase marks the run so no prepass time is claimed.
pub(crate) fn prepass_only_frame(frame_id: u64, has_prepass: bool) -> bool {
    let mut slot = lock();
    let Some(run) = slot.as_mut() else { return false };
    if run.done || run.cancelled.is_some() || !run.split_prepass { return false; }
    let Some(first) = run.first_frame else { return false };
    if !run.prepass_range(first).contains(&frame_id) { return false; }
    if !has_prepass {
        run.prepass_missing = true;
        return false;
    }
    true
}

/// Called once per drawn frame before the terrain passes. Returns true when the
/// terrain passes should use the 1x1 scissor. `paused` (no world drawn) cancels.
pub(crate) fn scissor_frame(frame_id: u64, paused: bool) -> bool {
    let mut slot = lock();
    let Some(run) = slot.as_mut() else { return false };
    if run.done || run.cancelled.is_some() { return false; }
    if paused {
        run.cancelled = Some("world closed or paused");
        return false;
    }
    let first = *run.first_frame.get_or_insert(frame_id);
    let vertex = run.vertex_range(first);
    if frame_id >= run.last_phase_end(first) + DRAIN_FRAMES { run.done = true; }
    vertex.contains(&frame_id)
}

/// Terrain draw counts of the frame just encoded, kept from the full phase.
pub(crate) fn note_counts(frame_id: u64, draws: usize, indices: usize, prepass_chunks: usize, screen_culled: usize) {
    let mut slot = lock();
    let Some(run) = slot.as_mut() else { return };
    let Some(first) = run.first_frame else { return };
    if !run.done && (first..first + u64::from(run.frames)).contains(&frame_id) {
        run.draws = draws;
        run.indices = indices;
        run.prepass_chunks = prepass_chunks;
        run.screen_culled = screen_culled;
        run.skipped_cutout = crate::render::streaming::indirect_draws::skipped_cutout_draws();
        run.skipped_cutout_indices = crate::render::streaming::indirect_draws::skipped_cutout_indices();
        run.skipped_translucent = crate::render::streaming::indirect_draws::skipped_translucent_draws();
        run.skipped_translucent_indices = crate::render::streaming::indirect_draws::skipped_translucent_indices();
        run.skipped_detail = crate::mesh::detail_range_skips().saturating_sub(run.detail_skips_start);
    }
}

/// A completed terrain timestamp sample for `frame_id`.
pub(crate) fn record(frame_id: u64, terrain_ms: f32) {
    auto_record(frame_id, terrain_ms);
    ring_record(terrain_ms);
    let mut slot = lock();
    let Some(run) = slot.as_mut() else { return };
    let Some(first) = run.first_frame else { return };
    if run.done || run.cancelled.is_some() || !terrain_ms.is_finite() { return; }
    let n = run.frames as usize;
    if (first..first + u64::from(run.frames)).contains(&frame_id) {
        if run.full.len() < n { run.full.push(terrain_ms); }
    } else if run.vertex_range(first).contains(&frame_id) && run.vertex_only.len() < n {
        run.vertex_only.push(terrain_ms);
    } else if run.prepass_range(first).contains(&frame_id) && run.prepass_only.len() < n {
        run.prepass_only.push(terrain_ms);
    }
    let prepass_full = !run.split_prepass || run.prepass_only.len() >= n;
    if run.full.len() >= n && run.vertex_only.len() >= n && prepass_full { run.done = true; }
}

/// Adaptive outer fine-terrain ring cap (`--terrain-ring-budget-ms`, off at 0.0).
/// `cap` 0 = no cap; otherwise the Chebyshev chunk radius full meshes draw within.
/// `samples`/`steps_down`/`steps_up`/`pacer_held` count since the last reset so
/// an A/B run can see whether the cap moved at all and why it held.
/// `min_cap` is the tightest cap reached since the reset (0 = never capped).
/// `uncapped`/`capped` sum raw terrain ms and count samples taken while the cap
/// was off or on, so the report shows the stage cost on each side directly.
struct RingCap { cap: u32, ema_ms: f32, over: u32, under: u32, waits: u64, samples: u64, steps_down: u64, steps_up: u64, pacer_held: u64, min_cap: u32, uncapped: (f64, u64), capped: (f64, u64), ab_view: u32, ab_view_resets: u64 }
static RING_CAP: Mutex<RingCap> = Mutex::new(RingCap {
    cap: 0, ema_ms: 0.0, over: 0, under: 0, waits: 0, samples: 0, steps_down: 0, steps_up: 0, pacer_held: 0, min_cap: 0,
    uncapped: (0.0, 0), capped: (0.0, 0), ab_view: 0, ab_view_resets: 0,
});
const RING_FLOOR: u32 = 8;
const RING_OVER_FRAMES: u32 = 4;
const RING_UNDER_FRAMES: u32 = 16;
const RING_HEADROOM_MS: f32 = 2.0;
const RING_EMA_WEIGHT: f32 = 0.2;

fn ring_lock() -> std::sync::MutexGuard<'static, RingCap> {
    RING_CAP.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// One GPU terrain sample: smooth it, step the cap down after 4 over-budget
/// samples (floor 8) and up after 16 samples 2 ms under budget while the frame
/// pacer held no frame back. No-op with the flag off.
fn ring_record(terrain_ms: f32) {
    let budget = crate::render::streaming::terrain_ring_budget_ms();
    if budget <= 0.0 || !terrain_ms.is_finite() { return; }
    let view = u32::try_from(crate::render::render_distance_settings().view_distance_chunks).unwrap_or(0);
    let waits = super::frame_pacer::backpressure_waits();
    let mut r = ring_lock();
    let pacer_held = waits != r.waits;
    r.waits = waits;
    r.samples += 1;
    if pacer_held { r.pacer_held += 1; }
    // The A/B tallies hold one view distance only, so a view change mid-run
    // cannot mix a view-32 uncapped mean with a view-64 capped one.
    if r.ab_view != view {
        if r.ab_view != 0 { r.ab_view_resets += 1; }
        r.ab_view = view;
        r.uncapped = (0.0, 0);
        r.capped = (0.0, 0);
    }
    // Attribute the sample to the cap state the frame was drawn with.
    let side = if r.cap == 0 { &mut r.uncapped } else { &mut r.capped };
    side.0 += f64::from(terrain_ms);
    side.1 += 1;
    let mut ctl = RingCtl { cap: r.cap, ema_ms: r.ema_ms, over: r.over, under: r.under };
    let step = ring_step(&mut ctl, terrain_ms, view, budget, pacer_held);
    r.cap = ctl.cap;
    r.ema_ms = ctl.ema_ms;
    r.over = ctl.over;
    r.under = ctl.under;
    match step {
        RingStep::Down => {
            r.steps_down += 1;
            r.min_cap = if r.min_cap == 0 { ctl.cap } else { r.min_cap.min(ctl.cap) };
        }
        RingStep::Up => r.steps_up += 1,
        RingStep::Held => {}
    }
}

/// Controller state the live recorder and the headless replay share.
#[derive(Clone, Copy, Default)]
struct RingCtl { cap: u32, ema_ms: f32, over: u32, under: u32 }

#[derive(Clone, Copy, PartialEq, Eq)]
enum RingStep { Held, Down, Up }

/// One controller step: smooth the sample, step down after 4 over-budget
/// samples (floor 8), up after 16 samples 2 ms under budget with no pacer hold.
fn ring_step(c: &mut RingCtl, terrain_ms: f32, view: u32, budget: f32, pacer_held: bool) -> RingStep {
    c.ema_ms = if c.ema_ms <= 0.0 { terrain_ms } else { c.ema_ms + (terrain_ms - c.ema_ms) * RING_EMA_WEIGHT };
    // A view at or under the floor never caps; a cap at or past the view lifts.
    if view <= RING_FLOOR { c.cap = 0; c.over = 0; c.under = 0; return RingStep::Held; }
    let current = if c.cap == 0 { view } else { c.cap.min(view) };
    if c.ema_ms > budget {
        c.under = 0;
        c.over += 1;
        if c.over >= RING_OVER_FRAMES {
            c.over = 0;
            let next = current.saturating_sub(1).max(RING_FLOOR);
            let moved = next != c.cap;
            c.cap = next;
            if moved { return RingStep::Down; }
        }
    } else if c.ema_ms + RING_HEADROOM_MS <= budget && !pacer_held && c.cap != 0 {
        c.over = 0;
        c.under += 1;
        if c.under >= RING_UNDER_FRAMES {
            c.under = 0;
            let next = current + 1;
            c.cap = if next >= view { 0 } else { next };
            return RingStep::Up;
        }
    } else {
        c.over = 0;
        c.under = 0;
    }
    RingStep::Held
}

/// Headless replay of the controller at view 64, budget 4 ms (no GPU needed):
/// 3 then 4 over-budget samples, 400 over (floor), a pacer-held stretch, then
/// cheap samples until the cap lifts. Touches no live state.
fn ring_check() -> Value {
    const VIEW: u32 = 64;
    const BUDGET: f32 = 4.0;
    let mut c = RingCtl::default();
    let feed = |c: &mut RingCtl, n: u32, ms: f32, held: bool| -> (u32, u32) {
        let (mut down, mut up) = (0, 0);
        for _ in 0..n {
            match ring_step(c, ms, VIEW, BUDGET, held) {
                RingStep::Down => down += 1,
                RingStep::Up => up += 1,
                RingStep::Held => {}
            }
        }
        (down, up)
    };
    feed(&mut c, 3, 10.0, false);
    let cap_after_3 = c.cap;
    feed(&mut c, 1, 10.0, false);
    let cap_after_4 = c.cap;
    let (down, _) = feed(&mut c, 400, 10.0, false);
    let floor_cap = c.cap;
    let (_, held_up) = feed(&mut c, 64, 0.5, true);
    let cap_after_held = c.cap;
    let mut lift_frames = 0u32;
    let mut lift_up = 0u32;
    while c.cap != 0 && lift_frames < 10_000 {
        lift_up += feed(&mut c, 1, 0.5, false).1;
        lift_frames += 1;
    }
    json!({
        "view_chunks": VIEW, "budget_ms": BUDGET,
        "cap_after_3": cap_after_3, "cap_after_4": cap_after_4,
        "floor_cap": floor_cap, "steps_to_floor": down + 1,
        "pacer_held_steps_up": held_up, "cap_after_held": cap_after_held,
        "lift_frames": lift_frames, "lift_steps_up": lift_up, "final_cap": c.cap,
        "pass": cap_after_3 == 0 && cap_after_4 == VIEW - 1 && floor_cap == RING_FLOOR
            && held_up == 0 && cap_after_held == RING_FLOOR && c.cap == 0,
    })
}

/// Cap the draw loop applies on top of the near-terrain cap; 0 = none (flag off).
pub(crate) fn ring_cap() -> u32 {
    let budget = crate::render::streaming::terrain_ring_budget_ms();
    if budget <= 0.0 { return 0; }
    ring_cap_of(&ring_lock(), budget)
}

/// True when the draw loop keeps chunk `coord` under cap `cap` (0 = keep all):
/// Chebyshev chunk distance from `eye` at most `cap`. Shared by the live draw
/// filter and the headless `filter_check` replay.
pub(crate) fn ring_keeps(coord: glam::IVec3, eye: glam::IVec3, cap: u32) -> bool {
    if cap == 0 { return true; }
    let d = |a: i32, b: i32| (i64::from(a) - i64::from(b)).abs();
    d(coord.x, eye.x).max(d(coord.y, eye.y)).max(d(coord.z, eye.z)) <= i64::from(cap)
}

/// Headless replay of the draw filter: one chunk layer of radius 64 around an
/// eye at a far offset, filtered at no cap, a cap of 63 and the floor cap.
/// Touches no live state.
fn filter_check() -> Value {
    const VIEW: i32 = 64;
    let eye = glam::IVec3::new(1_000, 3, -2_000);
    let count = |cap: u32| -> (u64, u64) {
        let (mut kept, mut skipped) = (0u64, 0u64);
        for x in -VIEW..=VIEW {
            for z in -VIEW..=VIEW {
                if ring_keeps(eye + glam::IVec3::new(x, 0, z), eye, cap) { kept += 1 } else { skipped += 1 }
            }
        }
        (kept, skipped)
    };
    let (all, none) = count(0);
    let (kept_63, skipped_63) = count(VIEW as u32 - 1);
    let (kept_floor, skipped_floor) = count(RING_FLOOR);
    let side = |r: u32| u64::from(2 * r + 1).pow(2);
    json!({
        "view_chunks": VIEW, "layer_chunks": all + none,
        "uncapped_kept": all, "uncapped_skipped": none,
        "cap_63_kept": kept_63, "cap_63_skipped": skipped_63,
        "floor_kept": kept_floor, "floor_skipped": skipped_floor,
        "pass": none == 0 && kept_63 == side(VIEW as u32 - 1) && kept_floor == side(RING_FLOOR)
            && kept_floor + skipped_floor == all,
    })
}

/// Combine the startup/live near cap with the adaptive ring cap (0 = unlimited).
pub(crate) fn combined_near_cap(near_cap: u32) -> u32 {
    match (near_cap, ring_cap()) {
        (n, 0) => n,
        (0, r) => r,
        (n, r) => n.min(r),
    }
}

fn ring_report() -> Value {
    let budget = crate::render::streaming::terrain_ring_budget_ms();
    let r = ring_lock();
    json!({
        "budget_ms": budget, "enabled": budget > 0.0, "active_cap_chunks": ring_cap_of(&r, budget),
        "launch_ms": crate::render::streaming::terrain_ring_budget_launch_ms(),
        "live": crate::render::streaming::terrain_ring_budget_live(),
        "smoothed_terrain_ms": (r.ema_ms * 1000.0).round() / 1000.0, "floor_chunks": RING_FLOOR,
        "samples": r.samples, "steps_down": r.steps_down, "steps_up": r.steps_up,
        "pacer_held_samples": r.pacer_held,
        // Tightest cap since reset, and chunks the combined near/ring cap left
        // out of the last rendered frame (0 headless or with both caps off).
        "min_cap_chunks": if budget > 0.0 { r.min_cap } else { 0 },
        "last_skipped_chunks": crate::render::near_terrain_skipped_chunks(),
        // Mean raw terrain GPU ms while uncapped vs capped since reset (null = none).
        "uncapped_samples": r.uncapped.1, "capped_samples": r.capped.1,
        "uncapped_avg_ms": side_avg(r.uncapped), "capped_avg_ms": side_avg(r.capped),
        // Acceptance A/B in one place: uncapped minus capped mean ms (null until
        // both sides have samples) and a verdict once each side has enough.
        "capped_saving_ms": ring_saving(&r).map_or(Value::Null, |s| json!((s * 1000.0).round() / 1000.0)),
        "ab_verdict": ring_verdict(&r),
        "ab_min_samples": RING_AB_MIN_SAMPLES,
        // View distance the A/B tallies belong to (0 = no sample yet) and how
        // often a view change cleared them since reset.
        "ab_view_chunks": r.ab_view, "ab_view_resets": r.ab_view_resets,
        // Pure controller replay (view 64, 4 ms); same step fn as the live cap.
        "check": ring_check(),
        // Pure draw-filter replay (view 64 layer); same predicate as the live filter.
        "filter_check": filter_check(),
        "horizon_adaptive": crate::render::horizon::adaptive_horizon_report(),
    })
}

/// Cutout range state: active metres (0 = off), launch flag value, live override.
fn cutout_report() -> Value {
    json!({
        "range_m": crate::render::streaming::terrain_cutout_range_m(),
        "launch_m": crate::render::streaming::terrain_cutout_launch_m(),
        "live": crate::render::streaming::terrain_cutout_range_live(),
        // The cap filters the indirect main list and the per-chunk tuft draws
        // (main pass and depth prepass); `path` says which one the last frame used.
        "applies": crate::render::streaming::terrain_cutout_range_m() > 0.0,
        "path": if crate::render::streaming::indirect_draws::active() { "indirect" } else { "per_chunk" },
        "last_skipped_draws": crate::render::streaming::indirect_draws::skipped_cutout_draws(),
        "last_skipped_triangles": crate::render::streaming::indirect_draws::skipped_cutout_indices() / 3,
    })
}

/// Translucent (water) range state: active metres (0 = off), launch flag, live
/// override and the last main list's skipped water draws and indices.
fn translucent_report() -> Value {
    json!({
        "range_m": crate::render::streaming::terrain_translucent_range_m(),
        "launch_m": crate::render::streaming::terrain_translucent_launch_m(),
        "live": crate::render::streaming::terrain_translucent_range_live(),
        "applies": crate::render::streaming::indirect_draws::active(),
        "last_skipped_draws": crate::render::streaming::indirect_draws::skipped_translucent_draws(),
        "last_skipped_indices": crate::render::streaming::indirect_draws::skipped_translucent_indices(),
        // Chunks whose mesh has the water group split out (only those can be capped).
        "last_split_chunks": crate::render::streaming::indirect_draws::split_translucent_chunks(),
        // Resident rebuilds asked when a live override turned the water split on or off.
        "rebuild_requests": crate::render::streaming::terrain_translucent_rebuilds(),
    })
}

/// Ground-detail range state: active metres (0 = off), launch flag, live
/// override, and chunk meshes built without detail because of it since start.
fn detail_range_report() -> Value {
    json!({
        "range_m": crate::render::streaming::terrain_detail_range_m(),
        "launch_m": crate::render::streaming::terrain_detail_launch_m(),
        "live": crate::render::streaming::terrain_detail_range_live(),
        "skipped_chunks_total": crate::mesh::detail_range_skips(),
        "refilled_chunks_total": crate::mesh::detail_range_refills(),
        "shed_chunks_total": crate::mesh::detail_range_sheds(),
    })
}

/// Chunk meshes built and their live bytes since the run started (counters
/// reset mid-run clamp to 0). Compare `live_bytes_per_mesh` with the detail
/// range on and off; read-only, meshing is unaffected.
fn run_mesh_build(start: (u64, u64)) -> Value {
    let (built, _, live, _) = crate::mesh::built_mesh_memory();
    let meshes = built.saturating_sub(start.0);
    let bytes = live.saturating_sub(start.1);
    json!({
        "meshes": meshes,
        "live_bytes": bytes,
        "live_bytes_per_mesh": bytes.checked_div(meshes).unwrap_or(0),
        "detail_range_m": crate::render::streaming::terrain_detail_range_m(),
    })
}

fn ring_cap_of(r: &RingCap, budget: f32) -> u32 { if budget > 0.0 { r.cap } else { 0 } }

/// Samples each side needs before the ring-cap A/B verdict is called.
const RING_AB_MIN_SAMPLES: u64 = 32;

/// Uncapped mean minus capped mean terrain ms; `None` while either side is empty.
fn ring_saving(r: &RingCap) -> Option<f64> {
    let (us, un) = r.uncapped;
    let (cs, cn) = r.capped;
    (un > 0 && cn > 0).then(|| us / un as f64 - cs / cn as f64)
}

/// "disabled", "no_samples", "uncapped_only", "insufficient", "capped_cheaper"
/// or "not_cheaper"; only the last two are an A/B result.
fn ring_verdict(r: &RingCap) -> &'static str {
    if crate::render::streaming::terrain_ring_budget_ms() <= 0.0 { return "disabled"; }
    match (r.uncapped.1, r.capped.1) {
        (0, 0) => "no_samples",
        (_, 0) => "uncapped_only",
        (u, c) if u < RING_AB_MIN_SAMPLES || c < RING_AB_MIN_SAMPLES => "insufficient",
        _ if ring_saving(r).is_some_and(|s| s > 0.0) => "capped_cheaper",
        _ => "not_cheaper",
    }
}

fn side_avg((sum, count): (f64, u64)) -> Value {
    if count == 0 { return Value::Null; }
    json!(((sum / count as f64) * 1000.0).round() / 1000.0)
}

fn avg_p95(samples: &[f32]) -> (Value, Value) {
    if samples.is_empty() { return (Value::Null, Value::Null); }
    let mut sorted = samples.to_vec();
    sorted.sort_by(f32::total_cmp);
    let avg = sorted.iter().sum::<f32>() / sorted.len() as f32;
    let index = ((sorted.len() as f32 * 0.95).ceil() as usize).clamp(1, sorted.len()) - 1;
    let p95 = sorted.get(index).copied().unwrap_or(avg);
    let round = |v: f32| json!((v * 1000.0).round() / 1000.0);
    (round(avg), round(p95))
}

/// Chunks where the near cap and the far ring both draw (N minus the ring's inner
/// edge); negative means a seam gap. `None` when either side is off.
fn handoff_overlap() -> Option<i64> {
    let near = crate::render::near_terrain_max_chunks();
    let [inner, _] = crate::render::far_voxels::active_ring()?;
    (near > 0).then(|| i64::from(near) - i64::from(inner))
}

/// True when a nonzero prepass range forces per-chunk draws although indirect
/// multidraw is available (the indirect lists hold every chunk), so a cap A/B
/// also changes the draw path; the owner reads this beside `draws`.
fn prepass_cap_multidraw_off() -> bool {
    crate::render::terrain_prepass_range_chunks() > 0 && crate::render::streaming::indirect_draws::active()
}

/// Dev op entry. `frames: Some(n)` starts a new run (replacing any), `None`
/// reports the current one. Without GPU timestamps the sample counts stay 0.
/// `cutout_range_m: Some(m)` sets the live cutout range first (negative = launch
/// flag, 0 = off), so one session can A/B the cap; `None` leaves it unchanged.
/// `ring_budget_ms: Some(ms)` likewise sets the live ring budget (negative = launch
/// flag, 0 = off) and restarts the adaptive cap from uncapped.
/// `translucent_range_m` likewise sets the live water range; turning the water
/// split on or off rebuilds resident terrain once so older meshes follow.
pub(crate) fn request(frames: Option<u32>, view_distance: i32, split_prepass: bool, cutout_range_m: Option<f32>, ring_budget_ms: Option<f32>, translucent_range_m: Option<f32>) -> Value {
    if let Some(m) = cutout_range_m {
        crate::render::streaming::set_terrain_cutout_range_live((m >= 0.0).then_some(m));
    }
    if let Some(m) = translucent_range_m {
        crate::render::streaming::set_terrain_translucent_range_live((m >= 0.0).then_some(m));
    }
    if let Some(ms) = ring_budget_ms {
        crate::render::streaming::set_terrain_ring_budget_live((ms >= 0.0).then_some(ms));
        let mut r = ring_lock();
        r.cap = 0;
        r.over = 0;
        r.under = 0;
        r.ema_ms = 0.0;
        r.samples = 0;
        r.steps_down = 0;
        r.steps_up = 0;
        r.pacer_held = 0;
        r.min_cap = 0;
        r.uncapped = (0.0, 0);
        r.capped = (0.0, 0);
        r.ab_view = 0;
        r.ab_view_resets = 0;
    }
    let mut slot = lock();
    let started = if let Some(frames) = frames {
        if let Some(prev) = slot.as_ref().filter(|r| r.done && r.cancelled.is_none() && !r.full.is_empty()) {
            let avg = prev.full.iter().sum::<f32>() / prev.full.len() as f32;
            *TRANSLUCENT_BASELINE.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some((prev.translucent_range_m, avg));
            *NEAR_CAP_BASELINE.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
                Some((prev.near_cap, avg, prev.indices / 3, prev.draws));
            *PREPASS_CAP_BASELINE.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
                Some((prev.prepass_range, avg, prev.prepass_chunks, prev.draws));
            let mut prev_fill = None;
            if !prev.vertex_only.is_empty() {
                let vertex = prev.vertex_only.iter().sum::<f32>() / prev.vertex_only.len() as f32;
                *FRONT_TO_BACK_BASELINE.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
                    Some((prev.front_to_back, avg - vertex));
                prev_fill = Some(avg - vertex);
            }
            *CUTOUT_BASELINE.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
                Some((prev.cutout_range_m, avg, prev_fill));
            let vertex_ms = (!prev.vertex_only.is_empty())
                .then(|| prev.vertex_only.iter().sum::<f32>() / prev.vertex_only.len() as f32);
            *DETAIL_BASELINE.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(DetailBaseline {
                range_m: prev.detail_range_m, full_ms: avg, vertex_ms,
                triangles: prev.indices / 3, bytes_per_mesh: bytes_per_mesh_since(prev.mesh_build_start),
            });
        }
        *slot = Some(Run {
            frames: frames.clamp(1, MAX_FRAMES), first_frame: None, full: Vec::new(), vertex_only: Vec::new(),
            draws: 0, indices: 0, prepass_chunks: 0, screen_culled: 0, skipped_cutout: 0, skipped_cutout_indices: 0,
            skipped_translucent: 0, skipped_translucent_indices: 0,
            detail_skips_start: crate::mesh::detail_range_skips(), skipped_detail: 0,
            mesh_build_start: { let (built, _, live, _) = crate::mesh::built_mesh_memory(); (built, live) },
            view_distance, cancelled: None, done: false,
            split_prepass, prepass_only: Vec::new(), prepass_missing: false,
            translucent_range_m: crate::render::streaming::terrain_translucent_range_m(),
            front_to_back: super::streaming::indirect_draws::front_to_back_on(),
            cutout_range_m: crate::render::streaming::terrain_cutout_range_m(),
            detail_range_m: crate::render::streaming::terrain_detail_range_m(),
            near_cap: crate::render::near_terrain_live_cap(),
            prepass_range: crate::render::terrain_prepass_range_chunks(),
        });
        crate::render::shadow::mark_far_cascade_run_start();
        shadow_lock().clear();
        crate::render::indirect::mark_cadence_run_start();
        mark_indirect_baseline(&indirect_lock());
        indirect_lock().clear();
        { let mut split = indirect_split_lock(); split.0.clear(); split.1.clear(); }
        true
    } else { false };
    let Some(run) = slot.as_ref() else {
        return json!({
            "active": false, "started": false, "done": false, "note": "no run; send frames to start",
            "prepass_range_chunks": crate::render::terrain_prepass_range_chunks(),
            "prepass_cap_multidraw_off": prepass_cap_multidraw_off(),
            "prepass_cutoff": crate::render::frame_pacer::prepass_cutoff_report(),
            "min_proj_px": crate::render::streaming::gpu_cull::min_proj_px(),
            "adaptive_cull": crate::render::streaming::gpu_cull::adaptive_cull_report(),
            "far_min_indices": far_min_indices_report(None),
            "horizon_cull": horizon_cull_report(None, None),
            "handoff_radius_chunks": crate::render::near_terrain_max_chunks(),
            "near_cap_live_chunks": crate::render::near_terrain_live_cap(),
            "far_ring_chunks": crate::render::far_voxels::active_ring(),
            "far_ring_drawn": crate::render::far_voxels::ring_drawn(),
            "handoff_overlap_chunks": handoff_overlap(),
            "ring_budget": ring_report(),
            "cutout": cutout_report(),
            "translucent": translucent_report(),
            "detail_range": detail_range_report(),
            "terrain_savers": crate::render::terrain_savers(),
            "stream_far_cap": crate::render::streaming::stream_far_cap_report(),
            "front_to_back": { "enabled": false, "live": super::streaming::indirect_draws::front_to_back_on() },
            "far_shadow_cadence": far_shadow_report(),
            "indirect_cadence": indirect_cadence_report(),
        });
    };
    let (full_avg, full_p95) = avg_p95(&run.full);
    let (vertex_avg, vertex_p95) = avg_p95(&run.vertex_only);
    let fill = match (full_avg.as_f64(), vertex_avg.as_f64()) {
        (Some(f), Some(v)) => json!(((f - v) * 1000.0).round() / 1000.0),
        _ => Value::Null,
    };
    let translucent_ab_reply = translucent_ab(run, &full_avg);
    let front_to_back_reply = front_to_back_report(run, &fill);
    let cutout_ab_reply = cutout_ab(run, &full_avg, &fill);
    let detail_ab_reply = detail_range_ab(run, &full_avg, &vertex_avg);
    let near_cap_ab_reply = near_cap_ab(run, &full_avg);
    let prepass_cap_ab_reply = prepass_cap_ab(run, &full_avg);
    let mut reply = json!({
        "active": !run.done && run.cancelled.is_none(), "started": started, "done": run.done,
        "drawing": run.first_frame.is_some(), "cancelled": run.cancelled, "frames": run.frames,
        "full_samples": run.full.len(), "vertex_only_samples": run.vertex_only.len(),
        "full_ms_avg": full_avg, "full_ms_p95": full_p95,
        "vertex_only_ms_avg": vertex_avg, "vertex_only_ms_p95": vertex_p95, "fill_ms": fill,
        "triangles": run.indices / 3, "draws": run.draws, "view_distance": run.view_distance,
        "prepass_chunks": run.prepass_chunks,
        "prepass_range_chunks": crate::render::terrain_prepass_range_chunks(),
        "prepass_cap_multidraw_off": prepass_cap_multidraw_off(),
        "prepass_cap_ab": prepass_cap_ab_reply,
        "prepass_cutoff": crate::render::frame_pacer::prepass_cutoff_report(),
        "min_proj_px": crate::render::streaming::gpu_cull::min_proj_px(),
        "adaptive_cull": crate::render::streaming::gpu_cull::adaptive_cull_report(),
        "screen_culled_chunks": run.screen_culled,
        "far_min_indices": far_min_indices_report(full_avg.as_f64()),
        "horizon_cull": horizon_cull_report(full_avg.as_f64(), Some(run.indices)),
        "cutout_range_m": crate::render::streaming::terrain_cutout_range_m(),
        "skipped_cutout_draws": run.skipped_cutout,
        "skipped_cutout_triangles": run.skipped_cutout_indices / 3,
        "cutout": cutout_report(),
        "cutout_ab": cutout_ab_reply,
        "translucent_range_m": crate::render::streaming::terrain_translucent_range_m(),
        "skipped_translucent": run.skipped_translucent,
        "skipped_translucent_indices": run.skipped_translucent_indices,
        "translucent": translucent_report(),
        "translucent_ab": translucent_ab_reply,
        "front_to_back": front_to_back_reply,
        "detail_range": detail_range_report(),
        "skipped_detail_chunks": run.skipped_detail,
        "run_mesh_build": run_mesh_build(run.mesh_build_start),
        "detail_range_ab": detail_ab_reply,
        "screen_cull_applied": crate::render::streaming::gpu_cull::screen_cull_applied(),
        "screen_cull_blocked_by": crate::render::streaming::gpu_cull::screen_cull_blocker(),
        "screen_cull_path": crate::render::streaming::gpu_cull::screen_cull_path(),
        "handoff_radius_chunks": crate::render::near_terrain_max_chunks(),
        "near_skipped_chunks": crate::render::near_terrain_skipped_chunks(),
        "near_cap_live_chunks": crate::render::near_terrain_live_cap(),
        "far_ring_chunks": crate::render::far_voxels::active_ring(),
        "far_ring_drawn": crate::render::far_voxels::ring_drawn(),
        "handoff_overlap_chunks": handoff_overlap(),
        "near_cap_ab": near_cap_ab_reply,
        "ring_budget": ring_report(),
        "terrain_savers": crate::render::terrain_savers(),
        "stream_far_cap": crate::render::streaming::stream_far_cap_report(),
        "far_shadow_cadence": far_shadow_report(),
        "indirect_cadence": indirect_cadence_report(),
    });
    if let Some(map) = reply.as_object_mut().filter(|_| run.split_prepass) {
        let (prepass_avg, prepass_p95) =
            if run.prepass_missing { (Value::Null, Value::Null) } else { avg_p95(&run.prepass_only) };
        // Color share of the full interval: everything after the prepass ends.
        let color = match (full_avg.as_f64(), prepass_avg.as_f64()) {
            (Some(f), Some(p)) => json!(((f - p) * 1000.0).round() / 1000.0),
            _ => Value::Null,
        };
        map.insert("split_prepass".into(), json!(true));
        map.insert("prepass_samples".into(), json!(run.prepass_only.len()));
        map.insert("prepass_missing".into(), json!(run.prepass_missing));
        map.insert("prepass_ms_avg".into(), prepass_avg);
        map.insert("prepass_ms_p95".into(), prepass_p95);
        map.insert("color_ms_avg".into(), color);
    }
    reply
}

// Measured auto-select for the terrain depth prepass (preference
// `terrain_prepass_auto`, default off = prepass always drawn, the old path).
// Every AUTO_PERIOD frames the other choice runs for a window; its median
// terrain stage time (prepass + main) is compared with the window just before
// it. The choice switches after AUTO_TRIALS consecutive trials at least 8%
// cheaper. Frame ids only: no wall clock.
const AUTO_PERIOD: u64 = 1200;
const AUTO_WINDOW: u64 = 30;
/// Flipped frames before the trial window counts samples.
const AUTO_SETTLE: u64 = 12;
/// Trial median must be at most this share of the baseline median.
const AUTO_GAIN: f32 = 0.92;
const AUTO_TRIALS: u32 = 2;
/// Trial p95 may be at most this share of the baseline p95 for a win.
const AUTO_P95_SLACK: f32 = 1.10;

struct Auto {
    enabled: bool,
    /// Current choice: true = prepass skipped.
    off: bool,
    anchor: Option<u64>,
    base: Vec<f32>,
    trial: Vec<f32>,
    /// Cycle index the samples belong to.
    cycle: u64,
    wins: u32,
    trials: u32,
    switches: u32,
    on_ms: Option<f32>,
    off_ms: Option<f32>,
    /// 95th percentile of the last on / off window (frame spikes the median hides).
    on_p95: Option<f32>,
    off_p95: Option<f32>,
    /// View distance (chunks) the current decision was measured at.
    view: Option<i32>,
    /// Times a view distance change restored the prepass and restarted trials.
    view_resets: u32,
    /// Trials with a cheaper median that did not count because p95 got worse.
    p95_vetoes: u32,
    /// Last frame id seen at the call site (for `next_flip_in`).
    last_frame: Option<u64>,
    /// Frames drawn with the flipped (trial) choice, so A/B runs can tell how
    /// many of their frames were trial frames.
    flipped_frames: u64,
    /// Cycle in which a window frame did not get the auto choice (paused or
    /// a `terrain_cost_split` run); its trial is discarded, not compared.
    tainted: Option<u64>,
    /// Trials discarded because their windows were tainted.
    tainted_cycles: u32,
}

static AUTO: Mutex<Auto> = Mutex::new(Auto {
    enabled: false, off: false, anchor: None, base: Vec::new(), trial: Vec::new(), cycle: 0,
    wins: 0, trials: 0, switches: 0, on_ms: None, off_ms: None, on_p95: None, off_p95: None,
    view: None, view_resets: 0, p95_vetoes: 0, last_frame: None, flipped_frames: 0,
    tainted: None, tainted_cycles: 0,
});

fn auto_lock() -> std::sync::MutexGuard<'static, Auto> {
    AUTO.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn median(samples: &mut [f32]) -> Option<f32> {
    if samples.is_empty() { return None; }
    samples.sort_by(f32::total_cmp);
    samples.get(samples.len() / 2).copied()
}

/// 95th percentile of samples already sorted by `median`.
fn p95_sorted(samples: &[f32]) -> Option<f32> {
    let n = samples.len();
    if n == 0 { return None; }
    samples.get(((n * 95).div_ceil(100)).saturating_sub(1).min(n - 1)).copied()
}

/// Preference `terrain_prepass_auto`. Turning it off restores the prepass.
pub(crate) fn set_prepass_auto(on: bool) {
    let mut a = auto_lock();
    if a.enabled == on { return; }
    *a = Auto { enabled: on, off: false, anchor: None, base: Vec::new(), trial: Vec::new(), cycle: 0,
        wins: 0, trials: 0, switches: 0, on_ms: None, off_ms: None, on_p95: None, off_p95: None,
        view: None, view_resets: 0, p95_vetoes: 0, last_frame: None, flipped_frames: 0,
        tainted: None, tainted_cycles: 0 };
}

/// Marks the current cycle tainted when `frame_id` lies in its baseline or
/// flipped window but the auto choice was not applied to it.
fn auto_taint(a: &mut Auto, frame_id: u64) {
    let Some(anchor) = a.anchor.filter(|_| !auto_held()) else { return };
    let (cycle, base, _, flipped) = auto_phase(anchor, frame_id);
    if cycle == a.cycle && (base || flipped) { a.tainted = Some(cycle); }
}

/// The decision holds for one view distance only: a change restores the
/// prepass, drops partial windows and re-anchors the trial cycle.
fn auto_check_view(a: &mut Auto, view: i32) {
    if a.view == Some(view) { return; }
    if a.view.is_some() {
        a.view_resets += 1;
        a.off = false;
        a.anchor = None;
        a.base.clear();
        a.trial.clear();
        a.cycle = 0;
        a.wins = 0;
        a.on_ms = None;
        a.off_ms = None;
        a.on_p95 = None;
        a.off_p95 = None;
        a.tainted = None;
    }
    a.view = Some(view);
}

pub(crate) fn prepass_auto_on() -> bool { auto_lock().enabled }

/// Dev hold for A/B runs: while set, auto keeps its current choice, runs no
/// trial windows and records no samples. Default false (trials run). Changing
/// it drops partial windows and re-anchors the cycle.
static AUTO_HOLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn set_prepass_auto_hold(on: bool) {
    use std::sync::atomic::Ordering;
    if AUTO_HOLD.swap(on, Ordering::Relaxed) == on { return; }
    let mut a = auto_lock();
    a.anchor = None;
    a.base.clear();
    a.trial.clear();
    a.cycle = 0;
    a.tainted = None;
}

fn auto_held() -> bool { AUTO_HOLD.load(std::sync::atomic::Ordering::Relaxed) }

/// (cycle, in baseline window, in trial window, flipped) for a frame id.
fn auto_phase(anchor: u64, frame_id: u64) -> (u64, bool, bool, bool) {
    let rel = frame_id.saturating_sub(anchor);
    let (cycle, pos) = (rel / AUTO_PERIOD, rel % AUTO_PERIOD);
    let trial_start = AUTO_PERIOD - AUTO_WINDOW;
    let flip_start = trial_start - AUTO_SETTLE;
    let base_start = flip_start - AUTO_WINDOW;
    (cycle, (base_start..flip_start).contains(&pos), pos >= trial_start, pos >= flip_start)
}

/// Called once per drawn frame at the prepass call site. True = skip the depth
/// prepass this frame. Off by preference, paused, without a prepass pipeline or
/// during a `terrain_cost_split` run it never skips nor trials.
pub(crate) fn skip_prepass(frame_id: u64, paused: bool, has_prepass: bool) -> bool {
    let mut a = auto_lock();
    if !a.enabled || !has_prepass { return false; }
    if paused {
        auto_taint(&mut a, frame_id);
        return false;
    }
    let busy = lock().as_ref().is_some_and(|r| !r.done && r.cancelled.is_none());
    auto_check_view(&mut a, crate::render::render_distance_settings().view_distance_chunks);
    if auto_held() {
        a.last_frame = Some(frame_id);
        return a.off;
    }
    let anchor = *a.anchor.get_or_insert(frame_id);
    let (cycle, _, _, flipped) = auto_phase(anchor, frame_id);
    // Late readbacks have landed by the next cycle's start plus a margin.
    if cycle > a.cycle && frame_id.saturating_sub(anchor) % AUTO_PERIOD >= DRAIN_FRAMES {
        let min = (AUTO_WINDOW / 2) as usize;
        let tainted = a.tainted.take() == Some(a.cycle);
        if tainted { a.tainted_cycles += 1; }
        if !tainted && a.base.len() >= min && a.trial.len() >= min {
            let (mut base, mut trial) = (std::mem::take(&mut a.base), std::mem::take(&mut a.trial));
            if let (Some(b), Some(t)) = (median(&mut base), median(&mut trial)) {
                let (on, off) = if a.off { (t, b) } else { (b, t) };
                a.on_ms = Some(on);
                a.off_ms = Some(off);
                let (bp, tp) = (p95_sorted(&base), p95_sorted(&trial));
                let (on_p, off_p) = if a.off { (tp, bp) } else { (bp, tp) };
                a.on_p95 = on_p;
                a.off_p95 = off_p;
                a.trials += 1;
                // A cheaper median only counts when the trial's p95 is not
                // more than AUTO_P95_SLACK worse (no trading spikes for median).
                let cheaper = t <= b * AUTO_GAIN;
                let spiky = matches!((bp, tp), (Some(bp), Some(tp)) if tp > bp * AUTO_P95_SLACK);
                if cheaper && spiky { a.p95_vetoes += 1; }
                a.wins = if cheaper && !spiky { a.wins + 1 } else { 0 };
                if a.wins >= AUTO_TRIALS {
                    a.off = !a.off;
                    a.wins = 0;
                    a.switches += 1;
                }
            }
        }
        a.base.clear();
        a.trial.clear();
        a.cycle = cycle;
    }
    a.last_frame = Some(frame_id);
    if busy {
        auto_taint(&mut a, frame_id);
        return a.off;
    }
    if flipped { a.flipped_frames += 1; }
    a.off != flipped
}

fn auto_record(frame_id: u64, terrain_ms: f32) {
    let mut a = auto_lock();
    let Some(anchor) = a.anchor.filter(|_| a.enabled && !auto_held()) else { return };
    if !terrain_ms.is_finite() || frame_id < anchor { return; }
    let (cycle, base, trial, _) = auto_phase(anchor, frame_id);
    if cycle != a.cycle { return; }
    let cap = AUTO_WINDOW as usize;
    if base && a.base.len() < cap { a.base.push(terrain_ms); }
    if trial && a.trial.len() < cap { a.trial.push(terrain_ms); }
}

/// `prepass_auto {enabled, state, on_ms, off_ms, on/off_p95_ms, trials, wins, switches}` for inspect culling.
pub(crate) fn prepass_auto_report() -> Value {
    let a = auto_lock();
    let round = |v: Option<f32>| v.map(|v| (v * 1000.0).round() / 1000.0);
    // Frames until the next flipped window starts (0 while inside one).
    let flip_start = AUTO_PERIOD - AUTO_WINDOW - AUTO_SETTLE;
    let next_flip_in = match (a.anchor, a.last_frame) {
        (Some(anchor), Some(last)) if a.enabled && !auto_held() => {
            let pos = last.saturating_sub(anchor) % AUTO_PERIOD;
            Some(flip_start.saturating_sub(pos))
        }
        _ => None,
    };
    json!({"enabled": a.enabled, "held": auto_held(), "next_flip_in": next_flip_in, "flipped_frames": a.flipped_frames, "state": if a.off { "off" } else { "on" },
        "on_ms": round(a.on_ms), "off_ms": round(a.off_ms),
        "on_p95_ms": round(a.on_p95), "off_p95_ms": round(a.off_p95), "trials": a.trials,
        "wins": a.wins, "switches": a.switches, "view_distance": a.view, "view_resets": a.view_resets,
        "p95_vetoes": a.p95_vetoes, "tainted_cycles": a.tainted_cycles, "p95_slack": AUTO_P95_SLACK,
        "period_frames": AUTO_PERIOD, "window_frames": AUTO_WINDOW})
}
