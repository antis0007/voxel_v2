// ============================================================
// underwater_shared.wgsl
//
// Environment seen from a submerged camera, shared by the sky pass (empty
// pixels) and the terrain pass (haze and caustics on solid surfaces).
//
// Camera medium: zero in air, 1 + depth in metres in water, -1 in lava.
//
//  * Snell's window: a bright refracted view of the sky inside the 48.6 degree
//    cone overhead, total internal reflection (a dim mirror of the water body)
//    outside it, and shimmer from the moving surface.
//  * Volumetric sun shafts: the refracted sun is marched back to the surface
//    and modulated by the same caustic web that lights the sea floor.
//  * Beer-Lambert absorption that drains red first and darkens with depth.
// ============================================================

// One bit per voxel in a window around the camera. origin.w is the edge
// length; zero means the window has not been uploaded yet.
struct TorchBlockage {
    origin: vec4<i32>,
    words: array<u32>,
};
@group(1) @binding(2) var<storage, read> torch_block: TorchBlockage;

// Word offsets in `torch_block.words`, sized for the largest window
// (render/torch_occlusion.rs `MAX_DIM`): voxel bits, one bit per 4-voxel
// block, then the sorted extinguished cell list.
const TORCH_COARSE_WORD = 192u * 192u * 192u / 32u;
const TORCH_EXTINGUISHED_WORD = TORCH_COARSE_WORD + 48u * 48u * 48u / 32u;

// `d` is a voxel relative to the window origin.
const TORCH_FAR_TABLE = TORCH_EXTINGUISHED_WORD + 1u + 262144u * 3u;
const TORCH_FAR_DATA = TORCH_FAR_TABLE + 1024u * 4u;

fn far_torch_chunk_word(coord: vec3<i32>) -> u32 {
    let bits = bitcast<vec3<u32>>(coord);
    let hash = bits.x * 0x9e3779b1u ^ bits.y * 0x85ebca77u ^ bits.z * 0xc2b2ae3du;
    var bucket = (hash ^ (hash >> 16u)) & 1023u;
    for (var probe = 0; probe < 1024; probe += 1) {
        let entry = TORCH_FAR_TABLE + bucket * 4u;
        let slot = torch_block.words[entry + 3u];
        if slot == 0u { return 0u; }
        let key = vec3<u32>(torch_block.words[entry], torch_block.words[entry + 1u], torch_block.words[entry + 2u]);
        if all(bits == key) { return TORCH_FAR_DATA + (slot - 1u) * 1040u; }
        bucket = (bucket + 1u) & 1023u;
    }
    return 0u;
}

fn blockage_solid(d: vec3<i32>, allow_far: bool, far_page: u32) -> bool {
    let dim = torch_block.origin.w;
    if any(d < vec3<i32>(0)) || any(d >= vec3<i32>(dim)) {
        if !allow_far { return false; }
        let cell = d + torch_block.origin.xyz;
        // Terrain outside the resident masks is unknown. Treat it as blocked
        // so a distant torch never lights through an unstreamed wall.
        if far_page == 0u { return true; }
        let q = vec3<u32>(cell & vec3<i32>(31));
        let i = q.x + 32u * (q.z + 32u * q.y);
        return (torch_block.words[far_page + (i >> 5u)] & (1u << (i & 31u))) != 0u;
    }
    let span = u32(dim);
    let i = u32(d.x) + span * (u32(d.z) + span * u32(d.y));
    return (torch_block.words[i >> 5u] & (1u << (i & 31u))) != 0u;
}

// `b` is a 4-voxel block relative to the window origin.
fn blockage_block(b: vec3<i32>, allow_far: bool, far_page: u32) -> bool {
    let dim = torch_block.origin.w / 4;
    if any(b < vec3<i32>(0)) || any(b >= vec3<i32>(dim)) {
        if !allow_far { return false; }
        let cell = b * 4 + torch_block.origin.xyz;
        if far_page == 0u { return true; }
        let q = vec3<u32>(cell & vec3<i32>(31)) >> vec3<u32>(2u);
        let i = q.x + 8u * (q.z + 8u * q.y);
        return (torch_block.words[far_page + 1024u + (i >> 5u)] & (1u << (i & 31u))) != 0u;
    }
    let span = u32(dim);
    let i = u32(b.x) + span * (u32(b.z) + span * u32(b.y));
    return (torch_block.words[TORCH_COARSE_WORD + (i >> 5u)] & (1u << (i & 31u))) != 0u;
}

fn axis_step(rd: f32, origin: f32, map: i32) -> vec3<f32> {
    if rd > 1e-6 {
        let inv = 1.0 / rd;
        return vec3<f32>(1.0, (f32(map) + 1.0 - origin) * inv, inv);
    }
    if rd < -1e-6 {
        let inv = 1.0 / rd;
        return vec3<f32>(-1.0, (f32(map) - origin) * inv, -inv);
    }
    return vec3<f32>(0.0, 1e30, 1e30);
}

