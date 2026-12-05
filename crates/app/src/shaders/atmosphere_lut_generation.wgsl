struct AtmosphereLutUniform {
    sun_dir_daylight: vec4<f32>,
    moon_dir_twilight: vec4<f32>,
    sun_color_cloud_cover: vec4<f32>,
    moon_color_reserved: vec4<f32>,
    sky_top_reserved: vec4<f32>,
    sky_horizon_reserved: vec4<f32>,
    fog_color_max_altitude: vec4<f32>,
    // SkyArt haze: x extinction at sea level (1/m), y scale height (m), z fog seam weight,
    // w twilight adaptation (0 = none, 1 = the sky keeps its daytime brightness).
    art: vec4<f32>,
    // AtmosphereConfig (assets/atmosphere.ron), all SI units.
    // x planet radius, y atmosphere height, z Rayleigh scale height, w Mie scale height.
    planet: vec4<f32>,
    // rgb Rayleigh scattering, w Mie phase anisotropy g.
    beta_r_g: vec4<f32>,
    // rgb Mie scattering, w ozone layer width.
    beta_m_width: vec4<f32>,
    // rgb ozone absorption, w ozone layer centre altitude.
    beta_o_center: vec4<f32>,
    // rgb Mie absorption.
    beta_ma: vec4<f32>,
}

@group(0) @binding(0) var<uniform> params: AtmosphereLutUniform;
@group(0) @binding(1) var transmittance_lut: texture_2d<f32>;
@group(0) @binding(2) var out_tex: texture_storage_2d<rgba32float, write>;
@group(0) @binding(3) var multiscatter_lut: texture_2d<f32>;

struct CameraUniform {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    inv_view_proj: mat4x4<f32>,
    world_params: vec4<f32>,
    prev_view_proj: mat4x4<f32>,
    camera_forward: vec4<f32>,
}
@group(1) @binding(0) var<uniform> camera: CameraUniform;

@group(2) @binding(0) var ap_out_tex: texture_storage_3d<rgba16float, write>;
// Physical coefficients come from `params` (AtmosphereConfig), not constants.
// Extinction per METER; path integration is in meters as well.
fn ozone_density(altitude_m: f32) -> f32 {
    return max(1.0 - abs(altitude_m - params.beta_o_center.w) / params.beta_m_width.w, 0.0);
}

// Low aerosol haze (SkyArt). It scatters with the Mie phase, so the same air
// that layers distant ridges also brightens the sky toward the sun, and it
// extinguishes the low sun in the transmittance table. Every LUT includes it:
// terrain aerial perspective and the horizon sky behind that terrain agree.
// Solar irradiance at the top of the atmosphere in scene radiance units, for
// a white sun. The one place sky brightness is set; no colour rides on it.
const SKY_SUN_IRRADIANCE: f32 = 8.0;
const HAZE_ALBEDO: f32 = 0.92;
// Haze forward lobe. Narrower than the background Mie (0.76) so the brightest
// sky concentrates around the disc instead of saturating a wide sector.
const HAZE_G: f32 = 0.80;
// Elevated haze layer, in haze scale heights (centre, Gaussian width) and
// peak relative to the sea-level haze. See haze_extinction.
const HAZE_LAYER_CENTRE: f32 = 1.3;
const HAZE_LAYER_WIDTH: f32 = 0.65;
const HAZE_LAYER_PEAK: f32 = 1.6;

fn haze_extinction(altitude_m: f32) -> f32 {
    let h = max(altitude_m, 0.0);
    let scale = max(params.art.y, 1.0);
    // Plus an elevated layer at the top of the boundary layer (~1.8 km at the
    // shipped 1.4 km scale height). Slant sky paths cross all of it, so the
    // sunward sky glows and the anti-sun sky stays dark at sunrise and sunset;
    // ground-level views of terrain barely enter it (2% at sea level), so
    // distant ranges do not grey out. Same-pose A/B 2026-11-30, sun 2 degrees
    // up: sunward / anti-sun sky 3.6x -> 5.5x near the horizon, 1.6x -> 2.1x
    // mid-sky (CIE clear sky ~4-5x and ~3x). 3.0 milked the sunward foreground.
    let lifted = (h - HAZE_LAYER_CENTRE * scale) / (HAZE_LAYER_WIDTH * scale);
    return params.art.x * (exp(-h / scale) + HAZE_LAYER_PEAK * exp(-lifted * lifted));
}

