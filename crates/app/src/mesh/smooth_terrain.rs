//! Natural-Only Surface Nets terrain mesher and unified O(1) smooth SDF query.
//!
//! Natural terrain blocks (grass, dirt, stone, sand, snow, ore, etc.) are meshed
//! using zero-table Dual Surface Nets directly from the existing `BlockId` grid
//! (zero extra chunk memory and zero save-ABI changes). Constructed/man-made
//! blocks remain crisp greedy cubes and seamlessly anchor adjacent smooth cells.
//!
//! Both the chunk mesher and modern vehicle physics evaluate the exact same
//! 2x2x2 voxel-center occupancy field so rendered hills and wheel contacts agree.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use glam::{IVec3, Vec3};

use super::{ChunkMesh, GeneratedChunk, PADDED_CHUNK_SIZE, Vertex3};
use crate::world::{BlockId, CHUNK_SIZE, World};

const N: usize = CHUNK_SIZE as usize;
const P: usize = PADDED_CHUNK_SIZE as usize;
/// Dual grid has (N + 1) cells per axis (indices 0..=32 in padded space).
const D: usize = N + 1;

/// 0 = default/env, 1 = forced Legacy Blocky, 2 = forced Modern Surface Nets.
static SMOOTH_TERRAIN_OVERRIDE: AtomicU8 = AtomicU8::new(0);
static SMOOTH_TERRAIN_CHANGED: AtomicBool = AtomicBool::new(false);

/// Default / env-configured smooth terrain state (opt-in via `VOXEL_SMOOTH_TERRAIN=1` or Settings).
fn default_enabled() -> bool {
    static ENV: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENV.get_or_init(|| {
        std::env::var("VOXEL_SMOOTH_TERRAIN")
            .ok()
            .is_some_and(|v| v.trim() == "1" || v.trim().eq_ignore_ascii_case("true"))
    })
}

/// Smooth-surface meadow flora is opt-out (`VOXEL_SMOOTH_MEADOW=0`), so the
/// smooth terrain can be evaluated without the extra blade geometry.
pub(super) fn meadow_enabled() -> bool {
    static ENV: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENV.get_or_init(|| {
        std::env::var("VOXEL_SMOOTH_MEADOW")
            .ok()
            .map_or(true, |v| v.trim() != "0" && !v.trim().eq_ignore_ascii_case("false"))
    })
}

/// Whether Natural-Only Surface Nets terrain smoothing is currently active.
pub fn enabled() -> bool {
    match SMOOTH_TERRAIN_OVERRIDE.load(Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => default_enabled(),
    }
}

/// Toggle smooth natural terrain at runtime (triggers chunk remesh on change).
pub fn set_enabled(on: bool) {
    let prev = enabled();
    SMOOTH_TERRAIN_OVERRIDE.store(if on { 2 } else { 1 }, Ordering::Relaxed);
    if prev != on {
        SMOOTH_TERRAIN_CHANGED.store(true, Ordering::Relaxed);
    }
}

/// Consume pending smooth-terrain toggle change so the main loop remeshes chunks.
pub fn take_changed() -> bool {
    SMOOTH_TERRAIN_CHANGED.swap(false, Ordering::Relaxed)
}

/// Blocks that belong to naturally generated earth/rock/soil/sand/snow terrain.
/// Constructed materials (planks, bricks, steel, machines, glass, etc.) return false
/// so player buildings and ruins remain crisp voxel architecture.
#[inline]
pub fn is_natural_terrain(b: BlockId) -> bool {
    matches!(
        b,
        BlockId::Grass
            | BlockId::Dirt
            | BlockId::Stone
            | BlockId::Sand
            | BlockId::Sandstone
            | BlockId::Gravel
            | BlockId::SnowGrass
            | BlockId::SnowLayer
            | BlockId::Clay
            | BlockId::Mud
            | BlockId::Basalt
            | BlockId::Limestone
            | BlockId::Hellstone
            | BlockId::LightlessStone
            | BlockId::FungalSoil
            | BlockId::GroveMoss
            | BlockId::GloamingMoss
            | BlockId::Ash
            | BlockId::Paydirt
            | BlockId::CoalOre
            | BlockId::IronOre
            | BlockId::CopperOre
            | BlockId::TinOre
            | BlockId::Hematite
            | BlockId::Magnetite
            | BlockId::GoldQuartz
            | BlockId::Chalcopyrite
            | BlockId::Malachite
            | BlockId::Cassiterite
            | BlockId::OchreSandstone
            | BlockId::GrottoStone
    ) || b.soil_equivalent() != b
}

