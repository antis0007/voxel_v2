# Geosystems program: textbook-ordered physical model (running design)

Status: draft, growing chapter by chapter. Not approved. Nothing here is built.
Reference: Christopherson, *Geosystems*, 4th edition. Chapters are walked in the
book's order with the owner; each section records what the engine has today
(checked by reading on 2026-11-26 unless marked "to verify"), the gap, and the
design call. Owner direction for the how: "design it yourself", so every call
below is the designer's proposal, not an owner decision, unless marked **Owner**.

## Intent

Use the textbook as the spine for the planet model: each chapter names a
physical system, and the engine should hold exactly one model of it, fed by the
chapter before and feeding the chapter after. The same quantities that shape
terrain and climate also drive what the player sees (sunsets, clouds, surf) and
who lives where (settlements, species).

**Owner** asks so far: walk the chapters; civilization from the Chapter 1 GIS
overlay; species from the energy and atmosphere chapters; sunsets, clouds and
realistic waves breaking on shore at photographic quality.

## Goals, non-goals, anti-goals

- Goal: one causal chain. Sun geometry, then insolation, energy balance,
  temperature, pressure and wind, ocean currents, moisture, then land cover,
  species and settlement. No link is a dice roll where a solved field exists.
- Goal: the renderer reads the model. Sky colour comes from transport through
  air whose haze and humidity come from the weather state.
- Non-goal: a calibrated Earth simulation. The planet is tens of kilometres
  across; angular structure (belts by latitude, basin shapes) is kept and linear
  scales are compressed, as the lapse rate already is.
- Non-goal: stepped far state. Everything away from the player is a closed form
  or a field solved once per world.
- Anti-goal: a tenth climate model, a ninth river model or a seventh
  civilisation model. Each slice lands with the deletion of what it replaces
  (`.claude/rules/architecture.md`).
- Anti-goal: sky or cloud colour matched by tint, palette or grade (owner rule,
  2026-11-26, `docs/art/SKY_REFERENCE_20261126.md`).

## Constraints

- Any change to generated terrain, climate or siting needs a new generator
  gate, claimed in `docs/worldgen/GENERATOR_GATES.md`; historical gates stay
  frozen and gates compose through the feature table.
- Worldgen is a pure function of `WorldSampleConfig`; no wall clock.
- Performance on weak hardware ranks above fidelity; expensive visual detail
  scales with the quality tier.
- Visual changes need same-pose before/after captures.
- New creature names or lore need owner approval; re-siting existing species
  does not.
- No tests or CI runs unless the owner asks.

## Chapter 1: Essentials of Geography (location, projection, GIS overlay)

The chapter's GIS figure (topographic base, parcels, zoning, floodplains,
wetlands, land cover, soils, composite overlay) is taken as the settlement
method.

Today: `planetary::solve_atlas::SolveTexel` already carries height, wetness,
annual and winter temperature, slope and inland depth. City siting
(`civilization/city.rs`, `zone` and `survey`) is a 45% roll per cell, then a
filter (dry, slope at most 0.22, not permafrost, 2.5 m above sea) and least
relief. Floodplain, wetland, soil and water access are not read. Flood levels
exist inside the river backwater solve but are not published.

Design calls:

1. **Layer registry.** One body-space sampler that returns the named layers for
   a point: topography, flood stage above ground, wetland class, land cover,
   soil class and depth, plus the climate layers from Part I. It replaces the
   scattered per-module samplers that civilisation and biomes call today; it is
   not a new store, only the one read path over fields the solve already owns.
2. **Composite suitability.** A McHarg-style overlay: hard masks (open water,
   floodway, permafrost, wetland) and a weighted score (flat ground, fertile
   soil, fresh water within reach, a harbour or ford, timber and stone nearby).
   Weights live in a RON table.
3. **Settlement from the overlay.** `city::zone` loses its roll. Sites are the
   local maxima of suitability, spaced by tier. Zoning inside the wall reads the
   same layers: mills on the river, fields on the floodplain soil, the keep on
   the high ground, quarter boundaries along slope breaks.
4. **Who reads it.** Engine-internal first, with the planet lab drawing each
   layer for review. A player-facing map with toggled layers and a latitude and
   longitude readout is a later, separate slice.
5. Map projection stays the cube-sphere chart; no second projection until a
   player map needs one.

## Part I: the Energy-Atmosphere system (Chapters 2 to 6)

### What exists

| Book topic | Engine today |
|---|---|
| Solar energy, seasons | `engine_core::planet_frame::PlanetAxis`: obliquity, `subsolar_latitude`, `daily_insolation`, `annual_insolation` (North 1975 fit) |
| Atmosphere | Sky LUTs with Rayleigh, Mie, ozone and planet shadow; authored grades overwrite them; cloud march stops at 16 km (memory note 2026-11-26, to verify) |
| Energy balance | `planetary/drift/climate_cycle.rs`: equal-area diffusive balance with ice albedo, used for deep time only |
| Global temperature | `planet_climate` (gate 131): latitude insolation, lapse rate, seasonal anomaly. No continentality, no current effect. `sst_c` is the land formula at sea level |
| Circulation | `sphere/weather`: one-layer pressure belts, Coriolis, thermal lows, kicked depressions, cyclones. Three wind sources were found on 2026-11-12; a unification plan exists with two slices written (status to verify) |
| Ocean currents | None found |
| Waves | `water_spectrum.wgsl` dispersive bands; linear shoaling, breaker band and swash in `world_shader.wgsl`; breaker direction packed as one of four values. `planetary/shoreline.rs` has its own wave climate for coastal erosion |
| Species | `assets/spawns.ron`: rows keyed by biome name lists, realm and time of day |

### Design calls

1. **One sun.** The drawn sun, day length, twilight length and the climate all
   read `PlanetAxis` with the body position and the simulation day. High
   latitudes get long summer dusk and polar night. To verify first: how the
   renderer derives sun direction today.
2. **Sky from the air itself.** Remove authored grades from sky and cloud
   pixels. Haze (Mie loading) and humidity come from the weather state at the
   viewer: clean deep-blue air after rain, dusty red sun after dry wind, and
   vivid long-lasting sunsets for a period after a large eruption in the
   geological event record. Fold in the unsubmitted missions in
   `docs/plans/sky-20261126/` instead of planning the same work twice.
3. **One climate, with the missing controls.** Present-day climate is the last
   frame of the same energy balance the history runs, plus the controls the
   book lists and the engine lacks: continentality from `inland_depth_m`
   (annual range grows inland), cloud cover and the sea surface anomaly from
   call 4. The daily cycle is a closed-form harmonic with the afternoon lag;
   the seasonal cycle gets the land and ocean lags. This is slice 6 of the
   2026-11-12 unified atmosphere plan and replaces `planet_climate`, which is
   retired in the same change for the new gate.
4. **Ocean gyres, solved once.** Per ocean basin, the mean belt winds give a
   wind-stress curl; a steady streamfunction on the solve mesh gives gyres with
   western intensification. Outputs are a current vector and a sea surface
   temperature anomaly: warm western boundary currents, cold eastern ones with
   upwelling. Consumers: temperature and rain (coastal deserts and fog belts
   beside cold currents), cyclone genesis (replaces `sst_c`), reefs, marine
   species. It is a static field per world, stored as a registry layer.
5. **One wave climate.** Height, period and direction come from wind, fetch and
   the basin, computed once and shared by coastal erosion (`shoreline.rs`) and
   the water shader. Crests refract toward the shore from the bed gradient
   instead of four fixed directions. Breaker type follows the surf similarity
   number (beach slope against wave steepness): spilling on flat sand, plunging
   on steeper beaches, surging on rock. Waves arrive in sets.
6. **Breaking surf, in two steps.** First the heightfield path: continuous
   breaker direction, persistent foam that streaks and decays, spray at the
   plunge point, wet sand and run-up sheets. Then a throwaway spike of a
   surf-zone strip mesh with a parametric overturning profile, because a
   displaced heightfield cannot curl. The spike decides whether that mesh is
   worth a real design. Surf detail scales with the quality tier.
7. **Species by tolerance.** Each `spawns.ron` row gains a tolerance envelope
   (temperature range, moisture, elevation, and for marine kinds sea surface
   temperature and upwelling). Ranges come from the layer stack, so the same
   animal thins out toward the edge of its range and shifts with the season.
   Biome name lists become derived and are removed once every row has an
   envelope.

### Chapter 2 in full: the five reasons for seasons

**Owner** asks: revolution, rotation, tilt, axial parallelism and sphericity
all real; rotation speed by latitude; midnight sun; zeniths; seasonal
observations and seasonal graphics.

| Reason | Engine today | Finding |
|---|---|---|
| Revolution | `assets/star_systems.ron`: home year 11,520 s, 24 solar days | `world/mood.rs` runs its own year of 20 days (`SEASON_DAYS` 5 by 4 seasons), so the drawn season drifts against the sun |
| Rotation | Sidereal day 460.8 s, solar day 480 s; `planet::solar_time` is an hour angle from the rails | Present. Ground speed by latitude is not exposed anywhere found |
| Tilt | `tilt_deg: 23.4` on the rails | `world/weather.rs` builds a second `PlanetAxis` from the planet settings dial (up to 47 degrees), so climate tilt and drawn-sun tilt can disagree (to verify) |
| Axial parallelism | Follows if the rails hold the spin axis fixed in the inertial frame | To verify in `engine_space` |
| Sphericity | Cube-sphere; insolation by latitude in `PlanetAxis` | Present |

Seasonal look today: `mood.rs` `SEASONS` is four authored rows of grass and
foliage tint plus a `warmth` value that nudges sky, fog and sun. It is one
season for the whole planet: no opposite hemispheres, no seasonless tropics,
and the `warmth` nudge is a sky tint of the kind the owner ruled out.

Design calls:

8. **One year and one tilt.** The rails are the only calendar and the only
   axis. `SEASON_DAYS` goes; the planet settings tilt dial writes the rails'
   tilt, and `PlanetAxis` is derived from the rails, never built beside them.
9. **Light from solar elevation.** Day length, twilight length and noon height
   come from the sun's true elevation at the eye, not from a clock mapped onto
   a fixed day curve. Checks, each a capture pose at the June solstice: sun at
   the zenith on the tropic at noon; no sunset poleward of the polar circle;
   no sunrise at the opposite pole; equal day and night everywhere at an
   equinox. The first task is reading how `DayNightCycle::lighting_at` uses
   `solar_time` to learn how much of this already holds.
10. **Rotation speed as a field.** Ground velocity is the spin vector crossed
    with position: with the 20,371 m radius and 460.8 s sidereal day named in
    `star_systems.ron`, about 278 m/s at the equator, 139 m/s at 60 degrees,
    zero at the poles (the radius constant must be checked; an earlier note
    records a larger planet). Circular orbit speed at the surface is about
    447 m/s, so the equator already moves at well over half of orbital speed.
    Calls: launches inherit ground velocity, so an eastward equatorial launch
    is much cheaper than a polar one; the navigation readout shows it;
    centrifugal lightening of gravity at the equator (near 40 percent if it
    were modelled) is deliberately not simulated.
11. **Seasons are local phenology.** The season at a place is computed from
    its own day length and its own seasonal temperature anomaly
    (`ClimateModel::seasonal_c`): leaf-out, full leaf, autumn colour and bare
    branches for deciduous cover only; snow cover where the season is below
    freezing; grass curing in the dry season where the rain belt has moved
    away. Hemispheres run opposite, the tropics get wet and dry seasons, high
    latitudes get a short intense summer. The foliage tint rows stay as the
    palette the phenology indexes; the `warmth` sky nudge is deleted and its
    job passes to call 2 (haze from the air).
12. **Seasonal observations.** Things a player can notice without a readout:
    noon shadow length through the year, sunrise bearing swinging along the
    horizon, stars turning about the pole at a height equal to the latitude,
    long golden dusks at high latitude, and a sundial or noon-mark that works.