// Humid, cloudier air is hazier along the view. Applied identically to the
// sky-view and aerial-perspective tables (rebuilt when cover changes); the
// startup transmittance table keeps the clear-air haze.
fn view_haze_gain() -> f32 {
    // Overcast thickens the haze, but 1.8x at full cover greyed out land a
    // few hundred metres away; valleys under cloud should keep their colour.
    return 1.0 + params.sun_color_cloud_cover.w * 0.35;
}

// Keep altitude separate from the planetary radius: adding it first rounds
// camera motion to half-metre steps before the horizon intersection is solved.
fn ray_intersect_sphere(altitude: f32, rd: vec3<f32>, shell_height: f32) -> vec2<f32> {
    let b = (params.planet.x + altitude) * rd.y;
    let c = (altitude - shell_height) * (2.0 * params.planet.x + altitude + shell_height);
    let d = b * b - c;
    if (d < 0.0) { return vec2<f32>(-1.0, -1.0); }
    let sq = sqrt(d);
    // Compute the large root directly and the small one via their product.
    // -b +/- sqrt(d) cancels for nearby ground and steep sky rays.
    let q = -b - select(-sq, sq, b >= 0.0);
    if abs(q) < 1e-6 { return vec2<f32>(-b); }
    let other = c / q;
    return vec2<f32>(min(q, other), max(q, other));
}

fn ray_altitude(altitude: f32, rd: vec3<f32>, t: f32) -> f32 {
    let radius = params.planet.x;
    let delta = altitude * (2.0 * radius + altitude)
        + t * (2.0 * (radius + altitude) * rd.y + t);
    // Rationalized length(p) - radius, without subtracting two 6,360 km values.
    return max(delta / (sqrt(max(radius * radius + delta, 0.0)) + radius), 0.0);
}

fn integrate_sun_transmittance(altitude_m: f32, sun_dir_y: f32) -> vec3<f32> {
    let h = max(altitude_m, 1.0);
    let radius = params.planet.x + h;
    let horizon = -sqrt(h * (2.0 * params.planet.x + h)) / radius;
    // Finite solar disk softens the terminator; high clouds remain sunlit longer.
    let visibility = smoothstep(horizon - 0.00465, horizon + 0.00465, sun_dir_y);
    if visibility <= 0.0 { return vec3<f32>(0.0); }
    let mu = clamp(max(sun_dir_y, horizon + 0.00001), -1.0, 1.0);
    let ro = vec3<f32>(0.0, radius, 0.0);
    let rd = vec3<f32>(sqrt(max(1.0 - mu * mu, 0.0)), mu, 0.0);
    let distance = max(ray_intersect_sphere(h, rd, params.planet.y).y, 0.0);
    var tau = vec3<f32>(0.0);
    // Quadratic quadrature concentrates samples in the dense lower atmosphere.
    for (var i = 0u; i < 32u; i += 1u) {
        let u0 = f32(i) / 32.0;
        let u1 = f32(i + 1u) / 32.0;
        let dt = (u1 * u1 - u0 * u0) * distance;
        let sample_h = ray_altitude(h, rd, (u1 * u1 + u0 * u0) * 0.5 * distance);
        tau += (params.beta_r_g.xyz * exp(-sample_h / params.planet.z)
            + params.beta_m_width.xyz * exp(-sample_h / params.planet.w)
            + params.beta_o_center.xyz * ozone_density(sample_h) + vec3<f32>(haze_extinction(sample_h))
            + params.beta_ma.xyz * exp(-sample_h / params.planet.w)) * dt;
    }
    return exp(-tau) * visibility;
}

// Zenith brightness of the single-scattered sky for a sun at `sun_dir_y`,
// from the camera's altitude: Rayleigh air times the sunlight that reaches
// it, summed up the column. A proxy for how bright the dome is overall.
fn zenith_sky_key(sun_dir_y: f32) -> f32 {
    let base = max(camera.camera_pos.y, 1.0);
    let top = max(params.planet.y, base + 1.0);
    var sum = 0.0;
    for (var i = 0u; i < 12u; i += 1u) {
        let u0 = f32(i) / 12.0;
        let u1 = f32(i + 1u) / 12.0;
        let h = base + (top - base) * (u0 * u0 + u1 * u1) * 0.5;
        let dh = (top - base) * (u1 * u1 - u0 * u0);
        let lit = get_sun_transmittance(h, sun_dir_y);
        sum += dot(params.beta_r_g.xyz * lit, vec3<f32>(0.2126, 0.7152, 0.0722)) * exp(-h / params.planet.z) * dh;
    }
    return sum;
}

