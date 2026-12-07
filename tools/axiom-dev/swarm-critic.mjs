// Gap critic: looks at the rendered picture and the measured numbers the way an outside reviewer would, holds
// them against a written craft bar (look/craft-bar.json: what the best sandbox games do, per dimension), and
// keeps a list of the gaps it finds. Before this, every swarm finding came from reading code; nothing ever looked
// at a frame, so flaws a stranger sees in one second (flat ground, a seam in the distance) were never work.
//
// Three parts, all usable from critic-cli.mjs and from the supervisor:
//   critique   one still -> three views (whole frame, near crop, far crop at native pixels) -> a vision model
//              scores each dimension and lists flaws -> a second model checks each flaw is really in the picture
//              -> merged into findings.json under a stable key, so the same flaw is one finding across runs.
//   perfGaps   stage times from the perf feeder against the budgets in the craft bar. No model.
//   bakeoff    for one look finding: a model reads the shaders and writes N different techniques; one agent per
//              technique edits its own copy of the shader folder; the same exe captures each copy through
//              VOXEL_SHADER_DEV_DIR (no rebuild); the picture rules and a blind paired judgement rank them.
//              Nothing touches the tree until the owner adopts a variant.
//
// The models run on the free lane (NVIDIA_API_KEY) or OpenRouter; see openrouter-provider.mjs. A model's opinion
// of a look is a lead, not a verdict: the owner rules on every look from the stills on the board.
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { runOpenRouterAgent } from "./openrouter-agent.mjs";
import { askGoogle, googleBlocked } from "./google-provider.mjs";
import { askLocal, localModels } from "./local-llm.mjs";
import { askOpenRouter, freeLaneBlocked, onNvidia, openRouterBlocked } from "./openrouter-provider.mjs";
import { hash8 } from "./swarm-guard.mjs";

const SHADER_DIR = "crates/app/src/shaders";
const EXE = "target/release-fast/minecraft_style_voxel_prototype.exe";
export const criticDir = root => path.join(root, "target", "axiom-dev", "swarm", "critic");
const storeFile = root => path.join(criticDir(root), "findings.json");
const readJson = (file, fallback) => { try { return JSON.parse(readFileSync(file, "utf8")); } catch { return fallback; } };
const one = (text, n = 400) => String(text ?? "").replace(/\s+/g, " ").trim().slice(0, n);
const slug = text => String(text ?? "").toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 48);

export const loadBar = root => readJson(path.join(root, "tools/axiom-dev/look/craft-bar.json"), { style: [], dimensions: [], perf: { budgets: [] } });
export function loadStore(root) {
  const s = readJson(storeFile(root), {});
  return { findings: s.findings ?? {}, scores: s.scores ?? [], runs: s.runs ?? [] };
}
function saveStore(root, store) {
  mkdirSync(criticDir(root), { recursive: true });
  store.scores = store.scores.slice(-600); store.runs = store.runs.slice(-200);
  writeFileSync(storeFile(root), JSON.stringify(store, null, 1));
}
/** Vision models, critic first then checker. Different models on purpose: a flaw both see is likelier real. */
export const criticModels = () => [
  process.env.AXIOM_CRITIC_MODEL || (onNvidia() ? "nvidia/nemotron-3.5-super-vl-120b-a12b" : undefined),
  process.env.AXIOM_CRITIC_CHECK_MODEL || (onNvidia() ? "nvidia/nemotron-3-nano-omni-30b-a3b-reasoning" : undefined),
];

function run(cmd, args, { cwd, env, timeoutMs = 300_000 } = {}) {
  return new Promise(resolve => {
    let out = "", err = "", done = false;
    const finish = code => { if (!done) { done = true; clearTimeout(timer); resolve({ code, out, err }); } };
    let child;
    try { child = spawn(cmd, args, { cwd, env, windowsHide: true, stdio: ["ignore", "pipe", "pipe"] }); } catch (e) { return resolve({ code: -1, out, err: String(e.message) }); }
    const timer = setTimeout(() => { try { child.kill(); } catch { /* gone */ } finish(-2); }, timeoutMs);
    child.stdout.setEncoding("utf8").on("data", c => { if (out.length < 2 << 20) out += c; });
    child.stderr.setEncoding("utf8").on("data", c => { err = (err + c).slice(-4000); });
    child.on("error", e => { err += e.message; finish(-1); });
    child.on("close", finish);
  });
}

// ---- Views. A vision model shrinks what it is sent, so one whole frame hides exactly the fine-scale flaws the
// owner cares about. It gets the whole frame for composition plus two crops at native pixels.
const VIEWS_PY = `
import sys
from PIL import Image
im = Image.open(sys.argv[1]).convert("RGB"); out = sys.argv[2]; w, h = im.size
(im.resize((1280, round(1280 * h / w)), Image.LANCZOS) if w > 1280 else im).save(out + "-full.jpg", quality=90)
cw, ch = min(w, 800), min(h, 450)
im.crop(((w - cw) // 2, h - ch, (w + cw) // 2, h)).save(out + "-near.jpg", quality=93)
im.crop(((w - cw) // 2, (h - ch) // 2, (w + cw) // 2, (h + ch) // 2)).save(out + "-far.jpg", quality=93)
`;
const dataUrl = file => `data:image/${/\.png$/i.test(file) ? "png" : "jpeg"};base64,` + readFileSync(file).toString("base64");
async function views(image, outBase) {
  const r = await run("python", ["-I", "-c", VIEWS_PY, image, outBase]);
  if (r.code !== 0) throw Error("could not cut the views: " + one(r.err, 200));
  return ["full", "near", "far"].map(v => `${outBase}-${v}.jpg`);
}
/** Up to two owner-supplied reference pictures for a dimension (assets/source/reference/bar/<id>/). */
function referenceImages(root, dims) {
  const out = [];
  for (const d of dims) {
    const dir = path.join(root, "assets/source/reference/bar", d.id);
    let names = []; try { names = readdirSync(dir).filter(n => /\.(png|jpe?g)$/i.test(n)).sort(); } catch { /* none */ }
    for (const n of names.slice(0, 2)) if (out.length < 2 && statSync(path.join(dir, n)).size < 3 << 20) out.push({ dim: d.id, file: path.join(dir, n) });
  }
  return out;
}

