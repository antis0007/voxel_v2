// Live co-pilot for a human developer playing an engine session opened from the Axiom Dev panel.
// It looks at the same running world the human is in (live frame + player/location/perf), asks a vision model,
// and appends short, concrete notes to a shared feed that the human, the swarm board and Veyra (/v1/studio) read.
//
//   look [inspect|playtest|art] ["what I'm working on"]   one frame -> one note
//   watch [mode] [--every 90] [--max 20]                 keep looking while the world changes; stops when the session closes
//   note "text"                                          the human says what they are doing; later looks focus on it
//   feed [n]                                             latest notes (JSON)
//   apply <note-id> [index]                              run the note's suggested engine actions (allowlisted, undoable)
//
// Models: NVIDIA Nemotron super-VL (free lane) for every look; the local llama-server vision profile only as a fallback,
// and never while the game holds the GPU. Nothing here edits the tree: code and data changes stay with the human or swarm.
// Needs tools/axiom-dev/server.mjs and a world started from it (Engine workbench or `engine-cli.mjs start`).
import { appendFileSync, copyFileSync, existsSync, mkdirSync, readFileSync, statSync, unlinkSync, writeFileSync } from "node:fs";
import { createHash } from "node:crypto";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { resolveKeys } from "./provider-hub.mjs";
import { askOpenRouter } from "./openrouter-provider.mjs";
import { criticModels, loadBar, openFindings } from "./swarm-critic.mjs";

for (const [name, value] of Object.entries(resolveKeys())) process.env[name] ??= value;

const root = path.resolve(fileURLToPath(new URL("../..", import.meta.url)));
export const copilotDir = path.join(process.env.LOCALAPPDATA || os.homedir(), "axiom-dev", "copilot");
const feedFile = path.join(copilotDir, "feed.jsonl");
const focusFile = path.join(copilotDir, "focus.json");
const lockFile = path.join(copilotDir, "watch.lock");
const sessionFile = path.join(root, "target", "axiom-dev", "engine-session.json");
export const MODES = ["inspect", "playtest", "art"];

// Engine actions a note may suggest. Each is reversible or harmless: time, weather, view toggles, creative camera,
// live tuning (engine `undo`/`reset` revert it) and a short list of chat commands. No fills, saves or file writes.
const SAFE_COMMANDS = /^\/?(time|weather|gamemode|tp|give|effect|clear-enemies)\b/i;
const ACTION_OPS = new Set(["time", "weather_set", "frame_style", "camera", "tune", "command"]);

const readJson = (file, fallback) => { try { return JSON.parse(readFileSync(file, "utf8").replace(/^﻿/, "")); } catch { return fallback; } };

async function engine(request, timeoutMs = 45_000) {
  const session = readJson(sessionFile, null);
  if (!session) throw Error("no engine panel session: start tools/axiom-dev/server.mjs and open a world");
  const origin = new URL(session.origin);
  if (origin.hostname !== "127.0.0.1" || origin.protocol !== "http:") throw Error("expected a local panel session");
  const res = await fetch(new URL("/api/engine", origin), { method: "POST", signal: AbortSignal.timeout(timeoutMs),
    headers: { "X-Axiom-Session": session.token, "Content-Type": "application/json" }, body: JSON.stringify(request) });
  const value = await res.json().catch(() => ({}));
  if (!res.ok) throw Error(value.error || res.statusText);
  return value.data ?? value;
}

// A fresh downscaled frame (the engine renames each frame into place, so an existing file is whole).
async function grabFrame(width = 1280) {
  const f = await engine({ op: "frame", max_width: width });
  const file = path.resolve(root, f.frame ?? "");
  if (!f.seq || !existsSync(file)) throw Error("no live frame yet (exe needs the frame op; is the world loaded?)");
  const bytes = readFileSync(file);
  return { seq: f.seq, file, bytes, hash: createHash("sha1").update(bytes).digest("hex").slice(0, 12) };
}

