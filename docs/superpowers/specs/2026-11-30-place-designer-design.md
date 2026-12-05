# The place designer: dungeons and locations designed, not stamped

Status: proposal, 2026-11-30. Replaces this session's
`2026-11-29-region-machines-design.md` (folded in below). Proposes to
replace stages 1-2 of `2026-11-29-dungeon-framework-design.md` (identity,
mission graph) with the designer here; that spec's embedding, mechanism
contracts and proof stages stay.

## Owner direction

- Dungeons at the level of the best official Zelda dungeons (Twilight
  Princess, Skyward Sword as key references), in an open world like Breath
  of the Wild, **with no shrines**.
- No copy-pasted art styles, no predictable layouts, no "water dungeon
  ripoffs": proper dungeon **and** location / point-of-interest design.
- Few and huge great dungeons (option A, about 6-10 per world).
- Do not settle for less than official quality because nobody has done it.

## The one idea

**Every place was built to do a job. The job is a flow. The place is
broken where the flow broke. Play is finding out, and fixing, exploiting
or finishing the break.**

A mill moves water and grain. A prison moves people inward and keeps them
there. An observatory moves light. A mint moves metal and weight. A mine
moves air out and ore up. A belfry moves sound. An archive moves records by
an index. A temple moves pilgrims in a fixed order. Each of these has
physical rules (water seeks the low point, weight presses, light
reflects, air pressure slams doors, sound shatters, order gates order).

The designer does not pick a room template. It picks a job, simulates the
building being built for it, run, and broken, and then designs the
player's way through by searching backwards from the goal. Layout comes
from function, damage comes from history, puzzles come from the broken
flow, and the critic keeps only designs that score like a great dungeon.

This one idea serves every scale, from a cairn to a great dungeon.

## Scales (one designer, different budgets)

| Scale | Time | Example | What it must do |
| --- | --- | --- | --- |
| **Glimpse** | seconds | a stair cut into a cliff that ends in air; smoke from a chimney in a dead valley | pose a question from afar; pull the player off the path |
| **Find** | 1-3 min | a cart tipped in a ford, its load spilled downstream; a surveyor's camp with the last page of a log | tell a story in one frame; pay in a clue, a route or a small capability |
| **Location** | 5-20 min | a ruined watchtower whose stair collapsed; a flooded mine office; a raider-held toll bridge; a bell sunk in a lake that still rings | one broken flow, two or more ways through, a reward that changes the player or the map |
| **Great dungeon** | 45-90 min | see the catalogue below | hub, dungeon-wide state, item, cycles, mini-boss, boss |

No tier is a shrine: nothing is an enclosed, interchangeable puzzle box
with a stock reward. Locations are open-air or half-open, belong to the
landscape, and can be solved several ways.

## Pipeline

Every stage is a pure function of the seed and the site, so it is
deterministic, works in multiplayer, and the far model stays closed form.

### 1. Read the site

Terrain and landform, biome, region state, world history (civilisations,
`purpose.rs`, geology), and what the world plan already put nearby.

### 2. Choose the job

An institution from world history and the lore (`WORLD_LORE.md`: every
ruin had a job) that fits the site. Water jobs need water, light jobs need
sky, ore jobs need ore. Each job declares its **flows** and their rules:

| Flow | Physical rules the engine already has or nearly has | Verbs it can give |
| --- | --- | --- |
| Water | flow to the low point, buoyancy, pressure | float, sink, drain, divert |
| Weight | plates, scales, counterweights | press, balance, lift |
| Light | reflection, shadow, line of sight | aim, block, reveal |
| Air | pressure doors, fans, gas pockets | push, glide, purge |
| Heat | expansion, melting, ignition | warm, cool, burn |
| Sound | resonance, alarms | ring, shatter, lure |
| People | order, one-way turnstiles, guards on shifts | queue, disguise, sneak |
| Records | index order, moving stacks | look up, reorder |
| Mana | conduits, the superconducting rule (lore) | charge, quench, route |
| Time | cycles, clocks, decay | wait, stop, rewind a part |

A job uses one dominant flow and at most two supporting ones. This is the
"one dominant idea per dungeon" rule, made mechanical.

### 3. Simulate the building's life

1. **Built:** the flow graph becomes a building programme. A mill gets an
   inlet high on the slope, a channel, a wheel pit, a grind floor, a sack
   loft and a cart dock, sized and ordered by the flow, then fitted to the
   landform. Rooms exist because the flow needs them.
2. **Run:** where people worked, slept, stored and guarded follows from
   the job and its builder's culture (`structure_language.ron`).
3. **Broke:** one failure event, chosen to fit the job and site: flood,
   collapse along a fault, fire, the Bloom, siege, abandonment, a creature
   moving in, the machine left running for centuries. The failure is
   simulated, not rolled per room: a flood fills the lowest rooms and
   leaves a tide line, fire takes the wooden floors and spares the stone,
   a collapse follows the fault plane.
