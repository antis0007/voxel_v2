# Geosystems Project 2a: Weather Record and Wind (CPU side) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Weather at a place is computed once and read by everyone, storms are found without walking the whole list, the wind belts come from one profile, and one table says what each wind speed does.

**Architecture:** Ground weather becomes a pure function of position defined on a world-aligned 64 m lattice: the value anywhere is the bilinear blend of its four lattice corners. A cache around the player stores corner values so most reads are a lookup; a read outside the cache evaluates its four corners directly and gets the same answer. `CloudSky` gains a per-face cell index so a sample touches only storms that can reach it. Belt latitudes move into one table read by the pressure forcing, the cloud drift and storm steering.

**Tech Stack:** Rust (`crates/app/src/world/weather*`, `crates/worldgen/src/sphere/weather`), RON tables in `assets/`.

**Spec:** `docs/superpowers/specs/2026-11-26-geosystems-program-design.md` (rules A and C; calls 13, 47, 48, 52; "Projects and order" row 2).

## Scope: project 2 is split in two

Project 2 in the spec also covers grass and tree motion on instanced ground cover (calls 14 and 15). That half is renderer work in `world_shader.wgsl` and `terrain_detail_shared.wgsl`, which peer sessions are editing now, and it rests on moving ground cover to instances, which needs a measured spike first. It gets its own plan, **2b**, written after this plan lands and the spike is measured. 2a produces what 2b draws: the wind field, the gust fronts and the strength table.

## Global Constraints

- No generator output changes and no save change. `planet_climate::belt_wet` is generator code: it is **not** switched to the shared profile here; it joins at the project 5 gate.
- Weather values must not depend on where the cache is centred, on frame time or on thread timing. The lattice is world-aligned; the cache only stores what the function already defines.
- No wall time in loops that fill the cache: bound by a counted number of corners per step (`engine_core::time::UnitBudget`).
- One implementation: `wind_at` keeps its name and callers; its body changes. No second wind function, no parallel "v2".
- A record field exists only if something computes it and something reads it in this plan. Later projects add their fields with their producers.
- Content in RON. Row ids in the wind table are plain lower-case words; nothing player-visible is added, so no new names need approval.
- Peer sessions have uncommitted edits in `world/weather.rs`, `sphere/weather/clouds.rs`, `simulation/storms.rs`, `world/mood.rs`. Tasks that touch those files re-read them first, keep peer hunks, and are fed to the swarm only when the owner says those files are quiet. Task 5 touches none of them and can start at once.
- Never `cargo fmt`. Tests listed here run only with the owner's approval of this plan.
- Cloud drift and storm tracks change slightly in Task 4, so it needs a before and after orbit capture from one pose.

## Review Focus

1. A read exactly on a lattice line or corner: must return the corner value, with no seam between cells (test with points at multiples of 64 m, negative and positive).
2. Negative and very large coordinates: cell index uses floor division, never `as i32` truncation toward zero.
3. Two players far apart in one session: each reads the same wind at the same place whichever cache serves it (test: evaluate with the cache centred at two different places, compare bit for bit).
4. A storm wider than one index cell or straddling a cube face edge: the index must list it in every cell it can reach (test against the full walk on random points, exact equality).
5. Off-planet worlds (no planet sky): the record still works from the day's dials; `planet = None` is a first-class path, not an early return to zero.

---

### Task 1: Storm bucket index (rule C)

**Files:**
- Create: `crates/worldgen/src/sphere/weather/index.rs`
- Modify: `crates/worldgen/src/sphere/weather/clouds.rs` (`CloudSky`, `at`, `density`, `advection`, the wind method, `tornadoes_near`)
- Modify: `crates/worldgen/src/sphere/weather/mod.rs` (module line)

