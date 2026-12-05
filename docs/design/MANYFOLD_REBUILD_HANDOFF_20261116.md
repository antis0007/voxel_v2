# Manyfold rebuild engineering handoff

Date: 2026-11-16. Status: first expedition implemented in source at generator 403; compilation and native journey review are in progress. The design below is the acceptance contract, not a claim of observed playability. Product direction: [Manyfold redesign](MANYFOLD_REDESIGN_20261116.md).

## Implemented first expedition

`crates/worldgen/src/manyfold/belfry.rs` owns the bounded layout in one canonical world. Stillcourt is at Y=40 m, the undersquare at Y=28 m, and the roof orchard stands on X=64 m with local up +X. Its local coordinates `(across,height,along)` map to world `(64+height,64-across,along)`. The three rigid reciprocal folds have stable IDs; their masonry must remain intact. A separate lower shelf and staircase catch orchard falls. A last-resort void recovery moves the existing player to an unobstructed arrival without clearing player edits.

New standalone Manyfold worlds and newly created Hall destinations select gate403. Visited Manyfold destinations retain their stored generator. Hall charts store an optional independent Manyfold generator, defaulting to the historical shared version for old charts. Terrain, field, spawn, streaming bands, weight bounds and shell exclusion route through the exact new gate. Existing shell samplers remain unchanged.

The normal garden approach goes north around the two route walls; the shorter service approach has a mineable limestone plug. One saved guardian occupies the undersquare, with a screened outer route around it. The existing shared brass weight sits in the belfry. Carry/drop uses the existing interaction and fixed-step authority; a loose weight also follows the fixed folds. Delivery removes the physical copper freight shutter through the existing edit transaction, and the existing saved `opened` state records completion. Mining the shutter remains a valid construction alternative. The drowned-city view is a bounded basin and tower scene, not a second implemented expedition.

Native review points, all in metres:

| Place/action | Position and direction |
| --- | --- |
| Arrival and Hall return shaft | `(-20,40,-12)` |
| Shared blue repair | `(-8.5,41.5,5.5)`, west lip of the open well |
| Bell landing fold | Walk +Z from `(32,40,12)` through Z=14 |
| Undersquare receiving floor | `(0,28,-10)` |
| Quarter-turn fold | Walk +Z from `(12,28,10)` through Z=12 |
| Orchard receiving floor | `(64,76,-12)`, up +X |
| Loose counterweight cradle | `(65,50,23)` before settling |
| Counterweight socket | `(65.2,50,12)` |
| Freight return | Walk -Z from orchard feet `(64,47,6)` through Z=5 |
| Freight arrival in Stillcourt | `(-6,40,-14)`, up +Y |

The native dev tool request `{"op":"manyfold"}` reports the actual weight, socket, remaining shutter cells and active folds. Adding `"use_weight":true` presses the normal pickup/throw interaction once; it does not deliver the weight synthetically. World picking follows up to four fixed fold crossings while retaining physical reach and canonical voxel coordinates. Compilation, actual walking/carrying, saved-world reload and multiplayer evidence must still be reported separately. No tests or hosted CI were added or run for this implementation.

## Outcome and compatibility

Build the Belfry Beneath the Square as one complete expedition: dependable arrival and return, alternate approaches, a fixed spatial fold, a supported quarter turn, a counterweight objective and a lasting freight shortcut. One full solo journey is the minimum product evidence; shared traversal and persistence are separate required evidence before describing multiplayer as supported.

The owner has authorized reconsidering the dimension. That does not require replacing terrain in existing saves. Keep their generator and edits intact. Allocate a new registered generation mode only during implementation, after inspecting the then-current registry. Do not reuse historical proposed gate 130 or assume today's highest version is still free.

The existing Rust engine, content, save system, multiplayer authority and pixel presentation remain the integration context. Use existing portal and gravity components where their actual behavior satisfies the new scene. A region model is an architectural proposal, not permission to replace the engine or networking stack wholesale.

