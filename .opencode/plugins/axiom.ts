// Axiom in OpenCode: what Claude Code gets from .claude/rules, .claude/settings.json hooks and the dev tools.
//
// - Tools: axiom_limits (tools/axiom-dev/limits-cli.mjs), axiom_second_opinion (second-opinion-cli.mjs) and axiom_gaps (critic-cli.mjs).
// - Path rules: a .claude/rules/*.md file joins a session's system prompt the first time a tool touches a path its
//   `paths:` frontmatter matches, and stays for that session (also across compaction).
// - Workflow bridge: writing tools report to scripts/workflow.py exactly as Claude Code's Pre/PostToolUse hooks do,
//   so `workflow.py verify` knows which files this session changed. Shell commands get the session's task key.
import { Plugin } from "@opencode/plugin"
import { spawn } from "node:child_process"
import { readdirSync, readFileSync } from "node:fs"
import path from "node:path"

type Run = { code: number | null; out: string }
function run(cwd: string, command: string, args: string[], options: { input?: string; timeoutMs?: number; signal?: AbortSignal } = {}): Promise<Run> {
  return new Promise((resolve) => {
    let out = ""
    const child = spawn(command, args, { cwd, windowsHide: true, signal: options.signal })
    const timer = setTimeout(() => child.kill(), options.timeoutMs ?? 60_000)
    child.stdout.on("data", (d) => (out += d))
    child.stderr.on("data", (d) => (out += d))
    child.on("error", (error) => { clearTimeout(timer); resolve({ code: null, out: String(error.message) }) })
    child.on("close", (code) => { clearTimeout(timer); resolve({ code, out }) })
    child.stdin.end(options.input ?? "")
  })
}

// Built-in tools this repository has no use for. With Code Mode denied (opencode.jsonc) every tool's schema is sent
// on each request, so these are left out of the request: media generation, timers, OpenCode's own worktrees (this
// tree is shared between sessions on purpose), session housekeeping and MCP resource browsing (no MCP server here).
// Delete an alternative to give the model that tool again.
const UNUSED_TOOLS = /^(generate_(image|video)|automation_|opencode_(worktree_|session_|models$|list_mcp_|read_mcp_))/

// ---- path rules ----
type Rule = { name: string; text: string; tests: RegExp[] }
const globRe = (glob: string) => new RegExp("^" + glob.split("**").map((part) => part.split("*").map((s) => s.replace(/[.+?^${}()|[\]\\]/g, "\\$&")).join("[^/]*")).join(".*") + "$", "i")
function loadRules(root: string): Rule[] {
  const dir = path.join(root, ".claude", "rules")
  let names: string[] = []
  try { names = readdirSync(dir).filter((n) => n.endsWith(".md")) } catch { /* no rules folder */ }
  return names.flatMap((name) => {
    const raw = readFileSync(path.join(dir, name), "utf8")
    const head = raw.match(/^---\r?\n([\s\S]*?)\r?\n---\r?\n/)
    const globs = [...(head?.[1] ?? "").matchAll(/^\s*-\s*"?([^"\r\n]+?)"?\s*$/gm)].map((m) => m[1])
    return globs.length ? [{ name, text: raw.slice(head![0].length).trim(), tests: globs.map(globRe) }] : []
  })
}
/** Repository-relative paths a tool call names: path-like fields, and the file headers of a patch. */
function pathsOf(root: string, input: unknown): string[] {
  const found: string[] = []
  const rel = (value: string) => {
    const full = path.isAbsolute(value) ? value : path.join(root, value)
    const r = path.relative(root, full).replaceAll("\\", "/")
    if (r && !r.startsWith("..")) found.push(r)
  }
  for (const [key, value] of Object.entries((input ?? {}) as Record<string, unknown>)) {
    if (typeof value !== "string") continue
    if (/^(path|filePath|file_path|file)$/.test(key)) rel(value)
    else if (/patch/i.test(key)) for (const m of value.matchAll(/^\*\*\* (?:Update|Add|Delete) File: (.+)$/gm)) rel(m[1].trim())
  }
  return found
}

