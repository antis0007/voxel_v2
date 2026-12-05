# Undercrown frame cost, 2026-11-12

## Setup

- Build: release-fast, built from a D: snapshot of the shared tree.
- Hardware: 4090, default benchmark view distance.
- Voxel scale: 1 m.
- Camera: `VOXEL_REVIEW_DUNGEON=undercrown:<room>`.
- Flags: `--benchmark-motion=cloud-review --benchmark-warmup=17 --benchmark-duration=10`.
- One pass per room per generator, not interleaved. Treat the timings as indicative only.

| room | gen | median ms | p95 ms | GPU pass ms | shadow ms | terrain draws | terrain tris |
|---|---|---|---|---|---|---|---|
| First landing | 290 | 30.6 | 41.8 | 30.2 | 6.0 | 757 | 5.28 M |
| Counterweight hall | 290 | 23.4 | 29.7 | 20.7 | 6.0 | 756 | 5.35 M |
| Crown Chasm | 290 | 30.0 | 44.3 | 28.6 | 6.8 | 725 | 4.96 M |
| Bridge village | 290 | 25.8 | 35.3 | 24.9 | 6.4 | 724 | 5.24 M |
| Hall of patient bells | 290 | 22.9 | 36.1 | 19.5 | 5.8 | 715 | 4.87 M |
| Clifftop observatory | 290 | 24.2 | 32.5 | 23.9 | 5.4 | 752 | 5.20 M |
| First landing | 292 | 18.6 | 23.7 | 18.5 | 4.7 | 757 | 5.28 M |
| Counterweight hall | 292 | 16.5 | 21.6 | 15.3 | 4.8 | 756 | 5.35 M |
| Crown Chasm | 292 | 12.7 | 17.2 | 11.9 | 5.1 | 725 | 4.96 M |
| Bridge village | 292 | 24.0 | 32.4 | 23.7 | 6.2 | 733 | 5.12 M |
| Hall of patient bells | 292 | 25.4 | 31.1 | 24.6 | 6.0 | 715 | 4.87 M |
| Clifftop observatory | 292 | 31.2 | 39.6 | 30.4 | 6.1 | 752 | 5.20 M |

## Findings

- **The frame is GPU-bound in terrain.** Inside every room the GPU draws about 5 M terrain triangles in about 730 draws, which matches surface frames at the same view distance. The hills, terrain and caves around the Undercrown are drawn even though the room hides them. Cave culling does not remove them at this distance.
- **Shadows cost 5–7 ms per frame**, the second largest item.
- **Generator 292 prop models add nothing measurable.** Triangle and draw counts are within 0.1 %. The swings in the timing columns are run-to-run noise: for example, the same Crown Chasm pose took 30.0 ms and 12.7 ms with identical triangle counts. A reliable A/B needs interleaved passes.
- **Torch occlusion upload time is not in frames.csv**, so this capture could not test the half-scale restamp suspect.

## Why cave culling removes nothing

`[benchmark] latest_scene` now prints `cave_culled`. It was 0 in First landing and Crown Chasm. A throwaway diagnostic (D: snapshot only) in First landing showed:

- The LOD 0 grid was 17 × 12 × 20 = 4080 chunks. The walk reached 4074 of them, so it leaks out of the Undercrown almost at once.
- Of 661 frustum-visible chunks, 449 (68 %) were LOD > 0. `Occlusion::hides` never culls those, so even a sealed walk could remove at most a third of the draws.

## Next levers from the capture

1. Find the leak. Likely causes: the well and entrance shafts, cave noise connecting the rooms to the hill surface, and 32 m chunks whose single flood component joins room air to cave air. Log the walk's path from the camera chunk to the first surface chunk.
2. Give LOD > 0 meshes a conservative connectivity, for example the OR of their LOD 0 children's links, or compute it from the coarse voxels. Then let `hides` cull them.
3. Re-measure triangles and GPU time in the same rooms, with interleaved passes.

## Conservative distant culling, 2026-11-15

Implemented a first part of item 2 in `render/streaming/occlusion.rs`:

- Coarse meshes are now eligible to be hidden behind the exact nearby walls.
  They still supply fully open connectivity, so simplified terrain cannot
  invent a closed passage. This does not yet compute coarse connectivity or
  repair the Undercrown leak described above.
- Unknown/coarse meshes retain a one-chunk overhang halo next to reached
  space. The walk includes an open border around resident bounds.
- Active LOD fades remain visible. A fading-in exact wall also stays open to
  the walk until its fade ends; cached reachability expires at that deadline.
- Scratch remains capped at 524,288 cells. If the full resident box exceeds
  that limit, use the exact-mesh box; chunks outside it remain visible. Results
  are reused until the camera chunk, mesh revision or fade deadline changes.
  Box sizing uses checked 64-bit arithmetic so distant resident outliers cannot
  overflow the bound calculation.

Acceptance remains fewer hidden terrain draws with unchanged visible geometry,
including cave entrances, overhangs and moving LOD transitions. The target is
1080p/60 FPS on an entry-level dedicated GPU. No tests, benchmarks or native
captures have been run for this increment; there is no measured speedup or
visual acceptance yet. The historical 4090 timings above are not that target's
baseline. `cargo check --profile release-fast -p minecraft_style_voxel_prototype
--bin minecraft_style_voxel_prototype` passed after the final code change,
including validation of 28 composed WGSL programs. Log:
`target/cave-lod-continuity-release-check.log`. Existing compiler warnings
remain. The debug-profile attempt was cancelled while waiting for another
build's directory lock; the optimized check completed in the existing cache.

## Camera and opening isolation, 2026-11-15

Source inspection found two definite false paths in the old walk: its camera
chunk always emitted all six faces, including from a sealed interior room;
and entering anywhere on a face activated every component touching that face.
These are code-level causes, not a captured diagnosis of the historical
4074/4080 Undercrown walk. Real connecting shafts and cave passages remain open.

Implemented in `mesh/connectivity_portals.rs` and `streaming/occlusion.rs`:

- Seed the walk from the camera voxel's connected air component, using the
  source that matches the installed exact mesh. Missing, embedded or fading
  camera sources fall back to open visibility. Camera flood scratch and a
  4 KiB opaque-block mask are reused while the source identity is unchanged;
  camera movement only reruns the world walk if its exit openings change.
  A weak source handle prevents identity reuse without retaining voxel data.
- Terrain workers retain separate component openings on an 8x8 tile grid per
  face. Adjacent chunks exchange matching tiles, rather than an entire face.
  Four-voxel tiles round outward: they can still overdraw narrow passages but
  cannot make an actual opening smaller. This is conservative connectivity,
  not exact line-of-sight occlusion through every bend.
- At most 32 components per chunk and 8 MiB of retained opening arrays across
  resident, pending and reusable meshes. Overflow uses the original open/face
  summary. All-open and sealed summaries need no opening arrays.
- Only published, currently owned exact meshes can close the walk. Edited
  chunks, new-column fades and LOD fades stay open; their state participates
  in cache invalidation. Overhanging models keep the existing visibility halo.
- `VOXEL_CAVE_TRACE=1` enables a bounded, at-most-once-per-second diagnostic on
  walk rebuilds: camera seed tile counts, reached-cell counts and up to 64
  parent steps toward the loaded box's upper boundary. Each step identifies
  unknown connectivity. This is an escape route through the conservative
  graph, not proof of a direct sightline or of reaching the physical surface.

No generator, save, geometry, shader, resolution or view-distance changes are
part of this increment. Native captures, an escape trace at the historical
poses and entry-level-GPU timing remain unverified. No tests or benchmarks
have been added or run. The final `cargo check --profile release-fast -p
minecraft_style_voxel_prototype --bin minecraft_style_voxel_prototype` passed,
including 28 composed WGSL programs, in 22.98 seconds. Log:
`target/cave-portals-final-check.log`. Compiler warnings remain. An earlier
check caught transient incompatible foliage edits in the shared checkout;
those files were subsequently updated independently and were left intact.

## Native verification protocol, 2026-11-15