## Current source evidence

These findings describe source inspected on this date. They are not measurements of the user's running executable or identification of the generator in their save.

| Source | Observation | Consequence |
| --- | --- | --- |
| `crates/worldgen/src/manyfold.rs`, `spawn`, `column`, `block` | Versions at or above shell version 104 dispatch to the shell before the older strand path. | The dormant strand implementation is not evidence that newer worlds use a branching tube network. |
| `crates/worldgen/src/manyfold/shell.rs`, `shape` | The GRAND path uses a fixed axis with sinusoidal radius terms, fixed sectors and rows. | Current later generation has a strong repeating shell scaffold. Changing wall materials does not give it a district graph. |
| `crates/worldgen/src/manyfold/bend.rs`, `bays`, `barrier` | Local subdivisions depend on circumference; hashed openings and region kinds produce passages. | This code does not itself reserve an expedition's objective, recovery route and useful shortcut. A topological edge still needs voxel clearance. |
| `crates/worldgen/src/manyfold/curve.rs`, `project`, `crossing` | Projection pins an entire radial band to the shell; crossing begins with a constant-radius cylinder root before iterating the varying radius. | The projection is not invertible throughout that band. The root prerequisite can miss valid curved-shell intersections. |
| `crates/app/src/world/trace.rs`, `shell_hit`, `resident_clear` | Shell crossings participate in physical ray queries and resident visibility checks. | The crossing defect is relevant to interactions, not just a dormant mathematical helper. Its visible impact still needs reproduction. |
| `crates/app/src/player/radial.rs`, `blocked_path`, `shell_blocks` | Capsule motion has special analytic handling for cells in the crust band. | A replacement region must not inherit shell collision exemptions merely because its world type is Manyfold. |
| `crates/app/src/manyfold/weave.rs`, `enabled` | The edited-anchor fold system is enabled below `INFINITE_MAZE` (103). | Useful historical fold behavior exists, but it is not automatically enabled for the current shell branch. |
| `crates/app/src/manyfold/maze_portal.rs`, `step` | A separate crossing path transforms player position, velocity and gravity frame; failed landing restores position and stops velocity. | Reuse the relevant logic after auditing authority and readiness. A crossing helper is not a persistent district graph. |
| `crates/app/src/world/portals.rs`, `Portal` | Equal-sized frames, rigid point/vector transforms, swept aperture intersection and traversal limits already exist. `Realm` currently lists Planet and Nether. | Reuse transform mathematics; explicitly resolve Manyfold place identity instead of assuming generic realm serialization already supports it. |

The large shared checkout contains concurrent modifications, including portal and shell files. Implementation must inspect current diffs and preserve that work. Old gap-analysis line numbers and old statements that gravity frames do not exist are historical, not current capability evidence.

## Separate the spatial systems

### Folded connections

A place uses an ordinary local coordinate chart. A fixed aperture joins two charts using a rigid transform:

```text
x_destination = R * x_source + t
v_destination = R * v_source
orientation_destination = R * orientation_source
```

Here `R` is an orthonormal proper rotation and `t` is translation. Frames define the front-to-back convention; reuse the existing portal half-turn convention rather than applying another half-turn at the call site. The reverse edge must apply the inverse transform. Carry the remaining swept movement through the destination once admission succeeds.

No body scale changes in the first release. A small doorway into a large room needs no shrinking. A true optical mirror reverses handedness and cannot be represented by a rotation quaternion alone; keep mirrors separate from traversable portals. A visually mirrored district can instead be a separately authored place reached by a supported rigid fold, with its identity made explicit.

Several views of one place refer to the same authoritative objects. They do not create alternate inventories, duplicate rewards or independent copies of player edits. A deliberately similar room has a different identity. Both cases must be distinguishable through observation and interaction.

### Gravity

The field is a function of place, position, shared mechanism state and simulation time. Actor history or camera direction does not choose ambient down. A region's constant-down frame is the simplest initial model. A rotated aperture can connect compatible supported frames without requiring an arbitrary swirling field throughout the world.

