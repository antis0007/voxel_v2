//! Always-on performance session log: `perf-session.log` in the save directory.
//!
//! Written during normal play so a slow machine can be diagnosed from one
//! file, without a terminal, a benchmark run or a debug overlay photo. The
//! previous session is kept as `perf-session.prev.log`. Benchmark runs write
//! `perf-bench.log` (and `.prev`) instead, so they never displace play logs.
//!
//! Lines are `[tag] key=value ...`:
//! - `[session]`, `[hardware]`, `[settings]`: what ran and where.
//! - `[mark]`: load timeline, seconds since process start and since the last mark.
//! - `[perf]` and its `[perf-*]` companions: one summary per interval and phase.
//! - `[hitch]`: a single slow frame with its stage split.
//! - `[event]`: anything else worth a timestamp (worker counts, cover builds).
//!
//! Frame code only formats a few lines every five seconds and hands them to
//! a writer thread; a full queue drops the line instead of waiting on disk.
//! `VOXEL_PERF_LOG=0` turns the log off. `tools/axiom-dev/perf-report.mjs`
//! reads it.
use super::PerfSample;
use std::{
    collections::HashSet,
    fmt::Write as _,
    io::Write as _,
    sync::{
        Mutex, OnceLock,
        mpsc::{SyncSender, sync_channel},
    },
    time::Instant,
};

/// Seconds of frames per `[perf]` summary.
const INTERVAL_S: f32 = 5.0;
/// A frame at least this long, and this many times the interval median, is a hitch.
const HITCH_FLOOR_MS: f32 = 50.0;
const HITCH_MEDIAN_FACTOR: f32 = 2.5;
/// Hitch lines per session; later ones are only counted.
const HITCH_LINES: u32 = 400;
/// Queued lines before new ones are dropped.
const QUEUE_LINES: usize = 512;
/// Iterations of the fixed integer workload behind `probe_ms`.
const PROBE_ITERATIONS: u32 = 4_000_000;

struct Log {
    sender: SyncSender<Line>,
    started: Instant,
    marks: Mutex<(HashSet<String>, f64)>,
}

enum Line {
    Text(String),
    /// Run the CPU speed probe on the writer thread and log it.
    Probe(f64),
}

static LOG: OnceLock<Option<Log>> = OnceLock::new();

fn log() -> Option<&'static Log> {
    LOG.get().and_then(Option::as_ref)
}

/// Opens the log. `started` is the process start used by `[startup-timing]`.
/// Safe to call once; later calls do nothing.
pub fn init(started: Instant, benchmark: bool) {
    LOG.get_or_init(|| {
        if std::env::var("VOXEL_PERF_LOG").as_deref() == Ok("0") {
            return None;
        }
        let directory = crate::world::storage::save_directory();
        if let Err(error) = std::fs::create_dir_all(&directory) {
            eprintln!("[perf-log] {}: {error}", directory.display());
            return None;
        }
        // Benchmark and capture runs keep their own pair, so a run started
        // after a play session never rotates that session out.
        let (name, previous) = if benchmark { ("perf-bench.log", "perf-bench.prev.log") } else { ("perf-session.log", "perf-session.prev.log") };
        let path = directory.join(name);
        // Best effort: a missing previous log is the normal first-run case.
        let _ = std::fs::rename(&path, directory.join(previous));
        let file = match std::fs::File::create(&path) {
            Ok(file) => file,
            Err(error) => {
                eprintln!("[perf-log] {}: {error}", path.display());
                return None;
            }
        };
        let (sender, receiver) = sync_channel::<Line>(QUEUE_LINES);
        let spawned = std::thread::Builder::new().name("perf-session-log".into()).spawn(move || {
            let mut out = std::io::BufWriter::new(file);
            // The first probe runs before the world loads: the unloaded reference.
            let reference = probe_ms();
            let _ = writeln!(out, "[probe] t=0.00 probe_ms={reference:.2} reference_ms={reference:.2} ratio=1.00");
            for line in receiver {
                let written = match line {
                    Line::Text(text) => writeln!(out, "{text}"),
                    Line::Probe(t) => {
                        let ms = probe_ms();
                        writeln!(out, "[probe] t={t:.2} probe_ms={ms:.2} reference_ms={reference:.2} ratio={:.2}",
                            ms / reference.max(0.001))
                    }
                };
                // A session log must survive a crash or a kill from the task manager.
                if written.is_err() || out.flush().is_err() {
                    break;
                }
            }
        });
        if let Err(error) = spawned {
            eprintln!("[perf-log] writer thread: {error}");
            return None;
        }
        println!("[perf-log] writing {}", path.display());
        let log = Log { sender, started, marks: Mutex::new((HashSet::new(), 0.0)) };
        send(&log, format!("[session] version={} benchmark={benchmark} debug_build={} pid={}",
            env!("CARGO_PKG_VERSION"), cfg!(debug_assertions), std::process::id()));
        send(&log, hardware_line());
        Some(log)
    });
}

