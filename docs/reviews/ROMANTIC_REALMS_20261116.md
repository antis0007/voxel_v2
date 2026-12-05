# Romantic realms — art direction and native review

## Direction and acceptance

The owner's three supplied paintings set the direction: Pandemonium's immense
receding orders, black atmospheric masses and fire-lit copper; the other views'
deep arches, fractured classical masonry, pale sky, vegetation and human scale.
Borrow these compositional principles throughout AXIOM's dimensions, without
recreating the depicted landmarks. Retain the voxel silhouette and authored
pixel materials. Richness must come from coherent structure and concentrated
ornament, not uniform surface noise or an orange filter.

Review both a landscape composition and a walking-height view in every realm.
Look for distinct foreground/middle/distance, a readable architectural order,
deep openings, intentional focal light, and material detail that survives near
inspection. A successful build is not evidence that the painting-quality target
has been met. Exploration, survival, save reload and performance are separate
acceptance questions.

## Compatibility and implementation

New secondary worlds and built Hell gates select generator 352. Historical
generator layouts remain available, including 350's vertical Hell, 349's island
ecology, 401's Lightless arrival passage and 244's twisted Manyfold. Existing
blocks, drops and portal interfaces remain authoritative. Atmosphere changes
also appear in existing worlds. No new save schema or material identifiers.

- **Hell:** seed-varied palaces on 448 m regions, three receding walkable orders,
  arcaded foundations, recessed colonnades, stepped capitals, dentils, hollow
  towers, ribbed domes, processional lights and stair flights. Palaces are sampled
  as terrain and included in vertical streaming bounds; the suspended strata
  remain away from the selected palace clearings. The sky uses broad soot masses
  and selective ochre light. Furnace cracks gather into sparse thermal regions.
- **Highfold:** weathered limestone courts on selected larger islands, a small
  arrival portico, broken shafts and entablatures, broad sunlit cloud masses.
  Island terrain and trees retain the archipelago recipe.
- **Gloaming:** sparse ruined cloisters embedded in the forest, broken columns
  and fallen masonry, climbing growth and reclaimed paving, with the existing
  shrine and giant-tree silhouettes.
- **Gilded:** spreading capitals and stone vault ribs with gilded keystones in
  the existing gallery; the cave plan and editable layout remain authoritative.
- **Lightless:** an excavated two-level nave off the arrival passage, arcades,
  a narrow bridge over the dark, foxfire waymarks and sparse pedestal lamps.
  A faint, spatially bounded mineral fill reveals the nave; natural caverns
  retain their darkness and the existing survival hazard remains. Camps keep
  precedence over the new carving.
- **Crimson Hall:** a tall open entrance order, court-side arcades and a ribbed
  tile dome with gilded ribs on a windowed drum above the throne. Existing routes, chart, fixtures and liquids
  retain precedence. Deep arcaded foundations now join the stepped precinct;
  the authored stair and bridge routes have explicit headroom protection.
- **Manyfold:** gravity-aligned masonry courses, dark plinths, carved pilasters
  and restrained relief bands dress the twisted shell's existing solids. Marble
  paving and coffer-like ceiling ribs distinguish the grand halls; rough alleys
  retain their rubble character.

The reusable vocabulary is in `crates/worldgen/src/romantic.rs`; the large Hell
composition is in `crates/worldgen/src/nether/palace.rs`. World columns prepare
their structure once per XZ column. Air outside structure bounds pays only the
bounded dispatch; detailed carving is confined to the architecture.

## Evidence

Native candidate receipts and captures are recorded under
`target/romantic-realms-review/`. No automated test suite or hosted CI is run.

### Successive revisions

1. Established the architectural orders, seeded placement, material vocabulary
   and broader atmospheric masses. Candidate 1 compiled successfully. Native
   scenes were captured in Hell, Highfold, Gloaming, Gilded, Lightless and Hall.
   Manyfold reached its generated arrival but timed out during a command while
   another compilation was consuming resources; no visual claim follows from it.
2. The captures exposed obscured Hell towers, excessively bright furnace seams,
   pink/blue ornament fighting the infernal palette and coarse ruin cornices.
   Opened volcanic clearings around the palaces, preserved full tower bases,
   localized the heat, refined mouldings and added weathered pediments/growth.
3. Lightless's original capture was too dark to assess its nave. Added scoped
   mineral fill and occasional lamps; corrected unsupported upper lamps.
   Hall's crown needed a real drum and a less reflective tile body. Its arcades
   now share a pale stone palette.

4. Native views revealed that the infernal palette reverted to blue/pink at
   distance. Matched the distant shader averages to the bronze and ochre detail.
   Replaced the forest ruins' dark timber caps with weathered masonry. Joined
   Hall's upper rooms with arcaded terraces and extended its dome drum. Extended
   Manyfold's surface treatment to the active twisted-maze material families;
   seed 42's hall district was reviewed as well as the seed 74/137 alleys.
5. Strengthened the Hell setting after reviewing the full landscape: built an
   arcaded lower quay and approach causeway, added eroded basalt wings, opened
   more of the upper vaults, and concentrated lava emission into broad flowing
   channels separated by cold crust. Native candidate-5 panoramas confirmed the
   stronger dark/light separation. The low approach also exposed an overhang
   crossing the facade.
