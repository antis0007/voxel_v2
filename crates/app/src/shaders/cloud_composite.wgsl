@group(0) @binding(0) var<uniform> light : Lighting;

@group(1) @binding(0) var cloud_tex : texture_2d<f32>;
@group(1) @binding(1) var cloud_sampler : sampler;
@group(3) @binding(0) var weather_primary_tex : texture_2d_array<f32>;
@group(3) @binding(1) var weather_secondary_tex : texture_2d_array<f32>;
@group(3) @binding(2) var weather_sampler : sampler;
@group(3) @binding(6) var scene_depth_tex : texture_depth_2d;
@group(3) @binding(7) var cloud_shadow_tex : texture_2d_array<f32>;

fn weather_uv(world_xz: vec2<f32>, level: i32) -> vec2<f32> {
    let clip = weather_clip_region(level);
    return (world_xz - clip.xy) * clip.w;
}

fn weather_edge_distance(uv: vec2<f32>) -> f32 {
    return min(min(uv.x, uv.y), min(1.0 - uv.x, 1.0 - uv.y));
}

fn weather_level_weight(uv: vec2<f32>, level: i32) -> f32 {
    if level == 2 {
        return 1.0;
    }
    if any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0)) {
        return 0.0;
    }
    return smoothstep(0.08, 0.22, weather_edge_distance(uv));
}

fn debug_world_xz(surface_uv: vec2<f32>) -> vec2<f32> {
    let far_clip = light.weather_clip_regions[2];
    return far_clip.xy + surface_uv * far_clip.z;
}

fn debug_weather_composite(world_xz: vec2<f32>, show_shadow_field: bool) -> vec3<f32> {
    let uv0 = weather_uv(world_xz, 0);
    let uv1 = weather_uv(world_xz, 1);
    let uv2 = weather_uv(world_xz, 2);
    let weight0 = weather_level_weight(uv0, 0);
    let weight1 = weather_level_weight(uv1, 1) * (1.0 - weight0);
    let weight2 = max(1.0 - weight0 - weight1, 0.0);
    var combined = vec4<f32>(0.0);
    if !show_shadow_field {
        combined = sample_weather_bilinear(weather_primary_tex, uv0, 0) * weight0
            + sample_weather_bilinear(weather_primary_tex, uv1, 1) * weight1
            + sample_weather_bilinear(weather_primary_tex, uv2, 2) * weight2;
    }
    if show_shadow_field {
        let shadow = sample_weather_bilinear(cloud_shadow_tex, uv0, 0) * weight0
            + sample_weather_bilinear(cloud_shadow_tex, uv1, 1) * weight1
            + sample_weather_bilinear(cloud_shadow_tex, uv2, 2) * weight2;
        return vec3<f32>(shadow.x, shadow.y * 0.7 + shadow.w * 0.3, shadow.z + shadow.w * 0.25);
    }
    return vec3<f32>(combined.x, combined.z, combined.y);
}

fn debug_weather_level(world_xz: vec2<f32>, level: i32) -> vec3<f32> {
    let uv = weather_uv(world_xz, level);
    if any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0)) {
        return vec3<f32>(0.02, 0.02, 0.02);
    }
    let primary = sample_weather_bilinear(weather_primary_tex, uv, level);
    let secondary = sample_weather_bilinear(weather_secondary_tex, uv, level);
    let border = 1.0 - smoothstep(0.02, 0.05, weather_edge_distance(uv));
    let base = vec3<f32>(primary.x, secondary.x, primary.z);
    return mix(base, vec3<f32>(1.0, 0.4, 0.1), border * 0.65);
}

struct VsOut {
    @builtin(position) pos : vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VsOut {
    var out: VsOut;
    let pos = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -3.0),
        vec2<f32>(-1.0,  1.0),
        vec2<f32>( 3.0,  1.0),
    );
    out.pos = vec4<f32>(pos[vi], 0.0, 1.0);
    return out;
}

