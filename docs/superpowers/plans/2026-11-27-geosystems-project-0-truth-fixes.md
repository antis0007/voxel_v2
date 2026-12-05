# Geosystems Project 0: Truth Fixes Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Remove the confirmed faults that distort every later comparison in the Geosystems program: the planet temperature scale error on the runtime path, wall-time gates in two world-mutating loops, reversed moon boulder winding, and the missing improve-loop rules; and settle by evidence the four items that reading could not.

**Architecture:** Each task is a small, independent change in one or two files with no generator gate and no save change. Three tasks are investigations that end in a written finding, not an edit. Two items from the spec's project 0 are held back because another session is editing their files today.

**Tech Stack:** Rust workspace (`crates/app`, `crates/worldgen`, `crates/core`), Node tooling in `tools/axiom-dev`, wgpu/WGSL for the one shader constant.

**Spec:** `docs/superpowers/specs/2026-11-26-geosystems-program-design.md` (sections "Probe results" and "Projects and order", project 0).

## Global Constraints

- No generator gate may change: nothing here may alter generated blocks or heights. `crates/worldgen/src/soil.rs`, `ecology.rs` and `river_ice.rs` keep calling `ecology::heat_celsius`; their fix belongs to project 5's gate.
- No save-format change.
- Simulation results must not depend on wall time. Bound work with counts (`engine_core::time::UnitBudget` or an existing constant), never `Budget::has_time()` inside a loop that edits the world.
- No `unwrap`/`expect` outside tests and startup. No new dependencies. No new `env::var` switches.
- Never run `cargo fmt`.
- The tree is shared and dirty. Touch only the files a task names; commit only your own hunks through a temporary index (see memory note "Shared tree: commit via temp index"); do not repair other sessions' work.
- Tests: the project rule is that tests are added and run only on the owner's request. Approving this plan is that request for the tests named here and no others. Build the app tests in a separate target directory; a run takes ten minutes or more.
- Verification of a visual change is a same-pose before and after capture with `tools/Review-VisualDirection.ps1` and a unique `-Label`.

## Review Focus

1. A Hills (non-planet) world must read exactly the same air temperature as before Task 1; only planet worlds change.
2. A planet column whose generator temperature is outside -25..27 C (hot or cold planet dials) stays clamped as today; Task 1 must not invent values outside what `heat01` can carry.
3. Two peers stepping the same world from the same save must place the same snow, ice and lava after Tasks 2 and 3, including when one machine is far slower.
4. A boulder under 0.2 m (octahedron) and one over (icosahedron) must both wind outward after Task 4.
5. The new improve-loop rules must not flag tests, examples, or read-only loops.

## Held back (do not start)

- **One calendar and tilt (spec calls 8 and 42).** `crates/app/src/simulation/climate.rs`, `world/mood.rs` and `world/weather.rs` were edited by another session on 2026-11-27 between 19:22 and 19:59: a shared `YEAR_DAYS` constant and per-hemisphere seasons already exist there. What remains after that session lands: `YEAR_DAYS` is 20 and the orbit in `assets/star_systems.ron` gives 24 solar days; `weather_params` still sets `year_fraction` from a hash of the seed; the tilt dial is read separately from the rails. Plan this once those files are quiet.
- **Weather pole (spec probe: north conventions).** Same files, and it needs the orbit capture from Task 7 first.

---

### Task 1: Planet air temperature in degrees Celsius

**Files:**
- Modify: `crates/worldgen/src/planet_climate.rs` (beside `Climate::heat01`)
- Modify: `crates/worldgen/src/landscape.rs` (beside `lapse_heat`)
- Modify: `crates/app/src/simulation/climate.rs` (the two `ecology::heat_celsius(heat)` call sites in `ambient_parts` and `season_at`)
- Test: `crates/worldgen/src/planet_climate_tests.rs`, `crates/app/src/simulation/climate_tests.rs`

**Interfaces:**
- Produces: `planet_climate::celsius_of_heat01(heat: f64) -> f64` (exact inverse of `heat01` on its unclamped range: `heat * 52.0 - 25.0`); `landscape::heat_to_celsius(cfg: &WorldSampleConfig, heat: f32) -> f32` (planet worlds: `celsius_of_heat01`; every other world: `ecology::heat_celsius`, unchanged).

- [ ] **Step 1: Write the failing tests**

