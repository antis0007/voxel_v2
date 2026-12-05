# Whole-engine audit, 2026-11-26

Branch `integration/shared-tree-20261114`, about 535k lines of Rust in 19 crates, 24k lines of WGSL. Six read-only passes (voxel and meshing, renderer, simulation, worldgen, gameplay systems, net and shell and tooling). Nothing was profiled; costs are read from code. Line numbers are from the working tree on this date and will drift.

The rules that came out of this are in `.claude/rules/architecture.md`. This file is the evidence and the work queue. Supersedes `docs/AUDIT.md` (2026-10-22, describes a single 122k-line crate).

## The five biggest problems

### 1. A voxel has four sources of truth, and none is built for small voxels
- `World.chunks` holds only edited chunks. For every other voxel `World::get` (`crates/app/src/world.rs`, `get_with_procedural`) walks CA view, shard map, region index, a `RefCell` sample cache, then re-runs worldgen. The renderer keeps its own full generated chunks (`render/streaming/residency.rs`, `PackedBlocks`). About 970 `.get(` call sites; 10 use the batched readers.
- Edited chunks are always dense (`crates/voxel/src/chunk.rs`, `Box<[BlockId; 32768]>`, about 100 KB with light). The 64 MiB budget holds about 650 chunks; at quarter-metre scale that is 650 cubes of 8 m. `PackedBlocks` exists and is used only by the renderer.
- Terrain vertices are 56 bytes with u32 indices (248 bytes per quad). The 8-byte `mesh/packed_quad.rs` (665 lines) draws nothing.
- First edit of a chunk does a synchronous region read or a full `generate` on the game thread (`world/regions.rs`, `resident_edit`). Evicted chunks are read per voxel through a global mutex (`regions/read_cache.rs`).
- A failed region read returns `BlockId::Stone` (`world.rs`, `WorldSnapshot::get`, `voxel_reader`, `get_with_procedural`).
- u16 block ids are narrowed to u8 through the CA view (`world/ca.rs`, `Cell.material`); ids of 254 and above read back as a stand-in.

### 2. There is no simulation level of detail
- Far state freezes. Seeds beyond 4 chunks are parked in `dormant` and dropped at 8,192 (`simulation/world.rs`). Sleep stamps labelled "far-water catch-up" only feed counters (`world/activity.rs`).
- The factory is a whole-world per-machine step. Every node is scanned 6 to 9 times per 120 Hz step (`world/industry.rs` `tick_machines`, `factory.rs` `tick_with_power`, `factory/extraction.rs`, `factory/keep_awake.rs`), with status compared as strings. 93 full `factory.nodes` iterations under `world/`. Far machines sleep; nothing computes rate times elapsed time.
- Enemies are capped at 24 and player-local; there is no far population model.
- Wall time decides results: `Budget::wall` (`crates/core/src/time.rs`) bounds cellular, factory extraction, smeltery, springs, storms, volcanism and industry air, and the multiplayer host uses it too. A counted `UnitBudget` exists and is off by default.
- The fixed step runs inline on the main thread.

### 3. Most systems were designed several times and the copies were never removed
| Concept | Implementations | Live |
|---|---|---|
| Cellular matter | app `simulation/cellular`, `engine_sim` kernel, `engine_sim_gpu`, plus dead `engine_sim` matter/fine | the oldest (app) |
| Heat | `thermal.rs`, kernel heat rule, industry air grid, `HeatField` | `thermal.rs` |
| Rivers | 8 (`lib.rs` noise band, landscape grid, drainage 50, fit 53, geo rivers, corridor 136, planetary, sphere flood) | planetary |
| Climate | 9 in worldgen | planetary on Planet |
| Civilisation | `farming/jobs` (19k lines), `travel/civilization.rs`, `city_trade.rs`, `jobs/district.rs` ledger, `crates/civ`, `engine_content` job modules | first three |
| Recipes | 9 schemas, 4 of them Rust tables | all, hand-adapted in `recipe_index.rs` |
| Multiplayer authority | host actions plus images (app), client movement plus snapshots (netcode), lockstep (netcode) | the first |
| Far field | about 10 representations, 3 opt-in | 7 |
| Terrain greedy mesher | `mesh/solid.rs`, `mesh.rs` coarsened | both |
| Player holdings | slot inventory, `expedition.resources`, `factory.kits`, `adventure.rations/weapons` | all, reconciled twice per step |
| FNV-1a | 5 or more copies | all |

`crates/netcode` is 80% unwired (the app imports `quality`, `scoreboard`, `wire`, `interp`). `crates/civ` and `crates/rules` have no dependents. `crates/server` prints a path and exits.

