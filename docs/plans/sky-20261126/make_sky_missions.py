import json, os, sys

OUT = sys.argv[1]
S = "crates/app/src/shaders/"
REF = "docs/art/SKY_REFERENCE_20261126.md"

RULES = (
    "Rules for every step: colour must come out of transport (transmittance LUT, phase function, optical depth, "
    "irradiance). Do not add or keep a tint, palette, hue mix, saturation or grade to reach a reference colour. "
    "Extend the named function; do not add a second atmosphere, cloud or sun model. A WGSL struct is declared once. "
    "Tunables go in the named RON table, not in Rust. Reference photographs and measured targets: " + REF + "."
)

def step(title, task, acceptance, paths, mode="refine", query=None, targets=None):
    assert len(task) <= 1600, (title, len(task))
    assert len(acceptance) <= 700, (title, len(acceptance))
    assert 1 <= len(paths) <= 5, title
    s = {"title": title, "task": task, "acceptance": acceptance, "paths": paths, "mode": mode}
    if query:
        assert len(query) <= 600
        s["query"] = query
    if targets:
        files = [t["path"] for t in targets]
        assert len(set(files)) == len(files) and all(f in paths for f in files), title
        s["targets"] = targets
    return s

def mission(name, objective, paths, steps):
    assert len(steps) <= 12 and len(paths) <= 5 and len(objective) <= 16000
    m = {"action": "create", "objective": objective, "paths": paths, "steps": steps, "sourceContextVersion": 1,
         "settings": {"provider": "claude", "publication": "review", "checks": "compile", "maxAttempts": 12, "maxMinutes": 60}}
    with open(os.path.join(OUT, name + ".json"), "w", encoding="utf-8", newline="\n") as f:
        json.dump(m, f, indent=1)
    print(name, len(steps), "steps")

CAP = ("Reviewer capture: tools/Review-VisualDirection.ps1 -Case sky-ref -Shot {shot} -Label {label}, before and after, same executable settings.")

