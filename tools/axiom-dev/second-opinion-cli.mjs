// Second opinion from a Google model: read-only, bounded, one call per command. See google-provider.mjs.
//
//   node tools/axiom-dev/second-opinion-cli.mjs doctor [--live]      setup, resolved models, caps, today's use
//   node tools/axiom-dev/second-opinion-cli.mjs review [paths...] [--staged] [--title "what changed"] [--cheap]
//   node tools/axiom-dev/second-opinion-cli.mjs ask "question" [--file path[:from-to]]... [--cheap]
//   node tools/axiom-dev/second-opinion-cli.mjs usage
// Add `--via openrouter [--model id]` to any command to use openrouter-provider.mjs (default amazon/ergo-1.0).
//
// review sends the working-tree (or staged) diff of the given paths; ask sends only the question and the
// named line ranges. Output is JSON on stdout. Exit 0 = answered, 3 = skipped (not configured, capped or
// limited), 1 = failed.
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { askGoogle, googleModels, googleStatus, reviewDiff } from "./google-provider.mjs";
import { askOpenRouter, openRouterModels, openRouterStatus, reviewOpenRouter } from "./openrouter-provider.mjs";

const root = path.resolve(fileURLToPath(new URL("../..", import.meta.url)));
const [command, ...rest] = process.argv.slice(2);
const flag = name => rest.includes("--" + name);
const values = name => rest.flatMap((a, i) => (a === "--" + name && rest[i + 1] ? [rest[i + 1]] : []));
const VALUE_FLAGS = new Set(["--title", "--file", "--via", "--model"]);
const viaOpenRouter = values("via")[0] === "openrouter";
const positional = rest.filter((a, i) => !a.startsWith("--") && !VALUE_FLAGS.has(rest[i - 1]));
const print = value => console.log(JSON.stringify(value, null, 1));
const finish = out => { print(out); process.exit(out.ok ? 0 : out.skipped ? 3 : 1); };

if (command === "doctor" && viaOpenRouter) {
  const status = openRouterStatus();
  let models = null, live = null;
  try { const m = await openRouterModels({ refresh: flag("live") }); models = { strong: m.strong, cheap: m.cheap }; } catch (e) { models = { error: e.message }; }
  if (flag("live") && !status.blocked) {
    const out = await askOpenRouter({ role: "cheap", system: "Reply with the single word: ready", prompt: "ping", purpose: "doctor", maxOutputTokens: 256 });
    live = out.ok ? { ok: true, model: out.model, ms: out.ms, usage: out.usage, usd: out.usd, reply: out.text.trim().slice(0, 40) } : out;
  }
  print({ ...status, models, live });
} else if (command === "doctor") {
  const status = googleStatus();
  let models = null, live = null;
  if (status.backend !== "none") try { models = await googleModels({ refresh: flag("live") }); } catch (e) { models = { error: e.message }; }
  if (flag("live") && !status.blocked) {
    const out = await askGoogle({ role: "cheap", system: "Reply with the single word: ready", prompt: "ping", purpose: "doctor", maxOutputTokens: 256 });
    live = out.ok ? { ok: true, model: out.model, ms: out.ms, usage: out.usage, reply: out.text.trim().slice(0, 40) } : out;
  }
  print({ ...status, models, live,
    next: status.backend === "none" ? "Set GEMINI_API_KEY (Google AI Studio key; set a spend cap in the console), or install the Antigravity CLI and set AXIOM_AGY_PATH. Then run: doctor --live"
      : live?.ok ? "Ready. Swarm: add --cross-review. By hand: second-opinion-cli.mjs review <paths>"
      : flag("live") ? "The live call failed; see live.error" : "Run doctor --live to make one small real call" });
} else if (command === "review") {
  const safe = positional.filter(p => /^[\w./\\-]+$/.test(p) && !p.includes(".."));
  const diff = spawnSync("git", ["diff", "--no-color", ...(flag("staged") ? ["--staged"] : []), "--", ...safe],
    { cwd: root, encoding: "utf8", maxBuffer: 16 * 1024 * 1024 }).stdout ?? "";
  const args = { title: values("title")[0] ?? safe.join(", "), diff, role: flag("cheap") ? "cheap" : "strong", purpose: "cli-review" };
  finish(viaOpenRouter ? await reviewOpenRouter({ ...args, model: values("model")[0] }) : await reviewDiff(args));
} else if (command === "ask" && positional[0]) {
  const excerpts = values("file").map(spec => {
    const [, file, from, to] = spec.match(/^(.*?)(?::(\d+)-(\d+))?$/);
    const absolute = path.resolve(root, file);
    if (!absolute.startsWith(root + path.sep)) return `# ${file}: outside the repository, not sent`;
    const lines = readFileSync(absolute, "utf8").split(/\r?\n/);
    const a = from ? Number(from) : 1, b = Math.min(lines.length, to ? Number(to) : a + 199);
    return `# ${file}:${a}-${b}\n${lines.slice(a - 1, b).join("\n")}`;
  });
  const out = await (viaOpenRouter ? a => askOpenRouter({ ...a, model: values("model")[0] }) : askGoogle)({ role: flag("cheap") ? "cheap" : "strong", purpose: "cli-ask",
    system: "You answer one engineering question about a Rust + wgpu voxel game engine from the excerpts given. Be specific and short: the answer, then the evidence (file:line). Say what you cannot tell from the excerpts instead of guessing.",
    prompt: `${positional[0]}\n\n${excerpts.join("\n\n")}` });
  finish(out.ok ? { ok: true, answer: out.text.trim(), model: out.model, usage: out.usage, ms: out.ms } : out);
} else if (command === "usage") {
  print(viaOpenRouter ? openRouterStatus() : googleStatus());
} else {
  console.error("Usage: second-opinion-cli.mjs doctor [--live] | review [paths...] [--staged] [--title t] [--cheap] | ask \"question\" [--file path[:from-to]]... | usage");
  process.exit(2);
}
