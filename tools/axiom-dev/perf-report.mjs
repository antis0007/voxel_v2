// Reads the game's always-on performance session log and says what the frame was waiting on.
//
//   node tools/axiom-dev/perf-report.mjs [path/to/perf-session.log] [--json]
//
// Without a path it reads %LOCALAPPDATA%/VoxelWorkshop/saves/perf-session.log (the game's save directory).
// The log is written by crates/app/src/perf/session_log.rs during normal play; copy that one file off a slow
// machine (a handheld, a laptop) and run this on it. No model, no GPU, no build.
//
// Sections: machine and settings, load timeline (beside Minecraft: Java Edition reference times), each phase's
// frame times, where the frame went, findings in plain words, and the worst hitches.
import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

// Reference load times for Minecraft: Java Edition. No controlled benchmark on handheld hardware was found
// (searched 2026-11-19); these are reports from the bug tracker and mod pages, so they are a yardstick, not a
// measurement. Since 1.20.5 the game prepares a radius-2 spawn area instead of radius 10, which is why current
// versions sit at the low end.
export const MINECRAFT = {
  note: "Minecraft: Java Edition, anecdotal reports (no controlled benchmark found)",
  // Opening a world to standing in it.
  worldToPlayable: { low: 3, high: 24, label: "3-4 s reopening a world; 24 s reported for a fresh spawn area on a desktop i7 (pre-1.20.5 spawn radius)" },
  sources: [
    "https://bugs-legacy.mojang.com/browse/MC-143298",
    "https://bugs-legacy.mojang.com/browse/MC-257225",
    "https://feedback.minecraft.net/hc/en-us/articles/23286907829261",
  ],
};

const num = v => (v === undefined || v === "" || Number.isNaN(Number(v)) ? v : Number(v));

/** `[tag] key=value key="quoted value" ...` to { tag, key: value }. */
export function parseLine(line) {
  const m = /^\[([\w-]+)\]\s*(.*)$/.exec(line.trim());
  if (!m) return null;
  const out = { tag: m[1] };
  const re = /([\w.-]+)=("([^"]*)"|\S*)/g;
  let f;
  while ((f = re.exec(m[2]))) out[f[1]] = f[3] !== undefined ? f[3] : f[2] === "true" ? true : f[2] === "false" ? false : num(f[2]);
  return out;
}

export function parseLog(text) {
  const log = { session: {}, hardware: {}, settings: {}, marks: [], perf: [], hitches: [], events: [], probes: [] };
  const companions = { "perf-cpu": "cpu", "perf-gpu": "gpu", "perf-stream": "stream", "perf-sim": "sim", "perf-stages": "stages", "perf-os": "os" };
  for (const raw of text.split(/\r?\n/)) {
    const row = parseLine(raw);
    if (!row) continue;
    const { tag, ...rest } = row;
    if (tag === "session" || tag === "hardware" || tag === "settings") Object.assign(log[tag], rest);
    else if (tag === "mark") log.marks.push(rest);
    else if (tag === "perf") log.perf.push({ ...rest });
    else if (tag in companions) {
      // Companion lines follow their [perf] line and carry the same t and phase.
      const owner = [...log.perf].reverse().find(p => p.t === rest.t && p.phase === rest.phase);
      if (owner) { const { t, phase, ...values } = rest; owner[companions[tag]] = values; }
    } else if (tag === "hitch") log.hitches.push(rest);
    else if (tag === "event") log.events.push(rest);
    else if (tag === "probe") log.probes.push(rest);
  }
  return log;
}

const sum = xs => xs.reduce((a, b) => a + b, 0);
/** Mean of `pick(row)` over rows, weighted by frames; undefined when nothing has the value. */
function weighted(rows, pick) {
  const have = rows.map(r => [pick(r), r.frames ?? 1]).filter(([v]) => typeof v === "number");
  const frames = sum(have.map(([, n]) => n));
  return frames ? sum(have.map(([v, n]) => v * n)) / frames : undefined;
}