**Interfaces:**
- Produces: `index::StormIndex::build(storms: &[Storm]) -> StormIndex`; `StormIndex::near(&self, p: DVec3) -> &[u16]` (indices into the storm list, ascending). Cells: 6 cube faces x 8 x 8.
- `CloudSky` stores the index; every loop `for s in &self.storms` that begins with `s.local(p)` and the `r2 > 16.0` reject becomes a loop over `self.index.near(p)`.

- [ ] **Step 1: Write the failing test** in `index.rs`

```rust
#[test]
fn indexed_sky_matches_full_walk_exactly() {
    for (seed, time) in [(7u32, 40.0), (2738958700, 912.5)] {
        let sky = CloudSky::at(seed, PlanetAxis::EARTHLIKE, 0.3, time);
        for i in 0..20_000 {
            let p = fibonacci_dir(i, 20_000);
            assert_eq!(sky.density(p).to_bits(), sky.density_full_walk(p).to_bits());
            assert_eq!(sky.advection(p), sky.advection_full_walk(p));
        }
    }
}
```

`density_full_walk` and `advection_full_walk` are `#[cfg(test)]` copies of today's loops, kept only as the oracle.

- [ ] **Step 2: Run** `cargo test -p engine_worldgen indexed_sky` and see it fail to compile.
- [ ] **Step 3: Implement `StormIndex`.** A storm is listed in every cell whose bounding cone can come within the storm's reach (`r2 <= 16.0` in the storm's local units; convert with the storm radius). Be conservative: listing a storm in an extra cell is harmless, missing one is a wrong sky. Ascending order keeps the blend order. Results are not bit-identical: the full walk keeps Gaussian tails beyond the template reach and the index drops them, so the contract is agreement within 1e-9 (measured worst 8.5e-10 over 60,000 directions with `storm_index_check`).
- [ ] **Step 4: Switch the loops,** run the test.
- [ ] **Step 5: Measure** `density` over 1,000,000 points before and after with a throwaway `#[ignore]` timing test (pinned to a performance core, three runs each, best). Record both numbers in the commit message. If the index is not faster, stop and report; do not land it.
- [ ] **Step 6: Commit.**

### Task 2: Weather as a lattice function with a cache (rule A)

**Files:**
- Create: `crates/app/src/world/weather/record.rs`
- Modify: `crates/app/src/world/weather.rs` (`wind_at`, `updraft_at`, module line)
- Modify: `crates/app/src/world.rs` (own the cache; one `refresh` call per simulation step)

**Interfaces:**
- Produces:

```rust
pub const CELL_M: f64 = 64.0;
#[derive(Clone, Copy)]
pub struct Corner { pub wind_ms: Vec2, pub calm_ms: f32, pub cumulonimbus: f32, pub tornado: f32 }
/// The defining function: weather at one lattice corner. Pure in its arguments.
pub fn corner(day: &DayNightCycle, planet: Option<WorldSampleConfig>, ix: i64, iz: i64) -> Corner;
pub struct WeatherCache { /* 33 x 33 corners, key = (seed, step, origin cell) */ }
impl WeatherCache {
    pub fn refresh(&mut self, day: &DayNightCycle, planet: Option<WorldSampleConfig>, centre_xz_m: DVec2, budget: &mut UnitBudget);
    pub fn sample(&self, day: &DayNightCycle, planet: Option<WorldSampleConfig>, xz_m: DVec2) -> Corner;
}
```

- `wind_at(day, planet, xz_m)` keeps its signature and returns `sample(..).wind_ms` times the gust term of Task 3. Its six callers do not change.
- `corner` builds the synoptic controls and takes the planet sky once per corner. `sample` takes neither when the four corners are cached.

- [ ] **Step 1: Write the failing tests** in `record.rs`

