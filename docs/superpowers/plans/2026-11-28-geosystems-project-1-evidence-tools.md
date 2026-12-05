# Geosystems Project 1: Evidence Tools Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Every later geosystems project can be checked by a map, a number or a measured cost before anyone looks at a capture.

**Architecture:** The planet lab (`crates/worldgen/examples/planet_lab`) already draws five layers from the live generator. This project adds climate and soil layers and one numeric climate report to that same tool, reading the same public samplers the terrain uses (`planetary::climate_at`, `soil::soil_at`, `planetary::orbital_surface`). It then measures three shader additions on the low-power GPU and writes one acceptance line per design call into the spec. Nothing in the shipping binary changes.

**Tech Stack:** Rust (worldgen example binary), PowerShell capture and timing scripts, the Axiom swarm for the document rows.

**Spec:** `docs/superpowers/specs/2026-11-26-geosystems-program-design.md` (calls 44 and 75, rule E, "Projects and order" row 1).

## Global Constraints

- No generator output changes: the lab only reads. No gate, no save step.
- No new sampler and no second climate: layers call `planetary::climate_at` and `soil::soil_at`. If a value is not reachable through an existing public function, stop and report; do not copy a formula into the lab.
- No dormant code. A layer whose data does not exist yet is not added (see "Not in this project").
- Never run `cargo fmt`. Shared dirty tree: touch only the files a task names and keep peer edits.
- Tests: the project rule is no tests unless the owner asks. This plan lists three small tests; they run only if the owner approves them with the plan.
- Lab colour ramps are continuous, not banded. Isotherm lines are drawn on top as thin lines; the fill underneath stays smooth.
- Timing on this machine: pin to performance cores, interleave whole passes of before and after, report each side's best. Render scale below 50 % is silently clamped, so no run uses less than 50.
- Peer sessions own `world_shader.wgsl`, `globe_shader.wgsl` and the sky files this week. Task 4 measures through shader override copies and edits no shader in the tree.

## Review Focus

1. A place in the sea: `soil_at` returns `None`. The soil layer draws water there, not a default soil colour.
2. The poles and the chart seam: `climate_at` takes a body direction. A layer must convert chart metres with the lab's existing `chart_of` inverse, not assume a flat grid, or the globe view shows a seam.
3. Height: `climate_at` is sea-level climate. Layers apply `Climate::lifted(height above sea)` so mountains read cold; a test pins that a peak is colder than the shore below it.
4. The warm figure is derived, not sampled: the model stores annual mean and coldest period only. The layer legend and the report both say "warmest = annual + (annual - coldest)", so nobody reads it as a measured value.
5. Two worlds side by side (`--seed-b`): both images must share one ramp range or the comparison lies. The ramp range is fixed in code, never fitted to the image.

---

### Task 1: Climate layers in the planet lab

**Files:**
- Modify: `crates/worldgen/examples/planet_lab/field.rs` (`Cell`, `sample`)
- Modify: `crates/worldgen/examples/planet_lab/render.rs` (`Layer`, `GlobeLayer`, `patch`, `globe`)
- Modify: `crates/worldgen/examples/planet_lab/main.rs` (header comment listing layers)

