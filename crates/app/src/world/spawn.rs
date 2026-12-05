//! Spawn records use metres. Placement checks use voxel coordinates.
use super::{BlockId, World, WorldType, chunk_coord_from_world_block, collides_world, player_aabb};
use crate::player::Player;
use engine_voxel::WorldSampleConfig;
use glam::{IVec3, Vec3};

/// Select a short dry approach from a generated Nether landing.
pub(super) fn nether_landing_heading(cfg: &WorldSampleConfig, feet: Vec3) -> Option<f32> {
    let scale = cfg.voxel_meters();
    (0..8).map(|index| index as f32 * std::f32::consts::FRAC_PI_4).find(|&yaw| {
        let direction = Vec3::new(yaw.sin(), 0.0, -yaw.cos());
        let mut previous = feet.y.floor() as i32 - 1;
        (1..=12).all(|distance| {
            let cell = (feet + direction * (distance as f32 / scale)).floor().as_ivec3();
            let col = engine_worldgen::sample_column(cfg, cell.x, cell.z);
            let height = col.height;
            if height <= cfg.water_level() || ((height - previous).abs() as f32) * scale > 1.0 {
                return false;
            }
            previous = height;
            let at = |y| engine_worldgen::sample_block_in_column(cfg, cell.with_y(y), col);
            at(height).is_solid()
                && (1..=cfg.blocks_for_span(2.0)).all(|offset| at(height + offset) == BlockId::Air)
        })
    })
}

/// Face the authored route from the realm's entrance.
pub(crate) fn face_arrival(world: &World, player: &mut Player) {
    let (yaw, pitch) = match world.world_type {
        WorldType::Manyfold if engine_worldgen::manyfold::belfry::enabled(world.generator_version) =>
            (-std::f32::consts::FRAC_PI_2, -0.1),
        WorldType::Hall => (std::f32::consts::PI, 0.0),
        WorldType::Nether if world.sample_config().hell_ecology() => {
            let Some(yaw) = nether_landing_heading(&world.sample_config(), player.pos) else { return; };
            (yaw, 0.0)
        }
        WorldType::Realm(engine_voxel::RealmKind::Gilded) => (std::f32::consts::PI, -0.15),
        WorldType::Realm(engine_voxel::RealmKind::Lightless)
            if engine_worldgen::lightless::has_arrival_gallery(world.generator_version) =>
                (std::f32::consts::FRAC_PI_2, -0.05),
        _ => return,
    };
    (player.yaw, player.pitch) = (yaw, pitch);
}

#[derive(Clone, Copy, Debug, Default)]
#[cfg_attr(feature = "multiplayer", derive(serde::Serialize, serde::Deserialize))]
pub struct Binding {
    pub bed: Option<IVec3>,
    pub arrival: Option<Vec3>,
}

#[derive(Clone, Copy, Debug, Default)]
#[cfg_attr(feature = "multiplayer", derive(serde::Serialize, serde::Deserialize))]
pub struct RealmSpawn {
    pub point: Option<Vec3>,
    pub binding: Binding,
}

impl RealmSpawn {
    pub fn on_arrival(&mut self, world: &World, arrival_m: Vec3, replace_point: bool) {
        if bed_binds_spawn(world) {
            self.binding.arrival = Some(arrival_m);
            if self.binding.bed.is_some() { return; }
        }
        if replace_point || self.point.is_none() {
            self.point = Some(arrival_m);
        }
    }
}

pub fn bed_binds_spawn(world: &World) -> bool {
    world.sample_config().is_hell()
}

pub fn bind_bed(world: &mut World, player: &Player, bed: IVec3) -> bool {
    let Some(feet) = bed_feet(world, player, bed) else { return false; };
    let mut spawn = world.adventure.realm_spawn();
    spawn.binding.bed = Some(bed);
    // Retain the position for existing UI, save readers and coordinate tools.
    spawn.point = Some(feet * world.voxel_scale.meters());
    world.adventure.set_realm_spawn(spawn);
    true
}

