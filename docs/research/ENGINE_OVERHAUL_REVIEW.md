# Engine overhaul review (2026-11-16)

Static review of the working tree on `integration/shared-tree-20261114`: 2,007 Rust files,
474,024 lines (application crate 313,456; world generation 111,083), 69 shader files, 23,409 lines.
Nothing was built, run or measured. Every figure below is read from source; every acceptance check
is for the owner to measure. Rows and their ledger status live in
[ENGINE_OVERHAUL_MATRIX.md](ENGINE_OVERHAUL_MATRIX.md).

## How to use this file

- Each `### ENG-…` heading is one ledger row. Workers `Grep` the id and read only that section.
- `Evidence` cites the source lines that support the finding. Re-read them before editing: the
  tree moves daily.
- `Prompt` is the implementation request for a design session or a worker. The shared rules below
  apply to every prompt and are not repeated.
- Slice rows (status `open`) carry their prompt in the matrix note. Only slices with extra
  context have a section here.

### Shared rules for every prompt

1. Confirm the finding in current source first. If it no longer holds, record that and stop.
2. Default behaviour, saves, generated terrain and rendered output stay identical unless the row
   says otherwise. A new path sits behind a preference, a world rule or a development switch.
3. Simulation uses fixed steps and positional seeded hashes. Elapsed time may choose how many
   steps run and may pace rendering, meshing and input. It may not decide a simulation result.
4. No unwrap or expect outside tests and startup. No content tables in Rust. A new dependency
   needs a decision record. Host and shader layouts change in the same patch.
5. Save and wire layouts change only in rows that say so, with a version gate and a fixture from
   the previous version.
6. Report what was checked and what was not. A compile check is not a performance or gameplay result.

## Where the engine stands against the goal

The goal is an engine that beats its peers on large worlds and physics together, and that can
host a persistent shared world. Five structural gaps decide that, ahead of any feature list.

| Gap | Today | Rows |
| --- | --- | --- |
| Memory per visible surface | 56-byte float vertex, 248 bytes per quad, dense 16-bit chunks; the palette packer is unused | ENG-MESH-10, ENG-MESH-11, ENG-VOX-10 |
| Cost that falls with distance | Far chunks still generate full-resolution voxels in 32-cell cubes | ENG-VOX-11, ENG-VOX-12, ENG-REN-10, ENG-REN-11 |
| One physical simulation | The integer kernel runs on one 8³ headless region; play uses legacy rules capped at 8,192 cells per tick on the frame thread; bodies are rewritten into the grid and capped at 64 | ENG-SIM-10, ENG-SIM-16, ENG-PHY-10, ENG-PHY-11 |
| Repeatable results | Elapsed-time deadlines decide which cells and bodies step | ENG-SIM-01, ENG-SIM-03, ENG-PHY-02, ENG-PHY-13 |
| A server that scales | Host is a flag on the graphical program; 16-player wire limit; every edit goes to every peer; no claims, accounts or ledger | ENG-META-10 to ENG-META-18 |

Two items need the owner's attention before more feature work:

- **Save version ceiling.** `SAVE_VERSION` is 85 and the header asserts it is below 100
  (`crates/app/src/world/storage.rs:21,123`). The swarm policy approves save bumps by default.
  Fourteen remain. See ENG-SAVE-11.
- **Client-trusted damage and movement.** The host subtracts the damage a client reports and
  grants a movement allowance per message (`crates/app/src/multiplayer.rs:110-111,160,2706-2714`).
  See ENG-SEC-01 and ENG-SEC-02.

## Already built (do not propose again)

Rendering and meshing: bitmask face culling with greedy merge (`mesh/solid.rs:63-65,372-395`);
two-phase mesher with cancellation (`mesh/memory.rs:102`); shared mesh arena with coalescing
ranges (`render/streaming/arena.rs:14-15`); multi-draw indirect per arena page
(`streaming/indirect_draws.rs:96-169`); chunk-relative vertices with a per-draw transform; frustum
culling with front-to-back sort; cave connectivity culling (`mesh/connectivity.rs:80-108`);
uniform-chunk fast path; sparse light bricks (`crates/voxel/src/chunk/light.rs`); byte budgets
with backpressure; eight-ring far terrain to 24.5 km; frame pacer; pipeline cache on one backend;
build-time shader validation and layout asserts.

