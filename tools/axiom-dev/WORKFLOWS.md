# Automatic AI missions

Open **AI Workbench → Automatic missions**. A mission persists independently of
the browser and keeps its plan, source revisions, candidate edits, validation,
run IDs, saved bundles, review notes, and transition history.

1. **New mission:** describe the outcome and optionally select up to five existing
   source hints. The currently attached AI sources and provider prefill the form.
   Mission outcomes accept up to 16,000 UTF-16 code units (the same limit as AI
   Workbench briefs). Oversized text is retained for editing and rejected, not
   truncated. Generated/edited steps remain bounded to 1,600 task characters and
   700 acceptance characters; split a broad outcome into ordered steps.
2. **Generate plan** uses the configured provider in the existing isolated,
   read-only model process. Alternatively, **Edit plan** enters steps directly.
3. Review, edit and reorder up to twelve steps. Each has a task, immutable
   acceptance criteria, scope and implementation/repair/audit mode.
4. **Continue automatically** gathers fresh context, pins source revisions,
   runs the bounded model passes, records the candidate and validates it.
5. Review each candidate, or select **Save eligible candidates and continue**.
   Each completed step supplies its outcome to the next step. A step waits for
   its predecessor; future steps never edit against an earlier source snapshot.

Plans freeze after the first step starts. **Retry with feedback** can clarify
the current task without weakening its acceptance criteria. It retains the old
run summary/evidence and gathers a new source snapshot. No-change implementation
results require explicit acceptance. Read-only audit reports can advance
automatically, labelled **Reported**, not behavior verified.

**Improve dev tools** queues a focused fix for an observed tooling defect.
Choose a tool with a registered check and give the trigger or diagnostic.
The mission spends up to two attempts and supplies distinct check failures to
the next attempt. It publishes a rollback bundle only when the frozen check
reproduces the failure on the baseline and passes on the candidate. The mission
records the original source revision, prevents duplicate work on the same
outcome and revision, and shows provider token counts when available.

## Focused source context

In **Edit plan**, expand **Focused source context** to supply a retrieval query
and exact source-path:line targets. The query only guides source selection;
the full task, acceptance and retry feedback still reach the model.
Target paths allow at most 512 characters. Each target must belong to the step's existing source scope, with at most one
per file. Saving pins its current source revision. Edit/save/reload preserves
those pins; missing lines, missing implementation evidence and changed source
revisions stop dispatch instead of falling back to unrelated snippets.

After inspecting changed source, explicitly check **Re-pin targets to current
source revisions on save** before execution. Plans remain frozen once execution
begins; use a follow-up mission for stale targets in a started plan. Do not re-pin
merely to suppress a source-change warning. This feature selects known owners;
it does not discover an unknown owner or prove a complete call graph.

The CLI's step contract uses optional query and targets: [{path, line, version?}].
Omit version only when deliberately selecting a new/current target; retain
returned versions for ordinary round-trip edits. Include sourceContextVersion: 1
in plan-update commands when editing a plan that already has focused context.
New editors refuse targeted saves against old workers; new workers reject older
editors that would silently drop existing hints. Restart serving workers only
after active work finishes, then refresh the editor. The CLI checks worker
capability before focused writes and reads the current mission before plan
replacement; it refuses silent loss of existing hints. Drain/restart every
serving workflow worker before queueing targeted missions, since an older
scheduler could otherwise claim new work and ignore the new fields.

Context/source preflight runs before claiming a model attempt. A missing or stale
target therefore does not consume an attempt or freeze a never-started plan.
If an earlier step changes a file targeted by a later step, that later pin becomes
stale intentionally; create a follow-up mission against the new source rather
than silently retargeting it.

**Codex + Claude Code** uses the installed CLIs. Codex plans first, Claude Code
can retry failed planning, and implementation retries alternate providers.
Repair candidate audits use the other provider. Each implementation provider
receives the same acceptance contract and the previous attempt's diagnostic.
Select either provider directly to keep a mission on that provider.

