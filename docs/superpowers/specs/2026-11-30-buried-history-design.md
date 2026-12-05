# Buried history: disasters, burial and readable archaeology

Status: proposal, 2026-11-30, awaiting owner approval. Owner asked for it
during the freeze, which overrides the freeze for this item. It is the
"simulate the building's life" stage of
`docs/superpowers/specs/2026-11-30-place-designer-design.md`, applied to
the whole world over deep and human time; it is not a separate history
model.

## Owner direction

Model ecological disasters over history (landslides, mudslides,
avalanches, floods) and let them shape generated structures. The
palimpsest civilisations of `docs/specs/GAME_BIBLE.md` become realistically
buried, and each world, dimension and seed has its own readable,
discoverable archaeological history.

## What exists (read 2026-11-30)

- `civilization/chronicle` (gate `CHRONICLE_GENERATOR`, Planet only, Living
  civilisation mode): two holds per 512 m cell, 1,000 years in 20-year
  steps, causes `Ordinary`, `Drought`, `Flood`, `Rockfall`; abandonment year.
  Inputs per site: slope, moisture, sediment, flood risk, scree, bedrock.
  The pre-254 loop in `civilization.rs` is the historical path for old
  worlds and stays.
- Burial is one storehouse per hold, `Burial::{Alluvium, Scree, Bedrock}`,
  at a fixed 7-9 m (`civilization.rs:72`). A SurveyCache there is the only
  find that prints real history (`world/containers.rs:191`).
- Anchor ruins have no age: damage is a seeded roll (`ruins/city.rs:584`,
  `tower.rs`), placed on the present surface (`ruins/survey.rs`).
- Mass wasting already shapes terrain in the bake (`planetary/slope_relief/
  debris.rs`, `move_talus`, epoch thaw slides, `geo/erosion.rs`) but
  records no events. `geo::Ground` gives slope, sediment, `deposit_m`,
  `scree_m`, `water_m`, permafrost per column.
- Legends (`assets/legends.ron`) are random draws; inscriptions
  (`world/adventure/chronicle.rs`) are fixed strings. Neither knows the world.
- Realms, Nether, Manyfold, Hills and Ridged have no history model.

## The idea

**Every structure was built on the ground of its day. Everything that
happened afterwards lies on top of it.** Burial is not a depth constant;
it is the sum of the world's recorded events and slow processes at that
spot since the structure was abandoned, minus what erosion took away.
Reading the ground (tells, exposures, layers) is reading the world's
history, and digging is how the player verifies it.

## Model

All of it is a pure function of seed, world type and site, cached per
region like civilisation plans. The far model is closed form: nothing
steps at play time.

### 1. Eras (the palimpsest)

Each world runs N eras (3-5 by default, from the planet recipe), oldest
first. An era has a culture (builders, materials, building grammar from
the place designer's job tables), a span, a start condition (climate stage
from `planetary/epochs.rs`, sea level) and an end cause drawn from the
same hazard record (a great flood, a slope failure season, an eruption, a
cold stage). Settlements and places of an era are sited by the existing
civilisation and place-designer code, on the era's ground, not today's.

### 2. Hazard record

Per region and era, events from terrain susceptibility, Poisson draws
from positional hashes (deterministic, no stepping):

| Event | Susceptibility from | Footprint | Deposit |
| --- | --- | --- | --- |
| Rockfall | cliff height, fracture damage (`geo/history`) | cone below the face | blocky talus |
| Landslide (deep, rotational) | slope, saturation, weak beds (`geo/strata`) | scarp + toe lobe | displaced block, tilted intact |
| Debris flow / mudslide | steep channel, rain, loose sediment | path down the drainage line, fan at the mouth | matrix-rich diamicton, fills rooms |
| Snow avalanche | slope 28-45°, snow climate, cold stages | path down the fall line, runout cone | boulders and broken timber; snow melts out |
| River flood | flood risk, floodplain | channel corridor | laminated silt over everything low |
| Lahar / ashfall | volcano distance (planet volcanism) | valley-filling flow; ash blanket by wind | grey sand, layered ash |
| Dune advance | drylands sand supply (`geo/drylands`) | downwind band | wind-bedded sand |

