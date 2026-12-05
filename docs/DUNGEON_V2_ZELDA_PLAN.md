# Dungeon v2 (gate 699): Zelda-structure plan

Owner: the gate-699 dungeon session (`crates/worldgen/src/dungeon/v2/`). Approved by the project owner on 2026-11-18. No step counts as done without an in-game capture; unit tests alone don't count.

## Order of work
1. **Live in gate 700.** The owner chose to make 700 (`INTEGRATED_GENERATOR`) the default on 2026-11-18, so the 699 dungeon layer is live for new worlds; no preview flag. Capture it in a new 700 world first.
2. **Boots become a real dungeon item.** A mini-boss room holds them. After it, 3–4 distinct uses: climbing bronze walls, walking along bronze ceilings over a pit, magnetic bronze platforms or bridges, and staying heavy against wind or water push. The boss's weak point is bronze.
3. **Loop layout.** Each locked wing ends in a one-way shortcut back to the hub (a ladder or gate opened from the far side). *2026-11-29, gate 733 (`DUNGEON_SHORTCUTS_GENERATOR`): loops that cross a lock are Barred Doors opened from the deep side; built and compiled, no in-game capture yet, so not done. Census (`dungeon_census` example): only 36% of gated complexes get one, because a complex has 0.26 small locks on average; lock density is the next lever.* *Gate 735 (`DUNGEON_SPINE_GENERATOR`): spine-shaped room tree, Great Key placed first, more key-capable rooms; great doors 0.28 -> 0.90 and small locks 0.26 -> 0.59 per complex. The remaining limit is complex size (8 rooms on average, about 2 that can hold a key); Nintendo dungeons have 15-30 rooms, so the footprint is the next lever. Not captured in game.*
4. **Hub with one dungeon-wide state.** A water level or bridge rotation, three states, switched from the hub. The key-order checks must hold in every state.
5. **Foreshadowing and puzzle rooms.** Place the Great Key chest or boss door where it's visible from the reveal hall but out of reach. Puzzle-room set: torch, block, eye switch, timed, enemy-clear. A few rooms need the dungeon item.
6. **Close exploits.** Bronze must be undiggable inside dungeons, and block placement must be refused at climbs.

## Also
- Fewer chests, each meaningful: map, compass, dungeon item, Great Key, heart piece.
- Each wing gets its own colour and light so the layout reads from inside.

First slice: steps 1–2.