**Interfaces:**
- Consumes: `planetary::climate_at(cfg: &WorldSampleConfig, dir: DVec3) -> planet_climate::Climate`, `Climate::lifted(self, lift: f64) -> Climate`, `Climate { annual_c, winter_c, wet }`.
- Produces: `Cell.climate: Climate` (already lifted to the cell's height); `Layer::{TempAnnual, TempCold, TempWarm, TempRange, Wet}` parsed from `temp-annual`, `temp-cold`, `temp-warm`, `temp-range`, `wet`; `render::temp_ramp(c: f32) -> Vec3`; `render::warm_c(c: Climate) -> f64`.

- [ ] **Step 1: Write the failing tests** in `render.rs` (`#[cfg(test)]`)

```rust
#[test]
fn temp_ramp_is_monotonic_in_warmth() {
    // Red channel never falls and blue never rises from -40 C to +40 C.
    let mut last = temp_ramp(-40.0);
    for i in 1..=80 { let c = temp_ramp(-40.0 + i as f32); assert!(c.x >= last.x - 1e-4 && c.z <= last.z + 1e-4); last = c; }
}
#[test]
fn warm_cold_bracket_the_annual_mean() {
    let c = Climate { annual_c: 8.0, winter_c: -4.0, wet: 0.5 };
    assert!((warm_c(c) - 20.0).abs() < 1e-9);
    assert!(Layer::parse("temp-range").is_ok() && Layer::parse("temp").is_err());
}
```

- [ ] **Step 2: Run** `cargo test -p engine_worldgen --example planet_lab temp_` and see both fail to compile.
- [ ] **Step 3: Add `climate` to `Cell`.** In `sample`, convert chart metres to a body direction with the inverse the lab already uses for `chart_of`, call `planetary::climate_at`, then `.lifted((g.top_m - SEA).max(0.0) as f64)`.
- [ ] **Step 4: Add the five layers.** `temp_ramp` is one fixed diverging ramp over -40 C to +40 C (deep blue, pale at 0 C, deep red), linear in between, clamped outside. `TempRange` uses the same hue family over 0 to 60 C of `2 * (annual - winter)`. `Wet` is a single-hue ramp over 0 to 1. On the three temperature layers draw a thin dark line where the value crosses a multiple of 5 C, with the 0 C line twice as heavy. Water cells draw the climate too (sea-surface air), slightly dimmed, so currents can bend isotherms visibly.
- [ ] **Step 5: Accept the same names in `GlobeLayer`** so `globe --layer temp-cold` works.
- [ ] **Step 6: Run the tests,** then produce `target/planet-lab/p1-temp-cold.png` and `p1-temp-range.png` with `cargo run --release -p engine_worldgen --example planet_lab -- globe --layer temp-cold` (and `temp-range`), and look at them. Expected: cold at both poles, warm belt at the equator, cold peaks on mountains.
- [ ] **Step 7: Commit** only these three files.

### Task 2: Numeric climate report (call 44 as numbers)

**Files:**
- Modify: `crates/worldgen/examples/planet_lab/stats.rs`
- Modify: `crates/worldgen/examples/planet_lab/main.rs` (new command `climate`)

**Interfaces:**
- Consumes: `Cell.climate` from Task 1, `field::par_rows`.
- Produces: command `climate [--samples 20000]` printing one JSON object; `stats::climate_report(cfg, samples) -> ClimateReport`.

- [ ] **Step 1: Write the failing test** in `stats.rs`

```rust
#[test]
fn climate_report_bands_cover_the_sphere() {
    let r = climate_report(&test_cfg(), 2000);
    assert_eq!(r.bands.len(), 9);                     // 10-degree bands of |latitude|
    assert!((r.bands.iter().map(|b| b.area_share).sum::<f64>() - 1.0).abs() < 0.02);
    assert!(r.bands[0].mean_annual_c > r.bands[8].mean_annual_c); // equator warmer than pole
}
```

- [ ] **Step 2: Run it** and see it fail.
- [ ] **Step 3: Implement `climate_report`.** Sample directions evenly on the sphere (Fibonacci lattice, deterministic). Latitude is measured from the generator's own pole (`PlanetAxis::EARTHLIKE`), not from a lab constant. Per 10-degree band report: area share, land share, mean annual, mean coldest, mean range for land and for sea separately. Also report: the direction and value of the largest land range, the mean land range minus mean sea range in the 40 to 70 degree bands, and the latitude of the warmest band.
- [ ] **Step 4: Print JSON** from the `climate` command. With two worlds, print both objects.
- [ ] **Step 5: Run** the test, then the command on the default seed, and save the output as `docs/reviews/2026-11-28-climate-report-baseline.json`. This file is the "before" every climate change in project 5 is compared with.
- [ ] **Step 6: Commit.**

Expected reading today (states what the current model does, not a pass mark): land range should exceed sea range at mid latitude; if it does not, record that as a finding for project 5, do not tune anything here.

### Task 3: Soil and ground-moisture layers

**Files:**
- Modify: `crates/worldgen/examples/planet_lab/field.rs` (`Cell`)
- Modify: `crates/worldgen/examples/planet_lab/render.rs` (`Layer`)

**Interfaces:**
- Consumes: `soil::soil_at(cfg, x: i32, z: i32) -> Option<SoilSample>` (`order: usize`, `order_name`, `sand`, `silt`, `clay`, `organic_pct`), `SurfaceMetadata.moisture` from `orbital_surface`.
- Produces: `Cell.soil: Option<(u8, [f32; 3])>` (order index; sand, silt, clay), `Cell.moisture: f32`; layers `soil`, `texture`, `moisture`.

- [ ] **Step 1: Write the failing test** in `render.rs`

```rust
#[test]
fn sea_cells_draw_as_water_on_the_soil_layer() {
    let sea = Cell { soil: None, ..Cell::test_wet() };
    assert_eq!(soil_colour(&sea), WATER_FLAT);
    assert_ne!(soil_colour(&Cell { soil: Some((0, [0.4, 0.4, 0.2])), ..Cell::test_dry() }), WATER_FLAT);
}
```

- [ ] **Step 2: Run it** and see it fail.
- [ ] **Step 3: Fill `Cell.soil` and `Cell.moisture`** in `sample`. `soil_at` takes voxel coordinates: use the same `(x / vm).floor()` the function already computes.
- [ ] **Step 4: Add the layers.** `soil`: one colour per order row, taken by index from a table of well-separated colours sized from the order count in `assets/soils.ron` at run time (index into a generated hue wheel; no hard-coded order ids or names in Rust). `texture`: sand, silt, clay as red, green, blue. `moisture`: the `wet` ramp from Task 1. `patch` prints a legend to stdout as JSON (`order index -> order_name -> colour`).
- [ ] **Step 5: Run** the test and `planet_lab patch --at spawn --layer soil`; look at the image and the legend.
- [ ] **Step 6: Commit.**

### Task 4: Low-spec cost of three unmeasured shader additions (finding, no source edits)

**Files:**
- Create: `docs/perf/2026-11-28-geosystems-shader-baselines.md`
- Create (scratch, not committed): override shader directories under `target/ab-p1/`

**What is measured** (rule E: each counts against the budget later slices get):

| Addition | Where | Off variant |
|---|---|---|
| Two far relief taps | `world_shader.wgsl`, the two `martin_relief_height(world_pos + toward * 22.0 / 70.0, ...)` calls | Override copy with both taps removed (shadow term = 1) |
| Cloud billow and toward-sun density sample per lit step (added 2026-11-22) | `cloud_shader.wgsl` march | Override copy with the extra sample removed |
| Rain strokes | The rain stroke pass (`mesh/models/precipitation.rs` and its shader) | Same weather with strokes switched off by the existing weather override, clouds unchanged |

- [ ] **Step 1: Use a copy of the newest `target/release-fast/minecraft_style_voxel_prototype.exe`** (the swarm's proof build) under a private name. Do not build: the disk had 7 GB free on 2026-11-28. Record its hash and timestamp in the note.

Trap found while planning: `tools/Measure-CloudPerformance.ps1` clears every `VOXEL_*` variable before launch, so `VOXEL_SHADER_DEV_DIR` and `VOXEL_GPU_POWER` set outside it are lost. Step 3 uses a scratch runner that passes the same benchmark arguments and sets those two variables itself, keeping the script's wait-for-quiet-GPU rule.
- [ ] **Step 2: Make three override directories** with `VOXEL_SHADER_DEV_DIR`: each is a full snapshot of the world and cloud shader files with exactly one addition removed. Diff each against the tree to confirm one change.
- [ ] **Step 3: Measure** with `tools/Measure-CloudPerformance.ps1` at 1280x720, `VOXEL_GPU_POWER=low`, weather `storm` for rain and clouds and `partly` for relief, 12 s after 10 s warm-up. Four interleaved passes of on/off per addition. Wait for a quiet GPU; the script already yields to peer renderers.
- [ ] **Step 4: Write the note:** per addition, best-of-four frame time on and off, the difference in milliseconds and as a share of a 16.6 ms frame, GPU name, exe commit, and the exact commands. State plainly if a difference is inside run-to-run noise.
- [ ] **Step 5:** Add the three numbers to the spec under rule E as the starting budget.

Runs on the owner's GPU and needs it quiet, so this task runs in the main session, not as a swarm row.

### Task 5: One acceptance line per design call (document only)

**Files:**
- Modify: `docs/superpowers/specs/2026-11-26-geosystems-program-design.md` (new section "Acceptance, by call", after "Projects and order")

One table row per call 1 to 95: call number, project, the thing an observer can check, and the tool that checks it. The tool is one of: a planet lab layer or the `climate` report from Tasks 1 to 3 (name it), a headless scenario, a named capture pose, a bench, or "owner eyes" where nothing else can judge. A line is acceptable only if someone who has not read the call could run the check and say pass or fail. Where no check exists yet, the row says which project must build the tool first; it does not invent one.

Split for the swarm into four read-only rows by spec part (Chapter 1 and Part I; hazards and Part II; Part III; Part IV). Each row writes its rows to `docs/reviews/2026-11-28-acceptance-<part>.md`; the main session merges the four into the spec, so no two agents edit the spec at once.

- [ ] **Step 1:** Feed the four rows (after Tasks 1 to 3 land, so the rows can name real layer names).
- [ ] **Step 2:** Merge into the spec; check the table has 95 rows and no duplicate call numbers.
- [ ] **Step 3:** Commit the spec section.

---

## Not in this project

Call 75 also names water table depth, recharge, flood stage and erosion rate layers. The generator has no such values today; they arrive with project 4 (runtime water) and project 5 (climate gate). Each of those projects adds its own layer in the same change that creates the data. Adding empty layers now would be dormant code.

## Execution with the Axiom swarm

- Tasks 1, 2, 3: three builder rows, pinned in that order (2 and 3 consume `Cell` fields from 1, so 1 lands first; 2 and 3 are then independent). All edits are inside `crates/worldgen/examples/planet_lab`, which no peer session is touching.
- Task 4: main session, GPU needed.
- Task 5: four read-only rows. These are the right use of the Google cheap slot (Argon): long reading, short structured output, no edits to source.
- Cross-review: not needed for Tasks 1 to 3 (a tool, no simulation or save contact).