fn send(log: &Log, text: String) {
    // A full queue means the disk is slower than the game; drop, never wait.
    let _ = log.sender.try_send(Line::Text(text));
}

fn seconds(log: &Log) -> f64 {
    log.started.elapsed().as_secs_f64()
}

/// A timestamped line under `[event]`. Callable from any thread.
pub fn event(name: &str, detail: impl std::fmt::Display) {
    if let Some(log) = log() {
        send(log, format!("[event] t={:.2} name={name} {detail}", seconds(log)));
    }
}

/// Installed and currently available system RAM in MiB, if reported by the OS.
pub fn system_memory_mib() -> Option<(u64, u64)> {
    OsCounters::read().system_memory.map(|m| (m.total_mib, m.available_mib))
}

/// An untimestamped header-style line (e.g. `[preset] ...`) for facts known
/// only after startup, such as the graphics adapter. Callable from any thread.
pub fn header(text: impl Into<String>) {
    if let Some(log) = log() {
        send(log, text.into());
    }
}

/// A load-timeline point. Only the first call per name is recorded until
/// `reset_marks` (a new world) clears the names.
pub fn mark(name: &str) {
    let Some(log) = log() else { return };
    let now = seconds(log);
    let since = {
        let Ok(mut marks) = log.marks.lock() else { return };
        if !marks.0.insert(name.to_string()) {
            return;
        }
        let since = now - marks.1;
        marks.1 = now;
        since
    };
    send(log, format!("[mark] t={now:.2} name={name} since_previous_s={since:.2}"));
}

/// Forgets world-scoped marks so the next world records its own timeline.
pub fn reset_world_marks() {
    if let Some(log) = log()
        && let Ok(mut marks) = log.marks.lock() {
        marks.0.retain(|name| !name.starts_with("world-"));
    }
}

/// What the frame loop knows about the session when a frame ends.
#[derive(Clone, Copy, Default)]
pub struct FrameState {
    pub in_world: bool,
    /// The loading screen is up or the spawn area is not ready.
    pub loading: bool,
    pub spawn_ready: bool,
    pub horizon_ready: bool,
    pub paused: bool,
}

/// Chunk census taken by the caller when `Frames::census_due` says so.
#[derive(Clone, Copy, Default)]
pub struct Census {
    pub visible: usize,
    pub missing: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Menu,
    Loading,
    Playing,
}

impl Phase {
    fn name(self) -> &'static str {
        match self {
            Self::Menu => "menu",
            Self::Loading => "loading",
            Self::Playing => "playing",
        }
    }
}

/// Per-frame accumulator owned by the frame loop (main thread).
pub struct Frames {
    last_frame: Option<Instant>,
    interval_started: Instant,
    phase: Phase,
    intervals_ms: Vec<f32>,
    cpu: super::CpuFrameStats,
    render: Sums,
    work_ms: f64,
    os: OsCounters,
    stage_totals: Vec<(String, f64)>,
    hitches_logged: u32,
    hitches_in_interval: u32,
    uploaded_meshes: usize,
    generated_chunks: usize,
    terrain_complete_marked: bool,
    settings_logged: bool,
    last_chunk: Option<crate::render::ChunkStreamerStats>,
    last_counters: Option<super::FrameCounters>,
}

