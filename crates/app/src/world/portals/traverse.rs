//! Player crossings. The eye triggers the crossing so the camera never renders
//! from behind an entrance plane; the whole body then moves with it.
use super::{MAX_PORTALS, Transit, astral, gates};
use crate::player::Player;
use crate::world::{World, collides_world, player_aabb};
use glam::{DQuat, DVec2, DVec3, Quat, Vec3};

/// Pose before a movement step, captured by the fixed-step driver.
#[derive(Clone, Copy)]
pub struct Before {
    pos: Vec3,
    precise: DVec3,
    eye_m: DVec3,
}

pub fn before(world: &World, p: &Player) -> Before {
    Before {
        pos: p.pos,
        precise: p.precise_pos,
        eye_m: p.precise_eye(world.voxel_scale) * f64::from(world.voxel_scale.meters()),
    }
}

/// Returns true when the player crossed into another place this step.
pub fn step(world: &mut World, p: &mut Player, before: Before) -> bool {
    // Manyfold's radial controller handles its authored openings separately.
    let mut network = if world.world_type == crate::world::WorldType::Manyfold {
        std::borrow::Cow::Borrowed(world.portals.network())
    } else {
        super::authored::combined(world.world_type, world.portals.network())
    };
    // Radial gravity frames are not portal-transformable yet; upright only.
    if p.gravity_frame != Quat::IDENTITY {
        return false;
    }
    let scale = world.voxel_scale.meters();
    let m = f64::from(scale);
    let eye = p.precise_eye(world.voxel_scale) * m;
    if network.portals.len() + 2 <= MAX_PORTALS
        && let Some(pair) = astral::pair(world, before.eye_m.as_vec3())
    {
        network.to_mut().portals.extend(pair);
    }
    if network.portals.is_empty() { return false; }
    let feet_from_eye = p.precise_pos * m - eye;
    let half = DVec2::new(f64::from(crate::world::player_width_blocks(world.voxel_scale, p.scale) * scale) * 0.5, 0.1);
    let (body, crouch) = (p.scale, p.crouch_t);
    let transit = network.transit(
        &gates::realm(),
        before.eye_m,
        eye,
        (p.vel * scale).as_dvec3(),
        DQuat::IDENTITY,
        half,
        |_, start, end, _| {
            // Check short swept bounds so the residual movement can't skip
            // a thin obstruction just beyond the exit.
            clear_move(world, body, crouch, (start + feet_from_eye) / m, (end + feet_from_eye) / m)
        },
    );
    match transit {
        Transit::Unchanged => false,
        Transit::Blocked => {
            // A body that does not fit, or an obstructed exit, stops at the plane.
            p.pos = before.pos;
            p.precise_pos = before.precise;
            p.vel.x = 0.0;
            p.vel.z = 0.0;
            false
        }
        Transit::Crossed(c) => {
            if astral::view_mood(c.portal_id) != 0.0 {
                world.adventure.location.invalidate();
            }
            p.precise_pos = (c.position + feet_from_eye) / m;
            p.pos = p.precise_pos.as_vec3();
            p.vel = (c.velocity / m).as_vec3();
            let (sy, cy) = f64::from(p.yaw).sin_cos();
            let f = c.orientation * DVec3::new(sy, 0.0, -cy);
            p.yaw = f.x.atan2(-f.z) as f32;
            p.step_camera_offset = 0.0;
            p.map_crossings.record(world.regions.view.root.clone(), c.portal_id, world.revision(),
                before.pos * scale, p.pos * scale, Vec3::Y, p.up_dir(), p.forward_dir());
            if world.adventure.sounds.len() < 64 {
                world.adventure.sounds.push(crate::audio::Event {
                    cue: crate::audio::Cue::Rift,
                    pos: None,
                    gain: 0.3,
                    pitch: 1.25,
                });
            }
            true
        }
    }
}

fn clear_move(world: &World, body: f32, crouch: f32, start: DVec3, end: DVec3) -> bool {
    let steps = ((end - start).abs().max_element() * 4.0).ceil();
    if steps > 256.0 { return false; }
    let steps = (steps as u32).max(1);
    let bounds = |point: DVec3| player_aabb(point.as_vec3(), world.voxel_scale, body, crouch);
    let (mut lo, mut hi) = bounds(start);
    for i in 1..=steps {
        let (next_lo, next_hi) = bounds(start.lerp(end, f64::from(i) / f64::from(steps)));
        if collides_world(world, lo.min(next_lo), hi.max(next_hi)) { return false; }
        (lo, hi) = (next_lo, next_hi);
    }
    true
}

/// Check a predicted same-world crossing against the host's generated pair
/// and the current voxels on both sides of its plane.
pub fn admit_astral(world: &World, p: &Player, to: Vec3, reach_m: f32) -> bool {
    if p.gravity_frame != Quat::IDENTITY
        || world.portals.network().portals.len() + super::authored::portals(world.world_type).len() + 2 > MAX_PORTALS
    {
        return false;
    }
    let scale = world.voxel_scale;
    let m = f64::from(scale.meters());
    let eye = p.precise_eye(scale) * m;
    let Some(pair) = astral::pair(world, eye.as_vec3()) else { return false; };
    let offset = p.precise_pos * m - eye;
    let to_eye = to.as_dvec3() * m - offset;
    let margin = DVec2::new(f64::from(crate::world::player_width_blocks(scale, p.scale)) * m * 0.5, 0.1);
    pair.iter().any(|portal| {
        let unfolded = portal.entrance.center + portal.rotation().conjugate() * (to_eye - portal.exit.center);
        if eye.distance_squared(unfolded) > f64::from(reach_m).powi(2) { return false; }
        let Some(t) = portal.intersect(eye, unfolded, margin) else { return false; };
        let entry = eye.lerp(unfolded, t);
        let exit = portal.point(entry);
        let clear = |a: DVec3, b: DVec3| clear_move(world, p.scale, p.crouch_t, (a + offset) / m, (b + offset) / m);
        clear(eye, entry) && clear(exit, to_eye)
    })
}
