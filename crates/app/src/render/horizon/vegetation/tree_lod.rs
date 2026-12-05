//! Physical tree detail, independent of the terrain voxel grid.
//!
//! Editable voxels, nearby cluster meshes and distant crown summaries share
//! one authored skeleton. This layer only filters geometry; it never samples a
//! different tree lottery or enlarges a tree to cover a missing source cell.
use crate::{mesh::{ChunkMesh, Vertex3}, world::{BlockId, TreeVisual, WorldSampleConfig}};
use engine_worldgen::{TreeBranch, TreeLeafCluster};
use glam::Vec3;
use std::sync::OnceLock;

/// Additional near-tree geometry has its own allowance inside the horizon cap.
/// Increasing the resident voxel resolution cannot multiply this allowance.
pub(super) const DETAIL_BYTES: usize = 24 * 1024 * 1024;
pub(super) const DETAIL_REACH_M: f32 = 180.0;

pub(super) struct Source {
    branches: Vec<TreeBranch>,
    clusters: OnceLock<Vec<TreeLeafCluster>>,
    cfg: WorldSampleConfig,
    cell: (i32, i32),
    has_leaves: bool,
}

impl Source {
    pub(super) fn sample(cfg: &WorldSampleConfig, tree: &TreeVisual) -> Self {
        let scale = cfg.voxel_meters();
        let stride = cfg.blocks_for_span(12.0);
        let anchor = (tree.base / scale).round().as_ivec3();
        let (x, z) = (anchor.x.div_euclid(stride), anchor.z.div_euclid(stride));
        Self {
            branches: engine_worldgen::tree_branches(cfg, x, z),
            clusters: OnceLock::new(),
            cfg: *cfg,
            cell: (x, z),
            has_leaves: tree.lobe_count > 0 && tree.canopy != engine_worldgen::TreeCanopy::Palm,
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.branches.is_empty() && !self.has_leaves
    }

    pub(super) fn append(&self, mesh: &mut ChunkMesh, tree: &TreeVisual,
        scale: f32, color: [f32; 3], distance: f32) {
        // Both source APIs use the centre of the ground voxel, whereas the
        // TreeVisual origin is its upper corner. Keep this conversion in one place.
        let origin = tree.base + Vec3::new(0.5, -0.5, 0.5) * scale;
        let bark = BlockId::Log.color((tree.base / scale).floor().as_ivec3());
        for branch in &self.branches {
            append_branch(mesh, origin, branch, scale, bark, distance);
        }
        // Near a tree the separate sprays and their gaps describe its
        // construction. Across the canopy, keep the angular masses of its
        // primary limbs and let the canonical branches define the silhouette.
        // Stagger the handoff over trees so a whole grove never switches at once.
        let crown_distance = 52.0 + 18.0 * (tree.seed % 101) as f32 / 100.0;
        let lobes = &tree.lobes[..tree.lobe_count as usize];
        if distance >= crown_distance && !lobes.is_empty() {
            for (index, lobe) in lobes.iter().enumerate() {
                append_lobe(mesh, tree, lobe, scale, color, distance, index);
            }
        } else if self.has_leaves {
            // Most trees in the refinement window use group lobes. Allocate
            // the fine cluster data only if the camera actually gets close.
            let clusters = self.clusters.get_or_init(|| {
                engine_worldgen::tree_leaf_clusters(&self.cfg, self.cell.0, self.cell.1)
            });
            for (index, cluster) in clusters.iter().enumerate() {
                append_cluster(mesh, origin, cluster, scale, color, tree.foliage,
                    distance, tree.seed.wrapping_add(index as u32 * 7919), false);
            }
        }
    }
}

// Conservative angular error at a representative 900-pixel focal length.
// Size/distance are metres, never voxel counts. A large far crown gets more
// silhouette samples than a tiny nearby cluster without extra terrain chunks.
fn resolution(radius: f32, distance: f32) -> (usize, usize) {
    let pixels = radius * 900.0 / distance.max(12.0);
    // Silhouette complexity comes from the number and orientation of the real
    // clusters, not from tessellating each one into a smooth balloon. Spend
    // the bounded allowance on more authored masses across the handoff.
    if pixels > 24.0 { (8, 2) }
    else if pixels > 6.0 { (6, 2) }
    else { (4, 1) }
}

pub(super) fn append_lobe(mesh: &mut ChunkMesh, tree: &TreeVisual,
    lobe: &crate::world::TreeLobe, scale: f32, color: [f32; 3], distance: f32, index: usize) {
    append_cluster(mesh, tree.base, &TreeLeafCluster {
        centre: lobe.centre, axis: Vec3::X, up: Vec3::Y, side: Vec3::Z,
        radii: lobe.radii,
    }, scale, color, tree.foliage, distance, tree.seed.wrapping_add(index as u32 * 7919), true);
}

#[allow(clippy::too_many_arguments)]
fn append_cluster(mesh: &mut ChunkMesh, origin: Vec3, cluster: &TreeLeafCluster,
    scale: f32, color: [f32; 3], block: BlockId, distance: f32, seed: u32, branch_group: bool) {
    let extent = cluster.radii.max(Vec3::splat(0.06));
    let (sides, rings) = resolution(extent.max_element(), distance);
    let surface = block.surface();
    let base = mesh.vertices.len() as u32;
    let basis = |p: Vec3| cluster.axis * p.x + cluster.up * p.y + cluster.side * p.z;
    let phase = (seed % 4093) as f32 * (std::f32::consts::TAU / 4093.0);
    let mut emit = |p: Vec3| {
        let normal = basis(p / extent).normalize_or(Vec3::Y);
        // Subtle facets stay within the canonical cluster bounds; no reach
        // inflation and no new per-frame noise or alpha layers.
        let shade = 0.96 + normal.y * 0.055;
        mesh.vertices.push(Vertex3 {
            pos: ((origin + cluster.centre + basis(p * extent)) / scale).to_array(),
            normal: normal.to_array(), color: color.map(|v| v * shade),
            surface: [surface.roughness, surface.specular, surface.shader_key(), 0.0],
            ao_strength: -1.0,
        });
    };
    emit(Vec3::NEG_Y);
    let sector = std::f32::consts::TAU / sides as f32;
    let inset = if branch_group && sides >= 6 { 0.095 } else { 0.055 };
    for ring in 0..rings {
        let latitude = -std::f32::consts::FRAC_PI_2
            + std::f32::consts::PI * (ring + 1) as f32 / (rings + 1) as f32;
        // Two shoulder rings keep the full horizontal reach. Sampling a
        // sphere at +/-30 degrees alone would shrink every crown by 14%.
        let (height, radius) = if rings == 2 {
            (if ring == 0 { -0.35 } else { 0.35 }, 0.98)
        } else { (latitude.sin(), latitude.cos()) };
        // Offset the broad shoulders of branch groups so neighbouring lobes
        // keep an irregular canopy edge even when their leaf clusters are gone.
        let angle_offset = if branch_group { ring as f32 * sector * 0.18 } else { 0.0 };
        let notch_depth = inset * latitude.cos();
        for side in 0..sides {
            let angle = phase + side as f32 * sector + angle_offset;
            let notch = 1.0 - notch_depth * (0.5 + 0.5 * (3.0 * angle + phase).sin());
            let (sin, cos) = angle.sin_cos();
            emit(Vec3::new(cos * radius * notch, height, sin * radius * notch));
        }
    }
    emit(Vec3::Y);
    let n = sides as u32;
    let top = base + 1 + rings as u32 * n;
    for side in 0..n {
        let a = base + 1 + side;
        let b = base + 1 + (side + 1) % n;
        let last = (rings as u32 - 1) * n;
        mesh.indices.extend([base, a, b, top, b + last, a + last]);
        for ring in 0..rings as u32 - 1 {
            let (a, b) = (a + ring * n, b + ring * n);
            mesh.indices.extend([a, a + n, b, b, a + n, b + n]);
        }
    }
}

fn append_branch(mesh: &mut ChunkMesh, origin: Vec3, branch: &TreeBranch,
    scale: f32, color: [f32; 3], distance: f32) {
    let reach = branch.end - branch.start;
    let radius = branch.start_radius.max(branch.end_radius);
    // Filter subpixel wood rather than fattening twigs to the terrain LOD grid.
    if reach.length_squared() < 1e-8 || radius * 1800.0 < distance * 0.65 { return; }
    let axis = reach.normalize();
    let side = axis.cross(if axis.y.abs() < 0.9 { Vec3::Y } else { Vec3::X }).normalize();
    let up = side.cross(axis);
    let material = BlockId::Log.surface();
    let sides = if radius * 900.0 > distance * 12.0 { 6 } else { 4 };
    let base = mesh.vertices.len() as u32;
    for (centre, radius) in [(branch.start, branch.start_radius), (branch.end, branch.end_radius)] {
        for j in 0..sides {
            let angle = j as f32 * std::f32::consts::TAU / sides as f32;
            let radial = side * angle.cos() + up * angle.sin();
            let normal = (radial + axis * ((branch.start_radius - branch.end_radius) / reach.length())).normalize();
            mesh.vertices.push(Vertex3 {
                pos: ((origin + centre + radial * radius.max(0.005)) / scale).to_array(),
                normal: normal.to_array(), color,
                surface: [material.roughness, material.specular, material.shader_key(), 0.0],
                ao_strength: -1.0,
            });
        }
    }
    let n = sides as u32;
    for j in 0..n {
        let k = (j + 1) % n;
        mesh.indices.extend([base + j, base + j + n, base + k,
            base + k, base + j + n, base + k + n]);
    }
    for j in 1..n - 1 {
        mesh.indices.extend([base, base + j, base + j + 1,
            base + n, base + n + j + 1, base + n + j]);
    }
}
