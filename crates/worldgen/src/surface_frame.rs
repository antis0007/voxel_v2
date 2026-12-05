//! Smoothed terrain slope per chunk corner, for shading sub-pixel voxel stairs.
//!
//! A 0.25 m voxel hillside is a staircase: every tread is lit as flat ground
//! and every riser as a wall. Once a step is smaller than a pixel those two
//! tones alias into contour bands. The mesher packs this slope into each
//! natural terrain vertex (`mesh/macro_normal.rs` in the app) and the shader
//! fades from the face normal to it as the voxel shrinks on screen.
//!
//! The slope is a box-filtered gradient of the generator's integer column
//! heights over a `2 * RADIUS` square, read from the generation cache's
//! column footprints of this chunk and its eight neighbours. It is a pure
//! function of world position, so neighbouring chunks agree on every shared
//! corner and no seam appears. Presentation only: blocks are unchanged, so no
//! generator gate is involved.
//!
//! Storage: one `u16` per corner on a `STRIDE`-voxel lattice (17 x 17 per
//! chunk, 578 bytes), x and z slope components as snorm8; y is implied
//! positive. The filter is 16 voxels wide, so a 2-voxel lattice loses nothing
//! the bilinear lookup can show.

use std::sync::atomic::AtomicBool;

use engine_core::{CHUNK_SIZE, PADDED_CHUNK_SIZE};

use crate::{ColumnSample, WorldSampleConfig, generation_cache};

/// Half width of the filter in voxels. Stairs gentler than 1:RADIUS keep a
/// small ripple, below 7 degrees of tilt.
pub const RADIUS: i32 = 8;
/// Corner lattice spacing in voxels.
pub const STRIDE: i32 = 2;
/// Corners per side (chunk-local 0, 2, .. 32).
pub const SIDE: usize = (CHUNK_SIZE / STRIDE + 1) as usize;

/// Packs the x and z components of an upward unit normal.
pub fn pack(nx: f32, nz: f32) -> u16 {
    let q = |v: f32| ((v.clamp(-1.0, 1.0) * 127.0).round() as i8) as u8;
    u16::from(q(nx)) | (u16::from(q(nz)) << 8)
}

/// Unit normal from `pack`.
pub fn unpack(word: u16) -> [f32; 3] {
    let nx = f32::from((word & 0xff) as u8 as i8) / 127.0;
    let nz = f32::from((word >> 8) as u8 as i8) / 127.0;
    let ny = (1.0 - nx * nx - nz * nz).max(0.0).sqrt();
    [nx, ny, nz]
}

/// Slope lattice for chunk column `coord.xz`, or `None` when cancelled.
/// `own` is this chunk's footprint, already fetched by the caller.
pub(crate) fn build(
    cfg: &WorldSampleConfig,
    coord_x: i32,
    coord_z: i32,
    own: &[ColumnSample],
    cancelled: &AtomicBool,
) -> Option<Vec<u16>> {
    let size = PADDED_CHUNK_SIZE;
    let x0 = coord_x * CHUNK_SIZE;
    let z0 = coord_z * CHUNK_SIZE;
    // Footprints of the 3 x 3 chunk columns around this one. Neighbours are
    // usually cached already: streaming generates them for their own chunks.
    let mut prints: [Option<std::sync::Arc<[ColumnSample]>>; 9] = Default::default();
    for dz in -1..=1 {
        for dx in -1..=1 {
            if dx == 0 && dz == 0 {
                continue;
            }
            prints[((dz + 1) * 3 + dx + 1) as usize] = Some(generation_cache::footprint(
                cfg,
                x0 - 1 + dx * CHUNK_SIZE,
                z0 - 1 + dz * CHUNK_SIZE,
                size,
                cancelled,
            )?);
        }
    }
    let height_at = |x: i32, z: i32| -> i64 {
        let dx = (x - x0).div_euclid(CHUNK_SIZE);
        let dz = (z - z0).div_euclid(CHUNK_SIZE);
        let lx = x - (x0 - 1 + dx * CHUNK_SIZE);
        let lz = z - (z0 - 1 + dz * CHUNK_SIZE);
        let i = (lz * size + lx) as usize;
        let columns = if dx == 0 && dz == 0 { own } else { prints[((dz + 1) * 3 + dx + 1) as usize].as_deref().unwrap_or(own) };
        i64::from(columns.get(i).map_or(0, |c| c.height))
    };
    // Summed-area table over world columns [x0 - R, x0 + 32 + R).
    let width = (CHUNK_SIZE + 2 * RADIUS) as usize;
    let mut sat = vec![0i64; (width + 1) * (width + 1)];
    for row in 0..width {
        let mut run = 0i64;
        for col in 0..width {
            run += height_at(x0 - RADIUS + col as i32, z0 - RADIUS + row as i32);
            sat[(row + 1) * (width + 1) + col + 1] = sat[row * (width + 1) + col + 1] + run;
        }
    }
    let sum = |c0: usize, r0: usize, c1: usize, r1: usize| {
        sat[r1 * (width + 1) + c1] - sat[r0 * (width + 1) + c1] - sat[r1 * (width + 1) + c0]
            + sat[r0 * (width + 1) + c0]
    };
    let r = RADIUS as usize;
    // Each half window is R x 2R columns; their centres are R apart.
    let half_area = (r * 2 * r) as f32;
    let mut out = Vec::with_capacity(SIDE * SIDE);
    for j in 0..SIDE {
        for i in 0..SIDE {
            // Corner (i, j) sits at region column index c = i * STRIDE + R.
            let c = i * STRIDE as usize;
            let w = j * STRIDE as usize;
            let left = sum(c, w, c + r, w + 2 * r);
            let right = sum(c + r, w, c + 2 * r, w + 2 * r);
            let near = sum(c, w, c + 2 * r, w + r);
            let far = sum(c, w + r, c + 2 * r, w + 2 * r);
            let dhdx = (right - left) as f32 / half_area / RADIUS as f32;
            let dhdz = (far - near) as f32 / half_area / RADIUS as f32;
            let inv = (dhdx * dhdx + 1.0 + dhdz * dhdz).sqrt().recip();
            out.push(pack(-dhdx * inv, -dhdz * inv));
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_round_trips_upward_normals() {
        for (nx, nz) in [(0.0, 0.0), (0.6, -0.3), (-0.7, 0.7)] {
            let n = unpack(pack(nx, nz));
            assert!((n[0] - nx).abs() < 0.005 && (n[2] - nz).abs() < 0.005);
            assert!(n[1] >= 0.0);
        }
    }
}