Simulation: fixed 120 Hz clock with one tick order for window and headless
(`simulation/fixed.rs:53,180`); sparse activity masks (`world/activity.rs:62-299`); mass-conserving
water commit; `engine_sim` with 8-byte integer cells, 8³ bricks, Margolus kernel, brick sleep,
integer heat, data-driven reactions, fine 0.25 m sub-bricks, GPU offload, checkpoints, replay and
digest; rigid bodies with inertia tensor, impulse contacts, bond-cut fracture and buoyancy; enemy
perception and memoised route search; colony agenda, reservations and crew service.

Network and saves: bounded session protocol; signed challenge join; per-peer rate limit; access
lists and operator commands; checksummed transfer; section-delta images with per-peer pacing;
host-side swept movement check; idempotent command sequence; background save worker with atomic
rename and retained commits; append-only region log with per-record checksum and compaction;
lobby frame and session caps; lockstep and desync monitor (tests only).

Gameplay: ordered deck evaluator with modifiers and triggers; 101 spells; 70-species bestiary;
reaction table; 17,000 lines of factory; player-designed microcontrollers; residents with daily
phases; up to 512 autonomous settlements with treaties and sieges; trades; experience curve and
timed effects; goals and advancements; per-world system switches; blueprints with undo; portals
and realms; rebindable input; procedural audio with occlusion and reverb; headless scenarios.

## Static counts

| Measure | Count | Note |
| --- | --- | --- |
| `.unwrap()` outside test-named files | 1,173 | `render.rs` 113, `world/storage.rs` 59 |
| `.expect(` outside test-named files | 458 | `preferences.rs` 24, `net/src/session.rs` 19 |
| `panic!` | 85 | 62 files |
| Environment reads | 421 to 480 | 562 switch names; `main.rs` 41 to 56 |
| Print statements | 1,217 to 1,383 | the logger is initialised and has no call sites |
| `Instant::now` and `SystemTime::now` | 658 | 189 files, including simulation scheduling |
| Explicit vector code | 0 | no `std::simd`, `core::arch` or `target_feature` |
| Shared thread pool library | 0 | pools are hand-built per subsystem |
| Files over 1,000 lines | 42 | `main.rs` 7,917; `render.rs` 6,120; `world/adventure.rs` 4,437 |
| Hand-synced type and table pairs | at least 8 | blocks, machines, foods, cues, spells, enemies, resources, tools |

Ranges show where two counts with different filters disagree.

---

# Voxel, meshing, render, jobs

### ENG-MESH-10
Evidence: `crates/app/src/mesh.rs:28-36` (14 floats per vertex), `render/streaming/arena.rs:11`, `render.rs:3017-3023`.
Prompt: Design a packed terrain quad of 8 bytes: local x, y, z at 6 bits each, width and height at 5 bits each, face at 3 bits, corner occlusion at 8 bits, material index at 16 bits, skylight at 6 bits. The vertex stage expands four corners from the instance index and reads colour, roughness and specular from a material table. Keep `Vertex3` for models and fittings. Deliver in order: (1) a material table bound to the terrain pipeline with identical output; (2) the packed stream behind a development switch for full-detail chunks; (3) shadow and coarse-detail pipelines; (4) removal of the old terrain stream after same-pose captures match. Record bytes per resident chunk before and after.

### ENG-MESH-11
Evidence: `mesh/solid.rs:319-336,378,390` (a face merges only when all four occlusion values are 1.0 and skylight samples are bit-equal).
Prompt: Move occlusion and skylight out of merge keys. Evaluate two designs on forest and cave poses and choose one in a decision record: per-quad packed corner occlusion computed in the fragment stage from a per-chunk occupancy texture, or a per-chunk light volume sampled in the fragment stage. The merge key becomes material only. The shading must stay smooth and continuous (the owner rejects stepped shading). Deliver behind a switch with same-pose captures.

### ENG-MESH-12
Evidence: `mesh/solid.rs:243-336`, `mesh.rs:241-266,690-750` (several world lookups, 12 occlusion reads and 16 exponentials per visible face).
Prompt: Build one bit plane per material per slice and merge with bit operations (trailing zeros for run start, mask AND for row expansion). Precompute a column transmittance table and an occupancy bitmask once per chunk. Output must be vertex-for-vertex identical to the current mesher on the fixture seeds; add a comparison in the existing mesher bench rather than a new test unless the owner asks.

