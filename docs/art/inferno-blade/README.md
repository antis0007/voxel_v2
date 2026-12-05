# Inferno Blade

Implemented 2026-11-16 from the supplied icon and its enlarged concept image.
The game asset is an authored voxel interpretation, not the brown-backed concept
image pasted into the world. Gold curled fittings, wrapped grip, a dark blade,
yellow-hot edges and orange tongues share a painting between icon and held mesh.

## Gameplay and access

- Stable `Item::Weapon(6)`, displayed as **Inferno Blade**. Existing IDs 1–5,
  including Cinderbrand, are unchanged. Old saves remain readable; saves containing
  the new item require this version or later.
- Base melee damage: 32. Each landed creature hit applies the existing Fire
  reaction once instead of a fitted elemental edge. Dry susceptible targets gain
  3 seconds of burning, capped at 8; existing burn damage is 7/second. Wet targets
  consume the hit's fire in steam; fire immunity prevents ignition.
- Creative catalogue and normal workbench recipe: 2 steel ingots, 1 gold ingot,
  1 arcane core and 2 coal coke. The legacy forge action uses the same quantities.
- Burn particles now precede specialist/passive creature updates, so animals
  show burning too. Emission remains capped at 240 shared particles.

## Reference fidelity revision

The follow-up art pass replaces the broad straight blade with a pointed,
flamberged ember blade, branching molten seams, seven unequal curling flame
tongues, opposing open gold scrolls, a raised diamond guard boss, diagonal
leather wraps and a compact gold pommel. Its 48 x 128 painting doubles detail
while retaining the existing physical grip and reach. Inventory and held
geometry share this painting; twelve cached frames animate the flames.
Asset-code preview: `target/inferno-reference-r3/asset-front.png`.
The earlier combat receipt describes the prior visual version; damage and
status behavior are unchanged by this art pass.

## Rendering

`crates/app/src/mesh/models/sword_art/inferno.rs` supplies solid geometry and
12 cached pixel-flame frames at 12 fps. Flame vertices use the existing emissive
material and the same grip transform as the blade, including swing correction.
No shared torch shader or authored torch animation was changed. The icon uses
the same painting with one representative flame frame.

## Acceptance and evidence

Expected review: inspect the icon and animated held blade at rest and through a
combo; strike a dry creature, repeat to extend burning, then compare a wet and a
fire-immune target. Confirm passive-creature fire visuals, workbench costs,
creative selection, storage, save/reload and host/guest inventory synchronization.

Source inspection and all three weapon recipe-catalog parses passed. The earlier
disk-full compilation failure was resolved after removing about 5.50 GiB of old
build caches and debug symbols. Saves, captures and published executables were
preserved. The frozen-source native build succeeded with 28 composed WGSL
programs validated; the final application uses opt-level=1 and optimized
dependencies. Build warnings remain. No unit tests were added or run.

Native combat evidence is recorded in
`target/elemental-blade-review/receipt.json`. Two dry hits ignite and extend
burning, with 7 health/second damage between strikes; attached pixel tongues
make the creature visibly burn. Wet targets spend the first hit in steam; a
subsequent dry hit ignites. Fire-immune targets take melee damage without burning.
The captured target is a stationary, shieldless warden at normal health.
Save/reload, multiplayer, passive-creature capture and actual workbench crafting
remain unverified. See `ELEMENTAL_WEAPONS.md` for the companion weapons.

## AXIOM Dev reconciliation

There is no exact parity row for this requested unique weapon. A02-01 is the
adjacent shared inventory/forging row; its existing assembly verification is
historical evidence for modular tools, not evidence for Inferno Blade. The item
uses the existing Weapon representation and leaves assembly schemas unchanged.
No new parity completion claim is made for this feature. The scoped native evidence above covers the new combat behavior; the broader
acceptance items remain explicitly unverified. Broader elemental-spell and material-flammability
rows are outside this item's scope.
