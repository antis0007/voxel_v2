// Terrain material table (render/terrain_material_table.rs). Row `k` holds
// what a plain full-cube face of block key `k` carries per vertex today; row 0
// is "no block". build.rs checks this declaration against the host layout
// (render/terrain_material_table/layout.rs): change both in the same patch.
struct TerrainMaterialRow {
    // sRGB palette colour, as in the vertex stream.
    color: vec3<f32>,
    roughness: f32,
    specular: f32,
    // Unread by terrain today: resident vertices carry sky access in this lane.
    detail: f32,
    // Scale the mesher applies to corner occlusion.
    ao_strength: f32,
    // Surface family + 64 * block key, as `surface.z`.
    shader_key: u32,
}

@group(3) @binding(11) var<storage, read> terrain_materials: array<TerrainMaterialRow>;

// 0: per-vertex values. 1: plain terrain takes colour, roughness and specular
// from the table. 2: as 1, and paints block faces the table did not supply.
override TERRAIN_MATERIAL_TABLE: u32 = 0u;

// Tints, flora parts and crown corners put their own values under a block key,
// and the stream has no bit that marks them. A vertex is the table's only when
// it equals its row exactly, which also keeps the picture unchanged.
fn terrain_material_vertex(source: VsIn) -> VsIn {
    if TERRAIN_MATERIAL_TABLE == 0u { return source; }
    let block = u32(round(max(source.surface.z, 0.0))) / 64u;
    if block == 0u || block >= arrayLength(&terrain_materials) { return source; }
    let row = terrain_materials[block];
    var in = source;
    if all(source.color == row.color) && source.surface.x == row.roughness
        && source.surface.y == row.specular {
        in.color = row.color;
        in.surface.x = row.roughness;
        in.surface.y = row.specular;
    } else if TERRAIN_MATERIAL_TABLE == 2u {
        in.color = vec3<f32>(1.0, 0.0, 1.0);
    }
    return in;
}

// Vertex pulling for packed terrain quads (mesh/packed_quad.rs). Nothing calls
// this yet: it is the GPU side of `PackedQuad::pulled_vertices` and
// `corner_indices`, kept beside the table it reads so both validate together.
// `lo` and `hi` are the record's low and high 32 bits (`PackedQuad::gpu_words`);
// change the bit layout there and here in the same patch.
struct PackedQuadVertex {
    // Chunk-local voxel position.
    pos: vec3<f32>,
    color: vec3<f32>,
    normal: vec3<f32>,
    surface: vec4<f32>,
    ao_strength: f32,
}

// `draw_index` is the vertex number of a non-indexed draw: six per record.
fn terrain_packed_quad_vertex(lo: u32, hi: u32, draw_index: u32) -> PackedQuadVertex {
    let face = min((lo >> 28u) & 7u, 5u);
    let axis = face / 2u;
    let u = (axis + 1u) % 3u;
    let v = (axis + 2u) % 3u;
    let odd = (face & 1u) == 1u;
    // Counter-clockwise about the normal; bit 61 cuts along corners 1-2.
    var order = array<u32, 6>(0u, 1u, 3u, 0u, 3u, 2u);
    if ((hi >> 29u) & 1u) == 1u {
        if odd { order = array<u32, 6>(1u, 2u, 3u, 1u, 0u, 2u); }
        else { order = array<u32, 6>(1u, 3u, 2u, 1u, 2u, 0u); }
    } else if odd {
        order = array<u32, 6>(0u, 3u, 1u, 0u, 2u, 3u);
    }
    let corner = order[draw_index % 6u];
    var cell = array<f32, 3>(f32(lo & 63u), f32((lo >> 6u) & 63u), f32((lo >> 12u) & 63u));
    cell[u] += f32((corner & 1u) * (((lo >> 18u) & 31u) + 1u));
    cell[v] += f32((corner >> 1u) * (((lo >> 23u) & 31u) + 1u));
    var normal = array<f32, 3>(0.0, 0.0, 0.0);
    normal[axis] = select(1.0, -1.0, odd);
    // Occlusion straddles the words: bit 31 of `lo`, then seven bits of `hi`.
    let occlusion = (lo >> 31u) | ((hi & 127u) << 1u);
    var material = (hi >> 7u) & 65535u;
    if material >= arrayLength(&terrain_materials) { material = 0u; }
    let row = terrain_materials[material];
    var out: PackedQuadVertex;
    out.pos = vec3<f32>(cell[0], cell[1], cell[2]);
    out.color = row.color;
    out.normal = vec3<f32>(normal[0], normal[1], normal[2]);
    out.surface = vec4<f32>(row.roughness, row.specular, f32(row.shader_key), f32((hi >> 23u) & 63u) / 63.0);
    out.ao_strength = f32((occlusion >> (corner * 2u)) & 3u) / 3.0;
    return out;
}