/** One record per phase (menu, loading, playing): frame times and where the frame went. */
export function phases(log) {
  const out = [];
  for (const name of ["menu", "loading", "playing"]) {
    const rows = log.perf.filter(p => p.phase === name);
    if (!rows.length) continue;
    const seconds = sum(rows.map(r => r.seconds ?? 0)), frames = sum(rows.map(r => r.frames ?? 0));
    const keys = (part) => [...new Set(rows.flatMap(r => Object.keys(r[part] ?? {})))];
    const part = p => Object.fromEntries(keys(p).map(k => [k, weighted(rows, r => r[p]?.[k])]).filter(([, v]) => v !== undefined));
    out.push({
      phase: name, seconds, frames, fps: seconds ? frames / seconds : 0,
      frameMs: weighted(rows, r => r.frame_ms_mean), p50: weighted(rows, r => r.p50), p95: weighted(rows, r => r.p95),
      p99: Math.max(...rows.map(r => r.p99 ?? 0)), max: Math.max(...rows.map(r => r.max ?? 0)), hitches: sum(rows.map(r => r.hitches ?? 0)),
      cpu: part("cpu"), gpu: part("gpu"), os: part("os"), stream: part("stream"), stages: part("stages"),
      gpuTimed: rows.some(r => r.gpu && r.gpu.timestamps !== "unsupported"),
      probeRatio: undefined,
    });
  }
  // CPU speed probe: ratio against the unloaded reading at start, averaged over each phase's time span.
  for (const p of out) {
    const span = log.perf.filter(r => r.phase === p.phase).map(r => r.t);
    const lo = Math.min(...span) - 6, hi = Math.max(...span) + 1;
    const ratios = log.probes.filter(x => x.t >= lo && x.t <= hi && x.t > 0).map(x => x.ratio).filter(v => typeof v === "number");
    if (ratios.length) p.probeRatio = sum(ratios) / ratios.length;
  }
  return out;
}

const STAGE_NAMES = { ui: "interface", sim: "simulation and gameplay", snapshot: "world snapshot", stream: "terrain streaming", horizon: "horizon", globe: "globe",
  cull: "visibility culling", torch: "light gathering", weather: "weather", uniforms: "uniform upload", render_call: "render submission" };

