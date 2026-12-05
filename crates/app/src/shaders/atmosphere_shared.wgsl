// ============================================================
// atmosphere_shared.wgsl
//
// Physically-motivated atmosphere model for Hillaire-style sky rendering.
// Replaces the old hand-crafted gradient with:
//   - Rayleigh scattering (wavelength-dependent → blue sky, orange sunsets)
//   - Mie aerosol forward-scatter (sun halo, horizon haze)
//   - Twilight arc with Belt of Venus
//   - sky_transmittance_to_sun() helper for cloud/terrain illumination coupling
//
// All utility functions (hash12, noise2, fbm2, etc.) are kept unchanged
// because cloud_shader.wgsl depends on them.
// ============================================================

// ---- Scalar / vector utilities ----

fn saturate1(x: f32) -> f32 {
    return clamp(x, 0.0, 1.0);
}

fn saturate3(v: vec3<f32>) -> vec3<f32> {
    return clamp(v, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn rotate2(v: vec2<f32>, angle: f32) -> vec2<f32> {
    let s = sin(angle);
    let c = cos(angle);
    return vec2<f32>(c * v.x - s * v.y, s * v.x + c * v.y);
}

fn safe_normalize2(v: vec2<f32>, fallback: vec2<f32>) -> vec2<f32> {
    let len2 = dot(v, v);
    if len2 > 1e-6 {
        return v * inverseSqrt(len2);
    }
    return normalize(fallback);
}

// ---- 2-D noise helpers (used by cloud_shader.wgsl) ----

fn hash12(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2<f32>(127.1, 311.7))) * 43758.5453123);
}

// Integer-domain hash for cell IDs. Avoids f32 precision collapse at large world
// coordinates. Uses a Murmur-inspired mix: all arithmetic stays in u32 modular
// space, so output is always uniformly distributed regardless of cell index magnitude.
fn hash_cell1(c: vec2<i32>, salt: i32) -> f32 {
    var h = bitcast<u32>(c.x * 1619 + c.y * 31337 + salt * 6971 + 1013904223);
    h ^= h >> 16u;
    h  = h * 0x45d9f3bu;
    h ^= h >> 16u;
    h  = h * 0xac4d1c7fu;
    h ^= h >> 16u;
    return f32(h) / 4294967296.0;
}

fn hash_cell2(c: vec2<i32>, salt: i32) -> vec2<f32> {
    return vec2<f32>(hash_cell1(c, salt), hash_cell1(c, salt + 7919));
}

fn noise2(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);

    let a = hash12(i);
    let b = hash12(i + vec2<f32>(1.0, 0.0));
    let c = hash12(i + vec2<f32>(0.0, 1.0));
    let d = hash12(i + vec2<f32>(1.0, 1.0));

    let x0 = mix(a, b, u.x);
    let x1 = mix(c, d, u.x);
    return mix(x0, x1, u.y);
}

fn fbm2(p: vec2<f32>) -> f32 {
    var value = 0.0;
    var amp = 0.55;
    var freq = 1.0;
    for (var i: i32 = 0; i < 3; i = i + 1) {
        value += noise2(p * freq) * amp;
        freq *= 2.07;
        amp *= 0.5;
    }
    return value;
}

fn billow2(p: vec2<f32>) -> f32 {
    return 1.0 - abs(noise2(p) * 2.0 - 1.0);
}

// ============================================================
// ATMOSPHERIC PHYSICS HELPERS
// ============================================================

// Rayleigh scattering phase function: p(θ) = 3/(16π) * (1 + cos²θ).
// Returns a scalar; multiply by wavelength-dependent β to get spectral scatter.
fn rayleigh_phase(cos_theta: f32) -> f32 {
    // 3.0 / (16.0 * π) ≈ 0.059683
    return 0.059683 * (1.0 + cos_theta * cos_theta);
}

// Henyey–Greenstein Mie phase function for aerosol forward scatter.
// g ∈ [0.6, 0.85] for typical atmospheric aerosols.
// Used for the sun corona, haze glow, and cloud self-shadowing.
fn mie_phase_atmo(cos_theta: f32, g: f32) -> f32 {
    let g2 = g * g;
    let d  = max(1.0 + g2 - 2.0 * g * cos_theta, 0.0001);
    return (1.0 - g2) / (12.56637 * pow(d, 1.5));
}

