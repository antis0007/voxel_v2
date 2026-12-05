import { execFileSync, spawnSync } from "node:child_process";
import { copyFileSync, readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { publicationPair } from "./published-baseline.mjs";
import { replaceValidationReceipt } from "./published-validation.mjs";
import { digest } from "./parity-snapshot.mjs";
import { loadWorkflows } from "./workflow-store.mjs";
import { ensureDirectory, root, state } from "./workspace.mjs";

const workloads = {
  "A15-01": {
    source: "crates/voxel/src/chunk/light.rs",
    fixture: "light-planes.rs",
    dependencies: { engine_core: "" },
    cases: ["block", "sky", "both"],
    residentBytes: true,
    detail: "One cell per resident brick, then clear, with independent block, sky and paired channels. Measures light-plane allocation only.",
  },
  "QOL-20": {
    source: "crates/app/src/render/posed_assets.rs",
    shader: "crates/app/src/shaders/posed_assets.wgsl",
    fixture: "posed-assets.rs",
    dependencies: { wgpu: "30.0.1", glam: "0.34.2", pollster: "1.0.1", bytemuck: "" },
    cases: ["pose"],
    detail: "128 placements and eight dispatches per sample. Includes command encoding, submission and GPU completion. Requires byte-identical vertex readback.",
  },
  L026: {
    source: "crates/app/src/world/factory/process_table.rs",
    fixture: "factory-processes.rs",
    dependencies: { engine_content: "", serde: "1.0.229", ron: "0.12." },
    cases: ["valid_process_table"],
    prepare: prepareProcessTable,
    detail: "Parses and validates the same shipped factory process table 512 times per sample. Requires identical accepted rows and checks the new duplicate guard.",
  },
  "A15-03": {
    source: "crates/chip/src/firmware.rs",
    fixture: "firmware.rs",
    dependencies: { serde: "1.0.229" },
    cases: ["fill", "heat"],
    detail: "Machine firmware evaluates the same sensor and latch trace. Requires identical results for both latch states before timing.",
  },
  "A15-04": {
    source: "crates/app/src/world/factory/quarry.rs",
    fixture: "quarry-path.rs",
    dependencies: { glam: "0.34.2" },
    cases: ["excavation_path"],
    prepare: () => ({ source: bytes => "use glam::IVec3;\nuse super::{Kind, Node};\n" +
      extract(bytes.toString("utf8"), /\/\/\/ Footprint width[\s\S]*?(?=\r?\n\/\/\/ Whole metres)/, "quarry path resolver") }),
    detail: "Compares the prior excavation guard and cell resolver to next_cell. Requires identical cells over saved cursor, direction, mode and scale fixtures.",
  },
  "QOL-19": {
    source: "crates/app/src/crash_log.rs",
    fixture: "action-history.rs",
    dependencies: {},
    cases: ["action_history"],
    env: () => ({ CARGO_PKG_VERSION: /\[workspace\.package\][\s\S]*?\bversion\s*=\s*"([^"]+)"/
      .exec(readFileSync(path.join(root, "Cargo.toml"), "utf8"))?.[1] }),
    detail: "Measures the added action-label recording on a fixed action trace. The before build has no recorder. Export latency is a separate new operation.",
  },
  "QOL-18": {
    source: "crates/app/src/egui_ui/debug_overlay.rs",
    fixture: "f3-readout.rs",
    dependencies: {},
    cases: ["clean_history", "hitch_history"],
    prepare: prepareReadout,
    detail: "Formats the F3 readout with matched 120-frame histories. Measures baseline and hitch readout formatting, excluding renderer and scheduling costs.",
  },
  "A01-07": {
    source: "crates/app/src/egui_ui/description_copy.rs",
    fixture: "material-hover.rs",
    dependencies: { egui: "0.37.0", engine_tools: "" },
    cases: ["compact", "expanded"],
    prepare: prepareMaterialHover,
    detail: "Renders the same assembled pickaxe in headless egui, with warm font caches and matched compact or Shift-expanded inputs.",
  },
  "A01-08": {
    source: "crates/app/src/main.rs",
    fixture: "pickup-journal.rs",
    dependencies: { egui: "0.37.0" },
    cases: ["empty", "full"],
    prepare: () => ({ source: bytes => "pub(super) fn sync(egui_ui: &super::Ui, w: &super::World) {\n" +
      extract(bytes.toString("utf8"), /egui_ui\.ctx\.data_mut\(\|d\|(?: \{| d\.)[\s\S]{0,250}?"threshold_research"[\s\S]{0,250}?\);(?:\r?\n\s*d\.insert_temp\(egui::Id::new\("pickup_receipts"\)[^\n]+\n\s*\}\);)?/, "pickup journal handoff") +
      "\n}\n" }),
    detail: "Measures the existing HUD handoff with an empty and full pickup journal. The candidate must preserve the prior lore and copy receipts exactly.",
  },
  L016: {
    source: "crates/app/src/world/adventure/night.rs",
    fixture: "night-spawn.rs",
    dependencies: { engine_content: "", glam: "0.34.2" },
    cases: ["accepted", "transparent", "near_guest"],
    prepare: () => ({ source: nightPredicates }),
    detail: "Times the authored footing and player-distance predicates on the same unlit sites. Asserts intended rejections for transparent solid footing and a nearby living guest.",
  },
  L147: {
    source: "crates/app/src/simulation/thermal.rs",
    fixture: "thermal-contact.rs",
    dependencies: { engine_content: "", engine_core: "", glam: "0.34.2" },
    cases: ["dry", "contact"],
    prepare: () => ({ source: contactLookup }),
    detail: "Times dry and wet lava-neighbour lookup and the new authored-reaction selection. Does not time sparse cell admission, writes or steam propagation.",
  },
};
const data = path.join(state, "published-validation", "benchmarks");
const percent = (values, q) => [...values].sort((a, b) => a - b)[Math.ceil(values.length * q) - 1];

