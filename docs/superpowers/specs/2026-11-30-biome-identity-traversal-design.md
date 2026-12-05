# Biome identity and traversal, with an autonomous improvement loop

Status (2026-11-30): design only. Written during the owner's freeze, at the owner's direction to focus on
planning, design and agentic dev-tool integration. Nothing here is implemented. Calls marked *(my call)* are
the author's, for the owner to check. Proper nouns are working titles and need owner approval before they reach
player-visible text (`crates/app/src/egui_ui/UI_RULES.md`).

Inputs: [biome overhaul design](2026-10-25-biome-overhaul-design.md) (ecology and process; this document is
its art-direction and traversal companion, not a replacement), [engine audit](../../reviews/2026-11-26-engine-audit.md),
`.claude/rules/architecture.md`, `tools/axiom-dev/CODING_TOOLS.md`, `EVIDENCE_LOOP.md`, `IMPROVE_LOOP.md`.

## 1. Intent

The owner wants every biome to feel like a Zelda region: one look you recognise from a distance, one mood, one
challenge that slows you and one opportunity that moves you. References: Twilight Princess (one renderer, strong
per-region grade and light), Skyward Sword and Breath of the Wild (updrafts, thermals, gliding, heat and cold
gear), Ocarina of Time (each region tests one verb), Rayman Origins (wind you can see and ride), Portal
(launch pads with a readable arc).

The owner also wants the work to be carried, as far as is safe, by the project's own agent tooling: agents that
measure, propose, try and keep only what a verifier accepts.

### Goals

1. Recognisable at 500 m: each biome family has a distinct palette, light, air and silhouette, measured from
   fixed captures, not asserted.
2. Each biome teaches one movement verb: one limiter and one opportunity, both with a tell the player can read
   before it matters.
3. Gliding is a reason to climb: terrain-driven lift (ridge lift and thermals) makes height worth gaining, and
   the air that carries you is visible.
4. Every feature ships with its oracle: a number or a capture pair an agent can produce without the owner,
   written before the code.
5. Tuning runs unattended inside fixed bounds: look and feel dials live in content tables and an agent loop
   adjusts them, keeping a change only when the verifier and the owner's recorded preferences agree.

### Non-goals

- A separate renderer or art style per biome. One renderer with a per-biome identity profile (§4).
- New far-field representations, new chunk stores or new cellular engines (architecture rules).
- Story, lore or named characters for biomes (owner-only).
- Replacing the ecology and process design of 2026-10-25.

### Anti-goals (failure even if it works)

- Posterised or quantised colour, or blown highlights to make a biome "pop" (owner rule; `look-measures.py`).
- Hue-shifted sky or clouds as a biome signature (owner rule from the 2026-11-26 sky references).
- A limiter that kills without a tell, or a blocker with no route around it.
- Agents landing visual changes the owner never saw, or a loop that reports "improved" from source alone.
- A second implementation of something that exists (wind, bounce, grip, ambience profile).

## 2. What exists today (evidence, 2026-11-30)

