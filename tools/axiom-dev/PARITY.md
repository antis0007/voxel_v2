# Mod parity workflow

[Feature matrix](../../docs/research/MOD_FEATURE_MATRIX.md) with stable IDs
(Thermal `A09-*`, Mekanism `A13-*`, Create `B-CREATE-*`, IE `B-IE-*`, plus `L*`).
The matrix supplies planning references. A mission whose outcome names one
matrix ID automatically adds its saved candidate bundles to that row in
`docs/research/mod_parity_status.json`. The first saved bundle moves an open or
design row to building. The board refreshes while open. Gameplay status still
requires evidence of the player outcome.

## Inspect first

These commands show planning references and recorded progress.

```powershell
node tools/axiom-dev/parity-cli.mjs help
node tools/axiom-dev/parity-cli.mjs next
node tools/axiom-dev/parity-cli.mjs describe A09-08
node tools/axiom-dev/parity-cli.mjs audit
```

- `describe` reports mapping, reference uncertainty, owner gaps, evidence links,
  likely code and acceptance checks. Keyword results cover a bounded search of
  factory code and content files.
- **Code listed** means every owner has an `L:` inventory entry in the master plan.
  Confirm each required capability and source claim before scheduling.
- `next` ranks outstanding rows across all families. Use `--family pack2020` for
  the October 2020 Forge pack. The score uses milestone, owner readiness,
  delivery stage, shared-service demand, pack relevance and execution risks.
- `tasks [ID] [--family NAME]` emits complete mission requests without dispatching
  them. The board's mission setup uses the same outcome, scope and acceptance.
- `node tools/axiom-dev/parity-pack-cli.mjs <archive.zip>` inventories JARs
  statically. Add `--inventory` for internal file paths and parsed recipe rows.
  The [October 2020 crosswalk](../../docs/research/modpack-2020-10.routes.json)
  links archive evidence to rows without changing their delivery status.
- `node tools/axiom-dev/forge-parity-review.mjs <game.exe> limestone` runs
  the A02-01 solo forge fixture in a disposable world. It checks the station,
  inventory and equipment actions, then reloads the checkpoint in a second
  game process and records a receipt and screenshot.
- `audit [ID]` reads evidence without running a build or scenarios. By default
  it inspects recorded verification claims. The board's evidence-gap filter
  shows claims without a current native receipt. Scenario definitions and source
  links remain available for review.
- States: open, design, building, playable, verified (needs evidence), blocked, parked.

## Prototype a selected feature

**Queue factory checks** enqueues an isolated native build and shows its phases
on the live board. The panel defaults to zero repair passes. If you enable
repair passes, the combined provider starts with Codex CLI and gives Claude Code the
next attempt if the first repair fails. You can choose either explicitly. Both
use their existing local sign-in and can search and read the snapshot as they
follow owners, call sites, and related contracts.

For a feature with tagged native scenarios, the runner builds the captured
checkout, reproduces the failure, applies a proposed repair inside the snapshot,
and runs the same checks. It also reruns baseline-passing scenarios to catch
regressions. When the shared source still matches, the runner publishes the
verified repair with a rollback bundle, makes a scoped commit, and adds its
receipt to the board. Existing staged or uncommitted changes in a candidate file
block publication and leave the verified snapshot available.
Shared input changes queue fresh snapshots with increasing delays and the original
task, provider and acceptance settings. A queued retry can be stopped from the board.
Select **Use both Codex and Claude Code on this run** to require successful
participation from both within the configured attempt limit. After native
checks pass, any provider that has yet to participate reads the relevant
scenario and implementation and records a review before publication. The
review records elapsed time, source lookups and token usage.
Failed peer reviews retry against the passing snapshot when attempts remain.
Interrupted pre-publication jobs can restart once. Under disk pressure the
worker evicts its private Cargo incremental cache and resumes queued builds
when space is available.

