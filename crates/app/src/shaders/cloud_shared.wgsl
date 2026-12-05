// ============================================================
// cloud_shared.wgsl - Shared cloud layer height definitions
//
// Provides global envelope bounds for slab-bounded raymarching
// and temporal reprojection. Per-step AABB computation (from weather)
// lives in cloud_shader.wgsl alongside CellWeather.
//
// Included by cloud_shader.wgsl and cloud_temporal.wgsl via render.rs.
// ============================================================

struct CloudLayerBounds {
    low_base  : f32,
    low_top   : f32,
    mid_base  : f32,
    mid_top   : f32,
    high_base : f32,
    high_top  : f32,
};

// Reconstruction must classify distant geometry against the march's actual
// reach, so orbital silhouettes and surrounding sky share one cloud column.
const CLOUD_MAX_DISTANCE_M: f32 = 16000.0;

// A near surface entirely below the deck may share a reduced-resolution
// footprint with clear sky. The full-resolution composite owns that edge.
fn cloud_surface_below_deck(depth: f32, dir: vec3<f32>, base: f32) -> bool {
    if depth <= 1e-7 || cam.camera_pos.y >= base - 20.0 { return false; }
    let view_depth = cam.ray_up.w / max(depth + cam.ray_right.w, 1e-8);
    let hit = dir * (view_depth / max(dot(dir, cam.camera_forward.xyz), 1e-4));
    let drop = dot(hit.xz, hit.xz) / (2.0 * max(cam.planet[0].x, 1.0));
    let bent_y = cam.camera_pos.y + hit.y + select(0.0, drop, cam.planet[0].x > 0.0);
    return bent_y < base - 20.0 && view_depth < CLOUD_MAX_DISTANCE_M;
}

// Atmosphere height is independent of the editable voxel world's ceiling.
// Keeping cloud bases at 80-140 m put ordinary hills inside every weather deck.
const CLOUD_LOW_ALTITUDE_OFFSET_M: f32 = 600.0;
const CLOUD_MID_ALTITUDE_OFFSET_M: f32 = 1600.0;
// High ice clouds remain sunlit after the lower liquid decks enter shadow.
const CLOUD_HIGH_ALTITUDE_OFFSET_M: f32 = 7000.0;

// Cloud geometry follows the 30.6 km game planet, independently of the
// Earth-sized optical scattering model. Preserve clearance above mountains,
// then compress convection and ice layers with one monotone map shared by
// density, culling, shadows and temporal reconstruction.
fn cloud_atmospheric_height(height: f32) -> f32 {
    if cam.planet[0].w > 0.5 && cam.planet[0].w < 1.5 {
        return min(height, 680.0) + clamp(height - 680.0, 0.0, 920.0) * 0.40
            + max(height - 1600.0, 0.0) * 0.18;
    }
    return height;
}

fn cloud_horizontal_scale() -> f32 {
    return select(1.0, 0.58, cam.planet[0].w > 0.5 && cam.planet[0].w < 1.5);
}