An event has a year, a source, a runout path (steepest descent on the
era's terrain, reusing drainage routing) and a thickness profile along
it. Structures inside a footprint get the event's damage mode: a mudslide
fills rooms and leaves walls standing; a landslide carries a building
downslope and tilts it; an avalanche crushes roofs and strips the upslope
side; a flood buries low courses in silt.

### 3. Burial field

At any column: `cover(t) = Σ deposits of events after t + rate × (now - t)
- erosion × (now - t)`, where `rate` comes from `Ground.sediment` /
`deposit_m` and erosion from `geo/history` (hillslope net, fluvial
incision) or the planet bake. Positive cover buries; negative cover means
the old ground stood higher and the structure is truncated or gone, with
only its foundations or a scatter left. A structure of era `e` is built at
`paleosurface = surface - cover(abandoned_e)` and sampled through the
layers above it.

### 4. Making it readable

- **Tells from afar** (BotW lure): a mound with a straight edge, a wall top
  in a meadow, a chimney through talus, a tilted tower on a slide toe.
- **Exposures**: where a river, road, cliff or the player's own digging
  cuts the ground, layers show as bands of their deposit material, with
  a wall, floor or hearth caught in them. Layers are dated by order and by
  the era's goods found in them.
- **Finds per layer**: goods carry their era and event (a ledger page
  from the year of the flood, a tool of the second culture). The codex
  builds the world's own timeline from finds, replacing random legend
  draws for that world.
- **One record for all text**: chronicle, lectern lines, inscriptions and
  codex read the same event record, so nothing contradicts the ground.

### 5. Dimensions

| World | Processes | Notes |
| --- | --- | --- |
| Planet | all of the above | first target; has the bake and chronicle |
| Hills, Ridged | same, from `geo/history` and `geo/erosion` | needs the chronicle enabled off-planet |
| Moon | impact ejecta, regolith gardening, micrometeorite cover | no water; one dead culture's outpost |
| Nether / hell realms | lava flows, ash, collapse of undermined vaults | burial is rock, not soil |
| Manyfold, Hall, other realms | per-realm process table | designed with each realm's lore |

Each world type supplies its own process table and era count; the record,
burial field and readability layer are shared code.

## What it replaces

- `Burial` fixed depths and the three-way choice (new worlds only).
- Seeded "age" damage rolls on ruins, for new worlds: damage comes from
  the events that reached the structure.
- Random legend draws, for worlds that have a record.
Old worlds keep generating exactly as before; every change is behind gate
737 (claimed in `docs/worldgen/GENERATOR_GATES.md` with the first slice).

## Slices

| Slice | Content | Proof |
| --- | --- | --- |
| H1 | Hazard record + burial field, headless, Planet: example binary prints events per region and a burial map | census over seeds: event mix by landform matches susceptibility; burial deepest in valleys and fans, negative on ridges |
| H2 | Holds of the existing chronicle built at their paleosurface and buried by real deposits (replaces fixed depths), gate 737 | in-game capture of a buried hold, a truncated one and an exposure; owner looks |
| H3 | Tells and exposures; finds dated by layer; SurveyCache text from the record | capture from 200 m (tell visible) and at the cut |
| H4 | Eras: 3+ cultures stacked, oldest deepest | section capture through a valley fill |
| H5 | Hills/Ridged, then Moon and Nether process tables | per-world captures |

## Status (2026-11-30)

- Owner: start H1 now, Planet first.
- H1 built: `crates/worldgen/src/burial.rs`, `examples/burial_census.rs`.
  Seed 2738958700, 49 regions around (4850, 4350): over 12,000 years 224
  debris flows, 113 rockfalls, 97 landslides, 21 floods, no avalanches (warm
  region). Mean cover: valley floor 6.5 m, flat upland 0.36 m, hillside
  0.14 m, steep -0.13 m (eroding). Record cost 94 ms per region after the
  planet solve. Lobes come out rounder than real fans; tune with captures.
- H2 wired under gate 737 (dormant until captured): holds' storehouses
  buried by `column_summary`, deposits layered above, roofless when eroded,
  survey-cache text lists the layers. Holds sit on safe flat ground, so most
  storehouses are 0-2 m down; deep burial waits for H4 sites.
- Capture trap: benchmark runs shorten the planet history to 20 Myr unless
  `VOXEL_HISTORY_MYR=720` is set, so coordinates from a full-history census
  land on a different planet.

## Owner decisions

1. Confirm this overrides the freeze, and its priority against the
   first-hour playtest fixes.
2. First world type: Planet (has the chronicle) or Hills (where most
   first-hour play happens).
3. Number of eras by default (3-5).
4. Player-visible names of cultures, eras and events need approval
   (UI_RULES).
