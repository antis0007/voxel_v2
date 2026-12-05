//! The crown's pressure rim is scene mesh (`mesh/models/orbital/architecture.rs`),
//! so a pilot flew straight through it. This gives the rim a body: a torus
//! posed as the mesh poses it, which stops the player and carries whoever
//! stands on it round with the spin. Spokes, keel and radiators stay scenery.
use super::*;
use crate::world::{orbital::{self, megastructures, Class, Site}, DayNightCycle};
use glam::{DVec3, IVec2, Quat};

/// Rim turns per world day. The mesh spins by the same constant.
pub const TURNS_PER_DAY: f64 = 3.0;
/// Freight socket set-back of every crown but the monument's, as
/// `mesh/models/orbital.rs` places it.
const SOCKET_Z_M: f32 = -38.0;
/// Rims further than this past their own radius are not posed, metres.
const REACH_M: f32 = 400.0;
/// No crown hangs lower than this, so flight near the ground never looks one up.
const FLOOR_M: f64 = orbital::UPPER_ANCHORAGE_OFFSET_M as f64 * 0.5;
/// Fixed steps between looks for rims in reach.
const PERIOD_STEPS: u32 = 60;
/// A body this close to the hull rides with it, metres.
const SKIN_M: f32 = 0.08;
/// Hull normals at least this upright count as footing.
const WALKABLE: f32 = 0.7;
/// A larger step than this is a set clock or a reload, not spin, radians.
const MAX_TURN: f32 = 0.05;

#[derive(Clone, Copy)]
struct Rim {
    centre: DVec3,
    axis: Vec3,
    major: f32,
    minor: f32,
    /// Spin since the previous fixed step, radians about `axis`.
    turn: f32,
}

/// Runtime only; rebuilt from the corridor sites after a load.
#[derive(Default)]
pub struct State {
    /// Corridors in reach and their hold heights.
    sites: Vec<(Site, f32)>,
    rims: Vec<Rim>,
    spin: Option<f32>,
}

/// Tube radius of the pressure rim; `architecture::build_anchorage_local` caps
/// it the same way so a larger crown adds circumference, not girth.
fn tube_radius(major: f32) -> f32 { major.min(210.0) * 0.055 }

fn pose(world: &World, day: &DayNightCycle, site: Site, hold: f32, turn: f32) -> Rim {
    let cfg = world.sample_config();
    let major = site.class.upper_ring_radius_m();
    let crown = orbital::crown_position(site, hold);
    let monumental = site.cell == IVec2::ZERO
        && engine_worldgen::meridian_terminal::enabled(&cfg)
        && cfg.generator_version >= engine_worldgen::meridian_terminal::monument::VERSION;
    let offset = if monumental { Vec3::ZERO } else { Vec3::Z * SOCKET_Z_M };
    let top = crown + offset + Vec3::Y * (16.0 + 0.70 * major);
    // The mesh aligns the rim to the suspension line, which leans with the carriage.
    let axis = if monumental { Vec3::Y } else {
        let foot = Vec3::new(site.x, hold, site.z) + offset;
        let carriage = orbital::service(site, day, &world.orbital).carriage_position(foot, crown + offset);
        (top - carriage - Vec3::Y * site.class.width() * 0.71).try_normalize().unwrap_or(Vec3::Y)
    };
    Rim { centre: top.as_dvec3(), axis, major, minor: tube_radius(major), turn }
}

