//! Full-benchmark diagnostics, separate from warmed world-performance samples.
use super::{CpuFrameStats, PerfSample};
use glam::Vec3;
use std::{
    cell::Cell,
    fmt::Write as _,
    fs::File,
    io::{BufWriter, Write},
    path::PathBuf,
    sync::mpsc::{SyncSender, TrySendError, sync_channel},
    thread::JoinHandle,
    time::Instant,
};

pub const REPORT_WINDOW_MS: f64 = 10_000.0;
pub const REPORT_MAX_FRAMES: usize = 1200;
pub const REPORT_WORST: usize = 20;

/// One-shot 10-second performance report recorder that writes `perf-report.txt`
/// on a worker thread so capture never hitches the frame loop.
pub struct PerfReport {
    samples: Vec<PerfSample>,
    elapsed_ms: f64,
    header: String,
    stage_names: Vec<String>,
    stage_baseline: Vec<(String, f64)>,
}

impl PerfReport {
    pub fn start(header: String) -> Self {
        Self {
            samples: Vec::with_capacity(REPORT_MAX_FRAMES),
            elapsed_ms: 0.0,
            header,
            stage_names: Vec::new(),
            stage_baseline: crate::gameplay_trace::totals(),
        }
    }

    /// Appends one rendered frame sample; returns true when the capture window is full.
    pub fn push(&mut self, s: &PerfSample) -> bool {
        self.samples.push(*s);
        self.elapsed_ms += f64::from(s.cpu.total_ms.max(0.0));
        self.elapsed_ms >= REPORT_WINDOW_MS || self.samples.len() >= REPORT_MAX_FRAMES
    }

    /// Snapshots main-thread gameplay trace deltas and writes the report on a worker thread.
    pub fn finish(mut self, path: PathBuf) {
        let frames = self.samples.len().max(1) as f64;
        let totals = crate::gameplay_trace::totals();
        let mut deltas: Vec<(String, f64)> = totals
            .into_iter()
            .filter_map(|(name, total)| {
                let before = self.stage_baseline.iter().find(|(n, _)| n == &name).map_or(0.0, |(_, ms)| *ms);
                let per_frame = (total - before) / frames;
                (per_frame >= 0.01).then_some((name, per_frame))
            })
            .collect();
        deltas.sort_by(|a, b| b.1.total_cmp(&a.1));
        self.stage_names = deltas.into_iter().map(|(name, ms)| format!("{name}={ms:.2}ms")).collect();

        let spawned = std::thread::Builder::new().name("perf-report".into()).spawn(move || {
            let text = self.format_report();
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            match std::fs::write(&path, text) {
                Ok(()) => super::session_log::event("perf-report", format!("path=\"{}\"", path.display())),
                Err(error) => {
                    eprintln!("[perf-report] failed writing {}: {error}", path.display());
                    super::session_log::event("perf-report", format!("error=\"{error}\" path=\"{}\"", path.display()));
                }
            }
        });
        if let Err(error) = spawned {
            eprintln!("[perf-report] failed spawning writer thread: {error}");
        }
    }