export default Plugin.define({
  id: "axiom",
  async setup(ctx) {
    const root = ctx.location.project?.directory ?? ctx.location.directory
    const tool = (script: string) => path.join(root, "tools", "axiom-dev", script)

    // ---- tools ----
    await ctx.tool.transform((editor) => {
      editor.add({
        name: "axiom_limits",
        description: "What is left on every AI subscription and API key (Claude plan windows, Antigravity plan, NVIDIA, OpenRouter credit, swarm budget), with routing advice. Readings up to 5 minutes old are reused; fresh=true reads every source again.",
        input: { type: "object", properties: { fresh: { type: "boolean" } }, additionalProperties: false },
        options: { codemode: false },
        execute: async (input, context) => {
          const out = await run(root, "node", [tool("limits-cli.mjs"), ...((input as { fresh?: boolean }).fresh ? ["--fresh"] : [])], { timeoutMs: 120_000, signal: context.signal })
          return { content: out.out.trim() || "limits could not be read" }
        },
      })
      editor.add({
        name: "axiom_second_opinion",
        description: "Read-only second opinion from a Google model on the Antigravity plan (a few calls a day, so batch). mode=review sends the working-tree diff of `paths` with `title`; mode=ask sends `question` and the named `files` (path or path:from-to). Returns JSON; skipped=true means capped or limited.",
        input: {
          type: "object",
          properties: {
            mode: { type: "string", enum: ["review", "ask"] }, question: { type: "string" }, title: { type: "string" },
            paths: { type: "array", items: { type: "string" } }, files: { type: "array", items: { type: "string" } }, cheap: { type: "boolean" },
          },
          required: ["mode"], additionalProperties: false,
        },
        options: { codemode: false },
        execute: async (input, context) => {
          const a = input as { mode: string; question?: string; title?: string; paths?: string[]; files?: string[]; cheap?: boolean }
          const args = a.mode === "ask"
            ? ["ask", a.question ?? "", ...(a.files ?? []).flatMap((f) => ["--file", f])]
            : ["review", ...(a.paths ?? []), ...(a.title ? ["--title", a.title] : [])]
          const out = await run(root, "node", [tool("second-opinion-cli.mjs"), ...args, ...(a.cheap ? ["--cheap"] : [])], { timeoutMs: 240_000, signal: context.signal })
          return { content: out.out.trim().slice(0, 12_000) || "no answer" }
        },
      })
      editor.add({
        name: "axiom_gaps",
        description: "The gap critic: vision models (NVIDIA Nemotron, Google Neon) hold game stills against the craft bar. action=list: open gaps, worst first (priority filters, e.g. P7). action=scores: latest score per dimension. action=brief: the full work brief for one gap `id`. action=look: capture `scene` now and critique it (about two minutes, uses the GPU; google=true makes Neon the critic). Stills are under target/axiom-dev/swarm/critic/stills.",
        input: {
          type: "object",
          properties: {
            action: { type: "string", enum: ["list", "scores", "brief", "look"] }, priority: { type: "string" }, id: { type: "string" },
            scene: { type: "string" }, google: { type: "boolean" },
          },
          required: ["action"], additionalProperties: false,
        },
        options: { codemode: false },
        execute: async (input, context) => {
          const a = input as { action: string; priority?: string; id?: string; scene?: string; google?: boolean }
          const safe = (s: string | undefined, re: RegExp) => (s && re.test(s) ? s : "")
          const id = safe(a.id, /^G[0-9A-F]{8}$/), scene = safe(a.scene, /^[\w-]{1,40}$/), priority = safe(a.priority, /^P\d{1,2}$/)
          if (a.action === "brief") {
            if (!id) return { content: "brief needs a gap id such as G46BC86FF (action=list shows them)" }
            const out = await run(root, "node", ["-e", "import('./tools/axiom-dev/swarm-critic.mjs').then(m=>console.log(m.briefFor(process.cwd(),process.argv[1])||'unknown gap'))", id], { timeoutMs: 30_000, signal: context.signal })
            return { content: out.out.trim().slice(0, 12_000) || "no brief" }
          }
          if (a.action === "look" && !scene) return { content: "look needs a scene name (hills-static, quarter-static, now-eye-level, now-ridge-view, now-half-metre, ...)" }
          const args = a.action === "look" ? ["run", scene, ...(a.google ? ["--google"] : [])]
            : a.action === "scores" ? ["scores"] : ["list", ...(priority ? ["--priority", priority] : [])]
          const out = await run(root, "node", [tool("critic-cli.mjs"), ...args], { timeoutMs: a.action === "look" ? 600_000 : 30_000, signal: context.signal })
          return { content: out.out.trim().slice(0, 12_000) || "the critic printed nothing" }
        },
      })
    })

    // ---- path rules ----
    const rules = loadRules(root)
    const active = new Map<string, Set<string>>() // session -> rule file names, in the order they applied
    const noteRules = (sessionID: string, input: unknown) => {
      for (const file of pathsOf(root, input)) for (const rule of rules) {
        if (rule.tests.some((re) => re.test(file))) (active.get(sessionID) ?? active.set(sessionID, new Set()).get(sessionID)!).add(rule.name)
      }
    }
    await ctx.session.hook("context", (event) => {
      for (const id of Object.keys(event.tools)) if (UNUSED_TOOLS.test(id)) delete event.tools[id]
      for (const name of active.get(event.sessionID) ?? []) {
        const rule = rules.find((r) => r.name === name)
        if (rule) event.system.push({ type: "text", text: `Contract for the paths this session touched (.claude/rules/${name}):\n${rule.text}` })
      }
    })

    // ---- workflow bridge ----
    const hook = (name: "pre" | "post" | "prompt", event: Record<string, unknown>) =>
      run(root, "python", ["-I", path.join(root, "scripts", "workflow.py"), "hook", name], { input: JSON.stringify(event), timeoutMs: 10_000 })
    const taskKey = (sessionID: string) => "oc-" + sessionID
    // Edit-style tools name their file, so only that file is attributed; shell and patch are attributed by the
    // change in the dirty set between pre and post, as Claude Code's Bash tool is.
    const asClaude = (event: { tool: string; sessionID: string; id: string; input: unknown }) => {
      const named = event.tool === "edit" || event.tool === "write" ? pathsOf(root, event.input)[0] : undefined
      if (!named && event.tool !== "shell" && event.tool !== "patch") return null
      return { session_id: taskKey(event.sessionID), tool_use_id: event.id, tool_name: named ? "Edit" : "Bash", tool_input: named ? { file_path: path.join(root, named) } : {} }
    }
    let shellSession = ""
    await ctx.session.hook("prompt", async (event) => { await hook("prompt", { session_id: taskKey(event.sessionID), prompt: "" }) })
    await ctx.tool.hook("execute.before", async (event) => {
      noteRules(event.sessionID, event.input)
      if (event.tool === "shell") shellSession = event.sessionID
      const claude = asClaude(event)
      if (claude) await hook("pre", claude)
    })
    await ctx.tool.hook("execute.after", async (event) => {
      const claude = asClaude(event)
      if (claude) await hook("post", claude)
    })
    // `workflow.py verify` run from the shell tool binds to the calling session's task through this variable.
    await ctx.shell.hook("create.before", (event) => { if (shellSession) event.env.CLAUDE_CODE_SESSION_ID = taskKey(shellSession) })
  },
})
