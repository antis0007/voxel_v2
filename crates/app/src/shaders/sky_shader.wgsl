// ============================================================
// sky_shader.wgsl
//
// Full-screen sky pass.
//
// The sky pass no longer owns cloud composition. It runs after terrain and
// cloud media are available, but it still shades only untouched scene depth.
// Cloud compositing stays in cloud_composite.wgsl.
//
// Improvements over previous version:
//   • Sun disk with limb-darkening (darker at edges, matching real photosphere)
//   • Moon with subtle crescent shading and colour temperature
//   • Star field through octahedral mapping (unchanged logic, better density)
//   • ACES tonemap + saturation grading applied to the final composite
// ============================================================

@group(2) @binding(7) var planet_depth_texture: texture_2d<f32>;

struct VsOut {
    @builtin(position) @invariant pos: vec4<f32>,
    @location(0)       ndc: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VsOut {
    var out: VsOut;
    let pos = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -3.0),
        vec2<f32>(-1.0,  1.0),
        vec2<f32>( 3.0,  1.0),
    );
    let ndc = pos[vertex_index];
    out.pos = vec4<f32>(ndc, 0.0, 1.0); // reverse-Z: far plane is depth 0
    out.ndc = ndc;
    return out;
}

// ---- Tonemapping & grading ----

// ACES filmic tonemapping (Narkowicz approximation).
// Maps HDR linear → display-referred [0,1].
fn aces_tonemap(color: vec3<f32>) -> vec3<f32> {
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return clamp(
        (color * (a * color + vec3<f32>(b))) / (color * (c * color + vec3<f32>(d)) + vec3<f32>(e)),
        vec3<f32>(0.0),
        vec3<f32>(1.0),
    );
}

fn saturate_color(color: vec3<f32>, amount: f32) -> vec3<f32> {
    let luma = dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
    return mix(vec3<f32>(luma), color, amount);
}

// `RenderDebugView::SkyGalaxy` / `SkyStars` in `light.torch_meta.w`.
const SKY_DEBUG_GALAXY: i32 = 34;
const SKY_DEBUG_STARS: i32 = 35;

// ---- Celestial body helpers ----

// Octahedral map: encodes direction → 2-D UV for efficient star lookup.
fn octa_map(v: vec3<f32>) -> vec2<f32> {
    let a   = abs(v);
    let inv = 1.0 / max(a.x + a.y + a.z, 1e-5);
    var p   = v.xz * inv;
    if v.y < 0.0 {
        let old = p;
        p = vec2<f32>(
            (1.0 - abs(old.y)) * select(-1.0, 1.0, old.x >= 0.0),
            (1.0 - abs(old.x)) * select(-1.0, 1.0, old.y >= 0.0),
        );
    }
    return p;
}

// Box-filter a star sprite in grid coordinates, keeping square pixel edges.
fn star_rect_coverage(offset: vec2<f32>, half_size: vec2<f32>, footprint: vec2<f32>) -> f32 {
    let half_pixel = footprint * 0.5;
    let lo = max(offset - half_pixel, -half_size);
    let hi = min(offset + half_pixel, half_size);
    let overlap = max(hi - lo, vec2<f32>(0.0)) / footprint;
    return overlap.x * overlap.y;
}

// Procedural star field with per-star colour temperature and twinkle.
// Modular high-altitude wispy cirrus & nacreous twilight layer (flip to false for bare sky vault).
override USE_HIGH_CIRRUS_LAYER: bool = true;