```rust
// planet_climate_tests.rs
#[test]
fn heat01_round_trips_in_celsius() {
    for c in [-25.0, -9.4, 0.0, 12.5, 27.0] {
        let climate = Climate { annual_c: c, winter_c: c, wet: 0.5 };
        assert!((celsius_of_heat01(climate.heat01()) - c).abs() < 1e-9, "{c}");
    }
}
```

```rust
// climate_tests.rs: use the file's existing planet config helper and a
// column at sea level; compare with the generator's own value.
#[test]
fn planet_ambient_mean_matches_the_generator_climate() {
    // mean_c at the surface must be within 0.5 C of
    // planetary::climate_at(cfg, dir).annual_c lapsed to that height,
    // plus the seasonal term the test zeroes by choosing the equinox day.
}

#[test]
fn hills_ambient_is_unchanged() {
    // For a non-planet cfg, heat_to_celsius(cfg, h) == ecology::heat_celsius(h)
    // for h in [0.0, 0.25, 0.5, 1.0].
}
```

- [ ] **Step 2: Run them and see them fail**

Run: `cargo test -p engine_worldgen --lib heat01_round_trips_in_celsius`
Expected: FAIL, `celsius_of_heat01` not found.

- [ ] **Step 3: Add `celsius_of_heat01` and `heat_to_celsius`, and switch the two call sites in `simulation/climate.rs` to `landscape::heat_to_celsius(&cfg, heat)`**

- [ ] **Step 4: Run the tests**

Run: `cargo test -p engine_worldgen --lib heat01_round_trips_in_celsius` then `cargo test -p minecraft_style_voxel_prototype --lib simulation::climate`
Expected: PASS. Existing `climate_tests` must still pass; a test that pinned the old planet value is updated only if it asserted the wrong scale, and the commit message says so.

- [ ] **Step 5: Commit** (`climate: planet ambient temperature uses the generator's Celsius scale`)

### Task 2: Snow and ice scan bounded by counts

**Files:**
- Modify: `crates/app/src/simulation/storms.rs` (`SLICE`, `cover`, `scan`)
- Test: `crates/app/src/simulation/storms_tests.rs`

**Interfaces:**
- Produces: `cover(world, centre, rain, clock)` and `scan(world, column, scale, pristine)` without a `Budget` parameter; `tick` keeps its signature and ignores wall time for these calls.

The scan is already bounded by `COLUMNS_PER_STEP` columns per step, `SCAN_UP_M + SCAN_DOWN_M` cells per column and `DIRTY_LIMIT` edits. Remove `SLICE`, `budget.child(SLICE)` and all three `has_time()` checks; keep the `DIRTY_LIMIT` and loaded-chunk checks.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn snow_cover_does_not_depend_on_wall_time() {
    // Two identical worlds, same seed and clock sequence, cold precipitation.
    // Run 600 fixed steps of storms::tick on each, giving one a
    // Budget::wall(Duration::ZERO) and the other Budget::wall(1 s).
    // The sets of changed voxels must be equal.
}
```

- [ ] **Step 2: Run it and see it fail** (`cargo test -p minecraft_style_voxel_prototype --lib snow_cover_does_not_depend_on_wall_time`; expected FAIL: the zero-budget world places nothing)
- [ ] **Step 3: Remove the wall-time bound as described**
- [ ] **Step 4: Run the test and the existing `storms_tests`** (expected PASS)
- [ ] **Step 5: Commit** (`storms: bound the snow scan by counts, not wall time`)

### Task 3: Eruption lava bounded by counts

**Files:**
- Modify: `crates/app/src/world/volcanism.rs` (`tick`)
- Modify: the one caller of `volcanism::tick` (find with `rg "volcanism::tick"`)

**Interfaces:**
- Produces: `volcanism::tick(world, eye_m, day, blocks, chunks)` without a `Budget`.

The lava loop is already bounded: `LAVA_PER_STEP * 60` hash trials per erupting vent, and vents come from `vents_near_for` within `REACH_M`. Delete the `if !budget.has_time() { continue; }` gate. Add a fixed cap of 4 erupting vents per step, taken in the order `vents_near_for` returns after sorting by `vent_key`, so the cap is deterministic.

- [ ] **Step 1: Write the failing test** in the file's test module (create `#[cfg(test)] mod tests` at the end if absent): build a planet world at a generator at or above `volcano::VERSION`, find a vent and a time where `eruption(seed, v, t) > 0`, and assert that two runs of `tick` with the old zero and one-second wall budgets would differ is no longer expressible: the test calls the new signature twice on identical worlds and asserts equal `blocks` sets, and asserts the set is non-empty.
- [ ] **Step 2: Run it and see it fail** (does not compile: signature still takes `Budget`)
- [ ] **Step 3: Make the change and update the caller**
- [ ] **Step 4: Run** `cargo test -p minecraft_style_voxel_prototype --lib volcanism` (expected PASS)
- [ ] **Step 5: Commit** (`volcanism: bound eruption edits by counts, not wall time`)