// Approximate spectral transmittance from a given altitude to the sun.
//
// Uses Beer–Lambert extinction with Rayleigh cross-sections scaled so the
// visible sky has calibrated brightness.  The Rayleigh cross-sections are
// proportional to λ⁻⁴ (5.8 : 13.5 : 33.1 for R : G : B), so low-elevation
// paths (large air-mass) attenuate blue more than red → orange/red sunsets.
//
// sun_height: sin(sun elevation angle).  Negative = below horizon.
// Returns a vec3 colour tint to apply to direct illumination.
fn analytic_sky_transmittance_to_sun_at_altitude(
    sun_height: f32,
    altitude_m: f32,
) -> vec3<f32> {
    // Game-scale normalised Rayleigh cross-sections (R, G, B).
    // Ratios are physical; overall magnitude is tuned so direct sun appears
    // white at zenith and deep orange near the horizon.
    let rayleigh_density = exp(-max(altitude_m, 0.0) / 8000.0);
    let mie_density = exp(-max(altitude_m, 0.0) / 1200.0);
    let beta_r = vec3<f32>(0.00529, 0.01235, 0.03022) * rayleigh_density;
    // Mie (white aerosol) adds a uniform extinction component.
    let beta_m = 0.00100 * mie_density;

    // Optical path length ~ 1 / sin(elevation), clamped to prevent singularity.
    // At sun_height = 0 (horizon) path ≈ 12.5; at 90° (zenith) path ≈ 1.
    let path = min(1.0 / max(sun_height + 0.08, 0.015), 38.0);

    let tau = (beta_r + vec3<f32>(beta_m)) * path;
    return exp(-tau);
}

fn sky_transmittance_to_sun_at_altitude(
    sun_height: f32,
    altitude_m: f32,
) -> vec3<f32> {
    // Transmittance is the first atmosphere stage with explicit runtime
    // ownership. The analytic path remains available as a named fallback while
    // the rest of the LUT stack is still being migrated.
    if atmosphere_mode() != ATMOSPHERE_MODE_ANALYTIC_FALLBACK {
        return sample_atmosphere_transmittance_lut(sun_height, altitude_m);
    }
    return analytic_sky_transmittance_to_sun_at_altitude(sun_height, altitude_m);
}

fn sky_transmittance_to_sun(sun_height: f32) -> vec3<f32> {
    return sky_transmittance_to_sun_at_altitude(sun_height, 0.0);
}

// Photograph-guided radiance response. Keep extinction/transmittance physical;
// art direction belongs to illumination, never opacity or a full-screen tint.
fn photographic_twilight(sun_height: f32) -> f32 {
    return smoothstep(-0.26, -0.02, sun_height)
        * (1.0 - smoothstep(0.06, 0.40, sun_height));
}

fn radiance_chroma(color: vec3<f32>) -> vec3<f32> {
    return color / max(dot(color, vec3<f32>(0.2126, 0.7152, 0.0722)), 0.00001);
}

