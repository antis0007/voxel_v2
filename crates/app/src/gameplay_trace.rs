//! Opt-in wall-time breakdown for live gameplay stalls.
use std::{sync::LazyLock, time::Instant};
pub(crate) mod cpu;
static ENABLED: LazyLock<bool> =
    LazyLock::new(|| std::env::var_os("VOXEL_GAMEPLAY_TRACE").is_some());
thread_local! {
    /// Wall time per named stage since the last `take_stages`, main thread only.
    static STAGES: std::cell::RefCell<(Instant, Vec<(String, f64)>)> =
        std::cell::RefCell::new((Instant::now(), Vec::new()));
    /// Wall time per named stage since the process started; never drained.
    static TOTALS: std::cell::RefCell<Vec<(String, f64)>> = const { std::cell::RefCell::new(Vec::new()) };
}
/// Running stage totals for readers that keep their own baseline
/// (`perf::session_log`), so they do not race `take_stages`.
pub fn totals() -> Vec<(String, f64)> {
    TOTALS.with_borrow(Clone::clone)
}
/// Clears the `nav.` stage totals so a probe measures only its own steps.
pub fn reset_totals() {
    TOTALS.with_borrow_mut(|t| t.retain(|(n, _)| !n.starts_with("nav.")));
}
/// Adds wall time to a named stage. Always on: one short list scan per call.
pub fn note(stage: &str, ms: f64) {
    TOTALS.with_borrow_mut(|totals| match totals.iter_mut().find(|(name, _)| name == stage) {
        Some((_, total)) => *total += ms,
        None => totals.push((stage.to_string(), ms)),
    });
    STAGES.with_borrow_mut(|(_, stages)| match stages.iter_mut().find(|(name, _)| name == stage) {
        Some((_, total)) => *total += ms,
        None => stages.push((stage.to_string(), ms)),
    });
}
/// Drains the stage totals with the seconds they cover.
pub fn take_stages() -> (f64, Vec<(String, f64)>) {
    STAGES.with_borrow_mut(|(since, stages)| {
        let seconds = since.elapsed().as_secs_f64();
        *since = Instant::now();
        (seconds, std::mem::take(stages))
    })
}
pub fn frame_stage(stage: &str) {
    static ENABLED: LazyLock<bool> =
        LazyLock::new(|| std::env::var_os("VOXEL_FRAME_STAGE_TRACE").is_some());
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    if *ENABLED {
        eprintln!(
            "[frame-stage] t={:.3} {stage}",
            START.elapsed().as_secs_f64()
        );
    }
}
/// Covers early returns and local cleanup before returning to the event pump.
pub struct EventScope(&'static str, Option<Instant>);
impl EventScope {
    pub fn new(event: &'static str) -> Self {
        frame_stage(event);
        Self(event, (*ENABLED && event != "event-redraw").then(Instant::now))
    }
}
impl Drop for EventScope {
    fn drop(&mut self) {
        if let Some(started) = self.1 {
            let ms = started.elapsed().as_secs_f64() * 1000.0;
            if ms >= 12.0 {
                eprintln!("[event-stall] stage={} ms={ms:.2}", self.0);
            }
        }
        frame_stage(match self.0 {
            "event-redraw" => "event-redraw-done",
            "event-resize" => "event-resize-done",
            "event-wait" => "event-wait-done",
            "event-window" => "event-window-done",
            "event-device" => "event-device-done",
            "event-new" => "event-new-done",
            _ => "event-other-done",
        });
    }
}
pub struct Trace {
    last: Option<Instant>,
    cpu: Option<u64>,
}
impl Trace {
    pub fn new() -> Self {
        Self {
            last: Some(Instant::now()),
            cpu: ENABLED.then(cpu::ticks).flatten(),
        }
    }
    pub fn mark(&mut self, stage: &str) {
        if let Some(last) = self.last.as_mut() {
            let cpu_now = ENABLED.then(cpu::ticks).flatten();
            let now = Instant::now();
            let ms = now.duration_since(*last).as_secs_f64() * 1000.0;
            note(stage, ms);
            if *ENABLED && ms >= 12.0 {
                let cpu_ms = cpu_now.zip(self.cpu).and_then(|(b, a)| b.checked_sub(a)).map(|v|v as f64 / 10_000.0);
                if let Some(cpu_ms) = cpu_ms {
                    eprintln!("[gameplay-stall] stage={stage} ms={ms:.2} cpu_ms={cpu_ms:.2}");
                } else {
                    eprintln!("[gameplay-stall] stage={stage} ms={ms:.2} cpu_ms=unavailable");
                }
            }
            *last = now;
            self.cpu = cpu_now;
        }
    }
}

/// Held keys for one fixed step, as `headless::Step::Hold` names them.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct HeldKeys {
    pub forward: bool,
    pub back: bool,
    pub left: bool,
    pub right: bool,
    pub jump: bool,
    pub sprint: bool,
    pub cast: bool,
    pub sneak: bool,
    pub dash: bool,
    pub place: bool,
    pub mine: bool,
    pub pick: bool,
    /// Exact yaw/pitch bits before the step; a change emits `Step::Aim`.
    pub aim: Option<[u32; 2]>,
}
impl HeldKeys {
    /// Dash and cast are edges: `hold_inputs` fires them once per Hold.
    fn edge(&self) -> bool { self.dash || self.cast }
    fn any(&self) -> bool { Self { aim: None, ..*self } != Self::default() }
    /// Bits of a finite look direction, pitch inside the headless `Aim` limit.
    pub fn look(yaw: f32, pitch: f32) -> Option<[u32; 2]> {
        (yaw.is_finite() && pitch.is_finite()).then(|| [yaw.to_bits(), pitch.clamp(-1.54, 1.54).to_bits()])
    }
}
const MAX_RUNS: usize = 100_000;
const FLUSH_TICKS: u64 = 1_200;
struct Recorder {
    path: std::path::PathBuf,
    world: String,
    scale: String,
    seed: u32,
    runs: Vec<(u32, HeldKeys)>,
    ticks: u64,
    dropped_edits: u32,
    started: bool,
    full: bool,
}
/// `VOXEL_RECORD_SCENARIO=<path>`: the window's step loop writes its held
/// keys as a scenario `--headless=<path>` replays. Unset: one `is_none`.
static RECORDER: LazyLock<Option<std::sync::Mutex<Recorder>>> = LazyLock::new(|| {
    std::env::var_os("VOXEL_RECORD_SCENARIO").map(|path| std::sync::Mutex::new(Recorder {
        path: path.into(), world: String::new(), scale: String::new(), seed: 0,
        runs: Vec::new(), ticks: 0, dropped_edits: 0, started: false, full: false,
    }))
});
pub fn recording() -> bool { RECORDER.is_some() }
const TRACE_EVERY: u64 = 120;
const MAX_TRACE: usize = 100_000;
/// Window pose trace: `(tick, hash)` every `TRACE_EVERY` steps, plus the latest
/// sample; written beside the scenario as `<path>.trace.json`.
/// `prev` is the sample before `last`, so a diff can align a window file that
/// ends one tick earlier than its headless replay.
struct PoseTrace { entries: Vec<(u64, u64)>, last: Option<(u64, u64)>, prev: Option<(u64, u64)>, truncated: bool }
static POSE_TRACE: std::sync::Mutex<PoseTrace> =
    std::sync::Mutex::new(PoseTrace { entries: Vec::new(), last: None, prev: None, truncated: false });