// Camera adaptation through twilight. Sky radiance is solved in one fixed
// unit, and the real sky loses several orders of magnitude between a 15
// degree sun and nautical twilight; an eye or a camera opens up to follow
// it. The gain is how much brighter the dome is drawn than the solve says:
// (key with the sun at 15 degrees / key now) ^ adaptation. It is one scalar
// for the whole table, so it changes brightness and never hue. Sky view,
// aerial perspective and (through the table's alpha) clouds share it.
const ADAPT_REFERENCE_SUN_Y: f32 = 0.26;
const ADAPT_MAX_GAIN: f32 = 4000.0;
fn sky_adaptation_gain() -> f32 {
    let sun_y = normalize(params.sun_dir_daylight.xyz).y;
    if sun_y >= ADAPT_REFERENCE_SUN_Y || params.art.w <= 0.0 { return 1.0; }
    let reference = zenith_sky_key(ADAPT_REFERENCE_SUN_Y);
    let now = max(zenith_sky_key(sun_y), reference / (ADAPT_MAX_GAIN * ADAPT_MAX_GAIN));
    return clamp(pow(reference / now, clamp(params.art.w, 0.0, 1.0)), 1.0, ADAPT_MAX_GAIN);
}

fn get_sun_transmittance(altitude_m: f32, sun_dir_y: f32) -> vec3<f32> {
    // Same nonlinear coordinates as the runtime lookup. Interpolate the
    // preintegrated table instead of nesting a sun march in each view sample.
    let mu = clamp(sun_dir_y, -1.0, 1.0);
    let uv = vec2<f32>(0.5 + 0.5 * sign(mu) * sqrt(abs(mu)),
        sqrt(clamp(altitude_m / params.fog_color_max_altitude.w, 0.0, 1.0)));
    let dims = vec2<i32>(textureDimensions(transmittance_lut));
    let p = uv * vec2<f32>(dims - vec2<i32>(1));
    let lo = vec2<i32>(floor(p));
    let hi = min(lo + vec2<i32>(1), dims - vec2<i32>(1));
    let f = fract(p);
    return mix(mix(textureLoad(transmittance_lut, lo, 0).rgb,
                    textureLoad(transmittance_lut, vec2<i32>(hi.x, lo.y), 0).rgb, f.x),
               mix(textureLoad(transmittance_lut, vec2<i32>(lo.x, hi.y), 0).rgb,
                    textureLoad(transmittance_lut, hi, 0).rgb, f.x), f.y);
}

fn rayleigh_phase(cos_theta: f32) -> f32 {
    return 0.059683 * (1.0 + cos_theta * cos_theta);
}

fn mie_phase(cos_theta: f32, g: f32) -> f32 {
    let g2 = g * g;
    let d = max(1.0 + g2 - 2.0 * g * cos_theta, 1e-4);
    return (1.0 - g2) / (12.56637 * pow(d, 1.5));
}

fn get_multiple_scattering(h: f32, sun_mu: f32) -> vec3<f32> {
    let uv = vec2<f32>(0.5 + 0.5 * sign(sun_mu) * sqrt(abs(sun_mu)),
        sqrt(clamp(h / params.fog_color_max_altitude.w, 0.0, 1.0)));
    let dims = vec2<i32>(textureDimensions(multiscatter_lut));
    let p = clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)) * vec2<f32>(dims - vec2<i32>(1));
    let lo = vec2<i32>(floor(p));
    let hi = min(lo + vec2<i32>(1), dims - vec2<i32>(1));
    let f = fract(p);
    return mix(mix(textureLoad(multiscatter_lut, lo, 0).rgb,
                   textureLoad(multiscatter_lut, vec2<i32>(hi.x, lo.y), 0).rgb, f.x),
               mix(textureLoad(multiscatter_lut, vec2<i32>(lo.x, hi.y), 0).rgb,
                   textureLoad(multiscatter_lut, hi, 0).rgb, f.x), f.y);
}

