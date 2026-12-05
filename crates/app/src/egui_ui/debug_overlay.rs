//! F3 readout: plain text lines on translucent strips, no window chrome.
use egui::{Align, Color32, FontId, Rect, vec2};
use engine_core::{CHUNK_SIZE, floor_div};
use glam::{IVec3, Vec3};

use crate::perf::{CpuFrameStats, PerfSnapshot};

const FONT: f32 = 12.0;
const STRIP: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 150);
const TEXT: Color32 = Color32::from_rgb(224, 224, 224);
const WARN: Color32 = Color32::from_rgb(255, 196, 92);
const BAD: Color32 = Color32::from_rgb(255, 110, 96);
const MACHINE: Color32 = Color32::from_rgb(133, 215, 227);
const GRAPH: [f32; 2] = [180.0, 34.0];
const RIGHT_BOTTOM: &str = "debug_overlay_right_bottom";

pub(super) struct Readout<'a> {
    pub fps: u32,
    pub perf: &'a PerfSnapshot,
    pub pos: Vec3,
    pub yaw: f32,
    pub scale_label: &'a str,
    pub biome: &'a str,
    pub danger: u8,
    pub elevation_m: f32,
    pub time_label: &'a str,
    pub environment_lag: u64,
    pub cave_culled: usize,
    pub cursor: String,
    pub pending_cells: usize,
    /// Targeted machine, from `dev_panel::machine::lines`.
    pub machine: Vec<String>,
}

/// Draws both columns; returns the left column's rect for HUD stacking.
///
/// Paint only: any egui widget or `Area` here, even hover-only, wins the hit
/// test over the panels underneath and swallows their clicks.
pub(super) fn draw(ctx: &egui::Context, r: &Readout) -> Rect {
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("debug_overlay")));
    let screen = ctx.content_rect();
    let mut left = Rect::from_min_size(screen.min + vec2(4.0, 4.0), vec2(0.0, 0.0));
    for (text, color) in left_lines(r) {
        let strip = line(&painter, egui::pos2(left.left(), left.bottom()), Align::Min, &text, color);
        left = left.union(strip);
        left.max.y += 1.0;
    }
    let mut y = screen.top() + 4.0;
    let right = screen.right() - 4.0;
    for (text, color) in right_lines(r.perf) {
        y = line(&painter, egui::pos2(right, y), Align::Max, &text, color).bottom() + 1.0;
    }
    let graph = Rect::from_min_size(egui::pos2(right - GRAPH[0], y + 2.0), vec2(GRAPH[0], GRAPH[1]));
    frame_graph(&painter, graph, r.perf);
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(RIGHT_BOTTOM), graph.bottom()));
    left
}

/// Bottom edge of last frame's right column, so the minimap can sit below it.
pub(super) fn right_bottom(ctx: &egui::Context) -> Option<f32> {
    ctx.data(|d| d.get_temp(egui::Id::new(RIGHT_BOTTOM)))
}

fn left_lines(r: &Readout) -> Vec<(String, Color32)> {
    let p = r.perf;
    let block = r.pos.floor().as_ivec3();
    let chunk = IVec3::new(
        floor_div(block.x, CHUNK_SIZE),
        floor_div(block.y, CHUNK_SIZE),
        floor_div(block.z, CHUNK_SIZE),
    );
    let fps_color = if p.fps_1p_low > 0.0 && p.fps_1p_low < 30.0 { BAD } else { TEXT };
    let mut out = vec![
        (
            format!(
                "{} fps  {:.1} ms  p95 {:.1}  1% {:.0}",
                r.fps, p.frame_ms_avg, p.frame_ms_p95, p.fps_1p_low
            ),
            fps_color,
        ),
        (format!("XYZ {:.2} / {:.2} / {:.2}", r.pos.x, r.pos.y, r.pos.z), TEXT),
        (format!("Block {} {} {}", block.x, block.y, block.z), TEXT),
        (format!("Chunk {} {} {}  in {} {} {}", chunk.x, chunk.y, chunk.z,
            block.x - chunk.x * CHUNK_SIZE, block.y - chunk.y * CHUNK_SIZE,
            block.z - chunk.z * CHUNK_SIZE), TEXT),
        (format!("Facing {}  {:.1}°", facing(r.yaw), r.yaw.to_degrees().rem_euclid(360.0)), TEXT),
        (format!("Biome {}  {:.0} m  Danger {}", r.biome, r.elevation_m, r.danger), TEXT),
        z_level_line(r.elevation_m),
        (format!("{}  voxel {}", r.time_label, r.scale_label), TEXT),
        (format!("Cave-culled {}", r.cave_culled), TEXT),
        freight_ledger_line(crate::world::orbital::dynamics::last_ledger_residual()),
    ];
    if r.environment_lag > 1 {
        out.push((format!("Environment {} s behind", r.environment_lag), BAD));
    }
    if !r.cursor.is_empty() {
        out.push((r.cursor.clone(), TEXT));
    }
    if r.pending_cells > 0 {
        out.push((format!("{} cells queued", r.pending_cells), WARN));
    }
    for (i, text) in r.machine.iter().enumerate() {
        out.push((text.clone(), if i == 0 { MACHINE } else { TEXT }));
    }
    out
}

