//! Layout of the terrain frustum cull pass, shared by the renderer and build.rs.
//! build.rs checks shaders/gpu_cull.wgsl against these numbers.
#![allow(dead_code)]

/// The cull pass owns its own bind group 0.
pub const GROUP: u32 = 0;
pub const BINDING_PARAMS: u32 = 0;
pub const BINDING_SPHERES: u32 = 1;
pub const BINDING_ARGS: u32 = 2;
pub const BINDING_VISIBLE: u32 = 3;

pub const PARAMS_NAME: &str = "CullParams";
/// Five planes (left, right, bottom, top, near), draw count, screen-size cull
/// `min_proj_px`, `focal_px`, `far_dist`, then `eye` (vec3) and `far_min_indices` (u32, 0 = off).
pub const PARAMS_BYTES: u32 = 112;
/// One `vec4<f32>` bounding sphere (xyz centre, w radius) per draw.
pub const SPHERE_BYTES: u32 = 16;
/// `DrawIndexedIndirectArgs` words; `instance_count` is word 1.
pub const ARGS_WORDS: u32 = 5;
pub const WORKGROUP: u32 = 64;

/// Optional compaction pass (`VOXEL_INDIRECT_COMPACT=1`): group 0 as above plus group 1.
pub const COMPACT_GROUP: u32 = 1;
/// Per-draw `u32`: index of the draw's run start (output base and count slot).
pub const BINDING_RUN_BASE: u32 = 0;
/// Packed surviving `DrawIndexedIndirectArgs`, same byte offsets per run as the source list.
pub const BINDING_COMPACTED: u32 = 1;
/// Per-draw atomic `u32` counts; only run-start slots are used.
pub const BINDING_RUN_COUNTS: u32 = 2;