@compute @workgroup_size(8, 8, 1)
fn generate_transmittance_lut(@builtin(global_invocation_id) id: vec3<u32>) {
    let dims = vec2<f32>(textureDimensions(out_tex));
    if (f32(id.x) >= dims.x || f32(id.y) >= dims.y) { return; }

    // Calculate altitude_t (normalized altitude from 0 to 1)
    // Equivalent to normalized_coordinate(y, TRANSMITTANCE_LUT_HEIGHT)
    let altitude_t = f32(id.y) / (dims.y - 1.0);
    let altitude_m = altitude_t * altitude_t * params.fog_color_max_altitude.w;

    // Calculate sun_height (normalized sun angle from -1 to 1)
    // Equivalent to normalized_coordinate(x, TRANSMITTANCE_LUT_WIDTH) * 2.0 - 1.0
    let signed_sun = (f32(id.x) / (dims.x - 1.0)) * 2.0 - 1.0;
    let sun_height = signed_sun * abs(signed_sun);

    let transmittance = integrate_sun_transmittance(altitude_m, sun_height);
    textureStore(out_tex, id.xy, vec4<f32>(transmittance, 1.0));
}

@compute @workgroup_size(8, 8, 1)
fn generate_sky_view_lut(@builtin(global_invocation_id) id: vec3<u32>) {
    let dims = vec2<f32>(textureDimensions(out_tex));
    if (f32(id.x) >= dims.x || f32(id.y) >= dims.y) { return; }

    let sun_dir = normalize(params.sun_dir_daylight.xyz);
    let daylight = params.sun_dir_daylight.w;
    let haze_gain = view_haze_gain();

    // Build a sun-relative azimuth frame so the LUT origin aligns with the
    // runtime atmosphere_sky_view_uv() which stores view angle relative to sun.
    // sun_az: normalized sun XZ direction (world-space).
    let sun_az_raw = vec2<f32>(sun_dir.x, sun_dir.z);
    let sun_az_len = length(sun_az_raw);
    let sun_az = select(vec2<f32>(1.0, 0.0), sun_az_raw / max(sun_az_len, 1e-5), sun_az_len > 1e-4);
    let sun_angle = atan2(sun_az.y, sun_az.x);  // world azimuth of the sun

    // UV mapping: u=0.5 => directly toward sun, u=0.0/1.0 => opposite sun.
    // This matches fract(relative_azimuth / TAU + 0.5 + 1.0) in the runtime sampler.
    let uv = (vec2<f32>(id.xy) + 0.5) / dims;
    // relative_azimuth such that fract(relative_azimuth/TAU + 0.5) == uv.x
    let relative_azimuth = (uv.x - 0.5) * 6.2831853;
    let world_azimuth = sun_angle + relative_azimuth;

    // Signed quadratic elevation concentrates samples around the horizon.
    // Rows are pole-inclusive: the first and last rows are the nadir and zenith
    // themselves, so every texel of those rows holds the same direction and the
    // runtime lookup has no azimuth pinwheel at the zenith.
    let elevation_v = f32(id.y) / max(dims.y - 1.0, 1.0);  // 0=down, 0.5=horizon, 1=up
    let signed_elev = elevation_v * 2.0 - 1.0;
    let sin_elev = signed_elev * abs(signed_elev);
    let cos_elev = sqrt(max(1.0 - sin_elev * sin_elev, 0.0));
    let dir = vec3<f32>(cos_elev * cos(world_azimuth), sin_elev, cos_elev * sin(world_azimuth));
    
    let cam_alt = max(camera.camera_pos.y, 1.0);
    let ro = vec3<f32>(0.0, params.planet.x + cam_alt, 0.0);
    
    let hit_ground = ray_intersect_sphere(cam_alt, dir, 0.0);
    let hit_atmos  = ray_intersect_sphere(cam_alt, dir, params.planet.y);
    
    var max_dist = hit_atmos.y;
    if (hit_ground.y > 0.0) {
        max_dist = hit_ground.x;
    }
    max_dist = max(max_dist, 0.0);

    var view_trans = vec3<f32>(1.0);
    var in_scatter = vec3<f32>(0.0);

    let cos_theta = dot(dir, sun_dir);
    let p_r = rayleigh_phase(cos_theta);
    let p_m = mie_phase(cos_theta, params.beta_r_g.w);
    let p_h = mie_phase(cos_theta, HAZE_G);

    for (var i = 0u; i < 32u; i = i + 1u) {
        let u0 = f32(i) / 32.0;
        let u1 = f32(i + 1u) / 32.0;
        let dt = (u1 * u1 - u0 * u0) * max_dist;
        let t = (u1 * u1 + u0 * u0) * 0.5 * max_dist;
        let p = ro + dir * t;
        let h = ray_altitude(cam_alt, dir, t);
        
        let rho_r = exp(-h / params.planet.z);
        let rho_m = exp(-h / params.planet.w);

        let local_up = normalize(p);
        let sun_trans = get_sun_transmittance(h, dot(local_up, sun_dir));
        
        let scatter_r = params.beta_r_g.xyz * rho_r;
        let haze = haze_extinction(h) * haze_gain;
        let scatter_m = params.beta_m_width.xyz * rho_m + vec3<f32>(haze * HAZE_ALBEDO);

        // No CPU daylight factor: sun_trans carries the planet shadow and
        // extinction, so the glow fades physically through the horizon. The
        // old daylight multiply dimmed a still-sunlit sky a second time.
        let s_scatter = (scatter_r * p_r + params.beta_m_width.xyz * rho_m * p_m
            + vec3<f32>(haze * HAZE_ALBEDO * p_h)) * sun_trans;
        let m_scatter = (scatter_r + scatter_m)
            * get_multiple_scattering(h, dot(local_up, sun_dir));

        // The transmittance solve already reddens sunlight. Its incident
        // spectrum must not also carry the CPU's legacy sunset color grade.
        let step_scatter = s_scatter + m_scatter;
        let extinction = scatter_r + params.beta_m_width.xyz * rho_m + vec3<f32>(haze) + params.beta_o_center.xyz * ozone_density(h)
            + params.beta_ma.xyz * rho_m;
        let segment_trans = exp(-extinction * dt);
        in_scatter += view_trans * step_scatter
            * (vec3<f32>(1.0) - segment_trans) / max(extinction, vec3<f32>(1e-9));
        view_trans *= segment_trans;
    }
    
    // The lower hemisphere terminates on the ground. Returning scattering alone
    // made every downward ray nearly black/empty, especially at flight altitude.
    let ground_trans = view_trans;
    var ground = vec3<f32>(0.0);
    if hit_ground.x > 0.0 {
        let up = normalize(ro + dir * max_dist);
        let irradiance = get_sun_transmittance(0.0, dot(up, sun_dir))
            * max(dot(up, sun_dir), 0.0);
        let ambient = params.sky_horizon_reserved.rgb * 0.16 + params.sky_top_reserved.rgb * 0.08;
        ground = vec3<f32>(0.16, 0.19, 0.12) * (irradiance + ambient) * ground_trans;
    }
    // Faint dark-sky floor (airglow, starlight) so night is not black. It
    // takes the day's zenith hue only: the CPU horizon colour carries the
    // sunset palette, and as this floor rises after sunset it dyed the whole
    // blue-hour dome maroon over the physical violet-blue twilight.
    // It enters only below astronomical twilight (sun under -12 degrees). From
    // sunset to there the dome is the transport result alone: this palette
    // colour used to rise from sunset on and turned blue hour mauve. Moonlight
    // scattering is not solved yet, so deep night still needs this stand-in.
    let deep_night = 1.0 - smoothstep(-0.31, -0.21, sun_dir.y);
    let night_sky = params.sky_top_reserved.rgb * mix(1.15, 1.0, max(dir.y, 0.0)) * (1.0 - daylight) * 0.65 * deep_night;
    // Alpha carries the adaptation gain for passes that light things with the
    // sun directly (clouds), so they brighten by the same factor as the dome.
    let adapt = sky_adaptation_gain();
    textureStore(out_tex, id.xy, vec4<f32>((in_scatter * SKY_SUN_IRRADIANCE + ground) * adapt + night_sky, adapt));
}

