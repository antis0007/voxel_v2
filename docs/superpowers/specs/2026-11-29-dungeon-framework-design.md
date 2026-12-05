# Dungeon framework: Zelda-grade dungeons in a BotW-style world

Status: partly superseded 2026-11-30 by
`docs/superpowers/specs/2026-11-30-place-designer-design.md`, which owns
identity, the mission graph, scales and the world plan. The owner chose no
shrine tier, so the "Trials" tier and slices F2-F3 below are withdrawn.
What stays live here: stage 3 embedding, stage 4 mechanism contracts and
stage 5 proof (solver crossing, `dungeon_gaps` scan to zero, variety
census), which the place designer feeds. Originally sat above
`docs/DUNGEON_V2_ZELDA_PLAN.md` (the gate-699 session's step list, which
stays the order of work for the current complex generator) and
`docs/superpowers/specs/2026-11-18-traversal-dungeons-modules-design.md`
(gate families, B0-B5).

## Goal

The world reads like Breath of the Wild: open, readable from a height,
full of small finds. The dungeons play like Ocarina of Time, Twilight
Princess and Skyward Sword: each one a single designed machine with an
item, a hub, loops that fold back on themselves, a boss built from the
item. Every dungeon is different in a way the player can name after
leaving it.

## Why the current generator cannot get there

Read from `crates/worldgen/src/dungeon/v2/` on 2026-11-29:

1. **Space first, puzzle second.** `plan.rs` lays 5-12 rooms on a 30 m
   lattice, joins them as a tree, then `quest.rs` hangs locks and keys
   on whatever tree came out. Zelda dungeons are the other way round: the
   lock-and-key graph is designed, then given a shape. Overlaying onto a
   tree is why a complex averages 0.26 small locks, why only 36% of gated
   complexes get a shortcut (gate 733 census), and why 0-3 rooms can hold
   a key.
2. **Rooms are themes, not mechanisms.** 23 room kinds are dressing
   (Library, Refectory, Armory). Pitfall, Orrery and Labyrinth have
   geometry and no rule. A Zelda room is a mechanism: what you do in it,
   and what it changes elsewhere.
3. **One shape for all.** Every complex is a gatehouse, a spiral shaft
   down, 1-3 levels of rooms, a reveal hall, a sealed core. Different
   stone, same building.
4. **No proof.** Nothing walks the built voxels with the player's reach,
   so gaps, unreachable ledges and dig-arounds ship (owner screenshots,
   2026-11-29: slits in walls).

## The Starfield critique, as rules

Starfield's points of interest failed because the player met the same
hand-built cave, the same corpse and the same note on different planets,
and the ground between them was empty. Procedural volume made the
content cheaper, not richer. Rules this framework must keep:

- **No recognisable repeat.** No room layout, set piece or note may be
  identifiable as the same one in two dungeons a player is likely to see
  in one save. Modules are parameterised and composed; none is a stamp.
  A census measures it (below), and a release fails it, not a reviewer.
- **Few and deep over many and shallow.** Big dungeons are rare and
  placed by the world plan (BotW has 4 Divine Beasts and 120 shrines).
  Two tiers, below.
- **Every dungeon has a reason to exist where it is.** Who built it,
  what for, what went wrong, read from world history (`purpose.rs`,
  civilisation, geology), and shown by the building, not a lectern.
