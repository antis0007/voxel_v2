//! The standing sward over a grass top: rows of upright pixel cards shared
//! with the blade clumps and the authored plants rooted in the same turf.
//!
//! There is one description of a meadow: the column ecology in
//! `ground_detail::ecology` (sward mosaic, colonies, bare pockets, canopy
//! shade, trunk rings, light gaps). Its `sward_depth` says how deep the stand
//! is at a point, and a metre-scale hummock grain breaks the swell into
//! tussocks. The block top itself stays flat on the grid. The stand is drawn
//! as upright quads on a world lattice of texel rows, running along both
//! horizontal axes, and the shader (`sward_gap` in `world_shader.wgsl`) cuts
//! each card into blades: one blade per world texel along the row, as many
//! texels tall as an ordered dither matrix gives that texel. The silhouette is
//! a stippled comb of square pixels instead of a solid mound, and costs two
//! triangles per row with no blending or sorting.
//!
//! A corner's stand height is a pure function of its world position, the
//! generated trees and the four cells around it, and the rows sit on a world
//! lattice, so a row runs unbroken from cell to cell and chunk to chunk.
//! Corners touching a step, a side face or a covered cell have no stand: the
//! cards close onto the block top there.
use super::{BlockId, ChunkMesh, GeneratedChunk, Vertex3, mesh_block_at, world_pos_from_mesh_local};
use crate::world::CHUNK_SIZE;
use glam::{IVec3, Vec3};
use std::cell::RefCell;

/// Height of the deepest sward above the block top, metres.
const PEAK_M: f32 = 0.40;
/// World texels per metre: `PIXEL_RES` in `world_shader.wgsl`.
const TEXELS_PER_M: f32 = 20.0;
/// The world's texel rows are grouped in bands of `ROW_TEXELS`, and each band
/// carries one card on a texel of the band picked per run: the stand keeps one
/// density everywhere but its rows do not line up into a ruled grid. A card
/// passes through its texel's centre, so the shader's texel lookup never
/// straddles two blades.
const ROW_TEXELS: i64 = 5;
/// Length of one run of a row along its axis, texels. Each band starts its
/// runs at its own offset, so the jogs where a row moves to another texel are
/// staggered instead of all falling on the cell edges, where they read as the
/// voxel grid.
const RUN_TEXELS: i64 = 20;
/// A row whose stand is nowhere taller than this draws nothing, metres: under
/// one texel no blade has a pixel.
const MIN_STAND_M: f32 = 0.05;
/// Spacing of tussock hummocks inside the stand, metres.
const HUMMOCK_M: f32 = 1.3;
/// Max stand deviation at a cell edge to merge a split card run, metres
/// (half a 0.05 m texel, so blade pixels cannot change).
const MERGE_TOL_M: f32 = 0.01;
const MERGE_POS_TOL: f32 = 1e-4;
const MERGE_COLOR_TOL: f32 = 1.0 / 512.0;
const MERGE_NORMAL_DOT: f32 = 0.9999;

/// Stand height in metres for a sward depth of 0..=1. The open field keeps a
/// short stand a few texels tall, so every grass top carries blades and the
/// deep pockets rise out of a lawn instead of out of bare paint; worn ground
/// runs down to nothing.
fn stand_m(depth: f32) -> f32 {
    PEAK_M * (depth * 4.0).min(0.30 + 0.70 * depth)
}

/// `VOXEL_TURF_RELIEF=0` leaves the bare block top and uniform growth (A/B).
/// When the variable is set it wins; otherwise relief follows the saved
/// near-detail level (`GroundDetail`): on at Full and Reduced, off at Off.
pub(crate) fn enabled() -> bool {
    static FORCED: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    FORCED
        .get_or_init(|| std::env::var("VOXEL_TURF_RELIEF").ok().map(|v| v.trim() != "0"))
        .unwrap_or_else(|| super::ground_detail::ground_detail() != super::ground_detail::GroundDetail::Off)
}

pub(super) fn applies(block: BlockId, axis: usize, positive: bool) -> bool {
    enabled() && axis == 1 && positive && block == BlockId::Grass
}

