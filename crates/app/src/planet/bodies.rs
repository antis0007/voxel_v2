//! Foreign bodies as the dev tools see them: where each one is, and a way to stand on it.
use super::influence::{self, Frame};
use super::{ground_mesh, rails};
use engine_space::{BodyId, BodyKind};
use glam::DVec3;

/// One body of the star system relative to the player.
pub struct Report {
    pub id: String,
    pub kind: &'static str,
    pub radius_m: f64,
    pub soi_m: Option<f64>,
    pub surface_gravity: f64,
    /// Eye to the body's centre.
    pub distance_m: f64,
    /// Eye (feet when anchored) above the ground under it; bodies without a surface report the mean radius.
    pub altitude_m: f64,
    /// What stands for the body on screen: `mesh`, `fading` or `sky disc`.
    pub drawn_as: &'static str,
    pub anchored: bool,
}

fn kind_name(kind: &BodyKind) -> &'static str {
    match kind {
        BodyKind::Star { .. } => "star",
        BodyKind::Planet => "planet",
        BodyKind::Moon => "moon",
        BodyKind::GasGiant => "gas giant",
        BodyKind::Barycenter => "barycenter",
    }
}

fn landable(kind: &BodyKind) -> bool {
    matches!(kind, BodyKind::Moon | BodyKind::Planet)
}

/// Every body except home, nearest first. Empty outside Planet worlds.
pub fn report(world: &crate::world::World, player: &crate::player::Player) -> Vec<Report> {
    let Some(system) = influence::system() else { return Vec::new() };
    let Some(home) = system.id("home") else { return Vec::new() };
    // Home body and terrain sphere must stay one radius (atlas value is authoritative).
    debug_assert!(
        (system.radius(home) - engine_core::cube_sphere::atlas::RADIUS_M).abs() < 0.5,
        "home radius in star_systems.ron drifted from cube_sphere::atlas::RADIUS_M"
    );
    let tick = world.orbital.planet_tick;
    let eye = player.precise_eye(world.voxel_scale) * f64::from(world.voxel_scale.meters());
    let mut rows: Vec<Report> = system
        .bodies()
        .filter_map(|b| {
            // An anchored player's chart position lags this frame's tick; the anchor is exact.
            let local = match player.anchor.filter(|a| a.body == b) {
                Some(anchor) => anchor.pos,
                None => Frame::for_world(world, b, tick)?.to_body(eye),
            };
            let distance_m = local.length();
            let soi_m = system.soi(b);
            let radii = soi_m.map_or(f64::INFINITY, |soi| distance_m / soi);
            let drawn_as = match (landable(system.kind(b)), radii) {
                (true, r) if r < ground_mesh::MESH_FULL_SOI => "mesh",
                (true, r) if r < ground_mesh::MESH_RANGE_SOI => "fading",
                _ => "sky disc",
            };
            Some(Report {
                id: system.name(b).to_owned(),
                kind: kind_name(system.kind(b)),
                radius_m: system.radius(b),
                soi_m,
                surface_gravity: system.surface_gravity(b),
                distance_m,
                altitude_m: distance_m - influence::ground_radius(world.seed, b, local.normalize_or(DVec3::Y)),
                drawn_as,
                anchored: player.anchor.is_some_and(|a| a.body == b),
            })
        })
        .collect();
    rows.sort_by(|a, b| a.distance_m.total_cmp(&b.distance_m));
    // Home first so index 0 is always the planet underfoot.
    if let Some(i) = rows.iter().position(|r| r.id == system.name(home)) {
        let row = rows.remove(i);
        rows.insert(0, row);
    }
    rows
}

/// Static body table from the star system file, home first; needs no Planet world.
pub fn table() -> Vec<Report> {
    let Some(system) = influence::system() else { return Vec::new() };
    let mut rows: Vec<Report> = system
        .bodies()
        .map(|b| Report {
            id: system.name(b).to_owned(),
            kind: kind_name(system.kind(b)),
            radius_m: system.radius(b),
            soi_m: system.soi(b),
            surface_gravity: system.surface_gravity(b),
            distance_m: 0.0,
            altitude_m: 0.0,
            drawn_as: "chart",
            anchored: false,
        })
        .collect();
    if let Some(i) = system.id("home").and_then(|h| rows.iter().position(|r| r.id == system.name(h))) {
        let row = rows.remove(i);
        rows.insert(0, row);
    }
    rows
}