/** Plain-language findings for one phase, most important first. */
export function diagnose(p, log) {
  const out = [];
  const add = (severity, title, evidence, action) => out.push({ severity, title, evidence, action });
  const f = (v, d = 1) => (typeof v === "number" ? v.toFixed(d) : "?");
  const frame = p.frameMs ?? 0, os = p.os, cpu = p.cpu, gpu = p.gpu;
  if (!frame) return out;
  const busy = os.main_thread_busy, gpuShare = gpu.share_of_frame, wait = cpu.gpu_wait ?? 0, outside = cpu.outside_work ?? 0;
  const target = 1000 / 60;

  // 1. What bounds the frame.
  if (frame <= target * 1.1) add("ok", "Frame time is at 60 fps or better", `mean ${f(frame)} ms`, "");
  else if (typeof gpuShare === "number" && gpuShare >= 0.75)
    add("high", "GPU-bound", `timed GPU passes are ${f(gpuShare * 100, 0)} % of the ${f(frame)} ms frame (terrain ${f(gpu.terrain)}, shadow ${f(gpu.shadow)}, clouds ${f(gpu.clouds)}, post ${f(gpu.postprocess)})`,
      "Lower render scale, turn clouds and shadows off, shorten view distance; see ENG-ARCH-L01..L05.");
  else if (typeof busy === "number" && busy >= 0.85) {
    const top = Object.entries(cpu).filter(([k]) => k in STAGE_NAMES).sort((a, b) => b[1] - a[1]).slice(0, 3);
    add("high", "Frame thread is CPU-bound", `the frame thread ran ${f(busy * 100, 0)} % of the time; largest stages: ${top.map(([k, v]) => `${STAGE_NAMES[k]} ${f(v)} ms`).join(", ")}`,
      "Cut the named stages; the [perf-stages] list below names the sub-stage.");
  } else if (wait >= frame * 0.4)
    add("high", "Frame thread waits on the GPU or the display", `${f(wait)} ms of the ${f(frame)} ms frame is spent in surface acquire and present${p.gpuTimed ? "" : "; GPU pass timing is not supported on this adapter, so this wait is the only GPU evidence"}`,
      "This is GPU time or vsync, not CPU work: lower render scale and GPU settings, check the vsync and frame-pacer settings.");
  else if (outside >= frame * 0.4)
    add("high", "Frame is lost outside the game's frame work", `${f(outside)} ms of the ${f(frame)} ms frame is between redraws (event pump, pacing, or the frame thread not getting a core); frame thread busy ${f((busy ?? 0) * 100, 0)} %`,
      "Check the frame pacer and vsync first; if the processors are saturated (below), the workers are starving the frame thread: ENG-ARCH-L13.");
  else if (typeof busy === "number")
    add("medium", "No single limit", `frame ${f(frame)} ms: work ${f(cpu.work)} ms, GPU wait ${f(wait)} ms, outside work ${f(outside)} ms, frame thread busy ${f(busy * 100, 0)} %`, "");

  // 2. Processor contention and throttling.
  const sys = os.system_cpu_percent, cores = os.process_cores, threads = log.hardware.logical_threads;
  if (typeof sys === "number" && sys >= 90)
    add("high", "Every processor is busy", `system CPU ${f(sys, 0)} %; the game uses ${f(cores)} of ${threads ?? "?"} logical threads`,
      "Background workers compete with the frame thread and, on a handheld, with the GPU for the power budget. Cap workers and lower their priority: ENG-ARCH-L13.");
  if (typeof p.probeRatio === "number" && p.probeRatio >= 1.5)
    add(sys >= 90 ? "medium" : "high", "Processor runs slower than at start", `a fixed workload takes ${f(p.probeRatio, 2)}x its start-up time`,
      sys >= 90 ? "Consistent with saturated cores (above)." : "Processors are not saturated, so this is clock throttling: power mode, thermal limit or battery saver.");
  if (os.on_battery > 0.5 || os.battery_saver > 0.5)
    add("medium", "Running on battery", `battery ${f(os.battery_percent, 0)} %${os.battery_saver > 0.5 ? ", battery saver on" : ""}`, "Compare with the charger connected and the performance power mode.");

  // 3. Memory.
  if (typeof os.ram_free_mib === "number" && os.ram_free_mib < 1024)
    add("high", "Memory is nearly full", `${f(os.ram_free_mib, 0)} MiB free; the game holds ${f(os.process_mib, 0)} MiB (commit ${f(os.commit_mib, 0)} MiB)`, "Paging makes every stage slow. Lower view distance and the memory budgets; see ENG-ARCH-L09.");
  if (typeof os.page_faults_per_s === "number" && os.page_faults_per_s >= 20000)
    add("medium", "High page-fault rate", `${f(os.page_faults_per_s, 0)} faults per second`, "With little free memory this is paging; with plenty it is allocation churn in streaming.");

  // 4. Hitches and streaming.
  if (p.seconds > 0 && p.hitches / p.seconds >= 0.2)
    add("high", "Frequent hitches", `${p.hitches} in ${f(p.seconds, 0)} s; worst frame ${f(p.max, 0)} ms`, "See the hitch table for the stage that owns them.");
  const s = p.stream;
  if (p.phase === "playing" && typeof s.missing === "number" && s.missing >= 1 && typeof s.visible === "number")
    add(s.missing / Math.max(1, s.visible) >= 0.1 ? "high" : "medium", "Terrain is behind the view", `${f(s.missing, 0)} of ${f(s.visible, 0)} visible chunks missing on average; generating ${f(s.generated_per_s)} and uploading ${f(s.uploaded_per_s)} chunks per second`,
      "Generation or upload rate is the limit: compare the two rates; a low upload rate at low fps is the per-frame cap (ENG-ARCH-L11).");
  if (typeof s.gpu_budget_mib === "number" && typeof log.hardware.ram_total_mib === "number" && log.settings.integrated_gpu === true && s.gpu_budget_mib > log.hardware.ram_total_mib / 4)
    add("medium", "Terrain memory budget is large for shared memory", `budget ${f(s.gpu_budget_mib, 0)} MiB on an integrated GPU with ${log.hardware.ram_total_mib} MiB of RAM`, "ENG-ARCH-L09.");
  const rank = { high: 0, medium: 1, ok: 2 };
  return out.sort((a, b) => rank[a.severity] - rank[b.severity]);
}

