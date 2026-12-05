//! Bounded grazing herds with saved identities, health and metre-space bodies.
use super::{Adventure, Enemy, World, bestiary, free, habitat, navigation};
use crate::world::{BlockId, WorldType, chunk_coord_from_world_block};
use engine_voxel::RealmKind;
use glam::{IVec3, Quat, Vec3};
use std::collections::BTreeMap;
mod arrival;
mod husbandry;
#[cfg(test)]
mod husbandry_tests;
mod model;
mod cave;
mod persistence;
#[cfg(test)]
mod tests;
pub(crate) mod vehicle;
pub(crate) use husbandry::{Herd, feed, name as creature_name, service as husbandry, shear, vial};
pub(super) use husbandry::{fall, fall_looting};
pub(super) const SHEEP: u32 = 16;
pub(super) const GOAT: u32 = 17;
const SALAMANDER: u32 = 42;
const ACTIVE_LIMIT: usize = 16;
const RECORD_LIMIT: usize = 4096;
const PATCH_METERS: f32 = 48.0;
const POCKET_PATCH_METERS: f32 = 20.0;
const CAVE_PATCH_METERS: f32 = 16.0;

/// Spawn limits from `assets/wildlife_spawn.ron`; used only when the world
/// rule `wildlife_spawn_data` is on. Missing fields keep today's numbers.
#[derive(Clone, Copy, serde::Deserialize)]
#[serde(default)]
pub(super) struct SpawnLimits {
    active_limit: usize,
    record_limit: usize,
    patch_meters: f32,
    pocket_patch_meters: f32,
    cave_patch_meters: f32,
    slots_per_patch: u32,
}
impl Default for SpawnLimits {
    fn default() -> Self {
        Self { active_limit: ACTIVE_LIMIT, record_limit: RECORD_LIMIT, patch_meters: PATCH_METERS,
            pocket_patch_meters: POCKET_PATCH_METERS, cave_patch_meters: CAVE_PATCH_METERS, slots_per_patch: 2 }
    }
}
fn limits(world: &World) -> SpawnLimits {
    static DATA: std::sync::LazyLock<SpawnLimits> = std::sync::LazyLock::new(|| {
        ron::from_str(include_str!("../../../../../assets/wildlife_spawn.ron")).unwrap_or_default()
    });
    if world.rules.systems.enabled("wildlife_spawn_data") { *DATA } else { SpawnLimits::default() }
}
type Id = (i32, i32, u32);

#[derive(Clone, Debug)]
#[cfg_attr(feature = "multiplayer", derive(serde::Serialize, serde::Deserialize))]
struct Resident {
    kind: u32,
    home: Vec3,
    pos: Vec3,
    health: f32,
    yaw: f32,
}
#[derive(Default)]
#[cfg_attr(feature = "multiplayer", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct State {
    residents: BTreeMap<Id, Resident>,
    /// Persisted in the farming sidecar, not the save body.
    pub(crate) herd: Herd,
    /// Passive-creature suppression emitters: (centre block, radius blocks).
    /// Runtime only; removing an entry restores ordinary spawning.
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub(crate) suppression: Vec<([i32; 3], u32)>,
    /// Runtime only: fixed-step clock (120 per spawn pass) and regrowth ready ticks.
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    clock: u64,
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    regrow: std::collections::HashMap<Id, u64>,
}
impl State {
    /// True when `p` is inside any declared zone (integer squared distance; edge inclusive).
    pub(crate) fn suppressed(&self, p: Vec3) -> bool {
        self.suppression.iter().any(|&(c, r)| {
            let d = p.as_ivec3() - IVec3::from(c);
            (d.x as i64).pow(2) + (d.y as i64).pow(2) + (d.z as i64).pow(2) <= (r as i64).pow(2)
        })
    }
}
pub(crate) fn passive(kind: u32) -> bool {
    matches!(kind, SHEEP | GOAT | SALAMANDER | vehicle::BOAT) || super::fauna::is_kind(kind) || vehicle::is_villager(kind)
}
/// A neutral brawler resident that turns on whoever hurts it.
pub(super) fn fights_back(kind: u32) -> bool {
    passive(kind) && bestiary::species(kind).is_some_and(|s| s.neutral && s.brawler)
}
fn id(e: &Enemy) -> Id { (e.site.x, e.site.y, e.slot) }
impl Resident {
    fn actor(&self, id: Id) -> Enemy {
        let mut e = Enemy::new(IVec3::new(id.0, id.1, 6), id.2, self.kind, self.pos, 0);
        e.home = self.home;
        e.health = self.health;
        e.yaw = self.yaw;
        e
    }
}
impl State {
    pub(super) fn remember(&mut self, enemies: &[Enemy]) {
        for e in enemies.iter().filter(|e| passive(e.kind)) {
            if let Some(r) = self.residents.get_mut(&id(e)) {
                r.pos = e.pos;
                r.health = if e.pos.y <= -256.0 { 0.0 } else { e.health.max(0.0) };
                r.yaw = e.yaw;
            }
        }
    }
}