fn cloud_unscaled_layer_bounds() -> CloudLayerBounds {
    var b: CloudLayerBounds;

    // Conservative superset of cell_low/mid/high_aabb, before the altitude
    // offsets below. Keep the thickness controls paired with those functions:
    // fair cumulus needs hundreds of meters of depth for distinct turrets.

    let base_ctl         = clamp(light.weather_globals[1].x, 0.0, 1.0);
    let thick_ctl        = clamp(light.weather_globals[1].y, 0.0, 1.0);
    let mid_height_norm  = clamp(light.weather_globals[3].y, 0.0, 1.0);
    let high_height_norm = clamp(light.weather_globals[2].w, 0.0, 1.0);
    let storm_height_ctl = clamp(light.cloud_authoring[0].w, 0.0, 1.0);
    let altostratus_ctl  = clamp(light.cloud_authoring[0].z, 0.0, 1.0);

    // Low layer — conservative envelope for voxel-world clouds.
    // The bounds are a SUPERSET of what any cell AABB can produce.
    // The AABB dead zone was raised (smoothstep 0.07→0.22 in low_amount),
    // but the global envelope does not need to change — it is a coarse
    // early-reject test and should remain a guaranteed superset.
    let low_base_center  = mix(80.0, 280.0, base_ctl);
    let low_fair_thick   = mix(420.0, 980.0, thick_ctl);
    let low_storm_extra  = mix(400.0, 1800.0, storm_height_ctl);
    // A distant eyewall can be at full convection even in clear weather at
    // the eye. The local AABB applies the sampled storm strength.
    b.low_base = max(low_base_center * 0.85 - 2.0, 0.0);
    b.low_top  = low_base_center * 1.06 + (low_fair_thick + low_storm_extra) * 1.35 + 2.0;

    // Mid layer
    let mid_base_center = mix(220.0, 420.0, mid_height_norm);
    let mid_depth_max   = mix(110.0, 320.0, thick_ctl) + altostratus_ctl * 130.0;
    b.mid_base = max(mid_base_center * 0.94 - mix(20.0, 45.0, altostratus_ctl) - 2.0, 0.0);
    b.mid_top  = mid_base_center + mid_depth_max + 2.0;

    // High layer
    let high_base_center = mix(380.0, 550.0, high_height_norm);
    let high_depth_max   = mix(90.0, 240.0, thick_ctl);
    b.high_base = high_base_center * 0.97 - 22.0;
    b.high_top  = high_base_center - 20.0 + high_depth_max + 2.0;

    b.low_base += CLOUD_LOW_ALTITUDE_OFFSET_M;
    b.low_top += CLOUD_LOW_ALTITUDE_OFFSET_M;
    b.mid_base += CLOUD_MID_ALTITUDE_OFFSET_M;
    b.mid_top += CLOUD_MID_ALTITUDE_OFFSET_M;
    b.high_base += CLOUD_HIGH_ALTITUDE_OFFSET_M;
    b.high_top += CLOUD_HIGH_ALTITUDE_OFFSET_M;
    // Whole-layer compositing is valid only for disjoint altitude intervals.
    // Lift the middle deck above deep low convection, preserving its thickness.
    let mid_lift = max(b.low_top + 120.0 - b.mid_base, 0.0);
    b.mid_base += mid_lift;
    b.mid_top += mid_lift;
    return b;
}

fn cloud_layer_bounds() -> CloudLayerBounds {
    let b = cloud_unscaled_layer_bounds();
    return CloudLayerBounds(
        cloud_atmospheric_height(b.low_base), cloud_atmospheric_height(b.low_top),
        cloud_atmospheric_height(b.mid_base), cloud_atmospheric_height(b.mid_top),
        cloud_atmospheric_height(b.high_base), cloud_atmospheric_height(b.high_top));
}

struct CellAABB {
    y_min : f32,
    y_max : f32,
};

fn cell_aabb_valid(aabb: CellAABB) -> bool {
    return aabb.y_max > aabb.y_min;
}

// One storm stroke at a time, a pure function of the clock, shared by the bolt
// drawn in the cloud composite and the flash it throws on the ground.
struct StormStrike {
    // Brightness of the return strokes now; zero between strikes.
    env: f32,
    // Azimuth of the channel's top and its sideways lean, radians.
    az0: f32,
    lean: f32,
    // Elevation where the channel leaves the cloud, radians.
    el_top: f32,
    seed: f32,
};
fn strike_hash(n: f32) -> f32 { return fract(sin(n * 127.1 + 311.7) * 43758.5453); }
fn storm_strike() -> StormStrike {
    var strike = StormStrike(0.0, 0.0, 0.0, 0.5, 0.0);
    let storm = clamp(light.weather_clip_summaries[0].z, 0.0, 1.0);
    if storm < 0.25 { return strike; }
    let t = light.torch_meta.y;
    let period = 3.1;
    let slot = floor(t / period);
    if strike_hash(slot * 1.37) > 0.25 + storm * 0.6 { return strike; }
    let u = t - slot * period - strike_hash(slot + 9.0) * (period - 0.7);
    if u < 0.0 || u > 0.6 { return strike; }
    // A hard first flash and two weaker re-strikes.
    strike.env = exp(-u * 18.0) + 0.55 * exp(-max(u - 0.13, 0.0) * 24.0) * step(0.13, u)
        + 0.35 * exp(-max(u - 0.27, 0.0) * 26.0) * step(0.27, u);
    strike.seed = strike_hash(slot + 4.0) * 40.0;
    strike.az0 = strike_hash(slot + 2.0) * 6.2831853;
    strike.lean = (strike_hash(slot + 5.0) - 0.5) * 1.5;
    strike.el_top = 0.42 + strike_hash(slot + 6.0) * 0.30;
    return strike;
}