@compute @workgroup_size(8, 8, 1)
fn generate_multiscatter_lut(@builtin(global_invocation_id) id: vec3<u32>) {
    let dims = vec2<f32>(textureDimensions(out_tex));
    if (f32(id.x) >= dims.x || f32(id.y) >= dims.y) { return; }
    
    let uv = vec2<f32>(id.xy) / (dims - vec2<f32>(1.0));
    let signed_mu = uv.x * 2.0 - 1.0;
    let mu = signed_mu * abs(signed_mu);
    let h = clamp(uv.y * uv.y * params.fog_color_max_altitude.w, 1.0, params.fog_color_max_altitude.w - 1.0);
    let sun_dir = vec3<f32>(sqrt(max(1.0 - mu * mu, 0.0)), mu, 0.0);
    let ro = vec3<f32>(0.0, params.planet.x + h, 0.0);
    var incident = vec3<f32>(0.0);
    var feedback = vec3<f32>(0.0);
    // Equal-solid-angle Fibonacci quadrature. Higher orders approach an
    // isotropic field; accumulate the response to unit isotropic illumination
    // alongside sun scattering, then sum its geometric series L/(1-F).
    // This is a low-order transport approximation, not a full spectral solve.
    for (var ray = 0u; ray < 32u; ray += 1u) {
        let y = 1.0 - 2.0 * (f32(ray) + 0.5) / 32.0;
        let angle = f32(ray) * 2.39996323;
        let r = sqrt(max(1.0 - y * y, 0.0));
        let dir = vec3<f32>(r * cos(angle), y, r * sin(angle));
        let ground_hit = ray_intersect_sphere(h, dir, 0.0);
        var distance = max(ray_intersect_sphere(h, dir, params.planet.y).y, 0.0);
        if ground_hit.x > 0.0 { distance = min(distance, ground_hit.x); }
        var trans = vec3<f32>(1.0);
        for (var step = 0u; step < 20u; step += 1u) {
            let u0 = f32(step) / 20.0;
            let u1 = f32(step + 1u) / 20.0;
            let dt = (u1 * u1 - u0 * u0) * distance;
            let t = (u0 * u0 + u1 * u1) * 0.5 * distance;
            let p = ro + dir * t;
            let altitude = ray_altitude(h, dir, t);
            let haze = haze_extinction(altitude);
            let scattering = params.beta_r_g.xyz * exp(-altitude / params.planet.z)
                + params.beta_m_width.xyz * exp(-altitude / params.planet.w) + vec3<f32>(haze * HAZE_ALBEDO);
            let extinction = scattering + params.beta_o_center.xyz * ozone_density(altitude)
                + vec3<f32>(haze * (1.0 - HAZE_ALBEDO)) + params.beta_ma.xyz * exp(-altitude / params.planet.w);
            let segment_trans = exp(-extinction * dt);
            let integral = trans * (vec3<f32>(1.0) - segment_trans)
                / max(extinction, vec3<f32>(1e-9));
            let sun_trans = get_sun_transmittance(altitude, dot(normalize(p), sun_dir));
            incident += integral * scattering * sun_trans * 0.07957747;
            feedback += integral * scattering;
            trans *= segment_trans;
        }
        if ground_hit.x > 0.0 {
            let up = normalize(ro + dir * distance);
            let ground_mu = dot(up, sun_dir);
            let albedo = vec3<f32>(0.16, 0.19, 0.12);
            incident += trans * albedo * get_sun_transmittance(0.0, ground_mu)
                * max(ground_mu, 0.0) / 3.14159265;
            feedback += trans * albedo;
        }
    }
    incident /= 32.0;
    feedback /= 32.0;
    let ms_energy = incident / max(vec3<f32>(1.0) - feedback, vec3<f32>(0.02));
    textureStore(out_tex, id.xy, vec4<f32>(ms_energy, 1.0));
}