fn candidate(seed: u32, x: i32, z: i32, slot: u32, patch: f32) -> (u32, Vec3) {
    let h = engine_core::hash::hash_u32(seed ^ (x as u32).wrapping_mul(0x9e3779b9)
        ^ (z as u32).wrapping_mul(0x85ebca6b));
    let fraction = patch / PATCH_METERS;
    let ox = (10.0 + (h & 255) as f32 / 255.0 * 24.0) * fraction;
    let oz = (10.0 + ((h >> 8) & 255) as f32 / 255.0 * 24.0) * fraction;
    let p = Vec3::new(x as f32 * patch + ox + slot as f32 * 2.0, 0.0, z as f32 * patch + oz);
    (h, p)
}

impl State {
    /// Number of dead residents waiting on a regrowth timer (read-only).
    pub(crate) fn regrow_len(&self) -> usize { self.regrow.len() }
}

pub(super) fn spawn(a: &mut Adventure, world: &World, feet: Vec3) {
    a.wildlife.remember(&a.enemies);
    a.wildlife.clock += 120;
    if world.rules.systems.enabled("wildlife_regrowth") {
        let now = a.wildlife.clock;
        let seed = world.seed as u32;
        let State { residents, regrow, .. } = &mut a.wildlife;
        for (&key, r) in residents.iter_mut() {
            if r.health > 0.0 { continue; }
            let h = engine_core::hash::hash_u32(seed ^ (key.0 as u32).wrapping_mul(0x9e3779b9)
                ^ (key.1 as u32).wrapping_mul(0x85ebca6b) ^ key.2.wrapping_mul(0xc2b2ae35));
            let ready = *regrow.entry(key).or_insert(now + 6000 + (h % 3000) as u64);
            if now >= ready {
                r.health = super::enemy_health(r.kind);
                r.pos = r.home;
                regrow.remove(&key);
            }
        }
    }
    let zones = world.rules.systems.enabled("automation") && !a.wildlife.suppression.is_empty();
    a.enemies.retain(|e| !(zones && passive(e.kind) && a.wildlife.suppressed(e.pos)));
    let lim = limits(world);
    let mut count = a.enemies.iter().filter(|e| passive(e.kind)).count();
    for (&key, r) in &a.wildlife.residents {
        if count >= lim.active_limit { break; }
        if (zones && a.wildlife.suppression.iter().any(|&(c, rad)| (r.pos.as_ivec3() - IVec3::from(c)).as_i64vec3().length_squared() <= (rad as i64).pow(2)))
            || r.health <= 0.0 || r.pos.distance_squared(feet) > 75.0 * 75.0
            || a.enemies.iter().any(|e| passive(e.kind) && id(e) == key) { continue; }
        if cave::loaded(world,r.pos) && free(world, r.pos, r.kind) {
            a.enemies.push(r.actor(key));
            count += 1;
        }
    }
    cave::spawn(a, world, feet, &mut count);
    let cfg = world.sample_config();
    let cavern = matches!(world.world_type, WorldType::Realm(RealmKind::Lightless | RealmKind::Gilded));
    let pocket_surface = matches!(world.world_type, WorldType::Realm(RealmKind::Highfold | RealmKind::Gloaming));
    let patch = if cavern { lim.cave_patch_meters }
        else if pocket_surface || cfg.hell_ecology() { lim.pocket_patch_meters }
        else { lim.patch_meters };
    // Cliffs, trunks and underground walls can occupy the seeded point.
    // Keep its stable resident ID and try the nearby habitat before giving up.
    let offsets: &[(f32, f32)] = if cavern || pocket_surface || cfg.hell_ecology() {
        &[(0.0, 0.0), (3.0, 0.0), (0.0, 3.0), (-3.0, -3.0)]
    } else {
        &[(0.0, 0.0)]
    };
    let cx = (feet.x / patch).floor() as i32;
    let cz = (feet.z / patch).floor() as i32;
    for z in cz-1..=cz+1 { for x in cx-1..=cx+1 { for slot in 0..lim.slots_per_patch {
        if count >= lim.active_limit || a.wildlife.residents.len() >= lim.record_limit { return; }
        let key = (x, z, slot);
        if a.wildlife.residents.contains_key(&key) { continue; }
        let (roll, anchor) = candidate(world.seed, x, z, slot, patch);
        let Some((kind, p)) = offsets.iter().find_map(|&(dx, dz)| {
            let p = anchor + Vec3::new(dx, 0.0, dz);
            let (kind, p) = resident_candidate(world, feet, p, roll, cavern, pocket_surface)?;
            if zones && a.wildlife.suppressed(p) { return None; }
            a.enemies.iter().all(|e| !passive(e.kind) || e.home.distance_squared(p) >= 1.25 * 1.25)
                .then_some((kind, p))
        }) else { continue; };
        let r = Resident { kind, home: p, pos: p, health: super::enemy_health(kind), yaw: 0.0 };
        a.enemies.push(r.actor(key));
        a.wildlife.residents.insert(key, r);
        count += 1;
    }}}
}

