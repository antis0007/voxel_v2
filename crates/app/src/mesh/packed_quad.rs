//! Packed terrain quad (ENG-MESH-10 step 2, record, survey and CPU stream).
//!
//! One 8-byte record stands for the four `Vertex3` and six indices of a plain
//! axis-aligned terrain quad (248 bytes). Nothing draws from it yet: the survey
//! reads a finished `ChunkMesh` and reports how much of it the record can carry,
//! so the saving is measured before the pipeline is built. `split` builds the
//! stream itself (records plus residual vertices) under the same switch.
//!
//! Bit layout, low to high: x, y, z (6 each), width - 1, height - 1 (5 each),
//! face (3), corner occlusion (4 x 2), material row (16), skylight (6, zero
//! until occlusion and light leave the merge key), diagonal cut (1), 2 spare.
//!
//! `expand` is the CPU mirror of the vertex-pulling stage; with
//! `VOXEL_TERRAIN_PACKED_QUADS=expand` the arena uploads the pulled mesh.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use super::{ChunkMesh, Vertex3};

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct PackedQuad(pub u64);

pub const PACKED_QUAD_BYTES: u64 = std::mem::size_of::<PackedQuad>() as u64;
const QUAD_VERTEX_BYTES: u64 = 4 * std::mem::size_of::<Vertex3>() as u64;
const QUAD_INDEX_BYTES: u64 = 6 * 4;
const MAX_ORIGIN: u32 = 63;
const MAX_EXTENT: u32 = 32;
/// Shader key is `texture_kind + material_id * 64`.
const KEY_STRIDE: u32 = 64;
const AO_LEVELS: f32 = 3.0;

impl PackedQuad {
    /// `None` when a field does not fit its bits.
    pub fn pack(origin: [u32; 3], width: u32, height: u32, face: u32, ao: [u32; 4], material: u32) -> Option<Self> {
        if origin.iter().any(|&c| c > MAX_ORIGIN)
            || !(1..=MAX_EXTENT).contains(&width)
            || !(1..=MAX_EXTENT).contains(&height)
            || face > 5
            || ao.iter().any(|&a| a > 3)
            || material > u32::from(u16::MAX)
        {
            return None;
        }
        let ao = ao[0] | ao[1] << 2 | ao[2] << 4 | ao[3] << 6;
        Some(Self(
            u64::from(origin[0])
                | u64::from(origin[1]) << 6
                | u64::from(origin[2]) << 12
                | u64::from(width - 1) << 18
                | u64::from(height - 1) << 23
                | u64::from(face) << 28
                | u64::from(ao) << 31
                | u64::from(material) << 39,
        ))
    }

    fn bits(self, shift: u32, width: u32) -> u32 {
        ((self.0 >> shift) & ((1 << width) - 1)) as u32
    }

    /// Inverse of `pack`: the fields a vertex-pulling stage reads back.
    pub fn unpack(self) -> Unpacked {
        let ao = self.bits(31, 8);
        Unpacked {
            origin: [self.bits(0, 6), self.bits(6, 6), self.bits(12, 6)],
            width: self.bits(18, 5) + 1,
            height: self.bits(23, 5) + 1,
            face: self.bits(28, 3),
            ao: [ao & 3, ao >> 2 & 3, ao >> 4 & 3, ao >> 6 & 3],
            material: self.bits(39, 16),
        }
    }