// `horizon` is 1 where a ground horizon hides the lower sky, 0 in orbit where
// the planet body itself occludes whatever lies below.
fn star_field(view: vec3<f32>, night: f32, cloud_cover: f32, horizon: f32, vacuum: f32) -> vec3<f32> {
    // Stars only visible at night and, near the ground, above the horizon.
    let above = mix(1.0, smoothstep(-0.02, 0.24, view.y), horizon);
    let fade = night * night * above
               * (1.0 - cloud_cover * 0.96);
    if fade <= 1e-4 {
        return vec3<f32>(0.0);
    }

    let dir = sky_fixed(view);
    // Octahedral projection: compress polar distortion for uniform star density.
    let uv   = octa_map(normalize(vec3<f32>(dir.x, dir.y * 1.10, dir.z)));
    let grid = uv * 820.0;  // slightly higher density than before
    let footprint = max(fwidth(grid), vec2<f32>(0.001));
    let cell  = floor(grid);
    let local = fract(grid) - vec2<f32>(0.5);
    // Integer hash: the sin hash forms lines at these cell magnitudes, and the
    // 0.4% presence threshold turns those lines into visible star grids.
    let icell = vec2<i32>(cell);
    let seed  = hash_cell1(icell, 101);

    // Only a small fraction of cells contain a star; more along the galaxy
    // band, and more again above the air.
    let threshold = 0.9972 - 0.0075 * cel_galaxy_band(dir) - 0.0025 * vacuum;
    let present = smoothstep(threshold, 1.0, seed);
    if present <= 0.0 {
        return vec3<f32>(0.0);
    }

    // Sub-cell jitter so stars don't sit on a grid.
    let jitter = hash_cell2(icell, 211) - vec2<f32>(0.5);

    let bright = seed > 0.9985;
    let off = local - jitter * select(0.44, 0.28, bright);
    var shape = star_rect_coverage(off, vec2<f32>(0.28), footprint);
    if bright {
        // Keep the cross inside its cell. Subtract the shared center once.
        shape = star_rect_coverage(off, vec2<f32>(0.34, 0.21), footprint)
            + star_rect_coverage(off, vec2<f32>(0.21, 0.34), footprint)
            - star_rect_coverage(off, vec2<f32>(0.21), footprint);
    }
    if shape <= 0.0 { return vec3<f32>(0.0); }

    // Populations: 60% neutral, 25% blue-white, 12% ivory, 3% orange.
    let hue = hash_cell1(icell, 307);
    var star_color = vec3<f32>(0.92, 0.95, 1.00);
    if hue > 0.97 {
        star_color = vec3<f32>(1.00, 0.68, 0.42);
    } else if hue > 0.85 {
        star_color = vec3<f32>(1.00, 0.91, 0.78);
    } else if hue > 0.60 {
        star_color = vec3<f32>(0.68, 0.79, 1.00);
    }

    // Twinkling: slow atmospheric shimmer.
    var twinkle = 0.92;
    if vacuum < 0.999 {
        let twinkle_phase = hash_cell1(icell, 401) * 6.28318;
        twinkle += 0.08 * (1.0 - vacuum) * sin(light.weather_globals[0].x * 0.7 + twinkle_phase);
    }

    // Long-tailed magnitudes: most stars sit at the edge of visibility, a few
    // hundredths are crisp, and only the crossed ones are bright.
    var magnitude = 0.10 + 1.6 * pow(hash_cell1(icell, 503), 9.0);
    if bright { magnitude = max(magnitude, 1.4); }
    // Dust lanes hide the stars behind them as well as the diffuse band.
    let lat = dot(dir, CEL_GALAXY_POLE);
    var dust = 1.0;
    if abs(lat) < 0.25 { dust = cel_galaxy_dust(dir, lat, cel_galaxy_warp(dir)); }
    return star_color * (present * shape * twinkle * fade * magnitude * dust);
}

// Disc radiance relative to the terrain's direct-sun irradiance scale. The
// disc covers ~1e-4 sr, so it must be far brighter than the sky to read as the
// source; tone mapping then holds a pale-gold core with a coloured limb.
// Atmospheric refraction in arcminutes at apparent elevation `h_deg`.
fn bennett_refraction(h_deg: f32) -> f32 {
    let h = max(h_deg, -1.5);
    return 1.02 / tan(radians(h + 10.3 / (h + 5.11)));
}

