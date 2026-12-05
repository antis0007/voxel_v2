//! Gate 697 sub-biome decoration: the `plants`, `plant_cover` and `surface` rows a variant
//! carries in `assets/biomes.ron`. Below the gate every function is a no-op, so older worlds
//! keep their family flora and soil byte for byte.
use super::{Fields, variant_at};
use crate::{ColumnSample, WorldSampleConfig, WorldType, hash3, landscape};
use engine_content::BlockId as B;
use engine_content::biomes::{VariantDef, biome_table};
use engine_voxel::BIOME_VARIANT_FLORA_GENERATOR;
use glam::IVec3;

const SALT: u32 = 0x6970_f10a;

pub fn active(cfg: &WorldSampleConfig) -> bool {
    cfg.generator_version >= BIOME_VARIANT_FLORA_GENERATOR
        && matches!(cfg.world_type, WorldType::Hills | WorldType::Ridged | WorldType::Planet)
}

/// The sub-biome row covering column `(x, z)`, or `None` for the plain family.
pub fn variant(cfg: &WorldSampleConfig, x: i32, z: i32) -> Option<&'static VariantDef> {
    if !active(cfg) {
        return None;
    }
    let l = landscape::sample(cfg, x, z);
    let f = Fields {
        temperature: l.temperature, moisture: l.moisture, height: l.height, slope: l.slope,
        wetness: 0.0, volcanic: 0.0, carbonate: 0.0, anomaly: 0.0,
    };
    let table = biome_table();
    let id = variant_at(table, cfg.generator_version, cfg.seed, l.biome, cfg.world_x(x), cfg.world_z(z), &f)?;
    table.families.iter().flat_map(|d| d.variants.iter()).find(|v| v.id == id)
}

fn soil(b: B) -> bool {
    matches!(b, B::Grass | B::Dirt | B::SnowGrass)
}

/// Applies the variant's `surface` to a dry soil column; other columns pass through.
pub fn surface(cfg: &WorldSampleConfig, x: i32, z: i32, mut column: ColumnSample) -> ColumnSample {
    if !active(cfg) || !soil(column.surface) || column.height < cfg.water_level() {
        return column;
    }
    if let Some(top) = variant(cfg, x, z).and_then(|v| v.surface) {
        column.surface = top;
    }
    column
}

/// The variant ground plant one cell above the surface at `p`, or `Air`.
pub fn plant(cfg: &WorldSampleConfig, p: IVec3, column: ColumnSample) -> B {
    if !active(cfg) || p.y != column.height + 1 || column.height < cfg.water_level() {
        return B::Air;
    }
    let roll = hash3(p.x, p.y, p.z, cfg.seed ^ SALT);
    // No row covers more than this, so most cells skip the landscape sample.
    if roll >= 0.5 {
        return B::Air;
    }
    let Some(v) = variant(cfg, p.x, p.z) else { return B::Air };
    let open = soil(column.surface) || column.surface == B::GroveMoss || Some(column.surface) == v.surface;
    if v.plants.is_empty() || !open || roll >= v.plant_cover.min(0.5) {
        return B::Air;
    }
    let pick = hash3(p.x, p.y, p.z, cfg.seed ^ SALT ^ 0x51) * v.plants.len() as f32;
    v.plants.get(pick as usize).copied().unwrap_or(B::Air)
}