#[derive(Default)]
struct Sums {
    acquire: f64,
    submit: f64,
    present: f64,
    gpu_total: f64,
    gpu_terrain: f64,
    gpu_shadow: f64,
    gpu_cloud: f64,
    gpu_sky: f64,
    gpu_post: f64,
    gpu_frames: u32,
}

impl Default for Frames {
    fn default() -> Self {
        Self {
            last_frame: None,
            interval_started: Instant::now(),
            phase: Phase::Menu,
            intervals_ms: Vec::with_capacity(1024),
            cpu: super::CpuFrameStats::default(),
            render: Sums::default(),
            work_ms: 0.0,
            os: OsCounters::read(),
            stage_totals: Vec::new(),
            hitches_logged: 0,
            hitches_in_interval: 0,
            uploaded_meshes: 0,
            generated_chunks: 0,
            terrain_complete_marked: false,
            settings_logged: false,
            last_chunk: None,
            last_counters: None,
        }
    }
}

impl Frames {
    /// True on the frame that will close an interval: the caller then counts
    /// visible and missing chunks (too slow to do every frame).
    pub fn census_due(&self) -> bool {
        log().is_some() && self.interval_started.elapsed().as_secs_f32() >= INTERVAL_S
    }

    /// Records the settings once the renderer exists. `settings` builds a
    /// `key=value` list; the caller owns the preference types.
    pub fn settings(&mut self, adapter: &str, resolution: [u32; 2], settings: impl FnOnce() -> String) {
        if self.settings_logged {
            return;
        }
        self.settings_logged = true;
        if let Some(log) = log() {
            let settings = settings();
            send(log, format!("[settings] adapter=\"{adapter}\" window={}x{} scene_scale_percent={} integrated_gpu={} weak_hardware={} low_spec={} lean_shading={} {settings}{} lean_low={}",
                resolution[0], resolution[1], crate::render::scene_scale_percent(), crate::render::integrated_gpu(),
                crate::low_spec::weak(), crate::low_spec::active(), crate::render::lean_shading(),
                crate::low_spec::lean_tag(), crate::low_spec::lean_low()));
        }
    }