/** Load timeline: marks plus the spans that matter to a player. */
export function loadTimeline(log) {
  const at = name => log.marks.find(m => m.name === name)?.t;
  const span = (a, b) => (typeof at(a) === "number" && typeof at(b) === "number" ? at(b) - at(a) : undefined);
  const begin = at("world-create-begin") !== undefined ? "world-create-begin" : "world-first-frame";
  return {
    marks: log.marks,
    launchToRenderer: at("renderer-ready"),
    worldCreate: span("world-create-begin", "world-create-done"),
    worldToSpawnReady: span(begin, "world-spawn-ready"),
    worldToPlayable: span(begin, "world-playable"),
    playableToTerrainComplete: span("world-playable", "world-terrain-complete"),
    worldToHorizon: span(begin, "world-horizon-ready"),
    covers: log.events.filter(e => e.name === "planet-cover"),
  };
}

export function report(log) {
  const ps = phases(log);
  return { session: log.session, hardware: log.hardware, settings: log.settings, load: loadTimeline(log),
    phases: ps.map(p => ({ ...p, findings: diagnose(p, log) })),
    hitches: [...log.hitches].sort((a, b) => b.frame_ms - a.frame_ms).slice(0, 12), hitchCount: log.hitches.length };
}

function hitchOwner(h) {
  const stages = Object.entries(h).filter(([k]) => k in STAGE_NAMES || k === "outside_work_ms" || k === "acquire" || k === "present");
  const [k, v] = stages.sort((a, b) => b[1] - a[1])[0] ?? ["?", 0];
  const name = k === "outside_work_ms" ? "outside frame work" : k === "acquire" || k === "present" ? "GPU or display wait" : STAGE_NAMES[k] ?? k;
  return `${name} ${Number(v).toFixed(0)} ms`;
}

