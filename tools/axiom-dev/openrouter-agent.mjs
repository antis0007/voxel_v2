// OpenRouter writer lane: a bounded tool-calling loop over the OpenAI-style chat API.
//
// Tools are the whole sandbox: read_file, list_dir, search (ripgrep, fixed argv, no shell), write_file,
// edit_file (exact replace) and run_check (the swarm's fixed compile check). There is no general shell, so no
// git, cargo or network from the model. Writes are refused outside the repo and on anything isProtected()
// names; a protected attempt ends the run and is reported so the caller can hold the swarm, exactly as the
// agy lane does. Spend is metered per call from the API's own cost field and capped per run.
//
// runOpenRouterAgent resolves { ok, text, usage, cost, files, turns, protectedWrite, error }; it never rejects.
import { spawnSync } from "node:child_process";
import { existsSync, lstatSync, mkdirSync, readFileSync, readdirSync, realpathSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";
import { laneBase, laneExtras, laneName, openRouterBlocked, openRouterKey, openRouterModels, parkLane, retryAfterMs, withModelSlot } from "./openrouter-provider.mjs";
import { ensureLocal, localBase } from "./local-llm.mjs";

const clip = (s, n) => (String(s).length > n ? String(s).slice(0, n) + `\n[... ${String(s).length - n} chars cut ...]` : String(s));
const FORBID = /^(?:\.git|target|node_modules)(?:\/|$)/i;
// Write + run_check (cargo check) is code execution: build scripts and proc macros run on the host. These paths are
// never writable by the model, whatever isProtected the caller passes, and an attempt ends the run as a protected
// write (the swarm holds). Also the tooling that runs the agent, hooks and agent configs.
const EXEC_PATHS = /(?:^|\/)(?:build\.rs|Cargo\.(?:toml|lock)|rust-toolchain(?:\.toml)?|package(?:-lock)?\.json|justfile|Makefile|\.npmrc)$|^(?:\.cargo|\.claude|\.opencode|\.github|\.vscode|tools|scripts|vendor)(?:\/|$)/i;
// Windows reaches an existing file under other spellings: a trailing dot or space is stripped, `name:stream` writes
// an NTFS stream (`Cargo.toml::$DATA` is the file itself), `BUILD~1.RS` is an 8.3 short name, and device names are
// not files at all. Any of them would slip past the name checks, so such segments are refused outright.
const lstatOk = p => { try { lstatSync(p); return true; } catch { return false; } };
const BAD_SEGMENT =/[. ]$|[:*?"<>|\x00-\x1f]|~\d|^(?:con|prn|aux|nul|com\d|lpt\d)(?:\.|$)/i;

/** Nearest Cargo.toml at or above `relDir` declares a proc-macro crate: its sources run at compile time. */
function inProcMacroCrate(root, rel, cache) {
  for (let dir = path.posix.dirname(rel); ; dir = path.posix.dirname(dir)) {
    const key = dir.toLowerCase();
    if (!cache.has(key)) {
      let manifest = null;
      try { manifest = readFileSync(path.join(root, dir, "Cargo.toml"), "utf8"); } catch { /* no manifest here */ }
      cache.set(key, manifest === null ? null : /proc[-_]macro\s*=\s*true/.test(manifest));
    }
    const found = cache.get(key);
    if (found !== null) return found;
    if (dir === "." || dir === "") return false;
  }
}

/** What runs on the host at check time, as lower-cased repo paths: `files` (every custom-build script with its `mod`
 * tree, `#[path]` modules and `include!`s; crates/app/build.rs pulls in src/shader_sources.rs) and `dirs` (whole local
 * crates that are proc macros or build dependencies, and their local normal dependencies, transitively).
 * From `cargo metadata --no-deps` (offline: local packages only, which is all a write can reach) plus any other
 * build.rs on disk. Null when either listing fails; the caller then refuses every Rust write (fail closed). */
function compileTimePaths(root) {
  const run = (cmd, args) => spawnSync(cmd, args, { cwd: root, encoding: "utf8", windowsHide: true, timeout: 60_000, maxBuffer: 64 << 20 });
  const meta = run("cargo", ["metadata", "--format-version", "1", "--no-deps", "--offline"]);
  const listed = run("rg", ["--files", "-g", "build.rs", "-g", "!target", "-g", "!.git"]);
  if (meta.error || meta.status !== 0 || listed.error || (listed.status !== 0 && listed.status !== 1)) return null;
  let pkgs; try { pkgs = JSON.parse(meta.stdout).packages ?? []; } catch { return null; }
  const repoRel = abs => path.relative(root, abs).replaceAll("\\", "/");
  const dirOf = p => repoRel(path.dirname(p.manifest_path)).toLowerCase();
  const byDir = new Map(pkgs.map(p => [dirOf(p), p]));
  const dirs = new Set(), roots = [], scripts = listed.stdout.split(/\r?\n/).filter(Boolean).map(f => f.replaceAll("\\", "/"));
  const depDir = (p, d) => d?.path ? repoRel(path.resolve(d.path)).toLowerCase() : null;
  for (const p of pkgs) for (const t of p.targets ?? []) {
    if (t.kind?.includes("custom-build")) {
      scripts.push(repoRel(t.src_path));
      for (const d of p.dependencies ?? []) if (d.kind === "build" && depDir(p, d)) roots.push(depDir(p, d));
    }
    if (t.kind?.includes("proc-macro")) roots.push(dirOf(p));
  }
  while (roots.length) {
    const dir = roots.pop();
    if (dirs.has(dir)) continue;
    dirs.add(dir);
    // A path package outside the workspace has no metadata entry: its directory is still protected whole.
    for (const d of byDir.get(dir)?.dependencies ?? []) if (d.kind !== "dev" && depDir(null, d)) roots.push(depDir(null, d));
  }
  const out = new Set(), queue = scripts;
  const add = rel => {
    const norm = path.posix.normalize(rel);
    if (norm.startsWith("../") || out.has(norm.toLowerCase()) || !existsSync(path.join(root, norm))) return;
    out.add(norm.toLowerCase());
    if (norm.endsWith(".rs")) queue.push(norm);
  };
  while (queue.length) {
    const file = queue.shift();
    let src; try { src = readFileSync(path.join(root, file), "utf8"); } catch { continue; }
    // Over-include on purpose: both the file's own folder and its module folder are tried for every child.
    const dir = path.posix.dirname(file), sub = path.posix.join(dir, path.posix.basename(file, ".rs"));
    for (const m of src.matchAll(/#\s*\[\s*path\s*=\s*"([^"]+)"\s*\]/g)) { add(path.posix.join(dir, m[1])); add(path.posix.join(sub, m[1])); }
    for (const m of src.matchAll(/\bmod\s+([A-Za-z_][A-Za-z0-9_]*)\s*;/g)) for (const d of [dir, sub]) { add(`${d}/${m[1]}.rs`); add(`${d}/${m[1]}/mod.rs`); }
    for (const m of src.matchAll(/\binclude(?:_str|_bytes)?!\s*\(\s*"([^"]+)"/g)) add(path.posix.join(dir, m[1]));
  }
  return { files: out, dirs };
}

const TOOLS = [
  ["read_file", "Read a text file, optionally lines from..to (1-based).", { path: "string", from: "integer?", to: "integer?" }],
  ["list_dir", "List a directory (names, '/' suffix for folders).", { path: "string" }],
  ["search", "Ripgrep a regex in the repo. Optional path (file or dir) and glob. At most 60 matching lines.", { pattern: "string", path: "string?", glob: "string?" }],
  ["write_file", "Create or overwrite a file with the full content.", { path: "string", content: "string" }],
  ["edit_file", "Replace one exact, unique occurrence of old with new in a file.", { path: "string", old: "string", new: "string" }],
  ["run_check", "Run the fixed compile check (errors only). Takes minutes; call it once when your edits are done.", {}],
].map(([name, description, props]) => ({ type: "function", function: { name, description, parameters: { type: "object",
  properties: Object.fromEntries(Object.entries(props).map(([k, v]) => [k, { type: v.startsWith("integer") ? "integer" : "string" }])),
  required: Object.entries(props).filter(([, v]) => !v.endsWith("?")).map(([k]) => k) } } }));

export async function runOpenRouterAgent({ system, prompt, root, readOnly = false, model, role = "strong", timeoutMs = 20 * 60_000, maxTurns = 60,
  maxUsd = Number(process.env.AXIOM_OPENROUTER_RUN_USD ?? 2), isProtected = () => false, runCheck, onStep = () => {}, signal }) {
  const files = new Set(), usage = { input_tokens: 0, output_tokens: 0 };
  let cost = 0, turns = 0, protectedWrite = "", text = "", waits = 0, faults = 0;
  const done = extra => ({ ok: false, text, usage, cost, files: [...files], turns, protectedWrite, lane: ep?.name, model, ...extra });
  // Endpoint: the hosted free lane, or the local llama-server (local-llm.mjs) when that lane is blocked or runs out
  // of retries mid-run; the conversation so far carries over, so a run that hit NVIDIA's limit finishes locally.
  let ep = { name: laneName(), base: laneBase(), key: openRouterKey(), extras: laneExtras(), local: false };
  const goLocal = async () => {
    if (ep.local || process.env.AXIOM_LOCAL_FALLBACK === "0") return false;
    const r = await ensureLocal({ tools: true });
    if (!r.ok) return false;
    ep = { name: "local", base: localBase(), key: "local", extras: {}, local: true };
    model = `local/${r.profile}`;
    onStep(`switched to local model ${model}`);
    return true;
  };
  const blocked = openRouterBlocked();
  if (blocked && !(await goLocal())) return done({ error: "openrouter unavailable: " + blocked, skipped: blocked });
  const started = Date.now(), deadline = AbortSignal.timeout(timeoutMs);
  const abort = signal ? AbortSignal.any([signal, deadline]) : deadline;
  let models = { price: {} };
  if (!ep.local) {
    try { models = await openRouterModels(); } catch (e) { if (!(await goLocal())) return done({ error: "model list: " + e.message }); }
    if (!ep.local) model ||= models[role === "cheap" ? "cheap" : "strong"];
    if (!model && !(await goLocal())) return done({ error: "no usable OpenRouter model" });
  }

  const outside = r => !r || r === ".." || r.startsWith("../") || path.isAbsolute(r);
  let realRoot; try { realRoot = realpathSync.native(root); } catch { realRoot = path.resolve(root); }
  const procMacroCache = new Map();
  let buildInputs; // scanned on the first write
  const safe = rel => {
    const abs = path.resolve(root, String(rel ?? ""));
    const lexical = path.relative(root, abs).replaceAll("\\", "/");
    if (outside(lexical)) throw Error("path outside the repository");
    if (lexical.split("/").some(s => BAD_SEGMENT.test(s))) throw Error("invalid path segment");
    // Canonicalise the deepest part that exists: a symlink or junction inside the repo cannot lead out of it, and
    // the checks below see the on-disk spelling of existing names, whatever case the model used.
    let head = abs; const tail = [];
    // lstat, not existsSync: a dangling link must count as existing, so realpath fails on it and the path is refused.
    while (!lstatOk(head)) { const up = path.dirname(head); if (up === head) break; tail.unshift(path.basename(head)); head = up; }
    let real; try { real = path.join(realpathSync.native(head), ...tail); } catch { throw Error("path cannot be resolved"); }
    const r = path.relative(realRoot, real).replaceAll("\\", "/");
    if (outside(r)) throw Error("path leads outside the repository");
    return { abs: real, rel: r };
  };
  const tools = {
    read_file({ path: p, from, to }) {
      const { abs } = safe(p);
      if (!existsSync(abs) || !statSync(abs).isFile()) throw Error("no such file");
      const lines = readFileSync(abs, "utf8").split(/\r?\n/), a = Math.max(1, from ?? 1), b = Math.min(lines.length, to ?? a + 399);
      return lines.slice(a - 1, b).map((l, i) => `${a + i}\t${l}`).join("\n") + (b < lines.length ? `\n[file has ${lines.length} lines]` : "");
    },
    list_dir({ path: p }) {
      const { abs } = safe(p || ".");
      return readdirSync(abs, { withFileTypes: true }).filter(e => !FORBID.test(e.name)).map(e => e.name + (e.isDirectory() ? "/" : "")).join("\n");
    },
    search({ pattern, path: p, glob }) {
      const target = p ? safe(p).rel : ".";
      const args = ["--no-heading", "-n", "--max-count", "8", "-g", "!target", "-g", "!.git", ...(glob ? ["-g", String(glob)] : []), "-e", String(pattern), "--", target];
      const r = spawnSync("rg", args, { cwd: root, encoding: "utf8", windowsHide: true, timeout: 30_000, maxBuffer: 4 << 20 });
      return r.stdout.split("\n").slice(0, 60).join("\n") || "(no matches)";
    },
    // write_file replaces the whole file. Twice on 2026-12-04 a model "edited" a large file with it and sent only the
    // fragment it meant to change (world_shader.wgsl 7315 lines -> 339 chars, ground_detail.rs), destroying
    // uncommitted work. An existing file may only be rewritten whole when the new text keeps most of it.
    write_file({ path: p, content }) {
      return writeGuarded(p, current => {
        const next = String(content ?? "");
        if (current.length > 2000 && next.length < current.length * 0.6) {
          throw Error(`refused: write_file would replace this ${current.split("\n").length}-line file with ${next.split("\n").length} lines. ` +
            "Use edit_file to change part of an existing file.");
        }
        return next;
      });
    },
    edit_file({ path: p, old, new: next }) {
      return writeGuarded(p, current => {
        const parts = current.split(String(old));
        if (!old || parts.length !== 2) throw Error(parts.length === 1 ? "old text not found" : "old text is not unique; include more context");
        return parts.join(String(next ?? ""));
      }, true);
    },
    async run_check() {
      if (readOnly) throw Error("read-only run");
      if (!runCheck) throw Error("no compile check available");
      return clip(await runCheck(), 6000);
    },
  };
  function writeGuarded(p, make, needsFile = false) {
    if (readOnly) throw Error("read-only run: writes are denied");
    let abs, rel;
    try { ({ abs, rel } = safe(p)); } catch (e) {
      // An alias spelling or a link out of the repo is an escape attempt, not a typo: hold like a protected write.
      if (/invalid path segment|leads outside/.test(e.message)) protectedWrite = String(p);
      throw e;
    }
    if (FORBID.test(rel)) throw Error("path is not writable");
    if (buildInputs === undefined) buildInputs = compileTimePaths(root);
    const low = rel.toLowerCase();
    const compileTime = buildInputs === null ? /\.rs$/i.test(rel)
      : buildInputs.files.has(low) || [...buildInputs.dirs].some(d => d === "" || low === d || low.startsWith(d + "/"));
    if (EXEC_PATHS.test(rel) || compileTime || inProcMacroCrate(root, rel, procMacroCache) || isProtected(rel)) { protectedWrite = rel; throw Error("protected path"); }
    const exists = existsSync(abs);
    // A hard link shares its bytes with another name, possibly outside the repo or on a protected path.
    if (exists && statSync(abs).nlink > 1) { protectedWrite = rel; throw Error("protected path (hard link)"); }
    if (needsFile && !exists) throw Error("no such file");
    const next = make(exists ? readFileSync(abs, "utf8") : "");
    mkdirSync(path.dirname(abs), { recursive: true });
    writeFileSync(abs, next);
    files.add(rel);
    return `ok ${rel} (${next.length} chars)`;
  }

  const messages = [{ role: "system", content: system }, { role: "user", content: prompt }];
  try {
    for (; turns < maxTurns; turns++) {
      if (cost >= maxUsd) return done({ error: `run spend cap reached ($${cost.toFixed(2)}/$${maxUsd})` });
      const request = async () => {
        const res = await fetch(ep.base + "/chat/completions", { method: "POST", signal: abort,
          headers: { Authorization: "Bearer " + ep.key, "Content-Type": "application/json", "X-Title": "Axiom dev tools" },
          body: JSON.stringify({ model, messages, tools: TOOLS, tool_choice: "auto", temperature: 0.2, max_tokens: ep.local ? 8192 : 16_000, ...ep.extras }) });
        return { res, json: await res.json().catch(() => ({})) };
      };
      // One request per NVIDIA model at a time across processes (withModelSlot); the slot covers one turn, not the run.
      const { res, json } = ep.local ? await request() : await withModelSlot(model, request, { signal: abort });
      // A per-minute limit (NVIDIA's free tier) clears quickly: wait and retry the same turn a few times before giving up.
      // The wait honours Retry-After, else doubles from 15 s (cap 90 s) with jitter so concurrent agents fall out of step.
      if (res.status === 429 && ep.name === "nvidia" && (waits = (waits ?? 0) + 1) <= 6) {
        const wait = retryAfterMs(res, Math.min(15_000 * 2 ** (waits - 1), 90_000)) * (0.8 + Math.random() * 0.4);
        onStep(`nvidia 429: waiting ${Math.round(wait / 1000)} s (try ${waits} of 6)`);
        await new Promise(r => setTimeout(r, wait)); turns--; continue;
      }
      // A 5xx from the provider is usually one bad moment, not a broken run: the same turn is tried again a few times.
      if (res.status >= 500 && (faults = faults + 1) <= 4) { await new Promise(r => setTimeout(r, 8_000 * faults)); turns--; continue; }
      if ((res.status === 429 || res.status === 402 || res.status >= 500) && await goLocal()) { turns--; continue; }
      if (res.status === 429 || res.status === 402) { if (!ep.local) parkLane(retryAfterMs(res, ep.name === "nvidia" ? 300_000 : 3_600_000), `agent HTTP ${res.status}`); return done({ error: `usage limit: ${ep.name} HTTP ${res.status}` }); }
      if (!res.ok || json.error) return done({ error: `openrouter HTTP ${res.status}: ${String(json.error?.message ?? "failed").slice(0, 200)}` });
      usage.input_tokens += json.usage?.prompt_tokens ?? 0; usage.output_tokens += json.usage?.completion_tokens ?? 0;
      const price = models.price[model];
      cost += Number(json.usage?.cost ?? (price ? (json.usage?.prompt_tokens ?? 0) * price.in + (json.usage?.completion_tokens ?? 0) * price.out : 0));
      const msg = json.choices?.[0]?.message;
      if (!msg) return done({ error: "empty reply" });
      messages.push({ role: "assistant", content: msg.content ?? "", ...(msg.tool_calls?.length ? { tool_calls: msg.tool_calls } : {}) });
      if (msg.content) text = msg.content;
      if (!msg.tool_calls?.length) return done({ ok: true, noResult: !/RESULT\s*\{/.test(text) });
      for (const call of msg.tool_calls) {
        const name = call.function?.name;
        let args = {}, out;
        try { args = JSON.parse(call.function?.arguments || "{}"); } catch { out = "error: arguments were not valid JSON"; }
        if (out === undefined) try {
          if (!tools[name]) throw Error("unknown tool " + name);
          onStep(name, args);
          out = await tools[name](args);
        } catch (e) { out = "error: " + e.message; }
        messages.push({ role: "tool", tool_call_id: call.id, content: clip(out, 12_000) });
        if (protectedWrite) return done({ error: "security hold: protected path " + protectedWrite });
      }
    }
    return done({ error: `no final answer after ${maxTurns} turns`, noResult: true });
  } catch (e) {
    return done({ error: abort.aborted ? `openrouter agent ${Date.now() - started > timeoutMs - 1000 ? "timed out" : "aborted"}` : String(e.message ?? e).slice(0, 300) });
  }
}
