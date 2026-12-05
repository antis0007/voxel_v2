# Runtime performance and debugging map

Source review: 2026-10-29, shared `voxel_v2_backup` checkout. This is a
source-based review, not an FPS benchmark. Preserve active contributors' edits.

## Changes from this review

| Path | Change | Work removed | Contract preserved |
|---|---|---|---|
| `crates/app/src/world/weather/scroll.rs` | Extracted clipmap scrolling; copy overlapping rows in place | Three full texture clones per scroll: 786,432 bytes of temporary snapshots per 128×128 level | Same sample coordinates, exposed-texel evaluation, full GPU upload and row-major summary reduction |
| `crates/app/src/render/streaming/indirect_draws.rs` | Retained draw/byte/run vectors; `pack_arguments` emits runs alongside bytes | Fresh draw/byte vectors, temporary page list and intermediate run vectors | Stable order within each page, argument layout, per-list GPU buffers and empty-batch clearing |

Retained vector capacity is a CPU memory tradeoff, not free memory. Capacity
grows to the largest observed batch. Stable page sorting may still use temporary
scratch. Neither change establishes an overall frame-time improvement without
a matched native measurement.

## Review findings and boundaries

| Subsystem | Current observation | Next useful evidence |
|---|---|---|
| Shadow fitting/submission: `render/shadow.rs` | Selected layers rebuild their draw lists and sort projected chunk depth; the sort recomputes transforms inside its comparator | CPU cull/sort time and GPU shadow time; consider cached sort keys only if this is material |
| Solar shadow cache: `render/shadow.rs` | Angular reuse threshold is now `1e-8`; nearest plus rotating outer layers retain their update budget | Adjacent native daylight frames and shadow GPU cost; never restore long pauses to hide cost |
| Terrain streaming: `render/streaming.rs` | Ownership, upload admission, cancellation and installed mesh publication are intertwined | Missing-near counts, queue age and upload bytes during motion; preserve publication boundaries before extracting helpers |
| Atmosphere: `render/atmosphere.rs`, `render/sky_probe.rs` | Sky terms already use a small shared compute probe; LUTs have input-based reuse | Native terrain/cloud/sky pass timings; no reason to replace this with per-pixel work |
| Weather: `world/weather.rs`, `world/weather/scroll.rs` | Time no longer rebuilds samples; scrolling still needs full GPU upload because addressing is not toroidal | Weather upload bytes and CPU weather stage; partial uploads require a compatible GPU addressing design |
| Multiplayer: `multiplayer/replication.rs` | Unchanged sections are suppressed after serialization/hash; several large state sections still encode each capture | `VOXEL_NETWORK_PROFILE`, bytes and capture time with real containers/players; revision tracking must cover every writer before skipping serialization |
| Scanner: `world/scanner/view.rs` | Delta contributions and topology polling already exist; consolidation preview can still do substantial work after a change | Storage-index rebuild frequency and preview cost; active storage work is left intact |
| Fixed gameplay: `simulation/fixed.rs`, `simulation.rs` | Fixed-step ownership and deferred authority are explicit; tracing is opt-in | Stage stalls versus render stalls; changing tick rate or batching needs separate behavior evidence |
| Frame driver: `main.rs` | Large duplicated lighting/camera preparation remains a readability risk | Extract one shared frame-input owner after coordinating main-loop edits; avoid a wholesale rewrite during concurrent work |

## Residents discovery stall, 2026-11-28

Reported symptom: multi-hundred-millisecond sim hitches in orbit and low surface
frame rates. The always-on session log of the reporting session
(`perf-session.log`, Home planet, RTX 4090, half-metre voxels) shows the cause
without a rebuild: `[perf-stages]` put `residents-discovery` at 0.7-0.9 s per
call (73-99 % of the whole fixed step in most intervals), 0.19 s/s while in
orbit, and 4.6 s at p99 when catch-up steps ran several calls in one frame. Over
the session it was 116.8 s of the 236.7 s fixed-step CPU.

`world::adventure::wildlife::vehicle::service` runs once a second and surveyed
the 3x3 parcel cells around the feet on the gameplay thread. Each
`households::site` samples its plot plus its whole approach lane
(`settlement::connected`, up to ~80 `sample_column` calls), so crossing into new
village cells cost about 500-760 cold planet columns inside one fixed step.

Changes:

- `crates/worldgen/src/households.rs`: `nearby` reads only finished surveys and
  asks one bounded `household-survey` worker for the rest (shared map keyed by
  seed, generator, planet fingerprint and cell; 8192 entries). `site` and
  generation are unchanged, so terrain hashes are unaffected.
  `nearby_surveyed` keeps the synchronous path for review tools.
- `crates/app/src/world/adventure/wildlife/vehicle.rs`: the discovery is skipped
  when the feet are more than 4x `SPAWN_METRES` above the local ground, where no
  resident can be in the spawn band (flight, ascent, orbit).
