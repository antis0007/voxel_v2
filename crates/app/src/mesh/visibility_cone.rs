//! Conservative sightline ranges carried through chunk openings. Each of six
//! dominant directions has two slope intervals. Intersections keep every ray;
//! merging paths takes their bounding rectangle, which can only add overdraw.
use glam::{IVec3, Vec3};
use crate::world::CHUNK_SIZE;

pub(crate) const NORMAL_SLACK: f32 = 0.03;
const EPSILON: f32 = 0.0001;

#[derive(Clone, Copy, PartialEq)]
struct Rect { lo: [f32; 2], hi: [f32; 2] }

impl Rect {
    const EMPTY: Self = Self { lo: [1.0; 2], hi: [-1.0; 2] };
    const OPEN: Self = Self { lo: [-1.0; 2], hi: [1.0; 2] };
    fn empty(self) -> bool { (0..2).any(|a| self.lo[a] > self.hi[a]) }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct RayCone([Rect; 6]);

impl RayCone {
    pub(crate) const EMPTY: Self = Self([Rect::EMPTY; 6]);
    pub(crate) const OPEN: Self = Self([Rect::OPEN; 6]);
    pub(crate) fn empty(self) -> bool { self.0.iter().all(|r| r.empty()) }

    pub(crate) fn merge(&mut self, other: Self) {
        for (a, b) in self.0.iter_mut().zip(other.0) {
            if b.empty() { continue; }
            if a.empty() { *a = b; continue; }
            for k in 0..2 {
                a.lo[k] = a.lo[k].min(b.lo[k]);
                a.hi[k] = a.hi[k].max(b.hi[k]);
            }
        }
    }

    pub(crate) fn through_face(self, relative_chunk: IVec3, face: usize, mask: u64,
        eye_in_chunk: Vec3, normals: Option<[Vec3; 4]>) -> Self {
        if mask == 0 { return Self::EMPTY; }
        let columns = (0..8).fold(0u8, |bits, row| bits | (mask >> (row * 8)) as u8);
        let u0 = columns.trailing_zeros();
        let u1 = 8 - columns.leading_zeros();
        let v0 = mask.trailing_zeros() / 8;
        let v1 = 8 - mask.leading_zeros() / 8;
        let row_mask = ((1u64 << (u1 - u0)) - 1) << u0;
        let rectangle = (v0..v1).fold(0, |bits, row| bits | (row_mask << (row * 8)));
        if mask == rectangle {
            return self.through_tiles(relative_chunk, face, [u0, u1, v0, v1], eye_in_chunk, normals);
        }
        // Preserve gaps between openings. The common rectangle/full-face case
        // above remains one projection. Irregular masks have at most 32 runs.
        let mut out = Self::EMPTY;
        for row in v0..v1 {
            let mut bits = (mask >> (row * 8)) as u8;
            while bits != 0 {
                let first = bits.trailing_zeros();
                let end = first + (bits >> first).trailing_ones();
                out.merge(self.through_tiles(relative_chunk, face, [first, end, row, row + 1], eye_in_chunk, normals));
                bits &= !((((1u16 << (end - first)) - 1) << first) as u8);
            }
        }
        out
    }

    fn through_tiles(self, relative_chunk: IVec3, face: usize, bounds: [u32; 4],
        eye_in_chunk: Vec3, normals: Option<[Vec3; 4]>) -> Self {
        // Tile axes match FaceOpenings: X faces use Z/Y, Y use X/Z, Z use X/Y.
        let axis = face / 2;
        let (u, v) = match axis { 0 => (2, 1), 1 => (0, 2), _ => (0, 1) };
        let mut lo = relative_chunk.as_vec3() * CHUNK_SIZE as f32 - eye_in_chunk;
        let mut hi = lo;
        lo[axis] += if face & 1 == 0 { 0.0 } else { CHUNK_SIZE as f32 };
        hi[axis] = lo[axis];
        lo[u] += (bounds[0] * 4) as f32;
        hi[u] += (bounds[1] * 4) as f32;
        lo[v] += (bounds[2] * 4) as f32;
        hi[v] += (bounds[3] * 4) as f32;
        self.through_box(lo, hi, normals)
    }

    /// A unit voxel face relative to the cached eye voxel's centre.
    pub(crate) fn through_voxel(self, relative_voxel: IVec3, face: usize) -> Self {
        let axis = face / 2;
        let mut lo = relative_voxel.as_vec3() - Vec3::splat(0.5);
        let mut hi = lo + Vec3::ONE;
        lo[axis] += if face & 1 == 0 { 0.0 } else { 1.0 };
        hi[axis] = lo[axis];
        self.through_box(lo, hi, None)
    }

    fn through_box(self, mut lo: Vec3, mut hi: Vec3, normals: Option<[Vec3; 4]>) -> Self {
        // The cached eye is its voxel centre. Expand the aperture by the eye's
        // entire voxel, so translation inside that voxel cannot uncover a ray.
        lo -= Vec3::splat(0.5 + EPSILON);
        hi += Vec3::splat(0.5 + EPSILON);
        let mut out = Self::EMPTY;
        for d in 0..6 {
            let prior = self.0[d];
            if prior.empty() { continue; }
            let major = d / 2;
            let sign = if d & 1 == 0 { -1.0 } else { 1.0 };
            let (den_lo, den_hi) = if sign > 0.0 { (lo[major], hi[major]) }
                else { (-hi[major], -lo[major]) };
            if den_hi <= 0.0 { continue; }
            let axes = [(major + 1) % 3, (major + 2) % 3];
            let mut rect = prior;
            for k in 0..2 {
                let a = axes[k];
                let low = if lo[a] >= 0.0 { lo[a] / den_hi }
                    else if den_lo > 0.0 { lo[a] / den_lo } else { f32::NEG_INFINITY };
                let high = if hi[a] <= 0.0 { hi[a] / den_hi }
                    else if den_lo > 0.0 { hi[a] / den_lo } else { f32::INFINITY };
                rect.lo[k] = rect.lo[k].max(low - EPSILON);
                rect.hi[k] = rect.hi[k].min(high + EPSILON);
            }
            if rect.empty() { continue; }
            if normals.is_some_and(|planes| planes.iter().any(|n| {
                let mut maximum = n[major] * sign;
                for k in 0..2 {
                    let a = axes[k];
                    maximum += n[a] * if n[a] >= 0.0 { rect.hi[k] } else { rect.lo[k] };
                }
                // Each direction has dominant magnitude one, hence length at
                // most sqrt(3). Cover the full cached-normal rotation tolerance.
                maximum + NORMAL_SLACK * 3.0_f32.sqrt() + EPSILON < 0.0
            })) { continue; }
            out.0[d] = rect;
        }
        out
    }
}
