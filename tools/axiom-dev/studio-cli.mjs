// Studio engines for the companion (Veyra /v1/studio) and the owner: grounded code answers and ideation.
//
//   ask     one question about the Axiom code -> retrieved context -> strong model answers with path:line citations ->
//           every citation is checked against the tree (unverifiable ones are dropped and flagged). Read-only.
//   ideate  a theme -> 2-3 different models each pitch ideas from the owner priorities, open critic findings and the
//           craft bar -> one judge scores fit / delight / feasibility / originality and merges duplicates.
//           Ideas are proposals only (freeze rules and owner approval for new names or lore still apply).
//
// Free lanes only: NVIDIA Nemotron when configured and not limited, else the local llama-server (local-llm.mjs).
//   node tools/axiom-dev/studio-cli.mjs ask "how does the critic pick scenes?" [paths...]
//   node tools/axiom-dev/studio-cli.mjs ideate "night-time exploration" [--max 6]
// Output: one JSON object on stdout; ideas are also kept in %LOCALAPPDATA%\axiom-dev\ideas\.
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { bundle, findings, norm, proposers, windowAt } from "./dispatch-cli.mjs";
import { askOpenRouter, onNvidia, openRouterBlocked } from "./openrouter-provider.mjs";
import { askLocal } from "./local-llm.mjs";

const root = path.resolve(fileURLToPath(new URL("../..", import.meta.url)));
const ideasDir = path.join(process.env.LOCALAPPDATA || os.homedir(), "axiom-dev", "ideas");
// Strong answer with a fallback chain: Nemotron Ultra, then Lightning (faster, rarely times out), then local.
async function strong(args) {
  const errors = [];
  if (onNvidia() && !openRouterBlocked()) for (const model of ["nvidia/nemotron-3-ultra-550b-a55b", "nvidia/nemotron-3.5-lightning-30b-a3b"]) {
    let out = await askOpenRouter({ ...args, model, noLocal: true });
    // NVIDIA's limit is per minute and parallel proposers often just spent it: wait once, then retry.
    if (!out.ok && /429|parked|limited/.test(out.skipped || out.error || "") && !errors.length) {
      await new Promise(r => setTimeout(r, 25_000));
      out = await askOpenRouter({ ...args, model, noLocal: true, ignoreLimit: true });
    }
    if (out.ok) return { ...out, errors };
    errors.push(`${model}: ${out.skipped || out.error}`);
  }
  const loc = await askLocal(args);
  return loc.ok ? { ...loc, errors } : { ...loc, error: [...errors, `local: ${loc.skipped || loc.error}`].join("; ") };
}

const ASK_SCHEMA = { type: "object", properties: { answer: { type: "string" }, confidence: { enum: ["high", "medium", "low"] },
  citations: { type: "array", items: { type: "object", properties: { path: { type: "string" }, line: { type: "integer" }, claim: { type: "string" } }, required: ["path", "line", "claim"] } } },
  required: ["answer", "citations"] };
const ASK_SYSTEM = `You answer questions about the Axiom codebase (Rust + wgpu voxel engine, Node dev tools in tools/axiom-dev).
Use ONLY the evidence given. Cite every factual claim with a repo-relative path and 1-based line from the evidence.
If the evidence does not answer it, say what is missing and which file to read next. Plain, short sentences.`;

export async function ask(question, paths = []) {
  const ctx = bundle(question, paths, 12000);
  const out = await strong({ system: ASK_SYSTEM, prompt: `QUESTION: ${question}\n\nEVIDENCE:\n${ctx}`, schema: ASK_SCHEMA, purpose: "studio-ask", maxOutputTokens: 6000, timeoutMs: 300_000 });
  if (!out.ok) return { ok: false, error: out.skipped || out.error };
  // A citation counts when its line exists AND a code identifier named in the claim appears within 4 lines of it.
  // Claims without any identifier only need the line to exist.
  const idents = claim => [...String(claim).matchAll(/[A-Za-z_][A-Za-z0-9_]*(?:[A-Z_][A-Za-z0-9_]*)+|[a-z]+_[a-z0-9_]+/g)].map(m => m[0]).filter(t => t.length >= 4);
  const cites = (out.json.citations ?? []).map(c => {
    const p = norm(c.path), win = windowAt(p, Number(c.line), 4), ids = idents(c.claim);
    return { ...c, path: p, verified: !!win && (!ids.length || ids.some(t => win.includes(t))) };
  });
  const verified = cites.filter(c => c.verified);
  return { ok: true, answer: out.json.answer, confidence: verified.length ? out.json.confidence ?? "medium" : "low",
    citations: verified, dropped: cites.length - verified.length, grounded: verified.length > 0, model: out.model };
}

const IDEAS_SCHEMA = { type: "object", properties: { ideas: { type: "array", items: { type: "object", properties: {
  title: { type: "string" }, pitch: { type: "string" }, player_moment: { type: "string" }, kind: { enum: ["mechanic", "look", "sim", "tool", "perf"] },
  serves: { type: "string" }, touches: { type: "array", items: { type: "string" } }, effort: { enum: ["S", "M", "L"] }, risk: { type: "string" } },
  required: ["title", "pitch", "player_moment", "kind"] } } }, required: ["ideas"] };
