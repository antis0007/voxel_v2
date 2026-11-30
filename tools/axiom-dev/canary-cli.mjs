#!/usr/bin/env node
// Fault canaries: how good are the checks the swarm is scored against?
//
// The replay check (swarm-verify.mjs) says "nothing moved" after a landing. That is only worth something if a
// real fault WOULD move something. This tool measures it: it plants one small fault at a time in the engine
// (a boundary `>=` turned into `>`, a `+ 1` into `+ 2`, a `.min(` into `.max(`), rebuilds, runs the engine's
// own --headless-verify scenarios and records whether any world hash moved or any scenario failed. A fault no
// scenario notices is a hole in the oracle, and a file where every planted fault survives becomes one
// ENG-ARCH-CAN* row asking for a scenario that would have caught it.
//
// Nothing is planted in the working tree. Other sessions and the swarm's agents edit and build it all day, so
// the tool keeps a private copy of the buildable files under target/canary/tree (tracked and untracked, as the
// tree is now), builds it into target/canary/build and mutates only the copy. A separate target dir matters:
// cargo names path crates relative to the workspace root, so two trees sharing one target dir take each
// other's rlibs for fresh.
//
//   node tools/axiom-dev/canary-cli.mjs plan   [--count 8] [--per-file 2] [--seed N] [--files a.rs,dir/]
//   node tools/axiom-dev/canary-cli.mjs run    [same flags] [--no-rows] [--min-free-gb 20]
//   node tools/axiom-dev/canary-cli.mjs status
//
// `plan` lists the faults it would plant and builds nothing. `run` syncs the copy, builds it clean, takes the
// baseline replay, then plants each fault in turn. No model, no tests, no network. Cost is machine time: one
// debug build of the copy (cold the first time, incremental after) plus a rebuild and a replay per fault.
// The seed defaults to the ISO week, so each weekly run plants different faults in different files.
// State: target/axiom-dev/swarm/canary.json (last run), canary-history.jsonl (one line per run).
import { spawn, spawnSync } from "node:child_process";
import { appendFileSync, copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, statfsSync, utimesSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { settleOnce } from "./swarm-check.mjs";
import { appendAutoRows, clean, hash8, testStart } from "./swarm-guard.mjs";
import { driftOf, runVerify } from "./swarm-verify.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const home = path.join(root, "target", "canary"), tree = path.join(home, "tree"), buildDir = path.join(home, "build");
const stateDir = path.join(root, "target", "axiom-dev", "swarm");
// --state <file>: a targeted recheck (the swarm re-scoring one ENG-ARCH-CAN* fix) writes its own record and no
// history line, so it neither resets the weekly broad run nor counts as one.
const stateArg = process.argv.indexOf("--state");
const stateFile = stateArg > 0 ? path.resolve(process.argv[stateArg + 1]) : path.join(stateDir, "canary.json");
const historyFile = stateArg > 0 ? null : path.join(stateDir, "canary-history.jsonl");
// What a build of the engine reads: the workspace, its content tables, the vendored native binding and the cargo set-up.
const INCLUDE = ["crates", "assets", "vendor", "Cargo.toml", "Cargo.lock", ".cargo/config.toml", "rust-toolchain.toml"];
// Where a fault should be noticed by a replay: the fixed step and chunk meshing. The factory directory is left
// to --files: the 2026-11-26 audit lists unwired modules there (train, micro_parts, turtle), and a fault planted
// in code nothing calls always survives, which says the code is dead, not that a scenario is missing.
const DEFAULT_FILES = ["crates/app/src/simulation/", "crates/app/src/mesh/"];
const EXE = "minecraft_style_voxel_prototype.exe";
const BUILD = ["build", "--offline", "-p", "minecraft_style_voxel_prototype", "--bin", "minecraft_style_voxel_prototype"];

const argv = process.argv.slice(2), command = argv[0] ?? "status";
const opt = (name, fallback) => { const i = argv.indexOf("--" + name); return i < 0 ? fallback : argv[i + 1]; };
const flag = name => argv.includes("--" + name);
const say = text => console.log(`[canary ${new Date().toISOString().slice(11, 19)}] ${text}`);
const readJson = (file, fallback) => { try { return JSON.parse(readFileSync(file, "utf8")); } catch { return fallback; } };
const isoWeek = () => { const d = new Date(), y = new Date(Date.UTC(d.getUTCFullYear(), 0, 1)); return `${d.getUTCFullYear()}w${Math.ceil(((d - y) / 86_400_000 + y.getUTCDay() + 1) / 7)}`; };

// ---- the faults ----------------------------------------------------------------------------------------------
// Each operator is one edit a tired author makes: an off-by-one bound, a wrong step, a clamp the wrong way.
// All of them keep the code compiling, and none can be told from correct code by reading one line.
const OPS = [
  { id: "ge", re: /(?<![<>=!-])>=(?!=)/, to: ">" },
  { id: "le", re: /(?<![<>=!])<=(?!=)/, to: "<" },
  { id: "plus1", re: / \+ 1\b(?![.\w])/, to: " + 2" },
  { id: "minus1", re: / - 1\b(?![.\w])/, to: " - 2" },
  { id: "min", re: /\.min\(/, to: ".max(" },
  { id: "max", re: /\.max\(/, to: ".min(" },
];
// Lines a fault would not teach anything on: comments, attributes, declarations, checks, text.
const SKIP = /^\s*(\/\/|#\[|#!\[|use |pub use |const |pub const |static |type |assert|debug_assert|log::|println|eprintln|tracing::)|"/;
const shippingRust = rel => /\.rs$/.test(rel) && !/(^|\/)(tests|benches|examples)\/|_tests?\.rs$|(^|\/)(tests|build)\.rs$|_review\.rs$/.test(rel);

/** Every place in one file where an operator applies: [{ file, line, op, before, after }]. */
function sites(rel, text) {
  const out = [], cut = testStart(text);
  let offset = 0;
  for (const [i, line] of text.split("\n").entries()) {
    const at = offset; offset += line.length + 1;
    if (at >= cut) break;
    if (SKIP.test(line)) continue;
    for (const op of OPS) {
      const m = line.match(op.re);
      if (!m) continue;
      const after = line.slice(0, m.index) + op.to + line.slice(m.index + m[0].length);
      out.push({ file: rel, line: i + 1, op: op.id, before: line.replace(/\r$/, ""), after: after.replace(/\r$/, "") });
    }
  }
  return out;
}

function listFiles(base, patterns) {
  const out = spawnSync("git", ["ls-files", "-co", "--exclude-standard", "-z", "--", ...patterns], { cwd: base, encoding: "utf8", maxBuffer: 64 << 20, windowsHide: true });
  if (out.status !== 0) throw new Error("git ls-files failed: " + String(out.stderr).slice(0, 200));
  return out.stdout.split("\0").filter(Boolean);
}

/** The faults of one run: `perFile` per file over count / perFile files, chosen by the seed alone. */
function plan({ files, count, perFile, seed }) {
  const order = text => parseInt(hash8(seed + "#" + text), 16);
  const pool = listFiles(root, files).filter(shippingRust).filter(rel => existsSync(path.join(root, rel)));
  const picked = [];
  for (const rel of pool.sort((a, b) => order(a) - order(b))) {
    if (picked.length >= count) break;
    const here = sites(rel, readFileSync(path.join(root, rel), "utf8"));
    // One fault per line, and a file with a single site says little about the file: skip it.
    const lines = [...new Map(here.sort((a, b) => order(`${a.line}${a.op}`) - order(`${b.line}${b.op}`)).map(s => [s.line, s])).values()];
    if (lines.length < perFile) continue;
    picked.push(...lines.slice(0, Math.min(perFile, count - picked.length)));
  }
  return picked.map(s => ({ id: hash8(`${s.file}:${s.line}:${s.op}`), ...s }));
}

// ---- the private copy ----------------------------------------------------------------------------------------
/** Makes target/canary/tree equal to the working tree for INCLUDE. Unchanged files keep their time, so cargo keeps its work. */
function syncTree() {
  const want = new Set();
  let copied = 0, removed = 0;
  for (const rel of listFiles(root, INCLUDE)) {
    let src; try { src = statSync(path.join(root, rel)); } catch { continue; } // deleted in the tree, still in the index
    if (!src.isFile()) continue;
    want.add(rel.replaceAll("\\", "/"));
    const to = path.join(tree, rel);
    let dst = null; try { dst = statSync(to); } catch { /* new */ }
    if (dst && dst.size === src.size && Math.abs(dst.mtimeMs - src.mtimeMs) < 2) continue;
    mkdirSync(path.dirname(to), { recursive: true });
    copyFileSync(path.join(root, rel), to);
    utimesSync(to, src.atime, src.mtime);
    copied++;
  }
  const walk = dir => {
    let entries = []; try { entries = readdirSync(dir, { withFileTypes: true }); } catch { return; }
    for (const e of entries) {
      const full = path.join(dir, e.name);
      if (e.isDirectory()) walk(full);
      else if (!want.has(path.relative(tree, full).replaceAll("\\", "/"))) { rmSync(full, { force: true }); removed++; }
    }
  };
  walk(tree);
  return { files: want.size, copied, removed };
}

function build() {
  return new Promise(resolve => {
    const start = Date.now();
    const env = { ...process.env, CARGO_TARGET_DIR: buildDir };
    const child = spawn("cargo", BUILD, { cwd: tree, env, windowsHide: true, stdio: ["ignore", "ignore", "pipe"] });
    let err = "";
    child.stderr.setEncoding("utf8").on("data", c => { err = (err + c).slice(-20_000); });
    settleOnce(child, code => resolve({ ok: code === 0, ms: Date.now() - start,
      note: err.split(/\r?\n/).filter(l => /^error/.test(l)).slice(0, 3).join(" | ").slice(0, 300) }), 90 * 60_000);
  });
}
const exe = () => path.join(buildDir, "debug", EXE);
const replay = timeoutMs => runVerify({ exe: exe(), cwd: path.join(home, "replay"), env: process.env, timeoutMs });

// ---- rows ----------------------------------------------------------------------------------------------------
/** One row per file in which at least two planted faults built and every one of them went unnoticed. */
function rowsFor(results, seed) {
  const byFile = new Map();
  for (const r of results) if (r.built) byFile.set(r.file, [...(byFile.get(r.file) ?? []), r]);
  const rows = [];
  for (const [file, list] of byFile) {
    if (list.length < 2 || list.some(r => r.caught)) continue;
    const id = "ENG-ARCH-CAN" + hash8(`${file}#${seed}`), name = file.split("/").pop();
    const faults = list.map(r => `line ${r.line}: ${clean(r.before).slice(0, 90)} became ${clean(r.after).slice(0, 90)}`).join(" ; ");
    const notes = clean(`The fault canary planted ${list.length} small faults in ${file}, one at a time, in a private copy of the tree, and the engine's replay scenarios (--headless-verify over assets/scenarios) gave the same world hashes and passed every time. So nothing checks what this code does. Planted: ${faults}.`).slice(0, 900)
      + ` Task: add ONE scenario under assets/scenarios (or extend an existing one) that exercises this code so that at least one of those faults would change its world hash or fail an expectation. Read crates/app/src/headless.rs for the scenario format and steps; copy the shape of a scenario that already runs. Keep it under 30 seconds of engine time. Change no engine behaviour and do not apply the faults. If this code has no live caller at all, write no scenario: report already-implemented with the summary starting "dead code:" and the evidence. Files: \`${file}\`, \`crates/app/src/headless.rs\``;
    rows.push({ id, line: `| ${id}: Replay blind spot: ${clean(name).slice(0, 40)} | Swarm fault canary (canary-cli.mjs); no source note | tooling: a replay scenario that notices faults in ${clean(name).slice(0, 60)} | T02 | S | P1 | builder | M1.5 | R6 | ${notes} |\n` });
  }
  return rows;
}

// ---- commands ------------------------------------------------------------------------------------------------
const settings = () => ({
  files: String(opt("files", "")).split(",").filter(Boolean).length ? String(opt("files")).split(",").filter(Boolean) : DEFAULT_FILES,
  count: Math.max(1, Number(opt("count", 8))), perFile: Math.max(1, Number(opt("per-file", 2))), seed: String(opt("seed", isoWeek())),
});

// One run at a time: two would mutate the same copy and build into the same directory.
const lockFile = path.join(home, "run.lock");
const alive = pid => { try { process.kill(pid, 0); return true; } catch (e) { return e.code === "EPERM"; } };
async function run() {
  const other = Number(readJson(lockFile, 0));
  if (other && other !== process.pid && alive(other)) { say(`another canary run is working (pid ${other}). Nothing done.`); return 4; }
  mkdirSync(home, { recursive: true });
  writeFileSync(lockFile, String(process.pid));
  try { return await plant(); } finally { rmSync(lockFile, { force: true }); }
}
async function plant() {
  const cfg = settings(), started = Date.now();
  const free = (() => { try { const s = statfsSync(root); return Number(s.bavail) * Number(s.bsize) / 2 ** 30; } catch { return Infinity; } })();
  const need = Number(opt("min-free-gb", 20));
  if (free < need) { say(`only ${free.toFixed(1)} GB free; the copy's build needs ${need}. Nothing done.`); return 3; }
  const mutants = plan(cfg);
  if (!mutants.length) { say("no fault site found in " + cfg.files.join(", ")); return 2; }
  say(`seed ${cfg.seed}: ${mutants.length} fault(s) in ${new Set(mutants.map(m => m.file)).size} file(s)`);
  mkdirSync(tree, { recursive: true }); mkdirSync(stateDir, { recursive: true });
  const synced = syncTree();
  say(`copy: ${synced.files} files, ${synced.copied} copied, ${synced.removed} removed`);
  const first = await build();
  if (!first.ok) {
    // The live tree is often red for a few minutes while agents edit. That is not a canary result.
    say(`the clean copy does not build (${Math.round(first.ms / 1000)} s): ${first.note || "see cargo"}. Nothing planted.`);
    writeFileSync(stateFile, JSON.stringify({ at: Date.now(), seed: cfg.seed, ok: false, note: "clean copy did not build: " + first.note }, null, 1));
    return 1;
  }
  say(`clean build ${Math.round(first.ms / 1000)} s; baseline replay`);
  const base = await replay(25 * 60_000);
  const names = Object.keys(base.states);
  if (!base.complete || !names.length) { say("the baseline replay did not finish; nothing planted. " + base.note); return 1; }
  say(`baseline: ${names.length} scenario(s), ${names.filter(n => base.states[n].startsWith("hash:")).length} hashed, ${Math.round(base.ms / 1000)} s`);
  // A planted fault may hang a scenario: give each replay three baselines of time, then call it caught.
  const limit = Math.max(120_000, base.ms * 3);
  const results = [];
  for (const m of mutants) {
    const file = path.join(tree, m.file), original = readFileSync(file, "utf8"), kept = statSync(file);
    const lines = original.split("\n"), eol = lines[m.line - 1]?.endsWith("\r") ? "\r" : "";
    if (lines[m.line - 1]?.replace(/\r$/, "") !== m.before) { results.push({ ...m, built: false, note: "line changed since the plan" }); continue; }
    lines[m.line - 1] = m.after + eol;
    const out = { ...m, built: false, caught: false, by: [] };
    try {
      writeFileSync(file, lines.join("\n"));
      const b = await build();
      out.buildSecs = Math.round(b.ms / 1000);
      if (!b.ok) out.note = "did not compile: " + b.note;
      else {
        out.built = true;
        const r = await replay(limit), d = driftOf(base.states, r.states);
        out.by = [...d.changed, ...d.broke.map(x => x.name), ...d.gone].slice(0, 8);
        out.caught = out.by.length > 0 || !r.complete;
        if (!r.complete && !out.by.length) out.by = ["(the engine did not finish the replay)"];
        out.replaySecs = Math.round(r.ms / 1000);
      }
    } finally {
      // Back to the original bytes and time, so the next sync and the next build see an untouched file.
      writeFileSync(file, original); utimesSync(file, kept.atime, kept.mtime);
    }
    results.push(out);
    say(`${m.file}:${m.line} ${m.op}: ${!out.built ? out.note : out.caught ? "CAUGHT by " + out.by.slice(0, 3).join(", ") : "survived"}`);
  }
  const built = results.filter(r => r.built), caught = built.filter(r => r.caught);
  const rows = flag("no-rows") ? [] : appendAutoRows(root, rowsFor(results, cfg.seed), 3);
  const record = { at: Date.now(), seed: cfg.seed, ok: true, secs: Math.round((Date.now() - started) / 1000), scenarios: names.length,
    planted: results.length, built: built.length, caught: caught.length, score: built.length ? caught.length / built.length : null, rows, results };
  writeFileSync(stateFile, JSON.stringify(record, null, 1));
  if (historyFile) appendFileSync(historyFile, JSON.stringify({ ...record, results: results.map(r => ({ file: r.file, line: r.line, op: r.op, built: r.built, caught: r.caught, by: r.by })) }) + "\n");
  say(`score: ${caught.length} of ${built.length} planted faults noticed${rows.length ? `; row(s) ${rows.join(", ")}` : ""} (${record.secs} s)`);
  return 0;
}

if (command === "plan") {
  for (const m of plan(settings())) console.log(`${m.id} ${m.file}:${m.line} ${m.op}\n   - ${m.before.trim().slice(0, 140)}\n   + ${m.after.trim().slice(0, 140)}`);
} else if (command === "run") {
  run().then(code => process.exit(code), error => { say("failed: " + (error?.stack ?? error)); process.exit(1); });
} else if (command === "status") {
  const s = readJson(stateFile, null);
  if (!s) console.log("no canary run yet: node tools/axiom-dev/canary-cli.mjs run");
  else if (!s.ok) console.log(`last run ${new Date(s.at).toISOString()} (seed ${s.seed}): ${s.note}`);
  else {
    console.log(`last run ${new Date(s.at).toISOString()} (seed ${s.seed}): ${s.caught} of ${s.built} planted faults noticed, ${s.planted - s.built} did not compile, ${s.secs} s`);
    for (const r of s.results) console.log(`  ${r.built ? (r.caught ? "caught  " : "SURVIVED") : "no build"} ${r.file}:${r.line} ${r.op}${r.caught ? "  <- " + r.by.slice(0, 3).join(", ") : ""}`);
  }
} else { console.error("usage: canary-cli.mjs plan|run|status"); process.exit(2); }
