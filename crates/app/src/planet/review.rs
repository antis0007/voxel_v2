//! Isolated native flight review through ordinary fixed-step movement.
use crate::{player::{Input, Player}, world::{World, WorldType}};
use glam::{DVec3, Vec2};
use std::sync::{Mutex, OnceLock};

use engine_core::cube_sphere::{Face, atlas};

#[derive(Default)]
struct State {
    ticks: u64,
    phase: u8,
    pending: Option<&'static str>,
    landed: bool,
    orbit_face: Option<Face>,
    departure: Option<Vec2>,
    landing_site: Option<Vec2>,
}
static STATE: Mutex<State> = Mutex::new(State {
    ticks: 0, phase: 0, pending: None, landed: false, orbit_face: None,
    departure: None, landing_site: None,
});

#[derive(Default)]
struct Walk {
    next: usize,
    seconds: f32,
    grounded_steps: usize,
    last_jump: f32,
    pending: Option<String>,
}

static WALK: Mutex<Walk> = Mutex::new(Walk {
    next: 0, seconds: 0.0, grounded_steps: 0, last_jump: 0.0, pending: None,
});

/// Metre coordinates as `x,z;x,z;...`, using the benchmark world and its movement.
fn walk_route() -> &'static [Vec2] {
    static ROUTE: OnceLock<Vec<Vec2>> = OnceLock::new();
    ROUTE.get_or_init(|| {
        std::env::var("VOXEL_PLANET_WALK_REVIEW").ok().and_then(|route| {
            route.split(';').map(|point| {
                let (x, z) = point.split_once(',')?;
                let point = Vec2::new(x.parse().ok()?, z.parse().ok()?);
                point.is_finite().then_some(point)
            }).collect::<Option<Vec<_>>>()
        }).filter(|route| route.len() >= 2).unwrap_or_default()
    })
}

pub fn walking() -> bool { !walk_route().is_empty() }

pub fn install_walk(world: &World, player: &mut Player) -> bool {
    if world.world_type != WorldType::Planet || !walking() { return false; }
    let scale = world.voxel_scale.meters();
    let Some(first) = walk_route().first() else { return false; };
    let start = *first / scale;
    let height = world.terrain_height_at(start.x.floor() as i32, start.y.floor() as i32);
    *player = Player::new();
    player.pos = glam::Vec3::new(start.x, height as f32 + 1.2, start.y);
    player.precise_pos = player.pos.as_dvec3();
    *WALK.lock().unwrap_or_else(|e| e.into_inner()) = Walk { next: 1, last_jump: -1.0, ..Walk::default() };
    eprintln!("[planet-walk] seed={} generator={} route_m={:?}", world.seed, world.generator_version, walk_route());
    true
}

fn walk_input(world: &World, player: &mut Player, input: &mut Input) {
    let Ok(mut walk) = WALK.lock() else { return; };
    if walk.next == 0 { return; }
    input.clear();
    let Some(target) = walk_route().get(walk.next) else { return; };
    let scale = world.voxel_scale.meters();
    let at = Vec2::new(player.pos.x, player.pos.z) * scale;
    let toward = *target - at;
    walk.seconds += crate::simulation::STEP_SECONDS;
    walk.grounded_steps += usize::from(player.on_ground);
    player.yaw = toward.x.atan2(-toward.y);
    player.pitch = -0.10;
    if toward.length() <= 1.3 || walk.seconds >= 25.0 {
        let arrived = toward.length() <= 1.3;
        eprintln!("[planet-walk] leg={} arrived={arrived} distance_left_m={:.2} position_m={:?} grounded_steps={} seconds={:.2} flying={}",
            walk.next, toward.length(), player.pos * scale, walk.grounded_steps, walk.seconds, player.flying);
        walk.pending = Some(format!("walk-{:02}", walk.next));
        walk.next = if arrived { walk.next + 1 } else { walk_route().len() };
        walk.seconds = 0.0;
        walk.grounded_steps = 0;
        walk.last_jump = -1.0;
        return;
    }
    input.forward = true;
    let direction = toward.normalize_or_zero();
    let step = glam::Vec3::new(direction.x, 0.0, direction.y) * (0.9 / scale);
    if player.on_ground && walk.seconds - walk.last_jump >= 0.8
        && world.get((player.pos + step).floor().as_ivec3()).is_solid()
    {
        input.jump = true;
        walk.last_jump = walk.seconds;
    }
}