```rust
#[test]
fn value_does_not_depend_on_cache_centre() {
    let (day, planet) = test_world();
    let p = DVec2::new(-1234.5, 987.25);
    let mut a = WeatherCache::default(); a.refresh(&day, planet, p, &mut UnitBudget::unlimited());
    let mut b = WeatherCache::default(); b.refresh(&day, planet, p + DVec2::new(700.0, -450.0), &mut UnitBudget::unlimited());
    let far = WeatherCache::default();                       // nothing cached: evaluates corners directly
    let (x, y, z) = (a.sample(&day, planet, p), b.sample(&day, planet, p), far.sample(&day, planet, p));
    assert_eq!(x.wind_ms.to_array().map(f32::to_bits), y.wind_ms.to_array().map(f32::to_bits));
    assert_eq!(x.wind_ms.to_array().map(f32::to_bits), z.wind_ms.to_array().map(f32::to_bits));
}
#[test]
fn corners_are_exact_and_cells_join() {
    let (day, planet) = test_world();
    let cache = WeatherCache::default();
    for (ix, iz) in [(0, 0), (-1, 0), (-40, 17), (1_000_000, -1_000_000)] {
        let at = cache.sample(&day, planet, DVec2::new(ix as f64 * CELL_M, iz as f64 * CELL_M));
        assert_eq!(at.wind_ms, corner(&day, planet, ix, iz).wind_ms);
    }
}
```

- [ ] **Step 2: Run** and see them fail.
- [ ] **Step 3: Implement `corner`** by moving the body of today's `wind_at` (up to, not including, the gust line) and the tornado term of `updraft_at` into it, evaluated at the corner's position.
- [ ] **Step 4: Implement the cache.** `refresh` re-centres when the centre moves more than 8 cells from the origin or the weather step key changes; it fills at most `budget` corners per call, nearest first, and marks the rest empty. `sample` uses cached corners where present and calls `corner` for any missing one. Blend with `f32` bilinear weights computed the same way on both paths.
- [ ] **Step 5: Switch `wind_at` and `updraft_at`,** run the tests.
- [ ] **Step 6: Count the saving.** Add a counter of `corner` evaluations and of `sample` calls to the existing benchmark stage line (`stages_ms` print). Run one 20 s benchmark before and after at the default pose; record evaluations per step in the commit message.
- [ ] **Step 7: Commit.**

What changes for the player: wind now varies smoothly over 64 m instead of being exact at every point. Cyclone eyes and tornado cores are narrower than that, so `tornado` is carried per corner and `updraft_at` keeps evaluating the tornado core exactly at the query point (it is a short list after Task 1). State this in the commit message.

### Task 3: Terrain shaping and moving gust fronts (calls 13 and 48, the part with data today)

**Files:**
- Modify: `crates/app/src/world/weather/record.rs`
- Modify: `assets/climate.ron` (`ground` block), `crates/content/src/climate.rs` (matching fields)

**Interfaces:**
- Consumes: `Corner` from Task 2; the heightfield and canopy through the existing `column_reader`.
- Produces: `Corner.shelter: f32` (0.25 to 1.6 multiplier on speed); `record::gust(day, xz_m, wind_ms) -> f32`.

Terrain shaping per corner, all closed form from the ground within 128 m: speed-up over crests and through gaps (positive curvature across the wind), slack in the lee (ground rising upwind), slack under canopy (vegetation density at the corner), lighter at night (solar hour, a factor 0.75 at midnight easing to 1.0 at midday). New dials in `ground`: `crest_gain: 0.35`, `lee_slack: 0.5`, `canopy_slack: 0.6`, `night_factor: 0.75`.

Gusts become fronts that travel downwind on the simulation clock: `gust = 1 - range + 2 * range * noise((along - speed * t) / gust_cell_m, across / (3 * gust_cell_m))`, where `along` and `across` are the position resolved on the wind direction and `t` is simulation seconds. This replaces the fixed positional pattern, and is the exact formula 2b will evaluate in the shader so the grass bends where the game says the gust is.

