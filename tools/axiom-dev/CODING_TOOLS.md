# Focused engine design

Use one question and the smallest relevant tool. These commands work from the repository root without a paid model call.

- Known symbol or file: use a bounded `rg -n` search directly.
- Unclear ownership or cross-file behavior: `node tools/axiom-dev/context-cli.mjs "How does mana recovery work?" --symbol mana_recovery`. Up to five optional source paths; compact JSON defaults to 6,000 characters. Repeat `--symbol` for known identifiers; raise `--max-chars` only when missing evidence matters. Omitted counts and excerpt flags identify missing evidence; this is a character budget, not an exact token count. Read cited ranges before editing. Collection uses the existing panel retrieval and may scan multiple files; skip it for trivial lookups.
- Catalog ownership: `node tools/axiom-dev/catalog-cli.mjs describe tool-materials` gives the native schema, reader, validator and activation contract. Use `list` only when the catalog is unknown.
- Live evidence: `node tools/axiom-dev/engine-cli.mjs status`, then `inspect player location` against an already-running panel. Read `ENGINE_WORKBENCH.md` for supported operations. Do not launch a game just to answer a source question. CLI context does not attach live state; the panel's Gather Context supports it.
- Dev Panel startup: `node tools/axiom-dev/server.mjs --check-ui-imports` follows literal local imports from `boot.mjs`. It prints JSON with missing routes or unreadable files and their importing modules, and exits with status 1 on findings. It opens no browser or game. Use a browser session to verify runtime startup.

Design from evidence: state the observed issue, owning subsystem, smallest change, compatibility constraint, and acceptance condition. Distinguish source inference from measured behavior. Keep saved-content changes separate from live previews and rebuild requirements. Preserve authored visuals and concurrent edits.

Implement directly for small tasks. Delegate only a bounded search to Haiku when it saves main-context work; pass the question and relevant paths, not full transcripts. Return references and uncertainty. Avoid parallel design committees and repeated full-tree scans.

Run tests only when requested. For requested performance or visual verification, use one representative baseline and one comparable after capture; report binary/source identity and unverified gaps. Do not claim improvement from source changes alone.

## Background improvement with low-cost models

`node tools/axiom-dev/improve-cli.mjs scan --limit 5` lists small rule-backed chores (stray `unwrap`, stale notes, wall-clock reads in simulation) with the cheapest suitable model tier. `brief <id>` prints a 1,500 to 3,000 character plain-text prompt that works in Claude or ChatGPT; `check <id> <diff>` guards the reply; `done` records the outcome so a chore is never offered twice. The `improver`, `improver-sonnet` and `improver-opus` agents take one brief each. Read `IMPROVE_LOOP.md` before running it unattended.

## Generator gate audit

`node tools/axiom-dev/gates-cli.mjs check` fails when a gate number has more than one literal definition, when a gate constant has no row in `docs/worldgen/GENERATOR_GATES.md`, or when the registry's generated table differs from source. `next` gives the first free number; `index --write` refreshes the generated table (the only write). A number shared by several modules is defined once in `crates/worldgen/src/gates.rs` and each module aliases it. `check` also counts bare numeric comparisons such as `generator_version >= 47`; that count is reported, not enforced.

## Shared tool discovery and graph context

`node tools/axiom-dev/tools-cli.mjs route assets/spells.ron` returns relevant entry points. `describe wiring` adds the editing flow and documentation path. `list` is for initial discovery, not every task. Registry commands describe capabilities; they never execute tools or grant permission to mutate content.

Graph nodes expose **Copy coding context** and **Open copied context** through the context menu and source inspector. The versioned JSON carries a source target, revision and relevant CLI entry points, not entire files or transcripts. Paste it into another agent or checkout's graph dialog; the destination must contain that path. Opening navigates only. Re-read source and revalidate named targets before editing; revisions can differ between checkouts. Native recipe/material copy and paste remains in the owning editors.

## Extend without a parallel editor

Put each feature's semantic operations in a module shared by its panel and CLI. Register its entry point and path routing in `tool-capabilities.mjs`. Keep schema/ownership in the existing native catalog contract, not a second JavaScript definition. Graph controls and contextual actions call the same operations as agents.

Use stable IDs and typed ports for links; reject incompatible connections. Separate navigation/reference copying from content duplication. Duplicate authored content through the owning operation, assigning fresh IDs and preserving references intentionally. Reuse the shared context menu, graph canvas and inspector where their contracts fit. Keep draft preview, undo, revision-checked apply and rebuild/live activation explicit. Do not silently execute commands carried in copied context.


## AI sources, limits and OpenCode