pub fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| crate::parse_benchmark_config().enabled
        && std::env::var("VOXEL_PLANET_FLIGHT_REVIEW").as_deref() == Ok("1"))
}

fn moon_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("VOXEL_PLANET_MOON_REVIEW").as_deref() == Ok("1"))
}

/// Teleports `height` metres above the moon's sunlit ground, released from any earlier anchor.
fn place(world: &World, player: &mut Player, height: f64, flying: bool) {
    if super::bodies::go(world, player, "moon", height, "day").is_ok() {
        player.flying = flying;
    }
}

fn dry_landing_site(world: &World, chart: DVec3) -> Option<Vec2> {
    let cfg = world.sample_config();
    let scale = cfg.voxel_meters();
    let dry_height = cfg.water_level() + (8.0 / scale).ceil() as i32;
    let direction = atlas::to_body(chart).normalize();
    let frame = atlas::frame(chart);
    // Chart faces can be disconnected in storage even when their shores
    // meet. Search on the body, then convert each candidate to its atlas.
    for radius in [0.0, 128.0, 384.0, 800.0, 1_600.0, 3_200.0, 6_400.0, 12_800.0, 25_600.0] {
        let count = if radius == 0.0 { 1 } else { 24 };
        let (reach, stay) = (radius / atlas::RADIUS_M).sin_cos();
        for i in 0..count {
            let (z, x) = (std::f64::consts::TAU * f64::from(i) / f64::from(count)).sin_cos();
            let tangent = frame.x_axis * x + frame.z_axis * z;
            let projected = atlas::from_body((direction * stay + tangent * reach) * atlas::RADIUS_M);
            let (_, local) = atlas::split(projected);
            if local.x.abs().max(local.z.abs()) > atlas::HALF_M - 64.0 { continue; }
            let site = Vec2::new(projected.x as f32, projected.z as f32);
            // Leave room to brake and keep the final descent clear of shoals.
            if [Vec2::ZERO, Vec2::X, -Vec2::X, Vec2::Y, -Vec2::Y].into_iter().all(|offset| {
                let sample = ((site + offset * 40.0) / scale).floor();
                let height = world.terrain_height_at(sample.x as i32, sample.y as i32);
                height > dry_height && (height as f32) * scale < 850.0
            }) {
                return Some(site);
            }
        }
    }
    None
}

struct BodyPose {
    id: String,
    height_m: f64,
    side: String,
    pitch: f32,
    name: &'static str,
}

/// Poses from `VOXEL_PLANET_BODY_REVIEW`: `id,height_m,side,pitch;...`, captured as `body-NN-id-height-side`.
fn body_poses() -> &'static [BodyPose] {
    static POSES: OnceLock<Vec<BodyPose>> = OnceLock::new();
    POSES.get_or_init(|| {
        let Ok(text) = std::env::var("VOXEL_PLANET_BODY_REVIEW") else { return Vec::new() };
        text.split(';').enumerate().filter_map(|(i, pose)| {
            let mut parts = pose.split(',');
            let (id, height, side, pitch) = (parts.next()?.trim(), parts.next()?.trim(), parts.next()?.trim(), parts.next()?.trim());
            // One leaked label per pose of a review run.
            let name: &'static str = Box::leak(format!("body-{i:02}-{id}-{height}-{side}").into_boxed_str());
            Some(BodyPose { id: id.to_owned(), height_m: height.parse().ok()?, side: side.to_owned(), pitch: pitch.parse().ok()?, name })
        }).collect()
    })
}

