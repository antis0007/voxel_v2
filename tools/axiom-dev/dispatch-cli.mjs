// Scoped dispatch: turn one goal into small, grounded, ranked task briefs using several free models.
//
// Owner 2026-12-04: "an advanced multi model algorithm for detailed scoped task + context bundle and dispatch
// generation", running on free NVIDIA models or the local llama-server when Claude is out.
//
// Pipeline (models only judge; the code they judge is always printed by this script, never recalled):
//   1. bundle   context-cli retrieval for the goal + the owner priority it serves + open critic findings
//   2. propose  2-3 different models in parallel each list small tasks with path:line anchors (diversity on purpose)
//   3. ground   every anchor is checked against the tree; source windows are printed; ungrounded tasks are dropped;
//               tasks from different models that touch the same lines merge and count as agreement votes
//   4. judge    one strong model, shown the real source, keeps/fixes/scores each surviving task
//   5. emit     ranked briefs (goal, Serves P<n>, files + current source, change, acceptance, verify, out of scope)
//               to stdout and %LOCALAPPDATA%\axiom-dev\dispatch\<stamp>.{json,md}
//
//   node tools/axiom-dev/dispatch-cli.mjs "goal" [paths...] [--serves P7] [--max 5] [--json] [--local-only]
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { askOpenRouter, onNvidia, openRouterBlocked } from "./openrouter-provider.mjs";
import { askLocal, localModels } from "./local-llm.mjs";

const root = path.resolve(fileURLToPath(new URL("../..", import.meta.url)));
const outDir = path.join(process.env.LOCALAPPDATA || os.homedir(), "axiom-dev", "dispatch");

const TASKS_SCHEMA = { type: "object", properties: { tasks: { type: "array", items: { type: "object", properties: {
  title: { type: "string" }, kind: { enum: ["perf", "look", "sim", "fix", "tool"] },
  anchors: { type: "array", items: { type: "object", properties: { path: { type: "string" }, line: { type: "integer" }, why: { type: "string" } }, required: ["path", "line"] } },
  change: { type: "string" }, acceptance: { type: "string" }, verify: { type: "string" }, size: { enum: ["S", "M", "L"] }, risk: { type: "string" } },
  required: ["title", "anchors", "change", "acceptance"] } } }, required: ["tasks"] };
const JUDGE_SCHEMA = { type: "object", properties: { verdicts: { type: "array", items: { type: "object", properties: {
  id: { type: "integer" }, keep: { type: "boolean" }, score: { type: "integer" }, change: { type: "string" }, acceptance: { type: "string" }, reason: { type: "string" } },
  required: ["id", "keep", "score", "reason"] } } }, required: ["verdicts"] };

const PROPOSE_SYSTEM = `You plan work for a Rust + wgpu voxel engine (Axiom). Split the goal into at most 6 SMALL tasks, each doable by one
agent in one or two files. Every task names exact anchors (repo-relative path and 1-based line) taken from the evidence;
never invent paths. Rules: fixed-step simulation, no wall-clock in sim, no unwrap outside tests, no content tables in Rust
(they live in assets/*.ron), keep save/generator compatibility, one implementation per concept, no dormant code.
Acceptance must be observable (a number, a capture, a compile check). Prefer the task that moves the measured number most.`;
const JUDGE_SYSTEM = `You are the final reviewer of task briefs for a Rust + wgpu voxel engine. You see each task with the REAL current
source at its anchors. Keep a task only if the source shows the problem or opportunity it claims and the change is small,
safe and testable. Fix the change/acceptance text when it is vague or wrong. Score 1-10 by value per effort. Be harsh.`;

export function bundle(goal, paths, maxChars = 9000) {
  let ctx = "";
  try { ctx = execFileSync(process.execPath, [path.join(root, "tools/axiom-dev/context-cli.mjs"), goal, ...paths, "--max-chars", String(maxChars)], { cwd: root, encoding: "utf8", timeout: 120_000, maxBuffer: 8 << 20 }); }
  catch (e) { ctx = String(e.stdout ?? "") || `(context-cli failed: ${String(e.message).slice(0, 200)})`; }
  return ctx;
}
export function priority(serves) {
  if (!serves) return "";
  try {
    const text = readFileSync(path.join(root, "tools/axiom-dev/OWNER_PRIORITIES.md"), "utf8");
    const m = text.match(new RegExp(`^- ${serves}\\b[\\s\\S]*?(?=^- P\\d|$(?![\\s\\S]))`, "m"));
    return m ? m[0].trim() : "";
  } catch { return ""; }
}
export function findings() {
  try {
    const store = JSON.parse(readFileSync(path.join(root, "target/axiom-dev/swarm/critic/findings.json"), "utf8"));
    return Object.values(store.findings ?? {}).filter(f => f.status !== "closed").slice(0, 6).map(f => `- [${f.dim}] ${f.title ?? f.key}: ${String(f.detail ?? "").slice(0, 200)}`).join("\n");
  } catch { return ""; }
}