async function worldFacts() {
  const facts = {};
  try { facts.state = await engine({ op: "inspect", sections: ["player", "location", "look"] }); } catch (e) { facts.state = { error: e.message }; }
  try {
    const p = await engine({ op: "perf" });
    facts.perf = { fps: p.fps_avg ?? p.fps, p99_ms: p.frame_ms?.p99 ?? p.p99, largest: p.largest, pending: p.streaming?.pending };
  } catch { /* older exe */ }
  return JSON.stringify(facts).slice(0, 3500);
}

const NOTE_SCHEMA = { type: "object", properties: {
  summary: { type: "string" },
  score: { type: "integer", minimum: 1, maximum: 10 },
  issues: { type: "array", maxItems: 5, items: { type: "object", properties: {
    what: { type: "string" }, where: { type: "string" }, severity: { type: "integer", minimum: 1, maximum: 5 },
    likely_cause: { type: "string" }, files: { type: "array", items: { type: "string" } }, fix: { type: "string" } },
    required: ["what", "severity", "fix"] } },
  try: { type: "array", maxItems: 3, items: { type: "object", properties: { why: { type: "string" }, op: { type: "object" } }, required: ["why", "op"] } },
}, required: ["summary", "issues"] };

const ACTIONS_DOC = `Suggested actions (field "try") are engine requests the human can run with one click. Allowed shapes only:
{"op":"time","fraction":0..1} | {"op":"weather_set","name":"clear|partly|overcast|storm|winter"} |
{"op":"frame_style","hud":true|false,"hands":true|false} | {"op":"camera","position_m":[x,y,z],"yaw":deg,"pitch":deg} (creative only) |
{"op":"tune","values":{field:value}} (live, undoable) | {"op":"command","line":"/time 6000"} (time, weather, gamemode, tp, give, effect only).`;

function systemFor(mode, bar) {
  const style = (bar.style ?? []).slice(0, 8).map(s => `- ${typeof s === "string" ? s : s.rule ?? JSON.stringify(s)}`).join("\n");
  const dims = (bar.dimensions ?? []).map(d => `- ${d.key ?? d.id}: ${d.bar ?? ""}${d.paths ? ` (code: ${[].concat(d.paths).slice(0, 3).join(", ")})` : ""}`).join("\n").slice(0, 3500);
  const base = `You sit beside a human developer of Axiom, an original voxel sandbox (Rust + wgpu), looking at the live frame of the world they are in right now.
Be harsh and specific; no praise, no generic advice. Name what is on screen and where ("upper left sky", "the cliff face centre right").
Only report what the image or the facts show. Each fix is one concrete change a developer can make today; name files only when you are confident.
Never suggest recreating a specific existing game's look. The owner rejects posterized or banded shading and over-exposure.`;
  if (mode === "playtest") return `${base}
You are a first-time PLAYER. Judge readability, where to go next, what is confusing, dull, unsafe or delightful, UI clarity, and whether the
frame rate in the facts would be felt. Suggest up to three actions that would test the moment further (time of day, weather, a viewpoint).
${ACTIONS_DOC}`;
  if (mode === "art") return `${base}
You are the ART DIRECTOR refining this frame toward the craft bar below. Rank by visual impact: light and colour, material read, silhouette and
composition, atmosphere depth, consistency with the style rules. For each issue give the exact refinement (value ranges, colour direction, which
shader or asset table), and up to three live "tune" or time/weather actions that would show the improvement or the problem more clearly.
STYLE RULES:\n${style}\nCRAFT BAR:\n${dims}\n${ACTIONS_DOC}`;
  return `${base}
You are a RENDERING QA engineer. Look for defects: flicker or z-fighting tells, seams, holes, black or missing chunks, wrong shadows, light leaks,
popping LOD, NaN/white pixels, UI overlap, clipped text, broken models, wrong scale. Severity 5 = a player would report it as a bug.
Use "try" only to reproduce (e.g. another time of day or a closer camera).
${ACTIONS_DOC}`;
}

export function readFeed(n = 20) {
  if (!existsSync(feedFile)) return [];
  return readFileSync(feedFile, "utf8").trim().split("\n").filter(Boolean).slice(-n).map(l => { try { return JSON.parse(l); } catch { return null; } }).filter(Boolean);
}

