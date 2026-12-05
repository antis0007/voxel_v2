//! Face-direction index groups for resident chunk meshes.
//!
//! A chunk's indices are uploaded grouped by the axis its triangles face. The
//! main pass then skips each group the camera is behind. The GPU would cull
//! those triangles anyway, but only after running the vertex shader on them;
//! skipping the index range saves that work and the triangle setup.
//!
//! Only triangles that the vertex shader's static path (`vs_plain_terrain`)
//! leaves in place are grouped. Anything it can move (water, tufts, flames,
//! weather, viewmodels) stays in the always-drawn group, as does every
//! triangle that does not lie in an axis plane.
use crate::mesh::{ChunkMesh, Vertex3};
use engine_core::CHUNK_SIZE;
use glam::{IVec3, Vec3};

/// Always-drawn group, then +Y, +X, +Z, -X, -Z, -Y. The order keeps the
/// groups a camera above the ground sees next to each other, so most chunks
/// draw as one or two index runs.
pub(in crate::render) const GROUPS: usize = 7;
const ALWAYS: usize = 0;
/// Marker in the per-triangle group list for the trailing two-sided run.
const TWO_SIDED: u8 = u8::MAX;
/// `(axis, faces the positive direction)` per group after `ALWAYS`.
const AXES: [(usize, bool); GROUPS - 1] = [(1, true), (0, true), (2, true), (0, false), (2, false), (1, false)];
/// The camera position is an f32 in metres; keep a group until the camera is
/// this many voxels past its last plane.
const MARGIN: f32 = 1.0;
/// `world_shader.wgsl` CAMERA_RELATIVE_FLAG.
const CAMERA_RELATIVE_FLAG: f32 = 262_144.0;

#[derive(Clone, Copy, Default)]
pub struct Faces {
    /// Index count per group, in upload order. All zero: not grouped.
    counts: [u32; GROUPS],
    /// Chunk-local plane coordinate nearest the back of each axis group: the
    /// lowest plane of a positive group, the highest of a negative one.
    limit: [f32; GROUPS - 1],
    /// Indices of thin two-sided geometry (tuft family: blades, plants,
    /// sprays), stored once after every group. `index_range` excludes them;
    /// they draw with a no-cull pipeline (`DrawSlice::two_sided`).
    pub two_sided: u32,
    /// Water indices stored first inside the always-drawn group, so a capped
    /// draw can start past them (`--terrain-translucent-range-m`). 0 unless the
    /// range was on when this mesh uploaded (the default keeps mesh order).
    pub liquid: u32,
}

/// Terrain family drawn without back-face culling (`terrain_family::TUFT`).
const TWO_SIDED_KIND: u32 = 34;
/// Water surface family (`shadow_shader.wgsl` kind 8).
const LIQUID_KIND: u32 = 8;
/// Marker in the per-triangle group list for the leading water run of `ALWAYS`.
const LIQUID: u8 = u8::MAX - 1;

fn is_two_sided(corners: [&Vertex3; 3]) -> bool {
    corners.iter().all(|v| v.surface[2].max(0.0).round() as u32 % 64 == TWO_SIDED_KIND)
}

fn is_liquid(corners: [&Vertex3; 3]) -> bool {
    corners.iter().all(|v| v.surface[2].max(0.0).round() as u32 % 64 == LIQUID_KIND)
}

impl Faces {
    /// Index runs `(first offset, count)` visible from `eye` (chunk-local
    /// voxels), merged where groups are adjacent. `None` draws every group.
    pub(in crate::render) fn runs(&self, eye: Option<Vec3>, total: u32, emit: impl FnMut(u32, u32)) {
        self.runs_from(eye, total, 0, emit);
    }