// ---- Critique ----
const CRITIC_SYSTEM = "You are an art and rendering reviewer for a game studio. You look at a screenshot and report only what is plainly visible in it, located and specific. You never pad a list and never repeat generic advice. You are harsh and exact: you grade the picture as a paying player would against shipped games, never on effort or promise, and you do not soften a flaw. You still say so when a picture meets the bar.";
const CRITIC_SCHEMA = { type: "object", properties: {
  scores: { type: "array", items: { type: "object", properties: { dim: { type: "string" }, score: { type: "number" }, why: { type: "string" } } } },
  findings: { type: "array", items: { type: "object", properties: { key: { type: "string" }, dim: { type: "string" }, view: { type: "string" }, region: { type: "string" },
    sees: { type: "string" }, bar: { type: "string" }, gap: { type: "string" }, severity: { type: "integer" }, confidence: { type: "number" } } } } } };

export function critiquePrompt({ bar, dims, scene, known = [], refs = [] }) {
  return `These pictures are one frame from Axiom, a voxel sandbox game in development, captured at a fixed benchmark camera (scene "${scene}"). Picture 1 is the whole frame. Picture 2 is the bottom-centre of the same frame at native pixels (the ground near the player). Picture 3 is the centre of the same frame at native pixels (middle distance and horizon).${refs.length ? ` The ${refs.length} picture(s) after that are reference shots from other games, showing the level of craft to reach for: ${refs.map(r => r.dim).join(", ")}. Compare craft, not style.` : ""}

Your job: find where this frame falls short of the best sandbox games of 2026, so an engineer can fix it. The owner already knows the game is unfinished; what helps is a short list of the specific, visible flaws a stranger would notice first, each one located in the picture.

HOUSE STYLE (not flaws; never report these or ask to change them)
${bar.style.map(s => "- " + s).join("\n")}
- The first-person hand and held item are part of the capture.

JUDGE ONLY THESE DIMENSIONS. For each: what the bar is, and what falling short usually looks like.
${dims.map(d => `[${d.id}] ${d.name}. THE BAR: ${d.bar} (Seen in: ${d.seen_in.join(", ")}.) FALLING SHORT LOOKS LIKE: ${d.tells.join("; ")}.`).join("\n")}
${known.length ? `\nFLAWS REPORTED ON EARLIER FRAMES OF THIS SCENE. If one is still visible, report it again under the SAME key so it is tracked as one flaw; if it is no longer visible, leave it out.\n${known.map(k => `- ${k.key} [${k.dim}]: ${k.sees}`).join("\n")}\n` : ""}
HOW TO WORK
1. Look at picture 1 for composition, depth, light and colour. Look at picture 2 for ground, texture, contact shadow and aliasing. Look at picture 3 for distance, haze, seams and silhouettes.
2. For each dimension give a score from 0 to 10 against its bar (10 = indistinguishable in craft from the named games, 5 = a competent indie game, 2 = prototype) and one sentence on why. Do not be generous: 7 or more means a stranger would mistake this frame for one of the named games in that respect. If a dimension cannot be judged from this frame (no water in view, say), leave it out.
3. Report at most 6 flaws, the most noticeable first. A flaw must be something you can point at: say which picture and where in it. If you cannot point at it, do not report it. Fewer, certain flaws beat a full list.

EACH FLAW
- key: two to four lowercase words joined by hyphens naming the flaw itself, stable across frames ("flat-shadow-ambient", "far-terrain-seam"). Not the fix.
- dim: one of the dimension ids above.
- view: "full", "near" or "far" (the picture that shows it best). region: where in that picture ("lower left", "centre, on the roof", "horizon, right third").
- sees: what a viewer sees there, in plain words, one sentence. Describe the picture, not the cause.
- bar: what a top game would show in that same spot, one sentence.
- gap: the most likely rendering or content cause, as a technique an engineer would recognise (for example "ambient term has no directional occlusion", "one detail texture octave, no macro variation", "no ground-cover instances beyond 30 m"), one sentence. Say "unsure" if you cannot tell.
- severity: 5 = the first thing a stranger notices, 3 = noticed within ten seconds, 1 = only on close inspection.
- confidence: 0 to 1 that the flaw is really in the picture and not a compression or capture artefact.`;
}
const CHECK_SCHEMA = { type: "object", properties: { checks: { type: "array", items: { type: "object", properties: { key: { type: "string" }, visible: { type: "string" }, note: { type: "string" } } } } } };
const JUROR_ROLES = [
  { id: "rendering-engineer", system: "You are a graphics/rendering engineer verifying visual bugs in game screenshots (LOD seams, z-fighting, UV stretching, AO blotches, shader artifacts). Be strictly factual: only say 'yes' if the artifact is plainly visible at the named spot." },
  { id: "art-director", system: "You are a game art director checking whether reported visual flaws genuinely hurt readability, silhouette, lighting, or material craft compared to top sandbox games. Say 'yes' only if it is plainly visible and visually jarring." },
  { id: "local-vision", system: "You are an independent QA reviewer inspecting a game screenshot at native pixels. Verify whether each claimed visual flaw is truly present at the exact region named." },
];
const checkPrompt = (findings, roleHint = "") => `${roleHint ? roleHint + "\n\n" : ""}Another reviewer listed flaws in this game frame (picture 1 the whole frame, picture 2 its bottom-centre at native pixels, picture 3 its centre at native pixels). Reviewers often report things that are not actually there. For each claim below, look at the place it names and answer whether a careful viewer can plainly see it.

${findings.map(f => `- key ${f.key}: in the "${f.view}" picture, ${f.region}: ${f.sees}`).join("\n")}

Reply with one check per key. visible: "yes" (plainly there), "no" (not there, or the description is wrong), or "unsure". note: under 15 words on what is actually at that place.`;