### Task 4: Moon boulders wind outward

**Files:**
- Modify: `crates/app/src/planet/ground_mesh.rs` (`Rocks::push`)

In `Rocks::push` the basis `(e1, up, e2)` is left-handed, so every face winds inward while the stored normal is flipped outward. Keep the shapes: when the computed normal had to be flipped, emit the triangle as `[a, c, b]` instead of `[a, b, c]` (points, colours and uvs in that order).

- [ ] **Step 1: Write the failing test** in the file's test module:

```rust
#[test]
fn boulder_triangles_wind_with_their_normals() {
    for (size, shape) in [(0.1, 7_u32), (0.6, 11), (2.5, 9_001)] {
        let mut rocks = Rocks::default();
        rocks.push(DVec3::new(0.3, 0.9, 0.2).normalize() * 4_000.0, size, shape, [0.5; 3]);
        for (tri, n) in rocks.points.chunks_exact(3).zip(rocks.normals.chunks_exact(3)) {
            let geometric = (tri[1] - tri[0]).cross(tri[2] - tri[0]);
            assert!(geometric.dot(n[0]) > 0.0);
        }
    }
}
```

(If `Rocks` has no `Default`, construct it the way `ground_mesh.rs` does.)

- [ ] **Step 2: Run it and see it fail** (`cargo test -p minecraft_style_voxel_prototype --lib boulder_triangles_wind_with_their_normals`)
- [ ] **Step 3: Emit flipped faces in reversed order**
- [ ] **Step 4: Run the test** (expected PASS)
- [ ] **Step 5: Capture** before and after with `VOXEL_PLANET_FLIGHT_REVIEW=1 VOXEL_PLANET_BODY_REVIEW="moon,0,day,-0.1"` and `--benchmark-world=planet --benchmark-seed=2738958700 --benchmark-review-time=0.4`; record in the commit message whether the boulders look different. Reading did not establish that winding is what the owner saw.
- [ ] **Step 6: Commit** (`moon: boulder triangles wind outward`)

### Task 5: Improve-loop rules for wall-time gates and unordered iteration

**Files:**
- Modify: `tools/axiom-dev/improve-cli.mjs` (`rules`, `usage`)
- Modify: `tools/axiom-dev/swarm-feeder.mjs` (`RULE`)
- Modify: `tools/axiom-dev/IMPROVE_LOOP.md` (tier table)

**Interfaces:**
- Produces: chore kinds `wall-budget` and `map-order`.