Crossing an ordinary gravity boundary changes acceleration, not existing velocity instantaneously. A portal rotates velocity because it changes coordinate frames. Keep those operations separate. Use the actual body pose for collision and a bounded presentation response for camera comfort.

For a quarter-turn fold, reserve a landing with the destination support and clearance. For a later continuous turning passage, define a field and a support route together; do not assume an interpolated camera roll constructs either one. Use the gravity brief's bounded potentials or an explicitly powered apparatus when energy input is intended.

The present shell field is radial with magnitude coefficient `lambda(z) = 28 / R(z)`. With `g = (lambda(z)*x, lambda(z)*y, 0)`, the curl generally contains `(-lambda'(z)*y, lambda'(z)*x, 0)`. It is therefore not generally a conservative static field. This is an analytical consequence of the inspected formula, not proof that nonconservative game gravity is inherently unusable. Decide whether the intended machine supplies work or whether a conservative field is required before introducing circulation puzzles, freight loops or power extraction.

Likewise, radial gravity need not equal the normal of a swelling floor. That can intentionally produce slopes. It becomes a defect when the controller assumes a different support direction, cannot stop on required routes, or camera and collision disagree. Define the intended behavior before changing the formula.

### Curved geometry and curved metrics

A physically curved floor in Euclidean space is distinct from non-Euclidean distance. Folded charts can supply the proposed first expedition. Genuine hyperbolic regions remain a separate later experiment requiring a common distance model for movement, collision, rays, AI and map measurements.

Avoid a visual-only deformation for playable surfaces. If vertices move while voxel interaction stays elsewhere, hits and building become unreliable. If deformation is used, provide a supported inverse or direct shared geometric queries; the current band-collapse projection is not a general invertible chart.

The legacy shell intersection issue has a concrete witness: for a segment with constant radial distance and changing `z`, the starting straight-cylinder quadratic has zero radial direction and returns no root. The real surface `r - R(z) = 0` can nevertheless cross that segment as `R` varies. A future repair should bracket the actual surface function with conservative bounds and select the earliest valid crossing. Simply deleting the prerequisite or using unbounded Newton steps does not establish correctness.

## Place and connection records

Use a conceptual `PlaceId` and `ConnectionId` in the layout. Their concrete storage should extend inspected owners. The minimum persistent information is:

- Place: stable ID, seed, generator/template version, storage location or namespace, geometry bounds, local field profile, edit ownership and recovery anchor.
- Connection: stable endpoints and apertures, transform, state/revision, allowed entity classes, readiness, return condition and any switching mechanism.
- Expedition: objective state, physical counterweight identity, repair state, completion transaction and unlocked freight edge.
- Knowledge: observed patches and traveled directed connections, kept separate from simulation residency.

For a first bounded prototype, places may occupy disjoint reserved regions in the existing world if the current engine can provide safe streaming and visibility. Do not silently infer distance, digging adjacency or global coordinates from the apparent portal view. Before expanding to separate local chunk namespaces, audit save keys, region caches, AI targets, drops, pickups, map entries and network poses for identity collisions. This is an explicit integration choice, not a prerequisite to rewrite every chunk key immediately.

Connection switching requires: announce, stop new admission, resolve or postpone occupied crossings, prepare destination, commit one shared revision, then reopen. Preserve an exit for participants already inside. Initial folds are fixed; moving apertures, scale changes, ropes, fluid transfer and jointed vehicles do not enter the first slice accidentally.

A frame's decorative masonry is editable where supported. The logical aperture and its host must have a defined destruction policy. Removing the frame disables that connection safely; it cannot erase the remote place or strand its occupants without a recovery route.

## Generation pipeline