Without a registered scenario, the run gives a source-backed investigation and a
concrete check to register. Manual or graphical acceptance still needs evidence
appropriate to that feature. Both workers use `rg` for source lookup. Optional
executable overrides are `AXIOM_CODEX_PATH` and `AXIOM_CLAUDE_PATH`.

While the board is open, the list, status columns, coverage map and selected
feature update automatically. They show the recorded parity status alongside
mission and factory-run progress. **Live evidence** shows when a recorded
receipt applies to current source. The connection indicator shows when the
board is retrying.

## Send a task to AI

An AI task naming a row ID receives its brief and shared rules through Gather Context.
The board's **Set up AI mission** opens a prefilled mission form with the row's
acceptance contract and source suggestions. Choose the AI provider, build and
publication settings before queueing. The defaults use Codex with Claude Code
available for retries and build an isolated Axiom executable.

- The selected row's label, mechanism and desired-behavior notes.
- Recorded status, ledger note and evidence links to check against the candidate.
- Reference attribution, R1 caveats and the matrix, owner inventory and ledger revisions.
- Owner systems whose prerequisites are not established by the inventory.
- A request to inspect current source and concurrent work, reuse existing mechanisms,
  and define the smallest player-visible loop with concrete inputs and results.
- Mechanism-appropriate checks and separate reporting of inspected evidence,
  unverified behavior and blockers.

## Validate and record only when authorized

Update the affected row when a feature's behavior or evidence changes. Check
the current ledger revision before recording and state which input path, save
format and play modes the evidence covered. Keep unresolved checks visible.

For A13-13, run `tools/Review-Bin.ps1` against a current local game build. It
replays the solo click and ejection sequence, reopens the quicksave, and stores
the executable hash, stage counts and captures in `target/bin-review`. Record
that receipt as a scoped solo result on the row.

`tools/Review-BinMultiplayer.ps1` runs separate headless host and guest game
processes through a loopback TCP relay with disposable profiles. Build the game with
`cargo rustc -p minecraft_style_voxel_prototype --bin minecraft_style_voxel_prototype -- -C extra-filename=-bin-review-net`
and the relay with `cargo build -p engine_lobby --bin voxel-lobby`. The receipt
records the paid upgrade checks and both peers' inventory observations. Record
Steam, direct UDP, and rendered multiplayer coverage separately when exercised.

Enable **Record verified if these scenarios cover the full task** when the
tagged checks cover the feature's full acceptance criteria. Known partial
scenarios add evidence and retain the row's delivery status. **Record receipt**
adds evidence from a completed check. A committed repair also adds its evidence
to the row. Select zero AI attempts for a native
check without a model call. Build logs, scenario results, and the executable
receipt are stored for each run under `target/axiom-dev/parity-work`.

### Automatic verification recovery

The resident worker scans recorded verified rows with registered native assertions.
Missing, historical and source-only evidence automatically queues a fresh
snapshot, including rows that have never had a factory job. The worker records
passing results for other eligible rows from the same baseline build. Earlier
receipts remain in the ledger as historical evidence.

Failing assertions can trigger up to three focused repair attempts, alternating
between Codex and Claude Code. Publication requires the frozen assertions and
baseline regressions to pass. A repair of a compiler error in editable source
must pass every registered scenario when the original snapshot could not build.
The worker makes a scoped commit where possible. When an automatic repair
starts from an already edited file, it can save the exact checked change with a
rollback bundle while preserving existing staged content.

Temporary failures retry with increasing delays. Exhausted repair attempts wait
for checked inputs to change. Stopping a run holds that row until a new run is
queued. Rows without registered assertions remain visible in the evidence-gap
filter. The worker also refreshes explicitly opted-in partial receipts such as
L026's Crusher slice.

### Run the queue without the panel

