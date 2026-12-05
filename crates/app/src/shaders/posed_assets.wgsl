// Poses resident rigid scene assets (mesh/models/posed.rs): one thread per
// output vertex. `pose` in posed.rs is the CPU form; keep the two equal.

struct Placement {
    rotation: vec4<f32>,
    translation: vec3<f32>,
    scale: f32,
    first: u32,
    count: u32,
    out_start: u32,
    // Replaces ao_strength (the celestial eclipse tag); 0 keeps the pool value.
    ao_strength: f32,
};

struct Params {
    placements: u32,
    vertices: u32,
    _pad0: u32,
    _pad1: u32,
};

// Vertex3: pos 3, color 3, normal 3, surface 4, ao_strength 1.
const STRIDE: u32 = 14u;

@group(0) @binding(0) var<storage, read> pool: array<f32>;
@group(0) @binding(1) var<storage, read> placements: array<Placement>;
@group(0) @binding(2) var<uniform> params: Params;
@group(0) @binding(3) var<storage, read_write> posed: array<f32>;

// glam's `Quat * Vec3`.
fn rotate(q: vec4<f32>, v: vec3<f32>) -> vec3<f32> {
    let b = q.xyz;
    return v * (q.w * q.w - dot(b, b)) + b * (dot(v, b) * 2.0) + cross(b, v) * (q.w * 2.0);
}

@compute @workgroup_size(64)
fn cs_pose(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    if id.y >= params.placements {
        return;
    }
    let p = placements[id.y];
    let stride = groups.x * 64u;
    for (var vertex = id.x; vertex < p.count; vertex += stride) {
        pose_vertex(p, vertex);
    }
}

fn pose_vertex(p: Placement, vertex: u32) {
    let s = (p.first + vertex) * STRIDE;
    let d = (p.out_start + vertex) * STRIDE;
    let position = (p.translation + rotate(p.rotation, vec3<f32>(pool[s], pool[s + 1u], pool[s + 2u]))) / p.scale;
    let normal = rotate(p.rotation, vec3<f32>(pool[s + 6u], pool[s + 7u], pool[s + 8u]));
    posed[d] = position.x;
    posed[d + 1u] = position.y;
    posed[d + 2u] = position.z;
    for (var k = 3u; k < 6u; k += 1u) { posed[d + k] = pool[s + k]; }
    posed[d + 6u] = normal.x;
    posed[d + 7u] = normal.y;
    posed[d + 8u] = normal.z;
    for (var k = 9u; k < STRIDE; k += 1u) { posed[d + k] = pool[s + k]; }
    if p.ao_strength != 0.0 {
        posed[d + 13u] = p.ao_strength;
    }
}
