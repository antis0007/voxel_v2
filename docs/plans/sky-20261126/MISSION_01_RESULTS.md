# Mission 01 (sky transport): what was done, 2026-11-26

Implemented directly in a session instead of through the dev panel. `01-sky-transport.json` is kept for the record; do not submit it.

Evidence is under `target/visual-direction/` (git-ignored). Labels: `sky-m1-before*` (old build, snapshot `_exe/12EC9240ECE477F3.exe`), `sky-m1-after1` to `sky-m1-after4` and `sky-m1-final*` (successive builds). Shots are `tools/Review-VisualDirection.ps1 -Case sky-ref -Shot S1..S8`, 1280x720, seed 2738958700.

## What the captures showed

Turning the authored sky layers off did not give a good sky. It gave a correct-hued but nearly black one: blue hour was a black dome with stars and a thin red line. Three real defects were underneath the paint:

1. **No exposure adaptation.** The sky is solved in one fixed radiance unit. A real sky loses several orders of magnitude between a 15 degree sun and nautical twilight, and an eye or camera follows it. The engine's exposure moves by under half a stop, so earlier passes painted brightness in (the CPU night floor, the palette additions, the grades), and hue came with it.
2. **Monochromatic coefficients.** The preset used Rayleigh and ozone values for 680/550/440 nm. A display's red band is centred near 610 nm, where ozone absorbs most and air scatters about 55% more. With the 680 nm values twilight kept too much red and lost green: pink and purple above an over-red horizon.
3. **A sun disc dimmer than its own glow.** The disc used a fixed gain, about 500 times under its physical radiance, so at the horizon it was darker than the haze around it. An authored pale-gold mix hid that at higher sun.

## Changes

| Step | Change | Files |
|---|---|---|
| 1 | `sky-ref` case with shots S1 to S8 | `tools/Review-VisualDirection.ps1` |
| 2 | Tint `vec3(1, 0.98, 0.96)` removed from sky and aerial-perspective scatter; the literal 8.0 is now `SKY_SUN_IRRADIANCE`. Not done: the cloud march still has its own 5.5 (the LUT module cannot share a constant with it; mission 02) | `atmosphere_lut_generation.wgsl` |
| 3 | The three CPU palette additions and the altitude gain are gone from `runtime_sky_view_atmosphere_color`. The palette night floor now enters only below astronomical twilight (sun under 12 degrees down) | `atmosphere_shared.wgsl`, `atmosphere_lut_generation.wgsl` |
| 4 | `SkyArt.sky_grade` defaults to 0 and gates day, twilight and night alike. `VOXEL_SKY_GRADE=0.18` restores the old look | `atmosphere_shared.wgsl`, `render/atmosphere_params.rs` |
| 5 | `martin_vault` and both sky-blue overrides run only with the grade on. Body extinction literal replaced by the transmittance table | `atmosphere_shared.wgsl`, `sky_shader.wgsl` |
| 6 | Sun disc: colour is transmittance along each pixel's own ray, radiance is irradiance over the disc's solid angle, refraction flattening (Bennett), no authored hue. `solar_disk_chroma` deleted | `sky_shader.wgsl`, `atmosphere_runtime_shared.wgsl` |
| 7 | The glare skirt and `SkyArt.solar_glare` are deleted. The aerosol phase lobe (g 0.76 to 0.80) is tens of degrees wide, so the sky table already resolves the aureole; the skirt was a second, narrower glow with no physical source | `sky_shader.wgsl`, `render/atmosphere_params.rs` |
| 8 | Audit answer: the table uses a signed quadratic elevation map, sun-relative azimuth, manual bilinear filtering; about 17 of 108 rows cover 0 to 6 degrees. No change made | none |
| 9 | Sky and cloud pixels (far depth) get the tonemap and the event wash only; saturation, split tone, vibrance and the sublime grade are skipped for them | `postprocess.wgsl` |
| new | Twilight adaptation: one scalar gain, (zenith key with the sun at 15 degrees / zenith key now) ^ `SkyArt.twilight_adaptation` (0.8), applied to sky and aerial-perspective scatter and stored in the sky table's alpha. `VOXEL_TWILIGHT_ADAPT=0` turns it off | `atmosphere_lut_generation.wgsl`, `atmosphere_runtime_shared.wgsl`, `render/atmosphere.rs`, `render/atmosphere_params.rs` |
| new | Preset recalibrated to band centres 610/545/450 nm: Rayleigh (8.9, 14.0, 30.1)e-6, ozone (2.49, 1.81, 0.20)e-6. Same change at the orbit model's scale and in the three other places that carried the old numbers | `assets/atmosphere.ron`, `render/atmosphere_config.rs`, `world/sky_air.rs`, `planet_air_shared.wgsl`, `world_shader.wgsl` |

