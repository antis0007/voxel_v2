// ============================================================
// fluid_surface_shared.wgsl
//
// Surface looks for water, fire, smoke, steam and loose powders. Animated
// terms are pure functions of position and the shared clock.
// Colours are linear reflectance or unit-scale emission, before lighting.
// ============================================================

// Reflections of sky and scene read darker than their sources.
const WATER_REFLECTION_GAIN: f32 = 0.80;

/// In-scattered colour of the water column above a bed `depth` metres down.
fn water_body_color(depth: f32, turbidity: f32, marine: f32) -> vec3<f32> {
    // Celadon and jade at the banks, petrol blue in the channel. Sediment
    // warms the shallows and takes some blue out of the deep water.
    let shoal = mix(vec3<f32>(0.047, 0.232, 0.182), vec3<f32>(0.104, 0.193, 0.128), turbidity);
    let channel = mix(vec3<f32>(0.021, 0.110, 0.122), vec3<f32>(0.013, 0.120, 0.154), marine);
    let clear_deep = mix(vec3<f32>(0.014, 0.047, 0.078), vec3<f32>(0.008, 0.046, 0.103), marine);
    let deep = mix(clear_deep, vec3<f32>(0.041, 0.055, 0.051), turbidity * 0.72);
    let body = mix(shoal, channel, smoothstep(0.22, 3.0, depth));
    return mix(body, deep, 1.0 - exp(-max(depth - 2.8, 0.0) * 0.27));
}

// Thin wash still carries the water colour. Only dense crowns reach ivory.
fn water_foam_color(coverage: f32) -> vec3<f32> {
    let dense = smoothstep(0.05, 0.42, coverage);
    return mix(vec3<f32>(0.30, 0.57, 0.58), vec3<f32>(0.86, 0.86, 0.77), dense);
}

// The scattered impact centres and clocks live in world space. Each ring
// damps before it reaches the edge of its cell, so rain has no visible tiling.
fn water_rain_slope(xz: vec2<f32>, t: f32, rain: f32) -> vec2<f32> {
    let cell_size = 0.65;
    let q = xz / cell_size;
    let cell = floor(q);
    let clock = t * 1.3 + uw_hash(cell) * 4.0;
    let cycle = floor(clock);
    let key = cell + vec2<f32>(cycle * 6.17, cycle * 3.21);
    let seed = uw_hash(key);
    let hit = smoothstep(seed - 0.08, seed + 0.08, rain);
    let age = fract(clock);
    let centre = vec2<f32>(0.5) + (vec2<f32>(seed, uw_hash(key + 17.5)) - 0.5) * 0.29;
    let delta = (fract(q) - centre) * cell_size;
    let distance = length(delta);
    let radius = age * 0.26;
    let offset = distance - radius;
    let ring = sin(offset * 150.0) * (1.0 - smoothstep(0.005, 0.027, abs(offset)));
    let lifetime = smoothstep(0.0, 0.08, age) * (1.0 - smoothstep(0.25, 0.76, age));
    return delta / max(distance, 0.012) * (ring * lifetime * hit);
}

/// Caustic gain on a submerged bed, with a bright core and softer shoulders.
fn water_bed_caustic(bed_xz: vec2<f32>, t: f32, depth: f32, footprint_m: f32, travel_y: f32, surface_y: f32) -> f32 {
    let shallow = exp(-depth * 0.55) * smoothstep(0.02, 0.15, depth);
    // Share wave focusing and distance filtering with submerged receivers.
    // Light is continuous; the material underneath retains its pixel texture.
    let footprint = footprint_m / max(travel_y, 0.25);
    let web = uw_refraction_focus(bed_xz, t, footprint, depth, surface_y, true);
    return shallow * web * 0.40;
}

const WATER_BREAKER_MAX_DEPTH: f32 = 6.5;