    /// One presented frame. `census` is `Some` when `census_due` was true.
    pub fn frame(&mut self, sample: &PerfSample, state: FrameState, census: Option<Census>) {
        let Some(log) = log() else { return };
        let now = Instant::now();
        let phase = if !state.in_world { Phase::Menu } else if state.loading { Phase::Loading } else { Phase::Playing };
        self.last_chunk = Some(sample.chunk);
        self.last_counters = Some(sample.counters);
        if phase != self.phase {
            // Close the interval so a summary never mixes two phases.
            self.summary(log, state, census);
            if phase != Phase::Menu && self.phase == Phase::Menu {
                reset_world_marks();
                self.terrain_complete_marked = false;
                mark("world-first-frame");
            }
            self.phase = phase;
        }
        if state.in_world {
            if state.spawn_ready { mark("world-spawn-ready"); }
            if phase == Phase::Playing { mark("world-playable"); }
            if state.horizon_ready { mark("world-horizon-ready"); }
        }
        let interval_ms = self.last_frame.map_or(sample.cpu.total_ms, |last| (now - last).as_secs_f32() * 1000.0);
        self.last_frame = Some(now);
        if state.paused {
            // A paused or unfocused window measures the desktop, not the game.
            self.interval_started = now;
            self.clear();
            return;
        }
        self.intervals_ms.push(interval_ms);
        add_cpu(&mut self.cpu, &sample.cpu);
        self.work_ms += f64::from(sample.cpu.total_ms);
        let render = &sample.render;
        self.render.acquire += f64::from(render.surface_acquire_ms);
        self.render.submit += f64::from(render.submit_ms);
        self.render.present += f64::from(render.present_ms);
        if render.gpu_timestamps_supported && render.gpu_pass_total_ms > 0.0 {
            self.render.gpu_frames += 1;
            self.render.gpu_total += f64::from(render.gpu_pass_total_ms);
            self.render.gpu_terrain += f64::from(render.gpu_terrain_ms);
            self.render.gpu_shadow += f64::from(render.gpu_shadow_ms);
            self.render.gpu_cloud += f64::from(render.gpu_cloud_raymarch_ms + render.gpu_cloud_temporal_ms + render.gpu_cloud_composite_ms);
            self.render.gpu_sky += f64::from(render.gpu_sky_ms + render.gpu_sky_probe_ms);
            self.render.gpu_post += f64::from(render.gpu_postprocess_ms);
        }
        self.uploaded_meshes += sample.chunk.meshes_uploaded;
        self.generated_chunks += sample.chunk.terrain_generated;

        let median = running_median(&self.intervals_ms);
        if interval_ms >= HITCH_FLOOR_MS && interval_ms >= median * HITCH_MEDIAN_FACTOR {
            self.hitches_in_interval += 1;
            if self.hitches_logged < HITCH_LINES {
                self.hitches_logged += 1;
                let c = &sample.cpu;
                send(log, format!("[hitch] t={:.2} phase={} frame_ms={interval_ms:.1} work_ms={:.1} outside_work_ms={:.1} ui={:.1} sim={:.1} snapshot={:.1} stream={:.1} upload_wall={:.1} horizon={:.1} globe={:.1} cull={:.1} torch={:.1} weather={:.1} uniforms={:.1} render_call={:.1} acquire={:.1} submit={:.1} present={:.1} generating={} meshing={} pending={}",
                    seconds(log), phase.name(), c.total_ms, (interval_ms - c.total_ms).max(0.0), c.ui_ms, c.gameplay_ms, c.snapshot_ms,
                    c.streaming_ms, c.resident_upload_wall_ms, c.horizon_ms, c.globe_ms, c.culling_ms, c.torch_ms, c.weather_ms,
                    c.uniform_ms, c.render_ms, render.surface_acquire_ms, render.submit_ms, render.present_ms,
                    sample.chunk.generating, sample.chunk.meshing, sample.chunk.pending_schedule));
            }
        }
        if let Some(census) = census
            && phase == Phase::Playing && census.visible > 0 && census.missing == 0 && !self.terrain_complete_marked {
            self.terrain_complete_marked = true;
            mark("world-terrain-complete");
        }
        if self.interval_started.elapsed().as_secs_f32() >= INTERVAL_S {
            self.summary(log, state, census);
        }
    }

    fn clear(&mut self) {
        self.intervals_ms.clear();
        self.cpu = super::CpuFrameStats::default();
        self.render = Sums::default();
        self.work_ms = 0.0;
        self.hitches_in_interval = 0;
        self.uploaded_meshes = 0;
        self.generated_chunks = 0;
        self.os = OsCounters::read();
        self.stage_totals = crate::gameplay_trace::totals();
    }