### The moon as a place

**Owner** report: the moon surface roils and glitches, renders incorrectly,
rocks render backwards, and it is neither made of voxels nor livable.

Today (`app/src/planet/ground_mesh.rs`, `worldgen/src/moon.rs`): inside the
moon's sphere of influence the ground is a polar patch mesh centred on the
eye, rings spaced under the eye and growing outward, sampling a crater height
function. Boulders are flat-faced hulls with no collision and no shadow. It is
a drawn surface, not a chunk store: nothing can be dug or built.

Findings:

- Roiling: the mesh is eye-centred, so its vertices resample the height
  function as the eye moves (from the 2026-11-19 notes; to confirm by capture).
- Backwards rocks: in `Rocks::push` the boulder basis `(e1, up, e2)` is
  left-handed (`e1 x up = -e2`), so every boulder triangle winds the wrong way
  while its stored normal is flipped outward. Any pass that trusts winding
  sees the boulder inside out. Checked by reading; not yet confirmed as the
  visible cause.

Approaches considered:

- A. Keep the patch, fix it: snap vertices to a body-fixed grid, fix winding,
  add collision. Cheapest, but still not voxels and still not livable.
- B. The moon is a voxel world of its own: the same chunk store, streaming and
  meshing as home, with `moon.rs` as its generator and its own sphere radius,
  entered by a handoff when the player is captured by its sphere of influence.
- C. Both bodies live in one chunk store at once. Rejected: two streamed
  spheres at once against a performance-first ranking.

Pick: **B**, with the two cheap fixes from A (winding, body-fixed sampling)
done first because they are small and stop the visible faults while B is built.
The patch mesh lane is deleted when B lands; the far view of the moon becomes
the existing globe path with the moon's parameters, not a further far-field
renderer.

What B needs: per-world sphere geometry instead of one atlas constant (already
an open item in the 2026-11-03 ambience spec); a moon generator gate; low
gravity and vacuum (the audio and pressure models for stations exist); moon
rock and regolith blocks in the content tables; the home planet drawn in the
moon's sky, fixed in place because the moon is tidally locked, over a day about
four home days long.

### Wind, foliage and environmental shading

**Owner** asks: wind, distortion in foliage and grass, environmental effects,
state-of-the-art shading in the manner of recent open-world games.

Today: `tuft_wind_offset` (`terrain_detail_shared.wgsl`) bends grass blades at
most 8 cm with gust fronts moving at the wind speed; wind reaches shaders
through `local_surface_wind`. Ground cover is baked into chunk meshes, about a
quarter of all triangles, with no instancing. An earlier survey found many
common techniques already present (sky LUTs, ambient occlusion, caustics,
grass wind), so each item below is checked against the code before it is built.

Design calls:

13. **Wind at three scales, one source.** Synoptic wind from the weather
    model; terrain shaping in closed form (faster over ridges and through
    gaps, slack in lee and under canopy); gusts as moving fronts. Every
    consumer (grass, trees, cloth, smoke, rain slant, waves, sound) reads it.
14. **Grass that shows the wind.** Larger bend at the tip, and the gust front
    also tilts the blade normal so light sweeps across a meadow in bands.
    Blades part and recover around the player and creatures. This rides on
    the planned move of ground cover to instances, which is also the largest
    performance win available.
15. **Trees in three motions.** Trunk lean, branch sway and leaf flutter with
    separate phases, strength following call 13. Leaves let low sun through.
16. **Weather on surfaces.** Rain darkens and glosses ground, pools form in
    hollows, snow builds on upward faces and is scoured from windward ones,
    all from the same local weather the sky shows.
17. **Air you can see.** Blown dust, sand, snow and leaves follow the wind
    field; heat shimmer over hot ground at high sun; fog that pools in cold
    valleys at dawn and burns off. Lit volumes for shafts through cloud gaps
    and canopy are evaluated against what the sky volume already provides.

Smooth continuous shading throughout: no banding or palette steps.

### Chapter 3 review: the modern atmosphere

**Owner** direction (later the same day): the book is a review checklist for
the atmosphere implementation, and the target is better than the book's
description, not a match for it. This section is a review by reading; nothing
was run or captured.

Correction to the table and call 2 above: the sky dome is not overwritten by an
authored grade by default. `SkyArt::sky_grade` defaults to 0.0
(`render/atmosphere_params.rs`), so `photographic_sky_radiance` returns the
transport result. Daily aerosol regimes already exist (`assets/sky_air.ron`,
`world/sky_air.rs`) as physical coefficients, not colours.

Ahead of the book already:

- Display-band Rayleigh coefficients, a Mie phase, an ozone layer with Chappuis
  absorption, multiple scattering and aerial perspective tables.
- Six aerosol regimes (clean, continental, humid, smoke, dust, sulfate) defined
  by density, scale height, Angstrom exponent, absorption and phase asymmetry.
- Twilight adaptation as one luminance gain that cannot change hue.
- A per-planet air column in `engine_content::climate::PlanetConstants`: gas
  mix, molar mass, lapse rate to a tropopause, hydrostatic pressure.

Findings, most important first:

1. **Air has several unrelated vertical profiles.** Rayleigh scale height
   8,000 m and Mie 1,200 m (`atmosphere.ron`), haze 1,400 m (`SkyArt`),
   `altitude_atmosphere_factor` 3,000 m (`atmosphere_shared.wgsl`), the
   hydrostatic column in `PlanetConstants`, an audio fade to zero at 6 km
   (2026-11-03 note, to verify), a 60 km optical top against a 30 km orbit
   tier. `pressure_at` is read only by the orbital habitat and a dev probe.
2. **The regime is a planet-wide daily dice roll.** `sky_air::pick` hashes the
   day and weights by `weather_profile_for_day`, itself a global daily roll
   biased by the 20-day season year. Smoke appears with no fire, dust with no
   dry wind, sulfate with no eruption, and the whole planet shares one air
   mass that changes at midnight rather than when a front passes.
3. **Regional air knows two biomes.** `apply_region_at` blends only desert and
   snow weights at the player. No marine salt haze, no forest humidity, no
   smoke downwind of a burning area.
4. **Authored colour still reaches cloud pixels.** `photographic_cloud_sun`
   mixes up to 40 percent of a fixed amber and rose hue at twilight whatever
   `sky_grade` is; `cloud_shadow_chroma` is authored throughout; the `clouds`
   tints in `sky_air.ron` multiply cloud colour by ground climate (skipped on
   planets). These are what the owner's no-hue-shift rule still has to remove.
5. **No inversion.** Haze falls off exponentially only. Trapped valley haze, a
   flat haze top seen from a mountain and smoke flattening under a lid cannot
   occur.
6. **The optical planet is Earth-sized by constant.** `planet_radius_m` is
   fixed at 6,360 km by the validator and `photographic_cloud_sun` repeats the
   literal. A deliberate choice for horizon colour, but it is in two places
   and it sets twilight length independently of the sun geometry in call 9.
7. **Temperature structure stops at an isothermal tropopause** with one height
   for every latitude. Storm tops have no level to spread at, and worldgen's
   own lapse rate (2026-11-05 note: 0.03 C per metre) is separate from
   `lapse_k_per_km` (to verify).
8. **Aurora is a random sky event** (`world/mood.rs`, rolled per four-hour
   window) and ignores latitude and the `magnetic` field value the planet
   table already carries.

Design calls:

18. **One air column.** `PlanetConstants` owns the vertical structure. Rayleigh
    density follows its pressure curve, the optical top and the orbit tier
    follow from it, and sound, breathing, flight lift and habitat pressure read
    the same curve. The 3,000 m factor and the separate audio fade go.
19. **Aerosol as a field with sources.** Replace the daily roll with loading
    computed at the viewer from causes: eruptions in the event record and the
    runtime volcano system (ash near, sulfate aloft for many days); fire
    (smoke); dry bare ground times wind (dust); surf energy (salt haze);
    humidity (particle swelling); rain (washout); settlements and the player's
    own furnaces and factories (smoke). Each source maps onto the coefficient
    set the regimes already use, so the tables and shaders stay. Air changes
    when the weather at the viewer changes. The six regimes become named
    reference mixtures for review captures.
20. **Inversion lid.** The weather state gives a lid height (clear calm nights,
    subsidence under highs, cold valley floors). Haze and smoke fill up to it
    with a sharp top; above it the air is clean. This yields valley fog seas at
    dawn, a visible brown layer from high ground, and a reason for players to
    care where they build chimneys.
21. **Clouds lit only by transport.** Remove the hue mixes in finding 4. Cloud
    colour at low sun comes from the transmittance of the same air, so a smoky
    evening and a clean one differ without a palette. Each removal is checked
    against the owner's reference photographs.
22. **Tropopause as a surface.** Height varies with latitude and season from
    the climate fields; thunderstorm anvils spread there; the cloud march top
    follows it. One lapse rate shared with worldgen.
23. **Aurora from the planet.** An oval around the magnetic pole, night side
    only, strength on a slow activity cycle; visible from mid latitudes only in
    rare strong episodes. The sky event roll no longer triggers it.
24. **One optical radius constant**, read from the uniform everywhere, with its
    relation to the game planet stated once.

Slots in the order below: calls 18 and 24 with step 1 (small, structural);
call 21 with step 3; calls 19 and 20 after the unified wind and climate
(they need wind and humidity at the viewer); calls 22 and 23 with step 8.

### Chapter 4 review: energy balances

Review by reading on 2026-11-26; nothing run or captured.

What exists:

- Planet scale: `planetary/drift/climate_cycle.rs`, a Budyko/Sellers balance
  over 24 latitude bands with ice-albedo feedback, land fraction, greenhouse
  forcing and implicit diffusion standing in for poleward transport.
- Play scale: `simulation/climate.rs` gives ambient temperature per column:
  mean from the generator's climate, a daily swing peaking at 0.625 of the day
  (mid-afternoon lag), smaller swing in wet air and under cloud, a 1 m skin
  depth for the daily wave and 8 m for the seasonal one, and a geothermal
  gradient below ground.
- Moisture: ocean and land evaporation in `sphere/weather/moisture.rs`.

Ahead of the book: the ground heat wave with two damping depths, and an
ice-albedo feedback that can move the ice line through deep time.

Findings:

1. **The play-scale year is a third copy of the 20-day calendar.**
   `ambient_parts` computes the season from `day_index % 20` with one phase for
   the whole planet, so both hemispheres warm and cool together and the phase
   is unrelated to the sun's declination.
2. **The surface has no radiation terms.** The swing depends on wetness and
   cloud only. Albedo, slope aspect, snow cover, canopy shade and water's heat
   capacity do not enter, so a sunlit south wall and a shaded north one, sand
   and forest, or a lake shore and an inland plain all behave alike.
3. **Cloud changes the swing but not the mean.** Cloud holds night warmth in
   but an overcast day is not cooler than a clear one.
4. **The orbital term in the planet balance is aliased.** `obliquity` is a sine
   with a 0.041 Myr period evaluated at ages a quarter of a million years or
   more apart, so it returns a slow beat of the sampling step, not a cycle.
5. **The planet balance is zonal.** It returns one anomaly per latitude band;
   land and sea at one latitude share it, which is where continentality and
   the sea surface layer (calls 3 and 4) have to supply the difference.
6. **Refraction is absent as far as read:** flattened low sun, mirage over hot
   ground, and the sun staying visible just below the geometric horizon. The
   owner's reference set includes a flattened red sun (to verify in
   `sky_shader.wgsl` before building).

Design calls:

25. **A surface energy budget in closed form.** Net radiation at a column is
    insolation from the true sun elevation, times one minus albedo, times a
    slope and aspect factor, less cloud shading, plus sky longwave that rises
    with humidity and cloud. It is split between evaporation (where there is
    water or transpiring cover), air heating and ground storage. The daily
    wave keeps its afternoon lag; amplitude and mean now follow the surface.
    Results the player can feel: cool forest floors, hot dunes and cold desert
    nights, snow that lingers on shaded slopes and resists melting because it
    reflects, lake and sea breezes by day, frost hollows on calm clear nights.
    Replaces the `swing` expression; reads call 8's calendar.
26. **Orbital cycles as an envelope.** Replace the aliased sine with the
    cycle's averaged effect over each step, plus its amplitude as a variance
    term for ice-margin advance and retreat within the step.
27. **Refraction.** A low-sun flattening and lift from the air column's
    density gradient (call 18), and shimmer and inferior mirage over ground
    whose surface budget (call 25) runs hot. No tint is involved.
28. **Warm towns.** Settlements and player works add heat and lose
    evaporative cooling, through the thermal lattice that already carries
    heat sources; no separate urban model.

### Chapter 5 review: global temperatures

Review by reading on 2026-11-26; nothing run or captured.

Corrections to earlier sections: a continentality term does exist
(`planet_climate::at`, `interior`), so the Part I table's "no continentality"
is wrong; and `SolveTexel::inland_depth_m` is probably inland water depth, not
distance from the sea, so call 3 must not lean on it. The planet radius in
`engine_core::cube_sphere::atlas` is 30,558 m, not the 20,371 m in the
`star_systems.ron` comment, which makes the equatorial ground speed in call 10
about 417 m/s against a surface orbital speed near 548 m/s.

The book's controls against the code:

| Control | Engine today |
|---|---|
| Latitude | `ClimateModel::annual_c`: linear in annual insolation, 27 C equator to -15 C pole |
| Altitude | `planet_climate::LAPSE_C_PER_M` 0.03, steepened because relief is a tenth of Earth's |
| Cloud cover | Not a term in any mean temperature |
| Land and water | `interior` cools the mean 2 C and widens the winter swing, but `interior` is `(height - SEA) / 200`: height above the sea, not distance from it |
| Ocean currents | None; a 3 C continental-scale noise term stands in |

Findings:

1. **Generator and runtime disagree about temperature.** `Climate::heat01`
   maps -25..27 C onto 0..1 (divide by 52); `ecology::heat_celsius`, which
   `simulation/climate.rs` applies to that value, maps 0..1 onto -15..35 C
   (times 50). On a planet the runtime air is therefore about 0.96 T + 9 C:
   ground the generator treats as freezing sits near 9 C in play, and the
   runtime snow rule only fires where the generator is below about -9 C. Both
   ends also clamp. Read from the three functions; not confirmed by a probe.
2. **Continentality is keyed to elevation.** A low basin far inland counts as
   maritime and a coastal hill as continental. The moisture code already
   samples three upwind points for marine recharge; temperature ignores them.
3. **The weather model's season never moves.** `weather_params`
   (`world/weather.rs`) sets `year_fraction` to a hash of the seed, so the
   pressure belts and thermal lows sit at one fixed time of year for the life
   of the world. Rain belts cannot migrate, so there are no monsoons and no
   wet and dry seasons.
4. **The tilt dial changes the swing but not the map.** `with_settings` scales
   the winter anomaly by the dial, while the annual mean by latitude is always
   computed at 23.4 degrees.
5. **Two lapse rates.** 0.03 C/m in worldgen and `lapse_k_per_km` in the air
   column are unrelated numbers.
6. **Only the annual mean and the coldest part of the year are stored.** The
   warm season is assumed to mirror the cold one, and no timing is kept, so
   the ocean's later, smaller seasonal peak cannot be expressed.
7. **Nothing found for felt temperature** (wind chill, humid heat, sun against
   shade) on the player or creatures; searched by keyword only.
8. **Two north conventions.** Worldgen climate measures latitude from +Y;
   runtime weather and the globe shell use -Z. They may be two frames with a
   conversion between them; this needs checking before any shared layer.

Design calls:

39. **Degrees Celsius end to end.** Planet consumers read temperature in
    degrees, not the 0..1 heat scale; where the legacy scale must stay for old
    generators the two conversions become exact inverses. This is the first
    fix in the whole program: it is small and it changes where snow lies.
40. **Maritime influence from upwind ocean.** The share of ocean along the
    prevailing wind, already sampled for rain, plus the sea surface
    temperature there (call 4), replaces both the elevation proxy and the
    regional noise. West coasts in the westerlies become mild and even, the
    same latitude on an east coast swings hard, and cold-current coasts are
    cool and foggy. This is more than the book's distance-from-sea rule gives.
41. **Three numbers and a date.** Each place stores mean, warmest and coldest
    period, and when the peak falls: about a month after the solstice on
    land, later and weaker over water. Tree line, crops, permafrost and sea
    ice read the number that actually governs them.
42. **The weather's calendar is the rails' calendar.** `year_fraction`
    follows call 8, so the rain belt and the thermal lows move with the sun
    and wet and dry seasons appear where the belt crosses.
43. **Felt temperature.** Air temperature, wind, humidity and direct sun or
    shade (call 25) combine into what a body feels. Proposed scope: it
    affects stamina and comfort cues and makes shelter, fire and shade worth
    using; it does not kill outright. Scope is the owner's to widen.
44. **Maps as acceptance checks.** The planet lab draws coldest-period and
    warmest-period isotherms, the annual range and the seasonal position of
    the warmest belt. Patterns to look for: isotherms bend poleward over warm
    currents and equatorward over cold ones; the largest annual range sits in
    high-latitude continental interiors, downwind; the warm belt moves further
    over land than over sea.
45. **One radius.** The orbit table's mass and the atlas radius are derived
    from one constant, and call 10 uses it.

Slots in the order below: call 39 becomes step 0, before anything else; calls
42 and 45 join step 1; calls 40 and 41 are the unified climate step; call 44
is that step's review tool; call 43 follows the wind and surface-budget work.

### Chapter 6 review: atmospheric and oceanic circulation

Review by reading on 2026-11-26; nothing run or captured.

Update to earlier sections: the 2026-11-12 unification did land in part.
`world/weather.rs::wind_at` is documented as the one ground wind, in real
metres per second, and reads the planet sky's flow on planet worlds.

What exists, as five separate descriptions of the wind:

| Model | Where | Used by |
|---|---|---|
| Stepped one-layer solver: pressure gradient, Coriolis, drag, belts relaxed to low at 0 and 60 degrees and high at 30 and 90, thermal lows over sun-warmed land | `sphere/weather/dynamics.rs`, `forcing.rs` | Orbital shell only (`render/globe/shell_sim.rs`) |
| Closed-form flow: `zonal(lat)` with westerlies peaking at 45 degrees, weaker trades at 12, polar easterlies at 78, plus storm vortices | `sphere/weather/clouds.rs` (`CloudSky`) | Ground wind, cloud drift on planets |
| History wind: due west between about 25 and 55 degrees, due east elsewhere | `planetary/drift/weather_samples.rs` | Rain shadows and marine recharge through deep time |
| The day's authored wind dial | `CloudControls`, `wind_offset` | Off-planet wind; the speed floor and the low cloud drift on planets (to verify) |
| A wave climate from zonal wind | `planetary/shoreline.rs` | Coastal sediment transport |

Ahead of the book: the solver has all three forces the chapter names and gets
trade winds, westerlies and correctly turning highs and lows without painting
them; tropical cyclones carry a Holland wind profile and tornadoes a Rankine
core; ground wind is in real units and is a pure function of seed and day.

Findings:

1. **The physical model is not the one the player stands in.** The solver that
   produces thermal lows and curved flow drives only the orbital shell. Ground
   wind is the zonal formula plus storms.
2. **The belts are placed by hand in each model and do not agree.** Pressure
   highs at 30 and lows at 60; zonal wind turning near 25 and 70; history wind
   turning at 25 and 55; rain belts dry at 27 and wet at 55; cloud tracks at
   52 and 24. The rain-belt shift with the sun is 0.35 of the subsolar
   latitude in one file and 0.45 in another.
3. **Winds have no north-south part outside storms.** Trades blow due west and
   do not converge on the rain belt; the history's rain shadows fall due east
   or due west of every range.
4. **Gusts do not vary in time.** `wind_at` multiplies by value noise of
   position only, so some places are permanently windier than their
   neighbours. The grass shader adds its own moving fronts, so the simulated
   wind and the drawn wind differ.
5. **No local winds.** No sea or lake breeze, no valley or slope wind, no cold
   air draining downhill at night, no speed-up over ridges, no shelter behind
   forest or relief, no calmer nights.
6. **One layer.** No upper wind, so no jet stream; high cloud cannot move
   differently from the surface wind except by an authored shear per cloud
   layer.
7. **The circulation ignores the planet it is on.** The cell count is fixed
   (`cos(6 lat)`) whatever the rotation rate, and `spin` is a constant 1.0.
8. **No ocean circulation of any kind** (found again): no currents, no
   upwelling, no sea surface temperature of its own.

Design calls:

46. **Solve the circulation once, play it in closed form.** At world creation
    the existing solver runs over this world's continents and relief for a
    set of phases through the year and stores the mean pressure, wind and
    humidity for each: a climatology, cached with the geology. At run time the
    wind is that climatology interpolated to the date, plus the storm
    catalogue, plus local terms. This keeps the lockstep-safe closed form the
    ground already uses, and brings the solver's physics to it: monsoons,
    winter highs over continents, standing lows over warm seas, winds bent by
    mountain ranges. The shell, ground wind, rain, waves, fire, aerosol and
    gyres all read it. Cost of the solve is unmeasured and must be profiled
    before this is planned.
47. **One belt function.** Until a place has its climatology (the deep-time
    history cannot afford a solve per step), every model reads one shared
    belt profile with an equatorward component in the trades. The five
    hand-placed sets go.
48. **Local winds in closed form on top.** Sea and lake breezes from the
    land and water temperature difference of the surface budget (call 25),
    reversing at night; upslope by day and cold drainage by night from slope
    and aspect; speed-up over crests and through gaps, slack in lee and under
    canopy; lighter winds at night. Gusts become fronts that move with the
    wind on the simulation clock, the same fronts the grass draws.
49. **Two levels.** An upper wind from the temperature contrast between
    latitudes gives a jet where the contrast is sharpest. High cloud streams
    along it, storms are steered by it, and its waves set where cold
    outbreaks and warm spells fall. A player can read tomorrow's weather from
    which way the high cloud moves against the surface wind.
50. **Ocean circulation, extending call 4.** From the climatology's wind over
    each basin: gyres with strong narrow currents on the western side and
    broad slow ones on the east, an equatorial current system, upwelling on
    eastern margins and along the equator, and a slow deep overturning that
    keeps some high-latitude west coasts mild. Besides temperature it moves
    things: boats and floating objects drift, driftwood collects on the
    shores currents run onto, ice is carried toward the equator along cold
    currents, upwelling water is rich in life and cool and foggy above.
51. **A slow oscillation.** A closed-form multi-year swing in tropical sea
    temperature shifts the rain belts, giving runs of wet and dry years that
    the drought, flood and fire hazards inherit. Deterministic in seed and
    year.
52. **Wind strength as one contract.** One table from calm to hurricane
    states what each wind speed does everywhere: grass bend, branch and trunk
    motion, whitecap cover and wave height, blown dust, snow and spray,
    sound, flags, smoke angle, how fire runs, what breaks. Every system reads
    its row, so the same wind looks, sounds and acts like one strength.
53. **Circulation follows the planet.** Rotation rate and tilt from the rails
    set the number and width of the cells, so a world with a different day
    has a different pattern of deserts and storm tracks.
54. **Instruments.** Pressure, its trend, wind direction and speed are
    readable in the world, so falling pressure and backing wind warn of a
    storm. Items and names are a content decision for the owner.