export function setFocus(text) {
  mkdirSync(copilotDir, { recursive: true });
  const focus = { text: String(text).slice(0, 600), t: Date.now() };
  writeFileSync(focusFile, JSON.stringify(focus));
  appendFileSync(feedFile, JSON.stringify({ id: "H" + Date.now().toString(36), t: focus.t, kind: "human", summary: focus.text }) + "\n");
  return { ok: true, focus };
}

const cleanAction = op => {
  if (!op || typeof op !== "object" || !ACTION_OPS.has(op.op)) return null;
  if (op.op === "command" && !SAFE_COMMANDS.test(String(op.line ?? ""))) return null;
  return op;
};

export async function look(mode = "inspect", focusText = "", { frame } = {}) {
  if (!MODES.includes(mode)) return { ok: false, error: `mode must be one of ${MODES.join(", ")}` };
  frame ??= await grabFrame();
  const facts = await worldFacts();
  const focus = focusText || (readJson(focusFile, {}).t > Date.now() - 3 * 3600_000 ? readJson(focusFile, {}).text : "");
  const known = openFindings(root, { limit: 8 }).map(f => `- ${f.title ?? f.key}`).join("\n");
  const recent = readFeed(6).filter(n => n.kind === mode).flatMap(n => (n.issues ?? []).map(i => `- ${i.what}`)).slice(0, 10).join("\n");
  const prompt = `MODE: ${mode}
${focus ? `THE DEVELOPER IS WORKING ON: ${focus}\nWeight issues related to that first.\n` : ""}WORLD FACTS (engine JSON): ${facts}
${known ? `ALREADY KNOWN (do not repeat):\n${known}\n` : ""}${recent ? `YOU ALREADY SAID (only repeat if it got worse):\n${recent}\n` : ""}
Reply as JSON: summary (one sentence), score 1-10 against a top commercial game, issues, try.`;
  const model = criticModels()[0];
  const out = await askOpenRouter({ system: systemFor(mode, loadBar(root)), prompt, schema: NOTE_SCHEMA, model,
    images: [`data:image/png;base64,${frame.bytes.toString("base64")}`], purpose: `copilot-${mode}`, maxOutputTokens: 9000, timeoutMs: 240_000 });
  if (!out.ok) return { ok: false, error: out.skipped || out.error };
  const id = "C" + Date.now().toString(36);
  mkdirSync(path.join(copilotDir, "frames"), { recursive: true });
  const kept = path.join(copilotDir, "frames", `${id}.png`);
  copyFileSync(frame.file, kept);
  const j = out.json ?? {};
  const note = { id, t: Date.now(), kind: mode, seq: frame.seq, frame: kept, focus, model: out.model ?? model, fellBackFrom: out.fellBackFrom,
    summary: String(j.summary ?? out.text ?? "").slice(0, 400), score: j.score,
    // Keep only cited files that exist in the tree; the model guesses names it has never seen.
    issues: (j.issues ?? []).slice(0, 5).map(i => ({ ...i, files: (i.files ?? []).filter(f => typeof f === "string" && existsSync(path.join(root, f))) })), try: (j.try ?? []).map(a => ({ why: a.why, op: cleanAction(a.op) })).filter(a => a.op) };
  appendFileSync(feedFile, JSON.stringify(note) + "\n");
  writeFileSync(path.join(copilotDir, "latest.json"), JSON.stringify(note, null, 1));
  return { ok: true, note };
}

