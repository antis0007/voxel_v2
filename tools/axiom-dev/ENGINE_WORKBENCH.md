# Engine Workbench

One native protocol powers the Playtest panel and the compact CLI. Inspect the
running game, change supported values immediately, compare frames or recovery,
then undo. Source files are not rewritten by live controls.

## Start and discover

1. Start `node tools/axiom-dev/server.mjs --open` and build once in **Playtest**.
2. **Engine workbench → Start fresh world** opens an isolated playable world.
3. **Inspect / refresh** loads controls from the running engine, including units,
   limits and current values. **Capabilities** explains live and rebuild support.

Fresh isolated engine sessions automatically request maximum supported shading
quality: native scene resolution, cloud divisor 2 (the renderer's highest setting),
shadows and indirect lighting enabled, and no adaptive quality reduction. View
distance remains the caller's choice. `status.run.arguments` and
`status.run.qualityRequested` record the launch request; they are not a substitute
for observed hardware settings. Saved player preferences are not changed.
`VOXEL_SHADER_DEV_DIR` is forwarded only for isolated engine sessions and recorded
as `status.run.shaderDevDir`, so shader reviews can use a frozen source snapshot.

`tools/Review-WaterLight.ps1` uses the same quality defaults, writes requested and
effective cloud quality to `quality.json`, and fails if hardware silently reduces
that setting. Use explicit `-CloudDivisor` only for a documented comparison; keep
it equal on both sides. It also rejects missing benchmark summaries or captures.

For a cadence acceptance run, use `-NoFrames -Duration 60 -TargetFps 144`.
Timing-only runs keep `metrics/frames.csv`, disable synchronous periodic console
diagnostics, and isolate irrelevant raw input without changing rendering quality.
`-TraceFrames` additionally enables the asynchronous event-loop trace. The FPS
gate requires p99 within one frame budget and no frame over two budgets; it writes
`frame-budget.json` and fails rather than treating a high average as stable FPS.

For a before/after claim, compare runs instead of eyeballing two summaries:
`node tools/axiom-dev/frame-compare.mjs --a before1/frames.csv before2/frames.csv --b after1/frames.csv after2/frames.csv [--fps 144] [--require]`.
Give passes interleaved (A B A B). It cuts `--warmup-s` (default 5 s), reports
p50/p95/p99 change with a seeded moving-block bootstrap 95% CI (frames are
autocorrelated; an i.i.d. bootstrap understates spread), the Vargha-Delaney A12
effect size, consecutive-hitch runs, and which stage columns moved at the median
and in each side's slowest 5% of frames. A change counts as a regression only
when its CI excludes zero and it exceeds `--threshold` (default 5%). One pass per
side measures within-run noise only, and the report says so.

Shadow attribution: frames.csv carries `shadow_layers` (bit i = cascade i drawn
whole), `shadow_staged` (cascade whose staged redraw started, -1 none),
`shadow_patched` (cascades given a scissored ownership patch) and `shadow_cause`
(bits: 1 force, 2 mesh, 4 coverage handoff, 8 receivers uncovered, 16 wind,
32 refit; `render/shadow.rs` `CAUSE_*`). frame-compare prints frames, mean cost
and slow-tail share per cause. `VOXEL_SHADOW_PATCH=0` restores whole-layer
redraws on ownership handoffs for a same-exe A/B.

From the checkout, the same workflow in PowerShell is:

```powershell
node tools/axiom-dev/engine-cli.mjs help
'{"world":"hills","seed":74,"scale":1}' | node tools/axiom-dev/engine-cli.mjs start
node tools/axiom-dev/engine-cli.mjs status
node tools/axiom-dev/engine-cli.mjs wait
node tools/axiom-dev/engine-cli.mjs describe ambience
node tools/axiom-dev/engine-cli.mjs inspect player location
'{"sparkles":false,"mana_recovery_max":8}' | node tools/axiom-dev/engine-cli.mjs tune
node tools/axiom-dev/engine-cli.mjs capture quiet-woodland
node tools/axiom-dev/engine-cli.mjs undo
```

The CLI prints one JSON result, or an error and a nonzero exit code. It discovers
the local authenticated panel through `target/axiom-dev/engine-session.json`.
Use `--session target/axiom-dev/engine-session-<pid>.json` when multiple panels
are open. This file contains a local session credential; do not attach it to AI
context or copy its contents into reports. Neither client accepts a remote host.

`status` reports only the selected panel, identified by `panel.origin` and
`panel.pid`; it is not a machine-wide process scan. `running: false` or
`building: false` does not rule out a game or build owned by another panel or
shell. Select its session file before drawing conclusions about that work.

`status.ready` means the command bridge is connected. `inspect` additionally
requires a loaded solo world. The native response distinguishes that condition
from an unsupported command or an old build. Hosted, joined and cellular worlds
are excluded from this workbench. The disposable session starts creative and
uses the existing static benchmark launcher; it remains manually playable.

`wait` makes bounded read-only observations until the world and its local sample
are stable across two observations (up to sixty seconds). **Close experiment** /
`close` waits for only this panel's disposable
world without requesting a save; captures and presets remain. Ordinary playtest
worlds still use the game's save/quit controls.

Picture work: `frame-style hud=off hands=off` hides the HUD and the first-person
hands for captures and live frames (`hud=on hands=on` restores them).
`weather-set clear|partly|overcast|storm|winter` sets a preset and rebuilds the
drawn cloud field at once; the chat `weather` command knows only clear, rain and
thunder and lets the field refresh over about twenty seconds. `sky` prints the
bearing and elevation of the sun and moon from the renderer's own lighting.
`poses <file> <prefix>` uses all three: it captures each pose without HUD or
hands and reports where the sun stood, so a pose file can be checked. `time set`
jumps the calendar; give the world a second before reading `sky`.

To revisit a disposable world, issue `command save-all` and wait for its
`quicksave.vxw` to finish writing, then `close` and `resume <session-id>`.
The ID is the final 16-character folder name in `saveDirectory`. New sessions
record their launch settings in `session.json`; resume accepts only these local
disposable folders and uses the game's production checkpoint loader. Inspect
the reopened world's actual generator and state before recording persistence
evidence. Closing alone does not request a save.

`survey 128` returns nine generated surface positions and biomes around the
player. These are navigation leads, not collision clearance or measured local
mana. Visit a position with the camera controls, then inspect the actual place.
For model work choose **Factory models**, or start with `{"scene":"factory"}`:
it reuses the existing factory visual fixture on superflat, with a fixed noon camera
and actual machines already in view. It is a model review scene, not a gameplay
or performance measurement.

## Compact inspection

Use **Ask AI** in the shared tool bar to open a task for the current view.
The panel carries the selected catalog record or file, Parity carries the
selected brief, Wand Lab carries the current deck, and Foundry can hand off a
specific performance receipt. The AI workbench shows the task and attached
sources before you run it. For these handoffs it gathers project and available
live evidence on run by default. Model proposals still use the existing draft
and review workflow.

Use `node tools/axiom-dev/engine-cli.mjs inspect world civilization` in a
running Hills, Ridged, or Planet session. The civilization section uses the
live community report, including stock, workers, construction, production,
road work, travel and scheduler activity.

Generate a fixed-seed regional comparison with
`cargo run -p engine_worldgen --example regional_review -- target/regional-review`.
The terrain, settlement markers, roads and city ruins come from the native
generator and use the same regional survey as the loading-screen inset.

`inspect` accepts up to nine sections. Omit them for player and location only.
Transport rounds small floating-point observations to four decimals so both
interfaces avoid unreadable binary-float noise; native calculations are unchanged.

| Section | Evidence |
| --- | --- |
| `player` | Feet in metres, yaw/pitch in radians, flight/ground/water flags, actual vitals and capacities |
| `location` | Readiness, measured place, sample position, mana pressure, recovery multipliers, toxin damage, nearby flora/water/exposure, effect profile |
| `world` | Seed, generator, world kind, voxel size, mode, time and active object counts |
| `look` | Aimed block and cell within eight metres, or null |
| `tuning` | Current live ambience and regeneration settings |
| `models` | Factory model names actually loaded by the native renderer and active overrides |

Location effects are a profile, not a count of particles currently visible.
Daylight, weather, immersion, shielding, graphics rendering and live tuning also
affect presentation. A reading can be unavailable during travel; the engine
clears stale bonuses rather than carrying a forest through another dimension.

`describe ambience|materials|models|engine` returns bounds, units, source owners
and reload support. `status` includes a unique run ID and SHA-256 of the launched
binary. `sample` returns bounded observations with elapsed time and revisions:

```powershell
'{"count":6,"interval_ms":500,"sections":["player","location"]}' | node tools/axiom-dev/engine-cli.mjs sample
```

This measures observed state, not rendering performance. Frame captures report
their path and whether the file has been written; a queued/pending capture is
not visual evidence. The UI's **Gather Context** also includes an optional native
snapshot with build identity, source links, timestamp and content hash. It is
limited to sections relevant to the task instead of always listing every model,
and explicitly labelled one observation, not a complete playthrough. Known run or
preview changes require gathering fresh context before applying an AI proposal.

## Live edits and scope

For a realm rendering comparison, run
`node tools/axiom-dev/realm-review-cli.mjs gloaming highfold`. With no world
arguments, it captures a surface reference and each supported dimension. Set
`AXIOM_DEV_EXE` to the build you want to compare. The tool opens disposable
worlds at seed 74 and captures two opposing views at spawn, plus elevated
lookouts in the Gloaming and Highfold. Each JSON record includes the completed
PNG path, observed pose, world generator, and binary hash.
Set `VOXEL_SHADER_DEV_DIR` to the checkout's `crates/app/src` directory to
preview shader changes on the same executable. Unset it to capture the
executable's embedded shaders.

Run `node tools/axiom-dev/exploration-review-cli.mjs` for a seed-74
Overworld and dimension walking comparison and standing-torch captures in
both hands. Pass a world name or `torch` to repeat a single check. The
JSON lines include the executable hash, movement progress, nearby passive
and hostile creature counts, and capture paths. Each route has four legs
at most. Native walking stops after twelve seconds at most, or after two
seconds without horizontal progress. Three consecutive short legs end that route.
Creature counts are distances from the player and can include creatures
behind terrain.

Use `--deep --seed=137 --seed=2718` to compare deeper Survival walks across
seeds. Deep runs allow ten legs per route and stop at repeated positions and
headings. They sample a second Highfold island when the survey finds a
landing, recording the camera transfer before resuming normal walking.
If the Manyfold arrival walk stays within 32 m, the runner can try one
verified waypoint near a farther encounter and record that transfer too.
Use `--manyfold-waypoint=X,Y,Z,YAW` to supply a surveyed waypoint in metres
and radians when terrain around the available encounters is obstructed.
Hall walks toward either the foundry or cistern when they reach the court.
Nether, Highfold and Lightless walks use the native lava and drop cutoff when available.
One invocation accepts up to four distinct seeds.

Run `tools/Review-PixelFire.ps1 -Executable <build> -Approach` to compare
the older cube proxy and the resident 3D Embers mesh on a disposable Fire-block
fixture. Both use the same executable. The script saves frames, logs, and
binary/shader identity under `target/pixel-fire-review`. Use `-NoFrames` for
timing without PNG readback. The earlier `embers` and `tongues` styles remain
available for visual comparison through a fluid shader override.

| Control | Live scope | Persistence |
| --- | --- | --- |
| Ambience | Safe natural density ceiling, mana/health recovery caps, particle density, sparkles, mist, colour, transition speed | Session override; named presets save ambience values separately |
| Materials | Existing terrain-family tint, roughness, reflectance | Session overlay; original Material Studio save remains intact |
| Models | Existing loaded factory text-voxel asset | Session overlay; source/editor draft remains separate |
| Vitals, camera, time | Explicit experiment setup in the current world | Changes real world/player state; not covered by preview undo |

All preview writes require the current revision and validate the complete change
before publication. The CLI's `tune`, `material`, `model`, `undo`, `reset` and
`preset load` do their own compact revision preflight; `request` uses the exact
revision supplied by the caller. A conflict means inspect and reconsider, not
blindly retry. The native undo stack holds sixteen preview states. Leaving the
world clears these overrides. **Reset previews** clears all three preview types
and can itself be undone.

The safe density ceiling is constrained below the toxicity threshold even when
experimenting. Health recovery retains food, hurt and death conditions; this
control is not an unconditional heal. Sparkles off suppresses magical glints and
ice crystals while physical pollen, petals, dust, spores and spray keep their
place-specific roles. Set particle density to zero to fade all ambience motes.

Save/load a named ambience experiment without editing game data:

```powershell
node tools/axiom-dev/engine-cli.mjs preset save quiet-eightfold
node tools/axiom-dev/engine-cli.mjs preset list
node tools/axiom-dev/engine-cli.mjs preset load quiet-eightfold
node tools/axiom-dev/engine-cli.mjs reset
```

Presets include source-world and run provenance, live under
`target/axiom-dev/engine-presets`, and never overwrite an existing name. Loading
one applies ambience only; it does not teleport, replace a world or restore vitals.

## Models and materials

Paint a factory voxel model in **Models**, then choose **Apply to game**. Model
Study has the same action for an imported draft. The slot must already be loaded
by a visible machine in the game; `inspect models` gives exact names. Changes
replace render geometry on the next frame without rebuilding or relaunching.

```powershell
node tools/axiom-dev/engine-cli.mjs inspect models
node tools/axiom-dev/engine-cli.mjs model <loaded-asset> <draft.vox>
node tools/axiom-dev/engine-cli.mjs describe materials
'{"family":1,"tint":[1.1,1.0,0.9],"roughness":0.7}' | node tools/axiom-dev/engine-cli.mjs material
```

Native model validation requires `size 8 8 8`, eight rows per declared layer, defined
palette symbols, at least one occupied voxel, finite glow in 0..8 and at most
16 KiB. It rejects an invalid model without changing the previous preview.
This does not alter collision, animation rigs or block IDs. New native behavior,
embedded catalogs, new block IDs and rigged model topology still require a build.
Use the existing catalog, source, bundle and build tools for those edits.

## Native request reference

POST `/api/engine` with the existing `X-Axiom-Session` credential. The server
forwards `/engine <JSON>` over the private game bridge. Native replies contain
`ok`, `protocol:1`, `revision` and `data` (or `error`). HTTP clients receive a
descriptive error on rejection. Unknown operations/fields are rejected.

```json
{"op":"inspect","sections":["player","location"]}
{"op":"survey","radius_m":128}
{"op":"tune","revision":0,"values":{"particles":0.5,"sparkles":false}}
{"op":"material","revision":1,"family":1,"tint":[1,1,1],"roughness":0.8,"reflectance":0.5}
{"op":"model","revision":2,"asset":"a-loaded-name","text":"size 8 8 8\n..."}
{"op":"undo","revision":3}
{"op":"reset","revision":4}
{"op":"vitals","mana":0.1,"health":0.5,"hunger":1}
{"op":"camera","position_m":[0,100,0],"yaw":0,"pitch":0}
{"op":"time","fraction":0.25}
{"op":"capture","name":"woodland-day"}
{"op":"perf"}
```

`perf` returns the running session’s rolling frame-time percentiles (avg, p50, p95, p99, max), average FPS and 1% low, resolution, adapter and view distance, with the age of the sample. It also names where the time goes: `largest` lists the three biggest averaged costs across CPU stages and GPU passes, `cpu_ms_avg` and `gpu_ms_avg` give every stage (`cpu.render` includes waiting on the GPU; `gpu_ms_avg` is null without timestamp queries), `scene` gives drawn chunks, triangles, lights and shadow draws, and `streaming` gives the pending, generating and meshing queues with resident memory. `stages_ms` splits `cpu.gameplay` and `cpu.streaming` into their ten largest named sub-stages in ms per frame (`stream.*` are the streaming steps). Read `largest` first when a session is slow, then `stages_ms`, and `streaming.pending` to tell a world still loading from a steady frame. The game publishes them at 5 Hz only while the bridge is open. They describe this session on this hardware, not a controlled A/B, so compare builds with the interleaved frame bench. **Frame stats** in the Engine workbench shows them, and **Gather Context** adds them (`livePerf`) only for briefs that mention performance, frames, stutter or similar, to keep token use low.

Vitals are fractions of current maxima (health minimum 0.01; dead players must
respawn). Camera placement requires creative/spectator, uses world metres and
does not resolve collisions. Inspect the destination before moving. Captures
accept unique 1..48-character letters/digits/hyphen/underscore names and remain
inside the active playtest's capture folder. Ordinary commands remain available
through the existing command panel.

## Iteration discipline and owners

1. Gather the smallest useful source context and native sections.
2. Name the intended player experience and an observable comparison.
3. Inspect current revision, change a few controls, record the actual result.
4. Critique readability, balance and interaction with existing systems.
5. Refine or undo; use source review/save only when making a durable edit.

`crates/app/src/dev_panel/engine.rs` owns native commands and validation;
`world/ambience.rs` owns location rules; `material_studio.rs` and
`mesh/models/voxel_asset.rs` own their preview stores. `engine-service.mjs` owns
local transport, presets, captures, sampling and AI observations. The browser
and CLI consume those same capabilities rather than implementing parallel rules.

Future controls should extend this protocol with narrow inspect sections,
bounded values and explicit reload/persistence semantics. Do not advertise an
editable field as live before a native caller actually consumes the override.

## Fast iteration and world fixtures

Set `AXIOM_DEV_EXE` before starting the server to run any built executable, for
example `target/debug/minecraft_style_voxel_prototype.exe`; no release-fast build is
needed. A session accepts `"view": 4..64` (chunks): small values load quickly and fit
debug builds, e.g. `{"world":"hills","seed":74,"scale":1,"view":6}`.

```powershell
node tools/axiom-dev/engine-cli.mjs command gamemode creative   # any solo chat command; slash optional
node tools/axiom-dev/engine-cli.mjs command tp 35.5 38 70
node tools/axiom-dev/engine-cli.mjs fill 38 37 64 38 38 64 Ice  # inclusive voxel box, at most 4096 cells
node tools/axiom-dev/engine-cli.mjs probe 38 37 64              # block in one cell
node tools/axiom-dev/engine-cli.mjs hedrons 256                 # mana hedrons, capture state, pylon cells
node tools/axiom-dev/engine-cli.mjs capture-hedron              # build the pylon frame on the nearest one
node tools/axiom-dev/engine-cli.mjs bodies                      # moons and planets: distance, altitude, mesh or sky disc
node tools/axiom-dev/engine-cli.mjs bodies moon 600 day         # stand 600 m above the moon's sunlit ground
```

`bodies` needs a Planet world session (`"world":"planet"`). Sides: `day` (sun 20 degrees
up, craters cast shadows), `noon`, `night`, `far` (away from home), `near`. The anchor to
the body follows on the next fixed step; see `docs/axiom-notes/moons-and-planets.md`.

`command` reports `needs_ui: true` when the game window, not the protocol, applies the
effect. `fill` edits loaded chunks only and reports how many cells now hold the block.
Edits land on the next frame, so read state back in a later call. Offline, `<exe>
--benchmark-world=hills --benchmark-seed=N --terrain-survey` prints hedron sites with a
ready `--benchmark-terrain-camera` pose.

## Machine tests

```powershell
'{"input":{"Copper ore":64},"energy":5000}' | node tools/axiom-dev/engine-cli.mjs test 40 37 64 Crusher 600
node tools/axiom-dev/engine-cli.mjs test 40 37 64 120          # existing machine: step only
node tools/axiom-dev/engine-cli.mjs machine                     # looked-at machine; machines [radius] [Kind]; machine-kinds
```

`test` places the kind when given, applies the stdin `set` object (`mode`, `target`,
`enabled`, `recipe`/`filter` with -1 to clear, `energy`, `input` {resource: count},
`clear_output`), steps up to 60 s of fixed ticks, and prints `end` (final state)
plus `changes` ({field: [before, after]} per probed cell). Reports omit zero, false
and empty fields; `off` marks a disabled machine. Machine commands print only the
native data, not the envelope. Steps run outside the frame budget; drills and
quarries edit resident chunks only. Single-step commands (`place-machine`,
`set-machine`, `step-factory`) remain for scripted sequences. F3 shows the same state.

`{"op":"replay","ticks":600,"sections":["world","civilization"]}` snapshots the factory through its save codec, steps it `ticks` fixed steps (at most 60 s), hashes the chosen `inspect` sections plus the factory state (FNV-1a), rewinds to the snapshot and runs again. It replies `hash_a`, `hash_b`, `same`, `start_a`/`start_b` with `restored` (whether run b began at the same observed state), `summary` (run b's final view) and `note`. The restore is approximate: voxel edits, inventory, dropped items and the day clock are not rewound, so assert `same` together with `restored`.

## Enemy tests and scenarios

```powershell
'{"affixes":["Warded"],"elements":["Wet","Shock"],"health":50}' | node tools/axiom-dev/engine-cli.mjs spawn-enemy "Blade Rotor" 2
node tools/axiom-dev/engine-cli.mjs enemies 64                  # nearest first: kind, health, affixes, shield, statuses
node tools/axiom-dev/engine-cli.mjs clear-enemies               # all; pass a radius for nearby only
node tools/axiom-dev/engine-cli.mjs scenario tools/axiom-dev/scenarios-combat/field-foes.json
```

`spawn-enemy` takes any bestiary name; groups fan out sideways 3 m ahead unless
`position_m` is given, and blocked spots are skipped. Elements apply as one hit each.
`clear-enemies` accepts one finite nonnegative radius in metres, including zero.
Invalid radii and extra arguments are rejected without sending a request. Only
omitting the radius requests clearing all enemies.

`scenario` runs `{steps:[{op,..., expect}]}` (the factory-lab shape) or
`{steps:[{request, expect}]}`; `expect` maps dot paths in the reply data to a value or
`{min,max}`. Ranges require finite numeric bounds and numeric results; arrays
compare exactly. Object expectations must be nonempty ranges with only `min`
and/or `max`; use dot paths to assert fields of objects. Unlike factory-lab,
operators such as `lt` and `absent` are unsupported and rejected before any step
runs, along with malformed expectations. It prints `pass` and failures and exits
1 on failure. Before execution, every step must contain a request object with a
nonempty string `op` (flat or nested), and expectation paths must have nonempty
dot-separated segments. Native operation names, payload fields and runtime
conditions are still checked by the engine as each request runs. Execution is
not atomic: runtime failures can leave earlier changes in place.
Results distinguish planned `steps`, `attemptedRequests` (including a request
that throws), `successfulRequests` (native replies received without error), and
`assertionsChecked` (including failed assertions). An assertion failure does not
undo or stop later steps; a request error stops execution. Missing actual values
are identified with `missing: true` in failures. Field foes
(`world/adventure/field_foes.rs`): Blade Rotor 60, Stone Colossus 61, Ruin Walker 62;
the Great Rock Worm is burrower strain 87.

## Realm layout editor (Gilded Cave)

**Playtest → Realm layout editor.** Start a fresh world with world `gilded`
(any seed), then **Load layout**. Every room and structure is one native
`Layout` (`crates/worldgen/src/gilded.rs`, schema `LAYOUT_FIELDS`): Gallery,
Coin cavern, Passage, Grotto and Light groups, about 77 fields with units,
bounds and help text served by the engine. Sliders, colour pickers and choices
apply live (or with **Apply** when Live is off); resident chunks regenerate.
**Reroll shapes** takes every shape from another seed and keeps the light;
**Reset to seed** drops the edits; **Save to world** writes
`gilded_layout.ron` beside the world save, which the game loads with the world;
**Copy RON** copies the whole layout. **Go to view** moves the camera to a
review pose (creative or spectator), **Capture** saves a native frame.

CLI: `'{"op":"layout"}'`, `'{"op":"layout","action":"set","values":{"pillar_form":1,"hoard_air":"#ff2a1a"}}'`,
actions `describe`, `set`, `reset`, `reroll` (`seed`), `save`, `export`, `view` (`view`).
Edits are dev previews; player edits inside regenerated chunks are kept.


## content_probe (no world needed)

Read-only scratch observer for pure content functions. Request: `{"op":"content_probe","displays":["<block>"],"reactor":{"ignite_ticks":..,"burn_ticks":..,"heat_per_tick_k":..,"coolant_removes_k":..,"scram_above_k":..,"breach_above_k":..,"out_energy_per_tick_j":..},"reactor_ticks":N,"cooled":true}`.
Reply: `pack_hash` (installed datapack hash), `displays` (per block: `w`,`h`,`palette`,`max_writes_per_step` after clamping, or `spec:null`), `reactor` (`energy_j`, first 8 `accidents`, final `phase`, `tick`, `heat_k`; null without a def). Covers ENG-MOD-11, ENG-MOD-14 and A13-07.

## Live co-pilot (copilot-cli.mjs)

Pairs a vision model with the human playing this panel's world. `node tools/axiom-dev/copilot-cli.mjs look [inspect|playtest|art] ["focus"]` grabs a `frame` plus `inspect` player/location/look and `perf`, asks NVIDIA `nemotron-3.5-super-vl` (local vision only as fallback, never while the game holds the GPU), and appends a note (summary, score, issues with fixes, cited files checked to exist, up to three suggested actions) to `%LOCALAPPDATA%\axiom-dev\copilot\feed.jsonl`. `watch [mode] --every 90 --max 20` repeats while the picture changes; `note "text"` sets the developer's focus; `feed [n]` reads; `apply <note-id> [index]` runs a note's actions, allowlisted to `time`, `weather_set`, `frame_style`, creative `camera`, `tune` (undoable) and the `time/weather/gamemode/tp/give/effect/clear-enemies` chat commands. Veyra reads and drives the same feed through `/v1/studio/copilot` (see `C:\AI\veyra\integrations\axiom-studio\README.md`).