fn hash(x: i32, z: i32, salt: u32) -> f32 {
    let key = (x as u32).wrapping_mul(0x9e37_79b9) ^ (z as u32).wrapping_mul(0x85eb_ca6b) ^ salt;
    let h = (key ^ (key >> 15)).wrapping_mul(0x2c1b_3c6d);
    ((h ^ (h >> 12)) >> 8) as f32 / (1u32 << 24) as f32
}

fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

fn value(x: f32, z: f32, cell: f32, salt: u32) -> f32 {
    let (u, v) = (x / cell, z / cell);
    let (i, j) = (u.floor(), v.floor());
    let (fx, fz) = (smooth(u - i), smooth(v - j));
    let (i, j) = (i as i32, j as i32);
    let a = hash(i, j, salt) + (hash(i + 1, j, salt) - hash(i, j, salt)) * fx;
    let b = hash(i, j + 1, salt) + (hash(i + 1, j + 1, salt) - hash(i, j + 1, salt)) * fx;
    a + (b - a) * fz
}

/// Sward at one corner: depth 0..=1 with the hummock grain, and dryness.
#[derive(Clone, Copy)]
struct Sward {
    depth: f32,
    dry: f32,
}

/// Corners -1..=33 on each axis: the rim's normals read one corner outside.
const SPAN: usize = CHUNK_SIZE as usize + 3;

struct Cache {
    chunk: IVec3,
    scale: u32,
    trees: usize,
    /// Per corner column: the plane it was sampled on and its sward.
    cells: Vec<Option<(i32, Sward)>>,
}

struct HalfCard {
    along: u8,
    texel: i64,
    run: i64,
    y: i32,
    key: f32,
    scale: f32,
    ends: [(Vertex3, f32); 2],
    from: i64,
    to: i64,
}

thread_local! {
    // A chunk asks for each corner about twenty times (four faces, their
    // normals and the plants on them); the ecology sample is the costly part.
    static CACHE: RefCell<Cache> = const {
        RefCell::new(Cache { chunk: IVec3::MAX, scale: 0, trees: 0, cells: Vec::new() })
    };
    static PENDING: RefCell<Vec<HalfCard>> = const { RefCell::new(Vec::new()) };
}

fn sample(chunk: &GeneratedChunk, corner: [i32; 3]) -> Sward {
    let world = world_pos_from_mesh_local(chunk, corner);
    let m = chunk.voxel_meters;
    let (x, y, z) = (world.x as f32 * m, world.y as f32 * m, world.z as f32 * m);
    let (stand, dry) = super::ground_detail::sward_at(chunk, x, z, y);
    // Tussocks: the stand breaks into hummocks, strongest where it is deep.
    let hummock = value(x, z, HUMMOCK_M, 0x7a11_c0de) * 0.7 + hash(world.x, world.z, 0x5bd1_1b87) * 0.3;
    Sward { depth: (stand * (0.62 + 0.76 * hummock)).min(1.0), dry }
}

fn sward(chunk: &GeneratedChunk, corner: [i32; 3]) -> Sward {
    let [x, y, z] = corner;
    let (ix, iz) = ((x + 1) as usize, (z + 1) as usize);
    if ix >= SPAN || iz >= SPAN {
        return sample(chunk, corner);
    }
    CACHE.with_borrow_mut(|cache| {
        let scale = chunk.voxel_meters.to_bits();
        if cache.chunk != chunk.chunk || cache.scale != scale || cache.trees != chunk.trees.len() {
            cache.chunk = chunk.chunk;
            cache.scale = scale;
            cache.trees = chunk.trees.len();
            cache.cells.clear();
            cache.cells.resize(SPAN * SPAN, None);
        }
        let slot = &mut cache.cells[iz * SPAN + ix];
        match *slot {
            Some((plane, sward)) if plane == y => sward,
            _ => {
                let sward = sample(chunk, corner);
                *slot = Some((y, sward));
                sward
            }
        }
    })
}

/// A grass top the sward stands on: open to the air, or under a plant that
/// grows out of the turf without capping it.
fn open_top(chunk: &GeneratedChunk, cell: [i32; 3]) -> bool {
    if mesh_block_at(chunk, cell) != BlockId::Grass {
        return false;
    }
    let above = mesh_block_at(chunk, [cell[0], cell[1] + 1, cell[2]]);
    above == BlockId::Air || super::solid::rooted_in_turf(above)
}

