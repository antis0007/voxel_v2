# Deep-sea fauna development

Design, biological sources, combat, efficiency and style boundaries:
[`DEEP_SEA_EXPLORATION.md`](../../docs/design/DEEP_SEA_EXPLORATION.md).
Fish/boid research, implementation limits and rendering acceptance:
[`FISH_SCHOOLING_RENDERING.md`](../../docs/research/FISH_SCHOOLING_RENDERING.md).

Parity: `node tools/axiom-dev/parity-cli.mjs list --family deepsea`.
Squid framework: review kinds 900–903. No natural spawns have been enabled.
Cuttlefish, octopus, crab and leech work remains explicitly future scope.

## Headless artwork

- Fish: run the compiled game with
  `--aquatic-art-export=target/axiom-dev/aquatic-art/native`, then
  `node tools/axiom-dev/aquatic-art.mjs render`. The standalone `index.html`
  plays actual mesh frames for two body proportions and near/far geometry.
  `status` reads the receipt. This is rig motion, not live flocking evidence.

- `node tools/axiom-dev/marine-art.mjs render`: generate 72 SVG design studies
  and the local gallery under `target/axiom-dev/marine-art/`.
- `node tools/axiom-dev/marine-art.mjs watch`: regenerate on relevant source
  changes every 20 seconds. No model calls, GPU, game, or recurring cloud job.
- `node tools/axiom-dev/marine-art.mjs status`: read the art receipt.
- `worker.json`: the watcher's PID, last heartbeat and rendered source revision.

Inspect `index.html`; do not treat these illustrations as native screenshots.
The native procedural rig and AI live in `marine.rs` and `marine/rig.rs`.
After building, run the game executable with
`--marine-art-export=target/axiom-dev/marine-art/native` to export its actual
rig poses headlessly. The gallery rejects stale source-mismatched geometry and
retains its previous output while awaiting a fresh export; `pending.json`
records that state. `receipt.json` records the native geometry used.
Long-lived watchers should use hidden windows. Stop only the PID recorded by
this worker after checking its identity; never terminate unrelated Node work.

## Autonomous development

Use Automatic missions with explicit marine source paths, automatic reversible
publication, compile checks (no tests) and bounded attempts/time. Source and
publication checks stay enabled. The existing shared AI lane may be occupied;
queued is not the same as running. The headless artwork watcher is independent
and can continue while a source mission awaits its turn.

Priorities: wet resident review habitat; swept body and tentacle hit alignment;
species-specific jet/refill poses and giant-size collision; ink/escape feedback;
then release evidence. Keep cuttlefish and octopus as future design tasks unless
the user explicitly advances them. Follow the scoped Verne/Subnautica/Atlantis
direction in the design document without changing the game's global styling.

Horror motion now includes eased heading/velocity, stalking drift, body roll,
blended mantle/fin/feeding poses and independent travelling arm waves. Preserve
these continuous transitions and the committed, dodgeable strike. Next visual
review must cover moving sequences underwater, including a target behind the
squid, interruption, blocked travel and reverse escape. Still previews cannot
establish motion quality or weak-hardware frame pacing.