Owner requested in-game verification and continued performance work. Use
`tools/Review-CaveVisibility.ps1` for paired culling-on/off runs of one frozen
executable at 1920x1080, 100% render scale, generator 292, seed 2738958700,
view 16, fixed clear weather and fixed time. Automatic quality is disabled by
benchmark mode. Capture runs include escape tracing and are excluded from
timing claims. `-Motion -Capture` uses the authored room's continuous 24-second
approach/retreat route; this verifies rendered continuity, not player collision.

Compare First landing and Crown Chasm. Check visible walls, floor, ceiling,
openings, props and moving-frame continuity against culling disabled. Reject
any missing visible geometry. Interleave timing runs and inspect pending
streaming, triangles, terrain/shadow GPU cost and frame p95 before attributing
improvement; a p95 regression above 5% needs investigation. The available GPU
is an RTX 4090, so these results cannot certify entry-level 1080p/60 FPS.

Evidence root: `target/cave-visibility-review/`. The initial shared-build launch
stopped before loading a room because its build/runtime WGSL fingerprints
differed. It is excluded from all visual and performance claims. Source inputs
were copied and hashed into `source/source-manifest.json`; a separate build
directory and disabled incremental compilation avoid the shared stale cache.

### Native findings and rejected claims

The frozen build passed its runtime shader fingerprint check. First landing
on/off captures retained the same visible walls, floor, ceiling and doorway;
only flame animation visibly differed. Crown Chasm approach/retreat captures
retained the tower, stairs, bridge and crystals in the inspected frames. These
are rendered camera reviews, not collision, combat or whole-world acceptance.

The initial portal fix still drew 6,686,083 triangles / 1,204 chunks at First
landing, versus 6,698,685 / 1,205 with cave culling off. The trace escaped
vertically through connected space; the graph reaching its upper boundary
does not establish that the physical surface is visible. Two further versions
were captured: an outward-only camera flood and a generously padded view-cone
walk. Neither changed that draw count. The view cone reduced reached cells
from roughly 10,558 to 6,354, but that alone is not a rendering speedup.

Capture timing varied substantially while geometry counts did not. No timing
gain from those runs is accepted: readback, tracing and run-to-run variability
make them unsuitable evidence. Evidence labels: `landing-on-frozen`,
`landing-off-frozen`, `crown-motion-off`, `crown-motion-on-before`,
`landing-on-outward`, `landing-on-cone`.

`crown-motion-512mib` stressed terrain residency with a 512 MiB budget. Near
surfaces remained present in inspected first/middle/last captures; resident
terrain was about 448 MiB, with about 576 MiB allocated in the terrain arena.
The final scene drew about 2.52 million triangles. This is a memory-pressure
check on a 4090, not emulation of entry-level GPU throughput, and does not
justify reducing the default memory budget or claim universal LOD continuity.

### Sightline propagation

`streaming/occlusion_cone.rs` carries six dominant-direction cones through the
walk, each represented by two slope intervals. Crossing an opening intersects
the incoming intervals with its outward-rounded aperture. Merging paths takes
the bounding rectangle, so it can retain excess rays but cannot remove a ray
that any incoming path retained. The camera's whole voxel is included in the
aperture bounds. View-plane checks cover the cached normal's 0.03 rotation
tolerance; larger turns or a different camera voxel invalidate the result.
There is no near/far clipping of intermediate walk cells.

Ray records exist only for reached cells and are capped at 65,536 / 6 MiB.
Overflow declines culling entirely and caches that decision until invalidation;
it never truncates visible terrain or repeats the failed walk every frame.
Existing unknown-mesh fallback, overhang halo, dirty-mesh checks, ownership and
transition protections remain. The camera's 4 KiB opaque mask can be reused
after CPU voxel eviction while the same published, trusted mesh is installed;
its weak source identity prevents accidental reuse for a different allocation.