- [ ] **Step 1: Failing tests:** a corner on a ridge crest across the wind has `shelter > 1.0` and one 100 m in its lee has `shelter < 1.0` (build a synthetic ridge with the test world helper); `gust` at `(p, t)` equals `gust` at `(p + wind * dt, t + dt)` within 1e-4.
- [ ] **Step 2: Run,** fail.
- [ ] **Step 3: Implement** shelter in `corner`, `gust` as a free function, and use it in `wind_at`.
- [ ] **Step 4: Run** tests; fly the glider across a ridge in the live engine (workbench loop) and confirm lift side and lee side differ. Report what was seen.
- [ ] **Step 5: Commit.**

Not here: sea and lake breezes and thermal slope winds need the land and water surface temperatures of the surface energy budget (call 25), which arrive with project 5. They are added to `corner` then.

### Task 4: One belt profile for the runtime models (call 47)

**Files:**
- Create: `crates/worldgen/src/sphere/weather/belts.rs`
- Modify: `crates/worldgen/src/sphere/weather/forcing.rs` (the `belts` closure), `clouds.rs` (`zonal`), `storms.rs` (steering turn latitudes)
- Modify: `assets/climate.ron` (new `belts` block), `crates/content/src/climate.rs`

**Interfaces:**
- Produces: `belts::Profile { equator_low_deg: 0.0, high_deg: 30.0, storm_low_deg: 60.0, sun_follow: 0.35 }` loaded from `assets/climate.ron`; `Profile::pressure(lat_deg, subsolar_deg) -> f64`; `Profile::zonal(lat_deg, subsolar_deg) -> f64` (easterly trades between the equatorial low and the high, westerlies between the high and the storm low, easterlies poleward); `Profile::meridional(lat_deg, subsolar_deg) -> f64` (equatorward in the trades, poleward in the westerlies).

Today the three runtime models place the belts separately: pressure low at 0 and 60 and high at 30 and 90; cloud drift peaks at 12, 45 and 78; storm steering turns at 25 and 55. After this task all three read `Profile`, so trades, westerlies and storm recurvature sit on the same latitudes and follow the sun together.

- [ ] **Step 1: Failing test:** `zonal` changes sign at exactly `high_deg` and `storm_low_deg` (shifted by `sun_follow * subsolar`), `pressure` has its minimum at the equatorial low and at the storm low, and `meridional` points toward the equator at 15 degrees in both hemispheres.
- [ ] **Step 2: Capture "before":** orbit pose, default seed, three weather days, with the cloud-review harness.
- [ ] **Step 3: Implement `Profile`,** switch the three consumers, keep each model's own amplitude constants (only latitudes are shared).
- [ ] **Step 4: Capture "after"** from the same pose and days. Look at both sets. Expected: cloud bands and storm tracks shift by a few degrees; no band disappears; cyclones still recurve.
- [ ] **Step 5: Commit** with both capture paths in the message.

Done 2026-11-29 (uncommitted). What landed differs from the text above in four places:
- `Profile::at(dials, subsolar_deg)` carries the sun shift; `zonal`, `pressure` and `belt` take a latitude only. The first `zonal` shifted `|lat|` by the sign of the latitude and jumped at the equator whenever the sun was off it; it now measures from the equatorial low.
- `meridional` was removed: nothing read it. Add it with its first reader (Task 2 or 3).
- The cloud climatology (`background`) reads the profile too: convection on the equatorial low, the clear band 6 degrees short of the high, storm-track cloud 8 degrees short of the storm low, polar cover beyond it. Its ITCZ followed the sun by 0.45; it now uses `sun_follow` like everything else.
- Storm steering: `tropical.recurve_lat_deg` became `recurve_below_ridge_deg` (6.0), so recurvature sits on the equatorward flank of the shared ridge; frontal lows and highs are born relative to the ridge. With the sun over the equator every latitude is what it was (24, 34 to 48, 23 to 45).
- `Profile::pressure` still places the storm low at twice the high; `storm_low_deg` moves drift, cloud and polar cover but not pressure. Left as is to keep the forcing bit-identical; change it with the weather record.