4. **Now:** what is left valuable (what the job made or guarded) becomes
   the goal. Who or what lives there now becomes the encounters.

Same job, different failure, different site: a different place. This is
the main engine of variety, and every state is explainable from the
building itself, not a lectern.

### 4. Design the play backwards

Start from the solved state (the goal reached, the boss door open, the
flow restored or exploited) and undo it one step at a time: un-open the
sluice, un-carry the counterweight, un-take the key, un-light the lens.
Each undone step adds a requirement and a place where it is met. This is
how reverse-play puzzle generators guarantee a solution exists and find
the deep ones.

Patterns the search may use, as rules over the graph (Dormans' cyclic
generation, adapted):

- **Lock and key** on a cycle: two ways forward, one locked, its key down
  the other.
- **Foreshadow:** the goal or a reward seen across a gap long before it is
  reached.
- **One-way return:** the long way in, a shortcut back (gate 733 builds
  this door today).
- **State gate:** a route that exists in one setting of the dungeon-wide
  state only.
- **Teach, test, twist, master:** one rule in four rising rooms.
- **Item gate:** needs the dungeon item; only after the item room.
- **Gauntlet:** a fight that seals behind the player.
- **Hub return:** the player comes back to the hub from a new level or
  angle, and the hub has changed.

### 5. Shape the space

The flow graph and the play graph are laid into the site volume, not on a
lattice. Rules:

- The hub is where the dominant flow concentrates (a junction, a pit, a
  tower core). It sees at least two locked goals.
- Every foreshadow gets a window, balcony, grating or chasm view.
- Rooms take size and proportion from their function.
- The volume follows the landform: a cliff building is a thin band along
  the face; a crater building steps down around its core.
- The building reads from outside: its silhouette promises its job (a
  wheel, a chimney, a dome, a bell cage), visible at a distance set by its
  scale.

### 6. Judge, search, keep the best

A solver plays each candidate with the player's real moveset: walking,
jumping, mantling, digging, building, and every mobility spell (Teleport
bolt, Phase, Leap, Gale, Dig bolt, Teleportation Circle). The critic
scores what the solver did:

| Measure | Wants | Why |
| --- | --- | --- |
| Skips | zero routes that bypass a gate | the design is real |
| Foreshadow lead | goals seen long before they are reached | anticipation |
| Hub returns | 3+ returns, each from a new angle or state | the player builds a mental map |
| Rule uses | the dominant rule and the item used in 5+ distinct ways | depth over breadth |
| Twist | each taught rule later used in a form the teaching room did not show | the "aha" |
| Backtrack value | walking back is short or pays (a shortcut, a changed room) | no padding |
| Pacing | tension and rest alternate; no two fights in a row without a release | rhythm |
| Readability | every requirement has a visible tell before it is needed | fair |
| Dead ends | each pays, or is a short loop | no empty caves |

Hundreds of candidates per great dungeon, a few dozen per location, a
handful per find; keep the best. Great dungeons are designed once per world
when their region is first needed; locations and finds cheaply on demand.

The critic is calibrated by playtest: when the owner says a place is dull,
the critic is wrong, and its weights change. The critic serves the
playtest, never replaces it.

### 7. Build

The existing kit (`dungeon/v2/kit.rs`: shells, piers, vaults, passages)
and the builder culture's architecture build the voxels, as a pure function
of a point. The look comes from one renderer with a strong per-region
grade, fog, particles and material signature, not a palette swap.

## The world plan: places across the map

- **Diversity is planned per world, deterministically.** The world plan
  assigns jobs, failures and dominant flows across all great dungeons and
  locations at once, maximising difference within one save. No two great
  dungeons share a dominant flow; no two locations in sight of each other
  share a job and failure.
- **Lures by sight line.** Places are placed so that every crest and
  vantage reveals at least one new glimpse, and walking time to the next
  thing of interest stays under about 90 seconds on foot in settled land.
  Long empty walks are allowed only where emptiness is the point (a salt
  flat before a great dungeon).
- **Regions carry their dungeon's flow.** A great dungeon's job reaches
  past its walls: the bellows' wind over the plateau, the forge's heat in
  the caldera, the quarantine's mist in the fen. The region teaches the
  rule in the open (no shrines), the approach uses it, the dungeon masters
  it, and finishing the dungeon changes the region for good (the wind
  turns, the mist lifts), opening routes. The region's state is one small
  saved value and its effect a closed-form field (wind, heat, visibility,
  light, growth), never a rewrite of the region's voxels.

## Great dungeon catalogue (examples the designer can reach, not stamps)

Each is a job plus a dominant flow; the designer varies site, failure,
builder and layout.

