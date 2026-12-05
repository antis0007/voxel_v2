# Traversal kit, item dungeons and system modules

Status: proposed 2026-11-18. Slice T1 (magnetic boots, two system switches)
landed uncommitted the same day: six headless tests pass, no playtest or
capture yet. Everything else is proposal. Extends `2026-11-12-dungeon-quest-design.md`; that spec's phases 2-6
keep their numbers and are referred to as Q2-Q6.

## What exists (read from source 2026-11-18)

Movement (`crates/app/src/player/`):

| Verb | Gate | Where |
| --- | --- | --- |
| Slide, slide-jump, ground roll | none (roll costs hunger) | `movement.rs`, `player.rs` |
| Dash, air dash, air jump | Kinetic greaves | `movement.rs` |
| Wall run, wall jump, air strafe, bunny hop | Kinetic boots | `player.rs` wall-run block |
| Bounce, wall rebound | Slime boots | `traversal.rs` |
| Sling launch | Slime sling (`Tool(19)`) | `traversal.rs` |
| Glide | Hang glider | `glide.rs` |
| Claw climb on any surface | Ballast octo arms | `traversal.rs` |
| Jet lift, hover | Burner / Induction pack | `traversal.rs` |
| Mantle, ladder climb | none | `mantle.rs`, `climb.rs` |
| Walk on metal walls and ceilings | Magnetic boots (new) | `magwalk.rs` |

Speed caps are 14 / 17 / 24 m/s by gear. `effects.speed_factor()` (Speed,
Slowness) scales walk speed; Haste scales mining only. Two accessory slots
exist, bound to implant zones (`assets/implants.ron`).

Dungeons (`crates/worldgen/src/dungeon/v2`, `crates/app/src/world/dungeon_quest.rs`):
23 room kinds; small keys, Locked Door, Great Door and one entry lectern
(gate 294); plates and buttons behind the mechanisms gate (310). Q2-Q6 have no
code.

**Neither gate runs in a current world.** Both are `legacy_preview` gates,
true only for generator versions from their number up to 320. The default is
354 on the shared surface line, so a dungeon made today is a room tree with
chests: no lock, key, lectern, plate or button. A complex also has few rooms
that can hold a key cache (0 to 3 in a 120-complex sample), which is why the
294 probe gave a Great Door in only 36 of 98.

Systems: `assets/systems.ron` has 13 rows after this slice.

## Problems

1. **Movement and level generation do not know about each other.** No
   generated place needs a wall run, a sling or a glide, and none rewards
   one. The kit is a way to cross open ground faster.
2. **Puzzles cannot be read.** From the code:
   - Hall of the Hollow Floor (`Kind::Pitfall`), Hall of Wandering Stars
     (`Kind::Orrery`) and the Labyrinth of False Walls have a generator and no
     runtime rule, prompt or hint.
   - A locked door's prompt is `[F] Use`; the key requirement shows only
     after a failed use, as a 6 s text line.
   - A plate or button is linked to its door only by a lectern line at the
     entrance ("Bronze plates: hatches").
   - There is one lectern per dungeon and no cue at the prop itself.
3. **Switches are partial.** 13 ids are asked about in code and have no
   catalogue row, so a world cannot switch them: `needs`, `thirst`,
   `cooking`, `climate`, `crop_climate`, `wildlife`, `lighting`, `legends`,
   `guidebook`, `drop_merge`, `cannons`, `brewing_fuel`,
   `advancement_rewards`. A switched-off system hides inventory tabs; its
   recipes, advancements and spawns stay.

## Principles

- **One dungeon, one verb.** Each dungeon owns one traversal item. The plan
  shows a gate that needs it before the item is found, hands the item over
  behind a guardian, then tests it alone, with enemies, and under time. The
  boss room is built from the same gates.
- **Teach in a safe room.** The first gate for a verb has no hazard under it
  and the goal in view. Titanfall 2 does this in every campaign level before
  it combines mechanics.
- **Routes are drawn, not described.** A wall-run line is a row of panels at
  one spacing with the landing in sight. A switch and what it opens share a
  visible channel. No rule depends on a sentence.
- **The generator proves what it builds.** Every verb declares an envelope
  (gap, height, surface). A gate is placed only inside the envelope, and a
  headless run of the real controller crosses it before the gate ships.
