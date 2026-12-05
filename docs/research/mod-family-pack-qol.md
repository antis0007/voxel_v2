# Pack quality of life, exploration and diagnostics

Scope: the Wonderland modpack (Modrinth `.mrpack` 2.0.0; Minecraft 1.20.1, Forge 47.4.16, 71 listed files) found in the owner's Downloads folder. Claims: [C-MC4/5](../specs/GAME_BIBLE.md#heavily-modded-minecraft-tech--magic--tinkers), [C-Z2](../specs/GAME_BIBLE.md#zork-worldbuilding-not-text-interaction).

Primary evidence checked 2026-11-15: only the pack's `modrinth.index.json` file names and versions. Mechanics below come from general familiarity with each mod, not from traced source or pages, so every QOL row carries R1. Carry On 2.1.2.7, Vein Miner 1.1.0, TreeChop 0.19.0, Lootr 0.7.35.94, Gravestone 1.0.35, Comforts 6.4.0, Clumps 12.0.0.4, Sit 1.3.5, Combat Roll 1.3.3, Simple Voice Chat 2.6.12, Spark 1.10.53, Crash Assistant 1.10.30, Just Enough Resources 1.4.0.247, Towns and Towers 1.12, Particle Rain 4.0.0-beta.5, Ambient Sounds 6.3.4, Dynamic Lights 1.0.10, Entity Culling 1.9.5, ModernFix 5.26.2, FerriteCore 6.0.1, Embeddium 0.3.31, Emotecraft 2.2.7, GeckoLib 4.8.3, Entity Model Features 3.0.12, AppleSkin 2.5.1, Controlling 12.0.2, Mouse Tweaks 2.25.1, Searchables 1.0.3. Backpacks, Waystones, Xaero maps, Curios and JEI already have rows (L128, L129, L132-L134, A14-014, A14-015, A14-019); the pack's other content (the Wonderland dimension itself, shaders, cosmetics) is not mined.

Mapping proposal: these mods are convenience layers over one set of rules, so each row reuses an existing owner (inventory, support collapse, light, audio, overlay) instead of adding a parallel mechanism. M3 for player-facing conveniences; M1.5 for diagnostics because they ride the existing overlay and budget owners.

## What we adopt

Carrying placed containers, felling whole trees and veins within a budget, per-player loot, death markers, rest spots, sit and roll verbs, a hunger preview, discovery-gated resource browser, proximity voice, a diagnostics bundle and an in-game sampling profiler.

## What we reject

Instant unbounded vein or tree removal, per-player loot that duplicates matter without accounting, a resource browser that reveals undiscovered ore, merged entity pickups that skip conservation, and client optimisation mods that change what the simulation does.

## What we improve

Every convenience pays real costs (tool wear, weight, time, stamina, light, noise) and keeps matter conserved. Diagnostics read the same budget telemetry the simulation uses, so a report explains a hitch instead of guessing at it. Player text for each follows `crates/app/src/egui_ui/UI_RULES.md`.