    /// `runs`, leaving out `skip` leading indices (the water run, at most `liquid`).
    pub(in crate::render) fn runs_from(&self, eye: Option<Vec3>, total: u32, skip: u32, mut emit: impl FnMut(u32, u32)) {
        let skip = skip.min(self.liquid).min(self.counts[ALWAYS]).min(total);
        let Some(eye) = eye.filter(|_| self.counts.iter().any(|&c| c != 0)) else {
            if total > skip { emit(skip, total - skip); }
            return;
        };
        let eye = eye.to_array();
        let (mut start, mut length, mut offset) = (0u32, 0u32, skip);
        for (group, &count) in self.counts.iter().enumerate() {
            let count = if group == ALWAYS { count - skip } else { count };
            let visible = count != 0 && (group == ALWAYS || {
                let (axis, positive) = AXES[group - 1];
                let limit = self.limit[group - 1];
                if positive { eye[axis] > limit - MARGIN } else { eye[axis] < limit + MARGIN }
            });
            if visible {
                if length == 0 { start = offset; }
                length += count;
            } else if count != 0 && length != 0 {
                emit(start, length);
                length = 0;
            }
            offset += count;
        }
        if length != 0 { emit(start, length); }
    }

    /// Index runs `(first offset, count)` whose faces point toward `to_sun`
    /// (world-space unit vector toward the light), merged like `runs`. A
    /// group is dropped when `dot(normal, to_sun) < -0.01`; those triangles
    /// are back faces to the light and add nothing to the shadow depth.
    pub(in crate::render) fn runs_lit(&self, to_sun: Vec3, total: u32, mut emit: impl FnMut(u32, u32)) {
        if !self.counts.iter().any(|&c| c != 0) {
            if total != 0 { emit(0, total); }
            return;
        }
        let to_sun = to_sun.to_array();
        let (mut start, mut length, mut offset) = (0u32, 0u32, 0u32);
        for (group, &count) in self.counts.iter().enumerate() {
            let lit = count != 0 && (group == ALWAYS || {
                let (axis, positive) = AXES[group - 1];
                let s = if positive { 1.0 } else { -1.0 };
                s * to_sun[axis] >= -0.01
            });
            if lit {
                if length == 0 { start = offset; }
                length += count;
            } else if count != 0 && length != 0 {
                emit(start, length);
                length = 0;
            }
            offset += count;
        }
        if length != 0 { emit(start, length); }
    }
}

/// Whether the vertex shader leaves this vertex where the mesh put it.
fn stays_put(vertex: &Vertex3) -> bool {
    let key = vertex.surface[2];
    let kind = key.max(0.0).round() as u32 % 64;
    key < CAMERA_RELATIVE_FLAG
        && vertex.surface[3] >= 0.0
        && vertex.ao_strength >= 0.0
        && vertex.ao_strength < 4.0
        && !matches!(kind, 8 | 10 | 34 | 40 | 42)
}

/// Group of the triangle `corners`, with its plane coordinate along the axis.
fn classify(corners: [&Vertex3; 3]) -> (usize, f32) {
    if !corners.iter().all(|v| stays_put(v)) {
        return (ALWAYS, 0.0);
    }
    let [a, b, c] = corners.map(|v| v.pos);
    for (slot, &(axis, positive)) in AXES.iter().enumerate() {
        if a[axis] != b[axis] || a[axis] != c[axis] { continue; }
        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
        // Counter-clockwise front faces: this component of the cross product
        // is the outward direction along the axis.
        let outward = (b[u] - a[u]) * (c[v] - a[v]) - (b[v] - a[v]) * (c[u] - a[u]);
        if outward == 0.0 || !outward.is_finite() { return (ALWAYS, 0.0); }
        if (outward > 0.0) == positive { return (slot + 1, a[axis]); }
    }
    (ALWAYS, 0.0)
}

