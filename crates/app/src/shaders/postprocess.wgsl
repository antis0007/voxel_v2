@group(0) @binding(0) var scene: texture_2d<f32>;
@group(0) @binding(1) var linear_sampler: sampler;
struct ResolveParams {
    // exposure, saturation, AA, debug
    resolve: vec4<f32>,
    // x: pixel block scale, y: dither strength, z: palette levels, w: edge strength
    style: vec4<f32>,
    // x: bloom strength, y: bloom threshold, z: magic time, w: vignette
    style2: vec4<f32>,
    // rgb: active spell colour, w: magic intensity
    magic: vec4<f32>,
    // rgb: sky-event colour multiplier, w: amount (0 = untouched).
    grade: vec4<f32>,
    // Underground zone veil: rgb colour, w amount (0 = outside any zone).
    zone_veil: vec4<f32>,
    // x: desaturation, y: pulse Hz, z: swirl, w: spell gain.
    zone_look: vec4<f32>,
    // x: movement boost 0..1, y: SSAO scale, z: legacy grade,
    // w: vertical art-pixel size in scene texels (set by PostProcess).
    motion: vec4<f32>,
    // Sublime landscape grade. xy: sun position in screen UV (may lie off
    // screen), z: sun visibility 0..1, w: reverse-Z depth of a point 64 m ahead.
    sun: vec4<f32>,
    // rgb: normalised sun tint, w: grade strength (0 = untouched frame).
    sublime: vec4<f32>,
    // x: true horizon's UV y at the centre column, y: its slope (dUV.y/dUV.x),
    // z: sun elevation (sine), w: light-shaft strength (0 on the lean tier).
    horizon: vec4<f32>,
};
@group(0) @binding(2) var<uniform> params: ResolveParams;
// Reverse-Z scene depth (1 near, 0 far), read for screen-space ambient occlusion.
@group(0) @binding(3) var scene_depth: texture_depth_2d;
@group(0) @binding(4) var write_noise: texture_2d<f32>;
// x: scene-metered exposure gain from exposure_meter.wgsl (exactly 1 when the
// meter is off: debug views, locked review exposure, lean tier, night).
@group(0) @binding(5) var<uniform> metered_exposure: vec4<f32>;

fn scene_exposure() -> f32 {
    // Cap auto-exposure lift so bright dusk/meadow scenes cannot blow out to pure white.
    return params.resolve.x * clamp(metered_exposure.x, 0.45, 1.32);
}

// Sky and cloud take the meter's cut but never its lift. At sunrise and sunset the lit ground is dark,
// so the meter opens up hard; letting the vault follow even a quarter of that pushed its 2-5 peak
// values past the tonemap shoulder, which asymptotes to flat white. Cutting still follows the meter.
fn sky_exposure() -> f32 {
    return params.resolve.x * clamp(metered_exposure.x, 0.45, 0.90);
}

// Only used by the headless A/B profiler; normal pipelines use pixel centres.
override REFERENCE_RESOLVE_OFFSET: bool = false;

// How much the nearest contact can darken the base colour (0 = none).
const SSAO_STRENGTH: f32 = 0.6;

// Ordered 8x8 Bayer matrix. The pattern is anchored to output art pixels, so
// it dithers the final write without crawling screen grain. A 4x4 matrix only
// has sixteen thresholds, which is visibly coarse once the palette is removed
// from smooth sky/fog gradients.
const BAYER8: array<f32, 64> = array<f32, 64>(
     0.0, 32.0,  8.0, 40.0,  2.0, 34.0, 10.0, 42.0,
    48.0, 16.0, 56.0, 24.0, 50.0, 18.0, 58.0, 26.0,
    12.0, 44.0,  4.0, 36.0, 14.0, 46.0,  6.0, 38.0,
    60.0, 28.0, 52.0, 20.0, 62.0, 30.0, 54.0, 22.0,
     3.0, 35.0, 11.0, 43.0,  1.0, 33.0,  9.0, 41.0,
    51.0, 19.0, 59.0, 27.0, 49.0, 17.0, 57.0, 25.0,
    15.0, 47.0,  7.0, 39.0, 13.0, 45.0,  5.0, 37.0,
    63.0, 31.0, 55.0, 23.0, 61.0, 29.0, 53.0, 21.0,
);

fn bayer8(p: vec2<u32>) -> f32 {
    return BAYER8[(p.y & 7u) * 8u + (p.x & 7u)] / 64.0 - 0.5;
}

// Palette quantization only. The resolve target is Rgba16Float, so smooth
// gradients keep their full linear precision here; the present pass performs
// the final 8-bit write dither at native screen resolution. Quantization is
// intentionally skipped on low-contrast areas: a smooth sky/fog gradient is
// exactly where a finite RGB palette becomes visible banding, and the
// pixel-grid art direction already carries the stylisation there.
fn pixel_finish(c: vec3<f32>, position: vec2<f32>, preserve_smooth: bool) -> vec3<f32> {
    let key = vec2<u32>(u32(position.x), u32(position.y));
    if !preserve_smooth {
        let levels = params.style.z;
        if (levels >= 1.5) {
            let s = srgb_encode(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)));
            let palette_dither = bayer8(key) * clamp(params.style.y, 0.0, 1.5) / levels;
            let q = clamp(floor(s * levels + 0.5 + palette_dither) / levels,
                vec3<f32>(0.0), vec3<f32>(1.0));
            return srgb_decode(q);
        }
    }
    return clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let p = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0));
    return vec4<f32>(p[index], 0.0, 1.0);
}

// Adapted to WGSL from KhronosGroup/ToneMapping, PBR Neutral.
// Copyright 2024 The Khronos Group, Inc.
// SPDX-License-Identifier: Apache-2.0
// See docs/licenses/Khronos-ToneMapping-Apache-2.0.txt.
const SHADOW_TOE: f32 = 0.25;
// `toe` scales the reference shadow offset: 1 is the reference curve (sky and
// cloud keep it, so a night sky stays deep), SHADOW_TOE is the terrain value.
fn neutral_tonemap(input: vec3<f32>, toe: f32) -> vec3<f32> {
    let floor_channel = min(input.r, min(input.g, input.b));
    let offset = select(0.04, floor_channel - 6.25 * floor_channel * floor_channel, floor_channel < 0.08);
    // The reference toe squares everything under 0.08, which suits a product
    // render exposed well above it. Outdoor shade here sits at 0.01-0.03, so
    // a backlit wall landed 4.5 stops under sunlit ground and read black.
    // A quarter of the offset keeps a soft black point and stays monotonic.
    var color = input - vec3<f32>(offset * toe);
    let peak = max(color.r, max(color.g, color.b));
    if peak < 0.76 { return color; }
    let compressed_peak = 1.0 - 0.0576 / (peak - 0.52);
    color *= compressed_peak / peak;
    let white_mix = 1.0 - 1.0 / (0.15 * (peak - compressed_peak) + 1.0);
    // Neutral highlights still roll to white. A chromatic sun (gold, orange,
    // rose) keeps its hue, or the disk clips to white inside a colored sky.
    let sat = clamp(1.0 - min(color.r, min(color.g, color.b)) / max(compressed_peak, 1e-4), 0.0, 1.0);
    // Only up to ordinary highlight levels: a saturated sky band (peak 2-5)
    // and fire keep their hue, but the solar disc (peak ~30+) rolls to pale
    // gold. Holding hue at every level mapped disc and sky to one orange.
    let keep_hue = smoothstep(0.28, 0.62, sat) * (1.0 - smoothstep(6.0, 24.0, peak));
    return mix(color, vec3<f32>(compressed_peak), white_mix * (1.0 - keep_hue));
}