// Integrating 1/sqrt(depth) over a local beach slope bunches the fronts in
// the shallows. A fixed bend keeps the phase advancing toward lower depths
// at the same rate; the group strength can vary without breaking a front.
// Returns crest phase and group strength for both displacement and foam.
fn water_breaker(xz: vec2<f32>, depth: f32, t: f32) -> vec2<f32> {
    let coast = surface_noise(xz * 0.057);
    let direction = OCEAN_SWELL_DIRECTION;
    let group = surface_noise((xz - direction * (t * 2.6)) * 0.029);
    let travel = water_breaker_travel(depth);
    let incident = dot(xz, direction) * 0.021 - t * 0.16;
    let phase = fract(travel - incident + (coast - 0.5) * 0.23);
    let strength = smoothstep(0.29, 0.80, group) * mix(0.30, 1.0, coast);
    return vec2<f32>(phase, strength);
}

fn water_surf_exposure(shoreward: vec2<f32>) -> f32 {
    let incidence = dot(shoreward, OCEAN_SWELL_DIRECTION);
    return mix(0.19, 1.0, smoothstep(-0.45, 0.85, incidence));
}

fn water_breaker_travel(depth: f32) -> f32 {
    return (sqrt(max(depth, 0.0) + 0.16) - 0.4) * 0.98;
}

fn water_breaker_band(depth: f32) -> f32 {
    return smoothstep(0.015, 0.18, depth) * (1.0 - smoothstep(2.5, WATER_BREAKER_MAX_DEPTH, depth));
}

fn water_breaker_crest(phase: f32) -> f32 {
    return smoothstep(0.25, 0.52, phase) * (1.0 - smoothstep(0.56, 0.80, phase));
}

fn water_breaker_wash(phase: f32) -> f32 {
    return smoothstep(0.45, 0.62, phase) * (1.0 - smoothstep(0.69, 0.99, phase));
}

fn water_bed_gradient(dx: vec2<f32>, dy: vec2<f32>, depth_step: vec2<f32>) -> vec2<f32> {
    let determinant = dx.x * dy.y - dx.y * dy.x;
    if abs(determinant) <= 1e-8 { return vec2<f32>(0.0); }
    return vec2<f32>(depth_step.x * dy.y - depth_step.y * dx.y,
        dx.x * depth_step.y - dy.x * depth_step.x) / determinant;
}

// A fast, shallow current draws a standing lip as the channel deepens again
// below a sill. The lip is bed-locked. The broken bubbles move with the flow.
// xy is the added normal slope and z is the standing foam coverage.
fn water_rapid(depth: f32, current: vec2<f32>, bed_slope: vec2<f32>,
    footprint: f32, bubbles: f32) -> vec3<f32> {
    let speed = length(current);
    let downstream = current / max(speed, 0.001);
    let froude = speed * inverseSqrt(9.81 * max(depth, 0.04));
    let deepening = dot(downstream, bed_slope);
    let depth_band = smoothstep(0.055, 0.19, depth) * (1.0 - smoothstep(0.45, 1.25, depth));
    let intensity = smoothstep(0.42, 0.94, froude) * smoothstep(0.055, 0.36, deepening)
        * depth_band * (1.0 - smoothstep(0.14, 0.85, footprint));
    let face = 1.0 - smoothstep(0.18, 0.44, depth);
    let lip = smoothstep(0.16, 0.25, depth) * (1.0 - smoothstep(0.34, 0.51, depth));
    let foam = lip * smoothstep(0.36, 0.73, bubbles) * 0.77;
    return vec3<f32>(downstream * (face * intensity * 0.34), foam * intensity);
}

// Draw authored foam on the same world-texel lattice as the bank materials.
// The lattice disappears before it resolves to a crawling screen pattern.
fn water_foam_lace(xz: vec2<f32>, frequency: f32, footprint: f32) -> f32 {
    let q = mix(xz, texel_centre(xz), fluid_pixel_weight(footprint));
    return surface_noise_filtered(q * frequency, footprint * frequency);
}

// Reconstruct a tiny displacement of the interpolated bed colour. The offset
// is bounded to one pixel because the mesh carries only local bed information.
fn water_refract_bed(
    bed: vec3<f32>, offset: vec2<f32>, chart_dx: vec2<f32>, chart_dy: vec2<f32>,
    bed_dx: vec3<f32>, bed_dy: vec3<f32>,
) -> vec3<f32> {
    let det = chart_dx.x * chart_dy.y - chart_dx.y * chart_dy.x;
    if abs(det) < 1e-8 { return bed; }
    let pixels = vec2<f32>(
        offset.x * chart_dy.y - offset.y * chart_dy.x,
        chart_dx.x * offset.y - chart_dx.y * offset.x,
    ) / det;
    let step_px = pixels / max(1.0, length(pixels));
    return clamp(bed + bed_dx * step_px.x + bed_dy * step_px.y, vec3<f32>(0.0), vec3<f32>(1.0));
}

