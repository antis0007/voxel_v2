//! What an exposed hedron gives off. An unstabilised crystal crackles with arcs
//! and throws periodic surges; each standing pylon and the socket calm it, and a
//! stabilised hedron settles into a steady, brighter glow. Every effect is a pure
//! function of the hedron's position and adventure time, so the drawn arcs, the
//! light and the sounds agree without stored state.
use super::{Capture, Hedron, World, chamber, local_exposure};
use crate::mesh::models::Model;
use crate::world::BlockId;
use engine_worldgen::hedrons::Hedron as Placement;
use glam::{IVec3, Vec3};
use std::f32::consts::{PI, TAU};
use std::sync::Mutex;

/// Each window may hold one discharge.
const ARC_SLOT_S: f32 = 0.16;
const SURGE_PERIOD_S: f32 = 8.0;
const SURGE_S: f32 = 1.3;
/// Arc shapes re-roll this often within their window, which reads as crackle.
const ARC_JITTER_HZ: f32 = 30.0;
/// Beyond this the field is not drawn, lit or heard.
pub(super) const REACH_M: f32 = 48.0;
const HEAR_M: f32 = 30.0;

fn hash(a: u32, b: u32) -> u32 {
    let mut h = a.wrapping_mul(0x9E37_79B1) ^ b.wrapping_mul(0x85EB_CA77);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^ (h >> 15)
}

fn unit(h: u32) -> f32 {
    (h >> 8) as f32 / (1u32 << 24) as f32
}

fn seed(h: &Hedron) -> u32 {
    hash(h.base.x as u32, hash(h.base.y as u32, h.base.z as u32))
}

/// 0 stabilised to 1 raw. Each pylon and the socket take a fifth.
pub(super) fn instability(c: &Capture) -> f32 {
    if !c.core {
        return 0.0;
    }
    let pylons = c.pylons.iter().filter(|p| p.is_some()).count() as f32;
    let socket = if c.socket { 1.0 } else { 0.0 };
    (1.0 - 0.2 * (pylons + socket)).clamp(0.0, 1.0)
}

/// Progress 0..1 through the current surge, if one is running.
fn surge(h: &Hedron, raw: f32, time: f32) -> Option<f32> {
    if raw < 0.3 {
        return None;
    }
    let period = (time / SURGE_PERIOD_S).floor();
    let key = hash(seed(h) ^ 0x51u32, period as u32);
    if unit(key) > raw * 0.8 {
        return None;
    }
    let start = unit(hash(key, 1)) * (SURGE_PERIOD_S - SURGE_S);
    let t = time - period * SURGE_PERIOD_S - start;
    (0.0..SURGE_S).contains(&t).then_some(t / SURGE_S)
}

#[derive(Clone, Copy)]
struct Arc {
    slot: u32,
    /// Progress 0..1 through the window.
    age: f32,
    key: u32,
}

fn arc(h: &Hedron, raw: f32, time: f32) -> Option<Arc> {
    let slot = (time / ARC_SLOT_S).floor() as u32;
    let key = hash(seed(h) ^ 0xA7u32, slot);
    let chance = raw * 0.8 + if surge(h, raw, time).is_some() { 0.45 } else { 0.0 };
    (unit(key) < chance).then(|| Arc { slot, age: (time / ARC_SLOT_S).fract(), key })
}

fn direction(key: u32) -> Vec3 {
    let a = unit(key) * TAU;
    // Biased away from straight down: the crystal stands on its socket.
    let y = unit(hash(key, 7)) * 1.5 - 0.6;
    Vec3::new(a.cos(), y, a.sin()).normalize_or_zero()
}

/// Arc ends in metres: from the crystal skin to a pylon cap, the ground or open air.
fn arc_ends(world: &World, h: &Hedron, c: &Capture, arc: Arc) -> (Vec3, Vec3) {
    let vm = world.voxel_scale.meters();
    let centre = h.centre(vm);
    let r = Placement::radius(vm);
    let caps: Vec<IVec3> = c.pylons.iter().flatten().copied().collect();
    let pick = arc.key % 4;
    if pick == 0 && !caps.is_empty() {
        let cap = caps[(arc.key >> 4) as usize % caps.len()];
        let end = (cap.as_vec3() + Vec3::new(0.5, 1.05, 0.5)) * vm;
        let start = centre + (end - centre).normalize_or_zero() * r * 0.8;
        return (start, end);
    }
    let dir = direction(arc.key);
    let start = centre + dir * r * 0.8;
    if pick == 1 {
        // Ground strike: drop to the generated ground ring around the socket.
        let out = Vec3::new(dir.x, 0.0, dir.z).normalize_or_zero();
        let reach = r + 1.2 + unit(hash(arc.key, 3)) * 2.8;
        let end = Vec3::new(centre.x, h.ground as f32 * vm + 0.05, centre.z) + out * reach;
        return (start, end);
    }
    (start, start + dir * (0.9 + unit(hash(arc.key, 5)) * 1.8))
}