// Same cells as render/torch_occlusion.rs `blocked`: skip the air cell in front
// of the face and the flame's own cell. An opaque voxel on the way stops the ray.
// A 4-voxel block with no opaque voxel is crossed in one step, so a ray through
// open air costs a quarter of the reads.
fn ray_hits_opaque(from_w: vec3<f32>, to_w: vec3<f32>, allow_far: bool) -> bool {
    if torch_block.origin.w <= 0 { return false; }
    // Window-local voxels. The origin is whole, so the subtraction is exact and
    // the cells are unchanged; the block exit below needs the small magnitudes.
    let window = vec3<f32>(torch_block.origin.xyz);
    let from_v = from_w - window;
    let to_v = to_w - window;
    let delta = to_v - from_v;
    let len = length(delta);
    if len < 0.5 { return false; }
    let rd = delta / len;
    var map = vec3<i32>(floor(from_v));
    let end = vec3<i32>(floor(to_v));
    if all(map == end) { return false; }
    let sx = axis_step(rd.x, from_v.x, map.x);
    let sy = axis_step(rd.y, from_v.y, map.y);
    let sz = axis_step(rd.z, from_v.z, map.z);
    var tmax = vec3<f32>(sx.y, sy.y, sz.y);
    let step = vec3<i32>(i32(sx.x), i32(sy.x), i32(sz.x));
    let tdelta = vec3<f32>(sx.z, sy.z, sz.z);
    let ahead = vec3<f32>(rd > vec3<f32>(0.0)) * 4.0;
    var first = true;
    var occupied = vec3<i32>(-1073741824);
    var far_coord = occupied;
    var far_page = 0u;
    // 160 steps: torch_occlusion.rs `STEPS`. The walk ends at `len` first
    // unless the light is far in voxels, as at 0.25 m.
    for (var i = 0; i < 160; i++) {
        if all(map == end) { return false; }
        let block = map >> vec3<u32>(2u);
        if any(block != occupied) {
            if allow_far && (any(map < vec3<i32>(0)) || any(map >= vec3<i32>(torch_block.origin.w))) {
                let coord = (map + torch_block.origin.xyz) >> vec3<u32>(5u);
                if any(coord != far_coord) {
                    far_coord = coord;
                    far_page = far_torch_chunk_word(coord);
                }
            }
            if blockage_block(block, allow_far, far_page) {
                occupied = block;
            } else {
                // Leave through the nearest far face of this clear block.
                let face = vec3<f32>(block * 4) + ahead;
                var leave = 1e30;
                if abs(rd.x) > 1e-6 { leave = min(leave, (face.x - from_v.x) / rd.x); }
                if abs(rd.y) > 1e-6 { leave = min(leave, (face.y - from_v.y) / rd.y); }
                if abs(rd.z) > 1e-6 { leave = min(leave, (face.z - from_v.z) / rd.z); }
                leave += 1e-3;
                if leave >= len { return false; }
                map = vec3<i32>(floor(from_v + rd * leave));
                tmax = vec3<f32>(axis_step(rd.x, from_v.x, map.x).y,
                    axis_step(rd.y, from_v.y, map.y).y, axis_step(rd.z, from_v.z, map.z).y);
                first = false;
                continue;
            }
        }
        if !first && blockage_solid(map, allow_far, far_page) { return true; }
        first = false;
        if tmax.x <= tmax.y && tmax.x <= tmax.z {
            if tmax.x > len { return false; }
            map.x += step.x;
            tmax.x += tdelta.x;
        } else if tmax.y <= tmax.z {
            if tmax.y > len { return false; }
            map.y += step.y;
            tmax.y += tdelta.y;
        } else {
            if tmax.z > len { return false; }
            map.z += step.z;
            tmax.z += tdelta.z;
        }
    }
    return allow_far;
}

const UW_REFRACT: f32 = 0.75;      // n_air / n_water
const UW_SHAFT_STEPS: i32 = 8;
// Cosine of the critical angle measured from the surface normal.
const UW_WINDOW_COS: f32 = 0.661;

fn uw_active() -> bool {
    return cam.camera_pos.w > 0.5;
}

// Entering water must not create an outdoor light source inside closed rock.
// Use the same camera enclosure contract as the sky pass; local receiver
// visibility below further gates caustics and the added surface bounce.
fn uw_sky_visibility() -> f32 {
    return 1.0 - clamp(light.sky_art[1].w, 0.0, 1.0);
}

fn lava_eye_active() -> bool {
    return cam.camera_pos.w < -0.5;
}

fn uw_surface_y() -> f32 {
    return cam.camera_pos.y + max(cam.camera_pos.w - 1.0, 0.0);
}

fn uw_hash(p: vec2<f32>) -> f32 {
    var q = fract(p * vec2<f32>(0.1031, 0.1030));
    q += dot(q, q.yx + vec2<f32>(33.33));
    return fract((q.x + q.y) * q.x);
}

