//! Boarding checkpoint at a lift terminal's berth: a scan arch, an ID reader
//! post and two sentry robots that read each traveller's bauble, with the queue
//! furniture and service clutter of a place that real denizens use every day.
//! Everything is authored in metres from the berth, approach along +z (the same
//! axis as the flush marker lights), so it reads at any voxel scale. Layout is
//! a pure function of the site key and the fixed-step clock; nothing here
//! depends on wall-clock time.
use super::{Model, Quat, Vec3, architecture::{part, strut}, palette::*};

/// Beyond this the checkpoint is a speck against the tower.
pub(super) const DETAIL_RANGE_M: f32 = 140.0;
/// Close-up fittings (bollards, tape, cable drum) only draw inside this range.
const FINE_RANGE_M: f32 = 45.0;
const GATE_Z_M: f32 = 26.0;
const LANE_HALF_M: f32 = 3.2;
const TEAL: [f32; 3] = [0.25, 0.88, 0.64];
const AMBER: [f32; 3] = [0.91, 0.60, 0.26];
const RED: [f32; 3] = [0.92, 0.19, 0.08];

/// What the lane tells an approaching traveller. Derived from live state, never
/// stored: teal when a lift is requested and the gate is clear, amber while the
/// lane is busy, red while the shaft path is blocked.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Lane { Open, Busy, Hold }

impl Lane {
    pub(super) fn from_state(requested: bool, blocked: bool) -> Self {
        if blocked { Lane::Hold } else if requested { Lane::Open } else { Lane::Busy }
    }
    fn lamp(self) -> [f32; 3] {
        match self { Lane::Open => TEAL, Lane::Busy => AMBER, Lane::Hold => RED }
    }
}

fn hash(key: u32, salt: u32) -> f32 {
    (engine_core::hash::hash_u32(key ^ salt.wrapping_mul(0x9E37_79B9)) & 0xFFFF) as f32 / 65535.0
}

/// Seconds between two travellers clearing the reader.
const SERVE_S: f32 = 11.0;

/// Fixed-step simulation time and the riders now aboard the player's lift.
#[derive(Clone, Copy)]
pub(super) struct Clock { pub seconds: f32, pub boarded: u32 }

fn smooth(x: f32) -> f32 { x * x * (3.0 - 2.0 * x) }

/// One tracked sentry facing `face` (+1 looks toward +x, -1 toward -x).
fn sentry(mesh: &mut Model, at: Vec3, face: f32, lamp: [f32; 3], tilt: f32) {
    let look = Quat::from_rotation_y(tilt * face);
    // Twin tracks and a hull plate keep the silhouette low and heavy.
    for z in [-0.34, 0.34] {
        strut(mesh, at + Vec3::new(-0.45, 0.22, z), at + Vec3::new(0.45, 0.22, z), 0.22, GRAPHITE);
    }
    part(mesh, at + Vec3::Y * 0.55, Vec3::new(0.95, 0.22, 0.8), Quat::IDENTITY, STEEL, 0.2);
    part(mesh, at + Vec3::Y * 1.15, Vec3::new(0.62, 0.95, 0.52), Quat::IDENTITY, CERAMIC, 0.1);
    // Chest ID plate, worn amber stripe along the shoulders.
    part(mesh, at + Vec3::new(face * 0.32, 1.2, 0.0), Vec3::new(0.04, 0.32, 0.3), Quat::IDENTITY, GRAPHITE, 0.5);
    part(mesh, at + Vec3::new(0.0, 1.55, 0.0), Vec3::new(0.66, 0.06, 0.56), Quat::IDENTITY, CARGO, 0.0);
    // Head: a slab with a single scanner lens aimed across the lane.
    let head = at + Vec3::Y * 1.78;
    part(mesh, head, Vec3::new(0.4, 0.3, 0.4), look, STEEL, 0.2);
    mesh.cuboid(head + look * Vec3::new(face * 0.21, 0.0, 0.0), Vec3::new(0.03, 0.12, 0.2), look, lamp, 0.8);
    // Scan wand on a jointed arm, held out to the reader post.
    let shoulder = at + Vec3::new(face * 0.1, 1.35, face * 0.0 + 0.3);
    let hand = shoulder + Vec3::new(face * 0.55, -0.1, 0.0);
    strut(mesh, shoulder, shoulder + Vec3::new(face * 0.3, -0.25, 0.1), 0.07, COPPER);
    strut(mesh, shoulder + Vec3::new(face * 0.3, -0.25, 0.1), hand, 0.06, STEEL);
    mesh.cuboid(hand + Vec3::new(face * 0.06, 0.0, 0.0), Vec3::new(0.14, 0.05, 0.05), Quat::IDENTITY, lamp, 0.8);
}