    /// The four corners a vertex-pulling stage would emit, as position, normal
    /// and occlusion. Corner `k` sits at `origin + (k & 1) * width` along the
    /// first in-plane axis and `(k >> 1) * height` along the second. `None` for
    /// a record whose face is not one of the six.
    pub fn corners(self) -> Option<[PulledCorner; 4]> {
        let q = self.unpack();
        if q.face > 5 {
            return None;
        }
        let axis = (q.face / 2) as usize;
        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
        let mut normal = [0.0; 3];
        normal[axis] = if q.face % 2 == 0 { 1.0 } else { -1.0 };
        let mut out = [PulledCorner { pos: [0.0; 3], normal, ao: 0.0 }; 4];
        for (k, corner) in out.iter_mut().enumerate() {
            let mut cell = q.origin;
            cell[u] += (k as u32 & 1) * q.width;
            cell[v] += (k as u32 >> 1) * q.height;
            corner.pos = cell.map(|c| c as f32);
            corner.ao = q.ao[k] as f32 / AO_LEVELS;
        }
        Some(out)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unpacked {
    pub origin: [u32; 3],
    pub width: u32,
    pub height: u32,
    pub face: u32,
    pub ao: [u32; 4],
    pub material: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PulledCorner {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub ao: f32,
}

/// Whether expanding `record` gives back the geometry of `source` (the four
/// vertices it was packed from): same corner positions and normal, occlusion
/// within one quantising step.
fn round_trips(record: PackedQuad, source: &[Vertex3]) -> bool {
    let Some(pulled) = record.corners() else { return false };
    source.len() == 4
        && source.iter().all(|vertex| {
            pulled.iter().any(|corner| {
                corner.pos == vertex.pos
                    && corner.normal == vertex.normal
                    && (corner.ao - vertex.ao_strength.clamp(0.0, 1.0)).abs() <= 0.5 / AO_LEVELS + 1.0 / 255.0
            })
        })
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Survey {
    /// Packed quads whose record does not expand back to the source corners.
    /// Must stay zero before anything draws from the record.
    pub round_trip_failures: u64,
    /// Quads the record can carry.
    pub packed_quads: u64,
    /// Of those, quads whose corner occlusion is not one of the four 2-bit levels.
    pub inexact_occlusion: u64,
    /// Bytes of the mesh as uploaded today.
    pub current_bytes: u64,
    /// Bytes with packable quads as records and the rest left in `Vertex3`.
    pub packed_bytes: u64,
}

/// Classifies every index group of a finished mesh. Read-only.
/// Minimum corner of the chunk a mesh lies in. Meshes hold absolute voxel
/// positions until upload (`gpu_upload::localize_into`), while a record holds
/// chunk-local cells, so packing subtracts this and pulling adds it back.
fn chunk_base(mesh: &ChunkMesh) -> [f32; 3] {
    let mut low = [f32::INFINITY; 3];
    for vertex in &mesh.vertices {
        for (low, c) in low.iter_mut().zip(vertex.pos) {
            *low = low.min(c);
        }
    }
    let size = engine_core::CHUNK_SIZE as f32;
    low.map(|c| if c.is_finite() { (c / size).floor() * size } else { 0.0 })
}

/// `mesh` with chunk-local positions, and the base that was subtracted.
fn localised(mesh: &ChunkMesh) -> (ChunkMesh, [f32; 3]) {
    let base = chunk_base(mesh);
    let vertices = mesh.vertices.iter().map(|v| Vertex3 {
        pos: [v.pos[0] - base[0], v.pos[1] - base[1], v.pos[2] - base[2]],
        ..*v
    }).collect();
    (ChunkMesh { vertices, indices: mesh.indices.clone() }, base)
}

pub fn survey(mesh: &ChunkMesh) -> Survey {
    let (local, _) = localised(mesh);
    let mesh = &local;
    let current_bytes = std::mem::size_of_val(mesh.vertices.as_slice()) as u64
        + std::mem::size_of_val(mesh.indices.as_slice()) as u64;
    let mut out = Survey { current_bytes, packed_bytes: current_bytes, ..Survey::default() };
    let mut at = 0;
    while let Some(group) = mesh.indices.get(at..at + 6) {
        match quad_record(mesh, group) {
            Some((record, exact)) => {
                let first = group.iter().min().map_or(0, |&i| i as usize);
                let source = mesh.vertices.get(first..first + 4).unwrap_or(&[]);
                out.round_trip_failures += u64::from(!round_trips(record, source));
                out.packed_quads += 1;
                out.inexact_occlusion += u64::from(!exact);
                out.packed_bytes = out.packed_bytes.saturating_sub(QUAD_VERTEX_BYTES + QUAD_INDEX_BYTES)
                    + PACKED_QUAD_BYTES;
                at += 6;
            }
            // Not a quad here: step one triangle so a later quad still lines up.
            None => at += 3,
        }
    }
    out
}

/// The record for six indices over four consecutive vertices, and whether its
/// occlusion survived quantising.
fn quad_record(mesh: &ChunkMesh, group: &[u32]) -> Option<(PackedQuad, bool)> {
    let first = *group.iter().min()?;
    if group.iter().any(|&i| i - first > 3) {
        return None;
    }
    let corners = mesh.vertices.get(first as usize..first as usize + 4)?;
    let head = corners.first()?;
    if corners.iter().any(|v| v.normal != head.normal || v.color != head.color || v.surface != head.surface) {
        return None;
    }
    let axis = head.normal.iter().position(|n| n.abs() == 1.0)?;
    if head.normal.iter().enumerate().any(|(i, n)| i != axis && *n != 0.0) {
        return None;
    }
    let mut lo = [u32::MAX; 3];
    let mut hi = [0u32; 3];
    for v in corners {
        for i in 0..3 {
            let c = v.pos[i];
            if c < 0.0 || c > MAX_ORIGIN as f32 || c.fract() != 0.0 {
                return None;
            }
            lo[i] = lo[i].min(c as u32);
            hi[i] = hi[i].max(c as u32);
        }
    }
    let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
    if lo[axis] != hi[axis] {
        return None;
    }
    let key = head.surface[2];
    if key < 0.0 || key.fract() != 0.0 {
        return None;
    }
    let material = key as u32 / KEY_STRIDE;
    if material == 0 {
        return None;
    }
    let mut exact = true;
    let mut ao = [0u32; 4];
    // Occlusion is stored by corner position, not source vertex order, so the
    // expansion needs no per-quad winding. Each corner must be hit exactly once.
    let mut seen = 0u32;
    for vertex in corners {
        let k = usize::from(vertex.pos[u] as u32 == hi[u]) | usize::from(vertex.pos[v] as u32 == hi[v]) << 1;
        seen |= 1 << k;
        let scaled = vertex.ao_strength.clamp(0.0, 1.0) * AO_LEVELS;
        ao[k] = scaled.round() as u32;
        exact &= (scaled - scaled.round()).abs() < 1.0 / 255.0;
    }
    if seen != 0b1111 {
        return None;
    }
    let face = axis as u32 * 2 + u32::from(head.normal[axis] < 0.0);
    let record = PackedQuad::pack(lo, hi[u] - lo[u], hi[v] - lo[v], face, ao, material)?;
    Some((record, exact))
}

const SKYLIGHT_SHIFT: u32 = 55;
const SKYLIGHT_LEVELS: f32 = 63.0;

impl PackedQuad {
    /// The 6-bit skylight lane, zero from `pack`.
    pub fn skylight(self) -> u32 {
        self.bits(SKYLIGHT_SHIFT, 6)
    }

    fn with_skylight(self, level: u32) -> Self {
        Self(self.0 | u64::from(level.min(SKYLIGHT_LEVELS as u32)) << SKYLIGHT_SHIFT)
    }

    /// First spare bit: the quad is cut along corners 1-2 instead of 0-3.
    fn with_diagonal(self, flipped: bool) -> Self {
        Self(self.0 | u64::from(flipped) << DIAGONAL_SHIFT)
    }

    /// The six corner numbers of the two triangles, wound counter-clockwise
    /// about the face normal.
    pub fn corner_indices(self) -> [u32; 6] {
        match (self.bits(DIAGONAL_SHIFT, 1) == 1, self.bits(28, 3) % 2 == 1) {
            (false, false) => [0, 1, 3, 0, 3, 2],
            (false, true) => [0, 3, 1, 0, 2, 3],
            (true, false) => [1, 3, 2, 1, 2, 0],
            (true, true) => [1, 2, 3, 1, 0, 2],
        }
    }

    /// CPU mirror of the vertex-pulling stage: the four `Vertex3` this record
    /// and its material row stand for. `None` without a table row.
    pub fn pulled_vertices(self) -> Option<[Vertex3; 4]> {
        let corners = self.corners()?;
        let material = self.unpack().material as usize;
        let (color, roughness, specular) = table_rows().get(material).copied().flatten()?;
        let key = table_keys().get(material).copied().flatten()?;
        let sky = self.skylight() as f32 / SKYLIGHT_LEVELS;
        Some(corners.map(|c| Vertex3 {
            pos: c.pos,
            color,
            normal: c.normal,
            surface: [roughness, specular, key, sky],
            ao_strength: c.ao,
        }))
    }
}

impl PackedQuad {
    /// The record as a GPU buffer holds it: low word, then high word. WGSL has
    /// no 64-bit integer, so `terrain_packed_quad_vertex`
    /// (shaders/terrain_material_table.wgsl) reads these two.
    pub fn gpu_words(self) -> [u32; 2] {
        [self.0 as u32, (self.0 >> 32) as u32]
    }

    /// Host mirror of the shader's 32-bit field reads, compared with the 64-bit
    /// ones. Change the shifts here and in the shader in the same patch.
    pub fn words_agree(self) -> bool {
        let [lo, hi] = self.gpu_words();
        let ao = lo >> 31 | (hi & 127) << 1;
        let from_words = Unpacked {
            origin: [lo & 63, lo >> 6 & 63, lo >> 12 & 63],
            width: (lo >> 18 & 31) + 1,
            height: (lo >> 23 & 31) + 1,
            face: lo >> 28 & 7,
            ao: [ao & 3, ao >> 2 & 3, ao >> 4 & 3, ao >> 6 & 3],
            material: hi >> 7 & 65535,
        };
        from_words == self.unpack()
            && hi >> 23 & 63 == self.skylight()
            && hi >> 29 & 1 == self.bits(DIAGONAL_SHIFT, 1)
    }
}

static WORD_MISMATCHES: AtomicU64 = AtomicU64::new(0);

const DIAGONAL_SHIFT: u32 = 61;
/// Occlusion and skylight may differ from the source by less than one 8-bit step.
const PULL_TOLERANCE: f32 = 1.0e-4;

/// Shader key per material row, beside `table_rows`.
fn table_keys() -> &'static [Option<f32>] {
    static KEYS: OnceLock<Vec<Option<f32>>> = OnceLock::new();
    KEYS.get_or_init(|| {
        let blocks = crate::material::ALL_BLOCK_IDS;
        let mut keys = vec![None; blocks.len() + 1];
        for &block in blocks {
            let surface = super::table_face(block).1;
            if let Some(key) = keys.get_mut(surface.material_id as usize) {
                *key = Some(surface.shader_key());
            }
        }
        keys
    })
}

/// Whether the source quad is cut along corners 1-2: the index named twice in
/// the first triangle pair sits on the cut.
fn flipped_diagonal(record: PackedQuad, mesh: &ChunkMesh, group: &[u32]) -> bool {
    let q = record.unpack();
    let axis = (q.face / 2) as usize % 3;
    let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
    let repeated = group.iter().enumerate().find(|(n, i)| group.get(..*n).is_some_and(|seen| seen.contains(i)));
    repeated.and_then(|(_, &i)| mesh.vertices.get(i as usize)).is_some_and(|vertex| {
        let k = u32::from(vertex.pos[u] as u32 != q.origin[u]) | u32::from(vertex.pos[v] as u32 != q.origin[v]) << 1;
        k == 1 || k == 2
    })
}

/// Whether pulling `record` reproduces the source quad: every source vertex
/// equals a pulled one and the source winds counter-clockwise about its normal.
fn pulls_back(record: PackedQuad, mesh: &ChunkMesh, group: &[u32]) -> bool {
    let Some(pulled) = record.pulled_vertices() else { return false };
    let source = |n: usize| group.get(n).and_then(|&i| mesh.vertices.get(i as usize));
    let same = |a: &Vertex3, b: &Vertex3| {
        a.pos == b.pos
            && a.color == b.color
            && a.normal == b.normal
            && a.surface[..3] == b.surface[..3]
            && (a.surface[3] - b.surface[3]).abs() <= PULL_TOLERANCE
            && (a.ao_strength - b.ao_strength).abs() <= PULL_TOLERANCE
    };
    let (Some(a), Some(b), Some(c)) = (source(0), source(1), source(2)) else { return false };
    let pos = |v: &Vertex3| glam::Vec3::from_array(v.pos);
    let winding = (pos(b) - pos(a)).cross(pos(c) - pos(a)).dot(glam::Vec3::from_array(a.normal));
    winding > 0.0 && (0..6).all(|n| source(n).is_some_and(|vertex| pulled.iter().any(|p| same(p, vertex))))
}

/// Rebuilds a drawable mesh from a stream: residual triangles first, then four
/// pulled vertices and six indices per record. `None` when a record has no
/// material row or the vertex count leaves `u32`.
pub fn expand(stream: &PackedStream) -> Option<ChunkMesh> {
    let mut vertices = Vec::with_capacity(stream.vertices.len() + stream.quads.len() * 4);
    let mut indices = Vec::with_capacity(stream.indices.len() + stream.quads.len() * 6);
    vertices.extend_from_slice(&stream.vertices);
    indices.extend_from_slice(&stream.indices);
    for record in &stream.quads {
        let first = u32::try_from(vertices.len()).ok()?;
        vertices.extend(record.pulled_vertices()?.into_iter().map(|v| Vertex3 {
            pos: [v.pos[0] + stream.base[0], v.pos[1] + stream.base[1], v.pos[2] + stream.base[2]],
            ..v
        }));
        indices.extend(record.corner_indices().map(|i| first + i));
    }
    Some(ChunkMesh { vertices, indices })
}

static EXPANDED: AtomicU64 = AtomicU64::new(0);
static EXPAND_KEPT_SOURCE: AtomicU64 = AtomicU64::new(0);

/// `VOXEL_TERRAIN_PACKED_QUADS=expand` uploads each mesh as its packed stream
/// pulled back to `Vertex3` on the CPU, so a capture shows what the records
/// carry before a GPU stage reads them. Saves no memory. Triangle order changes
/// (residual first); a mesh that would grow keeps its source.
pub fn expand_for_upload(mesh: &mut ChunkMesh) {
    static ON: OnceLock<bool> = OnceLock::new();
    if !*ON.get_or_init(|| std::env::var("VOXEL_TERRAIN_PACKED_QUADS").as_deref() == Ok("expand")) {
        return;
    }
    let stream = split(mesh);
    let pulled = if stream.quads.is_empty() { None } else { expand(&stream) };
    let done = match pulled {
        Some(pulled) if pulled.vertices.len() <= mesh.vertices.len() && pulled.indices.len() <= mesh.indices.len() => {
            *mesh = pulled;
            EXPANDED.fetch_add(1, Ordering::Relaxed) + 1
        }
        _ => {
            EXPAND_KEPT_SOURCE.fetch_add(1, Ordering::Relaxed);
            return;
        }
    };
    if done % REPORT_EVERY == 0 {
        eprintln!(
            "[terrain-packed-quads] expand meshes={done} kept_source={}",
            EXPAND_KEPT_SOURCE.load(Ordering::Relaxed),
        );
    }
}

/// A mesh as the packed pipeline would hold it: records for the quads the
/// material table can shade, and everything else left as `Vertex3` triangles.
/// CPU only so far; nothing uploads or draws it.
#[derive(Default)]
pub struct PackedStream {
    pub quads: Vec<PackedQuad>,
    /// Chunk corner the records are local to, in the residual's absolute frame.
    pub base: [f32; 3],
    pub vertices: Vec<Vertex3>,
    pub indices: Vec<u32>,
    /// Axis-aligned quads kept as vertices because their colour or finish is not
    /// their material row (tints, flora parts).
    pub table_mismatches: u64,
    /// Records whose sky access is not one of the 64 levels.
    pub inexact_skylight: u64,
    /// Table-shaded quads kept as vertices because pulling the record would not
    /// reproduce them (occlusion or skylight off its levels, winding, shader key).
    pub pull_mismatches: u64,
}

impl PackedStream {
    pub fn bytes(&self) -> u64 {
        std::mem::size_of_val(self.quads.as_slice()) as u64
            + std::mem::size_of_val(self.vertices.as_slice()) as u64
            + std::mem::size_of_val(self.indices.as_slice()) as u64
    }
}

/// Colour, roughness and specular per material row, as the GPU table holds them
/// (render/terrain_material_table.rs builds its rows from the same call).
fn table_rows() -> &'static [Option<([f32; 3], f32, f32)>] {
    static ROWS: OnceLock<Vec<Option<([f32; 3], f32, f32)>>> = OnceLock::new();
    ROWS.get_or_init(|| {
        let blocks = crate::material::ALL_BLOCK_IDS;
        let mut rows = vec![None; blocks.len() + 1];
        for &block in blocks {
            let (color, surface) = super::table_face(block);
            if let Some(row) = rows.get_mut(surface.material_id as usize) {
                *row = Some((color, surface.roughness, surface.specular));
            }
        }
        rows
    })
}

/// Same rule as the vertex stage: a vertex is the table's only when it equals
/// its row exactly.
fn table_supplies(vertex: &Vertex3, material: u32) -> bool {
    table_rows().get(material as usize).copied().flatten().is_some_and(|(color, roughness, specular)| {
        vertex.color == color && vertex.surface[0] == roughness && vertex.surface[1] == specular
    })
}

/// Splits a finished mesh into records and a residual `Vertex3` mesh. Read-only;
/// triangles with an index past the vertex list are dropped.
pub fn split(source: &ChunkMesh) -> PackedStream {
    const UNMAPPED: u32 = u32::MAX;
    // Records are found on chunk-local positions; residual vertices are copied
    // from the source so they keep their exact absolute values.
    let (local, base) = localised(source);
    let mesh = &local;
    let mut out = PackedStream { base, ..PackedStream::default() };
    let mut remap = vec![UNMAPPED; mesh.vertices.len()];
    let mut keep = |out: &mut PackedStream, triangle: &[u32]| {
        if triangle.len() != 3 || triangle.iter().any(|&i| i as usize >= mesh.vertices.len()) {
            return;
        }
        for &i in triangle {
            let (Some(slot), Some(vertex)) = (remap.get_mut(i as usize), source.vertices.get(i as usize)) else {
                continue;
            };
            if *slot == UNMAPPED {
                *slot = out.vertices.len() as u32;
                out.vertices.push(*vertex);
            }
            out.indices.push(*slot);
        }
    };
    let mut at = 0;
    while let Some(group) = mesh.indices.get(at..at + 6) {
        let head = group.iter().min().and_then(|&i| mesh.vertices.get(i as usize));
        // A record is kept only when pulling it back reproduces the source quad.
        let sky = head.map_or(0.0, |head| head.surface[3] * SKYLIGHT_LEVELS);
        let finished = |record: PackedQuad| {
            record
                .with_skylight(sky.clamp(0.0, SKYLIGHT_LEVELS).round() as u32)
                .with_diagonal(flipped_diagonal(record, mesh, group))
        };
        match (quad_record(mesh, group), head) {
            (Some((record, _)), Some(head))
                if table_supplies(head, record.unpack().material) && pulls_back(finished(record), mesh, group) =>
            {
                let exact = (0.0..=SKYLIGHT_LEVELS).contains(&sky) && (sky - sky.round()).abs() < 1.0 / 255.0;
                out.inexact_skylight += u64::from(!exact);
                out.quads.push(finished(record));
                at += 6;
            }
            (Some((record, _)), Some(head)) if table_supplies(head, record.unpack().material) => {
                out.pull_mismatches += 1;
                keep(&mut out, group.get(..3).unwrap_or(&[]));
                at += 3;
            }
            (found, _) => {
                out.table_mismatches += u64::from(found.is_some());
                // Step one triangle, as the survey does, so a later quad lines up.
                keep(&mut out, group.get(..3).unwrap_or(&[]));
                at += 3;
            }
        }
    }
    for triangle in mesh.indices.get(at..).unwrap_or(&[]).chunks(3) {
        keep(&mut out, triangle);
    }
    out
}

static CORNER_CENSUS: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];

/// Why axis-aligned grid quads do or do not fit one record: counts of quads,
/// then of quads whose corners differ per attribute or sit off a level grid.
/// Diagnostic for choosing the record's fields.
fn corner_census(mesh: &ChunkMesh) -> [u64; 9] {
    let (local, _) = localised(mesh);
    let mut out = [0u64; 9];
    let mut at = 0;
    while let Some(group) = local.indices.get(at..at + 6) {
        let first = group.iter().min().map_or(0, |&i| i as usize);
        let corners = local.vertices.get(first..first + 4).filter(|_| group.iter().all(|&i| i as usize - first <= 3));
        let quad = corners.filter(|c| {
            let n = c[0].normal;
            n.iter().filter(|a| a.abs() == 1.0).count() == 1
                && n.iter().filter(|a| **a == 0.0).count() == 2
                && c.iter().all(|v| v.normal == n && v.pos.iter().all(|p| p.fract() == 0.0 && (0.0..=63.0).contains(p)))
        });
        let Some(c) = quad else { at += 3; continue };
        at += 6;
        let off = |value: f32, levels: f32| ((value * levels) - (value * levels).round()).abs() > 1.0 / 255.0;
        out[0] += 1;
        out[1] += u64::from(c.iter().any(|v| v.color != c[0].color));
        out[2] += u64::from(c.iter().any(|v| v.surface[..2] != c[0].surface[..2]));
        out[3] += u64::from(c.iter().any(|v| v.surface[2] != c[0].surface[2]));
        out[4] += u64::from(c.iter().any(|v| v.surface[3] != c[0].surface[3]));
        out[5] += u64::from(c.iter().any(|v| off(v.ao_strength.clamp(0.0, 1.0), 3.0)));
        out[6] += u64::from(c.iter().any(|v| off(v.ao_strength.clamp(0.0, 1.0), 15.0)));
        out[7] += u64::from(c.iter().any(|v| off(v.surface[3].clamp(0.0, 1.0), 63.0)));
        out[8] += u64::from(c[0].surface[2] < 64.0);
    }
    out
}

static STREAM_QUADS: AtomicU64 = AtomicU64::new(0);
static STREAM_BYTES: AtomicU64 = AtomicU64::new(0);
static TABLE_MISMATCHES: AtomicU64 = AtomicU64::new(0);
static INEXACT_SKYLIGHT: AtomicU64 = AtomicU64::new(0);
static PULL_MISMATCHES: AtomicU64 = AtomicU64::new(0);

/// `VOXEL_TERRAIN_PACKED_QUADS=stats` surveys every mesh handed to the arena.
/// Development switch; read once. Unset costs one cached load per upload.
fn stats_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("VOXEL_TERRAIN_PACKED_QUADS").as_deref() == Ok("stats"))
}

