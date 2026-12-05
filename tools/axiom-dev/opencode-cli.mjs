// OpenCode with every provider the owner has, started from this repository.
//
//   node tools/axiom-dev/opencode-cli.mjs setup        connect Claude Agent, restart the server with the keys, report
//   node tools/axiom-dev/opencode-cli.mjs doctor       what is installed, connected and loaded; changes nothing
//   node tools/axiom-dev/opencode-cli.mjs keys         restart the background server so it holds the keys
//   node tools/axiom-dev/opencode-cli.mjs sync         rewrite .opencode/agents from .claude/agents (one source)
//   node tools/axiom-dev/opencode-cli.mjs <anything>   passed to OpenCode (run, models, stats, ...); none = the TUI
//
// The desktop app installs the CLI beside itself and not on PATH; opencodePath() finds it. API keys are resolved
// when this runs (provider-hub.mjs resolveKeys: environment, Windows user environment, Cline's store) and passed
// in the environment of the OpenCode process, so the background server holds them in memory only. A server the
// desktop app started by itself after a reboot has only what the user environment holds; run `keys` again.
// The Claude plan is reached through OpenCode's own Claude Agent provider, which runs Claude Code under its
// existing login. Project configuration: opencode.jsonc and .opencode/ at the repository root.
import { spawnSync } from "node:child_process";
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { opencodePath, resolveKeys } from "./provider-hub.mjs";

const root = path.resolve(fileURLToPath(new URL("../..", import.meta.url)));
const [command, ...rest] = process.argv.slice(2);
const bin = opencodePath();
if (!bin) { console.error("OpenCode is not installed (desktop app or `opencode` on PATH); set AXIOM_OPENCODE_PATH to its CLI."); process.exit(2); }
const keys = resolveKeys();
const env = { ...process.env, ...keys };
const run = (args, options = {}) => spawnSync(bin, args, { cwd: root, env, encoding: "utf8", windowsHide: true, ...options });
const text = args => { const out = run(args, { timeout: 90_000 }); return ((out.stdout ?? "") + (out.stderr ?? "")).replace(/\x1b\[[0-9;?]*[A-Za-z]/g, "").trim(); };
const json = args => { try { return JSON.parse(run(args, { timeout: 60_000, maxBuffer: 32 << 20 }).stdout); } catch { return null; } };

// .claude/agents is the source: same prompt, OpenCode frontmatter. Claude tiers stay on the Claude plan; the two
// read-only helpers move to the NVIDIA build API, which has no per-token charge.
const AGENT_MODEL = { haiku: "claude-agent/haiku", sonnet: "claude-agent/sonnet", opus: "claude-agent/opus", fable: "claude-agent/fable" };
const FREE_READER = "nvidia/nvidia/nemotron-3.5-lightning-30b-a3b";
const ACTION = { Read: ["read"], Grep: ["grep"], Glob: ["glob"], Edit: ["edit"], Write: ["edit"], Bash: [] };
function syncAgents() {
  const from = path.join(root, ".claude", "agents"), to = path.join(root, ".opencode", "agents");
  mkdirSync(to, { recursive: true });
  for (const name of readdirSync(from).filter(n => n.endsWith(".md"))) {
    const raw = readFileSync(path.join(from, name), "utf8"), head = raw.match(/^---\r?\n([\s\S]*?)\r?\n---\r?\n/);
    if (!head) continue;
    const field = key => head[1].match(new RegExp("^" + key + ":\\s*(.+)$", "m"))?.[1].trim() ?? "";
    const tools = field("tools").split(",").map(t => t.trim()).filter(Boolean), writes = tools.includes("Edit") || tools.includes("Write");
    const model = writes ? `${AGENT_MODEL[field("model")] ?? AGENT_MODEL.sonnet}${field("effort") ? "#" + field("effort") : ""}` : FREE_READER;
    const allow = [...new Set(tools.flatMap(t => ACTION[t] ?? []))].map(a => `  - { action: ${a}, resource: "*", effect: allow }`);
    // Bash in these agents is for the two commands their prompts name.
    if (tools.includes("Bash")) allow.push('  - { action: shell, resource: "cargo check *", effect: allow }', '  - { action: shell, resource: "node tools/axiom-dev/improve-cli.mjs *", effect: allow }');
    writeFileSync(path.join(to, name), ["---", `description: ${JSON.stringify(field("description"))}`, "mode: subagent", `model: ${model}`, ...(writes ? [] : ["steps: 12"]),
      "permissions:", '  - { action: "*", resource: "*", effect: deny }', ...allow, "---", raw.slice(head[0].length).trimStart()].join("\n"));
    console.log(`${name}: ${model}`);
  }
}
function restartWithKeys() {
  const out = text(["service", "restart"]);
  console.log(`server restarted with ${Object.keys(keys).join(", ") || "no keys"}${out ? "\n  " + out.split("\n").pop() : ""}`);
}
function report() {
  let integrations = [];
  // A server that has just restarted answers before its integrations are loaded.
  for (let i = 0; i < 10 && !integrations.some(n => n.connections?.length); i++) {
    integrations = json(["api", "integration.list"])?.data ?? [];
    if (!integrations.some(n => n.connections?.length)) Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 1500);
  }
  const connected = integrations.filter(i => i.connections?.length);
  const models = text(["models"]).split(/\r?\n/).filter(Boolean);
  const count = prefix => models.filter(m => m.startsWith(prefix + "/")).length;
  console.log(`OpenCode ${text(["--version"])} at ${bin}`);
  console.log(`keys found: ${Object.keys(keys).join(", ") || "none"}`);
  console.log(`connected: ${connected.map(i => `${i.name} (${i.connections.map(c => c.type ?? "saved").join(", ")})`).join("; ") || "nothing"}`);
  console.log(`models: ${["claude-agent", "nvidia", "openrouter", "google", "anthropic", "opencode"].map(p => `${p} ${count(p)}`).join(", ")}`);
  const agents = (json(["debug", "agents"]) ?? []).filter(a => !a.hidden).map(a => `${a.id}${a.model ? ` (${a.model.id ?? a.model}${a.model.variant ? "#" + a.model.variant : ""})` : ""}`);
  console.log(`agents: ${agents.join(", ")}`);
}

if (command === "setup") {
  // External method: OpenCode stores a reference to the Claude Code login, not a credential of its own.
  if (!(json(["api", "integration.list"])?.data ?? []).find(i => i.id === "claude-agent")?.connections?.length)
    console.log(text(["auth", "login", "claude-agent"]).split("\n").filter(l => /Connected|not|error/i.test(l)).join("\n") || "Claude Agent: connect did not report");
  restartWithKeys();
  report();
} else if (command === "keys") restartWithKeys();
else if (command === "sync") syncAgents();
else if (command === "doctor") report();
// A headless run waits on a piped stdin that never closes; only a terminal is passed through.
else process.exit(spawnSync(bin, command ? [command, ...rest] : [], { cwd: root, env, stdio: [process.stdin.isTTY ? "inherit" : "ignore", "inherit", "inherit"] }).status ?? 1);