    fn summary(&mut self, log: &Log, state: FrameState, census: Option<Census>) {
        let frames = self.intervals_ms.len();
        let wall_s = self.interval_started.elapsed().as_secs_f64();
        self.interval_started = Instant::now();
        if frames == 0 || wall_s <= 0.0 {
            self.clear();
            return;
        }
        let t = seconds(log);
        let n = frames as f64;
        let mut sorted = std::mem::take(&mut self.intervals_ms);
        sorted.sort_by(f32::total_cmp);
        let at = |q: f64| sorted[((n - 1.0) * q).round() as usize];
        let mean_ms = sorted.iter().map(|&ms| f64::from(ms)).sum::<f64>() / n;
        let phase = self.phase.name();
        send(log, format!("[perf] t={t:.2} phase={phase} seconds={wall_s:.2} frames={frames} fps={:.1} frame_ms_mean={mean_ms:.2} p50={:.2} p95={:.2} p99={:.2} max={:.2} hitches={} spawn_ready={} horizon_ready={} view_gov={}",
            n / wall_s, at(0.5), at(0.95), at(0.99), sorted[frames - 1], self.hitches_in_interval, state.spawn_ready, state.horizon_ready,
            crate::render::view_governor::shed()));

        // Where the frame went. `work` is the redraw callback; `outside_work`
        // is the rest of the frame interval: event pump, pacing and OS waits.
        let c = &self.cpu;
        let per = |ms: f32| f64::from(ms) / n;
        let work = self.work_ms / n;
        let gpu_wait = (self.render.acquire + self.render.present) / n;
        send(log, format!("[perf-cpu] t={t:.2} phase={phase} work={work:.2} outside_work={:.2} gpu_wait={gpu_wait:.2} ui={:.2} sim={:.2} snapshot={:.2} stream={:.2} upload_wall={:.2} horizon={:.2} globe={:.2} cull={:.2} torch={:.2} weather={:.2} uniforms={:.2} render_call={:.2} acquire={:.2} submit={:.2} present={:.2}",
            (mean_ms - work).max(0.0), per(c.ui_ms), per(c.gameplay_ms), per(c.snapshot_ms), per(c.streaming_ms),
            per(c.resident_upload_wall_ms), per(c.horizon_ms), per(c.globe_ms), per(c.culling_ms), per(c.torch_ms),
            per(c.weather_ms), per(c.uniform_ms), per(c.render_ms), self.render.acquire / n, self.render.submit / n,
            self.render.present / n));
        if self.render.gpu_frames > 0 {
            let g = f64::from(self.render.gpu_frames);
            let r = &self.render;
            send(log, format!("[perf-gpu] t={t:.2} phase={phase} passes={:.2} terrain={:.2} shadow={:.2} clouds={:.2} sky={:.2} postprocess={:.2} share_of_frame={:.2}{}",
                r.gpu_total / g, r.gpu_terrain / g, r.gpu_shadow / g, r.gpu_cloud / g, r.gpu_sky / g, r.gpu_post / g,
                (r.gpu_total / g) / mean_ms.max(0.001), crate::low_spec::lean_tag()));
        } else {
            send(log, format!("[perf-gpu] t={t:.2} phase={phase} timestamps=unsupported{}", crate::low_spec::lean_tag()));
        }
        if let (Some(chunk), Some(counters)) = (self.last_chunk, self.last_counters) {
            const MIB: f64 = 1_048_576.0;
            let census = census.map_or(String::new(), |c| format!(" visible={} missing={}", c.visible, c.missing));
            send(log, format!("[perf-stream] t={t:.2} phase={phase} generated_per_s={:.1} uploaded_per_s={:.1} requested={} generating={} meshing={} ready={} pending={} deferred={} draw_chunks={} triangles={} cpu_mib={:.0} gpu_mib={:.0} gpu_budget_mib={:.0} cpu_evictions={} gpu_evictions={} mesh_ms_p50={:.2} mesh_ms_p95={:.2} mesh_ms_max={:.2} meshes_per_s={:.1}{census}",
                self.generated_chunks as f64 / wall_s, self.uploaded_meshes as f64 / wall_s, chunk.requested, chunk.generating,
                chunk.meshing, chunk.ready_chunks + chunk.ready_meshes, chunk.pending_schedule, chunk.budget_deferred,
                counters.draw_chunks, counters.terrain_triangles, chunk.cpu_resident_bytes as f64 / MIB,
                chunk.gpu_resident_bytes as f64 / MIB, chunk.gpu_budget_bytes as f64 / MIB, chunk.cpu_evictions, chunk.gpu_evictions,
                chunk.mesh_ms_p50, chunk.mesh_ms_p95, chunk.mesh_ms_max, chunk.meshes_per_s));
            let (hits, misses, evictions) = crate::render::lod_cache_counters();
            let (by_count, by_bytes) = crate::render::lod_cache_evictions_by_cause();
            send(log, format!("[perf-lodcache] t={t:.2} phase={phase} limit_mib={} hits={hits} misses={misses} evictions={evictions} hit_rate={:.3} limit_entries={} evicted_by_count={by_count} evicted_by_bytes={by_bytes}",
                crate::render::lod_cache_mib(), crate::render::lod_cache_hit_rate(), crate::render::cache_entry_limit()));
        }
        let work = &self.cpu.simulation_work;
        if work.cellular_ticks_sampled > 0 || work.fixed_steps_deferred_by_budget > 0 {
            send(log, format!("[perf-sim] t={t:.2} phase={phase} cellular_steps={} chunk_visits={} updates={} steps_deferred_by_budget={}",
                work.cellular_ticks_sampled, work.cellular_chunk_visits, work.cellular_updates, work.fixed_steps_deferred_by_budget));
        }

        // Named sub-stages (gameplay_trace::note), ms per frame, largest first.
        let totals = crate::gameplay_trace::totals();
        let mut stages: Vec<(&str, f64)> = totals.iter().filter_map(|(name, total)| {
            let before = self.stage_totals.iter().find(|(n, _)| n == name).map_or(0.0, |(_, ms)| *ms);
            let per_frame = (total - before) / n;
            (per_frame >= 0.05).then_some((name.as_str(), per_frame))
        }).collect();
        stages.sort_by(|a, b| b.1.total_cmp(&a.1));
        if !stages.is_empty() {
            let mut line = format!("[perf-stages] t={t:.2} phase={phase}");
            for (name, ms) in stages.iter().take(20) {
                let _ = write!(line, " {name}={ms:.2}");
            }
            send(log, line);
        }

        // The operating system's side: who used the processors, memory, power.
        let os = OsCounters::read();
        let mut line = format!("[perf-os] t={t:.2} phase={phase}");
        if let (Some(now), Some(then)) = (os.main_thread_cpu_s, self.os.main_thread_cpu_s) {
            // Near 1: the frame thread never sleeps (CPU-bound). Low with a
            // long frame: it waits on the GPU, the pacer or a lock.
            let _ = write!(line, " main_thread_busy={:.2}", (now - then) / wall_s);
        }
        if let (Some(now), Some(then)) = (os.process_cpu_s, self.os.process_cpu_s) {
            let _ = write!(line, " process_cores={:.2}", (now - then) / wall_s);
        }
        if let (Some(now), Some(then)) = (os.system_busy_idle_s, self.os.system_busy_idle_s) {
            let (busy, idle) = (now.0 - then.0, now.1 - then.1);
            if busy + idle > 0.0 {
                let _ = write!(line, " system_cpu_percent={:.0}", busy / (busy + idle) * 100.0);
            }
        }
        if let Some(memory) = os.memory {
            let _ = write!(line, " process_mib={} commit_mib={} page_faults_per_s={:.0}", memory.working_set_mib,
                memory.commit_mib, self.os.memory.map_or(0.0, |then| f64::from(memory.page_faults.wrapping_sub(then.page_faults)) / wall_s));
        }
        if let Some(system) = os.system_memory {
            let _ = write!(line, " ram_free_mib={} ram_load_percent={}", system.available_mib, system.load_percent);
        }
        if let Some(power) = os.power {
            let _ = write!(line, " on_battery={} battery_percent={} battery_saver={}", power.on_battery, power.percent, power.saver);
        }
        send(log, line);
        // Processor speed against the unloaded start: throttling or contention.
        let _ = log.sender.try_send(Line::Probe(t));

        self.intervals_ms = sorted;
        self.clear();
    }
}

