# A10-13 Space platforms and production quality — proposal

Status: proposal only. No code, save, gate or shader change has landed for
this row. The reference mechanic (Factorio: Space Age platforms and quality)
has not been checked against primary sources. The values below are
placeholders that the owner must confirm before any are used
(see [mod-family-factorio.md](mod-family-factorio.md)).

## Contract (C-S5)

- Quality never raises a material limit. A higher-quality part made from a
  material keeps that material's caps: temperature, hardness, conductivity,
  coverage and tool tier. Quality only moves a value inside the range the
  material already allows.
- Space platforms use the same factory rules as the ground (A.5). They use the
  same `Factory` nodes, recipes, power, transit and stock orders, with no
  separate production code for orbit.

## Existing owners

| Concern | Owner | Gap |
| --- | --- | --- |
| Machine recipes and outputs | `crates/app/src/world/factory/recipes.rs`, `assets/recipes.ron` | Outputs have no quality |
| Bounded orders | `crates/app/src/world/factory/fuel_order.rs`, `stock_order.rs` | No way to ask for a quality level |
| Factory health view | `crates/app/src/world/factory/overview.rs` | No quality counts |
| Orbital structures | `crates/app/src/world/orbital/habitat.rs`, `orbital/cargo.rs` | Have no factory nodes of their own |
| Modifier stacking | M17 (wand/tool modifiers) | No shared evaluator yet |

## Proposed first playable slice (later patch)

1. Data: add an optional `quality_cap` to each material row in the existing
   RON asset. The default is 0 (no quality), so every current recipe gives
   the same output as now.
2. Rule: a pure function in the factory module,
   `quality::roll(seed, pos, tick, chance, cap) -> u8`. It uses the seeded
   world hash and no wall clock, and it clamps to `cap`, which is the
   material limit. It runs only under
   `world.rules.systems.enabled("automation")`.
3. Storage: give each node one quality-count buffer per output slot. These
   fields go at the end of the factory record behind a single
   `SAVE_VERSION` bump. Old saves load with zero quality.
4. View: in the overview, show the quality breakdown in plain words, such as
   "Quality 1: 3", following UI_RULES.md.
5. Platforms: a platform is a `Bases` entry tagged as orbital. It runs the
   same node tick. Shipping uses existing `orbital/cargo`. No new physics.

## Open questions for the owner

- Quality levels, chances and how much quality changes each stat (unconfirmed).
- Whether recycling down to lower quality is in scope.
- Platform unlock, its cost, and whether platforms need their own power.
- Should orbital factories tick when they are not loaded, the same as ground
  outposts in `bases.rs`?

## Not tested

This file is a design note. Nothing has been built or run.
