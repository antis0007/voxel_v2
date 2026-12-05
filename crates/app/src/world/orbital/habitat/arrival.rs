//! A pilot who reaches a crown without the lift finds the station a lift rider
//! would: the approach registers the habitat `express::board` registers, at
//! the same crown and under the same corridor cell, so the two never differ.
use super::*;
use crate::world::orbital::{self, express};
use glam::{DVec3, IVec2};

/// Crowns this close to the pilot get their habitat, metres. Wider than the
/// largest ring, so the hull is standing before the pilot reaches the keel.
pub(super) const RANGE_M: f64 = 1500.0;
/// No crown hangs lower than this, so flight near the ground never looks one up.
const FLOOR_M: f64 = orbital::UPPER_ANCHORAGE_OFFSET_M as f64 * 0.5;
/// Fixed steps between looks; a crown in range waits at most half a second.
const PERIOD_STEPS: u32 = 60;

/// Crown and ground berth of the corridor in `cell`, as boarding resolves them.
pub(super) fn crown_and_berth(world: &World, cell: IVec2) -> Option<(Vec3, Vec3)> {
    let cfg = world.sample_config();
    let site = orbital::site_for(world.sample_config(), cell)?;
    let crown = orbital::crown_position(site, orbital::hold_height(&cfg, &world.orbital, site)).round();
    let floor = orbital::footing_height(&cfg, &world.orbital, site);
    let berth = express::ground_berth(world, cell,
        DVec3::new(f64::from(crown.x), f64::from(floor), f64::from(crown.z)));
    Some((crown, berth.as_vec3()))
}

pub(super) fn step(world: &mut World, player: &Player) {
    if !world.orbital.habitats.steps.is_multiple_of(PERIOD_STEPS) { return; }
    // A ride registers its own crown; realms have no corridors.
    if world.orbital.express.ride.is_some() || world.world_type.realm().is_some() { return; }
    let feet = player.precise_pos * f64::from(world.voxel_scale.meters());
    if feet.y < FLOOR_M { return; }
    let centre = IVec2::new((feet.x / f64::from(orbital::CELL_M)).floor() as i32,
        (feet.z / f64::from(orbital::CELL_M)).floor() as i32);
    for z in -1..=1 {
        for x in -1..=1 {
            let cell = centre + IVec2::new(x, z);
            if world.orbital.habitats.habitats.iter().any(|h| h.cell == cell) { continue; }
            let Some((crown, berth)) = crown_and_berth(world, cell) else { continue };
            if crown.as_dvec3().distance(feet) > RANGE_M { continue; }
            register(world, cell, crown, berth);
            return;
        }
    }
}