fn sky_luma(color: vec3<f32>) -> f32 {
    return dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn sky_chroma(color: vec3<f32>, amount: f32) -> vec3<f32> {
    return mix(vec3<f32>(sky_luma(color)), color, amount);
}

// Value noise for the vault's swirl; 3D so the ring around the light has no seam.
fn vault_hash(p: vec3<f32>) -> f32 {
    let q = fract(p * vec3<f32>(0.1031, 0.1030, 0.0973)) + vec3<f32>(0.11, 0.37, 0.71);
    let r = q + dot(q, q.yzx + 33.33);
    return fract((r.x + r.y) * r.z);
}
fn vault_noise(p: vec3<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    return mix(
        mix(mix(vault_hash(i), vault_hash(i + vec3<f32>(1.0, 0.0, 0.0)), u.x),
            mix(vault_hash(i + vec3<f32>(0.0, 1.0, 0.0)), vault_hash(i + vec3<f32>(1.0, 1.0, 0.0)), u.x), u.y),
        mix(mix(vault_hash(i + vec3<f32>(0.0, 0.0, 1.0)), vault_hash(i + vec3<f32>(1.0, 0.0, 1.0)), u.x),
            mix(vault_hash(i + vec3<f32>(0.0, 1.0, 1.0)), vault_hash(i + vec3<f32>(1.0, 1.0, 1.0)), u.x), u.y),
        u.z);
}
// The vortex around the light in Martin's skies: long arcs of vapour that wind
// in toward the luminous centre. Coordinates are the angle around the light
// and the log of the distance from it, with the angle sheared by distance so
// the arcs spiral. Returns -0.5..0.5; multiply radiance by one plus a share.
// The storm vault is built of masses, not of an even deck: great dark bodies
// of cloud with paler rifts torn between them, drifting with the wind, and a
// band of far light left open along the horizon under the whole weight of it.
// x: 0 in the heart of a mass, 1 in a rift. y: the horizon band, 0..1.
fn martin_storm_masses(dir: vec3<f32>) -> vec2<f32> {
    let deck = dir.xz / max(dir.y + 0.16, 0.12);
    let wind = light.weather_globals[0].zw;
    let t = light.weather_globals[0].x * max(light.weather_globals[0].y, 0.3) * 0.012;
    let m1 = vault_noise(vec3<f32>(deck * 0.42 + wind * t, 1.7));
    let m2 = vault_noise(vec3<f32>(deck * 1.05 + wind * t * 1.6 + vec2<f32>(4.0, -9.0), 7.1 + m1 * 1.5));
    let rift = smoothstep(0.34, 0.66, m1 * 0.64 + m2 * 0.36);
    return vec2<f32>(rift, exp(-max(dir.y, 0.0) * 13.0));
}
fn martin_swirl(dir: vec3<f32>, sun: vec3<f32>) -> f32 {
    let mu = dot(dir, sun);
    let rho = sqrt(max(2.0 - 2.0 * mu, 1.0e-4));
    let side = dir - sun * mu;
    let len = length(side);
    if len < 1.0e-4 { return 0.0; }
    let axis = normalize(cross(sun, select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(sun.y) > 0.95)));
    let e = vec2<f32>(dot(side, axis), dot(side, cross(sun, axis))) / len;
    let lr = log(rho);
    let turn = lr * 1.35 + light.weather_globals[0].x * 0.004;
    let c = cos(turn);
    let s = sin(turn);
    let w = vec2<f32>(c * e.x - s * e.y, s * e.x + c * e.y);
    // Low frequency round the light and high frequency across it: the forms
    // are long arcs, several times longer than they are wide, not blots.
    let broad = vault_noise(vec3<f32>(w * 0.95, lr * 4.4));
    let fine = vault_noise(vec3<f32>(w * 2.1 + vec2<f32>(7.3, 1.9), lr * 8.0 + broad * 2.2));
    // Arcs fade into the blaze at the centre and die out opposite the light.
    let band = smoothstep(0.10, 0.45, rho) * (1.0 - smoothstep(1.35, 1.95, rho));
    // Shaped so the arcs are definite bands of light and dark vapour, not a
    // faint mottle: most of the vault sits near one of the two values.
    let v = broad * 0.70 + fine * 0.30;
    return (smoothstep(0.30, 0.70, v) - 0.5) * band;
}

// The sublime vault, after John Martin. The sky is not an even dome: the
// light sits in a well, cream at the core and rose-amber around it, and the
// vault falls away from it into slate and umber. Terrain haze and cloud fill
// read this same function, so far ground toward the light glows with it and
// the ground away from it sinks into the same cool dark.
// `dome` is 1 for the sky itself. Air in front of terrain passes less, so it
// takes the vault's hue without the blaze washing the middle distance out.
fn martin_vault(c: vec3<f32>, dir: vec3<f32>, dome: f32) -> vec3<f32> {
    let sun = normalize(light.sun_dir_intensity.xyz);
    let open_sky = saturate1(1.0 - saturate1(light.weather_clip_summaries[0].y) * 0.70
        - saturate1(light.weather_clip_summaries[0].z) * 0.40);
    // Authored vault: off unless the sky grade is switched on (SkyArt.sky_grade).
    if light.realm[11].w > 0.0 || light.sky_art[0].z <= 0.0 { return c; }
    let up = smoothstep(-0.16, -0.03, sun.y);
    let low = (1.0 - smoothstep(0.10, 0.46, sun.y)) * up;
    let day = smoothstep(0.22, 0.60, sun.y);
    let y = sky_luma(c);
    // Chord from the light: 0 at the sun, 2 opposite it.
    let d2 = max(2.0 - 2.0 * dot(dir, sun), 0.0);
    let core = exp(-d2 / 0.085);
    let ring = exp(-d2 / 0.62);
    let reach = exp(-d2 / 2.1);
    let above = max(dir.y, 0.0);
    var out_c = c;
    // Low sun: hue and value both fall away from the light.
    let far_hue = mix(vec3<f32>(0.62, 0.66, 1.0), vec3<f32>(0.86, 0.72, 0.90), exp(-above * 5.0));
    var hue = mix(far_hue, vec3<f32>(0.96, 0.46, 0.30), reach);
    hue = mix(hue, vec3<f32>(1.0, 0.66, 0.38), ring);
    hue = mix(hue, vec3<f32>(1.0, 0.93, 0.78), core);
    let gain = mix(0.80 + 0.25 * reach, 0.40 + 0.48 * reach + 0.46 * ring + 0.36 * core, dome);
    let dusk = low * (0.35 + 0.65 * open_sky);
    out_c = mix(out_c, radiance_chroma(hue) * y * gain, dusk * 0.72);
    // High sun: a cream luminous haze stands on the horizon and the blue
    // above it stays clear, as in The Plains of Heaven.
    let cream = exp(-above * 5.5) * day * (0.4 + 0.6 * open_sky);
    out_c = mix(out_c, radiance_chroma(vec3<f32>(1.0, 0.955, 0.86)) * y * (1.0 + 0.16 * reach), cream * 0.62 * mix(0.5, 1.0, dome));
    // Storm: the vault closes to slate-green and umber and the light survives
    // only as a pale rift where the sun stands behind the cloud.
    let storm = smoothstep(0.03, 0.22, saturate1(light.weather_clip_summaries[0].z)) * up;
    if storm > 0.0 {
        let ys = sky_luma(out_c);
        let masses = martin_storm_masses(dir);
        let storm_hue = mix(vec3<f32>(0.60, 0.63, 0.60), vec3<f32>(0.80, 0.60, 0.44), exp(-above * 3.0));
        // Sky seen through a rift is the pale light behind the storm, never
        // a patch of fair-weather blue.
        var rift = mix(storm_hue, vec3<f32>(0.96, 0.94, 0.84), max(ring, 0.35 + masses.x * 0.60));
        rift = mix(rift, vec3<f32>(1.0, 0.90, 0.70), masses.y * 0.8);
        let storm_gain = mix(0.72, 0.36 + 0.55 * masses.x + 0.30 * reach + 1.05 * ring + 0.70 * masses.y, dome);
        out_c = mix(out_c, radiance_chroma(rift) * ys * storm_gain, storm * 0.86);
    }
    // Vapour winding round the light, on the dome only.
    if dome > 0.5 {
        let wind_up = max(dusk, storm) * 0.95 + day * 0.14;
        out_c *= exp2(martin_swirl(dir, sun) * wind_up * 1.1);
    }
    return max(out_c, vec3<f32>(0.0));
}