| Concept | Where | State |
|---|---|---|
| Per-biome look profile: tint, mist, motes, drift, sparkle, vitality | `crates/app/src/world/ambience.rs` `biome_place` | Live, blended over five samples. **Hard-coded in Rust** (violates "content tables in assets"). |
| Ground wind, closed form, lockstep-safe | `world/weather.rs` `wind_at` | Live. Positional gusts, planet flow, storms. |
| Updraft | `world/weather.rs` `updraft_at` | Tornado cores only. No terrain or thermal lift. |
| Glider flight model | `player/glide.rs` | Live; best glide about 7, sink about 1.7 m/s at trim. Reads `glide.wind` (incl. vertical). |
| Wind push on walkers | `player/glide.rs` `wind_push` | Live above `push_min_ms` (9 m/s). A 3 to 5 m/s updraft never lifts a walker. |
| Slime-boot bounce, wall rebound, pumped hops | `player/traversal.rs` `bounce`, `wall_bounce` | Gear only. No bouncy world surface. |
| Block restitution | `assets/materials.ron` `physics.restitution` | Read by rigid contacts only. Mushroom caps are 0.02. |
| Footing | `player.rs` (`Ice` grip 0.08, `Mud` speed 0.62) | Hard-coded by block id. |
| Giant mushroom caps | `RedCap`, `AmberCap`, `GlowCap`, `UmberCap` | Generated in fungal groves, Amberroot, Nether hollows, dungeon warrens. |
| Near weather strokes | `mesh/models/precipitation.rs` + `world_shader.wgsl` kind 40, tag 7 | Live; hashed fixed world tiles, coverage dither, environment-lit. Reusable for wind strokes. |
| Body heat or cold | none | No system. Sandbox cell temperature exists (`fire_style::temperature_at`). |

Dev tools that already measure part of this: `engine-cli` (live ops: `weather-set`, `frame-style`, `sky`,
`scenario`, `request`), `exploration-review-cli.mjs` (walks worlds with player physics), `scripts/look_check.py`
and `swarm-look.mjs` (fixed-scene still captures, "did the picture move"), `look-measures.py` (exposure,
banding, sky hue as numbers), `frame-compare.mjs` / `scripts/frame_bench.py` / `perf-calibrate.mjs` (frame
time), `--terrain-survey` (nearest column per biome), `--benchmark-horizon-sweep` with periodic frames
(camera route), `improve-cli.mjs` (rule-backed chores with a ledger), `swarm-design.mjs` (design lead),
`second-opinion-cli.mjs` (read-only Gemini review), `biome-studio.mjs` (biomes.ron editor).

How tables load (checked 2026-11-30): `climate.ron` and `materials.ron` are compiled in (`include_str!`,
`crates/content/src/climate.rs:6`, `crates/content/src/lib.rs:365`), parsed once, and a parse error panics.
`materials.ron` has a validated hot reload in debug builds only (`lib.rs` `poll_material_reload`, keeps the last
good table). `engine_content::resolve_table` already layers a table from disk directories over the built-in
text and returns an FNV hash per layer (`PackSet`); data packs use it for recipes. Multiplayer joins require the
same executable digest (`multiplayer.rs` `executable_digest`); the pack hash is recorded beside a save but not
compared at join. So anything that changes replicated movement must be identical in every peer's binary.

Lessons the plan has to respect (memory notes 2026-11-28 and 2026-11-29): swarm rows report "landed, compiles,
not run", and four of six planet-lab rows needed fixes once run. A model cannot rule on the look; the owner
does.

## 3. Approaches considered

**Identity**

- A. Distinct art style or shader per biome. Rejected: breaks the authored visual direction, multiplies shader
  cost and contracts, and Zelda itself does not do it.
- B. **One renderer, a per-biome identity profile in a content table** (tint, air, motes, mist, sparkle, lift
  multiplier; a grade only after its own design), blended spatially as today. *Chosen.* Extends `biome_place`; moving it to RON is
  also the precondition for safe autonomous tuning.
- C. Per-biome 3D LUT in post. Rejected for now: a second grading path beside the lighting grade, and LUTs
  quantise unless large.

**Autonomy**

- A. Swarm writes engine code per biome feature. Rejected as the default: the evidence says landed rows are
  often wrong when run, and look changes need the owner.
- B. **Two lanes: an unattended parameter lane (content dials only, verifier-gated keep or revert) and an
  attended code lane (rows with written oracles, built by the swarm, proven by running, viewed by the owner).**
  *Chosen.*
- C. Human-only. Rejected: the owner asked for agentic integration, and dial tuning is where agents are
  reliable.

## 4. The identity profile