/// Sward at the top-plane corner `corner`, `None` where no stand grows.
fn lifted(chunk: &GeneratedChunk, corner: [i32; 3]) -> Option<Sward> {
    let [x, y, z] = corner;
    if !enabled() || chunk.voxel_meters > 1.0 {
        return None;
    }
    // One corner past the rim the cells are unknown; assume open turf there
    // so both chunks sharing the rim derive the same normal.
    let inside = |c: i32| (0..=CHUNK_SIZE).contains(&c);
    if inside(x) && inside(z) {
        let open = [(-1, -1), (0, -1), (-1, 0), (0, 0)]
            .into_iter()
            .all(|(dx, dz)| open_top(chunk, [x + dx, y - 1, z + dz]));
        if !open {
            return None;
        }
    }
    Some(sward(chunk, corner))
}

/// Stand height (voxels) at the top-plane corner at mesh-local `corner`.
fn lift(chunk: &GeneratedChunk, corner: [i32; 3]) -> f32 {
    lifted(chunk, corner).map_or(0.0, |s| stand_m(s.depth) / chunk.voxel_meters)
}

pub(super) struct Turf {
    /// Per-corner stand height above the block top, voxels.
    pub lift: [f32; 4],
    /// Per-corner slope of the stand's top, for lighting the cards.
    pub normals: [[f32; 3]; 4],
    /// Per-corner sward depth 0..=1 for the floor's tone.
    pub depth: [f32; 4],
    /// Per-corner dryness 0..=1: the straw the blade tips also take.
    pub dry: [f32; 4],
}

/// The stand over one grass top with corners `locals`: heights, slope and
/// sward. The top itself is left on the grid.
pub(super) fn apply(chunk: &GeneratedChunk, locals: &[[i32; 3]; 4]) -> Option<Turf> {
    if !enabled() || chunk.voxel_meters > 1.0 {
        return None;
    }
    let mut turf = Turf { lift: [0.0; 4], normals: [[0.0, 1.0, 0.0]; 4], depth: [0.0; 4], dry: [0.0; 4] };
    for (i, &c) in locals.iter().enumerate() {
        if let Some(s) = lifted(chunk, c) {
            turf.lift[i] = stand_m(s.depth) / chunk.voxel_meters;
            turf.depth[i] = s.depth;
            turf.dry[i] = s.dry;
        } else {
            // No stand at a step or wall: tone the floor as the stand beside
            // it rather than as worn soil, so terraces keep a green lip.
            let s = sward(chunk, c);
            turf.depth[i] = s.depth * 0.5;
            turf.dry[i] = s.dry;
        }
        let at = |dx: i32, dz: i32| lift(chunk, [c[0] + dx, c[1], c[2] + dz]);
        let n = Vec3::new(-(at(1, 0) - at(-1, 0)) * 0.5, 1.0, -(at(0, 1) - at(0, -1)) * 0.5);
        turf.normals[i] = n.normalize_or(Vec3::Y).to_array();
    }
    Some(turf)
}

