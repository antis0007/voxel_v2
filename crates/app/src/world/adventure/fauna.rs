//! Resource animals: calm grazers the wildlife pass keeps as residents. Stats
//! and drops are bestiary rows; spawn places are `assets/spawns.ron`. This
//! module owns the kind numbers and the four bodies, authored in metres with
//! forward along -z and the ground at y = 0.
use super::{Enemy, enemy_presentation::{walk, two_bone, hoof_step, strike, wind, gait_phase}};
use crate::mesh::models::Model;
use glam::{Quat, Vec3};

pub(super) const COW: u32 = 49;
pub(super) const BOAR: u32 = 50;
pub(super) const DEER: u32 = 51;
pub(super) const FOWL: u32 = 52;

pub(super) fn is_kind(kind: u32) -> bool {
    body_kind(kind).is_some()
}

fn body_kind(kind: u32) -> Option<u32> {
    match kind {
        COW | BOAR | DEER | FOWL => Some(kind),
        super::bestiary::FIRST_GENERATED.. => super::bestiary::species(kind)
            .filter(|species| species.role == super::bestiary::Role::Grazer)
            .and_then(|species| species.animal_body)
            .filter(|body| matches!(*body, COW | BOAR | DEER | FOWL)),
        _ => None,
    }
}

const HIDE: f32 = 70.0;
const HOOF: f32 = 71.0;
const DARK: [f32; 3] = [0.14, 0.12, 0.11];

/// Body plan shared by the hoofed animals: a trunk, a neck, a head and four
/// two-link legs. Everything is relative to the feet.
struct Plan {
    coat: [f32; 3],
    belly: [f32; 3],
    trunk: Vec3,
    trunk_y: f32,
    hip_x: f32,
    leg_z: f32,
    stride: f32,
    leg_radius: f32,
    hoof: Vec3,
}

fn part(m: &mut Model, e: &Enemy, offset: Vec3, size: Vec3, rotation: Quat, color: [f32; 3], material: f32) {
    m.material_box(e.pos + offset, size, rotation, color, material, 0.0);
}

fn legs(m: &mut Model, e: &Enemy, plan: &Plan, shin: [f32; 3], body: Vec3) {
    let hip_y = plan.trunk_y - plan.trunk.y * 0.35;
    for (i, (side, front)) in [(-1.0f32, 1.0f32), (1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)].into_iter().enumerate() {
        // Walking is four separate footfalls, not a permanently paired trot.
        let (distance, lift) = hoof_step(gait_phase(e), plan.stride, 0.08, i, e.gait);
        let hip = Vec3::new(side * plan.hip_x, hip_y, -front * plan.leg_z);
        let hoof_y = plan.hoof.y * 0.5;
        let foot = Vec3::new(hip.x, hoof_y + lift, hip.z + distance);
        let link = (hip_y + 0.008 - hoof_y).hypot(plan.stride) * 0.5;
        let hip = hip + body;
        let (knee, foot) = two_bone(hip, foot, link, front);
        let upper_end = knee + (knee - hip).normalize_or_zero() * (plan.leg_radius * 0.5);
        m.material_beam(e.pos + hip, e.pos + upper_end, plan.leg_radius, plan.coat, HIDE);
        m.material_beam(e.pos + knee, e.pos + foot, plan.leg_radius * 0.7, shin, HIDE);
        part(m, e, foot, plan.hoof, Quat::IDENTITY, DARK, HOOF);
    }
}

/// A slow, staggered dip while resting. Alert animals keep their heads up.
pub(super) fn graze(e: &Enemy, time: f32) -> f32 {
    let cycle = (time * 0.23 + e.slot as f32 * 1.7).sin();
    let t = ((cycle - 0.35) / 0.4).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t) * (1.0 - e.gait.clamp(0.0, 1.0)) * (1.0 - e.alert.clamp(0.0, 1.0))
}