```js
{ kind: "wall-budget", pattern: String.raw`\.has_time\(\)|Budget::wall\(|\.child\(`, tier: "opus-low",
  paths: ["crates/app/src/simulation", "crates/app/src/world", "crates/sim"],
  rule: "Simulation results must not depend on wall time; bound world edits by counted units.",
  ask: "Decide whether this wall-time bound sits in a loop that edits world or simulation state. If it only bounds read-only work, loading or presentation, reply NO CHANGE with the reason. If it bounds edits, replace it with a counted bound (UnitBudget or an existing per-step constant) that gives the same work on every machine." },
{ kind: "map-order", pattern: String.raw`for\s+\(?[^)]*\)?\s+in\s+&?(mut\s+)?[\w.]+\.(iter|values|keys|iter_mut|values_mut|drain)\(\)`, tier: "opus-low",
  paths: ["crates/app/src/simulation", "crates/app/src/world", "crates/sim", "crates/netcode"],
  rule: "No HashMap iteration order in anything saved, replicated or simulated.",
  ask: "Find the type of the collection iterated here. If it is a Vec, BTreeMap, slice or other ordered container, or the loop's result does not depend on order (a sum, a max with a total order, a set insert), reply NO CHANGE with the reason. If it is a HashMap, HashSet or FastMap and order can reach saved, replicated or simulated state, sort the keys first or switch to an ordered container." },
```

`RULE` in `swarm-feeder.mjs` gains the two matching one-line instructions.

- [ ] **Step 1: Run** `node tools/axiom-dev/improve-cli.mjs scan --kind wall-budget --limit 5` (expected: error or empty, kind unknown)
- [ ] **Step 2: Add the two rules, the usage text and the doc rows**
- [ ] **Step 3: Run the same scan** (expected: JSON rows including `crates/app/src/world/volcanism.rs` and `crates/app/src/simulation/storms.rs` if Tasks 2 and 3 have not landed; neither if they have) and `node tools/axiom-dev/improve-cli.mjs scan --kind map-order --limit 5` (expected: valid JSON, no rows under a `#[cfg(test)]` line)
- [ ] **Step 4: Run** any existing `tools/axiom-dev/*.test.mjs` that imports `improve-cli` or `swarm-feeder` with `node --test`
- [ ] **Step 5: Commit** (`axiom-dev: improve-loop rules for wall-time gates and unordered iteration`)

### Task 6: Finding: moon tone tiles from orbit

**Files:**
- Create: `docs/reviews/2026-11-27-moon-far-tone.md`

Read-only. The owner's orbit screenshot shows coarse square tone tiles on the moon's lit disc. Find which path draws the moon at that distance (sky sprite in `celestial_bodies.wgsl`, or the body ground mesh from 3.0 SOI in `planet/ground_mesh.rs` and `body_ground` in `world_shader.wgsl`), which lookup produces the tone, and at what footprint it is sampled. The note states the path, the cause with file and line, and the smallest fix; or states plainly what could not be determined. No source edit.

- [ ] **Step 1: Trace and write the note**
- [ ] **Step 2: Commit** (`review: moon far tone finding`)

### Task 7: Finding: weather pole and high-latitude light, by capture

**Files:**
- Create: `docs/reviews/2026-11-27-weather-pole-and-polar-light.md`

Read-only plus captures. Two questions the code reading left open:

1. Climate measures latitude from body +Y (`PlanetAxis::EARTHLIKE`), runtime weather from -Z (`weather_params`, `synoptic::NORTH`, `GLOBE_NORTH` in `globe_shell.wgsl`). One orbit capture of a planet world with ice caps visible: do the cloud belts circle the ice caps or cross them? List every site that would change to align them.
2. At a pose above 70 degrees climate latitude near the summer solstice day, at local solar time 0.0: is the sun drawn above the horizon while the ground is lit as night?

The note records the capture commands, the image paths under `target/reviews/`, and a yes or no for each question.

- [ ] **Step 1: Captures and note**
- [ ] **Step 2: Commit** (`review: weather pole and polar light findings`)

### Task 8: Finding: one planet radius

**Files:**
- Create: `docs/reviews/2026-11-27-planet-radius-constants.md`

Read-only. `assets/star_systems.ron` derives the home mass from R = 20,371 m in its comment; `engine_core::cube_sphere::atlas::RADIUS_M` is 30,558 m. Establish which radius the rails' gravity, the moon's orbit and sphere of influence, and surface gravity actually use (`crates/space`, `app/src/planet/influence.rs`), and whether surface gravity at 30,558 m is still 9.81. The note states each consumer with file and line and whether the comment is stale or the mass is wrong.

- [ ] **Step 1: Trace and write the note**
- [ ] **Step 2: Commit** (`review: planet radius constants finding`)

---

## Execution with the Axiom swarm

The swarm on port 4377 takes rows from `target/axiom-dev/swarm-auto-matrix.md` and builds pinned rows first. After owner approval:

1. Append one row per task with `appendInitiativeRows` (`tools/axiom-dev/swarm-feeder.mjs`); each row's note names this plan file and its task number in backticks, and the task's acceptance line.
2. Pin Tasks 1 to 5 (`POST /ctl/pin/<id>`, header `x-swarm-ctl: 1`). Tasks 6 to 8 are read-only and run as scout rows.
3. Tasks 1, 2 and 3 are determinism- or climate-sensitive, so they get the Google cross-review the swarm already runs for such rows.
4. Task 2 touches `storms.rs`, which another session edited today: leave it unpinned until that session's work is committed or the owner says to proceed.