// Beyond the march horizon, geometry and clear sky have the same foreground
// cloud column. Treating orbital silhouettes as nearby depth edges rejected
// their sky neighbours and made thin parts pop through the cloud deck.
fn cloud_occluder_depth(depth: f32, uv: vec2<f32>) -> f32 {
    if depth <= 1e-7 { return 0.0; }
    let dir = camera_ray(vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0));
    let view_depth = cam.ray_up.w / max(depth + cam.ray_right.w, 1e-8);
    let distance = view_depth / max(dot(dir, cam.camera_forward.xyz), 1e-4);
    return select(depth, 0.0, distance >= CLOUD_MAX_DISTANCE_M);
}

// A distant cable is drawn as a two-pixel ribbon at a fraction of a pixel's
// coverage, but it still writes depth. Taken as a solid occluder it cut the
// cloud behind it, and the half-resolution march turned that cut into a
// dashed sky-coloured line that crawled with every camera move. An occluder
// past this range with open sky a few pixels to both sides is such a sliver:
// the cloud column behind it is integrated as if it were sky.
const THIN_OCCLUDER_MIN_M: f32 = 500.0;
fn thin_far_occluder(lo: vec2<i32>, hi: vec2<i32>, distance: f32) -> bool {
    if distance < THIN_OCCLUDER_MIN_M { return false; }
    let last = vec2<i32>(textureDimensions(scene_depth_tex)) - 1;
    let left = textureLoad(scene_depth_tex, clamp(vec2<i32>(lo.x - 3, lo.y), vec2<i32>(0), last), 0);
    let right = textureLoad(scene_depth_tex, clamp(vec2<i32>(hi.x + 3, hi.y), vec2<i32>(0), last), 0);
    if left <= 1e-7 && right <= 1e-7 { return true; }
    let up = textureLoad(scene_depth_tex, clamp(vec2<i32>(lo.x, lo.y - 3), vec2<i32>(0), last), 0);
    let down = textureLoad(scene_depth_tex, clamp(vec2<i32>(hi.x, hi.y + 3), vec2<i32>(0), last), 0);
    return up <= 1e-7 && down <= 1e-7;
}

fn occluder_distance(depth: f32, uv: vec2<f32>) -> f32 {
    let dir = camera_ray(vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0));
    let view_depth = cam.ray_up.w / max(depth + cam.ray_right.w, 1e-8);
    return view_depth / max(dot(dir, cam.camera_forward.xyz), 1e-4);
}

// Match the 2x2 depth footprint used by the reduced-resolution march.
fn cloud_sample_depth(uv: vec2<f32>, cloud_base: f32) -> f32 {
    let dims = vec2<i32>(textureDimensions(scene_depth_tex));
    let base = vec2<i32>(floor(uv * vec2<f32>(dims) - vec2<f32>(0.5)));
    let a = clamp(base, vec2<i32>(0), dims - 1);
    let b = min(a + 1, dims - 1);
    let d00 = textureLoad(scene_depth_tex, a, 0);
    let d10 = textureLoad(scene_depth_tex, vec2<i32>(b.x, a.y), 0);
    let d01 = textureLoad(scene_depth_tex, vec2<i32>(a.x, b.y), 0);
    let d11 = textureLoad(scene_depth_tex, b, 0);
    let depth = max(max(d00, d10), max(d01, d11));
    if min(min(d00, d10), min(d01, d11)) <= 1e-7 && depth > 1e-7 {
        let dir = camera_ray(vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0));
        if cloud_surface_below_deck(depth, dir, cloud_base) { return 0.0; }
    }
    if depth > 1e-7 && thin_far_occluder(a, b, occluder_distance(depth, uv)) { return 0.0; }
    return cloud_occluder_depth(depth, uv);
}

fn depth_match(a: f32, b: f32) -> f32 {
    if (a <= 1e-7) != (b <= 1e-7) { return 0.0; }
    return exp(-abs(a - b) * 24.0 / max(a, 1e-7));
}