### ENG-MESH-13
Evidence: `mesh/solid.rs:396-408`, `mesh.rs:643-667`.
Prompt: After ENG-MESH-10, quads are integer-snapped, so same-detail neighbours cannot crack. Emit rims only where a neighbour has a different detail level. Verify with seam captures at negative and large chunk coordinates.

### ENG-VOX-10
Evidence: `crates/voxel/src/chunk.rs:14`, `mesh.rs:103`, `crates/voxel/src/packed.rs:11` (referenced only from `lib.rs:11`). A resident source holds a 34³ 16-bit array, about 78.6 KiB.
Prompt: Make `PackedBlocks` the storage for edited chunks and resident mesh sources: uniform, 1/2/4/8-bit palette, or dense. Unpack into a per-thread padded scratch only while meshing or stepping. `get` stays O(1); `set` promotes the palette width when needed. The region record format does not change in the first slice. Report mean bytes per resident source on the review seed.

### ENG-VOX-11
Evidence: `render/streaming.rs:1615-1621`, `mesh.rs:1003-1040`, `streaming/terrain.rs:93`, `streaming/visibility.rs:23-45`.
Prompt: Add detail regions whose world extent doubles per level. A level-n region is generated directly at stride 2^n from the column sampler, without building the full-resolution source, and is meshed as one mesh. Edited chunks inside a coarse region are folded in from resident data. Start with level 1 only, behind a switch, and keep the existing dither crossfade at the boundary. Cover negative and large coordinates and the boundary between adjacent levels in captures.

### ENG-VOX-12
Evidence: `crates/core/src/coords.rs:4` (`CHUNK_SIZE` 32), `mesh/solid.rs:366-368`.
Prompt: Keep the storage chunk at 32 cells. Make the mesh section a multiple of chunks chosen from `voxel_meters` (for example 2 chunks per axis at 0.5 m, 4 at 0.25 m) so draw count per metre of view is constant across scales. Build on ENG-VOX-11.

### ENG-REN-10
Evidence: `streaming/visibility.rs:550-632`, `streaming/indirect_draws.rs:105-141`, `render.rs:5387`.
Prompt: Keep chunk bounds and draw arguments in a persistent GPU buffer updated on publish and retire. A compute pass tests each against the frustum and last frame's depth pyramid and writes compacted indirect arguments; the draw uses the count variant. Reuse the pass per shadow cascade with that cascade's frustum. Keep the CPU path as the fallback when the feature is missing. Confirm the features on the integrated profile first.

### ENG-REN-11
Evidence: `render/horizon.rs:59-75,99-106`.
Prompt: Replace whole-mesh republish with fixed ring grids whose heights and materials live in textures. On recentre, update only the strip that enters each ring. Preserve the authored far look, the veil and the refinement hysteresis; compare at the recorded vista poses.

### ENG-REN-12
Evidence: `main.rs:7722-7725`, `render.rs:388-398`.
Prompt: Add a rebuild path triggered by the lost flag: drop the device-bound state, create the device again, reset chunk cache epochs so resident meshes re-upload, and resume. Use the existing loss reproduction hook. The world and simulation must not reset.

### ENG-REN-13
Evidence: `shaders/world_shader.wgsl` (6,083 lines), `render/pipeline_cache.rs:3`.
Prompt: Measure first which material families are rare per frame. Move those into their own pipelines and draw buckets so the common path is shorter. Add a validated module cache keyed by the existing source fingerprint for backends without a driver cache. No visual change.

### ENG-REN-14
Evidence: `render.rs:3017-3023` against `shaders/world_shader.wgsl:20-39`; `render/shadow.rs:55`.
Prompt: Generate the shader-side struct and attribute declarations from the host types in the build script, or reflect the validated module and assert size and offset for every uniform and vertex layout. A field reorder must fail the build.

### ENG-REN-15
Evidence: `shaders/shadow_shader.wgsl:23-26`, `render/shadow.rs:22-24`.
Prompt: Only if ENG-MESH-10 is more than one milestone away: add a 16-byte position-and-flags caster stream beside the main stream and bind it for the cascades. Count the extra memory against the GPU budget.

### ENG-JOB-10
Evidence: `main.rs:2256-2258` (mesh workers are cores/3, clamped 1 to 8), `streaming/terrain.rs:70-77`, separate far-terrain and globe threads.
Prompt: One job system with per-worker queues, a shared injector and job classes (edit-urgent, near mesh, generation, far terrain, save, network). Classes have priorities and reserved shares; any idle worker takes any class. Simulation results must not depend on which worker ran a job: commit in a fixed order at the step boundary. Write the decision record before adding a dependency; a hand-built pool is acceptable.