One row per profile in a new table, `assets/biome_identity.ron` *(my call; name open)*, replacing the Rust
match in `biome_place`. A row lists the biomes it covers, as the Rust match does today (`Alpine | Tundra`,
`Desert | Badlands`, `Ocean | Coast | LastShore` share rows); Phase 1 moves the rows with identical values and
names, and splitting a shared row is a later, captured look change. Fields are today's plus `reads_as`:

```
(
  biomes: [Desert, Badlands],
  name: "Dry air",                                                              // player-visible; existing text
  reads_as: "pale gold dunes, hard noon light, blue-white shadow, heat haze",   // art-bible line; never shown in game
  vitality: 0.28,
  motes: (0.0, 0.0, 0.0, 0.0), drift: (0.0, 0.0, 0.0, 0.65),
  tint: (1.06, 1.01, 0.93), mist: 0.05, sparkles: 0.0,
  thermal: 1.0,                                                                  // lift multiplier, §6.1 (Phase 2)
)
```

Rules: every numeric field has a hard range checked by a validator shared by the built-in load and the dev
layer (the `parse_material_table` pattern); a bad dev-layer row is rejected with a message and the last good
table stays. The built-in table must validate or the build's content test fails. The blend over five samples
stays for presentation.

A grade (saturation, shadow tint, contrast per biome) is deliberately not in this schema: nothing consumes it
today, and adding it is a renderer change with its own capture-proved design, not a data move. *(my call)*

Physics never reads this blend: the five-sample probe runs off the frame thread on wall-clock timing and is
presentation only. Lift reads the biome deterministically (§6.1). Footing reads the block, not the biome (§6.3).

## 5. Biome families

Each family names: what it reads as, its signature (the one thing you remember), the limiter and its tell, the
opportunity and its tell, and the air (motes, mist, wind). Numbers are first settings for the tuning lane.

| Family (enum) | Reads as | Signature | Limiter + tell | Opportunity + tell |
|---|---|---|---|---|
| Meadow | rolling green, flower colour bands, wind waves in grass | grass that shows the wind | none (the teaching biome) | gentle ridge lift on hills; pollen drifts show the wind line |
| Forest, RedwoodGrove | layered canopy, gold shafts through leaves | light shafts and deep shade | low visibility under canopy; tell: sound of the grove, darker ground | thermals in clearings at midday; rising leaf litter marks them |
| Rainforest, CycadMarsh | saturated green, wet sheen, mist bands | vertical layers, vines | mud and deep moss footing (speed 0.62 to 0.8); tell: dark glossy ground | climbing vines (existing climb) to canopy launch points |
| CloudForest | blue-green, cloud at ground level | walking inside cloud | mist hides drops; tell: drip sounds, mist density shown as motes | ridge lift on windward slopes, strong (cloud forms where air rises) |
| Taiga | dark spruce, cold blue shadow, low sun | snow-loaded silhouettes | deep snow footing (speed 0.8) | frozen streams as slides (existing slide physics, ice grip) |
| Tundra | white and grey-green, huge sky | flatness and wind | cold (phase 3); whiteout; tell: wind pitch rising, far terrain fading | ice slopes for long slides |
| Alpine | bright rock, snow, crisp air | the summit view | scree footing on steep slopes, gale push on ridges; tell: gusts flatten grass, streaks thicken | strongest ridge lift; the best launch points in the world |
| Desert | pale gold, hard noon light, blue shadow | heat haze over dunes | heat at noon (phase 3); loose sand (speed 0.85); tell: haze, warm tint | strongest thermals (noon), dust devils mark the cores |
| Badlands | banded red and cream rock, mesas | layered cliffs | broken ground, cliffs | **wind rivers**: canyons channel wind into glide corridors; visible streaks along them |
| Savanna | gold grass, flat-topped trees, long light | silhouettes at golden hour | tall grass hides threats (existing perception) | thermals over bare patches; circling birds mark them *(art asset: later)* |
| Heathland | purple heather, low cloud | wind-flattened shrubs | gale push in exposed ground | steady ridge lift along moors |
| Marsh, Fen | grey-green water, reeds, ground mist | mist sitting on water | bog footing (speed 0.6), mist | flat calm glides at dusk; fireflies (existing motes) mark dry paths |
| Coast, Ocean, LastShore | blue-green water, white surf, salt air | surf and sea wind | none at shore | sea-breeze ridge lift on sea cliffs (onshore wind) |
| FungalGrove | violet shade, glowing caps, spores | giant caps you bounce on | spore haze limits view | **cap bounce** (restitution); spores puff on landing as the tell |
| OvergrownGardens | flower colour, ruins | petals in the air | thorn scrub (damage when sprinting through) *(my call)* | none extra |
| VolcanicField | black rock, ember glow, ash air | vents and embers | heat near vents (phase 3), hot ground | **steam vent columns**: strong local lift, visible steam |
| LostPlateau, KarstUpland | tall towers, sinkholes, isolation | stone towers | cliffs isolate the top | tower tops are launch points; updraft on the windward face |

