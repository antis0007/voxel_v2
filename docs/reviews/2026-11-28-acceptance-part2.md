# Acceptance lines: Geosystems hazards and part II (spec lines 639 to 1108)

Source: `docs/superpowers/specs/2026-11-26-geosystems-program-design.md`. Project number is from its "Projects and order" table (line 1385). Numbered design calls in range: 29-38 (hazards), 55-66 (Part II weather, water, climate), 67-76 (hydrologic cycle). Findings 1-20 and rules A-E are not calls and have no row. 32 rows.

Tools: PL = planet_lab layer, PLR = planet_lab climate report, HS = headless scenario, CAP = named capture pose, BENCH = bench, EYES = owner eyes. "needs P<n>" means no tool exists yet and project n must build it (P1 evidence tools adds soil/texture/moisture/etc. layers and the climate report; calls 75 and rule E). Calls 38 and 66 are marked proposed default (spec lines 718 and 965).

| Call | Project | What an observer checks (pass/fail) | Tool |
| --- | --- | --- | --- |
| 29 | 7 | Same seed, place and clock: dry-fuel value and far-fire ellipse axes are identical on two runs; ellipse long axis is within 20 degrees of wind bearing and stops at water; burned site shows black trunks and no canopy | HS, needs P7 |
| 30 | 7 | Quake schedule from fault reservoirs: two runs give the same event list; a slope above the stated angle fails and flat ground does not; shaking at 2x distance is lower | HS, needs P7 |
| 31 | 7 | Counted lava loop: two runs with different frame times give the same lava cell count after N steps; arc ash thickness is lower at 2x distance downwind than at 1x | HS, needs P0 (budget fix) and P7 |
| 32 | 7 | Flood stage after a catalogue storm rises to the floodplain layer height and falls after the stated days; tsunami arrival time grows with path depth; sea draws back before arrival | HS, needs P7 |
| 33 | 7 | Drought, heat wave, blizzard are read as weather record states: the same record fields show each state; no separate state object exists | HS, needs P2 and P7 |
| 34 | 6 | Crater count follows the stated size law: counts per size bin in the lab map within the stated tolerance; the largest has a central peak; each leaves a marker bed in a column | HS, needs P6 |
| 35 | 6 | Each mantle province has a plateau with columnar faces; a caldera chain follows the plate track and ends in one active caldera with hot springs | CAP, needs P6 |
| 36 | 6 | At lowest sea level in the stated range a named land bridge exists; at highest the valley is drowned; scabland channel has a dry fall | CAP, needs P6 |
| 37 | 6 | Mining a column down finds, in order, the ash, impact, till and fossil beds that the history lists for that site; bed depths match the dated record within one layer | HS, needs P6 |
| 38 | 7 | Proposed default: on at moderate rate. Sign precedes event by the stated days; with the world setting off, player builds take zero damage; default value reads "on" | HS, needs P7 |
| 55 | 5 | Dew point at the viewer from one saturation curve: relative humidity is 100 percent when temperature equals dew point; code has one curve | HS, needs P2 and P5 |
| 56 | 5 | Cloud base height equals the lifting condensation height from air state within 50 m; the planet-wide daily archetype is absent for planet worlds | HS, needs P5 |
| 57 | 5 | Fog at a valley floor on a clear calm night and none at noon at the same site; dew test true at dawn | CAP, needs P5 |
| 58 | 5 | Crossing a cold front: temperature drops by at least the stated degrees, humidity and wind direction change within the same minute | HS, needs P5 |
| 59 | 5 | Precipitation type table: thin layer gives drizzle, thunderhead gives showers, sub-zero ground with warm layer gives freezing rain; rate above zero with no cumulonimbus share | HS, needs P5 |
| 60 | 5 | One storm cell over its lifetime: temperature drops before the rain peak; lightning rate rises with cell depth then falls to zero at clearing | HS, needs P5 |
| 61 | 4 | Recent-rain store: wetness at a place after a catalogue storm equals the decaying sum within 1 percent; a patch on arrival starts at that value, not zero | HS, needs P4 |
| 62 | 4 | Snowpack depth after winter equals snowfall minus melt; two runs on different frame times give identical depth; no wall-clock slice in the scan | HS, needs P0 (counted budget) and P4 |
| 63 | 5 | Stage at a reach in spring exceeds late summer by the stated ratio; a storm over the catchment adds a delayed peak that grows with catchment size | HS, needs P5; PL flood-stage layer needs P1 |
| 64 | 5 | Water table depth is nonzero below terrain and zero at springs; a well dug to the table depth finds water; karst column drains with no table | HS, needs P5; PL layer needs P1 |
| 65 | 5 | Dry-summer coast, monsoon coast and even-rain coast with equal totals give three different classes in the lab map; no second classifier remains | PLR, needs P1 and P5 |
| 66 | none | Proposed default: scope statement only. Year-to-year variation exists from the slow oscillation; no drift within one session: annual mean equal at year 1 and year 20 of a run | HS, needs P5 |
| 67 | 4 | Rain on soil over N steps: infiltrated plus runoff plus interception equals rain; sweep visits N columns per step on any frame time | HS, needs P4 |
| 68 | 4 | Runoff film follows downslope heights, awake count returns to zero after rain stops; no water cells below the depth threshold | HS, needs P4 |
| 69 | 4 | Ledger residual reads exactly 0 microlitres after a rain, a drain and a dig; overlay line is red when nonzero | HS (ledger readout), needs P4 |
| 70 | 4 | Field capacity, wilting point and plant-available water shown as numbers; available equals field capacity minus wilting point for one soil | HS, needs P4 |
| 71 | 4 | Bare plot erodes more than a vegetated plot of equal slope in the same rain; each process term can be zeroed in data and its mass drops to zero | HS, needs P4 |
| 72 | 4 | Fan at a slope break, delta at a river mouth in a basin after the stated rain: deposit volume above zero and mass booked in the ledger | HS, needs P4 |
| 73 | 4 | Lysimeter reading: water in minus drained, evaporated, transpired equals weight change; one save version bump; old save loads with no station | HS, needs P4 |
| 74 | 4 | Budget lens numbers for one catchment sum to zero residual and match the ledger readout | CAP, needs P4 |
| 75 | 1 | Each named layer (soil class, water table depth, recharge, flood stage, wetness, erosion rate) draws and returns the same values twice | PL (new layers), needs P1 |
| 76 | 0 | Moon from orbit: no visible square tone tiles at the stated pose; edge of tone cell differs from neighbour by less than the stated step | CAP moon-orbit pose, needs P0 |
