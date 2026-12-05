// HTTP side of the gaps board (gaps.html): the critic's findings, scores and bake-offs, and the owner's verdicts.
// One handler, mounted by the swarm supervisor and by `critic-cli board`, so the board works with the swarm stopped.
// Reads are open on localhost; every write needs the x-gaps header (a custom header cannot be sent by a plain
// cross-site form) and the caller has already checked Host.
import { execFile } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { freeLaneBlocked, openRouterBlocked, laneName, onNvidia } from "./openrouter-provider.mjs";
import { googleBlocked } from "./google-provider.mjs";
import { adopt, bakeReport, bakeoff, briefFor, criticDir, criticScenes, critiqueAll, loadBar, loadStore, perfGaps, scoreboard, setFinding } from "./swarm-critic.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
// One long job at a time: both kinds drive the GPU and the same free model lane.
let job = null;
const lines = [];
const say = (log, m) => { lines.push({ at: Date.now(), m: String(m).slice(0, 300) }); if (lines.length > 60) lines.shift(); log(m); };
function start(kind, id, work, log) {
  if (job) return { ok: false, reason: `busy: ${job.kind}${job.id ? " " + job.id : ""} is running` };
  job = { kind, id, since: Date.now() };
  work().then(r => r?.quiet ? null : say(log, r?.ok === false ? `${kind} stopped: ${String(r.error ?? r.reason ?? "").slice(0, 200)}` : `${kind} finished`),
    e => say(log, `${kind} failed: ${String(e?.message ?? e).slice(0, 200)}`)).finally(() => { job = null; });
  return { ok: true };
}
export const gapsBusy = () => !!job;

const json = (res, body, code = 200) => { res.writeHead(code, { "content-type": "application/json", "cache-control": "no-store" }); res.end(JSON.stringify(body)); };
const body = req => new Promise(resolve => { let t = ""; req.on("data", c => { if (t.length < 20_000) t += c; }); req.on("end", () => { try { resolve(JSON.parse(t || "{}")); } catch { resolve({}); } }); });

function view(root) {
  const store = loadStore(root), bar = loadBar(root);
  const findings = Object.values(store.findings).sort((a, b) => b.severity - a.severity || b.last - a.last).map(f => {
    const report = f.bake ? bakeReport(root, f.id) : null, d = bar.dimensions.find(x => x.id === f.dim);
    return { ...f, shaderOnly: f.kind === "look" && !!d?.paths?.some(p => p.endsWith(".wgsl")),
      thumb: f.image ? `stills/${path.basename(f.image).replace(/\.\w+$/, "")}-${f.view || "full"}.jpg` : null,
      report: report ? { cause: report.cause, winner: report.winner, error: report.error ?? null, base: report.base ?? null,
        variants: report.variants.map(v => ({ name: v.name, ok: v.ok, error: v.error ?? null, approach: v.approach, score: v.score ?? null, judge: v.judge ?? null, rules: v.rules ?? null, frame_cost_ms: v.frame_cost_ms ?? null, files: v.files, said: v.said })) } : null };
  });
  return { findings, scores: scoreboard(root), runs: store.runs.slice(-8).reverse(), lane: { name: laneName(), blocked: openRouterBlocked() || null }, cadence: cadence(root), job, lines: lines.slice(-12),
    dims: bar.dimensions.map(d => ({ id: d.id, name: d.name, bar: d.bar, seen_in: d.seen_in, route: d.route, priority: d.priority })) };
}

/** Handles /gaps* requests. Returns false when the URL is not the board's. */
export function handleGaps({ root, req, res, log = () => {} }) {
  const url = String(req.url ?? "").split("?")[0];
  if (!url.startsWith("/gaps")) return false;
  if (req.method === "GET" && url === "/gaps") {
    res.writeHead(200, { "content-type": "text/html; charset=utf-8", "cache-control": "no-store" });
    res.end(readFileSync(path.join(here, "gaps.html")));
  } else if (req.method === "GET" && url === "/gaps.json") {
    json(res, view(root));
  } else if (req.method === "GET" && url.startsWith("/gaps/img/")) {
    // Stills and bake-off pictures under the critic's own folder only.
    const rel = decodeURIComponent(url.slice("/gaps/img/".length)), abs = path.resolve(criticDir(root), rel);
    const inside = path.relative(criticDir(root), abs);
    if (!/^[\w./-]+\.(png|jpg)$/.test(rel) || inside.startsWith("..") || path.isAbsolute(inside) || !existsSync(abs)) { res.writeHead(404); res.end(); return true; }
    res.writeHead(200, { "content-type": abs.endsWith(".png") ? "image/png" : "image/jpeg", "cache-control": "no-cache", etag: String(statSync(abs).mtimeMs) });
    res.end(readFileSync(abs));
  } else if (req.method === "GET" && /^\/gaps\/brief\/G[0-9A-F]{8}$/.test(url)) {
    res.writeHead(200, { "content-type": "text/plain; charset=utf-8", "cache-control": "no-store" });
    res.end(briefFor(root, url.slice("/gaps/brief/".length)) || "unknown gap");
  } else if (req.method === "POST") {
    if (req.headers["x-gaps"] !== "1") { json(res, { ok: false, reason: "missing x-gaps header" }, 403); return true; }
    body(req).then(b => {
      const id = /^G[0-9A-F]{8}$/.test(String(b.id ?? "")) ? b.id : "";
      if (url === "/gaps/rule") json(res, id ? setFinding(root, id, { status: b.status, note: b.note }) : { ok: false, reason: "no gap id" });
      else if (url === "/gaps/run") json(res, start("look", "", () => critiqueAll({ root, scenes: Array.isArray(b.scenes) ? b.scenes.filter(s => /^[\w-]{1,40}$/.test(s)) : undefined, log: m => say(log, m) }), log));
      else if (url === "/gaps/perf") json(res, perfGaps({ root }));
      else if (url === "/gaps/bakeoff") json(res, id ? start("bake-off", id, () => bakeoff({ root, id, variants: Math.max(2, Math.min(4, Number(b.variants) || 3)), log: m => say(log, m) }), log) : { ok: false, reason: "no gap id" });
      else if (url === "/gaps/adopt") json(res, id && /^v\d$/.test(String(b.variant ?? "")) ? adopt({ root, id, variant: b.variant }) : { ok: false, reason: "no gap id or variant" });
      else json(res, { ok: false, reason: "unknown action" }, 404);
    });
  } else { res.writeHead(404); res.end(); }
  return true;
}