// A restrained split-tone gives depth to the neutral tonemap: cool skylight in
// the shadows and a warm solar bias in the highlights. The old frame was
// technically correct but read flat because every luminance band shared the
// same hue.
fn split_tone(c: vec3<f32>) -> vec3<f32> {
    let y = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
    let shadow = 1.0 - smoothstep(0.06, 0.52, y);
    let highlight = smoothstep(0.42, 0.94, y);
    if params.motion.z > 0.5 {
        return c * (vec3<f32>(1.0) + vec3<f32>(0.035, -0.025, 0.065) * shadow
            + vec3<f32>(0.035, 0.015, -0.025) * highlight);
    }
    let tint = vec3<f32>(1.0)
        + vec3<f32>(-0.034, 0.006, 0.052) * shadow
        + vec3<f32>(0.028, 0.010, -0.018) * highlight;
    return c * tint;
}

fn sample_hdr(uv: vec2<f32>) -> vec3<f32> {
    return max(textureSampleLevel(scene, linear_sampler, uv, 0.0).rgb, vec3<f32>(0.0));
}

// AgX filmic tone-mapper (Blender / Troy Sobotka inset + sigmoid + outset)
// for photographic light/shadow response: deep rich forest interiors, natural
// green-to-olive tonal roll-off, and clean highlight desaturation without neon clipping.
fn agx_default_contrast_approx(x: vec3<f32>) -> vec3<f32> {
    let x2 = x * x;
    let x4 = x2 * x2;
    return 15.5 * x4 * x2
        - 40.14 * x4 * x
        + 31.96 * x4
        - 6.868 * x2 * x
        + 0.4298 * x2
        + 0.1191 * x
        - 0.00232;
}

fn agx_tonemap(val: vec3<f32>) -> vec3<f32> {
    let agx_mat = mat3x3<f32>(
        vec3<f32>(0.842479062253094, 0.0423282422610123, 0.0423756549057051),
        vec3<f32>(0.0784335999999992, 0.878468636469772, 0.0784336),
        vec3<f32>(0.0792237451477643, 0.0791661274605434, 0.879142973793104),
    );
    let agx_mat_inv = mat3x3<f32>(
        vec3<f32>(1.19687900512017, -0.0528968517574562, -0.0529716355144438),
        vec3<f32>(-0.0980208811401368, 1.15190312990417, -0.0980434501171241),
        vec3<f32>(-0.0990297440797205, -0.0989611768448433, 1.15107367264116),
    );
    let min_ev = -12.47393;
    let max_ev = 4.026069;
    var c = agx_mat * max(val, vec3<f32>(1e-6));
    c = clamp(log2(c), vec3<f32>(min_ev), vec3<f32>(max_ev));
    c = (c - min_ev) / (max_ev - min_ev);
    c = agx_default_contrast_approx(c);
    c = clamp(agx_mat_inv * c, vec3<f32>(0.0), vec3<f32>(1.0));
    // Subtle punchy photographic contrast curve (preserves deep forest shade & crisp highlights)
    let l = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
    c = mix(vec3<f32>(l), pow(c, vec3<f32>(1.08)), 1.04);
    return clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
}

// `sky` is 1 for pixels at far depth (sky and cloud). Their colour is the
// atmosphere's result: they get the tonemap and the event wash, and none of the
// saturation, split-tone or vibrance terms that grade the ground.
fn grade_color(c: vec3<f32>, sky: f32) -> vec3<f32> {
    // Sky coverage is a per-pixel fraction, so blend both the tone-map toe and
    // the scene/sky grade smoothly to eliminate silhouette flicker and halo steps.
    let sky_w = smoothstep(0.35, 0.65, sky);
    let stylized = params.motion.z > 0.5;
    let neutral = neutral_tonemap(c, mix(SHADOW_TOE, 1.0, sky_w));
    // Photoreal mode uses AgX filmic tone-mapping for natural highlight roll-off and
    // deep forest shadow separation; Stylized mode preserves Khronos Neutral + art grade.
    let mapped = select(agx_tonemap(c * 1.15), neutral, stylized);
    let event_wash = mix(vec3<f32>(1.0), max(params.grade.rgb, vec3<f32>(0.0)), clamp(params.grade.w, 0.0, 1.0));
    let sky_result = mapped * event_wash;
    if sky_w >= 0.999 {
        return sky_result;
    }
    if !stylized {
        // Photoreal grade: preserve clean AgX colour science without artificial vibrance boost.
        let grey = dot(mapped, vec3<f32>(0.2126, 0.7152, 0.0722));
        let vision = smoothstep(0.05, 0.45, grey);
        let sat = mix(min(params.resolve.y, 0.96), 0.98, vision);
        let scene_result = mix(vec3<f32>(grey), mapped, sat) * event_wash;
        return mix(scene_result, sky_result, sky_w);
    }
    let grey = dot(mapped, vec3<f32>(0.2126, 0.7152, 0.0722));
    // Colour returns gradually with luminance as a surface gets brighter.
    // Apply the same adaptation curve across hues.
    let vision = smoothstep(0.09, 0.58, grey);
    let saturation = mix(params.resolve.y, max(params.resolve.y, 1.0), vision);
    var graded = split_tone(mix(vec3<f32>(grey), mapped, saturation));
    // Sky events (blood moon, ember dusk, violet hour) wash the whole frame, so
    // terrain, water and cloud all sit in the same coloured light.
    graded *= event_wash;
    // Selective vibrance: lift the less-saturated sky and cloud chroma without
    // pushing already vivid grass or spell colours into neon. This is the
    // difference between a flat "all saturation" slider and an art grade.
    let hi = max(graded.r, max(graded.g, graded.b));
    let lo = min(graded.r, min(graded.g, graded.b));
    let sat = (hi - lo) / max(hi, 1e-4);
    let gain = 1.0 + 0.08 * (1.0 - smoothstep(0.18, 0.82, sat));
    let scene_result = mix(vec3<f32>(dot(graded, vec3<f32>(0.2126, 0.7152, 0.0722))), graded, gain);
    return mix(scene_result, sky_result, sky_w);
}