1. Construct the bounded expedition graph with explicit entrance, refuge, objective, alternative, recovery and return edges.
2. Assign compatible authored place templates and their supported gravity and fold types.
3. Lay out required corridors, thresholds and landings. Reserve clearance using the configured player body and voxel scale, including crouch, turning and held-object handling.
4. Place terrain, major buildings and landmark sightlines around the reserved routes. Avoid hidden access through ungenerated space.
5. Resolve mechanism dependencies and resource locations. A weight cannot be trapped behind the gate that requires that weight.
6. Add optional branches, ecology, salvage and decoration. Vines and rubble respect required clearances.
7. Produce an inspection record containing route and mechanism-state witnesses, template versions and bounds. Use capped retries and a known valid fallback.
8. Commit stable place IDs and connections. Do not derive unexplored destinations from visit order or mutable global randomness.

A graph witness establishes topology; it does not prove the controller can walk the route. A geometric clearance record does not prove the encounter is enjoyable. Those are distinct evidence stages.

## Build order and acceptance

| Unit | Concrete deliverable | Acceptance condition |
| --- | --- | --- |
| 1. Layout and fixed fold | Stillcourt, both approaches, bell landing and undersquare gallery; one saved counterweight and fixed folded edge | Walk out and back; alter a wall and see the same edit from both views; save/reload preserves place, object and connection. |
| 2. Supported quarter turn | Dry turning connection, roof orchard, broad receiving landing and recovery stair | Stop, reverse, jump and recover; carried and dropped objects behave consistently; no body clips while changing frame. |
| 3. Complete expedition | Belfry objective, one supported threat or avoidance route, restored freight connection and return | Complete solo with ordinary equipment; a valid construction shortcut works; completion persists and is not rewarded twice. |
| 4. Shared expedition | Existing authoritative paths extended for all supported slice actors and state | Two players can occupy different sides, observe crossings, manipulate the same weight, reconnect and reload without duplication or disagreement. |
| 5. Bounded procedural variation | Several seeds using the accepted place templates and route constraints | Every candidate has an actual traversable witness, clear objective, alternate approach and recovery; visual inspection shows meaningful variation. |

Proposed starting content limits, to be tuned rather than advertised as performance results: eight primary places; at most two live remote portal views from any authored vista; one level of portal-view recursion; fixed unit-scale folds; dry crossings; no required flying or rope-spanning interaction. These are slice restrictions, not changes to the engine's existing global limits.

Measure render cost, remote residency, collision work, transition stalls and activation bursts separately when native review is requested. If a scene exceeds budget, simplify its view arrangement or content before expanding the recursion limit. A performance fallback must not conceal a live attacker behind an opening that another participant sees as transparent.

Minimum review sequence: arrive, observe the overhead destination, use both approaches, cross backward, carry the weight, recover from a fall, make an edit, finish the objective, return, reload, then repeat the important interactions with two players. Capture the actual movement and transitions. Still images alone cannot establish traversal quality.

## AXIOM Dev evidence

The relevant existing reference rows include L111 (pocket-dimension doors), L109 (boss-gated regions) and L112 (themed cave habitats). At inspection, none had a stored entry in `docs/research/mod_parity_status.json`; the feature matrix describes inherited, unverified references. The redesign is primarily original Manyfold work and does not deliver those mod features merely by sharing a capability.

No parity row is promoted by this documentation pass. Before runtime work is reported complete, map its specific accepted outcome to the owning plan/reference row, record the source revision and native evidence, and leave unrelated capabilities unclaimed. In particular, a working fixed fold does not establish random pocket worlds, boss progression, full arbitrary-up AI, portal fluids, or multiplayer parity.

## Source pointers

The source table above gives the inspected owners. Supporting repository specifications are [the redesign sources](MANYFOLD_REDESIGN_20261116.md#sources), [the gravity brief](../NEW/AXIOM_Open_Maze_Geometry_and_Gravity.txt) and [the horror and multiplayer contract](MANYFOLD_HORROR_AND_MULTIPLAYER.md). Equations and implementation choices in this handoff are proposed reasoning for AXIOM, not claims about ULTRAKILL's internal code.
