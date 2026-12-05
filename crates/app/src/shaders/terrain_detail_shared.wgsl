// Opaque tuft blades: physical height above the root is stored in surface.y.
// At most 8 cm displacement (4 cm in a breeze); roots stay fixed. Color/depth and shadow compose
// this exact function. Placement membership and stationary pebbles never move.
// Displacement only, in voxels; the phase reads the absolute position `p`.
fn tuft_wind_offset(p: vec3<f32>, height_m: f32, scale: f32, time: f32, wind: vec2<f32>) -> vec3<f32> {
    let speed = length(wind);
    let direction = wind / max(speed, 0.0001);
    let across = vec2<f32>(-direction.y, direction.x);
    let m = p.xz * scale;
    let along_m = dot(m, direction);
    let across_m = dot(m, across);
    let tip = clamp(height_m / 0.40, 0.0, 1.0);
    // Wind is real m/s: a breeze reaches the 4 cm bend by ~8 m/s, a gale to an
    // eyewall bends up to twice as far.
    let force = clamp(speed * 0.12, 0.0, 1.0) + clamp((speed - 8.3) / 40.0, 0.0, 1.0);
    // Gust fronts roll downwind at roughly the wind speed: bands ~12 m long,
    // wavy across the flow so the meadow ripples instead of pulsing in unison.
    let front = along_m * 0.52 - time * speed * 0.52 + 1.7 * sin(across_m * 0.11 + time * 0.07);
    let gust = 0.5 + 0.5 * sin(front) * (0.65 + 0.35 * sin(front * 0.37 + across_m * 0.05));
    // Per-blade phase: hashed from the world position, stable under weather turns.
    let blade = fract(sin(dot(floor(m * 6.0), vec2<f32>(12.9898, 78.233))) * 43758.5453) * 6.2831853;
    // Stiffer at high wind: the sway rides on a steady lean instead of flapping.
    let sway_hz = 1.1 + 0.05 * min(speed, 20.0);
    let sway = sin(time * sway_hz + blade - along_m * 0.3);
    let flutter = sin(time * 6.3 + blade * 1.7) * clamp(speed / 12.0, 0.0, 1.0);
    // Lean (0..0.6) + oscillation (≤0.4): the bend never exceeds the old envelope.
    let lean = 0.6 * gust;
    let osc = (0.3 * sway + 0.1 * flutter) * (0.4 + 0.6 * gust);
    let bend = tip * tip * 0.04 * force * (lean + osc);
    // Small cross-flow wobble so blades trace ellipses, not a single line.
    let side = tip * tip * 0.04 * force * 0.12 * sin(time * sway_hz * 0.7 + blade * 2.3) * (0.3 + 0.7 * gust);
    // Bent blades shorten slightly so tips do not stretch while leaning.
    let dip = -0.5 * (bend * bend + side * side) / max(height_m, 0.05);
    let d = direction * bend + across * side;
    return vec3<f32>(d.x, dip, d.y) / max(scale, 0.0001);
}
