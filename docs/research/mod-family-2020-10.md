# October 2020 Forge pack

The supplied `2020-10 Modpack.zip` contains 58 top-level JARs and no pack scripts, configuration overrides or additional files. Most named versions target Minecraft 1.12.2. The [inventory](modpack-2020-10.inventory.json) records the archive and JAR SHA-256 hashes, declared loader and dependency metadata, namespaces, file counts, sample class and method paths, and nested artifacts. The [JAR crosswalk](modpack-2020-10.routes.json) records the reviewed routing of all 58 entries and their version caveats. Twelve support-only JARs have an explanation and no separate delivery row.

The scan enumerated 70,405 internal file paths, including 38,004 class files and 29,623 asset/data files. Static inspection sampled 2,579 class bodies and found 21,218 English localization keys. Of 4,114 recipe JSON files, 2,763 provided comparable output, input and recipe-type data. Custom serializers, code-defined recipes, XML and conditional integration registrations need separate analysis before using their quantities or unlocks.

## Leads for the new delivery rows

| Rows | Archive evidence and AXIOM scope |
| --- | --- |
| MP20-01–05 | Energy Converters has bridge, producer and consumer block entities. Advanced Generators has exchanger, syngas and turbine controllers plus port modules. Extreme Reactors has coolant, rotor, coil and reactor-controller parts. Use the existing conversion, heat, reactor and signal owners. |
| MP20-06–08 | Railcraft names electric and steam locomotives, cargo/tank carts, track layer/remover and bore entities. Implement traction, cargo handling and route work through the shared body, inventory and action systems. |
| MP20-09–10 | Vehicle Mod names workstation, engines, wheels, fuel equipment, tow bar, tractor and cargo, seed, fertilizer and fluid trailers. Start with a single serviceable chassis and one shared joint. |
| MP20-11–12 | Thermal Innovation supplies powered drill, saw, laser, magnet, injector and quiver leads. Industrial Foregoing includes a powered drill. Use the shared tool action, inventory and charge rules. |
| MP20-13 | Forge Multipart provides micro-parts, saws, slots and occlusion interfaces. MCMultiPart supplies an overlapping slot model. Ender IO and Thermal Dynamics provide transport parts and covers. Use one occupancy rule. |
| MP20-14–16 | Hwyla includes block and entity accessors and a HUD handler. Furniture Mod includes cabinets, drawers, seating, kitchen appliances and recipe registry classes. Reuse hit readouts, storage and cooking. |
| MP20-17–19 | Dark Utilities includes sneaky controls, block filters, grates, movement plates and a spawn suppression block. Bound visibility, movement and suppression through existing actions and fields. |
| MP20-20–21 | Industrial Foregoing names latex collection and processing, byproduct collection and composting. Forestry provides compatible farm and biomass references. Preserve growth, feed and waste accounting. |
| MP20-22–24 | PneumaticCraft Repressurized names chamber walls/valves/interfaces, lift bases and callers, UV exposure, PCB outcomes and assembly stations. Give each machine a bounded pressure, work or state contract. |
| MP20-25–28 | RFTools Power names cell tiers and an information screen. CoFH World includes weighted feature generators and deposit shapes. WR-CBE has sniffer and private-sniffer leads. Patchouli and Guide-API support authored references and unlocks. |

These are design leads from the archived release. R1 flags unresolved behavior, rates and conditional registrations. AXIOM uses original code, names, assets, balance and simulation rules. The archive was read as evidence and its binaries were never loaded. Reproduce the scan locally with `node tools/axiom-dev/parity-pack-cli.mjs <archive.zip>`. Add `--inventory` for internal paths, localization keys and parsed recipes.