## Result against the photographs

- **Blue hour (S2):** navy zenith, steel blue, pale band, peach horizon, dark cloud silhouettes. Matches the order and hues of `20261124_171844` and `20261123_180104`. Before: flat mauve.
- **Sunset toward the sun (S5, S3 pose):** amber glow in a blue-grey sky. Before: mauve dome with visible concentric rings around the sun.
- **Dusk (S1):** blue upper sky, yellow, orange, then a dark red-brown band in the lowest 3 degrees. The photograph is brightest at the bottom; see open items.
- **Sun at the horizon (S5, `sky-m1-final`):** the disc is visible in the glow, wider than tall, white-yellow at this exposure. Before it was a small pink dot; midway through this work it was a dark spot inside its own glow. The photograph `20261124_163612` shows the same white core with a red rim; a deep red disc needs hazier air or a lower exposure.
- **Midday (`sky-m1-final-midday` against `sky-m1-before-midday`):** the hard glare ring is gone and the aureole is wide and soft. The sky is a paler, greyer blue than before. That comes from two things: the authored blue override (up to 0.74) is off, and red-band Rayleigh scattering rose with the recalibration. Owner should look at this one.
- **1 km:** same sunset as the ground. **Orbit (12 km):** thin blue limb, lit cloud, stars; plausible, not compared with a before frame.

## Open, in order of visible effect

1. **Dark band at the very horizon** at dusk and in hazy air. Clouds-off captures (`sky-m1-noclouds`) show it is in the clear-sky solve. The low haze layer is in planet shadow there and only extinguishes; the light that should fill it is multiply scattered from the lit air above. Suspect the multiple-scattering table at low altitude with the sun below the horizon. Not diagnosed.
2. **Clouds are not on the adaptation gain.** Their sunlight still uses the unadapted 5.5, so at dusk sunlit cloud is too dark against the sky, and their colours still come from the authored mixes (maroon at dusk). Applying the gain alone blew them out to flat cream at sunset (`sky-m1-after4`), so it was taken back out. This is mission 02 and should start with its steps 1 and 2 plus the gain.
3. **Terrain sunlight is not on the gain either.** Ambient comes through the sky probe and follows it; direct sun on the ground at a low sun does not.
4. **The adaptation key is the zenith only.** It over-brightens scenes whose brightest part is near the sun. A key that includes the horizon toward the sun would be better.
5. **Night.** Below 12 degrees the sky is still the CPU palette floor, because moonlight scattering is not solved. Moon colour is still the authored blue (mission 03).
6. **Atmosphere top is 60 km** (`MAX_ATMOSPHERE_HEIGHT_M`), so no air is sunlit past about 7.9 degrees of solar depression and twilight ends early.
7. **Orbit and ground are still two models** (`planet_air_shared.wgsl` against the LUTs). Coefficients now match; the solves do not. `CEL_TWILIGHT` there is an authored colour.
8. **Cloud march artefacts** (stipple in thin cloud, horizontal striping) are visible in every capture and are older than this work.
9. **Flat tan slab below the camera at 3 km** (`sky-m1-after4-3km`). It is in the old build too (`sky-m1-before-3km`), so it predates this work: the planet cover mesh drawn as one flat lit quad at that altitude.
10. `SKY_SUN_IRRADIANCE` (LUT module) and `ATMOSPHERE_SUN_IRRADIANCE` (runtime) are the same number in two shader modules that cannot share a declaration.

## Not checked

Daytime beyond one midday frame toward the sun, overcast (S6), the moon shot (S7), high cloud afterglow (S8) on the final build, realms and hell, planet worlds, the integrated-GPU path, frame time. No tests were run.