fn resident_candidate(
    world: &World, feet: Vec3, mut p: Vec3, roll: u32, cavern: bool, pocket_surface: bool,
) -> Option<(u32, Vec3)> {
    let horizontal = Vec3::new(feet.x, 0.0, feet.z).distance_squared(p);
    if !(12.0*12.0..=68.0*68.0).contains(&horizontal) { return None; }
    let scale = world.voxel_scale.meters();
    let cfg = world.sample_config();
    let cell = (p / scale).floor().as_ivec3();
    let lower = ((feet.y - 24.0) / scale).floor() as i32 - 2;
    let upper = ((feet.y + 24.0) / scale).floor() as i32;
    let mut chunk = chunk_coord_from_world_block(cell.with_y(lower));
    let top_chunk = chunk_coord_from_world_block(cell.with_y(upper)).y;
    // A candidate needs resident footing within the existing vertical
    // spawn range. Check that before asking worldgen for the column.
    if !(chunk.y..=top_chunk).any(|y| {
        chunk.y = y;
        world.chunks.contains_key(&chunk)
    }) { return None; }
    let ground = if cavern {
        cavern_floor(world, cell, feet.y)?
    } else {
        let surface = world.terrain_height_at(cell.x, cell.z);
        // Open-sky pocket columns report the rounded surface plane.
        // The solid terrain cell is the one immediately below it.
        surface - i32::from(pocket_surface)
    };
    p.x = (cell.x as f32 + 0.5) * scale;
    p.z = (cell.z as f32 + 0.5) * scale;
    p.y = (ground + 1) as f32 * scale + 0.02;
    let ground_cell = cell.with_y(ground);
    if (p.y - feet.y).abs() > 24.0 || !cave::loaded(world,p) { return None; }
    let substrate = world.resident_block(ground_cell)?;
    use BlockId as B;
    if matches!(world.resident_block(ground_cell + IVec3::Y)?, B::Water | B::Lava) { return None; }
    let suitable = match world.world_type {
        WorldType::Nether => match engine_worldgen::nether::biome(&cfg, p.x, p.z) {
            Some(engine_worldgen::nether::Biome::FungalHollows) =>
                matches!(substrate, B::FungalSoil | B::Hellstone),
            Some(engine_worldgen::nether::Biome::AshBarrens | engine_worldgen::nether::Biome::BasaltScarps) =>
                matches!(substrate, B::Ash | B::Hellstone | B::Basalt),
            Some(engine_worldgen::nether::Biome::CinderRifts) =>
                matches!(substrate, B::Hellstone | B::Basalt),
            None => cfg.hell_ecology() && matches!(substrate, B::Basalt | B::Hellstone),
        },
        WorldType::Realm(RealmKind::Gloaming) =>
            matches!(substrate, B::GloamingMoss | B::GroveMoss | B::Mud),
        WorldType::Realm(RealmKind::Highfold) =>
            matches!(substrate, B::Grass | B::GroveMoss | B::SnowGrass | B::Limestone),
        WorldType::Realm(RealmKind::Lightless | RealmKind::Gilded) => true,
        _ => matches!(substrate, B::Grass | B::SnowGrass | B::GroveMoss | B::FungalSoil
            | B::Mud | B::Clay | B::Sand | B::Sandstone | B::Basalt | B::Limestone),
    };
    if !suitable { return None; }
    let kind = if cavern {
        SALAMANDER
    } else {
        let ctx = habitat::Context::at(world, cell.with_y(ground + 1), false, false);
        let grazer = |k: u32| passive(k) && bestiary::species(k).is_some_and(|s| s.role == bestiary::Role::Grazer);
        habitat::pick(&ctx, roll >> 17, grazer)?
    };
    (free(world, p, kind) && supported(world, p, 0.2)).then_some((kind, p))
}