| Job | Dominant flow | Dungeon-wide state | Item (acts on the flow) | Boss (the failure embodied) |
| --- | --- | --- | --- | --- |
| Pilgrim temple | people in order | which gate of the procession is open | a bell the guardians obey | the last warden, still enforcing the order |
| Observatory | light | dome angle | a lens that bends a beam | a thing that lives in the dark the dome casts |
| Counting house | weight and goods | which vault scale is loaded | a counterweight gauntlet | the assay engine, weighing the player |
| Deep mine | air | which fans run | a bellows lamp (push gas, light it) | the pocket that breathes |
| Belfry and foundry | sound | which bells hang | a tuning hammer | a cracked bell that shatters stone when it rings |
| Archive | records | the index (stacks move by catalogue) | a seal that the stacks answer to | the archivist construct |
| Anchor cistern | water | reservoir level | magnetic boots (sink and walk) | the dredger |
| Superconducting vault | mana | which conduits are cold | a quench rod | the field that kept it cold |
| Clock tower | time | the hour (rooms cycle) | a stop-key | the hour hand |
| Bloom farm | growth | grown or withered | a seed that grows bridges | the farm's heart |

Locations draw from the same jobs at small scale: a pump house, a toll
gate on a pilgrim road, a fallen observatory lens in a field, a single
counterweight lift, a mine ventilation shaft breathing on a hillside.
Finding a small piece of a job in the wild and later meeting the whole
institution as a great dungeon is how the world teaches without shrines.

## Player power

The player can dig, build and cast. Call (owner may override): **warded
structure, honest interior.** The shell and puzzle-critical surfaces of a
great dungeon are warded masonry (no digging, no survival building;
torches allowed). Inner fill can be dug for secrets. Spells work, and the
solver checks every gate against them, so a spell that trivialises a gate
fails the design, and the search finds another layout. Locations are not
warded at all: their gates are physical (heavy, high, flooded, guarded),
and digging or building is a legitimate answer.

Live today, uncaptured: survival building refused and bronze uncuttable
inside quest dungeons (`world/dungeon_quest.rs` `warded`,
`world/effects.rs`).

## Item order

Every great dungeon is solvable with the base kit plus its own item. Other
items open overworld routes and optional finds in other dungeons, never
the critical path. Every region change that opens an area has a second,
harder route. Order stays free.

## First person

Tells sit at eye height in the view cone; no puzzle needs the player to see
their own feet; critical jumps stay inside the controller's comfortable
range, proved by the solver.

## What this replaces, so the project gets simpler

- The v2 room-tree planner (`dungeon/v2/plan.rs`, `quest.rs`) and its
  patches (gates 294, 699, 733, 735) for new worlds. Old worlds keep
  generating from them.
- Stages 1-2 of the framework spec.
- Separate wayside-find, ruin and site layouts, as they move onto the
  designer one at a time.

One designer, one critic, one solver for every place. Each migration
deletes what it replaces or dates its removal in the audit queue.

## Slices

| Slice | Content | Proof |
| --- | --- | --- |
| D1 | Designer core headless: job and flow tables (RON), life simulation, backward search, solver over an abstract graph with the real moveset's reach, critic. One flow pair to start (weight and people, to avoid a water-first design). Prints the best design and its scores next to the v2 planner's | scores separate good from bad on hand-built reference graphs (one good, one padded, one skippable) |
| D2 | One location end to end: a pump house or toll gate, embedded, built with the kit, live under a new generator gate | capture; solver crossing headless; owner looks |
| D3 | Three location jobs, world-plan diversity and lure spacing | census of time to next interest; far captures |
| D4 | First great dungeon on the designer, with region flow and region change | walk-through capture; owner playtest |
| D5 | Remaining jobs, critic recalibrated by playtests | playtests |

## Risks

- **The critic can be gamed** (designs that score but bore). Answer: the
  reference graphs in D1, then owner playtest after every slice; the
  critic's weights change on a "dull" verdict.
- **Search cost.** Great dungeons are designed once per world per region,
  off the game thread, in seconds; locations in milliseconds.
- **Fights and bosses** still need authoring per boss body plan; the
  designer chooses and places them, it does not invent creature behaviour.

## Owner decisions

Answered 2026-11-30: decisions 1, 2 and 4 approved; 3 approved, and since
no great dungeon exists yet the ward was removed from v2 quest dungeons
(`world/effects.rs`, `dungeon_quest.rs`) and returns with the first great
dungeon (D4). D1 is queued behind the owner's reset (freeze, snapshot
branch `snapshot/2026-11-30-shared-tree`, one-page game, first-hour
playtest, top five fixes).

1. Approve "every place is a job with a broken flow" as the design core,
   at every scale.
2. Approve no shrine tier; locations teach in the open.
3. Approve the ward rule for great dungeons only.
4. D1 starts with weight and people (my call, to avoid water first).
5. Job, flow and boss names here are working terms; player-visible names
   need approval.
