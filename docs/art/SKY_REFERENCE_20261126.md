# Sky reference set, 2026-11-26

Sixteen photographs the owner supplied as the target for clouds, sunsets, dusk, moonlight and overcast. The files are not in the repository (personal photos). Local copies: `artifacts/sky-reference-20261126/` (git-ignored); originals in the owner's Downloads folder under the same names.

Owner's instruction: match colour and quality with real shader and lighting work. No hue shifts, tints, palettes or grades to fake a match.

Work queue: `docs/plans/sky-20261126/` (three missions, 25 steps). Capture shots S1 to S8 below are defined by the first step of mission 01.

## What each photograph shows

Colours are sRGB averages of the middle third of the frame at the stated height from the top (0.05 = near the top edge). Phone white balance and exposure are baked in, so use them for ratios and ordering, not absolute values.

| Shot | Files | Conditions | What to reproduce | Measured |
|---|---|---|---|---|
| S1 dusk bands | `20261123_175615`, `20261123_175654` | Sun about 4 to 6 degrees below the horizon, layered mid cloud | Flat parallel cloud bands, each a thin lens with feathered ends, darker than the sky behind them and slate grey. Sky behind runs orange-red at the horizon, pale yellow, grey-teal, navy, all within about 8 degrees. | 0.50 `#796752`, 0.60 `#8f5840`, top `#19181e` |
| S2 blue hour | `20261124_171844`, `20261123_180104` | Sun about 6 to 8 degrees down, clear or one dark sheet | Smooth navy to steel blue to pale cyan, then a thin salmon band at the horizon. Blue comes from ozone absorption on long twilight paths. | top `#1d2b3f`, 0.35 `#5f7495`, 0.50 `#bd9882` |
| S3 golden hour, away from sun | `20261124_162532`, `20261124_162858` | Sun a few degrees up, clear, hazy | Pale desaturated blue overhead, cream by 10 degrees, peach at the horizon. Faint cirrus slightly brighter than the sky. | top `#92a6ba`, 0.35 `#bec7c7`, 0.50 `#e0d2b6`, 0.60 `#e0ba92` |
| S4 sun in haze | `20261124_162841`, `20261124_162845`, `20261124_162846` | Sun 1 to 2 degrees up behind trees, thin ice veil | Grey-green upper sky (veil), an amber glow around the sun that is wider than tall, one long cream cirrus fibre lit from below. | top `#636d70`, 0.50 `#b09e76`, 0.60 `#ba935a` |
| S5 red disc | `20261124_163612`, `20261124_1636421` | Sun half set, smoky or dusty air | Deep orange-red disc, flattened, cut by the horizon. High cirrus sheet lit orange from below across the sky. A thick cloud bar just above the sun glowing red at its lower edge. A dark mauve haze band along the horizon. | 0.35 `#e3a15d`, 0.50 `#bd754d`, 0.60 `#835451` |
| S6 overcast | `20261125_173450`, `20261125_173540`, `20261125_173558` | Full stratus deck, blue hour | Uniform sky, luminance within about 15% from horizon to zenith, faint large-scale mottling, no shadows. Ground and water take the sky's colour. | top `#a6c5fb`, 0.35 `#a5bff4` |
| S7 moon through cloud | `20261123_180022` | Full moon behind thin altostratus | White disc, blue-white inner aureole about three disc diameters wide, brown-orange outer ring (diffraction corona), cloud texture lit by forward scattering, black beyond about 20 degrees. No blue cast. | 0.35 `#72705d`, 0.50 `#87856c` |
| S8 iridescent wave cloud | `ed6rgbq2n97c1` | Just after sunset, very high wave cloud | Pastel pink, green and cyan bands running parallel to the cloud's edge. The high cloud is still sunlit while lower cloud is dark grey-brown. | band region `#c5b1a3` average |

## Physical cause of each feature, and where the engine stands

| Feature | Cause | Engine today |
|---|---|---|
| Twilight gradient, blue hour | Rayleigh and ozone on long paths with the sun below the horizon, planet shadow | Computed by the LUTs (`atmosphere_lut_generation.wgsl`), then overwritten by authored grades (`photographic_sky_radiance`, `martin_vault`, sky-blue override, CPU palette terms) |
| Red flattened sun | Transmittance on a horizon path; differential refraction | Reddening computed, then mixed 55% toward pale gold; no flattening |
| Glow around a low sun | Aerosol forward scattering, more optical depth near the horizon | An exponential skirt, not a phase function |
| High cloud lit after low cloud is dark | Sunlight transmittance and planet shadow at the cloud's altitude | Transmittance read at layer base and top, then 40% authored amber and a luminance lift |
| Cloud lit from below at sunset | Grazing light paths tens of kilometres long | Light march reaches 450 to 900 m |
| Dark silhouette bands at dusk | Cloud in planet shadow, lit only by directional sky light | One ambient colour from four sky samples; several authored colour mixes |
| Cloud bands near the horizon | High cloud is visible to about 300 km | March stops at 16 km, so no high cloud in the lowest 25 degrees |
| Fine cirrus fibres | Thin ice streaks about 0.1 degree wide | Quarter-resolution march, no temporal accumulation, fibres shortened |
| Corona around the moon | Diffraction by droplets, angle depends on wavelength and droplet size | Two `pow()` lobes |
| Iridescence | The same diffraction on small, uniform droplets; bands follow droplet size | Missing |
| Overcast light | Diffuse transmission through the deck | A dimming factor and three authored colours |
| Moonlight colour | Reflected sunlight, slightly red, then the atmosphere | Authored blue constant |
