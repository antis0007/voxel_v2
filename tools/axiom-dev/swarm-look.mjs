// Look check for the swarm: the proof step is headless, so a row that changes what is drawn (render, shaders,
// meshing, UI, content tables) could never be observed; the observability feeder skips those files outright.
// scripts/look_check.py captures one still per fixed static scene with the release-fast exe the perf feeder
// builds, twice, and compares the first with the set the last run accepted. A scene has moved when the
// difference is clearly above the difference between the two captures of the same exe. This module runs that
// script and turns a moved scene into one ENG-ARCH-LOOK* row with the before, after and heat-map images.
//
// A model cannot rule on the look; the owner does, from the image pair. What the row settles is the part a
// model can: which change moved the picture, and whether that change was meant to. Builders are told to keep
// rendered output identical unless the row is about the look, so an unannounced move is a finding either way.
// No model involved here. Needs a GPU and a desktop session, like the frame bench.
import { spawn } from "node:child_process";
import { settleOnce } from "./swarm-check.mjs";
import { appendAutoRows, clean, hash8 } from "./swarm-guard.mjs";

/** Files whose effect only a picture shows. */
export const LOOK_FILES = /(^|\/)(render|shaders?|mesh|egui_ui|sky|clouds?)(\/|\.rs$)|\.wgsl$|^assets\//;

/** Runs the look check. Resolves the script's result object, or { ok: false, note } when it gave none. */
export function runLook({ root, env, timeoutMs = 40 * 60_000 }) {
  return new Promise(resolve => {
    const child = spawn("python", ["-I", "scripts/look_check.py", "check"], { cwd: root, env, windowsHide: true, stdio: ["ignore", "pipe", "pipe"] });
    let out = "", err = "";
    child.stdout.setEncoding("utf8").on("data", c => { if (out.length < 4 << 20) out += c; });
    child.stderr.setEncoding("utf8").on("data", c => { err = (err + c).slice(-400); });
    child.on("error", e => { err = e.message; });
    settleOnce(child, () => {
      const line = out.split(/\r?\n/).find(l => l.startsWith("[look-json] "));
      try { resolve(JSON.parse(line.slice("[look-json] ".length))); }
      catch { resolve({ ok: false, note: clean(err || "the look check printed no result").slice(-200) }); }
    }, timeoutMs);
  });
}

const pct = x => (x * 100).toFixed(2) + " %";
/** One line per moved scene, for the event log and the row. */
export const lookLine = (scene, e) => `${scene}: mean ${e.change.mean} against a noise of ${e.noise.mean}, ${pct(e.change.frac)} of pixels visibly different (noise ${pct(e.noise.frac)}), ${e.change.hot ?? 0} local tile(s)`;

/** One row for all scenes that moved in a run. `suspects` are row ids that landed look-affecting files since the last run. */
export function lookRows({ root, result, suspects = [], log = () => {} }) {
  try {
    const movedScenes = (result.moved ?? []).filter(s => result.scenes?.[s]?.evidence?.length);
    if (!movedScenes.length) return [];
    const first = result.scenes[movedScenes[0]].evidence[0];
    const id = "ENG-ARCH-LOOK" + hash8(first);
    const what = movedScenes.map(s => lookLine(s, result.scenes[s])).join(" ; ");
    const images = movedScenes.slice(0, 3).map(s => `${s}: ${result.scenes[s].evidence.join(" , ")}`).join(" ; ");
    const who = suspects.length ? ` Rows that landed render, mesh, UI or content changes since the last accepted stills: ${suspects.slice(0, 8).join(", ")} (another session may also have edited the tree).` : " No swarm row landed a render, mesh, UI or content change since the last accepted stills, so start from recent edits to the files that draw this scene.";
    const notes = clean(`The picture of fixed benchmark scene(s) moved beyond capture noise. ${what}. Images (before, after, heat map; open them with Read): ${images}.${who} Builders must keep rendered output identical unless the row is about the look. Find which change moved the picture. If it moved by accident (a side effect of a performance or refactor row), repair it so the scene matches the before image again. If it is the intended result of a row about the look, change nothing: report already-implemented, name that row, and say in one sentence what a viewer sees differently; the owner reviews the image pair. Do not judge whether the new look is better.`);
    return appendAutoRows(root, [{ id, line: `| ${id}: Rendered picture moved: ${clean(movedScenes.join(", ")).slice(0, 60)} | Swarm look check (scripts/look_check.py); no source note | tooling: account for every change of the rendered picture | T05 | S | P1 | builder | M1.5 | R6 | ${notes} Files: \`crates/app/src/render.rs\` |\n` }]);
  } catch (error) { log("look rows not written: " + String(error.message).slice(0, 120)); return []; }
}