/// Read-only freight momentum ledger check; red when the residual is non-zero.
fn freight_ledger_line(residual: i64) -> (String, Color32) {
    (format!("Freight ledger residual: {residual}"), if residual == 0 { TEXT } else { BAD })
}

#[derive(serde::Deserialize)]
struct ZBand {
    top_z: i32,
    name: String,
}

#[derive(serde::Deserialize)]
struct ZLevels {
    level_m: f32,
    bands: Vec<ZBand>,
}

/// The z-level table from assets/z_levels.ron, or `None` when it fails to parse.
fn z_levels() -> Option<&'static ZLevels> {
    static TABLE: std::sync::OnceLock<Option<ZLevels>> = std::sync::OnceLock::new();
    TABLE
        .get_or_init(|| match ron::from_str(include_str!("../../../../assets/z_levels.ron")) {
            Ok(t) => Some(t),
            Err(e) => {
                eprintln!("[z_levels] assets/z_levels.ron: {e}");
                None
            }
        })
        .as_ref()
}

/// Z-level counted from sea level (z = 0) and its depth band name.
fn z_level(elevation_m: f32) -> (i32, &'static str) {
    let Some(t) = z_levels() else {
        return ((elevation_m - engine_voxel::WATER_LEVEL_METERS).floor() as i32, "");
    };
    let z = ((elevation_m - engine_voxel::WATER_LEVEL_METERS) / t.level_m.max(0.01)).floor() as i32;
    let band = t.bands.iter().rev().find(|b| z <= b.top_z).map_or("", |b| b.name.as_str());
    (z, band)
}