The first native ray-range build (`cave-review-rays.exe`, SHA256
`08E8CE7748E6756A3DF478BCA7DC6AA69263EE551FA200AFC09C4CA5E507886E`)
reduced First landing to 564 chunks / 4,683,221 triangles: 53.2% fewer chunks and
30.1% fewer triangles than culling disabled. The inspected same-pose capture
retained the room geometry. `crown-motion-rays` also retained the inspected
tower, stairs, bridge and crystals during approach/retreat. Capture timings
remain excluded. These are partial reductions in conservative overdraw, not a
claim that every hidden triangle or every possible escape route is eliminated.

`-Sweep -Capture -Seconds 24` adds a continuous +/-30-degree yaw to the Crown
Chasm approach/retreat, exercising turn-cache invalidation as well as motion.
The final cache-retention version and its non-capture timings are recorded below.

### Final static measurements

Final reviewed executable: `target/cave-visibility-review/cave-review-final.exe`,
SHA256 `4DFEFB9F39C650DAEC82C9D3D5FBC25A671A0E6A3A76649C5ADAD12370445DD4`.
Frozen input hashes: `source/final-source-manifest.json`; build log:
`final-build.log` (optimized build passed in 5m41s, existing warnings retained).
The shared checkout continued changing independently; this evidence belongs to
that frozen executable, not every later combination of concurrent changes.

All four runs use First landing, 12 measured seconds after 30-second warmup,
capture/tracing disabled, the same executable, RTX 4090 / Vulkan, 1920x1080,
100% render scale, view 16. Order was off A, on A, on B, off B.

| Run | Frame mean ms | Frame p50 ms | Frame p95 ms | Frame max ms | Terrain GPU mean ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Off A | 12.550 | 12.641 | 13.982 | 15.373 | 10.099 |
| On A | 12.132 | 12.207 | 13.613 | 14.718 | 9.710 |
| On B | 12.175 | 12.041 | 13.692 | 15.402 | 9.764 |
| Off B | 15.268 | 12.554 | 14.278 | 666.055 | 10.160 |

Terrain GPU time improved about 4%, much less than the 30% triangle reduction;
pixel shading still dominates. Both on runs reduced typical frame time modestly.
Off B contains six unexplained 174-666 ms pauses: recorded render CPU work stayed
around 4 ms, GPU pass time around 12 ms, with no terrain uploads. Their cause is
unresolved. Keep these raw samples; do not use the depressed off-B average FPS
to claim a larger speedup, or claim all stutter is fixed.

Every measured frame had zero reported near/visible missing chunks and zero
active terrain streaming (pending work was entirely parked offscreen). Triangle
counts were constant: 6,698,685 off and 4,683,221 on. GPU sample IDs had no
configuration crossovers. `static-timings.json` and `static-streaming.json`
retain the summaries; per-run folders retain raw CSVs, manifests and logs.
Process checks detected no competing known renderer; they are not a guarantee
that the machine had no other background activity. Entry-level-GPU 60 FPS and
broader world/generator coverage remain unverified.

### Final turning and memory reviews

`sweep-final-off` and `sweep-final-on` captured the final executable through a
24-second Crown Chasm approach/retreat and +/-30-degree turn. Inspected frames
002, 006 and 010 retained the same tower, stairs, overhead bridge, ceiling,
doorways and crystals. Camera phase and torch animation differ slightly between
runs; this is sampled visual comparison, not a pixel-identical or continuous
video proof. Both runs reported zero missing meshes throughout measurement.

Capture-free repeats (`timing-sweep-off`, `timing-sweep-on`) used the same route:

| Culling | Frame p50 ms | Frame p95 ms | Frame p99 ms | Frame max ms | Terrain GPU mean ms | CPU cull mean ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Off | 7.861 | 9.914 | 10.737 | 466.586 | 5.480 | 0.070 |
| On | 7.759 | 9.877 | 10.586 | 12.607 | 5.352 | 0.082 |

No measured turn-time p95/p99 regression was found. Both had zero missing
meshes and no active terrain streaming during measurement. The off run had
another unexplained 466.6 ms pause, with only about 9 ms recorded in its redraw;
the on run also logged a similar pause during warmup. This does not establish
that culling fixes those pauses. Traced capture runs showed much larger culling
spikes, reinforcing why tracing/readback are excluded from timing acceptance.
Raw results and summaries are in `sweep-timings.json` and `sweep-streaming.json`.