@compute @workgroup_size(8, 8, 4)
fn generate_aerial_perspective(@builtin(global_invocation_id) id: vec3<u32>) {
    let dims = vec3<f32>(textureDimensions(ap_out_tex));
    if (f32(id.x) >= dims.x || f32(id.y) >= dims.y || f32(id.z) >= dims.z) { return; }
    
    let uv = (vec2<f32>(id.xy) + 0.5) / dims.xy;
    // u maps azimuth via fract(azimuth/TAU + 0.5 + 1.0) — must match runtime sampler exactly.
    // Reconstruct: azimuth = (uv.x - 0.5) * TAU
    let azimuth = (uv.x - 0.5) * 6.2831853;
    // v maps view_dir.y signed-quadratically: v = 0.5 + 0.5 * sign(y) * sqrt(|y|) — must match runtime sampler exactly.
    // Reconstruct: dir.y = s * |s| with s = 2v - 1
    let sv = clamp(uv.y * 2.0 - 1.0, -1.0, 1.0);
    let dir_y = sv * abs(sv);
    let dir_xz_len = sqrt(max(1.0 - dir_y * dir_y, 0.0));
    let dir = vec3<f32>(dir_xz_len * sin(azimuth), dir_y, dir_xz_len * cos(azimuth));
    
    let z_frac = f32(id.z) / max(dims.z - 1.0, 1.0);
    let max_dist = max(camera.world_params.w * 0.82, 16000.0);
    // Cubic depth mapping: near slices resolve the steep aerial-perspective
    // gradient; runtime sampling uses pow(distance/max_dist, 1/3).
    let target_dist = max_dist * (z_frac * z_frac * z_frac);
    
    let sun_dir = normalize(params.sun_dir_daylight.xyz);
    let daylight = params.sun_dir_daylight.w;
    
    let cam_alt = max(camera.camera_pos.y, 1.0);
    let ro = vec3<f32>(0.0, params.planet.x + cam_alt, 0.0);
    
    let hit_atmos  = ray_intersect_sphere(cam_alt, dir, params.planet.y);
    
    // Do NOT clamp d_max to hit_ground.x (the sea-level planet sphere):
    // mountains and valleys sit above or below dir.y = 0, and truncating the
    // aerial perspective LUT at the smooth sea-level horizon created a sharp
    // horizontal fog discontinuity across distant mountain slopes at dir.y = 0.
    let d_max = max(hit_atmos.y, 0.0);
    let march_dist = min(target_dist, d_max);

    let steps = 16.0;
    let dt = march_dist / steps;
    var t = dt * 0.5;

    var view_trans = vec3<f32>(1.0);
    var in_scatter = vec3<f32>(0.0);

    let cos_theta = dot(dir, sun_dir);
    let p_r = rayleigh_phase(cos_theta);
    let p_m = mie_phase(cos_theta, params.beta_r_g.w);
    let p_h = mie_phase(cos_theta, HAZE_G);

    // Clear and broken skies get their depth from the directional haze shared
    // with the sky-view table. Only heavy cover adds the flat, sky-coloured
    // veil, which stands in for light the clouds scatter down into the haze.
    let fog_density = params.art.z * 0.000085 * smoothstep(0.35, 0.90, params.sun_color_cloud_cover.w);
    let haze_gain = view_haze_gain();
    let adapt = sky_adaptation_gain();

    for (var i = 0u; i < 16u; i = i + 1u) {
        let p = ro + dir * t;
        let h = ray_altitude(cam_alt, dir, t);
        
        let rho_r = exp(-h / params.planet.z);
        let rho_m = exp(-h / params.planet.w);

        let fog_extinction = fog_density * exp(-h / 2000.0);
        let sun_trans = get_sun_transmittance(h, dot(normalize(p), sun_dir));
        
        let scatter_r = params.beta_r_g.xyz * rho_r;
        let haze = haze_extinction(h) * haze_gain;
        let scatter_m = params.beta_m_width.xyz * rho_m + vec3<f32>(haze * HAZE_ALBEDO);
        let scatter_fog = params.fog_color_max_altitude.rgb * fog_extinction;

        // Same transport as generate_sky_view_lut, so a distant ridge fades
        // toward the sky directly behind it. No CPU daylight factor (see there).
        let s_scatter = (scatter_r * p_r + params.beta_m_width.xyz * rho_m * p_m
            + vec3<f32>(haze * HAZE_ALBEDO * p_h)) * sun_trans;

        // Fog already contains the sky's illumination; multiplying it by the
        // warm sun again made cool storm haze uniformly orange at dusk.
        let m_scatter = (scatter_r + scatter_m)
            * get_multiple_scattering(h, dot(normalize(p), sun_dir));
        let step_scatter = (s_scatter + m_scatter) * SKY_SUN_IRRADIANCE * adapt + scatter_fog;
        let extinction = scatter_r + params.beta_m_width.xyz * rho_m + vec3<f32>(haze)
            + params.beta_o_center.xyz * ozone_density(h) + vec3<f32>(fog_extinction)
            + params.beta_ma.xyz * rho_m;
        let segment_trans = exp(-extinction * dt);
        in_scatter += view_trans * step_scatter
            * (vec3<f32>(1.0) - segment_trans) / max(extinction, vec3<f32>(1e-9));
        view_trans *= segment_trans;
        
        t += dt;
    }

    let avg_trans = clamp(dot(view_trans, vec3<f32>(0.3333333)), 0.0, 1.0);

    textureStore(ap_out_tex, id, vec4<f32>(in_scatter, avg_trans));
}
