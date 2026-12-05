# The Coker as an AXIOM factory benchmark

The references show a player-built factory growing from a cliffside starter platform into a regional landmark. The sea-facing terrace and long stair exist before the factory. Players add tree rooms, oven banks, service floors, a roof plant and a rail approach in stages. The February chat puts 110 coke ovens on the third of four floors. That count is a useful example for a scale review. AXIOM's targets come from what players could build, operate and improve themselves, using AXIOM's materials, power balance and art direction.

## What to reproduce in a playable build

| Reference | AXIOM acceptance |
|---|---|
| Moonlit tower and oblique daytime aerials | Read the same foundations, oven banks, light belts, open header bays and roof plant in daylight and at night. Keep masonry courses legible at walking distance. At a distance, retain the silhouette and wall openings against the cliff, water and sky. |
| Early cliff platform, wooded stairs and fortress | Let the player build the approach before they can afford the machines. Stone retaining walls, piers, stairs, slab edges, timber framing and glass must combine naturally across floors. The roof material and placement of chimneys, tanks and doors should change the building's character. |
| River trestle, long forest railway and regional map | Cross water on piers and carve or bridge changes in grade. Show the player-built line and named stops on the map. The players found little speed advantage in trains. Their reasons to build them were chest carts, reliable runs and delivering charge along the route. |
| Quarry walls, catwalk junction and exposed production yard | Preserve excavated volume and thin walkways across chunk boundaries. Keep real storage, pipes, lights and machine access in the same scene. A quarry should evolve from a source of feedstock into usable industrial space. |
| Rainy quarry, Botania portal and tree farm | Keep excavation, automation and magic buildable in the same player-authored space. The planted terraces fill one side of the pit and the raised plank-and-masonry walk gives the portal a clear approach. Check rain, local light and water at the floor, the open walkway and a sheltered overhang. |
| Glass thermoelectric display and reactor planner | Construction choices should affect throughput, heat and fuel use. A player should be able to inspect a hot/cold layout, compare power and consumption, and see those differences when it runs. Glass, scaffolding and a readable hot/cold palette make the working mechanism part of the room. |
| The proposed hall of 49 rock crushers | Make deterministic yield, speed, energy, capital cost and any chance-based byproduct visible enough for players to compare and multiply. Machine audio needs a bounded mix at room scale. The discussion reports an intended design and estimated payback. |

In the exterior references, scale comes from repetition and changes in section. The masonry base is heavy, the tree floors alternate open bays with narrow uprights, and the dark oven banks sit inside a bigger frame. Lit bands establish floor spacing. Route edges, the stairs and chest-height fittings supply a human scale. The lamps read as small warm pools against cool moon and water. Sunrise adds long shadows, reflected light and layered distance haze. The quarry images show the same contrast indoors, with an enormous dark void and a few bright, practical points of access. Review both places at eye level as well as from the air.

## Production in the reference

- The tree loop reserves saplings for replanting and sends surplus to a sawmill. Logs and compacted sawdust feed charcoal and oil production. Pulp and recovered slag feed a soil and clay branch. The plan also shows a torch-to-coal recovery step on the route to coking.
- The stone branch makes gravel and sand, then joins the clay branch to make coke bricks. The induction branch contributes slag and stone bricks. The line produces building supplies for its own expansion.
- The fuel branches connect creosote and water to a steam boiler and turbine or dynamo. Solid coke can run a separate generator. The players trade materials, compare oven variants, tune fuel control and consider changes to tree yield and growth. Those decisions are part of the experience.
- The reported approach lag is a streaming and simulation question. Measure client approach separately from steady server production. A faster arrival that relies on permanent render residency gives no evidence of lower server cost.

## Tool-building reference

The Tinkers + PlusTiC tooltip shows an assembled item with eleven named effects, including ranked traits, and separate controls for stats and expanded detail. The conversation describes players comparing damage and percentage healing across different builds. Their discussion gives several claimed damage values and a proposed target cap. Treat those numbers as play reports.

AXIOM's workshop already evaluates material traits per assembly, supports different stacking rules and displays damage and modifier slots. For this reference, compare two builds of the same tool by part, trait rank and actual hit result. Show base damage, conditional bonuses and resulting damage separately when inspecting a hit. Any future life-drain effect needs an explicit rule for blocked damage, overkill and the target's remaining health. Keep this as a tool and combat review alongside the quarry build so each can be verified in its normal gameplay.

## Implemented production path

1. Till a bed and plant a regular sapling. Put a Crop Harvester within 4 m of the root and a chest against the harvester. When the grown tree and chest are available, the harvester cuts the cells grown from that sapling, deposits the logs and replants. Leave space above and around the crown. Harvest waits for chest space. Orchard ownership persists in the farming data.
2. Put a Feed Hopper against the chest, select **Chest intake** and filter it to **Cordwood**. Run item pipes to the oven doors. Every cubic metre of harvested log cells supplies one unit of cordwood, including when the world uses smaller voxels. A chest against the outward oven face can also supply logs directly.
3. Build each 3 × 3 × 3 oven with its controller in the face toward a service aisle. Select **Wood carbonization** for cordwood. The authored batch produces one charcoal and one-eighth unit of creosote. **Coal coking** remains available for coal coke and creosote. Leave the space above the door connection clear for exhaust.
4. Route fuel to storage or generators with the item network. A chest-fed hopper can also take filtered finished products from a chest into a pipe network. AXIOM carries creosote as a resource in item pipes. The fuel-fired boiler consumes water for steam and the turbine consumes steam. Charcoal also fuels the combustion generator and can be crafted into torches.

