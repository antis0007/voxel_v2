# Planet radius constants (finding, read-only)

## Constants
| Value | Where | Meaning |
|---|---|---|
| 30,558 m | `crates/core/src/cube_sphere/atlas.rs:7` `RADIUS_M` | voxel atlas / terrain sphere |
| 20,371 m | `assets/star_systems.ron:38` home `radius_m` | space-system home body |
| 1,200,000 m | `assets/star_systems.ron:30` | star (not a planet) |
| 4,000 m | `assets/star_systems.ron:58`, `crates/worldgen/src/moonscape.rs:13` | moon (both agree) |
| 600,000 m | `assets/star_systems.ron:78` | giant |
| 6,360,000 m | `crates/app/src/render/atmosphere_config.rs:15` `RUNTIME_PLANET_RADIUS_M` | atmosphere scattering radius |
| 1,500 m | `crates/worldgen/src/civilization/regional.rs:3` | regional chart radius (unrelated) |
| `megastructures::PLANET_RADIUS_M` | used at `crates/app/src/planet.rs:288`; definition not found by grep of `PLANET_RADIUS_M\s*[:=]` | unresolved, check |

## Consumers
- Atlas `RADIUS_M`: `app/src/planet.rs:146,263`, `app/src/player.rs:693`, `app/src/planet/review.rs:128`, `worldgen/src/volcano.rs` (many lines), worldgen examples.
- Space-system home radius (20,371): `crates/space/src/system.rs:149` `surface_gravity` = G*mass/r^2; `design.rs:92`; `app/src/planet/bodies.rs:65`; `app/src/planet/influence.rs:233` (SOI and gravity); moon orbit and SOI come from the same table.

## Answer
Rails gravity, the moon's orbit and SOI, and `surface_gravity` use 20,371 m from `star_systems.ron`, not the atlas radius. With mass 6.09941e19 kg: g = 6.6743e-11 * 6.09941e19 / 20371^2 = about 9.81 m/s^2 (matches `space/src/system/tests.rs:233`). At atlas 30,558 m the same mass gives about 4.36 m/s^2.
The ron comment is not stale and the mass is not wrong for 20,371. The two radii disagree at runtime: the terrain sphere is about 1.5x larger than the body used for orbit and gravity. Moon geometry agrees (4,000 m).
Not verified here: whether player gravity near the home surface reads the space table (`player.rs:1112` reads the moon only) or a fixed constant; the atmosphere radius 6.36e6 is a separate render constant.
Fix options (owner decision): set home `radius_m` to 30,558 and raise mass to keep 9.81 (about 1.37e20 kg, which shifts the moon's period and SOI), or scale the atlas.