static MESHES: AtomicU64 = AtomicU64::new(0);
static QUADS: AtomicU64 = AtomicU64::new(0);
static INEXACT: AtomicU64 = AtomicU64::new(0);
static ROUND_TRIP_FAILURES: AtomicU64 = AtomicU64::new(0);
static CURRENT: AtomicU64 = AtomicU64::new(0);
static PACKED: AtomicU64 = AtomicU64::new(0);
const REPORT_EVERY: u64 = 256;

/// Called per arena upload. Totals are cumulative over uploads, not a resident
/// count: a remeshed chunk is counted again.
pub fn record_upload(mesh: &ChunkMesh) {
    if !stats_enabled() {
        return;
    }
    let found = survey(mesh);
    QUADS.fetch_add(found.packed_quads, Ordering::Relaxed);
    INEXACT.fetch_add(found.inexact_occlusion, Ordering::Relaxed);
    ROUND_TRIP_FAILURES.fetch_add(found.round_trip_failures, Ordering::Relaxed);
    let current = CURRENT.fetch_add(found.current_bytes, Ordering::Relaxed) + found.current_bytes;
    let packed = PACKED.fetch_add(found.packed_bytes, Ordering::Relaxed) + found.packed_bytes;
    // The stream as it would be stored: unlike the survey above it keeps quads
    // the material table cannot shade as vertices.
    let stream = split(mesh);
    STREAM_QUADS.fetch_add(stream.quads.len() as u64, Ordering::Relaxed);
    TABLE_MISMATCHES.fetch_add(stream.table_mismatches, Ordering::Relaxed);
    INEXACT_SKYLIGHT.fetch_add(stream.inexact_skylight, Ordering::Relaxed);
    PULL_MISMATCHES.fetch_add(stream.pull_mismatches, Ordering::Relaxed);
    let stream_bytes = STREAM_BYTES.fetch_add(stream.bytes(), Ordering::Relaxed) + stream.bytes();
    let word_mismatches = stream.quads.iter().filter(|record| !record.words_agree()).count() as u64;
    WORD_MISMATCHES.fetch_add(word_mismatches, Ordering::Relaxed);
    let reasons = corner_census(mesh);
    for (total, count) in CORNER_CENSUS.iter().zip(reasons) {
        total.fetch_add(count, Ordering::Relaxed);
    }
    let meshes = MESHES.fetch_add(1, Ordering::Relaxed) + 1;
    if meshes % REPORT_EVERY == 0 {
        let c: Vec<u64> = CORNER_CENSUS.iter().map(|n| n.load(Ordering::Relaxed)).collect();
        eprintln!(
            "[terrain-packed-quads] axis quads={} corners differ in: colour={} roughness/specular={} key={} sky={} | occlusion off 4 levels={} off 16 levels={} | sky off 64 levels={} | no block key={}",
            c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7], c[8],
        );
        eprintln!(
            "[terrain-packed-quads] gpu word decode mismatches={}",
            WORD_MISMATCHES.load(Ordering::Relaxed),
        );
        eprintln!(
            "[terrain-packed-quads] stream quads={} table_mismatches={} pull_mismatches={} inexact_skylight={} bytes_per_mesh={} ratio={:.2}",
            STREAM_QUADS.load(Ordering::Relaxed),
            TABLE_MISMATCHES.load(Ordering::Relaxed),
            PULL_MISMATCHES.load(Ordering::Relaxed),
            INEXACT_SKYLIGHT.load(Ordering::Relaxed),
            stream_bytes / meshes,
            current as f64 / stream_bytes.max(1) as f64,
        );
        eprintln!(
            "[terrain-packed-quads] meshes={meshes} quads={} inexact_occlusion={} round_trip_failures={} bytes_per_mesh now={} packed={} ratio={:.2}",
            QUADS.load(Ordering::Relaxed),
            INEXACT.load(Ordering::Relaxed),
            ROUND_TRIP_FAILURES.load(Ordering::Relaxed),
            current / meshes,
            packed / meshes,
            current as f64 / packed.max(1) as f64,
        );
    }
}