/// Foam coverage from the interpolated pinned-corner weight (1 on a solid).
fn water_shore_foam(xz: vec2<f32>, contact: f32, current: vec2<f32>, t: f32, footprint_m: f32) -> f32 {
    // The widest swell and noise perturbation still cannot reach the band here.
    if contact <= 0.35 { return 0.0; }
    let resolved = fluid_pixel_weight(footprint_m);
    let mean = smoothstep(0.60, 0.99, contact) * 0.28;
    if resolved <= 0.0 { return mean; }
    let q = texel_centre(xz);
    let phase = fract(t * 0.25);
    // At 5 cycles/m a noise cell was about three texels, so the thresholded
    // lace broke into isolated one-texel white specks. A lower frequency
    // keeps the foam in connected strands several texels wide.
    let a = surface_noise((q - current * (phase * 4.0)) * 1.7);
    let b = surface_noise((q - current * (fract(phase + 0.5) * 4.0)) * 1.7);
    let lace = mix(a, b, smoothstep(0.0, 1.0, abs(phase * 2.0 - 1.0)));
    let rim = smoothstep(0.77, 0.98, contact + (lace - 0.5) * 0.28);
    let coverage = rim * smoothstep(0.36, 0.64, lace);
    return mix(mean, coverage, resolved);
}

// Falling water stretches entrained air into narrow, descending threads.
// Fade before a thread reaches a pixel so the cheaper distant sheet stays stable.
// Return aeration and two normal slopes in the wall's tangent plane.
fn waterfall_threads(chart: vec2<f32>, speed: f32, t: f32, scale: f32, footprint: f32) -> vec3<f32> {
    let spacing = clamp(scale * 0.19, 0.042, 0.14);
    let resolved = 1.0 - smoothstep(0.30, 0.85, footprint / spacing);
    if resolved <= 0.0 { return vec3<f32>(0.22, 0.0, 0.0); }
    let lane = chart.x / spacing;
    let seed = fract(floor(lane) * 0.618034);
    let v = (chart.y + speed * t) / max(scale, 0.25);
    let phase = v * (4.1 + 2.7 * seed) + 6.2831853 * seed;
    let pulse = 0.5 + 0.5 * sin(phase);
    let across = fract(lane) - 0.50 - (pulse - 0.5) * 0.24;
    let strand = 1.0 - smoothstep(0.065, 0.33, abs(across));
    let bubbles = strand * (0.27 + 0.66 * pulse * pulse);
    return vec3<f32>(mix(0.22, bubbles, resolved),
        across * strand * 0.85 * resolved, cos(phase) * strand * 0.075 * resolved);
}

// ---- Fire -----------------------------------------------------------------

// Pixel fire is the default. Dev shader variants can select legacy style 0
// independently of torch meshes, lights, shadows and combustion.
const PIXEL_FIRE_STYLE: u32 = 1u;

// Hard one-texel patterns (flame pixels, gas dither) keep full contrast until a
// texel is under about 1.5 screen pixels, later than surface_detail_weight's
// smooth-noise fade; below one pixel they alias, so they settle to the mean.
fn fluid_pixel_weight(footprint_m: f32) -> f32 {
    return 1.0 - smoothstep(0.65, 1.1, max(footprint_m * PIXEL_RES, 0.0));
}

/// Pixel fire palette at unit emission: red edge, #F07A1A..#FFB23A body, #FFE9A0 core.
fn pixel_fire_ramp(heat: f32) -> vec3<f32> {
    if PIXEL_FIRE_STYLE != 0u {
        return ember_fire_ramp(heat);
    }
    let edge = vec3<f32>(0.50, 0.045, 0.008);
    let body_lo = vec3<f32>(0.87, 0.19, 0.010);
    let body_hi = vec3<f32>(1.0, 0.44, 0.042);
    let core = vec3<f32>(1.0, 0.81, 0.35);
    var c = mix(edge, body_lo, smoothstep(0.18, 0.45, heat));
    c = mix(c, body_hi, smoothstep(0.45, 0.72, heat));
    return mix(c, core, smoothstep(0.72, 0.95, heat));
}