/// Stands at each pose for 2.5 s so the upright settles, aims, then captures.
fn body_pose_input(world: &World, player: &mut Player, state: &mut State) {
    let Some(pose) = body_poses().get(usize::from(state.phase)) else { return };
    let settle: u64 = if pose.side == "stay" { 60 } else { 300 };
    match state.ticks {
        // Side `stay` keeps the previous pose's place and only re-aims.
        1 if pose.side != "stay" => {
            if let Err(error) = super::bodies::go(world, player, &pose.id, pose.height_m, &pose.side) {
                eprintln!("[planet-body] {}: {error}", pose.name);
            }
        }
        t if t + 60 == settle || pose.side == "stay" && t < settle => player.pitch = pose.pitch,
        t if t == settle => {
            for body in super::bodies::report(world, player).iter().filter(|b| b.id == pose.id) {
                eprintln!("[planet-body] {} distance_m={:.1} altitude_m={:.2} drawn_as={} anchored={} pitch={:.2}",
                    pose.name, body.distance_m, body.altitude_m, body.drawn_as, body.anchored, player.pitch);
            }
            state.pending = Some(pose.name);
        }
        t if t >= settle + 30 => { state.phase += 1; state.ticks = 0; }
        _ => {}
    }
}

pub fn input(world: &World, player: &mut Player, input: &mut Input) {
    if world.world_type == WorldType::Planet && walking() {
        walk_input(world, player, input);
        return;
    }
    if !enabled() || world.world_type != WorldType::Planet { return; }
    let Ok(mut state) = STATE.lock() else { return; };
    input.clear();
    state.ticks += 1;
    if !body_poses().is_empty() {
        body_pose_input(world, player, &mut state);
        return;
    }
    let scale = world.voxel_scale.meters();
    let chart = player.precise_pos * f64::from(scale);
    let (face, local) = atlas::split(chart);
    let height = local.y;
    player.flight.speed = 64.0;
    player.flight.boost = 4.0;
    match state.phase {
        0 if state.ticks >= 240 && moon_enabled() => { state.phase = 10; state.ticks = 0; }
        10 => {
            place(world, player, 12_000.0, true);
            player.pitch = -1.35;
            if state.ticks >= 120 { state.pending = Some("07-moon-far"); state.phase = 11; state.ticks = 0; }
        }
        11 if state.ticks == 1 => { place(world, player, 600.0, false); player.pitch = -1.2; }
        11 if state.ticks == 420 => state.pending = Some("08-moon-fall"),
        11 if state.ticks == 440 => { place(world, player, 0.0, false); state.phase = 12; state.ticks = 0; }
        12 if state.ticks == 1 => { player.pitch = 0.05; }
        12 if state.ticks == 420 => state.pending = Some("09-moon-surface"),
        12 if state.ticks == 430 => { player.pitch = 0.9; }
        12 if state.ticks == 520 => { state.pending = Some("10-moon-sky"); state.phase = 13; state.ticks = 0; }
        13 => {
            player.pitch = -0.15;
            input.forward = true;
            if state.ticks == 600 { state.pending = Some("11-moon-walk"); state.phase = 14; }
        }
        0 if state.ticks >= 240 && player.on_ground => {
            state.departure = Some(Vec2::new(chart.x as f32, chart.z as f32));
            state.pending = Some("01-ground"); state.phase = 1; state.ticks = 0;
        }
        1 => {
            player.flying = true;
            input.jump = true; input.sprint = true;
            player.pitch = 0.08;
            if height >= 620.0 { state.pending = Some("02-cloud-base"); state.phase = 2; }
        }
        2 => {
            player.flying = true;
            input.jump = true; input.sprint = true; input.alt_down = true;
            player.pitch = -0.10;
            if height >= 850.0 { state.pending = Some("03-in-cloud"); state.phase = 3; }
        }
        3 => {
            input.jump = true; input.sprint = true; input.alt_down = true;
            player.pitch = -0.42;
            if height >= 1_260.0 { state.pending = Some("04-above-cloud"); state.phase = 4; }
        }
        4 => {
            input.jump = true; input.sprint = true;
            if height >= 1_950.0 { state.pending = Some("05-ascent-handoff"); state.phase = 5; }
        }
        5 => {
            input.jump = true;
            input.sprint = player.orbit.is_none();
            player.pitch = -1.25;
            if height >= crate::altitude::ORBIT_M + 2_000.0 {
                input.jump = false; input.sprint = false; input.dash = true;
                state.phase = 6; state.ticks = 0;
            }
        }
        6 => {
            input.dash = true;
            player.yaw = 0.0;
            player.pitch = -1.12;
            if state.ticks >= 240 {
                state.orbit_face = Some(face);
                state.pending = Some("06-orbit"); state.phase = 7;
            }
        }
        7 | 8 => {
            // Check the actual atlas face. Distance covered in a fixed number
            // of ticks is insufficient proof of crossing an edge.
            let speed = player.vel.length() * scale;
            input.right = speed < 4_000.0;
            input.sprint = speed < 2_800.0;
            if state.orbit_face != Some(face) {
                input.right = false; input.sprint = false; input.dash = true;
                state.pending = Some("08-seam-after"); state.phase = 9; state.ticks = 0;
            } else if state.phase == 7 && local.x > atlas::HALF_M - 5_000.0 {
                state.pending = Some("07-seam-before"); state.phase = 8;
            }
        }
        9 => {
            input.dash = true;
            if state.ticks >= 240 { state.phase = 20; }
        }
        20 => {
            input.sneak = true; input.sprint = player.orbit.is_none();
            player.pitch = -0.85;
            if height < 2_000.0 { state.pending = Some("09-descent-handoff"); state.phase = 21; }
        }
        21 => {
            input.sneak = true; input.sprint = true; input.alt_down = true;
            player.pitch = -0.36;
            if height < 920.0 {
                state.pending = Some("10-descent-cloud");
                let origin = Vec2::new(player.pos.x, player.pos.z) * scale;
                state.landing_site = dry_landing_site(world, chart).or(state.departure);
                eprintln!("[planet-flight] landing target_m={:?} from={origin:?}", state.landing_site);
                state.phase = 22;
            }
        }
        22 => {
            let here = atlas::to_body(chart).normalize();
            let there = state.landing_site.map_or(here, |site| {
                atlas::to_body(DVec3::new(f64::from(site.x), 0.0, f64::from(site.y))).normalize()
            });
            let distance = here.distance(there) * atlas::RADIUS_M;
            if distance > 20.0 {
                let local = atlas::frame(chart).transpose() * (there - here);
                player.flight.camera_direction = false;
                player.yaw = local.x.atan2(-local.z) as f32;
                input.forward = true;
                input.sprint = true;
                input.alt_down = distance < 400.0;
            } else {
                state.phase = 26;
            }
        }
        26 => {
            input.sneak = true; input.sprint = true;
            player.pitch = -0.58;
            if height < 250.0 {
                let ground = world.terrain_height_at(player.pos.x.floor() as i32, player.pos.z.floor() as i32);
                if height < f64::from(ground as f32 * scale + 18.0) {
                    player.flying = false;
                    state.phase = 23;
                }
            }
        }
        23 if player.on_ground => {
            state.landed = true; state.phase = 24; state.ticks = 0;
        }
        24 if state.ticks >= 240 => {
            player.pitch = -0.08;
            state.pending = Some("11-landed"); state.phase = 25;
        }
        _ => {}
    }
}

pub fn capture(world: &World, player: &Player) -> Option<std::path::PathBuf> {
    if world.world_type == WorldType::Planet && walking() {
        let name = WALK.lock().ok()?.pending.take()?;
        let root = std::path::PathBuf::from(std::env::var_os("VOXEL_CAPTURE_DIR")?);
        return Some(root.join(format!("{name}.png")));
    }
    if !enabled() { return None; }
    let Ok(mut state) = STATE.lock() else { return None; };
    static FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if FRAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % 600 == 0 {
        eprintln!("[planet-flight] phase={} ticks={} anchored={} ground={}", state.phase, state.ticks, player.anchor.is_some(), player.on_ground);
    }
    let name = state.pending.take()?;
    let root = std::path::PathBuf::from(std::env::var_os("VOXEL_CAPTURE_DIR")?);
    let (face, local) = engine_core::cube_sphere::atlas::split(player.precise_pos * world.voxel_scale.meters() as f64);
    eprintln!("[planet-flight] stage={name} face={face:?} altitude_m={:.3} position={:?} grounded={} landed={} anchor={:?}",
        local.y, player.precise_pos, player.on_ground, state.landed, player.anchor.map(|a| a.pos));
    Some(root.join(format!("{name}.png")))
}
