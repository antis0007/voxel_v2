# AI workbench workflow validation — 2026-11-15

## Scope

The user explicitly requested a Dev Panel restart and full automatic workflow
testing, including pause, resume and recovery. Tests used disposable JSON sources
and isolated workbench copies. No game sources, gameplay saves or parity status
were changed by the test missions. Existing user missions were retained.

## Fixes found during validation

- Pause/cancel originally required the request to reach the same server that owned
  the mission. Multiple open panel instances exposed this defect. Stop requests
  now persist in the mission record; the owner observes them while awaiting the
  model and before proceeding to further steps.
- Recovery now refuses a non-interrupted mission or a different mission's lane.
- The outcome form now validates before submitting, preserves the entered text,
  and shows a character count. Empty and over-limit errors are distinct. The
  exact 551-character description reported by the user passed browser submission.
  Concurrent work increased the shared task limit; the form and backend use that
  shared limit rather than separate constants.
- A live browser submission exposed an intermittent Windows `EPERM` when replacing
  the mission-history file. Replacement now retries for at most 1.2 seconds while
  retaining the writer lock. The old history is never deleted or overwritten in
  place. A regression test deliberately holds a Windows file handle without delete
  sharing and verifies that the pending update survives until the reader releases it.

## Executed evidence

- Main checkout: the real provider generated a two-step plan for a disposable
  JSON probe. A generation was paused, then resumed. Both steps saved automatically;
  the first candidate's resulting hash matched the second candidate's baseline.
  Mission: `19da833b-156a-423e-bdd5-a538323be627` (archived after verification).
- Isolated real-provider lifecycle review: cross-server pause, generation resume,
  forced controller/process-tree termination, interrupted-state detection,
  explicit recovery and automatic completion passed. Exactly two publication
  bundles were produced for the two completed steps.
- A separate candidate stopped at review because no behavioral check was
  registered for its JSON scope. It survived a controller restart. Approval of
  an externally changed source was refused and preserved the concurrent edit.
  Restoring the reviewed baseline allowed explicit approval and completion.
- Stale revision rejection and completed-mission archiving passed.
- Browser validation on the restarted main panel: empty outcome rejected locally;
  the user's exact description submitted with HTTP 200. Test missions were then
  cancelled and archived. Browser module routing checked 74 modules with no issues.
- Combined regression run: **38 passed, 0 failed, 0 skipped**. Suites:
  `workflow-state`, `agent-loop`, `agent-loop-http`, and `agent-checks`.
- A focused regression simulates interruption after bundle publication but before
  recording step completion; resume reconciles the existing bundle without a
  second publication.

Local evidence:

- `target/axiom-dev/workflow-regression.tap`
- `target/axiom-dev/workflow-form-review.png`
- `target/axiom-dev/workflow-review-final-probe.json`
- `target/axiom-dev/workflow-archive/19da833b-156a-423e-bdd5-a538323be627-30.json`
- `target/workflow-live-ZQDOqe/review.json` — first complete live lifecycle pass
- `target/workflow-live-zZLdsA/review.json` — final integrated live lifecycle pass, all assertions passed
- `target/workflow-live-zZLdsA/source-snapshot.json` — final integrated run's frozen source hashes

## Reproduction

Run deterministic regressions:

```powershell
node --test tools/axiom-dev/workflow-state.test.mjs tools/axiom-dev/agent-loop.test.mjs tools/axiom-dev/agent-loop-http.test.mjs tools/axiom-dev/agent-checks.test.mjs
```

The opt-in `tools/axiom-dev/workflow-live-review.mjs` requires
`AXIOM_WORKFLOW_LIVE_PROVIDER` to name an existing absolute provider executable.
It copies the workbench into a new `target/workflow-live-*` folder, uses the real
model, runs the lifecycle assertions, and retains its JSON report and receipts.
It starts and terminates only its own isolated servers. This consumes model calls;
it is not automatically run by the default test discovery.

## Limits

This establishes the tested workbench orchestration and publication scenarios,
not arbitrary task correctness, game playability, native builds or graphical
quality of generated game content. The crash drill terminates the owned controller
process tree; it does not establish orphan cleanup after every possible OS failure.
Model output still needs its applicable checks and review. Other pre-existing panel
instances were not stopped; use the freshly restarted panel for these fixes.