/// A traveller in the queue, facing the gate. The lanyard bauble glows in the
/// lane's colour only once they reach the reader; queued figures wear it dim.
pub(super) fn traveller(mesh: &mut Model, at: Vec3, key: u32, salt: u32, face: f32) {
    let tones = [STEEL, CARGO, COPPER, CERAMIC, GRAPHITE];
    let coat = tones[(hash(key, salt) * tones.len() as f32) as usize % tones.len()];
    let height = 0.92 + 0.14 * hash(key, salt + 50);
    let yaw = Quat::from_rotation_y(face + (hash(key, salt + 90) - 0.5) * 0.5);
    for x in [-0.09, 0.09] {
        part(mesh, at + Vec3::new(x, 0.4 * height, 0.0), Vec3::new(0.15, 0.8 * height, 0.2), yaw, GRAPHITE, 0.1);
    }
    part(mesh, at + Vec3::Y * (1.1 * height), Vec3::new(0.42, 0.62 * height, 0.26), yaw, coat, 0.0);
    part(mesh, at + Vec3::Y * (1.6 * height), Vec3::new(0.2, 0.22, 0.2), yaw, CERAMIC, 0.0);
    // Hauled load: some carry a pack or a crate, which makes the line a workday.
    if hash(key, salt + 20) < 0.55 {
        part(mesh, at + yaw * Vec3::new(0.0, 1.15 * height, 0.24), Vec3::new(0.34, 0.5, 0.2), yaw, CARGO, 0.0);
    }
    mesh.cuboid(at + yaw * Vec3::new(0.0, 1.2 * height, -0.14), Vec3::new(0.07, 0.07, 0.02), yaw, [0.25, 0.4, 0.38], 0.3);
}