/// Appends the stand's cards over the grass top whose four vertices start at
/// `first` and sit at the mesh-local corners `locals`. A card is an upright
/// rectangle across the cell on one world texel row, as tall as the stand at
/// its taller end, in the tuft family so it draws with the blades (no
/// back-face cull, the cutout-aware depth pass, no shadow), with:
/// `surface[0] = -(1 + rise)` marking the card, `rise` the vertex's height
/// above the card's foot in metres,
/// `surface[1]` the stand height in metres at that end of the row.
/// `surface[3]` stays 0: the finishing pass packs sky visibility into it.
pub(super) fn push_cards(
    mesh: &mut ChunkMesh,
    chunk: &GeneratedChunk,
    first: usize,
    locals: &[[i32; 3]; 4],
    turf: &Turf,
) {
    let scale = chunk.voxel_meters;
    if turf.lift.iter().all(|&lift| lift * scale < MIN_STAND_M) {
        return;
    }
    // The texel lattice has to divide the voxel, or a row would not sit on a
    // texel centre at both ends of the cell.
    let per_voxel = (scale * TEXELS_PER_M).round();
    if per_voxel < 1.0 || (scale * TEXELS_PER_M - per_voxel).abs() > 1e-3 {
        return;
    }
    let per_voxel = per_voxel as i64;
    let Some(floor) = mesh.vertices.get(first..first + 4) else { return };
    let floor: [Vertex3; 4] = std::array::from_fn(|i| floor[i]);
    let block = (floor[0].surface[2].max(0.0).round() as u32) / 64;
    let key = (block * 64 + crate::material::terrain_family::TUFT) as f32;
    let low = [0, 2].map(|axis| locals.iter().map(|c| c[axis]).min().unwrap_or(0));
    let span = [0, 2].map(|axis| locals.iter().map(|c| c[axis]).max().unwrap_or(0) - low[axis / 2]);
    let origin = world_pos_from_mesh_local(chunk, [low[0], locals[0][1], low[1]]);
    // Bilinear weights of the four floor corners at cell fractions `f` (x, z).
    let weights = |f: [f32; 2]| -> [f32; 4] {
        std::array::from_fn(|i| {
            let wx = if locals[i][0] == low[0] { 1.0 - f[0] } else { f[0] };
            let wz = if locals[i][2] == low[1] { 1.0 - f[1] } else { f[1] };
            wx * wz
        })
    };
    let mut cards = 0u64;
    // `along` is the horizontal axis the row runs on (0 = x, 1 = z); the row
    // sits at a fixed texel on the other one.
    for along in 0..2 {
        let across = 1 - along;
        let cells = span[across].max(1) as i64;
        let start = [origin.x, origin.z][across] as i64 * per_voxel;
        let end = start + cells * per_voxel;
        let run_cells = span[along].max(1) as i64;
        let run_start = [origin.x, origin.z][along] as i64 * per_voxel;
        let run_end = run_start + run_cells * per_voxel;
        let salt = 0x51ed_270b ^ along as u32;
        for band in start.div_euclid(ROW_TEXELS)..=(end - 1).div_euclid(ROW_TEXELS) {
            let offset = ((hash(band as i32, 0, salt ^ 0x0ff5_e7a1) * RUN_TEXELS as f32) as i64).min(RUN_TEXELS - 1);
            for run in (run_start + offset).div_euclid(RUN_TEXELS)..=(run_end - 1 + offset).div_euclid(RUN_TEXELS) {
                let pick = hash(band as i32, run as i32, salt);
                let texel = band * ROW_TEXELS + ((pick * ROW_TEXELS as f32) as i64).min(ROW_TEXELS - 1);
                if texel < start || texel >= end {
                    continue;
                }
                let at = (texel - start) as f32 + 0.5;
                let fraction = at / (cells * per_voxel) as f32;
                // The part of this run inside the quad, as fractions along it.
                let run_lo = run * RUN_TEXELS - offset;
                let run_hi = (run + 1) * RUN_TEXELS - offset;
                let from = run_lo.max(run_start);
                let to = run_hi.min(run_end);
                let length = (run_end - run_start) as f32;
                let span_f = [(from - run_start) as f32 / length, (to - run_start) as f32 / length];
                let ends = span_f.map(|f| {
                    let mut cell = [0.0; 2];
                    cell[along] = f;
                    cell[across] = fraction;
                    let w = weights(cell);
                    let mut vertex = floor[if f < 0.5 { 0 } else { 1 }];
                    let mut stand = 0.0;
                    vertex.pos = [0.0; 3];
                    vertex.color = [0.0; 3];
                    vertex.normal = [0.0; 3];
                    for i in 0..4 {
                        stand += w[i] * turf.lift[i] * scale;
                        for k in 0..3 {
                            vertex.pos[k] += w[i] * floor[i].pos[k];
                            vertex.color[k] += w[i] * floor[i].color[k];
                            vertex.normal[k] += w[i] * turf.normals[i][k];
                        }
                    }
                    vertex.normal = Vec3::from_array(vertex.normal).normalize_or(Vec3::Y).to_array();
                    (vertex, stand)
                });
                let height = ends[0].1.max(ends[1].1);
                if height < MIN_STAND_M {
                    continue;
                }
                if from > run_lo || to < run_hi {
                    let piece = HalfCard {
                        along: along as u8,
                        texel,
                        run,
                        y: origin.y,
                        key,
                        scale,
                        ends,
                        from,
                        to,
                    };
                    let hit = PENDING.with_borrow_mut(|pending| {
                        let idx = pending.iter().position(|p| {
                            p.along == piece.along
                                && p.texel == piece.texel
                                && p.run == piece.run
                                && p.y == piece.y
                                && p.key.to_bits() == piece.key.to_bits()
                                && (p.to == piece.from || piece.to == p.from)
                        });
                        if let Some(i) = idx {
                            Some(pending.remove(i))
                        } else {
                            pending.push(piece);
                            None
                        }
                    });
                    if let Some(other) = hit {
                        let current = HalfCard {
                            along: along as u8,
                            texel,
                            run,
                            y: origin.y,
                            key,
                            scale,
                            ends,
                            from,
                            to,
                        };
                        let (left, right) = if other.to == current.from {
                            (other, current)
                        } else {
                            (current, other)
                        };
                        if can_merge(&left, &right) {
                            emit_card(mesh, [left.ends[0], right.ends[1]], key, scale);
                            cards += 1;
                        } else {
                            emit_card(mesh, left.ends, left.key, left.scale);
                            emit_card(mesh, right.ends, right.key, right.scale);
                            cards += 2;
                        }
                    }
                } else {
                    emit_card(mesh, ends, key, scale);
                    cards += 1;
                }
            }
        }
    }
    RELIEF_VERTICES.fetch_add(4 * cards, std::sync::atomic::Ordering::Relaxed);
}

