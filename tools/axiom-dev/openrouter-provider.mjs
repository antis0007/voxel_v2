// OpenRouter as a further vendor lane: read-only, no tools, one bounded call per question.
//
// Same contract as google-provider.mjs (askOpenRouter / reviewOpenRouter mirror askGoogle / reviewDiff), so the
// swarm cross-review and second-opinion-cli can fall back to it. Nothing here writes to the tree.
//
// Key: OPENROUTER_API_KEY, else the key the owner already stored for Cline (~/.cline/data/secrets.json,
// owner-approved 2026-12-02). It is read at call time and never copied, logged or written anywhere.
// Models (override with env): AXIOM_OPENROUTER_MODEL (strong, default amazon/ergo-1.0),
// AXIOM_OPENROUTER_MODEL_CHEAP (default deepseek/deepseek-v4.1-flash). Ids are checked against the live list.
//
// Spend discipline: per-day USD cap (AXIOM_OPENROUTER_DAILY_USD, default 5) from the ledger using the live
// per-token prices; a 429/402 parks the lane for an hour and later calls return at once without the network.
import { spawnSync } from "node:child_process";
import { appendFileSync, existsSync, mkdirSync, readFileSync, statSync, unlinkSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { REVIEW_SCHEMA, REVIEW_SYSTEM, trimDiff } from "./google-provider.mjs";
import { askLocal, localLaneReady, localModels } from "./local-llm.mjs";

const root = path.resolve(fileURLToPath(new URL("../..", import.meta.url)));
// NVIDIA's build API (integrate.api.nvidia.com) speaks the same OpenAI-style chat protocol and serves the Nemotron
// models with no per-token charge (rate limited), so it rides this lane: NVIDIA_API_KEY in the environment selects
// it, with its own state folder (model cache, limit, ledger). AXIOM_FREE_LANE=openrouter keeps OpenRouter instead.
// A swarm started from a terminal opened before the key was saved lacks it; read it from the Windows user
// environment once so the free lane (and every child lane, which inherits process.env) still comes up.
if (!process.env.NVIDIA_API_KEY && process.platform === "win32") {
  const out = spawnSync("reg", ["query", "HKCU\\Environment", "/v", "NVIDIA_API_KEY"], { encoding: "utf8", windowsHide: true });
  const v = out.status === 0 ? (out.stdout.match(/NVIDIA_API_KEY\s+REG_(?:EXPAND_)?SZ\s+(.+)/)?.[1] ?? "").trim() : "";
  if (v) process.env.NVIDIA_API_KEY = v;
}
export const onNvidia = () => !!process.env.NVIDIA_API_KEY && process.env.AXIOM_FREE_LANE !== "openrouter";
export const laneName = () => (onNvidia() ? "nvidia" : "openrouter");
// AXIOM_OPENROUTER_FREE=1 keeps the OpenRouter lane on its no-charge (":free") models instead of the paid defaults.
const OPENROUTER_PAID = ["amazon/ergo-1.0", "deepseek/deepseek-v4.1-flash"];
const OPENROUTER_FREE = ["nvidia/nemotron-3-ultra-550b-a55b:free", "google/gemma-4-31b-it:free"];
const DEFAULT_MODELS = () => (onNvidia() ? ["nvidia/nemotron-3-ultra-550b-a55b", "nvidia/nemotron-3.5-lightning-30b-a3b"] : process.env.AXIOM_OPENROUTER_FREE === "1" ? OPENROUTER_FREE : OPENROUTER_PAID);
export const laneModel = () => process.env.AXIOM_OPENROUTER_MODEL || DEFAULT_MODELS()[0];
/** Request fields only OpenRouter understands; NVIDIA rejects unknown ones. */
export const laneExtras = () => (onNvidia() ? {} : { usage: { include: true } });
const stateDir = () => process.env.AXIOM_OPENROUTER_STATE || path.join(root, "target", "axiom-dev", laneName());
const file = name => path.join(stateDir(), name);
const readJson = (name, fallback) => { try { return JSON.parse(readFileSync(file(name), "utf8")); } catch { return fallback; } };
const writeJson = (name, value) => { mkdirSync(stateDir(), { recursive: true }); writeFileSync(file(name), JSON.stringify(value, null, 1)); };
export const laneBase = () => (process.env.AXIOM_OPENROUTER_BASE || (onNvidia() ? "https://integrate.api.nvidia.com/v1" : "https://openrouter.ai/api/v1")).replace(/\/$/, "");
const base = laneBase;
const DAY = 86_400_000;
export const MAX_PROMPT_CHARS = 200_000;
/** Park the free lane after a limit seen outside askOpenRouter (the agent loop), so tier pickers skip it. */
export function parkLane(ms, why) { writeJson("limit.json", { until: Date.now() + ms, why }); }
/** The server's Retry-After (seconds or an HTTP date) in ms, else `fallback`; clamped to 10 s..1 h. */
export function retryAfterMs(res, fallback) {
  const h = res.headers?.get?.("retry-after");
  const ms = !h ? NaN : /^\d+(\.\d+)?$/.test(h.trim()) ? Number(h) * 1000 : Date.parse(h) - Date.now();
  return Number.isFinite(ms) && ms > 0 ? Math.min(Math.max(ms, 10_000), 3_600_000) : fallback;
}

// NVIDIA's free tier answers a second concurrent request to the same model with an instant 429 (seen 2026-12-04:
// 213 ms, while swarm agents and the studio shared nemotron-3-ultra), and several processes share the key. One
// lease file per model serialises those calls across processes. A lease past its expiry (a crashed holder) is
// taken over; a caller that waits longer than maxWaitMs goes ahead unserialised rather than stall its run.
export async function withModelSlot(model, fn, { holdMs = 300_000, maxWaitMs = 180_000, signal } = {}) {
  if (!onNvidia() || !model) return fn();
  const lock = file(`slot-${String(model).replace(/[^\w.-]+/g, "_")}.json`), token = `${process.pid}-${Math.random().toString(36).slice(2)}`;
  const giveUp = Date.now() + maxWaitMs;
  let held = false;
  try { mkdirSync(stateDir(), { recursive: true }); } catch { return fn(); }
  while (!held) {
    try { writeFileSync(lock, JSON.stringify({ token, until: Date.now() + holdMs }), { flag: "wx" }); held = true; break; }
    catch (e) { if (e.code !== "EEXIST") break; }
    let stale = false;
    try {
      const cur = JSON.parse(readFileSync(lock, "utf8"));
      stale = !(cur.until > Date.now());
    } catch { try { stale = statSync(lock).mtimeMs < Date.now() - holdMs; } catch { continue; } } // half-written or just released
    if (stale) { try { unlinkSync(lock); } catch { /* another caller took it over */ } continue; }
    if (Date.now() > giveUp || signal?.aborted) break;
    await new Promise(r => setTimeout(r, 1500 + Math.random() * 1500));
  }
  try { return await fn(); } finally {
    if (held) try { if (JSON.parse(readFileSync(lock, "utf8")).token === token) unlinkSync(lock); } catch { /* already gone */ }
  }
}

export function openRouterKey() {
  return onNvidia() ? process.env.NVIDIA_API_KEY : openRouterAccountKey();
}
/** The OpenRouter key itself, whichever vendor the lane is on (provider-hub.mjs reads the account's credit). */
export function openRouterAccountKey() {
  if (process.env.OPENROUTER_API_KEY) return process.env.OPENROUTER_API_KEY;
  try {
    const secrets = JSON.parse(readFileSync(path.join(os.homedir(), ".cline", "data", "secrets.json"), "utf8"));
    return String(secrets.openRouterApiKey ?? "");
  } catch { return ""; }
}

export async function openRouterModels({ refresh = false } = {}) {
  const cached = readJson("models.json", null);
  const free = process.env.AXIOM_OPENROUTER_FREE === "1";
  if (!refresh && cached?.at > Date.now() - DAY && !!cached.free === free) return cached;
  const res = await fetch(base() + "/models");
  if (!res.ok) throw Error(`model list HTTP ${res.status}`);
  const list = (await res.json()).data ?? [];
  const price = Object.fromEntries(list.map(m => [m.id, { in: Number(m.pricing?.prompt ?? 0), out: Number(m.pricing?.completion ?? 0), tools: (m.supported_parameters ?? []).includes("tools") }]));
  const want = (env, fallback) => { const id = process.env[env] || fallback; return price[id] ? id : ""; };
  const out = { at: Date.now(), free, strong: want("AXIOM_OPENROUTER_MODEL", DEFAULT_MODELS()[0]), cheap: want("AXIOM_OPENROUTER_MODEL_CHEAP", DEFAULT_MODELS()[1]), price };
  writeJson("models.json", out);
  return out;
}

function spentToday() {
  let usd = 0, calls = 0;
  try {
    for (const line of readFileSync(file("ledger.jsonl"), "utf8").trim().split("\n").slice(-4000)) {
      let e; try { e = JSON.parse(line); } catch { continue; }
      if (e.t >= Date.now() - DAY) { usd += e.usd ?? 0; calls++; }
    }
  } catch { /* no calls yet */ }
  return { usd, calls };
}

export function openRouterBlocked() {
  if (!openRouterKey()) return "not configured: set NVIDIA_API_KEY (free Nemotron lane) or OPENROUTER_API_KEY";
  const limit = readJson("limit.json", null);
  if (limit?.until > Date.now()) return `limited until ${new Date(limit.until).toLocaleString()} (${limit.why})`;
  const cap = Number(process.env.AXIOM_OPENROUTER_DAILY_USD ?? 5), used = spentToday();
  if (used.usd >= cap) return `daily spend cap reached ($${used.usd.toFixed(2)}/$${cap})`;
  return "";
}

function parseJsonText(text) {
  const t = String(text ?? "").trim().replace(/^```(?:json)?\s*|\s*```$/g, "");
  try { return JSON.parse(t); } catch { /* fall through to the outermost braces */ }
  const a = t.indexOf("{"), b = t.lastIndexOf("}");
  if (a >= 0 && b > a) try { return JSON.parse(t.slice(a, b + 1)); } catch { /* not JSON */ }
  return null;
}

// Local fallback (owner 2026-12-04: keep working on local models when hosted sources are limited or busy).
// A blocked lane, a 429/5xx or a network failure retries the same question on the local llama-server
// (local-llm.mjs), which starts on demand unless the game is open. AXIOM_LOCAL_FALLBACK=0 turns it off.
const localOn = () => process.env.AXIOM_LOCAL_FALLBACK !== "0";
export function localFallbackOk({ images = false } = {}) {
  if (!localOn()) return false;
  if (localLaneReady()) return true;
  const m = localModels();
  return images ? !!m.vision : Object.keys(m).length > 0;
}
/** Free lane (NVIDIA/OpenRouter) blocked AND no local model to fall back on: "" when a call can still be served. */
export function freeLaneBlocked({ images = false } = {}) {
  const b = openRouterBlocked();
  return b && !localFallbackOk({ images }) ? b : "";
}
const RETRY_LOCAL = /HTTP (?:408|429|5\d\d)|parked|timeout|aborted|fetch failed|ECONN|ENOTFOUND|no usable model/i;

/** `images`: data URLs (or https URLs) sent after the prompt text, for a model that reads pictures. */
export async function askOpenRouter(args) {
  const out = await askHosted(args);
  if (out.ok || !localOn() || args.noLocal || !(out.skipped || RETRY_LOCAL.test(out.error ?? ""))) return out;
  const loc = await askLocal({ system: args.system ?? "", prompt: args.prompt, schema: args.schema, images: args.images ?? [], maxOutputTokens: Math.min(args.maxOutputTokens ?? 4096, 8192), purpose: args.purpose });
  return loc.ok ? { ...loc, fellBackFrom: `${laneName()}: ${out.skipped || out.error}` } : out;
}

async function askHosted({ role = "strong", model: forced, system, prompt, schema, purpose = "ask", maxOutputTokens = 4096, timeoutMs = 240_000, images = [], ignoreLimit = false }) {
  // ignoreLimit: a caller that already waited out a per-minute 429 may try once more before the park expires
  // (spend cap and missing key still apply).
  const parked = openRouterBlocked();
  const blocked = ignoreLimit && /^limited until/.test(parked) ? "" : parked;
  if (blocked) return { ok: false, skipped: blocked };
  if (system.length + prompt.length > MAX_PROMPT_CHARS) return { ok: false, error: `prompt is ${system.length + prompt.length} chars (cap ${MAX_PROMPT_CHARS}); send less` };
  const started = Date.now();
  let model = forced ?? "", usage = { in: 0, out: 0 }, usd = 0, ok = false, error = "", text = "";
  try {
    const models = await openRouterModels();
    model ||= models[role === "cheap" ? "cheap" : "strong"];
    if (!model) throw Error("no usable model; set AXIOM_OPENROUTER_MODEL to an id on openrouter.ai/models");
    const body = { model, max_tokens: maxOutputTokens, temperature: 0, ...laneExtras(),
      messages: [{ role: "system", content: system + (schema ? "\nReply with one JSON object only, matching this JSON schema:\n" + JSON.stringify(schema) : "") }, { role: "user", content: images.length ? [{ type: "text", text: prompt }, ...images.map(url => ({ type: "image_url", image_url: { url } }))] : prompt }],
      ...(schema ? { response_format: { type: "json_object" } } : {}) };
    const signal = AbortSignal.timeout(timeoutMs);
    const { res, json } = await withModelSlot(model, async () => {
      const res = await fetch(base() + "/chat/completions", { method: "POST", signal,
        headers: { Authorization: "Bearer " + openRouterKey(), "Content-Type": "application/json", "X-Title": "Axiom dev tools" }, body: JSON.stringify(body) });
      return { res, json: res.status === 429 || res.status === 402 ? {} : await res.json().catch(() => ({})) };
    }, { holdMs: timeoutMs + 10_000, signal });
    if (res.status === 429 || res.status === 402) {
      // NVIDIA's limit is requests per minute, so it clears in minutes; a paid lane out of credit stays parked longer.
      writeJson("limit.json", { until: Date.now() + retryAfterMs(res, onNvidia() ? 180_000 : 3_600_000), why: `HTTP ${res.status}` });
      throw Error(`HTTP ${res.status}: lane parked`);
    }
    if (!res.ok || json.error) throw Error(`HTTP ${res.status}: ${String(json.error?.message ?? "request failed").slice(0, 200)}`);
    text = json.choices?.[0]?.message?.content ?? "";
    usage = { in: json.usage?.prompt_tokens ?? 0, out: json.usage?.completion_tokens ?? 0 };
    const p = models.price[model];
    usd = Number(json.usage?.cost ?? (p ? usage.in * p.in + usage.out * p.out : 0));
    ok = true;
  } catch (e) { error = String(e.message ?? e).slice(0, 400); }
  const ms = Date.now() - started;
  try { mkdirSync(stateDir(), { recursive: true }); appendFileSync(file("ledger.jsonl"), JSON.stringify({ t: started, model, purpose, ...usage, usd, ms, ok, ...(error ? { error: error.slice(0, 120) } : {}) }) + "\n"); } catch { /* best effort */ }
  if (!ok) return { ok: false, error, backend: "openrouter", model, ms };
  const json = schema ? parseJsonText(text) : null;
  if (schema && !json) return { ok: false, error: "reply was not the requested JSON", text: text.slice(0, 500), backend: "openrouter", model, ms, usage };
  return { ok: true, json, text, usage, usd, model, backend: "openrouter", ms };
}

export async function reviewOpenRouter({ title = "", diff, purpose = "review", role = "strong", model }) {
  const trimmed = trimDiff(diff, 120_000, 30_000);
  if (!trimmed.diff) return { ok: false, skipped: "no reviewable diff" };
  const prompt = `Change: ${String(title).replace(/\s+/g, " ").slice(0, 400) || "(untitled)"}\n${trimmed.dropped ? `(${trimmed.dropped} of ${trimmed.files} file diffs omitted for size or type)\n` : ""}\n${trimmed.diff}`;
  const out = await askOpenRouter({ role, model, system: REVIEW_SYSTEM, prompt, schema: REVIEW_SCHEMA, purpose, maxOutputTokens: 6000 });
  if (!out.ok) return out;
  const findings = (Array.isArray(out.json.findings) ? out.json.findings : []).slice(0, 6);
  return { ok: true, verdict: ["pass", "concern", "block"].includes(out.json.verdict) ? out.json.verdict : "concern", findings, usage: out.usage, model: out.model, backend: "openrouter", ms: out.ms };
}

export function openRouterStatus() {
  return { key: !!openRouterKey(), keySource: process.env.OPENROUTER_API_KEY ? "env" : existsSync(path.join(os.homedir(), ".cline", "data", "secrets.json")) ? "cline" : "none",
    blocked: openRouterBlocked() || null, today: spentToday(), capUsd: Number(process.env.AXIOM_OPENROUTER_DAILY_USD ?? 5), state: path.relative(root, stateDir()).replaceAll("\\", "/") };
}