- **Everything behind a switch.** A new verb, gate family or dungeon type is
  a row in `assets/systems.ron` plus data tables, so a world can leave it out
  and an agent can own it.

## Part A: traversal

### A1. Magnetic boots (landed, unplayed)

`ArmorTier::Magnetic` (feet), tuning in `assets/traversal.ron`, switch
`magnetic_boots`, tests `magnetic_boots_*` in `crates/app/src/headless.rs`.

The boots have no crafting recipe: assembler saves hold raw indices into the
recipe list (`inventory.rs`, "Assembler saves refer to indices in this
list"), so any new row repoints existing assemblers. They come from the
creative catalogue now and from a dungeon item room later (B1). A recipe
needs name-keyed assembler targets first.

- A block is metal when its material's `electric_conductivity` is at least
  `min_conductivity` (1e6 S/m: copper, tin, iron, bronze, steel, silver, gold,
  platinum, mithril blocks and the power cable).
- Holding a direction into a metal wall for `attach_seconds` rolls the body
  onto it. On a face, walking into the next metal face (wall or ceiling)
  rolls onto that. Walking down onto any floor ends the grip there. Jump lets
  go and pushes off along the face. No metal underfoot for `release_seconds`
  lets go. Sneak never attaches. Held Jump takes a metal ceiling from below
  at once. Catching a face clears the fall speed, so a caught wall breaks a
  fall. A drop from a ceiling rolls the body upright about its heading, so
  the player keeps facing the way they were walking.
- Measured in the headless run (1 m voxels): 4.4 m/s on a gripped face, wall
  to ceiling without a stop, push-off 8.4 m/s along the face normal, upright
  again in a 3 m room after a ceiling drop.
- The body is the `radial` capsule walker with gravity along the gripped
  normal, so step-up, jump, fall damage and sling/bounce interplay are shared
  with the Manyfold. `radial::update` was split into the field lookup and
  `walk(Pull)`; collision now runs relative to a 32-voxel origin.
- Not done: outside (convex) edges, sound and HUD cue (`Movement::events` is
  a full `u8`), multiplayer check, slide/dash on a gripped face, cube-face
  crossing on planets while gripped, any capture or playtest. Walking off
  the end of a ceiling is an ordinary fall.
- Save: no version bump. Old saves load unchanged; a save holding the boots
  fails the armour-tier check in an older build.

### A2. Boot levels

`assets/traversal.ron` takes one row per feet tier, so a level is one enum
variant, one recipe and one row.

| Level | Walls | Ceilings | Pace | Outside edges | Extra |
| --- | --- | --- | --- | --- | --- |
| 1 | yes | no | 0.6 | no | iron and steel only (higher `min_conductivity` cannot split these; needs a `ferrous` material flag) |
| 2 (current row) | yes | yes | 0.8 | no | any conductor |
| 3 | yes | yes | 1.0 | yes | sprint, slide and wall jump on a gripped face; a hop returns to the face |

Names need the owner (UI rule 12: tier by material ladder).

### A3. Hookshot

A held tool. Use fires a line along the aim; a hit on a target pulls the body
to it at a fixed speed, and Jump on the line lets go with the speed kept
(Titanfall grapple feel on a Twilight Princess clawshot).

- Targets by table (`assets/traversal.ron`): a new Anchor Ring block,
  lattice and grate blocks, vines and wood at short range, small enemies
  (pulled to the player), heavy enemies (player pulled to them).
- Hang from ceiling targets; Sneak lowers, Jump climbs the line.
- Second level: a pair, so a chain of rings is crossed without touching down.
- Cost: one tool id, one block (save version bump), rope draw in the
  viewmodel pass, one input (existing use action).

### A4. One speed stack

Speed is set in separate places today: the ground controller
(`terrain_speed`, `effects.speed_factor`), `radial::walk` (fixed numbers) and
`movement::speed_cap`. Proposal: one `Pace` value built each fixed step from
rows in `assets/traversal.ron`:
`base x terrain x effects x gear x accessories`, capped by gear tier.

- Sources: Speed potion and Speed implant (exist), a Haste spell that grants
  the Speed effect, boots and greaves rows, accessory rows (two slots exist),
  ground materials (ice, mud exist in Rust; move to the table).
- The HUD shows speed only above sprint speed, as a number with units.
- `radial::walk` takes the same value, so gripped faces and the Manyfold keep
  pace with the ground controller.

### A5. Wall-run feel (Titanfall 2 reference)

Checked against `player.rs`: the run needs an airborne start, lasts 1.75 s,
probes left and right only, and leans the camera 0.16 rad.

1. Start from a sprint along a wall without a jump (ground-to-wall entry).
2. Front-on entry: running at a wall and turning along it within a window.
3. Outside corners: follow the wall around a 90 degree corner once.
4. Top-out: a run that reaches a ledge mantles onto it.
5. Exit coyote time, so a late jump still counts as a wall jump.
6. Surface rule per boots row (`any`, `metal`, `none`), which makes wall run
   intrinsic or gear-bound from data and lets a dungeon mark panels.

### A6. More verbs, each one a row and a gate family

Rail grind (conduit runs as rails), launch pads, swing bars for the hookshot,
moving platforms (needs kinematic bodies in the walker), gravity lanes: a
generated metal ribbon that twists over a pit for the boots, after the
Ratchet & Clank gravity sections.

## Part B: dungeons

### B0. Legibility pass (first, no new mechanics)

1. Prompt states the requirement before use (landed 2026-11-18,
   `dungeon_quest::door_action`): `Requires Small Key`, or `[F] Unlock · Uses
   1 Small Key` once one is held; the same pair for the Great Door.
2. Every switch has a visible channel to what it opens: an inlaid line in the
   floor from plate to door, lit while the plate is held. The generator
   already knows both ends.
3. Switch state is shown on the prop (lit or dark), and the opened thing is
   in view from the switch, or the channel leads the eye to it.
4. Pitfall, Orrery and Labyrinth rooms either get a runtime rule with a tell
   or leave the room mix until they do. Owner decision.
5. A dungeon map and a compass as loot: the map draws visited and unvisited
   rooms, the compass marks chests and the great door (`egui_ui/map`).

### B1. Item dungeons

A table, `assets/dungeon_gates.ron`, one row per gate module:
`verb`, `envelope` (gap, rise, surface), `tell`, `catch` (what happens on a
miss: water, a ledge, a ramp back), `tier` (teach, test, master).

Plan order on the critical path: entry, tease (a gate seen and not
crossable), key loop, item room with guardian, teach gate, 2-3 test gates,
shortcut back to entry, master gate, great door, boss.

Gate families:

- Magnetic boots: ribbon up a shaft, ceiling crossing over a hazard, a switch
  mounted on a ceiling, plate bridges that are metal only while powered.
- Wall run: panel pairs across a chasm, a curved gallery, a vertical chimney
  of alternating panels.
- Hookshot: rings over gaps, a ring behind a grate that a switch opens, pull
  targets that lower a bridge.
- Slime boots and sling: bounce wells, timed pump shafts.
- Glider: updraft shafts between levels.

### B1a. Bronze climb (landed dormant, gate 699)

`crates/worldgen/src/dungeon/v2/climb.rs`, tests in `tests_climb.rs`.

- Gate 699 turns the quest layer (locks, keys, lectern) on for the shared
  line and adds one bronze climb per complex.
- Step: a passage walked up a whole level loses its ramp; a bronze face one
  level tall stands behind an open shaft. Rare, because dungeons descend.
- Barrier: a level passage leg of 9 m or more gets a bronze block 4.5 m tall
  across it, a shaft on both sides and headroom over the crest, where rooms
  and other passages leave a metre of rock. Jump (1.3 m) plus mantle reach
  (1.9 m) falls short.
- Choice: critical path first, entry passage last. The climb is chosen before
  the small locks, which then use other passages. A key for a lock on the
  near side never lies beyond the climb, so key order cannot deadlock (test
  walks the plan).
- Boots: in a cache room reached without the climb, or, when the complex has
  none, in a salvage crate at the foot of the climb. A climb on a side branch
  pulls the Great Key beyond it.
- Sample of 120 planned complexes at 1 m voxels: 80 get a climb (12 steps).
  Every one is checked voxel by voxel: bronze, shafts, roof, crate.
- Not done: a way to start a world on gate 699 (flag or default bump is an
  owner call), any in-game capture, the app's boots grant under test (the app
  test target does not compile in the shared tree), bronze that cannot be dug
  or pillared past, a hint line on the lectern.

