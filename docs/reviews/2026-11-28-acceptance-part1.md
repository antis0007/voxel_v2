# Acceptance lines: Geosystems chapter 1 and part I (spec lines 53 to 638)

Source: `docs/superpowers/specs/2026-11-26-geosystems-program-design.md`. Project number is the row in its "Order" table (lines 727-742); "none" means the Order table does not list the call, so the program lead must assign it before it is built. Chapter 1 calls are written "C1.n"; part I calls keep their own number. Calls 29-38 (hazards, line 639 on) are out of range. 49 rows.

Tools: PL = planet_lab layer, PLR = planet_lab climate report, HS = headless scenario, CAP = named capture pose, BENCH = bench, EYES = owner eyes. "needs P<n>" means no tool exists yet and project n must build it.

| Call | Project | What an observer checks (pass/fail) | Tool |
| --- | --- | --- | --- |
| C1.1 | 10 | Layer registry: every layer name in the call returns a value at 5 fixed body-space points; two runs give identical bits | HS, needs P10 |
| C1.2 | 10 | Composite suitability is 0 on open water and on slope above the stated mask; elsewhere within 0..1 | PL layers wet, slope, height |
| C1.3 | 10 | Settlement sites with the old roll removed: same seed gives same site list twice; every site has suitability above the stated floor | HS, needs P10 |
| C1.4 | 10 | Planet lab draws each registry layer; layer names match the registry list exactly | PL (all layers) |
| C1.5 | none | Cube-sphere chart is the only projection: no second projection constant in the tree | EYES (code search) |
| 1 | 1 | Sun direction, day length, twilight length and climate read one rail value: change the rail year once, all four change together | HS, needs P1 |
| 2 | 3 | Sky colour has no authored grade: with air state fixed, two weather days give the same sky except through cloud and aerosol | CAP, needs P3 |
| 3 | 7 | Climate has the added controls; annual map and coldest-period map agree with the runtime within the stated tolerance | PL temp-annual, temp-cold |
| 4 | 7 | Ocean gyre sense per basin: clockwise north of the equator, anticlockwise south, in the lab map | PLR, needs P7 |
| 5 | 6 | Wave height, period and direction vary with wind and fetch: lee shore smaller than windward | CAP, needs P6 |
| 6 | 6 | Surf breaks on a shallow shelf, not in deep water; band width grows with swell | CAP, needs P6 |
| 7 | 9 | Each spawn row has an envelope; no species spawns outside its temperature and wetness range | PL temp-annual, wet; needs P9 |
| 8 | 1 | One year length and one tilt: no second calendar constant; solstice noon height differs by the tilt angle | HS, needs P1 |
| 9 | 1 | Noon sun height equals 90 minus latitude plus declination within 0.5 degree | HS, needs P1 |
| 10 | 11 | Ground velocity at the equator equals spin rate times radius within 1 percent | HS, needs P11 |
| 11 | 4 | Local season is computed from place temperature, not date: tropics show less swing than mid latitudes | PL temp-range |
| 12 | 4 | Seasonal signs (colour, snow line, leaf) change between warm and cold period at one site | CAP, needs P4 |
| 13 | 5 | One wind source drives grass, trees and dust: direction agrees across the three | CAP, needs P5 |
| 14 | 5 | Grass tip bends more than base; gust front visibly crosses a field | CAP, needs P5 |
| 15 | 5 | Trunk, branch and leaf move at three distinct frequencies | CAP, needs P5 |
| 16 | 8 | Rain darkens ground and puddles form in hollows; both fade after rain stops | CAP, needs P8 |
| 17 | 8 | Dust, sand, snow and leaves drift along the wind direction | CAP, needs P8 |
| 18 | none | One air column: Rayleigh, aerosol and ozone heights read from `PlanetConstants`; no duplicate constant | EYES (code search) |
| 19 | none | Aerosol loading varies by source; two days differ without a dice roll | PLR, needs a project |
| 20 | none | Inversion lid: clear calm night shows haze below the lid height | CAP, needs a project |
| 21 | none | Cloud colour comes from transport only: grey at noon overcast matches the sun colour with no hue mix | CAP, needs a project |
| 22 | none | Tropopause height higher at equator than pole, by the stated metres | PLR, needs a project |
| 23 | none | Aurora forms an oval about the magnetic pole on the night side only | CAP, needs a project |
| 24 | none | One optical radius constant read from the uniform; shader and Rust values equal | EYES (code search) |
| 25 | none | Surface energy budget: net radiation at noon above 0 and at night below 0 in closed form | HS, needs a project |
| 26 | none | Orbital envelope: no alias at the 20-day year; smooth across 10 years | HS, needs a project |
| 27 | none | Low sun is flattened: sun disc at horizon is visibly oval | CAP, needs a project |
| 28 | none | Settlement tile is warmer than the surrounding tile by the stated degrees | PL temp-annual, needs a project |
| 39 | none | Temperature is Celsius at every consumer: no Kelvin or 0..1 reading at the planet interface | EYES (code search) |
| 40 | none | Coast tile with upwind ocean has smaller temp-range than same-latitude inland tile | PL temp-range |
| 41 | none | Each place stores mean, warmest and coldest plus a date; warmest above mean above coldest | PL temp-annual, temp-warm, temp-cold |
| 42 | none | Weather year_fraction equals rail year fraction at any tick | HS, needs a project |
| 43 | none | Felt temperature drops with wind and rises with humidity at fixed air temperature | HS, needs a project |
| 44 | none | Planet lab draws coldest and warmest maps; both layers present and differ at mid latitude | PL temp-cold, temp-warm |
| 45 | none | Orbit mass and atlas radius derive from one radius; ratio equals the stated value | HS, needs a project |
| 46 | none | Circulation solved once at world creation: two runs of one seed give identical belt tables | HS, needs a project |
| 47 | none | One belt function: shader and gameplay wind agree at 5 latitudes | HS, needs a project |
| 48 | none | Sea breeze blows onshore on a warm afternoon and offshore at night | CAP, needs a project |
| 49 | none | Upper wind differs from surface wind and strengthens with temperature contrast | PLR, needs a project |
| 50 | none | Ocean currents follow the wind; warm western boundary current visible on the temp map | PL temp-annual, needs P7 |
| 51 | none | Slow tropical sea swing: sea temperature repeats within the stated years, not each year | HS, needs a project |
| 52 | none | One wind strength table, calm to hurricane; every consumer reads it | EYES (code search) |
| 53 | none | Changing spin rate or tilt changes belt count and position in the report | PLR, needs a project |
| 54 | none | Instruments show pressure, its trend, wind direction and speed; trend sign matches front passage | HS, needs a project |