### 4. The generator version is no longer a line
- Current is 702 (`crates/voxel/src/config.rs`). Gates 713, 715 and 716 are exact-match "702 plus one thing" and cannot be combined; each new one is added by hand to `is_integrated`, `terrain_generator`, `default_history_myr` and the `uses_*` lists (`worldgen/src/planetary/mod.rs`).
- 422 comparisons against bare literals in 39 files, although `gates.rs` says a gate has one definition. 701, 702 and 136 each have two literals.
- Gates 640 and 696 are live at 702; `docs/worldgen/GENERATOR_GATES.md` calls them dormant.
- `features::legacy_preview` strands wayside (320), earthport (301), undercrown wilds/life/props (291/302/292) and dungeon mechanisms on versions below 321. New worlds cannot reach them.
- Sky tint and soundscape read the generation-1 climate (`world/sky_air.rs`, `soundscape/probe.rs` via `biome_weights`), which stopped shaping terrain at version 2.
- 68 `thread_local!` caches and 16 static locks, each with its own key and eviction. `generation_cache.rs` wipes all maps on any config change, which thrashes at 0.5 m and 0.25 m scale.
- Per-voxel site chain: `authored_block` runs nine modules per voxel; `ColumnGate` pre-tests two.

### 5. Development scaffolding is the product's skeleton
- `fn main()` is 6,217 lines (`crates/app/src/main.rs`). Review fixtures are inlined in the redraw handler.
- 13.4k lines of `*review*` modules are linked into the shipping exe with no feature gate, and shipping modules call them (`render.rs`, `fire_style.rs`, `egui_ui/inventory.rs`, `simulation/cellular/drainage.rs`, `multiplayer.rs`).
- 409 distinct `VOXEL_`/`AXIOM_` environment variables; 187 appear in no script or doc.
- The dead-code lint is off (`justfile`, `.claude/verify/policy.json`); 96 `allow(dead_code)`, 16 file-level.
- Five or six automation loops (`scripts/workflow.py` hooks, `tools/axiom-dev/workflow*.mjs`, swarm, parity autopilot, improve loop, agent runner; `tools/axiom-dev` is 39k lines of .mjs). 491 markdown files with several competing plans.
- The working tree has about 860 modified and 930 untracked files, 22 worktrees and 149 branches. This is the mechanism behind problem 3: work is added beside existing work because nobody can see what is live.