/// Find a local walking floor in resident chunks. The terrain column here
/// describes the cave roof, so sample near the player's current elevation.
fn cavern_floor(world: &World, column: IVec3, feet_y: f32) -> Option<i32> {
    use BlockId as B;
    let scale = world.voxel_scale.meters();
    let start = (feet_y / scale).floor() as i32 - 1;
    let span = (4.0 / scale).ceil() as i32;
    for dy in (0..=span).flat_map(|dy| [dy, -dy]).skip(1) {
        let floor = column.with_y(start + dy);
        let head = floor + IVec3::Y;
        if ![floor, head].into_iter().all(|cell|
            world.chunks.contains_key(&chunk_coord_from_world_block(cell))) { continue; }
        let floor_material = match world.world_type {
            WorldType::Realm(RealmKind::Lightless) => matches!(world.get(floor), B::LightlessStone | B::FoxfireMoss),
            _ => matches!(world.get(floor), B::OchreSandstone | B::CarvedSandstone
                | B::StarTile | B::LapisBrick | B::InlaidMarble),
        };
        if floor_material && world.get(head) == B::Air { return Some(floor.y); }
    }
    None
}

fn supported(world: &World, p: Vec3, depth: f32) -> bool {
    let s = world.voxel_scale.meters();
    for (x,z) in [(0.0,0.0),(-0.35,-0.35),(0.35,0.35),(-0.35,0.35),(0.35,-0.35)] {
        let mut found = false;
        let steps = (depth / s).ceil().max(1.0) as usize;
        for i in 0..=steps {
            let probe = (0.1 + i as f32 * s).min(depth);
            let cell = ((p + Vec3::new(x, -probe, z)) / s).floor().as_ivec3();
            if matches!(world.get(cell), BlockId::Water | BlockId::Lava) { return false; }
            if world.solid(cell) {
                let point=(p+Vec3::new(x,-probe,z))/s;
                if engine_content::fittings::state(world.get(cell)).is_some()
                    && !engine_content::fittings::boxes(world.get(cell),cell,s).iter()
                        .any(|&(a,b)|point.cmpge(a).all() && point.cmple(b).all()) { continue; }
                found=true; break;
            }
        }
        if !found { return false; }
    }
    true
}

fn resident_footing(world: &World, p: Vec3, kind: u32, depth: f32) -> bool {
    let s = world.voxel_scale.meters();
    let (lo,hi)=super::body_bounds(p,kind,s);
    let centre=p/s;
    // Collision and support must share a footprint. Inset probes leave a
    // gap where the body hits a step before its leading foot can reach it.
    [(centre.x,centre.z),(lo.x,lo.z),(hi.x,hi.z),(lo.x,hi.z),(hi.x,lo.z)]
        .into_iter().any(|(x,z)| {
            (0..=(depth/s).ceil() as usize).any(|i| {
                let probe=(0.1+i as f32*s).min(depth);
                let point=Vec3::new(x,(p.y-probe)/s,z);
                let cell=point.floor().as_ivec3();
                world.solid(cell) && (engine_content::fittings::state(world.get(cell)).is_none()
                    || engine_content::fittings::boxes(world.get(cell),cell,s).iter()
                        .any(|&(a,b)|point.cmpge(a).all() && point.cmple(b).all()))
            })
        })
}