fn ember_fire_ramp(heat: f32) -> vec3<f32> {
    let red = vec3<f32>(0.41, 0.026, 0.004);
    let ember = vec3<f32>(0.89, 0.14, 0.015);
    let amber = vec3<f32>(1.0, 0.39, 0.035);
    let pale = vec3<f32>(1.0, 0.80, 0.31);
    var color = mix(red, ember, smoothstep(0.19, 0.42, heat));
    color = mix(color, amber, smoothstep(0.42, 0.69, heat));
    return mix(color, pale, smoothstep(0.69, 0.94, heat));
}

// Face-plane axes in voxel units: x across, y up the face (world up on walls).
fn fluid_face_uv(p: vec3<f32>, n: vec3<f32>) -> vec2<f32> {
    let a = abs(n);
    if a.x > a.y && a.x > a.z { return p.zy; }
    if a.z > a.y { return p.xy; }
    return p.xz;
}

fn fire_lane(lane: i32, birth: i32) -> f32 {
    // Integers keep negative world coordinates stable and avoid trig in the
    // resolved fire field. Each band shares a birth time as it rises.
    var seed = bitcast<u32>(lane) * 0x9e3779b9u ^ bitcast<u32>(birth) * 0x85ebca6bu;
    seed = (seed ^ (seed >> 16u)) * 0x7feb352du;
    return f32((seed ^ (seed >> 15u)) & 255u) / 255.0;
}

// The Fire mesher packs a normalized stream/height and a seed tagged at 2.
// One analytic upward stream replaces ray samples on the resident mesh.
// Shared flame appearance: spatial pixels, coherent rising clusters, five heat
// values and actual holes. Quantizing space (not height alone) avoids stripes.
// Return density and heat; all flame callers use the same 0.24 cutout threshold.
fn ember_pixel_sample(position_m: vec3<f32>, height: f32, pixel_m: f32,
                      time: f32, footprint_m: f32) -> vec2<f32> {
    let h = clamp(height, 0.0, 1.0);
    let resolved = 1.0 - smoothstep(0.65, 1.4, footprint_m / pixel_m);
    let p = mix(position_m, (floor(position_m / pixel_m) + vec3<f32>(0.5)) * pixel_m, resolved);
    // Broad rising folds and smaller shearing wisps share a continuous clock.
    // Neither noise layer is re-rolled each frame or indexed by height alone.
    let broad = surface_noise(vec2<f32>(p.x * 10.0 + p.z * 7.0, p.y * 11.0 - time * 2.7));
    let fine = surface_noise(vec2<f32>(p.x * 23.0 - p.z * 17.0 + 19.0, p.y * 27.0 - time * 4.9));
    let flow = broad * 0.65 + fine * 0.35;
    let fuel = 1.0 - smoothstep(0.08, 1.0, h);
    let mean_density = 0.90 - h * 0.55;
    let density = mix(mean_density, 0.86 + fuel * 0.22 - h * 0.62 - 0.22 * smoothstep(0.12, 0.65, h) + (flow - 0.5) * 1.35, resolved);
    let heat = clamp(0.31 + fuel * 0.50 + (flow - 0.5) * 0.90, 0.10, 0.98);
    let palette_heat = (floor(heat * 5.0) + 0.5) / 5.0;
    return vec2<f32>(density, mix(heat, palette_heat, resolved));
}

fn ember_volume_heat(world: vec3<f32>, height: f32, scale: f32, time: f32, footprint_m: f32) -> f32 {
    let sample = ember_pixel_sample(world / max(scale, 0.001), height, 0.04, time, footprint_m);
    return select(-1.0, sample.y, sample.x >= 0.24);
}

fn ember_rising_flow(seed: f32, height: f32, time: f32) -> vec2<f32> {
    // The same disturbance reaches higher rings later. Interpolate irregular
    // impulses so the flame has no repeating stretch-and-collapse cycle.
    let travel = time * (2.7 + seed * 0.5) - height * 2.45;
    let birth = i32(floor(travel));
    let key = i32(seed * 1024.0);
    let blend = smoothstep(0.0, 1.0, fract(travel));
    let a = vec2<f32>(fire_lane(key, birth), fire_lane(key + 167, birth));
    let b = vec2<f32>(fire_lane(key, birth + 1), fire_lane(key + 167, birth + 1));
    return mix(a, b, blend);
}