/// Pivot a fixed-size neck at the chest. The returned joint anchors the skull.
pub(super) fn neck(
    m: &mut Model, e: &Enemy, root: Vec3, rest_joint: Vec3,
    section: [f32; 2], pitch: f32, color: [f32; 3], material: f32,
) -> Vec3 {
    let rest = rest_joint - root;
    let rotation = Quat::from_rotation_x(pitch);
    let joint = root + rotation * rest;
    part(m, e, (root + joint) * 0.5, Vec3::new(section[0], rest.length(), section[1]),
        rotation * Quat::from_rotation_arc(Vec3::Y, rest.normalize()), color, material);
    joint
}

pub(super) fn eyes(m: &mut Model, e: &Enemy, center: Vec3, size: Vec3, eye_size: f32) {
    for side in [-1.0f32, 1.0] {
        let offset = Vec3::new(side * size.x * 0.5, size.y * 0.16, -size.z * 0.23);
        part(m, e, center + offset, Vec3::new(0.02, eye_size, eye_size), Quat::IDENTITY, DARK, HIDE);
    }
}

/// One shared body displacement keeps hips, neck, hide and accessories joined.
/// Feet remain in their ground frame rather than bobbing with the trunk.
fn body_motion(e: &Enemy, plan: &Plan, time: f32) -> Vec3 {
    let phase = gait_phase(e);
    let lift: f32 = (0..4).map(|leg| hoof_step(phase, plan.stride, 1.0, leg, e.gait).1).sum();
    let breath = (time * 1.6 + e.slot as f32).sin() * 0.008 * (1.0 - e.gait.clamp(0.0, 1.0));
    Vec3::Y * (breath + 0.006 * e.gait.clamp(0.0, 1.0) - lift * 0.012)
}

fn hoofed(m: &mut Model, e: &Enemy, plan: &Plan, shin: [f32; 3], time: f32) -> Vec3 {
    let body = body_motion(e, plan, time);
    let center = Vec3::new(0.0, plan.trunk_y, 0.0) + body;
    part(m, e, center, plan.trunk, Quat::IDENTITY, plan.coat, HIDE);
    part(m, e, center - Vec3::Y * (plan.trunk.y * 0.4),
        plan.trunk * Vec3::new(0.86, 0.29, 0.81), Quat::IDENTITY, plan.belly, HIDE);
    legs(m, e, plan, shin, body);
    body
}

fn cow(m: &mut Model, e: &Enemy, time: f32) {
    let plan = Plan {
        coat: [0.36, 0.25, 0.18], belly: [0.86, 0.82, 0.74],
        trunk: Vec3::new(0.78, 0.74, 1.40), trunk_y: 1.02, hip_x: 0.28, leg_z: 0.52,
        stride: 0.26, leg_radius: 0.085, hoof: Vec3::new(0.15, 0.12, 0.18),
    };
    let body = hoofed(m, e, &plan, [0.32, 0.22, 0.16], time);
    let tail = Quat::from_rotation_z((time * 2.1 + e.slot as f32).sin() * 0.25)
        * Quat::from_rotation_x(-0.2);
    let tail_root = body + Vec3::new(0.0, 1.22, 0.68);
    part(m, e, tail_root + tail * Vec3::new(0.0, -0.25, 0.0), Vec3::new(0.07, 0.55, 0.07),
        tail, plan.coat, HIDE);
    part(m, e, tail_root + tail * Vec3::new(0.0, -0.51, 0.0), Vec3::new(0.11, 0.15, 0.09),
        tail, DARK, HIDE);

    let dip = graze(e, time);
    let joint = neck(m, e, body + Vec3::new(0.0, 0.94, -0.52),
        body + Vec3::new(0.0, 1.28, -1.00), [0.39, 0.36], -1.83 * dip, plan.coat, HIDE);
    let mark = m.mark();
    let h = joint + Vec3::new(0.0, 0.03, -0.07);
    let skull = Vec3::new(0.36, 0.34, 0.34);
    part(m, e, h, skull, Quat::IDENTITY, plan.coat, HIDE);
    eyes(m, e, h, skull, 0.056);
    part(m, e, h + Vec3::new(0.0, -0.08, -0.19), Vec3::new(0.32, 0.19, 0.20),
        Quat::IDENTITY, [0.73, 0.57, 0.52], HIDE);
    for side in [-1.0f32, 1.0] {
        part(m, e, h + Vec3::new(side * 0.21, 0.07, 0.08), Vec3::new(0.17, 0.09, 0.10),
            Quat::from_rotation_z(side * 0.20), plan.coat, HIDE);
        let root = e.pos + h + Vec3::new(side * 0.13, 0.13, 0.10);
        m.material_beam(root, root + Vec3::new(side * 0.12, 0.11, 0.02), 0.035,
            [0.80, 0.74, 0.62], HOOF);
    }
    m.rotate_since(mark, e.pos + joint, Quat::from_rotation_x(-1.03 * dip));
}

