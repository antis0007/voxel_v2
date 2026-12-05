# Structure language guide (ENG-ART-10)

Draft written from `crates/worldgen/src/architecture.rs` (`site_building`). Heights, bands and visibility distances are assumed, not measured; the owner has not reviewed them. No generator output changes.

## Rules
1. **Silhouette.** Each family has one readable skyline at 100 m: a height band plus a roof set. No two families share the same pair.
2. **Palette per area.** An area uses one `Palette` const (TIMBER, STONE, LIMESTONE, GLASSHOUSE) for wall and roof; a second may be used only for the frame.
3. **Landmark.** Each family has one feature above its body height, visible from `landmark_visible_from_m`.

## Reference sheets (site_building kinds; kind 1 is the bespoke watchtower and has no blueprint)
| kind | id | palette | height band m | skyline | landmark |
|---|---|---|---|---|---|
| 0 | woodland_hall | TIMBER | 4-30 | long_ridge | chimney_or_tower |
| 2 | limestone_house | LIMESTONE | 4-30 | stepped_roofs | tower |
| 3 | stone_keep | STONE | 6-40 | towers_and_walls | keep_tower |
| 4 | glasshouse | GLASSHOUSE | 3-30 | low_glass_roof | roof_lantern |
| 5 | stone_outpost | STONE | 4-40 | blocky_mass | watch_turret |

Data lives in `assets/structure_language.ron`. The audit test in `crates/worldgen/src/structure_language.rs` builds each kind for seeds 0..16 and checks `Building::top_m()` against the band. Failures are listed in `known_gaps`.

Not yet audited: roof sets, landmark presence, sites.ron families. The `site_building` kind names above are descriptive guesses.