// Approximate the optical depth of a flame sheet from its taper, folds and
// viewing angle. Coverage and emission come from the same hot gas.
fn ember_tongue_sample(world: vec3<f32>, h: f32, span: f32, seed: f32, incidence: f32,
                       time: f32, footprint: f32) -> vec2<f32> {
    let sample = ember_pixel_sample(world, h, 0.04, time, footprint);
    return vec2<f32>(select(0.0, 1.0, sample.x >= 0.24), sample.y);
}

fn ember_bed_sample(world: vec3<f32>) -> vec2<f32> {
    let p = world.xz * 8.0;
    let cell = vec2<i32>(floor(p));
    let uv = smoothstep(vec2<f32>(0.0), vec2<f32>(1.0), fract(p));
    let a = mix(fire_lane(cell.x, cell.y), fire_lane(cell.x + 1, cell.y), uv.x);
    let b = mix(fire_lane(cell.x, cell.y + 1), fire_lane(cell.x + 1, cell.y + 1), uv.x);
    let ember = smoothstep(0.35, 0.79, mix(a, b, uv.y));
    return vec2<f32>(ember, 0.24 + 0.29 * ember);
}

fn fire_pixel_clusters(face: vec2<f32>, local: vec2<f32>, side: bool,
    time: f32, resolved: f32) -> f32 {
    let h = clamp(local.y, 0.0, 1.0);
    let across = local.x * 2.0 - 1.0;
    // Leave small hot spots on horizontal faces. A full patch on the top
    // plane reads as a floating ceiling from a shallow camera angle.
    let top = 0.14 + 0.17 * resolved - length(local - vec2<f32>(0.5)) * 1.55;
    let tall = PIXEL_FIRE_STYLE == 2u;
    let body = 1.16 - h * select(1.04, 0.95, tall)
        - across * across * (0.60 + h * 0.65);
    let envelope = select(top, body, side);
    if resolved <= 0.001 { return clamp(envelope, 0.0, 1.0); }

    // Sample two broad streams from the base at the time each row was born.
    // Cooling and occasional shear expose gaps between tongues near the tip.
    let tick = i32(floor(time * 12.0));
    let row = i32(floor(select(face.y * 0.42, h * 14.0, side)));
    let birth = (tick - row * select(2, 1, tall)) >> 2u;
    let lane_coord = (face.x + f32(row / 3) * 0.65) * select(0.20, 0.28, tall);
    let lane = i32(floor(lane_coord));
    let hot = mix(fire_lane(lane, birth), fire_lane(lane + 1, birth), fract(lane_coord));
    let strength = select(0.42, 0.56, tall) * select(0.26, 0.68 + 0.32 * h, side);
    let heat = clamp(envelope + (hot - 0.48) * strength, 0.0, 1.0);
    // Choose coverage from the continuous heat before applying the palette.
    // Otherwise fading the bands with distance can erase pixels early.
    let visible = mix(envelope, heat, resolved) >= 0.20;
    let banded = mix(envelope, min(floor(heat * 5.0) * 0.20 + 0.06, 1.0), resolved);
    return select(clamp(banded, 0.0, 0.199), clamp(banded, 0.20, 1.0), visible);
}

