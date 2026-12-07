// ============================================================
// cloud_shader.wgsl — Volumetric cloud renderer
//
// Techniques: Schneider/Hillaire/Häggström papers
//   - Slab-intersection bounded raymarching (no wasted samples)
//   - Proper step count derived from actual slab path length
//   - Deterministic segment integration (temporal reconstruction optional)
//   - Curl-noise distorted detail erosion for realistic cloud edges
//   - World-space weather cell system: large bilinearly-blended cells,
//     per-cell transformed shape/detail domains
//   - Continuous weather sampled along view and shadow rays
//   - Distance-based detail LOD (full detail near, shape-only far)
//   - Integrated four-tap low/mid cloud self-shadowing
//   - Aerial perspective at each layer's visible mean depth
//   - Wind-sheared precipitation curtains attached to storm banks
//   - Depth-buffer occlusion: clip march at scene geometry
// ============================================================

@group(3) @binding(0) var weather_primary_tex  : texture_2d_array<f32>;
@group(3) @binding(1) var weather_secondary_tex: texture_2d_array<f32>;
@group(3) @binding(2) var cloud_field_sampler  : sampler;
@group(3) @binding(3) var shape_noise_tex      : texture_3d<f32>;
@group(3) @binding(4) var detail_noise_tex     : texture_3d<f32>;
@group(3) @binding(5) var blue_noise_tex       : texture_2d<f32>;
@group(3) @binding(6) var scene_depth_tex      : texture_depth_2d;
@group(3) @binding(7) var cloud_shadow_tex     : texture_2d_array<f32>;

struct VsOut {
    @builtin(position) pos : vec4<f32>,
    @location(0)       ndc : vec2<f32>,
    @location(1) @interpolate(flat) sky_zenith : vec3<f32>,
    @location(2) @interpolate(flat) sky_upper : vec3<f32>,
    @location(3) @interpolate(flat) sky_horizon : vec3<f32>,
    @location(4) @interpolate(flat) sky_low : vec3<f32>,
};

struct CloudHemisphere {
    zenith: vec3<f32>,
    upper: vec3<f32>,
    horizon: vec3<f32>,
    low: vec3<f32>,
};

fn cloud_frame_hemisphere(sun_dir: vec3<f32>) -> CloudHemisphere {
    let zenith = atmosphere_color(vec3<f32>(0.0, 1.0, 0.0));
    let sun_az = safe_normalize2(sun_dir.xz, vec2<f32>(1.0, 0.0));
    let side_az = vec2<f32>(-sun_az.y, sun_az.x);
    let upper = atmosphere_color(normalize(vec3<f32>(side_az.x * 0.50, 0.72, side_az.y * 0.50)));
    let horizon = atmosphere_color(normalize(vec3<f32>(side_az.x * 0.92, 0.16, side_az.y * 0.92)));
    let low = atmosphere_color(normalize(vec3<f32>(side_az.x * 0.98, 0.035, side_az.y * 0.98)));
    return CloudHemisphere(zenith, upper, horizon, low);
}

struct CloudSample {
    radiance     : vec3<f32>,
    transmittance: f32,
    debug_metrics: vec4<f32>,
    mean_distance: f32,
};

// ============================================================
// WORLD-SPACE CLOUD FIELD
// Density is a pure function of world position + time.
// No camera-relative coordinates. Global noise domain — no cell seams.
// ============================================================

const SHAPE_TEX_SIZE  : f32 = 64.0;
const DETAIL_TEX_SIZE : f32 = 32.0;

// One global scale keeps every consumer of the wind field in sync. Cloud
// speed had drifted into six different hard-coded multipliers (shape noise,
// weather advection, shadow taps, cirrus attenuation), so increasing only one
// of them sheared cloud shape away from its own shadow and weather system.
const CLOUD_ADVECTION_SPEED_SCALE : f32 = 1.65;

fn cloud_layer_speed_mult(layer_id: i32) -> f32 {
    // Low: 8.0, mid: 0.7 * 9.5 = 6.65, high: 12.0.
    return select(select(8.0, 6.65, layer_id == 1), 12.0, layer_id == 2)
        * CLOUD_ADVECTION_SPEED_SCALE;
}

// Weather cell size used only for the per-cell seed hash in weather_at_world().
const CLOUD_WEATHER_CELL_M : f32 = 400.0;
const CLOUD_NOISE_STABLE_REGION_M : f32 = 8192.0;
const WEATHER_UV_STABLE_REGION_M  : f32 = 8192.0;


fn stable_world_anchor_xz(world_xz: vec2<f32>, region_m: f32) -> vec2<f32> {
    return floor(world_xz / region_m) * region_m;
}

fn stable_world_anchor_y(world_y: f32, region_m: f32) -> f32 {
    return floor(world_y / region_m) * region_m;
}

fn stable_noise_uvw(
    world_xz : vec2<f32>,
    world_y  : f32,
    freq_xz  : f32,
    freq_y   : f32,
) -> vec3<f32> {
    let anchor_xz = stable_world_anchor_xz(world_xz, CLOUD_NOISE_STABLE_REGION_M);
    let anchor_y  = stable_world_anchor_y(world_y, CLOUD_NOISE_STABLE_REGION_M);

    let local_xz = world_xz - anchor_xz;
    let local_y  = world_y  - anchor_y;

    let phase = vec3<f32>(
        fract(anchor_xz.x * freq_xz),
        fract(anchor_y    * freq_y),
        fract(anchor_xz.y * freq_xz),
    );

    return fract(vec3<f32>(
        local_xz.x * freq_xz,
        local_y    * freq_y,
        local_xz.y * freq_xz
    ) + phase);
}

fn stable_noise_uvw_scaled(
    world_xz : vec2<f32>,
    world_y  : f32,
    freq_xz  : f32,
    freq_y   : f32,
    scale_xz : f32,
    scale_y  : f32,
    offset   : vec3<f32>,
) -> vec3<f32> {
    let anchor_xz = stable_world_anchor_xz(world_xz, CLOUD_NOISE_STABLE_REGION_M);
    let anchor_y  = stable_world_anchor_y(world_y, CLOUD_NOISE_STABLE_REGION_M);

    let local_xz = world_xz - anchor_xz;
    let local_y  = world_y  - anchor_y;

    let phase = vec3<f32>(
        fract(anchor_xz.x * freq_xz * scale_xz + offset.x),
        fract(anchor_y    * freq_y  * scale_y  + offset.y),
        fract(anchor_xz.y * freq_xz * scale_xz + offset.z),
    );

    return fract(vec3<f32>(
        local_xz.x * freq_xz * scale_xz,
        local_y    * freq_y  * scale_y,
        local_xz.y * freq_xz * scale_xz
    ) + phase);
}

struct CellWeather {
    coverage    : f32,
    cloud_type  : f32,
    humidity    : f32,
    convection  : f32,
    storm       : f32,
    low_amount  : f32,
    mid_amount  : f32,
    high_amount : f32,
    anvil_bias  : f32,
    seed        : f32,
};

fn authored_cloud_density() -> f32 {
    return clamp(light.cloud_authoring[0].x, 0.0, 1.0);
}

fn authored_altocumulus() -> f32 {
    return clamp(light.cloud_authoring[0].y, 0.0, 1.0);
}

fn authored_altostratus() -> f32 {
    return clamp(light.cloud_authoring[0].z, 0.0, 1.0);
}

fn authored_cirrus() -> f32 {
    return clamp(light.weather_globals[3].x, 0.0, 1.0);
}

fn authored_storm_height() -> f32 {
    return clamp(light.cloud_authoring[0].w, 0.0, 1.0);
}

fn authored_anvil_spread() -> f32 {
    return clamp(light.cloud_authoring[1].x, 0.0, 1.0);
}

fn cloud_cell_id(world_xz: vec2<f32>, cell_size: f32) -> vec2<i32> {
    let q = floor(world_xz / cell_size);
    return vec2<i32>(i32(q.x), i32(q.y));
}

fn weather_uv(world_xz: vec2<f32>, level: i32) -> vec2<f32> {
    let clip = weather_clip_region(level);

    // Important: anchor from the clip's world-space origin, NOT the camera.
    let anchor = stable_world_anchor_xz(clip.xy, WEATHER_UV_STABLE_REGION_M);

    let local_world = world_xz - anchor;
    let local_clip  = clip.xy   - anchor;

    return (local_world - local_clip) * clip.w;
}

fn weather_edge_distance(uv: vec2<f32>) -> f32 {
    let edge = min(min(uv.x, uv.y), min(1.0 - uv.x, 1.0 - uv.y));
    return edge;
}

fn weather_level_weight(uv: vec2<f32>, level: i32) -> f32 {
    if level == 2 {
        return 1.0;
    }
    if any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0)) {
        return 0.0;
    }
    return smoothstep(0.04, 0.38, weather_edge_distance(uv));
}


fn weather_at_world(world_xz: vec2<f32>) -> CellWeather {
    let uv0 = weather_uv(world_xz, 0);
    let uv1 = weather_uv(world_xz, 1);
    let uv2 = weather_uv(world_xz, 2);
    let w0 = weather_level_weight(uv0, 0);
    let w1_raw = weather_level_weight(uv1, 1);
    let w1 = w1_raw * (1.0 - w0);
    let w2_raw = weather_level_weight(uv2, 2);
    let w2 = w2_raw * max(1.0 - w0 - w1, 0.0);

    var primary = vec4<f32>(0.0);
    var secondary = vec4<f32>(0.0);
    if w0 > 0.0 {
        primary += sample_weather_bilinear(weather_primary_tex, uv0, 0) * w0;
        secondary += sample_weather_bilinear(weather_secondary_tex, uv0, 0) * w0;
    }
    if w1 > 0.0 {
        primary += sample_weather_bilinear(weather_primary_tex, uv1, 1) * w1;
        secondary += sample_weather_bilinear(weather_secondary_tex, uv1, 1) * w1;
    }
    if w2 > 0.0 {
        primary += sample_weather_bilinear(weather_primary_tex, uv2, 2) * w2;
        secondary += sample_weather_bilinear(weather_secondary_tex, uv2, 2) * w2;
    }
    let cell = cloud_cell_id(world_xz, CLOUD_WEATHER_CELL_M);

    var w : CellWeather;
    w.coverage    = saturate1(primary.x);
    w.cloud_type  = saturate1(primary.y);
    w.humidity    = saturate1(primary.z);
    w.convection  = saturate1(primary.w);
    w.storm       = saturate1(secondary.x);
    w.low_amount  = saturate1(secondary.y);
    w.mid_amount  = saturate1(secondary.z);
    w.high_amount = saturate1(secondary.w);
    // Upper decks are accents; strong low cover already supplies the sky mass.
    w.mid_amount *= 1.0 - smoothstep(0.25, 0.85, w.low_amount) * 0.75;
    w.high_amount *= 1.0 - smoothstep(0.30, 0.90, w.low_amount) * 0.55;
    w.anvil_bias  = saturate1(w.storm * 0.72 + w.convection * 0.28);
    w.seed        = hash_cell1(cell, 0x1367);
    return w;
}

// ============================================================
// PER-CELL VERTICAL AABB
//
// Given a cell's weather, compute the Y extent for each layer.
// Cells with negligible amount produce degenerate AABBs (y_min >= y_max).
//
// CRITICAL: These functions are called at every march step with bilinearly
// interpolated weather values. All inputs MUST vary smoothly (C0-continuous)
// across space. DO NOT use hash functions or noise2() here — they produce
// high-frequency discontinuities that create noisy stripes when evaluated
// per-step. Only use smooth clipmap-driven weather fields.
// ============================================================

fn cell_low_aabb(w: CellWeather) -> CellAABB {
    var aabb: CellAABB;
    // Raise dead zone: only produce geometry when low_amount > 0.07 (was 0.0).
    // This prevents trace-coverage cells from creating invisible AABB volumes
    // that consume march steps and cause faint density walls at cell boundaries.
    let low_fade = smoothstep(0.01, 0.12, w.low_amount);
    if low_fade <= 0.0 {
        aabb.y_min = 0.0;
        aabb.y_max = -1.0;
        return aabb;
    }

    let base_ctl         = clamp(light.weather_globals[1].x, 0.0, 1.0);
    let thick_ctl        = clamp(light.weather_globals[1].y, 0.0, 1.0);
    let storm_ctl        = w.storm;
    let storm_height_ctl = authored_storm_height();

    // Condensation base before the shared altitude offset.
    let base_range = mix(80.0, 280.0, base_ctl);
    // Convection lowers the condensation level; humidity raises it slightly.
    let conv_lower  = mix(1.0, 0.85, w.convection);
    let humid_raise = mix(1.0, 1.06, w.humidity);
    aabb.y_min = base_range * conv_lower * humid_raise;

    // Deep updrafts preserve vertical relief above a shared condensation floor.
    // Give ordinary cumulus enough depth for tall, individually rising
    // towers; thunderheads can span multiple kilometers.
    let fair_thick  = mix(420.0, 980.0, thick_ctl);
    let storm_thick = mix(400.0, 1800.0, storm_height_ctl);
    let base_thick  = fair_thick + storm_thick * storm_ctl;
    let cell_thick  = base_thick * mix(0.60, 1.0, w.humidity)
                    * mix(0.75, 1.35, w.convection);
    aabb.y_max = aabb.y_min + cell_thick * low_fade;

    aabb.y_min += CLOUD_LOW_ALTITUDE_OFFSET_M;
    aabb.y_max += CLOUD_LOW_ALTITUDE_OFFSET_M;

    aabb.y_min = cloud_atmospheric_height(aabb.y_min);
    aabb.y_max = cloud_atmospheric_height(aabb.y_max);

    return aabb;
}