    fn format_report(&self) -> String {
        let mut out = String::with_capacity(4096);
        let _ = writeln!(out, "# AXIOM Performance Report");
        let _ = writeln!(out, "{}", self.header);
        let n = self.samples.len();
        if n == 0 {
            let _ = writeln!(out, "frames=0");
            return out;
        }
        let nf = n as f64;
        let mut frame_ms: Vec<f32> = self.samples.iter().map(|s| s.cpu.total_ms).collect();
        frame_ms.sort_unstable_by(f32::total_cmp);
        let at = |q: f64| frame_ms[((nf - 1.0) * q).round() as usize];
        let mean_ms = frame_ms.iter().map(|&v| f64::from(v)).sum::<f64>() / nf;
        let _ = writeln!(
            out,
            "\n[frames]\ncount={n} window_ms={:.1} fps_avg={:.1} mean_ms={mean_ms:.2} p50_ms={:.2} p95_ms={:.2} p99_ms={:.2} max_ms={:.2}",
            self.elapsed_ms,
            1000.0 / mean_ms.max(0.001),
            at(0.50),
            at(0.95),
            at(0.99),
            frame_ms[n - 1],
        );

        let (mut sim, mut stream, mut horizon, mut wait, mut render_call) = (0.0f64, 0.0, 0.0, 0.0, 0.0);
        let (mut ui, mut snapshot, mut cull, mut torch, mut weather, mut uniforms, mut outside) = (0.0f64, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
        let (mut acquire, mut submit, mut present) = (0.0f64, 0.0, 0.0);
        let mut gpu_frames = 0u64;
        let (mut gpu_total, mut gpu_terrain, mut gpu_shadow, mut gpu_clouds, mut gpu_sky, mut gpu_post) = (0.0f64, 0.0, 0.0, 0.0, 0.0, 0.0);
        let (mut gpu_indirect, mut gpu_outline, mut gpu_ui) = (0.0f64, 0.0, 0.0);

        for s in &self.samples {
            sim += f64::from(s.cpu.gameplay_ms);
            stream += f64::from(s.cpu.streaming_ms);
            horizon += f64::from(s.cpu.horizon_ms);
            wait += f64::from(s.render.surface_acquire_ms + s.render.present_ms);
            render_call += f64::from(s.cpu.render_ms);
            ui += f64::from(s.cpu.ui_ms);
            snapshot += f64::from(s.cpu.snapshot_ms);
            cull += f64::from(s.cpu.culling_ms);
            torch += f64::from(s.cpu.torch_ms);
            weather += f64::from(s.cpu.weather_ms);
            uniforms += f64::from(s.cpu.uniform_ms);
            outside += f64::from(s.cpu.outside_redraw_ms);
            acquire += f64::from(s.render.surface_acquire_ms);
            submit += f64::from(s.render.submit_ms);
            present += f64::from(s.render.present_ms);
            if s.render.gpu_timestamps_supported && s.render.gpu_pass_total_ms > 0.0 {
                gpu_frames += 1;
                gpu_total += f64::from(s.render.gpu_pass_total_ms);
                gpu_terrain += f64::from(s.render.gpu_terrain_ms);
                gpu_shadow += f64::from(s.render.gpu_shadow_ms);
                gpu_clouds += f64::from(s.render.gpu_cloud_raymarch_ms + s.render.gpu_cloud_temporal_ms + s.render.gpu_cloud_composite_ms);
                gpu_sky += f64::from(s.render.gpu_sky_ms + s.render.gpu_sky_probe_ms);
                gpu_post += f64::from(s.render.gpu_postprocess_ms);
                gpu_indirect += f64::from(s.render.gpu_indirect_ms);
                gpu_outline += f64::from(s.render.gpu_outline_ms);
                gpu_ui += f64::from(s.render.gpu_ui_ms);
            }
        }

        let _ = writeln!(
            out,
            "\n[cpu_avg_ms]\nsim={:.2} stream={:.2} horizon={:.2} wait={:.2} render_call={:.2} ui={:.2} snapshot={:.2} cull={:.2} torch={:.2} weather={:.2} uniforms={:.2} outside={:.2} acquire={:.2} submit={:.2} present={:.2}",
            sim / nf, stream / nf, horizon / nf, wait / nf, render_call / nf,
            ui / nf, snapshot / nf, cull / nf, torch / nf, weather / nf, uniforms / nf, outside / nf,
            acquire / nf, submit / nf, present / nf,
        );

        let _ = writeln!(out, "\n[gameplay_trace_stages]");
        if self.stage_names.is_empty() {
            let _ = writeln!(out, "none");
        } else {
            let _ = writeln!(out, "{}", self.stage_names.join(" "));
        }

        if gpu_frames > 0 {
            let gf = gpu_frames as f64;
            let _ = writeln!(
                out,
                "\n[gpu_avg_ms]\nsamples={gpu_frames} total={:.2} terrain={:.2} shadow={:.2} clouds={:.2} sky={:.2} postprocess={:.2} indirect={:.2} outline={:.2} ui={:.2}",
                gpu_total / gf, gpu_terrain / gf, gpu_shadow / gf, gpu_clouds / gf, gpu_sky / gf,
                gpu_post / gf, gpu_indirect / gf, gpu_outline / gf, gpu_ui / gf,
            );
        } else {
            let _ = writeln!(out, "\n[gpu_avg_ms]\ntimestamps=unsupported");
        }

        if let Some(last) = self.samples.last() {
            const MIB: f64 = 1_048_576.0;
            let c = &last.chunk;
            let k = &last.counters;
            let _ = writeln!(
                out,
                "\n[stream_profile]\nrequested={} generating={} meshing={} ready={} pending={} deferred={} draw_chunks={} triangles={} cpu_mib={:.1} gpu_mib={:.1} gpu_budget_mib={:.1} cpu_evictions={} gpu_evictions={} mesh_ms_p50={:.2} mesh_ms_p95={:.2} mesh_ms_max={:.2} meshes_per_s={:.1}",
                c.requested, c.generating, c.meshing, c.ready_chunks + c.ready_meshes,
                c.pending_schedule, c.budget_deferred, k.draw_chunks, k.terrain_triangles,
                c.cpu_resident_bytes as f64 / MIB, c.gpu_resident_bytes as f64 / MIB,
                c.gpu_budget_bytes as f64 / MIB, c.cpu_evictions, c.gpu_evictions,
                c.mesh_ms_p50, c.mesh_ms_p95, c.mesh_ms_max, c.meshes_per_s,
            );
        }

        let mut order: Vec<usize> = (0..n).collect();
        order.sort_unstable_by(|&a, &b| self.samples[b].cpu.total_ms.total_cmp(&self.samples[a].cpu.total_ms));
        let _ = writeln!(out, "\n[worst_frames]");
        for idx in order.into_iter().take(REPORT_WORST) {
            let s = &self.samples[idx];
            let wait_ms = s.render.surface_acquire_ms + s.render.present_ms;
            let _ = writeln!(
                out,
                "frame={idx} total={:.2} sim={:.2} stream={:.2} horizon={:.2} wait={wait_ms:.2} render_call={:.2} ui={:.2} outside={:.2} gpu={:.2}",
                s.cpu.total_ms, s.cpu.gameplay_ms, s.cpu.streaming_ms, s.cpu.horizon_ms,
                s.cpu.render_ms, s.cpu.ui_ms, s.cpu.outside_redraw_ms, s.render.gpu_pass_total_ms,
            );
        }
        out
    }
}

/// Separate time in the platform/event wait from work after presentation.
/// This uses no I/O and survives early returns from an event callback.
pub struct EventClock {
    ended: Cell<Instant>,
    idle_ms: Cell<f32>,
}
impl Default for EventClock {
    fn default() -> Self { Self { ended: Cell::new(Instant::now()), idle_ms: Cell::new(0.0) } }
}
impl EventClock {
    pub fn enter(&self) -> EventScope<'_> {
        self.idle_ms.set(self.idle_ms.get() + self.ended.get().elapsed().as_secs_f32() * 1000.0);
        EventScope(self)
    }
    pub fn take_idle_ms(&self) -> f32 { self.idle_ms.replace(0.0) }
}
pub struct EventScope<'a>(&'a EventClock);
impl Drop for EventScope<'_> {
    fn drop(&mut self) { self.0.ended.set(Instant::now()); }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PresentGap {
    pub count: u32,
    pub wait_ms: f32,
    pub redraw_ms: f32,
    pub device_events: u32,
    pub retry_late_ms: f32,
    pub redraw_dispatch_ms: f32,
    pub post_present_ms: f32,
    pub event_idle_ms: f32,
}