/// Occupancy predicate for the smooth dual field: all solid opaque blocks occupy
/// the field so smooth terrain seals cleanly against constructed walls/foundations.
#[inline]
pub fn is_field_solid(b: BlockId) -> bool {
    b.is_solid() && b.is_opaque() && !b.is_leaf_cutout()
}

/// Surface traction parameters `(grip_mult, rolling_drag_mult, label)` for vehicle tires.
#[inline]
pub fn surface_traction(b: BlockId) -> (f32, f32) {
    match b {
        BlockId::Ice => (0.28, 0.35),
        BlockId::SnowGrass | BlockId::SnowLayer => (0.58, 1.30),
        BlockId::Sand | BlockId::Paydirt | BlockId::Ash => (0.68, 1.45),
        BlockId::Mud => (0.48, 1.85),
        BlockId::Gravel => (0.78, 1.15),
        BlockId::Grass | BlockId::Dirt | BlockId::Clay | BlockId::FungalSoil | BlockId::GroveMoss => (0.92, 1.05),
        BlockId::Stone
        | BlockId::Basalt
        | BlockId::Limestone
        | BlockId::Sandstone
        | BlockId::Concrete
        | BlockId::StoneBricks
        | BlockId::Cobblestone
        | BlockId::SteelPlate => (1.15, 0.85),
        _ if b.is_liquid() => (0.35, 2.60),
        _ => (1.0, 1.0),
    }
}

/// 12 edges of a 2x2x2 dual cell, as pairs of corner indices in `0..8`
/// where bit 0 = x, bit 1 = y, bit 2 = z.
const CELL_EDGES: [(usize, usize); 12] = [
    (0, 1), (2, 3), (4, 5), (6, 7), // X edges
    (0, 2), (1, 3), (4, 6), (5, 7), // Y edges
    (0, 4), (1, 5), (2, 6), (3, 7), // Z edges
];

const CORNER_POS: [[f32; 3]; 8] = [
    [0.0, 0.0, 0.0],
    [1.0, 0.0, 0.0],
    [0.0, 1.0, 0.0],
    [1.0, 1.0, 0.0],
    [0.0, 0.0, 1.0],
    [1.0, 0.0, 1.0],
    [0.0, 1.0, 1.0],
    [1.0, 1.0, 1.0],
];

#[derive(Clone, Copy)]
struct DualCell {
    pos: [f32; 3],
    normal: [f32; 3],
    color: [f32; 3],
    ao: f32,
}

#[derive(Clone, Copy)]
struct SmoothQuad {
    corners: [u32; 4],
    block: BlockId,
    world_cell: IVec3,
}

/// Pre-planned Natural-Only Surface Nets geometry for one chunk.
pub(super) struct SmoothTerrainPlan {
    cells: Vec<DualCell>,
    quads: Vec<SmoothQuad>,
}