6. Lowered the clearing through that approach and refined new palace and ruin
   stairs to quarter-metre risers. The final build uses the release-fast profile
   without the earlier unoptimized-application override. Restricted the Hell
   loading bounds and full-height streaming branch to Hell. Added precise
   Hall, Gloaming and Lightless bounds and retained complete monument/island
   columns at distance, so quarter-metre scenes keep their lower arcades,
   pediments, finial and nave roof. Gloaming placement and bounds now share
   one calculation.

### Earlier build records

Candidate 1 hash: `cf6c885bb3a9aa3b8603b9d3d87d9e8a47062eb675bb99563296cc975fe23d82`.
Its superseded executable was removed to recover space; captures and receipts
remain. Build 2 reached code/shader compilation but could not replace a running
shared executable. Build 3 exposed an unrelated inventory-view ownership lookup;
the Inferno Blade card now uses the view's existing weapon bitmask. Build 4
validated 28 shader programs but ran out of disk while producing code. Only
failed review intermediates and an inactive compiler cache were removed; no
saves or captures were removed. Candidate 3 then compiled and produced complete
seven-dimension captures.

## Final build and evidence

Candidate 5 compiled successfully in build 7; 28 composed WGSL programs passed
build-time validation. No automated tests or hosted CI were run. The executable
uses an unoptimized application crate and optimized dependencies, so these
captures establish appearance rather than release performance.

Executable: `target/romantic-realms-review/candidate-5.exe`  
SHA-256: `935507b8a5ac484308b3db9b7add8b5f3dc6bfb86c17277067ae9d90c8ec1a6f`  
Build log: `target/romantic-realms-review/build-7.log`

Final pass-six review is pending. Build 15 compiled from frozen source but
failed at launch because its shared cache retained older material definitions.
Build 16 is rebuilding all project components in a private cache; no successful
native observation is claimed for that executable yet.

The review launcher opens the normal game menu using its own save directory:
[Open the review build](C:/dev/voxel_v2_backup/target/romantic-realms-review/Launch-Romantic-Realms.cmd).
The shared Current launch binding was not replaced. New architecture belongs to
new generator-352 dimensions; existing saves retain their recorded layouts.

The earlier review series contains 34 native captures across all seven dimensions,
with generator 352 observed in each. Seeds 74, 137 and 42 were sampled. Landscape
frames use one-metre voxels; Hell and Highfold also have quarter-metre close
views. All recorded camera probes were Air. These are static visual observations,
not traversal, combat, survival, save/reload or multiplayer acceptance.

| Dimension | Representative native view | Additional view |
|---|---|---|
| Hell | [View](C:/dev/voxel_v2_backup/target/axiom-dev/engine-worlds/534ccfcd4d1950d9/captures/nether-palace-vista-r4.png) | [View](C:/dev/voxel_v2_backup/target/axiom-dev/engine-worlds/3492d3ad80d75db6/captures/nether-palace-detail-r4-quarter.png) |
| Highfold | [View](C:/dev/voxel_v2_backup/target/axiom-dev/engine-worlds/53f8ffade2bc17e4/captures/highfold-arrival-court-r4-quarter.png) | [View](C:/dev/voxel_v2_backup/target/axiom-dev/engine-worlds/c8e35c567cf41cc3/captures/highfold-island-vista-r4-seed137.png) |
| Gloaming | [View](C:/dev/voxel_v2_backup/target/axiom-dev/engine-worlds/3a383f91f883cac2/captures/gloaming-forest-court-r4.png) | [View](C:/dev/voxel_v2_backup/target/axiom-dev/engine-worlds/d4b7ff0f51bb5836/captures/gloaming-canopy-r3.png) |
| Gilded Cave | [View](C:/dev/voxel_v2_backup/target/axiom-dev/engine-worlds/5fca3c1078c93d31/captures/gilded-procession-r3.png) | [View](C:/dev/voxel_v2_backup/target/axiom-dev/engine-worlds/5fca3c1078c93d31/captures/gilded-coin-cavern-r3.png) |
| Lightless | [View](C:/dev/voxel_v2_backup/target/axiom-dev/engine-worlds/2c77af13ad6319ed/captures/lightless-nave-r3.png) | [View](C:/dev/voxel_v2_backup/target/axiom-dev/engine-worlds/2c77af13ad6319ed/captures/lightless-upper-gallery-r3.png) |
| Hall | [View](C:/dev/voxel_v2_backup/target/axiom-dev/engine-worlds/a8d60c696d0f2edd/captures/hall-precinct-r4.png) | [View](C:/dev/voxel_v2_backup/target/axiom-dev/engine-worlds/a8d60c696d0f2edd/captures/hall-portico-r4.png) |
| Manyfold | [View](C:/dev/voxel_v2_backup/target/axiom-dev/engine-worlds/f60ead5c0e82342d/captures/manyfold-arrival-r4-hall-district.png) | [View](C:/dev/voxel_v2_backup/target/axiom-dev/engine-worlds/f60ead5c0e82342d/captures/manyfold-reverse-r4-hall-district.png) |

The images document a broad implemented art revision. Matching the references'
painting-level finish throughout procedural worlds remains an art acceptance
target. Additional seeds, distant streaming transitions, animated atmosphere,
existing-save travel, release performance and user acceptance remain unverified.
The art direction is recorded in `docs/design/PIXEL_ART_DIRECTION.md`.

AXIOM Dev rows L006, L009, L106, L111 and L112 carry this review as scoped scenic
evidence; it does not establish the separate loot, lifecycle or boss contracts.
