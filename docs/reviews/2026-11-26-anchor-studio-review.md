# Anchor Studio and building authoring: review and fix plan (2026-11-26)

Scope: the building design pipeline. That is `tools/anchor-studio/` (browser editor), `crates/worldgen/src/anchor_studio.rs` plus `bin/anchor_studio.rs` (VXPLAN compiler), `architecture/plan.rs` and `architecture.rs` (`Wing` sampler), and the consumer `ruins/city.rs`. Each finding below was checked against source or measured.

## Fundamental flaws

1. **Room uses do nothing.** `Plan::compile_floors` copies room *ids* into the `Wing` and drops `RoomRole`. `Wing::furnish` returns `None` for every planned wing. Measured: two designs that differ only in room use ("Living/Living" against "Crypt/Library") bake to byte-identical blueprints at 1 m and 0.25 m. The palette picker, the role colours and the room brush are decoration. Every Anchor city building, authored or generated, is an empty shell.
2. **No interiors at all.** A baked 2-storey apartment contains 4 materials: brick, stone, planks and roof tile. It has no furniture, no light (interiors render black) and no glass with `Panes`. Nothing in the pipeline can express "a bed goes against the inner wall, clear of the door".
3. **Every floor is the same floor.** `compile_floors` clones one cell grid into every storey. A shop under flats, a lobby under offices and a mezzanine are all impossible to author.
4. **The room vocabulary is borrowed from a castle.** `Passage, Hall, Shrine, Library, Workshop, Store, Crypt, Living` came from `Plan::sanctuary`. A city building has no Kitchen, Bedroom, Bathroom, Shop, Office, Lobby or Ward.
5. **Two parsers, two catalogues, guaranteed drift.** `design.js` re-implements VXPLAN parsing and hard-codes building roles, room roles, roofs, window styles, materials and block colours. `anchor_studio.rs` holds its own copies. The JS accepts plans that Rust rejects, and the reverse. Block colours in the viewer are invented hex values, not engine colours, so any block outside the 22-entry table renders grey.
6. **No feedback on believability.** The only check is structural validation (overlap, connectivity). A bedroom too small for a bed, a room with no light and a stair that lands in a cupboard all pass silently.
7. **Authored buildings lose gameplay in the city.** `place_wing` returns early for authored designs. They get no loot caches, no sentries, no entrance canopy and no collapse. A designer's building is less of a place than the generated one it replaces.
8. **Interior walls vanish at 1 m and 0.5 m.** The bake sampled voxel centres, half a voxel off every bay edge, and the partition test in `Wing::sample` is strict (`|dx| < wall / 2`). Both voxels beside an edge miss, so only 0.25 m bakes had interior walls. Found while checking this pass with an ASCII slice of a bake. The Studio now samples on the bay grid. The same phase hazard applies to city wings at arbitrary world positions (see open items).
9. **Designs never reach a world.** A design enters generation only through a process-wide `OnceLock` in a benchmark-only review mode, one design per building role for the whole city. The library folder ships empty. (Out of scope here: making authored designs a world feature needs a generator gate and an owner decision.)

## Lesser flaws

- `Design::parse` validates by compiling at 1 m only. A plan can fail later at 0.25 m.
- Plan limits disagree: `Plan` allows 64 bays and 32 m bays, `Design` 24 and 8 m, the JS whatever the HTML inputs say.
- The viewer rebuilds the whole mesh in JS from a number array on every bake, with flat face shading.
- The `--anchor-studio-pack` review fixture lives in `main.rs` and reads `VOXEL_SAVE_DIR`, against `.claude/rules/architecture.md`. Left as an open item.
- Upper-floor slabs and stairs are always `Planks`, whatever the palette.

## Fix plan (this pass; all landed)

World output stays byte-identical. Everything new hangs off `Design::compile` (Studio and the review path only). Generated city buildings keep `interior: None` until an owner-approved gate turns furnishing on for them.

