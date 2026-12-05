// Far terrain drawn by ray traversal (render/far_voxels.rs). One box per
// chunk; each covered pixel walks that chunk's occupancy tree (ray_tree.wgsl)
// and writes the depth of the voxel it hits. Development view: shape and sun
// only, no materials. Composed after camera_lighting_shared.wgsl.

@group(2) @binding(0) var<storage, read> ray_tree_words: array<u32>;

// Outer bricks walked per pixel. Pipeline override set by render/far_voxels.rs
// only under --adaptive-far-voxel-budget; 24 is the uncapped walk.
override FAR_VOXEL_BRICK_STEPS: i32 = 24;

struct FarVoxelIn {
    // Box corner in 0..1.
    @location(0) corner: vec3<f32>,
    // xyz: chunk coordinate. w: the chunk tree's first word.
    @location(1) chunk: vec4<i32>,
}

struct FarVoxelOut {
    @builtin(position) pos: vec4<f32>,
    // Chunk-local voxel position on the box.
    @location(0) local: vec3<f32>,
    @location(1) @interpolate(flat) chunk: vec4<i32>,
}

struct FarVoxelPixel {
    @location(0) color: vec4<f32>,
    @builtin(frag_depth) depth: f32,
}

// Chunk minimum corner in voxels from the render origin.
fn far_voxel_corner(chunk: vec3<i32>) -> vec3<f32> {
    return vec3<f32>(chunk * 32 - cam.render_origin.xyz);
}

@vertex
fn vs_far_voxels(in: FarVoxelIn) -> FarVoxelOut {
    var out: FarVoxelOut;
    let scale = max(cam.world_params.x, 1e-6);
    out.local = in.corner * 32.0;
    let relative = (far_voxel_corner(in.chunk.xyz) + out.local) * scale - cam.eye_from_origin.xyz;
    out.pos = cam.view_proj * vec4<f32>(relative, 1.0);
    out.chunk = in.chunk;
    return out;
}

@fragment
fn fs_far_voxels(in: FarVoxelOut) -> FarVoxelPixel {
    let scale = max(cam.world_params.x, 1e-6);
    let corner = far_voxel_corner(in.chunk.xyz);
    let eye = cam.eye_from_origin.xyz / scale - corner;
    // Back faces are drawn, so the box point is where the ray leaves the chunk.
    let dir = in.local - eye;
    let hit = ray_tree_cast_capped(u32(in.chunk.w), eye, dir, 1.0001, FAR_VOXEL_BRICK_STEPS);
    if !hit.hit { discard; }
    let relative = (corner + eye + dir * hit.t) * scale - cam.eye_from_origin.xyz;
    // Pulled 0.2% toward the eye so the voxels win over the far cover behind them.
    let clip = cam.view_proj * vec4<f32>(relative * 0.998, 1.0);
    let normal = vec3<f32>(hit.normal);
    let sun = max(dot(normal, normalize(light.sun_dir_intensity.xyz)), 0.0);
    let ground = mix(vec3<f32>(0.20, 0.17, 0.13), vec3<f32>(0.13, 0.26, 0.08), max(normal.y, 0.0));
    var out: FarVoxelPixel;
    out.color = vec4<f32>(ground * (0.30 + sun) * light.sun_color_daylight.rgb, 1.0);
    out.depth = clip.z / clip.w;
    return out;
}
