//! Packed occlusion masks and exact greedy-patch allocation planning.
use super::{ChunkMesh, FaceMaterial, GeneratedChunk, leaf_sprays::SprayPlan};
use super::palm_fronds;
use crate::world::{BlockId, CHUNK_SIZE};
use glam::IVec3;

mod palm;
use std::sync::atomic::{AtomicBool, Ordering};
const N: usize = 32;
const P: usize = super::PADDED_CHUNK_SIZE as usize;

thread_local! {
    static MASK_POOL: std::cell::RefCell<Vec<Vec<u64>>> = const { std::cell::RefCell::new(Vec::new()) };
}

type FaceGrids = (Vec<Option<super::FaceMaterial>>, Vec<Option<u32>>);

thread_local! {
    static FACE_GRID_POOL: std::cell::RefCell<Option<FaceGrids>> = const { std::cell::RefCell::new(None) };
    static PATCH_POOL: std::cell::RefCell<Vec<Patch>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Face material and lighting grids reused per worker thread.
/// Field 2 tracks whether a pass is mid-flight so panics cannot return dirty grids.
struct FaceGridScratch(Vec<Option<super::FaceMaterial>>, Vec<Option<u32>>, bool);

impl FaceGridScratch {
    fn take(len: usize) -> Self {
        let (mut a, mut b) = FACE_GRID_POOL.with(|p| p.borrow_mut().take()).unwrap_or_default();
        if a.len() != len || b.len() != len {
            a.clear();
            a.resize(len, None);
            b.clear();
            b.resize(len, None);
        }
        Self(a, b, false)
    }
}

impl Drop for FaceGridScratch {
    fn drop(&mut self) {
        if !self.2 {
            let grids = (std::mem::take(&mut self.0), std::mem::take(&mut self.1));
            let _ = FACE_GRID_POOL.try_with(|p| {
                if let Ok(mut p) = p.try_borrow_mut() {
                    *p = Some(grids);
                }
            });
        }
    }
}

/// Zeroed u64 mask buffer reused per worker thread; returns to the pool on drop.
struct MaskScratch(Vec<u64>);

impl MaskScratch {
    fn take(len: usize) -> Self {
        let mut v = MASK_POOL.with(|p| p.borrow_mut().pop()).unwrap_or_default();
        v.clear();
        v.resize(len, 0);
        Self(v)
    }
}

impl std::ops::Deref for MaskScratch {
    type Target = Vec<u64>;
    fn deref(&self) -> &Vec<u64> { &self.0 }
}

impl std::ops::DerefMut for MaskScratch {
    fn deref_mut(&mut self) -> &mut Vec<u64> { &mut self.0 }
}

impl Drop for MaskScratch {
    fn drop(&mut self) {
        let v = std::mem::take(&mut self.0);
        let _ = MASK_POOL.try_with(|p| {
            if let Ok(mut p) = p.try_borrow_mut() {
                if p.len() < 8 { p.push(v); }
            }
        });
    }
}
const INTERIOR: u64 = ((1u64 << N) - 1) << 1;
struct Patch {
    axis: usize,
    positive: bool,
    plane: i32,
    u: i32,
    v: i32,
    width: i32,
    height: i32,
    material: FaceMaterial,
}
pub(super) struct SolidPlan {
    patches: Vec<Patch>,
    pub vertices: usize,
    pub indices: usize,
    torches: bool,
    compact_torches: bool,
    /// Torch cells in z-x-y order when `mesh_listed_torches` is on; None = scan the chunk.
    torch_cells: Option<Vec<[i32; 3]>>,
    partial_water: bool,
    fires: Vec<IVec3>,
    hedron_cubes: Vec<IVec3>,
    fittings: Vec<(IVec3, BlockId)>,
    palm_leaves: Vec<IVec3>,
    palm_segments: Vec<engine_worldgen::PalmSegment>,
    sprays: SprayPlan,
    /// Far-foliage cap: leaf faces stay on the voxel grid and merge greedily.
    flat_crowns: bool,
    /// `far_canopy_thinning` past 96 m: palm fronds keep one leaflet pair.
    halved_fronds: bool,
    /// Natural-Only Surface Nets geometry when smooth terrain is active (LOD 0..=1).
    smooth_terrain: super::smooth_terrain::SmoothTerrainPlan,
}
impl Drop for SolidPlan {
    fn drop(&mut self) {
        let mut patches = std::mem::take(&mut self.patches);
        if patches.capacity() > 0 && patches.capacity() <= 16_384 {
            patches.clear();
            let _ = PATCH_POOL.try_with(|p| {
                if let Ok(mut p) = p.try_borrow_mut() {
                    if patches.capacity() >= p.capacity() {
                        *p = patches;
                    }
                }
            });
        }
    }
}
impl SolidPlan {
    #[cfg(test)]
    pub fn new(chunk: &GeneratedChunk, cancelled: &AtomicBool) -> Option<Self> {
        Self::for_lod(chunk, cancelled, 0)
    }

    pub fn for_lod(chunk: &GeneratedChunk, cancelled: &AtomicBool, lod: u8) -> Option<Self> {
        let tier_started = super::memory::crown_tier_clock();
        let shell = chunk.manyfold_shell.then(|| engine_worldgen::manyfold::shell_curve(chunk.generator_version)).flatten();
        let curve_grid = shell.map(|curve| {
            let origin = (chunk.chunk * CHUNK_SIZE).as_vec3() * chunk.voxel_meters - curve.center;
            let coordinate = |i| i as f32 * chunk.voxel_meters;
            let x: [f32; N + 1] = std::array::from_fn(|i| (origin.x + coordinate(i)).powi(2));
            let y: [f32; N + 1] = std::array::from_fn(|i| (origin.y + coordinate(i)).powi(2));
            let z: [_; N + 1] = std::array::from_fn(|i| curve.deformation_bounds(origin.z + curve.center.z + coordinate(i)));
            (x, y, z)
        });
        // A station drum bends the same way about its own axis, which runs along x.
        let drum_grid = super::station_drum(chunk).map(|drum| {
            let origin = drum.local((chunk.chunk * CHUNK_SIZE).as_dvec3() * f64::from(chunk.voxel_meters));
            let coordinate = |i| i as f32 * chunk.voxel_meters;
            let x: [bool; N + 1] = std::array::from_fn(|i| drum.spans(origin.x + coordinate(i)));
            let y: [f32; N + 1] = std::array::from_fn(|i| (origin.y + coordinate(i)).powi(2));
            let z: [f32; N + 1] = std::array::from_fn(|i| (origin.z + coordinate(i)).powi(2));
            (x, y, z, drum.band(chunk.voxel_meters))
        });
        let curved_face = |axis: usize, plane: usize, u: usize, v: usize| {
            if let Some((x, y, z, band)) = &drum_grid
                && [(u, v), (u + 1, v), (u, v + 1), (u + 1, v + 1)].into_iter().any(|(u, v)| {
                    let [ix, iy, iz] = match axis {
                        0 => [plane, u, v],
                        1 => [v, plane, u],
                        _ => [u, v, plane],
                    };
                    x[ix] && band.contains(&(y[iy] + z[iz]))
                })
            {
                return true;
            }
            let Some((x, y, z)) = &curve_grid else { return false };
            [(u, v), (u + 1, v), (u, v + 1), (u + 1, v + 1)].into_iter().any(|(u, v)| {
                let [ix, iy, iz] = match axis {
                    0 => [plane, u, v],
                    1 => [v, plane, u],
                    _ => [u, v, plane],
                };
                z[iz].contains(&(x[ix] + y[iy]))
            })
        };
        let mut opaque = MaskScratch::take(3 * P * P);
        let mut renderable = MaskScratch::take(3 * P * P);
        let mut water = MaskScratch::take(3 * P * P);
        // Submerged volume churn must not switch the whole chunk's water
        // tessellation. Only a rendered free fractional surface needs this path.
        // One-voxel flow steps also need it: only the exact mesher ramps them.
        let partial_water = chunk.water_levels.iter().map(|(&p,&level)|(p,level))
            .chain(chunk.water_deficit.keys().map(|&p|(p,7))).any(|(p, level)| {
            level < 8
                && chunk.get_world(p) == BlockId::Water
                && chunk.get_world(p + IVec3::Y) != BlockId::Water
        }) || (1..=N).any(|y| (1..=N).any(|z| {
            let row = (y * P + z) * P;
            chunk.blocks[row + 1..row + N + 1].iter().enumerate().any(|(x, &b)| {
                b == BlockId::Water && super::has_water_flow_step(
                    chunk,
                    chunk.chunk * CHUNK_SIZE + IVec3::new(x as i32, y as i32 - 1, z as i32 - 1),
                )
            })
        }));
        let mut torches = 0;
        let mut torch_cells: Vec<[i32; 3]> = Vec::new();
        let mut fires = Vec::new();
        let mut hedron_cubes = Vec::new();
        let shaped_fire = super::fire::enabled(lod);
        let mut fittings = Vec::new();
        let mut palm_leaves = Vec::new();
        let mut palm_segments = palm_fronds::resident(chunk);
        let far_foliage = super::memory::far_foliage_capped(chunk);
        let mut sprays = SprayPlan::with_far_cap(far_foliage);
        // `far_canopy_thinning` past 96 m, evaluated (and counted) once per build:
        // flattens the outer crown shell and halves palm frond leaflets.
        let canopy_halved = super::memory::far_canopy_halved(chunk);
        let flat_crowns = super::crown_surface::flatten_far(chunk, far_foliage || canopy_halved);
        let smooth_natural_on = super::smooth_terrain::enabled() && lod <= 2;
        let mut has_smooth_natural = false;
        let mut fitting_boxes = 0;
        let mut water_faces = 0;
        let flag_table = BlockId::mesh_flags_table();
        for y in 0..P {
            if cancelled.load(Ordering::Relaxed) {
                return None;
            }
            for z in 0..P {
                for x in 0..P {
                    let b = chunk.blocks[(y * P + z) * P + x];
                    if b == BlockId::Air {
                        continue;
                    }
                    let inside =
                        (1..=N).contains(&x) && (1..=N).contains(&y) && (1..=N).contains(&z);
                    if lod == 0 && inside && super::crown_surface::applies(b) {
                        let cell = chunk.chunk * CHUNK_SIZE
                            + IVec3::new(x as i32 - 1, y as i32 - 1, z as i32 - 1);
                        sprays.consider_interior(chunk, cell, b);
                    }
                    let fire = shaped_fire && b == BlockId::Fire;
                    let smooth_crystal = if b == BlockId::Crystal && lod < 2 {
                        let cell = chunk.chunk * CHUNK_SIZE + IVec3::new(
                            x as i32 - 1, y as i32 - 1, z as i32 - 1,
                        );
                        if super::hedron::site(chunk, cell).is_some() {
                            super::hedron::enqueue(chunk, cell, &mut hedron_cubes);
                            true
                        } else { false }
                    } else { false };
                    if inside && fire {
                        fires.push(chunk.chunk * CHUNK_SIZE
                            + IVec3::new(x as i32 - 1, y as i32 - 1, z as i32 - 1));
                    }
                    let flags = flag_table.get(b as usize).copied().unwrap_or_else(|| b.mesh_flags());
                    let torch = flags & BlockId::MESH_TORCH != 0;
                    let fitting = flags & BlockId::MESH_FITTING != 0;
                    let thin = flags & BlockId::MESH_THIN != 0;
                    // A submerged plant shares its cell with water: no wall of air around it.
                    let submerged = engine_content::flora::is_submerged(b);
                    let is_water = flags & BlockId::MESH_WATER != 0 || submerged;
                    let palm_leaf = flags & BlockId::MESH_PALM_LEAF != 0;
                    let is_opaque = flags & BlockId::MESH_OPAQUE_SOLID != 0 && !smooth_crystal;
                    let is_smooth_natural = smooth_natural_on
                        && is_opaque
                        && super::smooth_terrain::is_natural_terrain(b);
                    if is_smooth_natural {
                        has_smooth_natural = true;
                    }
                    if inside && palm_leaf && (palm_segments.is_empty() || far_foliage) {
                        palm_leaves.push(chunk.chunk * CHUNK_SIZE + IVec3::new(x as i32 - 1, y as i32 - 1, z as i32 - 1));
                    }
                    if inside && torch {
                        torches += 1;
                        torch_cells.push([x as i32 - 1, y as i32 - 1, z as i32 - 1]);
                    }
                    if inside && fitting {
                        let p=chunk.chunk*CHUNK_SIZE+IVec3::new(x as i32-1,y as i32-1,z as i32-1);
                        fitting_boxes+=engine_content::fittings::boxes(b,p,chunk.voxel_meters).len();
                        fittings.push((p,b));
                    }
                    if inside && thin {
                        let p=chunk.chunk*CHUNK_SIZE+IVec3::new(x as i32-1,y as i32-1,z as i32-1);
                        fitting_boxes += engine_content::flora::parts(b, p).map_or_else(
                            || engine_content::thin::boxes_scaled(b, p, chunk.voxel_meters).len(),
                            |parts| parts.len(),
                        );
                        fittings.push((p,b));
                    }
                    // Six faces are a conservative bound only for cells carrying partial water.
                    if inside && partial_water && is_water {
                        water_faces += 6;
                    }
                    let rows = [z * P + y, P * P + x * P + z, 2 * P * P + y * P + x];
                    let bits = [1u64 << x, 1u64 << y, 1u64 << z];
                    let draw = flags & BlockId::MESH_EMPTY == 0
                        && !fire
                        && !smooth_crystal
                        && !is_smooth_natural
                        && !palm_leaf
                        && !torch
                        && flags & BlockId::MESH_MODEL == 0
                        && !fitting
                        && !thin
                        && (!partial_water || !is_water)
                        || !partial_water && submerged;
                    for axis in 0..3 {
                        if is_opaque {
                            opaque[rows[axis]] |= bits[axis];
                        }
                        if is_water {
                            water[rows[axis]] |= bits[axis];
                        }
                        if draw {
                            renderable[rows[axis]] |= bits[axis];
                        }
                    }
                }
            }
        }
        // Four vertices per effect quad plus up to nine boxes for the shaft and mount.
        let detailed_torch_vertices = if torches > 0 {
            (super::torch_flame::QUADS.len() + 5 + 6) * 4 + 10 * 24
        } else {
            0
        };
        let compact_torches = torches * detailed_torch_vertices > 1024 * 344;
        let torch_vertices = if compact_torches { 48 } else { detailed_torch_vertices };
        hedron_cubes.sort_unstable_by_key(|p| (p.x, p.y, p.z));
        hedron_cubes.dedup();
        let (fire_vertices, fire_indices) = super::fire::budget();
        // Far-foliage cap: past the threshold, swap sub-voxel palm fronds for
        // per-voxel palm blades only when that is smaller; else keep fronds.
        if far_foliage && !palm_segments.is_empty() {
            let fronds = super::memory::mesh_bytes(
                palm_segments.len() * palm_fronds::VERTICES, palm_segments.len() * palm_fronds::INDICES);
            let blades = super::memory::mesh_bytes(
                palm_leaves.len() * palm::VERTICES, palm_leaves.len() * palm::INDICES);
            if !palm_leaves.is_empty() && blades < fronds {
                super::memory::note_foliage_skipped_bytes(fronds - blades);
                palm_segments.clear();
            } else {
                palm_leaves.clear();
            }
        }
        let halved_fronds = !palm_segments.is_empty() && canopy_halved;
        let (frond_vertices, frond_indices) = if halved_fronds {
            (palm_fronds::HALVED_VERTICES, palm_fronds::HALVED_INDICES)
        } else {
            (palm_fronds::VERTICES, palm_fronds::INDICES)
        };
        let smooth_terrain = if has_smooth_natural {
            super::smooth_terrain::SmoothTerrainPlan::plan(chunk, cancelled)?
        } else {
            super::smooth_terrain::SmoothTerrainPlan::empty()
        };
        let mut patches = PATCH_POOL.with(|p| std::mem::take(&mut *p.borrow_mut()));
        patches.clear();
        let mut plan = Self {
            patches,
            vertices: torches * torch_vertices + water_faces * 4 + fitting_boxes * 24
                + fires.len() * fire_vertices
                + palm_leaves.len() * palm::VERTICES + palm_segments.len() * frond_vertices
                + smooth_terrain.vertices(),
            indices: torches * (torch_vertices / 4 * 6) + water_faces * 6 + fitting_boxes * 36
                + fires.len() * fire_indices
                + palm_leaves.len() * palm::INDICES + palm_segments.len() * frond_indices
                + smooth_terrain.indices(),
            torches: torches > 0,
            compact_torches,
            torch_cells: if super::mesh_listed_torches() {
                // The old scan runs z, x, y; the classify pass runs y, z, x.
                torch_cells.sort_unstable_by_key(|c| (c[2], c[0], c[1]));
                Some(torch_cells)
            } else { None },
            partial_water,
            fires,
            hedron_cubes,
            fittings,
            palm_leaves,
            palm_segments,
            sprays,
            flat_crowns,
            halved_fronds,
            smooth_terrain,
        };
        if renderable.iter().all(|&mask| mask == 0) {
            return Some(plan);
        }
        let mut face_grids = FaceGridScratch::take((N + 1) * N * N);
        let face_grids = &mut face_grids;
        let mut flat_saved = 0usize;
        let mut sculpted_crowns = false;
        let mut crown_bytes = 0usize;
        let (masks, lighting, dirty) = (&mut face_grids.0, &mut face_grids.1, &mut face_grids.2);
        for axis in 0..3 {
            let ua = (axis + 1) % 3;
            let va = (axis + 2) % 3;
            for positive in [false, true] {
                if cancelled.load(Ordering::Relaxed) {
                    return None;
                }
                *dirty = true;
                let mut planes = 0u64;
                for v in 0..N {
                    for u in 0..N {
                        let row = axis * P * P + (v + 1) * P + u + 1;
                        let neighbor = if positive {
                            opaque[row] >> 1
                        } else {
                            opaque[row] << 1
                        };
                        // Internal water faces were previously visited one voxel
                        // at a time even in completely submerged ocean volumes.
                        let adjacent_water = if positive {
                            water[row] >> 1
                        } else {
                            water[row] << 1
                        };
                        let mut visible =
                            ((renderable[row] & !neighbor & !(water[row] & adjacent_water))
                                & INTERIOR)
                                >> 1;
                        while visible != 0 {
                            let depth = visible.trailing_zeros() as usize;
                            visible &= visible - 1;
                            let mut p = [0; 3];
                            p[axis] = depth as i32;
                            p[ua] = u as i32;
                            p[va] = v as i32;
                            let mut q = p;
                            q[axis] += if positive { 1 } else { -1 };
                            let b = super::water_for_plant(super::mesh_block_at(chunk, p));
                            let neighbor = super::mesh_block_at(chunk, q);
                            if !super::face_visible(b, super::water_for_plant(neighbor)) {
                                continue;
                            }
                            let plane = depth + usize::from(positive);
                            planes |= 1 << plane;
                            let world_p = chunk.chunk * CHUNK_SIZE + IVec3::from_array(p);
                            if lod == 0 && neighbor == BlockId::Air {
                                plan.sprays.consider(world_p, axis, positive, b, chunk.voxel_meters);
                            }
                            // A water top may merge into a 2x2 quad only when all eight
                            // neighbours at this row are water: every corner is then free
                            // to move with the waves. Cells at a bank, wall or step stay
                            // 1x1 so their pinned corners never sit on a merged edge.
                            let water_interior = b == BlockId::Water
                                && axis == 1
                                && positive
                                && (-1..=1).all(|dz| {
                                    (-1..=1).all(|dx| {
                                        chunk.get_world(world_p + IVec3::new(dx, 0, dz))
                                            == BlockId::Water
                                    })
                                });
                            let water_bucket = if b == BlockId::Water && axis == 1 && positive && !water_interior {
                                0
                            } else if b == BlockId::Water && axis == 1 && positive {
                                let mut cells = 0u8;
                                let mut sample_p = world_p;
                                while cells < 6
                                    && sample_p.y >= chunk.origin().y
                                    && chunk.get_world(sample_p) == BlockId::Water
                                {
                                    cells += 1;
                                    sample_p.y -= 1;
                                }
                                if sample_p.y < chunk.origin().y {
                                    6
                                } else {
                                    cells
                                }
                            } else {
                                0
                            };
                            let mut material = FaceMaterial::from_block_with_water_bucket(
                                    b,
                                    world_p,
                                    water_bucket,
                                ).crystal_tint(chunk, world_p);
                            // Immediate air above the authoritative support is the
                            // surface rule. Glass, foliage and liquids occupy it;
                            // a roof separated by air does not cap it. The existing
                            // one-cell halo and dirty-neighbor radius cover this read.
                            // A plant rooted in the turf grows out of it and leaves it
                            // green: a bare soil square under every flower and wild
                            // crop read as a hole in the meadow.
                            material.capped_turf = matches!(b, BlockId::Grass | BlockId::SnowGrass) && {
                                let above = chunk.get_world(world_p + IVec3::Y);
                                above != BlockId::Air && !rooted_in_turf(above)
                            };
                            material.face_family = super::connected::face_family(b, world_p, axis, |q| chunk.get_world(q));
                            if super::visible_gas(b) {
                                for (bit, direction) in super::GAS_LINK_DIRECTIONS.into_iter().enumerate() {
                                    if super::visible_gas(chunk.get_world(world_p + direction)) {
                                        material.gas_links |= 1 << bit;
                                    }
                                }
                            }
                            masks[plane * N * N + v * N + u] = Some(material);
                            // A material match alone cannot justify a greedy merge:
                            // stretching corner AO/skylight over a whole patch makes
                            // metre-wide light wedges and seams beside small faces.
                            let ao = super::face_corner_ao(
                                chunk, axis, positive, plane as i32, u as i32, v as i32, 1, 1,
                            );
                            if ao.iter().all(|&value| value == 1.0) {
                                let normal = glam::Vec3::from_array(super::face_normal_from_axis(axis, positive));
                                let mut samples = [0u32; 4];
                                for (i, (du, dv)) in [(0, 0), (1, 0), (1, 1), (0, 1)].into_iter().enumerate() {
                                    let mut corner = p;
                                    corner[axis] = plane as i32;
                                    corner[ua] += du;
                                    corner[va] += dv;
                                    let position = (chunk.chunk * CHUNK_SIZE + IVec3::from_array(corner)).as_vec3();
                                    samples[i] = chunk.sky_visibility(position, normal).to_bits();
                                }
                                if samples.iter().all(|&value| value == samples[0]) {
                                    lighting[plane * N * N + v * N + u] = Some(samples[0]);
                                }
                            }
                        }
                    }
                }
                while planes != 0 {
                    let plane = planes.trailing_zeros() as usize;
                    planes &= planes - 1;
                    let mask = &mut masks[plane * N * N..(plane + 1) * N * N];
                    let light = &mut lighting[plane * N * N..(plane + 1) * N * N];
                    let mut i = 0;
                    while i < N * N {
                        let Some(material) = mask[i] else {
                            i += 1;
                            continue;
                        };
                        let u = i % N;
                        let v = i / N;
                        let is_water_top =
                            material.block == BlockId::Water && axis == 1 && positive;
                        let recessed_side = axis != 1
                            && matches!(material.block, BlockId::Water | BlockId::Lava | BlockId::SulfuricAcid);
                        // A curved face must meet every adjacent face at the same
                        // projected voxel corners, including inside a chunk.
                        // Sculpted leaf faces share displaced unit corners on
                        // both sides of every edge. A greedy span can skip them.
                        let crown = super::crown_surface::applies(material.block);
                        sculpted_crowns |= crown && !flat_crowns;
                        let max_span = if (crown && !flat_crowns)
                            || (super::turf_relief::applies(material.block, axis, positive) && chunk.voxel_meters <= 1.0)
                            || curved_face(axis, plane, u, v) || recessed_side || (is_water_top && material.water_depth_bucket <= 2) {
                            1
                        } else if is_water_top {
                            2
                        } else if !chunk.trees.is_empty() {
                            // Keep enough vertices to represent a crown's shade on a flat floor.
                            (4.0 / chunk.voxel_meters).round().max(1.0) as usize
                        } else {
                            N
                        };
                        let mut w = 1;
                        while u + w < N
                            && w < max_span
                            && !curved_face(axis, plane, u + w, v)
                            && (!is_water_top || (u + w) % 2 == 1)
                            && mask[i + w] == Some(material)
                            && light[i].is_some() && light[i + w] == light[i]
                        {
                            w += 1;
                        }
                        let mut h = 1;
                        'grow: while v + h < N
                            && h < max_span
                            && (!is_water_top || (v + h) % 2 == 1)
                        {
                            for x in 0..w {
                                if mask[(v + h) * N + u + x] != Some(material)
                                    || curved_face(axis, plane, u + x, v + h)
                                    || light[i].is_none() || light[(v + h) * N + u + x] != light[i] {
                                    break 'grow;
                                }
                            }
                            h += 1;
                        }
                        let border = |p| p == 0 || p == N;
                        // A displaced water edge must match its unit-spaced
                        // neighbour even when the greedy patch is inside the chunk.
                        let rim = if is_water_top {
                            2 * (w + h)
                        } else {
                            (if border(v) { w } else { 1 })
                                + (if border(v + h) { w } else { 1 })
                                + (if border(u) { h } else { 1 })
                                + (if border(u + w) { h } else { 1 })
                        };
                        plan.vertices += rim + usize::from(rim > 4);
                        plan.indices += if rim > 4 { rim * 3 } else { 6 };
                        if crown {
                            crown_bytes += super::memory::mesh_bytes(rim + usize::from(rim > 4),
                                if rim > 4 { rim * 3 } else { 6 });
                        }
                        if crown && flat_crowns {
                            // Sculpted crowns would have drawn one quad per voxel face.
                            let cells = w * h;
                            flat_saved += super::memory::mesh_bytes(cells * 4, cells * 6).saturating_sub(
                                super::memory::mesh_bytes(rim + usize::from(rim > 4), if rim > 4 { rim * 3 } else { 6 }));
                        }
                        plan.patches.push(Patch {
                            axis,
                            positive,
                            plane: plane as i32,
                            u: u as i32,
                            v: v as i32,
                            width: w as i32,
                            height: h as i32,
                            material,
                        });
                        for y in v..v + h {
                            mask[y * N + u..y * N + u + w].fill(None);
                        }
                        i += w;
                    }
                    light.fill(None);
                }
                *dirty = false;
            }
        }
        if far_foliage {
            super::memory::note_foliage_skipped_bytes(flat_saved);
        } else {
            super::memory::note_crown_thinned_bytes(flat_saved);
        }
        if sculpted_crowns {
            super::memory::note_crown_sculpted(chunk.chunk, chunk.voxel_meters);
        }
        super::memory::note_crown_tier_bytes(flat_crowns, crown_bytes);
        plan.sprays.finish();
        plan.vertices += plan.sprays.vertices();
        plan.indices += plan.sprays.indices();
        super::memory::note_crown_tier_vertices(flat_crowns, crown_bytes, plan.vertices, tier_started);
        Some(plan)
    }
    #[cfg(test)]
    pub fn uses_exact_water(&self) -> bool {
        self.partial_water
    }
    pub fn lod_invariant(&self) -> bool {
        self.patches.is_empty() && !self.torches && self.fittings.is_empty()
            && self.fires.is_empty() && self.hedron_cubes.is_empty()
            && self.sprays.indices() == 0 && self.smooth_terrain.is_empty()
    }
    pub fn build(&self, chunk: &GeneratedChunk, mut mesh: ChunkMesh, lod: u8) -> ChunkMesh {
        let curve = chunk.manyfold_shell.then(|| engine_worldgen::manyfold::shell_curve(chunk.generator_version)).flatten();
        let drum = super::station_drum(chunk);
        let project = |p: glam::Vec3| {
            let p = curve.map_or(p, |curve| curve.project(p * chunk.voxel_meters) / chunk.voxel_meters);
            drum.map_or(p, |drum| {
                let metres = f64::from(chunk.voxel_meters);
                (drum.project(p.as_dvec3() * metres, chunk.voxel_meters) / metres).as_vec3()
            })
        };
        if lod == 0 {
            self.sprays.append(&mut mesh, chunk.voxel_meters, project);
        }
        for &cell in &self.fires {
            super::fire::append(&mut mesh, chunk, cell, project);
        }
        super::hedron::append(&mut mesh, chunk, &self.hedron_cubes, project);
        let emit_meadow = lod == 0 && super::ground_detail() != super::GroundDetail::Off;
        self.smooth_terrain.append(&mut mesh, emit_meadow, project);
        for &cell in &self.palm_leaves {
            palm::append(&mut mesh, chunk, cell, project);
        }
        for &segment in &self.palm_segments {
            let ao = BlockId::PalmLeaves.surface().ao_strength;
            if self.halved_fronds {
                palm_fronds::append_halved(&mut mesh, segment, chunk.voxel_meters, ao);
            } else {
                palm_fronds::append(&mut mesh, segment, chunk.voxel_meters, ao);
            }
        }
        for &(p,b) in &self.fittings {
            if b.chest_tier().is_some() { continue; }
            // Sub-metre plant stamps: the root cell draws the plant at metre size.
            let grow = match engine_content::stamp::role(b, p, chunk.voxel_meters, |q| chunk.get_world(q)) {
                engine_content::stamp::Role::Member => continue,
                engine_content::stamp::Role::Root(scale) => scale,
                engine_content::stamp::Role::Lone => 1.0,
            };
            if let Some(parts) = engine_content::flora::parts_in_world(b, p, |q| chunk.get_world(q)) {
                let base = p.as_vec3();
                for part in parts {
                    let color = part.color.unwrap_or_else(|| b.color(p));
                    let surface = if part.canopy { BlockId::Leaves.surface() } else { b.surface() };
                    if let Some(points) = part.leaf {
                        push_leaf(&mut mesh, points.map(|point| project(base + point * grow)), color, surface);
                    } else {
                        push_box(&mut mesh, base + part.lo * grow, base + part.hi * grow, color, surface, project);
                    }
                }
                continue;
            }
            if engine_content::thin::is_thin(b) {
                let boxes = if engine_content::shaped::is_fence(b) {
                    engine_content::shaped::boxes(b, p, engine_content::shaped::links(b, p, |q| chunk.get_world(q)))
                } else {
                    engine_content::thin::boxes_scaled(b, p, chunk.voxel_meters)
                };
                let base = p.as_vec3();
                let first = mesh.vertices.len();
                for (lo,hi) in boxes {
                    push_box(&mut mesh,base+(lo-base)*grow,base+(hi-base)*grow,b.color(p),b.surface(), project);
                }
                // Snow laid moments ago carries its clock where its specular
                // was; the shader grows it in and restores the value. Bent
                // shells keep the plain slab: the rise reads chart heights.
                if b == BlockId::SnowLayer && curve.is_none() && drum.is_none()
                    && let Some(settling) = chunk.water_motion.settling(p)
                {
                    debug_assert_eq!(b.surface().specular, super::water_motion::SETTLE_SPECULAR);
                    for v in &mut mesh.vertices[first..] {
                        v.surface[1] = settling;
                    }
                }
                continue;
            }
            for (lo,hi) in engine_content::fittings::boxes(b,p,chunk.voxel_meters) {
                let size=hi-lo;
                let Some(fitting)=engine_content::fittings::state(b) else { continue };
                let mut surface=if fitting.shielded { BlockId::SteelPlate } else { BlockId::Planks }.surface();
                surface.material_id=b as u32+1;
                let size_m=size*chunk.voxel_meters;
                let latch=fitting.door && (size_m.y-0.10).abs()<0.002;
                let local_top=(hi-engine_content::fittings::anchor(p,engine_content::fittings::step(chunk.voxel_meters)).as_vec3())*chunk.voxel_meters;
                let color=if latch { [0.64,0.42,0.19] } else if fitting.switch == Some(engine_content::fittings::Switch::Lever) && local_top.y < 0.141 { [0.36,0.37,0.34] } else { b.color(p) };
                if latch { surface.texture_kind=41; surface.roughness=0.46; }
                push_box(&mut mesh,lo,hi,color,surface, project);
            }
        }
        for p in &self.patches {
            super::emit_greedy_face(
                &mut mesh, chunk, p.axis, p.positive, p.plane, p.u, p.v, p.width, p.height,
                // The sward's cutout cards are near-field detail, like blades.
                p.material, !self.flat_crowns, lod == 0,
            );
        }
        super::turf_relief::flush_cards(&mut mesh);
        if self.torches {
            super::append_torch_mesh(&mut mesh, chunk, lod, self.compact_torches, self.torch_cells.as_deref());
        }
        if self.partial_water {
            super::append_lod_water_mesh(&mut mesh, chunk, lod);
        }
        mesh
    }
}

/// Plants that grow out of the ground cell below them rather than covering it.
/// Machines drawn through the flora path and the solid gourds still cap turf.
pub(super) fn rooted_in_turf(b: BlockId) -> bool {
    use engine_content::thin;
    thin::is_crop(b)
        || matches!(b, BlockId::Sapling | BlockId::Bamboo | BlockId::BambooShoot | BlockId::Sugarcane | BlockId::SugarcaneShoot)
        || ((BlockId::Kelp as u16..=BlockId::IronFern as u16).contains(&(b as u16))
            && !matches!(b, BlockId::Pumpkin | BlockId::Melon | BlockId::MangroveRoots))
}

fn push_leaf(mesh: &mut ChunkMesh, points: [glam::Vec3; 5], color: [f32; 3], surface: engine_content::SurfaceDetail) {
    for [a, b, c] in [[0, 1, 2], [1, 4, 2], [4, 3, 2], [3, 0, 2]] {
        let [a, b, c] = [points[a], points[b], points[c]];
        let normal = (b - a).cross(c - a).normalize_or(glam::Vec3::Y);
        // Both sides have their own lighting. Four pairs of triangles cost
        // the same 24 vertices as a single box in the fitting mesh budget.
        for (face, normal) in [([a, b, c], normal), ([a, c, b], -normal)] {
            let start = mesh.vertices.len() as u32;
            for point in face {
                mesh.vertices.push(super::Vertex3 {
                    pos: point.to_array(),
                    color,
                    normal: normal.to_array(),
                    surface: [surface.roughness, surface.specular, surface.shader_key(), surface.detail_strength],
                    ao_strength: 1.0,
                });
            }
            mesh.indices.extend([start, start + 1, start + 2]);
        }
    }
}

fn push_box(mesh: &mut ChunkMesh, lo: glam::Vec3, hi: glam::Vec3, color: [f32; 3], surface: engine_content::SurfaceDetail, project: impl Fn(glam::Vec3) -> glam::Vec3) {
    let c = (lo + hi) * 0.5;
    let size = hi - lo;
    for (normal, u, v) in [(glam::Vec3::X, glam::Vec3::Y, glam::Vec3::Z),
        (-glam::Vec3::X, glam::Vec3::Z, glam::Vec3::Y),
        (glam::Vec3::Y, glam::Vec3::Z, glam::Vec3::X),
        (-glam::Vec3::Y, glam::Vec3::X, glam::Vec3::Z),
        (glam::Vec3::Z, glam::Vec3::X, glam::Vec3::Y),
        (-glam::Vec3::Z, glam::Vec3::Y, glam::Vec3::X)] {
        let face = c + normal * size * 0.5;
        let u = u * size * 0.5;
        let v = v * size * 0.5;
        let quad = [face - u - v, face + u - v, face + u + v, face - u + v].map(|p| project(p).to_array());
        let curved = super::normal_from_quad(quad);
        let normal = if curved == [0.0; 3] { normal.to_array() } else { curved };
        super::push_face(&mut mesh.vertices, &mut mesh.indices, quad, color, normal, surface, [1.0; 4]);
    }
}