1. **Per-floor plans (VXPLAN 2).** `floor N` sections override rooms and doors for that storey and the ones above it. Ground floor needs entrances. Upper floors must connect from the stair room. The stair 2x2 must sit in one room on every floor. VXPLAN 1 files still parse.
2. **City room vocabulary.** Add `Lobby, Kitchen, Bedroom, Bathroom, Shop, Office, Ward` to `RoomRole`. The existing variants keep their meaning.
3. **Data-driven interiors.** A new table `assets/interiors.ron`, loaded by `engine_content::interiors`, holds fixtures and the rules that place them:
   - Fixtures are metre-sized parts: bed frame plus mattress, desk, shelf run, stove, counter and similar.
   - Each room role has rules: wall, corner, centre or light placement, a count or fill-to-fit, required or optional, plus a floor finish.
   - Each building role has a programme of the room roles it needs.
   - `architecture/interior.rs` places fixtures once per compile, per room, with a seeded order. It keeps door throats, entrance throats, the stair well and a walk lane from every door to the room centre clear. Tall fixtures stay off windowed exterior walls. Sampling then becomes a lookup in a short per-bay list.
4. **Believability report.** `anchor_studio inspect` prints JSON with per-room area, fixtures placed and fixtures that failed. It reports issues: a required fixture with no space, an unlit room, a programme missing a room type, an upper floor unreachable from the stair, a bedroom or bathroom opening straight off the entrance. `anchor_studio catalog` prints the vocabularies and true engine block colours, so the editor stops hard-coding them.
5. **Editor.** It reads its vocabularies from `/api/catalog` and edits per-floor plans with a floor selector. It shows the inspect issues next to the plan and colours the viewer from engine colours, so furniture is visible.
6. **City review parity.** Authored wings get caches, sentries, canopy and collapse like generated ones. Collapse uses the design's storey height.
7. **Starter library.** `assets/anchor-studio/designs/` ships authored examples that use the new vocabulary and per-floor plans.

## Still open after this pass

- Wall phase in the world: `CityWing` samples at arbitrary sub-voxel phase, so interior walls of generated and authored wings can drop out at 1 m and 0.5 m. Fixing `Wing::sample` changes world output and needs a gate.
- Furnishing the generated Anchor city needs a claimed generator gate (`docs/worldgen/GENERATOR_GATES.md`) and owner approval.
- There are four furnishing models: `architecture/interior.rs` (new, data-driven), dungeon v2 `dress.rs` and `inhabited.rs`, undercrown v2 `furnish.rs`, and `station/blocks.rs`. The older three are historical generator output and cannot change in place. New gates for those generators should place fixtures through `interior.rs` instead of adding per-voxel furniture code.
- The ceiling lamp fixture uses `Sunstone`, because `LightStrip` is not committed yet. Swap it in `assets/interiors.ron` when it is.
- Editor: in the 3D view, clicks still land on the ground plane while an upper floor is selected. Undo and redo across floors were only lightly exercised.
- Editor preview colours come from engine colours. Translucent blocks such as `WindowGlass` look nearly black because the viewer has no transparency.
- `area_m2` in the inspect report is net floor area inside the walls, not gross bay area.
- Move the `--anchor-studio-pack` fixture out of `main.rs`.
- Placing authored designs as a world feature (a design library sampled by city parcels).

## Verification (2026-11-26)

- Room uses now change output: the two designs that baked identically before now differ at 1 m and 0.25 m.
- `anchor_studio inspect` on the three starter designs (`assets/anchor-studio/designs/`) at 1 m and 0.25 m: every room placed its required fixtures and is lit, with no issues. Earlier runs caught a stair-only passage that could not be lit; the clinic sample was redrawn with a stair hall.
- ASCII slices of 0.5 m and 1 m bakes show interior walls, door gaps clear of furniture, beds and wardrobes on inner walls, and floor finishes in kitchens and bathrooms.
- Generated city output is unchanged by construction. `compile_floors` delegates to `compile_stack` with no upper storeys, `interior` stays `None` outside `Design::compile`, and the `ruins/city.rs` changes are gated on `authored`. No world capture was run.