fn cell_mid_aabb(w: CellWeather) -> CellAABB {
    var aabb: CellAABB;
    // Raise dead zone to match low layer — prevents ghost AABBs from trace mid-layer.
    let mid_fade = smoothstep(0.07, 0.22, w.mid_amount);
    if mid_fade <= 0.0 {
        aabb.y_min = 0.0;
        aabb.y_max = -1.0;
        return aabb;
    }

    let mid_base_ctl    = clamp(light.weather_globals[3].y, 0.0, 1.0);
    let altostratus_ctl = authored_altostratus();
    let thick_ctl       = clamp(light.weather_globals[1].y, 0.0, 1.0);

    // Voxel-world: mid clouds at 220-420m.
    let mid_base   = mix(220.0, 420.0, mid_base_ctl)
                   * mix(1.0, 0.94, w.humidity);
    let base_thick = mix(110.0, 320.0, thick_ctl) + altostratus_ctl * 130.0;
    aabb.y_min = mid_base - mix(20.0, 45.0, altostratus_ctl);
    aabb.y_max = aabb.y_min + base_thick * mix(0.45, 1.0, w.mid_amount) * mid_fade;

    aabb.y_min += CLOUD_MID_ALTITUDE_OFFSET_M;
    aabb.y_max += CLOUD_MID_ALTITUDE_OFFSET_M;
    let nominal_min = max(mix(220.0, 420.0, mid_base_ctl) * 0.94
        - mix(20.0, 45.0, altostratus_ctl) - 2.0, 0.0) + CLOUD_MID_ALTITUDE_OFFSET_M;
    let lift = max(cloud_unscaled_layer_bounds().mid_base - nominal_min, 0.0);
    aabb.y_min += lift;
    aabb.y_max += lift;

    aabb.y_min = cloud_atmospheric_height(aabb.y_min);
    aabb.y_max = cloud_atmospheric_height(aabb.y_max);

    return aabb;
}

fn cell_high_aabb(w: CellWeather) -> CellAABB {
    var aabb: CellAABB;
    // Raise dead zone for cirrus too — thin trace amounts cause faint hazing.
    let high_fade = smoothstep(0.07, 0.22, w.high_amount);
    if high_fade <= 0.0 {
        aabb.y_min = 0.0;
        aabb.y_max = -1.0;
        return aabb;
    }

    // Voxel-world: cirrus at 380-550m (near world ceiling of 512m).
    let high_base  = mix(380.0, 550.0, clamp(light.weather_globals[2].w, 0.0, 1.0))
                   * mix(1.0, 0.97, w.humidity);
    let base_thick = mix(90.0, 240.0, clamp(light.weather_globals[1].y, 0.0, 1.0));
    aabb.y_min = high_base - 20.0;
    aabb.y_max = aabb.y_min + base_thick * mix(0.50, 1.0, w.high_amount) * high_fade;

    aabb.y_min += CLOUD_HIGH_ALTITUDE_OFFSET_M;
    aabb.y_max += CLOUD_HIGH_ALTITUDE_OFFSET_M;

    aabb.y_min = cloud_atmospheric_height(aabb.y_min);
    aabb.y_max = cloud_atmospheric_height(aabb.y_max);

    return aabb;
}

// ============================================================
// CONTINUOUS 3D NOISE SAMPLING
//
// World position used directly as the noise domain.
// Independent volume orientations and frequencies reduce visible repetition.
// Coordinates are transformed before wrapping to preserve continuity.
// Base period at freq_xz=0.0010: 1000m in world space.
// ============================================================

fn sample_shape_global(
    world_xz : vec2<f32>,
    world_y  : f32,
    freq_xz  : f32,
    freq_y   : f32,
    lod      : f32,
) -> vec4<f32> {
    let uvw_a = stable_noise_uvw(
        world_xz,
        world_y,
        freq_xz,
        freq_y
    );

    // Scale into texture space BEFORE rotation, then wrap. Rotating meters
    // first leaked the high vertical cirrus frequency into horizontal axes,
    // creating tightly repeated stripes across an otherwise broad cloud deck.
    let domain = vec3<f32>(world_xz.x * freq_xz, world_y * freq_y, world_xz.y * freq_xz);
    let rotated = vec3<f32>(
        dot(domain, vec3<f32>(0.36, 0.48, -0.8)),
        dot(domain, vec3<f32>(-0.8, 0.60, 0.0)),
        dot(domain, vec3<f32>(0.48, 0.64, 0.60))
    );
    let uvw_b = stable_noise_uvw_scaled(
        rotated.xz,
        rotated.y,
        1.0,
        1.0,
        0.618,
        1.11,
        vec3<f32>(0.371, 0.537, 0.193)
    );

    let s0 = textureSampleLevel(shape_noise_tex, cloud_field_sampler, uvw_a, lod);
    let s1 = textureSampleLevel(shape_noise_tex, cloud_field_sampler, uvw_b, lod + 0.5);
    return clamp(s0 * 0.5 + s1 * 0.5, vec4<f32>(0.0), vec4<f32>(1.0));
}

fn sample_detail_global(
    world_xz : vec2<f32>,
    world_y  : f32,
    freq_xz  : f32,
    freq_y   : f32,
    lod      : f32,
) -> vec4<f32> {
    // Continuous, nonperiodic warp prevents repeated erosion stamps. Keep
    // the deformation broad so distant mips still filter the small detail.
    let warp = vec2<f32>(
        weather_bank_noise(world_xz / 310.0 + vec2<f32>(11.7, 43.1)),
        weather_bank_noise(world_xz / 370.0 + vec2<f32>(-28.4, 7.3))
    ) - vec2<f32>(0.5);
    let uvw = stable_noise_uvw(
        rotate2(world_xz, -0.71) + warp * 48.0,
        world_y,
        freq_xz,
        freq_y
    );
    return textureSampleLevel(detail_noise_tex, cloud_field_sampler, uvw, lod);
}

fn ray_cone_spread(dir: vec3<f32>) -> f32 {
    let ddx = dpdx(dir);
    let ddy = dpdy(dir);
    return max(max(length(ddx), length(ddy)), 1e-5);
}

fn footprint_texel_lod(footprint_m: f32, uv_scale_per_meter: f32, tex_size: f32, max_lod: f32) -> f32 {
    let texels = max(footprint_m * abs(uv_scale_per_meter) * tex_size, 1.0);
    return clamp(log2(texels), 0.0, max_lod);
}

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VsOut {
    var out: VsOut;
    let pos = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -3.0),
        vec2<f32>(-1.0,  1.0),
        vec2<f32>( 3.0,  1.0),
    );
    let ndc = pos[vi];
    out.pos = vec4<f32>(ndc, 0.0, 1.0);
    out.ndc = ndc;
    let sky = cloud_frame_hemisphere(normalize(light.sun_dir_intensity.xyz));
    out.sky_zenith = sky.zenith;
    out.sky_upper = sky.upper;
    out.sky_horizon = sky.horizon;
    out.sky_low = sky.low;
    return out;
}

fn screen_uv(ndc: vec2<f32>) -> vec2<f32> {
    return clamp(vec2<f32>(ndc.x * 0.5 + 0.5, -ndc.y * 0.5 + 0.5), vec2<f32>(0.0), vec2<f32>(1.0));
}