export function windowAt(rel, line, pad = 12) {
  const abs = path.resolve(root, rel);
  if (!abs.startsWith(root) || !existsSync(abs)) return null;
  let lines; try { lines = readFileSync(abs, "utf8").split(/\r?\n/); } catch { return null; }
  if (!(line >= 1 && line <= lines.length)) return null;
  const a = Math.max(1, line - pad), b = Math.min(lines.length, line + pad);
  return lines.slice(a - 1, b).map((l, i) => `${String(a + i).padStart(5)}  ${l}`).join("\n");
}

export function proposers(localOnly) {
  const list = [];
  const hosted = !localOnly && !openRouterBlocked();
  if (hosted && onNvidia()) list.push({ name: "nemotron-ultra", ask: a => askOpenRouter({ ...a, model: "nvidia/nemotron-3-ultra-550b-a55b", noLocal: true }) },
    { name: "nemotron-lightning", ask: a => askOpenRouter({ ...a, model: "nvidia/nemotron-3.5-lightning-30b-a3b", noLocal: true }) });
  else if (hosted) list.push({ name: "openrouter", ask: a => askOpenRouter({ ...a, noLocal: true }) });
  if (Object.keys(localModels()).length) list.push({ name: "local", ask: a => askLocal(a) });
  return list;
}

