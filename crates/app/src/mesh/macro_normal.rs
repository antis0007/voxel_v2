//! Packs the generator's smoothed slope into natural terrain vertex normals.
//!
//! A voxel face's own normal is exact up close, but once a 0.25-0.5 m step is
//! smaller than a pixel the lit treads and dark risers alias into contour
//! bands. The vertex keeps its face normal and gains the slope at no size
//! cost: `normal = face * 4 + slope`. A unit or model-fade normal (length at
//! most 2) is never packed, so `length > 2.5` identifies the encoding. The
//! world fragment shader (`terrain_unpack_macro_normal`) fades from the face
//! to the slope by the voxel's pixel footprint.

use glam::{IVec3, Vec3};

use super::{CHUNK_PAD, GeneratedChunk, Vertex3};
use crate::world::CHUNK_SIZE;
use engine_worldgen::surface_frame;

/// Face scale in the packed normal. Must match the WGSL decoder.
pub const FACE_SCALE: f32 = 4.0;
/// A vertex further than this many voxels (or cells, on a coarse mesh) from
/// its column's generated surface (caves, overhangs, buildings, deep edits)
/// keeps its face normal.
const SURFACE_BAND: f32 = 4.0;

/// Natural terrain texture kinds; mirrors `is_natural` in `world_shader.wgsl`.
fn natural_kind(kind: u32) -> bool {
    matches!(kind, 0 | 1 | 2 | 3 | 4 | 7 | 16 | 33 | 36 | 38)
}

pub struct MacroNormals<'a> {
    chunk: &'a GeneratedChunk,
    origin: IVec3,
    band: f32,
}

impl<'a> MacroNormals<'a> {
    /// `step` is the mesh cell size in voxels (1 at full detail).
    pub fn new(chunk: &'a GeneratedChunk, step: i32) -> Option<Self> {
        let side = surface_frame::SIDE;
        // Bent shells and drums carry curved normals of their own.
        (chunk.surface_frame.len() == side * side
            && !chunk.manyfold_shell
            && super::station_drum(chunk).is_none()
            && chunk.bed_height.len() == (super::PADDED_CHUNK_SIZE * super::PADDED_CHUNK_SIZE) as usize)
            .then(|| Self { chunk, origin: chunk.chunk * CHUNK_SIZE, band: SURFACE_BAND * step.max(1) as f32 })
    }

    /// Rewrites `vertex.normal` when it is an axis face of natural terrain
    /// near the generated surface. Run after anything else reads the normal,
    /// and only on vertices with a sky lane (not torch, flame or fire).
    pub fn pack(&self, vertex: &mut Vertex3) {
        let n = vertex.normal;
        let axis = n.iter().position(|c| c.abs() == 1.0);
        let Some(axis) = axis else { return };
        if n.iter().enumerate().any(|(i, c)| i != axis && *c != 0.0) {
            return;
        }
        if !natural_kind(vertex.surface[2].max(0.0) as u32 % 64) {
            return;
        }
        let local = Vec3::from_array(vertex.pos) - self.origin.as_vec3();
        // Surface gate against the nearest padded column's generated height.
        let size = super::PADDED_CHUNK_SIZE;
        let col = |v: f32| ((v.floor() as i32) + CHUNK_PAD).clamp(0, size - 1);
        let bed = self.chunk.bed_height[(col(local.z) * size + col(local.x)) as usize];
        if (vertex.pos[1] - (bed + 1) as f32).abs() > self.band {
            return;
        }
        let slope = self.sample(local.x, local.z);
        vertex.normal = (Vec3::from_array(n) * FACE_SCALE + slope).to_array();
    }

    /// Bilinear slope at chunk-local voxel (x, z).
    fn sample(&self, x: f32, z: f32) -> Vec3 {
        let side = surface_frame::SIDE;
        let stride = surface_frame::STRIDE as f32;
        let last = (side - 1) as f32;
        let gx = (x / stride).clamp(0.0, last);
        let gz = (z / stride).clamp(0.0, last);
        let (ix, iz) = ((gx.floor() as usize).min(side - 2), (gz.floor() as usize).min(side - 2));
        let (fx, fz) = (gx - ix as f32, gz - iz as f32);
        let at = |i: usize, j: usize| Vec3::from_array(surface_frame::unpack(self.chunk.surface_frame[j * side + i]));
        let top = at(ix, iz).lerp(at(ix + 1, iz), fx);
        let bottom = at(ix, iz + 1).lerp(at(ix + 1, iz + 1), fx);
        top.lerp(bottom, fz).normalize_or(Vec3::Y)
    }
}