/// `base` is the berth floor point; `lane` is the live standing of the gate.
pub(super) fn build(mesh: &mut Model, base: Vec3, key: u32, lane: Lane, busy: u32, viewer: Vec3, clock: Clock) {
    let distance = base.distance(viewer);
    if distance > DETAIL_RANGE_M { return; }
    let gate = base + Vec3::Z * GATE_Z_M;
    // The lane colour is shared by arch, reader, lenses and floor strip so the
    // whole gate reads as one system.
    let lamp = lane.lamp();
    mesh.cuboid(gate + Vec3::new(0.0, 0.02, 0.0), Vec3::new(2.0 * LANE_HALF_M, 0.03, 0.18),
        Quat::IDENTITY, lamp, 0.6);
    // Scan arch: two pylons with a lintel whose underside is a thin lit strip.
    for side in [-1.0, 1.0] {
        let x = side * (LANE_HALF_M + 0.4);
        part(mesh, gate + Vec3::new(x, 1.5, 0.0), Vec3::new(0.5, 3.0, 0.7), Quat::IDENTITY, GRAPHITE, 0.4);
        part(mesh, gate + Vec3::new(x, 0.12, 0.0), Vec3::new(0.9, 0.24, 1.1), Quat::IDENTITY, STEEL, 0.2);
    }
    let span = 2.0 * (LANE_HALF_M + 0.4) + 0.5;
    part(mesh, gate + Vec3::Y * 3.15, Vec3::new(span, 0.34, 0.7), Quat::IDENTITY, STEEL, 0.3);
    mesh.cuboid(gate + Vec3::new(0.0, 2.95, 0.0), Vec3::new(span - 0.6, 0.04, 0.12), Quat::IDENTITY, lamp, 0.8);
    // ID reader post in the lane centre: a pedestal with a cradle for the bauble.
    let post = gate + Vec3::new(0.0, 0.0, 1.4);
    part(mesh, post + Vec3::Y * 0.55, Vec3::new(0.3, 1.1, 0.3), Quat::IDENTITY, GRAPHITE, 0.4);
    part(mesh, post + Vec3::Y * 1.16, Vec3::new(0.46, 0.12, 0.46), Quat::from_rotation_y(0.785), STEEL, 0.3);
    mesh.cuboid(post + Vec3::Y * 1.23, Vec3::new(0.16, 0.02, 0.16), Quat::IDENTITY, lamp, 0.9);
    // Two sentries flank the lane; the key picks which side stands closer and
    // how far each head is turned, so no two terminals look stamped.
    let near_side = if hash(key, 1) < 0.5 { -1.0 } else { 1.0 };
    for side in [-1.0, 1.0] {
        let setback = if side == near_side { 0.0 } else { 0.5 + 0.5 * hash(key, 2) };
        let at = gate + Vec3::new(side * (LANE_HALF_M + 1.6), 0.0, 1.3 + setback);
        sentry(mesh, at, -side, lamp, (hash(key, 3 + side as u32) - 0.5) * 0.5);
    }
    if distance > FINE_RANGE_M { return; }
    // Queue stanchions with a sagging tape funnel travellers into the lane.
    let mut previous: Option<[Vec3; 2]> = None;
    for i in 0..5 {
        let z = GATE_Z_M + 5.0 + 3.0 * i as f32;
        let spread = LANE_HALF_M + 0.4 + 0.25 * i as f32;
        let tops = [-1.0, 1.0].map(|side| {
            let foot = base + Vec3::new(side * spread, 0.0, z);
            part(mesh, foot + Vec3::Y * 0.5, Vec3::new(0.12, 1.0, 0.12), Quat::IDENTITY, STEEL, 0.2);
            part(mesh, foot + Vec3::Y * 0.03, Vec3::new(0.34, 0.06, 0.34), Quat::IDENTITY, GRAPHITE, 0.2);
            foot + Vec3::Y * 0.95
        });
        if let Some(prev) = previous {
            for side in 0..2 {
                strut(mesh, prev[side], tops[side], 0.025, CARGO);
            }
        }
        previous = Some(tops);
    }
    // Travellers wait in the funnel and move: every SERVE_S one clears the
    // reader and walks through the arch toward the berth while the rest step
    // up a place. A traveller's identity is its serve number, so the line
    // stays continuous across each hand-off. Length breathes with the hour,
    // freight in the dock and a held lane; riders who boarded the running
    // lift with the player have left the line.
    let t = clock.seconds + hash(key, 31) * SERVE_S * 7.0;
    let served = (t / SERVE_S).floor();
    let step = t / SERVE_S - served;
    let held = lane == Lane::Hold;
    // A held lane does not serve: the line stands still and grows.
    let advance = if held { 0.0 } else { smooth(((step - 0.55) / 0.45).clamp(0.0, 1.0)) };
    let swell = ((t / 410.0 + hash(key, 32) * 6.283).sin() * 1.6 + 1.6) as u32;
    let waiting = ((hash(key, 30) * 3.0) as u32 + busy + swell + if held { 3 } else { 0 })
        .saturating_sub(clock.boarded).min(9);
    let first = served as u32;
    for i in 0..=waiting {
        let slot = i as f32 - advance;
        let id = first.wrapping_add(i);
        // The front traveller past the reader walks the last metres and is
        // gone by the time the next steps up.
        let z = if slot < 0.0 { GATE_Z_M + 3.2 + slot * 6.0 } else { GATE_Z_M + 3.2 + 1.15 * slot };
        if i == waiting && advance < 0.5 { continue; }
        let x = (hash(key ^ id, 100) - 0.5) * 2.0 * (LANE_HALF_M - 1.0) * slot.clamp(0.0, 1.0);
        let moving = advance > 0.0 && advance < 1.0;
        let bob = if moving { (advance * 18.0).sin().abs() * 0.04 } else { 0.0 };
        traveller(mesh, base + Vec3::new(x, bob, z), key ^ id, 200, std::f32::consts::PI);
    }
    // Service clutter: a cable drum, a stencilled crate and a conduit run from
    // the arch base to the reader, taped down where boots cross it.
    let side = if hash(key, 9) < 0.5 { -1.0 } else { 1.0 };
    let drum = gate + Vec3::new(side * (LANE_HALF_M + 3.4), 0.0, -1.2);
    part(mesh, drum + Vec3::Y * 0.45, Vec3::new(0.5, 0.55, 0.55), Quat::IDENTITY, COPPER, 0.1);
    for x in [-0.28, 0.28] {
        part(mesh, drum + Vec3::new(x, 0.45, 0.0), Vec3::new(0.06, 0.9, 0.9), Quat::IDENTITY, GRAPHITE, 0.3);
    }
    part(mesh, drum + Vec3::new(side * 1.1, 0.35, 0.3), Vec3::new(0.9, 0.7, 0.7),
        Quat::from_rotation_y(0.3 * hash(key, 10)), CARGO, 0.0);
    let pylon_foot = gate + Vec3::new(-side * (LANE_HALF_M + 0.4), 0.06, 0.3);
    strut(mesh, pylon_foot, post + Vec3::new(0.0, 0.06, -0.1), 0.05, COPPER);
}