fn sample_color(uv: vec2<f32>) -> vec3<f32> {
    return grade_color(sample_hdr(uv) * scene_exposure(), 0.0);
}

fn luma(c: vec3<f32>) -> f32 {
    // Perceptual contrast from the linear scene sample.
    return sqrt(max(dot(c, vec3<f32>(0.299, 0.587, 0.114)), 0.0));
}

// Golden-angle disk: angle = i * 2.3999632, radius = sqrt((i + 0.5) / 12).
const SSAO_DISK = array<vec2<f32>, 12>(
    vec2<f32>(0.204124145, 0.000000000),
    vec2<f32>(-0.260699260, 0.238821892),
    vec2<f32>(0.039904174, -0.454687794),
    vec2<f32>(0.328594579, 0.428593361),
    vec2<f32>(-0.603011408, -0.106664154),
    vec2<f32>(0.571224981, -0.363366694),
    vec2<f32>(-0.191063468, 0.710747084),
    vec2<f32>(-0.364379143, -0.701589510),
    vec2<f32>(0.790556741, 0.288709841),
    vec2<f32>(-0.822442395, 0.339492523),
    vec2<f32>(0.396471373, -0.847236951),
    vec2<f32>(0.292982751, 0.934074109),
);

// Screen-space ambient occlusion from the depth buffer. A tap closer to the eye
// than the centre occludes it. The test uses depth ratios, since
// z_tap / z_centre = d_centre / d_tap for reverse-Z, so it needs no near plane
// and is independent of voxel scale. Gaps past the falloff are ignored, so far
// silhouettes cannot halo onto near geometry. `pixel` is in depth-buffer texels.
fn ssao_factor(pixel: vec2<f32>) -> f32 {
    if params.motion.y <= 0.0 { return 1.0; }
    let dims = vec2<i32>(textureDimensions(scene_depth));
    let max_px = dims - vec2<i32>(1);
    let centre = clamp(vec2<i32>(pixel), vec2<i32>(0), max_px);
    let d_centre = textureLoad(scene_depth, centre, 0);
    if (d_centre <= 0.0) {
        return 1.0; // far plane: sky
    }
    let radius = 11.0 * clamp(f32(dims.y) / 1080.0, 0.6, 2.0);
    // Interleaved gradient noise rotates the disc per pixel, so 12 taps average
    // into fine grain instead of a fixed pattern.
    let spin = fract(52.9829189 * fract(0.06711056 * pixel.x + 0.00583715 * pixel.y)) * 6.2831853;
    let axis = vec2<f32>(cos(spin), sin(spin)) * radius;
    let rotation = mat2x2<f32>(axis, vec2<f32>(-axis.y, axis.x));
    var occluded = 0.0;
    for (var i: u32 = 0u; i < 12u; i = i + 1u) {
        let offset = vec2<i32>(rotation * SSAO_DISK[i]);
        let tap = clamp(centre + offset, vec2<i32>(0), max_px);
        let d_tap = textureLoad(scene_depth, tap, 0);
        if (d_tap <= 0.0) {
            continue;
        }
        // Positive when the tap is nearer the eye than the centre.
        let gap = 1.0 - d_centre / d_tap;
        // Thresholds sit above the depth slope of a flat plane seen at a grazing
        // angle, so open ground is not darkened; only real steps occlude.
        occluded += smoothstep(0.02, 0.10, gap) * (1.0 - smoothstep(0.12, 0.35, gap));
    }
    // Fade SSAO smoothly to 1.0 on distant mountains and globe tiles (reverse-Z).
    let dist_fade = smoothstep(0.0012, 0.008, d_centre);
    return 1.0 - SSAO_STRENGTH * params.motion.y * dist_fade * occluded / 12.0;
}

// Screen-space directional contact shadows: short 8-tap reverse-Z raymarch toward
// the screen-space sun direction to ground grass blades, wildflowers, boulders,
// vehicle tires, and tree bases with crisp micro-shadows that shadow cascades miss.
fn contact_shadow_factor(uv: vec2<f32>, pixel: vec2<f32>) -> f32 {
    if params.motion.y <= 0.0 { return 1.0; }
    let sun_up = smoothstep(0.03, 0.16, params.horizon.z);
    if sun_up <= 0.001 { return 1.0; }
    let dims = vec2<i32>(textureDimensions(scene_depth));
    let max_px = dims - vec2<i32>(1);
    let centre = clamp(vec2<i32>(pixel), vec2<i32>(0), max_px);
    let d_centre = textureLoad(scene_depth, centre, 0);
    if d_centre <= 0.002 { return 1.0; }
    let to_sun = params.sun.xy - uv;
    let sun_len = length(to_sun);
    if sun_len < 1e-4 { return 1.0; }
    // Direction in depth-buffer pixel space toward the sun
    let sun_dir_px = (to_sun / sun_len) * vec2<f32>(f32(dims.x), f32(dims.y));
    let dir_norm = sun_dir_px / max(length(sun_dir_px), 1e-4);
    let max_march_px = 20.0 * clamp(f32(dims.y) / 1080.0, 0.65, 1.85);
    let jitter = fract(52.9829189 * fract(0.06711056 * pixel.x + 0.00583715 * pixel.y));
    var hit = 0.0;
    for (var i: u32 = 0u; i < 8u; i = i + 1u) {
        let t = (f32(i) + 0.35 + jitter * 0.65) / 8.0;
        let tap = clamp(vec2<i32>(pixel + dir_norm * (t * max_march_px)), vec2<i32>(0), max_px);
        let d_tap = textureLoad(scene_depth, tap, 0);
        if d_tap <= 0.0 { continue; }
        let gap = 1.0 - d_centre / d_tap;
        // Tight contact window: occluder must sit slightly closer than the surface
        // without causing distant foreground objects to cast false halos.
        let occ = smoothstep(0.004, 0.014, gap) * (1.0 - smoothstep(0.032, 0.075, gap));
        hit = max(hit, occ * (1.0 - t * 0.45));
    }
    let dist_fade = smoothstep(0.002, 0.014, d_centre);
    let strength = 0.28 * sun_up * dist_fade * clamp(params.motion.y, 0.0, 1.0);
    return 1.0 - hit * strength;
}