### ENG-JOB-11
Evidence: no `std::simd`, `core::arch` or `target_feature` in `crates/`.
Prompt: Pick three loops by profile, not by guess (candidates: mask build in `mesh/solid.rs`, the cell rule in `crates/sim/src/kernel.rs`, column noise in `crates/worldgen/src/lib.rs`). Add runtime-selected vector paths with a scalar fallback. Results must be bit-identical to scalar on every path; worldgen output is covered by generator gates and must not move.

### ENG-JOB-12
Evidence: process statics in `crates/worldgen/src/civilization.rs:119`, `valley.rs:90`, `geo/planet.rs:359`, `amberroot.rs:39`, `civilization/city.rs:91`, and many `thread_local!` caches keyed by config.
Prompt: Introduce a generation context owned by a world that holds these caches. Thread it through the sampling entry points behind the current free functions, which forward to a default context. Respect the plan-cache re-entrancy rule. Output must be byte-identical.

### ENG-VOX-01
Evidence: `crates/app/src/world.rs:1847-1857`.
Prompt: Shard the edited-chunk map by region key into `Arc` shards, or use a persistent map. A revision clones only the touched shard. Snapshot readers must see a consistent revision.

---

# Cellular, physics, entities

### ENG-SIM-01
Evidence: `simulation/world.rs:22,463-465,525,573,581`; `crates/core/src/time.rs:58`; `docs/ARCHITECTURE.md` states no hash equivalence.
Prompt: Replace elapsed-time checks inside a tick with a work-unit budget counted in cells stepped and source reads. Units per tick come from the hardware profile and are fixed for a session. Elapsed time still chooses how many fixed steps run per frame. Land behind a world rule so the old budget remains selectable, and state how the unit budget was chosen.

### ENG-SIM-10
Evidence: `simulation/cpu_region.rs:13-14`, `simulation/world.rs:382-393`.
Prompt: Grow the isolated region into a brick store that covers the resident ring, with per-chunk import and export and one writer. Migrate by material class in this order: powders, liquids, gases, heat. Each class moves when its windowed scenario matches the headless digest; the legacy rule for that class is then unreachable. Saves: no rounding between the two models without a version gate and a fixture. This is the master plan's M1 slice; follow decision 0022.

### ENG-SIM-11
Evidence: `crates/sim/src/kernel.rs:43-49,338-345`.
Prompt: Group odd-phase blocks by shifted 8³ windows. Reserve destination bricks before the phase so no allocation happens inside it, then run windows in parallel and merge in slot order. Digest must be unchanged at 1 and 8 workers.

### ENG-SIM-12
Evidence: `crates/sim/src/rules.rs:48`, `cell.rs:30-31` (pressure and charge are only zeroed).
Prompt: Add a hydrostatic pass on the heat cadence: integrate column pressure, then a fixed number of relaxation sweeps. Liquids move toward lower pressure, including upward; gases expand. Integer arithmetic only. Mirror the rule in the GPU kernel in the same patch. Scenarios: a U-tube and a sealed steam vessel.

### ENG-SIM-13
Evidence: `crates/sim/src/rules.rs:61-118`, `simulation/cellular.rs:410`.
Prompt: A free-particle layer holds cells that left the grid with integer velocity. They integrate ballistically at the fixed step and deposit on contact. Total volume per material is conserved exactly. Spells and explosions emit through it; the visual particle lists become views of it.

### ENG-SIM-14
Evidence: `simulation/cellular.rs:282`, `simulation/thermal.rs:19-20,87-130`.
Prompt: Do not extend the legacy path. Add density, phase and tag fields to the material table and let the kernel's density swap (`crates/sim/src/rules.rs:73`) order liquids, powders and gases. No code per material.

### ENG-SIM-15
Evidence: `simulation/sandbox.rs:6,35-39,106`, `simulation/thermal.rs:217,250-253`.
Prompt: Move heat to the cell's integer temperature field, which the kernel already conducts (`rules.rs:143`). Delete the capped float lattice when thermal has migrated under ENG-SIM-10.

### ENG-SIM-16
Evidence: `main.rs:5397-5414`, `simulation/fixed.rs:180-234`.
Prompt: Run fixed steps on a simulation thread that publishes an immutable snapshot per step (the pattern at `simulation/cpu_region.rs:77`). Rendering interpolates between the last two. Input is sampled on the frame thread and delivered as tick-stamped commands. Start with the headless path, then the window.