# ---------------------------------------------------------------- mission 1
m1 = [
 step("Sky reference shots in the capture script",
  "Add a `sky-ref` case to tools/Review-VisualDirection.ps1 with a `-Shot` parameter. Each shot fixes TimeOfDay, "
  "`--benchmark-weather`, `VOXEL_SKY_AIR`, camera pose and `VOXEL_SUBLIME=0`, cloud divisor 2, seed 2738958700, HUD hidden, and "
  "writes to target/reviews/sky-ref/<Label>/<Shot>.png. Sun height is 0.972*sin((t-0.25)*tau); the sun sets toward -x. Shots "
  "(id: time, weather, air, pose 'x,z,clearance,yaw,pitch'): "
  "S1 dusk-bands: 0.7614 (sun -4 deg), partly, continental, toward sun '0,0,90,-1.806,0.06'. "
  "S2 blue-hour: 0.7729 (-8 deg), clear, clean, same pose. "
  "S3 golden-away: 0.7329 (+6 deg), clear, humid, yaw turned 90 deg from the sun, pitch 0.10. "
  "S4 sun-in-haze: 0.7443 (+2 deg), partly, humid, toward sun. "
  "S5 red-disc: 0.7500 (0 deg), partly, smoke, toward sun, pitch 0.04. "
  "S6 overcast: 0.70, overcast, continental, pitch 0.15. "
  "S7 moon-veil: 0.02, partly, clean, looking at the moon (opposite the sun azimuth, pitch from moon height). "
  "S8 high-cloud-afterglow: 0.7614, partly, clean, toward sun, pitch 0.45. "
  "Do not change existing cases. Confirm that a later `--benchmark-weather` overrides the script's `partly`; if not, pass weather through one variable.",
  "The script accepts `-Case sky-ref -Shot S1..S8` and `-Shot all`; each shot's time, weather, air regime and pose appear in the "
  "printed command line; existing cases produce the same command line as before (diff the dry-run output for `-Case clouds`). "
  "No Rust or WGSL file changes.",
  ["tools/Review-VisualDirection.ps1"]),

 step("One sun irradiance for sky and clouds",
  "The sky-view LUT multiplies in-scatter by a literal 8.0 and a tint vec3(1.0, 0.98, 0.96) in generate_sky_view_lut, and the "
  "cloud march uses its own literal `cloud_solar_irradiance = 5.5`. These are two definitions of how bright the sun is and one "
  "authored colour. Remove the tint. Replace both literals with one constant declared once in atmosphere_runtime_shared.wgsl "
  "(or the existing atmosphere uniform if a sun-irradiance field already exists; search before adding) and used by both passes. "
  "Keep overall sky brightness at noon within 3% by choosing the constant from the old sky factor, and scale the cloud term by the "
  "ratio so clouds do not change brightness in this step. State the chosen value and the ratio in the report.",
  "`rg -n \"\\* 8\\.0|0\\.98, 0\\.96|cloud_solar_irradiance = 5\\.5\" crates/app/src/shaders` returns nothing; the new constant has exactly "
  "one definition; build-time WGSL validation passes. " + CAP.format(shot="S3", label="irradiance") + " Mean sky luminance differs by under 3%.",
  [S + "atmosphere_lut_generation.wgsl", S + "cloud_shader.wgsl", S + "atmosphere_runtime_shared.wgsl"],
  targets=[{"path": S + "atmosphere_lut_generation.wgsl", "line": 285}, {"path": S + "cloud_shader.wgsl", "line": 1318}]),

 step("Twilight sky is the LUT result",
  "runtime_sky_view_atmosphere_color adds CPU palette colours on top of the LUT (`light.sky_horizon_reserved.rgb * horizon_w * "
  "daylight * 0.03`, `sky_top_saturation.rgb * up * 0.02`, `fog_color_density.rgb * down * 0.04`) and replaces rays below 0.04 "
  "elevation with the tangent sky. generate_sky_view_lut adds a night floor from the CPU `sky_top` colour. The LUT already "
  "integrates Rayleigh, Mie, ozone and planet shadow with the sun below the horizon, so these terms are a second sky colour. "
  "Remove the three palette additions. Keep the tangent replacement only if a capture shows a seam without it, and say which. "
  "Replace the `night_sky` palette floor with an airglow constant in radiance units (spectrally flat, about 2e-4 of noon zenith "
  "luminance) declared in assets/atmosphere.ron on the preset, read through the existing atmosphere params path.",
  "No reference to sky_horizon_reserved, sky_top_saturation or fog_color_density remains inside runtime_sky_view_atmosphere_color; "
  "the LUT night term reads the preset field, not params.sky_top_reserved. " + CAP.format(shot="S2", label="twilight-lut") +
  " Target from photo 20261124_171844: zenith blue/red ratio above 2.0, a salmon band under 4 degrees high at the horizon, no green cast.",
  [S + "atmosphere_shared.wgsl", S + "atmosphere_lut_generation.wgsl", "assets/atmosphere.ron", "crates/app/src/render/atmosphere.rs"],
  targets=[{"path": S + "atmosphere_shared.wgsl", "line": 516}, {"path": S + "atmosphere_lut_generation.wgsl", "line": 284}]),

 step("Sky grade defaults to the transport result",
  "photographic_sky_radiance regrades the physical sky: a palette grade whose strength is `sky_grade` at twilight but hard-coded "
  "0.50 by day and 0.58 at night, an ozone tint, an authored belt of Venus and earth shadow, a veil, and `sunset_saturation`. "
  "The LUT already contains ozone absorption and the planet shadow. Make the function return `physical` unchanged when "
  "SkyArt.sky_grade is 0, at every time of day: route the day and night strengths through the same field, and remove the "
  "authored ozone tint and belt/earth-shadow terms outright (they duplicate transport). Set the shipped defaults of "
  "sky_grade to 0.0 and sunset_saturation to 1.0 in render/atmosphere_params.rs. Leave `VOXEL_SKY_GRADE` working as an "
  "explicit opt-in for review.",
  "With defaults, photographic_sky_radiance(physical, ..) == physical (assert by reading the code path: no arithmetic on the "
  "colour when sky_grade == 0). `rg -n \"0\\.50|0\\.58\" " + S + "atmosphere_shared.wgsl` shows no day/night grade constant. "
  + CAP.format(shot="S1", label="grade-off") + " Horizon to zenith must run orange-red, pale yellow, grey-teal, navy as in photo 20261123_175615.",
  [S + "atmosphere_shared.wgsl", "crates/app/src/render/atmosphere_params.rs"],
  targets=[{"path": S + "atmosphere_shared.wgsl", "line": 322}, {"path": "crates/app/src/render/atmosphere_params.rs", "line": 45}]),

 step("Remove the remaining sky hue overrides",
  "Three more places repaint the sky after transport: martin_vault (hue wells, swirl) in atmosphere_shared.wgsl, the sky-blue "
  "override in sky_shader.wgsl (the block computing `upper_sky`, strength up to 0.74, and its twin near line 272), and the body "
  "extinction literal `exp(-vec3(0.02, 0.05, 0.11) / ..)` used for celestial bodies instead of the transmittance LUT. "
  "Make martin_vault and the sky-blue override no-ops unless their existing review switch is set (find the switch; do not add "
  "a new env var; if none exists gate them on SkyArt.sky_grade > 0). Replace the body extinction literal with a transmittance "
  "LUT lookup at camera altitude along the body direction, the same call sun_disk uses.",
  "With defaults the sky shader's output for a sky pixel is atmosphere_color plus discs, stars and moods only. "
  "`rg -n \"0\\.02, 0\\.05, 0\\.11\" " + S + "` returns nothing. WGSL validation passes. " + CAP.format(shot="S3", label="no-override") +
  " Target from photo 20261124_162858: zenith pale blue, cream at 10 degrees, peach at the horizon, low saturation throughout.",
  [S + "atmosphere_shared.wgsl", S + "sky_shader.wgsl"],
  targets=[{"path": S + "atmosphere_shared.wgsl", "line": 265}, {"path": S + "sky_shader.wgsl", "line": 365}]),

 step("Sun disc colour and shape from the atmosphere",
  "sun_disk mixes the transmittance-reddened colour 55% toward an authored pale gold (`core_hue = mix(hue, vec3(1.0, 0.93, 0.78) "
  "* 1.06, 0.55 * mu)`), which is why the setting sun never goes red. Remove the mix: disc colour is sun colour times the "
  "transmittance LUT along the view ray, times limb darkening (keep u = 0.6). Add refraction flattening: compress the disc "
  "vertically about its centre by k(h) where h is the true elevation in degrees, using Bennett refraction "
  "R(h) = 1.02 / tan(radians(h + 10.3 / (h + 5.11))) arcminutes; k = 1 - (R(h - r) - R(h + r)) / (2 r * 60) with r the disc radius "
  "in degrees, clamped to [0.75, 1]. Clip the disc at the geometric horizon so a half-set sun shows a flat lower edge. "
  "Delete solar_disk_chroma if it still has no caller.",
  "No authored colour remains in sun_disk. At h = 0 the disc's height to width ratio is 0.80 to 0.88. "
  + CAP.format(shot="S5", label="sun-disc") + " Target from photos 20261124_163612 and 20261124_1636421: disc deep orange-red "
  "(red channel saturated, green under 45% of red), half hidden by the horizon, visibly wider than tall.",
  [S + "sky_shader.wgsl", S + "atmosphere_shared.wgsl"],
  targets=[{"path": S + "sky_shader.wgsl", "line": 175}, {"path": S + "atmosphere_shared.wgsl", "line": 164}]),

 step("Solar aureole from aerosol single scattering",
  "The glow around the sun is an exponential skirt (`skirt = exp(-max(theta - radius, 0) / (radius * 1.3))`) scaled by "
  "SkyArt.solar_glare. The 192x108 sky-view LUT cannot hold a lobe a few degrees wide, so the narrow aureole is faked. "
  "Replace the skirt with per-pixel aerosol single scattering inside 15 degrees of the sun: "
  "L = E_sun * T_view * (1 - T_aerosol_view) * P_cs(cos_theta, g) where g and the aerosol extinction are the active sky_air "
  "regime values already in the atmosphere uniform, T comes from the transmittance LUT, and P_cs is the Cornette-Shanks phase "
  "already in the shader library (find it; do not write another). Subtract the LUT's own Mie contribution in that cone, or "
  "fade the analytic term in with a weight equal to how much the LUT under-resolves it, and say which you did. The aerosol "
  "optical depth grows toward the horizon, so the glow must come out wider than tall at low sun without any shaping term.",
  "`rg -n \"skirt\" " + S + "sky_shader.wgsl` returns nothing; solar_glare is no longer read (remove the SkyArt field if nothing else uses it). "
  + CAP.format(shot="S4", label="aureole") + " Target from photos 20261124_162841/162845: amber glow about 12 degrees wide and 5 high "
  "centred on the sun, fading into grey-green sky, no hard ring.",
  [S + "sky_shader.wgsl", S + "atmosphere_shared.wgsl", "crates/app/src/render/atmosphere_params.rs"],
  targets=[{"path": S + "sky_shader.wgsl", "line": 197}]),

 step("Audit: horizon resolution of the sky-view LUT at twilight",
  "Read generate_sky_view_lut and its lookup in runtime_sky_view_atmosphere_color. Report: the latitude parameterisation (linear "
  "or Hillaire's quadratic around the horizon), how many texel rows cover elevations 0 to 6 degrees at 192x108, whether the LUT "
  "is filtered or point-sampled, and whether the azimuth axis is sun-relative. The reference dusk photographs put the whole "
  "orange to yellow to grey-teal transition inside about 6 degrees. Recommend the smallest change that gives at least 24 rows "
  "in that band (parameterisation first, resolution second) and estimate the cost. Do not edit code.",
  "Report names the mapping function and line, the row count in 0 to 6 degrees, and one recommended change with its texel and "
  "time cost. No source change.",
  [S + "atmosphere_lut_generation.wgsl", S + "atmosphere_shared.wgsl", "crates/app/src/render/atmosphere.rs"], mode="audit",
  targets=[{"path": S + "atmosphere_lut_generation.wgsl", "line": 179}]),

 step("Postprocess must not move sky chromaticity",
  "After the sky is right, postprocess still recolours it: grade_color saturation and vibrance, split_tone, `params.grade` tint and "
  "sublime_grade (default strength 1.0). For pixels at far depth (sky and clouds), apply only the tonemapper and exposure. "
  "Use the depth the pass already samples (`depth_px` in sublime_grade) to build one `is_sky` weight and multiply the "
  "colour-changing terms by (1 - is_sky). Ground pixels keep the authored grade unchanged. Do not add a new texture binding.",
  "For a sky pixel the postprocess output equals tonemap(exposure * input): verified by reading the path, no saturation, tint "
  "or split-tone arithmetic is reached when is_sky == 1. Ground pixels are unchanged. "
  + CAP.format(shot="S1", label="post-sky") + " Compare with VOXEL_SUBLIME=0 and =1: the sky region must be identical between the two.",
  [S + "postprocess.wgsl"],
  targets=[{"path": S + "postprocess.wgsl", "line": 132}]),
]
mission("01-sky-transport",
 "Make the sky and the sun at sunset, dusk and blue hour come from the atmosphere transport the engine already computes "
 "(Hillaire LUTs with Rayleigh, Mie, ozone and planet shadow), and remove the authored colour layers that currently overwrite "
 "it. Reference: eight shots S1 to S8 matched to the owner's photographs. " + RULES,
 [S + "atmosphere_shared.wgsl", S + "sky_shader.wgsl", S + "atmosphere_lut_generation.wgsl", S + "postprocess.wgsl",
  "tools/Review-VisualDirection.ps1"], m1)