function extract(text, pattern, label) {
  const match = pattern.exec(text);
  if (!match) throw new Error("Benchmark context changed: " + label);
  return match[0];
}

function nightPredicates(bytes, side) {
  const text = bytes.toString("utf8");
  const footing = extract(text, side === "before" ?
    /if read\(cell\.y\) != BlockId::Air \|\| \(floor > world_floor && !read\(floor\)\.is_solid\(\)\) \{[\s\S]*?\n        \}/ :
    /if read\(cell\.y\) != BlockId::Air \{[\s\S]*?if !support\.is_solid\(\) \|\| !support\.is_opaque\(\) \{[\s\S]*?\n        \}/,
  "spawn footing predicate");
  const distance = side === "before" ? "" :
    "fn flat(v: Vec3) -> glam::Vec2 { v.xz() }\nuse glam::{Vec3, Vec3Swizzles};\n" +
    "fn lit(_: &super::World, _: Vec3) -> bool { false }\n" +
    "pub(super) fn distance(world: &super::World, s: f32, feet: Vec3, candidate: Vec3) -> bool {\n" +
    extract(text, /let spawn_clear = \|candidate\| \{[\s\S]*?\n        \};/, "spawn distance predicate") +
    "\nspawn_clear(candidate)\n}";
  return "use engine_content::BlockId;\n" +
    "pub(super) fn footing(body: BlockId, support: BlockId) -> bool {\n" +
    "let cell = glam::IVec3::Y; let floor = 0; let world_floor = -1;\n" +
    "let read = |height| if height == floor { support } else { body };\n" +
    "for _ in 0..1 {\n" + footing + "\nreturn true;\n}\nfalse\n}\n" + distance;
}

function contactLookup(bytes, side) {
  const text = bytes.toString("utf8");
  const lookup = extract(text, /let water_neighbor = positions\[1\.\.\][\s\S]*?\.map\(\|\(q, _\)\| q\);/, "water neighbour lookup");
  const selection = side === "before" ? "water_neighbor" : extract(text,
    /let quench = engine_content::SIM_RULES\.reactions\(\)\.pair[\s\S]*?&& reaction\.b_into\.0 == B::Steam\.sim_byte\(\)/,
    "authored reaction selection") + " { Some(wq) } else { None }";
  return "use engine_content::BlockId as B;\nuse glam::IVec3;\n" +
    "pub(super) fn contact(positions: &[IVec3; 7], neighbours: &[(B, f32); 6], b: B) -> Option<IVec3> {\n" +
    lookup + "\n" + selection + "\n}\n";
}

function prepareReadout(folder, pair) {
  const render = readFileSync(path.join(root, "crates/app/src/render.rs"), "utf8");
  const names = ["RenderDistanceSettings", "ChunkStreamerStats", "RenderFrameStats", "WeatherUploadStats"];
  const shared = names.map(name => extract(render, new RegExp("#\\[derive[^\\r\\n]*\\]\\r?\\npub struct " +
    name + " \\{[\\s\\S]*?\\n\\}"), name)).join("\n");
  writeFileSync(path.join(folder, "render-stats.rs"), shared);
  const stateFile = "crates/app/src/perf.rs";
  return { context: { renderStats: digest(shared) }, source: (bytes, side) => {
    const state = pair[side].get(stateFile).toString("utf8");
    const types = extract(state, /#\[derive\(Clone, Copy, Debug, Default\)\]\r?\npub struct CpuFrameStats[\s\S]*?\nimpl Default for PerfSnapshot[\s\S]*?\n\}/, "profiler record types");
    const source = bytes.toString("utf8");
    const readout = extract(source, /fn right_lines\([\s\S]*?\n\}/, "F3 readout");
    const thousands = extract(source, /fn thousands\([\s\S]*?\n\}/, "count formatting");
    return "use super::{" + names.join(", ") + "};\ntype Color32 = u32;\n" +
      "const TEXT: Color32 = 0;\nconst WARN: Color32 = 1;\nconst BAD: Color32 = 2;\n" +
      types + "\n" + thousands + "\npub(super) " + readout;
  } };
}

function prepareMaterialHover(folder) {
  const workshop = readFileSync(path.join(root, "crates/app/src/world/tool_workshop.rs"), "utf8");
  const attack = extract(workshop, /pub fn attack_damage\([\s\S]*?\n\}/, "tool attack calculation");
  writeFileSync(path.join(folder, "attack-damage.rs"), attack);
  return { context: { attackDamage: digest(attack) }, source: bytes => "use super::presentation;\nuse egui::RichText;\n" +
    extract(bytes.toString("utf8"), /pub\(super\) fn item\([\s\S]*?(?=\r?\n    let stats = item.stats_line)/, "assembled tool hover") +
    "\nunreachable!(\"benchmark requires an assembled tool\");\n}\n" };
}

function prepareProcessTable(folder) {
  const factory = name => readFileSync(path.join(root, "crates/app/src/world/factory", name), "utf8");
  const catalog = extract(factory("catalog.rs"), /macro_rules! machine_kinds[\s\S]*?\nmachine_kinds! \{[\s\S]*?\n\}/, "machine kind definitions");
  const blocks = factory("blocks.rs");
  const material = extract(blocks, /#\[derive[^\r\n]*\]\r?\n#\[repr\(u8\)\]\r?\npub enum Material \{[\s\S]*?\n\}/, "material enum");
  const all = extract(blocks, /pub const ALL: &'static \[Self\] = &\[[\s\S]*?\n    \];/, "material list");
  const process = extract(factory("recipes.rs"), /#\[derive[^\r\n]*\]\r?\npub struct Process \{[\s\S]*?\n\}/, "process struct");
  const shared = catalog + "\nmod blocks { " + material + "\nimpl Material {" + all + "} }\nmod recipes { use super::blocks::Material; " + process + " }\n";
  const tables = readFileSync(path.join(root, "assets/processes.ron"));
  writeFileSync(path.join(folder, "factory-types.rs"), shared);
  writeFileSync(path.join(folder, "processes.ron"), tables);
  return { context: { types: digest(shared), input: digest(tables) }, source: bytes => {
    const text = bytes.toString("utf8");
    const end = text.indexOf("\nstatic TABLE:");
    if (end < 0) throw new Error("Archived process parser has no table boundary.");
    return text.slice(0, end);
  } };
}

function compare(id, workload, pair, receipt) {
  const folder = ensureDirectory(path.join(data, receipt.runId, id));
  const fixture = path.join(root, "tools", "axiom-dev", "benchmarks", workload.fixture);
  const deps = path.join(root, "target", "release-fast", "deps");
  const artifacts = readdirSync(deps);
  const libraries = Object.entries(workload.dependencies).map(([name, version]) => {
    const matching = artifacts.filter(file => new RegExp("^lib" + name + "-[\\da-f]+\\.rlib$").test(file))
      .map(file => path.join(deps, file)).sort((a, b) => statSync(b).mtimeMs - statSync(a).mtimeMs);
    const lib = matching.find(file => {
      if (!version) return true;
      const depfile = path.join(deps, path.basename(file).slice(3, -5) + ".d");
      try { return readFileSync(depfile, "utf8").includes(name + "-" + version); }
      catch (error) { if (error.code !== "ENOENT") throw error; return false; }
    });
    if (!lib) throw new Error("Missing release-fast library " + name + " " + version);
    return [name, lib];
  });
  const prepared = workload.prepare?.(folder, pair);
  for (const side of ["before", "after"]) {
    const source = pair[side].get(workload.source);
    writeFileSync(path.join(folder, side + ".rs"), prepared ? prepared.source(source, side) : source);
    if (workload.shader) writeFileSync(path.join(folder, side + ".wgsl"), pair[side].get(workload.shader));
  }
  copyFileSync(fixture, path.join(folder, "fixture.rs"));
  const bin = path.join(folder, process.platform === "win32" ? "bench.exe" : "bench");
  const env = workload.env?.();
  const options = { cwd: folder, encoding: "utf8", windowsHide: true, timeout: 120_000, env: { ...process.env, ...env } };
  const flags = ["--edition=2024", "-C", "opt-level=3", ...libraries.flatMap(([name, file]) => ["--extern", name + "=" + file]),
    "-L", "dependency=" + deps, "-A", "dead_code", "-A", "unused", "-A", "deprecated", "fixture.rs", "-o", bin];
  execFileSync("rustc", flags, options);
  const result = spawnSync(bin, [], options);
  if (result.error || result.status) throw new Error(result.stderr?.trim() || result.error?.message || "Benchmark failed.");
  const raw = result.stdout;
  writeFileSync(path.join(folder, "samples.txt"), raw);
  const groups = new Map();
  for (const line of raw.trim().split(/\r?\n/)) {
    const [name, ...numbers] = line.split(" ");
    if (numbers.length !== (workload.residentBytes ? 4 : 2) || numbers.some(n => !/^\d+$/.test(n))) throw new Error("Invalid benchmark sample");
    if (!groups.has(name)) groups.set(name, []);
    groups.get(name).push(numbers.map(Number));
  }
  if (groups.size !== workload.cases.length || workload.cases.some(name => groups.get(name)?.length !== 16)) {
    throw new Error("Missing paired benchmark samples");
  }
  const cases = Object.fromEntries([...groups].map(([name, samples]) => [name, {
    samples: samples.length, pairedP50DeltaNs: percent(samples.map(row => row[1] - row[0]), 0.50),
    before: { p50Ns: percent(samples.map(row => row[0]), 0.50), p95Ns: percent(samples.map(row => row[0]), 0.95), residentBytes: samples[0][2] },
    after: { p50Ns: percent(samples.map(row => row[1]), 0.50), p95Ns: percent(samples.map(row => row[1]), 0.95), residentBytes: samples[0][3] },
  }]));
  return { status: "Measured", cases, fixture: digest(readFileSync(fixture)), context: prepared?.context, env, runtime: result.stderr.trim() || undefined,
    dependencies: Object.fromEntries(libraries.map(([name, file]) => [name, digest(readFileSync(file))])),
    executable: digest(readFileSync(bin)) };
}

const only = process.argv[2];
if (only && !Object.hasOwn(workloads, only)) throw new Error("Unknown benchmark workload: " + only);
const receipt = {
  runId: new Date().toISOString().replace(/[:.]/g, "-"),
  host: { platform: os.platform(), arch: os.arch(), cpu: os.cpus()[0]?.model },
  rustc: execFileSync("rustc", ["--version"], { encoding: "utf8", windowsHide: true }).trim(),
  rows: [],
};
for (const mission of loadWorkflows().filter(row => row.phase === "Complete" && row.followUpOf)) {
  const id = mission.objective.split(" · ")[0];
  if (only && id !== only) continue;
  const workload = workloads[id];
  const row = { id, mission: mission.id, bundles: mission.steps.map(step => step.bundleId).filter(Boolean),
    status: "Blocked", detail: workload?.detail ?? "Exact publication files can be recovered. A matched executable workload is still missing." };
  receipt.rows.push(row);
  try {
    const pair = publicationPair(mission);
    row.sources = Object.fromEntries([...pair.before].map(([file, before]) =>
      [file, { before: digest(before), after: digest(pair.after.get(file)) }]));
    if (workload) Object.assign(row, compare(id, workload, pair, receipt));
  } catch (error) {
    row.error = String(error.stderr || error.message).trim().slice(-3500);
  }
}
const serialized = JSON.stringify(receipt, null, 2);
writeFileSync(path.join(ensureDirectory(data), receipt.runId + ".json"), serialized);
if (!only) replaceValidationReceipt(path.join(data, "latest.json"), serialized);
console.log(JSON.stringify(receipt.rows.map(({ id, status, cases, error }) => ({ id, status, cases, error })), null, 2));
if (receipt.rows.some(row => row.status === "Blocked")) process.exitCode = 1;