pub fn record_arrival(world: &mut World, arrival_m: Vec3, replace_point: bool) {
    let mut spawn = world.adventure.realm_spawn();
    spawn.on_arrival(world, arrival_m, replace_point);
    world.adventure.set_realm_spawn(spawn);
}

pub(super) struct Resolved {
    pub feet: Vec3,
    pub bed_unavailable: bool,
}

pub(super) fn resolve(world: &mut World, player: &Player) -> Option<Resolved> {
    let scale = world.voxel_scale.meters();
    let spawn = world.adventure.realm_spawn();
    if !bed_binds_spawn(world) && spawn.binding.bed.is_none() {
        let mut feet = spawn.point.map_or_else(|| world.suggested_spawn(), |point| point / scale);
        for _ in 0..4 {
            let (lo, hi) = player_aabb(feet, world.voxel_scale, player.scale, 0.0);
            if !collides_world(world, lo, hi) { break; }
            feet.y = feet.y.floor() + 1.0;
        }
        return Some(Resolved { feet, bed_unavailable: false });
    }
    if let Some(feet) = spawn.binding.bed.and_then(|bed| bed_feet(world, player, bed)) {
        return Some(Resolved { feet, bed_unavailable: false });
    }
    let bed_unavailable = spawn.binding.bed.is_some();
    let preferred = if bed_unavailable { spawn.binding.arrival } else { spawn.point.or(spawn.binding.arrival) };
    let feet = preferred.filter(|point| point.is_finite())
        .and_then(|point| respawn_near(world, player, point / scale))
        .or_else(|| {
            let center = world.suggested_spawn();
            respawn_near(world, player, center)
        })?;
    Some(Resolved { feet, bed_unavailable })
}

fn bed_feet(world: &mut World, player: &Player, bed: IVec3) -> Option<Vec3> {
    let feet = bed.as_vec3() + Vec3::new(0.5, 1.0, 0.5);
    standing_bounds(world, player, feet, 0.0, bed, Some(BlockId::Bed), &[])?;
    Some(feet)
}

type Bounds = (Vec3, Vec3);

fn standing_bounds(
    world: &mut World, player: &Player, feet: Vec3, crouch: f32,
    support: IVec3, required_support: Option<BlockId>, occupied: &[Bounds],
) -> Option<Bounds> {
    if !feet.is_finite() { return None; }
    let bounds @ (lo, hi) = player_aabb(feet, world.voxel_scale, player.scale, crouch);
    if occupied.iter().any(|&(a, b)| lo.cmplt(b).all() && hi.cmpgt(a).all()) { return None; }
    let min = lo.floor().as_ivec3();
    let max = (hi - Vec3::splat(0.001)).floor().as_ivec3();
    if (max - min).max_element() > 64 { return None; }
    let first = chunk_coord_from_world_block(min.min(support));
    let last = chunk_coord_from_world_block(max.max(support));
    for z in first.z..=last.z {
        for y in first.y..=last.y {
            for x in first.x..=last.x {
                if !world.admit_edit_chunk(IVec3::new(x, y, z)) { return None; }
            }
        }
    }
    let floor = world.get(support);
    if required_support.map_or_else(|| !floor.is_solid(), |block| floor != block)
        || collides_world(world, lo, hi) { return None; }
    for z in min.z..=max.z {
        for y in min.y..=max.y {
            for x in min.x..=max.x {
                if world.get(IVec3::new(x, y, z)).is_liquid() { return None; }
            }
        }
    }
    Some(bounds)
}

