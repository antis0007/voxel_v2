# Location mana and ambience

<!-- axiom-system-board -->

Woodlands, gardens and other living surface habitats are recovery destinations.
Canopy, flowers and crops enrich the local reading. Ordinary enclosed caves
settle near half normal mana; cave fungi and crystals have modest local effects.
Shrines, Holy Mountain sanctums and the Hall of Wandering Stars retain strong
mana. Healthy sources stay below the poisoning threshold.

Some dungeon approaches have seeded, two-way openings into their orrery.
The portal camera uses the destination's sky and fog. Void stone and star glass
show a distant sky through drifting layers of nebula, with starlight in the
air of the chamber.

New Planet worlds use generator 351 to place orrery complexes in the
continuous terrain. Hills and Ridged use their existing dungeon layout.

- [[crates/app/src/world/ambience.rs#rust%3ANATURAL_DENSITY_MAX|Natural mana ceiling]]
- [[crates/app/src/world/ambience.rs#rust%3AMANA_RECOVERY_MAX|Maximum natural mana regeneration]]
- [[crates/app/src/world/ambience.rs#rust%3AHEALTH_RECOVERY_MAX|Maximum natural health regeneration]]
- [[crates/app/src/world/ambience.rs#rust%3ATRANSITION_SPEED|Ambience transition speed]]
- [[crates/app/src/world/ambience.rs|Location profiles and recovery curves]]
- [[crates/app/src/world/adventure/affinity.rs#rust%3APOISON_AT|Toxic pressure threshold]]
- [[crates/app/src/soundscape/ambience.rs|Actual plants, canopy, water and enclosure]]
- [[crates/app/src/shaders/mood_shared.wgsl|Living air shapes and motion]]
- [[crates/worldgen/src/dungeon/v2/starry.rs|Seeded orrery openings]]
- [[docs/design/LOCATION_MANA_AMBIENCE.md|Design, critique and native evidence]]
- [[tools/axiom-dev/ENGINE_WORKBENCH.md|Live controls, inspection, captures and presets]]

Use Engine workbench for live experiments; rebuild for changes to source. Recovery values are multipliers, density is
pressure, and the two scales are intentionally separate. Keep the natural ceiling
below the toxic threshold. Health still requires food and the existing hurt gate.