### ENG-SIM-17
Evidence: `simulation/world.rs:47-49,178-186`; `world/farming.rs:192` is the only catch-up.
Prompt: Outside the resident ring keep a coarse column water level per chunk and closed-form catch-up for machines, fire and growth on re-entry, each a pure function of elapsed ticks and stored state.

### ENG-SIM-18
Evidence: `crates/sim/src/kernel.rs:279-281`, `store.rs:45,67`.
Prompt: Store a uniform brick as one cell, evict asleep bricks to chunk storage, and grow the pool by tier from the hardware profile.

### ENG-SIM-19
Evidence: `docs/ARCHITECTURE.md` (GPU path stalls before gameplay), `simulation/world.rs:98-104`.
Prompt: Gameplay reads the existing two-tick mirror; edits become tick-stamped commands applied by the kernel. No wait for readback inside a gameplay step.

### ENG-SIM-20
Evidence: `world/activity.rs:10,26,104-118,154,264-265`.
Prompt: Three mask levels (region, chunk, brick) with sparse storage and a counted promotion budget. No fixed chunk or region ceiling.

### ENG-SIM-06
Evidence: `world/factory.rs:273,2035,2090,2207`, `world/activity.rs:125`, `simulation/world.rs:180`. Order sensitivity of each loop was not confirmed.
Prompt: For each cited loop decide whether its effects depend on visit order. Where they do, iterate sorted keys. Where they do not, leave the loop and add a one-line comment saying why.

### ENG-PHY-10
Evidence: `simulation/rigid.rs:403-408,554`, `simulation/sandbox.rs:7-8,13-32`.
Prompt: A body owns a voxel volume and a transform and is drawn as an instance; it is written into the world only when it sleeps. Collide by sampling body corners against world occupancy. Remove the 64-body and 128-voxel caps in favour of a counted budget. Bodies in saves need a version gate.

### ENG-PHY-11
Evidence: `simulation/rigid.rs:104-108,195,209,214`.
Prompt: Maintain connected-component labels per chunk and a brick-level support graph. An edit starts a counted search to ground anchors; an unsupported component becomes a body or debris. Which materials can fall is table data. Off by default in existing worlds; a world rule turns it on.

### ENG-PHY-12
Evidence: `simulation/rigid.rs:255-260,387-389,447-450`, `rigid/contact.rs:165`.
Prompt: Group touching bodies into islands, keep contact manifolds across ticks with warm starting, use a fixed iteration count, and add hinge, slider and weld joints. Islands sleep together.

### ENG-PHY-13
Evidence: `simulation/rigid.rs:256,365,385-386`, `simulation/sandbox.rs:16-20`.
Prompt: Replace library transcendental calls in body integration with fixed-point or one vendored implementation, per decision 0022.

### ENG-PHY-14
Evidence: `simulation/rigid/fracture.rs:33-38`, `rigid.rs:92-94`.
Prompt: Seed a partition of the bond graph from impact position and energy by positional hash. Fragments beyond the body budget go to a pooled debris tier and are never dropped.

### ENG-ENT-10
Evidence: `world/adventure.rs:116,298-382,3975` (`MAX_ENEMIES` 24, plus 64).
Prompt: Split actors into packed hot fields (position, velocity, kind, health, flags) and cold side tables keyed by id. This stays inside decision 0010 (no general entity framework). Save layout keeps its ids.

### ENG-ENT-11
Evidence: `world/adventure/navigation.rs:19,133,169-175,198,223`.
Prompt: Build a walkable-surface graph per chunk, updated from the dirty set, with portals between chunks. Long routes search the chunk graph; crowds share one flow field per target. Searches are counted, not timed.

### ENG-ENT-12
Evidence: `crates/app/Cargo.toml` has no `engine_civ` dependency; `world/farming/jobs.rs:30-31,481,681-683`.
Prompt: Decide one scheduler. Either the agenda kernel in `crates/civ` drives resident routines, or the crate is removed. Then add a region graph with reachability ids so an unreachable job is rejected in constant time, and cache region paths.

### ENG-ENT-13
Evidence: `world/adventure.rs:298-381`; kind checks on about 179 lines in the adventure module.
Prompt: Move kind-specific state into one variant per kind behind a behaviour registered per kind. Adding a boss should touch one new module and one registry line.

---

# Network, saves, security, server