fn uw_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = uw_hash(i);
    let b = uw_hash(i + vec2<f32>(1.0, 0.0));
    let c = uw_hash(i + vec2<f32>(0.0, 1.0));
    let d = uw_hash(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

// Shared wave phases and seeded warp for air and underwater rendering.
fn surface_hash(p: vec2<f32>) -> f32 {
    let cell = vec2<i32>(floor(p));
    var h = (bitcast<u32>(cell.x) * 0x9e3779b9u)
        ^ (bitcast<u32>(cell.y) * 0x85ebca6bu) ^ cam.scene_seed.x;
    h = (h ^ (h >> 16u)) * 0x7feb352du;
    h = (h ^ (h >> 15u)) * 0x846ca68bu;
    return f32((h ^ (h >> 16u)) >> 8u) * (1.0 / 16777216.0);
}

fn surface_noise_grad(p: vec2<f32>) -> vec3<f32> {
    let cell = floor(p);
    let f = fract(p);
    // Quintic reconstruction is C2 at cell boundaries. The analytic gradient
    // matches the scalar field exactly, including at negative coordinates.
    let w = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let dw = 30.0 * f * f * (f - 1.0) * (f - 1.0);
    let a = surface_hash(cell);
    let b = surface_hash(cell + vec2<f32>(1.0, 0.0));
    let c = surface_hash(cell + vec2<f32>(0.0, 1.0));
    let d = surface_hash(cell + vec2<f32>(1.0));
    let k1 = b - a;
    let k2 = c - a;
    let k3 = a - b - c + d;
    let value = a + k1 * w.x + k2 * w.y + k3 * w.x * w.y;
    let gradient = dw * vec2<f32>(k1 + k3 * w.y, k2 + k3 * w.x);
    return vec3<f32>(value, gradient);
}

fn surface_noise(p: vec2<f32>) -> f32 {
    return surface_noise_grad(p).x;
}

const OCEAN_SWELL_DIRECTION: vec2<f32> = vec2<f32>(0.83, 0.558);

// A narrow directional band with a slower energy envelope. Phase and group
// velocity differ, so crests grow and die as they move through each packet.
// xy = negative height gradient, z = height, w = horizontal compression.
fn water_wave_packet(
    xz: vec2<f32>, dir: vec2<f32>, k: f32, amplitude: f32, phase_offset: f32,
    t: f32, footprint: f32,
) -> vec4<f32> {
    let resolved = 1.0 - smoothstep(0.9, 2.6, k * footprint);
    if resolved <= 0.0 { return vec4<f32>(0.0); }
    let omega = sqrt(9.81 * k);
    let across = dot(xz, vec2<f32>(-dir.y, dir.x));
    let along = dot(xz, dir);
    let group = k * along * 0.19 - omega * t * 0.095 + phase_offset;
    let flank = k * across * 0.28 + phase_offset * 1.7;
    let flank_phase = flank + group * 0.21;
    let flank_cos = cos(flank_phase);
    let envelope = 0.50 + 0.43 * cos(group) * flank_cos;
    // Bend the front across the packet so adjacent crests open and close in
    // arcs. Use that phase for the height, highlights, and foam compression.
    let phase = k * along - omega * t + phase_offset + 0.52 * sin(flank_phase);
    let height = amplitude * envelope * resolved;
    let crest = cos(phase);
    // A bound harmonic sharpens crests and fills troughs without another phase.
    let shape = crest + 0.13 * (2.0 * crest * crest - 1.0) * resolved;
    let across_dir = vec2<f32>(-dir.y, dir.x);
    let phase_gradient = k * (dir + (dir * (0.19 * 0.21) + across_dir * 0.28) * (0.52 * flank_cos));
    let slope = phase_gradient * (sin(phase) * height * (1.0 + 0.52 * crest * resolved));
    return vec4<f32>(slope, height * shape, height * k * shape);
}

fn water_packet_variance(footprint: f32) -> f32 {
    let k = vec4<f32>(0.24, 0.37, 0.59, 0.91);
    let a = vec4<f32>(0.31, 0.20, 0.115, 0.057);
    let resolved = 1.0 - smoothstep(vec4<f32>(0.9), vec4<f32>(2.6), k * footprint);
    let slope = k * a;
    // Mean squared envelope of the near-wave packets.
    return 0.15 * dot(slope * slope, 1.0 - resolved * resolved);
}

fn water_surface_packets(xz: vec2<f32>, t: f32, footprint: f32) -> vec4<f32> {
    // The longest packet is the last to disappear. Do not compute its
    // shared noise warp once even that band is smaller than a pixel.
    if footprint * 0.24 >= 2.6 { return vec4<f32>(0.0); }
    // One continuous world-space warp breaks the four trains' repeated cross
    // pattern. Shared by displacement and normals, with no per-tile UV reset.
    // It replaces eight nested sine evaluations in the packet phase/envelope.
    let drift = vec2<f32>(0.37, -0.23) * t;
    let bend = vec2<f32>(surface_noise((xz - drift) * 0.013),
        surface_noise((xz - drift) * 0.019 + vec2<f32>(31.7, -19.3))) - 0.5;
    let q = xz + bend * 5.0;
    return water_wave_packet(q, vec2<f32>(0.88, 0.475), 0.24, 0.31, 0.3, t, footprint)
        + water_wave_packet(q, vec2<f32>(0.31, -0.951), 0.37, 0.20, 1.8, t, footprint)
        + water_wave_packet(q, vec2<f32>(-0.69, 0.724), 0.59, 0.115, 3.2, t, footprint)
        + water_wave_packet(q, vec2<f32>(-0.54, -0.842), 0.91, 0.057, 4.9, t, footprint);
}

const OCEAN_SWELL_K: vec4<f32> = vec4<f32>(0.047, 0.081, 0.135, 0.193);
const OCEAN_SWELL_HEIGHT: vec4<f32> = vec4<f32>(0.84, 0.56, 0.39, 0.30);

fn ocean_swell_energy(depth: f32, wind: f32, exposure: f32, marine: f32) -> f32 {
    // Swell can have travelled into locally calm weather. The bed damps the
    // long trains as the shoreward breaker takes over in the shallows.
    return smoothstep(0.25, 1.7, depth) * mix(0.38, 0.92, wind) * exposure * marine;
}

// Long swell uses the same packets for displacement and shading. A fixed
// spatial warp curves their fronts and keeps their phase stable through gusts.
fn ocean_swell_packets(xz: vec2<f32>, t: f32, footprint: f32) -> vec4<f32> {
    if footprint * OCEAN_SWELL_K.x >= 2.6 { return vec4<f32>(0.0); }
    let bend = vec2<f32>(surface_noise(xz / 132.0),
        surface_noise(xz / 109.0 + vec2<f32>(17.2, -31.6))) - 0.5;
    let q = xz + bend * 52.0;
    return water_wave_packet(q, OCEAN_SWELL_DIRECTION, OCEAN_SWELL_K.x, OCEAN_SWELL_HEIGHT.x, 2.4, t, footprint)
        + water_wave_packet(q, vec2<f32>(0.94, 0.342), OCEAN_SWELL_K.y, OCEAN_SWELL_HEIGHT.y, 0.7, t, footprint)
        + water_wave_packet(q, vec2<f32>(0.44, 0.898), OCEAN_SWELL_K.z, OCEAN_SWELL_HEIGHT.z, 5.1, t, footprint)
        + water_wave_packet(q, vec2<f32>(0.66, -0.751), OCEAN_SWELL_K.w, OCEAN_SWELL_HEIGHT.w, 3.3, t, footprint);
}

fn ocean_swell_variance(footprint: f32) -> f32 {
    let resolved = 1.0 - smoothstep(vec4<f32>(0.9), vec4<f32>(2.6), OCEAN_SWELL_K * footprint);
    let slope = OCEAN_SWELL_K * OCEAN_SWELL_HEIGHT;
    return 0.15 * dot(slope * slope, 1.0 - resolved * resolved);
}

// Three overlapping patches reconstruct continuous slopes. RMS normalization
// keeps the ripple energy consistent at patch centres and joins.
const WATER_RIPPLE_K: vec2<f32> = vec2<f32>(2.9, 8.1);
const WATER_RIPPLE_SLOPE: vec2<f32> = vec2<f32>(0.71, 0.36);

fn water_ripple_patch(xz: vec2<f32>, cell: vec2<f32>, t: f32,
    wind: vec2<f32>, amplitude: vec2<f32>,
) -> vec2<f32> {
    let origin = vec2<f32>(cell.x + cell.y * 0.5, cell.y * 0.8660254) * 4.0;
    let seed = uw_hash(cell);
    let tilt = (seed - 0.5) * 0.95;
    let across = vec2<f32>(-wind.y, wind.x);
    let a = normalize(wind + across * tilt);
    let b = normalize(wind - across * (0.54 + tilt));
    let p = xz - origin;
    let phase = seed * 6.2831853;
    return a * (amplitude.x * sin(dot(a, p) * WATER_RIPPLE_K.x - 5.33 * t + phase))
        + b * (amplitude.y * sin(dot(b, p) * WATER_RIPPLE_K.y - 8.91 * t - phase * 1.71));
}

fn water_ripple_slope(xz: vec2<f32>, t: f32, wind: vec2<f32>, amplitude: vec2<f32>) -> vec2<f32> {
    let y = xz.y * 0.2886751;
    let q = vec2<f32>(xz.x * 0.25 - y * 0.5, y);
    let cell = floor(q);
    let f = fract(q);
    let upper = f.x + f.y > 1.0;
    let a = select(cell, cell + 1.0, upper);
    let w = select(vec3<f32>(1.0 - f.x - f.y, f.x, f.y),
        vec3<f32>(f.x + f.y - 1.0, 1.0 - f.y, 1.0 - f.x), upper);
    let weight = w * w * (3.0 - 2.0 * w);
    return (weight.x * water_ripple_patch(xz, a, t, wind, amplitude)
        + weight.y * water_ripple_patch(xz, cell + vec2<f32>(1.0, 0.0), t, wind, amplitude)
        + weight.z * water_ripple_patch(xz, cell + vec2<f32>(0.0, 1.0), t, wind, amplitude))
        * inverseSqrt(dot(weight, weight));
}

struct WaterOpticalProfile {
    extinction: vec3<f32>,
    scattering: vec3<f32>,
};

// Use the still surface height in both the air and submerged render paths.
fn water_marine_weight(height: f32, scale: f32) -> f32 {
    let sea_surface = cam.coverage.y + scale;
    return 1.0 - smoothstep(0.15 * scale, 0.65 * scale, abs(height - sea_surface));
}

fn water_suspended_sediment(xz: vec2<f32>, surface_height: f32, marine: f32) -> f32 {
    let minerals = uw_noise(xz / 340.0);
    let lowland = 1.0 - smoothstep(4.0, 40.0, surface_height - cam.coverage.y);
    let freshwater = mix(0.08, 0.24, lowland) + minerals * mix(0.40, 0.55, lowland);
    return mix(freshwater, 0.10 + 0.56 * minerals, marine);
}

// Metre-scale coefficients. Suspended minerals add a pale scattering veil;
// dissolved organics absorb blue light and retain the amber/olive palette.
fn uw_optical_profile(xz: vec2<f32>, surface_height: f32, marine: f32, sediment: f32) -> WaterOpticalProfile {
    let organic_noise = smoothstep(0.43, 0.84, uw_noise(xz / 108.0 + vec2<f32>(18.0, 31.0)));
    let low_basin = 1.0 - smoothstep(12.0, 78.0, surface_height - cam.coverage.y);
    let organic = (1.0 - marine) * organic_noise * mix(0.10, 1.0, low_basin);
    let freshwater = mix(vec3<f32>(0.295, 0.108, 0.075), vec3<f32>(0.26, 0.085, 0.13), low_basin);
    let absorption = mix(freshwater, vec3<f32>(0.46, 0.086, 0.050), marine)
        + organic * vec3<f32>(0.13, 0.35, 0.80);
    let suspended = sediment * sediment;
    let scatter = mix(vec3<f32>(0.017, 0.032, 0.030), vec3<f32>(0.012, 0.025, 0.038), marine)
        + suspended * vec3<f32>(0.14, 0.105, 0.064);
    return WaterOpticalProfile(absorption + scatter, scatter);
}

fn uw_camera_profile() -> WaterOpticalProfile {
    let scale = max(cam.world_params.x, 1e-6);
    let height = uw_surface_y();
    let marine = water_marine_weight(height, scale);
    let xz = cam.camera_pos.xz;
    return uw_optical_profile(xz, height, marine, water_suspended_sediment(xz, height, marine));
}

// Bright web where two drifting noise layers cross, like light focused by
// waves. Kept continuous: stepping the core drew contour bands in the light.
fn uw_caustic(p: vec2<f32>, t: f32) -> f32 {
    let r = mat2x2<f32>(0.80, -0.60, 0.60, 0.80);
    let a = uw_noise(p * 0.85 + vec2<f32>(t * 0.31, -t * 0.22));
    let b = uw_noise((r * p) * 1.20 + vec2<f32>(-t * 0.27, t * 0.35));
    let web = smoothstep(0.54, 0.92, 1.0 - abs(a - b) * 2.3);
    let broad_web = smoothstep(0.58, 0.90, 1.0 - abs(
        uw_noise(p * 0.33 + vec2<f32>(-t * 0.11, t * 0.17)) -
        uw_noise((r * p) * 0.41 + vec2<f32>(t * 0.09, -t * 0.13))) * 1.8);
    let focused = max(web, broad_web * 0.72);
    let fine = uw_noise(p * 2.6 + vec2<f32>(-t * 0.5, t * 0.4));
    return focused * (0.65 + 0.7 * fine);
}

// A distant web must become soft illumination, not crawling bright pixels.
// Fade to its approximate average before the finest noise layer aliases;
// fully unresolved receivers avoid all five noise evaluations.
fn uw_caustic_filtered(p: vec2<f32>, t: f32, footprint: f32) -> f32 {
    let resolved = 1.0 - smoothstep(0.12, 0.65, footprint);
    if resolved <= 0.0 { return 0.55; }
    return mix(0.55, uw_caustic(p, t), resolved);
}

// Direction sunlight travels once inside the water.
fn uw_sun_travel(sun_dir: vec3<f32>) -> vec3<f32> {
    return normalize(refract(-sun_dir, vec3<f32>(0.0, 1.0, 0.0), UW_REFRACT));
}

// Exact air-to-water dielectric reflectance, including grazing incidence.
fn water_interface_fresnel(cosine: f32) -> f32 {
    let ci = clamp(cosine, 0.0, 1.0);
    let ct = sqrt(max(1.0 - UW_REFRACT * UW_REFRACT * (1.0 - ci * ci), 0.0));
    let rs = (UW_REFRACT * ci - ct) / max(UW_REFRACT * ci + ct, 0.0001);
    let rp = (ci - UW_REFRACT * ct) / max(ci + UW_REFRACT * ct, 0.0001);
    return 0.5 * (rs * rs + rp * rp);
}

struct WaterFocusSample {
    slope: vec2<f32>,
    // Derivative of the upward normal slope: xx, xz, zz.
    curvature: vec3<f32>,
};

// Short gravity waves shared by the interface normal and refracted light.
// Incommensurate bands avoid an orthogonal interference grid. Derivatives
// are analytic, so the focusing field moves with the visible surface.
fn water_focus_sample(p: vec2<f32>, t: f32, footprint: f32) -> WaterFocusSample {
    if footprint >= 1.0 { return WaterFocusSample(vec2<f32>(0.0), vec3<f32>(0.0)); }
    let wind = local_surface_wind();
    let speed = length(wind);
    // Gusts change energy without rotating the world-space phase field.
    let heading = OCEAN_SWELL_DIRECTION;
    let across = vec2<f32>(-heading.y, heading.x);
    let x = vec4<f32>(0.96, 0.63, 0.91, -0.28);
    let z = vec4<f32>(0.28, -0.776595, -0.414608, 0.96);
    let k = vec4<f32>(2.3, 3.7, 5.9, 8.6);
    let resolved = 1.0 - smoothstep(vec4<f32>(0.7), vec4<f32>(2.3), k * footprint);
    let dx = heading.x * x + across.x * z;
    let dz = heading.y * x + across.y * z;
    // Long transverse modulation bends fronts into changing arcs instead of
    // infinite straight stripes. Include its first AND second derivatives
    // below, so refraction still follows the visible, curved ripple normals.
    let omega = sqrt(9.81 * k);
    let cross_k = k * 0.17;
    let bend_phase = (-dz * p.x + dx * p.y) * cross_k
        - omega * t * 0.07 + vec4<f32>(2.1, 5.3, 0.9, 3.7);
    let bend_sin = sin(bend_phase);
    let bend_cos = cos(bend_phase);
    let phase = (dx * p.x + dz * p.y) * k
        - omega * t + vec4<f32>(0.7, 2.8, 4.1, 5.6) + 1.35 * bend_sin;
    let energy = mix(0.24, 1.0, smoothstep(0.0, 7.0, speed)) * uw_sky_visibility();
    let amplitude = vec4<f32>(0.025, 0.017, 0.009, 0.005) * energy * resolved;
    let gx = k * dx - 1.35 * bend_cos * cross_k * dz;
    let gz = k * dz + 1.35 * bend_cos * cross_k * dx;
    let slope = amplitude * sin(phase);
    let curvature = amplitude * cos(phase);
    let bend_hessian = -1.35 * bend_sin * cross_k * cross_k * slope;
    return WaterFocusSample(vec2<f32>(dot(gx, slope), dot(gz, slope)),
        vec3<f32>(dot(gx * gx, curvature) + dot(dz * dz, bend_hessian),
            dot(gx * gz, curvature) - dot(dx * dz, bend_hessian),
            dot(gz * gz, curvature) + dot(dx * dx, bend_hessian)));
}

fn water_focus_variance(footprint: f32) -> f32 {
    let k = vec4<f32>(2.3, 3.7, 5.9, 8.6);
    let resolved = 1.0 - smoothstep(vec4<f32>(0.7), vec4<f32>(2.3), k * footprint);
    let energy = mix(0.24, 1.0, smoothstep(0.0, 7.0, length(local_surface_wind()))) * uw_sky_visibility();
    let slope = vec4<f32>(0.025, 0.017, 0.009, 0.005) * k * energy;
    // Mean squared transverse phase gradient adds 0.5 * (1.35 * 0.17)^2.
    return 0.51317 * dot(slope * slope, 1.0 - resolved * resolved);
}

// Sun visibility at the actual air/water entry, in the cascades' origin frame.
// One bilinear comparison per covered cascade; blend projection edges smoothly.
fn uw_surface_shadow(point: vec3<f32>) -> f32 {
    if (cam.scene_seed.w & 1u) != 0u { return 1.0; }
    let receiver = cam.eye_from_origin.xyz + point - cam.camera_pos.xyz;
    let view_depth = max(dot(point - cam.camera_pos.xyz, cam.camera_forward.xyz), 0.0);
    var remaining = 1.0;
    var visibility = 1.0;
    for (var i = 0; i < 5; i++) {
        let c = shadow.cascades[i];
        if i < 4 && view_depth >= c.far_plane { continue; }
        let position = c.light_view_proj * vec4<f32>(receiver, 1.0);
        let projected = position.xyz / max(position.w, 0.0001);
        let uv = projected.xy * vec2<f32>(0.5, -0.5) + 0.5;
        let edge = min(min(uv.x, uv.y), min(1.0 - uv.x, 1.0 - uv.y));
        if edge <= c.texel_size || projected.z <= 0.0 || projected.z >= 1.0 { continue; }
        let coverage = smoothstep(c.texel_size, max(c.texel_size * 5.0, 0.035), edge);
        let depth_coverage = select(1.0 - smoothstep(c.far_plane - max(shadow.blend_width, 0.001), c.far_plane, view_depth), 1.0, i == 4);
        let weight = remaining * min(coverage, depth_coverage);
        visibility += weight * (textureSampleCompareLevel(shadow_map, shadow_sampler, uv, i,
            projected.z - c.base_bias) - 1.0);
        remaining -= weight;
        if remaining < 0.001 { break; }
    }
    return clamp(visibility, 0.0, 1.0);
}

fn uw_light_visibility(receiver: vec3<f32>, entry: vec3<f32>) -> f32 {
    let above = uw_surface_shadow(entry + vec3<f32>(0.0, 0.03, 0.0));
    if above <= 0.001 { return 0.0; }
    // The same resident opacity data used by torch rays includes off-screen
    // banks and overhangs. Water is transparent in this occupancy map.
    if ray_hits_opaque(receiver * cam.world_params.y, entry * cam.world_params.y, false) { return 0.0; }
    return above;
}

struct WaterRayBundle {
    hit: vec2<f32>,
    jacobian: vec4<f32>,
};

fn water_refracted_derivative(n: vec3<f32>, inv_length: f32, slope_derivative: vec2<f32>, sun: vec3<f32>) -> vec3<f32> {
    let ds = vec3<f32>(slope_derivative.x, 0.0, slope_derivative.y);
    let dn = (ds - n * dot(n, ds)) * inv_length;
    let c = dot(n, -sun);
    let root = sqrt(max(1.0 - UW_REFRACT * UW_REFRACT * (1.0 - c * c), 0.001));
    return -(UW_REFRACT + UW_REFRACT * UW_REFRACT * c / root) * dot(dn, -sun) * n
        - (UW_REFRACT * c + root) * dn;
}

// Trace a small sunlight bundle through Snell refraction onto a horizontal
// receiver plane. Analytic differentials measure its projected footprint.
fn water_ray_bundle(q: vec2<f32>, t: f32, footprint: f32, depth: f32, sun: vec3<f32>) -> WaterRayBundle {
    let wave = water_focus_sample(q, t, footprint);
    let inv_length = inverseSqrt(1.0 + dot(wave.slope, wave.slope));
    let n = vec3<f32>(wave.slope.x, 1.0, wave.slope.y) * inv_length;
    let ray = refract(-sun, n, UW_REFRACT);
    let dx = water_refracted_derivative(n, inv_length, wave.curvature.xy, sun);
    let dz = water_refracted_derivative(n, inv_length, wave.curvature.yz, sun);
    let vertical = min(ray.y, -0.25);
    let jx = vec2<f32>(1.0, 0.0) - depth * (dx.xz * vertical - ray.xz * dx.y) / (vertical * vertical);
    let jz = vec2<f32>(0.0, 1.0) - depth * (dz.xz * vertical - ray.xz * dz.y) / (vertical * vertical);
    return WaterRayBundle(q - ray.xz * depth / vertical, vec4<f32>(jx, jz));
}

// Multiple inverse traces recover both sides of a folded light bundle.
// The finite receiver/solar footprint bounds energy at the fold. Unlike a
// noise mask, every contribution has a refracted path and its own shadow ray.
fn uw_refraction_focus(p: vec2<f32>, t: f32, footprint: f32, depth: f32, surface_y: f32, proxy_bed: bool) -> f32 {
    let resolved = 1.0 - smoothstep(0.08, 0.55, footprint);
    if resolved <= 0.0 || depth <= 0.0 { return 0.0; }
    let sun = normalize(light.sun_dir_intensity.xyz);
    let flat = uw_sun_travel(sun);
    let receiver_xz = p + flat.xz * depth / max(-flat.y, 0.25);
    let receiver = vec3<f32>(receiver_xz.x, surface_y - depth, receiver_xz.y);
    let initial = water_focus_sample(p, t, footprint);
    let h = initial.curvature;
    let angle = 0.5 * atan2(2.0 * h.y, h.x - h.z + 1e-7);
    let fold_axis = vec2<f32>(cos(angle), sin(angle));
    let reach = depth * (1.0 - UW_REFRACT) / max(-flat.y, 0.25);
    let split = reach * (abs(h.x) + 2.0 * abs(h.y) + abs(h.z)) > 0.60;
    let attempts = select(1, 3, split);
    let radius = max(0.025, footprint + depth * 0.00465);
    var roots: array<vec2<f32>, 3>;
    var count = 0;
    var irradiance = 0.0;
    for (var seed = 0; seed < attempts; seed++) {
        let offset = select(select(-0.42, 0.42, seed == 2), 0.0, seed == 0);
        var q = p + initial.slope * reach + fold_axis * offset;
        var ray: WaterRayBundle;
        for (var iteration = 0; iteration < 3; iteration++) {
            ray = water_ray_bundle(q, t, footprint, depth, sun);
            if iteration == 2 { break; }
            let error = ray.hit - receiver_xz;
            let j = ray.jacobian;
            let det = j.x * j.w - j.y * j.z;
            let safe_det = select(-1.0, 1.0, det >= 0.0) * max(abs(det), 0.12);
            let step = vec2<f32>(j.w * error.x - j.z * error.y, j.x * error.y - j.y * error.x) / safe_det;
            q -= step * min(1.0, 0.45 / max(length(step), 0.001));
        }
        let residual = length(ray.hit - receiver_xz);
        if residual > radius * 2.0 { continue; }
        var duplicate = false;
        for (var r = 0; r < count; r++) {
            if distance(q, roots[r]) < max(radius, 0.06) { duplicate = true; }
        }
        if duplicate { continue; }
        roots[count] = q;
        count++;
        let j = ray.jacobian;
        let determinant = j.x * j.w - j.y * j.z;
        let blur = 0.12 + radius * 1.6;
        let density = sqrt(1.0 + blur * blur) * inverseSqrt(determinant * determinant + blur * blur);
        let entry = vec3<f32>(q.x, surface_y, q.y);
        // The opacity grid stores whole solid voxels, while sand relief and
        // interpolated bed depths can lie inside their receiving voxel row.
        // Start above that row along the same light path, otherwise crossings
        // into adjacent floor cells cast a moving checkerboard on the bed.
        let cell = max(cam.world_params.x, 0.001);
        let bed_top = ceil(receiver.y / cell - 0.002) * cell + cell * 0.002;
        // Actual underwater fragments already identify their receiving face;
        // preserve their contact shadows. Only the above-water bed proxy needs
        // this coarse-row correction.
        let bias = select(0.0, clamp((bed_top - receiver.y) / max(entry.y - receiver.y, 0.001), 0.0, 1.0), proxy_bed);
        let shadow_receiver = mix(receiver, entry, bias);
        irradiance += density * (1.0 - smoothstep(radius, radius * 2.0, residual)) * uw_light_visibility(shadow_receiver, entry);
    }
    if count == 0 { return 0.0; }
    return clamp(irradiance - 1.0, -0.85, 3.0) * resolved;
}

fn uw_ambient(daylight: f32, depth: f32) -> vec3<f32> {
    let optics = uw_camera_profile();
    let tint = optics.scattering / optics.extinction;
    let column = exp(-optics.extinction * (0.38 * depth));
    return tint * mix(vec3<f32>(0.16), vec3<f32>(0.57), column)
        * mix(0.16, 1.0, daylight) * uw_sky_visibility();
}

fn uw_body_direction(dir: vec3<f32>, daylight: f32, depth: f32) -> vec3<f32> {
    let light_column = uw_ambient(daylight, depth);
    let upward = smoothstep(-0.44, 0.49, dir.y);
    let depth_weight = exp(-depth * 0.095) * daylight;
    // A pale opening overhead and quieter blue shadows below pick out the
    // submerged silhouette. Use one gradient for the backdrop and haze.
    let lower = vec3<f32>(0.51, 0.58, 0.72);
    let upper = vec3<f32>(1.02, 1.12, 1.22) + vec3<f32>(0.23, 0.25, 0.29) * depth_weight;
    return light_column * mix(lower, upper, upward);
}

fn uw_ray_pixel_span(dir: vec3<f32>) -> f32 {
    return max(length(dpdx(dir)), length(dpdy(dir)));
}

// The surface projection grows as depth / sin(elevation)^2 across a pixel.
// Fade unresolved detail before the horizon instead of sampling a long strip
// as one ripple. The elevation fade also covers the clamped projection below.
fn uw_interface_detail(elevation: f32, depth: f32, ray_pixel_span: f32) -> f32 {
    let y = max(elevation, 0.05);
    let footprint = depth * ray_pixel_span / (y * y);
    return smoothstep(0.025, 0.11, elevation) * (1.0 - smoothstep(0.12, 0.60, footprint));
}

// Finite water-segment integration, shared by empty rays and solid receivers.
// Both eye and sunlight paths use the same RGB extinction as the water body.
fn uw_single_scatter(dir: vec3<f32>, distance: f32, ray_pixel_span: f32, jitter: f32) -> vec3<f32> {
    let sun = normalize(light.sun_dir_intensity.xyz);
    let sun_col = light.sun_color_daylight.rgb * sky_transmittance_to_sun(sun.y)
        * light.sun_dir_intensity.w * uw_sky_visibility();
    if sun.y <= 0.05 || !any(sun_col > vec3<f32>(0.0)) { return vec3<f32>(0.0); }
    let depth = max(uw_surface_y() - cam.camera_pos.y, 0.0);
    var length_m = min(max(distance, 0.0), 36.0);
    if dir.y > 0.0 { length_m = min(length_m, depth / max(dir.y, 0.0001)); }
    if length_m <= 0.001 { return vec3<f32>(0.0); }
    let travel = uw_sun_travel(sun);
    let up = max(-travel.y, 0.25);
    let projection = -travel.xz / up;
    let optics = uw_camera_profile();
    let step_len = length_m / f32(UW_SHAFT_STEPS);
    let projected_step = (dir.xz - projection * dir.y) * step_len;
    // Keep samples away from endpoints; stable screen-space jitter breaks bands.
    let offset = mix(0.15, 0.85, jitter);
    var distance_m = step_len * offset;
    let h = max(depth - dir.y * distance_m, 0.0);
    var projected = cam.camera_pos.xz + projection * depth + projected_step * offset;
    var attenuation = exp(-optics.extinction * (distance_m + h / up));
    let attenuation_step = exp(-optics.extinction * step_len * (1.0 - dir.y / up));
    var integral = vec3<f32>(0.0);
    for (var i = 0; i < UW_SHAFT_STEPS; i = i + 1) {
        let point = cam.camera_pos.xyz + dir * distance_m;
        // Integrate the mean refracted bundle in the volume. Individual ripple
        // folds are smaller than this march's support; sampling their curvature
        // here aliases them into broad artificial stripes. Resolve those folds
        // only on the bed, where the pixel footprint is known.
        let entry = vec3<f32>(projected.x, uw_surface_y(), projected.y);
        let visibility = uw_light_visibility(point, entry);
        integral += attenuation * visibility;
        projected += projected_step;
        distance_m += step_len;
        attenuation *= attenuation_step;
    }
    // Normalized Henyey-Greenstein scattering: strongest looking toward the sun.
    let g = 0.72;
    let mu = clamp(dot(dir, -travel), -1.0, 1.0);
    let denominator = max(1.0 + g * g - 2.0 * g * mu, 0.001);
    let phase = (1.0 - g * g) / (12.5663706 * denominator * sqrt(denominator));
    return sun_col * optics.scattering * integral * step_len * phase;
}

// Radiance along `dir` where nothing solid is drawn. `jitter` in [0,1) breaks
// up the shaft sampling pattern.
fn uw_backdrop(dir: vec3<f32>, jitter: f32, ray_pixel_span: f32) -> vec3<f32> {
    let daylight = clamp(light.sun_color_daylight.w, 0.0, 1.0);
    let surface = uw_surface_y();
    let depth = max(surface - cam.camera_pos.y, 0.0);
    let t = light.torch_meta.y;
    let sun = normalize(light.sun_dir_intensity.xyz);
    let sun_col = light.sun_color_daylight.rgb * sky_transmittance_to_sun(sun.y)
        * light.sun_dir_intensity.w * uw_sky_visibility();

    var col = uw_body_direction(dir, daylight, depth);

    if dir.y > 0.02 {
        let detail = uw_interface_detail(dir.y, depth, ray_pixel_span);
        var slope = vec2<f32>(0.0);
        if detail > 0.0 {
            let hit = cam.camera_pos.xz + dir.xz * (depth / max(dir.y, 0.05));
            let footprint = depth * ray_pixel_span / max(dir.y * dir.y, 0.0025);
            let marine = water_marine_weight(surface, max(cam.world_params.x, 1e-6));
            let surface_wind = local_surface_wind();
            let speed = length(surface_wind);
            let wind = smoothstep(0.0, 7.0, speed);
            let outdoor = uw_sky_visibility();
            // No bed/current mesh metadata in the sky pass: approximate open
            // water exposure while retaining shared wave phases and filtering.
            let energy = wind * outdoor * mix(0.18, 1.0, marine);
            slope = water_surface_packets(hit, t, footprint).xy * energy;
            slope += ocean_swell_packets(hit, t, footprint).xy
                * ocean_swell_energy(depth, wind, outdoor, marine);
            slope += water_focus_sample(hit, t, footprint).slope;
            slope *= detail;
        }
        let local_up = normalize(vec3<f32>(slope.x, 1.0, slope.y));
        let cos_t = clamp(dot(dir, local_up), 0.02, 1.0);
        let sin_i_squared = max(1.0 - cos_t * cos_t, 0.0);
        let cos_o = sqrt(max(1.0 - sin_i_squared / (UW_REFRACT * UW_REFRACT), 0.0));
        let tangent = dir - local_up * dot(dir, local_up);
        let out_dir = normalize(tangent / UW_REFRACT + local_up * cos_o);

        // Inside the window (cos(critical) = 0.661) the sky shines through.
        let window_edge = clamp(0.008 + ray_pixel_span * 1.1, 0.008, 0.036);
        let window = smoothstep(UW_WINDOW_COS - window_edge, UW_WINDOW_COS + window_edge, cos_t);
        // The wave normal changes refraction, not the length of the ray to
        // the mean surface. Using cos_t here made absorption pulse with waves.
        let path = depth / max(dir.y, 0.02);
        let trans = exp(-max(uw_camera_profile().extinction, vec3<f32>(0.085)) * path);
        // Unpolarized dielectric Fresnel, including total internal reflection.
        // Preserve the reflected share inside the window as transmission
        // falls away; discarding that energy left a dark ring at its rim.
        let rs = (cos_t - UW_REFRACT * cos_o) / (cos_t + UW_REFRACT * cos_o);
        let rp = (UW_REFRACT * cos_t - cos_o) / (UW_REFRACT * cos_t + cos_o);
        let transmission = window * (1.0 - 0.5 * (rs * rs + rp * rp));
        var through = vec3<f32>(0.0);
        if transmission > 0.0 {
            var sky = atmosphere_color(out_dir) * uw_sky_visibility();
            sky += sun_col * pow(max(dot(out_dir, sun), 0.0), 420.0) * 3.0;
            // The whole sky squeezed into a cone, retaining the authored shimmer.
            through = sky * trans;
        }

        // Beyond it the surface is a mirror of the dim water body.
        let reflected = reflect(dir, local_up);
        let mirror = uw_body_direction(reflected, daylight, depth) * trans
            + uw_body_direction(dir, daylight, depth) * (vec3<f32>(1.0) - trans);
        col = mix(col, mix(mirror, through, transmission), smoothstep(0.02, 0.18, dir.y));
    }

    col += uw_single_scatter(dir, 36.0, ray_pixel_span, jitter);
    return col;
}

fn uw_backdrop_pixel(dir: vec3<f32>, ray_pixel_span: f32, pixel: vec2<f32>) -> vec3<f32> {
    let jitter = fract(dot(floor(pixel), vec2<f32>(0.754877666, 0.569840296)));
    return uw_backdrop(dir, jitter, ray_pixel_span);
}

// Cheap stand-in for the backdrop colour, used as the haze receiver_xz on solid fragments.
fn uw_haze(dir: vec3<f32>) -> vec3<f32> {
    let daylight = clamp(light.sun_color_daylight.w, 0.0, 1.0);
    let depth = max(uw_surface_y() - cam.camera_pos.y, 0.0);
    return uw_body_direction(dir, daylight, depth);
}

// Fade to the exact underwater backdrop before depth edges can read as a
// second shoreline. Near geometry retains its lighting and caustics.
fn uw_geometry_fade(dist: f32) -> f32 {
    return smoothstep(6.0, 18.0, dist);
}

// Absorption, scatter and caustic light for a submerged solid fragment.
fn uw_apply_fragment(
    lit: vec3<f32>,
    albedo: vec3<f32>,
    world_pos: vec3<f32>,
    normal: vec3<f32>,
    backdrop: vec3<f32>,
    dist: f32,
    sun_visibility: f32,
    ambient_visibility: f32,
    footprint_m: f32,
) -> vec3<f32> {
    let daylight = clamp(light.sun_color_daylight.w, 0.0, 1.0);
    let surface = uw_surface_y();
    let fragment_depth = max(surface - world_pos.y, 0.0);
    let t = light.torch_meta.y;
    let sun = normalize(light.sun_dir_intensity.xyz);
    let sun_col = light.sun_color_daylight.rgb * sky_transmittance_to_sun(sun.y)
        * light.sun_dir_intensity.w * uw_sky_visibility();

    var colour = lit;
    // Sunlight and skylight that reached this depth lost its reds on the way down.
    let extinction = uw_camera_profile().extinction;
    colour *= exp(-extinction * fragment_depth * 0.32);

    // Caustics: focused sunlight on faces that look toward the surface.
    if sun.y > 0.05 && fragment_depth > 0.0 && sun_visibility > 0.0 {
        let travel = uw_sun_travel(sun);
        let s = world_pos.xz + (-travel.xz) * (fragment_depth / max(-travel.y, 0.25));
        let facing = max(dot(normal, -travel), 0.0);
        let fade = exp(-0.13 * fragment_depth) * smoothstep(0.0, 0.65, fragment_depth);
        // Projecting a vertical face onto the sunlit surface stretches its
        // footprint; account for that before deciding which lines resolve.
        let caustic_footprint = footprint_m / max(-travel.y, 0.25);
        let web = uw_refraction_focus(s, t, caustic_footprint, fragment_depth, surface, false);
        let sun_transmission = exp(-extinction * fragment_depth / max(-travel.y, 0.25));
        colour += albedo * sun_col * sun_transmission * web * facing * fade * sun_visibility * daylight * 0.78;
        // Shallow ledges and the seabed near the waterline sit in the caustic
        // spill even where the depth fade above is still near zero. This is the
        // light that visibly wraps onto surrounding rocks and shore shelves.
        let spill = (1.0 - smoothstep(0.0, 1.35, fragment_depth))
            * smoothstep(0.0, 0.18, fragment_depth);
        if spill > 0.0 && facing > 0.0 {
            let web_scale = 2.1;
            let shallow_web = uw_caustic_filtered(s * web_scale, t, caustic_footprint * web_scale);
            colour += albedo * sun_col * sun_transmission * shallow_web * facing * spill
                * sun_visibility * daylight * 0.30;
        }
    }

    // Keep the texture of nearby surfaces readable under dim bounced light.
    let near = 1.0 - smoothstep(2.0, 8.0, dist);
    let bounced = uw_ambient(daylight, fragment_depth) * 0.50;
    let local_fill = vec3<f32>(0.15, 0.24, 0.28) * uw_sky_visibility() * mix(0.15, 1.0, daylight)
        * exp(-fragment_depth * 0.038) * near;
    let openness = max(clamp(ambient_visibility, 0.0, 1.0), uw_sky_visibility() * 0.45);
    colour += albedo * (bounced + local_fill) * (0.45 + 0.55 * max(normal.y, 0.0)) * openness;

    // Apply the eye-to-surface absorption and use the supplied water colour
    // for the light lost along that path.
    let transmission = exp(-max(extinction * 0.82, vec3<f32>(0.085)) * dist);
    return mix(backdrop, max(colour, vec3<f32>(0.0)), transmission);
}

/// Glowing suspension inside lava, with a short sightline through the melt.
fn lava_backdrop(dir: vec3<f32>) -> vec3<f32> {
    let t = light.torch_meta.y;
    let p = cam.camera_pos.xz + dir.xz * 0.65 + vec2<f32>(dir.y * 0.36, -dir.y * 0.48);
    let drift = vec2<f32>(t * 0.17, -t * 0.09);
    let flow = uw_noise(p * 4.5 + drift);
    let folds = uw_noise(p * 9.0 - drift + flow * 1.3);
    let glow = smoothstep(0.35, 0.78, 0.65 * flow + 0.35 * folds);
    return mix(vec3<f32>(0.07, 0.010, 0.002), vec3<f32>(0.28, 0.058, 0.006), glow);
}