When an automatic implementation step reports missing source, the configured
CLI can search a read-only snapshot, trace callers, and propose up to five
exact replacements. It can locate files by path fragment and search within a
specific file or directory. Recovery includes the world-generation registry and
uses the provider's normal 70-lookup, eight-minute budget. Shared working-style
instructions are injected directly; recovery does not need to fetch their module.
Recovery in Codex + Claude Code mode starts with
Codex and falls back on provider availability failures. The worker checks
each edit against the snapshot and shared file and includes earlier rejected
edits' validation diagnostics on retry. Recovery preserves the task, acceptance
criteria, run history and publication policy. It grants one initial attempt
when the ordinary budget is exhausted.

Blocked automatic steps with stale source pins retry when those files change.
If snapshot recovery still cannot find an owner, changes to shared build or
verification inputs wake it. Retries after source changes require remaining
attempts and active time. Explicit line targets and registered tool-improvement
scopes require their original revisions.

Source-recovery provider output is retained under `workflow-discovery/<run>-proposal.json`
before anchor validation. It is labelled unvalidated and is never published by
that write. Invalid anchors report the replacement number and whether its source
text is oversized, absent or ambiguous, so a retry can correct the actual fault.

Run `node tools/axiom-dev/server.mjs` to keep the scheduler available without
opening a browser. To recover eligible entries from the legacy history store,
send `recover-legacy-source` with `missions: [{id, revision}]` through the
workflow CLI. The current queue receives linked follow-ups. Both creation paths
check for scheduled work for the same parity row. Admission checks the original
mission's revision before starting a follow-up, and the live worker checks it
again before validation or publication.

## Publication and evidence

**Published change validation** in the live overview shows the active phase,
checks that ran, and the missing evidence for each published change. The local
headless worker runs with `node tools/axiom-dev/published-validation.mjs`.
Pass a run ID to resume its unfinished checks with the recorded executables
after verifying their hashes. Use `--recheck L016` to rebuild and check that
mission after a fix while keeping the other rows linked to their earlier runs.
It fingerprints the current source and runs matching native assertions from
an isolated snapshot. It labels a component pass **Partial** and shows when
files have changed since the publication. The separate parity worker runs the
registered Crusher Screen and Gold Furnace scenario for L026. A conflicting
source edit keeps the isolated receipt and queues a new snapshot with an
increasing delay. It records current evidence only after the hashes agree.

Run `node tools/axiom-dev/published-benchmarks.mjs` for the before-and-after
component workloads, optionally followed by one mission ID. Each comparison
reconstructs archived files from the original backup and saved proposal,
checks both publication hashes, and runs the same fixture in alternating
order. The complete batch updates the panel. Each result names its measured
operation and keeps the raw samples and executable hash. These probes measure
specific operations, including GPU pose dispatch. Full-world frame pacing
requires its own matched replay.