const IDEATE_SYSTEM = `You are a senior game designer pitching to the owner of Axiom, an original voxel sandbox (Rust + wgpu) with simulated
water/sand/heat, planets, factories, spells and a dev swarm. Pitch ideas that make a concrete player moment better.
Rules: original ideas only (never recreate a specific existing game, its characters or look); no new proper nouns or lore
(use plain descriptive words); prefer ideas that reuse systems that already exist; name the owner priority (P<n>) it serves
when one fits; each idea needs one sentence describing exactly what the player sees or does differently.`;
const JUDGE_SCHEMA = { type: "object", properties: { ranked: { type: "array", items: { type: "object", properties: {
  id: { type: "integer" }, fit: { type: "integer" }, delight: { type: "integer" }, feasibility: { type: "integer" }, originality: { type: "integer" },
  duplicate_of: { type: "integer" }, note: { type: "string" } }, required: ["id", "fit", "delight", "feasibility", "originality"] } } }, required: ["ranked"] };
const JUDGE_SYSTEM = `You judge game feature pitches for a voxel sandbox. Score each 1-5 on fit (to the owner priorities given),
delight (how much a player would feel it), feasibility (small, reuses existing systems) and originality. Mark duplicate_of with
the id of a better pitch that says the same thing. Be harsh: generic ideas ("add more biomes") score 1 on originality.`;

export async function ideate(theme, max = 6) {
  let priorities = "", bar = "";
  try { priorities = readFileSync(path.join(root, "tools/axiom-dev/OWNER_PRIORITIES.md"), "utf8").split("\n").filter(l => /^- P\d/.test(l)).join("\n").slice(0, 3500); } catch { /* none */ }
  try { bar = (JSON.parse(readFileSync(path.join(root, "tools/axiom-dev/look/craft-bar.json"), "utf8")).dimensions ?? []).map(d => `- ${d.key ?? d.id}: ${d.bar ?? ""}`).join("\n").slice(0, 2500); } catch { /* none */ }
  const crit = findings();
  const prompt = `THEME: ${theme}\n\nOWNER PRIORITIES:\n${priorities}\n\nCRAFT BAR:\n${bar}\n${crit ? `\nOPEN CRITIC FINDINGS:\n${crit}\n` : ""}\nPitch 5 ideas.`;
  const who = proposers(false);
  if (!who.length) return { ok: false, error: "no model available" };
  const pitched = await Promise.all(who.map(async w => ({ w: w.name, out: await w.ask({ system: IDEATE_SYSTEM, prompt, schema: IDEAS_SCHEMA, purpose: "studio-ideate", maxOutputTokens: 7000, timeoutMs: 300_000 }) })));
  const pool = pitched.flatMap(p => (p.out.ok ? p.out.json?.ideas ?? [] : []).map(i => ({ ...i, by: p.w }))).slice(0, 18).map((i, id) => ({ ...i, id }));
  if (!pool.length) return { ok: false, error: pitched.map(p => `${p.w}: ${p.out.skipped || p.out.error}`).join("; ") };
  const j = await strong({ system: JUDGE_SYSTEM, prompt: `THEME: ${theme}\nPRIORITIES:\n${priorities.slice(0, 1500)}\n\n` + pool.map(i => `#${i.id} [${i.kind}] ${i.title}: ${i.pitch} | Player: ${i.player_moment}`).join("\n"),
    schema: JUDGE_SCHEMA, purpose: "studio-ideate-judge", maxOutputTokens: 5000, timeoutMs: 300_000 });
  const scores = new Map((j.ok ? j.json.ranked ?? [] : []).map(r => [r.id, r]));
  const total = s => (s ? s.fit * 1.2 + s.delight * 1.5 + s.feasibility + s.originality : 0);
  const ideas = pool.filter(i => !(scores.get(i.id)?.duplicate_of >= 0 && scores.get(i.id).duplicate_of !== i.id))
    .map(i => ({ ...i, score: scores.get(i.id) ?? null, total: +total(scores.get(i.id)).toFixed(1) }))
    .sort((a, b) => b.total - a.total).slice(0, max);
  const failed = pitched.filter(p => !p.out.ok).map(p => `${p.w}: ${p.out.skipped || p.out.error}`);
  const result = { ok: true, theme, ideas, models: who.map(w => w.name), judge: j.ok ? j.model : "unjudged", ...(j.ok ? {} : { judge_error: j.error }), ...(failed.length ? { proposer_errors: failed } : {}), at: Date.now() };
  mkdirSync(ideasDir, { recursive: true });
  writeFileSync(path.join(ideasDir, "latest.json"), JSON.stringify(result, null, 1));
  writeFileSync(path.join(ideasDir, new Date().toISOString().replace(/[:.]/g, "-").slice(0, 19) + ".json"), JSON.stringify(result, null, 1));
  return result;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [cmd, ...rest] = process.argv.slice(2);
  const i = rest.indexOf("--max"), max = i >= 0 ? Number(rest[i + 1]) : 6;
  const free = rest.filter((a, k) => !a.startsWith("--") && (i < 0 || k !== i + 1));
  const out = cmd === "ask" && free[0] ? await ask(free[0], free.slice(1))
    : cmd === "ideate" && free[0] ? await ideate(free[0], max)
    : { ok: false, error: 'usage: studio-cli.mjs ask "question" [paths...] | ideate "theme" [--max 6]' };
  console.log(JSON.stringify(out, null, 1));
  process.exit(out.ok ? 0 : 1);
}
