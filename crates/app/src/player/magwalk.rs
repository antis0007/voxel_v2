//! Magnetic boots: soles that grip metal faces, so a wall or ceiling of metal
//! blocks becomes a floor. After the gravity boots of Ratchet & Clank and the
//! iron boots of Twilight Princess's mines.
//!
//! Voxel faces point along six axes, so the grip is one unit normal. While it
//! holds, the body is the gravity-relative capsule of `radial`, pulled into
//! the gripped face. `turn` rolls the upright frame onto each new face at a
//! bounded rate, so the view never snaps. Letting go runs the same walker
//! under ordinary gravity until the body is upright, then hands back to the
//! ground controller. Tuning is `assets/traversal.ron`.
use super::{Input, Player, radial};
use crate::world::{GRAVITY, JUMP_VELOCITY, World, player_height_blocks, player_width_blocks};
use glam::{IVec3, Quat, Vec3};

mod probe;
mod table;
use probe::{ceiling_above, face_ahead, underfoot};
pub use table::{Grip, grip_of};
use table::worn;

/// World system switch; see `assets/systems.ron`.
pub const SYSTEM: &str = "magnetic_boots";
/// Turn rate while righting a body whose boots are gone, rad/s.
const SETTLE_TURN_RATE: f32 = 9.0;
/// A body that cannot right itself in this long is stood upright anyway.
const SETTLE_LIMIT: f32 = 1.0;

#[derive(Clone, Copy, Debug, Default)]
pub struct MagWalk {
    /// Unit normal of the gripped face; zero while the soles hold nothing.
    normal: IVec3,
    /// The grip has let go and the body is still turning upright.
    settling: bool,
    /// Seconds pressed into a metal face not yet gripped, or spent rolling onto one.
    press: f32,
    /// Seconds without metal underfoot; while settling, seconds spent settling.
    adrift: f32,
    /// World cell that the body's coordinates are relative to during a step.
    origin: IVec3,
}

impl MagWalk {
    pub fn gripping(&self) -> bool {
        self.normal != IVec3::ZERO
    }

    /// Normal of the gripped face, pointing away from it.
    pub fn face(&self) -> Option<IVec3> {
        self.gripping().then_some(self.normal)
    }

    pub(super) fn origin(&self) -> IVec3 {
        self.origin
    }

    fn take(&mut self, normal: IVec3) {
        self.normal = normal;
        self.settling = false;
        self.press = 0.0;
        self.adrift = 0.0;
    }

    fn release(&mut self) {
        self.normal = IVec3::ZERO;
        self.settling = true;
        self.adrift = 0.0;
    }
}

/// Runs before the ground controller. True when the boots moved the body this
/// step; false leaves the step to the ordinary controllers.
pub(super) fn step(p: &mut Player, input: &mut Input, world: &World, dt: f32) -> bool {
    let active = p.mag.gripping() || p.mag.settling;
    // Space flight and foreign bodies run their own frames.
    let usable = !p.flying
        && !p.swimming
        && !world.adventure.is_dead()
        && p.void.is_none()
        && p.orbit.is_none()
        && p.anchor.is_none();
    let grip = worn(world).filter(|_| usable && world.rules.systems.enabled(SYSTEM));
    if !active && grip.is_none() {
        p.mag.press = 0.0;
        return false;
    }
    if !usable {
        stand(p);
        return false;
    }
    // Collide near a snapped origin, like the ground controller, so the walk
    // keeps its precision far from the world origin.
    let (pos, precise) = (p.pos, p.precise_pos);
    let origin = (precise / 32.0).floor().as_ivec3() * 32;
    let local = (precise - origin.as_dvec3()).as_vec3();
    p.pos = local;
    p.mag.origin = origin;
    let held = drive(p, input, world, dt, grip);
    if held || p.pos != local {
        p.precise_pos = origin.as_dvec3() + p.pos.as_dvec3();
        p.pos = p.precise_pos.as_vec3();
    } else {
        (p.pos, p.precise_pos) = (pos, precise);
    }
    p.mag.origin = IVec3::ZERO;
    held
}