### ENG-SAVE-11
Evidence: `world/storage.rs:20-21,123-125` (two decimal digits, assert below 100, now 85); `.claude/rules/saves.md` still names version 29.
Prompt: Reserve one final magic. After it write a 32-bit version and a section table of tag, length and checksum so a reader can skip sections it does not know. Keep every existing gate and add a fixture from version 85. Until this lands, tell the swarm to stop bumping: prefer a mode or field on an existing kind. Update the rule file in the same change.

### ENG-SAVE-10
Evidence: `world/storage.rs:147,497-535,537-545`.
Prompt: Keep a small root manifest of region generations and move chunk records into per-region index tables loaded on demand. A commit writes only tables for dirty regions.

### ENG-SAVE-12
Evidence: `world/storage.rs:162-166`, `crates/net/src/transfer.rs:7-15`.
Prompt: Decide in a decision record: a fast checksum for local records, a cryptographic hash for anything exchanged between parties.

### ENG-SEC-01
Evidence: `multiplayer.rs:110-111,160,1918,2014-2017`.
Prompt: The host derives fall and hazard damage from the positions it admitted and the cells it owns. Remove the field at the next protocol version; until then the host ignores it.

### ENG-SEC-02
Evidence: `multiplayer.rs:2013,2706-2714,2027`; `crates/net/src/session.rs:13`.
Prompt: Give each actor a distance budget refilled by host time. Vertical gain must be consistent with jump, climb, swim or flight state. Clamp the accepted velocity. A legitimate client on a 200 ms link must not be corrected.

### ENG-SEC-03
Evidence: `multiplayer.rs:1528-1537,1986,2371,2390`.
Prompt: Wrap all per-recipient work in a scope that disconnects only that peer on error. Session failure is for transport loss only.

### ENG-SEC-10
Evidence: `crates/lobby/src/server.rs:10,294-296`, `crates/net/src/identity.rs:85-94`, `multiplayer/link.rs:233-236`.
Prompt: Run an authenticated key exchange from the identity key end to end over the relay and seal every frame. Put the lobby behind transport security. This needs a dependency decision; do not hand-write the cipher.

### ENG-SEC-11
Evidence: property testing appears only in `crates/sim` and `crates/voxel`.
Prompt: With the owner's authorisation for new tests: round-trip and mutation targets for `Packet::decode`, lobby `read_message`, the netcode reader, region decode, save load and the text-encoded controls and snapshots. Assert no panic and bounded allocation.

### ENG-SEC-12
Evidence: `crates/lobby/src/server.rs:229-233,289-292`.
Prompt: Hosts sign listings; the lobby probes an endpoint before listing it; a relay-only mode hides the host address.

### ENG-META-10
Evidence: `main.rs:2040`, `multiplayer.rs:581-583`, `crates/app/Cargo.toml:36-40`.
Prompt: Extract the world, simulation, authority and storage into a server library with no window, graphics or interface dependency, and add a server program. The client depends on the library. Move in this order: storage and regions, world and activity, simulation, authority. Each move keeps the client building. Pair with ENG-ARCH-15.

### ENG-META-11
Evidence: `crates/net/src/protocol.rs:5,157-177`, `crates/net/src/lobby/wire.rs:17`, `multiplayer.rs:2300-2303`.
Prompt: Replace the whole-roster frame with per-recipient entity sets and variable-length ids. Make the actor context a borrowed view so the host does not swap each player's state into the world every step. Protocol version change.

### ENG-META-12
Evidence: `multiplayer.rs:2348-2355`, `multiplayer/replication.rs:82-88`, `multiplayer/gameplay.rs:149-153`.
Prompt: Bucket changes by chunk and send only to peers subscribed to that chunk. Replicate factory, industry and water per chunk or assembly with their own digests.

### ENG-META-13
Evidence: `multiplayer/actions.rs:73-123`, `crates/net/src/admin.rs`.
Prompt: A claim table maps regions to an owner key and a role list, checked at the single edit admission point. An append-only journal records key, tick, cell, old and new value, with a rollback command by key and time. Player-visible text follows the interface rules.

### ENG-META-14
Evidence: `multiplayer/realm.rs:4,136-150`, `multiplayer.rs:1457`.
Prompt: Define a zone ownership grid, a signed player-state transfer ticket and a redirect message; the lobby becomes the zone directory. Depends on ENG-META-10, ENG-META-15 and ENG-META-18.