/// Poses the rims in reach for this fixed step.
pub fn refresh(world: &mut World, player: &Player, day: &DayNightCycle) {
    let feet = player.precise_pos * f64::from(world.voxel_scale.meters());
    if world.orbital.habitats.steps.is_multiple_of(PERIOD_STEPS) {
        let mut sites = Vec::new();
        if feet.y >= FLOOR_M && world.world_type.realm().is_none() {
            let cfg = world.sample_config();
            let centre = IVec2::new((feet.x / f64::from(orbital::CELL_M)).floor() as i32,
                (feet.z / f64::from(orbital::CELL_M)).floor() as i32);
            for z in -1..=1 {
                for x in -1..=1 {
                    let Some(site) = orbital::site_for(cfg, centre + IVec2::new(x, z)) else { continue };
                    // A courier crown has no rim.
                    if matches!(site.class, Class::Courier) { continue; }
                    let away = (f64::from(site.x) - feet.x).hypot(f64::from(site.z) - feet.z);
                    if away > f64::from(site.class.upper_ring_radius_m() + REACH_M) { continue; }
                    sites.push((site, orbital::hold_height(&cfg, &world.orbital, site)));
                }
            }
        }
        world.orbital.habitats.rim.sites = sites;
    }
    let spin = megastructures::rotation_angle(day, TURNS_PER_DAY);
    let turn = world.orbital.habitats.rim.spin.map_or(0.0, |last| {
        (spin - last + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI
    });
    let turn = if turn.abs() > MAX_TURN { 0.0 } else { turn };
    let rims = world.orbital.habitats.rim.sites.iter()
        .map(|&(site, hold)| pose(world, day, site, hold, turn)).collect();
    let state = &mut world.orbital.habitats.rim;
    state.rims = rims;
    state.spin = Some(spin);
}

/// How far a ball of `radius` at `rel` (from the rim centre) sits inside the
/// hull, and the hull normal there. Negative depth is clearance.
fn depth(rim: &Rim, rel: Vec3, radius: f32) -> (f32, Vec3) {
    let flat = rel - rim.axis * rel.dot(rim.axis);
    let Some(outward) = flat.try_normalize() else { return (f32::NEG_INFINITY, rim.axis) };
    let off = rel - outward * rim.major;
    (rim.minor + radius - off.length(), off.try_normalize().unwrap_or(rim.axis))
}

/// Keeps the player outside the rim hull after their own movement step.
pub fn collide(world: &World, player: &mut Player) {
    let rims = &world.orbital.habitats.rim.rims;
    if rims.is_empty() || player.anchor.is_some()
        || (player.flying && matches!(player.fly_mode, crate::player::FlyMode::Noclip)) { return; }
    let metres = world.voxel_scale.meters();
    let (lo, hi) = player.bounds(world.voxel_scale);
    let size = (hi - lo) * metres;
    let radius = size.x.min(size.z) * 0.5;
    let up = player.up_dir();
    // The body is a capsule: three balls up its height.
    let balls = [radius, size.y * 0.5, (size.y - radius).max(radius)];
    let deepest = |rim: &Rim, rel: Vec3| balls.iter()
        .map(|&h| depth(rim, rel + up * h, radius))
        .fold((f32::NEG_INFINITY, up), |a, b| if b.0 > a.0 { b } else { a });
    let mut feet = player.precise_pos * f64::from(metres);
    let mut moved = false;
    for rim in rims {
        if (feet - rim.centre).length() > f64::from(rim.major + rim.minor) + 8.0 { continue; }
        let rel = (feet - rim.centre).as_vec3();
        if rim.turn != 0.0 && deepest(rim, rel).0 > -SKIN_M {
            feet = rim.centre + (Quat::from_axis_angle(rim.axis, rim.turn) * rel).as_dvec3();
            moved = true;
        }
        // A second pass settles a body the first push slid along the curve.
        for _ in 0..2 {
            let (inside, normal) = deepest(rim, (feet - rim.centre).as_vec3());
            if inside <= 0.0 { break; }
            feet += (normal * inside).as_dvec3();
            moved = true;
            let into = player.vel.dot(normal);
            if into < 0.0 { player.vel -= normal * into; }
            if normal.dot(up) > WALKABLE {
                player.on_ground = true;
                player.movement.fall_speed = 0.0;
            }
        }
    }
    if moved {
        player.precise_pos = feet / f64::from(metres);
        player.pos = player.precise_pos.as_vec3();
    }
}
