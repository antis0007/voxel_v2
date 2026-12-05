//! Layout of the terrain material table, shared by the renderer and build.rs.
//! The host row asserts these numbers at compile time and build.rs checks the
//! validated WGSL declaration against them, so a reorder, a resize or a moved
//! binding on either side fails the build.
// Each side reads a different part of this file.
#![allow(dead_code)]

/// World surface group (`world surface layout` in render.rs).
pub const GROUP: u32 = 3;
/// Bindings 0-10 of that group are taken; the next free index is `BINDING + 1`.
pub const BINDING: u32 = 11;
/// WGSL names in shaders/terrain_material_table.wgsl.
pub const TABLE_NAME: &str = "terrain_materials";
pub const ROW_NAME: &str = "TerrainMaterialRow";
/// Pipeline override that selects the table path in the terrain vertex stage.
pub const SWITCH_OVERRIDE: &str = "TERRAIN_MATERIAL_TABLE";

pub const ROW_BYTES: u32 = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Vec3F32,
    F32,
    U32,
}

/// Name, byte offset and type of every row field, in declaration order.
pub const ROW_FIELDS: [(&str, u32, Field); 6] = [
    ("color", 0, Field::Vec3F32),
    ("roughness", 12, Field::F32),
    ("specular", 16, Field::F32),
    ("detail", 20, Field::F32),
    ("ao_strength", 24, Field::F32),
    ("shader_key", 28, Field::U32),
];