#[derive(Debug)]
pub struct RouteTiming {
    previous_cpu: Option<u64>,
    root: PathBuf,
    output: Option<SyncSender<String>>,
    writer: Option<JoinHandle<std::io::Result<()>>>,
    csv_dropped_frames: u64,
    frames: u64,
    loading_frames: u64,
    loading_transitions: u64,
    failed_renders: u64,
    was_ready: bool,
    /// Frame index of the first ready frame (-1 until one is seen).
    first_ready_frame: i64,
    samples: Vec<[f32; 2]>,
    sum: [f64; 2],
    max: [f32; 2],
    max_at: [f64; 2],
    io_failed: bool,
    finished: bool,
}

/// Read-only manifest env fields plus the headless first-ready state (no
/// recorder runs headless, so first_ready_frame is -1 and recording false).
pub fn observe(resident_chunks: Option<usize>) -> serde_json::Value {
    // Headless there is no frame counter: 0 means the live world already has
    // resident chunks (ready on the first observed frame), -1 means not ready.
    let first_ready = if resident_chunks.is_some_and(|n| n > 0) { 0 } else { -1 };
    serde_json::json!({
        "package": env!("CARGO_PKG_NAME"),
        "version": env!("CARGO_PKG_VERSION"),
        "build_profile": if cfg!(debug_assertions) { "debug" } else { "release" },
        "target_os": std::env::consts::OS,
        "target_arch": std::env::consts::ARCH,
        "target_gpu": "Radeon 780M",
        "gpu_adapter_recorded": false,
        "recording": false,
        "first_ready_frame": first_ready,
        "resident_chunks": resident_chunks.unwrap_or(0),
        "world_loaded": resident_chunks.is_some(),
        "max_samples": RouteTiming::MAX_SAMPLES,
        "max_sample_bytes": RouteTiming::MAX_SAMPLES * 8,
        "summary_file": "route-timing.json",
        "headless_recorder_active": false,
    })
}