fn boar(m: &mut Model, e: &Enemy, time: f32) {
    let plan = Plan {
        coat: [0.26, 0.2, 0.15], belly: [0.33, 0.27, 0.21],
        trunk: Vec3::new(0.56, 0.52, 1.02), trunk_y: 0.62, hip_x: 0.20, leg_z: 0.36,
        stride: 0.20, leg_radius: 0.068, hoof: Vec3::new(0.12, 0.09, 0.14),
    };
    let body = hoofed(m, e, &plan, [0.22, 0.17, 0.13], time);
    part(m, e, Vec3::new(0.0, 0.68, -0.25) + body, Vec3::new(0.58, 0.55, 0.46),
        Quat::IDENTITY, plan.coat, HIDE);
    part(m, e, Vec3::new(0.0, 0.91, -0.09) + body, Vec3::new(0.13, 0.16, 0.80),
        Quat::from_rotation_x(-0.08), [0.18, 0.14, 0.11], HIDE);
    part(m, e, body + Vec3::new(0.0, 0.73, 0.55), Vec3::new(0.055, 0.07, 0.13),
        Quat::from_rotation_x(-0.22), plan.coat, HIDE);

    let dip = graze(e, time) * (1.0 - wind(e).max(strike(e)));
    let attack = -wind(e) * 0.38 + strike(e) * 0.22;
    let joint = neck(m, e, body + Vec3::new(0.0, 0.58, -0.37),
        body + Vec3::new(0.0, 0.67, -0.66), [0.34, 0.31], -1.25 * dip + attack, plan.coat, HIDE);
    let mark = m.mark();
    let h = joint + Vec3::new(0.0, 0.01, -0.06);
    let skull = Vec3::new(0.31, 0.29, 0.29);
    part(m, e, h, skull, Quat::IDENTITY, plan.coat, HIDE);
    eyes(m, e, h, skull, 0.047);
    part(m, e, h + Vec3::new(0.0, -0.066, -0.21), Vec3::new(0.22, 0.16, 0.26),
        Quat::from_rotation_x(-0.22), plan.coat, HIDE);
    part(m, e, h + Vec3::new(0.0, -0.095, -0.33), Vec3::new(0.23, 0.14, 0.06),
        Quat::from_rotation_x(-0.22), [0.41, 0.30, 0.25], HIDE);
    for side in [-1.0f32, 1.0] {
        part(m, e, h + Vec3::new(side * 0.13, 0.15, 0.06), Vec3::new(0.07, 0.16, 0.11),
            Quat::from_rotation_z(-side * 0.45), plan.coat, HIDE);
        let root = e.pos + h + Vec3::new(side * 0.09, -0.11, -0.22);
        m.material_beam(root, root + Vec3::new(side * 0.052, 0.10, -0.05), 0.022,
            [0.88, 0.84, 0.72], HOOF);
    }
    m.rotate_since(mark, e.pos + joint, Quat::from_rotation_x(-0.48 * dip + attack));
}