# ---------------------------------------------------------------- mission 2
m2 = [
 step("Cloud sunlight is transmittance at the sample's altitude",
  "march_layer_core reads sun colour at the layer base and top (`sun_trans_base`, `sun_trans_top` from cloud_twilight_sun) and "
  "interpolates. cloud_twilight_sun then lifts luminance to 0.30, and photographic_cloud_sun mixes 40% authored amber and red "
  "(`hue = mix(vec3(1, 0.97, 0.92), vec3(1, 0.62, 0.28), amber * 0.80)`). So cloud colour at sunset is mostly painted. "
  "Make photographic_cloud_sun return only the transmittance LUT value for (altitude, sun height), including the planet-shadow "
  "visibility the LUT already holds, and remove the luminance lift from cloud_twilight_sun. Keep the base/top interpolation "
  "(two LUT reads per layer) but compute it from the LUT alone. Replace the literal 6360000.0 with the atmosphere uniform's "
  "planet radius. Clouds will get darker at dusk; that is correct and later steps add the real light (sky ambient, long light "
  "paths).",
  "photographic_cloud_sun and cloud_twilight_sun contain no colour literal and no luminance floor. `rg -n \"6360000\" " + S + "` returns nothing. "
  + CAP.format(shot="S1", label="cloud-sun") + " Target from photo 20261123_175615: low and mid bands are darker than the sky "
  "behind them and slate grey, not brown; S8: cloud at 7 km is still lit when cloud at 1 km is dark.",
  [S + "atmosphere_shared.wgsl", S + "cloud_shader.wgsl"],
  targets=[{"path": S + "atmosphere_shared.wgsl", "line": 400}, {"path": S + "cloud_shader.wgsl", "line": 1225}]),

 step("Remove authored cloud colour mixes",
  "Inside march_layer_core the lit colour passes through rim/warm/core/deep mixes between white and sun colour (the block from "
  "`let rim = mix(sun_rgb, sun_rgb * vec3(0.70, 0.80, 0.92), ..)` to `let deep = mix(white, sun_rgb, ..)`), cloud_shadow_chroma "
  "(authored shadow hue), `palette_shade` from light.cloud_palette, and ground-bounce tints "
  "(`ground_tint = mix(vec3(0.30, 0.33, 0.25), vec3(0.46, 0.34, 0.24), ..)`). Cloud droplets have single-scattering albedo of "
  "about 1 and scatter spectrally flat, so a cloud's colour is exactly the colour of the light reaching it. Replace the lit "
  "colour with sun_spectral_trans * (sum of scattering orders) and the shadowed colour with the ambient term only. Replace "
  "ground_tint with the LUT ground term already used by the sky (albedo vec3(0.16, 0.19, 0.12) times downwelling irradiance); "
  "move that albedo to one shared constant. Stop reading cloud_palette here and delete cloud_shadow_chroma.",
  "No vec3 colour literal other than black, white and the shared ground albedo remains between the start of the lighting block "
  "and the end of march_layer_core. cloud_shadow_chroma has no definition. The Lighting struct is unchanged in this step. "
  + CAP.format(shot="S4", label="cloud-neutral") + " Shadowed cloud sides must take the blue-grey of the sky opposite the sun, lit sides the sun's colour.",
  [S + "cloud_shader.wgsl", S + "atmosphere_shared.wgsl", S + "atmosphere_lut_generation.wgsl"],
  targets=[{"path": S + "cloud_shader.wgsl", "line": 1635}, {"path": S + "atmosphere_shared.wgsl", "line": 419}]),

 step("Directional sky ambient for clouds",
  "cloud_frame_hemisphere takes 4 atmosphere_color samples per frame as one ambient colour. At dusk the sky is strongly "
  "directional: a bright orange band at the sun's azimuth, navy overhead, grey-blue opposite. Extend the existing struct to "
  "five irradiance lobes computed once per frame from atmosphere_color: zenith, horizon toward the sun, horizon away from the "
  "sun, the two side horizons averaged, and the ground term. In the march, weight them per sample by height fraction in the "
  "layer (bases see ground and horizons, tops see zenith) and by the sample's exposure toward the sun azimuth using the density "
  "difference the light march already computes (no new density taps). This ambient is the only light for cloud in planet "
  "shadow, so it decides the silhouette colour at dusk.",
  "cloud_frame_hemisphere has one definition and returns the five lobes; no extra density samples per step (count texture "
  "fetches in the loop before and after). " + CAP.format(shot="S1", label="cloud-ambient") +
  " Target from photos 20261123_175615/175654: bands are dark slate with a faint warm underside on the side facing the glow, "
  "and thin edges let the orange sky show through.",
  [S + "cloud_shader.wgsl"],
  targets=[{"path": S + "cloud_shader.wgsl", "line": 44}]),

 step("Long light paths at low sun",
  "The light march toward the sun uses 4 taps (2 for cirrus) with cubic spacing and reaches 450 m in the low layer and 900 m "
  "elsewhere, then blends to the coarse cloud-shadow clipmap. At a sun elevation of 3 degrees a ray climbing out of a 1 km "
  "thick deck travels about 19 km, so self-shadowing and the lit undersides of sunset cloud are wrong. Make the reach "
  "min(layer_thickness / max(sin(sun_elevation), 0.02), 24 km) and keep the tap count: place the taps with the same cubic "
  "spacing, take the first two from the density field and the remaining optical depth from the shadow clipmap sampled along "
  "the ray at its far taps. For a sample below a cloud base with the sun under 8 degrees, the path to the sun runs under the "
  "deck: verify the clipmap lookup does not report the deck above as an occluder.",
  "Reach is a function of sun elevation and layer thickness, not a literal 450/900. Tap count unchanged (state fetches per "
  "step before and after). " + CAP.format(shot="S5", label="low-sun-paths") + " Target from photo 20261124_163612: the high "
  "sheet is lit orange from below across the whole sky, brightest under the sun, and the thick bar just above the sun is red "
  "at its lower edge and dark in its core.",
  [S + "cloud_shader.wgsl"],
  targets=[{"path": S + "cloud_shader.wgsl", "line": 1138}]),

 step("Water-droplet phase function",
  "cloud_phase mixes Cornette-Shanks forward, Henyey-Greenstein back, a broad lobe and an authored `silver` HG 0.90 lobe. "
  "Replace it with the Jendersie and d'Eon 2023 approximate Mie phase for water droplets (SIGGRAPH Talks 2023, 'An Approximate "
  "Mie Scattering Function for Fog and Cloud Rendering'): a blend of Henyey-Greenstein and Draine lobes whose four parameters "
  "(g_HG, g_D, alpha, w_D) are closed-form fits in droplet diameter d for 5 to 50 micrometres. Take the fit coefficients from "
  "the paper itself, not from memory, and cite the equation numbers in a comment. Droplet diameter is one value per layer "
  "(low 20, mid 14 micrometres) read from the atmosphere preset in assets/atmosphere.ron through the existing params path. "
  "Remove the `silver` argument and every caller's value for it: the silver lining must come from the forward peak. "
  "cirrus_phase stays separate (ice).",
  "cloud_phase(cos_theta, d) integrates to 1 over the sphere within 2% (add the check as a comment with the numeric result "
  "from a quick numeric sum, or a unit test only if the owner asks). No `silver` parameter remains. "
  + CAP.format(shot="S4", label="mie-phase") + " Cloud edges within 10 degrees of the sun are several times brighter than the cloud body.",
  [S + "cloud_shader.wgsl", "assets/atmosphere.ron", "crates/app/src/render/atmosphere.rs"],
  targets=[{"path": S + "cloud_shader.wgsl", "line": 674}]),

 step("Cloud regrades must not change chromaticity",
  "Two functions repaint finished cloud radiance: martin_cloud in cloud_shader.wgsl (authored hues against the sky, fringe gain, "
  "storm repaint) and stylise_cloud in cloud_composite.wgsl (recolours up to 30% by day). Make both chromaticity-preserving: "
  "they may scale luminance (contrast, fringe gain) but output.rgb must equal input.rgb times a scalar. Remove the hue terms. "
  "If a term only exists to recolour, delete it and its uniform input when nothing else reads it.",
  "For both functions, the returned rgb is `input.rgb * s` for a scalar s on every path (verify by reading). "
  "No vec3 colour literal remains in either. " + CAP.format(shot="S1", label="cloud-regrade") + " and S6.",
  [S + "cloud_shader.wgsl", S + "cloud_composite.wgsl"],
  targets=[{"path": S + "cloud_shader.wgsl", "line": 1760}, {"path": S + "cloud_composite.wgsl", "line": 474}]),

 step("Audit: clouds beyond 16 km",
  "CLOUD_MAX_DISTANCE_M is 16000. A cirrus sheet at 7.5 km altitude 16 km away sits 25 degrees above the horizon, so the march "
  "cannot draw any high cloud in the lowest 25 degrees of sky, which is where every reference sunset has its cloud bands "
  "(a 7.5 km sheet is visible to about 310 km). Report what, if anything, draws cloud past the march range today: check "
  "cloud_shader.wgsl for a far or horizon term, the globe cloud shell (render/globe/shell*.rs, globe_shell.wgsl) and whether it "
  "is drawn from the ground, and the extent in metres of the three weather clipmap levels. Then propose one far-field design "
  "that reuses the weather clipmap as the only coverage source and the existing per-layer lighting function: an analytic slab "
  "intersection per layer beyond the march range, optical depth = coverage * density_scale * thickness / sin(elevation), lit by "
  "the same sun transmittance, phase and aerial perspective. Do not edit code.",
  "Report states, with file and line, whether any cloud is drawn beyond 16 km from a ground camera, the clipmap extents, and a "
  "design that adds no second coverage source and no second lighting function, with its per-pixel cost.",
  [S + "cloud_shader.wgsl", S + "cloud_shared.wgsl", S + "weather_clip_shared.wgsl", S + "globe_shell.wgsl"], mode="audit",
  targets=[{"path": S + "cloud_shared.wgsl", "line": 22}]),

 step("Audit: why cloud temporal accumulation is off",
  "CLOUD_TEMPORAL_ENABLED is false in render.rs and the cloud pass runs at a divisor of 4 (clamped 2 to 4) with a heavy spatial "
  "filter (bilateral, Catmull-Rom, unsharp, alpha S-curve in reconstruct_cloud). The reference cirrus fibres are about 0.1 "
  "degree wide; at divisor 4 on a 2560 px wide, 100 degree view one cloud texel is 0.16 degree. Read the four gated sites in "
  "render.rs, cloud_temporal.wgsl and reconstruct_cloud. Report: what the temporal path does (reprojection source, history "
  "rejection, jitter), the defect that led to it being disabled if the code or comments say, and the smallest set of changes "
  "to ship a 4-frame jittered accumulation that reconstructs full-resolution cloud from quarter-resolution marches, with "
  "disocclusion handling at terrain edges. Do not edit code.",
  "Report lists each gated site with line, the reprojection and rejection method, the reason it is off or 'not stated', and "
  "an ordered change list with the files each change touches.",
  ["crates/app/src/render.rs", S + "cloud_temporal.wgsl", S + "cloud_composite.wgsl"], mode="audit",
  targets=[{"path": "crates/app/src/render.rs", "line": 1029}, {"path": S + "cloud_composite.wgsl", "line": 144}]),
]
mission("02-cloud-light",
 "Make cloud colour and brightness at sunset and dusk come from the light that reaches each cloud: sunlight attenuated by the "
 "atmosphere at the cloud's own altitude (so high cloud glows after low cloud has gone dark), long grazing light paths, a "
 "droplet phase function, and directional sky ambient. Remove the authored colour mixes that currently stand in for these. "
 "Run after mission 01-sky-transport. " + RULES,
 [S + "cloud_shader.wgsl", S + "atmosphere_shared.wgsl", S + "cloud_composite.wgsl", "crates/app/src/render.rs", "assets/atmosphere.ron"], m2)