impl SmoothTerrainPlan {
    pub fn empty() -> Self {
        Self {
            cells: Vec::new(),
            quads: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.quads.is_empty()
    }

    pub fn vertices(&self) -> usize {
        self.quads.len() * 4
    }

    pub fn indices(&self) -> usize {
        self.quads.len() * 6
    }

    /// Plan Natural-Only Surface Nets quads for `chunk` (called during `SolidPlan::for_lod`).
    pub fn plan(chunk: &GeneratedChunk, cancelled: &AtomicBool) -> Option<Self> {
        let mut cell_index = vec![u32::MAX; D * D * D];
        let mut cells = Vec::new();
        let mut quads = Vec::new();
        let origin = (chunk.chunk * CHUNK_SIZE).as_vec3();

        #[inline]
        fn idx_p(x: usize, y: usize, z: usize) -> usize {
            (y * P + z) * P + x
        }
        #[inline]
        fn idx_d(x: usize, y: usize, z: usize) -> usize {
            (y * D + z) * D + x
        }

        // Helper to lazily create/fetch a dual cell vertex at padded dual coord (cx, cy, cz) in 0..D.
        let mut get_or_create_cell = |cx: usize, cy: usize, cz: usize| -> u32 {
            let di = idx_d(cx, cy, cz);
            let existing = cell_index[di];
            if existing != u32::MAX {
                return existing;
            }
            let mut occ = [false; 8];
            let mut solid_count = 0u32;
            let mut has_constructed = false;
            let mut color_sum = Vec3::ZERO;
            let mut color_count = 0u32;
            for c in 0..8 {
                let dx = c & 1;
                let dy = (c >> 1) & 1;
                let dz = (c >> 2) & 1;
                let b = chunk.blocks[idx_p(cx + dx, cy + dy, cz + dz)];
                let s = is_field_solid(b);
                occ[c] = s;
                if s {
                    solid_count += 1;
                    if is_natural_terrain(b) {
                        let wc = chunk.chunk * CHUNK_SIZE
                            + IVec3::new(
                                (cx + dx) as i32 - 1,
                                (cy + dy) as i32 - 1,
                                (cz + dz) as i32 - 1,
                            );
                        color_sum += Vec3::from_array(b.color(wc));
                        color_count += 1;
                    } else {
                        has_constructed = true;
                    }
                }
            }
            let mut sum = Vec3::ZERO;
            let mut crossings = 0u32;
            for (a, b) in CELL_EDGES {
                if occ[a] != occ[b] {
                    let pa = Vec3::from_array(CORNER_POS[a]);
                    let pb = Vec3::from_array(CORNER_POS[b]);
                    sum += (pa + pb) * 0.5;
                    crossings += 1;
                }
            }
            let mut local = if crossings > 0 {
                sum / crossings as f32
            } else {
                Vec3::splat(0.5)
            };
            // Keep smooth vertices anchored closer to grid center when touching constructed blocks
            // so natural slopes meet man-made walls/foundations without micro-gaps.
            if has_constructed {
                local = local.lerp(Vec3::splat(0.5), 0.65);
            }

            // Trilinear occupancy-field gradient evaluated at the vertex position.
            // The old binary ±1 gradient quantised normals to 26 directions, which
            // read as faceted low-poly bands on smooth hills; this varies
            // continuously inside each cell and keeps the same 8 corner lookups.
            let mut grad = Vec3::ZERO;
            for c in 0..8 {
                let dx = c & 1;
                let dy = (c >> 1) & 1;
                let dz = (c >> 2) & 1;
                let v = if occ[c] { 1.0f32 } else { 0.0 };
                let wx = if dx == 1 { local.x } else { 1.0 - local.x };
                let wy = if dy == 1 { local.y } else { 1.0 - local.y };
                let wz = if dz == 1 { local.z } else { 1.0 - local.z };
                let dwx = if dx == 1 { 1.0 } else { -1.0 };
                let dwy = if dy == 1 { 1.0 } else { -1.0 };
                let dwz = if dz == 1 { 1.0 } else { -1.0 };
                grad.x += v * dwx * wy * wz;
                grad.y += v * wx * dwy * wz;
                grad.z += v * wx * wy * dwz;
            }
            // Occupancy is 1 inside solid, so the outward normal is minus the gradient.
            let normal = (-grad).normalize_or(Vec3::Y);
            // Subtle crevice AO: cells surrounded by more solid corners darken slightly.
            let ao = (1.12 - solid_count as f32 * 0.045).clamp(0.72, 1.0);
            let world_pos = origin + Vec3::new(cx as f32 - 0.5, cy as f32 - 0.5, cz as f32 - 0.5) + local;
            let avg_color = if color_count > 0 {
                (color_sum / color_count as f32).to_array()
            } else {
                [0.24, 0.34, 0.16]
            };
            let id = cells.len() as u32;
            cells.push(DualCell {
                pos: world_pos.to_array(),
                normal: normal.to_array(),
                color: avg_color,
                ao,
            });
            cell_index[di] = id;
            id
        };

        // Iterate over all interior voxels (1..=N) and emit 1 quad per sign-changing +X, +Y, +Z edge
        // where the solid side is natural terrain. Every surrounding dual cell lies inside 0..D.
        for y in 1..=N {
            if cancelled.load(Ordering::Relaxed) {
                return None;
            }
            for z in 1..=N {
                let row = idx_p(0, y, z);
                for x in 1..=N {
                    let b0 = chunk.blocks[row + x];
                    let s0 = is_field_solid(b0);
                    let n0 = s0 && is_natural_terrain(b0);

                    // +X edge: (x, y, z) -> (x+1, y, z)
                    let bx = chunk.blocks[row + x + 1];
                    let sx = is_field_solid(bx);
                    if s0 != sx {
                        let nx = sx && is_natural_terrain(bx);
                        if n0 || nx {
                            let c00 = get_or_create_cell(x, y - 1, z - 1);
                            let c10 = get_or_create_cell(x, y, z - 1);
                            let c11 = get_or_create_cell(x, y, z);
                            let c01 = get_or_create_cell(x, y - 1, z);
                            let (corners, block, wc) = if s0 {
                                ([c00, c10, c11, c01], b0, IVec3::new(x as i32 - 1, y as i32 - 1, z as i32 - 1))
                            } else {
                                ([c00, c01, c11, c10], bx, IVec3::new(x as i32, y as i32 - 1, z as i32 - 1))
                            };
                            quads.push(SmoothQuad {
                                corners,
                                block,
                                world_cell: chunk.chunk * CHUNK_SIZE + wc,
                            });
                        }
                    }

                    // +Y edge: (x, y, z) -> (x, y+1, z)
                    let by = chunk.blocks[idx_p(x, y + 1, z)];
                    let sy = is_field_solid(by);
                    if s0 != sy {
                        let ny = sy && is_natural_terrain(by);
                        if n0 || ny {
                            let c00 = get_or_create_cell(x - 1, y, z - 1);
                            let c01 = get_or_create_cell(x - 1, y, z);
                            let c11 = get_or_create_cell(x, y, z);
                            let c10 = get_or_create_cell(x, y, z - 1);
                            let (corners, block, wc) = if s0 {
                                ([c00, c01, c11, c10], b0, IVec3::new(x as i32 - 1, y as i32 - 1, z as i32 - 1))
                            } else {
                                ([c00, c10, c11, c01], by, IVec3::new(x as i32 - 1, y as i32, z as i32 - 1))
                            };
                            quads.push(SmoothQuad {
                                corners,
                                block,
                                world_cell: chunk.chunk * CHUNK_SIZE + wc,
                            });
                        }
                    }

                    // +Z edge: (x, y, z) -> (x, y, z+1)
                    let bz = chunk.blocks[idx_p(x, y, z + 1)];
                    let sz = is_field_solid(bz);
                    if s0 != sz {
                        let nz = sz && is_natural_terrain(bz);
                        if n0 || nz {
                            let c00 = get_or_create_cell(x - 1, y - 1, z);
                            let c10 = get_or_create_cell(x, y - 1, z);
                            let c11 = get_or_create_cell(x, y, z);
                            let c01 = get_or_create_cell(x - 1, y, z);
                            let (corners, block, wc) = if s0 {
                                ([c00, c10, c11, c01], b0, IVec3::new(x as i32 - 1, y as i32 - 1, z as i32 - 1))
                            } else {
                                ([c00, c01, c11, c10], bz, IVec3::new(x as i32 - 1, y as i32 - 1, z as i32))
                            };
                            quads.push(SmoothQuad {
                                corners,
                                block,
                                world_cell: chunk.chunk * CHUNK_SIZE + wc,
                            });
                        }
                    }
                }
            }
        }

        Some(Self { cells, quads })
    }

    /// Emit all planned Surface Nets quads into `mesh`, applying `project` for curved worlds.
    /// When `emit_meadow` is true (LOD 0), scatters smooth-conforming 3D meadow grass blades,
    /// tall golden seed stalks, and clustered wildflowers directly onto smooth grass slopes.
    pub fn append(&self, mesh: &mut ChunkMesh, emit_meadow: bool, project: impl Fn(Vec3) -> Vec3) {
        if self.quads.is_empty() {
            return;
        }
        mesh.vertices.reserve(self.quads.len() * 4);
        mesh.indices.reserve(self.quads.len() * 6);

        // Weathered hillside limestone/granite tint for steep natural slopes.
        let rock_tint = Vec3::new(0.31, 0.28, 0.23);

        for q in &self.quads {
            let surface = q.block.surface();
            let quad_col = Vec3::from_array(q.block.color(q.world_cell));
            let base = mesh.vertices.len() as u32;
            let surface_packed = [
                surface.roughness,
                surface.specular,
                surface.shader_key(),
                surface.detail_strength,
            ];
            let mut aos = [1.0f32; 4];
            let mut corner_p = [Vec3::ZERO; 4];
            let mut avg_n = Vec3::ZERO;
            for (k, &ci) in q.corners.iter().enumerate() {
                let c = self.cells[ci as usize];
                let raw_p = Vec3::from_array(c.pos);
                let raw_n = Vec3::from_array(c.normal);
                let p = project(raw_p);
                corner_p[k] = p;
                // Rotate normal into the projected frame (curved planets / ringworlds).
                let n_proj = (project(raw_p + raw_n * 0.05) - p).normalize_or_zero();
                let final_n = if n_proj.length_squared() > 0.5 { n_proj } else { raw_n };
                avg_n += final_n;
                // Keep the quad's own material identity dominant; the cell average only
                // softens the 1 m material border instead of turning grass into mud.
                let mut vcol = quad_col.lerp(Vec3::from_array(c.color), 0.18);
                if matches!(q.block, BlockId::Grass | BlockId::Dirt) && final_n.y < 0.62 {
                    let rock_w = ((0.62 - final_n.y) / 0.34).clamp(0.0, 1.0);
                    let smooth_w = rock_w * rock_w * (3.0 - 2.0 * rock_w);
                    vcol = vcol.lerp(rock_tint, smooth_w * 0.60);
                }
                let ao = 1.0 - (1.0 - c.ao) * surface.ao_strength;
                aos[k] = ao;
                mesh.vertices.push(Vertex3 {
                    pos: p.to_array(),
                    color: vcol.to_array(),
                    normal: final_n.to_array(),
                    surface: surface_packed,
                    ao_strength: ao,
                });
            }
            if aos[0] + aos[2] > aos[1] + aos[3] {
                mesh.indices.extend_from_slice(&[base, base + 1, base + 3, base + 1, base + 2, base + 3]);
            } else {
                mesh.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
            }

            // Smooth-conforming meadow grass blades, golden seed stalks & clustered wildflowers (LOD 0).
            if emit_meadow && q.block == BlockId::Grass {
                let surf_n = avg_n.normalize_or(Vec3::Y);
                if surf_n.y > 0.72 {
                    emit_smooth_meadow_tufts(mesh, corner_p, surf_n, quad_col, q.world_cell);
                }
            }
        }
    }
}

#[inline]
fn meadow_hash(x: i32, y: i32, z: i32, salt: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x27d4_eb2d)
        ^ (y as u32).wrapping_mul(0x1656_67b1)
        ^ (z as u32).wrapping_mul(0x9e37_79b9)
        ^ salt.wrapping_mul(0x85eb_ca6b);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    (h & 0x00ff_ffff) as f32 * (1.0 / 16_777_216.0)
}