// Sublime landscape grade, after John Martin's panoramas. The picture is lit
// by one light: a blazing source, a luminous horizon band beneath it and beams
// fanning through the gaps in the cloud. Sky, cloud and land all answer to that
// one field, so the sky vault and the framing masses sink into shadow while the
// distance glows. Then one painted palette over everything: bistre and umber in
// the land's darks, slate in the sky's, an ochre glaze in the mid-tones, cream
// in the lights. It runs on the tone-mapped colour, uses only smooth ramps (no
// bands), and returns the input untouched at strength 0.
const MARTIN_LUMA = vec3<f32>(0.2126, 0.7152, 0.0722);
const SHAFT_TAPS: u32 = 28u;

// A colour scaled to unit luminance, so `y * hue` keeps the value `y`.
fn unit_hue(c: vec3<f32>) -> vec3<f32> {
    return c / max(dot(c, MARTIN_LUMA), 1.0e-4);
}

// Screen-space light shafts: march from the pixel toward the sun and count the
// bright open sky along the way. Cloud gaps and ridge notches pass light, cloud
// bodies and terrain stop it, so beams fan out from every break.
fn light_shafts(screen_uv: vec2<f32>, aspect: f32, jitter: f32) -> f32 {
    var span = params.sun.xy - screen_uv;
    let len = length(span * vec2<f32>(aspect, 1.0));
    if (len < 1.0e-4) {
        return 1.0;
    }
    // An off-screen sun would spread the taps thin; beams enter from the edge.
    span *= min(len, 0.85) / len;
    let dims = vec2<i32>(textureDimensions(scene_depth));
    // Only open-sky taps count, so read them at the sky's exposure: the meter's
    // lift for dark ground must not push overcast cloud bodies over the beam
    // threshold. Same as scene_exposure() when the meter is off or cuts.
    let exposure = sky_exposure();
    var sum = 0.0;
    var total = 0.0;
    var w = 1.0;
    for (var i: u32 = 0u; i < SHAFT_TAPS; i = i + 1u) {
        let t = (f32(i) + jitter) / f32(SHAFT_TAPS);
        let p = clamp(screen_uv + span * t, vec2<f32>(0.0), vec2<f32>(1.0));
        let d = textureLoad(scene_depth, clamp(vec2<i32>(p * vec2<f32>(dims)), vec2<i32>(0), dims - vec2<i32>(1)), 0);
        let y = dot(sample_hdr(p) * exposure, MARTIN_LUMA);
        let open = select(0.0, 1.0, d <= 0.0) * smoothstep(0.45, 1.5, y);
        sum += open * w;
        total += w;
        w *= 0.94;
    }
    return sum / max(total, 1.0e-4);
}

// Share of the sun's own place on screen that is open sky. Behind a ridge the
// disc lights nothing in front of that ridge. Just past the frame edge the
// nearest edge texels stand in, easing to open, so the blaze does not pop as
// a hidden sun leaves the screen.
fn sun_disc_open(aspect: f32) -> f32 {
    let centre = params.sun.xy;
    let outside = max(max(-centre.x, centre.x - 1.0), max(-centre.y, centre.y - 1.0));
    if (outside >= 0.15) {
        return 1.0;
    }
    let dims = vec2<i32>(textureDimensions(scene_depth));
    let reach = vec2<f32>(0.012 / aspect, 0.012);
    var open = 0.0;
    for (var i: i32 = 0; i < 9; i = i + 1) {
        let uv = centre + vec2<f32>(f32(i % 3 - 1), f32(i / 3 - 1)) * reach;
        let texel = clamp(vec2<i32>(uv * vec2<f32>(dims)), vec2<i32>(0), dims - vec2<i32>(1));
        open += select(0.0, 1.0, textureLoad(scene_depth, texel, 0) <= 0.0);
    }
    return mix(open / 9.0, 1.0, smoothstep(0.0, 0.15, outside));
}