### B2. Dungeons that belong to their site

The exterior announces the verb and the interior follows the landform.

| Host | Verb | Exterior tell | Interior |
| --- | --- | --- | --- |
| Volcano flank foundry | magnetic boots | iron ribs through the slope | lava floors, metal walls |
| Cliff monastery | wall run | galleries cut in the face | rooms open to the drop |
| Grove temple | hookshot | roots through masonry | wood and vine targets |
| Flooded mine under a river | swimming, pumps | adit at the bank | water level changes (Cistern, Sluice kinds exist) |
| Wrecked orbital hull | magnetic boots | plates across a crater | floors tilted off world up |
| Relic tower | glider, bounce | visible from the province | vertical, one shaft |

Siting uses `footprint.rs` / `siting.rs`; exteriors reuse ruins, anchors and
vista landmarks. One hero room per dungeon has a window or shaft to the sky.

### B3. Proof

`--dungeon-lab` (like `--factory-lab`): for N seeds, build the plan and
report: quest solvable in key order, every gate inside its verb's envelope
and crossed by a scripted controller run, every one-way drop has a way back,
critical path length, chests per branch. Baseline to beat (scratch probe,
2026-11-12, seed 12345 Hills): gen 294 gave a quest in 75 of 98 complexes
and a great door in 36.