fn clip_to_world_pos(clip: vec4<f32>) -> vec3<f32> {
    let world = cam.inv_view_proj * clip;
    let w     = world.w;
    let inv_w = sign(w) / max(abs(w), 1e-5);
    return world.xyz * inv_w;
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

fn scene_depth_distance(ndc: vec2<f32>, dir: vec3<f32>, cloud_base: f32) -> f32 {
    let dims_u = textureDimensions(scene_depth_tex);
    let dims   = vec2<f32>(f32(dims_u.x), f32(dims_u.y));
    let max_xy = vec2<i32>(i32(dims_u.x) - 1, i32(dims_u.y) - 1);
    let p      = screen_uv(ndc) * dims - vec2<f32>(0.5);
    let base   = clamp(vec2<i32>(floor(p)), vec2<i32>(0), max_xy);
    let next   = min(base + vec2<i32>(1, 1), max_xy);

    let d00 = textureLoad(scene_depth_tex, base, 0);
    let d10 = textureLoad(scene_depth_tex, vec2<i32>(next.x, base.y), 0);
    let d01 = textureLoad(scene_depth_tex, vec2<i32>(base.x, next.y), 0);
    let d11 = textureLoad(scene_depth_tex, next, 0);
    // Reverse-Z: the nearest surface has the largest depth; cleared sky is 0.
    let depth = max(max(d00, d10), max(d01, d11));

    let sky_gap = min(min(d00, d10), min(d01, d11)) <= 1e-7;
    if depth <= 1e-7 || (sky_gap && cloud_surface_below_deck(depth, dir, cloud_base)) {
        return 1e9;
    }

    // Recover view depth analytically, avoiding subtraction of two distant
    // world positions. The basis w components carry projection coefficients.
    let view_depth = cam.ray_up.w / max(depth + cam.ray_right.w, 1e-8);
    let distance = view_depth / max(dot(dir, cam.camera_forward.xyz), 1e-4);
    if thin_far_occluder(base, next, distance) { return 1e9; }
    return distance;
}

// How far a planet's surface falls below the flat cloud frame at `xz`; zero without a globe.
fn cloud_planet_drop(xz: vec2<f32>) -> f32 {
    if cam.planet[0].x <= 0.0 || cam.planet[0].w < -0.5 {
        return 0.0;
    }
    let h = xz - cam.camera_pos.xz;
    return dot(h, h) / (2.0 * cam.planet[0].x);
}

// A march point in the deck's frame: the deck curves down with the planet, so the point rises.
fn cloud_bent(ro: vec3<f32>, rd: vec3<f32>, t: f32) -> vec3<f32> {
    let p = ro + rd * t;
    let radius = cam.planet[0].x;
    if radius <= 0.0 || cam.planet[0].w < -0.5 { return p; }
    let radial = vec3<f32>(ro.x - cam.camera_pos.x + rd.x * t,
        radius + p.y, ro.z - cam.camera_pos.z + rd.z * t);
    return vec3<f32>(p.x, length(radial) - radius, p.z);
}

// Tangent of the bent ray at `t`, for local slab tests in the deck's frame.
fn cloud_bent_dir(ro: vec3<f32>, rd: vec3<f32>, t: f32) -> vec3<f32> {
    if cam.planet[0].x <= 0.0 || cam.planet[0].w < -0.5 {
        return rd;
    }
    let radial = (ro - vec3<f32>(cam.camera_pos.x, -cam.planet[0].x, cam.camera_pos.z)) + rd * t;
    return vec3<f32>(rd.x, dot(radial, rd) / max(length(radial), 1.0), rd.z);
}

// Clip the march against the same curved roof used by the density samples.
// For a tangent ray inside the volume, the flat slab spans the entire view
// distance. Spending the step budget on that span undersamples nearby clouds.
fn cloud_roof_interval(ro: vec3<f32>, rd: vec3<f32>, roof: f32) -> vec2<f32> {
    let radius = cam.planet[0].x;
    if radius <= 0.0 || cam.planet[0].w < -0.5 {
        return vec2<f32>(-1e9, 1e9);
    }
    let radial = ro - vec3<f32>(cam.camera_pos.x, -radius, cam.camera_pos.z);
    let tca = -dot(radial, rd);
    let impact = length(radial + tca * rd);
    let shell = radius + roof;
    if impact >= shell { return vec2<f32>(1e9, -1e9); }
    let half_chord = sqrt((shell - impact) * (shell + impact));
    return vec2<f32>(tca - half_chord, tca + half_chord);
}

fn slab_intersection(ro: vec3<f32>, rd: vec3<f32>, y0: f32, y1: f32) -> vec2<f32> {
    if abs(rd.y) < 1e-5 {
        if ro.y >= y0 && ro.y <= y1 {
            return vec2<f32>(-1e9, 1e9);
        }
        return vec2<f32>(1e9, -1e9);
    }
    let t0 = (y0 - ro.y) / rd.y;
    let t1 = (y1 - ro.y) / rd.y;
    return vec2<f32>(min(t0, t1), max(t0, t1));
}

// ============================================================
// TRUE WORLD-SPACE RAY ORIGIN
// Computes the slab-entry point for this ray, making clouds a
// real volumetric object in world space rather than a billboard.
// ============================================================

struct LayerRayOrigin {
    origin : vec3<f32>,
    valid  : bool,
};

fn compute_layer_ray_origin(
    cam_pos : vec3<f32>,
    ray_dir : vec3<f32>,
    base_y  : f32,
    top_y   : f32,
) -> LayerRayOrigin {
    var result: LayerRayOrigin;

    // Camera inside the slab: start at camera position.
    if cam_pos.y >= base_y && cam_pos.y <= top_y {
        result.origin = cam_pos;
        result.valid  = true;
        return result;
    }

    // Horizontal ray: never enters a horizontal slab.
    if abs(ray_dir.y) < 1e-5 {
        result.origin = cam_pos;
        result.valid  = false;
        return result;
    }

    let t0 = (base_y - cam_pos.y) / ray_dir.y;
    let t1 = (top_y  - cam_pos.y) / ray_dir.y;
    let t_enter = min(t0, t1);
    let t_exit  = max(t0, t1);

    // Ray travels away from the slab.
    if t_exit <= 0.0 {
        result.origin = cam_pos;
        result.valid  = false;
        return result;
    }

    let t_clamped = max(t_enter, 0.0);
    result.origin = cam_pos + ray_dir * t_clamped;
    result.valid  = true;
    return result;
}

fn remap01(x: f32, lo: f32, hi: f32) -> f32 {
    return saturate1((x - lo) / max(hi - lo, 1e-4));
}

// Schneider 2015 erosion remap: shifts the density range so that detail noise
// carves into cloud edges while preserving the gradient slope at the surface.
fn erode_remap(base: f32, detail_threshold: f32) -> f32 {
    return saturate1((base - detail_threshold) / max(1.0 - detail_threshold, 1e-5));
}

// ---- Phase functions ----

fn hg_denom(cos_theta: f32, g: f32) -> f32 {
    let g2 = g * g;
    let d  = max(1.0 + g2 - 2.0 * g * cos_theta, 1e-3);
    return pow(d, 1.5);
}

fn hg_phase(cos_theta: f32, g: f32) -> f32 {
    let g2 = g * g;
    return (1.0 - g2) / (12.5663706 * hg_denom(cos_theta, g));
}

fn cs_phase(cos_theta: f32, g: f32) -> f32 {
    let g2 = g * g;
    let num = 3.0 * (1.0 - g2) * (1.0 + cos_theta * cos_theta);
    let den = 2.0 * (2.0 + g2) * 12.5663706 * hg_denom(cos_theta, g);
    return num / max(den, 1e-6);
}

// Water droplet phase: forward scatter, backward lobe, broad diffuse, silver lining peak.
fn cloud_phase(cos_theta: f32, forward_g: f32, silver: f32) -> f32 {
    let forward  = cs_phase(cos_theta, clamp(forward_g, 0.55, 0.80));
    let backward = hg_phase(cos_theta, -0.3);
    let broad    = cs_phase(cos_theta, 0.10);
    // g 0.97 peaked near 170 within a degree of the sun: every thin edge that
    // crossed the disc became a white needle. 0.90 keeps a lining, not a smear.
    let silver_peak = hg_phase(cos_theta, 0.90) * silver * 0.06;
    return mix(mix(forward, broad, 0.25), backward, 0.12) + silver_peak;
}

// Four scattering orders from one optical depth (Hillaire / Frostbite).
// The phase is constant along a view ray, so this is evaluated once. Each
// sample then spends four exponentials of the light depth it already has.
// Order 0 is the sun-colored rim. Later orders reach deeper, lose direction,
// and drift toward white, which is the luminous core behind a bright edge.
fn scatter_order_phase(mu: f32, g: f32, silver: f32, sun_elev: f32, ice: bool) -> vec4<f32> {
    let primary = select(
        cloud_phase(mu, g, silver),
        cirrus_phase(mu, sun_elev),
        ice,
    );
    let ms = select(1.0, 0.35, ice);
    let g_soft = clamp(g, 0.40, 0.85) * 0.40;
    return vec4<f32>(
        primary,
        (hg_phase(mu, g_soft) * 0.30 + 0.012) * ms,
        (hg_phase(mu, g_soft * 0.30) * 0.12 + 0.010) * ms,
        // Fourth slot stands for every higher order. Those orders are nearly
        // isotropic (1/4pi ~ 0.08), which is why a thick cloud's sunlit face
        // reads as a bright diffuse body. 0.008 left side- and back-lit
        // clouds lit almost only by the sky, dull brown at sunset.
        0.090 * ms,
    );
}

// Ice-crystal phase for cirrus: strong forward diffraction + 22° halo ring.
fn cirrus_phase(cos_theta: f32, sun_elevation: f32) -> f32 {
    // Ice diffraction is narrower than water forward scatter, but g 0.96
    // (peak ~70x the water lobe's scale at the sun) turned a faint, low-alpha
    // wisp into a flat white streak across the disc at reduced resolution.
    let fwd   = cs_phase(cos_theta, 0.86) * 0.72;
    let broad = cs_phase(cos_theta, 0.40) * 0.20;
    let halo_elev_weight = saturate1(1.0 - abs(sun_elevation) * 1.8);
    let halo  = exp(-pow((cos_theta - 0.9272) / 0.040, 2.0)) * 0.08 * halo_elev_weight;
    return fwd + broad + halo;
}

// Physically accurate cloud vertical density profiles.
// All profiles parameterised on h ∈ [0,1] where 0=base, 1=top.
//
// Key physical principles:
//   - Cumulus base is SHARP (thermodynamic LCL boundary) — rapid onset
//   - Cumulus top has an EXPONENTIAL dome — not a flat cut-off
//   - Density peak is at ~25–35% of cloud height, not 50%
//   - Stratus: thin symmetric sheet with extremely sharp base
//   - CB: sharp base, tall tower, sparse glaciated anvil cap at top

fn density_height_profile(y: f32, base_y: f32, top_y: f32,
                           bottom_soft: f32, top_soft: f32) -> f32 {
    let h      = remap01(y, base_y, top_y);
    let bottom = smoothstep(0.0, bottom_soft, h);
    let top    = 1.0 - smoothstep(1.0 - top_soft, 1.0, h);
    return bottom * top;
}

fn stratus_profile(h: f32) -> f32 {
    // Thin symmetric sheet: extremely sharp base (stable thermodynamic
    // inversion lifts condensation abruptly), gradual fibrous top fade.
    // Peak at h=0.30, uniform density through the middle.
    let base = smoothstep(0.0, 0.04, h);
    let top  = 1.0 - smoothstep(0.58, 0.90, h);
    return base * top * 0.90;
}

fn stratocumulus_profile(h: f32) -> f32 {
    // Flat-based (sharp LCL boundary), turreted rounded tops.
    // Density concentrated in the lower third with a smooth exponential dome.
    let base      = smoothstep(0.0, 0.06, h);
    // Density peak at h=0.25, exponential decay toward top
    let peak      = exp(-max(h - 0.25, 0.0) * 5.0);
    // Smooth top boundary — the cells look rounded, not flat-topped
    let top_clamp = 1.0 - smoothstep(0.78, 1.0, h);
    return base * peak * top_clamp;
}

fn cumulus_profile(h: f32) -> f32 {
    // Preserve condensate through the rising turret. Shape-dependent coverage
    // below supplies rounded tops; an exponential height fade flattened them.
    let base = smoothstep(0.0, 0.055, h);
    let core = mix(0.78, 1.0, smoothstep(0.06, 0.28, h));
    return base * core * (1.0 - smoothstep(0.68, 1.0, h));
}

fn cumulonimbus_profile(h: f32) -> f32 {
    // Tall violent tower:
    //   - Extremely sharp base (powerful surface convergence / cold front lifting)
    //   - Near-uniform density through the tower — updrafts maintain a thick core
    //   - At h>0.70: tower density decreases as air overshoots and spreads
    //   - Glaciated anvil at top: secondary density pulse, reduced because ice
    //     crystals have lower mass density than liquid droplets below
    let base      = smoothstep(0.0, 0.03, h);      // sharp convective base
    // Main tower: uniform dense core with slight increase at h=0.40 (max updraft)
    let tower_peak = 1.0 + smoothstep(0.20, 0.42, h) * 0.15;
    let tower_top  = 1.0 - smoothstep(0.68, 0.84, h);
    let tower      = tower_peak * tower_top;
    // Glaciated anvil: ice crystal plume spreads above the overshooting top.
    // Second pulse: weaker and more wispy than the liquid tower below.
    let anvil_rise = smoothstep(0.80, 0.88, h);
    let anvil_fade = 1.0 - smoothstep(0.92, 1.0, h);
    let anvil      = anvil_rise * anvil_fade * 0.48;
    return base * (tower + anvil);
}

fn cloud_type_height_gradient(h: f32, cloud_type: f32) -> f32 {
    // t * 3.0: idx maxes at 2 (for t<1.0), so idx+1 is always in-bounds [0,3].
    // Profiles: 0=stratus, 1=stratocumulus, 2=cumulus, 3=cumulonimbus.
    let t   = saturate1(cloud_type) * 3.0;
    let idx = min(u32(floor(t)), 2u);
    let f   = t - f32(idx);
    let profiles = array<f32, 4>(
        stratus_profile(h),
        stratocumulus_profile(h),
        cumulus_profile(h),
        cumulonimbus_profile(h),
    );
    return mix(profiles[idx], profiles[idx + 1u], f);
}

// ============================================================
// DENSITY SAMPLERS
// Accept pre-sampled CellWeather — call weather_at_world once
// before the march loop and pass it to each sample call.
// Slab bounds are enforced by the march loop (not checked here).
// ============================================================

fn sample_low_density(
    p                  : vec3<f32>,
    base_y             : f32,
    top_y              : f32,
    eff_y              : f32,
    dist_fade          : f32,
    dist_t             : f32,
    grazing_f          : f32,
    shadow_lod         : bool,
    sample_footprint_m : f32,
    weather            : CellWeather,
) -> f32 {
    return photographic_low_density(vec3<f32>(p.x, eff_y, p.z), base_y, top_y,
        sample_footprint_m, weather, shadow_lod);
}

fn sample_cirrus_density(
    p                  : vec3<f32>,
    base_y             : f32,
    top_y              : f32,
    eff_y              : f32,
    world_footprint_m  : f32,
    weather            : CellWeather,
) -> f32 {
    let horizontal_scale = cloud_horizontal_scale() * cloud_size_ratio(light.weather_globals[2].x);
    let sample_footprint_m = world_footprint_m / horizontal_scale;
    let cirrus_amt = weather.high_amount;
    if cirrus_amt <= 0.001 { return 0.0; }

    // Every cirrus form uses this same amount. Skip the noise and flow
    // lookups only when the authored bank or height profile is fully zero.
    let height_shape = density_height_profile(eff_y, base_y, top_y, 0.08, 0.05);
    let ice_bank = smoothstep(0.46, 0.82, weather.coverage)
        * smoothstep(0.48, 0.82, cirrus_amt);
    let effective_cirrus_amt = cirrus_amt * height_shape * ice_bank;
    if effective_cirrus_amt == 0.0 { return 0.0; }

    let wind = safe_normalize2(light.weather_globals[0].zw, vec2<f32>(0.96, -0.12));
    let side = vec2<f32>(-wind.y, wind.x);
    let time = light.weather_globals[0].x;
    let wspd = max(light.weather_globals[0].y, 0.0);

    let advected_xz = (p.xz + wind * time * wspd * 12.0
        * CLOUD_ADVECTION_SPEED_SCALE + cloud_flow_warp(p.xz, 0.5, LAYER_HIGH).xy) / horizontal_scale;

    // Compress the along-wind domain, so fibers stretch ALONG the wind.
    let along_wind  = dot(advected_xz, wind);
    let perp_wind   = dot(advected_xz, side);
    // Long fibres fan out from the zenith under perspective and read as a
    // zoom blur. Shorter, patchier mares' tails keep the wind direction
    // without drawing radial streaks across the whole dome.
    let fallstreak = sin(perp_wind * 0.004 + along_wind * 0.0008) * 18.0;
    let stretched_xz = (along_wind * 0.65 + fallstreak) * wind + perp_wind * side;

    let h_frac = remap01(eff_y, base_y, top_y);

    let lod_shape  = clamp(log2(max(sample_footprint_m * 0.00060 * SHAPE_TEX_SIZE,  1.0)), 0.0, 7.0);

    // Large-scale fiber shape on the anisotropic domain.
    // Very compressed Y to keep the sheet extremely thin.
    let s1 = sample_shape_global(
        stretched_xz,
        h_frac * 60.0 + time * wspd * 0.025,
        0.00045,
        0.040,
        max(1.0, lod_shape)
    ).r;

    // Fine-scale fiber at a higher frequency, offset to break repetition.
    let s2 = sample_shape_global(
        stretched_xz + vec2<f32>(83.0, -47.0),
        h_frac * 90.0 + time * wspd * 0.032,
        0.0018,
        0.080,
        max(0.5, lod_shape)
    ).r;

    let fine_keep = 1.0 - smoothstep(14.0, 36.0, sample_footprint_m);
    var fine_fiber = 0.5;
    if fine_keep > 0.0 {
        let lod_detail = clamp(log2(max(sample_footprint_m * 0.0018 * DETAIL_TEX_SIZE, 1.0)), 0.0, 6.0);
        let detail_tex = sample_detail_global(stretched_xz, h_frac * 120.0, 0.0015, 0.13, lod_detail);
        let detail_fbm = detail_tex.r * 0.625 + detail_tex.g * 0.25 + detail_tex.b * 0.125;
        let curl_str = detail_tex.a * 2.0 - 1.0;
        let s3 = saturate1(detail_fbm - curl_str * 0.15);
        fine_fiber = mix(0.5, s3, fine_keep);
    }

    let density_ctl  = mix(0.45, 1.35, authored_cloud_density());
    let fiber        = s1 * 0.72 + s2 * 0.20 + fine_fiber * 0.08;
    let thresh = mix(0.46, 0.24, cirrus_amt);
    // Break the fibres into mares' tails of different lengths instead of one
    // continuous sheet across the dome.
    let tail = weather_bank_noise(vec2<f32>(along_wind * 0.00055, perp_wind * 0.0016));

    let fibres = smoothstep(thresh, thresh + 0.16, fiber) * effective_cirrus_amt * density_ctl * 0.18
        * smoothstep(0.32, 0.68, tail * 0.85 + fiber * 0.15);
    let forms = cirrus_form_weights(advected_xz);
    var grain = 0.0;
    if forms.y > 0.01 {
        grain = cirrocumulus_grain(along_wind, perp_wind, sample_footprint_m)
            * effective_cirrus_amt * density_ctl * 0.20 * smoothstep(0.30, 0.60, tail);
    }
    let veil = (0.55 + 0.45 * s1) * effective_cirrus_amt * density_ctl * 0.075;
    return fibres * forms.x + grain * forms.y + veil * forms.z;
}

fn sample_mid_density(
    p                  : vec3<f32>,
    base_y             : f32,
    top_y              : f32,
    eff_y              : f32,
    world_footprint_m  : f32,
    weather            : CellWeather,
) -> f32 {
    let horizontal_scale = cloud_horizontal_scale() * cloud_size_ratio(light.weather_globals[2].x);
    let sample_footprint_m = world_footprint_m / horizontal_scale;
    let wind = safe_normalize2(light.weather_globals[0].zw, vec2<f32>(0.9, -0.4));
    let side = vec2<f32>(-wind.y, wind.x);
    let time = light.weather_globals[0].x;
    let wspd = max(light.weather_globals[0].y, 0.0) * 0.7;

    let ac_bias = authored_altocumulus() * (0.45 + weather.convection * 0.55)
                + weather.convection * 0.20;
    let as_bias = authored_altostratus() * (0.55 + weather.humidity * 0.45)
                + (1.0 - weather.convection) * 0.10;
    let mid_bias_sum = max(ac_bias + as_bias, 1e-4);
    // Fair-weather middle cloud is a secondary layer: a few broad flocks,
    // not a second busy ceiling behind every low cloud. Storm decks retain
    // their authored water content. View and light rays share this sampler.
    let mid_weight = mix(0.12, 1.0, smoothstep(0.65, 0.95, weather.coverage));
    let ac_amt = weather.mid_amount * ac_bias / mid_bias_sum * mid_weight;
    let as_amt = weather.mid_amount * as_bias / mid_bias_sum * mid_weight;
    if ac_amt + as_amt <= 0.001 { return 0.0; }

    let advected_xz = (p.xz + wind * time * wspd * 9.5
        * CLOUD_ADVECTION_SPEED_SCALE + cloud_flow_warp(p.xz, 0.5, LAYER_MID).xy) / horizontal_scale;

    let mid_lod = clamp(
        log2(max(sample_footprint_m * 0.0007 * SHAPE_TEX_SIZE, 1.0)),
        0.0, 7.0
    );

    let billow = sample_shape_global(
        advected_xz,
        eff_y + time * wspd * 0.018,
        0.00070,
        0.0014,
        max(0.5, mid_lod)
    ).r;

    let cell = sample_shape_global(
        advected_xz + vec2<f32>(180.0, -90.0),
        eff_y + time * wspd * 0.024,
        0.0010,
        0.0022,
        max(0.5, mid_lod)
    ).g;

    let h = remap01(eff_y, base_y, top_y);

    let density_ctl = mix(0.35, 1.40, authored_cloud_density());
    let height_ac = smoothstep(0.0, 0.12, h) * (1.0 - smoothstep(0.72, 1.0, h));
    let effective_ac_amt = ac_amt * height_ac;
    let ac_base   = billow * 0.55 + cell * 0.45;
    let ac_thresh = mix(0.42, 0.24, ac_amt) + smoothstep(0.40, 1.0, h) * 0.14;
    var ac_body = smoothstep(ac_thresh, ac_thresh + 0.13, ac_base);
    // Two clump scales, so altocumulus arrives as flocks of different sizes
    // with clear sky between them instead of one repeating texture.
    let flock = weather_bank_noise(advected_xz / mix(1700.0, 900.0, weather.convection));
    let morsel = weather_bank_noise(advected_xz / 380.0 + vec2<f32>(9.2, -4.4));
    let flock_mask = smoothstep(0.38, 0.70, flock * 0.85 + morsel * 0.15 + ac_amt * 0.20);
    ac_body *= flock_mask;

    let fine_keep = 1.0 - smoothstep(10.0, 28.0, sample_footprint_m);
    if ac_body > 0.001 && fine_keep > 0.01 {
        let detail_tex = sample_detail_global(
            advected_xz,
            eff_y,
            0.0028,
            0.0028,
            mid_lod
        );
        let detail_fbm = detail_tex.r * 0.625 + detail_tex.g * 0.25 + detail_tex.b * 0.125;
        ac_body = erode_remap(ac_body, detail_fbm * 0.17 * fine_keep);
    }
    // Erode shape before applying the amount. Eroding the small final density
    // deleted every delicate patch in a low-coverage evening sky.
    let ac_density = ac_body * effective_ac_amt * density_ctl;

    let sheet_a = sample_shape_global(
        advected_xz,
        eff_y,
        0.00035,
        0.0010,
        max(2.0, mid_lod)
    ).r;
    let sheet_b = sample_shape_global(
        advected_xz + vec2<f32>(600.0, -370.0),
        eff_y * 0.55,
        0.00020,
        0.00055,
        max(2.5, mid_lod + 0.5)
    ).r;
    let sheet = saturate1(sheet_a * 0.35 + sheet_b * 0.65);
    let height_as  = smoothstep(0.0, 0.08, h) * (1.0 - smoothstep(0.88, 1.0, h));
    let effective_as_amt = as_amt * height_as;
    let veil = smoothstep(0.12, 0.42, sheet);
    // Streaks of uneven length. A flat veil painted the whole sky the same pink.
    let streak = weather_bank_noise(advected_xz / vec2<f32>(1700.0, 360.0));
    let as_density = veil * effective_as_amt * density_ctl * 1.05
        * mix(0.25, 1.0, smoothstep(0.16, 0.72, streak));

    let lens = lenticular_density(p.xz, wind, h, weather.convection, weather.humidity)
        * weather.mid_amount * density_ctl * 0.9;
    return max(max(ac_density, as_density), lens);
}

fn sample_mid_density_shadow(
    p: vec3<f32>,
    base_y: f32,
    top_y: f32,
    eff_y: f32,
    weather: CellWeather,
) -> f32 {
    return sample_mid_density(p, base_y, top_y, eff_y, 24.0, weather);
}

fn shadow_field_at_world(world_xz: vec2<f32>) -> vec4<f32> {
    let uv0 = weather_uv(world_xz, 0);
    let w0 = weather_level_weight(uv0, 0);
    if w0 == 1.0 {
        return sample_weather_bilinear(cloud_shadow_tex, uv0, 0);
    }
    let uv1 = weather_uv(world_xz, 1);
    let w1 = weather_level_weight(uv1, 1) * (1.0 - w0);
    let w2 = max(1.0 - w0 - w1, 0.0);
    var field = vec4<f32>(0.0);
    if w0 > 0.0 {
        field += sample_weather_bilinear(cloud_shadow_tex, uv0, 0) * w0;
    }
    if w1 > 0.0 {
        field += sample_weather_bilinear(cloud_shadow_tex, uv1, 1) * w1;
    }
    if w2 > 0.0 {
        field += sample_weather_bilinear(cloud_shadow_tex, weather_uv(world_xz, 2), 2) * w2;
    }
    return field;
}

fn layer_wind_advection_offset(layer_id: i32) -> vec2<f32> {
    let wind = safe_normalize2(light.weather_globals[0].zw, vec2<f32>(0.9, -0.4));
    let time = light.weather_globals[0].x;
    let wind_spd = max(light.weather_globals[0].y, 0.0);
    // Must match actual density sampler multipliers including per-layer speed
    // factors. The helper applies the shared speed scale to all of them.
    return wind * time * wind_spd * cloud_layer_speed_mult(layer_id);
}

fn macro_shadow_optical_depth(world_xz: vec2<f32>, layer_id: i32) -> f32 {
    let shadow = shadow_field_at_world(world_xz);
    return select(
        select(shadow.x + shadow.w * 0.12, shadow.y + shadow.w * 0.08, layer_id == 1),
        shadow.z + shadow.w * 0.04,
        layer_id == 2,
    );
}

struct ShadowTapContext {
    weather: CellWeather,
    aabb: CellAABB,
    valid: bool,
};

fn sample_shadow_tap_context(world_pos: vec3<f32>, layer_id: i32) -> ShadowTapContext {
    var ctx: ShadowTapContext;
    let weather = weather_at_world(world_pos.xz + layer_wind_advection_offset(layer_id));
    let aabb = cell_aabb_for_layer(weather, layer_id);
    ctx.weather = weather;
    ctx.aabb = aabb;
    ctx.valid = cell_aabb_valid(aabb) && world_pos.y >= aabb.y_min && world_pos.y <= aabb.y_max;
    return ctx;
}

// ============================================================
// MAIN RAY MARCH — FLAT SLAB MARCH WITH ADAPTIVE AABB CULLING
//
// Marches directly through the global layer slab (no DDA).
// At each step, weather is sampled at the exact step position
// and used to compute a per-step vertical AABB. Steps outside
// any cloud AABB are skipped cheaply. This produces seamless
// coverage — no cell-boundary artifacts anywhere.
//
// Empty-space skipping: an invalid AABB jumps ahead. A midpoint probe
// keeps the jump from clearing a cloud that starts inside the interval.
// In-cloud steps stay on the fine spacing and get any iterations the
// empty air did not spend.
// ============================================================

// Layer ID constants for selecting the correct per-step AABB.
const LAYER_LOW  : i32 = 0;
const LAYER_MID  : i32 = 1;
const LAYER_HIGH : i32 = 2;

fn cell_aabb_for_layer(w: CellWeather, layer_id: i32) -> CellAABB {
    if layer_id == LAYER_MID {
        return cell_mid_aabb(w);
    } else if layer_id == LAYER_HIGH {
        return cell_high_aabb(w);
    }
    return cell_low_aabb(w);
}

// View quadrature and its light integral query the same procedural medium.
// Keep that large evaluator at ONE call site, rather than expanding the cell
// loops separately into the view and shadow paths. Query locations, footprints
// and integration weights are the same as the separate integrals.
fn sample_segment_medium(
    p: vec3<f32>, ray_dir: vec3<f32>, layer_id: i32, footprint: f32,
    wind_offset: vec2<f32>, step_weather: CellWeather, step_bounds: CellAABB,
    ray_origin: vec3<f32>, segment_start: f32, segment_length: f32, center: f32,
    quadrature: f32, light_dir: vec3<f32>, layer_thickness: f32,
    trace_shadow: bool, dist_fade: f32, extinction: f32, layer_bounds: vec2<f32>,
    light_jitter: f32,
) -> vec3<f32> {
    let view_taps = select(1, 2, quadrature > 0.0);
    // A fourth tap halves the largest cubic segment, and the per-pixel jitter
    // below moves each tap inside its segment so the remaining step edges
    // turn into fine noise instead of coherent slabs.
    let light_taps = select(4, 2, layer_id == LAYER_HIGH);
    let query_count = view_taps + select(0, light_taps, trace_shadow);
    let sigma = select(select(0.022, 0.016, layer_id == LAYER_MID), 0.010, layer_id == LAYER_HIGH);
    var density_first = 0.0;
    var density_second = 0.0;
    var optical_depth = 0.0;
    var reach = 0.0;
    var alpha = -1.0;
    for (var query = 0; query < query_count; query += 1) {
        let shadow_query = query >= view_taps;
        var q = p;
        var weather = step_weather;
        var local_bounds = step_bounds;
        var sample_footprint = footprint;
        var shadow_segment = 0.0;
        if !shadow_query {
            if quadrature > 0.0 {
                // Both taps stay on the curved ray. Ramp the second weight
                // and spacing together so the weighted centroid never shifts.
                let separation = mix(0.28, 0.57735, quadrature);
                let offset = center + (select(0.0, 1.0, query == 1) - 0.5 * quadrature) * separation;
                q = cloud_bent(ray_origin, ray_dir, segment_start + segment_length * offset);
                weather = weather_at_world(q.xz + wind_offset);
                local_bounds = cell_aabb_for_layer(weather, layer_id);
            }
            if !cell_aabb_valid(local_bounds) || q.y < local_bounds.y_min || q.y > local_bounds.y_max {
                continue;
            }
        } else {
            if query == view_taps {
                let density = mix(density_first, density_second, quadrature * 0.5) * dist_fade;
                if density <= 0.0005 { break; }
                alpha = 1.0 - exp(-density * extinction * segment_length);
                if alpha <= 0.0002 { break; }
                let exit_distance = max(slab_intersection(p, light_dir, layer_bounds.x, layer_bounds.y).y, 0.0);
                reach = min(exit_distance, clamp(layer_thickness * 3.0, 60.0,
                select(900.0, 450.0, layer_id == LAYER_LOW)));
                if reach <= 0.0 { break; }
            }
            let tap_index = query - view_taps;
            let u0 = f32(tap_index) / f32(light_taps);
            let u1 = f32(tap_index + 1) / f32(light_taps);
            // Cubic spacing: a 100 m first segment (quadratic) gave even a
            // sun-facing surface an optical depth near 2, so no face was lit
            // more than its shade side. The first segment is now about 4%.
            let start_t = u0 * u0 * u0 * reach;
            let end_t = u1 * u1 * u1 * reach;
            // Stratified sample position: fraction in (0.1, 0.9) of the segment,
            // decorrelated per tap with a golden-ratio step.
            let jit = 0.5 + (fract(light_jitter + f32(tap_index) * 0.754877666) - 0.5) * 0.8;
            let tap = sample_shadow_tap_context(p + light_dir * mix(start_t, end_t, jit), layer_id);
            if !cell_aabb_valid(tap.aabb) { continue; }
            let hit = slab_intersection(p, light_dir, tap.aabb.y_min, tap.aabb.y_max);
            let start = max(start_t, hit.x);
            let end = min(end_t, hit.y);
            shadow_segment = max(end - start, 0.0);
            if shadow_segment <= 0.0 { continue; }
            q = p + light_dir * mix(start, end, jit);
            weather = tap.weather;
            local_bounds = tap.aabb;
            sample_footprint = max(footprint, shadow_segment * 0.5);
            // The 24 m floor blurred mid-deck detail out of its own shadow,
            // leaving flat slabs. Mid keeps a smaller floor; cirrus is smooth.
            if layer_id == LAYER_MID { sample_footprint = max(sample_footprint, 10.0); }
            else if layer_id == LAYER_HIGH { sample_footprint = max(sample_footprint, 24.0); }
        }
        var density: f32;
        if layer_id == LAYER_HIGH {
            density = sample_cirrus_density(q, local_bounds.y_min, local_bounds.y_max, q.y, sample_footprint, weather);
        } else if layer_id == LAYER_MID {
            density = sample_mid_density(q, local_bounds.y_min, local_bounds.y_max, q.y, sample_footprint, weather);
        } else {
            density = sample_low_density(q, local_bounds.y_min, local_bounds.y_max, q.y,
                1.0, 0.0, 0.0, shadow_query, sample_footprint, weather);
        }
        if shadow_query { optical_depth += density * shadow_segment * sigma; }
        else if query == 0 { density_first = density; }
        else { density_second = density; }
    }
    return vec3<f32>(mix(density_first, density_second, quadrature * 0.5), optical_depth, alpha);
}

// Sun reaching a cloud at twilight, with its luminance lifted toward 0.30.
// Transmittance a few degrees up leaves the lit face no brighter than the
// lilac sky fill, and the two mixed to brown. A photographed sunset cloud
// glows well above the sky behind it. The hue stays physical, and the lift
// ends once the cloud itself is in the earth's shadow.
fn cloud_twilight_sun(sun_height: f32, altitude_m: f32) -> vec3<f32> {
    let sun = photographic_cloud_sun(sun_height, altitude_m);
    let local_sun = sun_height + atmosphere_horizon_dip(altitude_m);
    let lit = smoothstep(-0.03, 0.02, local_sun);
    let storm = saturate1(light.weather_clip_summaries[0].z);
    let w = photographic_twilight(sun_height) * lit * (1.0 - storm);
    let l = dot(sun, vec3<f32>(0.2126, 0.7152, 0.0722));
    let lifted = mix(l, max(l, 0.30), w);
    return sun * (lifted / max(l, 1e-4));
}

fn march_layer_core(
    ray_origin      : vec3<f32>,
    ray_dir         : vec3<f32>,
    cam_dist_offset : f32,
    sun_dir         : vec3<f32>,
    moon_dir     : vec3<f32>,
    frag_coord   : vec2<f32>,
    base_y       : f32,
    top_y        : f32,
    max_dist     : f32,
    extinction   : f32,
    ambient_gain : f32,
    forward_g    : f32,
    cirrus_layer : bool,
    mid_layer    : bool,
    cirrus_transmittance_atten : f32,
    cone_spread  : f32,
    frame_sky    : CloudHemisphere,
) -> CloudSample {
    // ---- Coarse early-out using global envelope ----
    // When the camera is inside the slab, slab_intersection returns (1e9, -1e9) for
    // near-horizontal rays. Bypass the global envelope check in that case.
    // On a planet the deck falls away, so the flat envelope reaches down to its lowest point in range.
    let env_base = base_y - cloud_planet_drop(cam.camera_pos.xz + vec2<f32>(cam_dist_offset + max_dist, 0.0));
    let env_slab  = slab_intersection(ray_origin, ray_dir, env_base, top_y);
    let roof = cloud_roof_interval(ray_origin, ray_dir, top_y);
    let env_enter = max(max(env_slab.x, roof.x), 0.0);
    let env_exit = min(min(env_slab.y, roof.y), max_dist);
    if env_exit <= env_enter {
        return CloudSample(vec3<f32>(0.0), 1.0, vec4<f32>(0.0), 0.0);
    }
    
    // ---- Layer ID for per-cell AABB dispatch ----
    var layer_id = LAYER_LOW;
    if mid_layer    { layer_id = LAYER_MID; }
    if cirrus_layer { layer_id = LAYER_HIGH; }

    if cirrus_layer && authored_cirrus() * authored_cloud_density() <= 0.001 {
        return CloudSample(vec3<f32>(0.0), 1.0, vec4<f32>(0.0), 0.0);
    }
    if mid_layer && max(authored_altocumulus(), authored_altostratus()) * authored_cloud_density() <= 0.001 {
        return CloudSample(vec3<f32>(0.0), 1.0, vec4<f32>(0.0), 0.0);
    }

    // ---- Pre-compute frame constants (shared across all cells) ----
    let grazing_f  = 1.0 - saturate1(abs(ray_dir.y) * 2.5);
    // Distant intervals use a small, frame-stable blue-noise shift to break
    // up coherent bands. Nearby intervals use deterministic quadrature.
    let noise_size = vec2<i32>(textureDimensions(blue_noise_tex));
    let noise_pixel = vec2<i32>(frag_coord) % noise_size;
    let phase = textureLoad(blue_noise_tex, noise_pixel, 0).r;
    // A separate low-discrepancy phase for each segment prevents the same
    // quadrature lattice from drawing coherent stripes through distant decks.

    let wind     = safe_normalize2(light.weather_globals[0].zw, vec2<f32>(0.9, -0.4));
    let time     = light.weather_globals[0].x;
    let wind_spd = max(light.weather_globals[0].y, 0.0);
    // Match density sampler wind multipliers through the shared helper.
    let wx_mult  = cloud_layer_speed_mult(select(select(0, 1, mid_layer), 2, cirrus_layer));
    let wx_offset_march = wind * time * wind_spd * wx_mult;

    let daylight = saturate1(light.sun_color_daylight.w);
    let night    = 1.0 - daylight;
    let silver   = saturate1(light.weather_globals[2].z);
    let bounds   = cloud_layer_bounds();

    let cos_theta_sun  = dot(ray_dir, sun_dir);
    let cos_theta_moon = dot(ray_dir, moon_dir);

    let phase_moon = cs_phase(cos_theta_moon, 0.45);
    // Phase depends only on the angle between the view and the sun, so the
    // four orders are shared by every sample on this ray.
    let sun_orders = scatter_order_phase(cos_theta_sun, forward_g, silver, sun_dir.y, cirrus_layer);

    // Interpolate bottom/top sunlight: raised turrets can remain peach-lit
    // after the low deck has entered the planet's shadow.
    let sun_trans_base = cloud_twilight_sun(sun_dir.y, base_y);
    let sun_trans_top = cloud_twilight_sun(sun_dir.y, top_y);
    let twilight_light = photographic_twilight(sun_dir.y);
    // The terrain sun is already dimmed by global cloud cover and daylight.
    // A cloud samples its own solar path and occluders; applying that dimmed
    // terrain value plus another daylight factor erased sunset illumination.
    let cloud_solar_irradiance = 5.5;
    let moon_light = light.moon_color_twilight.rgb * light.moon_dir_intensity.w * night;

    // Horizon elevation fade is constant per ray (only depends on ray_dir.y).
    // Pre-compute once here to avoid the smoothstep per step.
    let horizon_elev_fade_precomp = smoothstep(0.015, 0.070, abs(ray_dir.y));

    let shadow_dir = select(sun_dir, moon_dir, night > 0.7);
    // Undersides pick up the ground. Clear days bounce green, low sun bounces
    // warm earth, and a storm bounce goes dull so the deck does not glow.
    // Dusk earth stays only mildly warm: a saturated orange bounce under a
    // sky-lit base mixed to brown.
    let ground_tint = mix(vec3<f32>(0.30, 0.33, 0.25), vec3<f32>(0.46, 0.34, 0.24), twilight_light);
    let ground_tint_w = mix(ground_tint, vec3<f32>(0.16, 0.18, 0.17),
        saturate1(light.weather_clip_summaries[0].z));
    // Bounce needs a sunlit ground. A floor on the sun height kept warm
    // underlight on every cloud after sunset.
    let ground_base = vec3<f32>(dot(sun_trans_base, vec3<f32>(0.2126, 0.7152, 0.0722)))
                    * daylight * max(sun_dir.y, 0.0) * ground_tint_w * 0.62;

    // max_dist is measured from the slab entry, but density LOD and distance
    // fading use distances from the camera. Mixing those spaces made a raised
    // layer fade out sooner as the view approached the horizon.
    let camera_max_dist = cam_dist_offset + max_dist;
    // Clouds fade smoothly approaching the max draw distance.
    let fade_dist = max(
        max(light.fog_params.y * 1.2, cam.world_params.w * 1.0),
        camera_max_dist * 0.90
    );

    // The identical frame-uniform hemisphere samples arrive from the vertex
    // stage. Local depth, phase and all per-step lighting weights stay here.
    let sky_zenith_precomp = frame_sky.zenith;
    let sky_upper_precomp = frame_sky.upper;
    let sky_horizon_precomp = frame_sky.horizon;
    let sky_low_precomp = frame_sky.low;

    // ---- Accumulated march state ----
    var trans          = 1.0;
    var radiance       = vec3<f32>(0.0);
    var distance_moment = 0.0;
    var total_steps    = 0;             // steps taken (for debug step-count view)
    var debug_density_max = 0.0;
    var debug_any_aabb    = 0.0;
    var debug_shadow_max  = 0.0;
    var shadow_cache      = 0.0;
    var shadow_cache_ok   = false;
    var shadow_cache_step = -2;
    var shadow_cache_reused = false;

    // ---- Step budget: sufficient for the shorter march distances.
    let weak_gpu = (cam.scene_seed.w & 4u) != 0u;
    let lean = (cam.scene_seed.w & 8u) != 0u;
    var empty_run = 0;
    let low_steps = select(select(128, 96, lean), 56, weak_gpu);
    // Opt-in lean march trims the mid/cirrus budgets by a quarter, like the
    // low layer; `need` still spans the slab. Default budgets unchanged.
    let mid_steps = select(select(48, 36, lean), 20, weak_gpu);
    let high_steps = select(select(24, 18, lean), 12, weak_gpu);
    let base_step_budget = select(select(low_steps, mid_steps, mid_layer), high_steps, cirrus_layer);
    // Opt-in pacer step tier (bits 5-6): 0 keeps the fixed budget, 1 = 0.75x, 2 = 0.5x.
    let step_tier = (cam.scene_seed.w >> 5u) & 3u;
    let global_step_budget = select(select(base_step_budget, (base_step_budget * 3) / 4, step_tier == 1u),
        max(base_step_budget / 2, 1), step_tier >= 2u);

    // Fine spacing resolves cloud shape. A solid deck still uses `need` so the
    // march reaches the far side of the slab inside the same step budget.
    // Sample spacing must not change when the camera rotates.
    let layer_dt_max = select(select(8.0, 12.0, mid_layer), 14.0, cirrus_layer);
    let layer_dt_min = select(select(3.5, 5.0, mid_layer), 6.0, cirrus_layer);
    let fine_dt = mix(layer_dt_min, layer_dt_max, grazing_f);

    var march_t = env_enter;
    let powder_strength = mix(0.30, 0.62, smoothstep(0.04, 0.42, sun_dir.y));
    let low_sun = 1.0 - smoothstep(0.0, 0.24, sun_dir.y);
    let grazing_sun = 1.0 - smoothstep(0.0, 0.45, sun_dir.y);
    // Opt-in lean march stops at 96% of the fade distance, where the distance
    // fade is already below ~2%, skipping the near-invisible tail steps.
    let fade_cut = fade_dist * select(1.0, 0.96, lean);
    for (var i: i32 = 0; i < global_step_budget; i = i + 1) {
        if trans <= select(0.02, 0.07, lean) || march_t >= env_exit { break; }
        // The entire segment is beyond the distance fade. Avoid even the
        // weather/AABB lookup when no point on it can contribute.
        if cam_dist_offset + march_t >= fade_cut { break; }
        let steps_left = max(global_step_budget - i, 1);
        let need = (env_exit - march_t) / f32(steps_left);
        // A pixel spans several metres at range and the density LOD already
        // filters below that, so fine spacing far out buys no detail. Grow it
        // with distance from the camera (rotation invariant), up to 2.2x.
        // Default: low layer only; the mid and cirrus layers have short step
        // budgets and were not re-captured. The opt-in lean march also grows
        // their spacing (up to 2x) so far mid/cirrus columns cost fewer steps.
        let far_dt = 1.0 + select(select(1.2, 3.0, lean), select(0.0, 1.0, lean), mid_layer || cirrus_layer)
            * smoothstep(150.0, 1000.0, cam_dist_offset + march_t);
        // Opt-in lean march: once the view ray is mostly opaque, later samples
        // barely reach the pixel, so spacing widens (up to 1.6x) as trans falls.
        let opaque_dt = select(1.0, mix(1.6, 1.0, smoothstep(0.08, 0.3, trans)), lean);
        let dt = max(fine_dt * far_dt * opaque_dt, need);

        let segment_start = march_t;
        let segment_length = min(dt, env_exit - segment_start);
        // Close-by detail must stay stable against camera translation. Use
        // midpoint quadrature there and a bounded blue-noise shift at range.
        let sample_distance = cam_dist_offset + segment_start;
        let dither = smoothstep(140.0, 720.0, sample_distance);
        let center = 0.5 + dither * (fract(phase + f32(i) * 0.618033989) - 0.5) * 0.28;
        var t_cur = segment_start + segment_length * center;
        var p = cloud_bent(ray_origin, ray_dir, t_cur);

        // ---- PER-STEP: CONTINUOUS WEATHER + AABB ----
        // Weather sampled at the exact step position — no cell grid, no seams.
        let step_weather = weather_at_world(p.xz + wx_offset_march);
        let step_aabb    = cell_aabb_for_layer(step_weather, layer_id);

        if !cell_aabb_valid(step_aabb) {
            total_steps += 1;
            let dist_m = cam_dist_offset + segment_start;
            // Far jumps stay inside a small puff. A 48 m step cleared the
            // scraps the coarse lattice is no longer responsible for.
            empty_run += 1;
            let longer = lean && empty_run >= 3;
            let jump_cap = select(12.0, 28.0, dist_m > 360.0) * select(1.0, 2.0, longer);
            let jump_limit = max(dt, min(jump_cap, max(env_exit - segment_start, dt)));
            let jump = clamp(max(need * 3.0 * select(1.0, 1.5, longer), dt), dt, jump_limit);
            if jump > dt + 1.0 {
                let probe_t = min(segment_start + jump * 0.5, env_exit);
                let probe_p = ray_origin + ray_dir * probe_t;
                let probe_weather = weather_at_world(probe_p.xz + wx_offset_march);
                if !cell_aabb_valid(cell_aabb_for_layer(probe_weather, layer_id)) {
                    march_t = segment_start + jump;
                    continue;
                }
            }
            march_t = segment_start + segment_length;
            continue;
        }
        empty_run = 0;
        // Integrate the intersection of this march segment and the local
        // vertical volume. A point-only cull skipped entire thin layers when
        // sample spacing exceeded their depth, making clouds switch off.
        var integration_start = segment_start;
        var integration_length = segment_length;
        let bent_dir = cloud_bent_dir(ray_origin, ray_dir, t_cur);
        if abs(bent_dir.y) > 1e-5 {
            let local_hit = slab_intersection(p - bent_dir * t_cur, bent_dir, step_aabb.y_min, step_aabb.y_max);
            let local_start = max(segment_start, local_hit.x);
            let local_end = min(segment_start + segment_length, local_hit.y);
            integration_length = max(local_end - local_start, 0.0);
            if integration_length <= 0.0 {
                total_steps += 1;
                march_t = segment_start + segment_length;
                continue;
            }
            integration_start = local_start;
            t_cur = local_start + integration_length * center;
            p = cloud_bent(ray_origin, ray_dir, t_cur);
        } else if p.y < step_aabb.y_min || p.y > step_aabb.y_max {
            total_steps += 1;
            march_t = segment_start + segment_length;
            continue;
        }

        let step_base_y = step_aabb.y_min;
        let step_top_y  = step_aabb.y_max;

        let t_from_cam         = cam_dist_offset + t_cur;
        let cone_footprint_m   = max(t_from_cam * cone_spread, 0.0);
        let dist_t = saturate1(t_from_cam / max(camera_max_dist, 1.0));

        debug_any_aabb = 1.0;

        let abs_dist        = t_from_cam / fade_dist;
        let dist_fade_base  = 1.0 - smoothstep(0.55, 1.0, abs_dist);
        let elev_blend_dist = smoothstep(0.40, 0.80, abs_dist);
        let dist_fade       = dist_fade_base * mix(1.0, horizon_elev_fade_precomp, elev_blend_dist);
        // Distance only increases along this ray. Once the existing fade is
        // exactly zero, all remaining density and shadow queries are discarded.
        if dist_fade_base <= 0.0 { break; }

        // Integrate wide segments with two taps and filter frequencies the
        // remaining tap spacing cannot resolve. A bounded longitudinal term
        // keeps distant silhouettes sharper than an isotropic full-step mip.
        // Opt-in lean march: past trans 0.3 the second tap barely reaches the
        // pixel, so the single-tap weak path is used there. Default unchanged.
        let quadrature = select(smoothstep(7.0, 18.0, integration_length), 0.0, weak_gpu || (lean && trans < 0.3));
        let longitudinal = min(integration_length * mix(0.5, 0.32, quadrature), 36.0);
        let sample_footprint_m = max(max(longitudinal, cone_footprint_m), 1.0);
        let layer_thickness_m = max(step_top_y - step_base_y, 1.0);
        // The existing light column gives stable broad shading on the
        // reduced-resolution path without a second march per view sample.
        // Opt-in lean march hands far columns to the coarse light column
        // sooner (footprint 18-90 m, range 0.18-0.65), skipping more local
        // light taps at range. Default thresholds unchanged.
        let macro_blend = select(max(smoothstep(select(26.0, 18.0, lean), select(120.0, 90.0, lean), sample_footprint_m),
            smoothstep(select(0.25, 0.18, lean), select(0.80, 0.65, lean), dist_t)), 1.0, weak_gpu);
        // Opt-in lean march: once the view ray is mostly opaque, later light
        // columns barely reach the pixel, so the cached shadow may chain over
        // consecutive steps; the mid and cirrus layers share the cache (thin
        // cirrus light columns vary slowly step to step). Default unchanged.
        let lean_chain = lean && trans < 0.3;
        let reuse_layer = layer_id == LAYER_LOW || lean;
        let reuse_shadow = reuse_layer && shadow_cache_ok
            && shadow_cache_step == i - 1 && (!shadow_cache_reused || lean_chain);
        let medium = sample_segment_medium(p, ray_dir, layer_id, sample_footprint_m,
            wx_offset_march, step_weather, step_aabb, ray_origin, integration_start, integration_length, center, quadrature,
            shadow_dir, layer_thickness_m, macro_blend < 1.0 && !reuse_shadow, dist_fade, extinction,
            vec2<f32>(base_y, top_y), fract(phase + f32(i) * 0.618033989 + 0.3247));
        let raw_density = medium.x;
        let sample_density = raw_density * dist_fade;
        debug_density_max = max(debug_density_max, sample_density);

        total_steps += 1;
        march_t = segment_start + segment_length;
        if sample_density <= 0.0001 { continue; }

        var step_alpha_cheap = medium.z;
        if step_alpha_cheap < 0.0 {
            step_alpha_cheap = 1.0 - exp(-sample_density * extinction * integration_length);
        }
        let pre_step_trans   = trans;
        trans          *= 1.0 - step_alpha_cheap;
        distance_moment += pre_step_trans * step_alpha_cheap * t_from_cam;

        if sample_density > 0.0005 && step_alpha_cheap > 0.0002 {
            let layer_mid_y = (step_base_y + step_top_y) * 0.5;
            let project_t = max((layer_mid_y - p.y) / max(shadow_dir.y, 0.08), 0.0);
            let macro_sample_xz = p.xz + shadow_dir.xz * min(project_t, 2000.0);
            var macro_shadow_od = 0.0;
            if macro_blend > 0.0 {
                macro_shadow_od = macro_shadow_optical_depth(macro_sample_xz, layer_id);
            }
            var local_shadow_od = 0.0;
            // At the fully coarse LOD this term has zero contribution. Preserve
            // continuous blending while avoiding four discarded density taps.
            if macro_blend < 1.0 {
                // The light integral spans hundreds of metres, so it varies
                // slowly along the view ray. Evaluate it on every other lit
                // step and reuse it between: the three light taps dominate the
                // cost of a lit step.
                // Only the low layer, and only directly after an evaluated
                // step: a cache carried across a gap in the cloud would light
                // the next cloud with the previous one's shadow.
                if reuse_shadow {
                    shadow_cache_reused = true;
                } else {
                    shadow_cache = medium.y;
                    shadow_cache_ok = true;
                    shadow_cache_reused = false;
                }
                shadow_cache_step = i;
                local_shadow_od = shadow_cache;
            }
            let local_scale = select(select(1.08, 0.90, mid_layer), 0.58, cirrus_layer);
            let macro_scale = select(select(0.28, 0.20, mid_layer), 0.12, cirrus_layer);
            // The coarse weather shadow is a distant fallback, not a second
            // occluder laid over the same nearby cloud.
            var shadow_d = mix(local_shadow_od * local_scale,
                macro_shadow_od * macro_scale, macro_blend);
            // The mid deck occludes the low deck below it. Read the mid-layer
            // shadow field where the light leaves this point toward that deck.
            // It is coarse, so it adds a soft term rather than a second local
            // occluder.
            if layer_id == LAYER_LOW && bounds.mid_base > p.y {
                // Projecting onto the single mid_base plane drew that plane as
                // a hard step in the low deck's shading. Jitter the plane
                // through the deck's thickness (same per-pixel blue noise as
                // the light taps) so the step becomes fine noise.
                let plane_jit = fract(phase + f32(i) * 0.618033989 + 0.7549);
                let mid_plane_y = mix(bounds.mid_base, max(bounds.mid_top, bounds.mid_base), plane_jit);
                let mid_project = min(max(mid_plane_y - p.y, 0.0) / max(shadow_dir.y, 0.08), 2000.0);
                let mid_xz = p.xz + shadow_dir.xz * mid_project;
                shadow_d += shadow_field_at_world(mid_xz).y * 0.30;
            }
            // Seen from the sun's side, light reaching a sample near the
            // visible face leaves through that same face, so its optical depth
            // is bounded by how deep the view ray is into the cloud. The coarse
            // column shadow (and 900 m light taps at a low sun) cannot tell the
            // lit face from the far one and shadowed every distant cloud.
            let view_od = -log(max(pre_step_trans, 1e-4))
                + 0.5 * sample_density * extinction * integration_length;
            let sun_side_view = smoothstep(0.45, 0.95, 0.5 - 0.5 * cos_theta_sun);
            shadow_d = mix(shadow_d, min(shadow_d, view_od * 2.5), sun_side_view);
            // Facing the sun, a silhouette fringe has a short path to the
            // light behind it while the dense core does not. The coarse column
            // field gives both the same depth, so far backlit clouds lost their
            // rims and read as flat slabs. Thin density stands in for fringe.
            let toward_sun_view = smoothstep(0.45, 0.95, 0.5 + 0.5 * cos_theta_sun);
            let fringe = mix(0.25, 1.0, smoothstep(0.08, 0.70, sample_density));
            // The 900 m local taps at a low sun cross the whole body too.
            shadow_d *= mix(1.0, fringe, toward_sun_view);
            // A grazing sun spreads three point taps over 100-500 m segments,
            // each counted as solid cloud. Every low cloud then reached an
            // optical depth above 8 (debug view cloud-shadow) and lost its
            // sunlit face at golden hour, reading brown. Light entering the
            // sides between taps bounds the depth; noon is unchanged.
            shadow_d = shadow_d / (1.0 + shadow_d * 0.20 * grazing_sun);
            // Soft knee at every sun height: at a 20-30 degree sun the light
            // path still crosses the whole deck and depth sat above 8
            // (cloud-shadow debug view). exp(-0.5 d) then flattened the whole
            // deck to one dark value, read as slabs. Below d~2 this is a
            // near-identity (d=1 -> 0.86, d=2 -> 1.5); it asymptotes to 6.
            shadow_d = shadow_d / (1.0 + shadow_d * (1.0 / 6.0));
            debug_shadow_max = max(debug_shadow_max, shadow_d);

            let h_frac     = saturate1(remap01(p.y, step_base_y, step_top_y));
            let sun_spectral_trans = mix(sun_trans_base, sun_trans_top,
                saturate1((p.y - base_y) / max(top_y - base_y, 1.0)));
            let cell_thick = max(step_top_y - step_base_y, 1.0);

            // Sky enters from the sides of the volume. A full-column ambient
            // occlusion crushed every underside to black.
            let ambient_path = mix(90.0, 220.0, step_weather.storm);
            let ambient_od = sample_density * extinction * min(cell_thick * 0.5, ambient_path);
            let amb_trans = exp(-ambient_od * select(
                mix(0.20, 0.40, step_weather.storm), 0.12, cirrus_layer));

            // One light integral, four analytic orders. Extinction halves each
            // order so the rim dies in the creases and the core stays lit.
            // Beer-powder (Schneider) sits on the primary only: it peaks on a
            // thin sun-facing edge and falls off inside the body.
            let albedo = mix(0.90, 0.46, step_weather.storm);
            let beer1 = exp(-shadow_d * 0.50);
            let beer0 = beer1 * beer1;
            // Octave extinction roughly halves per order (Hillaire). 0.08 on the last
            // order lit a thick core almost as brightly as its sunlit face, so
            // cumulus read as flat white cut-outs with no billow shading.
            let beer2 = exp(-shadow_d * 0.25);
            let beer3 = exp(-shadow_d * 0.10);
            // Powder is the sun-facing edge brightening. It weakens as the sun
            // drops: a low sun crosses the whole cloud thickness, so there is
            // no thin lit edge to brighten.
            let powder = 1.0 - beer0 * beer0;
            let primary_trans = beer0 * mix(1.0, powder, powder_strength);

            // Multiple scattering fills dense cores and barely touches thin
            // wisps. At low sun the body keeps its share of the light, so the
            // cloud reads as lit mass instead of a dark shape with a bright rim.
            let body = smoothstep(0.15, 1.20, sample_density);
            let bounce_gain = 1.0 + body * (0.45 + twilight_light * 0.55);

            let sun_rgb = light.sun_color_daylight.rgb * sun_spectral_trans;
            let sun_luma = dot(sun_rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
            let white = vec3<f32>(sun_luma);
            // Rim takes the filtered sun. The second bounce keeps some of that
            // hue. The deep core is white, so a sunset does not dye the body.
            // At twilight the body takes more of the warm sun colour.
            let rim = mix(sun_rgb, sun_rgb * vec3<f32>(0.70, 0.80, 0.92), step_weather.storm * 0.60);
            let warm = mix(white, sun_rgb, mix(0.58, 0.82, twilight_light));
            let core = mix(white, sun_rgb, mix(0.16, 0.40, twilight_light));
            // Higher orders: droplets scatter all wavelengths alike, so the lit
            // body carries the reddened sun at dusk. Pure luminance here made
            // sunset-lit faces grey-lilac.
            let deep = mix(white, sun_rgb, mix(0.30, 0.78, twilight_light));
            let rim_gain = 1.0 + twilight_light * (0.08 - step_weather.storm * 0.16);
            let a2 = albedo * albedo;
            let sun_lit = (
                    rim  * sun_orders.x * primary_trans * rim_gain
                  + (warm * sun_orders.y * beer1 * albedo
                  + core * sun_orders.z * beer2 * a2
                  + deep * sun_orders.w * beer3 * a2 * albedo) * bounce_gain
                ) * cloud_solar_irradiance * cirrus_transmittance_atten;
            // Reddened light does not reach far into a thick body; what shows
            // on its shaded side came round through the sky-lit flanks. Dim
            // sun-coloured scatter there is dim orange, which reads brown.
            // Shaded mass takes the dusk shade hue and sits darker, so gold
            // crowns stand against slate folds. Zero outside twilight.
            let buried = smoothstep(0.25, 1.6, shadow_d) * twilight_light;
            let dusk_shade = radiance_chroma(mix(cloud_shadow_chroma(sun_dir.y, h_frac), vec3<f32>(0.34, 0.42, 0.66), 0.60));
            let sun_scatter = mix(sun_lit,
                dusk_shade * dot(sun_lit, vec3<f32>(0.2126, 0.7152, 0.0722)) * 0.80, buried * 0.80);

            // A gentle floor on the base. The lobe shadow comes from shadow_d;
            // this only keeps a thick underside from going flat white when the
            // three light taps miss the column above it. Low sun lights the
            // side, so the floor lifts back out of the way of the rim.
            let base_shade = mix(0.68, 1.0, smoothstep(0.0, 0.46, h_frac));
            let core_shade = mix(base_shade, 1.0, low_sun * 0.85);

            // Bases take the afterglow, tops take the zenith of this day.
            let sky_amb_col = mix(
                mix(sky_low_precomp, sky_horizon_precomp, 0.42),
                mix(sky_upper_precomp, sky_zenith_precomp, 0.55),
                smoothstep(0.10, 0.78, h_frac));
            // Occluded faces take the day's shadow chroma at the sky's luminance,
            // so a crease stays blue at noon and rose at dusk instead of grey.
            let sky_luma_amb = dot(sky_amb_col, vec3<f32>(0.2126, 0.7152, 0.0722));
            let shaded_sky = mix(
                sky_amb_col,
                cloud_shadow_chroma(sun_dir.y, h_frac) * sky_luma_amb,
                // Dusk shade leans further cool so occluded mass separates
                // from the warm lit crowns instead of reading brown.
                (1.0 - amb_trans) * mix(0.65, 0.90, twilight_light));
            // Sky fill arrives mostly from above, so it falls toward the base
            // (Nubis). Uniform fill washed the underside to the crown's tone.
            let amb_height = mix(select(0.66, 0.85, cirrus_layer), 1.0, smoothstep(0.0, 0.85, h_frac));
            let sky_amb = shaded_sky * amb_trans * (0.30 + ambient_gain * 0.58) * core_shade * amb_height * mix(1.0, 2.0, twilight_light);
            let ground_bounce = ground_base * saturate1(1.0 - h_frac * 1.45)
                * exp(-ambient_od * 0.10) * mix(1.0, 1.40, twilight_light);
            let ambient = sky_amb + ground_bounce
                + vec3<f32>(0.006, 0.010, 0.022) * night * amb_trans;

            let moon_lit = moon_light * (beer0 * phase_moon * 0.55 + beer1 * 0.020)
                * core_shade;

            // SkyArt.cloud_contrast trades sky fill for sunlight, so lit
            // crowns and cooler occluded mass separate without a global grade.
            let contrast = light.sky_art[1].x;
            // Biome palette: desert dust warms the undersides, cold wet air
            // cools them, humid storm country darkens them toward slate.
            let palette_shade = mix(vec3<f32>(1.0), max(light.cloud_palette[0].rgb, vec3<f32>(0.0)),
                clamp(light.cloud_palette[0].w, 0.0, 1.0));
            let palette_lit = mix(vec3<f32>(1.0), max(light.cloud_palette[1].rgb, vec3<f32>(0.0)),
                clamp(light.cloud_palette[1].w, 0.0, 1.0));
            // Billow relief. The light taps above span hundreds of metres, so
            // they shade a whole bank as one body and every swelling on it took
            // the same value: a cut-out. One short tap toward the light tells
            // a face turned to the sun (density falls away) from a fold
            // between two billows (density rises), which is the modelling a
            // painted cloud is built from. Fades out before a pixel is wider
            // than the billows it would shade.
            var billow = 1.0;
            if layer_id == LAYER_LOW && !weak_gpu && sample_footprint_m < 56.0 {
                let toward = p + shadow_dir * 38.0;
                var ahead = 0.0;
                if toward.y >= step_aabb.y_min && toward.y <= step_aabb.y_max {
                    ahead = sample_low_density(toward, step_aabb.y_min, step_aabb.y_max, toward.y,
                        1.0, 0.0, 0.0, true, max(sample_footprint_m, 22.0), step_weather);
                }
                let slope = (raw_density - ahead) / max(raw_density + ahead, 0.06);
                let relief_w = 1.0 - smoothstep(28.0, 56.0, sample_footprint_m);
                // A broad, gentle response: a steep one turned the march's own
                // sample jitter into rows of hatching across the bank.
                billow = mix(1.0, mix(0.56, 1.32, smoothstep(-0.85, 0.75, slope)), relief_w);
            }
            let scatter = sun_scatter * billow * mix(1.0, core_shade, 0.35) * contrast * palette_lit
                + moon_lit
                + ambient * mix(1.0, 0.62, step_weather.storm) * (2.0 - contrast) * palette_shade;

            radiance += pre_step_trans * scatter * step_alpha_cheap;
        }
    }

    return CloudSample(
        radiance,
        trans,
        vec4<f32>(
            debug_density_max,
            debug_any_aabb,
            f32(total_steps) / max(f32(global_step_budget), 1.0),
            debug_shadow_max,
        ),
        distance_moment / max(1.0 - trans, 1e-5),
    );
}

// Approximate attenuation through the cirrus layer for rays heading upward.
fn approx_cirrus_transmittance(dir: vec3<f32>) -> f32 {
    if authored_cirrus() <= 0.010 { return 1.0; }
    if dir.y < 0.04   { return 1.0; }

    let b          = cloud_layer_bounds();
    let mid_height = (b.high_base + b.high_top) * 0.5;
    let t_to_mid   = max((mid_height - cam.camera_pos.y) / dir.y, 0.1);
    let p_mid      = cam.camera_pos.xyz + dir * t_to_mid;

    let wind = safe_normalize2(light.weather_globals[0].zw, vec2<f32>(0.9, -0.4));
    let time = light.weather_globals[0].x;
    let wspd = max(light.weather_globals[0].y, 0.0);
    let wx   = weather_at_world(p_mid.xz + wind * time * wspd * 12.0
        * CLOUD_ADVECTION_SPEED_SCALE);

    let local_aabb = cell_aabb_for_layer(wx, LAYER_HIGH);
    let d_cirrus = sample_cirrus_density(p_mid, local_aabb.y_min, local_aabb.y_max, p_mid.y, 16.0, wx);
    return exp(-d_cirrus * 0.045 * 20.0);
}

// Cloud in the sublime vault (see martin_vault). Cloud near the light blazes
// in its colour; cloud far from it sinks to slate, so the sky is one vortex of
// value around the sun instead of evenly lit puffs. Radiance only: coverage
// and transmittance are untouched.
fn martin_cloud(radiance: vec3<f32>, opacity: f32, dir: vec3<f32>, sky_color: vec3<f32>) -> vec3<f32> {
    let sun = normalize(light.sun_dir_intensity.xyz);
    let up = smoothstep(-0.16, -0.03, sun.y);
    let low = (1.0 - smoothstep(0.10, 0.46, sun.y)) * up;
    let d2 = max(2.0 - 2.0 * dot(dir, sun), 0.0);
    let ring = exp(-d2 / 0.62);
    let reach = exp(-d2 / 2.1);
    let lw = vec3<f32>(0.2126, 0.7152, 0.0722);
    let c0 = radiance / max(opacity, 0.02);
    let y = dot(c0, lw);
    // Value against the sky behind it: above it the cloud is a lit form,
    // below it a shaded mass. Martin separates the two hard, with the lit
    // faces in the sun's colour and the masses in slate and umber.
    let day = smoothstep(0.22, 0.60, sun.y);
    // A noon cloud outshines the blue behind it several times over, so the
    // split between lit and shaded sits higher than at dusk.
    let lit = smoothstep(mix(0.55, 1.5, day), mix(1.9, 5.0, day), y / max(dot(sky_color, lw), 1e-4));
    let amount = max(low, day * 0.45);
    let lit_hue = mix(vec3<f32>(1.0, 0.97, 0.90), vec3<f32>(1.0, 0.70, 0.50), low);
    let shade_hue = mix(vec3<f32>(0.58, 0.66, 0.86), vec3<f32>(0.40, 0.39, 0.58), low);
    // At dusk nearly every cloud outshines the sky behind it and counts as
    // lit, so a strong recolour painted the whole bank one peach. The march
    // already separates gold faces from slate folds there; keep most of it.
    var c = mix(c0, y * radiance_chroma(mix(shade_hue, lit_hue, lit)), amount * mix(0.55, 0.15, low));
    c *= mix(1.0, mix(mix(0.62, 0.40, low), mix(1.40, 1.25, low), lit), amount * 0.80);
    // Toward the light the lit faces take fire. At full strength the shaded
    // hearts went orange too, and dim orange reads brown.
    c = mix(c, dot(c, lw) * radiance_chroma(vec3<f32>(1.0, 0.62, 0.36)), low * ring * 0.20 * mix(0.15, 1.0, lit));
    c *= mix(1.0 + 0.10 * ring, 0.62 + 0.24 * reach + 0.44 * ring, low * 0.85);
    // Thin vapour between the eye and the light burns: every bank turned
    // toward the sun carries a bright fringe, and its thick heart stays dark.
    // This is the modelling that makes a painted cloud a solid form.
    let fringe = opacity * (1.0 - opacity) * 4.0;
    let heart = smoothstep(0.55, 0.98, opacity);
    let glow = max(low, day * 0.55);
    c *= 1.0 + fringe * (0.25 * reach + 1.25 * ring) * glow;
    c *= 1.0 - heart * (1.0 - lit) * (0.30 - 0.18 * ring) * glow;
    // Storm cloud: near-black slate-green and umber masses, with the sun's
    // rift burning pale through them. The flat grey-white deck had no drama.
    let storm = smoothstep(0.03, 0.22, clamp(light.weather_clip_summaries[0].z, 0.0, 1.0)) * up;
    if storm > 0.0 {
        let ys = dot(c, lw);
        // The same masses and rifts as the vault behind (martin_storm_masses):
        // the deck is carved into dark bodies and torn pale openings, and the
        // far light stands in a band along the horizon beneath it.
        let masses = martin_storm_masses(dir);
        let body = mix(vec3<f32>(0.16, 0.30, 0.36), vec3<f32>(0.62, 0.44, 0.30), lit);
        var hue = mix(body, vec3<f32>(0.90, 0.93, 0.88), masses.x * 0.70);
        hue = mix(hue, vec3<f32>(1.0, 0.86, 0.62), masses.y * 0.75);
        hue = mix(hue, vec3<f32>(1.0, 0.95, 0.84), ring * 0.85);
        // The value is carried by the broad masses, which are smooth, so the
        // march's own jitter is not amplified into stipple.
        let gain = mix(0.24, 0.40, lit) + 0.62 * masses.x + 0.55 * masses.y + 0.22 * reach + 0.62 * ring;
        c = mix(c, ys * radiance_chroma(hue) * gain, storm * 0.94);
    }
    // The same vortex that winds the open sky is drawn through the cloud, so
    // banks read as arcs of vapour turning about the light.
    let wind_up = max(low, storm) * 1.45 + day * 0.40;
    c *= exp2(martin_swirl(dir, sun) * wind_up * 1.1);
    return max(c, vec3<f32>(0.0)) * opacity;
}

fn cloud_with_aerial_perspective(cloud: CloudSample, dir: vec3<f32>, sky_color: vec3<f32>) -> CloudSample {
    if cloud.transmittance >= 0.9999 { return cloud; }
    var result = cloud;
    let ap = aerial_perspective(dir, cloud.mean_distance, cam.world_params.x, sky_color);
    let stylized = (light.effects.w & 256u) != 0u;
    let base_radiance = select(
        cloud.radiance,
        martin_cloud(cloud.radiance, 1.0 - cloud.transmittance, dir, sky_color),
        stylized,
    );
    result.radiance = base_radiance * ap.a + ap.rgb * (1.0 - cloud.transmittance);
    return result;
}

// ============================================================
// FRAGMENT SHADER
//
// Marches all three layers via DDA cell traversal,
// composites front-to-back, applies aerial perspective.
// ============================================================

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let dir         = camera_ray(in.ndc);
    let cone_spread = ray_cone_spread(dir);
    let debug_mode  = i32(render_debug_view());

    let scale    = cam.world_params.x;
    let sun_dir  = normalize(light.sun_dir_intensity.xyz);
    let moon_dir = normalize(light.moon_dir_intensity.xyz);

    let frame_sky = CloudHemisphere(in.sky_zenith, in.sky_upper, in.sky_horizon, in.sky_low);
    let bounds = cloud_layer_bounds();

    if debug_mode == i32(DEBUG_VIEW_ATMOSPHERE_TRANSMITTANCE)
        || debug_mode == i32(DEBUG_VIEW_ATMOSPHERE_SKY_VIEW)
        || debug_mode == i32(DEBUG_VIEW_ATMOSPHERE_MULTISCATTER)
        || debug_mode == i32(DEBUG_VIEW_WEATHER_CLIP_NEAR)
        || debug_mode == i32(DEBUG_VIEW_WEATHER_CLIP_MID)
        || debug_mode == i32(DEBUG_VIEW_WEATHER_CLIP_FAR)
        || debug_mode == i32(DEBUG_VIEW_WEATHER_COMPOSITE)
        || debug_mode == i32(DEBUG_VIEW_WEATHER_SHADOW)
    {
        return vec4<f32>(0.0);
    }

    // Clouds occupy independent atmospheric altitudes above the voxel terrain.
    let highfold = light.realm[11].y > 0.5 && light.realm[11].w > 0.0;
    let unclamped_max_dist = select(CLOUD_MAX_DISTANCE_M, 2800.0, highfold);
    let scene_dist = scene_depth_distance(in.ndc, dir, bounds.low_base);
    let terrain_fade = terrain_streaming_fade(scene_dist * length(dir.xz));
    // Solid mountains keep their depth until the surface itself has dissolved
    // into the sky. Releasing occlusion at a slight fade drew clouds through
    // blocky ridges that were still fully visible.
    let release = smoothstep(0.88, 0.99, terrain_fade);
    var max_dist = min(unclamped_max_dist,
        mix(max(scene_dist - scale * 2.0, 0.0), unclamped_max_dist, release));
    if cam.planet[0].x > 0.0 && cam.planet[0].w >= 0.0 && cam.camera_pos.y > 0.0 {
        // A tile edge or missing depth sample can't reveal a second deck
        // on the opposite side of the ground under the atmospheric limb.
        let ground = cloud_roof_interval(cam.camera_pos.xyz, dir, 0.0);
        if ground.x > 0.0 { max_dist = min(max_dist, ground.x); }
    }
    let pixel_jitter = in.pos.xy;

    if max_dist <= 0.0 {
        return vec4<f32>(0.0);
    }

    // ---- Compute per-layer world-space slab-entry ray origins ----
    // Each layer now has its own true world-space ray origin: the point where
    // the ray enters that layer's slab. When the camera is inside a layer,
    // the origin is the camera itself. This makes clouds real volumetric
    // objects rather than a screen-space billboard illusion.
    // Entry is found against the flat slab lowered to the deck's farthest drop on a planet.
    let fall = cloud_planet_drop(cam.camera_pos.xz + vec2<f32>(CLOUD_MAX_DISTANCE_M, 0.0));
    let low_ro  = compute_layer_ray_origin(cam.camera_pos.xyz, dir, bounds.low_base - fall,  bounds.low_top);
    let mid_ro  = compute_layer_ray_origin(cam.camera_pos.xyz, dir, bounds.mid_base - fall,  bounds.mid_top);
    let high_ro = compute_layer_ray_origin(cam.camera_pos.xyz, dir, bounds.high_base - fall, bounds.high_top);

    // Distance from camera to each slab-entry point (0 when camera is inside the layer).
    let low_offset  = length(low_ro.origin  - cam.camera_pos.xyz);
    let mid_offset  = length(mid_ro.origin  - cam.camera_pos.xyz);
    let high_offset = length(high_ro.origin - cam.camera_pos.xyz);
    var cirrus_trans = 1.0;
    if low_ro.valid || mid_ro.valid {
        cirrus_trans = approx_cirrus_transmittance(sun_dir);
    }

    // ---- March each layer via DDA ----
    // max_dist is a budget from the camera. Subtract the camera-to-slab-entry
    // offset so the march doesn't extend beyond the visibility horizon.
    // Keep the march at one call site, sharing its large density evaluator
    // across layers as well as across view/light taps. Layer parameters retain
    // their calibrated values and each layer still runs its full step budget.
    let origins = array<LayerRayOrigin, 3>(low_ro, mid_ro, high_ro);
    let offsets = vec3<f32>(low_offset, mid_offset, high_offset);
    let bases = vec3<f32>(bounds.low_base, bounds.mid_base, bounds.high_base);
    let tops = vec3<f32>(bounds.low_top, bounds.mid_top, bounds.high_top);
    let extinctions = vec3<f32>(0.022, 0.016, 0.010);
    let ambient_gains = vec3<f32>(0.72, 0.75, 0.75);
    let phases = vec3<f32>(0.74, 0.70, 0.86);
    var cloud_layers: array<CloudSample, 3>;
    // Opt-in lean march also skips upper layers hidden behind the low deck
    // from below, at its own per-layer cutoff (front trans <= 0.07); the
    // in-layer march already stops there. Default path unchanged.
    let lean_occl = (cam.scene_seed.w & 8u) != 0u;
    let occl_skip = ((cam.scene_seed.w & 16u) != 0u || lean_occl) && cam.camera_pos.y < bounds.low_base - 20.0;
    let occl_cut = select(0.02, 0.07, lean_occl);
    var front_trans = 1.0;
    for (var layer = 0; layer < 3; layer += 1) {
        cloud_layers[layer] = CloudSample(vec3<f32>(0.0), 1.0, vec4<f32>(0.0), 0.0);
        if !origins[layer].valid { continue; }
        if occl_skip && front_trans <= occl_cut { continue; }
        cloud_layers[layer] = march_layer_core(
            origins[layer].origin, dir, offsets[layer], sun_dir, moon_dir, pixel_jitter,
            bases[layer], tops[layer], max(max_dist - offsets[layer], 0.0),
            extinctions[layer], ambient_gains[layer], phases[layer],
            layer == LAYER_HIGH, layer == LAYER_MID, select(cirrus_trans, 1.0, layer == LAYER_HIGH),
            cone_spread, frame_sky,
        );
        front_trans *= cloud_layers[layer].transmittance;
    }
    let low = cloud_layers[LAYER_LOW];
    let mid = cloud_layers[LAYER_MID];
    let high = cloud_layers[LAYER_HIGH];

    // ---- Depth Sort & Composite ----
    let rain = march_rain_volume(dir, max_dist, cone_spread, in.pos.xy);
    var layers = array<CloudSample, 4>(low, mid, high, rain);
    if min(min(low.transmittance, mid.transmittance), min(high.transmittance, rain.transmittance)) < 0.9999 {
        // Layers share one view ray and one sky lookup. Only the distance
        // through the atmosphere differs.
        let sky_color = atmosphere_color(dir);
        for (var layer = 0; layer < 4; layer += 1) {
            layers[layer] = cloud_with_aerial_perspective(layers[layer], dir, sky_color);
            if highfold {
                // Fade the integrated deck, since even thin samples can become
                // opaque along a grazing ray. Fade before the ray budget ends.
                let keep = 1.0 - smoothstep(600.0, 2250.0, layers[layer].mean_distance);
                layers[layer].radiance *= keep;
                layers[layer].transmittance = mix(1.0, layers[layer].transmittance, keep);
            }
        }
    }
    
    var dists: array<f32, 4>;
    dists[0] = select(1e9, low.mean_distance, low.transmittance < 0.9999);
    dists[1] = select(1e9, mid.mean_distance, mid.transmittance < 0.9999);
    dists[2] = select(1e9, high.mean_distance, high.transmittance < 0.9999);
    dists[3] = select(1e9, rain.mean_distance, rain.transmittance < 0.9999);

    // Keep foreground weather fully visible; release background-layer coverage
    // continuously with the same world-space fade used for the terrain colour.
    for (var i = 0; i < 4; i += 1) {
        if dists[i] > scene_dist {
            layers[i].radiance *= release;
            layers[i].transmittance = mix(1.0, layers[i].transmittance, release);
        }
    }

    for (var i = 0; i < 3; i += 1) {
        for (var j = 0; j < 3 - i; j += 1) {
            if dists[j] > dists[j + 1] {
                let td = dists[j]; dists[j] = dists[j + 1]; dists[j + 1] = td;
                let tl = layers[j]; layers[j] = layers[j + 1]; layers[j + 1] = tl;
            }
        }
    }

    var combined_rgb = vec3<f32>(0.0);
    var combined_trans = 1.0;
    for (var i = 0; i < 4; i += 1) {
        combined_rgb += combined_trans * layers[i].radiance;
        combined_trans *= layers[i].transmittance;
    }
    var combined_alpha = clamp(1.0 - combined_trans, 0.0, 0.998);

    if debug_mode == i32(DEBUG_VIEW_CLOUD_ALPHA) {
        return vec4<f32>(vec3<f32>(combined_alpha), 1.0);
    }

    if debug_mode == i32(DEBUG_VIEW_CLOUD_LAYER_DENSITY) {
        return vec4<f32>(
            min(
                vec3<f32>(
                    low.debug_metrics.x,
                    mid.debug_metrics.x,
                    high.debug_metrics.x
                ) * 1.8,
                vec3<f32>(1.0)
            ),
            1.0,
        );
    }

    if debug_mode == i32(DEBUG_VIEW_CLOUD_STEP_COUNT) {
        return vec4<f32>(
            vec3<f32>(
                low.debug_metrics.z,
                mid.debug_metrics.z,
                high.debug_metrics.z
            ),
            1.0,
        );
    }

    if debug_mode == i32(DEBUG_VIEW_CLOUD_SHADOW_DENSITY) {
        return vec4<f32>(
            min(
                vec3<f32>(
                    low.debug_metrics.w,
                    mid.debug_metrics.w,
                    high.debug_metrics.w
                ) * 0.12,
                vec3<f32>(1.0)
            ),
            1.0,
        );
    }

    if debug_mode == i32(DEBUG_VIEW_CLOUD_WEATHER_DECODE) {
        var debug_dist = 1e9;
        var debug_pos = vec3<f32>(0.0);
        if low_ro.valid && low_offset < debug_dist {
            debug_dist = low_offset;
            debug_pos = low_ro.origin;
        }
        if mid_ro.valid && mid_offset < debug_dist {
            debug_dist = mid_offset;
            debug_pos = mid_ro.origin;
        }
        if high_ro.valid && high_offset < debug_dist {
            debug_dist = high_offset;
            debug_pos = high_ro.origin;
        }
        if debug_dist < 1e8 {
            let debug_weather = weather_at_world(debug_pos.xz);
            return vec4<f32>(
                vec3<f32>(debug_weather.coverage, debug_weather.humidity, debug_weather.storm),
                1.0,
            );
        }
        return vec4<f32>(0.0);
    }

    if combined_alpha <= 0.001 {
        return vec4<f32>(0.0);
    }

    // The volume march also handles a camera inside the cloud. Adding a white
    // overlay here made storm interiors glow independently of the sky lighting.
    return vec4<f32>(max(combined_rgb, vec3<f32>(0.0)), combined_alpha);
}