`node tools/axiom-dev/limits-cli.mjs [--fresh] [--json] [--no-probe] [--watch [s]]`

Every subscription and API key with what is left on it, read from the vendors (`provider-hub.mjs`): Claude plan windows, Antigravity pools, OpenRouter credit, NVIDIA key, OpenCode connections, swarm cap. The swarm dashboard draws the same reading in its Sources view (`GET /providers`), and OpenCode sessions get it as the `axiom_limits` tool and `/limits`. Readings up to 5 minutes old are reused; a stale Claude reading costs one haiku call of about 930 tokens unless `--no-probe`.

`AxiomCode.cmd [setup | doctor | keys | sync | run ... | limits]` (`opencode-cli.mjs`) starts OpenCode 2.x for this repository. `setup` connects the Claude plan (OpenCode's Claude Agent provider runs Claude Code under its login) and restarts OpenCode's server with the NVIDIA and OpenRouter keys in its environment; they are resolved at run time and not stored. Configuration: `opencode.jsonc`, `.opencode/agents` (`sync` rewrites the ported ones from `.claude/agents`), `.opencode/commands`, `.opencode/plugins/axiom.ts` (tools, `.claude/rules` by touched path, `scripts/workflow.py` hooks). Skills are read from `.claude/skills` as they are. From Git Bash, an argument that starts with `/` is rewritten to a path unless `MSYS_NO_PATHCONV=1`; a headless `opencode run` waits forever on a piped stdin that stays open.

Swarm lane: `swarm.mjs --provider opencode` or `--lanes claude,opencode`, model `--opencode-model provider/model` (default `nvidia/nvidia/nemotron-3-ultra-550b-a55b`). The sandbox is `.opencode/agents/swarm-builder.md` and `swarm-scout.md`. Try a model first with `node tools/axiom-dev/opencode-agent.mjs "question" [--model id] [--write]`.

## Second opinion from a Google model

`node tools/axiom-dev/second-opinion-cli.mjs doctor [--live] | review [paths...] [--staged] | ask "question" [--file path:from-to] | usage`

Read-only and bounded: one call per command, no tools, no tree access (`google-provider.mjs`). `review` sends the diff of the named paths and returns `{verdict, findings}` against the project invariants; `ask` sends only the question and the named line ranges. Use it for a different-vendor read of determinism, save, shader-contract and hot-path changes; keep edits on Claude.

Setup: `GEMINI_API_KEY` (models are resolved from the live list; pin with `AXIOM_GOOGLE_MODEL`, `AXIOM_GOOGLE_MODEL_CHEAP`), or the Antigravity CLI (`winget install Google.AntigravityCLI`, then run `agy` once to sign in; verified on 1.5.18). The CLI backend uses Neon medium for reviews and Hydrogen low for cheap questions, and each call carries 10k to 18k tokens of the CLI's own prompt, so put related questions in one call. Quota: Antigravity has two pools (Gemini models; Claude and GPT models), each with a 5-hour and a weekly bucket shared with interactive use. `googleQuota()` reads what is left with `agy -p /usage` (answered by the CLI, no model call), and calls skip while the Gemini pool is under a floor: `AXIOM_GOOGLE_QUOTA_FLOOR` (default 0.2 of the 5-hour bucket, 0.1 weekly). Every call pins `useG1Credits: false`, so an empty quota never spends paid AI credits. Caps: `AXIOM_GOOGLE_DAILY_CALLS` (12), `AXIOM_GOOGLE_DAILY_TOKENS`. A 429 or quota message is never retried; calls skip (exit 3) until the stated reset. Usage ledger: `target/axiom-dev/google/ledger.jsonl`.

Swarm: `--cross-review` reviews each landed Fable-tier row, `--cross-review-all` every landed row. Findings are advisory and go to `<state>/reviews.md`.

Swarm snapshots (`swarm-snapshot.mjs`): before every run that may write, on every lane, the swarm stores the whole worktree (tracked changes and untracked non-ignored files under 8 MiB) as `refs/axiom/snapshots/<row>-<worker>-<ms>`, through a private index in the git dir; the real index, HEAD, stash and worktree are never touched. After the run, a file it deleted or shrank by more than 40 % (over 2000 bytes) is restored from that snapshot, never from HEAD, unless its task says to delete or shrink it; the run fails with the reason, the event log and `<state>/damage.jsonl` record it, and the damaged state stays at `<ref>-post`. Refs beyond the newest 200 that are older than 48 h are pruned. Recover by hand: `node tools/axiom-dev/swarm-snapshot.mjs list [row]`, `diff <ref>`, `restore <ref> <path>` (snapshots the current tree first), or `git show <ref>:<path>`.

## Providers

Claude is the writer. Google is the read-only second reviewer (above). Building on the Antigravity CLI (`agy`) is opt-in: with `swarm.mjs --google-build`, `--provider auto` switches builders, scouts, designs and proof passes to agy on the first Claude limit; without it a Claude limit pauses the swarm until the window's reset. Reasons: 45 agy builder runs landed 24 % at 542k tokens a run against 74 % at 76k for sonnet/low, and Antigravity's FAQ says headless mode is for direct scripting and CI, not for wrapping agy inside another coding agent on a consumer plan. The agy lane reads the quota before each run and closes a pool that is under its floor until the stated refresh.

Claude usage governor: every headless run reports the plan's 5-hour and 7-day windows (`rate_limit_event`: utilization and reset time). Past `--usage-soft` (0.85) of a window, or with the week spent more than 15 points ahead of the calendar, the lead stops inventing rows and ledger rows keep building. Past `--usage-hard` (0.96) no new run starts until that window's reset, so no run dies on the limit. `/state` shows the reading as `claudeUsage`.

`--provider claude` stays on Claude; `--provider google` starts on agy; `--google-model` / `--google-model-cheap` pin the models (default `gemini-4-neon-medium` and `gemini-4-hydrogen-low`). The lane gives agy a `--settings` allow-list for the swarm check, read-only git and the read-only CLIs, and denies writes to `tools/`, `Cargo.toml`, `.cargo/`, `.claude/`, `scripts/`, `.git/` and `vendor/`. agy is subscription-billed, so those runs record tokens but cost $0. OpenAI (the Codex CLI) is switched off: `openaiEnabled()` in `parity-provider.mjs` gates it, "auto" means Claude only, and a mission pinned to `codex` fails with a message that says so. Set `AXIOM_OPENAI=on` for one process to turn it back on.

## Biome identity bench

`python -I scripts/identity_bench.py run [--seed N] [--conditions noon,golden,overcast] [--biomes "Desert,Meadow"]`

No model. Surveys the Hills world for one pose per biome (first grass turf point, else nearest column), captures one
still per biome and condition through the fixed-pose review flags with a copied exe, and measures each still: median
ground and sky CIELAB colour, ground chroma, value spread and texture, and the hard picture rules from
`look-measures.py`. Per condition it names each biome's nearest neighbour by ground colour distance (CIE76 delta E);
pairs under `--threshold` (12) read as the same place at a glance. `sheet` draws the contact sheet the owner judges
from. Stills are kept and a stopped run resumes; `--force` recaptures. A full run (21 biomes x 3 conditions) takes
about an hour. `--pose vista` (default, 30 m up, above the canopy) or `ground` (6 m, trees can block it).
State: `target/axiom-dev/identity/<seed>/` (`poses.json`, `shots/<biome>/<pose>-<condition>.png`,
`measures-<pose>.json`, `sheet-<pose>.png`).
Numbers say whether biomes differ and whether a rule broke, never whether a biome looks good. Design:
`docs/superpowers/specs/2026-11-30-biome-identity-traversal-design.md` section 7.4.

## Perf calibration loop

`node tools/axiom-dev/perf-calibrate.mjs run [--class desktop|integrated|all] [--scene hills-orbit,hills-static,quarter-static] [--target-fps N] | feed | report | loop [--every-min 120] | plan`

No model. `run` measures the built `target/release-fast` game at shipped defaults against a frame-time target (desktop 60 fps; integrated 30 fps on the integrated GPU with the first-run integrated profile). When the target is missed it names the frame owner (terrain, shadow or cloud GPU pass, or CPU), applies that owner's next quality cut through the game's `--benchmark-*` flags and measures again, up to `--max-runs`. Pass rule: p95 at or under budget, p99 at or under 1.25 times budget, under 1 % of frames over 1.5 times budget. `feed` writes one `ENG-REN-CAL*` swarm row per owner, scene and class that misses at shipped defaults, with the measured numbers and the cuts that would meet the target; a later exe gets a new row that quotes the old number. Runs made while peer builds were active are marked contended and never fed. `report` is the short text to hand an agent. Results: `target/axiom-dev/calibration/`. Prove a single change with `frame-compare.mjs` or `scripts/frame_bench.py check`.

A miss measured under build load is fed only when the best p95 of the last three or more shipped-defaults runs is still 25 % over budget. The swarm perf feeder (`feedPerf`) runs `run` and `feed` right after its frame bench, on the same fresh exe, so no separate `loop` is needed while a swarm runs.