// Layered sky, not a two-stop blend. A photographed sky is palest and least
// saturated at the horizon, most chromatic a little above it, and deeper
// toward an ozone-shifted zenith. Sunset is a solar aureole plus a pink
// antisolar belt, with the zenith left blue.
// `haze` weights the fog-colour seam and its luminance floor. The sky dome
// passes 1.0. Aerial-perspective in-scatter passes how opaque its path is, so a
// nearby surface (in-scatter ~ 0) is not lifted toward the horizon fog colour.
fn photographic_sky_radiance(physical: vec3<f32>, dir: vec3<f32>, haze: f32) -> vec3<f32> {
    let sun = normalize(light.sun_dir_intensity.xyz);
    let twilight = photographic_twilight(sun.y);
    let day = smoothstep(0.04, 0.30, sun.y);
    let night = 1.0 - smoothstep(-0.16, 0.02, sun.y);
    let sun_az = safe_normalize2(sun.xz, vec2<f32>(1.0, 0.0));
    // Unnormalised xz: the azimuth term fades to neutral at the zenith, where a
    // normalised direction is undefined and split the sky into a seam point.
    let toward = saturate1(dot(sun_az, dir.xz) * 0.5 + 0.5);
    let elev = dir.y;
    let above = max(elev, 0.0);

    let zenith = max(light.sky_top_saturation.rgb, mix(vec3<f32>(0.02, 0.05, 0.12), vec3<f32>(0.001), night));
    let horizon_col = max(light.sky_horizon_reserved.rgb, mix(vec3<f32>(0.20, 0.28, 0.36), vec3<f32>(0.001), night));
    let cover = saturate1(light.weather_clip_summaries[0].y);
    let storm = saturate1(light.weather_clip_summaries[0].z);
    let open_sky = saturate1(1.0 - cover * 0.70 - storm * 0.40);

    let horizon_w = exp(-above * 6.5);
    let chroma_band = smoothstep(0.0, 0.14, above) * (1.0 - smoothstep(0.20, 0.58, above));
    let zenith_w = smoothstep(0.16, 0.82, above);
    let chroma = sky_chroma(mix(horizon_col, zenith, 0.58), 1.28);
    let ozone = sky_chroma(zenith * vec3<f32>(0.70, 0.76, 1.16), 1.12);

    var grade = mix(horizon_col, chroma, saturate1(1.0 - horizon_w));
    grade = mix(grade, zenith, zenith_w * 0.72);
    grade = mix(grade, ozone, zenith_w * zenith_w * 0.38 * open_sky);
    grade = mix(grade, chroma, chroma_band * 0.62 * open_sky);

    // No painted aureole or golden field: the LUTs' aerosol haze scatters
    // with a Mie phase, so the bright warm region around the sun is already in
    // `physical`, sized by SkyArt.haze and dimmed by the same transmittance
    // as the disc. The grade below keeps that chroma on the solar side.
    let sun_side = pow(toward, 1.5) * twilight * open_sky;
    grade = mix(grade, radiance_chroma(max(physical, vec3<f32>(1e-5))) * sky_luma(grade), sun_side * 0.85);

    // Belt of Venus sits a few degrees up, opposite the sun. Dusty air shifts
    // it from rose toward copper. Below it, the earth shadow cools back down.
    let dust = saturate1((horizon_col.r - horizon_col.b) * 1.8);
    let belt = exp(-pow((elev - 0.09) / 0.065, 2.0)) * (1.0 - toward) * twilight * open_sky;
    let belt_hue = mix(vec3<f32>(0.76, 0.34, 0.48), vec3<f32>(0.92, 0.46, 0.26), dust);
    grade = mix(grade, belt_hue, belt * 0.62);
    let earth_shadow = (1.0 - smoothstep(-0.01, 0.10, elev)) * (1.0 - toward) * twilight * open_sky;
    grade = mix(grade, mix(zenith, vec3<f32>(0.22, 0.26, 0.36), 0.55), earth_shadow * 0.40);

    // Cloud cover lifts a pale veil off the horizon. A storm darkens overhead
    // and leaves a slightly lighter, greener horizon.
    let veil = sky_chroma(horizon_col, 0.35);
    let veil_rise = exp(-above * mix(2.4, 0.55, cover));
    grade = mix(grade, veil, veil_rise * cover * 0.72);
    grade = mix(grade, vec3<f32>(0.15, 0.19, 0.20), storm * (0.28 + zenith_w * 0.45));

    // Night keeps a deep zenith and a faint horizon airglow, so it does not
    // collapse to a flat navy disc.
    let airglow = mix(vec3<f32>(0.028, 0.040, 0.085), horizon_col, 0.22);
    // Overcast dims night; it must not preserve the daylight weather grade.
    grade = mix(grade, mix(airglow, zenith, zenith_w), night);

    let luminance = max(sky_luma(physical), 0.0);
    // Twilight leans on the physical sky-view chroma (warm toward the sun,
    // cool and rose away from it); SkyArt.sky_grade caps the authored palette.
    // The old 0.74 replaced most of that directional colour with one mauve.
    // One switch for every time of day: sky_grade 0 returns the transport
    // result. 0.18 reproduces the old 0.50 day / 0.58 night strengths.
    let grade_amount = saturate1(light.sky_art[0].z * (day * 2.78 + twilight + night * 3.22));
    var result = mix(physical, radiance_chroma(grade) * luminance, grade_amount);
    // Sunset saturation: chroma gain on the sun side of a twilight sky only.
    let sat_gain = mix(1.0, light.sky_art[0].w, twilight * open_sky * (0.35 + 0.65 * toward));
    result = max(mix(vec3<f32>(sky_luma(result)), result, sat_gain), vec3<f32>(0.0));
    // The last degree of sky is the fog colour, so terrain haze and the dome meet.
    // Near surfaces pass haze ~ 0 and the mix weight is zero: skip the fog
    // colour fetch and mix entirely. Exact up to the 1e-4 threshold.
    let seam = exp(-abs(elev) * 18.0) * haze * light.sky_art[1].z;
    if seam > 1e-4 {
        let fog = max(light.fog_color_density.rgb, vec3<f32>(0.02));
        result = mix(result, radiance_chroma(fog) * max(luminance, sky_luma(fog) * 0.20 * haze), seam * 0.55);
    }
    return max(result, vec3<f32>(0.0));
}