fn deer(m: &mut Model, e: &Enemy, time: f32) {
    let plan = Plan {
        coat: [0.55, 0.40, 0.26], belly: [0.80, 0.72, 0.60],
        trunk: Vec3::new(0.43, 0.43, 1.08), trunk_y: 1.00, hip_x: 0.16, leg_z: 0.39,
        stride: 0.27, leg_radius: 0.061, hoof: Vec3::new(0.10, 0.095, 0.13),
    };
    let body = hoofed(m, e, &plan, [0.42, 0.30, 0.20], time);
    part(m, e, body + Vec3::new(0.0, 0.99, -0.33), Vec3::new(0.42, 0.49, 0.38),
        Quat::from_rotation_x(-0.12), plan.coat, HIDE);
    part(m, e, body + Vec3::new(0.0, 1.01, 0.36), Vec3::new(0.46, 0.44, 0.37),
        Quat::from_rotation_x(0.14), plan.coat, HIDE);
    part(m, e, body + Vec3::new(0.0, 1.03, 0.51), Vec3::new(0.29, 0.24, 0.095),
        Quat::from_rotation_x(0.14), plan.belly, HIDE);
    part(m, e, body + Vec3::new(0.0, 1.14, 0.57), Vec3::new(0.13, 0.11, 0.17),
        Quat::from_rotation_x(0.35), plan.coat, HIDE);

    let dip = graze(e, time);
    let (_, lift) = hoof_step(gait_phase(e), plan.stride, 1.0, 0, e.gait);
    let nod = 0.09 * lift;
    let joint = neck(m, e, body + Vec3::new(0.0, 1.01, -0.42),
        body + Vec3::new(0.0, 1.55, -0.76), [0.23, 0.24], -2.10 * dip - nod,
        plan.coat, HIDE);
    let mark = m.mark();
    let h = joint + Vec3::new(0.0, 0.025, -0.045);
    let skull = Vec3::new(0.23, 0.23, 0.25);
    part(m, e, h, skull, Quat::IDENTITY, plan.coat, HIDE);
    eyes(m, e, h, skull, 0.049);
    part(m, e, h + Vec3::new(0.0, -0.055, -0.16), Vec3::new(0.16, 0.14, 0.18),
        Quat::from_rotation_x(-0.18), [0.63, 0.49, 0.35], HIDE);
    part(m, e, h + Vec3::new(0.0, -0.043, -0.251), Vec3::new(0.13, 0.082, 0.05),
        Quat::from_rotation_x(-0.18), DARK, HIDE);
    for side in [-1.0f32, 1.0] {
        let ear = h + Vec3::new(side * 0.15, 0.11, 0.052);
        let spread = Quat::from_rotation_z(-side * 0.91);
        part(m, e, ear, Vec3::new(0.081, 0.22, 0.09), spread, plan.coat, HIDE);
        part(m, e, ear - Vec3::Z * 0.042, Vec3::new(0.053, 0.15, 0.017), spread,
            [0.74, 0.55, 0.41], HIDE);
    }
    if e.slot % 2 == 0 {
        for side in [-1.0f32, 1.0] {
            let root = e.pos + h + Vec3::new(side * 0.071, 0.095, 0.059);
            let fork = root + Vec3::new(side * 0.095, 0.21, 0.105);
            let antler = [0.62, 0.55, 0.42];
            m.material_beam(root, fork, 0.025, antler, HOOF);
            m.material_beam(fork, fork + Vec3::new(side * 0.11, 0.17, 0.075), 0.019, antler, HOOF);
            m.material_beam(fork, fork + Vec3::new(side * 0.017, 0.135, -0.12), 0.016, antler, HOOF);
        }
    }
    m.rotate_since(mark, e.pos + joint, Quat::from_rotation_x(-1.12 * dip - nod));
}