fn reconstruct_cloud(uv: vec2<f32>) -> vec4<f32> {
    let cloud_base = cloud_layer_bounds().low_base;
    let scene_size = vec2<i32>(textureDimensions(scene_depth_tex));
    let pixel = clamp(vec2<i32>(uv * vec2<f32>(scene_size)), vec2<i32>(0), scene_size - 1);
    var depth = cloud_occluder_depth(textureLoad(scene_depth_tex, pixel, 0), uv);
    if depth > 1e-7 && thin_far_occluder(pixel, pixel, occluder_distance(depth, uv)) { depth = 0.0; }
    let dims = vec2<f32>(textureDimensions(cloud_tex));
    let p = uv * dims - vec2<f32>(0.5);
    let base = floor(p);
    let f = fract(p);
    var colors: array<vec4<f32>, 4>;
    for (var i = 0; i < 4; i += 1) {
        let corner = vec2<f32>(f32(i % 2), f32(i / 2));
        colors[i] = textureSampleLevel(cloud_tex, cloud_sampler,
            (base + corner + vec2<f32>(0.5)) / dims, 0.0);
    }
    let empty_footprint=max(max(colors[0].a,colors[1].a),max(colors[2].a,colors[3].a))<=0.00001;
    var total = vec4<f32>(0.0);
    var weight = 0.0;
    var all_sky = depth <= 1e-7;
    for (var i = 0; i < 4; i += 1) {
        let corner = vec2<f32>(f32(i % 2), f32(i / 2));
        let tap_uv = (base + corner + vec2<f32>(0.5)) / dims;
        let tap_depth = cloud_sample_depth(tap_uv, cloud_base);
        all_sky = all_sky && tap_depth <= 1e-7;
        let bilinear = mix(1.0 - f, f, corner);
        let w = bilinear.x * bilinear.y * depth_match(depth, tap_depth);
        total += colors[i] * w;
        weight += w;
    }
    // An empty conservative footprint may straddle geometry: recover sky gaps
    // before taking the transparent fast path, otherwise storm edges glow white.
    if empty_footprint && all_sky {return vec4<f32>(0.0);}
    if !all_sky {
        if weight > 1e-5 { return total / weight; }
        // Thin sky gaps can lose all four conservative march samples. Recover
        // from the closest matching neighbour rather than leave a dark fringe.
        var best = 0.0;
        var fallback = vec4<f32>(0.0);
        for (var y = -1; y <= 2; y += 1) {
            for (var x = -1; x <= 2; x += 1) {
                let q = vec2<f32>(f32(x), f32(y));
                let tap_uv = (base + q + vec2<f32>(0.5)) / dims;
                let w = depth_match(depth, cloud_sample_depth(tap_uv, cloud_base)) / (1.0 + dot(q - f, q - f));
                if w > best {
                    best = w;
                    fallback = textureSampleLevel(cloud_tex, cloud_sampler, tap_uv, 0.0);
                }
            }
        }
        // Sky pixels hugging a silhouette see every conservative (max-depth)
        // tap as geometry, so nothing matches; returning zero cut a bare-sky
        // seam between cloud and terrain. Use plain bilinear there instead.
        if best <= 0.0 && depth <= 1e-7 {
            return mix(mix(colors[0], colors[1], f.x), mix(colors[2], colors[3], f.x), f.y);
        }
        return fallback;
    }
    // The march is stochastic and runs at reduced resolution. Edge-aware smoothing
    // reconstructs it without bleeding across depth or opacity edges. Dense storm
    // decks use it alone; other clouds blend it with the cubic below so their
    // fringes lose the grain without turning to blur.
    let center=total/max(weight,1e-5);
    if (cam.scene_seed.w & 4u) != 0u { return center; }
    // Nine taps suppress stochastic march noise at reduced resolution. The
    // cubic reconstruction adds its own fetches, but the former 3x3 filter plus
    // cubic path spent 22 texture fetches per full-resolution pixel and
    // softened fair-weather silhouettes long before the art-direction blend did.
    // The march phase is frame-stable blue noise with temporal history off, so
    // its error never averages out over time. A 3x3 neighbourhood covers the
    // blue-noise period's high frequencies; a 5-tap cross left visible grain.
    var filtered=vec4<f32>(0.0);
    var filtered_weight=0.0;
    for (var i = 0; i < 9; i += 1) {
        let offset = vec2<f32>(f32(i % 3) - 1.0, f32(i / 3) - 1.0);
        let tap_uv=uv+offset/dims;
        if cloud_sample_depth(tap_uv, cloud_base)>1e-7 {continue;}
        let tap=textureSampleLevel(cloud_tex,cloud_sampler,tap_uv,0.0);
        let w=exp(-dot(offset,offset)*0.45-abs(tap.a-center.a)*6.0);
        filtered+=tap*w;filtered_weight+=w;
    }
    let smoothed=filtered/max(filtered_weight,1e-5);
    // Dense storm decks lean fully on the smoothed value. Every factor here is
    // a continuous ramp: an earlier version switched on min(corner alpha)
    // thresholds, which drew contour lines through the deck and broke it into
    // flat, hard-edged blotches. Use the mean and minimum together so a single
    // transparent corner cannot collapse the whole footprint into one mode.
    let mean_alpha = (colors[0].a + colors[1].a + colors[2].a + colors[3].a) * 0.25;
    let min_alpha = min(min(colors[0].a,colors[1].a),min(colors[2].a,colors[3].a));
    let deck_alpha = mix(min_alpha, mean_alpha, 0.65);
    let storm_dense = smoothstep(0.04, 0.16, light.cloud_authoring[1].z)
        * smoothstep(0.18, 0.82, deck_alpha);
    // Separable Catmull-Rom, combining its two positive middle weights into
    // one bilinear tap: nine fetches retain detail without another ray march.
    let w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    let w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    let w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    let w3 = f * f * (-0.5 + 0.5 * f);
    let middle = w1 + w2;
    let positions = array<vec2<f32>, 3>(base - 0.5,
        base + 0.5 + w2 / middle, base + 2.5);
    let weights = array<vec2<f32>, 3>(w0, middle, w3);
    var cubic = vec4<f32>(0.0);
    for (var y = 0; y < 3; y += 1) {
        for (var x = 0; x < 3; x += 1) {
            cubic += textureSampleLevel(cloud_tex, cloud_sampler,
                vec2<f32>(positions[x].x, positions[y].y) / dims, 0.0)
                * weights[x].x * weights[y].y;
        }
    }
    // Negative cubic lobes must not invent bright rims or negative opacity.
    let sharp = clamp(cubic, min(min(colors[0], colors[1]), min(colors[2], colors[3])),
        max(max(colors[0], colors[1]), max(colors[2], colors[3])));
    // Interiors take the denoised value; thin silhouettes keep the cubic so
    // fair-weather edges stay crisp. `neighbour_confidence` replaces the old
    // binary "did any 3x3 tap survive depth?" select. It ramps over the total
    // bilateral weight, so a footprint with one or two rejected taps fades
    // between cubic and smoothed instead of switching at a contour line.
    let denoise = mix(0.38 + 0.46 * smoothstep(0.18, 0.72, center.a), 1.0, storm_dense);
    let neighbour_confidence = smoothstep(0.0, 1.6, filtered_weight);
    let blend = clamp(denoise * neighbour_confidence, 0.0, 1.0);
    let rebuilt = mix(sharp, smoothed, blend);
    // Reduced-resolution clouds read as fog without a crisp edge. Restore the
    // detail the smoothing removed (unsharp, bounded by the footprint so it
    // cannot ring) and firm the fringe opacity, so fair-weather billows stand
    // as defined forms. Dense storm decks keep their smoothed value.
    let lo = min(min(colors[0], colors[1]), min(colors[2], colors[3]));
    let hi = max(max(colors[0], colors[1]), max(colors[2], colors[3]));
    // 0.65 also restored the march's per-pixel jitter: bright sunset cloud showed
    // regular rows of stipple (A/B with this term at zero removed them).
    let crisp = clamp(rebuilt + (sharp - smoothed) * 0.20 * (1.0 - storm_dense), lo, hi);
    let a0 = clamp(crisp.a, 0.0, 1.0);
    let a1 = mix(a0, a0 * a0 * (3.0 - 2.0 * a0), 0.35 * (1.0 - storm_dense));
    return vec4<f32>(crisp.rgb * (a1 / max(a0, 1e-4)), a1);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    // Caves and the Nether (planet word -1) have no cloud deck.
    if light.sky_art[1].w >= 0.999 || cam.planet[0].w < -0.5 || cam.planet[0].w > 1.5 { return vec4<f32>(0.0); }
    // This pass writes to the full-resolution surface while the cloud target is
    // rendered at half resolution. Use surface UVs here so the upsampled sample
    // footprint is stable regardless of the cloud texture dimensions.
    let surface_uv = surface_uv_from_frag_coord(in.pos.xy);
    let shell_ready = cam.sky_axes[0].w;
    let altitude = cam.planet[1].w;
    var orbit_fade = 1.0;
    if shell_ready >= 0.0 && cam.planet[0].x > 0.0 {
        let shell_weight = shell_ready * smoothstep(3200.0, 6000.0, altitude);
        // The local march has finite range. Fade it as the eye moves beyond
        // that range, even on a cold launch where the globe is still baking.
        orbit_fade = 1.0 - max(shell_weight, smoothstep(6000.0, 10000.0, altitude));
    }
    if orbit_fade <= 0.0 { return vec4<f32>(0.0); }
    let cloud = reconstruct_cloud(surface_uv);
    // Split optical depth between the march and the orbital shell. Linear
    // alpha fades make two matching decks transparent halfway through ascent.
    let source_alpha = clamp(cloud.a, 0.0, 0.998);
    var limb_visibility = 1.0;
    if (shell_ready >= 0.0 || cam.planet[0].w > 0.5) && cam.planet[0].x > 0.0 {
        let low_base = cloud_layer_bounds().low_base;
        let aerial_view = smoothstep(low_base + 380.0, low_base + 960.0, altitude);
        if aerial_view > 0.0 {
            let dir = camera_ray(vec2<f32>(surface_uv.x * 2.0 - 1.0, 1.0 - surface_uv.y * 2.0));
            let radius = cam.planet[0].x;
            // Cloud heights are large relative to this game's planet radius.
            // As in the orbital shell, merge distant cloud into the ground
            // limb's haze to avoid a detached second silhouette. Leave
            // upward rays and cloud-level views on the volumetric path.
            let impact = (radius + altitude) * length(dir.xz);
            let feather = clamp(radius * 0.014, 90.0, 450.0);
            let tangent = 1.0 - smoothstep(radius - feather, radius + feather * 0.20, impact);
            let aerial_horizon = aerial_view * smoothstep(-0.005, 0.025, -dir.y);
            limb_visibility = mix(1.0, tangent, aerial_horizon);
        }
    }
    // The march retires rays at 2% transmittance. Fade that unintegrated
    // tail out inside the dense deck so it cannot print the planet's
    // silhouette through an otherwise opaque foreground.
    let transmittance = 1.0 - source_alpha;
    let residual = transmittance * smoothstep(0.02, 0.075, transmittance);
    let alpha = (1.0 - pow(residual, orbit_fade)) * limb_visibility;
    // The march stores premultiplied radiance. Fading only alpha leaves its
    // full radiance behind and blows out the clouds as their opacity vanishes.
    let radiance_weight = alpha / max(source_alpha, 1e-4);
    let debug_mode = render_debug_view();
    // Surface-lighting diagnostic: keep cloud shadows in the lighting field,
    // but remove foreground cloud obscuration alongside world fog.
    if debug_mode == 26u || debug_mode == 30u || debug_mode == 37u { return vec4<f32>(0.0); }

    if debug_mode == DEBUG_VIEW_ATMOSPHERE_TRANSMITTANCE {
        return vec4<f32>(atmosphere_debug_transmittance_color(surface_uv), 1.0);
    }

    if debug_mode == DEBUG_VIEW_ATMOSPHERE_SKY_VIEW {
        return vec4<f32>(atmosphere_debug_sky_view_color(surface_uv), 1.0);
    }

    if debug_mode == DEBUG_VIEW_ATMOSPHERE_MULTISCATTER {
        return vec4<f32>(atmosphere_debug_multiscatter_color(surface_uv), 1.0);
    }

    let world_xz = debug_world_xz(surface_uv);
    if debug_mode == DEBUG_VIEW_WEATHER_CLIP_NEAR {
        return vec4<f32>(debug_weather_level(world_xz, 0), 1.0);
    }
    if debug_mode == DEBUG_VIEW_WEATHER_CLIP_MID {
        return vec4<f32>(debug_weather_level(world_xz, 1), 1.0);
    }
    if debug_mode == DEBUG_VIEW_WEATHER_CLIP_FAR {
        return vec4<f32>(debug_weather_level(world_xz, 2), 1.0);
    }
    if debug_mode == DEBUG_VIEW_WEATHER_COMPOSITE {
        return vec4<f32>(debug_weather_composite(world_xz, false), 1.0);
    }
    if debug_mode == DEBUG_VIEW_WEATHER_SHADOW {
        return vec4<f32>(debug_weather_composite(world_xz, true), 1.0);
    }
    if debug_mode != DEBUG_VIEW_NONE {
        return vec4<f32>(cloud.rgb, alpha);
    }

    // A soft coverage knee instead of a hard 1e-4 nesting threshold. The
    // marched target is half-resolution, so an abrupt cutoff can leave a
    // one-pixel halo where neighbouring footprints disagree.
    let coverage = smoothstep(0.0, 0.006, alpha);
    // The bolt stands a few kilometres off: nearer ground hides it, the cloud
    // it leaves veils its upper reach and takes the sheet flash.
    // Bolts belong to the air under the deck. Seen from orbit the same arc
    // reads as lightning in space, so it fades with the orbit shell's ramp.
    let bolt_air = 1.0 - smoothstep(3200.0, 6000.0, altitude);
    var bolt = vec4<f32>(0.0);
    if light.weather_clip_summaries[0].z >= 0.25 && bolt_air > 0.0 {
        let bolt_dir = camera_ray(vec2<f32>(surface_uv.x * 2.0 - 1.0, 1.0 - surface_uv.y * 2.0));
        let scene_depth = textureLoad(scene_depth_tex, vec2<i32>(in.pos.xy), 0);
        if scene_depth <= 1e-7 || occluder_distance(scene_depth, surface_uv) > 3500.0 {
            bolt = martin_lightning(bolt_dir) * bolt_air;
        }
    }
    let bolt_add = bolt.rgb * (1.0 - alpha * coverage * 0.55);
    if coverage <= 0.0001 {
        return vec4<f32>(bolt_add, 0.0);
    }

    // Premultiplied linear radiance. Blending tone-mapped cloud RGB over a
    // separately tone-mapped sky made edges dark and sunset colours disagree.
    let graded = stylise_cloud(
        max(cloud.rgb, vec3<f32>(0.0)) * coverage * radiance_weight,
        alpha * coverage,
    );
    let flash = vec3<f32>(0.62, 0.70, 1.0) * bolt.w * graded.a * 0.9;
    return vec4<f32>(graded.rgb + flash + bolt_add, graded.a);
}