fn add_cpu(total: &mut super::CpuFrameStats, frame: &super::CpuFrameStats) {
    total.ui_ms += frame.ui_ms;
    total.gameplay_ms += frame.gameplay_ms;
    total.snapshot_ms += frame.snapshot_ms;
    total.streaming_ms += frame.streaming_ms;
    total.resident_upload_wall_ms += frame.resident_upload_wall_ms;
    total.horizon_ms += frame.horizon_ms;
    total.globe_ms += frame.globe_ms;
    total.culling_ms += frame.culling_ms;
    total.torch_ms += frame.torch_ms;
    total.weather_ms += frame.weather_ms;
    total.uniform_ms += frame.uniform_ms;
    total.render_ms += frame.render_ms;
    let (sum, work) = (&mut total.simulation_work, &frame.simulation_work);
    sum.cellular_ticks_sampled += work.cellular_ticks_sampled;
    sum.cellular_chunk_visits += work.cellular_chunk_visits;
    sum.cellular_updates += work.cellular_updates;
    sum.fixed_steps_deferred_by_budget += work.fixed_steps_deferred_by_budget;
}

/// Median of the frames so far in the interval, from a bounded sample of the
/// newest ones (the hitch test runs every frame).
fn running_median(intervals: &[f32]) -> f32 {
    let recent = &intervals[intervals.len().saturating_sub(31)..];
    if recent.is_empty() {
        return 0.0;
    }
    let mut copy = [0.0f32; 31];
    let copy = &mut copy[..recent.len()];
    copy.copy_from_slice(recent);
    copy.sort_by(f32::total_cmp);
    copy[copy.len() / 2]
}