`sweep-final-lowmem` additionally imposed a 64 MiB voxel cache and 512 MiB terrain
GPU budget, after 45-second warmup. It completed with 4,103 CPU evictions and
3,464 GPU evictions, about 57 MiB CPU terrain and 448 MiB resident GPU terrain.
Inspected frames 002 and 010 retained nearby surfaces and lighting. However,
every measured frame reported missing frustum meshes: peaks 1,043 overall and
267 within eight chunks. `view_missing.rs` counts frustum intersections without
occlusion, so this does not prove visible holes in the captured room; it also
does not establish continuity through those missing areas. Treat this as partial
stress evidence, not a low-memory quality pass. Default budgets were not reduced.

### Remaining acceptance work

- Tighten residual conservative overdraw without hiding real openings; First
  landing still has an upper-box graph escape and draws 4.68 million triangles.
- Profile terrain pixel shading, which remains the dominant GPU cost. Preserve
  authored lighting and compare the same poses before accepting any change.
- Exercise travel into the missing regions under constrained budgets, and
  broader surface/entrance/LOD-boundary routes. Current reviews cover two rooms
  in generator 292, not every world or the newer default generator.
- Diagnose the unattributed long pauses and measure on an actual entry-level
  dedicated GPU before accepting the 1080p/60 FPS target. The 4090 and memory
  limits cannot substitute for that hardware.

## 2026-11-15 follow-up: local sightlines and memory handoffs

Acceptance remains intact visible geometry, authored lighting, textures and
view distance; no resolution, shader-quality or distance reduction is used.
Unknown or transitioning meshes remain conservative. The entry-level dedicated
GPU target is 1920x1080 at 60 FPS, not established by the available RTX 4090.

The camera's own chunk now propagates conservative ray ranges through air
voxels, rather than permitting any outward-connected path to seed a whole
chunk face. A FIFO traversal in increasing Manhattan distance collects all
predecessor rays before processing a voxel. Every straight ray has such a
monotone path. Apertures include the camera's entire voxel; merging paths only
widens ranges. This camera-only scratch is bounded to 3 MiB plus a 64 KiB queue
and reuses allocations. Ordinary mesh workers retain the simpler connectivity
flood. Shared ray math is now `mesh/visibility_cone.rs`. Irregular face masks
project contiguous tile runs individually rather than filling gaps first;
rectangular/full masks retain the one-projection fast path.

Low-memory corrections:

- Nearby uploaded pieces remain drawable until their own column publishes.
  Previously that fallback ran only while the entire draw list was empty;
  publishing one unrelated column could remove all remaining local pieces.
  The bounded 5x5x3 fallback does not claim horizon ownership.
- At equal horizontal distance, cache eviction now considers distance from
  the camera's height before absolute coordinate ties. Deep terrain no longer
  automatically outranks the current floor and ceiling.
- Whole-column retirement prefers keeping the movement/prefetch strip, but
  allows reclaiming it when needed for the player's current surroundings.
  The initial hard protection failed native memory review and was rejected:
  `followup-candidate-lowmem` showed missing local terrain, 1,040 resident
  meshes and stalled progress under 512 MiB GPU / 64 MiB CPU terrain limits.
  Prefetch priority must remain an eviction preference, not an extra pin.

### Evidence provenance and timing correction

This pass froze a fresh current-checkout baseline before these edits; previous
turn binaries are not used as a performance baseline. Inputs and build logs
are under `target/cave-followup-review/`; native run folders remain under
`target/cave-visibility-review/`. Optimized candidate build passed in 5m50s.

- Baseline `cave-review-before.exe`: SHA256
  `78ADC38B315EB35DE3DBE8F5860172C2D8A1146739DBFE6A04A8452B72BF4C2C`.
- Candidate `cave-review-candidate.exe`: SHA256
  `9F31786C589E676AE4BA8165FB836925FAFFC1A04FCAE5C386EB192A5B57818F`.
