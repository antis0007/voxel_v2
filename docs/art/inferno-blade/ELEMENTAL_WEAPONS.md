# Elemental weapons, 2026-11-16

This pass adds two original companions to Inferno Blade. Inspiration is the
user's earlier Ars Nouveau / D&D spellcraft direction, plus the adopted visible
material choices and shared elemental rules in `docs/research/mod-family-tools.md`
and `docs/specs/MOD_ADDENDUM.md`. These are AXIOM designs, not replicas of named
mod weapons or a claim of completing the modpack feature matrix.

| Weapon | Identity | Effect | Workbench ingredients |
| --- | --- | --- | --- |
| Inferno Blade (6) | Dark blade, curled gold guard, animated golden fire | Fire; repeated hits extend burning | 2 steel, 1 gold, 1 arcane core, 2 coal coke |
| Stormglass Sabre (7) | Forked glass blade, copper fittings, animated blue arcs | Shock; wet targets multiply strike damage and stagger through the shared reaction | 2 steel, 1 copper, 1 induction coil, 2 resonant crystals |
| Venomthorn (8) | Alternating serrations, bark guard, living green edge with venom drops | Toxic; repeated hits build poison stacks and duration | 1 steel, 2 lumen fibre, 2 wild essence, 1 fungal biomass |

Base damage is 32 / 27 / 26 respectively. The normal combo, range, cooldown,
guard handling and progression modifiers remain in use. Elemental blades apply
one innate reaction per hit instead of applying a second fitted edge. Shared
reaction damage and stagger now reach the melee calculation; innate weapon
bonuses do not introduce another status engine. IDs are appended, and the
ownership mask remains a saved u32. Older executables cannot read these new IDs.

Art lives in `sword_art/inferno.rs` and `sword_art/elemental.rs`. Icons and held
geometry share the same voxel paintings. Each weapon uses 12 cached animation
frames; no per-frame mesh generation or shared torch-shader changes are needed.

## Native review

`tools/Review-ElementalBlades.ps1` launches a disposable native arena and records
frames plus `[blade-live]` telemetry. A stationary, shieldless warden retains
normal health. The driver supplies ordinary attack input at 2 and 3.5 seconds;
the production swing delay, hit detection, damage and status code resolves it.
Dry, wet and fire-immune targets distinguish ignition from a cosmetic flame.
The fixture is benchmark-only and never alters normal saves.

Review outputs go under `target/elemental-blade-review/`. It is a focused weapon
review, not evidence for unrestricted enemy AI, broad performance or multiplayer.
Final receipt: `target/elemental-blade-review/receipt.json`. All five combat
cases landed two ordinary melee hits: Inferno dry, wet and fire-immune;
Stormglass wet; Venomthorn dry. Inferno extends burning to 4.483s on the second
hit. Stormglass deals 48.6 damage per wet strike (27 x 1.8) with shock/stagger.
Venomthorn reaches two stacks and 6.492s remaining poison after its second hit.

Footage: `inferno-dry-final.mp4`, `stormglass-wet-final.mp4`, and
`venomthorn-dry-final.mp4` in that review directory. Captures are 10Hz, encoded
at 20fps; gaps from the native capture queue retain their nominal duration.
The daylight terrain-camera attempts suppressed melee and are excluded from
combat evidence. The ordinary combat captures retain the native evening light.

Rebuilt executable: `target/elemental-blade-review/build/AXIOM.exe`, with
SHA-256 and frozen-source provenance in `source-manifest.json`. The final app
uses opt-level=1 with optimized dependencies. The shared Current launcher was
updated by another release during this work and is not overwritten here.

Crafting UI, save/reload, passive creatures and multiplayer remain unverified.
The adjacent A02-01 parity row keeps its historical assembly verification; a
scoped note links this receipt without claiming new broad parity completion.
