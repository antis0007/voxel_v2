// Replay check for the swarm: the engine's own `--headless-verify` (crates/app/src/headless.rs verify_main) runs
// every fixed scenario in assets/scenarios and prints one JSON line each, with a world hash. The supervisor never
// called it: a landed row was judged by its own scenario or by nothing (2026-11-28: 28 scenarios, none of them
// consulted by any proof run). This module runs it on the engine the proof step just built and compares the
// result with the last run, so a change in world state that no row announced is seen within one proof batch.
//
// What a difference means, per scenario:
//   changed   hashed before and now, hash differs: behaviour of the fixed step or of generation moved
//   broke     passed before, now errors or fails its own expectations: a regression
//   fixed     the reverse
//   unstable  two runs of the SAME exe disagree: the scenario is not deterministic (wall-time budget, hash order)
// A drift is only trusted after a second run of the same exe agrees with the first; that second run is paid only
// when something moved. Measured 2026-11-28 on release-fast: 95 to 148 s a run, 22 hashes equal across two runs.
// No model involved. Regressions and unstable scenarios become ENG-ARCH-VER* rows the normal pipeline builds;
// rows that landed since the last run are named as suspects, never blamed, because other sessions edit this tree.
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, rmSync } from "node:fs";
import path from "node:path";
import { settleOnce } from "./swarm-check.mjs";
import { appendAutoRows, clean, hash8 } from "./swarm-guard.mjs";