/** Run a multi-agent visual jury across available vision lanes (NVIDIA, Google, and local vision model) to decide by consensus. */
async function runVisualJury({ found, shots, google, critic, checker, log }) {
  const shotUrls = shots.map(dataUrl);
  const tasks = [];
  // Juror 1: NVIDIA vision checker (rendering-engineer perspective)
  if (!openRouterBlocked()) {
    tasks.push(askOpenRouter({
      model: google ? critic : checker, role: "cheap", system: JUROR_ROLES[0].system,
      prompt: checkPrompt(found), schema: CHECK_SCHEMA, images: shotUrls, purpose: "critic-jury-render", maxOutputTokens: 6000, timeoutMs: 300_000,
    }).then(r => ({ juror: "rendering-engineer", model: r.model || checker, res: r })));
  }
  // Juror 2: Google vision (art-director perspective) when Google wasn't the primary critic and is unblocked
  if (!google && !googleBlocked()) {
    tasks.push(askGoogle({
      role: "cheap", system: JUROR_ROLES[1].system, prompt: checkPrompt(found),
      schema: CHECK_SCHEMA, images: shots, purpose: "critic-jury-art", maxOutputTokens: 6000, timeoutMs: 300_000,
    }).then(r => ({ juror: "art-director", model: r.model || "google", res: r })));
  }
  // Juror 3: Local vision model (Qwen3.8-27B) when available on disk
  if (localModels().vision) {
    tasks.push(askLocal({
      profile: "vision", system: JUROR_ROLES[2].system, prompt: checkPrompt(found),
      schema: CHECK_SCHEMA, images: shots, purpose: "critic-jury-local", maxOutputTokens: 4000, timeoutMs: 240_000,
    }).then(r => ({ juror: "local-vision", model: r.model || "local/vision", res: r })));
  }
  if (!tasks.length) return { checked: false, votesByKey: new Map() };
  const settled = await Promise.allSettled(tasks);
  const okJurors = settled.filter(s => s.status === "fulfilled" && s.value?.res?.ok).map(s => s.value);
  if (!okJurors.length) {
    log("critic: visual jury unavailable; findings kept unchecked");
    return { checked: false, votesByKey: new Map() };
  }
  const votesByKey = new Map();
  for (const f of found) votesByKey.set(f.key, { yes: 0, no: 0, unsure: 0, total: 0, jurors: [] });
  for (const { juror, model, res } of okJurors) {
    const byKey = new Map((res.json?.checks ?? []).map(c => [slug(c.key), c]));
    for (const f of found) {
      const c = byKey.get(f.key);
      if (!c) continue;
      const v = String(c.visible ?? "").toLowerCase();
      const bucket = votesByKey.get(f.key);
      bucket.total++;
      if (v === "yes") bucket.yes++;
      else if (v === "no") bucket.no++;
      else bucket.unsure++;
      bucket.jurors.push({ juror, model, visible: v, note: one(c.note, 100) });
    }
  }
  log(`critic: visual jury completed (${okJurors.map(j => j.juror).join(", ")})`);
  return { checked: true, votesByKey };
}

const SEVERITY = n => Math.max(1, Math.min(5, Math.round(Number(n) || 1)));
/**
 * Critique one still. Returns { ok, scene, added, updated, rejected, findings, scores } or { ok: false, error }.
 * `dims`: dimension ids to judge (default: the dimensions whose `scenes` list this scene; all when none do).
 */
export async function critique({ root, image, scene = "", dims, verify = true, lane = "nvidia", log = () => {} }) {
  const bar = loadBar(root), store = loadStore(root);
  scene ||= path.basename(image).replace(/\.\w+$/, "");
  const want = dims?.length ? bar.dimensions.filter(d => dims.includes(d.id)) : bar.dimensions.filter(d => d.scenes?.includes(scene));
  const judged = want.length ? want : bar.dimensions.filter(d => d.route === "swarm");
  // lane "google": a Google model (Neon, through google-provider.mjs) is the critic and the NVIDIA vision model checks it.
  const google = lane === "google";
  const blocked = google ? googleBlocked() : freeLaneBlocked({ images: true });
  if (blocked) return { ok: false, error: "no vision lane: " + blocked };
  const stills = path.join(criticDir(root), "stills");
  mkdirSync(stills, { recursive: true });
  const kept = path.join(stills, slug(scene) + path.extname(image).toLowerCase());
  if (path.resolve(image) !== path.resolve(kept)) copyFileSync(image, kept);
  let shots;
  try { shots = await views(kept, path.join(stills, slug(scene))); } catch (e) { return { ok: false, error: e.message }; }
  const refs = referenceImages(root, judged);
  const known = Object.values(store.findings).filter(f => f.kind === "look" && f.scene === scene && f.status === "open" && judged.some(d => d.id === f.dim)).slice(0, 14);
  const [critic, checker] = criticModels();
  const files = [...shots, ...refs.map(r => r.file)], images = files.map(dataUrl);
  log(`critic: ${scene}, ${judged.length} dimension(s), ${refs.length} reference picture(s), ${google ? "Google" : "NVIDIA"} critic`);
  const asked = { system: CRITIC_SYSTEM, prompt: critiquePrompt({ bar, dims: judged, scene, known, refs }), schema: CRITIC_SCHEMA, purpose: "critic", maxOutputTokens: 9000, timeoutMs: 300_000 };
  const out = google ? await askGoogle({ ...asked, role: "strong", images: files }) : await askOpenRouter({ ...asked, model: critic, images });
  if (!out.ok) return { ok: false, error: out.error || out.skipped || "critic gave no reply" };
  const dimIds = new Set(judged.map(d => d.id));
  let found = (Array.isArray(out.json.findings) ? out.json.findings : []).filter(f => f && dimIds.has(f.dim) && slug(f.key) && one(f.sees).length > 12).slice(0, 6)
    .map(f => ({ ...f, key: slug(f.key), view: ["full", "near", "far"].includes(f.view) ? f.view : "full", severity: SEVERITY(f.severity), confidence: Math.max(0, Math.min(1, Number(f.confidence) || 0.5)) }));
  // Multi-agent visual jury: independent vision models/perspectives vote on whether each flaw is plainly visible.
  let rejected = 0;
  if (verify && found.length) {
    const jury = await runVisualJury({ found, shots, google, critic, checker, log });
    if (jury.checked) {
      found = found.map(f => {
        const v = jury.votesByKey.get(f.key) ?? { yes: 0, no: 0, unsure: 0, total: 0, jurors: [] };
        const consensus = !v.total ? "unchecked"
          : v.yes === v.total ? "unanimous"
          : v.yes > v.no ? "majority"
          : v.no > v.yes ? "rejected"
          : "split";
        const verified = consensus === "unanimous" || consensus === "majority" ? true : consensus === "rejected" ? false : null;
        return { ...f, verified, consensus, votes: v };
      });
      rejected = found.filter(f => f.verified === false).length;
      found = found.filter(f => f.verified !== false);
    }
  }
  const now = Date.now(), seenKeys = new Set();
  let added = 0, updated = 0;
  for (const f of found) {
    const d = judged.find(x => x.id === f.dim), id = "G" + hash8(`${f.dim}:${f.key}`);
    seenKeys.add(id);
    const prev = store.findings[id];
    store.findings[id] = { id, kind: "look", key: f.key, dim: f.dim, priority: d.priority ?? null, route: d.route ?? "main", scene, image: path.relative(root, kept).replaceAll("\\", "/"),
      view: f.view, region: one(f.region, 80), sees: one(f.sees), bar: one(f.bar), gap: one(f.gap), severity: f.severity, confidence: f.confidence, verified: f.verified ?? null, consensus: f.consensus ?? (f.verified ? "majority" : "unchecked"), votes: f.votes ?? null, model: out.model,
      first: prev?.first ?? now, last: now, seen: (prev?.seen ?? 0) + 1, missed: 0, status: prev && prev.status !== "gone" ? prev.status : "open", note: prev?.note ?? "", bake: prev?.bake ?? null };
    prev ? updated++ : added++;
  }
  // A flaw the critic stops reporting is not proof of a fix; two misses in a row marks it gone, and it reopens if seen again.
  for (const f of known) if (!seenKeys.has(f.id)) { const g = store.findings[f.id]; g.missed = (g.missed ?? 0) + 1; if (g.missed >= 2) g.status = "gone"; }
  const scores = (Array.isArray(out.json.scores) ? out.json.scores : []).filter(s => dimIds.has(s?.dim) && Number.isFinite(Number(s.score)))
    .map(s => ({ at: now, scene, dim: s.dim, score: Math.max(0, Math.min(10, Number(s.score))), why: one(s.why, 200) }));
  store.scores.push(...scores);
  store.runs.push({ at: now, scene, model: out.model, dims: [...dimIds], found: found.length, added, rejected, ms: out.ms });
  saveStore(root, store);
  log(`critic: ${scene}: ${found.length} flaw(s) (${added} new, ${rejected} dropped by the second opinion)`);
  return { ok: true, scene, added, updated, rejected, findings: found, scores, model: out.model };
}