// Storm lightning, after the bolts in John Martin's Pompeii and Seventh Plague:
// one long swooping arc from the cloud to the ground, kinked along its length,
// with a few finer forks. A pure function of the clock and view direction.
fn bolt_hash(n: f32) -> f32 { return strike_hash(n); }
fn bolt_noise(x: f32, seed: f32) -> f32 {
    let i = floor(x);
    let f = fract(x);
    let u = f * f * (3.0 - 2.0 * f);
    return mix(bolt_hash(i + seed * 17.0), bolt_hash(i + 1.0 + seed * 17.0), u) - 0.5;
}
// Azimuth of the channel at s (0 at the cloud, 1 at the ground).
fn bolt_channel(s: f32, seed: f32, lean: f32) -> f32 {
    return lean * (s * s * 0.85 + 0.22 * sin(s * 3.1 + seed * 6.0))
        + bolt_noise(s * 4.0, seed) * 0.11
        + bolt_noise(s * 13.0, seed + 3.0) * 0.040
        + bolt_noise(s * 41.0, seed + 7.0) * 0.014;
}
fn bolt_wrap(a: f32) -> f32 { return a - 6.2831853 * floor(a / 6.2831853 + 0.5); }
// xyz: additive radiance, w: sheet flash weight for cloud in this direction.
fn martin_lightning(dir: vec3<f32>) -> vec4<f32> {
    let strike = storm_strike();
    if strike.env <= 0.0 { return vec4<f32>(0.0); }
    let env = strike.env;
    let seed = strike.seed;
    let az0 = strike.az0;
    let lean = strike.lean;
    let el_top = strike.el_top;
    let az = atan2(dir.z, dir.x);
    let el = asin(clamp(dir.y, -1.0, 1.0));
    let cos_el = max(cos(el), 0.2);
    let centre = bolt_wrap(az - az0 - lean * 0.4);
    let sheet = env * exp(-centre * centre / 0.9) * smoothstep(-0.05, 0.25, el);
    if el < -0.02 || el > el_top { return vec4<f32>(0.0, 0.0, 0.0, sheet); }
    let s = clamp((el_top - el) / el_top, 0.0, 1.0);
    let x = bolt_channel(s, seed, lean);
    // Perpendicular distance: the channel may run well off the vertical. The
    // slope comes from the broad arc only; the fine kinks made it jump from
    // row to row and banded the glow.
    let arc0 = lean * (s * s * 0.85 + 0.22 * sin(s * 3.1 + seed * 6.0)) + bolt_noise(s * 4.0, seed) * 0.11;
    let s1 = s + 0.03;
    let arc1 = lean * (s1 * s1 * 0.85 + 0.22 * sin(s1 * 3.1 + seed * 6.0)) + bolt_noise(s1 * 4.0, seed) * 0.11;
    let run = (arc1 - arc0) * cos_el / (0.03 * el_top);
    let d = abs(bolt_wrap(az - az0 - x)) * cos_el / sqrt(1.0 + run * run);
    // The channel emerges from inside the cloud; it has no hard upper end.
    let emerge = smoothstep(0.0, 0.14, s);
    // A broad white core in a wide violet glow: the bolt is the brightest
    // thing in the picture and lights the air round it, as Martin painted it.
    var line = ((1.0 - smoothstep(0.0016, 0.0044, d)) + 0.22 * exp(-d / 0.011) + 0.07 * exp(-d / 0.055)) * emerge;
    // Forks leave the channel all the way down and die out.
    for (var i = 0; i < 5; i++) {
        let fi = f32(i);
        let s0 = 0.10 + 0.15 * fi + bolt_hash(seed + fi) * 0.10;
        let len = 0.24 + bolt_hash(seed + fi + 11.0) * 0.30;
        if s > s0 && s < s0 + len {
            let k = (s - s0) / len;
            let side = select(-1.0, 1.0, bolt_hash(seed + fi + 5.0) > 0.5);
            let xb = bolt_channel(s0, seed, lean) + side * (s - s0) * (0.7 + 0.5 * bolt_hash(seed + fi + 2.0))
                + bolt_noise(s * 19.0, seed + fi + 20.0) * 0.05 * k
                + (bolt_channel(s, seed, lean) - bolt_channel(s0, seed, lean)) * 0.5;
            let db = abs(bolt_wrap(az - az0 - xb)) * cos_el * 0.75;
            line = max(line, ((1.0 - smoothstep(0.0009, 0.0028, db)) + 0.09 * exp(-db / 0.010)) * (1.0 - k) * 0.62);
            // Each fork throws a finer twig of its own from its middle.
            if k > 0.35 {
                let k2 = (k - 0.35) / 0.65;
                let xt = xb - side * (k - 0.35) * len * 1.1 + bolt_noise(s * 37.0, seed + fi + 31.0) * 0.02 * k2;
                let dt = abs(bolt_wrap(az - az0 - xt)) * cos_el * 0.75;
                line = max(line, (1.0 - smoothstep(0.0006, 0.0018, dt)) * (1.0 - k2) * 0.38);
            }
        }
    }
    let colour = mix(vec3<f32>(0.62, 0.64, 1.0), vec3<f32>(1.0, 0.97, 0.95), clamp(line * 1.4 - 0.15, 0.0, 1.0));
    return vec4<f32>(colour * line * env * 34.0, sheet);
}