- `baseline-source-manifest.json` and `candidate-source-manifest.json` identify
  the inputs. The shared checkout continues changing independently.

A host-level process check found other compilers and a separate `--wand-lab`
process that the restricted shell's nonempty process list did not expose.
Therefore `followup-before-logged` and `followup-before-quiet` are explicitly
rejected as isolated timing evidence. The older review harness used the same
insufficient nonempty-list check: its earlier speed comparisons are provisional
too, not proof that no competing renderer existed. Geometry counts and captured
images remain useful. No peer processes were stopped. Only the mistyped owned
`followup-before-lowmem` run was stopped and rejected (case-sensitive room name).

The harness now requires host inventory access for performance acceptance,
rejects competing known renderers/compilers, and has an explicit `-Diagnostic`
mode that never counts as isolated performance evidence. `-Capture` remains
visual evidence only. Culling trace output is now separately opt-in with
`-TraceCulling`; it is unnecessary for image comparisons and can stall under
slow diagnostic output. Earlier capture runs in this section had tracing on.

### Initial native results

Settled First landing (generator 292, seed 2738958700, 1080p, view 16): baseline
draws 564 chunks / 4,692,259 triangles; candidate draws 542 / 4,356,911, a further
7.15% triangle reduction. `followup-candidate-diagnostic` held these counts
through all 2,016 measured frames, with zero missing-frustum meshes and no
active terrain streaming. The upper-box conservative escape still exists;
this is a reduction in overdraw, not elimination of all hidden triangles.

Inspected First landing images (`followup-before-visual/bench-000.png` and
`followup-candidate-visual/bench-000.png`) retain the same walls, doorway,
ceiling, floor and props. Torch pose and illumination phase differ. The early
baseline capture was still streaming, so its triangle total is not used for
the settled count comparison.

The candidate diagnostic still contains 74-194 ms pauses across several
different stages, including one 118 ms interval after presentation. Thus
neither logging suppression nor this culling change is accepted as a pause
fix. Route CSV now separates post-presentation work from time outside event
callbacks. An additional diagnostic-only current-thread CPU counter reuses
the existing Windows implementation, to distinguish CPU work from wall time
spent waiting or descheduled. Its coarse accounting must not be interpreted
as precise CPU cost for a single short frame; unavailable values are -1.

`followup-candidate-off-visual` also captured the same binary with culling
disabled: 1,205 draws / 6,712,552 triangles. The inspected image retained the
same room as culling enabled (mean RGB error 0.785/255, with high-error pixels
around animated torch/viewmodel areas). This supports visible-scene retention
at this pose, not a guarantee for every cave or camera position.

`followup-normal-sweep` retained the inspected Crown Chasm stairs, overhead
bridge, tower, ceiling and crystals at frames 003 and 010. All 1,733 measured
frames had zero missing-frustum meshes. Recorded culling cost was 0.092 ms
median / 0.234 ms p95 / 1.832 ms maximum; capture and concurrent compilation
exclude this run from FPS acceptance. The same culling implementation is used
by the corrected memory build.

`followup-threadcpu-diagnostic` isolated a 140.040 ms interval at its first
measured route frame (4000, 56.879 s): 130.216 ms was after the preceding
presentation, 9.761 ms in the redraw and 0.051 ms outside event callbacks;
Windows reported 0 ms thread CPU at its coarse 15.625 ms resolution. The
warmup-complete log/measurement transition occurs there. This supports mostly
waiting/descheduling, not 140 ms of cave computation; it does not identify the
specific blocking operation. Other runs also stalled mid-measurement in
different stages, so excluding the transition would not solve the whole issue.
Raw samples remain intact. The harness now puts its driver cache under its
writable review directory, avoiding denied cache writes and repeated cold
pipeline compilation in restricted review sessions; normal game cache policy
is unchanged.

### Corrected low-memory build

Memory-correction executable (retained as
`target/cave-followup-review/cave-review-memory.exe`), SHA256
`86C38A250491F0CCF9F00511647C0C3F7F4012CBA620EEEDE2295D0D2C3088F5`.
Input hashes: `memory-source-manifest.json`; optimized build passed in 8m59s
(`memory-correction-build.log`, existing warnings). Only the eviction preference
changes relative to the CPU-diagnostic build. The root checkout has additional
concurrent changes; these receipts identify the frozen reviewed build.