The 110 complete ovens take 2,970 assembly slots, including 2,860 bricks. The total cap is 8,192 with up to 4,096 non-casing assemblies. Exposed brick faces retain their courses near the player. Distant oven bodies keep their full shape, and shared faces between oven bricks are culled. The casing leaves nearby detail slots available for pipes and ordinary machines.

## Blaze Rod thermoelectric stack

The chat describes a single generator, the 12-cell Fireball and a proposed stack of 480 cells. The written layout pairs packed ice with pyrotheum around the generators and uses a diamond-shaped cable layer between pairs of generator layers. The overhead view shows the distribution clearly. Bright heat pockets sit below a dark, connected bus and a low-colour masonry surround. The night view shows how repeated modules can read as one piece of infrastructure.

AXIOM's solid thermoelectric hot and cold blocks contribute 4 kW per opposing horizontal pair. Craft the hot blocks from Hellstone and copper, and the cold blocks from ice and copper. Raw lava and ice also contribute 4 kW per pair, and lava and water contribute 2 kW. Raw contacts can change phase during operation. The generator panel reads the same face samples as the power simulation and displays each pair's contribution.

Distant thermoelectric plants read their contact blocks through the simulation's background terrain reader. The plant retains the contact material and its terrain version, and live edits take precedence. An axis with a missing contact waits for its read. The reads share the existing background queue and leave capacity for ongoing terrain work. They do not add chunks to the resident terrain set or change the save format.

This 9 × 9 m layout uses two 12-generator layers and a cable separator as a repeatable unit. Read both plans from the top. `G` is a generator set to **Thermoelectric**, `H` is a solid hot block, `I` is a solid cold block, `C` is cable and `#` is masonry. Put cable of the same tier along the east riser in every layer. The native review in `tools/Review-Thermoelectric.ps1` builds 20 repeats with a 640-furnace load in a fresh save, then checks it during travel and after reopening the remote checkpoint.

| Generator layer | Cable layer |
|---|---|
| `#########` | `#########` |
| `###H#I###` | `#########` |
| `##IGHGI##` | `###CCC###` |
| `#HGIGHGI#` | `##CCCCC##` |
| `##HGIGH#C` | `##CCCCCCC` |
| `#IGHGIGH#` | `##CCCCC##` |
| `##IGHGI##` | `###CCC###` |
| `###I#H###` | `#########` |
| `#########` | `#########` |

Start with one cable layer, then repeat **generator, generator, cable** twenty times. Each generator position aligns with a bus cable above or below it. That gives 480 generators and 523 cable assemblies before connecting any loads. At 8 kW per cell the rated total is 3.84 MW. A single 2 MW armoured network would be undersized, so use a 16 MW resonant bus or split the tower into separate networks sized for the loads. This is a layout calculation. Delivered power depends on the actual contacts, load, buffer capacity and cable tier.

The grid now walks its ordered generation sources once per network tick. When a generator drains, the next consumer or battery resumes from that position. Generator priority, rotating load priority and each cable tier's throughput still govern delivery. Confirm delivery under load, after a bus break and after leaving the tower's loaded area. Replace a hot or cold contact before leaving to check invalidation. Reload the world from far away, then repeat with two towers and the Coker in the same world.

## Inventory and recipe browsing

The inventory screenshot puts the player and equipped gear beside hand crafting, with carried stock and the hotbar directly below. Bookmarked materials sit within easy reach and the catalogue can be searched by source. Large collections still need small, clear signals for what the player already has and what an item does.

AXIOM's side catalogue marks carried or equipped items in jade and shows the recipe, uses and pin shortcuts in the item tooltip. The crafting goal view can track quantities for a tower or ore-processing line. Check the same screen while shopping a large parts list, moving items between an open chest and the pack, and looking up an unfamiliar material with visually similar variants.

## Ore processing and steam

The Railcraft and IC2 discussion highlights why system compatibility mattered. Steel and zinc paid for a new processing route with predictable double yield, and the builders could expand its power supply to match. AXIOM's crusher already has deterministic ore-to-dust recipes alongside screening, while the Coker's oil and a water supply can feed steam power. A dedicated rock-crusher multiblock and cross-system upgrade path remain part of the comparison, along with measured power draw, yield and total cost per ingot.

## Native review still required

Use the same coastal site, four-floor layout, 110 connected ovens and long bridge for both a walking approach and a flight pass. Include a quarry catwalk view, the underside of the piers, a tree-room aisle, an active oven aisle and the roof. Capture at neutral daylight, low sun and night. Check thin silhouettes during movement and across streaming distances. Verify the farm-to-power route in Survival, a full output buffer, a severed pipe, save/reload mid-run and two players approaching from different directions.

Collect frame-time percentiles, mesh uploads, draw cost and server step timings with the line running and idle. Run timing without screenshot readback. The reference chat records lag and crashes but supplies no timings or hardware, so comparative performance needs a measured baseline. Physical rail freight, bulk liquid service, a masonry supply loop, tree breeding and layout-aware power planning are further workloads for AXIOM's own factory systems.
