use glam::IVec3;

/// Cells per chunk edge.
pub const CHUNK_SIZE: i32 = 32;
const CHUNK_SHIFT: u32 = CHUNK_SIZE.trailing_zeros();
const _: () = assert!(CHUNK_SIZE > 0 && CHUNK_SIZE == 1 << CHUNK_SHIFT);
/// Chunk plus a one-voxel halo on every side, as meshing reads it.
pub const PADDED_CHUNK_SIZE: i32 = CHUNK_SIZE + 2;

/// Floor division: `-1 / 32 == -1`, unlike Rust's truncating `/`.
pub fn floor_div(a: i32, b: i32) -> i32 {
    let mut q = a / b;
    let r = a % b;
    if r != 0 && ((r > 0) != (b > 0)) {
        q -= 1;
    }
    q
}

/// Signed right shift gives floor division even west or below the origin.
#[inline]
pub fn chunk_axis_from_world_block(block: i32) -> i32 {
    block >> CHUNK_SHIFT
}

#[inline]
pub fn chunk_coord_from_world_block(p: IVec3) -> IVec3 {
    IVec3::new(
        chunk_axis_from_world_block(p.x),
        chunk_axis_from_world_block(p.y),
        chunk_axis_from_world_block(p.z),
    )
}

/// Offset units per voxel (2^-16 voxel resolution).
pub const FIXED_UNITS_PER_VOXEL: i64 = 1 << 16;
const FIXED_CHUNK_UNITS: i64 = CHUNK_SIZE as i64 * FIXED_UNITS_PER_VOXEL;

/// Chunk coordinate plus integer offset inside the chunk, in 1/65536 voxel units.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ChunkFixedPos {
    pub chunk: [i32; 3],
    pub off: [u32; 3],
}

impl ChunkFixedPos {
    fn from_units(units: [i64; 3]) -> Self {
        let mut out = Self::default();
        for i in 0..3 {
            out.chunk[i] = units[i].div_euclid(FIXED_CHUNK_UNITS).clamp(i32::MIN as i64, i32::MAX as i64) as i32;
            out.off[i] = units[i].rem_euclid(FIXED_CHUNK_UNITS) as u32;
        }
        out
    }

    fn units(&self) -> [i64; 3] {
        std::array::from_fn(|i| self.chunk[i] as i64 * FIXED_CHUNK_UNITS + self.off[i] as i64)
    }

    pub fn from_world_f64(p: [f64; 3]) -> Self {
        Self::from_units(p.map(|v| (v * FIXED_UNITS_PER_VOXEL as f64).round() as i64))
    }

    pub fn to_world_f64(&self) -> [f64; 3] {
        self.units().map(|u| u as f64 / FIXED_UNITS_PER_VOXEL as f64)
    }

    /// Position relative to the origin of `origin_chunk`, small in f32 near that chunk.
    pub fn to_vec3_rel(&self, origin_chunk: [i32; 3]) -> glam::Vec3 {
        let r: [f32; 3] = std::array::from_fn(|i| {
            let u = (self.chunk[i] as i64 - origin_chunk[i] as i64) * FIXED_CHUNK_UNITS + self.off[i] as i64;
            (u as f64 / FIXED_UNITS_PER_VOXEL as f64) as f32
        });
        glam::Vec3::from_array(r)
    }

    /// Adds a delta rounded to the nearest unit, carrying into the chunk coordinate.
    pub fn add_vec3(&mut self, d: glam::Vec3) {
        let u = self.units();
        let d = d.to_array();
        *self = Self::from_units(std::array::from_fn(|i| {
            u[i] + (d[i] as f64 * FIXED_UNITS_PER_VOXEL as f64).round() as i64
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_pos_round_trip_and_carry() {
        let p = ChunkFixedPos::from_world_f64([900_000.3, -5.5, 0.0]);
        assert!((p.to_world_f64()[0] - 900_000.3).abs() < 1e-3);
        let mut q = ChunkFixedPos::from_world_f64([31.9, 0.0, 0.0]);
        q.add_vec3(glam::Vec3::new(0.2, 0.0, 0.0));
        assert_eq!(q.chunk[0], 1);
        q.add_vec3(glam::Vec3::new(-0.2, 0.0, 0.0));
        assert_eq!(q.chunk[0], 0);
    }

    #[test]
    fn negative_cells_round_toward_negative_infinity() {
        assert_eq!(floor_div(-1, 32), -1);
        assert_eq!(floor_div(-32, 32), -1);
        assert_eq!(floor_div(-33, 32), -2);
        assert_eq!(floor_div(31, 32), 0);
        assert_eq!(chunk_coord_from_world_block(IVec3::new(-1, 32, 63)), IVec3::new(-1, 1, 1));
    }
}