Design rule: a limiter always sits next to its counter. Heat sits under thermals (fly above it). Sand sits
beside dune crests with ridge lift. Bog sits beside calm dusk air for gliding over it.

## 6. Systems (each extends an existing one)

### 6.1 Terrain lift (beside `updraft_at`)

`updraft_at(day, planet, xz)` has no height and no world, so terrain lift is a sibling term added in
`glide::weather_wind(world, day, pos)`, which has both. It is closed form, pure in `(world config, day clock,
position)`, so every peer computes the same value and nothing is saved:

- It reads **generated** terrain only (`terrain_height` through `generation_cache`), never player edits.
  Buildings and dug pits do not make lift. This keeps the term cheap and identical on every peer *(my call)*.
- It reads the biome deterministically with `landscape::sample(cfg, x, z).biome` (plus `pocket_biome`, as the
  probe does) at the **thermal cell's core**, one lookup per cell, cached. It never uses the presentation blend.
- Height above ground and "up" follow the world frame. On flat worlds (Hills, Ridged) up is +y. On the planet
  the player flies in a radial frame (`player/radial.rs`), so up is the radial direction and the slope comes from
  the chart. Phase 2 ships in the world type of the owner's first-hour valley first (§10).

Terms:

- **Ridge lift**: horizontal wind times the terrain slope facing it, decaying with height above ground:
  `w_ridge = max(0, wind · ∇h) * ridge_gain * exp(-agl / ridge_decay_m)`. Gradient from four cached column
  heights 8 m apart (columns already come from `generation_cache`).
- **Thermals**: a fixed lattice of cells (about 160 m). Each cell hashes one core position and radius (25 to
  40 m). Strength scales with the profile's `thermal` multiplier, sun elevation from the day clock, and a breathing cycle with a
  hashed phase (minutes, from the day clock, never wall time). Profile: Gaussian core with a weak sink ring.
  Fades above `thermal_top_m` above ground.
- **Vent columns** (VolcanicField): same thermal shape, anchored to vent blocks, no sun term. One lift
  implementation; vents are a source, not a system.

Dials in `assets/climate.ron` `ground.lift` *(my call)*: `ridge_gain`, `ridge_decay_m`, `thermal_ms`,
`thermal_cell_m`, `thermal_top_m`, `vent_ms`. First settings: thermal 3.5 m/s, ridge gain 0.6, decay 60 m.
Glider sink is about 1.7 m/s, so a thermal climbs at about 1.5 to 2 m/s: noticeable, not a lift.

Cost: lift is sampled once per fixed step per player. Cache the gradient and biome per 16 m cell in a small
bounded map; the worst case is four cached column reads per step.

### 6.2 Visible air (extends near weather strokes)

`mesh/models/air_strokes.rs` *(my call)*, built like `precipitation.rs`: hashed fixed world tiles drifting
with `glide.drift_m`, strokes drawn as quads with the existing kind 40 / tag 7 weather shading (no shader or
vertex ABI change). Two stroke kinds:

- **Wind lines**: long, thin, slightly curling strokes along the local wind where wind exceeds a threshold
  scaled by biome; chained segments with interior UV 0 so joints do not bead; coverage tapered at both ends.
- **Lift spirals**: strokes rising and turning inside thermal and vent cores where lift exceeds about 1 m/s.

Budget: a fixed stroke cap per frame (start 400), inside the scene-model budget; strokes fade within 24 m.

### 6.3 Footing (data, replaces two hard-coded ids)

Each block's walking speed, grip and bounce come from one player-movement field in the material table, a
`footing: (speed, grip, bounce)` beside `physics` *(my call)*, defaulting to `(1.0, 1.0, 0.0)`. `Ice` (grip 0.08)
and `Mud` (speed 0.62) move from `player.rs` into data with identical values; snow, sand, scree, bog and deep
moss get rows. Footing reads the block underfoot only, never the biome, so the same block behaves the same
everywhere. One implementation, no special cases. The table is built in, so every peer's exe agrees.

### 6.4 Bounce surfaces (footing, extends `traversal::bounce`)

`traversal::bounce` today returns at once without slime boots. It changes to take the larger of the boots'
keep and the block's `footing.bounce`: `keep = max(slime_boots ? BOUNCE_KEEP : 0, footing.bounce)`, returning
early only when both are zero. A landing on a surface with bounce above 0.5 deals no fall damage (both
fall-damage sites in `player.rs` check it, as they check the boots today). Caps get bounce 0.85 *(my call)*.
Sneak still settles; a pumped jump still climbs.

Bounce is a player field, not `physics.restitution`, on purpose: rigid contacts combine restitution as the
square root of both materials' values, clamped to 0.8 (`simulation/rigid/contact.rs`), so raising cap
restitution would barely change thrown items while touching every rigid body. Whether debris should bounce on
caps is a separate, optional choice.

A Portal-style aimed pad is left out: it needs a direction, which is a new block state (save format), and caps
cover the verb.

### 6.5 Thermal comfort (phase 3, the one new system)

One body-temperature value for heat and cold, driven by sun, shade, wind, water and the sandbox cell
temperature, with gear and brews as resistances (`assets/brewing.ron` exists). Effects scale in stages
(stamina regen, then slow, then damage), always after a visible and audible tell. Needs a save field, a HUD
element and an owner decision on the rules, so it waits for the freeze to lift and gets its own design.

## 7. The autonomous improvement loop

### 7.1 Principles (current agentic practice, matched to this project's history)

- **Oracle before change** (eval-driven development): each work item states its measurement and pass rule
  first. No oracle, no row.
- **Keep or revert against a fixed budget** (the "autoresearch" pattern): an agent edits, runs one
  fixed-budget experiment, compares with the recorded baseline, keeps only a strict improvement with no guard
  regressing, and logs the attempt either way.
- **Search over parameters, not code, when unattended** (evolutionary search with automatic evaluators, in
  the spirit of AlphaEvolve, bounded to dials): the search space is the identity and lift tables with hard ranges.
- **Critic calibrated on the owner** (model-as-judge with a rubric): a vision model scores capture pairs
  against the `reads_as` line, but its verdicts gate nothing until its agreement with recorded owner verdicts
  is measured and high enough.
- **Bots play before people** (automated playtesting): scripted agents run traversal routes with real player
  physics and report time, height gained, falls and stalls.
- **Different vendor reviews** (cross-model verification): Gemini reads diffs read-only via
  `second-opinion-cli`; Claude writes.
- **Memory of attempts** (reflection ledger): every attempt, verdict and reason is appended to a ledger, so
  nothing is retried blindly, and lessons become notes or skills.

### 7.2 Lane P: parameters, unattended