Slots in the order below: call 47 and the gust fix in 48 with the wind step;
call 46 is the core of the unified climate step and precedes gyres (50);
calls 49, 51 and 53 follow it; call 52 is written with the wind step and
enforced as each consumer is touched.

## Hazards and large events

**Owner** ask: wildfires, disasters, and much larger scale events in geology.

What exists:

- Fire near the player: `simulation/thermal.rs` cells with finite fuel and an
  ignition temperature, oxygen, wet contact and lava quenching. No wind,
  slope or fuel moisture term was found.
- Eruptions and quakes: `world/volcanism.rs`. An eruption is a hash roll per
  vent per 900 s within 2.5 km; lava cells fountain at the vent and ash cells
  drop within 60 m. A quake is camera tremor only. The lava loop is gated by
  `budget.has_time()` while it edits the world, which the architecture rules
  name as a determinism bug.
- Weather hazards: lightning, snow and ice (`simulation/storms.rs`); a storm
  catalogue of lows, tropical cyclones and tornadoes.
- Deep time: fault loading and magma recharge solved as reservoirs with
  thresholds (`drift/episodes.rs`); twelve mantle provinces and a carbon
  reservoir (`drift/deep_time.rs`); ice sheets with abrasion and till
  (`drift/ice.rs`); sea level moving a few metres. No impact events found.

Principle: **every hazard is a reservoir with a recharge, a trigger and a
release**, which is how the deep-time history already treats faults and magma.
The same form runs at play scale. Recharge comes from the climate and geology
fields in closed form; the schedule is a pure function of seed, place and the
simulation clock, so peers and reloads agree; an event far from the player is
never stepped, only settled on arrival from its start time and its closed-form
footprint. Each hazard has precursors the player can read.

Design calls:

29. **Wildfire.** Fuel dryness is a closed form of days since rain,
    temperature, humidity and wind from the weather at the place. Ignition is
    dry lightning, lava, or people. Near the player the existing thermal
    cells gain three terms: wind tilt, upslope run, and fuel moisture, plus
    ember spotting ahead of the front. Far away the fire is an ellipse that
    grows with wind and slope and stops at water, rock and wet fuel; arriving
    there later the player finds the scar: standing black trunks, ash, no
    canopy. Smoke feeds the aerosol field (call 19) and can build its own
    cloud. Afterwards: regrowth by years since the fire, and debris flows off
    burned slopes in the next heavy rain. Fire frequency from climate becomes
    an input to land cover, so grassland and savanna hold their ground against
    forest for a physical reason.
30. **Earthquakes that do something.** The runtime schedule reads the same
    fault reservoirs the history ends with, so quiet faults are overdue ones.
    Shaking falls off with distance and is stronger on thick sediment.
    Consequences: landslides on steep or saturated slopes, surface rupture
    along the fault trace, tsunami when the fault is under the sea.
31. **Eruptions by volcano type.** Shield vents pour long flows down the
    drainage; arc volcanoes erupt explosively with ash laid downwind in a
    thickness that decays with distance, flows of hot debris down valleys, and
    mudflows where ash meets snow or rivers. Schedule from the magma
    reservoirs, with swarms of small quakes and ground swelling beforehand.
    The lava loop moves to a counted budget.
32. **Water hazards.** River floods as a closed-form flood wave from storm
    rain over the solved catchment, rising to the floodplain layer of
    Chapter 1; storm surge under cyclones; tsunami arrival from depth along
    the path, with the sea drawing back first; avalanches from snowpack load
    and slope.
33. **Slow hazards.** Drought (curing, falling water tables, dust), heat and
    cold waves, blizzards: states of the same weather and surface budget, not
    separate systems.
34. **Impacts in the history.** A size and frequency law gives craters through
    deep time: fresh bowls with rims and rays, older ones eroded to ring lakes
    and ring ranges, the largest with central peaks and shocked, ore-bearing
    rock. Each leaves a thin marker bed in the dated deposit record.
35. **Flood basalt and great calderas.** The existing mantle provinces get
    their surface expression: stepped lava plateaus with columnar faces, and
    on continents a chain of calderas along the plate's track ending in an
    active one with hot springs.
36. **Ice-age scale.** Larger sea-level cycles than today's few metres give
    drowned valleys, raised beaches and land bridges; ice-dam failures during
    retreat cut scabland channels with dry falls and giant ripple bars.
37. **A record the player can read.** The dated beds carry the events:
    ash beds, impact layers, glacial till, and fossil assemblages that change
    across the worst intervals, in the same columns mining already reads.
38. **Rare world-scale events in play.** A large eruption or impact during a
    session is possible but rare, announced days ahead by signs in the sky or
    ground, and followed by the textbook aftermath: ash winter, vivid sunsets,
    failed harvests. Proposed default: on, at a moderate rate, with a world
    setting to reduce or disable damage to player builds. This is the one
    call here most likely to need the owner's own answer.

Slots in the order below: the determinism fix in call 31 and call 25 go with
step 1 and the unified climate; wildfire (29) follows the wind and climate
steps because it needs both; calls 30 to 33 follow it; calls 34 to 37 are
generator work and share a gate with the Part III geology review; call 38 last.

### Order

1. One year, one tilt, light from solar elevation (calls 1, 8, 9): small, and
   everything seasonal depends on it.
2. Moon quick fixes (winding, body-fixed sampling): small, visible.
3. Sky from transport (call 2): missions already drafted.
4. Local seasons (calls 11, 12).
5. Wind source, grass and trees (calls 13 to 15), with ground-cover instancing.
6. Wave climate and heightfield surf, then the curl spike (calls 5, 6).
7. Unified climate with continentality, then gyres (calls 3, 4; one gate if
   ready together).
8. Weather on surfaces and visible air (calls 16, 17).
9. Species envelopes (call 7).
10. Layer registry, suitability and settlement.
11. Voxel moon (approach B): the largest item, and it waits on per-world
    sphere geometry. Rotation speed for launches (call 10) lands with it.

### Open risks

- The 2026-11-12 atmosphere unification was left uncommitted in a shared tree;
  its state must be read before slice 4 is planned.
- Two gated climate changes (4 and 5) each move biomes for new worlds; they
  should ship as one gate if they are ready together.
- Coriolis and gyre physics do not fit a planet this small in linear units;
  the solve works in angles on the sphere and results are scaled, as the
  weather model already does.

## Part II: water, weather and climate (Chapters 7 to 10)

Review by reading on 2026-11-26; nothing run, captured or timed. **Owner**
direction: as detailed as Part I, well implemented, and optimised hard.

Correction to Chapter 1: soils are modelled. `worldgen/src/soil.rs` gives every
column a soil order and horizon sequence from `assets/soils.ron` using the five
state factors, including a water table implied by topography; and
`simulation/environment/soil.rs` runs infiltration, drainage and plant uptake
on soil patches near the player. The Chapter 1 table's "no soil orders or
horizons" is wrong.

### The shape of weather today

On a planet the sky at a place is built in three layers
(`world/weather.rs::canonical_sample_raw`):

1. A base set of cloud dials for the day, `weather_profile_for_day`
   (`world.rs`): one archetype rolled per calendar day for the whole planet,
   biased by the 20-day season year (its fourth appearance).
2. The storm catalogue's regional adjustment (`synoptic::regional_at`):
   frontal lows, tropical cyclones, highs, tornadoes.
3. A terrain adjustment: upslope lift, ground moisture and coast nudge cover,
   stratus and cumulus.

The moisture physics (evaporation, saturation, condensation on lift and
convergence, cloud lifetime: `sphere/weather/moisture.rs`) lives in the stepped
solver, which drives only the orbital shell.

### Chapter 7: water and atmospheric moisture

Ahead of the book: every lifting mechanism it lists is present in some form
(convergence, convection, upslope, frontal); the cloud shaders cover most
genera with streets, lenticulars, mammatus and cirrocumulus grain; rain near
the camera comes from the cloud actually drawn overhead; rainbows need sun and
rain together.

Findings:

1. **No humidity at the viewer.** There is no dew point, relative humidity or
   stability on the ground, so nothing can decide cloud base, fog, dew, frost
   or whether a cloud grows tall or spreads flat. Cloud base is an authored
   dial (`CloudControls::base_height`).
2. **Cloud type is dialled, not caused.** Cumulus, stratus and cumulonimbus
   shares come from the day's archetype and are nudged by terrain.
3. **Fog is a random sky event**, not a state of the air. No valley fog, sea
   fog over cold water, or upslope fog.
4. **The saturation curve is a square law** in the solver; adequate for the
   shell, and it should become the one curve everything uses.

### Chapter 8: weather

Ahead of the book: tropical cyclones have genesis over warm sea, intensity
growth, decay over land and cold water, recurvature, categories and a Holland
wind field; a frontal low has a comma head, warm-front shield, trailing cold
front and dry slot; tornadoes have a parent cell, a Rankine core and updraft.

Findings:

5. **Fronts are cloud shapes only.** Crossing a cold front changes the cloud
   but not the temperature (ambient is climate plus the daily wave), not the
   humidity, and not the air's clarity. There are no air masses.
6. **Rain needs cumulonimbus.** `storms::precipitation` is zero below a 0.10
   cumulonimbus share, so steady rain from a layered warm-front sky depends on
   the template raising that share. Precipitation is rain or snow by
   temperature only: no drizzle, hail, sleet, freezing rain or rain that
   evaporates before landing.
7. **Snow and ice are placed by per-step dice under a wall-clock slice.**
   `simulation/storms.rs` rolls four columns per fixed step and bounds the
   scan with `SLICE` (400 microseconds of wall time). By the architecture
   rules that makes snow cover differ between machines and peers (constant
   and comment read; loop body not).
8. **A storm has no life cycle on the ground.** No towering stage, gust front
   before the rain, or clearing behind. Lightning is one strike per 20 s on
   average whenever the share is high.
9. **No surge, river flood or hail damage** (see the hazards section).

### Chapter 9: water resources

Ahead of the book: a whole-sphere drainage solve with lake spill levels,
sediment transport and river backwater; soil orders with horizons; a runtime
soil-water budget per patch; springs fed from the drainage plan.

Findings:

10. **Rivers have one discharge.** Flow is the annual solve. No snowmelt
    peak, wet-season flood, low summer flow or drought, and a storm upstream
    does not raise the river.
11. **Soil moisture exists only near the player** and starts from nothing on
    arrival; there is no account of the last week's rain at a place.
12. **Groundwater is implied, not exposed.** A water table shapes the soil
    profile, but nothing can ask its depth, so wells, seepage lines, artesian
    flow and drying springs do not exist.
13. **Snowpack is not a store.** Snow is cover placed by dice; it does not
    accumulate through winter and release in spring.

### Chapter 10: global climate systems

Findings:

14. **Classification uses two annual numbers.** `assets/biomes.ron` families
    are tolerance curves over temperature and moisture on 0..1 scales (plus
    elevation, slope, wetness). With no seasonality, a dry-summer coast, a
    monsoon coast and an evenly wet one with the same totals are one biome.
15. **Present climate is static.** Deep time has a carbon reservoir and ice
    albedo; the playable present never drifts.
16. **Several classifiers** were counted on 2026-11-12; `biomes.ron`
    prototypes are the newest and should become the only one.

### Design principles for cost

The owner ranks speed on weak hardware first, so Part II is designed around
five rules, each naming what it forbids.

- **A. Weather is evaluated once per place per step, never once per
  consumer.** A weather state record (temperature, dew point, wind at two
  levels, pressure and trend, cover by level, precipitation rate and type,
  stability, lid height, aerosol) is computed on a coarse grid around the
  player and cached; grass, fire, sound, rain, sails and the sky read the
  record. Today `wind_at` rebuilds the synoptic controls and takes the
  `planet_sky` mutex on every call, and `canonical_sample_raw` does the same
  per cloud sample.