fn fowl(m: &mut Model, e: &Enemy, time: f32) {
    let variation = engine_core::hash::hash_u32(
        e.site.x as u32 ^ (e.site.y as u32).rotate_left(16) ^ e.slot);
    let coat = [[0.46, 0.40, 0.34], [0.63, 0.54, 0.41], [0.35, 0.30, 0.29]]
        [(variation % 3) as usize];
    let bob = (time * 2.2 + e.slot as f32).sin() * 0.01;
    part(m, e, Vec3::new(0.0, 0.34 + bob, 0.0), Vec3::new(0.30, 0.26, 0.42), Quat::from_rotation_x(-0.2), coat, HIDE);
    for feather in [-1.0f32, 0.0, 1.0] {
        let tail = Quat::from_rotation_y(feather * 0.31)
            * Quat::from_rotation_x(-0.58 + bob * 4.0);
        let root = Vec3::new(feather * 0.025, 0.41 + bob, 0.16);
        part(m, e, root + tail * Vec3::Z * 0.095,
            Vec3::new(0.045, 0.045, 0.20 - feather.abs() * 0.035),
            tail, coat.map(|value| value * 0.72), HIDE);
    }
    for side in [-1.0f32, 1.0] {
        let (distance, lift) = walk(e, 0.12, 0.08,
            if side < 0.0 { 0.0 } else { std::f32::consts::PI }, 1.0);
        m.material_beam(e.pos + Vec3::new(side * 0.07, 0.23 + bob, 0.0),
            e.pos + Vec3::new(side * 0.07, 0.02 + lift, distance), 0.015, [0.86, 0.62, 0.22], HOOF);
        part(m, e, Vec3::new(side * 0.07, 0.02 + lift, distance - 0.03), Vec3::new(0.08, 0.02, 0.12), Quat::IDENTITY, [0.86, 0.62, 0.22], HOOF);
        let wing = Vec3::new(side * 0.15, 0.38 + bob, 0.02);
        part(m, e, wing, Vec3::new(0.05, 0.16, 0.27), Quat::from_rotation_x(-0.15),
            coat.map(|value| value * 0.82), HIDE);
        part(m, e, wing + Vec3::new(side * 0.022, -0.022, 0.035), Vec3::new(0.023, 0.04, 0.18),
            Quat::from_rotation_x(-0.15), coat.map(|value| value * 1.14), HIDE);
    }
    let peck = graze(e, time) * (time * 5.0 + e.slot as f32).sin().max(0.0).powi(2);
    let joint = neck(m, e, Vec3::new(0.0, 0.36 + bob, -0.125),
        Vec3::new(0.0, 0.56 + bob, -0.225), [0.106, 0.113], -2.02 * peck, coat, HIDE);
    let mark = m.mark();
    let h = joint + Vec3::new(0.0, 0.025, -0.02);
    let skull = Vec3::new(0.13, 0.13, 0.14);
    part(m, e, h, skull, Quat::IDENTITY, coat, HIDE);
    eyes(m, e, h, skull, 0.024);
    part(m, e, h + Vec3::new(0.0, -0.021, -0.091), Vec3::new(0.061, 0.042, 0.067),
        Quat::from_rotation_x(-0.16), [0.86, 0.62, 0.22], HOOF);
    part(m, e, h + Vec3::new(0.0, 0.071, 0.013), Vec3::new(0.026, 0.055, 0.077),
        Quat::from_rotation_x(0.18), [0.65, 0.24, 0.17], HIDE);
    m.rotate_since(mark, e.pos + joint, Quat::from_rotation_x(-1.16 * peck));
}

pub(super) fn draw(e: &Enemy, m: &mut Model, time: f32) {
    let mark = m.mark();
    match body_kind(e.kind) {
        Some(COW) => cow(m, e, time),
        Some(BOAR) => boar(m, e, time),
        Some(DEER) => deer(m, e, time),
        Some(FOWL) => fowl(m, e, time),
        _ => {}
    }
    let up = if e.up.length_squared() > 0.5 { e.up.normalize() } else { Vec3::Y };
    m.rotate_since(mark, e.pos, Quat::from_rotation_arc(Vec3::Y, up) * Quat::from_rotation_y(e.yaw));
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::IVec3;

    #[test]
    fn boar_turns_on_whoever_hurts_it_and_other_grazers_never_do() {
        let mut boar = Enemy::new(IVec3::ZERO, 0, BOAR, Vec3::ZERO, 0);
        assert!(!boar.hostile(), "an unhurt boar grazes");
        boar.hurt(1.0);
        assert!(boar.hostile(), "a hurt boar fights back");
        for kind in [COW, DEER, FOWL, super::super::wildlife::SHEEP] {
            let mut e = Enemy::new(IVec3::ZERO, 0, kind, Vec3::ZERO, 0);
            e.hurt(1.0);
            assert!(!e.hostile(), "kind {kind} flees when hurt");
        }
    }
}
