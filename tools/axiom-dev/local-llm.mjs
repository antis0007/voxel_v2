// Local model lane: one llama-server on the owner's GPU, used when the hosted lanes are limited, parked or busy.
//
// Owner 2026-12-04: keep the swarm working and reviewing on free NVIDIA or local models when other sources run out.
// The lane is OpenAI-compatible (llama-server /v1), so openrouter-provider.mjs and openrouter-agent.mjs fall back to
// it with the same request bodies. One server at a time: the 4090 cannot hold two of these models.
//
// Profiles (first file found wins; drop new GGUFs in any AXIOM_LOCAL_MODEL_DIRS folder):
//   coder  Qwen3-Coder-Next 80B-A3B (IQ4_XS), experts partly on CPU (--n-cpu-moe), tool calling: swarm writer/spotter
//   fast   Qwen3.6-35B-A3B (Q4_K_M), all in VRAM when it fits: quick reviews and dispatch proposals
//   vision Qwen3.8-27B + mmproj: the only local profile that reads pictures (critic fallback)
//   chat   gemma-4-12B: last resort text model
//
// GPU manners: never starts while the game exe is open; a detached watchdog stops the server when the game opens
// (AXIOM_LOCAL_YIELD=0 keeps it) or after AXIOM_LOCAL_IDLE_MIN (20) minutes without a call.
// State lives in %LOCALAPPDATA%\axiom-dev (not target/, which cleanups wipe).
//
//   node tools/axiom-dev/local-llm.mjs status | start [profile] | stop | models | ask "question" [--profile p] [--image file.png]
import { execFile, execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const GAME = "minecraft_style_voxel_prototype.exe";
export const LOCAL_PORT = Number(process.env.AXIOM_LOCAL_PORT ?? 8089);
export const localBase = () => `http://127.0.0.1:${LOCAL_PORT}/v1`;
const SERVER = () => process.env.AXIOM_LLAMA_SERVER || "D:\\AI\\SillyTavern-runtime\\llama-b11466\\llama-server.exe";
const MODEL_DIRS = () => (process.env.AXIOM_LOCAL_MODEL_DIRS || "D:\\AI\\models;D:\\AI\\SillyTavern-models").split(";").filter(Boolean);
const stateDir = path.join(process.env.LOCALAPPDATA || os.homedir(), "axiom-dev");
const stateFile = path.join(stateDir, "local-llm.json");
const GB = 1024 ** 3;

// layers: block count used to turn "GB that do not fit" into an --n-cpu-moe count (0 = dense, no expert offload).
export const PROFILES = {
  coder: { match: /qwen3[-_.]?coder[-_.]?next.*\.gguf$/i, ctx: 65536, layers: 48, tools: true, use: "writer, spotter, judge" },
  fast: { match: /qwen3\.6[-_]35b[-_]a3b.*\.gguf$/i, ctx: 32768, layers: 40, tools: true, use: "reviews, dispatch proposals" },
  vision: { match: /qwen3\.8[-_]27b.*\.gguf$/i, mmproj: /mmproj.*qwen3\.8[-_]27b.*\.gguf$/i, ctx: 16384, layers: 0, tools: true, use: "critic fallback (images)" },
  chat: { match: /gemma[-_]4[-_]12b.*\.gguf$/i, ctx: 16384, layers: 0, tools: false, use: "last-resort text" },
};
const TEXT_ORDER = ["coder", "fast", "vision", "chat"];

const readState = () => { try { return JSON.parse(readFileSync(stateFile, "utf8")); } catch { return null; } };
const writeState = s => { mkdirSync(stateDir, { recursive: true }); writeFileSync(stateFile, JSON.stringify(s, null, 1)); };
const alive = pid => { if (!pid) return false; try { process.kill(pid, 0); return true; } catch { return false; } };

function ggufs() {
  const out = [];
  const walk = (dir, depth) => {
    let entries; try { entries = readdirSync(dir, { withFileTypes: true }); } catch { return; }
    for (const e of entries) {
      const p = path.join(dir, e.name);
      if (e.isDirectory() && depth < 2) walk(p, depth + 1);
      // Split models: keep only the first shard; llama-server finds the rest.
      else if (e.isFile() && /\.gguf$/i.test(e.name) && !/-0000[2-9]-of-/i.test(e.name)) out.push(p);
    }
  };
  for (const d of MODEL_DIRS()) walk(d, 0);
  return out;
}

/** Which profiles have their files on disk: { name: { model, mmproj, gb } }. */
export function localModels() {
  const files = ggufs(), found = {};
  for (const [name, p] of Object.entries(PROFILES)) {
    const model = files.find(f => p.match.test(path.basename(f)) && !/mmproj/i.test(path.basename(f)));
    if (!model) continue;
    const mmproj = p.mmproj ? files.find(f => p.mmproj.test(path.basename(f))) : undefined;
    if (p.mmproj && !mmproj) continue;
    found[name] = { model, mmproj, gb: statSync(model).size / GB };
  }
  return found;
}

function freeVramGb() {
  try {
    const out = execFileSync("nvidia-smi", ["--query-gpu=memory.free", "--format=csv,noheader,nounits"], { encoding: "utf8", windowsHide: true, timeout: 10_000 });
    return Number(out.trim().split(/\r?\n/)[0]) / 1024;
  } catch { return 0; }
}

export const gameOpen = () => new Promise(resolve => {
  if (process.platform !== "win32") return resolve(false);
  execFile("tasklist", ["/FI", `IMAGENAME eq ${GAME}`, "/FO", "CSV", "/NH"], { windowsHide: true, timeout: 15_000 }, (e, out) => resolve(!e && String(out).includes(GAME)));
});

async function health() {
  try { const r = await fetch(`http://127.0.0.1:${LOCAL_PORT}/health`, { signal: AbortSignal.timeout(3000) }); return r.ok; } catch { return false; }
}

/** Running server (ours or one the owner started on the port), or null. */
export async function localStatus() {
  const s = readState();
  const up = await health();
  if (!up) return { up: false, starting: !!(s?.starting && alive(s.pid)), profile: s?.profile ?? null, models: localModels() };
  return { up: true, profile: s?.profile ?? "external", model: s?.model ?? null, vision: !!s?.mmproj, tools: s ? !!PROFILES[s.profile]?.tools : true,
    pid: s?.pid ?? null, startedAt: s?.startedAt ?? null, lastUsed: s?.lastUsed ?? null, companion: !!s?.companion, base: localBase() };
}

/** Sync guess for supervisors that pick tiers without awaiting: the server answered within the last few minutes. */
export function localLaneReady() {
  const s = readState();
  return !!s && !s.starting && alive(s.pid) && (s.healthyAt ?? 0) > Date.now() - 10 * 60_000;
}

function argsFor(name, files) {
  const p = PROFILES[name];
  const args = ["-m", files.model, "--host", "127.0.0.1", "--port", String(LOCAL_PORT), "-ngl", "99", "-c", String(Number(process.env.AXIOM_LOCAL_CTX ?? p.ctx)),
    "-fa", "on", "-ctk", "q8_0", "-ctv", "q8_0", "--jinja", "--no-webui", "--parallel", "1", "-a", `local/${name}`, "--reasoning-format", "deepseek"];
  if (files.mmproj) args.push("--mmproj", files.mmproj);
  if (p.layers) {
    // Expert offload: keep ~3 GB headroom for KV cache and the desktop; the rest of the experts go to system RAM.
    const forced = process.env.AXIOM_LOCAL_NCPUMOE;
    const over = files.gb + 3 - freeVramGb();
    const n = forced != null ? Number(forced) : over <= 0 ? 0 : Math.min(p.layers, Math.ceil((over / files.gb) * p.layers) + 2);
    if (n > 0) args.push("--n-cpu-moe", String(n));
  }
  return args;
}

/** Start `profile` (or the best text profile on disk). Resolves { ok, profile } once /health answers, or { ok:false, error }.
 * companion: a server a live client (Veyra, a human pairing session) owns. It may start beside the game and the watchdog
 * neither yields it to the game nor stops it when idle (direct HTTP clients never update lastUsed); `stop` ends it. */
export async function startLocal(profile, { waitMs = 6 * 60_000, force = false, companion = false } = {}) {
  const models = localModels();
  const name = profile && profile !== "auto" ? profile : TEXT_ORDER.find(n => models[n]);
  if (!name || !models[name]) return { ok: false, error: `no model on disk for profile ${profile || "auto"} (dirs: ${MODEL_DIRS().join(", ")})` };
  if (!existsSync(SERVER())) return { ok: false, error: `llama-server not found at ${SERVER()} (set AXIOM_LLAMA_SERVER)` };
  if (!force && !companion && await gameOpen()) return { ok: false, error: "game is open; the GPU stays with it (start --force to override)" };
  const s = readState();
  if (s?.profile === name && alive(s.pid) && await health()) {
    if (companion && !s.companion) writeState({ ...s, companion: true });
    return { ok: true, profile: name, already: true };
  }
  if (s?.starting && alive(s.pid) && s.profile === name) return waitHealthy(name, waitMs);
  await stopLocal();
  const args = argsFor(name, models[name]);
  const child = spawn(SERVER(), args, { detached: true, stdio: "ignore", windowsHide: true });
  child.unref();
  const dog = spawn(process.execPath, [fileURLToPath(import.meta.url), "watchdog"], { detached: true, stdio: "ignore", windowsHide: true, env: process.env });
  dog.unref();
  writeState({ pid: child.pid, watchdogPid: dog.pid, profile: name, model: models[name].model, mmproj: models[name].mmproj ?? null, args, startedAt: Date.now(), lastUsed: Date.now(), starting: true, companion });
  return waitHealthy(name, waitMs);
}

async function waitHealthy(name, waitMs) {
  const until = Date.now() + waitMs;
  while (Date.now() < until) {
    const s = readState();
    if (!alive(s?.pid)) return { ok: false, error: `llama-server exited while loading ${name} (try AXIOM_LOCAL_NCPUMOE or a smaller ctx)` };
    if (await health()) { writeState({ ...s, starting: false, healthyAt: Date.now() }); return { ok: true, profile: name }; }
    await new Promise(r => setTimeout(r, 2000));
  }
  return { ok: false, error: `${name} still loading after ${Math.round(waitMs / 1000)} s` };
}

export async function stopLocal() {
  const s = readState();
  if (!s) return { ok: true, was: null };
  for (const pid of [s.pid, s.watchdogPid]) if (alive(pid) && pid !== process.pid) {
    try { execFileSync("taskkill", ["/PID", String(pid), "/T", "/F"], { windowsHide: true, stdio: "ignore" }); } catch { try { process.kill(pid); } catch { /* gone */ } }
  }
  writeState({ ...s, pid: null, watchdogPid: null, starting: false, stoppedAt: Date.now() });
  return { ok: true, was: s.profile };
}

/** Make a server that can serve this need available. Uses what is loaded when it fits, else starts the best match. */
export async function ensureLocal({ images = false, tools = false } = {}) {
  const st = await localStatus();
  const fits = st.up && (!images || st.vision) && (!tools || st.tools);
  if (fits) return { ok: true, profile: st.profile };
  if (process.env.AXIOM_LOCAL_AUTOSTART === "0") return { ok: false, error: st.up ? "loaded model cannot serve this (autostart off)" : "local server down (autostart off)" };
  const models = localModels();
  const name = images ? (models.vision ? "vision" : null) : TEXT_ORDER.find(n => models[n] && (!tools || PROFILES[n].tools));
  if (!name) return { ok: false, error: images ? "no local vision model (needs Qwen3.8-27B + mmproj)" : "no local text model on disk" };
  return startLocal(name);
}

const touch = () => { const s = readState(); if (s) writeState({ ...s, lastUsed: Date.now(), healthyAt: Date.now() }); };

/** Same contract as askOpenRouter: { ok, text, json?, usage, model, backend: "local", ms } or { ok:false, error }. */
export async function askLocal({ system = "", prompt, schema, images = [], maxOutputTokens = 4096, timeoutMs = 600_000, purpose = "ask" }) {
  const started = Date.now();
  const ready = await ensureLocal({ images: images.length > 0 });
  if (!ready.ok) return { ok: false, skipped: ready.error, backend: "local" };
  touch();
  const body = { model: `local/${ready.profile}`, max_tokens: maxOutputTokens, temperature: 0.2,
    messages: [{ role: "system", content: system + (schema ? "\nReply with one JSON object only, matching this JSON schema:\n" + JSON.stringify(schema) : "") },
      { role: "user", content: images.length ? [{ type: "text", text: prompt }, ...images.map(url => ({ type: "image_url", image_url: { url } }))] : prompt }],
    ...(schema ? { response_format: { type: "json_object" } } : {}) };
  try {
    const res = await fetch(localBase() + "/chat/completions", { method: "POST", signal: AbortSignal.timeout(timeoutMs), headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) });
    const json = await res.json().catch(() => ({}));
    if (!res.ok || json.error) throw Error(`HTTP ${res.status}: ${String(json.error?.message ?? "request failed").slice(0, 200)}`);
    const text = json.choices?.[0]?.message?.content ?? "";
    touch();
    const usage = { in: json.usage?.prompt_tokens ?? 0, out: json.usage?.completion_tokens ?? 0 };
    const out = { ok: true, text, usage, usd: 0, model: `local/${ready.profile}`, backend: "local", ms: Date.now() - started, purpose };
    if (!schema) return out;
    const t = text.trim().replace(/^```(?:json)?\s*|\s*```$/g, ""), a = t.indexOf("{"), b = t.lastIndexOf("}");
    try { out.json = JSON.parse(a >= 0 ? t.slice(a, b + 1) : t); } catch { return { ...out, ok: false, error: "reply was not the requested JSON", text: text.slice(0, 500) }; }
    return out;
  } catch (e) { return { ok: false, error: String(e.message ?? e).slice(0, 300), backend: "local", ms: Date.now() - started }; }
}