`followup-corrected-lowmem` runs with host process visibility, tracing disabled,
45-second warmup and 26-second Crown Chasm sweep, using 64 MiB CPU / 512 MiB GPU
terrain limits. Frames 003 and 010 retain stairs, bridge, tower, ceiling, floor,
crystals and nearby doors. The missing-room regression in the pinned-prefetch
candidate is absent in these inspected images. All 3,283 measured frames had
zero active terrain streaming (all pending work parked); resident terrain was
53.53 MiB CPU and 448.0 MiB GPU. Last receipt: 3,137 resident meshes.

Missing-frustum counters still peak at 1,040 overall / 264 within eight chunks.
They include occluded requested chunks; the inspected nearby room is intact,
but travel into every missing region is not covered. This does not establish
universal low-memory continuity. Earlier restricted runs had different process
conditions and tracing, so their settling speed/FPS must not be compared to
this host run as a measured speedup.

An independent repeat (`followup-corrected-lowmem-repeat`) again retained the
inspected nearby geometry at frames 003 and 010. All 4,126 measured frames had
zero active terrain streaming; CPU terrain stayed at 53.87 MiB and GPU terrain
at 448.0 MiB. Missing-frustum peaks were 1,041 / 266 near. The same limitations
about unvisited regions and capture-based performance evidence apply.

### Review-induced pause isolation

The full-host `followup-final-host-diagnostic` still recorded three >50 ms
frames: 66.869 ms after the warmup message, 103.546 ms at the 60-second phase
update, and 70.901 ms at the 75-second phase update. The latter two spent
97.305 / 64.690 ms in the UI/camera section that changes the native window title
and prints the phase; their recorded thread CPU was only 15.625 / 0 ms.
There were no terrain uploads or unparked jobs during measurement, and cave
culling was about 0.07-0.08 ms on those frames. Raw measurements are retained;
no outlier filtering or frame-clock resetting is used.

Quiet review mode now skips these native title/log updates and the warmup log.
Camera motion, weather changes, readiness gates, image capture and frame-time
accounting are unchanged. Explicit profiling output can still be enabled; the
cave-review script now defaults it off. This addresses diagnosed **review**
stalls, not proof that every normal-play pause has the same cause.

Final quiet-review executable: `target/cave-followup-review/cave-review-final.exe`,
SHA256 `35DDAF1C989CA53AD1057F7C663B117946332C969C1223A4DF77D0FF57D66217`.
The optimized build passed in 5m19s (`quiet-review-build.log`); hashes are in
`final-source-manifest.json`. Relative to the memory-correction executable,
only quiet-mode title/log guards changed. This frozen build retains the earlier
torch settings; concurrent root-checkout torch/admission edits are preserved
but are outside these visual/performance receipts.

`followup-final-quiet` completed 60 measured seconds / 4,921 frames on the
RTX 4090 at 1920x1080, view 16, full render scale, without capture or culling
trace. Frame median/p95/p99/max: 12.189 / 13.840 / 14.480 / 15.900 ms. All frames
retained 4,356,911 terrain triangles, zero missing-frustum meshes and zero
active terrain streaming. Culling median/p95/max: 0.078 / 0.093 / 0.216 ms.
No long frame recurred at warmup or the repeated 15-second review phase
boundaries. This supports the quiet-review pause fix without hiding samples
or changing graphics. It was explicitly a diagnostic run permitting other
host workloads, so `accepted_for_performance` remains false: no isolated
speedup or entry-level-GPU acceptance is claimed.

Remaining acceptance: broad surface/entrance/travel coverage on constrained
budgets, actual normal-play pause profiling, residual conservative cave
overdraw (the upper-box escape remains), and 1080p/60 FPS on the specified
entry-level dedicated GPU. Do not substitute this 4090 diagnostic or the
terrain-cache limits for that hardware check.
