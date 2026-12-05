---
paths:
  - "crates/**"
---
# Architecture guardrails (from the 2026-11-26 whole-engine audit)

Evidence and the open work queue: `docs/reviews/2026-11-26-engine-audit.md`. Each rule below names the mistake that produced it. Order of preference for any change: delete, then simplify, then optimise, then automate.

## One implementation per concept
- Before adding a system, search for the existing one and extend or replace it in the same change. The audit found 3 cellular engines (only the oldest ships), 4 heat models, 8 river and 9 climate implementations, 6 civilisation models, 9 recipe schemas, 3 multiplayer authority models and about 10 far-field renderers.
- A replacement lands with the deletion of what it replaces, or with a dated removal entry in the audit queue. "Dormant", "not wired yet" and "no caller yet" code is not a deliverable: wire it in the same change or do not commit it.
- No new `#[allow(dead_code)]`, and no pure-logic module plus RON table plus tests without a live caller.
- One store per piece of state. Do not add a mirror that is reconciled every step (player holdings exist four times and are reconciled twice per 120 Hz step).

## Voxel data
- One chunk store serves gameplay, simulation and rendering. Do not add another voxel read path; `World::get` already walks five layers and re-runs worldgen for unedited voxels. Loops over many voxels use `voxel_reader` / `column_reader` or a chunk cursor, never repeated `World::get`.
- New chunk-shaped storage uses `engine_voxel::PackedBlocks` (uniform and palette forms), not a dense `[BlockId; 32768]`.
- `BlockId` is u16 everywhere. Never narrow it to u8 (`as u8`, `Cell.material`); ids of 254 and above silently become a stand-in.
- A failed read is an error, not a block. Do not map an IO or checksum failure to `BlockId::Stone` or any other default.
- No disk IO and no chunk generation on the game thread.

## Simulation at scale
- Nothing iterates every machine, entity, crop or cell in the world per step. Use an active set or a per-kind index, and tick at the slowest rate the player can perceive (the factory already has a 4 Hz tick; do not add 120 Hz passes).
- Anything the player cannot see runs as a closed form: rate times elapsed time, settled on arrival. Sleeping or freezing far state is not a far model. `world/farming.rs` catch-up and `steady_water_column` are the patterns to copy.
- Simulation results must not depend on wall time. Bound work with `engine_core::time::UnitBudget` (counted), and use wall time only to choose the quota. `Budget::wall` and `has_time()` inside a loop that mutates world state are bugs.
- No `HashMap` iteration order in anything saved, replicated or simulated; sort or use an ordered container.
- State is an enum or an interned id resolved at load. No string comparison in a tick (`n.status == "Infusing"`, `systems::enabled("automation")`).

## Rendering
- A WGSL struct is declared once. Passes that need it compose it from the shared file in `shader_sources.rs`; never paste a second copy (a stale `Lighting` copy made the cloud composite read `sky_art` 48 bytes early).
- A renderer feature is either on by default or deleted. An opt-in env flag is a temporary experiment with a removal date, not a way to keep a second path alive.
- Do not add another far-field representation. Extend the horizon, the planet cover or the globe.

## World generation
- A gate number has one named `pub const`; no bare literals in comparisons. The registry `docs/worldgen/GENERATOR_GATES.md` is updated in the same change that makes a gate live.
- Gates compose. Do not add an exact-match version (`== N`) that means "current plus one feature"; add a feature to the version-to-feature table instead.
- Presentation (sky tint, soundscape, UI) reads the same climate and biome the terrain was generated from, not a historical sampler.

## Shipping binary and configuration
- Review, capture and benchmark fixtures do not go in `main.rs` or in shipping modules, and shipping modules do not call `*_review` modules.
- No new `env::var` configuration. Use the existing preferences, `assets/systems.ron` switches or a CLI flag; a development switch is parsed once at startup.
- Content tables live in `assets/*.ron`. Do not hard-code row ids of a RON table in Rust (`ARC_RECIPES 12..16`).
- Do not add a crate, script or automation loop that nothing calls. Check `Cargo.toml` dependents and the justfile before creating one.
- Version numbers in docs and rules go stale: cite the constant's path, not its value.