fn sublime_grade(c: vec3<f32>, screen_uv: vec2<f32>, aspect: f32, depth_px: vec2<f32>) -> vec3<f32> {
    let strength = clamp(params.sublime.w, 0.0, 1.0);
    if (strength <= 0.0) {
        return c;
    }
    let dims = vec2<i32>(textureDimensions(scene_depth));
    let d = textureLoad(scene_depth, clamp(vec2<i32>(depth_px), vec2<i32>(0), dims - vec2<i32>(1)), 0);
    let sky = d <= 0.0;
    let sky_w = select(0.0, 1.0, sky);
    // Reverse-Z depth is inversely proportional to view distance, so the
    // depth of a reference point 64 m ahead converts it without a near plane.
    let dist = select(1.0e6, 64.0 * params.sun.w / max(d, 1.0e-9), d > 0.0);
    let far = smoothstep(48.0, 1400.0, dist);
    // The held arm and wand sit within ~1.5 m; they keep most of their own
    // lighting so the viewmodel never sinks into the framing shadow.
    let world = smoothstep(1.5, 4.0, dist);
    let near = world * (1.0 - smoothstep(12.0, 160.0, dist));
    // Middle distance, where a uniform haze washes the land out.
    let mid = smoothstep(30.0, 140.0, dist) * (1.0 - smoothstep(2500.0, 9000.0, dist));

    let sun_vis = clamp(params.sun.z, 0.0, 1.0);
    let sun_tint = max(params.sublime.rgb, vec3<f32>(0.0));
    let to_sun = vec2<f32>((screen_uv.x - params.sun.x) * aspect, screen_uv.y - params.sun.y);
    let r2 = dot(to_sun, to_sun);
    let elevation = params.horizon.z;
    // Day fades in through twilight; a low sun is the golden, raking hour.
    let day = smoothstep(-0.10, 0.10, elevation);
    let low_sun = (1.0 - smoothstep(0.12, 0.55, elevation)) * day;
    // Signed height above the true horizon line, in screen UV.
    let horizon_y = params.horizon.x + params.horizon.y * (screen_uv.x - 0.5);
    let above = horizon_y - screen_uv.y;

    var col = max(c, vec3<f32>(0.0));
    let y0 = dot(col, MARTIN_LUMA);

    // Haze floor: in the middle distance, pale low-chroma pixels are fog
    // lifted over the land. Remove part of that lift (black-point pull with
    // gain compensation) so fields and hills regain their own value.
    // Chroma in perceptual (sqrt) space: a tinted sunset haze is strongly
    // chromatic in linear values but still reads as a pale veil.
    let pc = sqrt(col);
    let hi = max(pc.r, max(pc.g, pc.b));
    let chroma = (hi - min(pc.r, min(pc.g, pc.b))) / max(hi, 1.0e-4);
    let milky = mid * (1.0 - smoothstep(0.30, 0.60, chroma)) * smoothstep(0.20, 0.55, y0);
    let lift = 0.24 * milky;
    // Review aid (VOXEL_SUBLIME=2): near, middle-distance and haze masks as RGB.
    if (params.sublime.w > 1.5) { return vec3<f32>(near, mid, milky); }
    let veil = lift * mix(vec3<f32>(1.0), col / max(y0, 1.0e-4), 0.45);
    col = max(col - veil, vec3<f32>(0.0)) / (1.0 - lift * 0.85);

    // Mid-tone contrast in perceptual space, luminance only so hues stay put.
    // Below the pivot the push fades out, so shadows never crush to black.
    let y_mid = max(dot(col, MARTIN_LUMA), 0.0);
    let p = sqrt(y_mid);
    let dp = p - 0.45;
    let toe = select(smoothstep(0.18, 0.45, p), 1.0, dp > 0.0);
    let p2 = clamp(p + 0.26 * world * (1.0 - 0.5 * far) * dp * (1.0 - min(abs(dp) * 1.6, 1.0)) * toe * (1.0 - milky), 0.0, 1.2);
    col *= (p2 * p2) / max(y_mid, 1.0e-5);

    // ---- One light field: the focus every mass in the picture answers to.
    let core = exp(-r2 * 16.0);
    let halo = exp(-r2 * 2.6);
    let broad = exp(-r2 * 0.55);
    let dx = (screen_uv.x - params.sun.x) * aspect;
    // The luminous horizon: a band of light under the source, widest at a low
    // sun and strongest beneath it. It is air, so it lies over land and sky.
    let band_w = 0.07 + 0.09 * low_sun;
    let band = exp(-(above * above) / (band_w * band_w));
    let horizon_glow = band * mix(0.40, 1.0, exp(-dx * dx * 0.9) * sun_vis) * day;
    let field = clamp(sun_vis * (0.62 * halo + 0.38 * broad) + horizon_glow * 0.65, 0.0, 1.0);
    // With the source far off screen the frame keeps an even key instead of
    // sinking into shadow; with it in view the shadows deepen around it.
    let off = max(abs(params.sun.xy - vec2<f32>(0.5)) - vec2<f32>(0.5), vec2<f32>(0.0));
    let source_in_frame = sun_vis * exp(-dot(off, off) * 6.0);
    let shadow_key = mix(0.96, 0.80, source_in_frame * mix(0.6, 1.0, low_sun));
    let key = mix(shadow_key, 1.07, field);
    // Lift only where there is headroom: pale haze and bright cloud keep
    // their value instead of washing toward white.
    let y_key = dot(col, MARTIN_LUMA);
    let gain = select(key, 1.0 + (key - 1.0) * (1.0 - smoothstep(0.30, 0.85, y_key)), key > 1.0);
    col *= mix(1.0, gain, max(world, sky_w) * 0.85 + 0.15);

    // The sky vault darkens upward, away from the light, toward slate.
    let vault = sky_w * smoothstep(0.02, 0.85, above) * (1.0 - halo * sun_vis);
    col *= 1.0 - 0.30 * vault * mix(0.30, 1.0, max(low_sun, 1.0 - day));
    let slate = unit_hue(vec3<f32>(0.78, 0.86, 1.06));
    col = mix(col, dot(col, MARTIN_LUMA) * slate, vault * 0.25);

    // ---- One palette. Darks: bistre on the land, slate in the sky and in the
    // far ranges turned away from the light. Mids: an ochre glaze that warms
    // with the light. Lights: cream.
    let y = dot(col, MARTIN_LUMA);
    let dark_w = 1.0 - smoothstep(0.02, 0.24, y);
    let mid_w = smoothstep(0.05, 0.30, y) * (1.0 - smoothstep(0.38, 0.80, y));
    let high_w = smoothstep(0.45, 0.95, y);
    let umber = unit_hue(vec3<f32>(1.30, 0.92, 0.58));
    let cool_dark = max(sky_w, far * (1.0 - field) * 0.75);
    let dark_hue = mix(umber, slate, clamp(max(cool_dark, 1.0 - day), 0.0, 1.0));
    col = mix(col, y * dark_hue, dark_w * 0.32 * max(world, sky_w));
    col *= mix(vec3<f32>(1.0), vec3<f32>(1.06, 1.0, 0.88), mid_w * mix(0.45, 1.0, field) * day);
    let cream = unit_hue(mix(vec3<f32>(1.06, 1.0, 0.80), sun_tint + vec3<f32>(0.35), 0.35));
    col = mix(col, dot(col, MARTIN_LUMA) * cream, high_w * 0.25 * day);
    // Painted greens lean warm and painted blues toward slate, without
    // draining the grass and sky of their colour.
    let g_ex = max(col.g - max(col.r, col.b), 0.0);
    col += vec3<f32>(0.20, -0.03, -0.03) * g_ex;
    let b_ex = max(col.b - max(col.r, col.g), 0.0);
    col += vec3<f32>(0.06, 0.03, -0.18) * b_ex;
    col = max(col, vec3<f32>(0.0));

    // ---- The source itself: a blazing core and its halo, carried by the
    // distance and the sky, never painted over the near ground.
    let pale = mix(sun_tint, vec3<f32>(1.0, 0.97, 0.88), 0.55);
    let carry = mix(0.12, 1.0, max(far, sky_w));
    let y_glow = dot(col, MARTIN_LUMA);
    // A tight core only: a wide additive halo whitened the whole sun side of
    // the frame and buried the hills and haze beneath it.
    // Past r2 = 0.3 the blaze is under 1/250; skip the disc taps there.
    if (sun_vis > 0.01 && r2 < 0.3) {
        let blaze = (exp(-r2 * 40.0) * 0.45 + core * 0.10) * sun_vis * sun_disc_open(aspect)
            * carry * mix(1.0, 0.40, smoothstep(0.50, 0.90, y_glow));
        col += clamp(pale * blaze, vec3<f32>(0.0), vec3<f32>(1.0)) * (vec3<f32>(1.0) - clamp(col, vec3<f32>(0.0), vec3<f32>(1.0)));
    }

    // ---- Beams through the cloud gaps. They live in the air between the eye
    // and the surface, so they cross the far land as well as the sky.
    if (params.horizon.w > 0.0 && sun_vis > 0.01) {
        let jitter = fract(52.9829189 * fract(0.06711056 * depth_px.x + 0.00583715 * depth_px.y));
        let shaft = light_shafts(screen_uv, aspect, jitter);
        let air = select(smoothstep(30.0, 900.0, dist), 1.0, sky);
        // Light and shadow rays both: an open path brightens the air, a
        // blocked one darkens it, so beams read as structure, not added glow.
        let beam_w = air * sun_vis * exp(-r2 * 0.7) * mix(0.5, 1.0, low_sun) * params.horizon.w;
        col *= vec3<f32>(1.0) + beam_w * (shaft - 0.55) * 0.5 * unit_hue(pale);
    }

    // ---- Repoussoir: the near ground and the frame's edges settle into warm
    // shadow, so the eye travels in toward the light.
    let shade = smoothstep(0.015, 0.08, y) * (1.0 - smoothstep(0.08, 0.40, y));
    col = mix(col, col * umber * 0.20 + col * 0.72, near * shade * 0.40 * day);
    let e = vec2<f32>((screen_uv.x - 0.5) * 2.0, (screen_uv.y - 0.5) * 2.0);
    let edge = smoothstep(0.50, 1.25, length(e));
    col *= 1.0 - 0.16 * edge * (1.0 - field) * max(world, sky_w);
    let low_frame = smoothstep(0.62, 1.05, screen_uv.y) * (1.0 - far) * world;
    col *= 1.0 - 0.12 * low_frame;

    return mix(c, col, strength);
}

