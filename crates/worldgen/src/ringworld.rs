//! Ringworld megastructure realm: a seamlessly wrapping cylindrical biosphere
//! ribbon bounded by monumental retaining rim walls and axial monolith towers.
use crate::{BlockId, ColumnSample, WorldSampleConfig};
use glam::{IVec3, Vec3};
use std::f32::consts::TAU;

/// Full longitudinal circumference of the ringworld ribbon, in metres.
pub const CIRCUMFERENCE_M: f32 = 16_384.0;
/// Half-width from central spine to the retaining rim walls, in metres.
pub const HALF_WIDTH_M: f32 = 768.0;
/// Mean ocean / axial river water level, in metres.
pub const SEA_M: f32 = 20.0;
/// Crest height of the outer atmosphere-retaining rim walls, in metres.
pub const RIM_TOP_M: f32 = 180.0;

#[derive(Clone, Copy)]
pub struct BlockColumn {
    top_m: f32,
    surface: BlockId,
    filler: BlockId,
    is_rim: bool,
    is_pylon: bool,
    pylon_top_m: f32,
}

fn terrain_sample(seed: u32, x_m: f32, z_m: f32) -> (f32, BlockId, BlockId, bool, bool, f32) {
    let az = z_m.abs();
    let wrapped_x = x_m.rem_euclid(CIRCUMFERENCE_M);
    let theta = wrapped_x / CIRCUMFERENCE_M * TAU;
    let phase = (seed.wrapping_mul(2_654_435_761) as f32) * 1e-6;

    // Seamless periodic harmonics along the ring's circumference (no seam at 0/2π).
    let macro_wave = (theta * 6.0 + phase).sin() * 24.0
        + (theta * 14.0 - phase * 0.7).cos() * 14.0
        + (theta * 31.0 + z_m * 0.008).sin() * 9.0;
    let cross_ridge = (z_m * 0.011 + (theta * 9.0).sin() * 1.4).cos() * 18.0
        + (z_m * 0.027 - (theta * 19.0).cos() * 0.9).sin() * 7.0;
    let detail = (theta * 83.0 + z_m * 0.045).sin() * (z_m * 0.038 - theta * 57.0).cos() * 4.5;

    // Gentle valley trough along the central spine (great for Warthog runs & rivers).
    let spine_valley = ((az / 140.0).min(1.0)).powi(2) * 14.0;
    let base_height = SEA_M + 8.0 + spine_valley + macro_wave * 0.55 + cross_ridge * 0.55 + detail;

    // Monumental stepped retaining rim walls at the edges of the ring ribbon.
    if az >= HALF_WIDTH_M - 36.0 {
        let t = ((az - (HALF_WIDTH_M - 36.0)) / 36.0).clamp(0.0, 1.0);
        let step = (t * 6.0).floor() / 6.0;
        let rim_h = (base_height.max(SEA_M + 10.0) + step * (RIM_TOP_M - SEA_M - 10.0)).min(RIM_TOP_M);
        let rib = (wrapped_x.rem_euclid(64.0) - 32.0).abs() < 4.0;
        let surface = if t > 0.92 {
            BlockId::GoldBlock
        } else if rib {
            BlockId::CopperBlock
        } else {
            BlockId::Basalt
        };
        return (rim_h, surface, BlockId::Basalt, true, false, 0.0);
    }

    // Periodic Forerunner-inspired monolith beam-towers flanking the central drive corridor.
    let cell_x = (wrapped_x + 256.0).rem_euclid(512.0) - 256.0;
    let is_pylon = cell_x.abs() < 7.0 && (az - 72.0).abs() < 7.0;
    let pylon_top = if is_pylon { base_height.max(SEA_M + 4.0) + 52.0 } else { 0.0 };

    let (surface, filler) = if base_height < SEA_M - 1.0 {
        (BlockId::Sand, BlockId::Stone)
    } else if base_height < SEA_M + 2.5 {
        (BlockId::Sand, BlockId::Dirt)
    } else if base_height > 62.0 {
        (BlockId::Limestone, BlockId::Stone)
    } else {
        (BlockId::Grass, BlockId::Dirt)
    };
    (base_height, surface, filler, false, is_pylon, pylon_top)
}

impl BlockColumn {
    pub fn new(cfg: &WorldSampleConfig, x_m: f32, z_m: f32) -> Self {
        let (top_m, surface, filler, is_rim, is_pylon, pylon_top_m) =
            terrain_sample(cfg.seed, x_m, z_m);
        Self { top_m, surface, filler, is_rim, is_pylon, pylon_top_m }
    }

    pub fn block(&self, y_m: f32) -> BlockId {
        // Outer hull foundation deck beneath the biosphere.
        if y_m <= 1.0 {
            return BlockId::Bedrock;
        }
        if y_m <= 6.0 {
            return BlockId::Basalt;
        }
        if self.is_pylon && y_m >= self.top_m && y_m <= self.pylon_top_m {
            let h = y_m - self.top_m;
            if h > 48.0 {
                return BlockId::Sunstone;
            }
            if (h as i32).rem_euclid(8) == 0 {
                return BlockId::GoldBlock;
            }
            return BlockId::Basalt;
        }
        if y_m <= self.top_m {
            if self.is_rim {
                return if y_m >= self.top_m - 2.0 { self.surface } else { BlockId::Basalt };
            }
            if y_m >= self.top_m - 1.0 {
                return self.surface;
            }
            if y_m >= self.top_m - 4.0 {
                return self.filler;
            }
            return BlockId::Stone;
        }
        if !self.is_rim && y_m <= SEA_M {
            return BlockId::Water;
        }
        BlockId::Air
    }
}

pub fn column(cfg: &WorldSampleConfig, x: i32, z: i32) -> ColumnSample {
    let vm = cfg.voxel_meters();
    let (top_m, surface, filler, _, _, _) =
        terrain_sample(cfg.seed, (x as f32 + 0.5) * vm, (z as f32 + 0.5) * vm);
    ColumnSample {
        deposit_m: 0.0,
        deposit_bed_surface: BlockId::Stone,
        height: cfg.blocks_for_height(top_m.max(SEA_M)),
        surface,
        filler,
        vegetation_density: if surface == BlockId::Grass { 0.35 } else { 0.0 },
        cave: Default::default(),
    }
}

pub fn block(cfg: &WorldSampleConfig, p: IVec3) -> BlockId {
    let vm = cfg.voxel_meters();
    let col = BlockColumn::new(cfg, (p.x as f32 + 0.5) * vm, (p.z as f32 + 0.5) * vm);
    col.block((p.y as f32 + 0.5) * vm)
}

pub fn spawn(cfg: &WorldSampleConfig) -> Vec3 {
    let vm = cfg.voxel_meters();
    let (top_m, _, _, _, _, _) = terrain_sample(cfg.seed, 0.0, 0.0);
    Vec3::new(0.5, (top_m.max(SEA_M) + 2.0) / vm, 0.5)
}