fn photographic_cloud_sun(sun_height: f32, altitude_m: f32) -> vec3<f32> {
    let physical = sky_transmittance_to_sun_at_altitude(sun_height, altitude_m);
    let twilight = photographic_twilight(sun_height);
    // Keep a white core. Amber reaches the lit rim; deep rose does not repaint
    // the cloud body. Storm light is cooler and dimmer than fair-weather sun.
    let local_sun = sun_height + atmosphere_horizon_dip(altitude_m);
    let amber = 1.0 - smoothstep(0.05, 0.30, local_sun);
    let low = 1.0 - smoothstep(-0.02, 0.06, local_sun);
    let storm = saturate1(light.weather_clip_summaries[0].z);
    let cover = saturate1(light.weather_clip_summaries[0].y);
    var hue = mix(vec3<f32>(1.0, 0.97, 0.92), vec3<f32>(1.0, 0.62, 0.28), amber * 0.80);
    hue = mix(hue, vec3<f32>(1.0, 0.40, 0.18), low * 0.45 * (1.0 - storm));
    hue = mix(hue, vec3<f32>(0.78, 0.84, 0.92), cover * 0.28 + storm * 0.55);
    let luminance = dot(physical, vec3<f32>(0.2126, 0.7152, 0.0722));
    return mix(physical, radiance_chroma(hue) * luminance, twilight * (0.40 - storm * 0.18))
        * (1.0 + twilight * 0.10)
        * (1.0 - storm * 0.22);
}