export const norm = p => String(p ?? "").replaceAll("\\", "/").replace(/^\.?\//, "");

async function main() {
  const argv = process.argv.slice(2);
  const opt = k => { const i = argv.indexOf("--" + k); return i >= 0 ? argv[i + 1] : undefined; };
  const skip = new Set(["--serves", "--max"].flatMap(k => { const i = argv.indexOf(k); return i >= 0 ? [i, i + 1] : []; }));
  const free = argv.filter((a, i) => !skip.has(i) && !a.startsWith("--"));
  const goal = free[0], paths = free.slice(1), serves = opt("serves"), max = Number(opt("max") ?? 5), localOnly = argv.includes("--local-only");
  if (!goal) { console.error('usage: dispatch-cli.mjs "goal" [paths...] [--serves P7] [--max 5] [--json] [--local-only]'); process.exit(2); }
  const log = m => process.stderr.write(`[dispatch] ${m}\n`);

  log("1/5 bundle");
  const ctx = bundle(goal, paths), pri = priority(serves), crit = findings();
  const prompt = `GOAL: ${goal}\n${pri ? `\nOWNER PRIORITY (${serves}):\n${pri}\n` : ""}${crit ? `\nOPEN VISUAL/PERF FINDINGS:\n${crit}\n` : ""}\nEVIDENCE (retrieved source context):\n${ctx}`;

  const who = proposers(localOnly);
  if (!who.length) { console.error("no model available: set NVIDIA_API_KEY or put a GGUF in D:\\AI\\models (local-llm.mjs models)"); process.exit(1); }
  log(`2/5 propose on ${who.map(w => w.name).join(", ")}`);
  const proposals = await Promise.all(who.map(async w => ({ w: w.name, out: await w.ask({ system: PROPOSE_SYSTEM, prompt, schema: TASKS_SCHEMA, purpose: "dispatch-propose", maxOutputTokens: 9000, timeoutMs: 400_000 }) })));
  for (const p of proposals) if (!p.out.ok) log(`   ${p.w}: ${p.out.skipped || p.out.error}`);

  log("3/5 ground");
  const merged = [];
  for (const p of proposals) for (const t of p.out.ok ? p.out.json?.tasks ?? [] : []) {
    const anchors = (t.anchors ?? []).map(a => ({ ...a, path: norm(a.path), src: windowAt(norm(a.path), Number(a.line)) })).filter(a => a.src);
    if (!anchors.length) continue;
    const near = merged.find(m => m.anchors.some(x => anchors.some(y => x.path === y.path && Math.abs(x.line - y.line) <= 15)));
    if (near) { near.votes.add(p.w); near.alts.push(t.change); continue; }
    merged.push({ ...t, anchors: anchors.slice(0, 3), votes: new Set([p.w]), alts: [] });
  }
  if (!merged.length) { console.error("no proposal survived grounding (all anchors pointed at missing files or lines)"); process.exit(1); }
  merged.sort((a, b) => b.votes.size - a.votes.size);
  const pool = merged.slice(0, 10).map((t, id) => ({ ...t, id }));

  log(`4/5 judge ${pool.length} grounded tasks`);
  const judgePrompt = `GOAL: ${goal}\n${pri ? `PRIORITY ${serves}: ${pri.slice(0, 600)}\n` : ""}\n` + pool.map(t =>
    `### TASK ${t.id}: ${t.title} (proposed by ${[...t.votes].join("+")})\nCHANGE: ${t.change}\n${t.alts.length ? `ALTERNATIVES: ${t.alts.join(" | ").slice(0, 600)}\n` : ""}ACCEPTANCE: ${t.acceptance}\n` +
    t.anchors.map(a => `--- ${a.path}:${a.line} ${a.why ?? ""}\n${a.src}`).join("\n")).join("\n\n");
  const judgeArgs = { system: JUDGE_SYSTEM, prompt: judgePrompt, schema: JUDGE_SCHEMA, purpose: "dispatch-judge", maxOutputTokens: 9000, timeoutMs: 400_000 };
  let judged = !localOnly && onNvidia() && !openRouterBlocked() ? await askOpenRouter({ ...judgeArgs, model: "nvidia/nemotron-3-ultra-550b-a55b" }) : await askLocal(judgeArgs);
  if (!judged.ok) { log(`   judge failed (${judged.skipped || judged.error}); ranking by votes only`); judged = { json: { verdicts: pool.map(t => ({ id: t.id, keep: true, score: 3 + t.votes.size, reason: "unjudged" })) } }; }

  log("5/5 emit");
  const verdicts = new Map((judged.json?.verdicts ?? []).map(v => [v.id, v]));
  const briefs = pool.map(t => ({ t, v: verdicts.get(t.id) })).filter(x => x.v?.keep).sort((a, b) => (b.v.score + b.t.votes.size) - (a.v.score + a.t.votes.size)).slice(0, max)
    .map(({ t, v }, i) => ({ rank: i + 1, title: t.title, kind: t.kind ?? "fix", serves: serves ?? null, score: v.score, votes: [...t.votes], judge: judged.model ?? "votes",
      change: v.change || t.change, acceptance: v.acceptance || t.acceptance, verify: t.verify ?? "", size: t.size ?? "S", risk: t.risk ?? "", reason: v.reason,
      anchors: t.anchors.map(a => ({ path: a.path, line: a.line, why: a.why ?? "", source: a.src })) }));
  const md = `# Dispatch: ${goal}\n${serves ? `Serves ${serves}. ` : ""}${briefs.length} briefs from ${who.map(w => w.name).join(", ")}; judge ${judged.model ?? "votes"}.\n\n` + briefs.map(b =>
    `## ${b.rank}. ${b.title}  [${b.kind}, ${b.size}, score ${b.score}, ${b.votes.length} vote(s)]\n${b.serves ? `Serves ${b.serves}. ` : ""}${b.change}\n\n**Acceptance:** ${b.acceptance}\n${b.verify ? `**Verify:** ${b.verify}\n` : ""}${b.risk ? `**Risk:** ${b.risk}\n` : ""}**Out of scope:** anything outside the files below.\n\n` +
    b.anchors.map(a => `\`${a.path}:${a.line}\` ${a.why}\n\`\`\`\n${a.source}\n\`\`\``).join("\n") + `\n\n_Why kept:_ ${b.reason}\n`).join("\n");
  mkdirSync(outDir, { recursive: true });
  const stamp = new Date().toISOString().replace(/[:.]/g, "-").slice(0, 19);
  writeFileSync(path.join(outDir, stamp + ".json"), JSON.stringify({ goal, serves, at: Date.now(), briefs }, null, 1));
  writeFileSync(path.join(outDir, stamp + ".md"), md);
  writeFileSync(path.join(outDir, "latest.json"), JSON.stringify({ goal, serves, at: Date.now(), file: stamp, briefs }, null, 1));
  console.log(argv.includes("--json") ? JSON.stringify({ goal, serves, briefs }, null, 1) : md);
  log(`saved ${path.join(outDir, stamp + ".md")}`);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main().catch(e => { console.error(String(e.stack ?? e)); process.exit(1); });
