// Frustum cull for the main terrain multi-draw (ENG-REN-10 slice 1).
// Host layout: src/render/streaming/gpu_cull/layout.rs.
struct CullParams {
    planes: array<vec4<f32>, 5>,
    draw_count: u32,
    // Screen-size cull (VOXEL_TERRAIN_MIN_PROJ_PX); 0 disables it.
    min_proj_px: f32,
    focal_px: f32,
    far_dist: f32,
    eye: vec3<f32>,
    // Far sparse-chunk cull (--terrain-far-min-indices); 0 disables it.
    far_min_indices: u32,
}

@group(0) @binding(0) var<uniform> params: CullParams;
@group(0) @binding(1) var<storage, read> spheres: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> args: array<u32>;
@group(0) @binding(3) var<storage, read_write> visible: atomic<u32>;

@compute @workgroup_size(64)
fn cull(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if (i >= params.draw_count) {
        return;
    }
    let s = spheres[i];
    var inside = true;
    for (var p = 0u; p < 5u; p = p + 1u) {
        let plane = params.planes[p];
        // Same test as visibility.rs: outside when dot + w < -radius.
        if (dot(plane.xyz, s.xyz) + plane.w < -s.w) {
            inside = false;
        }
    }
    // Same test as ScreenCull::hides in gpu_cull.rs.
    if (inside && params.min_proj_px > 0.0) {
        let dist = distance(s.xyz, params.eye);
        if (dist > params.far_dist && s.w * params.focal_px < params.min_proj_px * dist) {
            inside = false;
        }
    }
    // Same test as far_sparse in gpu_cull.rs: chunks wholly past 64 m with few indices.
    if (inside && params.far_min_indices > 0u && args[i * 5u] < params.far_min_indices) {
        if (distance(s.xyz, params.eye) - s.w > 64.0) {
            inside = false;
        }
    }
    args[i * 5u + 1u] = select(0u, 1u, inside);
    if (inside) {
        atomicAdd(&visible, 1u);
    }
}

// Optional compaction (VOXEL_INDIRECT_COMPACT=1): survivors of each run are packed
// from the run's first slot; the run's count sits at the same index in run_counts.
@group(1) @binding(0) var<storage, read> run_base: array<u32>;
@group(1) @binding(1) var<storage, read_write> compacted: array<u32>;
@group(1) @binding(2) var<storage, read_write> run_counts: array<atomic<u32>>;

@compute @workgroup_size(64)
fn compact(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if (i >= params.draw_count || args[i * 5u + 1u] == 0u) {
        return;
    }
    let base = run_base[i];
    let slot = base + atomicAdd(&run_counts[base], 1u);
    for (var w = 0u; w < 5u; w = w + 1u) {
        compacted[slot * 5u + w] = args[i * 5u + w];
    }
}