- **The approach is content.** The site is seen from far away, its
  silhouette promises the verb, and the walk to it crosses something
  (BotW's "see it, go there" loop). Long sight lines become a lure.

## Two tiers

| Tier | Count | Size | Content |
| --- | --- | --- | --- |
| **Trial** (shrine scale) | about one per 1-2 km² | 1-4 rooms, 5-15 min | one gate family, one idea, taught then twisted; reward: heart piece, stamina, upgrade, map reveal |
| **Great dungeon** | 4-8 per world, placed by the world plan | 12-30 rooms, 45-90 min | one item, one hub state, cycles, mini-boss, boss |

The existing v2 complex is closest to a weak great dungeon. Trials do not
exist; wayside finds (gate 320) and vaults are the nearest thing.

## Pipeline

Five stages. Each is a pure function of the seed and site, so the far
model is closed form and the whole plan is cheap enough to build on
demand (rule: far state is closed form).

### 1. Identity (what this dungeon is)

Chosen from the site, not rolled independently:

- **Site**: host landform (volcano flank, cliff, river bed, grove,
  crater wreck, sky relic, glacier, sunken city) from the terrain and
  `siting.rs`.
- **Builder and purpose**: from world history (`purpose.rs`, civ).
- **Verb**: the dungeon item (magnetic boots, hookshot, glider, bombs,
  water rod, light mirror). A site table maps host to plausible verbs
  (spec B2).
- **Hub mechanic**: one dungeon-wide state with 2-3 values: water level,
  rotating bridge, light/dark, open/closed sluices, hot/cold, tilted
  floor. Chosen to suit the site (water level in a river dungeon).
- **Boss**: a body plan whose weak point is the verb.

The tuple is the dungeon's name in design terms, e.g. "flooded mill /
millers' guild / hookshot / water level / dredger boss". The census keys
variety on this tuple.

### 2. Mission graph (what the player does)

Generated by a graph grammar with **cycles**, after Joris Dormans'
cyclic generation (Unexplored, 2017): the start graph is a cycle from
entrance to goal, and rules replace an edge with a sub-cycle of a known
pattern:

- *lock and key* (two paths, one locked, key down the other),
- *hidden shortcut* (long way there, one-way door back: gate 733 already
  builds the one-way door),
- *foreshadow* (goal seen across a gap, reached the long way),
- *item gate* (needs the verb; placed only after the item room),
- *hub state* (an edge that exists in one state only),
- *gauntlet* (fight room that locks behind you),
- *teach / test / master* (one verb, three rising rooms).

Each rule is a row in a RON table (`assets/dungeon_grammar.ron`), with
weights per tier, verb and hub mechanic. Output: nodes (rooms with a
role: entrance, hub, key, item, mini-boss, boss, reward, puzzle with its
mechanism) and edges (open, locked, one-way, item gate, state gate). A
checker walks the graph in every hub state and proves the critical path
is solvable in key order, with no soft lock and no key reachable only
past its own lock.

### 3. Embedding (where things are)

The graph is laid into the site's volume, not onto a fixed lattice:

- Hub in the middle, wings on the cycles, the boss below or above the
  hub depending on site (a relic tower climbs, a mine descends).
- Room sizes come from the room's role and mechanism, not a 30 m cell.
- Sight lines are planned: every foreshadow edge gets a window, balcony
  or chasm view; the hub sees at least two locked goals.
- The volume follows the landform: a cliff monastery is a thin band
  along the face with rooms open to the drop; a volcano foundry steps
  down a flank around a lava core.

The existing `kit.rs` (shells, piers, vaults, ceilings, passages) builds
the voxels. Its pure-function-of-a-point style stays.

### 4. Mechanisms (what rooms do)

A room mechanism is a module with a declared contract:

- inputs and outputs (switch → door, plate → bridge, state → water),
- the verb envelope it needs (gap, rise, surface material),
- its tell (what the player sees before solving: the channel from plate
  to door, the bronze accent on every magnetic surface),
- its catch (what happens on a miss: water, a ledge, a ramp back).

Mechanisms come from `assets/dungeon_gates.ron` (spec B1) plus puzzle
families: torch, block push, eye switch, timed run, enemy clear, weight,
light beam, water level. Each family has parameters (count, layout,
timing) so no two instances match.

### 5. Proof (does it work)

`--dungeon-lab` (spec B3), extended:

- graph solvable in every hub state, in key order;
- every voxel route on the critical path crossed by the real movement
  controller headless, with and without the item;
- no wall slit, shell hole or dig-around: the wall-gap scan
  (`crates/worldgen/examples/dungeon_gaps.rs`) reports zero;
- **variety census**: over 200 seeds, the share of dungeon pairs whose
  identity tuple matches, and the share of room pairs whose mechanism and
  layout signature matches, both under a threshold.

## How this lands without breaking the rules

- **One implementation per concept.** The framework replaces the v2
  planner for new worlds; it does not sit beside it. v2 keeps generating
  old saves at old gates (never edit a historical gate). The kit,
  siting, purpose, quest checks and gate 733 shortcuts move over and are
  reused, not copied.
- **No dormant code.** Each slice lands live behind a new generator gate
  and a capture, or does not land.
- **Data first.** Grammar rules, gate modules, puzzle families and site
  tables are RON rows.
- **The gate-699 session owns `dungeon/v2/plan.rs` and `quest.rs`
  today.** This spec does not change them; slice order below is agreed
  with that session first.

## Slices

| Slice | Content | Proof |
| --- | --- | --- |
| F0 | Wall-gap scan to zero on the current generator (fix gaps under a new gate) | scan + in-game capture |
| F1 | Mission graph grammar + checker, headless only, output printed as a graph; compared against v2 lock density | census, no voxels |
| F2 | One Trial type end to end (graph → embed → kit → mechanism), one verb (magnetic boots), sited on cliffs | capture, controller crossing |
| F3 | Trials for 3 verbs, variety census passing | census + captures |
| F4 | First great dungeon on the framework: hub state (water level), item, mini-boss, boss arena from the item's gates | capture walk-through, owner playtest |
| F5 | World plan places great dungeons as BotW landmarks (silhouette at distance, approach set piece) | far captures from 1-3 km |

## Owner decisions

1. Approve two tiers (Trials + great dungeons) and the counts.
2. Approve replacing the v2 planner for new worlds (mission-graph first)
   rather than extending the room tree.
3. First verb for F2: magnetic boots (exists) or hookshot (needs save
   bump, spec T3).
4. Names: "Trial" and "great dungeon" are working terms, not player
   text; player-visible names need approval (UI_RULES).