// The visible sun: one disc and one tight glare skirt. Its colour and
// brightness are the source times the same transmittance that lights the
// terrain, so disc, ground and clouds agree. The broad aureole is the sky
// LUT's aerosol scattering; clouds occlude this per pixel in the composite,
// so nothing here is dimmed by a global cloud-cover number.
fn sun_disk(dir: vec3<f32>, sun_dir: vec3<f32>,
            sun_color: vec3<f32>, sun_intensity: f32) -> vec3<f32> {
    let cos_angle = clamp(dot(dir, sun_dir), -1.0, 1.0);
    let radius = sqrt(max(2.0 * (1.0 - light.sky_art[0].x), 1e-8));
    // Small-angle separation in radians, split into elevation and azimuth so
    // refraction can squash the disc: the lower limb is lifted more than the
    // upper one near the horizon (Bennett 1982, R in arcminutes).
    let chord = sqrt(max(2.0 * (1.0 - cos_angle), 0.0));
    let d_el = asin(clamp(dir.y, -1.0, 1.0)) - asin(clamp(sun_dir.y, -1.0, 1.0));
    let d_az = sqrt(max(chord * chord - d_el * d_el, 0.0));
    let h_deg = clamp(degrees(asin(clamp(sun_dir.y, -1.0, 1.0))), -1.0, 89.0);
    let r_deg = degrees(radius);
    let flatten = clamp(1.0 - (bennett_refraction(h_deg - r_deg) - bennett_refraction(h_deg + r_deg)) / (120.0 * r_deg), 0.75, 1.0);
    let theta = sqrt(d_az * d_az + (d_el / flatten) * (d_el / flatten));
    // One-pixel antialiased limb at any resolution or field of view.
    let aa = max(fwidth(theta), radius * 0.03);
    let disk = 1.0 - smoothstep(radius - aa, radius + aa, theta);
    let x = saturate1(theta / radius);
    let mu = sqrt(max(1.0 - x * x, 0.0));
    // Limb darkening u ~ 0.6.
    let limb_dark = 1.0 - 0.6 * (1.0 - mu);

    // Colour is the source times the air along this pixel's own ray, so the
    // lower limb is redder than the upper and a ray that meets the planet is
    // dark: a setting sun reddens and is cut by the horizon with no painted hue.
    let trans = sky_transmittance_to_sun_at_altitude(dir.y, max(cam.camera_pos.y, 0.0));
    // Radiance of the disc is the irradiance the sky is solved for, over the
    // disc's solid angle. That keeps the sun brighter than its own glow all the
    // way down: a fixed gain left a horizon sun dimmer than the haze around it.
    let solid_angle = 6.2831853 * max(1.0 - light.sky_art[0].x, 1e-7);
    let lit = select(0.0, 1.0, sun_intensity > 0.0);
    let radiance = max(sun_color, vec3<f32>(0.0)) * trans * (ATMOSPHERE_SUN_IRRADIANCE / solid_angle) * lit;
    // The glow around the disc is the sky table's aerosol scattering.
    return radiance * limb_dark * disk * atmosphere_adaptation_gain();
}

// Stars appear only where the sky behind them is dark at this exposure, so a
// twilight dome hides them and they come through as blue hour deepens.
fn star_visibility(background: vec3<f32>) -> f32 {
    let exposure = max(light.ambient_exposure.w, 0.01);
    return 1.0 - smoothstep(0.02, 0.07, sky_luma(background) * exposure);
}

// Flat-world moon: sine of a 2.2 degree angular radius.
const MOON_SIN_RADIUS: f32 = 0.038391;
// The disc was only ~3x the twilight sky behind it, so once the air column
// dimmed a rising moon it sank into the horizon glow as brown mud. A real moon
// outshines the sky by orders of magnitude; 2x keeps a high moon unclipped
// (3x clipped its maria) and a low one a readable amber. Halo and ground moonlight
// are unchanged.
const MOON_DISC_GAIN: f32 = 2.0;