- `crates/app/src/simulation/fixed.rs`: `realm-and-habitat` is split into
  `manyfold`, `chests-carry`, `lightless-life` and `habitat` so the next session
  log names which part of the ~3 ms orbit step is left.

Not verified after the change: no GPU gameplay session was run here. The
acceptance check is the next `perf-session.log`: `residents-households` near
zero, no multi-second fixed-step spike, and `habitat` separated from
`chests-carry` in orbit. Terrain output must stay identical (discovery only).

## Start from the symptom

- A whole-frame stall: `VOXEL_FRAME_STAGE_TRACE=1` logs event entry/exit.
- A gameplay-step stall: `VOXEL_GAMEPLAY_TRACE=1` logs stages taking at least 12 ms.
- Weather rebuild/upload suspicion: `VOXEL_WEATHER_TRACE=1` logs scroll level,
  offset, reused/rebuilt texels and full-upload status. It is cached once at
  startup and silent by default. Full refreshes after seed/control edits are
  handled by `weather.rs`; scroll traces cover the movement path only.
- Slow host images: `VOXEL_NETWORK_PROFILE=1` logs capture time and raw/compressed
  byte counts. Low transferred bytes do not prove cheap serialization.
- Render cost: native benchmark output separates GPU shadow, terrain, raymarch,
  sky and composite time. Keep configuration, executable hash, seed, camera,
  resolution, weather, time and streaming state with every result.

Set environment flags before launching the executable. Do not infer performance
from a screenshot, stale benchmark output or a successful compile. Capturing
many PNGs also changes frame timing; measure separately from dense capture.

## Invariants when editing

- Weather scroll reads old rows before overwriting them: positive Y offsets
  visit destination rows ascending; negative offsets visit descending.
  `copy_within` handles horizontal overlap. Summary order remains row-major.
- Indirect page runs refer to the packed byte order, with offsets in bytes,
  not draw indices. Clear runs for empty batches. GPU argument buffers belong
  to individual draw lists; sharing them can make all lists read the last write.
- Shadow matrices and texture layers publish as a pair. Preserve current
  origins, caster coverage, urgent edits and the solar-motion threshold.
- Avoid topology/save/network changes as incidental performance refactors.

## Local verification

Compile: `cargo check --offline -p minecraft_style_voxel_prototype`.
Whitespace: `git diff --check -- <touched tracked paths>`.
No tests or CI are added/run under the current user instructions. Compile and
source review do not certify weather-scroll equivalence or native frame times.
Use disposable saves for runtime reviews; never migrate an existing world just
to obtain a benchmark. Check `docs/TRACKING.md` for actual command outcomes.

## Hills flight diagnostic, 2026-11-15

The horizon built a diagnostic fingerprint on the render thread for each
coalesced target. It tested visibility of edit bounds and could sample
procedural terrain, although its sole consumer was a publication log. Target
matching, edit scope validation and atomic publication use the snapshots
directly. The fingerprint scan was removed. Late GPU uploads now keep a clean
resident mesh in place if they no longer match the requested LOD. A column's
local fallback draws the outgoing LOD even if the incoming mesh is empty.
Night-spawn floor searches now reuse one procedural sample per column and keep
the same voxel read order and bedrock rule.

Receipts are under `target/travel-continuity-20261115`. Hills seed 7, 1 m voxels,
1080p at 100% scale, view radius 8, physics on, 12 s warmup, 18 s `lod-travel`.
The RTX 4090/Vulkan run used a recent debug executable for diagnosis and an
optimized `release-fast` candidate from the live checkout. Build and source
differences preclude a controlled speedup claim.

| Run | p95 frame | p99 frame | Worst frame | Mean / worst horizon CPU during measurement |
| --- | ---: | ---: | ---: | ---: |
| `initial-hills` | 49.380 ms | 245.413 ms | 451.514 ms | 10.174 / 312.351 ms |
| `candidate-hills` | 35.664 ms | 42.861 ms | 57.107 ms | 0.319 / 7.312 ms |

`candidate-hills-visual` was a separate readback run. Frames 019 and 070 show
surface lighting and visible handoff artifacts, including stippled coverage
and conspicuously simplified distant trees. The route still misses 60 FPS on
the review GPU. The timed candidate's selected GPU terrain and shadow passes
average 15.518 and 5.368 ms respectively. Entry-level GPU pacing and clean
terrain continuity remain open.

The capture run also had a 419 ms frame, with 407 ms of streaming wall time
and 15.625 ms of coarse render-thread CPU time. The responsible wait remains
unidentified. Readback timing stays separate from performance acceptance.

The same candidate rendered the torch-lit First landing in
`target/cave-visibility-review/travel-20261115-candidate-light`. Frame 001
retains the pillar, floor, distant doorway, held torch and cave light falloff
seen in the prior capture. This covers that cave pose and the recorded Hills
route. It leaves water and metal reflection behavior unverified.
