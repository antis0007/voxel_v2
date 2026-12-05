use super::{BlockId, ChunkMesh, GeneratedChunk, Vertex3};
use engine_worldgen::PalmSegment;
use glam::Vec3;

pub(super) const VERTICES: usize = 40;
pub(super) const INDICES: usize = 60;
/// Midrib plus one leaflet pair, used past 96 m by `far_canopy_thinning`.
pub(super) const HALVED_VERTICES: usize = 24;
pub(super) const HALVED_INDICES: usize = 36;
/// Leaflet rows (position along the interval, droop) for the full frond.
const FULL_ROWS: [(f32, f32); 2] = [(0.20, 0.38), (0.66, 0.50)];
/// One centred row: half the leaflet cutouts of a full segment.
const HALVED_ROWS: [(f32, f32); 1] = [(0.43, 0.44)];

pub(super) fn resident(chunk: &GeneratedChunk) -> Vec<PalmSegment> {
    let mut segments = Vec::new();
    resident_into(chunk, &mut segments);
    segments
}

/// Same segments in the same order as `resident`, written into `segments`
/// (cleared first) so a worker can keep the buffer between chunks.
pub(super) fn resident_into(chunk: &GeneratedChunk, segments: &mut Vec<PalmSegment>) {
    segments.clear();
    let Some(cfg) = chunk.flora_config else { return };
    if cfg.generator_version < engine_voxel::PALM_SPECIES_GENERATOR
        || !chunk.blocks.contains(&BlockId::PalmLeaves) {
        return;
    }
    let scale = cfg.voxel_meters();
    let stride = cfg.blocks_for_span(12.0);
    for tree in &chunk.trees {
        if tree.canopy != engine_worldgen::TreeCanopy::Palm { continue; }
        let x = (tree.x / scale).round() as i32;
        let z = (tree.z / scale).round() as i32;
        for segment in engine_worldgen::palm_segments(&cfg, x.div_euclid(stride), z.div_euclid(stride)) {
            let cell_at = |t| (segment.start.lerp(segment.end, t) / scale).floor().as_ivec3();
            let cell = cell_at(0.5);
            if cell.div_euclid(glam::IVec3::splat(32)) != chunk.chunk { continue; }
            let supported = |cell| matches!(chunk.get_world(cell), BlockId::PalmLeaves | BlockId::Log);
            // At voxel corners a continuous rib can cross an empty centre
            // cell. Require live foliage on both sides before bridging it.
            if supported(cell) || (chunk.get_world(cell) == BlockId::Air
                && supported(cell_at(0.2)) && supported(cell_at(0.8))) {
                segments.push(segment);
            }
        }
    }
}

/// One midrib interval with two pairs of leaflets. Segment endpoints are
/// shared across chunks and with the horizon mesh.
pub(crate) fn append(mesh: &mut ChunkMesh, segment: PalmSegment, scale: f32, ao: f32) {
    append_rows(mesh, segment, scale, ao, &FULL_ROWS);
}

/// Far-thinned segment: same midrib, one leaflet pair instead of two.
pub(super) fn append_halved(mesh: &mut ChunkMesh, segment: PalmSegment, scale: f32, ao: f32) {
    append_rows(mesh, segment, scale, ao, &HALVED_ROWS);
}

fn append_rows(mesh: &mut ChunkMesh, segment: PalmSegment, scale: f32, ao: f32, rows: &[(f32, f32)]) {
    let PalmSegment { start, end, width, index } = segment;
    let forward = (end - start).normalize();
    let across = forward.cross(Vec3::Y).normalize();
    let up = across.cross(forward).normalize();
    let surface = BlockId::PalmLeaves.surface();
    let color = BlockId::PalmLeaves.color((start / scale).floor().as_ivec3());
    let mut blade = |points: [Vec3; 4], shades: [f32; 4]| {
        let normal = (points[1] - points[0]).cross(points[2] - points[0]).normalize_or(up);
        for side in [1.0, -1.0] {
            let base = mesh.vertices.len() as u32;
            for (point, shade) in points.into_iter().zip(shades) {
                mesh.vertices.push(Vertex3 {
                    pos: (point / scale).to_array(),
                    normal: (normal * side).to_array(),
                    color: color.map(|c| c * shade),
                    surface: [surface.roughness, surface.specular, surface.shader_key(), if ao < 0.0 { 0.0 } else { surface.detail_strength }],
                    ao_strength: ao,
                });
            }
            let order = if side > 0.0 { [0, 1, 2, 0, 2, 3] } else { [0, 2, 1, 0, 3, 2] };
            mesh.indices.extend(order.map(|i| base + i));
        }
    };
    let rib = |i: usize| (0.080 - i as f32 * 0.0062).max(0.012);
    let a = across * rib(index);
    let b = across * rib(index + 1);
    blade([start - a, start + a, end + b, end - b], [1.14, 0.96, 0.98, 1.16]);

    let interval = start.distance(end);
    for &(position, droop) in rows {
        let root = start.lerp(end, position);
        for side in [-1.0, 1.0] {
            let spread = across * (side * width * 1.18);
            let sweep = forward * interval * 0.40;
            // Broader shoulders overlap, with alternating droop so adjacent
            // leaflets lie at different angles.
            let tip = root + spread + sweep - up * (width * droop);
            let shoulder = root.lerp(tip, 0.46);
            let half = forward * (interval * 0.37);
            blade([root, shoulder - half, tip, shoulder + half], [1.04, 0.92, 1.08, 1.0]);
        }
    }
}
