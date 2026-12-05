// Every AI subscription and API key the owner has, and what is left on each, read from the vendors themselves.
// One place: limits-cli.mjs prints it, the swarm dashboard draws it (/providers), the OpenCode plugin answers
// `axiom_limits` with it, and opencode-cli.mjs uses resolveKeys() to hand keys to an OpenCode server.
//
// Sources (none is guessed; a source that cannot be read reports why):
// - Claude plan: the rate_limit_event every headless Claude Code run streams (unifiedWindows.five_hour and
//   seven_day). The swarm records it in state.json; when that is older than maxAge a one-word haiku probe with no
//   tools reads it again (measured 2026-12-03: about 930 input tokens, 2 s).
// - Antigravity plan: googleQuota() in google-provider.mjs (`agy -p /usage`, no model call).
// - OpenRouter: GET /key (per-key cap) and GET /credits (account balance).
// - NVIDIA build API: GET /models proves the key; NVIDIA publishes no quota, only a request rate limit.
// - OpenCode: the integrations connected on the local server and today's recorded cost.
// - Swarm: its own rolling dollar cap (spend.json against settings.json).
//
// Keys are read where the owner already keeps them (environment, Windows user environment, Cline's store for
// OpenRouter) at call time. Nothing here writes a key anywhere or prints one.
import { spawn, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { agyPath, googleQuota, googleStatus } from "./google-provider.mjs";
import { openRouterAccountKey } from "./openrouter-provider.mjs";

const root = path.resolve(fileURLToPath(new URL("../..", import.meta.url)));
const stateDir = path.join(root, "target", "axiom-dev", "provider-hub");
const swarmDir = path.join(root, "target", "axiom-dev", "swarm");
const readJson = (file, fallback) => { try { return JSON.parse(readFileSync(file, "utf8")); } catch { return fallback; } };
const writeJson = (file, value) => { mkdirSync(path.dirname(file), { recursive: true }); writeFileSync(file + ".tmp", JSON.stringify(value)); renameSync(file + ".tmp", file); };
const hubFile = path.join(stateDir, "hub.json");
const WEEK = 7 * 86_400_000, MIN = 60_000;

// ---- keys ----
/** A variable from this process, else from the Windows user environment (set after this process started). */
export function userEnv(name) {
  if (process.env[name]) return process.env[name];
  if (process.platform !== "win32" || !/^[A-Z0-9_]+$/.test(name)) return "";
  const out = spawnSync("reg", ["query", "HKCU\\Environment", "/v", name], { encoding: "utf8", windowsHide: true });
  return out.status === 0 ? (out.stdout.match(new RegExp(name + "\\s+REG_(?:EXPAND_)?SZ\\s+(.+)"))?.[1] ?? "").trim() : "";
}
/** Environment additions that let a child (an OpenCode server, a swarm lane) reach every keyed provider. */
export function resolveKeys() {
  const keys = {};
  for (const name of ["NVIDIA_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY", "ANTHROPIC_API_KEY"]) { const v = userEnv(name); if (v) keys[name] = v; }
  const openrouter = userEnv("OPENROUTER_API_KEY") || openRouterAccountKey();
  if (openrouter) keys.OPENROUTER_API_KEY = openrouter;
  return keys;
}

// ---- OpenCode binary ----
export function opencodePath() {
  const named = process.env.AXIOM_OPENCODE_PATH;
  if (named) return existsSync(named) ? named : "";
  const found = spawnSync(process.platform === "win32" ? "where" : "which", ["opencode"], { encoding: "utf8", windowsHide: true });
  const onPath = found.status === 0 ? found.stdout.split(/\r?\n/).map(s => s.trim()).find(s => /\.(exe|cmd)$|^[^.]+$/i.test(s)) : "";
  if (onPath && !/\.cmd$/i.test(onPath)) return onPath;
  // The desktop app ships the CLI beside itself and does not put it on PATH.
  const desktop = path.join(process.env.LOCALAPPDATA ?? "", "Programs", "ai.opencode.desktop", "resources", "opencode-cli.exe");
  return existsSync(desktop) ? desktop : onPath || "";
}

// ---- meters ----
// A meter is one limit: used 0..1 of it, when it resets, and for a weekly window how far ahead of an even pace it is.
const meter = (label, used, resetsAt, span) => {
  const m = { label, used: Math.max(0, Math.min(1, Number(used) || 0)), resetsAt: resetsAt > 0 ? resetsAt : 0 };
  if (span && m.resetsAt > Date.now()) m.pace = Math.max(0, Math.min(1, 1 - (m.resetsAt - Date.now()) / span));
  return m;
};
const worst = meters => meters.reduce((a, m) => Math.max(a, m.used), 0);
const statusOf = meters => { const w = worst(meters); return w >= 0.97 ? "limited" : w >= 0.8 || meters.some(m => m.pace !== undefined && m.used > m.pace + 0.15) ? "tight" : "ok"; };

// ---- Claude plan ----
function claudeProbe(timeoutMs = 60_000) {
  return new Promise(resolve => {
    let out = "", done = false;
    const finish = value => { if (!done) { done = true; resolve(value); } };
    let child;
    try {
      child = spawn("claude", ["-p", "ok", "--model", "haiku", "--effort", "low", "--tools", "", "--disable-slash-commands", "--strict-mcp-config",
        "--no-session-persistence", "--setting-sources", "", "--system-prompt", "Reply with the single word ok.", "--output-format", "stream-json", "--verbose"],
      { cwd: os.tmpdir(), windowsHide: true, stdio: ["ignore", "pipe", "ignore"] });
    } catch (error) { return finish({ error: String(error.message ?? error) }); }
    const timer = setTimeout(() => { child.kill(); finish({ error: "probe timed out" }); }, timeoutMs);
    child.stdout.on("data", d => { out += d; });
    child.on("error", error => { clearTimeout(timer); finish({ error: error.code === "ENOENT" ? "Claude Code is not installed" : String(error.message) }); });
    child.on("close", () => {
      clearTimeout(timer);
      for (const line of out.split("\n")) {
        if (!line.includes("rate_limit_event")) continue;
        let info; try { info = JSON.parse(line).rate_limit_info; } catch { continue; }
        const usage = { at: Date.now(), overage: info.isUsingOverage ? "in use" : info.overageStatus === "allowed" ? "available" : info.overageDisabledReason ?? "off" };
        for (const k of ["five_hour", "seven_day"]) if (info.unifiedWindows?.[k]) usage[k] = { utilization: Number(info.unifiedWindows[k].utilization), resetsAt: Number(info.unifiedWindows[k].resetsAt) * 1000 };
        if (usage.five_hour || usage.seven_day) return finish(usage);
      }
      finish({ error: /not logged in|login/i.test(out) ? "Claude Code is not signed in (claude auth login)" : "no rate limit event in the probe output" });
    });
  });
}
async function claudePlan({ maxAgeMs, probe }) {
  const file = path.join(stateDir, "claude.json");
  const seen = [readJson(path.join(swarmDir, "state.json"), {})?.claudeUsage, readJson(file, null)].filter(u => u?.at).sort((a, b) => b.at - a.at)[0];
  let usage = seen, error = "";
  if (probe && !(seen?.at > Date.now() - maxAgeMs)) {
    const fresh = await claudeProbe();
    if (fresh.error) error = fresh.error; else { usage = fresh; writeJson(file, fresh); }
  }
  const p = { id: "claude", name: "Claude plan", via: "Claude Code login", kind: "subscription", meters: [], uses: ["Claude Code", "swarm builders and lead", "OpenCode (claude-agent/*)"] };
  if (!usage) return { ...p, status: "unknown", note: error || "not read yet" };
  const now = Date.now();
  if (usage.five_hour?.resetsAt > now) p.meters.push(meter("5-hour window", usage.five_hour.utilization, usage.five_hour.resetsAt));
  if (usage.seven_day?.resetsAt > now) p.meters.push(meter("Week", usage.seven_day.utilization, usage.seven_day.resetsAt, WEEK));
  return { ...p, at: usage.at, status: statusOf(p.meters), note: [usage.overage && `extra usage: ${String(usage.overage).replaceAll("_", " ")}`, error && `last probe failed: ${error}`].filter(Boolean).join("; ") };
}

// ---- Antigravity plan ----
function antigravityPlan({ maxAgeMs }) {
  const p = { id: "antigravity", name: "Google Antigravity plan", via: "agy CLI login", kind: "subscription", meters: [], uses: ["swarm review, lead lens and limit fallback", "OpenCode tool axiom_second_opinion"] };
  if (!agyPath()) return { ...p, status: "off", note: "Antigravity CLI (agy) not found" };
  const quota = googleQuota({ maxAgeMs });
  if (!quota) return { ...p, status: "unknown", note: "agy /usage could not be read (sign in by running agy once)" };
  for (const [pool, label] of [["gemini", "Gemini"], ["third", "Claude + GPT"]]) {
    const b = quota.pools?.[pool];
    if (b?.window) p.meters.push(meter(`${label} 5-hour`, 1 - b.window.left, b.window.resetAt));
    if (b?.week) p.meters.push(meter(`${label} week`, 1 - b.week.left, b.week.resetAt, WEEK));
  }
  const g = googleStatus();
  return { ...p, at: quota.at, status: statusOf(p.meters), note: g.caps ? `Axiom calls in 24 h: ${g.today.calls} of ${g.caps.calls}${g.blocked ? `; blocked: ${g.blocked}` : ""}` : "" };
}

// ---- keyed APIs ----
async function getJson(url, key, timeoutMs = 15_000) {
  const res = await fetch(url, { headers: { authorization: "Bearer " + key }, signal: AbortSignal.timeout(timeoutMs) });
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  return res.json();
}
async function openRouter() {
  const p = { id: "openrouter", name: "OpenRouter", via: process.env.OPENROUTER_API_KEY ? "OPENROUTER_API_KEY" : "key in Cline's store", kind: "credit", meters: [], uses: ["swarm openrouter lane and cross-review fallback", "OpenCode (openrouter/*)"] };
  const key = userEnv("OPENROUTER_API_KEY") || openRouterAccountKey();
  if (!key) return { ...p, via: "", status: "off", note: "no key: set OPENROUTER_API_KEY" };
  try {
    const [k, c] = await Promise.all([getJson("https://openrouter.ai/api/v1/key", key), getJson("https://openrouter.ai/api/v1/credits", key).catch(() => null)]);
    const credit = c?.data, cap = k.data;
    if (credit?.total_credits > 0) { p.meters.push({ ...meter("Account credit", credit.total_usage / credit.total_credits, 0), text: `$${(credit.total_credits - credit.total_usage).toFixed(2)} left of $${credit.total_credits}` }); }
    if (cap?.limit > 0) p.meters.push({ ...meter(`Key cap (${cap.limit_reset ?? "total"})`, 1 - cap.limit_remaining / cap.limit, Date.parse(cap.budgets?.[0]?.resets_at ?? "") || 0), text: `$${Number(cap.limit_remaining).toFixed(2)} left of $${cap.limit}` });
    const left = credit ? credit.total_credits - credit.total_usage : cap?.limit_remaining;
    return { ...p, at: Date.now(), status: left !== undefined && left <= 0.5 ? "limited" : statusOf(p.meters), note: `Axiom lane cap $${Number(process.env.AXIOM_OPENROUTER_DAILY_USD ?? 5)} a day` };
  } catch (error) { return { ...p, status: "error", note: String(error.message ?? error) }; }
}
async function nvidia() {
  const p = { id: "nvidia", name: "NVIDIA build API", via: "NVIDIA_API_KEY", kind: "free", meters: [], uses: ["swarm spotter and small edits (Nemotron)", "OpenCode (nvidia/*)"] };
  const key = userEnv("NVIDIA_API_KEY");
  if (!key) return { ...p, via: "", status: "off", note: "no key: set NVIDIA_API_KEY (build.nvidia.com)" };
  try {
    const list = await getJson("https://integrate.api.nvidia.com/v1/models", key);
    const park = readJson(path.join(root, "target", "axiom-dev", "nvidia", "limit.json"), null);
    const parked = park?.until > Date.now();
    return { ...p, at: Date.now(), status: parked ? "limited" : "ok", note: parked ? `rate limited for ${Math.ceil((park.until - Date.now()) / 1000)} s more (${park.why ?? "429"}); parks clear on their own` : `${list.data?.length ?? 0} models, no per-token charge; rate limited, no quota published`,
      ...(process.env.NVIDIA_API_KEY ? {} : { hint: "key is in the user environment but not in this process: restart the terminal, or start through opencode-cli.mjs" }) };
  } catch (error) { return { ...p, status: "error", note: String(error.message ?? error) }; }
}
function keyOnly(id, name, names, uses) {
  const found = names.find(n => userEnv(n));
  return { id, name, via: found ?? "", kind: "key", meters: [], uses, status: found ? "ok" : "off", note: found ? "pay as you go; the vendor's console holds the balance" : `not set (${names[0]})` };
}

// ---- OpenCode and the swarm ----
function opencodeCall(bin, args, timeoutMs = 20_000) {
  const out = spawnSync(bin, args, { cwd: os.tmpdir(), encoding: "utf8", windowsHide: true, timeout: timeoutMs, maxBuffer: 32 << 20 });
  try { return JSON.parse(out.stdout); } catch { return null; }
}
function opencode() {
  const p = { id: "opencode", name: "OpenCode", via: "", kind: "tool", meters: [], uses: ["interactive sessions", "swarm opencode lane"] };
  const bin = opencodePath();
  if (!bin) return { ...p, status: "off", note: "OpenCode is not installed" };
  const list = opencodeCall(bin, ["api", "integration.list"])?.data;
  if (!list) return { ...p, via: bin, status: "error", note: "the OpenCode server did not answer" };
  const connected = list.filter(i => i.connections?.length).map(i => i.name);
  const stats = opencodeCall(bin, ["stats", "--json", "--days", "0"]);
  const go = opencodeCall(bin, ["api", "experimental.usage.limits"])?.data;
  return { ...p, via: path.basename(bin), at: Date.now(), status: connected.length ? "ok" : "off", connected,
    note: `${connected.length ? "connected: " + connected.join(", ") : "nothing connected (run opencode-cli.mjs setup)"}; today $${Number(stats?.cost ?? 0).toFixed(2)} in ${stats?.sessions ?? 0} sessions${go ? "; OpenCode Go allowance active" : ""}` };
}
function swarm() {
  const spend = readJson(path.join(swarmDir, "spend.json"), null), cfg = { ...readJson(path.join(swarmDir, "state.json"), {})?.cfg, ...readJson(path.join(swarmDir, "settings.json"), {}) };
  const p = { id: "swarm", name: "Swarm budget", via: "tools/axiom-dev/swarm.mjs", kind: "budget", meters: [], uses: [] };
  if (!spend) return { ...p, status: "off", note: "the swarm has not run" };
  const cap = Number(cfg.budget) || 0, win = (Number(cfg.budgetWindowH) || 0) * 3_600_000;
  if (cap > 0) p.meters.push({ ...meter(win ? `Cap per ${cfg.budgetWindowH} h` : "Cap", spend.total / cap, win ? spend.since + win : 0), text: `$${spend.total.toFixed(2)} of $${cap}` });
  return { ...p, at: Date.now(), status: cap > 0 ? statusOf(p.meters) : "ok", note: cap > 0 ? "" : `$${spend.total.toFixed(2)} spent, no cap` };
}

// ---- the hub ----
// Where new work should go right now, cheapest source with room first. Advice only; nothing reads it as a rule.
function advise(providers) {
  const by = Object.fromEntries(providers.map(p => [p.id, p])), open = id => by[id]?.status === "ok" || by[id]?.status === "tight";
  const out = [];
  if (open("nvidia")) out.push("Lookups, spotting and one-file edits: NVIDIA (no charge).");
  if (by.antigravity?.status === "ok") out.push("Reviews and second opinions: Antigravity (plan, no charge).");
  if (by.claude?.status === "ok") out.push("Building and judgment: Claude plan.");
  else if (by.claude?.status === "tight") out.push("Claude plan is ahead of its pace: keep it for judgment calls, send routine building to NVIDIA or OpenRouter.");
  else if (by.claude?.status === "limited") out.push("Claude plan is spent until its reset: build on NVIDIA, OpenRouter or Antigravity.");
  if (open("openrouter")) out.push(`OpenRouter is paid per token (${by.openrouter.meters[0]?.text ?? "balance unknown"}): use it when the free and plan sources are limited.`);
  return out;
}
/** Read every source. maxAgeMs bounds how old a cached reading may be; probe:false never spends a Claude call. */
export async function readHub({ maxAgeMs = 5 * MIN, probe = true } = {}) {
  const settled = await Promise.all([
    claudePlan({ maxAgeMs: Math.max(maxAgeMs, 2 * MIN), probe }), Promise.resolve().then(() => antigravityPlan({ maxAgeMs })), nvidia(), openRouter(),
    Promise.resolve().then(opencode), Promise.resolve().then(swarm),
  ].map((job, i) => job.catch(error => ({ id: ["claude", "antigravity", "nvidia", "openrouter", "opencode", "swarm"][i], name: "", kind: "", meters: [], uses: [], status: "error", note: String(error.message ?? error) }))));
  const providers = [...settled.slice(0, 4),
    keyOnly("gemini-api", "Gemini API key", ["GEMINI_API_KEY", "GOOGLE_API_KEY"], ["OpenCode (google/*)", "second-opinion api backend"]),
    keyOnly("anthropic-api", "Anthropic API key", ["ANTHROPIC_API_KEY"], ["OpenCode (anthropic/*)"]), ...settled.slice(4)];
  const hub = { at: Date.now(), providers, advice: advise(providers) };
  writeJson(hubFile, hub);
  return hub;
}
/** The last reading on disk, and whether it is older than maxAgeMs. No network, no child process. */
export function cachedHub(maxAgeMs = 5 * MIN) {
  const hub = readJson(hubFile, null);
  return { hub, stale: !(hub?.at > Date.now() - maxAgeMs) };
}

// ---- HTTP (swarm dashboard) ----
// GET /providers answers at once from the last reading; when that is stale (or ?fresh=1) a child process reads the
// sources again, because googleQuota() and the OpenCode calls block and the supervisor's loop must not wait on a
// vendor. `claude` is the supervisor's own newest plan reading, which is fresher than its state file.
let refreshing = null, lastRefresh = 0;
function refreshInChild() {
  if (refreshing || Date.now() - lastRefresh < 20_000) return;
  lastRefresh = Date.now();
  refreshing = spawn(process.execPath, [fileURLToPath(new URL("./limits-cli.mjs", import.meta.url)), "--json", "--fresh"], { cwd: root, windowsHide: true, stdio: "ignore" });
  const clear = () => { refreshing = null; };
  refreshing.once("close", clear).once("error", clear);
}
export function handleProviders({ req, res, claude, swarm }) {
  const url = new URL(req.url, "http://x");
  if (req.method !== "GET" || url.pathname !== "/providers") return false;
  const { hub, stale } = cachedHub(3 * MIN);
  if (stale || url.searchParams.has("fresh")) refreshInChild();
  if (hub && claude?.at > (hub.providers.find(p => p.id === "claude")?.at ?? 0)) {
    const p = hub.providers.find(x => x.id === "claude"), now = Date.now();
    p.meters = [claude.five_hour?.resetsAt > now && meter("5-hour window", claude.five_hour.utilization, claude.five_hour.resetsAt),
      claude.seven_day?.resetsAt > now && meter("Week", claude.seven_day.utilization, claude.seven_day.resetsAt, WEEK)].filter(Boolean);
    p.at = claude.at; p.status = statusOf(p.meters);
  }
  res.writeHead(200, { "content-type": "application/json", "cache-control": "no-store" });
  res.end(JSON.stringify({ ...(hub ?? { at: 0, providers: [], advice: [] }), refreshing: !!refreshing, swarm: swarm?.() ?? null }));
  return true;
}

// ---- live calls ----
/** The supervisor's /providers answer (its `swarm` part carries the call ledger); null when no swarm is running. */
export async function swarmRun(port = Number(process.env.AXIOM_SWARM_PORT) || 4377) {
  try { const res = await fetch(`http://127.0.0.1:${port}/providers`, { signal: AbortSignal.timeout(4000) }); return res.ok ? (await res.json()).swarm ?? null : null; } catch { return null; }
}
const ago = t => { const s = Math.round((Date.now() - t) / 1000); return s < 90 ? `${s} s` : s < 5400 ? `${Math.round(s / 60)} min` : `${Math.round(s / 3600)} h`; };
const kTok = n => n >= 1e6 ? (n / 1e6).toFixed(1) + "M" : n >= 1e3 ? Math.round(n / 1e3) + "k" : String(n);
/** What the running swarm is contacting: open calls, then totals and the last failure for each endpoint. */
export function liveText(run) {
  if (!run) return "\nSwarm calls: no swarm is answering on its port (nothing is being contacted by it).";
  const c = run.calls;
  if (!c) return "\nSwarm calls: this supervisor predates the call ledger; restart it.";
  const lines = [`\nContacted right now by the swarm (${c.open.length} open call${c.open.length === 1 ? "" : "s"}):`];
  for (const o of c.open) lines.push(`  ${o.provider.padEnd(12)} ${String(o.model).padEnd(34)} ${String(o.tier).padEnd(16)} ${o.what}  (${ago(o.at)})  -> ${o.endpoint}`);
  if (!c.open.length) lines.push("  nothing");
  lines.push(`\nCalls since this supervisor started (${ago(c.since)} ago), budget $${Number(run.spent ?? 0).toFixed(2)} of ${run.budget > 0 ? "$" + run.budget : "no cap"}:`);
  const ids = ["claude", "antigravity", "nvidia", "openrouter", "opencode"];
  for (const id of ids) {
    const b = c.by[id];
    if (!b) { lines.push(`  ${id.padEnd(12)} not contacted`); continue; }
    lines.push(`  ${id.padEnd(12)} ${b.calls} calls, ${b.ok} ok, ${b.failed} failed · ${kTok(b.in)} in, ${kTok(b.out)} out · $${b.cost.toFixed(2)} · last ${ago(b.lastAt)} ago`);
    lines.push(`  ${"".padEnd(12)} models: ${Object.entries(b.models).map(([m, n]) => `${m} x${n}`).join(", ")}`);
    if (b.lastError) lines.push(`  ${"".padEnd(12)} last failure ${ago(b.lastErrorAt)} ago: ${b.lastError}`);
  }
  lines.push(`\nRouting: builders ${run.provider}${(run.lanes ?? []).length ? ", lanes " + run.lanes.join(",") : ""}; free lane ${run.freeLane} (${run.freeModel}); Claude models through Antigravity: ${run.googleFallback ? run.googleFallback : "off"}`);
  return lines.join("\n");
}

// ---- text ----
const until = t => { const m = Math.round((t - Date.now()) / MIN); return m <= 0 ? "" : m < 90 ? `${m} min` : m < 48 * 60 ? `${Math.round(m / 60)} h` : `${Math.round(m / 1440)} d`; };
const bar = (used, width = 16) => "#".repeat(Math.round(used * width)).padEnd(width, ".");
export function hubText(hub) {
  const lines = [`AI sources at ${new Date(hub.at).toLocaleTimeString()}`];
  for (const p of hub.providers) {
    lines.push(`\n${p.name}  [${p.status}]${p.via ? "  " + p.via : ""}`);
    for (const m of p.meters) lines.push(`  ${m.label.padEnd(20)} ${bar(m.used)} ${String(Math.round(m.used * 100)).padStart(3)} % used${m.text ? "  " + m.text : ""}${m.resetsAt ? "  resets in " + until(m.resetsAt) : ""}${m.pace !== undefined && m.used > m.pace + 0.15 ? `  (even pace would be ${Math.round(m.pace * 100)} %)` : ""}`);
    if (p.note) lines.push(`  ${p.note}`);
    if (p.hint) lines.push(`  ${p.hint}`);
  }
  if (hub.advice?.length) lines.push("\nRoute now:", ...hub.advice.map(a => "  " + a));
  return lines.join("\n");
}