// ---- Perf gaps: measured stage times against the craft bar's budgets. ----
export function perfGaps({ root }) {
  const bar = loadBar(root), store = loadStore(root), now = Date.now();
  const last = readJson(path.join(root, "target/axiom-dev/swarm/perf-feed.json"), {}).last ?? {};
  let added = 0, updated = 0; const live = new Set();
  // One gap per stage, not per stage and scene: the worst scene leads and the others are listed with it.
  for (const b of bar.perf?.budgets ?? []) {
    const match = new RegExp(b.match);
    const over = Object.entries(last).filter(([key, v]) => match.test(key) && Number.isFinite(v?.ms) && v.ms / b.budget_ms >= 1.25).sort((x, y) => y[1].ms - x[1].ms);
    if (!over.length) continue;
    const [key, v] = over[0], [stage, scene] = key.split("@"), ratio = v.ms / b.budget_ms, id = "G" + hash8("perf:" + b.id);
    live.add(id);
    const c = v.counters ?? {}, prev = store.findings[id], rows = [...new Set(over.map(([, x]) => x.row).filter(r => r && r !== "none"))];
    store.findings[id] = { id, kind: "perf", key: "over-budget-" + b.id, dim: "perf", priority: b.priority, route: "swarm", scene, image: null, view: "", region: "",
      sees: `${stage} takes ${v.ms.toFixed(2)} ms in ${scene}, ${ratio.toFixed(1)} times its budget${c.tris ? ` (${c.tris.toLocaleString("en-US")} triangles, ${c.draws} draws)` : ""}.${over.length > 1 ? ` Also over in ${over.slice(1).map(([k, x]) => `${k.split("@")[1]} (${x.ms.toFixed(2)} ms)`).join(", ")}.` : ""}`,
      bar: `${b.budget_ms} ms. ${b.why}`, gap: rows.length ? `Open perf row(s) on this stage: ${rows.join(", ")}.` : "No open row covers this stage.",
      severity: ratio >= 8 ? 5 : ratio >= 4 ? 4 : ratio >= 2 ? 3 : 2, confidence: 1, verified: true, model: "measured", ms: v.ms, budget_ms: b.budget_ms, rev: v.rev ?? "",
      first: prev?.first ?? now, last: now, seen: (prev?.seen ?? 0) + 1, missed: 0, status: prev && prev.status !== "gone" ? prev.status : "open", note: prev?.note ?? "", bake: null };
    prev ? updated++ : added++;
  }
  // A stage back under budget is a measured fix; a gap from an older budget table is dropped.
  if (Object.keys(last).length) for (const f of Object.values(store.findings)) if (f.kind === "perf" && !live.has(f.id)) { if (/^over-budget-/.test(f.key)) { if (f.status === "open") f.status = "gone"; } else delete store.findings[f.id]; }
  saveStore(root, store);
  return { ok: true, added, updated, over: live.size };
}