Evidence: a scratch example (deleted) on seed 2738958700, whose season is frozen at subsolar 23.3 degrees north: the belt shift is 8.1 degrees, zonal-mean cloud now peaks at 7 (ITCZ), 62 N and 43 S (storm tracks), with minima at 31 N and about 12 S; before, by formula, 10.5, 52 and 24 in both hemispheres. On seed 7, of 3,303 tropical cyclone samples none moved east below 15 degrees and all moved east above 30. The home seed has no tropical cyclones at all (its seas never reach the genesis threshold). Orbit captures before and after at 1,500 and 3,000 m, three weather days: `target/planet-lab/belts-ab-1500.png`, `belts-ab-3000.png`; no band disappears, local cloud placement barely changes, and the frames are too low to read a latitude shift from.

### Task 5: Wind strength table (call 52)

**Files:**
- Create: `assets/wind_scale.ron`, `crates/content/src/wind_scale.rs`
- Modify: the consumers found in Step 1 (expected: `crates/app/src/soundscape.rs`, `crates/app/src/player/glide.rs`, `crates/app/src/world/industry.rs`, the render uniform that feeds `smoothstep(0.0, 7.0, length(local_surface_wind()))`)

**Interfaces:**
- Produces: `wind_scale::row(speed_ms: f32) -> Effects` interpolated smoothly between rows (no steps). `Effects` has one field per effect that has a reader in this task: `sound_gain`, `surface_chop` (replaces the 0 to 7 m/s smoothstep), `push` (replaces `push_min_ms` logic), `mill_power`. Thirteen rows from `calm` (0 m/s) to `hurricane` (33 m/s and above), speeds on the standard force scale.

- [ ] **Step 1: Inventory.** List every place a wind speed is compared with a literal or scaled by one, in Rust and WGSL, with file and line. This list goes in the commit message.
- [ ] **Step 2: Failing test:** `row` is continuous (no jump larger than 2 % between speeds 0.05 m/s apart from 0 to 60 m/s) and monotonic in `sound_gain` and `surface_chop`; the RON round-trips.
- [ ] **Step 3: Write the table** so that every reader gets the value it has today at today's speeds (this task moves numbers, it does not retune them). Switch the Rust readers. The WGSL reader gets `surface_chop` through the existing lighting uniform slot that carries wind, without a layout change; if no spare component exists, leave the shader literal, list it for 2b, and say so.
- [ ] **Step 4: Run** tests and the content validators.
- [ ] **Step 5: Commit.**

Later projects add columns with their readers: grass bend and branch motion (2b), whitecap cover and wave height (9), blown dust, snow and spray (3), fire run (7), what breaks (7).

---

## Order and swarm use

1. Task 5 now: it touches no peer-dirty file. Task 1 edits `sphere/weather/clouds.rs`, which a peer has uncommitted edits in, so it waits with Task 4 (corrected 2026-11-28; the first draft wrongly listed it as free).
2. Task 2, then Task 3: `world/weather.rs` is peer-dirty, so Task 2 waits for the owner's word that it is quiet. Task 3 follows Task 2.
3. Task 4 after the peer's `clouds.rs` and `storms.rs` edits are committed; it also needs the GPU for captures, so the main session takes the captures and a swarm row does the code.
4. Tasks 1, 2 and 4 get the Google cross-review (determinism-sensitive). Task 5's inventory step is a read-only pass and suits the cheap Google slot.

## After 2a: plan 2b

Wind field texture around the player filled from the record; gust fronts in the shader from the Task 3 formula; grass tip bend and normal tilt; trees in three motions; ground cover moved to instances. First step of 2b is a measured instancing spike on the low-power GPU, because ground cover is about a quarter of all triangles and the spec calls the move the largest performance win available; the spike decides the design.