/// Emit double-sided curved meadow grass blades, tall dry seed stalks, and clustered
/// white/yellow wildflowers rooted directly onto a smooth Surface Nets grass quad.
fn emit_smooth_meadow_tufts(
    mesh: &mut ChunkMesh,
    corners: [Vec3; 4],
    surf_n: Vec3,
    base_col: Vec3,
    wc: IVec3,
) {
    if !meadow_enabled() {
        return;
    }
    let foliage_surf = [0.85, 0.04, 6.0, 0.0];
    let tangent_u = surf_n.cross(if surf_n.x.abs() < 0.8 { Vec3::X } else { Vec3::Z }).normalize_or(Vec3::X);
    let tangent_v = surf_n.cross(tangent_u).normalize_or(Vec3::Z);

    let push_blade = |mesh: &mut ChunkMesh,
                      root: Vec3,
                      width: f32,
                      height: f32,
                      angle: f32,
                      lean: f32,
                      root_col: [f32; 3],
                      tip_col: [f32; 3]| {
        let dir = tangent_u * angle.cos() + tangent_v * angle.sin();
        let side = surf_n.cross(dir).normalize_or(tangent_u) * (width * 0.5);
        let p0 = root - side;
        let p1 = root + side;
        let tip = root + surf_n * height + dir * (height * lean);
        let n_front = (p1 - p0).cross(tip - p0).normalize_or(surf_n);
        let n_back = -n_front;
        // Slightly upward-biased foliage normal so meadows shade as soft volumetric turf
        let nf = (n_front * 0.45 + surf_n * 0.55).normalize_or(surf_n).to_array();
        let nb = (n_back * 0.45 + surf_n * 0.55).normalize_or(surf_n).to_array();
        let b0 = mesh.vertices.len() as u32;
        mesh.vertices.push(Vertex3 { pos: p0.to_array(), color: root_col, normal: nf, surface: foliage_surf, ao_strength: 0.52 });
        mesh.vertices.push(Vertex3 { pos: p1.to_array(), color: root_col, normal: nf, surface: foliage_surf, ao_strength: 0.52 });
        mesh.vertices.push(Vertex3 { pos: tip.to_array(), color: tip_col, normal: nf, surface: foliage_surf, ao_strength: 1.0 });
        mesh.vertices.push(Vertex3 { pos: p0.to_array(), color: root_col, normal: nb, surface: foliage_surf, ao_strength: 0.52 });
        mesh.vertices.push(Vertex3 { pos: tip.to_array(), color: tip_col, normal: nb, surface: foliage_surf, ao_strength: 1.0 });
        mesh.vertices.push(Vertex3 { pos: p1.to_array(), color: root_col, normal: nb, surface: foliage_surf, ao_strength: 0.52 });
        mesh.indices.extend_from_slice(&[b0, b0 + 1, b0 + 2, b0 + 3, b0 + 4, b0 + 5]);
    };

    let sample_quad = |u: f32, v: f32| -> Vec3 {
        let a = corners[0].lerp(corners[1], u);
        let b = corners[3].lerp(corners[2], u);
        a.lerp(b, v)
    };

    // 3 organic meadow grass blades per smooth quad (natural olive-green root -> warm sunlit tip)
    let root_green = (base_col * 0.72).to_array();
    let tip_green = (base_col * Vec3::new(1.12, 1.16, 0.86)).min(Vec3::ONE).to_array();
    for i in 0..3u32 {
        let u = 0.12 + meadow_hash(wc.x, wc.y, wc.z, i * 7 + 1) * 0.76;
        let v = 0.12 + meadow_hash(wc.x, wc.y, wc.z, i * 7 + 2) * 0.76;
        let angle = meadow_hash(wc.x, wc.y, wc.z, i * 7 + 3) * std::f32::consts::TAU;
        let h = 0.22 + meadow_hash(wc.x, wc.y, wc.z, i * 7 + 4) * 0.26;
        let lean = 0.24 + meadow_hash(wc.x, wc.y, wc.z, i * 7 + 5) * 0.32;
        let root = sample_quad(u, v) - surf_n * 0.04;
        push_blade(mesh, root, 0.14, h, angle, lean, root_green, tip_green);
    }

    // Occasional tall golden-straw seed stalk (signature photoreal meadow texture)
    if meadow_hash(wc.x, wc.y, wc.z, 41) < 0.12 {
        let u = 0.18 + meadow_hash(wc.x, wc.y, wc.z, 42) * 0.64;
        let v = 0.18 + meadow_hash(wc.x, wc.y, wc.z, 43) * 0.64;
        let angle = meadow_hash(wc.x, wc.y, wc.z, 44) * std::f32::consts::TAU;
        let h = 0.54 + meadow_hash(wc.x, wc.y, wc.z, 45) * 0.32;
        let root = sample_quad(u, v) - surf_n * 0.03;
        let straw_tip = [0.58, 0.50, 0.24];
        push_blade(mesh, root, 0.075, h, angle, 0.32, root_green, straw_tip);
    }

    // Clustered wildflower patches (4x4 m macro patch hash -> organic yellow buttercups & white daisies)
    let patch_h = meadow_hash(wc.x >> 2, 0, wc.z >> 2, 73);
    if patch_h > 0.72 && meadow_hash(wc.x, wc.y, wc.z, 79) < 0.24 {
        let u = 0.20 + meadow_hash(wc.x, wc.y, wc.z, 80) * 0.60;
        let v = 0.20 + meadow_hash(wc.x, wc.y, wc.z, 81) * 0.60;
        let angle = meadow_hash(wc.x, wc.y, wc.z, 82) * std::f32::consts::TAU;
        let h = 0.34 + meadow_hash(wc.x, wc.y, wc.z, 83) * 0.22;
        let root = sample_quad(u, v) - surf_n * 0.02;
        let is_yellow = patch_h > 0.78;
        let petal = if is_yellow { [0.88, 0.75, 0.20] } else { [0.92, 0.92, 0.87] };
        push_blade(mesh, root, 0.095, h, angle, 0.25, root_green, petal);
    }
}