### B4. Fights and loot

Q5 posts per room; a guardian holds the item; chest value follows branch
depth; the boss arena is built from the dungeon's own gates.

### B5. Look

Per-dungeon palette and one material accent that marks the verb's surfaces
(the same accent on every gate). The critical path is lit warmer than side
branches. Q4 masonry pass. Set pieces with moving machinery once kinematic
platforms exist. Every visual change needs before/after captures.

## Part C: modules

A module is a system row plus what an agent needs to work on it alone.

1. **Rows for the 13 unlisted ids.** Labels and hints are player text, so
   this is an owner copy pass, then 13 rows with bits 13-25.
2. **Tag content by system.** Optional `system: "<id>"` on recipes,
   advancements, spawns, goals and HUD widgets (`hud_layout.ron`); a
   switched-off system filters them at load. Today only tabs hide.
3. **Module manifest.** New optional fields on each row: `tables`
   (RON files it owns), `paths` (source globs), `lab` (headless command),
   `captures` (review poses), `checks` (commands). `engine-cli modules`
   prints them; the swarm scopes a worker to one module's paths and runs its
   lab and checks, so a module is a unit of ownership.
4. **Dependencies stay in `requires`.** Dungeon item gates require their
   verb's system; a world without magnetic boots never rolls a foundry.

## Order of work

| Slice | Content | Needs |
| --- | --- | --- |
| T1 | Magnetic boots, switches `kinetic_rigs`, `magnetic_boots`, door prompt | landed; playtest |
| T2 | Boots: outside edges, cue sound, HUD state, multiplayer check | T1 played |
| B0 | Legibility pass | owner call on the three rule-less rooms |
| C1 | 13 rows, content tags | owner copy |
| T3 | Hookshot + Anchor Ring | save version bump |
| B1a | Bronze climb + quest layer on the shared line, gate 699 | landed dormant; needs a way to start a 699 world |
| B1a+ | `dungeon_gates.ron`, more boots gates, one foundry dungeon end to end | T2 |
| B3 | Dungeon lab | B1a |
| T4 | Speed stack table | none |
| T5 | Wall-run entries 1-6 | none |
| B1b | Wall-run and hookshot gate families | T3, T5 |
| C2 | Module manifest, swarm scoping | C1 |

## Owner decisions

1. Attach by walking into the wall (current) or by a key.
2. Whether wall run stays on Kinetic boots or becomes intrinsic.
3. Hookshot targets: a new Anchor Ring block, existing material classes, or both.
4. Pitfall, Orrery, Labyrinth: add rules or remove from the mix.
5. Names for boot levels and for the 13 switch labels.
6. How gate 699 reaches play: a `--dungeon-quest` style preview flag, or a
   default generator bump (which also wakes every dormant gate below 699).