// The moon as a lit sphere plus its aerosol halo; a is the sky it hides.
fn moon_disk(dir: vec3<f32>, moon_dir: vec3<f32>, sun_dir: vec3<f32>,
             moon_color: vec3<f32>, moon_intensity: f32,
             cloud_cover: f32, night: f32) -> vec4<f32> {
    let cos_angle = dot(dir, moon_dir);
    // Moon is slightly cooler / bluer than pure white.
    let moon_tint = mix(moon_color, vec3<f32>(0.76, 0.82, 0.98), 0.35);
    let body = cel_moon(dir, moon_dir, MOON_SIN_RADIUS, sun_dir, moon_tint, 0.0);
    // Halo scales with the lit fraction, so a crescent glows less than a full moon.
    let lit_fraction = 0.5 + 0.5 * dot(sun_dir, -moon_dir);
    let halo  = pow(max(cos_angle, 0.0), 280.0) * 0.12 * (1.0 - body.a);
    let corona = pow(max(cos_angle, 0.0), 18.0)  * 0.022 * (1.0 - cloud_cover * 0.55);
    let glow = moon_tint * (halo + corona) * lit_fraction;
    // Same air column as the sun disc and the planet-world moon: a low moon
    // rises dim and amber through the long horizon path, white once high.
    let trans = sky_transmittance_to_sun_at_altitude(dir.y, max(cam.camera_pos.y, 0.0));
    // world.rs fades moon_intensity toward the horizon as a stand-in for the
    // ground's moonlight. The disc takes that dimming from `trans`, so divide the
    // stand-in out here (realm skies set their own constant and keep it).
    let cpu_fade = select(1.0, max(smoothstep(-0.16, 0.26, moon_dir.y), 0.05), light.realm[11].w == 0.0);
    let scale = moon_intensity / cpu_fade * night * (1.0 - cloud_cover * 0.58);
    return vec4<f32>((body.rgb * MOON_DISC_GAIN + glow) * scale * trans, body.a);
}

