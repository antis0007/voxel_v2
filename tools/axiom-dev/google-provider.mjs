// Google models as the second vendor: read-only, no tools, one bounded call per question.
//
// Roles: "strong" (second-opinion review of a diff, design critique) and "cheap" (lookups over text the
// caller already retrieved). Nothing here writes to the tree. Callers: second-opinion-cli.mjs and the swarm's
// --cross-review stage. agyPath() is also used by the swarm's Google writer lane (swarm.mjs --provider), which
// spawns the CLI itself so it can give the agent a tool allow-list; it does not go through askGoogle().
//
// Backends (AXIOM_GOOGLE_BACKEND=api|agy|auto, default auto):
// - api: the Gemini API with GEMINI_API_KEY or GOOGLE_API_KEY. Model ids are resolved from the live model
//   list (cached a day) unless AXIOM_GOOGLE_MODEL / AXIOM_GOOGLE_MODEL_CHEAP name them, so no id is guessed.
// - agy: the Antigravity CLI on a subscription login (AXIOM_AGY_PATH, else `agy` on PATH), run headless.
//   Its quota is unpublished and shared with interactive use, so the default daily cap is small. Verified
//   2026-11-26 on agy 1.5.18: the reply is {status, response, usage}. Every call carries about 10k input tokens
//   of the CLI's own agent prompt, so batch questions into one call. Models come from `agy models` (cached a
//   day): Neon medium for "strong", Hydrogen low for "cheap". Sign in once by running `agy` with no arguments.
//
// Token discipline: the instruction prefix is byte-identical across calls (implicit prefix caching), prompts
// are capped, output is a small JSON schema, and a 429 is never retried: the provider is parked until its
// stated reset and every later call returns at once without touching the network.
import { spawn, spawnSync } from "node:child_process";
import { appendFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { providerLimitText } from "./parity-provider.mjs";

const root = path.resolve(fileURLToPath(new URL("../..", import.meta.url)));
const stateDir = () => process.env.AXIOM_GOOGLE_STATE || path.join(root, "target", "axiom-dev", "google");
const file = name => path.join(stateDir(), name);
const readJson = (name, fallback) => { try { return JSON.parse(readFileSync(file(name), "utf8")); } catch { return fallback; } };
const writeJson = (name, value) => { mkdirSync(stateDir(), { recursive: true }); writeFileSync(file(name), JSON.stringify(value, null, 1)); };
const apiBase = () => (process.env.AXIOM_GOOGLE_API_BASE || "https://generativelanguage.googleapis.com/v1beta").replace(/\/$/, "");
const apiKey = () => process.env.GEMINI_API_KEY || process.env.GOOGLE_API_KEY || "";

export const MAX_PROMPT_CHARS = 60_000;
const AGY_PROMPT_CHARS = 24_000; // the prompt travels as one argument; Windows caps a command line at 32,767
const DAY = 86_400_000, WINDOW = 5 * 3_600_000;

export function agyPath() {
  if (process.env.AXIOM_AGY_PATH) return existsSync(process.env.AXIOM_AGY_PATH) ? process.env.AXIOM_AGY_PATH : "";
  const found = spawnSync(process.platform === "win32" ? "where" : "which", ["agy"], { encoding: "utf8", windowsHide: true });
  return found.status === 0 ? found.stdout.split(/\r?\n/)[0].trim() : "";
}

export function googleBackend() {
  const want = (process.env.AXIOM_GOOGLE_BACKEND || "auto").toLowerCase();
  if (want === "api") return apiKey() ? "api" : "";
  if (want === "agy") return agyPath() ? "agy" : "";
  return apiKey() ? "api" : agyPath() ? "agy" : "";
}

// ---- usage ledger and caps ----
function today() {
  let calls = 0, tokens = 0, windowCalls = 0;
  let lines = [];
  try { lines = readFileSync(file("ledger.jsonl"), "utf8").trim().split("\n"); } catch { /* no calls yet */ }
  const since = Date.now() - DAY;
  for (const line of lines.slice(-2000)) {
    let e; try { e = JSON.parse(line); } catch { continue; }
    if (e.t >= since) { calls++; tokens += (e.in ?? 0) + (e.out ?? 0); if (e.t >= Date.now() - WINDOW) windowCalls++; }
  }
  return { calls, tokens, windowCalls };
}
function caps(backend) {
  return { calls: Number(process.env.AXIOM_GOOGLE_DAILY_CALLS ?? (backend === "agy" ? 12 : 200)),
    // Measured 2026-11-26 on a Pro login: the quota ran out after 5 small calls and reset 5 hours after the first.
    windowCalls: Number(process.env.AXIOM_GOOGLE_WINDOW_CALLS ?? (backend === "agy" ? 3 : 200)),
    tokens: Number(process.env.AXIOM_GOOGLE_DAILY_TOKENS ?? 2_000_000) };
}
function park(until, why) { writeJson("limit.json", { until, why: String(why).slice(0, 300) }); }
// Reset time from the provider's own words; without one, a fixed wait (subscription lockouts publish no counter).
function resetFrom(text, headerSeconds, fallbackMs) {
  if (Number.isFinite(headerSeconds) && headerSeconds > 0) return Date.now() + headerSeconds * 1000;
  const delay = String(text).match(/retry(?:Delay| in| after)["\s:]*"?(\d+(?:\.\d+)?)\s*(s|m|h)/i);
  if (delay) return Date.now() + Number(delay[1]) * { s: 1000, m: 60_000, h: 3_600_000 }[delay[2].toLowerCase()];
  // Antigravity: "Resets in 42m22s" / "Resets in 4h3m".
  const span = String(text).match(/resets? in\s+(?:(\d+)h)?\s*(?:(\d+)m)?\s*(?:(\d+)s)?/i);
  if (span && (span[1] || span[2] || span[3])) return Date.now() + ((Number(span[1] ?? 0) * 60 + Number(span[2] ?? 0)) * 60 + Number(span[3] ?? 0) + 60) * 1000;
  return Date.now() + fallbackMs;
}

// Why a call cannot run right now, or "" when it can. No network.
export function googleBlocked() {
  const backend = googleBackend();
  if (!backend) return "not configured: set GEMINI_API_KEY (api) or install the Antigravity CLI / set AXIOM_AGY_PATH (agy)";
  const limit = readJson("limit.json", null);
  if (limit?.until > Date.now()) return `limited until ${new Date(limit.until).toLocaleString()} (${limit.why})`;
  const used = today(), cap = caps(backend);
  if (used.calls >= cap.calls) return `daily call cap reached (${used.calls}/${cap.calls})`;
  if (used.windowCalls >= cap.windowCalls) return `call cap for this 5-hour window reached (${used.windowCalls}/${cap.windowCalls})`;
  if (used.tokens >= cap.tokens) return `daily token cap reached (${used.tokens}/${cap.tokens})`;
  return "";
}

// ---- model resolution (api) ----
const NOT_TEXT = /tts|image|vision|embedding|live|audio|computer|robotics|gemma|aqa|learnlm/;
function rank(name) {
  const version = Number(name.match(/gemini-(\d+(?:\.\d+)?)/)?.[1] ?? 0);
  return [version, /preview|exp/.test(name) ? 0 : 1, -name.length];
}
function pick(names, pattern) {
  return names.filter(n => pattern.test(n) && !NOT_TEXT.test(n))
    .sort((a, b) => { const x = rank(a), y = rank(b); return y[0] - x[0] || y[1] - x[1] || y[2] - x[2]; })[0] ?? "";
}
export async function googleModels({ refresh = false } = {}) {
  const pinned = { strong: process.env.AXIOM_GOOGLE_MODEL || "", cheap: process.env.AXIOM_GOOGLE_MODEL_CHEAP || "" };
  if (googleBackend() === "agy") {
    const cached = readJson("agy-models.json", null);
    let ids = !refresh && cached?.at > Date.now() - DAY ? cached.ids : null;
    if (!ids && !(pinned.strong && pinned.cheap)) {
      const out = spawnSync(agyPath(), ["models"], { encoding: "utf8", windowsHide: true, timeout: 60_000 });
      const text = (out.stdout ?? "") + (out.stderr ?? "");
      if (/sign in/i.test(text)) throw Error("Antigravity CLI is not signed in: run agy with no arguments once");
      ids = text.split(/\r?\n/).map(l => l.split("\t")[0].trim()).filter(id => /^gemini-[\w.-]+$/.test(id));
      if (ids.length) writeJson("agy-models.json", { at: Date.now(), ids });
    }
    ids ??= [];
    const first = (...patterns) => { for (const p of patterns) { const hit = ids.find(id => p.test(id)); if (hit) return hit; } return ""; };
    return { strong: pinned.strong || first(/neon-medium$/, /neon/, /pro/), cheap: pinned.cheap || first(/hydrogen-low$/, /hydrogen/, /flash-low$/, /flash/),
      source: pinned.strong && pinned.cheap ? "pinned" : "agy models", listed: ids.length };
  }
  if (googleBackend() !== "api") return { ...pinned, source: "pinned" };
  const cached = readJson("models.json", null);
  let names = !refresh && cached?.at > Date.now() - DAY ? cached.names : null;
  if (!names && !(pinned.strong && pinned.cheap)) {
    const reply = await fetch(apiBase() + "/models?pageSize=200", { headers: { "x-goog-api-key": apiKey() }, signal: AbortSignal.timeout(20_000) });
    if (!reply.ok) throw Error(`model list failed: HTTP ${reply.status} ${(await reply.text()).slice(0, 200)}`);
    names = ((await reply.json()).models ?? []).filter(m => (m.supportedGenerationMethods ?? []).includes("generateContent"))
      .map(m => String(m.name).replace(/^models\//, ""));
    writeJson("models.json", { at: Date.now(), names });
  }
  names ??= [];
  const strong = pinned.strong || pick(names, /^gemini-[\d.]+-pro/);
  const cheap = pinned.cheap || pick(names, /^gemini-[\d.]+-flash-lite/) || pick(names, /^gemini-[\d.]+-flash/) || strong;
  return { strong, cheap, source: pinned.strong && pinned.cheap ? "pinned" : "live list", listed: names.length };
}

// ---- one call ----
function parseJsonText(text) {
  const s = String(text ?? "").trim().replace(/^```(?:json)?\s*|\s*```$/g, "");
  try { return JSON.parse(s); } catch { /* fall through to the outermost object */ }
  const a = s.indexOf("{"), b = s.lastIndexOf("}");
  if (a >= 0 && b > a) try { return JSON.parse(s.slice(a, b + 1)); } catch { /* not JSON */ }
  return null;
}

async function callApi({ model, system, prompt, schema, maxOutputTokens, timeoutMs }) {
  const body = { systemInstruction: { parts: [{ text: system }] }, contents: [{ role: "user", parts: [{ text: prompt }] }],
    generationConfig: { temperature: 0.2, maxOutputTokens, ...(schema ? { responseMimeType: "application/json", responseSchema: schema } : {}) } };
  const reply = await fetch(`${apiBase()}/models/${encodeURIComponent(model)}:generateContent`, { method: "POST",
    headers: { "x-goog-api-key": apiKey(), "content-type": "application/json" }, body: JSON.stringify(body), signal: AbortSignal.timeout(timeoutMs) });
  const raw = await reply.text();
  if (reply.status === 429) {
    park(resetFrom(raw, Number(reply.headers.get("retry-after")), 3_600_000), "HTTP 429 from the Gemini API");
    throw Error("HTTP 429: Google rate limit; not retried");
  }
  if (!reply.ok) throw Error(`HTTP ${reply.status}: ${raw.slice(0, 300)}`);
  const data = JSON.parse(raw), candidate = data.candidates?.[0], u = data.usageMetadata ?? {};
  const text = (candidate?.content?.parts ?? []).filter(p => !p.thought).map(p => p.text ?? "").join("");
  const usage = { in: u.promptTokenCount ?? 0, out: (u.candidatesTokenCount ?? 0) + (u.thoughtsTokenCount ?? 0), cached: u.cachedContentTokenCount ?? 0 };
  if (!text.trim()) throw Object.assign(Error(`empty reply (finish: ${candidate?.finishReason ?? data.promptFeedback?.blockReason ?? "unknown"})`), { usage });
  return { text, usage };
}

function callAgy({ model, system, prompt, schema, timeoutMs }) {
  return new Promise((resolve, reject) => {
    const whole = `${system}\n\n${prompt}`;
    if (whole.length > AGY_PROMPT_CHARS) return reject(Error(`prompt is ${whole.length} chars; the agy backend takes at most ${AGY_PROMPT_CHARS}`));
    // Plan mode is the CLI's read-only mode; the sandbox and the empty working directory are the second guard.
    const args = ["-p", whole, "--output-format", "json", "--mode", "plan", "--sandbox", "--print-timeout", Math.ceil(timeoutMs / 1000) + "s"];
    // Not --json-schema: on 1.5.18 the model then reaches for a command tool to emit the object, headless mode
    // denies it and the response comes back empty. The schema goes in the prompt and the reply is parsed as text.
    if (schema) args[1] = `${whole}\n\nReply with one JSON object and nothing else (no tools, no code fence, no prose). It must match this JSON schema:\n${JSON.stringify(schema)}`;
    if (model) args.push("--model", model);
    // An empty scratch directory as cwd: the CLI is an agent, and it gets no tree to read or edit.
    const cwd = file("agy-cwd"); mkdirSync(cwd, { recursive: true });
    const child = spawn(agyPath(), args, { cwd, windowsHide: true, stdio: ["ignore", "pipe", "pipe"] });
    let out = "", err = "";
    const kill = setTimeout(() => child.kill(), timeoutMs + 15_000);
    child.stdout.setEncoding("utf8").on("data", c => { out = (out + c).slice(-400_000); });
    child.stderr.setEncoding("utf8").on("data", c => { err = (err + c).slice(-2000); });
    child.once("error", e => { clearTimeout(kill); reject(e); });
    child.once("close", code => {
      clearTimeout(kill);
      if (providerLimitText.test(out.slice(-2000) + err) || /quota reached|resource.?exhausted|locked out/i.test(out.slice(-2000) + err)) {
        park(resetFrom(out.slice(-2000) + err, NaN, 6 * 3_600_000), "Antigravity CLI reported a usage limit");
        return reject(Error("usage limit: Antigravity quota; not retried"));
      }
      if (code !== 0) return reject(Error(`agy exited with ${code}: ${(err || out).trim().slice(-300)}`));
      const envelope = parseJsonText(out);
      if (envelope?.status && envelope.status !== "SUCCESS") return reject(Error(`agy status ${envelope.status}: ${String(envelope.error ?? envelope.response ?? "").slice(0, 200)}`));
      const inner = envelope?.structured_output ?? envelope?.response ?? envelope?.result ?? envelope?.text ?? envelope?.output;
      const text = typeof inner === "string" ? inner : inner ? JSON.stringify(inner) : envelope ? JSON.stringify(envelope) : out;
      const u = envelope?.usage ?? envelope?.stats ?? {};
      resolve({ text, usage: { in: u.input_tokens ?? Math.ceil(whole.length / 4), out: (u.output_tokens ?? Math.ceil(text.length / 4)) + (u.thinking_tokens ?? 0), cached: u.cache_read_tokens ?? 0, ...(u.input_tokens ? {} : { estimated: true }) } });
    });
  });
}

// One question. Returns { ok, json, text, usage, model, backend, ms } or { ok: false, skipped | error }.
// Never throws: a second opinion that is unavailable must not stop the caller's work.
export async function askGoogle({ role = "strong", system, prompt, schema, purpose = "ask", maxOutputTokens = 4096, timeoutMs = 180_000 }) {
  const blocked = googleBlocked();
  if (blocked) return { ok: false, skipped: blocked };
  if (system.length + prompt.length > MAX_PROMPT_CHARS) return { ok: false, error: `prompt is ${system.length + prompt.length} chars (cap ${MAX_PROMPT_CHARS}); send less` };
  const backend = googleBackend(), started = Date.now();
  let model = "", usage = { in: 0, out: 0, cached: 0 }, ok = false, error = "", text = "";
  try {
    model = (await googleModels())[role === "cheap" ? "cheap" : "strong"];
    if (backend === "api" && !model) throw Error("no usable Gemini model in the live list; set AXIOM_GOOGLE_MODEL");
    ({ text, usage } = await (backend === "api" ? callApi : callAgy)({ model, system, prompt, schema, maxOutputTokens, timeoutMs }));
    ok = true;
  } catch (e) { error = String(e.message ?? e).slice(0, 400); usage = e.usage ?? usage; }
  const ms = Date.now() - started;
  try { mkdirSync(stateDir(), { recursive: true }); appendFileSync(file("ledger.jsonl"), JSON.stringify({ t: started, backend, model, purpose, ...usage, ms, ok, ...(error ? { error: error.slice(0, 120) } : {}) }) + "\n"); } catch { /* best effort */ }
  if (!ok) return { ok: false, error, backend, model, ms };
  const json = schema ? parseJsonText(text) : null;
  if (schema && !json) return { ok: false, error: "reply was not the requested JSON", text: text.slice(0, 500), backend, model, ms, usage };
  return { ok: true, json, text, usage, model, backend, ms };
}

// ---- second-opinion review of a diff ----
// Byte-identical across calls so the provider's prefix cache can hold it. Change it rarely.
export const REVIEW_SYSTEM = `You review one diff from a Rust + wgpu voxel game engine as a second reviewer from a different vendor than its author. Report only defects you can point to in the diff; do not restate it, praise it, or suggest style changes.
Project rules a diff must not break:
1. Simulation and world generation are deterministic: fixed steps, positional seeded hashes, no wall-clock time, no iteration over hash-map order, no thread-timing dependence.
2. Historical generator version gates and save formats are frozen: new behaviour sits behind a new gate; old gates never change.
3. Host shader structs and WGSL layouts are one contract: a field, size or binding changed on one side must change on the other.
4. No unwrap/expect/panic outside tests and startup. No content tables in Rust (they live in assets/*.ron).
5. Hot paths (per-frame, per-chunk, per-voxel, meshing, streaming, simulation ticks) must not gain per-call heap allocation, locks held across work, unbounded queues or loops, or work that scales with loaded world size instead of the changed region.
6. Chunk and LOD code must hold for negative and very large coordinates and across chunk borders.
Severity: "high" = wrong results, a broken save, nondeterminism, a crash or a frame hitch; "medium" = a likely bug on an edge case; "low" = everything else (give at most one).
Verdict: "block" needs at least one high finding; "concern" at least one medium; otherwise "pass" with an empty findings list. At most 6 findings. If the diff is truncated, judge only what is shown.`;

export const REVIEW_SCHEMA = { type: "object", required: ["verdict", "findings"], properties: {
  verdict: { type: "string", enum: ["pass", "concern", "block"] },
  findings: { type: "array", items: { type: "object", required: ["file", "severity", "problem"], properties: {
    file: { type: "string" }, line: { type: "integer" }, severity: { type: "string", enum: ["high", "medium", "low"] },
    problem: { type: "string" }, fix: { type: "string" } } } } } };

// Keep the hunks a reviewer can judge: drop lockfiles and binary stats, cap each file, then the whole.
export function trimDiff(diff, maxChars = 40_000, perFile = 14_000) {
  const parts = String(diff ?? "").split(/^(?=diff --git )/m).filter(p => p.startsWith("diff --git "));
  let out = "", dropped = 0;
  for (const part of parts) {
    if (/^diff --git a\/(?:Cargo\.lock|.*\.(?:png|vox|bin|ogg|wav|lock))\b/.test(part) || /^Binary files /m.test(part)) { dropped++; continue; }
    const piece = part.length > perFile ? part.slice(0, perFile) + "\n[... file diff truncated ...]\n" : part;
    if (out.length + piece.length > maxChars) { dropped++; continue; }
    out += piece;
  }
  return { diff: out, dropped, files: parts.length };
}

export async function reviewDiff({ title = "", diff, purpose = "review", role = "strong" }) {
  // The agy backend sends the prompt as one command-line argument, so it gets a smaller diff.
  const trimmed = googleBackend() === "agy" ? trimDiff(diff, 19_000, 6_000) : trimDiff(diff);
  if (!trimmed.diff) return { ok: false, skipped: "no reviewable diff" };
  const prompt = `Change: ${String(title).replace(/\s+/g, " ").slice(0, 400) || "(untitled)"}\n${trimmed.dropped ? `(${trimmed.dropped} of ${trimmed.files} file diffs omitted for size or type)\n` : ""}\n${trimmed.diff}`;
  const out = await askGoogle({ role, system: REVIEW_SYSTEM, prompt, schema: REVIEW_SCHEMA, purpose, maxOutputTokens: 6000 });
  if (!out.ok) return out;
  const findings = (Array.isArray(out.json.findings) ? out.json.findings : []).slice(0, 6);
  return { ok: true, verdict: ["pass", "concern", "block"].includes(out.json.verdict) ? out.json.verdict : "concern", findings, usage: out.usage, model: out.model, backend: out.backend, ms: out.ms };
}

export function googleStatus() {
  const backend = googleBackend(), used = today();
  return { backend: backend || "none", key: !!apiKey(), agy: agyPath() || null, blocked: googleBlocked() || null,
    today: used, caps: backend ? caps(backend) : null, state: path.relative(root, stateDir()).replaceAll("\\", "/") };
}