fn open_air(world: &World, p: Vec3) -> bool {
    let vm = world.voxel_scale.meters();
    !world.get((p / vm).floor().as_ivec3()).is_solid()
}

fn bolt(mesh: &mut Model, a: Vec3, b: Vec3, key: u32, tick: u32, tint: [f32; 3], strength: f32) {
    const SEGMENTS: usize = 7;
    let axis = b - a;
    let len = axis.length();
    if len < 0.05 {
        return;
    }
    let d = axis / len;
    let u = d.cross(if d.y.abs() < 0.9 { Vec3::Y } else { Vec3::X }).normalize_or_zero();
    let v = d.cross(u);
    let hot = tint.map(|c| c * 0.35 + 0.65);
    let mut prev = a;
    let mut mid = a;
    for i in 1..=SEGMENTS {
        let s = i as f32 / SEGMENTS as f32;
        let wobble = if i == SEGMENTS { 0.0 } else { 0.16 * len.min(3.0) * (PI * s).sin() };
        let k = hash(key ^ tick, i as u32);
        let p = a + axis * s + u * (unit(k) - 0.5) * wobble + v * (unit(hash(k, 9)) - 0.5) * wobble;
        mesh.beam(prev, p, 0.055, tint, 1.6 * strength);
        mesh.beam(prev, p, 0.016, hot, 5.0 * strength);
        if i == SEGMENTS / 2 {
            mid = p;
        }
        prev = p;
    }
    // One short fork off the middle.
    let k = hash(key ^ tick, 99);
    let fork = mid + (d * 0.4 + u * (unit(k) - 0.5) + v * (unit(hash(k, 2)) - 0.5)).normalize_or_zero() * len * 0.3;
    mesh.beam(mid, fork, 0.011, hot, 3.5 * strength);
}

/// Motes, arcs and surge rings around an exposed crystal. A sealed chamber
/// contains the field, so nothing is drawn through concrete.
pub(super) fn draw(mesh: &mut Model, world: &World, h: Hedron, c: Capture, tint: [f32; 3], viewer: Vec3) {
    if !c.core {
        return;
    }
    let vm = world.voxel_scale.meters();
    let centre = h.centre(vm);
    let near = 1.0 - (centre.distance(viewer) / REACH_M).clamp(0.0, 1.0);
    if near <= 0.0 {
        return;
    }
    if matches!(chamber::status(world, h.placement().core(vm)), chamber::Status::Sealed) {
        return;
    }
    let raw = instability(&c);
    let time = world.adventure.time;
    let r = Placement::radius(vm);
    let s = seed(&h);
    let hot = tint.map(|c| c * 0.4 + 0.6);
    // Rising radiation motes: a lazy spiral when calm, a fast scatter when raw.
    let count = ((18.0 + 54.0 * raw) * (0.35 + 0.65 * near)) as u32;
    for i in 0..count {
        let k = hash(s, i);
        let speed = 0.10 + 0.25 * unit(hash(k, 1)) + 0.35 * raw;
        let phase = (time * speed + unit(k)).fract();
        let angle = unit(hash(k, 2)) * TAU + time * (0.25 + 0.9 * raw) * if i % 2 == 0 { 1.0 } else { -1.0 };
        let spread = r * (0.85 + phase * (0.8 + 2.4 * raw));
        let jitter = raw * 0.12 * (time * 17.0 + i as f32).sin();
        let p = centre
            + Vec3::new(angle.cos() * (spread + jitter), -r * 0.6 + phase * (1.6 + 2.6 * raw), angle.sin() * (spread + jitter));
        if !open_air(world, p) || local_exposure(world, centre, p) <= 0.0 {
            continue;
        }
        let fade = (PI * phase).sin();
        let spark = unit(hash(k, 3)) < 0.25;
        let size = if spark { 0.022 } else { 0.04 } * (1.0 - 0.5 * phase);
        mesh.orb(p, size, if spark { hot } else { tint }, (1.2 + 2.4 * raw) * fade * if spark { 2.0 } else { 1.0 });
    }
    // Discharges. Two overlapping windows keep a raw crystal busy.
    let tick = (time * ARC_JITTER_HZ).floor() as u32;
    for offset in [0.0, ARC_SLOT_S * 0.5] {
        let Some(a) = arc(&h, raw, time + offset) else { continue };
        if a.age > 0.75 {
            continue;
        }
        let (from, to) = arc_ends(world, &h, &c, a);
        if !open_air(world, to) || chamber::transmission(world, centre, to) <= 0.0 {
            continue;
        }
        bolt(mesh, from, to, a.key, tick, tint, 1.0 - a.age);
        mesh.orb(to, 0.08 * (1.0 - a.age), hot, 4.0 * (1.0 - a.age));
    }
    // Surge: an expanding equatorial ring and a flare of sparks.
    if let Some(p) = surge(&h, raw, time) {
        let ring = r * (1.0 + p * 4.5);
        let glow = (1.0 - p) * 4.0;
        for i in 0..48 {
            let a = i as f32 / 48.0 * TAU + s as f32 * 1.0e-3;
            let q = centre + Vec3::new(a.cos() * ring, -r * 0.2 + (a * 3.0 + time * 9.0).sin() * 0.08, a.sin() * ring);
            if open_air(world, q) {
                mesh.orb(q, 0.06 * (1.0 - p * 0.6), if i % 3 == 0 { hot } else { tint }, glow);
            }
        }
    }
}

