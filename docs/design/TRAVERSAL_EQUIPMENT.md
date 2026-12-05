# Working gear of the Anchor

Implemented 2026-11-05. Original Rust implementation informed by
[Create: Octo Arms](https://github.com/SenDeliver/create-octo-arms/tree/main),
Noita's Lukki mutation, Mekanism jetpacks and slime boots/slings.
No upstream code or assets are included.

The equipment comes from the Anchor's existing trades. Its use explains why
shaft crews could work without scaffolds, how the Founders inspected braid
couplings, and how the Keepers crossed damaged garden irrigation spans.
The items have recipes, creative catalogue entries, distinct icons, and short
inspection copy; longer history appears in the item codex.
Rare papers in previously empty foundry, garden and Ballast coffers connect the
gear to its former users. Existing nonempty records keep their original text.

| Equipment | Place in the world | Controls | Cost and constraint |
| --- | --- | --- | --- |
| Hang glider | Wooden spars and lumen-fibre sail. | Jump while falling deploys; Jump again folds; aim down to dive or up to flare. | Chest slot; 3 fibre, 3 planks, 1 copper ingot at a workbench. No thrust; bounded weather wind affects ground speed. Combines with slime boots and sling. |
| Ballast octo arms | Eight salvaged working limbs on a shaft harness. Maker's tally bears eight signatures. | Alt + Jump toggles grip; movement keys traverse; Jump rises; Sneak descends. | Chest slot; 3 m reach from the body; at least two contacts. No contact means a fall. Hands remain free. |
| Burner jetpack | Founders' inspection pack, fuel allowance stamped beside the valve. | Hold Jump for lift; Alt + Sneak toggles hover; Sneak descends while powered. | Chest slot; one carried bio-ethanol gives 12 seconds of burn. 7 m/s ascent. No passive refill. |
| Induction jetpack | Founders' later replacement for burners that scorched braid strands. | Same controls. | Upgrades a burner pack; 120,000 FE reservoir; 4,000 FE/s from carried charged portable batteries; 9 m/s ascent. Empty battery blocks cannot supply energy. |
| Slime boots | Keepers' elastic garden cultures grown into lumen-fibre soles, later repaired by the Ballast. | Automatic bounce; hold Sneak to settle. | Feet slot; prevents fall damage even while sneaking. Returns 82% of landing speed, capped at 20 m/s; small drops settle. Other damage still applies. |
| Slime sling | Garden gel stretched between lumen-fibre straps. Children's copies entered as freight equipment in the tally. | Hold use on the ground or in midair. Aim down and back, then release to launch forward and up. | About 1.35 seconds to full charge. One full-strength airborne release per airtime. Slime boots protect against fall damage and rearm the release on a floor bounce. |

The [Tinkers' Construct 1.12 sling](https://github.com/SlimeKnights/TinkersConstruct/blob/1.12/src/main/java/slimeknights/tconstruct/gadgets/item/ItemSlimeSling.java)
adds recoil opposite the look vector, using `min(4 × (t² + 2t) / 3, 6)`
blocks per tick for `t` seconds of draw and one-third strength along local up.
At 20 ticks per second and one metre per reference block, the full-draw limits
are 120 m/s horizontal and 40 m/s vertical before accounting for aim angle.
Axiom supports free-aim recoil on the ground and in the air. You can hold a
charge across a landing. Air steering curves the trajectory while drag tapers
the burst. On flat-gravity terrain, hold Sneak before touchdown to flow into a
slide, then jump to carry speed onward.

The arms and packs replace chest armour. Slime boots replace kinetic boots;
they can combine with a harness or jetpack. Kinetic greaves remain separate.
Garden equipment uses harvested fungal biomass and lumen fibre, with wooden
straps for the sling. Both fit the inventory's 2×2 crafting grid: boots cost
two biomass and two fibre; a sling costs two planks, one biomass and one fibre.
No wild essence, industrial processing or guardian victory is needed.
The recipe catalogue groups them with the later equipment under Traversal.
The arms use bronze, steel, coils and circuits. Propulsion feeds the existing
bio-ethanol and battery industries. Arms and jetpacks remain in the crystal
technology table; the existing recipe book exposes their actual ingredients.
No new guardian reward or terrain generation gate is required.

Common unopened caches now supply plants, basic ore, limited copper/iron ingots
and survey crystal. Steel, circuits, coils and arcane cores remain available
through manufacturing and guarded rewards. Existing initialized cache contents
are preserved. Ruin metal harvesting requires tier 2 for copper/tin/iron/bronze/
silver/gold, tier 3 for platinum and tier 4 for mithril; under-tier mining follows
the existing no-drop rule. Terrain placement and existing inventories are unchanged.

Burner fuel and induction charge belong to the wearer and persist in save
format 49. Older saves start empty. Swapping or crafting equipment does not
refill these reservoirs. Saved equipment uses appended armour identities;
the sling uses tool identity 19. Exact-session and multiplayer player snapshots
also carry reservoirs. Contact points, hover, and sling charge are transient.

The eight arms render as articulated brass/iron limbs with green gripping pads;
jetpacks render tanks, nozzles and firing exhaust. Grips use actual ray hits,
and movement passes through the existing collision sweeps. Manyfold grips use
its gravity-relative capsule sweep. Distant foreign bodies currently have bare
sphere collision and no voxel grip surfaces.

The HUD shows a small meter only during grip, charging, thrust, hover or gliding. Fuel
and charge are also visible in the inventory. Existing movement/use bindings
drive gameplay; default control names above follow the standard bindings.

Acceptance: compilation is separate from native movement, visual quality and
multiplayer acceptance. Native captures, handling review, fuel exhaustion,
save/reload play and latency review remain to be performed. Remote avatars
currently use the existing shared character model and do not show this gear.

The hang glider appends armour identity 9 without changing old identities. Its
frame supports flat and gravity-relative movement. Radial sling recoil and air
steering follow local gravity. Braking a glide updates impact
speed before fall damage. Jetpack reserves are consumed on the host for remote
players and replicated as a bounded section in gameplay image version 6. Everyone
in a session needs the same build. Weather wind is limited to 8 m/s for gameplay.
Cloud adaptation now requires at least 3 ms of raymarch cost before dropping
cloud detail under load, and ignores paused or inactive cloud passes.

## Movement refinement references

**Minecraft references.** ParCool is the broad reference for vaults, climbing,
wall movement, rolls, and stamina feedback on a block grid. Momentum is the
closer reference for a compact slide and wall-run loop. Squake isolates
projection-based air steering and hop timing. Evaluate each against a
different course so a large move list gives no automatic advantage.
[ParCool](https://github.com/alRex-U/ParCool) ·
[Momentum](https://modrinth.com/mod/momentum-parkour) ·
[Squake](https://github.com/squeek502/Squake)

**Shooter references.** Respawn tuned Pilot traversal alongside level geometry.
Give wall runs predictable approaches and readable exits. Mycopunk's 1.6.4
update added air, landing and slide momentum retention. Apply that idea to
Axiom's existing slide and sling transitions by preserving tangent speed
through a clean landing, then returning to normal grip over time. Quake III
and Source provide working references for acceleration projected onto the
wish direction. Axiom already uses that model at speed. Keep the existing
gear-based speed limits while evaluating more continuous low-speed air steer.
[Respawn lead designer interview](https://primagames.com/eguides/titanfall-eguide/behind-the-scenes/game-design) ·
[Mycopunk 1.6.4](https://store.steampowered.com/news/posts/?enddate=1767312542&feed=steam_community_announcements) ·
[Quake III movement](https://github.com/id-Software/Quake-III-Arena/blob/master/code/game/bg_pmove.c) ·
[Source SDK movement](https://github.com/ValveSoftware/source-sdk-2013/blob/master/src/game/shared/gamemovement.cpp)

The current wall probe uses the player's view side to choose a run normal.
For a refinement pass, try retaining the collision normal across a seam and
allowing brief contact loss before ending the run. Turn the camera freely
while the wall contact remains valid. Route slope and landing speed through
the local gravity plane, and make the existing buffered jump win over slide
or wall-run exit when both occur in the same tick. Tune camera easing
independently of the collision response.

**Axiom acceptance.** Compare matched input replays with and without traversal
gear on flat ground and radial gravity. Exercise sprint → slide → jump,
wall-run over a block seam, deliberate corner exit, a late jump at an edge,
landing on slopes, and collision under a low ceiling. Verify camera-roll
and FOV easing with camera motion disabled and enabled. Record input-to-action
ticks, speed at each transition, unintended attachments, collision penetrations,
and frame-time tails. Replay at several presentation rates and with a forced
frame hitch. Camera interpolation should leave the simulation trajectory and
host/guest authority unchanged. Use a short native playthrough to judge
legibility and feel.