/// Fixed integer workload, milliseconds. Slower than the first reading means
/// the processor is throttled or every core is taken.
fn probe_ms() -> f64 {
    let started = Instant::now();
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    for _ in 0..PROBE_ITERATIONS {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
    }
    std::hint::black_box(x);
    started.elapsed().as_secs_f64() * 1000.0
}

fn hardware_line() -> String {
    let threads = std::thread::available_parallelism().map_or(0, |n| n.get());
    let mut line = format!("[hardware] os={} arch={} logical_threads={threads}", std::env::consts::OS, std::env::consts::ARCH);
    if let Ok(cpu) = std::env::var("PROCESSOR_IDENTIFIER") {
        let _ = write!(line, " cpu=\"{cpu}\"");
    }
    let os = OsCounters::read();
    if let Some(system) = os.system_memory {
        let _ = write!(line, " ram_total_mib={} ram_free_mib={}", system.total_mib, system.available_mib);
    }
    if let Some(power) = os.power {
        let _ = write!(line, " on_battery={} battery_percent={} battery_saver={}", power.on_battery, power.percent, power.saver);
    }
    line
}

#[derive(Clone, Copy)]
struct ProcessMemory {
    working_set_mib: u64,
    commit_mib: u64,
    page_faults: u32,
}

#[derive(Clone, Copy)]
struct SystemMemory {
    total_mib: u64,
    available_mib: u64,
    load_percent: u32,
}

#[derive(Clone, Copy)]
struct Power {
    on_battery: bool,
    percent: u8,
    saver: bool,
}

#[derive(Clone, Copy, Default)]
struct OsCounters {
    main_thread_cpu_s: Option<f64>,
    process_cpu_s: Option<f64>,
    /// Whole machine: (busy, idle) processor seconds summed over cores.
    system_busy_idle_s: Option<(f64, f64)>,
    memory: Option<ProcessMemory>,
    system_memory: Option<SystemMemory>,
    power: Option<Power>,
}

impl OsCounters {
    /// Call on the frame thread: `main_thread_cpu_s` is the calling thread's.
    fn read() -> Self {
        os::read()
    }
}