- **B. Time is closed form.** State at a place and date is a function, so
  nothing is stepped where the player is not, and arriving somewhere costs one
  evaluation. Accumulating stores (soil water, snowpack, river stage) are sums
  over the storm catalogue's past events with a decay, bounded by a fixed
  look-back; the catalogue is already deterministic.
- **C. Storm lookup is bucketed.** `CloudSky::density` and `advection` walk
  every storm per sample; a per-face cell index makes a sample touch only the
  storms that reach it.
- **D. The GPU marches clouds once.** One low-resolution volume of cloud
  parameters and one sun-transmittance volume per update serve the cloud
  march, ground shadows, rain shafts and light shafts. The march runs at
  reduced resolution with reprojection (temporal accumulation is currently
  disabled; the reason must be found first) and exits early on opacity. The
  extra toward-sun density sample added per lit step on 2026-11-22 is replaced
  by a lookup in the transmittance volume.
- **E. Every slice states a budget and is measured against it** on the
  low-spec profile before and after, with interleaved runs. Three recent
  visual additions have no measured cost (the billow sample, two relief taps,
  rain strokes); they are measured first and count against the same budgets.

Work is bounded by counted units (`UnitBudget`), never by wall time.

### Design calls

Moisture and cloud:

55. **Humidity at the viewer.** Dew point comes from the climatology's
    humidity (call 46), the recent-rain store (call 61) and the surface budget
    (call 25). One saturation curve for the whole engine.
56. **Cloud from the air's state.** Cloud base is the height where rising air
    reaches its dew point. Stability decides form: unstable air builds
    cumulus and, with enough moisture and lift, thunderheads up to the
    tropopause (call 22); stable air under lift spreads into layers; a lid
    (call 20) flattens tops into sheets. The existing shader forms stay; the
    dials that select them are now computed, and the planet-wide daily
    archetype is deleted for planet worlds.
57. **Fog, dew and frost.** Fog where the air at the ground reaches
    saturation: in valleys on clear calm nights, over cold water under warm
    air, on windward slopes, burning off as the surface warms. Dew and frost
    wet or whiten surfaces at dawn by the same test.

Weather:

58. **Air masses behind fronts.** Each low in the catalogue carries a warm and
    a cold sector. Crossing the front changes temperature, humidity, wind
    direction, clarity and cloud type together, in the order the book
    describes for each front type. One function of position relative to the
    storm: no new state.
59. **Precipitation by profile.** Type from the temperature of the cloud, the
    layer below and the ground: drizzle from thin layers, steady rain from
    deep ones, showers and hail from thunderheads, snow, sleet, freezing rain
    that glazes surfaces, and streaks that evaporate above dry ground. Rate
    no longer requires cumulonimbus.
60. **Storm life cycle.** A thunderstorm cell grows, matures and decays over
    its lifetime from the catalogue: towers first, then a gust front and a
    temperature drop ahead of the rain, the heaviest rain and lightning,
    then clearing. Lightning rate follows cell depth.

Water:

61. **A recent-rain store in closed form.** The wetness of a place is a
    decaying sum over the catalogue's past rain there, with losses from the
    surface budget. It answers, anywhere and at once: soil moisture, mud,
    fuel dryness, dust, puddles, crop water and runoff readiness. The runtime
    soil patches start from it on arrival instead of from nothing.
62. **Snowpack as a store.** Depth is accumulated snowfall less melt by
    warmth, both from the climate and the catalogue, evaluated at arrival and
    kept current near the player through a counted budget. Replaces the
    per-step dice and the wall-clock slice. Spring melt feeds call 63.