fn z_level_line(elevation_m: f32) -> (String, Color32) {
    let (z, band) = z_level(elevation_m);
    (if band.is_empty() { format!("Z-level {z}") } else { format!("Z-level {z}  {band}") }, TEXT)
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum FrameLimit {
    Cpu,
    Gpu,
    Wait,
}

/// Names the largest of CPU work, GPU passes and other wait (ms).
fn classify(cpu_ms: f32, gpu_ms: f32, wait_ms: f32) -> FrameLimit {
    if gpu_ms >= cpu_ms && gpu_ms >= wait_ms {
        FrameLimit::Gpu
    } else if cpu_ms >= wait_ms {
        FrameLimit::Cpu
    } else {
        FrameLimit::Wait
    }
}

#[cfg(test)]
mod classify_tests {
    use super::*;

    #[test]
    fn picks_largest() {
        assert_eq!(classify(5.0, 92.0, 0.0), FrameLimit::Gpu);
        assert_eq!(classify(20.0, 5.0, 1.0), FrameLimit::Cpu);
        assert_eq!(classify(2.0, 5.0, 30.0), FrameLimit::Wait);
    }
}

fn right_lines(p: &PerfSnapshot) -> Vec<(String, Color32)> {
    let mut out = Vec::new();
    if !p.adapter_summary.is_empty() {
        out.push((p.adapter_summary.clone(), TEXT));
    }
    out.push((format!("{}x{}", p.resolution[0], p.resolution[1]), TEXT));
    let cpu = p.cpu_avg.total_ms;
    if p.render_avg.gpu_timestamps_supported {
        let gpu = p.render_avg.gpu_pass_total_ms;
        let cpu_work = (cpu - p.render_avg.surface_acquire_ms).max(0.0);
        let wait = (p.frame_ms_avg - cpu_work - gpu).max(0.0);
        let bound = match classify(cpu_work, gpu, wait) {
            FrameLimit::Cpu => "CPU-bound",
            FrameLimit::Gpu => "GPU-bound",
            FrameLimit::Wait => "waiting (vsync, pacer or driver)",
        };
        out.push((format!("CPU {cpu_work:.1}  GPU {gpu:.1}  wait {wait:.1} ms  {bound}"), TEXT));
        out.push((
            format!(
                "terrain {:.1}  cloud {:.1}  shadow {:.1}  sky {:.1}",
                p.render_avg.gpu_terrain_ms,
                p.render_avg.gpu_cloud_raymarch_ms,
                p.render_avg.gpu_shadow_ms,
                p.render_avg.gpu_sky_ms
            ),
            TEXT,
        ));
    } else {
        out.push((format!("CPU {cpu:.1} ms  GPU timing off"), TEXT));
    }
    out.push((
        format!(
            "sim {:.1}  stream {:.1}  horizon {:.1}  present wait {:.1}",
            p.cpu_avg.gameplay_ms,
            p.cpu_avg.streaming_ms,
            p.cpu_avg.horizon_ms,
            p.render_avg.surface_acquire_ms
        ),
        TEXT,
    ));
    let work = &p.cpu_latest.simulation_work;
    if work.cellular_ticks_sampled > 0 {
        out.push((format!(
            "Cellular frame  {} steps  {} chunk visits",
            work.cellular_ticks_sampled, work.cellular_chunk_visits,
        ), TEXT));
        out.push((format!(
            "Cellular updates  {} total  {} peak/step",
            work.cellular_updates, work.cellular_peak_tick_updates,
        ), TEXT));
    }
    if let Some(sample) = p.history.iter().rev().find(|sample| {
        sample.cpu.simulation_work.fixed_steps_deferred_by_budget > 0
    }) {
        let ms = sample.cpu.total_ms;
        let deferred = sample.cpu.simulation_work.fixed_steps_deferred_by_budget;
        let (label, color) = if ms > 16.7 { ("Hitch", BAD) } else { ("Frame", WARN) };
        out.push((format!("Last 8 ms fixed-step budget hit  {deferred} deferred"), color));
        out.push((format!("{label}  {ms:.1} ms CPU"), color));
    }
    if let Some((ms, stage, stage_ms)) = worst_frame(p) {
        let color = if ms > 16.7 { BAD } else { TEXT };
        out.push((format!("Slowest recent frame  {ms:.1} ms  most in {stage} {stage_ms:.1} ms"), color));
    }
    if let Some(text) = mean_stage_report(p) {
        out.push((text, TEXT));
    }
    if let Some(text) = hitch_tally(p) {
        out.push((text, WARN));
    }
    let peak_cell = p.history.iter().map(|s| s.cpu.simulation_work.cellular_peak_tick_updates).max().unwrap_or(0);
    let deferred: usize = p.history.iter().map(|s| s.cpu.simulation_work.fixed_steps_deferred_by_budget).sum();
    if peak_cell > 0 || deferred > 0 {
        out.push((format!("Sim in history  cellular peak {peak_cell} updates per tick  {deferred} steps deferred"), TEXT));
    }
    let c =&p.counters_latest;
    out.push((
        format!(
            "{} tris  {} draws",
            thousands(c.terrain_triangles),
            p.render_latest.terrain_draw_calls
        ),
        TEXT,
    ));
    let missing = c.visible_missing;
    out.push((
        format!("Chunks {} visible  {} missing", c.visible_chunks, missing),
        if missing > 0 { WARN } else { TEXT },
    ));
    let s = &p.chunk_latest;
    out.push((
        format!(
            "gen {}  mesh {}  queued {}  GPU {} MiB",
            s.generating,
            s.meshing,
            s.requested,
            s.gpu_resident_bytes >> 20
        ),
        TEXT,
    ));
    // Read-only readout for the "Megastructure far detail" switch; hidden
    // while the switch is off so the default overlay is unchanged.
    if crate::world::orbital::megastructures::far_detail() {
        out.push((format!("Megastructure vertices {}  far detail on",
            thousands(crate::world::orbital::megastructures::vertices_emitted())), TEXT));
    }
    out
}

/// Every timed CPU stage plus the left-over "unowned" (total minus the rest).
pub(crate) fn stages(c: &CpuFrameStats) -> [(&'static str, f32); 16] {
    let named = [
        ("sim", c.gameplay_ms), ("stream", c.streaming_ms), ("snapshot", c.snapshot_ms),
        ("horizon", c.horizon_ms), ("globe", c.globe_ms), ("culling", c.culling_ms),
        ("torch", c.torch_ms), ("weather", c.weather_ms), ("uniforms", c.uniform_ms),
        ("UI", c.ui_ms), ("render", c.render_ms), ("input", c.input_ms),
        ("pre-sim", c.pre_sim_ms), ("pre-render", c.pre_render_ms), ("outside-frame", c.outside_redraw_ms),
    ];
    let sum: f32 = named.iter().map(|s| s.1).sum();
    let mut out = [("unowned", (c.total_ms - sum).max(0.0)); 16];
    out[..15].copy_from_slice(&named);
    out
}

/// Mean ms per CPU budget over the recent frame history, top three stages.
fn mean_stage_report(p: &PerfSnapshot) -> Option<String> {
    let n = p.history.len();
    if n == 0 {
        return None;
    }
    let mut sums = [("", 0.0f32); 16];
    for s in p.history.iter() {
        let v = stages(&s.cpu);
        for (slot, x) in sums.iter_mut().zip(v) {
            slot.0 = x.0;
            slot.1 += x.1;
        }
    }
    sums.sort_by(|a, b| b.1.total_cmp(&a.1));
    if sums[0].1 <= 0.0 {
        return None;
    }
    let parts: Vec<String> = sums.iter().take(3).map(|(k, v)| format!("{k} {:.1}", v / n as f32)).collect();
    Some(format!("Mean ms over {n} frames  {}", parts.join("  ")))
}

/// Counts hitch frames (over 33.4 ms) in the history and names the budget
/// that dominated most of them.
fn hitch_tally(p: &PerfSnapshot) -> Option<String> {
    let names = stages(&CpuFrameStats::default()).map(|s| s.0);
    let mut wins = [0u32; 16];
    let mut hitches = 0u32;
    for s in p.history.iter().filter(|s| s.cpu.total_ms > 33.4) {
        let v = stages(&s.cpu).map(|s| s.1);
        let mut best = 0;
        for i in 1..16 {
            if v[i] > v[best] {
                best = i;
            }
        }
        wins[best] += 1;
        hitches += 1;
    }
    if hitches == 0 {
        return None;
    }
    let top = (0..16).max_by_key(|&i| wins[i])?;
    let worst = p.history.iter().map(|s| s.cpu.total_ms).fold(0.0f32, f32::max);
    Some(format!("Hitches {hitches} of {}  mostly {} ({})  worst {worst:.1} ms", p.history.len(), names[top], wins[top]))
}

/// Samples the frame history and names the CPU budget the worst frame spent most on.
fn worst_frame(p: &PerfSnapshot) -> Option<(f32, &'static str, f32)> {
    let worst = p.history.iter().max_by(|a, b| a.cpu.total_ms.total_cmp(&b.cpu.total_ms))?;
    let c = &worst.cpu;
    let (stage, ms) = stages(c).into_iter().max_by(|a, b| a.1.total_cmp(&b.1))?;
    (c.total_ms > 0.0).then_some((c.total_ms, stage, ms))
}

/// Paints one strip with its top edge at `at`, growing away from `align`.
fn line(painter: &egui::Painter, at: egui::Pos2, align: Align, text: &str, color: Color32) -> Rect {
    let galley = painter.layout_no_wrap(text.to_owned(), FontId::monospace(FONT), color);
    let size = galley.size() + vec2(6.0, 2.0);
    let min = if align == Align::Max { at - vec2(size.x, 0.0) } else { at };
    let rect = Rect::from_min_size(min, size);
    painter.rect_filled(rect, 0, STRIP);
    painter.galley(rect.min + vec2(3.0, 1.0), galley, color);
    rect
}

/// Per-frame bars of total frame time against 60 and 30 fps lines.
fn frame_graph(painter: &egui::Painter, rect: Rect, p: &PerfSnapshot) {
    painter.rect_filled(rect, 0, STRIP);
    let scale_ms = 50.0;
    let y_of = |ms: f32| rect.bottom() - (ms / scale_ms).min(1.0) * rect.height();
    let history = &p.history;
    let n = history.len().min(GRAPH[0] as usize);
    for (i, sample) in history[history.len() - n..].iter().enumerate() {
        let ms = sample.cpu.total_ms;
        let x = rect.right() - (n - i) as f32;
        let color = if ms > 33.4 { BAD } else if ms > 16.7 { WARN } else { Color32::from_rgb(96, 200, 120) };
        painter.line_segment([egui::pos2(x, rect.bottom()), egui::pos2(x, y_of(ms))], (1.0, color));
    }
    for ms in [16.7, 33.3] {
        let y = y_of(ms);
        painter.line_segment(
            [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
            (1.0, Color32::from_white_alpha(60)),
        );
    }
}

fn facing(yaw: f32) -> &'static str {
    // Yaw 0 looks north (-z) and grows toward east (+x).
    const NAMES: [&str; 8] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
    let octant = (yaw.to_degrees().rem_euclid(360.0) / 45.0).round() as usize % 8;
    NAMES[octant]
}

fn thousands(n: usize) -> String {
    if n >= 1_000_000 {
        format!("{:.2} M", n as f64 / 1e6)
    } else if n >= 1_000 {
        format!("{:.1} k", n as f64 / 1e3)
    } else {
        n.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readout_leaves_clicks_to_the_panels_beneath() {
        let ctx = egui::Context::default();
        let perf = PerfSnapshot::default();
        let at = egui::pos2(20.0, 10.0);
        let mut clicked = false;
        let frame = |events: Vec<egui::Event>, clicked: &mut bool, overlay: bool| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0))),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |root| {
                let ctx = root.ctx();
                egui::Area::new(egui::Id::new("beneath")).fixed_pos(egui::Pos2::ZERO).show(ctx, |ui| {
                    *clicked |= ui.add_sized([200.0, 60.0], egui::Button::new("Slot")).clicked();
                });
                let r = Readout {
                    fps: 60, perf: &perf, pos: Vec3::ZERO, yaw: 0.0, scale_label: "1 m", biome: "Plains", danger: 0,
                    elevation_m: 0.0, time_label: "Noon", environment_lag: 0, cave_culled: 0,
                    cursor: String::new(), pending_cells: 0, machine: Vec::new(),
                };
                if overlay { draw(ctx, &r); }
            });
            output.textures_delta.clear();
        };
        let press = |pressed| egui::Event::PointerButton {
            pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default(),
        };
        for overlay in [false, true] {
            // Areas skip their first frame, and hit tests read last frame's widgets.
            for _ in 0..3 {
                frame(vec![egui::Event::PointerMoved(at)], &mut clicked, overlay);
            }
            clicked = false;
            frame(vec![press(true)], &mut clicked, overlay);
            frame(vec![press(false)], &mut clicked, overlay);
            frame(vec![], &mut clicked, overlay);
            assert!(clicked, "overlay={overlay}");
        }
    }

    #[test]
    fn facing_matches_minimap_convention() {
        assert_eq!(facing(0.0), "N");
        assert_eq!(facing(std::f32::consts::FRAC_PI_2), "E");
        assert_eq!(facing(std::f32::consts::PI), "S");
        assert_eq!(facing(-std::f32::consts::FRAC_PI_2), "W");
    }

    #[test]
    fn headless_f3_attributes_budget_hitch_and_deferred_steps_retry() {
        use crate::perf::PerfSample;
        use crate::simulation::{SimulationClock, STEP_SECONDS};

        let mut clock = SimulationClock::default();
        let steps = clock.advance(STEP_SECONDS * 4.25, true);
        assert_eq!(steps, 4);
        assert_eq!(clock.defer_over_budget(steps, 0, true), 0);
        assert_eq!(clock.defer_over_budget(steps, 1, false), 0);
        let mut hitch = PerfSample::default();
        hitch.cpu.total_ms = 21.0;
        hitch.cpu.simulation_work.fixed_steps_deferred_by_budget = clock.defer_over_budget(steps, 1, true);
        let mut perf = PerfSnapshot { history: vec![PerfSample::default(), hitch, PerfSample::default()], ..Default::default() };
        let lines = right_lines(&perf);
        assert!(lines.contains(&("Last 8 ms fixed-step budget hit  3 deferred".into(), BAD)));
        assert!(lines.contains(&("Hitch  21.0 ms CPU".into(), BAD)));
        assert_eq!(clock.advance(0.0, true), 3);
        assert_eq!(clock.advance(0.0, true), 0);
        perf.history = vec![PerfSample::default()];
        assert!(!right_lines(&perf).iter().any(|(line, _)| line.contains("deferred") || line.starts_with("Hitch ")));
    }

    #[test]
    fn left_lines_report_negative_chunk_coordinates() {
        let perf = PerfSnapshot::default();
        let r = Readout {
            fps: 60,
            perf: &perf,
            pos: Vec3::new(-0.5, 70.2, -33.0),
            yaw: 0.0,
            scale_label: "",
            biome: "",
            danger: 0,
            elevation_m: 0.0,
            time_label: "",
            environment_lag: 0,
            cave_culled: 0,
            cursor: String::new(),
            pending_cells: 0,
            machine: Vec::new(),
        };
        let lines = left_lines(&r);
        assert!(lines.iter().any(|(t, _)| t == "Block -1 70 -33"));
        assert!(lines.iter().any(|(t, _)| t.starts_with("Chunk -1 2 -2  in 31 6 31")));
    }
}