## Fixed in this pass
- Cloud composite read a stale `Lighting` struct (missing `biome_ambience`, `mana_ambience`, `location_mood`), so `light.sky_art` was read 48 bytes early. `shader_sources.rs` now slices the struct from `camera_lighting_shared.wgsl`; `shaders/lighting_shared.wgsl` is deleted. Needs a cave capture to confirm the picture (the composite's "no cloud deck in caves" early-out is the affected read).
- `simulation/world.rs`: `edit_cells.pop_front().unwrap()` replaced; `reset_for_world` now clears the front lane.
- Deleted unreferenced tracked files: `world_shader_v3.wgsl` (211 KB), `skeleton.rs`, `crates/app/src/globe_shader.wgsl` (both empty), `mesh/ground_detail/flower.rs` and `farming/jobs/supply/policy_test.rs` (no `mod` declaration).
- Stale version numbers removed from `.claude/rules/saves.md` and `docs/CLAUDE_REFERENCE.md`.
- Added `.claude/rules/architecture.md` and a pointer in `CLAUDE.md`.

## Second pass (same day): factory tank census
- All tank machines are `Kind::GasTank` plus a mode. `industry::tick_machines` ran nine passes per 120 Hz step, each walking every node (conduits included) to find them. `Factory::tank_cells` now takes one census per step, sorted by position, shared by `dissolve`, `pressurise`, `press` (both loops), `isotope::run`, `crucible`, `analyze`, `vent_habitats`, `hold_essence` and the essence banking loop. Callers outside the step (tests, lab, dev panel) get a fresh scan.
- Behaviour change: those passes now visit tanks in position order instead of map order. Only order-dependent case seen is which press draws a neighbouring generator's energy first. Compiles; factory tests not run, no timing taken.
- Still full scans per step: `shear_presses` (failure check on every node, by design), the phase/activity loop in `tick_with_power`, `keep_awake::plan` (two scans and two sorts), `extraction::tick_world` (two scans and a sort).
- A maintained per-kind index needs `Factory.nodes` wrapped so about 60 insert/remove sites cannot bypass it. Not done while 38 factory files carry other sessions' uncommitted edits.
- Rate ledger not built: it conflicts with authored design. `keep_awake.rs` makes far machines (over 192 m) sleep on purpose, and banks pay upkeep to keep at most 64 awake (`assets/keep_awake.ron`). Free catch-up removes the reason to build banks. See decision H.

## Third pass (same day): owner delegated decisions A to H
Decisions taken (owner said "make the decisions yourself"); each is reversible until its deletion lands.
- A. Cellular: keep the `engine_sim` kernel as the migration target. Another session has uncommitted kernel work (`crates/sim/src/kernel/`, `planes.rs`, `kernel_pool.rs`). Delete only matter/fine, after that work is committed.
- B. Multiplayer: host actions plus images stay live; lockstep stays because its wiring plan is owner-approved. The loser is the client-movement and budgeted-snapshot stack in `crates/netcode` (`movement`, `edits`, `snapshot`, `carrier`, `reliable`, `connection` and friends). Delete once the nine modified netcode files are committed.
- C. Far field: horizon, planet cover and globe stay. Cube band, `far_voxels` and `horizon/reference.rs` go, after the untracked `ray_tree` work is committed or dropped.
- D. GPU culling and horizon multi-draw: no decision without a measurement. Stay opt-in; the next pass measures both on the flyover route and then promotes or deletes.
- E. Civilisation: the district ledger is the far model. Move it from process statics into `World`.
- F. Gates 640 and 696 are live in code, so the registry was corrected rather than the code (changing the code would change 700 to 702 worlds). Stranded previews 291 to 320 stay until someone checks for saves at those versions.
- G. Failed region read now falls back to generated terrain (done below).
- H. Far factories: sleep plus paid keep-awake stays. No rate ledger.

Fixed:
- `world.rs`: an unreadable region record falls back to `sample_block` / the procedural closure in `WorldSnapshot::get`, `voxel_reader` and `get_with_procedural`, instead of solid Stone.
- `world/regions.rs` `encode`: water cells are written in index order, so equal chunks give equal bytes and checksums.
- `render.rs`: three frame-path `chunk_upload_credits.lock().unwrap()` no longer panic on a poisoned mutex.
- Deleted `fluid_compute.wgsl` and `FLUID_SHADER` (validated every build, never run).
- `crates/rules` and `crates/server` (untracked orphan stubs) moved to `artifacts/removed-20261126/crates/`. Move them back to restore.
- `docs/worldgen/GENERATOR_GATES.md` rows 640 and 696 corrected; `docs/AUDIT.md` marked superseded.
- `.claude/skills/parity-step/SKILL.md` gained a "Wire it" step: a slice needs a live caller. That skill was producing the unwired module plus table plus tests pattern.
- All three passes compile (`cargo check`, 769 warnings before and after). No tests, captures or timings were run.

Looked at and left:
- Unit budgets by default: `VOXEL_SIM_TICK_BUDGET=1` exists, but flipping it changes workload unmeasured, and an earlier pass hit a sim budget spiral. Needs the interleaved bench first.
- Sky tint on the gen-1 climate: `sky_air::sky_climate` already exists for the cloud palette and is the right source for `apply_region_at`. It is a visible change, so it needs before and after captures.
- Emergency sweep restart (`world/activity.rs`): resetting the cursor is what guarantees no wake is lost. A fix needs a "repeat after this pass" flag and a test.
- Dead items listed below are not in HEAD (uncommitted work), so deleting them cannot be undone. Still waiting.

## Fourth pass (same day): snapshot, deletions, sky work queue
- Snapshot: branch `wip/whole-tree-20261126` (9b36e979) holds the whole working tree as of this pass, built through a private index. Untracked files over 2 MiB excluded (there were none). Not built as a unit.
- Deleted (all recoverable from that branch): `SeamMask`/`rim_edges` (`mesh/solid.rs`), `section_chunks_for_scale`/`section_of_chunk` (`core/coords.rs`), `build_draw_list_sections`/`SectionKey`/`desired_far_step`/`far_region_table` (`render/streaming/visibility.rs`), `ModuleCache`/`ModuleCacheKey` (`render/pipeline_cache.rs`), `CasterVertex`/`CASTER_BYTES` (`render/streaming/arena.rs`), worldgen `simd.rs` with `set_vector_path`/`value_noise2_row`, the `_Unused` alias in `worldgen/context.rs`, `voxel/bricks.rs` with its tests.
- `cargo check` passes for every lib and bin. Now orphaned by those deletions and left for the next pass: `engine_voxel::FarRegionTable` and `assets/far_regions.ron`.
- Not deleted, with reasons:
  - `engine_sim` matter/fine is not dead: `kernel.rs`, `pinned.rs`, `rules.rs` and a gated bench (`benches/bricks.rs`, `baselines.json`) use it. The first audit's claim was wrong.
  - `crates/netcode` loser stack (decision B): another session has uncommitted edits in `chunk_pace.rs` and `clock.rs`. Delete when that work lands.
  - Unwired parity modules (`factory/train.rs` and friends): parity ledger rows point at them. Deleting them makes the swarm rebuild them. The parity-step skill now requires wiring instead.
- Test targets were already broken before this pass and are unrelated to it: `engine_audio` (tests call private `mixer` functions), `engine_content` (`SpellDef: Copy`), `engine_worldgen` (`planetary/snapshot/tests.rs` arity, `examples/structure_language_audit.rs` crate name), the app (41 errors across `block_light/chunk_tests.rs`, `recipe_book` tests and others) and `examples/postprocess_capture.rs`. Nobody can run the test suite until these are fixed.
- Sky: reference set described in `docs/art/SKY_REFERENCE_20261126.md`; three mission requests (25 steps) in `docs/plans/sky-20261126/`, not submitted because the dev panel was not running.

## Next pass, in order

Deletions proved unreferenced but not done, because the file is untracked (no git recovery) or carries another session's edits:
1. `crates/rules/` (untracked; stale `FACTORY_FORMAT = 30`, live is 31), `crates/server/` (untracked stub).
2. `world/factory/{train,turtle,turret,element_ledger,micro_parts,transmute,mixer,routing_reference}.rs` with their RON tables; `world/{subworld,conversion,bees}.rs`, `assets/{bees,hives}.ron` (all untracked, self-labelled unwired).
3. `engine_sim` matter/fine (`crates/sim/src/matter*`, `matter_jobs.rs`, `fine.rs`, about 1.5k lines), `engine_voxel::bricks` (`load_chunk`, `read_chunk`).
4. `crates/net/src/{predict,simnet}.rs`; `worldgen/src/simd.rs` with `set_vector_path`; `BURIED_VAULT_GENERATOR`; `sphere/flood.rs`.
5. Renderer: `fluid_compute.wgsl` with `FLUID_SHADER`, `pipeline_cache::ModuleCache`, `visibility.rs` `build_draw_list_sections`/`SectionKey`/`desired_far_step`, `arena.rs` `CasterVertex`, `solid.rs` `SeamMask`/`rim_edges`, `core/coords.rs` `section_chunks_for_scale`.
6. `crates/civ/src/routine.rs` is not in `lib.rs` but `tools/civ-routine-shadow` compiles it by path; delete both or neither.

Decisions the owner has to make (each unlocks a large deletion):
- A. Cellular engine: finish the `engine_sim` kernel migration, or delete `cpu_region`, `ca_window`, `engine_sim_gpu` and the kernel field.
- B. Multiplayer authority: host images (live), snapshots or lockstep. Delete the two losers in `crates/netcode` (about 5.7k lines).
- C. Far field: keep or delete the cube band, `far_voxels` and `horizon/reference.rs`; draw the loading screen with the real globe pipeline.
- D. GPU culling and horizon multi-draw: turn on by default or delete; remove the `VOXEL_HIZ` stub.
- E. Civilisation: which far model wins (recommended: the district ledger moved into `World`, plus `engine_civ::crowd`).
- F. Stranded previews (291 to 320) and gates 640/696: integrate, delete, or correct the registry. Depends on whether saves exist at those versions.
- G. Failed region read: Stone (current), procedural sample, or a visible error block.
- H. Far factories: keep sleep plus paid keep-awake (current), or replace with a rate ledger settled on arrival. A middle option keeps the mechanic: asleep stays asleep, and the up-to-64 paid machines run from a ledger instead of being stepped. With the cap at 64 that saves little; it matters only if the cap is raised.

Engineering work, largest payoff first:
1. Factory: per-kind node index, status enum, drop the 120 Hz passes, per-base rate ledger settled on arrival.
2. Unit budgets by default so the step is deterministic; wall time only picks the quota.
3. One chunk store: `ChunkData.blocks` as `PackedBlocks`, gameplay reads through a chunk cursor, delete `SampleCache` and `stored_samples`.
4. Player holdings: slot inventory as the only store; delete the mirrors and the 178 reconcile call sites.
5. Generator: version-to-feature table, mechanical rename of the 422 literals, extend `ColumnGate`, key `generation_cache` by config.
6. Packed quads or delete `packed_quad.rs`; one greedy mesher via `SolidPlan::for_lod`.
7. Move review fixtures out of `main()` behind one driver and a `review` cargo feature; replace env switches with one parsed-once table; turn the dead-code lint back on.
8. Point sky tint and soundscape at the live climate.

## Not verified
- No runtime numbers. Nothing here was profiled or captured.
- Whether CA region admission already rejects ids of 254 and above.
- Whether gate 715 misses the geology cache.
- `…headless__tests__sand_falls.snap.new` is tracked with a different hash from the accepted snapshot; the test was not run.
- `render/profile_zone.rs` is gated on a `profile_zones` feature that `crates/app/Cargo.toml` does not declare.
- Not read in depth: `cellular.rs`, `thermal.rs`, `render/globe/*`, `shadow.rs`, `storage.rs`, the mana and network families, UI widgets, `crates/audio`.