fn cloud_shadow_chroma(sun_height: f32, height_fraction: f32) -> vec3<f32> {
    let sky = max(light.sky_top_saturation.rgb, vec3<f32>(0.08, 0.14, 0.28));
    let evening = 1.0 - smoothstep(0.0, 0.20, sun_height);
    let storm = saturate1(light.weather_clip_summaries[0].z);
    let cover = saturate1(light.weather_clip_summaries[0].y);
    var hue = mix(sky, vec3<f32>(0.55, 0.64, 0.78), 0.28);
    // Evening shade leans cool lilac, opposite the warm lit crowns; the
    // former brown-mauve made backlit low cloud read as stone.
    hue = mix(hue, vec3<f32>(0.44, 0.44, 0.62), evening * 0.32);
    hue = mix(hue, vec3<f32>(0.40, 0.46, 0.52), cover * 0.45);
    hue = mix(hue, vec3<f32>(0.22, 0.26, 0.32), storm * 0.70);
    return radiance_chroma(mix(hue, sky, height_fraction * 0.30));
}
// Atmospheric density factor at camera altitude.
// Models exponential atmosphere falloff: less air above = darker, more saturated sky.
// Scale height ~3000m (compressed from real 8500m for more visible effect in-game).
fn altitude_atmosphere_factor() -> f32 {
    let scale = max(cam.world_params.x, 1e-5);
    let cam_h = max(cam.camera_pos.y, 0.0);
    return exp(-cam_h / (3000.0 * scale));
}
// ============================================================
// Aerial perspective: in-scattered radiance along a view ray segment.
// Used by cloud_shader to add atmospheric haze between camera and cloud layer.
// This is the key Hillaire technique that makes distant clouds look natural.
//
// Returns (in_scatter, transmittance) where in_scatter is the light added
// by the atmosphere segment and transmittance is what fraction of the cloud
// radiance survives to the camera.
// ============================================================
fn aerial_perspective(
    view_dir: vec3<f32>,
    dist: f32,
    scale: f32,
    sky_col: vec3<f32>,
) -> vec4<f32> {
    if atmosphere_mode() == ATMOSPHERE_MODE_ANALYTIC_FALLBACK {
        let visible_world = max(cam.world_params.w, 1.0);
        let fog_end       = max(light.fog_params.y, visible_world * 0.82);

        let horizon = saturate1(1.0 - abs(view_dir.y));

        let beta_r = vec3<f32>(0.00529, 0.01235, 0.03022);
        let beta_m = 0.00100;
        let beta_total = beta_r + vec3<f32>(beta_m);

        let norm_dist = clamp(dist / max(fog_end * 1.35, 1.0), 0.0, 3.0);
        let optical_depth = beta_total * norm_dist * mix(5.0, 12.0, horizon * horizon);
        let view_trans = exp(-optical_depth);
        let avg_trans = clamp(dot(view_trans, vec3<f32>(0.3333333)), 0.0, 1.0);

        let fog_col = mix(light.fog_color_density.rgb, sky_col, 0.86);

        let in_scatter =
            fog_col * (vec3<f32>(1.0) - view_trans) * mix(0.55, 1.0, horizon);

        return vec4<f32>(max(in_scatter, vec3<f32>(0.0)), avg_trans);
    }

    let physical = sample_atmosphere_aerial_perspective(view_dir, dist, cam.world_params.w * 0.82);
    let path_opacity = smoothstep(0.0, 0.05, 1.0 - physical.a);
    return vec4<f32>(martin_vault(photographic_sky_radiance(physical.rgb, view_dir, path_opacity), view_dir, 0.0), physical.a);
}

