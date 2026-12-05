// Scene exposure meter. One 16x16 workgroup reads a centre-weighted grid of the
// HDR scene. Sky texels (reverse-Z depth at the far plane) carry no weight, so a
// bright sky cannot drive the ground dark. The gain adapts toward mid-grey by
// a fixed fraction each frame. state.x is the adapted gain (1 = analytic only).
@group(0) @binding(0) var scene: texture_2d<f32>;
@group(0) @binding(1) var scene_depth: texture_depth_2d;
// a: x analytic exposure, y adaptation this frame (fixed 60 Hz steps compounded
// on the host), z min gain, w max gain.
// b: x reverse-Z depth of a point 64 m ahead (0 = no distance weighting), yzw spare.
struct MeterParams { a: vec4<f32>, b: vec4<f32> };
@group(0) @binding(2) var<uniform> meter_params: MeterParams;
// x: adapted gain, y: goal gain, z: lit weight, w: metered log2 luminance.
@group(0) @binding(3) var<storage, read_write> state: vec4<f32>;

const METER_GRID: f32 = 16.0;
const METER_KEY: f32 = 0.18;
// Below this summed weight the view is mostly sky: hold the current adapted gain.
const METER_MIN_WEIGHT: f32 = 8.0;
// Highest luminance one tap may report (about 4.5 stops over the key).
const METER_HOT: f32 = 4.0;
// Lowest luminance one tap may report (six stops under the key), so unlit
// gaps, cave mouths and black foliage holes cannot pull the gain to its top.
const METER_COLD: f32 = METER_KEY / 64.0;
// Lowering the gain (scene got brighter) adapts this many times faster, so
// leaving a cave or turning to a lit wall does not hold a blown frame.
const METER_DARKEN_RATE: f32 = 2.0;
// Gain error (in stops) the meter ignores, about 1/16 stop.
const METER_DEAD_BAND: f32 = 0.0625;
// Land past METER_FAR_START m fades to METER_FAR_WEIGHT by METER_FAR_END m:
// fogged far terrain reads nearly as bright as an overcast sky, so it must not
// outvote the near ground and buildings the player is looking at.
const METER_FAR_START: f32 = 192.0;
const METER_FAR_END: f32 = 768.0;
const METER_FAR_WEIGHT: f32 = 0.25;
var<workgroup> sums: array<vec3<f32>, 256>;

@compute @workgroup_size(16, 16, 1)
fn cs_meter(@builtin(local_invocation_id) id: vec3<u32>, @builtin(local_invocation_index) index: u32) {
    let meter = meter_params.a;
    let depth_ref = meter_params.b.x;
    let dims = textureDimensions(scene);
    let depth_dims = textureDimensions(scene_depth);
    let uv = (vec2<f32>(id.xy) + 0.5) / METER_GRID;
    let offset = uv - vec2<f32>(0.5);
    let cell_weight = exp(-dot(offset, offset) * 6.0);
    // Four stratified taps per cell (quarter-cell offsets) so a single
    // fine-material texel cannot swing the meter as the camera moves.
    var cell = vec3<f32>(0.0);
    for (var tap = 0u; tap < 4u; tap = tap + 1u) {
        let jitter = (vec2<f32>(f32(tap & 1u), f32(tap >> 1u)) - 0.5) * (0.5 / METER_GRID);
        let tap_uv = clamp(uv + jitter, vec2<f32>(0.0), vec2<f32>(1.0));
        let texel = min(vec2<u32>(tap_uv * vec2<f32>(dims)), dims - vec2<u32>(1u));
        let depth_texel = min(vec2<u32>(tap_uv * vec2<f32>(depth_dims)), depth_dims - vec2<u32>(1u));
        let depth = textureLoad(scene_depth, depth_texel, 0);
        if (depth > 1e-6) {
            let hdr = max(textureLoad(scene, texel, 0).rgb, vec3<f32>(0.0)) * meter.x;
            // Cap at METER_HOT so a torch, lava or glint texel counts as a bright
            // surface, not a light source that darkens the whole frame.
            // The METER_COLD floor does the same for near-black texels.
            let luma = clamp(dot(hdr, vec3<f32>(0.2126, 0.7152, 0.0722)), METER_COLD, METER_HOT);
            // Reverse-Z depth is inversely proportional to distance.
            var far_w = 1.0;
            if (depth_ref > 0.0) {
                let dist = 64.0 * depth_ref / depth;
                far_w = mix(1.0, METER_FAR_WEIGHT, smoothstep(METER_FAR_START, METER_FAR_END, dist));
            }
            // z counts land coverage without the distance fade, for the sky hold.
            cell = cell + vec3<f32>(vec2<f32>(log2(luma), 1.0) * far_w, 1.0) * (cell_weight * 0.25);
        }
    }
    sums[index] = cell;
    workgroupBarrier();
    for (var stride = 128u; stride > 0u; stride = stride >> 1u) {
        if (index < stride) {
            sums[index] = sums[index] + sums[index + stride];
        }
        workgroupBarrier();
    }
    if (index == 0u) {
        let total = sums[0];
        var current = state.x;
        // A NaN or zero state restarts from the analytic exposure.
        if (!(current > 0.0)) {
            current = 1.0;
        }
        // Mostly sky in view: hold the adapted gain (no ground to meter), so
        // glancing up does not drift the ground exposure back toward analytic.
        var goal = current;
        var level = state.w;
        if (total.z > METER_MIN_WEIGHT && total.y > 1e-4) {
            level = total.x / total.y;
            goal = clamp(METER_KEY / exp2(level), meter.z, meter.w);
        }
        let rate = clamp(meter.y * select(1.0, METER_DARKEN_RATE, goal < current), 0.0, 1.0);
        // Adapt in stops (log2 gain) so brightening and darkening move evenly
        // to the eye; inside METER_DEAD_BAND the gain stays put, so swaying
        // leaves or a passing cloud edge do not make the frame pump.
        let error = log2(goal) - log2(current);
        let step = select(error * rate, 0.0, abs(error) < METER_DEAD_BAND);
        let adapted = clamp(current * exp2(step), meter.z, meter.w);
        state = vec4<f32>(adapted, goal, total.z, level);
    }
}