Use **Start parity intake** in **AI Workbench → Automatic missions** or send
`{"action":"autonomy","enabled":true}` to `workflow-cli.mjs update`.
The resident worker ranks eligible rows, keeps up to three automatic parity
missions queued or active, and generates bounded implementation plans with
fresh source context. It runs isolated compilation and saves eligible changes
with rollback evidence. Previously attempted rows can return when their
planning contract changes. Source-dependent retries preserve their existing
plans. Paused, cancelled, verified and parked work stays out of automatic intake.
Pausing intake leaves existing queued work in place.

On Windows, `tools/axiom-dev/Worker.ps1 Ensure` keeps the worker available
without the board open. Compile receipts support publication and progress.
Player outcomes and performance targets still require the relevant check.

```powershell
node tools/axiom-dev/parity-cli.mjs queue L026 L032
node tools/axiom-dev/parity-cli.mjs watch --native-only
node tools/axiom-dev/parity-cli.mjs jobs L026
```

`queue` stores jobs on disk and exits. The resident worker or a running
`watch` process can pick them up. `watch <ID>` selects one feature and
`--native-only` limits that watcher to runs without model calls. Existing panel
workers continue to use their normal settings. Native jobs build a snapshot
and use its registered assertions.
Queue a model repair explicitly with `--attempts 1` through `--attempts 3`.
Use `--record-on-pass` when the registered assertions cover the row's full
acceptance criteria and the ledger should record the passing result.
Use `jobs` to find the run ID and `stop <ID> <run>` to request cancellation.
The worker acknowledges cancellation, including requests saved while it was
offline. Queue a fresh run to retry a stopped job.

Use engine state assertions for parity requirements that can be replayed,
including intermediate transfers, resource counts and save/reload outcomes.
Keep renderer captures and frame-time receipts for visual and pacing gates.
[GameLogicBench](https://arxiv.org/abs/2609.21562) uses tick-level assertions
to catch rule violations that a correct-looking end state can conceal.

Follow project permissions for tests, builds, competing jobs and live-world edits.
Start with existing evidence. For each pending check, state the expected result.

Choose checks for the mechanism: machine flows need conservation/state evidence;
UI and traversal need interaction and state-transition evidence. Include save/reload
or host and guest behavior when the change affects those contracts.

- `factory-lab-cli recipes|test|run` supports headless machine investigation.
- `engine-cli test` can place, configure and step a machine in the selected session.
- `parity-cli verify <ID>` runs tagged scenarios against one selected executable and
  emits JSON with executable, table and scenario fingerprints plus observed results.
  Save that output alongside a separately established source snapshot if using it
  as evidence. Use `set` or the board to record an authorized delivery status.
- For authorized ledger updates, inspect the latest revision and use evidence that
  supports the chosen status. Playable requires a player-facing result. Record its
  build and scenario so another reviewer can reproduce it.

Board: `/parity`. Machine looks follow the authored-voxel direction.

## Engine overhaul rows (ENG-*)

The same ledger also loads `docs/research/ENGINE_OVERHAUL_MATRIX.md`: 147 rows from the
2026-11-16 static review, with findings and implementation prompts in
`docs/research/ENGINE_OVERHAUL_REVIEW.md` (Grep the row id).

- Families: `engine` (all), `engperf` (voxel, meshing, render, jobs), `engsim` (cellular,
  physics, entities), `engnet` (network, saves, security, server), `enggame` (RPG, colony,
  magic, modding, interface, audio), `engarch` (architecture and tooling).
- Opt-in: commands without `--family` or `--query` leave engine rows out, so `next`, the
  autopilot and the swarm keep their mod-ledger behaviour. Use
  `node tools/axiom-dev/parity-cli.mjs next --family engperf` or `AxiomSwarm.cmd --family engsim`.
- Rows under an `Epics` heading start as `design`; workers skip them. After a design session,
  `set <ID> --status open --rev <rev>` releases one.
- Engine workers get a different task text (`ENGINE_TASK` in `swarm.mjs`): confirm the finding,
  keep default output identical, put a new path behind a switch, and report the acceptance
  check as not measured. Only a compile check runs.
- A row names its owner files in backticks in its note; those become the work order's file list.