// Runtime sky-view mode. Sky-view and multiscatter now come from explicit
// runtime-generated LUT passes, but the current solve is still approximate.
fn runtime_sky_view_atmosphere_color(
    dir: vec3<f32>,
    sun_dir: vec3<f32>,
    daylight: f32,
) -> vec3<f32> {
    let altitude_m = max(cam.camera_pos.y, 0.0);
    let up = saturate1(dir.y * 0.5 + 0.5);
    let down = saturate1(-dir.y);
    let horizon_w = exp(-abs(dir.y) * 8.5);
    let alt_factor = altitude_atmosphere_factor();
    let cos_theta = dot(dir, sun_dir);

    var base_sky = sample_atmosphere_sky_view_lut(dir, sun_dir);
    // The planet-ground branch of the LUT is not the game's local terrain.
    // Continue tangent atmospheric radiance beneath the visible horizon, then
    // blend into the lower hemisphere gradually. Sky and terrain fog use this
    // same function, so their shared endpoint cannot form a dark horizontal rim.
    if dir.y < 0.04 {
        let safe_y = max(dir.y, 0.015);
        let tangent = normalize(vec3<f32>(dir.x, safe_y, dir.z));
        let horizon_sky = sample_atmosphere_sky_view_lut(tangent, sun_dir);
        let ground_darken = mix(0.68, 1.0, smoothstep(-0.35, -0.01, dir.y));
        let replace_t = 1.0 - smoothstep(-0.005, 0.035, dir.y);
        base_sky = mix(base_sky, horizon_sky * ground_darken, replace_t);
    }
    let sun_trans = sky_transmittance_to_sun_at_altitude(sun_dir.y, altitude_m);

    var sky = base_sky;
    // Multiple scattering is integrated along the sky ray, not pasted onto
    // the final color using the camera/sun angle as a solar elevation.
    // No palette colour is added here and no altitude gain: the table is
    // solved at the camera's altitude, so ground, 1 km and orbit agree.
    // The solar aureole is the sky-view LUT's own aerosol Mie scattering. A
    // second analytic Mie lobe here stacked a pale halo over it.

    return martin_vault(photographic_sky_radiance(max(sky, vec3<f32>(0.0)), dir, 1.0), dir, 1.0);
}
// ============================================================
// atmosphere_color(dir) — full sky radiance for view direction `dir`.
//
// Called from:
//   • sky_shader.wgsl  — sky background colour
//   • world_shader.wgsl — fog / aerial perspective colour
//
// Signature is UNCHANGED from previous version so no call-site edits needed.
// ============================================================
fn atmosphere_color(dir: vec3<f32>) -> vec3<f32> {
    let sun_dir    = normalize(light.sun_dir_intensity.xyz);
    let moon_dir   = normalize(light.moon_dir_intensity.xyz);
    let daylight   = saturate1(light.sun_color_daylight.w);
    let twilight   = saturate1(light.moon_color_twilight.w);
    let night      = 1.0 - daylight;
    let sun_height = sun_dir.y;

    if light.realm[11].w > 0.0 {
        let horizon = light.sky_horizon_reserved.rgb;
        let zenith = light.sky_top_saturation.rgb;
        let dome = mix(horizon, zenith, smoothstep(-0.02, 0.69, dir.y));
        let lower = mix(dome, light.fog_color_density.rgb, smoothstep(0.02, 0.5, -dir.y));
        let solar = max(dot(dir, sun_dir), 0.0);
        if light.realm[11].y < 0.5 {
            let horizon_band = exp(-abs(dir.y - sun_height) * 6.0);
            let sunset = pow(solar, 5.0) * 0.12 + pow(solar, 30.0) * 0.21;
            return lower + light.sun_color_daylight.rgb * sunset * horizon_band;
        }
        return lower + light.sun_color_daylight.rgb * pow(solar, 10.0) * 0.11;
    }

    if atmosphere_mode() == ATMOSPHERE_MODE_SKY_VIEW_LUT {
        return runtime_sky_view_atmosphere_color(dir, sun_dir, daylight);
    }

    let alt_factor   = altitude_atmosphere_factor();
    let haze_atten   = mix(0.15, 1.0, alt_factor);

    let cos_theta   = dot(dir, sun_dir);
    let cos_theta_m = dot(dir, moon_dir);

    // Use the true view direction elevation — no artificial horizon_drop offset.
    // The old horizon_drop_from_eye_height() shift was meant to hide the chunk
    // loading edge at altitude but caused a visible dark horizontal band in the
    // sky as the player flew upward.  Fog in world_shader handles the terrain
    // edge fade; the sky itself should be geometrically correct.
    let elev      = dir.y;
    let up        = saturate1(elev * 0.5 + 0.5);
    let down      = saturate1(-elev);
    let horizon_w = exp(-abs(elev) * 8.5);

    let top     = light.sky_top_saturation.rgb;
    let horizon = light.sky_horizon_reserved.rgb;
    let fog_col = light.fog_color_density.rgb;

    let alt_top = mix(top, top * 0.72, 1.0 - alt_factor);

    // Upper hemisphere: same atmosphere family as before.
    var upper_sky = mix(
        horizon * haze_atten + alt_top * (1.0 - haze_atten),
        alt_top,
        pow(up, 0.42),
    );
    // Same structure as the graded path: the saturated blue sits above the
    // horizon, and the zenith is a deeper ozone-shifted colour.
    let sky_band = smoothstep(0.03, 0.18, elev) * (1.0 - smoothstep(0.28, 0.68, elev));
    let zenith_shift = smoothstep(0.35, 0.90, elev);
    upper_sky = mix(upper_sky, mix(horizon, top, 0.50), sky_band * 0.48 * daylight);
    upper_sky = mix(upper_sky, top * vec3<f32>(0.82, 0.88, 1.12), zenith_shift * 0.22 * daylight);

    // Lower hemisphere: continuous atmospheric continuation, not a separate blank skybox.
    let lower_horizon = mix(
        horizon * 0.58 + fog_col * 0.42,
        horizon * 0.36 + fog_col * 0.64,
        down,
    );
    let lower_nadir = fog_col * 0.76 + horizon * 0.18 + alt_top * 0.06;
    let lower_sky = mix(lower_horizon, lower_nadir, smoothstep(0.0, 1.0, down));

    // Continuous full-sphere blend through the horizon. No seam weld.
    let hemisphere_mix = smoothstep(-0.30, 0.16, elev);
    var sky = mix(lower_sky, upper_sky, hemisphere_mix);

    // Directional Rayleigh modulation.
    let r_phase      = rayleigh_phase(cos_theta);
    let r_phase_perp = 0.11937;
    let phase_mod    = r_phase / r_phase_perp;
    sky *= mix(1.0, phase_mod, 0.22 * daylight);

    // Mie forward scatter from sun and moon.
    let mie_g_atmo  = 0.76;
    let m_phase_sun = mie_phase_atmo(cos_theta, mie_g_atmo);
    let sun_trans   = sky_transmittance_to_sun_at_altitude(sun_height, cam.camera_pos.y);
    let sun_irr     = light.sun_color_daylight.rgb * light.sun_dir_intensity.w;

    sky += sun_irr * sun_trans * vec3<f32>(m_phase_sun * 0.012)
        * daylight
        * (0.24 + 0.76 * (1.0 - up))
        * mix(haze_atten, 1.0, horizon_w);

    let m_phase_moon = mie_phase_atmo(cos_theta_m, 0.60);
    let moon_irr     = light.moon_color_twilight.rgb * light.moon_dir_intensity.w;
    sky += moon_irr * vec3<f32>(m_phase_moon * 0.007) * night * (0.55 + 0.45 * horizon_w);

    let sun_az_raw = vec2<f32>(sun_dir.x, sun_dir.z);
    let sun_az_len = length(sun_az_raw);
    let sun_az     = select(
        vec2<f32>(1.0, 0.0),
        sun_az_raw / max(sun_az_len, 1e-5),
        sun_az_len > 1e-4,
    );

    let view_az_raw = vec2<f32>(dir.x, dir.z);
    let view_az_len = length(view_az_raw);
    let view_az     = select(
        sun_az,
        view_az_raw / max(view_az_len, 1e-5),
        view_az_len > 1e-4,
    );

    let az_align = dot(sun_az, view_az);

    let tw_vert  = exp(-abs(elev) * 5.0);
    let tw_solar = saturate1(az_align * 0.5 + 0.5);
    let tw_angle = tw_solar * tw_solar;
    // The horizon color is already the day's sunset. This is only a localized
    // solar glow, and closed weather does not get a second orange wash.
    let sky_open = saturate1(1.0 - light.weather_clip_summaries[0].y * 0.75
        - light.weather_clip_summaries[0].z * 0.50);

    sky += vec3<f32>(1.00, 0.46, 0.14)
        * twilight
        * tw_vert
        * tw_angle
        * 0.26
        * sky_open
        * (1.0 - daylight * 0.60)
        * mix(haze_atten, 1.0, horizon_w);

    let bov_vert = exp(-abs(elev) * 6.0) * saturate1(0.65 + elev * 7.5);
    let bov_az   = saturate1(-az_align * 0.5 + 0.5) * (1.0 - saturate1(az_align));
    sky += vec3<f32>(0.55, 0.32, 0.46) * twilight * bov_vert * bov_az * 0.10 * haze_atten * sky_open;

    let lower_warm = horizon * twilight * tw_angle * exp(-down * 4.2) * 0.08 * sky_open;
    sky += lower_warm;

    let horizon_boost = daylight * 0.08 * horizon_w * haze_atten;
    sky += horizon * horizon_boost;

    let night_zenith  = top * up * 0.08;
    let night_horizon = horizon * horizon_w * 0.05;
    let night_lower   = mix(horizon, fog_col, 0.55) * down * 0.08;
    sky += (night_zenith + night_horizon + night_lower) * night;

    return max(sky, vec3<f32>(0.0));
}