fn drive(p: &mut Player, input: &mut Input, world: &World, dt: f32, grip: Option<&Grip>) -> bool {
    let jump = input.jump && !p.jump_was_down;
    let m = world.voxel_scale.meters();
    if !p.mag.gripping() && !p.mag.settling {
        // Sneak keeps loose soles on the floor.
        let Some(g) = grip.filter(|_| !input.sneak) else {
            p.mag.press = 0.0;
            return false;
        };
        if let Some(face) = ceiling_above(p, input, world, g) {
            // A jump only brushes a ceiling, so held Jump takes it at once.
            p.mag.take(face);
        } else {
            // A wall is taken after it is pressed for a moment.
            let wall = face_ahead(p, input, world, g).and_then(|(face, metal)| metal.then_some(face));
            let Some(face) = wall else {
                p.mag.press = 0.0;
                return false;
            };
            p.mag.press += dt;
            if p.mag.press < g.attach_seconds {
                return false;
            }
            p.mag.take(face);
        }
        // A caught face breaks the fall; the next landing measures what follows.
        p.movement.fall_speed = 0.0;
    }
    if let Some(face) = p.mag.face() {
        match grip {
            None => p.mag.release(),
            // Jump lets go and pushes off along the face. The press is spent
            // here, so the walker does not jump a second time.
            Some(_) if jump => {
                p.vel += face.as_vec3() * (JUMP_VELOCITY / m);
                p.jump_was_down = true;
                p.mag.release();
            }
            // Faces are only read once the body stands square on the grip.
            Some(g) if p.up_dir().dot(face.as_vec3()) > 0.999 => {
                p.mag.press = 0.0;
                match face_ahead(p, input, world, g) {
                    // Walking down onto any floor ends the grip there.
                    Some((next, _)) if next == IVec3::Y => p.mag.release(),
                    Some((next, true)) if next != IVec3::NEG_Y || g.ceilings => p.mag.take(next),
                    _ if underfoot(p, world, g) => p.mag.adrift = 0.0,
                    _ => {
                        p.mag.adrift += dt;
                        if p.mag.adrift > g.release_seconds {
                            p.mag.release();
                        }
                    }
                }
            }
            // Still rolling onto the face; one that never fits is given up.
            Some(_) => {
                p.mag.adrift = 0.0;
                p.mag.press += dt;
                if p.mag.press > SETTLE_LIMIT {
                    p.mag.release();
                }
            }
        }
    }
    let rate = grip.map_or(SETTLE_TURN_RATE, |g| g.turn_rate) * dt;
    let effects = world.progression.effects.speed_factor();
    let (target, acceleration, pace) = match (p.mag.face(), grip) {
        (Some(face), Some(g)) => (face.as_vec3(), -face.as_vec3() * (GRAVITY / m), g.pace * effects),
        _ => (Vec3::Y, Vec3::NEG_Y * (GRAVITY * super::home_gravity_ratio() / m), effects),
    };
    let upright = turn(world, p, target, rate);
    if p.mag.settling {
        p.mag.adrift += dt;
        if upright || p.mag.adrift > SETTLE_LIMIT {
            stand(p);
            return false;
        }
    }
    p.movement.settle(false, dt);
    p.movement.ease_roll(0.0, dt);
    radial::walk(p, input, world, dt, radial::Pull { acceleration, up: None, pace });
    true
}

/// Hands the body back to the ground controller, keeping the heading: a walk
/// across several faces can leave the frame twisted about world up.
fn stand(p: &mut Player) {
    let ahead = p.flat_forward();
    p.gravity_frame = Quat::IDENTITY;
    if ahead.x.abs() + ahead.z.abs() > 1e-4 {
        p.yaw = ahead.x.atan2(-ahead.z);
    }
    p.mag = MagWalk::default();
}

/// Rolls the upright frame toward `target` by at most `max_angle`, about the
/// feet where that is clear and about the body's middle otherwise. True once
/// the body stands along `target`.
fn turn(world: &World, p: &mut Player, target: Vec3, max_angle: f32) -> bool {
    let up = p.up_dir();
    let angle = up.angle_between(target);
    if angle < 1e-4 {
        return true;
    }
    let last = angle <= max_angle;
    let roll = if last {
        Quat::from_rotation_arc(up, target)
    } else {
        // Straight overhead has no shortest way round, and a near-zero cross
        // product has no usable direction. Roll about the heading: a drop from
        // a ceiling then keeps the player facing the way they were walking.
        let axis = if up.dot(target) < -0.999 {
            p.flat_forward()
        } else {
            up.cross(target).try_normalize().unwrap_or_else(|| p.flat_forward())
        };
        Quat::from_axis_angle(axis, max_angle)
    };
    let next = (roll * up).normalize();
    let m = world.voxel_scale.meters();
    let radius = player_width_blocks(world.voxel_scale, p.scale) * 0.5;
    let half = player_height_blocks(world.voxel_scale, p.scale) * 0.5;
    let heel = p.pos + up * radius - next * radius;
    let middle = p.pos + up * half - next * half;
    // Feet first: an inside corner keeps contact with both faces. A resting
    // body touches them exactly, so the second try stands a skin off both.
    // Then the middle, then the middle eased toward the new upright.
    let skin = (up + target) * (0.02 / m);
    let poses = [heel, heel + skin, middle]
        .into_iter()
        .chain((1..=6).map(|k| middle + target * (k as f32 * 0.1 / m)));
    for pose in poses {
        if radial::clear_landing(world, p, pose, next) {
            p.pos = pose;
            p.gravity_frame = (roll * p.gravity_frame).normalize();
            return last;
        }
    }
    false
}