fn emit_card(mesh: &mut ChunkMesh, ends: [(Vertex3, f32); 2], key: f32, scale: f32) {
    let height = ends[0].1.max(ends[1].1);
    let base = mesh.vertices.len() as u32;
    for (end, t) in [(0, 0.0), (1, 0.0), (1, 1.0), (0, 1.0)] {
        let (mut v, stand) = ends[end];
        v.pos[1] += height / scale * t;
        v.surface = [-(1.0 + height * t), stand, key, 0.0];
        mesh.vertices.push(v);
    }
    mesh.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

fn can_merge(left: &HalfCard, right: &HalfCard) -> bool {
    let total = (right.to - left.from) as f32;
    if total <= 0.0 {
        return false;
    }
    let t = (left.to - left.from) as f32 / total;
    let (a, a_stand) = left.ends[0];
    let (b, b_stand) = right.ends[1];
    let blend_pos = Vec3::from_array(a.pos).lerp(Vec3::from_array(b.pos), t);
    let blend_stand = a_stand + (b_stand - a_stand) * t;
    let blend_color = [
        a.color[0] + (b.color[0] - a.color[0]) * t,
        a.color[1] + (b.color[1] - a.color[1]) * t,
        a.color[2] + (b.color[2] - a.color[2]) * t,
    ];
    let blend_normal = Vec3::from_array(a.normal)
        .lerp(Vec3::from_array(b.normal), t)
        .normalize_or(Vec3::Y);
    for &(mid, mid_stand) in &[left.ends[1], right.ends[0]] {
        if (Vec3::from_array(mid.pos) - blend_pos).length_squared() > MERGE_POS_TOL * MERGE_POS_TOL {
            return false;
        }
        if (mid_stand - blend_stand).abs() > MERGE_TOL_M {
            return false;
        }
        for k in 0..3 {
            if (mid.color[k] - blend_color[k]).abs() > MERGE_COLOR_TOL {
                return false;
            }
        }
        if Vec3::from_array(mid.normal).dot(blend_normal) <= MERGE_NORMAL_DOT {
            return false;
        }
    }
    true
}

/// Emits any unmatched split cards left in `PENDING` in insertion order.
pub(super) fn flush_cards(mesh: &mut ChunkMesh) {
    let mut cards = 0u64;
    PENDING.with_borrow_mut(|pending| {
        for half in pending.drain(..) {
            emit_card(mesh, half.ends, half.key, half.scale);
            cards += 1;
        }
    });
    if cards > 0 {
        RELIEF_VERTICES.fetch_add(4 * cards, std::sync::atomic::Ordering::Relaxed);
    }
}

static RELIEF_VERTICES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Sward card vertices added by all chunk meshes since start (4 per card).
pub fn relief_vertices() -> u64 {
    RELIEF_VERTICES.load(std::sync::atomic::Ordering::Relaxed)
}

/// Zeroes the relief counter with the ground-cover counters so one A/B window
/// reads both meshers together. Counter only; mesh output is unchanged.
pub(super) fn reset_relief_vertices() {
    RELIEF_VERTICES.store(0, std::sync::atomic::Ordering::Relaxed);
}