Keep player outcomes and comparable performance runs separate from native
component checks. A frame-time comparison needs the same workload, output,
hardware and settings. The live overview preserves the user's selected
mission during background refreshes. These choices use runtime assertions
from [GameLogicBench](https://arxiv.org/abs/2609.21562) and trace-based
inspection from [From Watching to Steering](https://arxiv.org/abs/2611.04466).

Publication reuses the existing revision-checked multi-file save, native content
validation and backup/bundle history. Existing catalog identity protections
still apply. Only scoped existing excerpts can be edited; this workflow does
not create arbitrary files or execute model-suggested commands.

**Build Axiom** compiles and links the game in an isolated checkout using the
`release-fast` profile. It uses a separate Cargo cache and runs no tests.
Automatic saving checks the build inputs for changes before publishing.
Parity task setup selects this option by default. The build output stays in the
mission cache, and the receipt appears with the candidate.

**Structural and Rust compile checks** is the default for other new automatic
missions. Structural checks cover supported content and JavaScript. Rust
implementation and registered app shader edits run an offline workspace compile
in an isolated snapshot.
The worker records compiler diagnostics and the snapshot's source hashes. It
compares the compiled edits and every pinned dependency before publishing.
The receipt describes the checked snapshot. When the unchanged snapshot
reproduces the same compiler errors, the worker retains the candidate and
rechecks it after the shared source changes. This mode runs no tests.
**Structural checks only** leaves changes that need compilation or other
validation deferred. Existing missions keep their saved verification setting.

**Run registered behavioral checks** explicitly opts into the existing fixed
verification registry. Automatic publication requires a passing, fresh receipt.
An absent suite or unverified result requires review. Check text produced by the
model is a suggestion and is never executed. Tests, fixtures, verifier code,
mission control and embedded Rust tests remain protected from automatic edits.

The record distinguishes source/context pins, candidate validation, optional
behavioral receipts, observations from an already-running engine, publication,
and human review. Runtime observations retain the existing bridge's provenance;
they do not prove a complete playthrough or that the current source built the
observed binary. **Complete** means all implementation steps were saved or
accepted and requested reports produced. It never assigns parity/playability
verification automatically.

## Scheduling and recovery

Automatic missions retry transient provider and resource failures with backoff.
The scheduler dispatches other ready work while a retry is delayed. Work that
exhausts its budget or lacks the evidence required for publication is deferred
with its candidate and diagnostic preserved. Source-related deferrals can
return to the queue when their watched inputs change and budget remains.

Missions, standalone AI proposals and the existing improvement queues share an
exclusive process-level AI lane. An existing queue may still use its bounded
internal workers. Missions run one step at a time. Disk admission requires
512 MB free on the workbench state volume. Queued missions wait automatically
for the lane, disk space and the current workbench build. Checks/publication also
refuse a build started after admission. External build tools and other applications are not
controlled by this lane.

Budgets cover planning plus step attempts and total active time. Model passes
retain their existing timeout. Pause/cancel stops the model; an already-running
registered check finishes within its own bound, then no later step is started.
An interrupted fixed read-only check can be repeated on resume; its result must
still match the current source and verifier before automatic publication.
Saved bundles are never silently reverted by pause or cancellation.

With multiple panels, HTTP pause/cancel routes once to the live AI lane owner
using its authenticated local session, not the most recently launched panel.
A revision conflict or unavailable owner stops routing without a retry. A
returned stop request is pending until the mission is Paused/Cancelled and its
lane is released. Keep older servers out of new queued work during upgrades;
loading newer source in another panel does not upgrade an existing worker.

The Windows launcher keeps a background supervisor running after the browser
or launcher closes. The supervisor restarts an exited worker with backoff.
On restart, the worker recovers interrupted automatic missions and retains
their candidates. Resume checks publication records by stable run ID before
doing more work. Review-mode missions can use **Recover interrupted run**.
An already-applied matching bundle is reconciled rather than published twice.
Partial, reverted or externally changed bundles stop for inspection. Interrupted
generation may require another budgeted attempt; it is never claimed completed.

The current queue is in `target/axiom-dev/workflows-v2.json`. Legacy records in
`target/axiom-dev/workflows.json` remain readable. Completed or cancelled missions can
be archived to `target/axiom-dev/workflow-archive` without losing their records.
The short-lived ledger lock guards revision comparison and writing together.
Both ledger and AI lane locks record the owner process. At startup the worker
clears locks with confirmed dead owners. It preserves unrecognized lock records
and records that point to live processes.

## Agent and command-line access

```powershell
node tools/axiom-dev/workflow-cli.mjs help
node tools/axiom-dev/workflow-cli.mjs list
node tools/axiom-dev/workflow-cli.mjs get MISSION_ID
'{"action":"resume","id":"MISSION_ID","revision":7}' | node tools/axiom-dev/workflow-cli.mjs update
```

Commands use the running panel's authenticated loopback endpoint. Every mutation
of an existing mission needs its latest revision; exit code 2 indicates a conflict.
`requeue` resumes a paused or deferred automatic mission with renewed settings.
It keeps the acceptance criteria, attempt history and usable saved candidate.
Use `--session` for an explicitly selected panel session. `recover-lane` handles
a dead standalone AI worker when no mission owns the abandoned lane.

Validation: the [2026-11-15 lifecycle review](../../docs/reviews/AI_WORKFLOW_E2E_20261115.md)
records real-provider planning, automatic publication, cross-panel pause/resume,
forced restart recovery, stale-source rejection, browser submission and regression
checks. These results cover disposable workbench scenarios, not native gameplay
or arbitrary task correctness. `workflow-live-review.mjs` is an explicit opt-in
reproduction using an isolated copy and a real model provider.
