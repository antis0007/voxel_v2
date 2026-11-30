// Landing guard for the swarm: the rules of .claude/rules/architecture.md that a pattern can decide, checked on
// what ONE agent run added to the shipping Rust it edited. 2026-11-28: the supervisor's only landing checks were
// `cargo check` and the content tables, so a row could land a new env switch or a wall-time budget in the fixed
// step and nothing said so. A tree-wide scan cannot do this job: the tree already holds hundreds of old hits
// (409 env switches), so only the delta of a run is a finding, and only a run knows which edits were its own.
//
// Attribution, without a diff (other sessions edit the same files in the shared tree):
//   - Claude lane: every Edit carries old_string and new_string, so hits(new) - hits(old) is exact per edit, and a
//     later edit that removes the hit cancels it. A Write is compared with the file at HEAD (0 when it is new).
//   - Google lane: tool parameters differ per tool, so the file is counted when the run first touches it and again
//     when the run ends. A peer editing the same file in between would be blamed; two agents never share a file.
// No model involved. Findings never block a landing: the supervisor records them on the row and writes one
// ENG-ARCH-GRD* row per file and rule (guardRows), which the normal pipeline builds.
import { spawnSync } from "node:child_process";
import { appendFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { autoMatrixPath } from "./parity-data.mjs";

const SIM = /^crates\/(sim\/|app\/src\/(simulation|world)\/)/;
const GEN = /^crates\/worldgen\//;
/** `hard(rel)` says whether a hit in that file breaks a rule outright; a soft hit is recorded and nothing more. */
export const RULES = [
  { id: "env", re: /\benv::var(?:_os)?\s*\(/g, hard: () => true,
    what: "a new env::var switch",
    fix: "read the value from the existing preferences, an assets/systems.ron switch or a CLI flag parsed once at startup, and delete the env read" },
  { id: "dead", re: /#!?\[\s*allow\s*\([^\]]*\bdead_code\b/g, hard: () => true,
    what: "a new #[allow(dead_code)]",
    fix: "give the item a live caller in the same change, or delete the item together with the allow" },
  // The tree spells it `[BlockId; (CHUNK_SIZE * ..) as usize]`, `vec![BlockId::Air; VOXELS]`, `; 32768]`, `; 32*32*32]`.
  // Soft: a decode or meshing scratch buffer of that size is fine, and a pattern cannot tell it from storage.
  { id: "dense", re: /\[\s*BlockId(?:::\w+)?\s*;[^\]]*(?:\b32_?768\b|\bVOXELS\b|\bCHUNK_(?:VOLUME|VOXELS|SIZE)\b|32\s*\*\s*32\s*\*\s*32)[^\]]*\]/g, hard: () => false,
    what: "a new dense chunk-sized BlockId array",
    fix: "store chunk-shaped data as engine_voxel::PackedBlocks (uniform and palette forms)" },
  { id: "wall", re: /\bBudget::wall\b|\.has_time\s*\(\s*\)/g, hard: rel => SIM.test(rel),
    what: "a wall-time bound on simulation or world work",
    fix: "bound the work with engine_core::time::UnitBudget (counted) so every machine does the same work; wall time may only choose the quota" },
  { id: "gate", re: /\b(?:generator|generator_version|gen_version)\s*(?:>=|==|<=|<|>)\s*\d{2,4}\b/g, hard: rel => GEN.test(rel),
    what: "a generator gate compared against a bare number",
    fix: "compare against the gate's named pub const (add one if it has none) and list it in docs/worldgen/GENERATOR_GATES.md" },
  { id: "unwrap", re: /\.unwrap\(\)|\.expect\(\s*"/g, hard: () => false,
    what: "a new unwrap/expect outside tests",
    fix: "handle the error (return, skip or log) and keep behaviour" },
  // File-level, not a pattern: the replay scenarios are the check every landing is scored against (swarm-verify,
  // canary). A builder that edits an existing one can make its own regression pass, the commonest reward hack in
  // the 2026 perf-agent literature. New scenario files are fine; only fault-canary and replay-fix rows
  // (isOracleRow) may change an existing one. tools/** and scripts/** are already write-denied to agents.
  { id: "oracle", re: /(?!)/g, hard: () => true,
    what: "an edit to an existing replay scenario",
    fix: "restore the scenario's expectations from git HEAD; if behaviour is meant to change, add a NEW scenario under assets/scenarios that asserts the new behaviour and say in the summary which old hash it moves" },
];
const byId = new Map(RULES.map(r => [r.id, r]));
/** Replay scenarios: the oracle files. */
export const ORACLE_FILE = /^assets\/scenarios\/[^/]+\.ron$/;
/** Rows whose job is the oracle itself: fault-canary blind spots and replay fixes. */
export const isOracleRow = id => /^ENG-ARCH-(?:CAN|VER)[0-9A-F]{8}$/.test(String(id));

/** Files the rules apply to: Rust under crates/, minus tests, benches, examples and build scripts. */
export const guarded = rel => /^crates\/[\w./-]+\.rs$/.test(rel) && !/(^|\/)(tests|benches|examples)\/|_tests?\.rs$|(^|\/)(tests|build)\.rs$/.test(rel);
// An inline `#[cfg(test)] mod x {` runs to the end of the file by convention; `#[cfg(test)] mod x;` near the top does not.
const TEST_MOD = /^[ \t]*#\[cfg\(test\)\][ \t]*\r?\n[ \t]*(?:pub(?:\([a-z]+\))? )?mod\s+\w+\s*\{/m;
/** Offset where a file's inline test module starts; Infinity when it has none. */
export const testStart = text => { const i = text.search(TEST_MOD); return i < 0 ? Infinity : i; };
// Line comments go: a doc line that names `env::var` is not a hit.
const code = text => String(text ?? "").replace(/\/\/[^\n]*/g, "");

/** Hits per rule id in a piece of Rust text (comments ignored). */
export function hits(text) {
  const t = code(text), out = {};
  for (const r of RULES) { const n = (t.match(r.re) ?? []).length; if (n) out[r.id] = n; }
  return out;
}
const shipping = text => { const s = String(text ?? ""), i = testStart(s); return i === Infinity ? s : s.slice(0, i); };
const readRel = (root, rel) => { try { return readFileSync(path.join(root, rel), "utf8"); } catch { return ""; } };
const headText = (root, rel) => {
  const out = spawnSync("git", ["show", "HEAD:" + rel], { cwd: root, encoding: "utf8", maxBuffer: 16 << 20, windowsHide: true });
  return out.status === 0 ? out.stdout : "";
};

/**
 * One guard per agent run. `edit` and `write` are the Claude lane (exact), `touch` the Google lane (before/after
 * count). `findings()` is called once, when the run ends: [{ rule, file, added, hard, what, fix }].
 */
export function createGuard(root) {
  const net = new Map(), base = new Map();
  const add = (rel, delta) => {
    const cur = net.get(rel) ?? {};
    for (const [id, n] of Object.entries(delta)) cur[id] = (cur[id] ?? 0) + n;
    net.set(rel, cur);
  };
  const minus = (a, b) => { const out = {}; for (const id of new Set([...Object.keys(a), ...Object.keys(b)])) { const n = (a[id] ?? 0) - (b[id] ?? 0); if (n) out[id] = n; } return out; };
  const oracle = rel => { if (headText(root, rel)) add(rel, { oracle: 1 }); };
  return {
    edit(rel, oldText, newText) {
      if (ORACLE_FILE.test(rel)) return oracle(rel);
      if (!guarded(rel)) return;
      // An edit inside the file's test module is test code. The file on disk holds the old or the new text,
      // depending on whether the tool has run yet; either one places the edit.
      const disk = readRel(root, rel), cut = testStart(disk);
      if (cut !== Infinity) {
        const at = [newText, oldText].map(s => (s ? disk.indexOf(s) : -1)).find(i => i >= 0);
        if (at !== undefined && at >= cut) return;
      }
      add(rel, minus(hits(newText), hits(oldText)));
    },
    write(rel, content) {
      if (ORACLE_FILE.test(rel)) return oracle(rel);
      if (!guarded(rel)) return;
      add(rel, minus(hits(shipping(content)), hits(shipping(headText(root, rel)))));
    },
    touch(rel) {
      if (ORACLE_FILE.test(rel) && !base.has(rel) && !net.has(rel)) return oracle(rel);
      if (!guarded(rel) || base.has(rel)) return;
      base.set(rel, hits(shipping(readRel(root, rel))));
    },
    findings() {
      for (const [rel, before] of base) add(rel, minus(hits(shipping(readRel(root, rel))), before));
      base.clear();
      const out = [];
      for (const [rel, counts] of net) for (const [id, n] of Object.entries(counts)) {
        if (n <= 0) continue;
        const r = byId.get(id);
        out.push({ rule: id, file: rel, added: n, hard: r.hard(rel), what: r.what, fix: r.fix });
      }
      return out;
    },
  };
}

/**
 * Findings of every run of one row (first try, narrower retry, escalation), merged per file and rule. A finding
 * whose file no longer holds any hit of that rule was removed by a later run and is dropped.
 */
export function mergeFindings(root, list) {
  const merged = new Map();
  for (const g of list) {
    const key = `${g.file}#${g.rule}`, have = merged.get(key);
    if (have) have.added += g.added; else merged.set(key, { ...g });
  }
  // An oracle edit is judged against HEAD, not by a pattern: it stands until the file matches HEAD again.
  const lf = text => text.replace(/\r\n/g, "\n");
  return [...merged.values()].filter(g => g.rule === "oracle" ? lf(readRel(root, g.file)) !== lf(headText(root, g.file))
    : (hits(shipping(readRel(root, g.file)))[g.rule] ?? 0) > 0);
}

/** One line for the event log and the row's result. */
export const guardLine = list => list.map(g => `${g.added}x ${g.what} in ${g.file}`).join("; ").slice(0, 300);

// ---- fix rows -------------------------------------------------------------------------------------------------
const HEADER = "# Swarm auto rows (generated by swarm-feeder.mjs; do not edit)\n\n## Swarm slices: chores\n\n";
/** Text made safe for one cell of a matrix row. */
export const clean = text => String(text ?? "").replace(/[|\r\n`]+/g, " ").replace(/\s+/g, " ").trim();
export const hash8 = text => { let h = 0x811c9dc5; for (const c of String(text)) { h ^= c.codePointAt(0); h = Math.imul(h, 0x01000193) >>> 0; } return h.toString(16).padStart(8, "0").toUpperCase(); };
export const guardRowId = (file, rule) => "ENG-ARCH-GRD" + hash8(`${file}#${rule}`);
export const isGuardRow = id => /^ENG-ARCH-GRD[0-9A-F]{8}$/.test(String(id));
const readJson = (file, fallback) => { try { return JSON.parse(readFileSync(file, "utf8")); } catch { return fallback; } };
/**
 * Appends generated rows to the swarm's auto matrix (the file loadLedger reads beside the engine matrix).
 * `rows` are [{ id, line }]; ids the matrix already holds are skipped, then at most `limit` are written.
 * Returns the ids written.
 */
export function appendAutoRows(root, rows, limit = Infinity) {
  const file = path.join(root, autoMatrixPath);
  const have = existsSync(file) ? readFileSync(file, "utf8") : "";
  const seen = new Set(), fresh = rows.filter(r => !have.includes(`| ${r.id}:`) && !seen.has(r.id) && seen.add(r.id)).slice(0, limit);
  if (!fresh.length) return [];
  mkdirSync(path.dirname(file), { recursive: true });
  if (!have) writeFileSync(file, HEADER);
  appendFileSync(file, fresh.map(r => r.line).join(""));
  return fresh.map(r => r.id);
}

/**
 * Writes one fix row per (file, rule) for the hard findings of a landed row; `perHour` bounds what a bad streak can
 * queue. A row that itself fixes a guard finding gets no fix row (it would chase its own tail). Returns the ids written.
 */
export function guardRows({ root, rowId, findings, perHour = 6, log = () => {} }) {
  try {
    const hard = findings.filter(g => g.hard);
    if (!hard.length || isGuardRow(rowId)) return [];
    const stateFile = path.join(root, "target/axiom-dev/swarm/guard-feed.json");
    const st = readJson(stateFile, {});
    st.times = (st.times ?? []).filter(t => t > Date.now() - 3600_000);
    const rows = [];
    for (const g of hard.slice(0, Math.max(0, perHour - st.times.length))) {
      const id = guardRowId(g.file, g.rule), name = g.file.split("/").pop();
      const notes = clean(`${rowId} landed ${g.added} ${g.what} in ${g.file}, which .claude/rules/architecture.md forbids. Task: ${g.fix}. Remove only what that row added; older hits in the file are not this row's work. Keep behaviour, one file where possible, at most 60 changed lines.`)
        + ` Files: \`${g.file}\``;
      rows.push({ id, line: `| ${id}: Guardrail ${g.rule}: ${clean(name).slice(0, 40)} | Swarm landing guard, from ${clean(rowId)}; no source note | tooling: ${clean(g.fix).slice(0, 160)} | T02 | S | P1 | builder | M1.5 | R6 | ${notes} |\n` });
    }
    const ids = appendAutoRows(root, rows);
    if (!ids.length) return [];
    st.times.push(...ids.map(() => Date.now()));
    mkdirSync(path.dirname(stateFile), { recursive: true });
    writeFileSync(stateFile, JSON.stringify(st));
    return ids;
  } catch (error) { log("guard rows not written: " + String(error.message).slice(0, 120)); return []; }
}