# ---------------------------------------------------------------- mission 3
m3 = [
 step("Cirrostratus veil and long cirrus fibres",
  "The high layer is at most 240 m thick, marched in 24 steps, with fibres deliberately shortened (see the comment 'Long fibres "
  "fan out from the zenith under perspective' in sample_cirrus_density), and it is cut by 55% under low cloud "
  "(`w.high_amount *= 1.0 - smoothstep(0.30, 0.90, w.low_amount) * 0.55`). The reference skies need two forms the layer cannot "
  "make: a wide featureless ice veil of optical depth 0.05 to 0.3 that greys the upper sky and carries the sun's glow, and "
  "isolated bright fibre streaks tens of kilometres long. In cirrus_form_weights add a veil form with smooth density and "
  "kilometre-scale variation only. For fibres, raise the along-wind to cross-wind aspect to at least 40:1 and fade fibre "
  "contrast with elevation above 50 degrees instead of shortening them everywhere. Remove the high-layer suppression under "
  "low cover: an observer under broken low cloud still sees cirrus through the gaps; occlusion already handles the rest.",
  "cirrus_form_weights returns a veil weight; the high_amount suppression line is gone; step count for the high layer unchanged. "
  + CAP.format(shot="S4", label="cirrus-veil") + " Target from photos 20261124_162841/162845: grey-green upper sky from the veil, and one "
  "cream fibre streak about 25 degrees long and under 1 degree thick, brighter than the sky behind it.",
  [S + "cloud_shader.wgsl", S + "cloud_morphology.wgsl"],
  targets=[{"path": S + "cloud_shader.wgsl", "line": 825}, {"path": S + "cloud_morphology.wgsl", "line": 183}]),

 step("Moonlight is reflected sunlight",
  "Moon colour is an authored blue `[0.46, 0.58, 0.84]` in world.rs and the flat-world moon is always opposite the sun "
  "(`moon_dir = -sun_dir`), so it is always full. Derive moon irradiance instead: sun irradiance * lunar albedo "
  "(0.106, 0.094, 0.080, slightly red) * (moon angular radius)^2 * phase_function(phase angle), with the Lommel-Seeliger phase "
  "already used by cel_moon, then atmospheric transmittance from the LUT along the moon direction (a low moon is orange). Put "
  "the albedo in assets/atmosphere.ron on the preset. Do not change moon_dir in this step. The moon disc in sky_shader.wgsl "
  "must use the same irradiance and transmittance so the disc and the light it casts agree.",
  "`rg -n \"0\\.46, 0\\.58, 0\\.84\" crates/app/src` returns nothing; moon colour has one derivation used by the disc, the ground "
  "light and the cloud march. " + CAP.format(shot="S7", label="moonlight") + " Target from photo 20261123_180022: disc white, the "
  "lit cloud around it warm grey (#87856c in the photo), no blue cast.",
  ["crates/app/src/world.rs", S + "sky_shader.wgsl", "assets/atmosphere.ron", "crates/app/src/render/atmosphere.rs"],
  targets=[{"path": "crates/app/src/world.rs", "line": 469}, {"path": S + "sky_shader.wgsl", "line": 213}]),

 step("Moon lights the clouds with the droplet phase",
  "The moon term in march_layer_core is `moon_light * (beer0 * phase_moon * 0.55 + beer1 * 0.020)` with a Cornette-Shanks g of "
  "0.45: no forward peak, an authored 0.55, and no multiple scattering. Use the same lighting function as the sun: the layer's "
  "droplet phase function from mission 02 (cirrus_phase for the high layer), the same scattering orders, and the moon "
  "irradiance from the previous step. The light march already switches to the moon direction when night > 0.7; make that "
  "switch choose whichever of sun and moon delivers more irradiance at the sample so there is no dark gap at dusk.",
  "The sun and moon contributions call the same lighting code with different (direction, irradiance); the literals 0.55 and "
  "0.020 are gone. " + CAP.format(shot="S7", label="moon-cloud") + " Target from photo 20261123_180022: thin cloud within 10 degrees "
  "of the moon glows by forward scattering, texture visible, falling to black beyond about 20 degrees.",
  [S + "cloud_shader.wgsl"],
  targets=[{"path": S + "cloud_shader.wgsl", "line": 1681}]),

 step("Diffraction corona through thin cloud",
  "The moon's `halo` and `corona` are pow() lobes (`pow(cos_angle, 280) * 0.12`, `pow(cos_angle, 18) * 0.022`). Replace both "
  "with the diffraction corona of water droplets, for the sun and the moon. For a ray within 15 degrees of the body that "
  "crosses cloud of optical depth tau: L = E_body * tau * exp(-tau) * P(theta), where per colour channel "
  "P = (2 * J1(x) / x)^2 * (x^2 / (4 * pi)) normalised, x = pi * d * sin(theta) / lambda, lambda = 680, 550, 440 nm, d the "
  "layer droplet diameter. Average three values of d (0.85 d, d, 1.15 d) so the rings stay soft. Use a rational or polynomial "
  "J1 valid for x in 0 to 40 (Abramowitz and Stegun 9.4.4 and 9.4.6); put it in one shared function. tau along the view ray is "
  "the cloud pass's (1 - alpha) transmittance: use -log of it. Add the term where the body is composited over cloud, not "
  "inside the march.",
  "`rg -n \"280\\.0|, 18\\.0\\)\" " + S + "sky_shader.wgsl` returns nothing; one bessel_j1 function exists. With d = 14 micrometres the first "
  "red maximum falls 3 to 4 degrees from the body. " + CAP.format(shot="S7", label="corona") + " Target from photo 20261123_180022: "
  "blue-white inner aureole about 3 disc diameters wide, brown-orange ring outside it, no corona in clear sky.",
  [S + "sky_shader.wgsl", S + "cloud_composite.wgsl", S + "atmosphere_shared.wgsl"],
  targets=[{"path": S + "sky_shader.wgsl", "line": 222}]),

 step("Iridescence from droplet size",
  "Iridescent cloud is the same diffraction as the corona, seen farther from the sun on cloud whose droplets are small and "
  "nearly one size; the colour bands follow lines of equal droplet size, which follow the cloud's edge. Reuse the corona "
  "function. Give the mid and high layers a local droplet diameter d(x) = mix(d_edge, d_core, smoothstep(0, 0.35, density / "
  "layer_peak_density)) with d_edge 2 micrometres and d_core the layer value, using the density the march already has. "
  "Accumulate in the march, for samples with tau_from_camera < 1 and angle to the sun between 5 and 40 degrees, the single "
  "scatter term E_sun * T_sun * sigma * P(theta, d(x)) with no size averaging. Enable only where the existing lenticular or "
  "wave-cloud form weight is non-zero, so ordinary cumulus stays white.",
  "No colour ramp, hue rotation or palette is used: colour appears only through the three wavelengths in x. The term is zero "
  "where the wave-cloud weight is zero. " + CAP.format(shot="S8", label="iridescence") + " Target from photo ed6rgbq2n97c1: pastel "
  "pink, green and cyan bands that run parallel to the cloud edge, strongest 10 to 25 degrees from the sun, on cloud that is "
  "still sunlit while lower cloud is dark.",
  [S + "cloud_shader.wgsl", S + "cloud_morphology.wgsl", S + "atmosphere_shared.wgsl"],
  targets=[{"path": S + "cloud_shader.wgsl", "line": 916}]),

 step("Ice halo scales with optical depth",
  "cirrus_phase adds the 22 degree halo as `exp(-pow((cos_theta - 0.9272) / 0.040, 2)) * 0.08 * halo_elev_weight`, for the sun "
  "only, at a fixed strength. A halo is single scattering by hexagonal ice: it is visible only through thin cloud and has a "
  "sharp inner edge and a soft outer edge. Make the strength tau * exp(-tau) of the cirrus along the view ray, apply it for "
  "the moon as well, and shape it with a one-sided profile: zero inside 21.7 degrees, peak at 22.0, exponential fall to 26 "
  "degrees. Split by wavelength with inner edges at 21.54 (680 nm), 21.84 (550 nm) and 22.37 (440 nm) degrees so the inner rim "
  "is red by refraction, not by tint. Drop halo_elev_weight if it has no physical meaning.",
  "The halo term has no fixed 0.08 strength and is computed for whichever body lights the layer. Inner edge is red, outer "
  "blue-white. " + CAP.format(shot="S4", label="halo") + " With the veil from step 1 a faint ring appears at 22 degrees; with no "
  "cirrus there is none.",
  [S + "cloud_shader.wgsl"],
  targets=[{"path": S + "cloud_shader.wgsl", "line": 710}]),

 step("Overcast light is transmitted, not dimmed",
  "Under a full deck the ground is lit by `sun_intensity *= 1.0 - sun_occlusion * 0.65` plus authored overcast_ambient, "
  "overcast_top and overcast_horizon colours in world.rs. Replace them with the two-stream diffuse transmittance of the deck: "
  "T = (2/3 + mu0 + (2/3 - mu0) * exp(-tau / mu0)) / (4/3 + (1 - g) * tau) for conservative scattering (Meador and Weaver "
  "1980, Eddington), mu0 the sun's cosine, g = 0.85, tau the deck optical depth from the same weather summary the cloud "
  "shadow uses (find it; do not add a second coverage value). The direct beam is exp(-tau / mu0); the rest of T arrives as "
  "diffuse light from the deck underside with the CIE overcast distribution L(theta) = Lz * (1 + 2 sin(theta)) / 3. Colour is "
  "the sun's transmittance colour at deck altitude plus the sky above, both already computed. Delete the three authored "
  "overcast colours.",
  "`rg -n \"overcast_ambient|overcast_top|overcast_horizon|sun_occlusion \\* 0\\.65\" crates/app/src` returns nothing. Ground "
  "irradiance under tau = 20, mu0 = 0.3 is 8 to 12% of clear sky. " + CAP.format(shot="S6", label="overcast") +
  " Target from photos 20261125_173450/173540/173558: sky luminance within 15% from horizon to zenith, no shadows, ground and "
  "water take the sky's neutral blue-grey.",
  ["crates/app/src/world.rs", S + "world_shader.wgsl", S + "cloud_shader.wgsl"],
  targets=[{"path": "crates/app/src/world.rs", "line": 604}]),

 step("Stratiform bands with lens edges",
  "Photos 20261123_175615 and 175654 show the cloud form that dominates the owner's dusk references: long flat bands, each a "
  "thin lens tapering to nothing at both edges, stacked at slightly different heights and all parallel. sample_mid_density "
  "(altocumulus and altostratus) has no such form. Add a band form to the mid layer: coverage stretched at least 12:1 along "
  "the layer wind, vertical profile sqrt(1 - r^2) across the band so thickness goes smoothly to zero at the edges, two or "
  "three band sub-decks 150 to 400 m apart inside the existing mid slab bounds, and no small-scale billow. Drive its weight "
  "from the existing altostratus weather weight; do not add a weather channel.",
  "The mid layer bounds and step count are unchanged; no new weather texture channel or uniform. "
  + CAP.format(shot="S1", label="bands") + " Target: at least three separate horizontal bands within 15 degrees of the horizon whose "
  "ends feather out, each under 1.5 degrees thick, with open sky between them.",
  [S + "cloud_shader.wgsl", S + "cloud_morphology.wgsl"],
  targets=[{"path": S + "cloud_shader.wgsl", "line": 916}]),
]
mission("03-thin-cloud-night-overcast",
 "Add the optical effects of thin cloud that the reference photographs show and the engine lacks or fakes: an ice veil and long "
 "cirrus fibres, moonlight as reflected sunlight, forward-scattered moonlit cloud, the diffraction corona, iridescence from "
 "droplet size, a physical 22 degree halo, transmitted overcast light, and stratiform bands. Run after 02-cloud-light (it "
 "uses that mission's droplet phase function and per-layer droplet diameter). " + RULES,
 [S + "cloud_shader.wgsl", S + "sky_shader.wgsl", S + "cloud_morphology.wgsl", "crates/app/src/world.rs", "assets/atmosphere.ron"], m3)