/// FNV-1a over position then velocity bits, in the order headless `hash_snapshot` feeds the pose.
pub fn pose_hash(pose: [f32; 6]) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for v in pose {
        for b in v.to_bits().to_le_bytes() { h = (h ^ u64::from(b)).wrapping_mul(0x100000001b3); }
    }
    h
}
fn trace_sample(tick: u64, pose: [f32; 6]) {
    let Ok(mut t) = POSE_TRACE.lock() else { return };
    let h = pose_hash(pose);
    if t.last.is_some_and(|(k, _)| k != tick) { t.prev = t.last; }
    t.last = Some((tick, h));
    if tick == 0 || tick % TRACE_EVERY != 0 { return; }
    if t.entries.len() >= MAX_TRACE { t.truncated = true; } else { t.entries.push((tick, h)); }
}
fn trace_reset() {
    if let Ok(mut t) = POSE_TRACE.lock() { *t = PoseTrace { entries: Vec::new(), last: None, prev: None, truncated: false }; }
}
/// Window trace; records why a replay may legitimately diverge (dropped terrain
/// edits, a recording that stopped at `MAX_RUNS`) so the diff can report it.
fn write_trace(r: &Recorder) {
    let out = std::path::PathBuf::from(format!("{}.trace.json", r.path.display()));
    let mut extra = String::new();
    if r.dropped_edits > 0 { extra.push_str(&format!(",\"dropped_edits\":{}", r.dropped_edits)); }
    if r.full { extra.push_str(",\"recording_full\":true"); }
    write_pose_json_with(&out, "window", &extra);
}
fn write_pose_json(out: &std::path::Path, source: &str) { write_pose_json_with(out, source, ""); }
fn write_pose_json_with(out: &std::path::Path, source: &str, extra: &str) {
    let Ok(t) = POSE_TRACE.lock() else { return };
    let Some((ticks, hash)) = t.last else { return };
    let entries = t.entries.iter().map(|(k, h)| format!("[{k},\"{h:016x}\"]")).collect::<Vec<_>>().join(",");
    let mut flag = if t.truncated { ",\"trace_truncated\":true".to_owned() } else { String::new() };
    if let Some((k, h)) = t.prev { flag.push_str(&format!(",\"prev\":[{k},\"{h:016x}\"]")); }
    flag.push_str(extra);
    let json = format!("{{\"source\":\"{source}\",\"hash_kind\":\"pose\",\"ticks\":{ticks},\"hash\":\"{hash:016x}\",\"trace\":[{entries}]{flag}}}\n");
    if let Err(error) = std::fs::write(out, json) {
        eprintln!("[record-scenario] write {} failed: {error}", out.display());
    }
}
/// `VOXEL_POSE_TRACE=<file>`: headless runs write the same pose trace as the
/// window recorder, so `--headless-trace-diff=<rec>.trace.json,<file>` compares them
/// (or set `VOXEL_POSE_DIFF=<rec>.trace.json` to diff at the end of the run).
/// With only `VOXEL_POSE_DIFF` set, the headless trace goes beside the window
/// trace as `<rec>.headless.trace.json`, so one variable is enough to compare.
static HEADLESS_POSE: LazyLock<Option<std::path::PathBuf>> = LazyLock::new(|| {
    std::env::var_os("VOXEL_POSE_TRACE").map(Into::into).or_else(|| {
        std::env::var_os("VOXEL_POSE_DIFF").map(|w| headless_trace_path(std::path::Path::new(&w)))
    })
});
/// `<rec>.trace.json` -> `<rec>.headless.trace.json`; any other name gets `.headless.json` appended.
fn headless_trace_path(window: &std::path::Path) -> std::path::PathBuf {
    let name = window.to_string_lossy();
    match name.strip_suffix(".trace.json") {
        Some(stem) if !stem.is_empty() => format!("{stem}.headless.trace.json").into(),
        _ => format!("{name}.headless.json").into(),
    }
}
/// Headless sample after a step; `tick` steps done, matching the window's pre-step sample.
pub fn headless_pose_sample(tick: u64, pose: [f32; 6]) {
    if HEADLESS_POSE.is_some() { trace_sample(tick, pose); }
}
/// Writes and clears the headless pose trace at the end of a run.
pub fn finish_headless_pose() {
    let Some(out) = HEADLESS_POSE.as_ref() else { return };
    write_pose_json(out, "headless");
    trace_reset();
    // `VOXEL_POSE_DIFF=<rec>.trace.json`: diff the window trace against this run
    // right away, printing the same line as `--headless-trace-diff`.
    if let Some(window) = std::env::var_os("VOXEL_POSE_DIFF") {
        let pair = format!("{},{}", std::path::Path::new(&window).display(), out.display());
        let code = crate::headless::trace_diff_main(&pair);
        if code != 0 { eprintln!("[record-scenario] window/headless pose diff exit {code}"); }
    }
}
/// Starts (or restarts, after writing the previous one) a recording for a world.
pub fn begin_recording(world: &str, scale: &str, seed: u32) {
    let Some(lock) = RECORDER.as_ref() else { return };
    let Ok(mut r) = lock.lock() else { return };
    if r.started && r.world == world && r.scale == scale && r.seed == seed { return; }
    if r.started { write(&r); }
    r.world = world.to_string();
    r.scale = scale.to_string();
    r.seed = seed;
    r.runs.clear();
    r.ticks = 0;
    r.dropped_edits = 0;
    r.started = true;
    r.full = false;
    trace_reset();
}
/// One sample per executed fixed step, before the step consumes it. Terrain
/// tools only replay under cellular authority, so they are dropped otherwise.
/// `pose` is player position then velocity before the step, i.e. after `ticks` steps.
pub fn record_step(mut keys: HeldKeys, cellular: bool, pose: [f32; 6]) {
    let Some(lock) = RECORDER.as_ref() else { return };
    let Ok(mut r) = lock.lock() else { return };
    if !r.started || r.full { return; }
    trace_sample(r.ticks, pose);
    if !cellular && (keys.place || keys.mine || keys.pick) {
        keys.place = false;
        keys.mine = false;
        keys.pick = false;
        r.dropped_edits = r.dropped_edits.saturating_add(1);
    }
    push(&mut r, keys);
    if r.ticks % FLUSH_TICKS == 0 { write(&r); }
}
fn push(r: &mut Recorder, keys: HeldKeys) {
    r.ticks += 1;
    if let Some((n, last)) = r.runs.last_mut()
        && *last == keys && !keys.edge() && *n < u32::MAX
    {
        *n += 1;
    } else if r.runs.len() >= MAX_RUNS {
        r.full = true;
        eprintln!("[record-scenario] stopped at {MAX_RUNS} steps, tick {}", r.ticks);
    } else {
        r.runs.push((1, keys));
    }
}
/// Writes the recording now; call at world exit.
pub fn finish_recording() {
    let Some(lock) = RECORDER.as_ref() else { return };
    let Ok(r) = lock.lock() else { return };
    if r.started { write(&r); }
}
fn write(r: &Recorder) {
    if let Err(error) = std::fs::write(&r.path, scenario_ron(r)) {
        eprintln!("[record-scenario] write {} failed: {error}", r.path.display());
    }
    write_trace(r);
}
fn scenario_ron(r: &Recorder) -> String {
    let mut steps = String::new();
    let mut aim = None;
    for (ticks, k) in &r.runs {
        if let Some([yaw, pitch]) = k.aim
            && aim != k.aim
        {
            aim = k.aim;
            steps.push_str(&format!("    Aim(yaw:{:?},pitch:{:?}),\n", f32::from_bits(yaw), f32::from_bits(pitch)));
        }
        if !k.any() {
            steps.push_str(&format!("    Advance(ticks:{ticks}),\n"));
            continue;
        }
        steps.push_str(&format!("    Hold(ticks:{ticks}"));
        for (on, name) in [
            (k.forward, "forward"), (k.back, "back"), (k.left, "left"), (k.right, "right"),
            (k.jump, "jump"), (k.sprint, "sprint"), (k.cast, "cast"), (k.sneak, "sneak"),
            (k.dash, "dash"), (k.place, "place"), (k.mine, "mine"), (k.pick, "pick"),
        ] {
            if on { steps.push_str(&format!(",{name}:true")); }
        }
        steps.push_str("),\n");
    }
    format!(
        "// Recorded window input: {} ticks, {} terrain edits dropped.\n(name:\"recorded\",world:{},scale:{},seed:{},steps:[\n{steps}])\n",
        r.ticks, r.dropped_edits, r.world, r.scale, r.seed
    )
}

#[cfg(test)]
mod record_tests {
    use super::*;
    #[test]
    fn equal_samples_merge_into_a_parsable_scenario() {
        let mut r = Recorder {
            path: Default::default(), world: "Superflat".into(), scale: "OneMeter".into(), seed: 7,
            runs: Vec::new(), ticks: 0, dropped_edits: 0, started: true, full: false,
        };
        let walk = HeldKeys { forward: true, ..Default::default() };
        for _ in 0..5 { push(&mut r, walk); }
        push(&mut r, HeldKeys::default());
        assert_eq!(r.runs.len(), 2);
        let parsed = ron::from_str::<crate::headless::Scenario>(&scenario_ron(&r));
        assert!(parsed.is_ok_and(|s| s.steps.len() == 2 && s.seed == 7));
    }
}
