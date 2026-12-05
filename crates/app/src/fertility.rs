//! Fertility adapter for the fertility analysis view (F7).
//!
//! Single swap point: when worldgen grows a deterministic soil sampler, replace
//! the body of [`fertility_at`] with it. The per-family table must stay in step
//! with `terrain_fertility` in `shaders/world_shader.wgsl`, which colours the view.

use engine_content::BlockId;
use glam::IVec3;

use crate::world::World;

/// Fertility of a terrain texture family: 0 barren, 0.5 neutral, 1 fertile.
pub fn family_fertility(family: u32) -> f32 {
    match family {
        0 => 0.88,
        1 => 0.82,
        2 => 0.68,
        16 => 0.74,
        6 => 0.72,
        7 => 0.40,
        4 => 0.22,
        33 => 0.28,
        3 | 13 => 0.10,
        9 => 0.12,
        38 => 0.18,
        10 | 52 => 0.0,
        _ => 0.5,
    }
}

/// Fertility of the ground surface at or below `pos` (voxel coordinates), with a
/// small bonus near water. `None` when no ground is found within a few voxels.
pub fn fertility_at(world: &World, pos: IVec3) -> Option<f32> {
    let ground = (0..8).map(|dy| pos - IVec3::Y * dy).find(|p| world.get(*p).is_solid())?;
    let block = world.get(ground);
    let base = family_fertility(block.surface().texture_kind);
    if base <= 0.5 {
        return Some(base);
    }
    // Soil-profile worlds: natural ground reads the worldgen soil model.
    let cfg = world.sample_config();
    if engine_voxel::uses_soil_profiles(cfg.generator_version) {
        if let Some(soil) = engine_worldgen::soil::soil_at(&cfg, ground.x, ground.z) {
            return Some(soil.fertility.clamp(0.0, 1.0));
        }
    }
    let wet = (-3..=3)
        .flat_map(|x| (-3..=3).map(move |z| IVec3::new(x, 0, z)))
        .any(|o| world.get(ground + o) == BlockId::Water || world.get(ground + o + IVec3::Y) == BlockId::Water);
    Some(if wet { (base + 0.08).min(1.0) } else { base })
}

/// Player-facing word for a fertility value.
pub fn fertility_word(f: f32) -> &'static str {
    match f {
        f if f >= 0.75 => "Rich",
        f if f >= 0.6 => "Fertile",
        f if f > 0.4 => "Poor",
        f if f > 0.15 => "Barren",
        _ => "Toxic",
    }
}