#[derive(serde::Deserialize, Default)]
struct Considerations {
    hazards: Vec<String>,
    food: Vec<String>,
    #[serde(default)]
    species_food: std::collections::HashMap<String, Vec<String>>,
    #[serde(default)]
    biome_food: std::collections::HashMap<String, Vec<String>>,
    #[serde(default)]
    biome_hazards: std::collections::HashMap<String, Vec<String>>,
    #[serde(default)]
    species_hazards: std::collections::HashMap<String, Vec<String>>,
    /// Sight senses: per-species alert radius in metres (default 4).
    #[serde(default)]
    species_sight: std::collections::HashMap<String, f32>,
    /// Hearing senses: per-species radius in metres (default 0 = deaf).
    #[serde(default)]
    species_hearing: std::collections::HashMap<String, f32>,
}

fn alert_radius(world: &World, kind: u32) -> f32 {
    let hear = if world.rules.systems.enabled("wildlife") {
        bestiary::species(kind).and_then(|s| CONSIDERATIONS.species_hearing.get(s.name)).copied().unwrap_or(0.0)
    } else { 0.0 };
    sight_radius(world, kind).max(hear)
}

/// (hearing, sight, alert) radii in metres for a kind; hearing is 0 when the wildlife system is off.
pub(crate) fn senses(world: &World, kind: u32) -> (f32, f32, f32) {
    let hear = if world.rules.systems.enabled("wildlife") {
        bestiary::species(kind).and_then(|s| CONSIDERATIONS.species_hearing.get(s.name)).copied().unwrap_or(0.0)
    } else { 0.0 };
    let sight = sight_radius(world, kind);
    (hear, sight, sight.max(hear))
}

fn sight_radius(world: &World, kind: u32) -> f32 {
    if !world.rules.systems.enabled("wildlife") { return 4.0; }
    bestiary::species(kind).and_then(|s| CONSIDERATIONS.species_sight.get(s.name)).copied().unwrap_or(4.0)
}

static CONSIDERATIONS: std::sync::LazyLock<Considerations> = std::sync::LazyLock::new(|| {
    ron::from_str(include_str!("../../../../../assets/wildlife_considerations.ron")).unwrap_or_default()
});

/// Utility consideration: grazers prefer wander targets standing on food.
fn food_at(world: &World, p: Vec3, kind: u32) -> bool {
    let name = format!("{:?}", world.get(p.floor().as_ivec3() - IVec3::Y));
    let c = p.floor().as_ivec3();
    let biome_list = (!CONSIDERATIONS.biome_food.is_empty()).then(|| {
        let b = engine_worldgen::landscape::sample(&world.sample_config(), c.x, c.z).biome;
        CONSIDERATIONS.biome_food.get(&format!("{b:?}"))
    }).flatten();
    let list = bestiary::species(kind)
        .and_then(|s| CONSIDERATIONS.species_food.get(s.name))
        .or(biome_list)
        .unwrap_or(&CONSIDERATIONS.food);
    list.iter().any(|f| *f == name)
}

/// Utility consideration: fauna never pick wander targets on listed hazards.
fn hazard_at(world: &World, p: Vec3, kind: u32) -> bool {
    let species = bestiary::species(kind).and_then(|s| CONSIDERATIONS.species_hazards.get(s.name));
    let c = p.floor().as_ivec3();
    let local = (!CONSIDERATIONS.biome_hazards.is_empty()).then(|| {
        let b = engine_worldgen::landscape::sample(&world.sample_config(), c.x, c.z).biome;
        CONSIDERATIONS.biome_hazards.get(&format!("{b:?}"))
    }).flatten();
    [c, c - IVec3::Y].into_iter().any(|cell| {
        let name = format!("{:?}", world.get(cell));
        CONSIDERATIONS.hazards.iter().any(|h| *h == name)
            || species.is_some_and(|l| l.iter().any(|h| *h == name))
            || local.is_some_and(|l| l.iter().any(|h| *h == name))
    })
}