### ENG-META-15
Evidence: `crates/net/src/session.rs:158`, `multiplayer/link.rs:343-345`, `multiplayer/gameplay.rs:299-313`.
Prompt: An account service certifies identity keys with rotation and recovery; on the platform relay path use the platform's identity attestation. A ban applies to the account.

### ENG-META-16
Evidence: `multiplayer.rs:881-928`.
Prompt: A content manifest lists a hash per asset. A client fetches missing assets over the bulk lane, verifies and caches them by hash. Pair with ENG-MOD-11.

### ENG-META-17
Evidence: `multiplayer/actions.rs:91-96`, `multiplayer/gameplay.rs:245-253`.
Prompt: An append-only, hash-chained log of item transfers (actor, sequence, deltas) committed in the same checkpoint as the world, with a conservation check on load.

### ENG-META-18
Evidence: `multiplayer/profiles.rs:15-17,132-151`.
Prompt: One record per account key with per-record atomic writes, separate from the world save.

### ENG-NET-10
Evidence: `multiplayer.rs:1031-1042,2005,2802-2812`, `multiplayer/gameplay.rs:88-96`.
Prompt: Hand-written bounded binary codecs on the existing wire module, with quantised poses. Controls first, then poses, commands and snapshots. Protocol version change.

### ENG-NET-11
Evidence: `crates/net/src/protocol.rs:4,226`, `multiplayer.rs:890-928`.
Prompt: The greeting carries a version range and capability bits. Content identity is a hash of content tables and rule versions, not of the program.

### ENG-NET-12
Evidence: `multiplayer.rs:77,2751-2754,2771-2774`, `crates/net/src/transfer.rs:3`.
Prompt: Drop the global edited-chunk index from the join. The client subscribes by position and the host answers per-chunk version queries.

### ENG-NET-13
Evidence: `multiplayer.rs:2366-2369,2390`, `multiplayer/realm.rs:69`; `crates/netcode/src/chunk_stream.rs` and `chunk_pace.rs` are not wired.
Prompt: Wire the existing chunk stream and pacing modules as a separate channel with several chunks in flight.

### ENG-NET-14
Evidence: only `multiplayer/replication/water.rs:188` has a digest.
Prompt: Rolling digests per chunk and per section in the image header; a mismatch requests a targeted resend and raises a counter.

### ENG-NET-15
Evidence: `multiplayer.rs:2305-2307`; `crates/netcode/src/clock.rs` is not wired.
Prompt: Wire the clock for a tick estimate, stamp actions with the client-view tick, and rewind target poses within a capped window for hit tests.

### ENG-NET-16
Evidence: `multiplayer.rs:107,2728,2871`, `player.rs:197-199`.
Prompt: Send a chunk coordinate and a local fixed-point offset. Keep the precise position authoritative. Note that player units are voxels.

### ENG-NET-17
Evidence: no session recording found by keyword.
Prompt: An optional log of tick, peer and bytes plus the starting commit id, and a headless replayer that reproduces the final world revision.

---

# Gameplay, content, interface, audio, tooling

### ENG-MOD-10
Evidence: `crates/chip/src/firmware.rs:10-21` (three fixed tasks); master plan rows V01 to V05 are design-only.
Prompt: Build the planned deterministic bytecode machine as its own crate: typed instructions, instruction and memory caps, repeatable yield and fault, snapshot reads and bounded action requests. Chip firmware is the first front end; the three fixed tasks become shipped programs. Follow spike S6 in the master plan.

### ENG-MOD-11
Evidence: `world/inventory/datapack.rs:3-5,28-46`; about 88 files embed their table directly.
Prompt: A content source in `engine_content` resolves built-in, then global pack, then world pack per table, validates the result and records a hash in the world folder. Route loaders through it one table family at a time.

### ENG-MOD-12
Evidence: `crates/content/src/lib.rs:226-229`.
Prompt: In development builds only, load tables from disk into a swappable holder, re-validate on change and keep the last good table on error.

### ENG-MOD-13
Evidence: `world/inventory.rs:384-399,457-470`, `assets/progression.ron:6-50`.
Prompt: Add an items table with a stable string key, the existing save number, name, stack class and values. Resolve keys at load. Save numbers never change. Player-visible names follow the interface rules.

### ENG-MOD-14
Prompt: After ENG-MOD-10: a display block whose cell grid is a program output device, replicated as block data. New block needs the save rule.