// ============================================================
// FRAGMENT SHADER
// ============================================================

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let cave = mood_cave_darkness();
    if cave >= 0.999 { return vec4<f32>(0.0, 0.0, 0.0, 1.0); }
    let dir = camera_ray(in.ndc);
    if uw_active() {
        return vec4<f32>(uw_backdrop_pixel(dir, uw_ray_pixel_span(dir), in.pos.xy), 1.0);
    }

    if lava_eye_active() { return vec4<f32>(lava_backdrop(dir), 1.0); }

    if cam.planet[0].w < -0.5 || cam.planet[0].w > 1.5 {
        // The Nether: its own dome, frost-coloured sparks and the living-air motes.
        let t = light.torch_meta.y;
        var realm: vec3<f32>;
        if cam.planet[0].w > 1.5 {
            realm = cel_hell_sky(dir, t, in.pos.xy);
        } else {
            realm = cel_realm_sky(dir, t);
            realm += star_field(dir, 1.0, 0.0, 0.0, 0.0) * vec3<f32>(0.55, 0.85, 1.0) * 0.45;
        }
        realm += mood_ambience(cam.camera_pos.xyz, dir, 30.0, t, light.ambience,
            max(length(dpdx(dir)), length(dpdy(dir))));
        return vec4<f32>(realm * (1.0 - cave), 1.0);
    }
    if cam.planet[0].x > 0.0 {
        let altitude = max(cam.planet[1].w, 0.0);
        let air = exp(-max(altitude - 150.0, 0.0) / 1400.0)
            * (1.0 - smoothstep(CEL_AIR_TOP_M * 0.6, CEL_AIR_TOP_M, altitude));
        // Flat-chart worlds use the globe with the local day/night lighting.
        // Its body frame is valid even while the legacy mesh flag stays zero.
        let mesh_planet = cam.planet[0].w > 0.5;
        let sun = normalize(select(light.sun_dir_intensity.xyz, cam.planet[5].xyz, mesh_planet));
        let moon = normalize(select(light.moon_dir_intensity.xyz, cam.planet[6].xyz, mesh_planet));
        let giant = normalize(cam.planet[7].xyz);
        let day = select(smoothstep(-0.12, 0.15, sun.y),
            saturate1(light.sun_color_daylight.w), mesh_planet);
        let vacuum = 1.0 - air;
        var color = atmosphere_color(dir) * air;
        if mesh_planet && light.sky_art[0].z > 0.0 {
            // Authored (sky grade on only): surface skies use the same cool blue as the distant terrain air.
            // Keep the horizon and the orbital limb on their shared scattering model.
            let clear_air = 1.0 - smoothstep(0.18, 0.72, light.weather_clip_summaries[0].y);
            let ground_view = 1.0 - smoothstep(180.0, 1000.0, altitude);
            let upper_sky = smoothstep(0.015, 0.31, dir.y);
            let daylight_blue = radiance_chroma(vec3<f32>(0.095, 0.31, 0.91)) * sky_luma(color);
            let strength = clear_air * ground_view * upper_sky * smoothstep(0.08, 0.38, sun.y);
            color = mix(color, daylight_blue, strength * 0.84);
        }
        let t = light.torch_meta.y;
        let dark = max(vacuum, 1.0 - day);
        let cosmos_view = i32(light.torch_meta.w);
        var back = vec3<f32>(0.0);
        // Gate daytime mid-altitude stars just like galaxy dust lanes so they stay clean until night or high orbit.
        let star_vis = mix(smoothstep(1800.0, 4600.0, altitude), 1.0, 1.0 - day);
        if cosmos_view != SKY_DEBUG_GALAXY { back = star_field(dir, dark, 0.0, air, vacuum) * (1.0 + vacuum * 0.75) * star_vis; }
        // Keep daytime mid-altitude skies clean; fade galaxy dust lanes in at night or high orbit.
        let galaxy_vis = dark * (1.0 - day * air) * mix(smoothstep(2400.0, 5200.0, altitude), 1.0, 1.0 - day);
        if cosmos_view != SKY_DEBUG_STARS && galaxy_vis > 1e-3 { back += cel_galaxy(sky_fixed(dir)) * galaxy_vis * (1.0 + vacuum * 0.65); }
        back *= 1.0 - day * air;
        // Review views: one cosmos layer alone on black, no air, bodies or clouds.
        if cosmos_view == SKY_DEBUG_GALAXY || cosmos_view == SKY_DEBUG_STARS { return vec4<f32>(back, 1.0); }
        // The giant's spin axis in the eye frame (w of the frame rows, planet.rs).
        let ecliptic = vec3<f32>(cam.planet[2].w, cam.planet[3].w, cam.planet[4].w);
        let pole = select(vec3<f32>(0.0, 1.0, 0.0), normalize(ecliptic), dot(ecliptic, ecliptic) > 0.25);
        // Extinction through the air column: bodies redden and dim toward the horizon.
        let extinction = mix(vec3<f32>(1.0), sky_transmittance_to_sun_at_altitude(dir.y, max(cam.camera_pos.y, 0.0)), air);
        let giant_px = cel_giant(dir, giant, cam.planet[7].w, normalize(cam.planet[5].xyz), pole, t);
        back = back * (1.0 - giant_px.a) + giant_px.rgb * extinction * (1.0 - day * air * 0.8);
        // Earthshine: the planet's lit face, as seen from the moon, fills its night side.
        let earthshine = 0.10 * (0.5 - 0.5 * dot(sun, moon));
        let moon_px = cel_moon(dir, moon, cam.planet[6].w, sun, vec3<f32>(0.42, 0.44, 0.47), earthshine);
        // Aerosol glow around the moon, scaled by its lit fraction; gone above the air.
        let moon_cos = max(dot(dir, moon), 0.0);
        let moon_glow = (pow(moon_cos, 900.0) * 0.05 + pow(moon_cos, 60.0) * 0.012)
            * (0.5 - 0.5 * dot(sun, moon)) * (1.0 - moon_px.a) * air * (1.0 - day);
        color += back * (1.0 - moon_px.a) + (moon_px.rgb + vec3<f32>(0.62, 0.70, 0.86) * moon_glow) * extinction;
        color += cel_sun_vacuum(dir, sun, cam.planet[5].w, vacuum);
        let radius = cam.planet[0].x;
        // Limb shell: height of the ray's closest approach sets the glow, the
        // sun at that point sets day, dusk or night. Rays into the disc are
        // behind the cover mesh, so only h >= 0 matters.
        let dir_b = planet_wx_body(dir);
        let sun_b = planet_wx_body(sun);
        let eye_b = normalize(cam.planet[1].xyz) * (radius + altitude);
        let tca = -dot(eye_b, dir_b);
        // Single-scattered air along the ray: blue limb, red terminator and the
        // night airglow all come out of one integral. Rays deep inside the disc
        // are behind the cover mesh and skip it.
        let closest = eye_b + dir_b * tca;
        let miss2 = dot(closest, closest);
        let top = radius + CEL_AIR_TOP_M;
        let inner = max(radius - 400.0, 0.0);
        let hits_air = altitude < CEL_AIR_TOP_M || (tca > 0.0 && miss2 < top * top);
        if vacuum > 0.01 && hits_air && (tca <= 0.0 || miss2 > inner * inner) {
            let jitter = fract(dot(floor(in.pos.xy), vec2<f32>(0.754877666, 0.569840296)));
            let limb = cel_limb(eye_b, dir_b, sun_b, radius, jitter);
            // Compose L + T * background; adding only L let stars shine
            // through the dense limb. Reuse the march's existing extinction.
            // Gently soften only the brightest orbital limb radiance.
            let peak = max(limb.inscatter.r, max(limb.inscatter.g, limb.inscatter.b));
            let soften = 0.12 * smoothstep(CEL_AIR_TOP_M, 3.0 * CEL_AIR_TOP_M, altitude)
                * smoothstep(0.12, 0.65, peak);
            // Cross-fade forward solar Mie energy between ground LUT and orbital limb
            // in the 150..4500 m band so both Mie lobes never stack into a white-cyan glare blob.
            let sun_fwd = smoothstep(0.35, 0.96, max(dot(dir, sun), 0.0));
            let mie_overlap = air * vacuum * day * sun_fwd;
            let limb_inscatter = limb.inscatter * (1.0 - soften) * (1.0 - 0.68 * mie_overlap);
            color = color * mix(vec3<f32>(1.0), limb.transmittance, vacuum)
                + (limb_inscatter + limb.airglow) * vacuum;
        }
        // The same raised curtains cross the disc and limb, in the same body
        // frame. Clip against the planet when viewing the sky from its surface.
        var aurora_distance = radius * 4.0;
        if tca > 0.0 && miss2 < radius * radius {
            aurora_distance = max(tca - sqrt(max(radius * radius - miss2, 0.0)), 0.0);
        }
        color += planet_aurora_ray(eye_b, dir_b, aurora_distance, sun_b, radius, t % 3600.0);
        return vec4<f32>(max(color,vec3<f32>(0.0)),1.0);
    }
    let daylight   = saturate1(light.sun_color_daylight.w);
    let twilight   = saturate1(light.moon_color_twilight.w);
    let night      = 1.0 - daylight;
    let exposure   = max(light.ambient_exposure.w, 0.01);
    let saturation = clamp(light.sky_top_saturation.w, 0.45, 1.05);
    let sun_dir    = normalize(light.sun_dir_intensity.xyz);
    let moon_dir   = normalize(light.moon_dir_intensity.xyz);

    let weather_cover = saturate1(light.weather_clip_summaries[0].y);
    let cloud_cover = weather_cover;
    let cloud_cover_stars = cloud_cover;

    // --- Base sky from the shared atmosphere path (analytic fallback or runtime LUT mode) ---
    let background = atmosphere_color(dir);
    var sky = background;
    // Keep the low horizon on the shared air palette. Above it, give clear
    // twilight a blue upper sky and leave the sun's warm rim visible.
    // Authored blue upper sky: only with the sky grade switched on.
    if light.realm[11].w == 0.0 && light.sky_art[0].z > 0.0 {
        let open_air = (1.0 - cloud_cover) * (1.0 - smoothstep(400.0, 2400.0, cam.camera_pos.y));
        let twilight_open = photographic_twilight(sun_dir.y);
        let day_open = smoothstep(0.06, 0.36, sun_dir.y);
        let upper_sky = smoothstep(0.025, 0.33, dir.y);
        let sunward = pow(max(dot(dir, sun_dir), 0.0), 4.0);
        let blue = radiance_chroma(mix(vec3<f32>(0.29, 0.42, 0.69), vec3<f32>(0.11, 0.35, 0.92), day_open))
            * sky_luma(background);
        let strength = max(twilight_open * 0.48, day_open * 0.74);
        sky = mix(sky, blue, strength * open_air * upper_sky * (1.0 - sunward));
    }
    if light.realm[11].w > 0.0 && light.realm[11].y < 0.5 {
        // Long, slowly drifting cloud bands catch the last light at the rim.
        let drift = light.torch_meta.y * 0.009;
        let cloud = mood_fbm(dir * vec3<f32>(4.0, 12.0, 4.0) + vec3<f32>(drift, 2.1, -drift));
        let band = smoothstep(0.025, 0.14, dir.y) * (1.0 - smoothstep(0.27, 0.56, dir.y));
        let cover = smoothstep(0.46, 0.66, cloud) * band;
        let sunset = pow(max(dot(dir, sun_dir), 0.0), 5.0);
        let tint = mix(vec3<f32>(0.038, 0.047, 0.075), vec3<f32>(0.42, 0.24, 0.12), sunset);
        sky = mix(sky, tint, cover * 0.75);
    } else if light.realm[11].w > 0.0 {
        // Distant cirrus follows the wind above the islands. Keep the lowest
        // horizon clear so it still meets the fogged terrain and cloud sea.
        let drift = light.torch_meta.y * 0.012;
        let masses = mood_fbm(dir * vec3<f32>(3.0, 7.0, 3.0) + vec3<f32>(drift*0.4, 3.6, -drift * 0.2));
        let streaks = mood_fbm(dir * vec3<f32>(7.0, 25.0, 7.0) + vec3<f32>(drift, 7.5, -drift * 0.6));
        let horizon = smoothstep(-0.085, 0.055, dir.y);
        let veil = (1.0 - smoothstep(0.40, 0.84, dir.y)) * horizon;
        let cover = smoothstep(0.40, 0.65, masses * 0.72 + streaks * 0.28) * veil;
        let sunward = pow(max(dot(dir, sun_dir), 0.0), 5.0);
        let shade = mix(vec3<f32>(0.035, 0.043, 0.071), vec3<f32>(0.30, 0.38, 0.47), daylight);
        let lit = mix(vec3<f32>(0.060, 0.065, 0.095), vec3<f32>(0.91, 0.85, 0.70), daylight);
        let sculpt = smoothstep(0.43, 0.66, streaks + sunward * 0.15);
        sky = mix(sky, mix(shade, lit, sculpt) + sunward * daylight * vec3<f32>(0.16, 0.12, 0.06), cover * 0.78);
    } else if USE_HIGH_CIRRUS_LAYER && dir.y > 0.015 {
        // High-altitude perspective-projected wispy cirrus (inspired by owner reference skies):
        // domain-warped ice-crystal streaks converging naturally toward the horizon, with golden
        // forward-scattering near the sun and subtle nacreous iridescence at twilight.
        let drift = light.torch_meta.y * 0.0045;
        let p_xz = dir.xz / (dir.y + 0.16);
        let warp = mood_fbm(vec3<f32>(p_xz * 0.42 + vec2<f32>(drift, -drift * 0.5), 1.7));
        let filaments = mood_fbm(vec3<f32>(
            p_xz.x * 0.95 + warp * 1.15 + drift * 1.3,
            2.4,
            p_xz.y * 2.35 - warp * 0.65 - drift * 0.7,
        ));
        let fine = mood_fbm(vec3<f32>(p_xz * 2.6 + vec2<f32>(warp * 1.4, -drift), 4.1));
        let horizon_fade = smoothstep(0.015, 0.16, dir.y) * (1.0 - smoothstep(0.82, 0.99, dir.y));
        let wisp = smoothstep(0.47, 0.76, filaments * 0.72 + fine * 0.28) * horizon_fade;
        let sun_dot = max(dot(dir, sun_dir), 0.0);
        let halo = pow(sun_dot, 8.0) * 0.45 + pow(sun_dot, 36.0) * 0.55;
        let base_col = mix(
            vec3<f32>(0.04, 0.055, 0.095),
            mix(vec3<f32>(0.82, 0.88, 0.96), vec3<f32>(1.04, 0.98, 0.90), halo),
            daylight,
        );
        // Subtle mother-of-pearl polar stratospheric iridescence during low-sun twilight.
        let twilight = smoothstep(-0.08, 0.03, sun_dir.y) * (1.0 - smoothstep(0.05, 0.18, sun_dir.y));
        let irid_phase = warp * 7.5 + fine * 4.2 + sun_dot * 5.0;
        let nacre = 0.55 + 0.45 * vec3<f32>(
            sin(irid_phase),
            sin(irid_phase + 2.094),
            sin(irid_phase + 4.188),
        );
        let cirrus_col = mix(base_col, mix(base_col, nacre * 1.15, 0.55), twilight * smoothstep(0.25, 0.85, sun_dot));
        let alpha = wisp * (0.38 + 0.24 * halo) * (1.0 - cloud_cover * 0.45);
        sky = mix(sky, cirrus_col, clamp(alpha, 0.0, 0.68));
    }

    // --- Sun disk (with limb darkening) ---
    sky += sun_disk(dir, sun_dir, light.sun_color_daylight.rgb, light.sun_dir_intensity.w);

    // --- Moon disk, in front of the stars and the galaxy band ---
    let moon = moon_disk(
        dir, moon_dir, sun_dir,
        light.moon_color_twilight.rgb, light.moon_dir_intensity.w,
        cloud_cover, night,
    );

    // --- Star field and galaxy band ---
    let star_fade = night * night * smoothstep(-0.02, 0.24, dir.y) * (1.0 - cloud_cover_stars * 0.96);
    let cosmos_view = i32(light.torch_meta.w);
    var stars = vec3<f32>(0.0);
    if cosmos_view != SKY_DEBUG_GALAXY { stars = star_field(dir, night, cloud_cover_stars, 1.0, 0.0); }
    if cosmos_view != SKY_DEBUG_STARS && star_fade > 1e-4 { stars += cel_galaxy(sky_fixed(dir)) * star_fade; }
    if cosmos_view == SKY_DEBUG_GALAXY || cosmos_view == SKY_DEBUG_STARS { return vec4<f32>(stars, 1.0); }
    sky += stars * star_visibility(background) * (1.0 - moon.a) + moon.rgb;

    // --- Sky events: aurora, meteor shower, rainbow ---
    let event_time = light.torch_meta.y;
    let dark_sky = 0.25 + 0.75 * smoothstep(0.35, 0.95, night);
    if light.mood.y > 0.001 {
        sky += mood_aurora(dir, event_time) * light.mood.y * dark_sky * (1.0 - cloud_cover * 0.75);
    }
    if light.mood.z > 0.001 {
        sky += mood_meteors(dir, event_time) * light.mood.z * smoothstep(0.30, 0.9, night)
            * (1.0 - cloud_cover * 0.85) * smoothstep(0.0, 0.08, dir.y);
    }
    sky += mood_ambience(cam.camera_pos.xyz, dir, 30.0, event_time, light.ambience,
        max(length(dpdx(dir)), length(dpdy(dir)))) * smoothstep(-0.1, 0.1, dir.y + 0.1);
    if light.mood.w > 0.001 {
        // A bow needs rain in front of the viewer and direct sun behind them.
        // The scheduled event alone drew one into clear or fully overcast sky.
        let rain = smoothstep(0.08, 0.35, light.cloud_authoring[1].z);
        let sunlit = 1.0 - smoothstep(0.45, 0.85, cloud_cover);
        sky += mood_rainbow(dir, sun_dir) * light.mood.w * daylight * rain * sunlit;
    }

    // Celestial disks cannot shine through the planet. The horizon dips with
    // altitude; use a smooth angular coverage to avoid a crawling hard line.
    let altitude = max(cam.camera_pos.y, 1.0);
    let radius = atmosphere_planet_radius();
    let horizon_y = -sqrt(altitude * (2.0 * radius + altitude)) / (radius + altitude);
    let sky_visibility = smoothstep(horizon_y - 0.001, horizon_y + 0.001, dir.y);
    sky = mix(background, sky, sky_visibility);
    let mist = local_mist(dir, MIST_RANGE_M + MIST_NEAR_CLEARANCE_M, 1.0, background);
    sky = sky*mist.a+mist.rgb;
    let chamber = mood_chamber();
    if chamber > 0.001 {
        sky = mix(sky, mood_cosmos_backdrop(dir, event_time), chamber);
    }

    return vec4<f32>(max(sky, vec3<f32>(0.0)) * (1.0-cave), 1.0);
}