pub(super) fn tick(e: &mut Enemy, world: &World, feet: Vec3, time: f32, dt: f32, guard_goal: Option<Vec3>, navigation_budget: &mut usize) {
    if vehicle::tick(e, world, dt) { return; }
    if !cave::loaded(world,e.pos) { e.gait=0.0; return; }
    e.visible = false;
    e.tell = 0.0;
    e.slow = (e.slow - dt).max(0.0);
    let guarding = vehicle::villager_id(e).is_some_and(|id| world.travel.guard_posts.contains_key(&id));
    let danger = !guarding && ((feet.distance_squared(e.pos) < alert_radius(world, e.kind).powi(2)
        && !vehicle::is_villager(e.kind)
        && !bestiary::species(e.kind).is_some_and(|s| s.neutral)) || e.flash > 0.0);
    e.alert = if danger { 4.0 } else { (e.alert - dt).max(0.0) };
    let phase = time + (engine_core::hash::hash_u32(e.site.x as u32 ^ e.site.y as u32) % 100) as f32;
    let resident = vehicle::villager_id(e);
    let retreat = resident.is_some() && e.alert > 0.0;
    let daily_goal = if retreat { Some(e.home) } else { guard_goal.or_else(|| vehicle::daily_goal(world, e, feet)) };
    let route_speed = resident.filter(|_| !retreat)
        .and_then(|id| crate::world::farming::jobs::route_speed_multiplier(world, id));
    let job_route = route_speed.is_some();
    let stop = if job_route {
        0.08
    } else { 0.35 };
    let grazing = (e.alert <= 0.0 || retreat) && daily_goal.map_or(phase.rem_euclid(14.0) < 7.0,
        |goal| ((goal-e.pos)*Vec3::new(1.0,0.0,1.0)).length_squared() < stop * stop);
    let goal = if e.alert > 0.0 && !retreat {
        e.pos + (e.pos - feet).normalize_or_zero() * 6.0
    } else if let Some(goal) = daily_goal {
        goal
    } else {
        let angle = (phase / 14.0).floor() * 2.4 + e.slot as f32 * 0.5;
        e.home + Vec3::new(angle.cos(), 0.0, angle.sin()) * if e.kind == SALAMANDER { 2.0 } else { 5.0 }
    };
    let goal = if resident.is_none() && daily_goal.is_none() && e.alert <= 0.0 && passive(e.kind)
        && world.rules.systems.enabled("wildlife")
        && hazard_at(world, goal, e.kind) { e.home } else { goal };
    let goal = if resident.is_none() && daily_goal.is_none() && e.alert <= 0.0 && passive(e.kind)
        && world.rules.systems.enabled("wildlife")
        && !food_at(world, goal, e.kind)
    {
        let angle = (phase / 14.0).floor() * 2.4 + e.slot as f32 * 0.5;
        (1..4).map(|k| {
            let a = angle + k as f32 * 1.6;
            e.home + Vec3::new(a.cos(), 0.0, a.sin()) * 5.0
        }).find(|&c| food_at(world, c, e.kind) && !hazard_at(world, c, e.kind)).unwrap_or(goal)
    } else { goal };
    let up = if e.up.length_squared() > 0.5 { e.up.normalize() } else { Vec3::Y };
    let heading = if let Some(id) = resident
        && !grazing && !job_route && up.dot(Vec3::Y) > 0.999
        && e.pos.distance_squared(goal) <= 18.0 * 18.0
    {
        e.navigation.heading(world, e.pos, goal, e.kind, dt, id, navigation_budget)
    } else if up.dot(Vec3::Y) > 0.999 {
        ((goal - e.pos) * Vec3::new(1.0, 0.0, 1.0)).normalize_or_zero()
    } else {
        let raw = goal - e.pos;
        (raw - up * raw.dot(up)).normalize_or_zero()
    };
    let speed = bestiary::species(e.kind).map_or(1.0, |s| s.speed)
        * route_speed.unwrap_or(1.0)
        * if e.alert > 0.0 { 2.6 } else { 1.0 }
        * if e.slow > 0.0 { 0.4 } else { 1.0 };
    // Unassigned grazers can reach a wander target before their walking window
    // ends. Stop at it instead of overshooting and reversing every fixed step.
    // Resident routes, guard goals and escape movement retain their own policy.
    let step = speed * dt.min(0.1);
    let distance = if resident.is_none() && daily_goal.is_none() && e.alert <= 0.0 {
        let delta = goal - e.pos;
        let remaining = (delta - up * delta.dot(up)).length();
        arrival::step(step, remaining, stop)
    } else { step };
    let before = e.pos;
    if !grazing && e.stagger <= 0.0 && distance > 0.0 {
        let steps = (distance / 0.12).ceil().max(1.0) as usize;
        for _ in 0..steps {
            let mut advanced = false;
            for turn in [0.0, 0.7, -0.7, 1.3, -1.3] {
                let turn_q = if up.dot(Vec3::Y) > 0.999 { Quat::from_rotation_y(turn) } else { Quat::from_axis_angle(up, turn) };
                let q = e.pos + turn_q * heading * distance / steps as f32;
                let fits = if up.dot(Vec3::Y) > 0.999 {
                    free(world, q, e.kind) && (if vehicle::is_villager(e.kind) {
                        resident_footing(world,q,e.kind,1.1)
                    } else {supported(world, q, 1.1)})
                } else {
                    navigation::clear(world, q, e.kind, up) && navigation::on_floor(world, q, up)
                };
                if fits {
                    e.pos = q;
                    advanced = true;
                    break;
                }
                // One-metre terrain steps remain walkable at every voxel scale.
                for lift in [0.25, 0.5, 0.75, 1.0] {
                    let raised = q + up * lift;
                    let stepped = if up.dot(Vec3::Y) > 0.999 {
                        (if vehicle::is_villager(e.kind) { resident_footing(world, raised, e.kind, 0.2) }
                            else { supported(world, raised, 0.2) }) && free(world, raised, e.kind)
                            && (1..=4).all(|i| free(world, e.pos + Vec3::Y * lift * i as f32 / 4.0, e.kind))
                    } else {
                        navigation::on_floor(world, raised, up) && navigation::clear(world, raised, e.kind, up)
                            && (1..=4).all(|i| navigation::clear(world, e.pos + up * lift * i as f32 / 4.0, e.kind, up))
                    };
                    if stepped {
                        e.pos = raised;
                        advanced = true;
                        break;
                    }
                }
                if advanced { break; }
            }
            if !advanced { break; }
        }
    }
    let movement = e.pos - before;
    let travel = (movement - up * movement.dot(up)).length();
    super::enemy_presentation::advance_walk(e, movement, speed, dt);
    let facing = if travel > 0.0001 { Some(movement) } else if !retreat {
        resident.and_then(|id| crate::world::farming::jobs::presentation(world, id).0)
            .map(|pose| pose.target() - e.pos).filter(|delta| delta.x.hypot(delta.z) > 0.02)
    } else { None };
    if let Some(direction) = facing {
        let yaw = super::local_yaw(up, direction);
        let delta = (yaw - e.yaw + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        e.yaw += delta.clamp(-dt * 5.0, dt * 5.0);
    }
    e.stagger = (e.stagger - dt).max(0.0);
}

pub(super) fn draw(e: &Enemy, m: &mut crate::mesh::models::Model, time: f32, world: &World) {
    if !vehicle::draw(e, m, time, world) { model::draw(e, m, time, world.world_type == WorldType::Nether); }
}

pub(super) fn observe_review(world: &World) {
    use std::sync::atomic::{AtomicU32, Ordering};
    static LAST: AtomicU32 = AtomicU32::new(u32::MAX);
    let second = world.adventure.time as u32;
    if LAST.swap(second, Ordering::Relaxed) == second { return; }
    let l = limits(world);
    println!("[wildlife] cap={} patch={} slots={}", l.active_limit, l.patch_meters, l.slots_per_patch);
    println!("[wildlife] regrowing={}", world.adventure.wildlife.regrow.len());
    for e in world.adventure.enemies.iter().filter(|e| passive(e.kind)) {
        println!("[wildlife-review] t={second} kind={} pos_m={:?} health={} clear={} gait={} player_health={}",
            e.kind, e.pos, e.health, free(world, e.pos, e.kind), e.gait, world.adventure.health);
    }
}