63. **Rivers with a regime.** Stage at a reach is a base flow plus a seasonal
    curve (snowmelt or wet season, from the catchment's climate) plus a flood
    wave from each storm over the catchment, delayed and spread by catchment
    size. All from the solved drainage graph; nothing is routed at run time.
64. **Groundwater you can ask about.** The water table is a smooth surface
    under the terrain set by recharge and rock; where it meets the ground
    there are springs and seeps, which weaken in dry years; a dug well finds
    water at its depth; confined layers in the rock record can flow on their
    own. Karst ground drains straight down.

Climate:

65. **Classification from the yearly cycle.** Each mesh vertex gets a class
    from warmest and coldest period, total rain and when the rain falls
    (call 41 and the climatology). `biomes.ron` families gain rain-season and
    summer-drought axes, so dry-summer scrub, monsoon forest and steppe are
    distinct. Computed once at world creation and interpolated; no cost per
    voxel. The older classifiers are removed for the new gate.
66. **A climate that can drift a little.** The slow oscillation (call 51)
    gives year-to-year variation. Longer drift within a play session is not
    proposed.

### Order within Part II

Rule A's weather record comes first because every other call writes to it or
reads from it, and it removes repeated work on its own. Then the snow fix
(call 62, which also removes a determinism fault), the recent-rain store (61),
humidity and cloud causes (55, 56), fronts and precipitation (58, 59), fog
(57), rivers and groundwater (63, 64), storm life cycle (60), classification
(65, with the unified climate gate). Rule D's cloud volume is a render track
that runs in parallel and is measured on its own.

### Hydrologic cycle, soil moisture, erosion and field instruments

**Owner** ask (2026-11-26, later): next the hydrologic cycle and soil moisture
environments; more realistic water and erosion features; a lysimeter,
precipitation gauge and other machines and educational concepts in the game.
Also keep improving the moon and Axiom Dev. Review by reading; nothing run.

What exists (`simulation/environment/*`, `assets/environment.ron`,
`assets/soils.ron`): a mass-exact soil model. Each patch holds water in
microlitres against a per-material law (porosity, retention, infiltration,
drainage, erosion resistance, density); infiltration, lateral and downward
drainage, evaporation from bare wet ground, plant uptake with species tolerance
curves, root resistance, litter and biomass. Erosion detaches grains from hydraulic work against resistance plus roots, suspends
them, settles them into sand blocks, and everything is booked in a `Ledger`
(initial soil water, evaporated, transpired, eroded, deposited, edited water
added and removed). Work is event-driven with per-patch wake intervals and
table caps (`MAX_SEDIMENT`).

Findings:

17. **Rain does not reach the soil model.** No precipitation term was found in
    `environment.rs` or any `environment/*.rs`; patch water arrives from water
    blocks above it, the initial climate fill, or edits. Rain is drawn, wets
    the surface shader and places snow, but does not recharge soil, raise a
    river, or drive erosion. (Searched by keyword; verify with a probe.)
18. **The ledger has no inflow or outflow terms for rain, runoff or deep
    drainage**, so the water budget cannot close even though the soil side is
    exact.
19. **One storage per patch.** No separation of bound water, plant-available
    water, and gravity water; no wilting point or field capacity as readable
    numbers, though the law fields imply them.
20. **Erosion has one mechanism**: hydraulic work from flowing water. No
    raindrop splash, sheet wash, rills, gullies, bank slumping, creep, crusting
    or piping.
21. **The moon from orbit** (screenshot, 2026-11-26) shows coarse square tone
    tiles on a bright disc: the tone lattice is visible at that distance.
    Probably a low-resolution lookup magnified without filtering; unverified.

Design calls:

67. **Rain closes the cycle.** Precipitation (call 59) arrives as a rate per
    column. Near the player, a counted deterministic sweep (fixed cell cursor,
    N columns per step, never wall time) gives each exposed soil column rain
    minus canopy and litter interception, infiltrates up to the material's
    capacity, and turns the excess into surface runoff (infiltration-excess on
    sealed or sandy-silt ground, saturation-excess on full soil). Away from the
    player the recent-rain store (call 61) holds the same sums in closed form
    and patches start from it on arrival. This replaces both the snow dice and
    the missing rain term with one counted sweep.
68. **Runoff routing at low cost.** Excess water follows the existing chunk
    column heights downslope as a thin film on a coarse per-chunk grid at a
    slow rate, joins creeks where the drainage plan has channels, and only
    becomes water cells where depth passes a threshold. No fluid cells for
    sheet flow. Active-set only: a column is awake while it has runoff or a
    wet front, and sleeps otherwise.
69. **A closed ledger.** Add rain in, runoff out, deep drainage out and storage
    change, so rain = evaporation + transpiration + runoff + drainage + change
    in storage holds exactly to the microlitre. The residual is a one-line
    readout like the existing freight check (`debug_overlay.rs`), red when
    nonzero, and it is the acceptance test for every water change.
70. **Soil water classes from the same law.** Derive saturation, field
    capacity (what stays after gravity drains), wilting point (what plants
    cannot extract) and plant-available water from the law fields; show them
    as numbers. Crops, wilting and drought stress read the same values.
71. **Erosion by process.** Each is a term on the existing detachment
    equation, not a new system: raindrop splash (rain kinetic energy over bare
    soil, cut by canopy, litter and surface rock); sheet wash (runoff depth and
    slope); rills and gullies (concentrated flow raises work superlinearly with
    discharge, so a rill deepens itself); bank undercut and slump (wet banks
    lose cohesion and fail at their angle of repose, saturated more readily);
    creep on steep soil; crusting (raindrop sealing lowers infiltration on bare
    silt, which raises runoff, which raises erosion); piping in dispersive
    soils. Roots, litter and rock keep their protective role. Material rates
    stay in `environment.ron`.
72. **Deposition features.** Alluvial fans at slope breaks, levees, point bars
    and shoals, deltas and ponded silt in basins, using the existing settle
    path. Far from the player these are the generator's job (Part III).
73. **Field instruments as one machine with modes.** The save rules favour
    modes on an existing kind, so one new `FieldStation` kind (one save-version
    bump) with a mode field and RON-defined readouts. Each reads existing state
    through world queries and the ledger; none stores a mirror.
    - Rain gauge: precipitation depth and rate, with a tipping-bucket log.
    - Lysimeter: an isolated soil column on a scale. Readings are the real
      ledger terms for its patches: water in, drained, evaporated,
      transpired, change in weight. The educational point is that it closes
      the budget in front of the player.
    - Soil moisture probe and tensiometer: water content and tension at depth,
      showing field capacity and wilting point.
    - Infiltrometer: timed ponding test giving infiltration rate by soil.
    - Evaporation pan, hygrometer, barometer, anemometer, thermometer screen:
      read the weather record (rule A), so they exercise it.
    - Stream gauge and weir: stage and flow at a reach (call 63).
    - Piezometer and well: water table depth (call 64).
    - Sediment trap and erosion plot: mass eroded from a bounded bare plot
      against a vegetated one, the classic comparison.
    - Snow stake and pillow: depth and water equivalent (call 62).
    Instruments log to a field notebook so readings persist as data the player
    can compare across seasons; unlocked by use, with plain names. Text follows
    `UI_RULES.md`; no new lore or proper nouns.
74. **A water budget lens.** A toggleable overlay for a catchment: rain, runoff,
    infiltration, evaporation, storage as numbers and arrows, plus a time
    series from the notebook. This is the teaching surface for the whole cycle.
75. **Planet lab layers.** Soil class, water table depth, recharge, flood
    stage, wetness and erosion rate as `--layer` views, so each Part II call
    has a map to inspect before any capture.
76. **Moon far tones filtered.** Treat 21 as a quick-fix item with the winding
    fix: filter the tone lookup by footprint so the orbital disc is smooth.

Cost notes: all of 67 to 71 are active-set and counted; nothing runs on cells
no water is touching. The sweep budget in 67, the runoff column count in 68 and
the per-chunk film grid are each measured on the low-spec profile (rule E)
before they ship. Closing the ledger (69) is the first slice because it makes
every later change checkable.

### Axiom Dev improvements

Axiom Dev's improve loop finds chores with ripgrep rules and no model
(`tools/axiom-dev/IMPROVE_LOOP.md`). Two concrete additions that follow from
this review, both one entry in `rules` in `improve-cli.mjs`:

- A rule for wall-time gates inside world-mutating loops (`has_time()`,
  `Budget::wall`, wall-clock `Duration` slices in `simulation/` and `world/`),
  tier opus-low. Today's wall-clock rule catches `Instant::now()` but not these,
  and the lava loop in `volcanism.rs` and the snow scan in `storms.rs` are the
  two known cases.
- A rule for iteration over `HashMap` or `FastMap` values in code that is
  saved, replicated or simulated, to enforce the ordering guardrail.

A third item is a review-by-reading checklist generated from this spec: each
call gets an acceptance line (a ledger residual, a lab layer, a capture pose)
so a slice cannot be reported done without its named evidence.

## Part III: the Earth-atmosphere interface (Chapters 11 to 17)

Review by reading on 2026-11-27; nothing run or captured. This is the owner's
original subject: the geology implementation.

### What exists

- Plates: Euler-pole motion, splitting under strain, new ocean floor in gaps,
  crust thinning by extension, per-plate ancestry (`planetary/tectonics.rs`,
  `drift/coupled.rs`).
- Reservoirs: fault loading and magma recharge solved exactly with threshold
  and reset, batched over repeated cycles (`drift/episodes.rs::cycles`).
- Rock record: 24 thirty-Myr deposit bins plus two recent beds per column,
  each with depth, wetness, organic, carbonate, lava and date
  (`drift/history.rs`); erosion removes the youngest first.
- Landforms: hotspot chains with cooling subsidence, arc stratovolcanoes with
  collapse scars, rift grabens, dikes, glacial carving and ice sheets with
  till, erratics, kettle hollows, sinkholes on carbonate, ravines, dunes, wave
  abrasion and shelf deposition, a one-line shoreline model, reefs, deltas,
  estuaries, placers, talus refined with rock (`slope_relief.rs`), resistance
  stepped hillsides (`rock_relief.rs`), ore bodies by formation process
  (`ore_geology.rs`).

Ahead of the book: the exact reservoir cycles, conservative sediment
accounting, dated beds, and ore bodies placed by how each ore forms.

### Findings

1. **The rock vocabulary is seven blocks.** `history::Column::block_at` yields
   Basalt, CoalOre, Limestone, Clay, Dirt, Sand or Sandstone; everything else,
   including all basement, is generic `Stone`. No granite or other intrusive
   rock, no andesite or rhyolite to separate arc from shield volcanoes, no
   shale, conglomerate or evaporites, and no metamorphic rock at all.
   `rock_relief.rs` already distinguishes schist, gneiss and quartzite bands
   in the basement, but only as a hashed resistance number.
2. **The rock cycle has no metamorphic or plutonic arm.** Lithification is a
   threshold on cover and age. Burial depth, collision and arc heat never
   change a rock, so collision belts and old cores are the same stone as
   everything else.
3. **Two rock columns.** `strata::Column` (fixed contacts and strengths, noise
   dip, hashed coal) is still constructed in `planetary/mod.rs` at three sites
   beside the history column. Which generators read which is to be mapped;
   the architecture rules want one.
4. **Structure is noise.** Fold dip in `strata` is noise scaled by collision;
   basement strike swings on a lattice of hashed normals. Neither follows the
   direction the plates actually converged, so ridges do not run along the
   belt and drainage cannot form the trellis pattern folds produce.
5. **Weathering has no climate.** A weathering age exists and resets on uplift
   and lava, but hot wet ground and cold dry ground weather the same way: no
   deep red tropical profiles against frost-shattered rock fields, no
   rounded granite domes and tors by cause.
6. **Karst is sinkholes only.** No disappearing streams, blind valleys,
   springs at the limestone base, towers, or cave systems tied to the water
   table (call 64).
7. **Mass movement exists only as generated talus and volcano flank
   collapse.** Nothing at run time, and no landslide scars, earthflows or
   rock glaciers in the generated ground.
8. **A sixth wind.** `planetary/dunes.rs` takes its wind from `carve::wind`,
   separate from the five listed in the Chapter 6 review.
9. **Tides.** `tidal_coasts` and intertidal exposure exist as an opt-in.
   Whether the tide is driven by the moon the rails actually carry (a 4.06
   day orbit) is to verify; if not, it is a second moon.
10. **Glacial landforms are generic.** Carving, till, erratics and kettles
    exist; cirques, horns, hanging valleys, fjords, moraines, drumlins and
    eskers as recognisable forms were not found, and present-day glaciers are
    cover, not bodies of ice that flow.
11. **Isostasy** (thick crust standing high, rebound after ice or erosion
    unloads it) was not looked for and must be checked before call 80.

### Design calls

The rock cycle:

77. **Rock from its history, by table.** Each column's rock at a depth is a
    function of fields the solve already carries: what it started as (bed
    composition, lava, basement), how deep it was buried (cover above it
    through time), how hot it got (distance to arc and hotspot magma,
    collision intensity) and how much it was strained. A RON table maps that
    path to a rock: sediments to shale, sandstone, conglomerate, limestone,
    evaporite; under burial and heat to slate, schist, gneiss, marble,
    quartzite; melt to granite at depth and to basalt, andesite or rhyolite at
    the surface by setting. Evaluated at lattice corners and cached, as
    `rock_relief` already does, so the per-voxel cost is a lookup. The
    resistance classes in `rock_relief` and the strengths in `strata` come
    from the same table, so what looks hard is hard to dig and stands as a
    cliff. Replaces `strata::Column` for the new gate.
78. **Intrusions.** Granite bodies under old arcs, unroofed where erosion has
    stripped the cover: domes, tors and boulder fields. Sills as resistant
    ledges. Contact zones around them carry the ore bodies, which gives
    `ore_geology` a physical host instead of a stock noise.
79. **Structure from the plates.** Fold axes lie across the recorded
    convergence direction; beds dip away from the axis; thrusts stack slices
    toward the foreland; normal faults step down into rifts; strike-slip
    belts offset ridges and streams. Hard beds then make parallel ridges with
    water gaps, and rivers follow the soft ones: trellis drainage in fold
    belts, radial on volcanoes, rectangular on jointed basement, without a
    drainage style being chosen anywhere.
80. **Crust that floats.** Elevation follows crust thickness and density;
    ground rebounds as ice and erosion unload it, leaving raised shorelines;
    heavy deltas and volcanoes sag their surroundings into moats.

Exogenic processes:

81. **Weathering by climate.** Rate and style from temperature and water
    (the Part II fields): deep chemical profiles and rounded forms where hot
    and wet, frost-shattered block fields and scree where cold, flaking and
    salt weathering in deserts, solution on carbonate. It sets regolith
    depth, which soils (Part IV) and landslides (82) both read.
82. **Slopes that fail.** Generated ground carries scars, slump benches,
    debris cones and rock glaciers where rock, slope, water and shaking say
    they belong. At run time a slope fails when the recent-rain store,
    undercutting or a quake pushes it past its strength (the hazards section),
    using the existing rigid and sediment paths.
83. **Karst as a system.** On soluble rock above the water table: streams
    sink, valleys go dry, caves follow the table and old tables, and the
    water returns at springs at the base. In hot wet climates, towers and
    cockpits. Uses call 64's water table.
84. **Rivers.** The generator already has graded profiles, meanders, bars,
    fords and deltas. Added by the calls above: structural control (79),
    a flow regime (63), knickpoints and waterfalls on hard beds (77),
    terraces from rebound and sea-level change (80, 36), and stream capture.
    The audit's eight river implementations collapse to the planetary one for
    the new gate.
85. **Wind work.** One wind (call 46) drives dunes by type from supply and
    wind variability (barchan, transverse, linear, star), deflation hollows,
    stone pavements, wind-cut ridges, and loess blankets downwind of deserts
    and ice margins, which the soil table already has a block for.
86. **Coasts.** One wave climate (call 5) and tides from the real moon on the
    rails. Emergent and submergent coasts follow from rebound and sea level:
    cliffs with platforms, stacks and arches on hard rock; spits, barrier
    islands, lagoons and salt marsh on soft; fjords and drowned river valleys
    where the sea has risen into carved ground.
87. **Ice.** Present-day glaciers as closed-form bodies: thickness from
    accumulation and slope, a snout that advances and retreats with the slow
    climate swing, meltwater feeding call 63, crevasses where the bed
    steepens. Generated ice ground gains the named forms by cause: cirques
    and horns at ice heads, U-shaped trunk valleys with hanging tributaries,
    lateral and terminal moraines, drumlin fields, eskers, outwash plains.
    Periglacial ground (patterned ground, pingos, permafrost) moves from the
    old flat-world code to the planetary one.

Cost: all of 77 to 87 are generator work evaluated at lattice corners or on
the solve mesh and cached with the geology; the per-voxel path gains lookups,
not solves. The measured numbers to hold are column build and query times from
the 2026-11-18 profile (0.58 and 4.2 microseconds per cell on the baseline
gate). They share one generator gate with calls 34 to 37.

New blocks are real rock names in the content tables; whether appending them
needs a save-version step is to be read from `storage.rs` before planning.

## Part IV: soils, ecosystems and biomes (Chapters 18 to 21)

Review by reading on 2026-11-27; nothing run or captured.

### What exists

- Soils: `worldgen/src/soil.rs` and `assets/soils.ron`. Soil orders tried top
  to bottom by envelope over temperature, precipitation, slope, topographic
  wetness, parent sandiness and surface age; horizons with thickness by
  development and a catena factor (thin on slopes, cumulic at footslopes),
  mottles, wavy boundaries, texture, organic matter, pH and fertility.
- Ground cover ecology: `worldgen/src/ecology.rs` and
  `simulation/environment`. Five ground-cover species with moisture,
  temperature and shade tolerance, growth, water use and root strength;
  establishment by niche with bounded local dispersal; litter and nutrients.
- Biomes: 13 families in `assets/biomes.ron` as tolerance curves, with
  variants per 64 m cell behind dormant gates.
- Animals: grazers kept as residents with saved identities, husbandry
  (`wildlife.rs`); predators that hunt listed prey when the player is not near
  (`food_chain.rs`, `assets/food_chain.ron`); spawn rows by biome name.

Ahead of the book: the catena, horizons you can dig through, a niche test
with dispersal instead of a winner score, and a food chain the player can
read from behaviour.

### Findings

1. **Three of the five soil-forming factors are noise or proxies.** Parent
   material is two octaves of value noise unless the cover block is sandy;
   time is value noise lowered on flat low ground; climate temperature comes
   through `ecology::heat_celsius`, the mismatched scale of Chapter 5 finding
   1, so on planets soil orders are chosen about 9 C too warm. The history
   solve already holds the real parent rock, the real surface age (weathering
   age, deposit dates) and the real temperature.
2. **Organisms are not a factor.** The fifth factor is absent: forest and
   grassland on the same climate and rock get the same soil.
3. **Species establishment reads the same mismatched temperature**
   (`ecology::temperature_c`), so ground cover tolerance limits sit about 9 C
   off on planets.
4. **Vegetation is ground cover only in the living model.** Five species, all
   grass-like covers. Trees, shrubs and crops are placed by other systems
   and do not compete for light and water in it; there is no succession from
   bare ground through grass and shrub to forest.
5. **The food chain is behaviour without energy.** Predators bite listed
   prey; nothing ties numbers of grazers to forage, or predators to grazers,
   so grazing does not shorten grass and a place cannot be overgrazed or
   hunted out. Herds are capped by constants (`ACTIVE_LIMIT`, `RECORD_LIMIT`).
6. **Biome edges are classifier edges.** No ecotones by cause (tree line by
   warmest-period temperature, forest and grassland boundary by fire and
   drought, wetland by water table), and Chapter 10 finding 14 applies: no
   seasonality.
7. **Nothing cycles.** Litter and nutrients exist per patch; carbon, nitrogen
   and water are not followed between soil, plants, animals and air.
8. **People are outside the ecosystem** (Chapter 21). Settlements do not
   clear forest, graze, irrigate, erode or pollute, and the player's own
   clearing, farming and industry leave no lasting ecological trace beyond
   the edited blocks.

### Design calls

88. **Soil from the real five factors.** Parent material from call 77's rock,
    time from the history's surface age, climate from Celsius fields (call
    39) with seasonality (call 41), relief as today, organisms from the
    vegetation class above. The order envelopes in `soils.ron` stay; their
    inputs stop being noise. Loess, alluvium, till and volcanic ash become
    parent materials where the history put them, which gives the fertile
    belts their real places.