/// Fire heat on one texel of a fire voxel face; below 0.2 the texel is empty.
fn pixel_fire_heat(voxel_pos: vec3<f32>, n: vec3<f32>, scale: f32, t: f32, footprint_m: f32) -> f32 {
    let texel = floor(fluid_face_uv(voxel_pos, n) * scale * PIXEL_RES);
    // Texel centre inside its voxel, 0..1 on both face axes.
    let local = fract((texel + vec2<f32>(0.5)) / (scale * PIXEL_RES));
    let side = abs(n.y) < 0.5;
    if PIXEL_FIRE_STYLE != 0u {
        let sample = ember_pixel_sample(voxel_pos * scale, select(0.7, local.y, side), 0.04, t, footprint_m);
        return select(0.0, max(0.20, sample.y), sample.x >= 0.24);
    }
    // Tongues rise: the noise scrolls up the face, a few texels per second.
    let rise = surface_noise(vec2<f32>(texel.x * 0.33, texel.y * 0.26 - t * 2.6));
    let lick = surface_noise(vec2<f32>(texel.x * 0.61 + 17.0, texel.y * 0.47 - t * 4.1));
    // Crackle: each texel re-rolls ten times a second, never per frame.
    let crackle = surface_hash(texel + vec2<f32>(floor(t * 10.0) * 7.0, 31.0)) - 0.5;
    var shape: f32;
    if side {
        let across = abs(local.x - 0.5) * 2.0;
        shape = 1.18 - local.y * 0.95 - across * across * 0.75;
    } else {
        // Seen from above a flame is its tongue tips, not a solid disc.
        shape = 0.80 - length(local - vec2<f32>(0.5)) * 1.3;
    }
    let up = select(0.5, local.y, side);
    // Sub-pixel texels fall back to the bare flame shape, so distant fire
    // does not shimmer as its texels alias.
    let resolved = fluid_pixel_weight(footprint_m);
    let detail = (rise - 0.5) * (0.55 + 0.35 * up) + (lick - 0.5) * 0.25 + crackle * 0.16;
    return clamp(shape + detail * resolved, 0.0, 1.0);
}

// ---- Smoke and steam -------------------------------------------------------

struct GasPuff {
    normal: vec3<f32>,
    coverage: f32,
    shade: f32,   // 0 underside .. 1 lit top
    density: f32, // optical thickness contribution to the lit core
    opacity: f32, // integrated density available for local light scattering
}

struct VoxelMedium {
    mass: f32,
    peak: f32,
    inside: vec3<f32>,
}

// Both gases and flame use their existing voxel mesh as a ray-entry proxy.
// Only the near field marches density. At distance the same envelope is
// estimated at its closest point to the ray, without any animated noise.
fn voxel_medium(p: vec3<f32>, n: vec3<f32>, ray: vec3<f32>,
    scale: f32, t: f32, footprint: f32, fire: bool, links: u32,
) -> VoxelMedium {
    let cell = floor(p - n * 0.004);
    let entry = clamp(p - cell, vec3<f32>(0.001), vec3<f32>(0.999));
    let exit = select(vec3<f32>(0.0), vec3<f32>(1.0), ray >= vec3<f32>(0.0));
    let travel = abs(exit - entry) / max(abs(ray), vec3<f32>(1e-4));
    let span = min(min(travel.x, travel.y), travel.z);
    let detail = 1.0 - smoothstep(0.10, 0.45, footprint / scale);
    let center = select(vec3<f32>(0.5), vec3<f32>(0.5, 0.33, 0.5), fire);
    // Open linked faces into occupied neighbors. The remaining edges round
    // off into clear air.
    let lower = (vec3<u32>(links) & vec3<u32>(1u, 2u, 4u)) != vec3<u32>(0u);
    let upper = (vec3<u32>(links) & vec3<u32>(8u, 16u, 32u)) != vec3<u32>(0u);
    let steps = select(1u, 5u, detail > 0.0 && span > 0.15);
    var sum = 0.0;
    var peak = 0.0;
    var inside = entry - center;
    for (var i = 0u; i < steps; i += 1u) {
        let at = select(clamp(dot(center - entry, ray), 0.0, span),
            (f32(i) + 0.5) * span / f32(steps), steps > 1u);
        let q = entry + ray * at;
        let world = (cell + q) * scale;
        var billow = 0.0;
        if detail > 0.0 {
            let ascent = select(1.35, 4.30, fire) * t;
            let rise = world.y * 4.1 - ascent;
            billow = (surface_noise(world.xz * 3.9 + rise * vec2<f32>(0.53, -0.81)) - 0.5) * detail;
        }
        let local = q - center;
        let linked = select(lower, upper, local >= vec3<f32>(0.0));
        let blend = smoothstep(vec3<f32>(0.08), vec3<f32>(0.50), abs(local));
        let d = local * (1.0 - select(vec3<f32>(0.0), blend, linked));
        var density = 0.0;
        if fire {
            let taper = mix(0.54, 0.09, q.y * q.y);
            let shift = vec2<f32>(0.10, -0.14) * billow * (0.3 + q.y);
            let edge = length(d.xz + shift) / max(taper + billow * 0.16, 0.07);
            density = (1.0 - smoothstep(0.43, 1.10, edge))
                * (1.0 - smoothstep(0.68, 0.99, q.y - billow * 0.30));
        } else {
            let radius = length(d * vec3<f32>(1.86, 1.57, 1.86));
            density = (1.0 - smoothstep(0.49, 1.08, radius + billow * 0.48))
                * (0.88 + billow * 0.44);
        }
        sum += density;
        if density > peak {
            peak = density;
            inside = d;
        }
    }
    return VoxelMedium(sum * span / f32(steps), peak, inside);
}

