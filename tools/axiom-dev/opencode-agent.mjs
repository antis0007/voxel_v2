// OpenCode as a swarm lane: one headless `opencode run` per row, on any model OpenCode can reach (the Claude plan
// through claude-agent/*, NVIDIA, OpenRouter, a Gemini key). Same result shape as runOpenRouterAgent.
//
// The sandbox is the agent definition, not this file: .opencode/agents/swarm-builder.md may read, search, edit
// outside the protected paths and run the fixed compile check; swarm-scout.md may only read and search. `--auto`
// approves what those rules do not deny. A write to a path isProtected() names still ends the run and is
// reported, as on the agy and OpenRouter lanes, in case the agent file was loosened.
//
//   node tools/axiom-dev/opencode-agent.mjs "question" [--model provider/model] [--write]     one run, for trying a model
//
// runOpenCodeAgent resolves { ok, text, usage, cost, files, turns, protectedWrite, error }; it never rejects.
import { spawn } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { opencodePath, resolveKeys } from "./provider-hub.mjs";

const here = path.resolve(fileURLToPath(new URL("../..", import.meta.url)));
export const OPENCODE_MODEL = () => process.env.AXIOM_OPENCODE_MODEL || "nvidia/nvidia/nemotron-3-ultra-550b-a55b";
const ARG_LIMIT = 12_000; // a Windows command line holds 32,767 characters; longer prompts travel as an attached file

export function runOpenCodeAgent({ system = "", prompt, root = here, readOnly = false, model = OPENCODE_MODEL(), timeoutMs = 20 * 60_000,
  isProtected = () => false, onStep = () => {}, signal, title = "swarm" }) {
  return new Promise(resolve => {
    const usage = { input_tokens: 0, output_tokens: 0, cache_read_input_tokens: 0, cache_creation_input_tokens: 0 }, files = new Set();
    let cost = 0, turns = 0, text = "", protectedWrite = "", buffer = "", stderr = "", settled = false;
    const done = extra => { if (settled) return; settled = true; clearTimeout(timer); resolve({ ok: false, text, usage, cost, files: [...files], turns, protectedWrite, ...extra }); };
    const bin = opencodePath();
    if (!bin) return resolve({ ok: false, text, usage, cost, files: [], turns, protectedWrite, error: "OpenCode is not installed", skipped: "not installed" });
    const task = (system ? system.trim() + "\n\n" : "") + prompt;
    const args = ["run", "--auto", "--archived", "--format", "json", "--agent", readOnly ? "swarm-scout" : "swarm-builder", "--model", model, "--title", String(title).slice(0, 60)];
    if (task.length > ARG_LIMIT) {
      const dir = path.join(root, "target", "axiom-dev", "opencode"); mkdirSync(dir, { recursive: true });
      const file = path.join(dir, `task-${Date.now()}-${Math.random().toString(36).slice(2, 8)}.md`);
      writeFileSync(file, task);
      args.push("--file", file, "The attached file is your whole task. Do exactly what it says and finish with the reply it asks for.");
    } else args.push(task);
    const child = spawn(bin, args, { cwd: root, windowsHide: true, stdio: ["ignore", "pipe", "pipe"], env: { ...process.env, ...resolveKeys() } });
    const timer = setTimeout(() => { child.kill(); done({ error: `timed out after ${Math.round(timeoutMs / 60_000)} min` }); }, timeoutMs);
    signal?.addEventListener("abort", () => { child.kill(); done({ error: "stopped" }); }, { once: true });
    const onEvent = event => {
      const part = event.part ?? {};
      if (event.type === "text" && part.text) text = part.text;
      else if (event.type === "step_finish") {
        turns++; cost += Number(part.cost) || 0;
        usage.input_tokens += part.tokens?.input ?? 0; usage.output_tokens += (part.tokens?.output ?? 0) + (part.tokens?.reasoning ?? 0);
        usage.cache_read_input_tokens += part.tokens?.cache?.read ?? 0; usage.cache_creation_input_tokens += part.tokens?.cache?.write ?? 0;
      } else if (event.type === "tool_use") {
        const input = part.state?.input ?? {}, named = typeof input.path === "string" ? path.relative(root, path.resolve(root, input.path)).replaceAll("\\", "/") : "";
        const wrote = /^(edit|write|patch)$/.test(part.tool) && part.state?.status === "completed";
        if (wrote && named && !named.startsWith("..")) {
          files.add(named);
          if (isProtected(named)) { protectedWrite = named; child.kill(); }
        }
        onStep(part.tool, { ...input, path: named || input.path, wrote });
      } else if (event.type === "error") stderr += JSON.stringify(event.error ?? event).slice(0, 400);
    };
    child.stdout.setEncoding("utf8").on("data", chunk => {
      buffer += chunk;
      for (let i; (i = buffer.indexOf("\n")) >= 0;) { const line = buffer.slice(0, i); buffer = buffer.slice(i + 1); if (line.trim()) { try { onEvent(JSON.parse(line)); } catch { stderr += line.slice(0, 200); } } }
    });
    child.stderr.setEncoding("utf8").on("data", chunk => { stderr = (stderr + chunk).slice(-2000); });
    child.once("error", error => done({ error: "could not start OpenCode: " + error.message }));
    child.once("close", code => {
      const limited = /rate.?limit|quota|429|usage limit|credit/i.test(stderr);
      if (protectedWrite) done({ error: "wrote a protected path" });
      else if (code === 0 && text) done({ ok: true });
      else done({ error: (stderr.trim().split("\n").pop() || `OpenCode exited with code ${code} and no reply`).slice(0, 300), noResult: code === 0, ...(limited ? { skipped: "provider limit" } : {}) });
    });
  });
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const rest = process.argv.slice(2), at = rest.indexOf("--model"), model = at >= 0 ? rest[at + 1] : undefined;
  const prompt = rest.filter((a, i) => !a.startsWith("--") && rest[i - 1] !== "--model").join(" ");
  if (!prompt) { console.error('usage: node tools/axiom-dev/opencode-agent.mjs "question" [--model provider/model] [--write]'); process.exit(2); }
  const out = await runOpenCodeAgent({ prompt, model, readOnly: !rest.includes("--write"), onStep: (name, a) => console.error(`  ${name} ${String(a.path ?? a.pattern ?? a.command ?? "").slice(-80)}`) });
  console.log(JSON.stringify(out, null, 1));
  process.exit(out.ok ? 0 : 1);
}