// ---- What the lead and the board read ----
const rank = f => f.severity * (f.consensus === "unanimous" ? 1.4 : f.verified ? 1.25 : 1) * (0.5 + f.confidence / 2) + Math.min(f.seen, 4) * 0.15;
export function openFindings(root, { priority, kind, route, limit = 50 } = {}) {
  return Object.values(loadStore(root).findings)
    .filter(f => (f.status === "open" || f.status === "bakeoff") && (!priority || f.priority === priority) && (!kind || f.kind === kind) && (!route || f.route === route))
    .sort((a, b) => rank(b) - rank(a)).slice(0, limit);
}
/** Findings for one owner priority, as a block for the spotter's and the lead's prompt. Empty string when none. */
export function findingsBlock(root, priority, limit = 5) {
  const list = openFindings(root, { priority, route: "swarm", limit });
  if (!list.length) return "";
  const bar = loadBar(root);
  return list.map(f => {
    const d = bar.dimensions.find(x => x.id === f.dim);
    const voteTag = f.votes?.total ? ` [jury ${f.votes.yes}/${f.votes.total} ${f.consensus}]` : "";
    return `- [${f.id}]${voteTag} severity ${f.severity}/5${f.kind === "look" ? `, scene ${f.scene}, ${f.view} view, ${f.region}` : ""}: ${f.sees}${f.kind === "look" ? ` A top game shows: ${f.bar} Likely cause (a guess from the picture, check it in the code): ${f.gap}` : ` Budget: ${f.bar} ${f.gap}`}${d?.paths?.length ? ` Start in: ${d.paths.join(", ")}.` : ""}`;
  }).join("\n");
}
/** Owner verdict from the board or the CLI. */
export function setFinding(root, id, { status, note } = {}) {
  const store = loadStore(root), f = store.findings[id];
  if (!f) return { ok: false, reason: "unknown finding " + id };
  if (status !== undefined) { if (!["open", "dismissed", "fixed"].includes(status)) return { ok: false, reason: "status must be open, dismissed or fixed" }; f.status = status; }
  if (note !== undefined) f.note = one(note, 300);
  f.ruled = Date.now();
  saveStore(root, store);
  return { ok: true, finding: f };
}
/** Latest score per dimension with the one before it, for the board's trend. */
export function scoreboard(root) {
  const bar = loadBar(root), { scores } = loadStore(root);
  return bar.dimensions.map(d => {
    const mine = scores.filter(s => s.dim === d.id), latestAt = mine.at(-1)?.at ?? 0;
    const round = at => { const set = mine.filter(s => Math.abs(s.at - at) < 30 * 60_000); return set.length ? set.reduce((a, s) => a + s.score, 0) / set.length : null; };
    const before = mine.filter(s => s.at < latestAt - 30 * 60_000).at(-1)?.at;
    return { id: d.id, name: d.name, priority: d.priority, route: d.route, score: latestAt ? round(latestAt) : null, previous: before ? round(before) : null, why: mine.at(-1)?.why ?? "", at: latestAt,
      history: mine.slice(-40).map(s => [s.at, s.score]) };
  });
}