export function render(r) {
  const f = (v, d = 1) => (typeof v === "number" ? v.toFixed(d) : "n/a");
  const lines = [];
  const kv = o => Object.entries(o).map(([k, v]) => `${k}=${v}`).join("  ");
  lines.push("MACHINE", "  " + kv(r.hardware), "SETTINGS", "  " + kv(r.settings), "");
  const L = r.load, mc = MINECRAFT.worldToPlayable;
  lines.push("LOAD TIMELINE (seconds)");
  for (const m of L.marks) lines.push(`  ${String(m.t.toFixed(2)).padStart(8)}  ${m.name}  (+${m.since_previous_s.toFixed(2)})`);
  lines.push(`  launch to renderer ready      ${f(L.launchToRenderer, 2)}`,
    `  world creation (worldgen)     ${f(L.worldCreate, 2)}`,
    `  world start to spawn ready    ${f(L.worldToSpawnReady, 2)}`,
    `  world start to playable       ${f(L.worldToPlayable, 2)}`,
    `  playable to all terrain shown ${f(L.playableToTerrainComplete, 2)}`,
    `  world start to horizon ready  ${f(L.worldToHorizon, 2)}`);
  for (const c of L.covers) lines.push(`  planet cover ${c.stage}: ${f(c.build_ms / 1000, 1)} s build, ${c.triangles} triangles (at ${f(c.t, 1)} s)`);
  lines.push(`  Reference: ${MINECRAFT.note}: ${mc.low}-${mc.high} s from opening a world to playing (${mc.label}).`);
  if (typeof L.worldToPlayable === "number")
    lines.push(`  This run: ${f(L.worldToPlayable, 1)} s, ${L.worldToPlayable <= mc.low ? "faster than the reference range" : L.worldToPlayable <= mc.high ? "inside the reference range" : `${f(L.worldToPlayable / mc.high, 1)}x the slow end of the reference range`}.`
      + (typeof L.playableToTerrainComplete === "number" ? ` Terrain kept arriving for another ${f(L.playableToTerrainComplete, 1)} s.` : " Terrain was never complete in this session (or the session ended first)."));
  lines.push("");
  for (const p of r.phases) {
    lines.push(`PHASE ${p.phase.toUpperCase()}  ${f(p.seconds, 0)} s, ${p.frames} frames`,
      `  fps ${f(p.fps)}  frame ms: mean ${f(p.frameMs)}  p50 ${f(p.p50)}  p95 ${f(p.p95)}  worst p99 ${f(p.p99)}  max ${f(p.max, 0)}  hitches ${p.hitches}`);
    const c = p.cpu;
    lines.push(`  frame split: work ${f(c.work)}  (of which GPU/display wait ${f(c.gpu_wait)})  outside work ${f(c.outside_work)}`);
    const stages = Object.entries(c).filter(([k]) => k in STAGE_NAMES).sort((a, b) => b[1] - a[1]).filter(([, v]) => v >= 0.05);
    lines.push("  cpu stages ms: " + stages.map(([k, v]) => `${k} ${f(v, 2)}`).join("  "));
    const sub = Object.entries(p.stages).sort((a, b) => b[1] - a[1]).slice(0, 10);
    if (sub.length) lines.push("  sub-stages ms: " + sub.map(([k, v]) => `${k} ${f(v, 2)}`).join("  "));
    lines.push(p.gpuTimed ? `  gpu ms: passes ${f(p.gpu.passes)}  terrain ${f(p.gpu.terrain)}  shadow ${f(p.gpu.shadow)}  clouds ${f(p.gpu.clouds)}  sky ${f(p.gpu.sky)}  post ${f(p.gpu.postprocess)}  (${f((p.gpu.share_of_frame ?? 0) * 100, 0)} % of frame)`
      : "  gpu ms: pass timing not supported on this adapter");
    const o = p.os;
    lines.push(`  os: frame thread busy ${f((o.main_thread_busy ?? NaN) * 100, 0)} %  game uses ${f(o.process_cores)} cores  system cpu ${f(o.system_cpu_percent, 0)} %  cpu speed ${f(p.probeRatio, 2)}x start time  game ${f(o.process_mib, 0)} MiB  free RAM ${f(o.ram_free_mib, 0)} MiB  page faults/s ${f(o.page_faults_per_s, 0)}`);
    const s = p.stream;
    if (Object.keys(s).length) lines.push(`  stream: generated ${f(s.generated_per_s)}/s  uploaded ${f(s.uploaded_per_s)}/s  missing ${f(s.missing, 0)} of ${f(s.visible, 0)}  pending ${f(s.pending, 0)}  triangles ${f(s.triangles, 0)}  gpu ${f(s.gpu_mib, 0)}/${f(s.gpu_budget_mib, 0)} MiB`);
    lines.push("  FINDINGS");
    for (const d of p.findings) lines.push(`   [${d.severity}] ${d.title}: ${d.evidence}.${d.action ? " -> " + d.action : ""}`);
    lines.push("");
  }
  lines.push(`WORST HITCHES (${r.hitchCount} logged)`);
  for (const h of r.hitches) lines.push(`  t=${f(h.t, 1)} ${h.phase} ${f(h.frame_ms, 0)} ms: ${hitchOwner(h)}  (work ${f(h.work_ms, 0)}, generating ${h.generating}, meshing ${h.meshing})`);
  return lines.join("\n");
}

function defaultPath() {
  for (const key of ["LOCALAPPDATA", "APPDATA", "USERPROFILE", "HOME"]) {
    const base = process.env[key];
    if (base) { const file = path.join(base, "VoxelWorkshop", "saves", "perf-session.log"); if (existsSync(file)) return file; }
  }
  return path.join("saves", "perf-session.log");
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const args = process.argv.slice(2), file = args.find(a => !a.startsWith("--")) ?? defaultPath();
  if (!existsSync(file)) { console.error(`No log at ${file}. Run the game once, or pass the path to perf-session.log.`); process.exit(2); }
  const r = report(parseLog(readFileSync(file, "utf8")));
  console.log(args.includes("--json") ? JSON.stringify(r, null, 1) : `${file}\n\n${render(r)}`);
}