#[cfg(windows)]
mod os {
    use super::{OsCounters, Power, ProcessMemory, SystemMemory};

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct FileTime { low: u32, high: u32 }
    impl FileTime {
        /// 100 ns ticks to seconds.
        fn seconds(self) -> f64 { ((u64::from(self.high) << 32) | u64::from(self.low)) as f64 * 1e-7 }
    }
    #[repr(C)]
    #[derive(Default)]
    struct MemoryCounters {
        size: u32, page_fault_count: u32, peak_working_set: usize, working_set: usize,
        quota_peak_paged: usize, quota_paged: usize, quota_peak_nonpaged: usize, quota_nonpaged: usize,
        pagefile_usage: usize, peak_pagefile_usage: usize,
    }
    #[repr(C)]
    #[derive(Default)]
    struct MemoryStatus {
        length: u32, load: u32, total_phys: u64, avail_phys: u64,
        total_page: u64, avail_page: u64, total_virtual: u64, avail_virtual: u64,
        avail_extended: u64,
    }
    #[repr(C)]
    #[derive(Default)]
    struct PowerStatus {
        ac_line: u8, battery_flag: u8, battery_percent: u8, system_status_flag: u8,
        battery_life_time: u32, battery_full_life_time: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> isize;
        fn GetCurrentThread() -> isize;
        fn GetProcessTimes(process: isize, creation: *mut FileTime, exit: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
        fn GetThreadTimes(thread: isize, creation: *mut FileTime, exit: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
        fn GetSystemTimes(idle: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
        fn K32GetProcessMemoryInfo(process: isize, counters: *mut MemoryCounters, size: u32) -> i32;
        fn GlobalMemoryStatusEx(status: *mut MemoryStatus) -> i32;
        fn GetSystemPowerStatus(status: *mut PowerStatus) -> i32;
    }

    pub(super) fn read() -> OsCounters {
        const MIB: u64 = 1024 * 1024;
        let mut out = OsCounters::default();
        let (mut creation, mut exit, mut kernel, mut user) = (FileTime::default(), FileTime::default(), FileTime::default(), FileTime::default());
        // SAFETY: every call below is a read-only query that fills
        // caller-owned, correctly sized `repr(C)` storage that lives for the
        // synchronous call. The pseudo handles from GetCurrentProcess and
        // GetCurrentThread need no close.
        unsafe {
            if GetThreadTimes(GetCurrentThread(), &mut creation, &mut exit, &mut kernel, &mut user) != 0 {
                out.main_thread_cpu_s = Some(kernel.seconds() + user.seconds());
            }
            if GetProcessTimes(GetCurrentProcess(), &mut creation, &mut exit, &mut kernel, &mut user) != 0 {
                out.process_cpu_s = Some(kernel.seconds() + user.seconds());
            }
            let mut idle = FileTime::default();
            if GetSystemTimes(&mut idle, &mut kernel, &mut user) != 0 {
                // Kernel time includes idle time.
                let total = kernel.seconds() + user.seconds();
                out.system_busy_idle_s = Some((total - idle.seconds(), idle.seconds()));
            }
            let mut memory = MemoryCounters { size: std::mem::size_of::<MemoryCounters>() as u32, ..Default::default() };
            if K32GetProcessMemoryInfo(GetCurrentProcess(), &mut memory, memory.size) != 0 {
                out.memory = Some(ProcessMemory {
                    working_set_mib: memory.working_set as u64 / MIB,
                    commit_mib: memory.pagefile_usage as u64 / MIB,
                    page_faults: memory.page_fault_count,
                });
            }
            let mut status = MemoryStatus { length: std::mem::size_of::<MemoryStatus>() as u32, ..Default::default() };
            if GlobalMemoryStatusEx(&mut status) != 0 {
                out.system_memory = Some(SystemMemory {
                    total_mib: status.total_phys / MIB,
                    available_mib: status.avail_phys / MIB,
                    load_percent: status.load,
                });
            }
            let mut power = PowerStatus::default();
            if GetSystemPowerStatus(&mut power) != 0 {
                out.power = Some(Power {
                    on_battery: power.ac_line == 0,
                    percent: power.battery_percent,
                    saver: power.system_status_flag & 1 != 0,
                });
            }
        }
        out
    }
}

#[cfg(not(windows))]
mod os {
    pub(super) fn read() -> super::OsCounters {
        super::OsCounters::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_median_uses_recent_frames() {
        assert_eq!(running_median(&[]), 0.0);
        assert_eq!(running_median(&[10.0, 30.0, 20.0]), 20.0);
        let mut frames = vec![100.0; 40];
        frames.extend([8.0; 31]);
        assert_eq!(running_median(&frames), 8.0);
    }

    #[test]
    fn probe_does_work() {
        assert!(probe_ms() > 0.0);
    }

    #[test]
    fn counters_read_without_panicking() {
        let counters = OsCounters::read();
        if cfg!(windows) {
            assert!(counters.process_cpu_s.is_some() && counters.system_memory.is_some());
        }
    }
}
