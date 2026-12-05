//! Buoyancy and splash response for dropped item stacks (ENG-SIM-24).
//! Runs behind the `water_buoyancy` world system (off by default).
use crate::world::{World, inventory::DroppedStack};
use glam::{IVec3, Vec3};
use std::sync::OnceLock;

const TABLE_RON: &str = include_str!("../../../../assets/water_entities.ron");
const MAX_SPLASHES: usize = 32;

/// Tuning parameters loaded from `assets/water_entities.ron`.
#[derive(Clone, Copy, Debug, serde::Deserialize)]
pub struct DropWaterTable {
    pub fall_mps: f32,
    pub rise_mps: f32,
    pub float_depth_m: f32,
    pub max_surface_scan: u32,
    pub splash_strength: f32,
    pub splash_radius_m: f32,
    pub splash_life_s: f32,
}

impl Default for DropWaterTable {
    fn default() -> Self {
        Self {
            fall_mps: 4.0,
            rise_mps: 1.5,
            float_depth_m: 0.12,
            max_surface_scan: 4,
            splash_strength: 0.35,
            splash_radius_m: 0.4,
            splash_life_s: 0.5,
        }
    }
}

/// Returns the loaded drop-water table, falling back to `Default` on parse error.
pub fn drop_water_table() -> &'static DropWaterTable {
    static TABLE: OnceLock<DropWaterTable> = OnceLock::new();
    TABLE.get_or_init(|| match ron::from_str::<DropWaterTable>(TABLE_RON) {
        Ok(table) => table,
        Err(e) => {
            eprintln!("[water_entities] assets/water_entities.ron: {e}");
            DropWaterTable::default()
        }
    })
}

/// Steps dropped item stacks in `Vec` order: falls through open air, splashes
/// once on dry-to-wet entry, and rises to rest just under the water surface.
pub fn float_drops(world: &mut World, drops: &mut [DroppedStack], dt: f32) {
    if !dt.is_finite() || dt <= 0.0 || drops.is_empty() {
        return;
    }
    let scale = world.voxel_scale.meters();
    if !scale.is_finite() || scale <= 1e-6 {
        return;
    }
    let table = drop_water_table();
    let fall_step = table.fall_mps.max(0.0) * dt;
    let rise_step = table.rise_mps.max(0.0) * dt;
    let float_depth = table.float_depth_m.max(0.0);
    let max_scan = table.max_surface_scan.min(32);

    for drop in drops.iter_mut() {
        if !drop.pos.is_finite() {
            continue;
        }
        let cell = (drop.pos / scale).floor().as_ivec3();
        let fill = world.water_fill(cell);
        if fill <= 0.0 {
            let floor_y = cell.y as f32 * scale;
            if world.get(cell - IVec3::Y).is_solid() {
                if drop.pos.y > floor_y {
                    drop.pos.y = (drop.pos.y - fall_step).max(floor_y);
                }
            } else {
                let next_y = drop.pos.y - fall_step;
                let next_cell = IVec3::new(cell.x, (next_y / scale).floor() as i32, cell.z);
                if world.get(next_cell).is_solid() {
                    drop.pos.y = ((next_cell.y + 1) as f32 * scale).max(floor_y);
                } else {
                    drop.pos.y = next_y;
                    if world.water_fill(next_cell) > 0.0 {
                        emit_splash(world, drop.pos, table);
                    }
                }
            }
        } else {
            let mut top = cell;
            for _ in 0..max_scan {
                let above = top + IVec3::Y;
                if world.water_fill(above) <= 0.0 {
                    break;
                }
                top = above;
            }
            let surface_y = (top.y as f32 + world.water_fill(top)) * scale;
            let mut target_y = surface_y - float_depth;
            if world.get(cell - IVec3::Y).is_solid() {
                target_y = target_y.max(cell.y as f32 * scale);
            }
            let delta = (target_y - drop.pos.y).clamp(-rise_step, rise_step);
            drop.pos.y += delta;
        }
    }
}

fn emit_splash(world: &mut World, pos: Vec3, table: &DropWaterTable) {
    let strength = table.splash_strength.clamp(0.0, 1.0);
    if world.adventure.splashes.len() >= MAX_SPLASHES {
        world.adventure.splashes.remove(0);
    }
    world.adventure.splashes.push(crate::tool_effects::Splash {
        pos,
        radius: table.splash_radius_m.max(0.05),
        age: 0.0,
        life: table.splash_life_s.max(0.05),
        strength,
    });
    world.disturb_water_surface(pos, strength);
}