89. **Soil that develops and degrades.** Organic matter builds under cover
    and burns off under bare tillage; topsoil thins where call 71 erodes it
    and thickens where it settles; salts rise where irrigated dry ground has
    no drainage. Closed form by time and use, read by crops and the lysimeter.
90. **One plant model with strata.** Ground cover, shrubs and trees share the
    niche test: light from the canopy above, water from the soil classes
    (call 70), temperature and season from the climate. Succession follows
    from it: after fire, clearing or a landslide, pioneers first, then shade
    bearers under them, at rates set by climate. Far from the player the
    stage is a function of years since disturbance; near the player the
    existing patches run it.
91. **Energy through the food web.** Each place has a forage supply from its
    plant growth; grazer numbers are capped by it and grazing shortens the
    cover; predator numbers are capped by grazers. Closed form as carrying
    capacities per region, with the existing resident herds as the visible
    sample. Hunt a valley out and it stays thin until neighbours repopulate
    it; remove the predators and the grass suffers.
92. **Species by tolerance, with ranges that make sense.** The spawn rows'
    tolerance envelopes (call 7) plus barriers: sea, ranges and deserts
    divide ranges, islands hold fewer kinds than mainlands of the same size,
    mountains stack life zones by height the way latitude stacks them
    by distance. Existing creatures only.
93. **Edges by cause.** Tree line where the warm season is too short or the
    wind too strong; forest against grassland where fire frequency and summer
    drought decide; wetland where the water table reaches the surface; a
    gradual edge where the cause is gradual and a sharp one where it is not.
94. **Cycles the player can follow.** Carbon, nitrogen and water tracked as
    stocks and flows between air, plants, litter, soil and animals in the
    environment ledger, with the same closed-residual test as water (call
    69). Compost, legumes, fallow and manure then matter for a physical
    reason.
95. **People in the system.** Settlements placed by the overlay (Chapter 1)
    carry a footprint that grows with their age and size: cleared and coppiced
    woodland, grazed commons, terraced and irrigated fields, tracks that
    erode, smoke that feeds the haze. The player's works are measured by the
    same ledger and instruments, so the game can show the cost and repair of
    land use without telling the player what to think of it.

Cost: calls 88, 92 and 93 are generator work on the solve mesh; 89, 90 and 91
are closed form by time away from the player and run in the existing
active-set patches near them; 94 extends a ledger that is already kept.

## Probe results (2026-11-27)

Probes were done by tracing code paths, not by running the game: no build, no
test run, no capture. "Confirmed" below means the path was read end to end.

| Item | Result |
|---|---|
| Temperature scale mismatch | **Confirmed.** On planets `lowland_climate` returns `Climate::heat01` (divide by 52, offset 25); `lapse_heat` keeps that scale; `ecology::heat_celsius` (times 50, minus 15) converts it back in `simulation/climate.rs`, `ecology::temperature_c` and `soil.rs`. Result is 0.96 T + 9 C. No planet branch corrects it. |
| Rain reaching soil | **Confirmed absent.** The only consumers of precipitation are the rain and snow visuals (`mesh/models/precipitation.rs`) and snow cover (`storms::cover`). Nothing adds water to soil patches or water cells. |
| North conventions | **Confirmed mismatch.** `synoptic::body_dir` is `atlas::to_body`, the same body frame worldgen uses (home face is +X). Worldgen climate and the rails spin about +Y; `weather_params` gives the runtime weather a pole at -Z, which lies on the climate's equator; `canonical_sample_raw` then uses `dir.y` for latitude in the same function. Storm tracks and rain belts in the sky are therefore turned a quarter of the way round the planet from the climate that shaped the ground. Needs one capture from orbit to see it. |
| Tide source | **No tide exists at run time.** `tidal_coasts` is a generator flag for beach shape and globe water colour. No second moon, and nothing rises or falls. |
| Axial parallelism | **Holds.** `space/src/spin.rs::orientation` is a fixed axis frame times a turn about +Y. |
| Sun direction | **True geometry** from the rails (`planet::lighting` passes the sun and moon directions), but the light's strength and colour curve is keyed to `solar_time`, an hour angle. At high latitude in summer the sun can be drawn above the horizon at an hour the curve calls night. Needs a capture at high latitude. |
| `inland_depth_m` | **Inland water depth** (water head minus ground), not distance from the sea. |
| `strata::Column` | **Legacy gate code.** The history column wins whenever it exists; `strata` is reached only on older or exact-match gates, which must keep generating. Part III finding 3 is withdrawn: it cannot be deleted, only left frozen. |
| New rock blocks and saves | Not settled by reading; `SAVE_VERSION` is defined in `world/storage.rs` and the block encoding must be read when project 6 is planned. |

## Projects and order

The 95 calls split into ten projects. Each gets its own plan and can be
approved, built and reviewed on its own. Calls are listed by number.

| # | Project | Calls | Gate | Depends on |
|---|---|---|---|---|
| 0 | **Truth fixes.** Celsius on the runtime path; weather pole aligned to the climate's; one calendar and tilt for seasons, weather and ambient; counted budgets in the lava loop and snow scan; moon boulder winding and far tone filter; the two improve-loop rules; one radius constant | 8, 39 (runtime half), 42, 45, 76, part of 31, Axiom Dev rules | None | Nothing |
| 1 | **Evidence tools.** Planet lab layers and temperature maps; low-spec cost baselines for the three unmeasured additions; an acceptance line per call | 44, 75, rule E | None | Nothing |
| 2 | **Weather record and wind.** One cached weather state per place; bucketed storms; one belt function; local winds and moving gusts; the wind-strength table; grass and tree motion on instanced ground cover | Rules A and C; 13 to 15, 47, 48, 52 | None | 0 |
| 3 | **Sky and cloud rendering.** One air column; transport-only cloud colour; refraction; aurora; the shared cloud and transmittance volumes with reprojection; then aerosol from sources and the inversion lid | 18, 21, 23, 24, 27, rule D; later 19, 20, 22 | None | 0; 19 and 20 need 2 |
| 4 | **Water at play scale.** Closed ledger first; rain sweep; snowpack and recent-rain stores; runoff film; erosion by process; soil water classes; the field station, notebook and budget lens | 61, 62, 67 to 74 | Save step for the field station | 2 |
| 5 | **Climate gate.** Solved circulation climatology; maritime influence; mean, extremes and timing; surface energy budget; ocean circulation and the slow oscillation; humidity, cloud causes, fronts, precipitation types, fog; river regime and groundwater; classification; soil from real factors; Celsius on the generator path; local seasons | 3, 4, 11, 12, 25, 26, 40, 41, 46, 49 to 51, 53, 55 to 60, 63 to 65, 88, 39 (generator half) | One new generator gate | 1, 2 |
| 6 | **Geology gate.** Rock by history table; intrusions; structure from plate motion; floating crust; weathering by climate; generated slope failures, karst, wind forms, coasts, ice forms; impacts, flood basalts and calderas, ice-age sea levels, the readable record | 34 to 37, 77 to 81, 83 to 87, generated half of 82 | The same gate as 5 if ready together, otherwise the next | 5 for climate inputs |
| 7 | **Hazards.** Wildfire; earthquakes with consequences; eruptions by type; floods, surge, tsunami, avalanche; slow hazards; rare world-scale events | 29 to 33, 38, runtime half of 82 | None | 2, 4, 5 |
| 8 | **Life and people.** One plant model with succession; food web capacities; species ranges; edges by cause; cycles in the ledger; settlement from the overlay and its footprint; felt temperature | 7, 43, 89 to 95, Chapter 1 calls | Generator gate for siting | 4, 5 |
| 9 | **Sea surface.** One wave climate; heightfield surf with continuous direction, foam and spray; the curl-mesh spike; tides from the real moon; drift on currents | 5, 6, 86 (tide), part of 50 | None for rendering | Heightfield surf: 2 only. Wave climate and tides: 5 |
| 10 | **The moon as a voxel world.** Per-world sphere geometry; moon generator; handoff on capture; ground speed inherited by launches; home in the moon's sky | 10, moon approach B | New generator gate, save step | 0 |
| 11 | **World layout planner.** One site record; horizon field; coverage placement of heroes, blue-noise tiers, sightline chain, one route solver with reveals; sky structures tied to ground tracks. See the section of that name | Owner direction 2026-11-28 | Stage A none; later stages the gate of 5 and 6 | Stage A: nothing. Later: 5 for the gate |

Order: 0, then 1, then 2 and 3 side by side, then 4, 5, 6, 7, 8. Project 9's
heightfield surf can run any time after 2. Project 10 is independent of the
climate chain and is the largest single piece; it can start whenever the
owner wants the moon more than the next link in the chain.

Why this order: project 0 fixes faults that distort every later comparison
(snow line, soil choice, storm tracks, seasons), costs little and needs no
gate. Project 1 makes the rest checkable. Project 2 removes repeated work
before anything adds load. Projects 5 and 6 share a generator gate so new
worlds change once.

Calls 9 and 54 (light from solar elevation; instruments in the world) ride
with projects 0 and 4 respectively. Call 66 is a statement of scope, not work.

## All chapters walked

Chapter 1 and Parts I to IV are reviewed. What remains before any planning:

1. The items marked to verify, in particular the temperature scale mismatch
   (Chapter 5 finding 1), rain not reaching soil (Part II finding 17), the
   two north conventions, and the tide's source.
2. The owner's answers on world-scale disasters and build damage (call 38),
   the scope of felt temperature (call 43), and instrument naming (call 73).
3. A final order across all 95 calls, split into independent projects each
   with its own plan; this document is a program, not one project.
4. A fresh-reader check of this document, then owner approval.

## World layout planner (project 11, added 2026-11-28)

**Owner's direction:** the world must look massive and make players want to
explore it at first sight, and that must come from procedural generation
first: placement and layout algorithms that are designed, not dice. Sky
structures (lift, foundry, twin habitat, mirror array, relay) are part of the
same layout as ground sites.

Status: proposal, not approved. Nothing built.

### What exists (audit 2026-11-28, by a read-only helper; file and line were reported by it and are not re-checked here)

Seventeen systems choose where things go. Sixteen follow one recipe: a private
cell lattice, a hash roll per cell, a jitter, a local admit test, and a private
cache.

| System | File | Cell | Method |
|---|---|---|---|
| Exploration sites | `worldgen/src/sites.rs` | 192 m | lattice, hash, curated admit |
| Civilization holds | `civilization.rs` | 512 m | best of candidates by moisture, flood, relief |
| Walled towns | `civilization/city.rs` | 2048 m | 45 % roll, jitter |
| Households | `households.rs` | 256 m | hash, flatness |
| Valley hamlets | `valley.rs` | line of 16 x 70 m | steepest descent |
| Anchor districts | `ruins.rs` | 1024 m | hash, 38 % admit |
| Freight market | `planet_freight.rs` | rings from spawn | ring search |
| Wayside finds | `wayside.rs` | 48 m | hash, 55 % admit (off at the current generator) |
| Surveyor monuments | `surveyor.rs` | 640 m | hash, jitter |
| Vistas (arches, stacks) | `vistas.rs` | 640 m | hash, skip 62 % |
| Karst chambers | `karst.rs` | 160 m | hash, skip 68 % |
| Dungeon complexes | `dungeon.rs` | 144 m | hash, 34 % empty |
| Hell gates | `hell_gate.rs` | 640 m | jittered lattice |
| Lakes | `lakes/plan.rs` | 288 m, 56 m | two lattices |
| Orbital corridors | `app/src/world/orbital.rs` | 4096 m | hash, spacing; a flat lattice in the app, not on the planet graph |
| Civilization roads | `civilization/routes.rs` | 16 m grid | Dijkstra, cost from grade, slope, riparian |
| Surface routes | `surface/routes/survey.rs` | 6 m grid | A*, grade refusal, pull and fillets |