impl RouteTiming {
    // At most 2 MiB of quantile samples; exact sums/maxima cover all frames.
    // Quantile truncation and dropped CSV rows are reported independently.
    const MAX_SAMPLES: usize = 262_144;

    pub fn new(root: PathBuf) -> std::io::Result<Self> {
        std::fs::create_dir_all(&root)?;
        // Invalidate a prior summary before truncating the CSV. A killed run
        // must never inherit the previous recording's closed summary.
        std::fs::write(
            root.join("route-timing.json"),
            "{\n  \"recording_closed\": false,\n  \"scope\": \"benchmark diagnostics; recording in progress\"\n}\n",
        )?;
        // Build/protocol manifest next to the capture. GPU adapter, settings
        // and the route steps are not recorded here; the owner fills them in.
        let profile = if cfg!(debug_assertions) { "debug" } else { "release" };
        let manifest = format!(
            "{{\n  \"package\": \"{}\",\n  \"version\": \"{}\",\n  \"build_profile\": \"{}\",\n  \"target_os\": \"{}\",\n  \"target_arch\": \"{}\",\n  \"target_gpu\": \"Radeon 780M\",\n  \"gpu_adapter_recorded\": false,\n  \"blocker\": \"adapter name, driver and settings not captured by this build; record them by hand; do not substitute data from another GPU\",\n  \"protocol\": \"capture surface, city, cave, reentry and mining/placing routes; compare cold start against warm frames and steady frames against hitches\"\n}}\n",
            env!("CARGO_PKG_NAME"),
            env!("CARGO_PKG_VERSION"),
            profile,
            std::env::consts::OS,
            std::env::consts::ARCH,
        );
        // Owner-supplied context via env vars (never invented here).
        let env_field = |k: &str| {
            let v = std::env::var(k).unwrap_or_default();
            let v: String = v.chars().filter(|c| !c.is_control() && *c != '"' && *c != '\\').take(200).collect();
            format!("\"{}\": \"{}\"", k.to_lowercase(), v)
        };
        let extra = format!(
            ",\n  {},\n  {},\n  {},\n  {},\n  {},\n  {},\n  {},\n  {},\n  {}\n}}\n",
            env_field("AXIOM_GPU_DRIVER"),
            env_field("AXIOM_SETTINGS_NOTE"),
            env_field("AXIOM_GIT_REV"),
            env_field("AXIOM_ROUTE_PHASE"),
            env_field("AXIOM_GPU_ADAPTER"),
            env_field("AXIOM_POWER_MODE"),
            env_field("AXIOM_DISPLAY_MODE"),
            // cold-create, warm-reopen or frontier-travel; fixture seed/save id.
            env_field("AXIOM_LOAD_KIND"),
            env_field("AXIOM_FIXTURE_ID"),
        );
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0);
        let extra = format!("{},\n  \"logical_cpus\": {}\n}}\n", extra.trim_end().trim_end_matches('}').trim_end(), threads);
        let manifest = match manifest.trim_end().strip_suffix('}') {
            Some(head) => format!("{}{}", head.trim_end(), extra),
            None => manifest,
        };
        if let Err(e) = std::fs::write(root.join("route-manifest.json"), manifest) {
            eprintln!("[route-timing] manifest write failed: {e}");
        }
        let mut output = BufWriter::new(File::create(root.join("route-frames.csv"))?);
        writeln!(
            output,
            "frame,seconds,horizon_ready,measuring_at_render,physics,render_ok,eye_x_m,eye_y_m,eye_z_m,yaw,pitch,total_ms,ui_ms,gameplay_ms,snapshot_ms,stream_ms,horizon_ms,cull_ms,torch_ms,weather_ms,uniform_ms,render_cpu_ms,width,height,resident_upload_wall_ms,redraw_ms,outside_redraw_ms,gate_retries,gate_wait_ms,gate_retry_redraw_ms,device_events,gpu_retry_late_ms,redraw_dispatch_ms,acquire_ms,post_present_ms,event_idle_ms,thread_cpu_ms"
        )?;
        // Disk writes must not stall the frame being measured. Bound queued
        // rows; loss is reported rather than blocking or growing the queue.
        let (sender, rows) = sync_channel::<String>(256);
        let writer = std::thread::Builder::new().name("route-csv".into()).spawn(
            move || -> std::io::Result<()> {
                for row in rows {
                    output.write_all(row.as_bytes())?;
                }
                output.flush()
            },
        )?;
        Ok(Self {
            previous_cpu: None,
            root,
            output: Some(sender),
            writer: Some(writer),
            csv_dropped_frames: 0,
            frames: 0,
            loading_frames: 0,
            loading_transitions: 0,
            failed_renders: 0,
            was_ready: false,
            first_ready_frame: -1,
            samples: Vec::new(),
            sum: [0.0; 2],
            max: [0.0; 2],
            max_at: [0.0; 2],
            io_failed: false,
            finished: false,
        })
    }

    pub fn record(
        &mut self,
        seconds: f64,
        ready: bool,
        measuring: bool,
        physics: bool,
        render_ok: bool,
        eye_m: Vec3,
        yaw: f32,
        pitch: f32,
        cpu: CpuFrameStats,
        size: [u32; 2],
        redraw_ms: f32,
        acquire_ms: f32,
        gap: PresentGap,
    ) {
        if self.finished {
            return;
        }
        // Windows accounts this coarsely: useful over long stalls/intervals,
        // not as a precise CPU cost for a single short frame. -1 is unavailable.
        let cpu_now = crate::gameplay_trace::cpu::ticks();
        let thread_cpu_ms = cpu_now.zip(self.previous_cpu)
            .and_then(|(now, old)| now.checked_sub(old))
            .map_or(-1.0, |ticks| ticks as f64 / 10_000.0);
        self.previous_cpu = cpu_now;
        let frame = self.frames;
        self.frames += 1;
        self.loading_frames += u64::from(!ready);
        self.loading_transitions += u64::from(!ready && self.was_ready);
        self.failed_renders += u64::from(!render_ok);
        if ready && self.first_ready_frame < 0 {
            self.first_ready_frame = frame as i64;
        }
        self.was_ready = ready;
        let values = [cpu.total_ms, cpu.horizon_ms];
        if self.samples.len() < Self::MAX_SAMPLES {
            self.samples.push(values);
        }
        for i in 0..2 {
            self.sum[i] += values[i] as f64;
            if values[i] > self.max[i] {
                self.max[i] = values[i];
                self.max_at[i] = seconds;
            }
        }
        if let Some(output) = self.output.as_ref() {
            let row = format!(
                "{frame},{seconds:.6},{ready},{measuring},{physics},{render_ok},{:.4},{:.4},{:.4},{yaw:.6},{pitch:.6},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{},{},{:.4},{redraw_ms:.4},{:.4},{},{:.4},{:.4},{},{:.4},{:.4},{acquire_ms:.4},{:.4},{:.4},{thread_cpu_ms:.4}\n",
                eye_m.x,
                eye_m.y,
                eye_m.z,
                cpu.total_ms,
                cpu.ui_ms,
                cpu.gameplay_ms,
                cpu.snapshot_ms,
                cpu.streaming_ms,
                cpu.horizon_ms,
                cpu.culling_ms,
                cpu.torch_ms,
                cpu.weather_ms,
                cpu.uniform_ms,
                cpu.render_ms,
                size[0],
                size[1],
                cpu.resident_upload_wall_ms,
                (cpu.total_ms - redraw_ms).max(0.0),
                gap.count,
                gap.wait_ms,
                gap.redraw_ms,
                gap.device_events,
                gap.retry_late_ms,
                gap.redraw_dispatch_ms,
                gap.post_present_ms,
                gap.event_idle_ms,
            );
            match output.try_send(row) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => self.csv_dropped_frames += 1,
                Err(TrySendError::Disconnected(_)) => {
                    self.io_failed = true;
                    self.csv_dropped_frames += 1;
                    self.output = None;
                }
            }
        } else {
            self.csv_dropped_frames += 1;
        }
    }

    pub fn finish(&mut self) {
        if self.finished {
            return;
        }
        self.finished = true;
        // Finalization happens after measurement, never in record(). The
        // native capture launcher imposes the overall shutdown deadline.
        self.output = None;
        if let Some(writer) = self.writer.take() {
            match writer.join() {
                Ok(Ok(())) => {}
                result => {
                    self.io_failed = true;
                    eprintln!("[route-timing] CSV writer failed: {result:?}");
                }
            }
        }
        let quantile = |index: usize, fraction: f64| {
            let mut values: Vec<f32> = self.samples.iter().map(|v| v[index]).collect();
            values.sort_unstable_by(f32::total_cmp);
            let k = ((values.len().saturating_sub(1) as f64 * fraction).round()) as usize;
            values.get(k).copied().unwrap_or(0.0)
        };
        let denominator = self.frames.max(1) as f64;
        let summary = format!(
            concat!(
                "{{\n  \"recording_closed\": true,\n  \"scope\": \"all benchmark render attempts including loading and warmup; total_ms is successful-presentation cadence (redraw wall time on failure); CSV redraw_ms isolates this redraw and outside_redraw_ms includes event-loop gaps, earlier failed attempts and recorder IO; CPU stage timers exclude asynchronous GPU work; diagnostic only\",\n",
                "  \"frames\": {},\n  \"loading_frames\": {},\n  \"ready_to_loading_transitions\": {},\n  \"first_ready_frame\": {},\n",
                "  \"failed_renders\": {},\n  \"csv_io_failed\": {},\n  \"csv_dropped_frames\": {},\n  \"quantile_samples\": {},\n  \"quantiles_complete\": {},\n",
                "  \"total_ms\": {{\"mean\": {:.4}, \"p95\": {:.4}, \"p99\": {:.4}, \"max\": {:.4}, \"max_at_seconds\": {:.6}}},\n",
                "  \"horizon_ms\": {{\"mean\": {:.4}, \"p95\": {:.4}, \"p99\": {:.4}, \"max\": {:.4}, \"max_at_seconds\": {:.6}}}\n}}\n"
            ),
            self.frames,
            self.loading_frames,
            self.loading_transitions,
            self.first_ready_frame,
            self.failed_renders,
            self.io_failed,
            self.csv_dropped_frames,
            self.samples.len(),
            self.samples.len() as u64 == self.frames,
            self.sum[0] / denominator,
            quantile(0, 0.95),
            quantile(0, 0.99),
            self.max[0],
            self.max_at[0],
            self.sum[1] / denominator,
            quantile(1, 0.95),
            quantile(1, 0.99),
            self.max[1],
            self.max_at[1]
        );
        if let Err(error) = std::fs::write(self.root.join("route-timing.json"), summary) {
            eprintln!("[route-timing] cannot save summary: {error}");
        }
        println!(
            "[route-timing] frames={} loading={} transitions={} max_horizon_ms={:.4} io_failed={}",
            self.frames, self.loading_frames, self.loading_transitions, self.max[1], self.io_failed
        );
    }
}

impl Drop for RouteTiming {
    fn drop(&mut self) {
        self.finish();
    }
}