### ENG-MAG-10
Evidence: `world/adventure/wands.rs:28-44,593-613` (behaviour branches on spell numbers).
Prompt: Add an operation list per spell row (set element, bounce count, attach trigger, chain and so on) read by the deck evaluator. Spell ids stay for saves. Migrate modifiers first, one family per slice, with headless casts equal before and after.

### ENG-MAG-11
Prompt: A per-world generator derives hidden reaction pairs and hint items from the seed by positional hash. Balance and unlocks need owner review.

### ENG-RPG-10
Evidence: `world/progression.rs:21-30`, `progression/xp.rs:4-10`; no attribute, class or check code found.
Prompt: Attribute and class tables in data; one check function that takes a seed, a position and a tick so results repeat. Route melee, spell cost, crafting speed and resident talk through attribute modifiers, each defaulting to neutral. Names and values need owner approval.

### ENG-RPG-11
Evidence: master plan rows N08 and P11 are design-only; settlement relations are pact or war only.
Prompt: A per-world faction table and a player standing ledger fed by trades, kills and treaties. Standing gates trade pages and guard hostility.

### ENG-RPG-12
Evidence: `world/travel/residents.rs:7-14`, `assets/fernwake_residents.ron:3-16`.
Prompt: A dialogue graph in data: nodes with conditions (reuse the goals condition type), choices and effects. All text is owner-approved.

### ENG-RPG-13
Evidence: `world/adventure/quest.rs:10-18`, `assets/goals.ron:1-11`.
Prompt: Generalise the goals condition schema into a quest table with prerequisites, parallel objectives, rewards and a giver. Migrate the seven existing quests with their save bits intact.

### ENG-COL-10
Evidence: `world/farming/jobs/crew.rs:4`, `jobs.rs:31` (64 bodies).
Prompt: A district tier keeps integer ledgers for population, stock and labour. Residents become bodies only near a viewer and match the ledger when they do.

### ENG-COL-12
Prompt: A seeded director evaluated once per in-game day draws incidents from a table with cooldowns and wealth and threat curves. Names and text need owner approval.

### ENG-COL-13
Prompt: Confirm no painted zone tool exists. Then add a zone layer (stockpile with filters, growing, home, forbidden) in a side file, read by job admission.

### ENG-UX-10 to ENG-UX-15, ENG-AUD-10, ENG-AUD-11
Evidence: `multiplayer/profiles.rs:1-20`; `soundscape/voice.rs:3-4`; `gamepad.rs:1-45`; `preferences.rs:132,155`; `crates/audio/src/output.rs:33-45`; `crates/audio/src/perform.rs:7`.
Prompt: Each is described fully by its matrix row. Voice, the second audio backend and sample decoding need a dependency decision first.

### ENG-ARCH-10
Evidence: `main.rs:1973,2478,7917`; flag scans at `main.rs:1975-2046`.
Prompt: Extract argument parsing into a typed mode with generated help and an error on unknown flags. Move the loop into an application structure with one function per frame phase (input, simulate, stream, render, interface). No behaviour change; the smoke scenario must match.

### ENG-ARCH-11
Evidence: `main.rs:2-4,56-66,76-84`.
Prompt: A build feature, on for development profiles and off for shipping, gates the review and probe modules and their flags.

### ENG-ARCH-12
Evidence: about 480 environment reads; a static marked temporary.
Prompt: One structure read once at startup holds every development switch, compiled out without the review feature. Delete the temporary switch.

### ENG-ARCH-14
Evidence: `Cargo.toml:54-63` allows five lints and denies none of these.
Prompt: Warn on unwrap and expect outside tests and record a per-crate count that the existing verify step refuses to let rise.

### ENG-ARCH-15
Evidence: `crates/app/Cargo.toml:1-2` (the manifest notes the planned split).
Prompt: Split along seams that have no render dependency first: factory, colony jobs, adventure rules, then the interface. Measure incremental check time before and after each move.

### ENG-ARCH-16, ENG-ARCH-17, ENG-ARCH-18
Prompt: Owner decisions. Profiler zones need a dependency decision. The verify record is a local hook. Worker isolation means a container or a separate tree with no network; the deny list in `tools/axiom-dev/swarm.mjs` now also covers the toolchain file and vendored build scripts.

## Not reviewed

`crates/space`, `crates/tools` internals, the development panel's behaviour, the inner loops of world
generation, the GPU cellular shaders beyond a field search, and whether rendering interpolates
entity state between steps.
