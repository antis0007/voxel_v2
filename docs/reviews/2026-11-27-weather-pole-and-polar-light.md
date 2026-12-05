# Weather pole and polar light (Geosystems P0 T7)

Read-only finding. No source edited.

## Frames (confirmed in source)
- Runtime weather axis: `crates/app/src/world/weather.rs:64`, `PlanetAxis::new(DVec3::NEG_Z, ...)`, obliquity 23.4 deg or 47 * setting.
- Synoptic north: `crates/app/src/world/weather/synoptic.rs:21`, `NORTH = (0,0,-1)`; latitude at line 167 is `dir.dot(NORTH).asin()`.
- Globe shell north: `crates/app/src/shaders/globe_shell.wgsl:600`, `GLOBE_NORTH = (0,0,-1)`; used at lines 267 and 281.
- Core default: `crates/core/src/planet_frame.rs:20`, `PlanetAxis::EARTHLIKE.north = +Y`.

Result: weather, synoptic and globe shell agree on -Z. Only the core `EARTHLIKE` constant uses +Y. Runtime weather overrides it with NEG_Z, so a caller using `EARTHLIKE` directly would put the pole on a different axis from weather.

Still to verify: the worldgen climate pole (`crates/worldgen/src/planet_climate.rs`) and the rails pole. A peer is editing `planet_climate.rs`, so it was not traced here.

## Pass 2 trace
- `PlanetAxis::new` (`planet_frame.rs:23`) falls back to +Y on a zero vector. No `NEG_Z` pole appears anywhere in `crates` besides the weather setup, and the audio and content hits are unrelated facings.
- The worldgen and rails poles are still untraced. `planet_climate.rs` is peer-owned. Next step: grep it for `PlanetAxis` or `north` once the peer lands.

## Captures still needed (not taken)
- Q1: orbit capture of a planet world with ice caps. Do the caps sit at the -Z poles of the shell? Answer: not measured. Record the command and the `target/reviews/` path when taken.
- Q2: capture above 70 deg climate latitude at solstice, solar time 0.0. Does high-latitude light behave correctly? Answer: not measured.