// ---- Supervisor cadence: the critic keeps looking. One scene per pass, in rotation. ----
// Each bench exe gets every scene twice at AXIOM_CRITIC_EVERY_MIN (default 10) minutes a pass: a model's reading of
// one picture varies, and the two looks come from different critics. After that the same exe draws the same
// pictures, so the pace drops to one pass an hour until a new exe lands, which starts the rotation over.
// Every third pass a Google model (Neon, on the Antigravity plan) is the critic and the NVIDIA model checks it, at
// most AXIOM_CRITIC_GOOGLE_DAILY (default 4) times a day: that plan's calls are shared with reviews.
const GAME = "minecraft_style_voxel_prototype.exe";
const dueFile = root => path.join(criticDir(root), "critic.json");
const exeMtime = root => { try { return statSync(path.join(root, "target/release-fast", GAME)).mtimeMs; } catch { return 0; } };
const readDue = root => { try { return JSON.parse(readFileSync(dueFile(root), "utf8")); } catch { return {}; } };
const writeDue = (root, due) => { mkdirSync(criticDir(root), { recursive: true }); writeFileSync(dueFile(root), JSON.stringify(due)); };
const everyMs = () => Math.max(2, Number(process.env.AXIOM_CRITIC_EVERY_MIN) || 10) * 60_000;
const googleDaily = () => Math.max(0, Number(process.env.AXIOM_CRITIC_GOOGLE_DAILY ?? 4));
/** Where the rotation stands: the next scene, the wait between passes and which critic takes it. */
function plan(root) {
  const due = readDue(root), exe = exeMtime(root), scenes = criticScenes(root);
  const fresh = exe > (due.exe_mtime ?? 0) + 1000, passes = fresh ? 0 : due.passes ?? 0;
  const index = scenes.length ? (fresh ? 0 : ((due.index ?? -1) + 1) % scenes.length) : 0;
  const googleAt = (due.google ?? []).filter(t => t > Date.now() - 86_400_000);
  const google = passes % 3 === 2 && googleAt.length < googleDaily() && !googleBlocked();
  const wait = fresh ? 0 : passes < scenes.length * 2 ? everyMs() : Math.max(everyMs(), 3_600_000);
  return { due, exe, scenes, passes, index, scene: scenes[index], google, googleAt, wait, nextAt: (due.at ?? 0) + wait };
}
const cadence = root => { const p = plan(root); return { scene: p.scene ?? null, nextAt: p.nextAt, everyMin: Math.round(p.wait / 60_000), critic: p.google ? "google" : "nvidia", passesOnExe: p.passes, scenes: p.scenes.length, waiting: readDue(root).waiting ?? null }; };
// A capture takes the GPU for about twenty seconds. Not while the owner has the game open, unless told otherwise.
const gameOpen = () => new Promise(resolve => {
  if (process.env.AXIOM_CRITIC_WHILE_PLAYING === "1" || process.platform !== "win32") return resolve(false);
  execFile("tasklist", ["/FI", `IMAGENAME eq ${GAME}`, "/FO", "CSV", "/NH"], { windowsHide: true, timeout: 15_000 }, (e, out) => resolve(!e && String(out).includes(GAME)));
});
export function criticDue(root) {
  // Unattended passes run on the free lane only; on a paid lane the owner presses the button.
  // Local vision (Qwen3.8-27B + mmproj via local-llm.mjs) keeps the rotation going when NVIDIA is out or parked.
  if (job || freeLaneBlocked({ images: true }) || (!onNvidia() && openRouterBlocked() === "")) return false;
  const p = plan(root);
  return p.exe > 0 && !!p.scene && Date.now() >= p.nextAt;
}
/** Starts one critic pass in the background. Resolves through `log`; returns false when a job is already running. */
export function startCritic(root, log = () => {}) {
  const p = plan(root);
  if (!p.scene) return false;
  return start("look", p.scene, async () => {
    if (await gameOpen()) {
      // Look again in two minutes; say so once, not on every retry.
      if (!p.due.waiting) say(log, "critic: waiting while a game window is open (a capture would slow it; AXIOM_CRITIC_WHILE_PLAYING=1 looks anyway)");
      writeDue(root, { ...p.due, at: Date.now() - p.wait + 120_000, waiting: Date.now() });
      return { ok: true, quiet: true };
    }
    const r = await critiqueAll({ root, scenes: [p.scene], lane: p.google ? "google" : "nvidia", log: m => say(log, m) });
    writeDue(root, { at: Date.now(), exe_mtime: p.exe, index: p.index, passes: p.passes + 1, google: p.google ? [...p.googleAt, Date.now()] : p.googleAt });
    return r;
  }, log).ok;
}