fn gas_puff(p: vec3<f32>, n: vec3<f32>, ray: vec3<f32>, scale: f32, t: f32, footprint: f32,
    flow: bool, links: u32, amount: f32,
) -> GasPuff {
    let volume = voxel_medium(p, n, ray, scale, t, footprint, false, links);
    if flow {
        // Broad lighting across the merged plume avoids a fresh highlight on
        // every proxy cube. Opacity fades with density on the same screen mask.
        let normal = normalize(n * 0.28 + vec3<f32>(0.0, 0.72, 0.0));
        let opacity = 1.0 - exp(-4.8 * amount * volume.mass);
        return GasPuff(normal, opacity * 0.90, 0.58 + volume.peak * 0.14, 0.76 + opacity * 0.24, opacity);
    }
    let normal = normalize(n * 0.32 + volume.inside * vec3<f32>(2.0, 1.6, 2.0));
    let shade = clamp(0.56 + normal.y * 0.36 - volume.mass * 0.14, 0.0, 1.0);
    let opacity = 1.0 - exp(-3.4 * volume.mass);
    let density = 0.68 + 0.40 * opacity;
    return GasPuff(normal, step(0.10, volume.mass), shade, density, opacity);
}

// ---- Powders ---------------------------------------------------------------

/// Per-grain tint for one-texel sand grains: value, warm grains, dark minerals.
fn sand_grain_tint(texel: vec2<f32>) -> vec3<f32> {
    let g = surface_hash(texel + vec2<f32>(37.0, -11.0));
    let pick = surface_hash(texel + vec2<f32>(-5.0, 83.0));
    var tint = vec3<f32>(0.93 + g * 0.14);
    tint *= select(vec3<f32>(1.0), vec3<f32>(1.07, 0.97, 0.84), pick > 0.74);
    tint *= select(vec3<f32>(1.0), vec3<f32>(1.04, 1.04, 1.06), pick < 0.10);
    return select(tint, vec3<f32>(0.64, 0.61, 0.62), pick > 0.972);
}

/// Loose ash: fine grey powder with pale flakes and char specks on the texel grid.
fn ash_surface(base: vec3<f32>, q: vec3<f32>, normal: vec3<f32>, fp: f32) -> vec3<f32> {
    // The authored swatch is near charcoal; loose ash reads as a pale warm grey.
    let grey = mix(vec3<f32>(0.20, 0.192, 0.182), base * 3.0, 0.25);
    let drift = surface_noise_filtered(q.xz * 1.3 + q.y * vec2<f32>(0.21, 0.17), fp * 1.3);
    let mean = grey * (0.94 + drift * 0.12);
    let resolved = surface_detail_weight(fp * PIXEL_RES);
    if resolved <= 0.0 { return mean; }
    let texel = floor(fluid_face_uv(q, normal) * PIXEL_RES);
    let g = surface_hash(texel + vec2<f32>(13.0, 29.0));
    let pick = surface_hash(texel + vec2<f32>(-71.0, 5.0));
    var col = mean * (0.90 + g * 0.20);
    col = select(col, mean * vec3<f32>(1.55, 1.55, 1.50), pick > 0.955);
    col = select(col, mean * 0.45, pick < 0.035);
    natural_tilt = natural_tilt_from(normal, (vec2<f32>(g, pick) - vec2<f32>(0.5)) * 0.08 * resolved);
    return mix(mean, col, resolved);
}    // Separate modeled tongues supply the gaps without slicing through their tips.