export async function apply(noteId, index) {
  const note = readFeed(200).find(n => n.id === noteId);
  if (!note) return { ok: false, error: `no note ${noteId}` };
  const picks = (note.try ?? []).filter((_, k) => index === undefined || k === index);
  if (!picks.length) return { ok: false, error: "that note has no runnable actions" };
  const results = [];
  for (const { op, why } of picks) {
    const safe = cleanAction(op);
    if (!safe) { results.push({ why, error: "not allowlisted" }); continue; }
    try {
      let request = { ...safe };
      if (safe.op === "tune") request = { op: "tune", revision: (await engine({ op: "inspect", sections: ["tuning"] })).revision, values: safe.values };
      if (safe.op === "command") request = { op: "command", line: safe.line.startsWith("/") ? safe.line : "/" + safe.line };
      results.push({ why, op: safe.op, reply: await engine(request) });
    } catch (e) { results.push({ why, op: safe.op, error: e.message }); }
  }
  appendFileSync(feedFile, JSON.stringify({ id: "A" + Date.now().toString(36), t: Date.now(), kind: "applied", of: noteId,
    summary: `ran ${results.filter(r => !r.error).length}/${results.length} actions from ${noteId}` }) + "\n");
  return { ok: results.some(r => !r.error), results };
}

export async function watch(mode = "inspect", { everySec = 90, max = 20, log = () => {} } = {}) {
  mkdirSync(copilotDir, { recursive: true });
  const other = readJson(lockFile, null);
  if (other?.pid && other.pid !== process.pid) {
    try { process.kill(other.pid, 0); return { ok: false, error: `already watching (pid ${other.pid}, ${other.mode})` }; } catch { /* stale */ }
  }
  writeFileSync(lockFile, JSON.stringify({ pid: process.pid, mode, t: Date.now() }));
  let lastHash = "", looks = 0, idle = 0;
  try {
    while (looks < max) {
      let frame;
      try { frame = await grabFrame(); } catch (e) { log(`stop: ${e.message}`); break; }
      // Same picture as last time means the developer is away or paused: wait instead of spending a call.
      if (frame.hash === lastHash) { if (++idle > 20) { log("stop: world unchanged for a long time"); break; } }
      else {
        idle = 0; lastHash = frame.hash;
        const r = await look(mode, "", { frame });
        looks++;
        log(r.ok ? `${r.note.id} [${r.note.score ?? "-"}] ${r.note.summary}` : `look failed: ${r.error}`);
      }
      await new Promise(res => setTimeout(res, everySec * 1000));
    }
  } finally { try { if (readJson(lockFile, {}).pid === process.pid) unlinkSync(lockFile); } catch { /* gone */ } }
  return { ok: true, looks };
}

export function watchState() {
  const lock = readJson(lockFile, null);
  let alive = false;
  if (lock?.pid) { try { process.kill(lock.pid, 0); alive = true; } catch { /* stale */ } }
  const last = existsSync(feedFile) ? statSync(feedFile).mtimeMs : 0;
  return { watching: alive ? { mode: lock.mode, since: lock.t } : null, feed_updated: last, focus: readJson(focusFile, null) };
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [cmd = "help", ...rest] = process.argv.slice(2);
  const opt = (name, dflt) => { const i = rest.indexOf(name); if (i < 0) return dflt; const v = rest[i + 1]; rest.splice(i, 2); return Number(v); };
  let out;
  try {
    if (cmd === "look") out = await look(MODES.includes(rest[0]) ? rest.shift() : "inspect", rest.join(" "));
    else if (cmd === "watch") {
      const everySec = opt("--every", 90), max = opt("--max", 20);
      out = await watch(MODES.includes(rest[0]) ? rest[0] : "inspect", { everySec, max, log: line => console.error(line) });
    } else if (cmd === "note" && rest.length) out = setFocus(rest.join(" "));
    else if (cmd === "feed") out = { ok: true, ...watchState(), notes: readFeed(Number(rest[0]) || 10) };
    else if (cmd === "apply" && rest[0]) out = await apply(rest[0], rest[1] === undefined ? undefined : Number(rest[1]));
    else out = { ok: false, error: 'usage: copilot-cli.mjs look [inspect|playtest|art] ["focus"] | watch [mode] [--every 90] [--max 20] | note "text" | feed [n] | apply <note-id> [index]' };
  } catch (e) { out = { ok: false, error: e.message }; }
  console.log(JSON.stringify(out, null, 1));
  process.exit(out.ok ? 0 : 1);
}