/// Evaluate the exact O(1) smooth terrain Signed Distance Field and analytic outward normal
/// at world block position `pos` (8 block lookups).
///
/// - `sdf > 0.0`: in air/liquid (outside solid)
/// - `sdf == 0.0`: on the exact Natural-Only Surface Nets isosurface
/// - `sdf < 0.0`: penetrating solid terrain
#[inline]
pub fn sample_smooth_sdf(world: &World, pos: Vec3) -> (f32, Vec3) {
    let u = pos - Vec3::splat(0.5);
    let base = u.floor().as_ivec3();
    let f = u - base.as_vec3();

    let mut c = [0.0f32; 8];
    for i in 0..8 {
        let dx = (i & 1) as i32;
        let dy = ((i >> 1) & 1) as i32;
        let dz = ((i >> 2) & 1) as i32;
        let b = world.get(base + IVec3::new(dx, dy, dz));
        c[i] = if is_field_solid(b) { 1.0 } else { 0.0 };
    }

    let fx = f.x;
    let fy = f.y;
    let fz = f.z;
    let omx = 1.0 - fx;
    let omy = 1.0 - fy;
    let omz = 1.0 - fz;

    // Trilinear occupancy in [0, 1].
    let c00 = c[0] * omx + c[1] * fx;
    let c10 = c[2] * omx + c[3] * fx;
    let c01 = c[4] * omx + c[5] * fx;
    let c11 = c[6] * omx + c[7] * fx;
    let c0 = c00 * omy + c10 * fy;
    let c1 = c01 * omy + c11 * fy;
    let occ = c0 * omz + c1 * fz;

    // Exact analytic gradient of trilinear occupancy (negated -> points from solid to air).
    let d_occ_dx = ((c[1] - c[0]) * omy + (c[3] - c[2]) * fy) * omz
        + ((c[5] - c[4]) * omy + (c[7] - c[6]) * fy) * fz;
    let d_occ_dy = (c10 - c00) * omz + (c11 - c01) * fz;
    let d_occ_dz = c1 - c0;

    let normal = Vec3::new(-d_occ_dx, -d_occ_dy, -d_occ_dz).normalize_or(Vec3::Y);
    (0.5 - occ, normal)
}