/// Writes `mesh`'s indices grouped by facing into `dst` (index bytes) and
/// returns the groups. Triangle order inside a group is the mesh's own.
pub(super) fn write_grouped(mut dst: wgpu::WriteOnly<'_, [u8]>, mesh: &ChunkMesh, chunk: IVec3) -> Faces {
    let indices = &mesh.indices;
    let triangles = indices.len() / 3;
    let vertex = |i: u32| mesh.vertices.get(i as usize);
    let mut groups: Vec<u8> = Vec::with_capacity(triangles);
    let mut counts = [0u32; GROUPS];
    let mut limit = [f32::NAN; GROUPS - 1];
    let base = (chunk * CHUNK_SIZE).as_vec3().to_array();
    let mut two_sided = 0u32;
    let mut liquid = 0u32;
    // Off by default: the index bytes stay exactly in mesh order.
    let split_liquid = super::terrain_translucent_range_m() > 0.0;
    for triangle in indices.chunks_exact(3) {
        let corners = (vertex(triangle[0]), vertex(triangle[1]), vertex(triangle[2]));
        if let (Some(a), Some(b), Some(c)) = corners
            && is_two_sided([a, b, c])
        {
            two_sided += 3;
            groups.push(TWO_SIDED);
            continue;
        }
        if split_liquid
            && let (Some(a), Some(b), Some(c)) = corners
            && is_liquid([a, b, c])
        {
            counts[ALWAYS] += 3;
            liquid += 3;
            groups.push(LIQUID);
            continue;
        }
        let (group, plane) = match corners {
            (Some(a), Some(b), Some(c)) => classify([a, b, c]),
            _ => (ALWAYS, 0.0),
        };
        if group != ALWAYS {
            let (axis, positive) = AXES[group - 1];
            let local = plane - base[axis];
            let held = &mut limit[group - 1];
            *held = if held.is_nan() { local } else if positive { held.min(local) } else { held.max(local) };
        }
        counts[group] += 3;
        groups.push(group as u8);
    }
    // A trailing partial triangle is never drawn by a triangle list; keep its
    // bytes defined by leaving it in the always-drawn tail position.
    let mut cursor = [0usize; GROUPS];
    let mut next = 0usize;
    for (group, &count) in counts.iter().enumerate() {
        cursor[group] = next;
        next += count as usize;
    }
    let mut liquid_cursor = 0usize;
    cursor[ALWAYS] = liquid as usize;
    let mut two_sided_cursor = next;
    let stride = std::mem::size_of::<u32>();
    for (triangle, &group) in indices.chunks_exact(3).zip(&groups) {
        let slot = match group {
            TWO_SIDED => &mut two_sided_cursor,
            LIQUID => &mut liquid_cursor,
            g => &mut cursor[g as usize],
        };
        let at = *slot * stride;
        dst.slice(at..at + 3 * stride).copy_from_slice(bytemuck::cast_slice(triangle));
        *slot += 3;
    }
    let tail = &indices[triangles * 3..];
    if !tail.is_empty() {
        dst.slice(triangles * 3 * stride..).copy_from_slice(bytemuck::cast_slice(tail));
    }
    census(mesh, &counts);
    Faces { counts, limit, two_sided, liquid }
}