/** One state string per scenario: "hash:<hex>", "fail:<first failure>" or "error:<message>". */
export function parseVerify(stdout) {
  const out = {};
  for (const line of String(stdout).split(/\r?\n/)) {
    if (!line.startsWith('{"scenario":"')) continue;
    // Error lines carry Windows paths with raw backslashes and are not valid JSON; read the two fields directly.
    const name = line.match(/^\{"scenario":"([^"]+)"/)?.[1];
    if (!name) continue;
    const error = line.match(/^\{"scenario":"[^"]+","error":"(.*)"\}\s*$/)?.[1];
    if (error !== undefined) { out[name] = "error:" + clean(error).slice(0, 200); continue; }
    const hash = line.match(/"hash":"([0-9a-f]+)"/)?.[1], failed = Number(line.match(/"failed":(\d+)/)?.[1] ?? 0);
    if (failed > 0) out[name] = "fail:" + clean(line.match(/"failures":\["((?:[^"\\]|\\.)*)"/)?.[1] ?? "expectation not met").slice(0, 200);
    else if (hash) out[name] = "hash:" + hash;
  }
  return out;
}

const ok = s => typeof s === "string" && s.startsWith("hash:");
/** Pure: scenarios whose state differs between two runs. `skip` is a set of names left out (known unstable). */
export function driftOf(before, now, skip = new Set()) {
  const changed = [], broke = [], fixed = [], added = [], gone = [];
  for (const name of new Set([...Object.keys(before), ...Object.keys(now)])) {
    if (skip.has(name)) continue;
    const a = before[name], b = now[name];
    if (a === b) continue;
    if (a === undefined) added.push(name);
    else if (b === undefined) gone.push(name);
    else if (ok(a) && ok(b)) changed.push(name);
    else if (ok(a)) broke.push({ name, why: b });
    else if (ok(b)) fixed.push(name);
    // failing before and failing now with another message: still broken, nothing new to say
  }
  return { changed, broke, fixed, added, gone, any: changed.length + broke.length + fixed.length > 0 };
}
/** Pure: names on which two runs of one exe disagree. */
export const unstableOf = (first, second) => Object.keys(first).filter(name => second[name] !== undefined && first[name] !== second[name]);

/**
 * One `--headless-verify` run. It runs in its own working directory so the record it writes (target/verify/record.json,
 * which a pre-push check reads) is not the repository's. Resolves { states, ms, complete, note }; `states` is empty
 * when the engine did not get as far as its first scenario, and `complete` is false when it was cut off.
 */
export function runVerify({ exe, cwd, env, timeoutMs = 25 * 60_000, onChild = () => {} }) {
  return new Promise(resolve => {
    const start = Date.now(), record = path.join(cwd, "target", "verify", "record.json");
    try { mkdirSync(path.join(cwd, "target"), { recursive: true }); rmSync(record, { force: true }); } catch { /* the engine reports it */ }
    // The budget only adds a failure to the record; scenario lines are what is read here.
    const child = spawn(exe, ["--headless-verify=3600000"], { cwd, env, windowsHide: true, stdio: ["ignore", "pipe", "pipe"] });
    onChild(child);
    let out = "", err = "";
    child.stdout.setEncoding("utf8").on("data", c => { if (out.length < 16 << 20) out += c; });
    child.stderr.setEncoding("utf8").on("data", c => { err = (err + c).slice(-600); });
    child.on("error", e => { err = e.message; });
    // The engine writes its record after the last scenario, so the record is what says the run was whole: a run
    // cut off by the timeout or by Stop all exits with a code a failing scenario also gives.
    settleOnce(child, () => resolve({ states: parseVerify(out), ms: Date.now() - start, complete: existsSync(record), note: clean(err).slice(-160) }), timeoutMs);
  });
}

export const verifyRowId = (name, kind, key = "") => "ENG-ARCH-VER" + hash8(`${name}#${kind}#${key}`);
/**
 * Rows for what the replay found. `items` are [{ name, kind: "broke" | "stale" | "unstable" | "changed", why, key }];
 * `key` makes the id of a repeatable finding unique (a hash can move again next week). `suspects` are the row ids
 * that landed since the last run. At most `limit` rows a call. Returns the ids written.
 */
export function verifyRows({ root, items, suspects = [], limit = 3, log = () => {} }) {
  try {
    const who = suspects.length ? ` Rows that landed since the last passing run: ${suspects.slice(0, 8).join(", ")} (another session may also have edited the tree).` : "";
    const file = name => `assets/scenarios/${name}.ron`;
    const rows = items.map(it => {
      const id = verifyRowId(it.name, it.kind, it.key);
      const task = it.kind === "changed"
        ? `The world hash of these fixed replay scenarios moved since the last run, and no scenario failed: ${clean(it.why).slice(0, 200)}.${who} Builders are told to keep default behaviour identical, so find which change moved the hash (read the files those rows changed). If default behaviour changed by accident, put the new path behind its switch or repair it. If the change is a correct fix, change nothing and report already-implemented, naming the row and why the new behaviour is right. Do not edit the scenarios.`
        : it.kind === "unstable"
        ? `The fixed scenario ${it.name} gave two different world hashes in two runs of the same engine build (${clean(it.why).slice(0, 120)}), so the step it exercises is not deterministic. Find what differs between runs: a wall-time bound (Budget::wall, has_time) deciding how much work a step does, HashMap iteration order reaching world state, or a thread race. Make the result a function of the inputs alone (counted UnitBudget, sorted or ordered container). Do not edit the scenario.`
        : it.kind === "broke"
          ? `The fixed scenario ${it.name} passed in the last replay and now does not: ${clean(it.why).slice(0, 220)}.${who} Find the change that broke it and repair the engine so the scenario passes again. Do not edit the scenario or loosen what it expects.`
          : `The fixed scenario ${it.name} cannot run: ${clean(it.why).slice(0, 220)}. It is one of the engine's replay checks and it checks nothing while it is broken. If the scenario file no longer matches the scenario schema in crates/app/src/headless.rs, bring the file up to date and keep what it measures; if the engine refuses a step it used to accept, repair the engine.`;
      const label = it.kind === "changed" ? "Replay hash moved" : it.kind === "unstable" ? "Nondeterministic replay" : it.kind === "broke" ? "Replay regression" : "Replay scenario does not run";
      return { id, line: `| ${id}: ${label}: ${clean(it.name).slice(0, 40)} | Swarm replay check (--headless-verify); no source note | tooling: keep the fixed replay scenarios passing and deterministic | T02 | S | P1 | builder | M1.5 | R6 | ${clean(task)} Files: \`${file(it.name)}\`, \`crates/app/src/headless.rs\` |\n` };
    });
    return appendAutoRows(root, rows, limit);
  } catch (error) { log("replay rows not written: " + String(error.message).slice(0, 120)); return []; }
}