// ---- Capture with the bench exe (same command lines as scripts/frame_bench.py; one copy of the scene table). ----
const ownScenes = root => Object.fromEntries(Object.entries(loadBar(root).critic_scenes ?? {}).filter(([, v]) => Array.isArray(v?.args)).map(([k, v]) => [k, v.args]));
let sceneTable = null;
async function sceneArgs(root) {
  if (sceneTable) return sceneTable;
  const own = ownScenes(root);
  const py = "import importlib.util,json,sys\nspec=importlib.util.spec_from_file_location('frame_bench',sys.argv[1]);m=importlib.util.module_from_spec(spec);sys.modules['frame_bench']=m;spec.loader.exec_module(m);print(json.dumps(m.scene_args()))";
  const r = await run("python", ["-I", "-c", py, path.join(root, "scripts/frame_bench.py")]);
  try { sceneTable = { ...JSON.parse(r.out), ...own }; } catch { throw Error("cannot read the scene table: " + one(r.err, 160)); }
  return sceneTable;
}
/** One still of a bench scene. `devDir` swaps shader sources (VOXEL_SHADER_DEV_DIR). Resolves { ok, metrics, error }. */
export async function captureScene({ root, scene, out, devDir, seconds = 11, exe = path.join(root, EXE) }) {
  if (!existsSync(exe)) return { ok: false, error: `no bench exe at ${EXE}; the perf feeder builds it (or: cargo build --profile release-fast -p app)` };
  const table = await sceneArgs(root);
  if (!table[scene]) return { ok: false, error: `unknown scene ${scene}; scenes: ${Object.keys(table).join(", ")}` };
  const scratch = mkdtempSync(path.join(os.tmpdir(), "critic-cap-"));
  try {
    const env = { ...process.env, VOXEL_SAVE_DIR: scratch, VOXEL_CAPTURE_DIR: scratch };
    if (devDir) env.VOXEL_SHADER_DEV_DIR = devDir; else delete env.VOXEL_SHADER_DEV_DIR;
    const r = await run(exe, [...table[scene], `--benchmark-duration=${seconds}`, "--benchmark-capture-frames"], { cwd: root, env, timeoutMs: 240_000 });
    const shots = readdirSync(scratch).filter(n => /^bench-\d+\.png$/.test(n)).sort();
    const metrics = {};
    for (const line of r.out.split(/\r?\n/)) if (line.startsWith("[benchmark] ")) for (const m of line.matchAll(/(\w+)=("?)(-?[\d.]+)\2(?=\s|$)/g)) metrics[m[1]] = Number(m[3]);
    if (!shots.length) {
      const why = (r.out + "\n" + r.err).split(/\r?\n/).filter(l => /error|panic|mismatch|invalid|wgsl|naga|failed/i.test(l)).slice(-8).join("\n");
      return { ok: false, error: one(why || (r.code === -2 ? "no exit within 240 s" : "the engine wrote no capture"), 1500), metrics };
    }
    mkdirSync(path.dirname(out), { recursive: true });
    copyFileSync(path.join(scratch, shots.includes("bench-002.png") ? "bench-002.png" : shots.at(-1)), out);
    return { ok: true, metrics };
  } finally { try { rmSync(scratch, { recursive: true, force: true }); } catch { /* windows may hold a handle briefly */ } }
}
/** Capture every scene the craft bar names and critique each; then refresh the perf gaps. */
/** Every scene the critic looks at: the bench scenes the dimensions name, then the critic's own poses (craft-bar.json critic_scenes). */
export const criticScenes = root => [...new Set([...loadBar(root).dimensions.flatMap(d => d.scenes ?? []), ...Object.keys(ownScenes(root))])];
export async function critiqueAll({ root, scenes, lane, log = () => {} }) {
  const names = scenes?.length ? scenes : criticScenes(root);
  const results = [];
  for (const scene of names) {
    const out = path.join(criticDir(root), "stills", slug(scene) + ".png");
    const cap = await captureScene({ root, scene, out });
    if (!cap.ok) { log(`critic: ${scene} not captured: ${one(cap.error, 140)}`); results.push({ ok: false, scene, error: cap.error }); continue; }
    results.push(await critique({ root, image: out, scene, lane, log }));
  }
  const perf = perfGaps({ root });
  return { ok: results.some(r => r.ok), results, perf };
}

// ---- Bake-off: several techniques for one look finding, built as shader variants, judged on the same camera. ----
const sha = file => createHash("sha1").update(readFileSync(file)).digest("hex");
const shaderFiles = dir => readdirSync(dir).filter(n => n.endsWith(".wgsl")).sort();
const bakeDir = (root, id) => path.join(criticDir(root), "bake", id);
const APPROACH_SYSTEM = "You are a senior rendering engineer. You read shader code closely before proposing anything, and every proposal names the function it changes.";
function approachesPrompt({ f, bar, n }) {
  const d = bar.dimensions.find(x => x.id === f.dim);
  return `A reviewer compared a frame of Axiom (a Rust + wgpu voxel game) with the best sandbox games and reported this flaw:

WHAT A VIEWER SEES (scene ${f.scene}, ${f.view} view, ${f.region}): ${f.sees}
WHAT A TOP GAME SHOWS THERE: ${f.bar}
THE REVIEWER'S GUESS AT THE CAUSE (from the picture only; it may be wrong): ${f.gap}
THE BAR FOR THIS DIMENSION: ${d?.bar ?? ""}

You are in a folder holding the game's WGSL shaders under shaders/. Work out from the code what actually causes the flaw, then design ${n} DIFFERENT ways to fix it in the shaders alone. They will each be built by a separate engineer and compared on the same camera, and the best one ships. The point of building several is to learn which technique wins, so they must differ in technique, not in a constant: for a flat ambient term, "screen-space occlusion from depth", "occlusion derived from the voxel neighbourhood already in the vertex data" and "a sky-visibility term bent by the surface normal" are three techniques; "radius 2" and "radius 3" are one.

HOW TO WORK (read-only tools: search, read_file, list_dir; about 15 lookups)
1. search shaders/ for the terms the flaw involves${d?.paths?.length ? ` (the reviewer's map says to start in ${d.paths.filter(p => p.endsWith(".wgsl")).map(p => "shaders/" + path.basename(p)).join(", ") || "shaders/world_shader.wgsl"})` : ""}. Read the functions that compute the term, 120 lines at a time.
2. Find what inputs are already available at that point (normals, depth, per-vertex data, uniforms, textures bound). A variant can only use what the shader already has: it cannot add a binding, a uniform field, a vertex attribute or a render pass, because the Rust side is fixed.
3. Write the ${n} approaches. Each must be buildable by editing WGSL function bodies only.

RULES EVERY APPROACH KEEPS (the owner rejects anything else)
${bar.style.map(s => "- " + s).join("\n")}
- No change to struct layouts, bindings, entry-point signatures or file names.
- The added cost stays small: no loops over more than about 8 taps per pixel.

YOUR REPLY: one JSON object, nothing else:
{"cause": "<what in the code produces the flaw: file, function, and the statement>", "approaches": [{"name": "<3-5 words>", "technique": "<the technique in one sentence>", "file": "shaders/<file>.wgsl", "function": "<fn name>", "order": "<the work order for the builder: which function, what the code does today (quote the statement), and the new code written out or described precisely enough to type, under 1200 characters>", "risk": "<what could look wrong, one sentence>"}]}`;
}
const BUILD_SYSTEM = "You are a shader engineer making one precise change. You read the code you are about to edit, edit only what the order names, and stop.";
const buildPrompt = ({ f, a, bar }) => `You are in a private copy of the WGSL shaders of Axiom, a Rust + wgpu voxel game (folder shaders/). Make ONE change, described below. Your copy will be loaded by the real game and photographed from a fixed camera next to other engineers' variants of the same fix; the best picture ships.

THE FLAW BEING FIXED (scene ${f.scene}, ${f.view} view, ${f.region}): ${f.sees}
WHAT A TOP GAME SHOWS THERE: ${f.bar}

YOUR TECHNIQUE: ${a.name}. ${a.technique}
WORK ORDER: ${a.order}
KNOWN RISK TO AVOID: ${a.risk}

HOW TO WORK
1. read_file the function named in the order (${a.file}${a.function ? ", fn " + a.function : ""}) and whatever it calls that you need. Do not edit before reading.
2. Make the change with edit_file. Edit function bodies only. You cannot add or change a binding, a uniform or vertex struct field, an entry-point signature or a file name: the Rust side is fixed and the shader would fail to load.
3. Call run_check once. It loads your shaders in the real engine and returns "ok" or the compile error. Fix errors and check again, at most three times.
4. Reply with two sentences: what you changed and what a viewer should see differently.

RULES (the owner rejects anything else)
${bar.style.map(s => "- " + s).join("\n")}
- Keep the effect subtle enough to be right, strong enough to see: a viewer flipping between before and after should notice it within two seconds in the region named above, and nothing else in the frame should change.`;
const JUDGE_SCHEMA = { type: "object", properties: { better: { type: "string" }, margin: { type: "integer" }, addresses: { type: "boolean" }, new_flaws: { type: "array", items: { type: "string" } }, why: { type: "string" } } };
const judgePrompt = f => `Pictures 1 and 2 are the same game frame rendered two ways (A = picture 1, B = picture 2). Pictures 3 and 4 are the ${f.view === "far" ? "centre" : "bottom-centre"} of A and of B at native pixels. One of them is an attempt to fix this flaw:

THE FLAW (${f.view} view, ${f.region}): ${f.sees}
WHAT A TOP GAME SHOWS THERE: ${f.bar}

Compare them only on that flaw and on anything the attempt broke. Rules that count as broken: posterised or banded shading, blown-out or crushed exposure, a shift in overall colour or sky hue, new noise, new seams.
Reply: better: "A", "B" or "same" (which picture has less of the flaw). margin: 0 (cannot tell) to 3 (obvious at a glance). addresses: true if the better picture really reduces the flaw named above rather than just differing. new_flaws: anything visibly worse in the better picture than in the other (empty if none). why: one sentence.`;

/**
 * Run a bake-off for one look finding. Resolves the report (also written to bake/<id>/report.json).
 * Shader-only: variants are loaded through VOXEL_SHADER_DEV_DIR by the existing bench exe.
 */
export async function bakeoff({ root, id, variants = 3, log = () => {} }) {
  const bar = loadBar(root), store = loadStore(root), f = store.findings[id];
  if (!f) return { ok: false, error: "unknown finding " + id };
  if (f.kind !== "look") return { ok: false, error: "a bake-off compares pictures; perf findings go to the lead as measured rows" };
  const blocked = freeLaneBlocked({ images: true });
  if (blocked) return { ok: false, error: "no model lane: " + blocked };
  const dir = bakeDir(root, id), base = path.join(dir, "base");
  rmSync(dir, { recursive: true, force: true });
  mkdirSync(path.join(base, "shaders"), { recursive: true });
  // Peers edit shaders live: every variant derives from one snapshot, and the snapshot is the "before".
  cpSync(path.join(root, SHADER_DIR), path.join(base, "shaders"), { recursive: true });
  const baseSha = Object.fromEntries(shaderFiles(path.join(base, "shaders")).map(n => [n, sha(path.join(base, "shaders", n))]));
  const report = { id, at: Date.now(), finding: { key: f.key, dim: f.dim, scene: f.scene, view: f.view, region: f.region, sees: f.sees, bar: f.bar }, baseSha, cause: "", variants: [], winner: null };
  const save = () => writeFileSync(path.join(dir, "report.json"), JSON.stringify(report, null, 1));
  log(`bake-off ${id}: capturing the before picture (${f.scene})`);
  const before = await captureScene({ root, scene: f.scene, out: path.join(dir, "base.png"), devDir: base });
  if (!before.ok) { report.error = "the snapshot of the tree's shaders does not load in the bench exe (rebuild it, or a peer's shader edit is mid-way): " + before.error; save(); return { ok: false, error: report.error }; }
  report.base = { metrics: pickMetrics(before.metrics) };
  log(`bake-off ${id}: reading the shaders for ${variants} different techniques`);
  const plan = await runOpenRouterAgent({ system: APPROACH_SYSTEM, prompt: approachesPrompt({ f, bar, n: variants }), root: base, readOnly: true, maxTurns: 30, timeoutMs: 15 * 60_000 });
  const parsed = parseJson(plan.text);
  const approaches = (Array.isArray(parsed?.approaches) ? parsed.approaches : []).filter(a => a?.name && a?.order && /^shaders\/[\w.-]+\.wgsl$/.test(String(a.file ?? ""))).slice(0, variants);
  report.cause = one(parsed?.cause, 500);
  if (!approaches.length) { report.error = "the planner gave no usable approach: " + one(plan.error || plan.text, 300); save(); return { ok: false, error: report.error }; }
  const [judgeModel] = criticModels();
  for (const [i, a] of approaches.entries()) {
    const name = "v" + (i + 1), vdir = path.join(dir, name);
    cpSync(base, vdir, { recursive: true });
    const v = { name, approach: { name: one(a.name, 60), technique: one(a.technique, 300), file: a.file, function: one(a.function, 80), order: one(a.order, 1400), risk: one(a.risk, 200) }, files: [], ok: false };
    report.variants.push(v);
    log(`bake-off ${id}: ${name} "${v.approach.name}" building`);
    const runCheck = async () => { const c = await captureScene({ root, scene: f.scene, out: path.join(dir, name + "-check.png"), devDir: vdir, seconds: 4 }); return c.ok ? "ok: the shaders load and a frame was drawn" : "the engine did not draw a frame with your shaders:\n" + c.error; };
    const built = await runOpenRouterAgent({ system: BUILD_SYSTEM, prompt: buildPrompt({ f, a: v.approach, bar }), root: vdir, runCheck, maxTurns: 40, timeoutMs: 25 * 60_000,
      isProtected: rel => !/^shaders\/[\w.-]+\.wgsl$/.test(rel) });
    v.said = one(built.text, 400); v.turns = built.turns;
    v.files = shaderFiles(path.join(vdir, "shaders")).filter(n => sha(path.join(vdir, "shaders", n)) !== baseSha[n]);
    if (!v.files.length) { v.error = "no shader was changed" + (built.error ? ": " + one(built.error, 160) : ""); save(); continue; }
    const cap = await captureScene({ root, scene: f.scene, out: path.join(dir, name + ".png"), devDir: vdir });
    if (!cap.ok) { v.error = "does not load: " + one(cap.error, 300); save(); continue; }
    v.metrics = pickMetrics(cap.metrics);
    // The owner's hard picture rules as numbers (exposure, banding, hue), against the before picture.
    const rules = await run("python", ["-I", path.join(root, "tools/axiom-dev/look-measures.py"), path.join(dir, name + ".png"), "--before", path.join(dir, "base.png"), "--json"]);
    const m = parseJson(rules.out)?.[0] ?? null;
    v.rules = m ? { pass: !!m.pass, exposure: !!m.exposure?.pass, banding: !!m.banding?.pass, hue: !!m.hue?.pass, change: m.change?.mean ?? null, changed_share: m.change?.frac ?? null } : null;
    // Blind paired judgement: order is random so the model cannot favour "the new one".
    const flip = Math.random() < 0.5, pair = flip ? [name, "base"] : ["base", name];
    try {
      const crops = [];
      for (const p of pair) crops.push(await views(path.join(dir, p + ".png"), path.join(dir, p)));
      const pick = f.view === "far" ? 2 : 1;
      const j = await askOpenRouter({ model: judgeModel, system: CRITIC_SYSTEM, prompt: judgePrompt(f), schema: JUDGE_SCHEMA, images: [crops[0][0], crops[1][0], crops[0][pick], crops[1][pick]].map(dataUrl), purpose: "bake-judge", maxOutputTokens: 6000, timeoutMs: 300_000 });
      if (j.ok) {
        const won = j.json.better === "same" ? "same" : (j.json.better === "A") === flip ? "variant" : "base";
        v.judge = { won, margin: Math.max(0, Math.min(3, Number(j.json.margin) || 0)), addresses: !!j.json.addresses, new_flaws: (j.json.new_flaws ?? []).map(x => one(x, 120)).slice(0, 4), why: one(j.json.why, 240) };
      } else v.judge = { error: one(j.error || j.skipped, 160) };
    } catch (e) { v.judge = { error: one(e.message, 160) }; }
    v.ok = true;
    // Score: the judge's margin when the variant won and fixes the named flaw; rule breaks and new flaws count against.
    const frameCost = (v.metrics.p50_frame_ms ?? 0) - (report.base.metrics.p50_frame_ms ?? 0);
    v.score = (v.judge?.won === "variant" ? v.judge.margin * (v.judge.addresses ? 1 : 0.4) : v.judge?.won === "base" ? -v.judge.margin : 0)
      - (v.rules && !v.rules.pass ? 2 : 0) - (v.judge?.new_flaws?.length ?? 0) * 0.5 - Math.max(0, frameCost) * 0.5;
    v.frame_cost_ms = Number(frameCost.toFixed(3));
    save();
    log(`bake-off ${id}: ${name} score ${v.score.toFixed(1)} (judge: ${v.judge?.won ?? "none"}${v.rules && !v.rules.pass ? ", breaks a picture rule" : ""})`);
  }
  const ranked = report.variants.filter(v => v.ok).sort((a, b) => b.score - a.score);
  report.winner = ranked[0] && ranked[0].score > 0 ? ranked[0].name : null;
  report.done = Date.now();
  save();
  const s2 = loadStore(root);
  if (s2.findings[id]) { s2.findings[id].bake = { at: report.done, winner: report.winner, variants: report.variants.length }; s2.findings[id].status = "bakeoff"; saveStore(root, s2); }
  log(`bake-off ${id}: ${report.winner ? "leading variant " + report.winner : "no variant beat the before picture"}; the owner rules from the stills`);
  return { ok: true, report };
}
const pickMetrics = m => Object.fromEntries(Object.entries(m ?? {}).filter(([k]) => /^p(50|95|99)_frame_ms$|terrain.*ms|gpu_.*ms/.test(k)).slice(0, 12));
function parseJson(text) {
  const t = String(text ?? "").trim().replace(/^```(?:json)?\s*|\s*```$/g, "");
  try { return JSON.parse(t); } catch { /* fall through */ }
  for (const [open, close] of [["{", "}"], ["[", "]"]]) { const a = t.indexOf(open), b = t.lastIndexOf(close); if (a >= 0 && b > a) try { return JSON.parse(t.slice(a, b + 1)); } catch { /* next */ } }
  return null;
}
export const bakeReport = (root, id) => readJson(path.join(bakeDir(root, id), "report.json"), null);
/**
 * Copy a variant's changed shaders into the tree. The owner's action, after ruling on the stills. Refused when a
 * tree file changed since the snapshot (a peer edited it): the variant's diff no longer applies cleanly.
 */
export function adopt({ root, id, variant }) {
  const report = bakeReport(root, id), v = report?.variants.find(x => x.name === variant);
  if (!v?.ok) return { ok: false, reason: `no built variant ${variant} for ${id}` };
  const moved = v.files.filter(n => sha(path.join(root, SHADER_DIR, n)) !== report.baseSha[n]);
  if (moved.length) return { ok: false, reason: `the tree's ${moved.join(", ")} changed since the bake-off snapshot; run the bake-off again` };
  for (const n of v.files) copyFileSync(path.join(bakeDir(root, id), variant, "shaders", n), path.join(root, SHADER_DIR, n));
  const store = loadStore(root);
  if (store.findings[id]) { store.findings[id].status = "fixed"; store.findings[id].note = `adopted ${variant}: ${v.approach.name}`; store.findings[id].ruled = Date.now(); saveStore(root, store); }
  return { ok: true, files: v.files.map(n => `${SHADER_DIR}/${n}`), approach: v.approach.name };
}

// ---- Brief: one gap written up as a prompt a main-session agent can be handed as is. ----
/** For gaps the swarm may not build (interface, models, identity) and for any gap the owner wants done by hand. */
export function briefFor(root, id) {
  const f = loadStore(root).findings[id];
  if (!f) return "";
  const bar = loadBar(root), d = bar.dimensions.find(x => x.id === f.dim);
  const look = f.kind === "look";
  return `Close one gap between Axiom and the best sandbox games of 2026. Gap ${f.id} (${d?.name ?? "performance"}${f.priority ? ", serves " + f.priority + " in tools/axiom-dev/OWNER_PRIORITIES.md" : ""}).

What is wrong today
${look ? `In the still ${f.image} (scene ${f.scene}; the ${f.view} view, ${f.region}): ${f.sees}` : f.sees}
${look ? `A second model ${f.verified ? "confirmed it is visible" : "did not confirm it"}; it has been reported on ${f.seen} critic run(s). Open the still and look before doing anything: the critic is a lead, not a verdict.` : `Measured by the perf feeder at ${f.rev || "the last bench"}; reproduce it with python -I scripts/frame_bench.py ${f.scene} before changing anything.`}

What good looks like
${look ? `${f.bar}\nThe bar for this dimension: ${d?.bar ?? ""}\nGames that show it: ${(d?.seen_in ?? []).join(", ")}. They set the level of craft, not the look: Axiom keeps its own direction.` : f.bar}

Where to start
${look ? `The critic's guess at the cause, from the picture alone: ${f.gap}` : f.gap}
${d?.paths?.length ? `Likely files: ${d.paths.join(", ")}.` : ""}
Find the real cause in the code first and say what it is in one sentence. If the guess is wrong, say so and follow the code.

How to work
1. Consider at least three different techniques, not three settings of one. For each: what it costs a frame, what it could break, why it might be the best. Pick one and say why the others lost.
2. Make the smallest change that a viewer flipping between before and after notices within two seconds.
3. ${look ? `Prove it with a before and after still from the same camera (scene ${f.scene}: python -I scripts/look_check.py check ${f.scene}), and run python -I tools/axiom-dev/look-measures.py after.png --before before.png for the exposure, banding and hue rules.` : `Prove it with the same bench before and after, interleaved, best of each side; report the stage time both ways.`}
4. Report what changed, the two numbers or the two stills, and what is still short of the bar.

Rules the owner holds
${bar.style.map(s => "- " + s).join("\n")}
- It lands on by default. No new environment switches, no unwrap or expect outside tests, no new dependencies, no content tables in Rust.
- Host shader structs and WGSL layouts are one contract (.claude/rules/render.md).${f.dim === "ui" ? "\n- Player-visible text follows crates/app/src/egui_ui/UI_RULES.md; no new lore or proper nouns without the owner." : ""}
- Do not run cargo fmt. Do not add or run tests unless asked.`;
}
