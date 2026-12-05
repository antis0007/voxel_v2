# Owner priorities for the swarm lead

The swarm lead may only pick rows that serve one numbered item below, and each row says which
(`Serves P<n>`) and the number or picture it moves. Edit this file to redirect the swarm; it is read on every
lead round. One item is the focus of each round, in rotation. The tag after the number picks the kind of
finding the lead looks for: `[perf]` wasted work, `[look]` a visible flaw in the drawn picture, `[sim]` a
physical rule that is wrong or missing.

P1-P6 drafted 2026-12-02 from the owner's 2026-11-29 to 2026-12-01 play notes. P7-P11 added 2026-12-03 after
the owner asked for visual quality, physics and engine detail, and optimisation. Owner: reorder or strike freely.

- P1 [perf] Weak-hardware frame time. UHD 770 weak profile (`VOXEL_GPU_POWER=low --benchmark-profile=integrated`):
  terrain pass 48 ms, near field dominates (floor 19.5 ms vertex+raster, fog tail 6.1, sky visibility 5.6,
  torches 4.5, relief/wet 4.3). Target: terrain under 33 ms with no visible loss inside 64 m. Report the
  stage time before and after. Stacked heuristics that do not move the number get reverted.
- P2 [perf] Startup and load time. A fresh exe compiles pipelines for 24-60 s; a planet world takes over 3 minutes to
  load. Cache or defer pipeline creation; report seconds to first frame and seconds to playable.
- P3 [sim] Believable planet terrain within 64 m of the player. Refine tilted strata (gate 736, `crates/worldgen/src/planetary/tilted.rs`)
  and buried history (737); never add a gate constant. Must move a planet lab or headless number (riser
  fraction, drainage density, exposed-bed variety).
- P4 [sim] Simulation faults a player sees. Ice at 25 C never melts (thermal rule in `crates/app/src/simulation`,
  fixed-step, report melt ticks). Fluids, sand and rigid bodies stay deterministic and cheap.
- P5 [perf] Motion smoothness. Companions and projectiles are drawn at the newest step instead of blended
  (`simulation::fixed::blend_offset`); gait phase drifts by up to one step. Report the per-frame position error.
- P6 [perf] CPU frame spikes on strong hardware. p99 frame time and the largest CPU stage in the benchmark's `stages_ms`.
- P7 [look] Near-field terrain shading within 64 m: contact shadow and ambient occlusion in creases, wet and
  rough surface response, relief on block faces, stair banding on small voxels, light leaking at chunk edges
  (`crates/app/src/shaders/world_shader.wgsl`, `crates/app/src/shaders/indirect_gather.wgsl`). Shows in the
  look check scenes `hills-no-clouds` and `quarter-static`. Terrain stage time must not rise by more than 0.3 ms.
- P8 [look] Places that look different from each other. Biomes share one grass and sand palette: the identity
  bench (`scripts/identity_bench.py`) reads a median colour distance of 5.5 between biomes against 12 inside the
  reference set. Move it with material, foliage and ground-cover tables in `assets/biomes.ron` and
  `assets/materials.ron` and the foliage shader (`crates/app/src/shaders/foliage_surface.wgsl`); report the median.
- P9 [look] Water, fog and distance. Shoreline and underwater transitions, fluid surface normals and reflection,
  fog and haze banding, hard edges where far terrain meets near terrain (`crates/app/src/shaders/fluid_surface_shared.wgsl`,
  `crates/app/src/shaders/underwater_shared.wgsl`, `crates/app/src/shaders/atmosphere_shared.wgsl`). No hue shift
  in sky or cloud colour. Shows in `hills-static` and `superflat-static`.
- P10 [sim] Physics detail. Water, sand, heat and rigid bodies behave like the real thing at the scale a player
  watches: flow that levels, piles that hold an angle of repose, heat that conducts and changes state, bodies that
  rest without jitter (`crates/app/src/simulation/cellular.rs`, `crates/app/src/simulation/thermal.rs`,
  `crates/app/src/simulation/rigid.rs`). Must move a number an existing `assets/scenarios/*.ron` scenario or
  headless op reports, with step cost not higher.
- P11 [perf] Strong-hardware headroom spent on detail. On the default profile, find per-frame work that can be
  skipped or batched (draw calls, triangle count, uploads, visible-set rebuilds) and report the stage time freed;
  the lead names which P7-P9 detail that time could pay for.

Look rules (every `[look]` row): shading stays smooth and continuous, with no palette or luma quantisation and
no posterised bands; exposure stays balanced, never blown out; one visible idea per row; the change lands on by
default; the row states which look check scene shows it and what a viewer sees differently. The look check
stores a before and after still of each scene for the owner, who rules on every look.

Not swarm work (main session only): colour grade and tonemap, sky and cloud art direction, new systems, new
lore or names, generator gates.