/// Raycast vertically downward against the smooth terrain isosurface (or legacy discrete blocks
/// when smooth terrain is disabled). Returns `(surface_y_blocks, surface_normal, surface_block)`.
pub fn sample_smooth_ground(
    world: &World,
    origin: Vec3,
    max_drop_b: f32,
) -> Option<(f32, Vec3, BlockId)> {
    if !enabled() {
        // Legacy discrete block top sampling for exact A/B parity.
        let bx = origin.x.floor() as i32;
        let bz = origin.z.floor() as i32;
        let start_y = (origin.y + 1.0).floor() as i32;
        let end_y = (origin.y - max_drop_b).floor() as i32;
        for by in (end_y..=start_y).rev() {
            let b = world.get(IVec3::new(bx, by, bz));
            if b.is_solid() || b == BlockId::Water {
                return Some((by as f32 + 1.0, Vec3::Y, b));
            }
        }
        return None;
    }

    // Start slightly above origin so wheels climbing a slope smoothly find the surface even if
    // the mount briefly dips below the isosurface.
    let mut prev_y = origin.y + 1.25;
    let (mut prev_sdf, _) = sample_smooth_sdf(world, Vec3::new(origin.x, prev_y, origin.z));
    if prev_sdf <= 0.0 {
        // Deeply embedded; step upward a little to locate the open surface.
        prev_y += 1.5;
        prev_sdf = sample_smooth_sdf(world, Vec3::new(origin.x, prev_y, origin.z)).0;
    }

    let step = 0.45f32;
    let min_y = origin.y - max_drop_b;
    let mut y = prev_y - step;
    while y >= min_y {
        let (sdf, _) = sample_smooth_sdf(world, Vec3::new(origin.x, y, origin.z));
        if sdf <= 0.0 && prev_sdf > 0.0 {
            // 5-iteration bisection -> < 0.015 block precision.
            let mut hi = prev_y;
            let mut lo = y;
            for _ in 0..5 {
                let mid = 0.5 * (hi + lo);
                let (m_sdf, _) = sample_smooth_sdf(world, Vec3::new(origin.x, mid, origin.z));
                if m_sdf > 0.0 {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            let hit_y = 0.5 * (hi + lo);
            let (_, normal) = sample_smooth_sdf(world, Vec3::new(origin.x, hit_y, origin.z));
            let mat_pos = Vec3::new(origin.x, hit_y - 0.35, origin.z).floor().as_ivec3();
            let block = world.get(mat_pos);
            return Some((hit_y, normal, block));
        }
        // Also support water surface contact (for Ghost hover / amphibious buoyancy).
        let cell = Vec3::new(origin.x, y, origin.z).floor().as_ivec3();
        let b = world.get(cell);
        if b == BlockId::Water {
            return Some((cell.y as f32 + 1.0, Vec3::Y, b));
        }
        prev_y = y;
        prev_sdf = sdf;
        y -= step;
    }
    None
}