Findings that shape the design:

1. **Nothing in the generator knows what can be seen from where.** No line of
   sight, horizon or viewshed exists. The "vistas" system rolls dice for arches;
   it does not test that anything is visible. Skyline emitters hand silhouette
   boxes to the renderer with no occlusion test.
2. **No shared site record.** Twelve separate site structs. Systems avoid each
   other only through pairwise reserve checks (`ruins::reserves`,
   `valley::reserves`, `surveyor::reserves`, and others).
3. **Six settlement placers** and **two road solvers with different cost
   functions**, plus footpaths and bridges.
4. **Spawn ignores everything built.** `planetary::spawn_point` takes the first
   dry, gentle node near +X. It does not look at roads, sites or views, and it
   reads a review module from shipping code.
5. **Sky and ground are unrelated.** Orbital corridors use their own flat
   lattice; no ground feature knows where a sky structure passes.
6. The planet solve already exposes what a planner needs: `planetary::Mesh`
   (directions, weighted neighbours, area) and per-node state on `World`
   (height, rain, temperature, flow with receiver, discharge and order). A new
   per-node field is one more vector filled during the solve.
7. Side finding, not this project's to fix: the gate registry calls several
   gates dormant (701, 702, 134, 250, 356) that the code runs at the current
   generator because gates compare with `>=`. The registry or the comments are
   stale.

### Intent

One planner decides where every notable thing goes, from the orbit down to a
cairn, using what the player will see as the objective and physical cause as
the rule. Its results are numbers that can be checked before anyone plays.

### Goals

- From any walkable place the player sees at least one hero landmark, and
  something new lies within a short walk in every direction.
- Arriving anywhere reveals where to go next. No dead ends.
- Big things read big: they stand alone, touch the ground somewhere, and are
  met by a composed first view.
- Sky structures and ground features explain each other.
- Fewer things, better placed. The planner removes as well as adds.

### Non-goals and anti-goals

- No hand-placed worlds and no per-seed authored fixes.
- No eighteenth placer. From its gate onward the planner is the only live
  placement system; nothing new is added beside it.
- No new far-field renderer. Landmarks reach the horizon through the existing
  skyline and megastructure paths.
- Not more content. If the measured world already has too much competing for
  the eye, the first result of this project is deletion from new worlds.

### Constraints

- Old generator versions must keep producing identical worlds, so the
  seventeen existing placers stay as frozen code below the new gate. "Absorb"
  means: from the new gate, each kind of thing is placed by the planner and the
  old function is not called. Gates compose through the feature table; no
  exact-match version.
- A new gate is claimed in `docs/worldgen/GENERATOR_GATES.md` first. It should
  be the same gate as projects 5 and 6 so new worlds change once.
- All solve work is offline (planet solve or site-plan cache). Nothing per
  frame, nothing per step.
- Deterministic: counted work, ordered containers, positional hashes.
- New named places (a fallen relay wing, slag fields, a sky-spanning ring)
  need the owner's approval before they enter any table.

### Approaches considered

- **A. Keep the placers, add rules between them.** Cheapest, but visibility
  and spacing across kinds cannot be solved by pairwise reserve checks; this is
  how the present state arose.
- **B. One planner with a shared site record and a visibility field (chosen).**
  One objective, one spacing solve, one route cost. Costs a gate and a
  migration of every kind of site.
- **C. Planner for heroes only, dice for the rest.** Smaller, but leaves the
  mid and small tiers competing with the heroes, which is the visible fault.

B is chosen. C is its first deliverable (stage B below), so the choice can be
revisited with numbers.

### Design

**1. Site record and registry.** One record for every placed thing: kind,
tier (hero, mid, small), position on the planet, footprint radius, height above
ground, quiet radius, the physical cause that put it there, and what it
connects to. Kinds and their tier, height, footprint, quiet radius and landform
needs live in one table (`assets/site_kinds.ron`); no kind ids in Rust.

**2. Horizon field.** For each solve node, the horizon elevation angle in 16
compass directions, with the planet's curvature, found by marching outward
along great circles over the solved heights. Three things follow from it
without any rendering:
- *Visible:* a thing of height `h` at node `s` is seen from node `p` when the
  elevation angle from `p` to its top exceeds `p`'s horizon toward `s`.
- *Openness:* mean horizon angle. Low is a prospect (wide view), high is a
  refuge (enclosed).
- *Depth layers:* how many distinct ridgelines stand behind one another in a
  direction, from the sequence of horizon steps along the march.

**3. Hero placement by coverage.** Candidates are nodes that satisfy a kind's
landform needs. Score of a candidate set = walkable area that sees at least one
hero. Choose by greedy maximum coverage with a minimum spacing and each hero's
quiet radius. Coverage is submodular, so greedy is within 63 % of the best
possible and is deterministic. The number of heroes is an output of a coverage
target, not an input.

**4. Mid and small tiers by blue noise, conditional on the tier above.**
Variable-radius Poisson sampling: radius shrinks along routes toward heroes and
in enclosed terrain, grows in open terrain and inside quiet radii (to
infinity: nothing competes with a hero). Constraint to satisfy: from any
walkable node, something new within a set walking time in at least three of
four quadrants.

**5. Sightline chain.** A directed graph: an edge from A to B when B is
visible from A's arrival point. Every site must reveal one to three others. A
site with none gets a beacon (small tier) on the best-seen node toward the
nearest hero. The chain is checked for dead ends and for islands.

**6. Routes with one cost function.** One path solver replaces the two road
solvers from the gate onward. Cost = distance x (grade, slope, water terms as
today) minus a reveal reward. The reveal reward favours a route on which the
target is hidden for a stretch and then appears at a distance where it
subtends a set angle. The node where the target first clears the horizon is the
route's **reveal point**; it is stored on the route.

**7. Composed reveals.** Each reveal point gets a small-tier marker chosen by
landform (crest, gap, clearing, ford) and a recorded view direction. These
points are also the capture poses for checking (see Evidence).

**8. Physical cause as a placement rule.**
- A lift anchor sits on the equator (a tether cannot stand elsewhere), at the
  highest stable ground there.
- Each sky structure has a ground track from its orbit on the rails. Ground
  features that belong to it (pylon lines, old launch works, debris) are
  candidates only inside a band along that track; debris is sorted along the
  direction of travel, heavier pieces further downrange.
- A mirror array's light patch is aimed at the basin with the largest
  viewshed on the night side of its track.
- Orbital corridors move from the app's flat lattice onto the planet frame so
  the above is possible.
- Structures at valley mouths and passes are turned so the sun rises through
  them on a solstice, from the rails' sun path.

**9. Spawn as a composed first view.** Spawn is the node, among safe ones,
with the best vista score: at least three depth layers, one hero visible off
centre, one route visibly leaving, and low sun behind the hero at dawn on the
first day.

**10. Regions from watersheds.** Catchments are the regions. Each gets one
hero kind and one accent; crossing a divide or a major river changes both, so
the boundary is itself a reveal.

**11. Scale rule in structure grammars.** Any surface of a hero within reach
of walkable ground carries human-scale trim at a 2 to 4 m rhythm (lamps,
rails, doors, steps). This is a rule the kinds table states and the structure
builders must honour, not a placement step.

### Evidence (project 1's rule applied here)

Planet lab layers: `openness`, `viewshed` (for a chosen site), `hero-cover`,
`interest` (walking time to the nearest unseen thing), `reveal` (reveal points
and routes). Lab command `layout` prints, per world:

| Number | Meaning | Target |
|---|---|---|
| Hero cover | share of walkable area that sees at least one hero | set after the baseline; first proposal 80 % |
| Next interest | median and 95th percentile walking seconds to something new | first proposal 90 s and 240 s |
| Chain dead ends | sites that reveal nothing | 0 |
| Chain islands | sites unreachable through the chain from spawn | 0 |
| Competing heroes | heroes inside another's quiet radius | 0 |
| Spawn vista | depth layers, hero visible, route visible | 3 or more, yes, yes |
| Site count by tier | how much is placed | reported; must not rise when cover rises |

Targets are proposals. The first deliverable measures today's worlds, and the
owner sets the targets from that baseline.

A contact sheet: one capture at every hero's reveal point and at spawn, taken
by the existing capture harness from the stored poses, for the owner's eyes.

### Fit with the swarm self-improvement brief (2026-11-28)

Another session owns that brief and the swarm files. This project supplies
inputs to its mechanisms and changes none of its files.

| Brief item | What this project gives it |
|---|---|
| Concept index (kill duplicate rows) | Three index lines with one owner each: *site placement* (the planner), *route cost* (the one solver), *visibility* (the horizon field). The audit table above is the list of what those lines replace. |
| Architecture rules as a landing lint | One new rule to lint from the gate onward: no new cell-lattice-plus-hash placer and no new site struct outside the planner module. |
| Behaviour oracle (`--headless-verify` hashes) | The plan is a deterministic, ordered site and route list, so its checksum per seed is a cheap scenario. A row either declares "layout unchanged" or names the seeds it changes. |
| Counters before milliseconds | Every number in the table above is a count or a ratio with no run-to-run noise. Solve cost is reported as node visits, with milliseconds second. |
| Visual oracle (fixed poses, image difference) | Reveal points and spawn are generated fixed poses. "No look change" rows must match the golden captures there. |
| Held-out checks (anti-gaming) | Acceptance runs on seeds that never appear in any row's notes. A builder cannot tune to them. |
| Seeded faults (score the checks) | Three faults the layout numbers must catch: delete one hero, move one reveal point 200 m, halve one quiet radius. |
| Predicted delta in the row | Each layout row states the expected change in hero cover, next interest and site count before it builds. |

### Stages

- **A. Measure today's worlds. No gate, no world change.** Horizon field and
  the lab layers and `layout` report, reading today's sites through a thin
  read-only listing of each existing placer into the site record. Output: the
  baseline numbers for three seeds and the first contact sheet. The owner sets
  targets from it. This stage may show that some existing kinds should simply
  be thinned.
- **B. Heroes and spawn behind the gate.** Horizon field on the solve; kinds
  table; coverage placement of heroes with quiet radii; composed spawn. Old
  hero-scale placers are not called at the new gate.
- **C. Mid and small tiers, chain and routes.** Blue-noise tiers, sightline
  chain, the one route solver with reveal reward, reveal points.
- **D. Sky and ground joined.** Corridors on the planet frame, ground tracks,
  anchor siting, sun alignment. New named places only with approval.
- **E. Reveal markers and the scale rule** in structure grammars.

Stage A can start at once and is independent of the climate chain. Stages B to
E wait for the shared gate with projects 5 and 6.

### Open, for the owner

1. Which new places may exist (fallen wing, slag fields, ring or arch)?
2. May new worlds have fewer settlements and finds than today if the numbers
   say they compete with the heroes?
3. Share the gate with projects 5 and 6, or take the next gate alone?
4. Targets, after the stage A baseline.

### Left to the builder

Great-circle march step and range for the horizon field; the exact vista
score weights; Poisson radius function; the data layout of the site-plan
cache. Each is checked by the numbers above, not by this document.