/// Unit direction in body axes for a named side: `day` (sun 20 degrees up),
/// `noon`, `night`, `far` (away from home) or `near` (facing home).
fn side_dir(body: BodyId, tick: u64, side: &str) -> Result<DVec3, String> {
    let system = influence::system().ok_or("No star system")?;
    let (home, star) = (system.id("home").ok_or("No home body")?, system.id("star").ok_or("No star")?);
    let (at, home_at, star_at) = rails::with_snapshot(system, tick, |s| (s.position(body), s.position(home), s.position(star)));
    let to_body = system.orientation(body, tick).inverse();
    let sun = (to_body * (star_at - at)).normalize_or(DVec3::X);
    let away = (to_body * (at - home_at)).normalize_or(DVec3::Y);
    let across = sun.cross(away).cross(sun).normalize_or(sun.any_orthonormal_vector());
    let (sin, cos) = 70f64.to_radians().sin_cos();
    match side {
        "day" => Ok(sun * cos + across * sin),
        "noon" => Ok(sun),
        "night" => Ok(-sun),
        "far" => Ok(away),
        "near" => Ok(-away),
        other => Err(format!("side: expected day, noon, night, far or near, got {other}")),
    }
}

/// Puts the player `height_m` above the ground of body `id` along body-axes direction `dir`, flying and unanchored.
pub fn place(world: &crate::world::World, player: &mut crate::player::Player, id: &str, dir: DVec3, height_m: f64) -> Result<(), String> {
    let system = influence::system().ok_or("No star system")?;
    let body = system.id(id).ok_or_else(|| format!("No body named {id}"))?;
    let tick = world.orbital.planet_tick;
    let frame = Frame::for_world(world, body, tick).ok_or("Bodies are reachable from Planet worlds only")?;
    let dir = dir.normalize_or(DVec3::Y);
    let point = frame.to_atlas(dir * (influence::ground_radius(world.seed, body, dir) + height_m));
    if !point.is_finite() {
        return Err("That point has no chart position".into());
    }
    // Leave every frame state, or open space or orbit carries on from its own pose.
    player.anchor = None;
    player.void = None;
    player.orbit = None;
    player.precise_pos = point / f64::from(world.voxel_scale.meters());
    player.pos = player.precise_pos.as_vec3();
    player.vel = glam::Vec3::ZERO;
    player.flying = true;
    Ok(())
}

/// Puts the player `height_m` above the ground of body `id`, released from any earlier anchor.
pub fn go(world: &crate::world::World, player: &mut crate::player::Player, id: &str, height_m: f64, side: &str) -> Result<(), String> {
    let system = influence::system().ok_or("No star system")?;
    let body = system.id(id).ok_or_else(|| format!("No body named {id}"))?;
    if !landable(system.kind(body)) || system.id("home") == Some(body) {
        return Err(format!("{id} has no foreign ground to stand on"));
    }
    let tick = world.orbital.planet_tick;
    let frame = Frame::for_world(world, body, tick).ok_or("Bodies are reachable from Planet worlds only")?;
    let dir = side_dir(body, tick, side)?;
    let point = frame.to_atlas(dir * (influence::ground_radius(world.seed, body, dir) + height_m));
    if !point.is_finite() {
        return Err("That point has no chart position".into());
    }
    // Leave every frame state, or open space or orbit carries on from its own pose.
    player.anchor = None;
    player.void = None;
    player.orbit = None;
    player.precise_pos = point / f64::from(world.voxel_scale.meters());
    player.pos = player.precise_pos.as_vec3();
    player.vel = glam::Vec3::ZERO;
    player.flying = height_m > 2.0;
    Ok(())
}