fn respawn_near(world: &mut World, player: &Player, center: Vec3) -> Option<Vec3> {
    let scale = world.voxel_scale.meters();
    for ring in [0.0, 1.0, 2.0, 4.0] {
        for step in 0..if ring == 0.0 { 1 } else { 8 } {
            let (sin, cos) = (step as f32 * std::f32::consts::FRAC_PI_4).sin_cos();
            for lift in [0.0, 1.0, -1.0, 2.0] {
                let feet = center + Vec3::new(cos * ring / scale, lift, sin * ring / scale);
                let floor = (feet - Vec3::Y * 0.05).floor().as_ivec3();
                if standing_bounds(world, player, feet, 0.0, floor, None, &[]).is_some() {
                    return Some(feet);
                }
            }
        }
    }
    None
}

pub(crate) fn portal_landing(world: &mut World, center: Vec3, player: &Player, occupied: &[Bounds]) -> Option<(Vec3, Bounds)> {
    let scale = world.voxel_scale.meters();
    let vertical_steps = (1.0 / scale).floor().max(1.0) as i32;
    for ring in [0.0, 1.0, 1.8, 2.6, 3.4, 4.2] {
        for step in 0..if ring == 0.0 { 1 } else { 16 } {
            let (sin, cos) = (step as f32 * std::f32::consts::TAU / 16.0).sin_cos();
            for lift in std::iter::once(0).chain((1..=vertical_steps).flat_map(|step| [step, -step])) {
                let feet = center + Vec3::new(cos * ring / scale, lift as f32, sin * ring / scale);
                let floor = (feet - Vec3::Y * 0.05).floor().as_ivec3();
                if let Some(bounds) = standing_bounds(world, player, feet, player.crouch_t, floor, None, occupied) {
                    return Some((feet, bounds));
                }
            }
        }
    }
    None
}

/// The world whose spawn area is being warmed, and whether its worker has finished.
static WARM: std::sync::Mutex<Option<(WorldSampleConfig, std::sync::Arc<std::sync::atomic::AtomicBool>)>> =
    std::sync::Mutex::new(None);

/// True once the first spawn-area terrain queries of `cfg` have run on a worker.
/// The first block sample of a new world builds generator caches that take tens of
/// seconds; the frame thread must find them built, so the loading screen stays live.
pub fn warm_ready(cfg: WorldSampleConfig) -> bool {
    use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
    // A poisoned lock or a failed spawn must never hold the player on the loading screen.
    let Ok(mut current) = WARM.lock() else { return true };
    if let Some((_, done)) = current.as_ref().filter(|(warmed, _)| *warmed == cfg) {
        return done.load(Ordering::Acquire);
    }
    let done = Arc::new(AtomicBool::new(false));
    let worker = Arc::clone(&done);
    let spawned = std::thread::Builder::new().name("spawn-warm".into()).spawn(move || {
        // Timed in the session log: the loader waits on this thread after the geology solve.
        let started = std::time::Instant::now();
        crate::perf::session_log::event("spawn-warm", "stage=begin");
        let spawn = super::suggested_spawn(&cfg);
        let pick_ms = started.elapsed().as_secs_f64() * 1000.0;
        if let Some(spawn) = spawn {
            // The reach of the first frame's aim ray and ground probes around the eye.
            let feet = spawn.floor().as_ivec3();
            let reach = cfg.blocks_for_span(5.0).clamp(1, 6);
            for z in -reach..=reach {
                for x in -reach..=reach {
                    let column = engine_worldgen::sample_column(&cfg, feet.x + x, feet.z + z);
                    for y in -reach..=reach + 2 {
                        engine_worldgen::sample_block_in_column(&cfg, feet + IVec3::new(x, y, z), column);
                    }
                }
            }
        }
        let total_ms = started.elapsed().as_secs_f64() * 1000.0;
        crate::perf::session_log::event("spawn-warm", format_args!(
            "stage=done pick_ms={pick_ms:.0} sample_ms={:.0} found={}", total_ms - pick_ms, spawn.is_some()));
        worker.store(true, Ordering::Release);
    });
    if spawned.is_err() {
        return true;
    }
    *current = Some((cfg, done));
    false
}