async function watchdog() {
  const idleMs = Number(process.env.AXIOM_LOCAL_IDLE_MIN ?? 20) * 60_000;
  for (;;) {
    await new Promise(r => setTimeout(r, 60_000));
    const s = readState();
    if (!s || s.watchdogPid !== process.pid || !alive(s.pid)) return;
    if (s.companion) continue;
    if (process.env.AXIOM_LOCAL_YIELD !== "0" && await gameOpen()) { await stopLocal(); return; }
    if (!s.starting && Date.now() - (s.lastUsed ?? 0) > idleMs) { await stopLocal(); return; }
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [cmd = "status", ...rest] = process.argv.slice(2);
  const opt = k => { const i = rest.indexOf("--" + k); return i >= 0 ? rest[i + 1] : undefined; };
  const print = v => console.log(JSON.stringify(v, null, 1));
  if (cmd === "watchdog") await watchdog();
  else if (cmd === "status") print(await localStatus());
  else if (cmd === "models") print(Object.fromEntries(Object.entries(PROFILES).map(([n, p]) => [n, { use: p.use, ...(localModels()[n] ?? { missing: String(p.match) }) }])));
  else if (cmd === "start") print(await startLocal(rest[0] && !rest[0].startsWith("--") ? rest[0] : "auto", { force: rest.includes("--force"), companion: rest.includes("--companion") }));
  else if (cmd === "stop") print(await stopLocal());
  else if (cmd === "ask") {
    const img = opt("image"), profile = opt("profile");
    if (profile) { const r = await startLocal(profile); if (!r.ok) { print(r); process.exit(1); } }
    const images = img ? ["data:image/png;base64," + readFileSync(img).toString("base64")] : [];
    const out = await askLocal({ system: "Answer briefly and concretely.", prompt: rest.filter(a => !a.startsWith("--") && a !== img && a !== profile).join(" "), images });
    print(out.ok ? { model: out.model, ms: out.ms, text: out.text } : out);
  } else { console.error("usage: local-llm.mjs status|models|start [coder|fast|vision|chat] [--force] [--companion]|stop|ask \"q\" [--profile p] [--image f]"); process.exit(2); }
}