/// A light at the crystal: steadier and brighter when stabilised, flickering
/// with each discharge and flaring through a surge when raw.
pub(super) fn light(world: &World, h: &Hedron, c: &Capture) -> Option<(Vec3, f32, f32)> {
    if !c.core {
        return None;
    }
    let vm = world.voxel_scale.meters();
    if matches!(chamber::status(world, h.placement().core(vm)), chamber::Status::Sealed) {
        return None;
    }
    let raw = instability(c);
    let time = world.adventure.time;
    let pulse = 0.12 * (time * (1.1 + 1.6 * raw) + unit(seed(h)) * TAU).sin();
    let flicker = arc(h, raw, time).map_or(0.0, |a| 3.0 * (1.0 - a.age));
    let flare = surge(h, raw, time).map_or(0.0, |p| (PI * p.sqrt()).sin());
    // Torches peak at 3.5; a crystal outshines one, steadily once stabilised.
    let strength = (2.6 + 1.6 * (1.0 - raw)) * (1.0 + pulse) + flicker + 5.0 * flare;
    let radius = 12.0 + 4.0 * (1.0 - raw) + 8.0 * flare;
    // Inside the crystal the light would be shadowed by its own cells: hang it
    // just above the apex, where it reaches the plinth and the ground ring.
    Some((h.centre(vm) + Vec3::Y * (Placement::radius(vm) + 0.6), radius, strength))
}

/// Last discharge window and surge period heard, per hedron, so each sounds once.
static HEARD: Mutex<Option<(IVec3, u32, u32)>> = Mutex::new(None);

/// Hum bed level and instability heard from this hedron at `at`; zero when
/// out of earshot, mined out or sealed in.
pub(super) fn hum(world: &World, h: &Hedron, c: &Capture, at: Vec3) -> (f32, f32) {
    let vm = world.voxel_scale.meters();
    let distance = h.centre(vm).distance(at);
    if !c.core || distance > HEAR_M {
        return (0.0, 0.0);
    }
    let core = h.placement().core(vm);
    if world.get(core) != BlockId::Crystal || matches!(chamber::status(world, core), chamber::Status::Sealed) {
        return (0.0, 0.0);
    }
    let raw = instability(c);
    let near = 1.0 - distance / HEAR_M;
    (near * near * (0.55 + 0.45 * raw), raw)
}

/// Queues each new crackle and surge of the nearest exposed hedron once.
pub(super) fn listen(world: &mut World, h: Hedron, c: Capture, at: Vec3) {
    let (level, raw) = hum(world, &h, &c, at);
    if level <= 0.0 {
        return;
    }
    let vm = world.voxel_scale.meters();
    let centre = h.centre(vm);
    let time = world.adventure.time;
    let near = 1.0 - centre.distance(at) / HEAR_M;
    let period = (time / SURGE_PERIOD_S).floor() as u32;
    let current = arc(&h, raw, time);
    let surging = surge(&h, raw, time).is_some();
    let Ok(mut heard) = HEARD.lock() else { return };
    let (last_slot, last_surge) = match *heard {
        Some((base, slot, surge)) if base == h.base => (slot, surge),
        _ => (u32::MAX, u32::MAX),
    };
    if world.adventure.sounds.len() < 64 {
        if let Some(a) = current.filter(|a| a.slot != last_slot) {
            let (from, to) = arc_ends(world, &h, &c, a);
            world.adventure.sounds.push(crate::audio::Event {
                cue: crate::audio::Cue::Crackle,
                pos: Some(from.lerp(to, 0.5)),
                gain: (0.18 + 0.4 * raw) * (0.4 + 0.6 * near),
                pitch: 0.8 + 0.45 * unit(hash(a.key, 11)),
            });
        }
        if surging && period != last_surge {
            world.adventure.sounds.push(crate::audio::Event {
                cue: crate::audio::Cue::Surge,
                pos: Some(centre),
                gain: 0.55 + 0.35 * raw,
                pitch: 0.9 + 0.2 * unit(hash(seed(&h), period)),
            });
        }
    }
    *heard = Some((
        h.base,
        current.map_or(last_slot, |a| a.slot),
        if surging { period } else { last_surge },
    ));
}