// Art grade for clouds, applied to straight (unpremultiplied) radiance.
// The marched result is physically plausible but reads as dull grey lumps next
// to chunky, saturated voxel terrain. This lifts shade toward a sky-tinted
// lavender and keeps sunlit crowns cream. It fades out at night and
// twilight, where the marched colours are already doing the art direction.
fn stylise_cloud(premul: vec3<f32>, alpha: f32) -> vec4<f32> {
    let a = max(alpha, 1e-3);
    let c = premul / a;
    let luma_w = vec3<f32>(0.2126, 0.7152, 0.0722);
    let l = dot(c, luma_w);
    let day = clamp(light.sun_color_daylight.w, 0.0, 1.0);
    let twilight = clamp(light.moon_color_twilight.w, 0.0, 1.0);
    let storm = clamp(light.weather_clip_summaries[0].z, 0.0, 1.0);
    let sun_h = clamp(light.sun_dir_intensity.y, 0.0, 1.0);
    // Radiance of a fully sunlit crown at this hour; everything is graded
    // relative to it so the ramp holds from morning to afternoon.
    let crown = (mix(0.62, 1.20, smoothstep(0.0, 0.7, sun_h)) * (1.0 - storm * 0.55)) * max(day, 0.05) + 0.06;
    let t = clamp(l / crown, 0.0, 2.0);
    // Continuous ramp: stepped plateaus posterised the marched shading.
    let ramp = pow(t, 0.80);
    let sky = light.sky_top_saturation.rgb;
    let lit_col = mix(vec3<f32>(1.0, 0.975, 0.92), light.sun_color_daylight.rgb, 0.45);
    let shade_col = mix(vec3<f32>(0.44, 0.51, 0.72), sky * 1.3 + vec3<f32>(0.06), 0.40);
    let storm_col = mix(vec3<f32>(0.50, 0.56, 0.66), shade_col, 0.4);
    let base_shade = mix(shade_col, storm_col, storm);
    let tone = mix(base_shade, lit_col, smoothstep(0.16, 1.05, ramp));
    let recoloured = tone * crown * ramp * 1.40;
    // Marched colour survives wherever it is doing real work.
    // A light hand: at 0.62 the fixed palette replaced the marched light and
    // flattened every cloud to the same two tones.
    let stylized = (light.effects.w & 256u) != 0u;
    let strength = select(0.0, smoothstep(0.10, 0.50, day) * (1.0 - twilight * 0.88) * (1.0 - storm * 0.92) * 0.30, stylized);
    let graded = mix(c, recoloured, strength);
    // Colour direction must not reshape optical coverage. In particular, a
    // passing station should reveal the same thin veil as the adjacent sky.
    return vec4<f32>(max(graded, vec3<f32>(0.0)) * alpha, alpha);
}
