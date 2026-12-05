//! Dormant generator gate 640: a stone watchtower beside each live
//! settlement's own road. Pure function of the seed; nothing is saved.
use super::*;
use crate::ColumnSample;

const ARC_M: f32 = 70.0;
const SIDE_M: f32 = 6.0;
const HALF_M: f32 = 2.5;
const HEIGHT_M: f32 = 11.0;
const MIN_HOUSEHOLDS: u32 = 8;

struct Tower { center: Vec2, datum: f32, door: Vec2 }

fn tower(site: &Site, route: &[Vec2]) -> Option<Tower> {
    if site.history.abandoned.is_some() || site.history.households < MIN_HOUSEHOLDS || route.len() < 2 {
        return None;
    }
    // The route starts at one of the two settlements; only the owner of that end builds.
    let start = route[0];
    if start.distance(site.center) > 1.0 { return None; }
    let mut walked = 0.0;
    for pair in route.windows(2) {
        let len = pair[0].distance(pair[1]);
        if len <= 0.0 { continue; }
        if walked + len >= ARC_M {
            let dir = (pair[1] - pair[0]) / len;
            let at = pair[0] + dir * (ARC_M - walked);
            let center = at + Vec2::new(-dir.y, dir.x) * SIDE_M;
            let back = site.center - center;
            let door = if back.x.abs() > back.y.abs() { Vec2::new(back.x.signum(), 0.0) } else { Vec2::new(0.0, back.y.signum()) };
            return Some(Tower { center, datum: site.datum, door });
        }
        walked += len;
    }
    None
}

pub(crate) fn block(cfg: &WorldSampleConfig, p: IVec3, column: ColumnSample) -> Option<B> {
    if cfg.generator_version < engine_voxel::WATCHTOWER_GENERATOR {
        return None;
    }
    let m = (p.as_vec3() + Vec3::splat(0.5)) * cfg.voxel_meters();
    for key in keys_near(m.xz(), 100.0) {
        let plan = plan(cfg, key);
        for site in plan.sites.iter().flatten() {
            let Some(t) = tower(site, &plan.route) else { continue };
            let d = m.xz() - t.center;
            if d.x.abs() > HALF_M || d.y.abs() > HALF_M { continue; }
            let dy = cfg.world_y(p.y) - t.datum;
            if !(-4.0..=HEIGHT_M + 1.0).contains(&dy) { continue; }
            let ring = d.x.abs() > HALF_M - 1.0 || d.y.abs() > HALF_M - 1.0;
            // Plank floor inside the ground level so the door sill is level.
            if dy < 0.0 && !ring && dy >= -1.0 { return Some(B::Planks); }
            if dy < 0.0 { return (ring && p.y <= column.height).then_some(B::Stone); }
            // Crenellated parapet: alternate merlons and gaps along the rim.
            if dy > HEIGHT_M { return (ring && (p.x + p.z).rem_euclid(2) == 0).then_some(B::Stone); }
            if (dy - HEIGHT_M * 0.5).abs() < 0.5 && !ring { return Some(B::Planks); }
            // Torch on the floor at the tower's centre so the interior reads as lit.
            if !ring && d.abs().max_element() < 0.5 && dy < 1.0 { return Some(B::Torch); }
            // Second torch on the upper plank floor.
            if !ring && d.abs().max_element() < 0.5 && (HEIGHT_M * 0.5 + 0.5..HEIGHT_M * 0.5 + 1.5).contains(&dy) { return Some(B::Torch); }
            if !ring { return None; }
            let at_door = d.dot(t.door) > HALF_M - 1.0 && (d - t.door * d.dot(t.door)).abs().max_element() < 0.5;
            if at_door && dy < 3.0 { return None; }
            // Timber lintel over the doorway.
            if at_door && dy < 4.0 { return Some(B::Planks); }
            // Arrow slits: one-voxel openings in the upper walls, every fourth column.
            if (5.0..8.0).contains(&dy) && (p.x + p.z).rem_euclid(4) == 1 && (d.x.abs() > HALF_M - 1.0) != (d.y.abs() > HALF_M - 1.0) {
                return None;
            }
            return Some(B::Stone);
        }
    }
    None
}