Scope: `assets/biome_identity.ron`, `assets/climate.ron` `ground.lift` and the `footing` fields only. No Rust,
no WGSL, no other table.

Mechanism. Shipped play keeps every table built in. Tuning runs use a **dev layer**: a directory of candidate
tables passed to a capture or benchmark run by one CLI flag *(my call: `--dev-tables=<dir>`)*, parsed once at
startup and loaded through the existing `resolve_table` with the shared validators. A run with a dev layer is
solo only: online hosting and joining refuse it, because joins compare the exe digest, not tables. A kept change
is not live for players until a person commits the candidate rows into `assets/`; the next build carries them
and the exe digest covers them for every peer. A release-fast exe can therefore run the whole loop with no
rebuild, and a dev layer can never desync a session.

Loop (one iteration, about 4 minutes):

1. Pick one biome and one objective from the queue (for example "Desert reads as warmer than Savanna at noon
   without raising clipped pixels").
2. Propose one change within the field's range (a model may propose; a seeded random step is the fallback).
3. Run the fixed experiment: identity captures (§7.4) for that biome and its two nearest neighbours, plus the
   relevant traversal route (§7.5) when a lift dial changed.
4. Score: objective delta, guards (`look-measures.py` exposure and banding, sky hue shift under 2 degrees,
   frame time within 2 % via `frame-compare.mjs`, neighbour distinctness not reduced).
5. Keep or revert the change in the dev layer; append to `target/axiom-dev/identity-ledger.jsonl` with images
   and numbers.
6. Every N kept changes, build an owner contact sheet (before and after per biome, three times of day). The
   owner's yes or no per pair is recorded and becomes the critic's calibration set.

Stops: a usage-governor pause (existing), three reverts in a row on one objective, or any guard failure that is
not explained by the change (a contended run is marked and discarded, as `perf-calibrate` does).

Why this is safe unattended: the loop writes only to its dev-layer directory, every value passes the same
validator as the built-in table, dev-layer runs are solo, nothing is saved into worlds, and nothing reaches
players until the owner has seen the contact sheet and a person commits the rows.

### 7.3 Lane C: code, attended

Rows for §6 systems go through the existing swarm with three additions:

- Each row carries its oracle from §7.4 or §7.5 in machine form; `swarm-proof` runs it, so a row cannot reach
  "landed" on compile alone.
- Any row touching drawn output gets an automatic `swarm-look` capture pair and goes to the owner queue; the
  model does not rule on the look.
- Determinism-sensitive rows (lift, bounce) get a `second-opinion-cli review` before landing.

The design lead (`swarm-design.mjs`) gets this document as the binding design for these rows, so it stops
re-deciding them.

### 7.4 Identity bench (new, built on existing capture paths)

- **Poses**: per biome family, one landmark pose and one open-turf pose from `--terrain-survey` on two fixed
  seeds, stored as a pose table *(my call: `tools/axiom-dev/scenarios/identity-poses.json`)*.
- **Conditions**: noon clear, golden hour, overcast (dev op `weather_set`, `frame-style hud=off hands=off`).
- **Measures** per capture (extend `look-measures.py`, keep it read-only on images): mean ground and sky Lab
  colour, chroma, value range, a silhouette signature (edge density in the top third), plus the existing
  exposure, banding and hue rules.
- **Identity score**: pairwise Lab distance between biome means under the same condition. The target is that
  every pair of neighbouring families differs by a minimum distance (first setting ΔE 12) and that no biome
  breaks a hard picture rule. This turns "unique visual identity" into a number an agent can push.
- **Output**: JSON per run plus a contact sheet PNG. Runs on a copied exe, never the shared target (memory:
  scratch build aliasing).

### 7.5 Traversal lab (extends `exploration-review-cli` and headless player physics)

Scripted routes with normal player physics, headless where possible (`headless.rs` already sets
`glide.wind` from `weather_wind`):

- **Glide routes**: launch from a surveyed ridge or tower, fly a fixed heading, then circle when lift is
  detected. Report height gained, distance, time aloft. Pass rule examples: Alpine ridge gains at least 40 m;
  Desert noon thermal climbs at least 1 m/s; Meadow never exceeds 1 m/s of lift (the teaching biome stays gentle).
- **Bounce route**: drop onto a cap from 10 m. Expect a rebound of at least 70 % height and no damage; with
  sneak, no rebound.
- **Footing route**: walk 50 m across each footing block. Measured speed must match the table within 5 %.
- **Stall and boredom detectors**: no progress for 20 s, or no landmark in view for 60 s on a survey walk.
  Reported, not failed.

Bots are lockstep-deterministic, so the same route and seed give the same numbers; a changed number is a
real change.

### 7.6 Where the loop plugs in

| Existing tool | New use |
|---|---|
| `improve-cli.mjs` rules | Rule: a biome row whose `reads_as` is empty, or a footing or lift value read in Rust instead of the table |
| `swarm-feeder` | Feeds Lane C rows only with an oracle attached; refuses identity-only rows (Lane P owns them) |
| `swarm-look` / `look_check.py` | Unchanged; adds identity poses to its fixed scenes |
| `engine-cli` | Live tuning of presentation rows in a solo dev session: reload the dev layer and re-capture without restart *(Phase 1 reload op; movement rows reload only between runs; my call)* |
| Dev panel | One "Identity" tab: contact sheet, owner yes or no buttons that write the verdict ledger |
| Memory and skills | A `biome-identity` skill with the bench and lab commands once they exist |

## 8. Phasing

The owner's next step is a one-page game definition and one played hour in one valley. This plan follows it.

- **Phase 0 (freeze-compatible, tools only, no `crates/` change)**: the identity bench, built only on flags and
  ops that exist today (`--terrain-survey`, `--benchmark-terrain-camera`, `--benchmark-review-time`, engine-cli
  `weather-set`, `frame-style`, `look-measures.py`). Traversal baselines limited to what existing ops can drive:
  walking speed per footing block, a slime-boot drop, and glider sink rate in still air (lift is zero today,
  which is itself the baseline). Glide-route control ("circle when lift is detected") needs a headless input op
  and comes with Phase 2. Output: the first identity score and a contact sheet of the owner's valley and of every
  family, as evidence for the owner's top-5 list. Nothing in the game changes.
- **Phase 1 (after the freeze lifts; data first)**: move `biome_place` into `biome_identity.ron` with
  identical values and names (capture proves zero picture change); move `Ice` and `Mud` into the `footing`
  field with identical values; add the shared validators and the `--dev-tables` layer; turn on Lane P for
  presentation rows.
- **Phase 2**: terrain lift and visible air (§6.1, §6.2), cap bounce (§6.4), with Lane C oracles. Tune with
  Lane P.
- **Phase 3**: thermal comfort (§6.5) after its own owner-approved design.

The first valley should contain one of each verb in miniature: a ridge with lift and visible streaks, a
cluster of caps to bounce on, and a stretch of footing with a way around it.

## 9. Constraints

- Lift, bounce and footing change player motion, which is replicated: pure functions of world config, day
  clock and position only; no wall time, no hash-order iteration.
- No save-format change in phases 0 to 2. Phase 3 needs one, with a migration.
- No new generator gate in phases 0 to 2 (caps, vents and terrain already exist). If landmark placement is
  added later it claims a gate in `docs/worldgen/GENERATOR_GATES.md` first.
- Weather strokes draw in the main pass, not the depth prepass, so their coverage discard is safe. Any new
  discard on chunk geometry must stay out of the prepass (2026-11-30 black fade-in finding).
- Content in `assets/*.ron`, built in for play; ranges enforced by one validator per table; the only new
  configuration is the startup `--dev-tables` flag, refused online; no new `env::var`.
- Captures use a copied exe and a separate target dir; copy the owner's perf logs before any exe run.

## 10. Left to the owner

1. Whether Phase 0 tools may be built during the freeze (they touch only `tools/` and `scripts/`).
2. Which world type the first-hour valley is in (planet or Hills). Terrain lift ships there first; the planet's
   radial frame is the larger job.
3. The `reads_as` line for each family (the art bible the critic reads); the table in §5 is a draft.
4. The minimum identity distance and whether golden hour or noon is the reference condition.
5. Whether thorn scrub and scree are wanted as limiters, and whether debris should also bounce on caps.
6. Thermal comfort rules and gear (Phase 3), and whether a per-biome grade is wanted (a renderer change).
7. Names of anything a player will see.

## 11. Left to the builder

Stroke shapes and counts, cache sizes, the exact lattice hash, ledger formats, and which seeds the bench uses,
within the budgets and rules above.

## 12. Phase 0 findings (2026-11-30, first bench run)

Tool: `scripts/identity_bench.py` (registered as `identity-bench` in `tools/axiom-dev/tool-capabilities.mjs`).
Hills world, seed 2738958700, current generator, release-fast exe of 2026-11-29 23:54. 21 biomes. Ground pose
(6 m) at noon, golden hour and overcast, and vista pose (30 m up) at noon. State and images:
`target/axiom-dev/identity/2738958700/` (`sheet-ground.png`, `sheet-vista.png`, `measures-*.json`).

Numbers (ground-colour distance to the nearest other biome, CIE76; target from §7.4 is at least 12):

| Pose, condition | Median nearest distance | Biomes under 12 (of 21) | Closest pair |
|---|---|---|---|
| vista, noon | 5.5 | 13 | Alpine peaks / Temperate forest 2.9 |
| ground, noon | 7.1 | 13 | Desert / Tundra 1.3 |
| ground, golden | 3.4 | 15 | Desert / Tundra 0.8 |
| ground, overcast | 3.9 | 13 | Rainforest / Taiga 1.3 |

No hard picture rule broke in any still (exposure, banding).

What the pictures show:

- Most land biomes share one grass green, one sand tan and the same broadleaf and conifer forms. Desert,
  Tundra, Meadow, Savanna, Highland heath and Badlands read as one grassland with sand patches.
- Tundra (temperature 0.29) is green grassland with broadleaf trees: no snow, frost, low shrubs or pale sky.
- Badlands is tan sand hills with grass strips: no banded red and cream rock, no mesa silhouettes.
- Volcanic field has one signature, a black basalt sheet, inside bright grass and leafy bushes: no ash air,
  embers or vents.
- Alpine peaks and the Volcanic field pose are dominated by built structures (towers, a ruin), so a site, not
  the biome, carries the view.
- Golden hour separates biomes less than noon (median 3.4 against 7.1): low warm light pulls every biome toward
  the same warm tone, so per-biome air and tint (§4) do not survive it.
- The per-biome air profile (tint, mist, motes) is not visible at vista scale in any still.

Limits of this run, to fix before the numbers are trusted further:

- Pose bias: the survey's turf points are grass-surfaced by definition, and its nearest points sit on the biome
  edge closest to the origin. Both pull views toward grass and borders. Fix (needs an engine change, after the
  freeze): the survey prints one interior point per biome, the column with the most same-biome neighbours.
- Ground poses are blocked by canopy for six forest biomes and underwater for Ocean; the vista pose fixes
  this, so vista is now the default.
- Ground colour is one median per still; it ignores silhouette, sky and air. It measures the floor palette,
  which is the largest gap today, and only that.
- Hills world only. The owner's own world is a planet; the bench needs a planet survey before it covers it.

Reading for the owner's top-5 list: the strongest single identity gain available is a per-biome ground and
foliage palette (grass, sand and leaf tints), not the air or grade. That is presentation data in the material
and foliage path, measurable by this bench before and after.