/// `VOXEL_FACE_STATS=1`: every 512 uploads, print triangles per group and per
/// surface kind since start. Diagnostic only.
fn census(mesh: &ChunkMesh, counts: &[u32; GROUPS]) {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| std::env::var("VOXEL_FACE_STATS").as_deref() == Ok("1")) { return; }
    static UPLOADS: AtomicU64 = AtomicU64::new(0);
    static GROUP: [AtomicU64; GROUPS] = [const { AtomicU64::new(0) }; GROUPS];
    static KIND: [AtomicU64; 64] = [const { AtomicU64::new(0) }; 64];
    for (total, &count) in GROUP.iter().zip(counts) { total.fetch_add(u64::from(count / 3), Relaxed); }
    for triangle in mesh.indices.chunks_exact(3) {
        if let Some(v) = mesh.vertices.get(triangle[0] as usize) {
            KIND[v.surface[2].max(0.0).round() as usize % 64].fetch_add(1, Relaxed);
        }
    }
    if UPLOADS.fetch_add(1, Relaxed) % 512 == 511 {
        let groups: Vec<u64> = GROUP.iter().map(|g| g.load(Relaxed)).collect();
        let kinds: Vec<(usize, u64)> = KIND.iter().map(|k| k.load(Relaxed)).enumerate().filter(|k| k.1 != 0).collect();
        println!("[face-stats] groups={groups:?} kinds={kinds:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vertex(pos: [f32; 3], kind: f32) -> Vertex3 {
        Vertex3 { pos, color: [0.5; 3], normal: [0.0, 1.0, 0.0], surface: [0.5, 0.0, kind, 0.0], ao_strength: 1.0 }
    }

    /// One counter-clockwise quad per direction of `axis` at `plane`.
    fn quad(mesh: &mut ChunkMesh, axis: usize, positive: bool, plane: f32, kind: f32) {
        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
        let first = mesh.vertices.len() as u32;
        for (du, dv) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)] {
            let mut pos = [0.0; 3];
            pos[axis] = plane;
            pos[u] = du;
            pos[v] = dv;
            mesh.vertices.push(vertex(pos, kind));
        }
        let order: [u32; 6] = if positive { [0, 1, 2, 0, 2, 3] } else { [0, 2, 1, 0, 3, 2] };
        mesh.indices.extend(order.map(|i| first + i));
    }

    fn grouped(mesh: &ChunkMesh, chunk: IVec3) -> (Faces, Vec<u32>) {
        let mut bytes = vec![0u8; std::mem::size_of_val(mesh.indices.as_slice())];
        let faces = write_grouped(wgpu::WriteOnly::from_mut(bytes.as_mut_slice()), mesh, chunk);
        (faces, bytemuck::cast_slice(&bytes).to_vec())
    }

    fn drawn(faces: &Faces, eye: Option<Vec3>, total: u32) -> Vec<(u32, u32)> {
        let mut runs = Vec::new();
        faces.runs(eye, total, |first, count| runs.push((first, count)));
        runs
    }

    #[test]
    fn groups_keep_every_triangle_and_skip_only_faces_behind_the_camera() {
        // Negative chunk: planes are stored chunk-local.
        let chunk = IVec3::new(-2, 0, 3);
        let base = (chunk * CHUNK_SIZE).as_vec3();
        let mut mesh = ChunkMesh::empty();
        for axis in 0..3 {
            for positive in [true, false] {
                quad(&mut mesh, axis, positive, base.to_array()[axis] + 5.0, 3.0);
            }
        }
        // Water (kind 8) moves in the vertex shader: never grouped.
        quad(&mut mesh, 1, true, base.y + 9.0, 8.0);
        let (faces, indices) = grouped(&mesh, chunk);
        let mut sorted = indices.clone();
        sorted.sort_unstable();
        let mut original = mesh.indices.clone();
        original.sort_unstable();
        assert_eq!(sorted, original);
        assert_eq!(faces.counts, [6; GROUPS]);
        let total = mesh.indices.len() as u32;
        assert_eq!(drawn(&faces, None, total), vec![(0, total)]);
        // Above and beyond every plane on all axes: water plus the three positive groups.
        assert_eq!(drawn(&faces, Some(Vec3::splat(20.0)), total), vec![(0, 24)]);
        // Below on every axis: water, then the three negative groups.
        assert_eq!(drawn(&faces, Some(Vec3::splat(-20.0)), total), vec![(0, 6), (24, 18)]);
        // Within the margin of a plane both sides stay.
        assert_eq!(drawn(&faces, Some(Vec3::splat(5.5)), total), vec![(0, total)]);
    }

    #[test]
    fn sloped_and_ungrouped_meshes_draw_whole() {
        let mut mesh = ChunkMesh::empty();
        mesh.vertices.extend([vertex([0.0, 0.0, 0.0], 3.0), vertex([1.0, 1.0, 0.0], 3.0), vertex([0.0, 1.0, 1.0], 3.0)]);
        mesh.indices.extend([0, 1, 2]);
        let (faces, indices) = grouped(&mesh, IVec3::ZERO);
        assert_eq!(indices, vec![0, 1, 2]);
        assert_eq!(drawn(&faces, Some(Vec3::splat(-50.0)), 3), vec![(0, 3)]);
        assert_eq!(drawn(&Faces::default(), Some(Vec3::ZERO), 9), vec![(0, 9)]);
    }
}