fn bloom_weight(c: vec3<f32>, threshold: f32) -> vec3<f32> {
    // Read exposed HDR before the tone curve compresses the peak. Use the
    // strongest channel so a saturated orange flame still contributes.
    let peak = max(c.r, max(c.g, c.b));
    let knee = smoothstep(threshold * 0.8, threshold * 1.25, peak);
    return c * (knee * min(1.0, 2.5 / max(peak, 1e-4)));
}

fn resolve_color(position: vec4<f32>) -> vec4<f32> {
    let scene_size = vec2<f32>(textureDimensions(scene));
    let texel = 1.0 / scene_size;
    let scale = max(params.style.x, 0.1);
    let source_scale = vec2<f32>(scale, select(scale, params.motion.w, params.motion.w > 0.0));
    if params.resolve.w > 0.5 {
        // Debug views stay at native resolution and keep their diagnostic
        // colours. Posterizing them would destroy the very values they expose.
        return vec4<f32>(sample_hdr(position.xy * texel * source_scale), 1.0);
    }

    // The pass renders one output texel per art pixel. Convert that texel to
    // the centre of its scene block; the present pass then upscales it with an
    // exact integer nearest lookup. UI is composited after presentation, so
    // text and HUD remain native-resolution.
    // Art-pixel size in scene texels. Below 1 the scene is smaller than the window
    // and this pass upsamples it.
    // Fragment position already includes the half-pixel centre. Adding 0.5
    // here blends adjacent texels at native resolution and offsets depth/AO.
    let source_pixel = (position.xy + select(vec2<f32>(0.0), vec2<f32>(0.5),
        REFERENCE_RESOLVE_OFFSET)) * source_scale;
    let screen_uv = clamp(
        source_pixel / scene_size,
        vec2<f32>(0.0),
        vec2<f32>(1.0),
    );
    var uv = screen_uv;
    let aspect = scene_size.x / max(scene_size.y, 1.0);
    let screen_centered = vec2<f32>((screen_uv.x - 0.5) * aspect, screen_uv.y - 0.5);
    let sample_stride = source_scale * texel;
    let zone_amount = clamp(params.zone_veil.w, 0.0, 1.0);
    let magic_amount = clamp(params.magic.w * max(params.zone_look.w, 0.0), 0.0, 1.0);
    let magic_tint = max(params.magic.rgb, vec3<f32>(0.0));
    if (magic_amount > 0.001) {
        // Screen-space arcane lens: the image bends around the centre while
        // keeping every sample snapped to the same pixel block.
        let centered = screen_uv - vec2<f32>(0.5);
        let radius = length(screen_centered);
        let spiral = vec2<f32>(-centered.y, centered.x)
            * sin(radius * 22.0 - params.style2.z * 2.6);
        let ripple = vec2<f32>(
            sin(params.style2.z * 1.7 + uv.y * 15.0),
            cos(params.style2.z * 1.3 + uv.x * 17.0),
        );
        uv = clamp(
            uv + (spiral * 0.0032 + ripple * 0.0013)
                * magic_amount * smoothstep(0.04, 0.70, radius),
            vec2<f32>(0.0),
            vec2<f32>(1.0),
        );
    }
    if (zone_amount > 0.001 && params.zone_look.z > 0.01) {
        // Zone swirl: slow, low-amplitude drift that is stronger at the edges.
        let zr = length(screen_centered);
        let zt = params.style2.z * (0.4 + params.zone_look.y * 0.5);
        uv = clamp(
            uv + vec2<f32>(sin(zt + uv.y * 9.0), cos(zt * 0.8 + uv.x * 11.0))
                * 0.0018 * params.zone_look.z * zone_amount * smoothstep(0.1, 0.8, zr),
            vec2<f32>(0.0),
            vec2<f32>(1.0),
        );
    }
    let vignette_centered = screen_centered;
    let depth_dims = vec2<i32>(textureDimensions(scene_depth));
    let depth_max = depth_dims - vec2<i32>(1);
    let depth_here = textureLoad(scene_depth, clamp(vec2<i32>(uv * vec2<f32>(depth_dims)), vec2<i32>(0), depth_max), 0);
    let is_sky = select(0.0, 1.0, depth_here <= 0.0);
    let exp_scene = scene_exposure();
    let exp_sky = sky_exposure();
    let exposure = select(exp_scene, exp_sky, depth_here <= 0.0);
    let hdr_center = sample_hdr(uv) * exposure;
    // Lean tier zeroes bloom, SSAO and the contour: no neighbour is consumed
    // except the dark blend, so reuse the centre and save four taps + grades.
    let need_neighbours = params.style2.x > 0.0 || params.style.w > 0.0 || params.motion.y > 0.0;
    var hdr_north = hdr_center;
    var hdr_south = hdr_center;
    var hdr_west = hdr_center;
    var hdr_east = hdr_center;
    var center = grade_color(hdr_center, is_sky);
    var north = center;
    var south = center;
    var west = center;
    var east = center;
    if (need_neighbours) {
        // Expose and grade each neighbour with its own sky/depth classification so
        // terrain pixels bordering sky never over-expose sky neighbours by 1.47x
        // and trigger false silhouette halos or contour edges.
        let uv_n = clamp(uv - vec2<f32>(0.0, sample_stride.y), vec2<f32>(0.0), vec2<f32>(1.0));
        let uv_s = clamp(uv + vec2<f32>(0.0, sample_stride.y), vec2<f32>(0.0), vec2<f32>(1.0));
        let uv_w = clamp(uv - vec2<f32>(sample_stride.x, 0.0), vec2<f32>(0.0), vec2<f32>(1.0));
        let uv_e = clamp(uv + vec2<f32>(sample_stride.x, 0.0), vec2<f32>(0.0), vec2<f32>(1.0));
        let sky_n = select(0.0, 1.0, textureLoad(scene_depth, clamp(vec2<i32>(uv_n * vec2<f32>(depth_dims)), vec2<i32>(0), depth_max), 0) <= 0.0);
        let sky_s = select(0.0, 1.0, textureLoad(scene_depth, clamp(vec2<i32>(uv_s * vec2<f32>(depth_dims)), vec2<i32>(0), depth_max), 0) <= 0.0);
        let sky_w = select(0.0, 1.0, textureLoad(scene_depth, clamp(vec2<i32>(uv_w * vec2<f32>(depth_dims)), vec2<i32>(0), depth_max), 0) <= 0.0);
        let sky_e = select(0.0, 1.0, textureLoad(scene_depth, clamp(vec2<i32>(uv_e * vec2<f32>(depth_dims)), vec2<i32>(0), depth_max), 0) <= 0.0);
        hdr_north = sample_hdr(uv_n) * select(exp_scene, exp_sky, sky_n > 0.5);
        hdr_south = sample_hdr(uv_s) * select(exp_scene, exp_sky, sky_s > 0.5);
        hdr_west = sample_hdr(uv_w) * select(exp_scene, exp_sky, sky_w > 0.5);
        hdr_east = sample_hdr(uv_e) * select(exp_scene, exp_sky, sky_e > 0.5);
        north = grade_color(hdr_north, sky_n);
        south = grade_color(hdr_south, sky_s);
        west = grade_color(hdr_west, sky_w);
        east = grade_color(hdr_east, sky_e);
    }

    // Noita-style glow: two stacked halo layers around bright scene light.
    // The tight ring keeps torches and emissive voxels chunky; the wide ring
    // lets spells and lanterns bleed a soft, saturated colour into nearby dark
    // pixels. Each tap is still one block, so the halo never becomes a
    // native-resolution Gaussian smear.
    var bloom = vec3<f32>(0.0);
    let bloom_strength = max(params.style2.x, 0.0);
    if (bloom_strength > 0.0) {
        let threshold = max(params.style2.y, 0.001);
        let tight = (bloom_weight(hdr_north, threshold) + bloom_weight(hdr_south, threshold)
            + bloom_weight(hdr_west, threshold) + bloom_weight(hdr_east, threshold)) * 0.25;

        let wide_radius = max(sample_stride * 5.0, 0.006 * scene_size.y * texel);
        let wide_offsets = array<vec2<f32>, 8>(
            vec2<f32>( 0.707,  0.707), vec2<f32>(-0.707,  0.707),
            vec2<f32>( 0.707, -0.707), vec2<f32>(-0.707, -0.707),
            vec2<f32>( 1.0, 0.0), vec2<f32>(-1.0,  0.0),
            vec2<f32>( 0.0, 1.0), vec2<f32>( 0.0, -1.0),
        );
        var wide = vec3<f32>(0.0);
        var wide_peak = 0.0;
        var surround = vec3<f32>(0.0);
        for (var i: u32 = 0u; i < 8u; i = i + 1u) {
            let tap_uv = clamp(uv + wide_offsets[i] * wide_radius, vec2<f32>(0.0), vec2<f32>(1.0));
            let tap = sample_hdr(tap_uv) * exposure;
            let bright = bloom_weight(tap, threshold);
            wide += bright;
            wide_peak = max(wide_peak, max(bright.r, max(bright.g, bright.b)));
            surround += min(tap, vec3<f32>(1.0));
        }
        wide *= 0.125;
        surround *= 0.125;
        // A lone bright block must not become a floating cross. The centre only
        // joins when its neighbourhood already carries light.
        let support = smoothstep(threshold * 0.35, threshold, wide_peak);
        bloom = tight * 0.58 + wide * 0.60 + bloom_weight(hdr_center, threshold) * support * 0.16;
        // Glow marks light that stands out from its surroundings (a torch in a
        // cave, a spell in dusk). Where the whole neighbourhood is already
        // bright, as in daylit sky, snow or sand, it only washes the frame out,
        // so fade it down. A small residual keeps the sun disk's halo.
        let ambient_bright = smoothstep(0.42, 0.78, luma(surround));
        bloom *= mix(1.0, 0.03, ambient_bright);
    }
    let n = luma(north);
    let s = luma(south);
    let w = luma(west);
    let e = luma(east);

    // In near-black regions, a single sampled texel can pop between block
    // positions as the camera moves. Blend toward the block average only in
    // the dark; lit surfaces keep their crisp pixel-art colour.
    let dark = 1.0 - smoothstep(0.015, 0.18, luma(center));
    if (dark > 0.0) {
        let block_average = (center + north + south + west + east) * 0.2;
        center = mix(center, block_average, dark * 0.35);
    }
    let m = luma(center);
    let low = min(m, min(min(n, s), min(w, e)));
    let high = max(m, max(max(n, s), max(w, e)));
    let contrast = high - low;

    // A block-scale dark contour gives voxel silhouettes a drawn edge in Stylized/Retro mode,
    // while Photoreal mode keeps razor-clean lens silhouettes without dark outlines.
    let contour_weight = select(0.0, clamp(params.style.w, 0.0, 1.0), params.motion.z > 0.5);
    let edge = smoothstep(0.12, 0.36, contrast) * contour_weight;
    // Screen-blend the glow: it brightens dark pixels fully but approaches 1.0
    // asymptotically on bright ones, so adding bloom can never clip the frame.
    // Occlusion darkens the lit scene only; the bloom glow added below stays intact.
    // Depth follows the same lens/swirl as scene colour, including at reduced
    // scene resolution. Otherwise contact shadows slide away during spells.
    let scene_px = uv * scene_size;
    let base_color = center * (1.0 - edge) * ssao_factor(scene_px) * contact_shadow_factor(uv, scene_px);
    let glow = clamp(bloom * bloom_strength, vec3<f32>(0.0), vec3<f32>(1.0));
    var color = base_color + glow * (vec3<f32>(1.0) - clamp(base_color, vec3<f32>(0.0), vec3<f32>(1.0)));
    // Disabled sublime_grade (ochre mid-tone glaze) for clean, crisp natural colors.

    // A restrained vignette keeps the pixelated light sources focused without
    // turning the frame into a dark tunnel.
    let vignette = clamp(params.style2.w, 0.0, 0.5);
    if (vignette > 0.0) {
        let radius = dot(vignette_centered, vignette_centered) * 2.0;
        color *= 1.0 - vignette * smoothstep(0.18, 1.0, radius);
    }

    if (zone_amount > 0.001) {
        let luma = dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
        color = mix(color, vec3<f32>(luma), clamp(params.zone_look.x, 0.0, 0.9) * zone_amount);
        // Pulse is time based so cadence is independent of frame rate.
        let pulse = 0.5 + 0.5 * sin(params.style2.z * 6.2832 * params.zone_look.y);
        let veil = max(params.zone_veil.rgb, vec3<f32>(0.0));
        // Multiplicative so bright lights keep their own colour; additive
        // lift keeps pure black from staying dead in a lit layer.
        color = mix(color, color * (0.55 + 0.9 * veil), zone_amount * 0.55);
        color += veil * zone_amount * (0.004 + 0.006 * pulse);
    }

    if (magic_amount > 0.001) {
        // Spell grade: a restrained radial lens, edge-weighted chromatic
        // separation, a slow colour wash, one expanding arcane shock ring and
        // fine radial filaments. Everything is time-based, not frame-based, so
        // the effect keeps the same cadence at low frame rates.
        let radius = length(screen_centered);
        let edge = smoothstep(0.10, 0.68, radius);
        let chroma = sample_stride * (0.55 + magic_amount * 2.1) * mix(0.35, 1.0, edge);
        let red_shift = sample_color(clamp(
            uv + vec2<f32>(chroma.x, chroma.y * 0.30),
            vec2<f32>(0.0), vec2<f32>(1.0))).r;
        let blue_shift = sample_color(clamp(
            uv - vec2<f32>(chroma.x * 0.70, chroma.y),
            vec2<f32>(0.0), vec2<f32>(1.0))).b;
        color.r = mix(color.r, red_shift, magic_amount * (0.26 + edge * 0.24));
        color.b = mix(color.b, blue_shift, magic_amount * (0.26 + edge * 0.24));

        let angle = atan2(screen_centered.y, screen_centered.x);
        let phase = params.style2.z * 2.1 + radius * 13.0;
        let trip = vec3<f32>(
            0.5 + 0.5 * sin(phase),
            0.5 + 0.5 * sin(phase + 2.094),
            0.5 + 0.5 * sin(phase + 4.188),
        );
        color = mix(color, color * (0.80 + 0.44 * trip) + magic_tint * 0.022,
            magic_amount * 0.24);

        // Screen-edge aurora and a single outward ring keep the frame feeling
        // charged without turning into a constant full-screen filter.
        let aura = edge * magic_amount;
        color += magic_tint * aura
            * (0.014 + 0.008 * sin(params.style2.z * 2.4 + radius * 19.0));
        let ring_t = fract(params.style2.z * 0.53);
        let ring = exp(-pow((radius - ring_t * 0.92) * 18.0, 2.0))
            * (1.0 - ring_t) * magic_amount;
        color += magic_tint * ring * 0.045;

        let filaments = pow(max(
            0.0,
            sin(angle * 7.0 + radius * 31.0 - params.style2.z * 3.6)
        ), 6.0);
        color += magic_tint * filaments * edge * magic_amount * 0.022;
        color += magic_tint * exp(-radius * radius * 26.0) * magic_amount * 0.026;
    }

    let boost = clamp(params.motion.x, 0.0, 1.0);
    if (boost > 0.001) {
        // Movement boost screen (after Mycopunk's BoostScreen): radial speed
        // streaks and a red/cyan smear at the frame edge, clear in the centre
        // so aim is never obscured. Streaks are angular bins that scroll
        // outward on the clock, so they read as motion at any frame rate.
        let radius = length(screen_centered);
        let edge = smoothstep(0.22, 0.75, radius);
        let dir = screen_centered / max(radius, 1e-4);
        let smear = dir * sample_stride * (1.5 + 4.5 * boost) * edge;
        let r = sample_color(clamp(uv + smear, vec2<f32>(0.0), vec2<f32>(1.0))).r;
        let b = sample_color(clamp(uv - smear, vec2<f32>(0.0), vec2<f32>(1.0))).b;
        color.r = mix(color.r, r, boost * 0.6);
        color.b = mix(color.b, b, boost * 0.6);
        let angle = atan2(screen_centered.y, screen_centered.x);
        // Thin lanes (about 0.7 degrees), one in four lit: long tapered
        // needles, not blocks. Faster boost scrolls them faster and longer.
        let lane_pos = angle * 80.0;
        let lane = floor(lane_pos);
        let lane_seed = fract(sin(lane * 12.9898) * 43758.5453);
        let across = abs(fract(lane_pos) - 0.5) * 2.0;
        let phase = fract(radius * 1.3
            - params.style2.z * (2.5 + lane_seed * 2.0) * (0.6 + boost) + lane_seed * 7.0);
        let head = mix(0.72, 0.45, boost);
        let streak = smoothstep(head, 1.0, phase) * (1.0 - smoothstep(0.35, 1.0, across))
            * step(0.75, lane_seed);
        let line = streak * edge * edge * boost;
        color = mix(color, vec3<f32>(0.92, 0.96, 1.0), line * 0.30);
        color *= 1.0 - edge * boost * 0.10;
    }

    // Optional native-scale reconstruction remains available when pixel scale
    // is 1 and the user has antialiasing enabled.
    if (scale <= 1.5 && params.resolve.z > 0.5 && contrast >= max(0.055, high * 0.16)) {
        let horizontal = abs(n + s - 2.0 * m) > abs(w + e - 2.0 * m);
        let neighbor = select(
            select(west, east, abs(e - m) > abs(w - m)),
            select(north, south, abs(s - m) > abs(n - m)),
            horizontal,
        );
        let average = (n + s + w + e) * 0.25;
        let subpixel = smoothstep(0.10, 0.65, abs(average - m) / max(contrast, 0.001));
        color = mix(color, neighbor, subpixel * 0.22);
    }

    // A smooth local neighbourhood is the signature of sky, horizon haze and
    // soft fog. Preserve those as continuous 8-bit gradients; keep the palette
    // identity on high-contrast surfaces where it reads as deliberate art.
    // Preserve smooth photographic gradients in Photoreal mode (params.motion.z <= 0.5)
    // and on sky/clouds/low-contrast areas in Stylized mode so bayer8 never creates grids.
    let preserve_smooth = params.motion.z <= 0.5 || is_sky > 0.5 || contrast < 0.095 + bloom_strength * 0.015;
    // Stacked final treatment: block sampling -> two-scale glow -> contour ->
    // vignette -> spell grade -> selective palette -> fine dither.
    return vec4<f32>(pixel_finish(color, position.xy, preserve_smooth), 1.0);
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return resolve_color(position);
}

@fragment
fn fs_native(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let resolved = resolve_color(position);
    // Match the reference RGBA16Float intermediate's precision without its
    // full-screen store, texture read, allocation or second render pass.
    let rg = unpack2x16float(pack2x16float(resolved.rg));
    let ba = unpack2x16float(pack2x16float(resolved.ba));
    let color = max(vec3<f32>(rg, ba.x), vec3<f32>(0.0));
    if params.resolve.w > 0.5 { return vec4<f32>(color, 1.0); }
    let key = vec2<i32>(position.xy) % vec2<i32>(textureDimensions(write_noise));
    let noise = textureLoad(write_noise, key, 0).r - 0.5;
    return vec4<f32>(dithered_surface_write(color, noise), 1.0);
}
