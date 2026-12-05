//! Opt-in deep-sea encounter framework. Kinds 900..903 are review-only: no
//! natural spawn table is changed. See docs/design/DEEP_SEA_EXPLORATION.md.
//! Authoritative actions drive the rig; appendages are visual, not fluid cells.
use super::{Enemy, World};
use crate::{mesh::models::Model, world::BlockId};
use glam::{Quat, Vec3};
mod rig;

#[derive(Clone, Copy)]
pub(super) struct Profile {
    pub name: &'static str,
    pub length: f32,
    pub health: f32,
    pub cruise: f32,
    pub jet: f32,
    pub windup: f32,
    pub recovery: f32,
    pub damage: f32,
    pub color: [f32; 3],
}
pub(super) const PROFILES: [Profile; 6] = [
    Profile { name: "Reef Squid", length: 1.5, health: 35.0, cruise: 1.8, jet: 6.0, windup: 0.70, recovery: 1.5, damage: 6.0, color: [0.62, 0.35, 0.27] },
    Profile { name: "Hunting Squid", length: 3.6, health: 90.0, cruise: 2.4, jet: 9.0, windup: 0.85, recovery: 2.0, damage: 12.0, color: [0.52, 0.15, 0.18] },
    Profile { name: "Giant Squid", length: 8.0, health: 240.0, cruise: 1.5, jet: 7.5, windup: 1.10, recovery: 2.8, damage: 22.0, color: [0.49, 0.25, 0.28] },
    // Deliberately an ambush/short-burst interpretation, not a claim that real
    // colossal squid chase divers at measured speeds. All units are game tuning.
    Profile { name: "Colossal Squid", length: 12.0, health: 420.0, cruise: 0.8, jet: 5.5, windup: 1.40, recovery: 3.5, damage: 30.0, color: [0.40, 0.20, 0.25] },
    // Ambush hoverer: camouflaged while hovering, warning pattern during the windup.
    Profile { name: "Cuttlefish", length: 1.1, health: 28.0, cruise: 0.9, jet: 5.0, windup: 0.90, recovery: 1.8, damage: 5.0, color: [0.55, 0.45, 0.30] },
    // Peaceful giant: never targets, damage 0; slow wander around home (see tick).
    Profile { name: "Whale", length: 16.0, health: 600.0, cruise: 1.2, jet: 1.2, windup: 1.0, recovery: 1.0, damage: 0.0, color: [0.28, 0.33, 0.42] },
];
pub(super) fn profile(kind: u32) -> Option<&'static Profile> {
    kind.checked_sub(900).and_then(|i| PROFILES.get(i as usize))
}

#[derive(serde::Deserialize)]
struct SpawnRow { kind: u32, min_depth: f32, max_depth: f32, weight: u32 }

fn spawn_rows() -> &'static [SpawnRow] {
    static T: std::sync::OnceLock<Vec<SpawnRow>> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let rows: Vec<SpawnRow> = ron::from_str(include_str!("../../../../../assets/deep_sea_spawns.ron")).unwrap_or_default();
        rows.into_iter().filter(|r| profile(r.kind).is_some() && r.min_depth < r.max_depth && r.weight > 0).collect()
    })
}

/// Depth-banded natural spawn pick from a seeded hash; None when no band fits.
/// Callers gate this behind the deep-sea spawn switch (default off).
pub(super) fn natural_kind(depth_m: f32, hash: u64) -> Option<u32> {
    let rows: Vec<&SpawnRow> = spawn_rows().iter().filter(|r| depth_m >= r.min_depth && depth_m < r.max_depth).collect();
    let total: u64 = rows.iter().map(|r| r.weight as u64).sum();
    if total == 0 { return None; }
    let mut roll = hash % total;
    for r in rows {
        if roll < r.weight as u64 { return Some(r.kind); }
        roll -= r.weight as u64;
    }
    None
}

/// Water column scanned over a natural pick; a deeper column counts as this
/// deep, which only the deepest band covers.
const NATURAL_SCAN_M: f32 = 400.0;

/// DS-14 natural spawn: kind and body centre for a flooded probe cell, from
/// the water depth over it and a seeded hash. None when the cell is dry, no
/// band fits, or the body would not fit in water.
pub(super) fn natural_spawn(world: &World, probe: glam::IVec3, hash: u64) -> Option<(u32, Vec3)> {
    if world.get(probe) != BlockId::Water { return None; }
    let scale = world.voxel_scale.meters();
    let max_cells = (NATURAL_SCAN_M / scale).ceil().max(1.0) as i32;
    let mut cells = 0;
    while cells < max_cells && world.get(probe + glam::IVec3::Y * (cells + 1)) == BlockId::Water {
        cells += 1;
    }
    let depth_m = if cells >= max_cells { NATURAL_SCAN_M } else { (cells as f32 + 1.0) * scale };
    let kind = natural_kind(depth_m, hash)?;
    let pos = (probe.as_vec3() + Vec3::splat(0.5)) * scale;
    supports(world, pos, profile(kind)?).then_some((kind, pos))
}

#[derive(serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SwarmSize { Krill, Baitfish, Solitary }

#[derive(serde::Deserialize)]
struct SwarmRow { size: SwarmSize, min_depth: f32, max_depth: f32, min_count: u32, max_count: u32, weight: u32 }

/// Hard cap on swarm members one pick may request.
const SWARM_CAP: u32 = 64;

fn swarm_rows() -> &'static [SwarmRow] {
    static T: std::sync::OnceLock<Vec<SwarmRow>> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let rows: Vec<SwarmRow> = ron::from_str(include_str!("../../../../../assets/marine_swarms.ron")).unwrap_or_default();
        rows.into_iter().filter(|r| r.min_depth < r.max_depth && r.weight > 0 && r.min_count >= 1 && r.min_count <= r.max_count).collect()
    })
}

/// Seeded depth-banded swarm pick: size class and member count (capped).
/// Gated by the caller behind the deep-sea spawn switch.
pub(super) fn natural_swarm(depth_m: f32, hash: u64) -> Option<(SwarmSize, u32)> {
    let rows: Vec<&SwarmRow> = swarm_rows().iter().filter(|r| depth_m >= r.min_depth && depth_m < r.max_depth).collect();
    let total: u64 = rows.iter().map(|r| r.weight as u64).sum();
    if total == 0 { return None; }
    let mut roll = hash % total;
    for r in rows {
        if roll < r.weight as u64 {
            let span = (r.max_count - r.min_count + 1) as u64;
            let n = r.min_count + ((hash >> 24) % span) as u32;
            return Some((r.size, n.min(SWARM_CAP)));
        }
        roll -= r.weight as u64;
    }
    None
}

/// Edge of one krill region (m). Clouds exist only for the region holding the eye.
const KRILL_REGION_M: f32 = 64.0;
/// Seconds between depth probes while the current region has no swarm decision.
const KRILL_RETRY_S: f32 = 1.0;
/// Whale feeding: one bite per second from the nearest cloud in range.
const KRILL_BITE_S: f32 = 1.0;
const KRILL_BITE: u32 = 4;
const KRILL_FEED_RANGE_M: f32 = 12.0;

fn mix64(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn krill_region_hash(seed: u64, region: glam::IVec2) -> u64 {
    mix64(seed ^ 0x6B72_696C_6C00_0000 ^ (((region.x as u32 as u64) << 32) | region.y as u32 as u64))
}

fn krill_max_depth() -> f32 {
    swarm_rows().iter().filter(|r| r.size == SwarmSize::Krill).map(|r| r.max_depth).fold(0.0, f32::max)
}

/// Resident water column above the eye, in metres; never generates terrain.
fn water_depth_m(world: &World, eye_m: Vec3) -> f32 {
    water_depth_within(world, eye_m, krill_max_depth())
}

/// Startup switch for open-water swarm bodies: `VOXEL_NATURAL_SWARMS=1`,
/// read once; default off keeps the old path (krill clouds only).
pub(super) fn natural_swarms_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("VOXEL_NATURAL_SWARMS").as_deref() == Ok("1"))
}

/// Site row carried by natural swarm bodies.
pub(super) const NATURAL_SWARM_Z: i32 = -37;
/// Fixed steps between picks (5 s at 120 Hz).
const NATURAL_SWARM_PERIOD: u64 = 600;
const NATURAL_SWARM_LIVE_CAP: usize = 2;
/// Spawn points tried per pick (seeded angle, then quarter turns).
const NATURAL_SWARM_TRIES: u32 = 4;
/// Largest seeded vertical offset of a natural swarm spawn from the eye (m).
const NATURAL_SWARM_RISE_M: f32 = 3.0;

/// Body standing in for a swarm pick; krill picks stay clouds.
fn natural_swarm_kind(size: SwarmSize) -> Option<u32> {
    match size {
        SwarmSize::Krill => None,
        SwarmSize::Baitfish => Some(900),
        SwarmSize::Solitary => Some(904),
    }
}

fn natural_swarm_hash(seed: u64, column: glam::IVec2, period: u64) -> u64 {
    let col = ((column.x as u32 as u64) << 32) | column.y as u32 as u64;
    mix64(seed ^ 0x5357_4152_4D00_0000 ^ mix64(col) ^ period.wrapping_mul(0x9E37_79B9_7F4A_7C15))
}

/// Most bodies one baitfish pick places (the pick count is capped to this).
const NATURAL_SCHOOL_MAX: u32 = 4;

/// Live natural swarms: distinct sites among living natural swarm bodies,
/// so a school counts once toward the cap.
pub(super) fn natural_swarms_live(enemies: &[Enemy]) -> usize {
    let mut sites: Vec<glam::IVec3> = enemies.iter().filter(|e| e.site.z == NATURAL_SWARM_Z && e.health > 0.0).map(|e| e.site).collect();
    sites.sort_unstable_by_key(|s| (s.x, s.y));
    sites.dedup();
    sites.len()
}

/// One natural swarm decision for fixed step `step`: a solitary body, or a
/// baitfish school of up to `NATURAL_SCHOOL_MAX` sharing one site, 12-20 m
/// from the eye. Empty when off, off-period, capped, dry or no room.
pub(super) fn natural_swarm_bodies(world: &World, enabled: bool, step: u64, eye_m: Vec3, live: usize) -> Vec<Enemy> {
    let Some(lead) = natural_swarm_body(world, enabled, step, eye_m, live) else { return Vec::new(); };
    let Some((size, count)) = natural_swarm_pick(world, step, eye_m) else { return vec![lead]; };
    if size != SwarmSize::Baitfish { return vec![lead]; }
    let Some(p) = profile(lead.kind) else { return vec![lead]; };
    let members = count.clamp(1, NATURAL_SCHOOL_MAX);
    let mut out = vec![lead];
    for i in 1..members {
        let a = i as f32 / members as f32 * std::f32::consts::TAU;
        let pos = out[0].pos + Vec3::new(a.cos(), 0.0, a.sin()) * 1.5;
        if !supports(world, pos, p) { continue; }
        let slot = out[0].slot.wrapping_mul(8).wrapping_add(i);
        out.push(Enemy::new(out[0].site, slot, out[0].kind, pos, 0));
    }
    out
}

/// School members farther than this from their school centre drift back (m).
const NATURAL_SCHOOL_SPREAD_M: f32 = 6.0;
/// Drift speed back toward the school centre (m/s).
const NATURAL_SCHOOL_PULL_MPS: f32 = 1.5;

fn is_living_swarm(e: &Enemy) -> bool {
    e.site.z == NATURAL_SWARM_Z && e.health > 0.0 && e.pos.is_finite()
}

/// Keeps natural schools together: a living member more than
/// `NATURAL_SCHOOL_SPREAD_M` from its site's centroid moves toward it, only
/// into water its profile supports. Solitary bodies (one per site) never move.
pub(super) fn natural_school_cohesion(world: &World, enemies: &mut [Enemy], dt: f32) {
    if !(dt.is_finite() && dt > 0.0) { return; }
    let mut sites: Vec<(glam::IVec3, Vec3, u32)> = Vec::new();
    for e in enemies.iter().filter(|&e| is_living_swarm(e)) {
        match sites.iter_mut().find(|s| s.0 == e.site) {
            Some(s) => { s.1 += e.pos; s.2 += 1; }
            None => sites.push((e.site, e.pos, 1)),
        }
    }
    let step = NATURAL_SCHOOL_PULL_MPS * dt.min(0.25);
    for e in enemies.iter_mut().filter(|e| is_living_swarm(e)) {
        let Some(&(_, sum, n)) = sites.iter().find(|s| s.0 == e.site) else { continue };
        if n < 2 { continue; }
        let to = sum / n as f32 - e.pos;
        let dist = to.length();
        if dist <= NATURAL_SCHOOL_SPREAD_M { continue; }
        let Some(p) = profile(e.kind) else { continue };
        let next = e.pos + to / dist * step.min(dist - NATURAL_SCHOOL_SPREAD_M);
        if supports(world, next, p) { e.pos = next; }
    }
}

/// Natural swarm bodies farther than this from the eye are dropped (m), so the
/// live cap frees up while the diver moves on through open water.
const NATURAL_SWARM_LEAVE_M: f32 = 40.0;

/// Drops natural swarm bodies left behind beyond `NATURAL_SWARM_LEAVE_M` (or
/// with a non-finite position). Other bodies are untouched.
pub(super) fn natural_swarms_cull(enemies: &mut Vec<Enemy>, eye_m: Vec3) {
    if !eye_m.is_finite() { return; }
    enemies.retain(|e| e.site.z != NATURAL_SWARM_Z || (e.pos.is_finite() && e.pos.distance(eye_m) <= NATURAL_SWARM_LEAVE_M));
}

/// The seeded (size, count) pick for this period and column, without spawning.
fn natural_swarm_pick(world: &World, step: u64, eye_m: Vec3) -> Option<(SwarmSize, u32)> {
    let max_depth = swarm_rows().iter().map(|r| r.max_depth).fold(0.0, f32::max);
    let depth = water_depth_within(world, eye_m, max_depth);
    if depth <= 0.0 { return None; }
    let scale = world.voxel_scale.meters();
    let cell = (eye_m / scale).floor().as_ivec3();
    let column = glam::IVec2::new(cell.x.div_euclid(32), cell.z.div_euclid(32));
    natural_swarm(depth, natural_swarm_hash(u64::from(world.seed), column, step / NATURAL_SWARM_PERIOD))
}

fn natural_swarm_body(world: &World, enabled: bool, step: u64, eye_m: Vec3, live: usize) -> Option<Enemy> {
    if !enabled || step == 0 || step % NATURAL_SWARM_PERIOD != 0 || live >= NATURAL_SWARM_LIVE_CAP || !eye_m.is_finite() {
        return None;
    }
    let max_depth = swarm_rows().iter().map(|r| r.max_depth).fold(0.0, f32::max);
    let depth = water_depth_within(world, eye_m, max_depth);
    if depth <= 0.0 { return None; }
    let scale = world.voxel_scale.meters();
    let cell = (eye_m / scale).floor().as_ivec3();
    let column = glam::IVec2::new(cell.x.div_euclid(32), cell.z.div_euclid(32));
    let period = step / NATURAL_SWARM_PERIOD;
    let hash = natural_swarm_hash(u64::from(world.seed), column, period);
    let (size, _count) = natural_swarm(depth, hash)?;
    let kind = natural_swarm_kind(size)?;
    let p = profile(kind)?;
    let angle = ((hash >> 8) & 0xFFFF) as f32 / 65536.0 * std::f32::consts::TAU;
    let radius = 12.0 + ((hash >> 40) & 0xFF) as f32 / 255.0 * 8.0;
    // Seeded height within +-NATURAL_SWARM_RISE_M of the eye, then eye level.
    let rise = ((hash >> 48) & 0xFF) as f32 / 255.0 * 2.0 * NATURAL_SWARM_RISE_M - NATURAL_SWARM_RISE_M;
    // Blocked seeded point: try the other quarter turns at the same radius.
    let pos = [rise, 0.0].into_iter()
        .flat_map(|dy| (0..NATURAL_SWARM_TRIES).map(move |i| (dy, angle + i as f32 * std::f32::consts::FRAC_PI_2)))
        .map(|(dy, a)| eye_m + Vec3::new(a.cos() * radius, dy, a.sin() * radius))
        .find(|&pos| supports(world, pos, p))?;
    let at = (pos / scale).floor().as_ivec3();
    Some(Enemy::new(glam::IVec3::new(at.x, at.z, NATURAL_SWARM_Z), period as u32, kind, pos, 0))
}

fn water_depth_within(world: &World, eye_m: Vec3, limit_m: f32) -> f32 {
    let scale = world.voxel_scale.meters();
    let base = (eye_m / scale).floor().as_ivec3();
    let limit = (limit_m / scale).ceil().clamp(1.0, 1024.0) as i32;
    let cells = (0..limit)
        .take_while(|&dy| world.resident_block(base + glam::IVec3::Y * dy) == Some(BlockId::Water))
        .count();
    cells as f32 * scale
}

/// One dense krill cloud: a cheap point swarm, not a body. `density` is the food left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct KrillCloud { pub id: u64, pub pos: Vec3, pub density: u32 }

/// Krill clouds for the active region. Runtime only: serialises as an empty
/// value and loads empty (also when absent), so saves and snapshots are unchanged.
#[derive(Clone, Debug, Default)]
pub(super) struct Krill {
    pub clouds: Vec<KrillCloud>,
    region: Option<glam::IVec2>,
    decided: bool,
    retry: f32,
    /// Far-swim budget for this tick: whales left to step, whales seen so far,
    /// last tick's whale count and the rotating first slot.
    turn_left: u32,
    turn_rank: u32,
    turn_total: u32,
    turn_cursor: u32,
    /// Fixed steps counted for natural swarm picks; kept across resets.
    natural_steps: u64,
}

impl Krill {
    /// Advance the natural swarm step counter; returns the new step.
    pub(super) fn natural_step(&mut self) -> u64 {
        self.natural_steps = self.natural_steps.wrapping_add(1);
        self.natural_steps
    }

    fn region_of(pos: Vec3) -> glam::IVec2 {
        glam::IVec2::new((pos.x / KRILL_REGION_M).floor() as i32, (pos.z / KRILL_REGION_M).floor() as i32)
    }

    /// Seeded clouds for one region at one depth. Count is the capped
    /// `natural_swarm` pick; picks from other size bands yield none.
    pub(super) fn plan(seed: u64, region: glam::IVec2, depth_m: f32, eye_y: f32) -> Vec<KrillCloud> {
        let base = krill_region_hash(seed, region);
        let Some((SwarmSize::Krill, count)) = natural_swarm(depth_m, base) else { return Vec::new(); };
        let origin = Vec3::new(region.x as f32, 0.0, region.y as f32) * KRILL_REGION_M;
        (0..count.min(SWARM_CAP)).map(|i| {
            let id = mix64(base ^ u64::from(i).wrapping_mul(0x9E37_79B9));
            let unit = |shift: u32| ((id >> shift) & 0xFFFF) as f32 / 65535.0;
            let pos = origin + Vec3::new(unit(0) * KRILL_REGION_M, eye_y + (unit(16) - 0.5) * 8.0, unit(32) * KRILL_REGION_M);
            KrillCloud { id, pos, density: 16 + ((id >> 48) % 49) as u32 }
        }).collect()
    }

    /// Eat `amount` from cloud `id`; returns what was eaten. Refuses (0) an
    /// amount above the density; the cloud is removed once it reaches 0.
    pub(super) fn feed(&mut self, id: u64, amount: u32) -> u32 {
        let Some(i) = self.clouds.iter().position(|c| c.id == id) else { return 0; };
        let cloud = &mut self.clouds[i];
        if amount == 0 || amount > cloud.density { return 0; }
        cloud.density -= amount;
        if cloud.density == 0 { self.clouds.remove(i); }
        amount
    }

    /// Host-owned step: reset this tick's whale step budget, spawn once the eye's
    /// region sits in a swarm band, and drop clouds on region change or when disabled.
    pub(super) fn step(&mut self, world: &World, enabled: bool, eye_m: Vec3, whales: &[Vec3], dt: f32) {
        // Rotation uses last tick's whale count so deferred whales go first next time.
        let total = self.turn_rank.max(whales.len() as u32).max(1);
        let turns = (total, (self.turn_cursor + WHALE_STEP_BUDGET) % total);
        self.spawn(world, enabled, eye_m, dt);
        (self.turn_total, self.turn_cursor) = turns;
        self.turn_rank = 0;
        self.turn_left = WHALE_STEP_BUDGET;
    }

    /// Claim one whale step from this tick's budget. A rotating window of
    /// WHALE_STEP_BUDGET slots steps; the rest are deferred, never dropped.
    pub(super) fn take_whale_turn(&mut self) -> bool {
        let rank = self.turn_rank;
        self.turn_rank = self.turn_rank.saturating_add(1);
        let total = self.turn_total.max(1);
        let slot = (rank % total + total - self.turn_cursor % total) % total;
        if self.turn_left == 0 || slot >= WHALE_STEP_BUDGET { return false; }
        self.turn_left -= 1;
        true
    }

    fn spawn(&mut self, world: &World, enabled: bool, eye_m: Vec3, dt: f32) {
        if !enabled || !eye_m.is_finite() || !dt.is_finite() || dt < 0.0 {
            let natural_steps = self.natural_steps;
            *self = Self::default();
            self.natural_steps = natural_steps;
            return;
        }
        let region = Self::region_of(eye_m);
        if self.region != Some(region) {
            self.clouds.clear();
            self.region = Some(region);
            self.decided = false;
            self.retry = 0.0;
        }
        self.retry -= dt;
        if !self.decided && self.retry <= 0.0 {
            self.retry = KRILL_RETRY_S;
            let seed = u64::from(world.seed);
            let depth = water_depth_m(world, eye_m);
            if natural_swarm(depth, krill_region_hash(seed, region)).is_some() {
                self.decided = true;
                self.clouds = Self::plan(seed, region, depth, eye_m.y).into_iter().filter(|c| wet(world, c.pos)).collect();
            }
        }
    }
}

impl serde::Serialize for Krill {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> { s.serialize_none() }
}
impl<'de> serde::Deserialize<'de> for Krill {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Empty;
        impl<'de> serde::de::Visitor<'de> for Empty {
            type Value = Krill;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.write_str("runtime krill state") }
            fn visit_none<E: serde::de::Error>(self) -> Result<Krill, E> { Ok(Krill::default()) }
            fn visit_unit<E: serde::de::Error>(self) -> Result<Krill, E> { Ok(Krill::default()) }
            fn visit_some<D2: serde::Deserializer<'de>>(self, d: D2) -> Result<Krill, D2::Error> {
                <serde::de::IgnoredAny as serde::Deserialize>::deserialize(d)?;
                Ok(Krill::default())
            }
        }
        d.deserialize_option(Empty)
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
#[cfg_attr(feature = "multiplayer", derive(serde::Serialize, serde::Deserialize))]
pub(super) enum Phase { #[default] Cruise, Prepare, Jet, Capture, Recover, Escape }

#[derive(Default)]
#[cfg_attr(feature = "multiplayer", derive(serde::Serialize, serde::Deserialize))]
pub(super) struct State {
    pub phase: Phase,
    pub age: f32,
    pub clock: f32,
    pub heading: Vec3,
    locked: Vec3,
    pub extension: f32,
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub contraction: f32,
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub fin_fold: f32,
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub threat: f32,
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub bank: f32,
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub camo: f32,
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub pattern: f32,
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub whale: Whale,
    /// Whale hunger: 0 sated .. 1 starving; krill bites lower it.
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub hunger: f32,
    /// Seconds of breath used since the whale last surfaced.
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub breath_used: f32,
    #[cfg_attr(feature = "multiplayer", serde(default))]
    bite: f32,
    #[cfg_attr(feature = "multiplayer", serde(default))]
    song: f32,
    /// Time banked while the far-swim budget deferred this whale.
    #[cfg_attr(feature = "multiplayer", serde(default))]
    owed: f32,
    /// DS-05 contact hold: seconds left on a claw pin or leech latch; 0 is free.
    #[cfg_attr(feature = "multiplayer", serde(default))]
    grip: f32,
    /// Contact time before a hold, then drain accumulator while latched.
    #[cfg_attr(feature = "multiplayer", serde(default))]
    grip_clock: f32,
    /// Strikes taken while latched.
    #[cfg_attr(feature = "multiplayer", serde(default))]
    shakes: u8,
    /// Seconds before this body may grab again.
    #[cfg_attr(feature = "multiplayer", serde(default))]
    rearm: f32,
    /// Hit flash seen last update, so one strike counts once.
    #[cfg_attr(feature = "multiplayer", serde(default))]
    struck: bool,
}

/// Peaceful whale loop: Cruise, then Feed, then Surface, then back to Cruise.
#[derive(Clone, Copy, Default, PartialEq)]
#[cfg_attr(feature = "multiplayer", derive(serde::Serialize, serde::Deserialize))]
pub(super) enum Whale { #[default] Cruise, Feed, Surface }

/// Whales stepped per tick; the rest are deferred and carry their time forward.
pub(super) const WHALE_STEP_BUDGET: u32 = 8;
const WHALE_OWED_MAX_S: f32 = 0.5;
const WHALE_BREATH_S: f32 = 240.0;
const WHALE_SURFACE_AT: f32 = 0.8;
const WHALE_REFILL_PER_S: f32 = 40.0;
const WHALE_HUNGER_PER_S: f32 = 1.0 / 300.0;
const WHALE_FEED_AT: f32 = 0.35;
const WHALE_SATED_AT: f32 = 0.05;
const WHALE_HUNGER_PER_KRILL: f32 = 0.02;
const KRILL_SEEK_M: f32 = 96.0;
const WHALE_SONG_S: f32 = 45.0;
const WHALE_HEARING_M: f32 = 160.0;
/// Beyond this the body check keeps only nose, middle and tail, in one step.
const WHALE_COARSE_M: f32 = 192.0;

/// Nose, middle, tail, flanks, back, belly (rig proportions from body_bounds).
fn whale_points(pos: Vec3, heading: Vec3, p: &Profile) -> [Vec3; 7] {
    let h = if heading.length_squared() > 0.5 { heading.normalize() } else { Vec3::NEG_Z };
    let side = h.cross(Vec3::Y);
    let side = if side.length_squared() > 1e-4 { side.normalize() } else { Vec3::X };
    let up = side.cross(h);
    let girth = p.length * 0.125;
    [pos + h * (p.length * 0.122), pos, pos - h * (p.length * 0.365),
        pos + side * girth, pos - side * girth, pos + up * girth, pos - up * girth]
}

fn whale_clear(world: &World, pos: Vec3, heading: Vec3, p: &Profile, coarse: bool) -> bool {
    let points = whale_points(pos, heading, p);
    points[..if coarse { 3 } else { 7 }].iter().all(|&q| wet(world, q))
}

fn solid(world: &World, q: Vec3) -> bool {
    let cell = (q / world.voxel_scale.meters()).floor().as_ivec3();
    !matches!(world.resident_block(cell), Some(BlockId::Water) | Some(BlockId::Air) | None)
}

/// Open air (not rock) within a few cells above the highest body point.
fn whale_at_surface(world: &World, pos: Vec3, heading: Vec3, p: &Profile) -> bool {
    let top = whale_points(pos, heading, p).into_iter().fold(pos, |a, b| if b.y > a.y { b } else { a });
    let cell = (top / world.voxel_scale.meters()).floor().as_ivec3();
    for dy in 0..4 {
        match world.resident_block(cell + glam::IVec3::Y * dy) {
            Some(BlockId::Air) => return true,
            Some(BlockId::Water) => {}
            _ => return false,
        }
    }
    false
}

/// Steer around terrain ahead of the nose: lift first, then either flank.
fn whale_avoid(world: &World, pos: Vec3, dir: Vec3, p: &Profile) -> Vec3 {
    let reach = p.length * 0.45;
    if !solid(world, pos + dir * reach) { return dir; }
    let side = dir.cross(Vec3::Y).normalize_or_zero();
    for d in [dir + Vec3::Y, dir * 0.3 + side, dir * 0.3 - side, Vec3::Y] {
        let d = d.normalize_or_zero();
        if d != Vec3::ZERO && !solid(world, pos + d * reach) { return d; }
    }
    -dir
}

fn whale_move(e: &mut Enemy, world: &World, velocity: Vec3, dt: f32, p: &Profile, coarse: bool) {
    let spacing = (world.voxel_scale.meters() * 0.9).max(0.05);
    let travel = velocity * dt;
    let steps = if coarse { 1 } else { ((travel.length() / spacing).ceil() as usize).clamp(1, 8) };
    let advance = travel / steps as f32;
    let start = e.pos;
    for _ in 0..steps {
        let next = e.pos + advance;
        if whale_clear(world, next, e.marine.heading, p, coarse) { e.pos = next; continue; }
        // Blocked by a ridge: lift clear if the raised body fits, else hold.
        let lifted = e.pos + Vec3::Y * advance.length().max(spacing);
        if whale_clear(world, lifted, e.marine.heading, p, coarse) { e.pos = lifted; }
        break;
    }
    e.velocity = (e.pos - start) / dt.max(0.001);
}

/// Peaceful giant step. Never targets the player; returns no damage.
fn whale_tick(e: &mut Enemy, world: &World, eye: Vec3, dt: f32, p: &Profile, krill: &mut Krill, sounds: &mut Vec<super::Sound>) -> (f32, Vec3) {
    if !krill.take_whale_turn() {
        e.marine.owed = (e.marine.owed + dt).min(WHALE_OWED_MAX_S);
        return (0.0, Vec3::ZERO);
    }
    let dt = (dt + std::mem::take(&mut e.marine.owed)).min(WHALE_OWED_MAX_S);
    e.marine.clock += dt;
    e.marine.age += dt;
    e.stagger = (e.stagger - dt).max(0.0);
    e.slow = (e.slow - dt).max(0.0);
    e.tell = 0.0;
    if e.marine.heading.length_squared() < 0.5 { e.marine.heading = Vec3::NEG_Z; }
    let pos = e.pos;
    let distance = eye.distance(pos);
    e.marine.song -= dt;
    if e.marine.song <= 0.0 {
        e.marine.song = WHALE_SONG_S + (e.slot % 8) as f32 * 2.5;
        if distance < WHALE_HEARING_M {
            super::sound_pitched(sounds, super::Cue::Bleat, Some(pos), 0.6, 0.35);
        }
    }
    if !wet(world, pos) {
        e.velocity = Vec3::ZERO;
        e.marine.animate(p, dt);
        return (0.0, Vec3::ZERO);
    }
    e.marine.hunger = (e.marine.hunger + dt * WHALE_HUNGER_PER_S).min(1.0);
    let at_surface = whale_at_surface(world, pos, e.marine.heading, p);
    let cloud = krill.clouds.iter()
        .filter(|c| c.density > 0 && c.pos.distance_squared(pos) < KRILL_SEEK_M * KRILL_SEEK_M)
        .min_by(|a, b| a.pos.distance_squared(pos).total_cmp(&b.pos.distance_squared(pos)))
        .map(|c| (c.id, c.pos, c.density));
    let low_breath = e.marine.breath_used >= WHALE_BREATH_S * WHALE_SURFACE_AT;
    let next = match e.marine.whale {
        mode if low_breath && mode != Whale::Surface => Whale::Surface,
        Whale::Cruise if e.marine.hunger >= WHALE_FEED_AT && cloud.is_some() => Whale::Feed,
        Whale::Feed if cloud.is_none() || e.marine.hunger <= WHALE_SATED_AT => Whale::Cruise,
        mode => mode,
    };
    if next != e.marine.whale { e.marine.whale = next; e.marine.age = 0.0; e.marine.bite = 0.0; }
    if e.marine.whale == Whale::Surface && at_surface {
        e.marine.breath_used = (e.marine.breath_used - dt * WHALE_REFILL_PER_S).max(0.0);
        // Lungs full: dive again.
        if e.marine.breath_used <= 0.0 { e.marine.whale = Whale::Cruise; e.marine.age = 0.0; }
    } else {
        e.marine.breath_used = (e.marine.breath_used + dt).min(WHALE_BREATH_S);
    }
    let mut speed = p.cruise * (0.82 + 0.18 * (e.marine.clock * 2.2).sin());
    let level = Vec3::new(e.marine.heading.x, 0.0, e.marine.heading.z).normalize_or_zero();
    let desired = match (e.marine.whale, cloud) {
        (Whale::Feed, Some((id, at, left))) => {
            speed *= 0.6;
            if at.distance_squared(pos) < KRILL_FEED_RANGE_M * KRILL_FEED_RANGE_M {
                e.marine.bite += dt;
                if e.marine.bite >= KRILL_BITE_S {
                    e.marine.bite -= KRILL_BITE_S;
                    let eaten = krill.feed(id, KRILL_BITE.min(left));
                    e.marine.hunger = (e.marine.hunger - eaten as f32 * WHALE_HUNGER_PER_KRILL).max(0.0);
                }
            }
            at - pos
        }
        (Whale::Surface, _) if at_surface => { speed = 0.0; Vec3::ZERO }
        (Whale::Surface, _) => { speed *= 0.8; level + Vec3::Y * 0.8 }
        _ => {
            let t = e.marine.clock * 0.05;
            e.home + Vec3::new(t.cos() * 30.0, (e.marine.clock * 0.08).sin() * 6.0, t.sin() * 30.0) - pos
        }
    };
    // Far-swim LOD tiers: half speed past 192 m, quarter past 384 m, eighth past 768 m.
    for tier in [192.0, 384.0, 768.0] { if distance > tier { speed *= 0.5; } }
    let coarse = distance > WHALE_COARSE_M;
    let mut direction = e.marine.heading;
    if desired.length_squared() > 0.2 {
        let wanted = whale_avoid(world, pos, desired.normalize_or_zero(), p);
        direction = steer(direction, wanted, dt, 1.2).normalize_or_zero();
    }
    // Turn only when the turned body still clears terrain.
    if direction != Vec3::ZERO && whale_clear(world, pos, direction, p, coarse) {
        let turn = e.marine.heading.cross(direction).y / dt;
        e.marine.bank += ((-turn * 0.16).clamp(-0.22, 0.22) - e.marine.bank) * (1.0 - (-dt * 4.0).exp());
        e.marine.heading = direction;
    }
    let velocity = e.velocity.lerp(e.marine.heading * speed, 1.0 - (-dt * 4.0).exp());
    whale_move(e, world, velocity, dt, p, coarse);
    e.marine.animate(p, dt);
    e.yaw = (-e.marine.heading.x).atan2(-e.marine.heading.z);
    (0.0, Vec3::ZERO)
}
impl State {
    fn enter(&mut self, phase: Phase) { self.phase = phase; self.age = 0.0; }
    fn animate(&mut self, p: &Profile, dt: f32) {
        let burst = matches!(self.phase, Phase::Jet | Phase::Escape);
        let tell = if self.phase == Phase::Prepare {(self.age / p.windup).clamp(0.0, 1.0)} else {0.0};
        let blend = 1.0 - (-dt * 9.0).exp();
        self.contraction += ((if burst {-0.12} else {tell * 0.13}) - self.contraction) * blend;
        self.fin_fold += ((if burst {1.0} else {0.0}) - self.fin_fold) * blend;
        self.threat += (tell - self.threat) * (1.0 - (-dt * 5.0).exp());
        let reach = if matches!(self.phase, Phase::Jet | Phase::Capture) {1.0} else {0.0};
        self.extension += (reach - self.extension) * (1.0 - (-dt * if reach > 0.0 {18.0} else {3.5}).exp());
        self.camo_step(p, tell, dt);
    }
    /// Cuttlefish only: blend into the seabed while hovering, flash a warning pattern in the windup.
    fn camo_step(&mut self, p: &Profile, tell: f32, dt: f32) {
        if p.name != "Cuttlefish" { return; }
        let hidden = if self.phase == Phase::Cruise {1.0} else {0.0};
        self.camo += (hidden - self.camo) * (1.0 - (-dt * 2.0).exp());
        self.pattern += (tell - self.pattern) * (1.0 - (-dt * 8.0).exp());
    }
}

// Rotation interpolation remains defined for a target directly behind us.
fn steer(from: Vec3, to: Vec3, dt: f32, rate: f32) -> Vec3 {
    if to.length_squared() < 0.5 { return from; }
    Quat::IDENTITY.slerp(Quat::from_rotation_arc(from, to), 1.0 - (-dt * rate).exp()) * from
}

fn wet(world: &World, point: Vec3) -> bool {
    let cell_point = point / world.voxel_scale.meters();
    let cell = cell_point.floor().as_ivec3();
    // Never generate terrain or synchronously read disk for creature movement.
    world.resident_block(cell) == Some(BlockId::Water)
        && world.water_fill(cell) > cell_point.y - cell.y as f32
}

/// Require three voxel heights of continuous resident water above the diver.
fn expedition_depth(world: &World, eye: Vec3) -> bool {
    const MIN_DEPTH_VOXELS: i32 = 3;
    let position = eye / world.voxel_scale.meters();
    let base = position.floor().as_ivec3();
    let fraction = position.y - base.y as f32;
    (0..=MIN_DEPTH_VOXELS).all(|offset| {
        let cell = base + glam::IVec3::Y * offset;
        let required_fill = if offset < MIN_DEPTH_VOXELS { 1.0 } else { fraction };
        world.resident_block(cell) == Some(BlockId::Water)
            && world.water_fill(cell) > 0.0
            && world.water_fill(cell) >= required_fill
    })
}

const SWEEP_CELL_BUDGET: usize = 1024;

pub(super) fn body_bounds(pos: Vec3, heading: Vec3, p: &Profile) -> (Vec3, Vec3) {
    // Enclose the head and mantle at any roll, including mantle inflation.
    let rear = pos - heading * (p.length * 0.365);
    let front = pos + heading * (p.length * 0.122);
    let radial = (Vec3::ONE - heading * heading).max(Vec3::ZERO).sqrt()
        * (p.length * 0.125);
    (rear.min(front) - radial, rear.max(front) + radial)
}

fn wet_bounds(world: &World, lower: Vec3, upper: Vec3, budget: &mut usize) -> bool {
    let scale = world.voxel_scale.meters();
    let lower = lower / scale;
    let upper = upper / scale;
    let first = lower.floor().as_ivec3();
    let last = upper.floor().as_ivec3();
    for y in first.y..=last.y {
        let required_fill = (upper.y - y as f32).min(1.0);
        for z in first.z..=last.z {
            for x in first.x..=last.x {
                if *budget == 0 {
                    return false;
                }
                *budget -= 1;
                let cell = glam::IVec3::new(x, y, z);
                if world.resident_block(cell) != Some(BlockId::Water) {
                    return false;
                }
                let fill = world.water_fill(cell);
                if fill <= 0.0 || fill < required_fill {
                    return false;
                }
            }
        }
    }
    true
}

pub(super) fn supports(world: &World, pos: Vec3, p: &Profile) -> bool {
    let (lower, upper) = body_bounds(pos, Vec3::NEG_Z, p);
    wet_bounds(world, lower, upper, &mut { SWEEP_CELL_BUDGET })
}

fn swim(e: &mut Enemy, world: &World, velocity: Vec3, dt: f32, p: &Profile, previous_heading: Vec3) -> bool {
    let distance = velocity.length() * dt;
    let direction = velocity.normalize_or_zero();
    let spacing = (world.voxel_scale.meters() * 0.4).max(0.025);
    let steps = (distance / spacing).ceil().max(1.0) as usize;
    // Bound catch-up work. Travel is capped rather than increasing step length
    // and tunnelling through a voxel on a slow frame.
    let advance = direction * (distance / steps as f32);
    let previous = e.pos;
    let mut budget = SWEEP_CELL_BUDGET;
    for step in 0..steps.min(8) {
        let next = e.pos + advance;
        let (start_lower, start_upper) = body_bounds(e.pos, e.marine.heading, p);
        let (end_lower, end_upper) = body_bounds(next, e.marine.heading, p);
        if !wet_bounds(world, start_lower.min(end_lower), start_upper.max(end_upper), &mut budget) {
            if step == 0 {
                e.marine.heading = previous_heading;
            }
            break;
        }
        e.pos = next;
        if step + 1 == steps {
            e.velocity = (e.pos - previous) / dt.max(0.001);
            return true;
        }
    }
    // The final jet tick can already have queued Capture before this sweep.
    if matches!(e.marine.phase, Phase::Jet | Phase::Capture) {
        e.marine.enter(Phase::Recover);
        e.cooldown = p.recovery;
    }
    e.velocity = Vec3::ZERO;
    false
}

// DS-05 contact families for bestiary species tagged `Family::Claw` (crabs) or
// `Family::Attach` (marine leeches). Research gap (docs/research/mod-family-deep-sea.md):
// species-specific crab and leech behaviour is not yet researched, so every value
// here is original Axiom tuning, not a measured or copied mechanic.
/// Most claw pins plus leech latches holding the player at once.
pub(super) const CONTACT_CAP: usize = 2;
/// Most new pins or latches accepted in one update.
pub(super) const CONTACT_NEW_PER_STEP: usize = 1;
const CLAW_PIN_S: f32 = 1.2;
/// Crabs feel a swimmer moving faster than VIBRATION_MPS within VIBRATION_M.
const VIBRATION_M: f32 = 6.0;
const VIBRATION_MPS: f32 = 1.2;
const CLAW_NOTICE_M: f32 = 2.5;
/// Leeches follow the scent of a submerged swimmer within this range.
const SCENT_M: f32 = 10.0;

/// What the live contact families do to the player this update.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Contacts { pub pinned: bool, pub drain: f32, pub held: usize, pub refused: usize }

fn contact_family(kind: u32) -> Option<super::claw_family::Family> {
    super::bestiary::species(kind).and_then(|s| s.family)
}

fn release(e: &mut Enemy, rearm: f32) {
    e.marine.grip = 0.0;
    e.marine.grip_clock = 0.0;
    e.marine.shakes = 0;
    e.marine.rearm = rearm;
}

/// Host-owned crab pins and leech latches. `feet`/`eye` in metres, `speed` m/s.
/// Off clears every hold; removed bodies take their hold with them.
pub(super) fn contacts(enemies: &mut [Enemy], world: &World, feet: Vec3, eye: Vec3, speed: f32, enabled: bool, dt: f32) -> Contacts {
    use super::claw_family::Family;
    let mut out = Contacts::default();
    if !enabled || !dt.is_finite() || dt <= 0.0 {
        for e in enemies.iter_mut().filter(|e| e.marine.grip > 0.0 || e.marine.grip_clock > 0.0) { release(e, 0.0); }
        return out;
    }
    let under = wet(world, eye);
    let in_water = under || wet(world, feet + Vec3::Y * 0.1);
    // Existing holds first: they survive the cap; new ones never displace them.
    for e in enemies.iter_mut() {
        let struck = e.flash > 0.0 && !e.marine.struck;
        e.marine.struck = e.flash > 0.0;
        e.marine.rearm = (e.marine.rearm - dt).max(0.0);
        if e.marine.grip <= 0.0 { continue; }
        let Some(family) = contact_family(e.kind) else { release(e, 0.0); continue; };
        let near = feet.distance(e.pos);
        e.marine.grip -= dt;
        match family {
            Family::Claw { reach, recover_s, .. } => {
                let broken = !in_water || near > reach + 0.5 || !crate::world::trace::resident_clear(world, e.pos, eye);
                if e.health <= 0.0 || struck || broken || e.marine.grip <= 0.0 { release(e, recover_s); continue; }
                out.pinned = true;
            }
            Family::Attach { reach, max_s, tick_s, tick_dmg, shake_needed, .. } => {
                if struck { e.marine.shakes = e.marine.shakes.saturating_add(1); }
                if e.health <= 0.0 || !under || e.marine.shakes >= shake_needed.max(1) || e.marine.grip <= 0.0 {
                    release(e, max_s * 0.5); continue;
                }
                e.marine.grip_clock += dt;
                if tick_s > 0.0 && e.marine.grip_clock >= tick_s { e.marine.grip_clock -= tick_s; out.drain += tick_dmg; }
                e.pos = feet + (e.pos - feet).clamp_length_max(reach * 0.5);
                e.velocity = Vec3::ZERO;
            }
        }
        out.held += 1;
    }
    let mut fresh = 0;
    for e in enemies.iter_mut() {
        if e.marine.grip > 0.0 || e.health <= 0.0 || e.marine.rearm > 0.0 { continue; }
        let Some(family) = contact_family(e.kind) else { continue; };
        let near = feet.distance(e.pos);
        let (sensed, reach, wait) = match family {
            // Seabed senses: sight/awareness (N05) or vibration from a moving swimmer.
            Family::Claw { reach, tell_s, .. } => (in_water && near < VIBRATION_M && (speed > VIBRATION_MPS || near < CLAW_NOTICE_M), reach, tell_s),
            Family::Attach { reach, attach_s, .. } => (under && near < SCENT_M, reach, attach_s),
        };
        if sensed && !e.visible {
            e.aware = e.aware.max(super::perception::SUSPICIOUS);
            e.investigate = Some(feet);
        }
        let medium = if matches!(family, Family::Claw { .. }) { in_water } else { under };
        let touching = medium && near <= reach && (sensed || e.visible)
            && crate::world::trace::resident_clear(world, e.pos, eye);
        if !touching { e.marine.grip_clock = 0.0; continue; }
        e.marine.grip_clock += dt;
        if e.marine.grip_clock < wait { continue; }
        e.marine.grip_clock = 0.0;
        if out.held >= CONTACT_CAP || fresh >= CONTACT_NEW_PER_STEP { out.refused += 1; continue; }
        fresh += 1;
        out.held += 1;
        e.marine.shakes = 0;
        match family {
            Family::Claw { .. } => { e.marine.grip = CLAW_PIN_S; out.pinned = true; }
            Family::Attach { max_s, .. } => e.marine.grip = max_s.max(dt),
        }
    }
    out
}

/// One bounded, host-owned update. The capture is a single damage window, not
/// an unavoidable player attachment; misses and interruptions get recovery.
pub(super) fn tick(e: &mut Enemy, world: &World, eye: Vec3, dt: f32, target_visible: bool, krill: &mut Krill, sounds: &mut Vec<super::Sound>) -> (f32, Vec3) {
    let Some(p) = profile(e.kind) else { return (0.0, Vec3::ZERO); };
    if !dt.is_finite() || dt <= 0.0 || e.health <= 0.0 { return (0.0, Vec3::ZERO); }
    // Peaceful giants have their own budgeted loop and never enter the strike phases.
    if p.name == "Whale" { return whale_tick(e, world, eye, dt, p, krill, sounds); }
    let dt = dt.min(0.1);
    e.marine.clock += dt;
    e.marine.age += dt;
    e.cooldown = (e.cooldown - dt).max(0.0);
    let interrupted = e.stagger > 0.0;
    e.stagger = (e.stagger - dt).max(0.0);
    e.slow = (e.slow - dt).max(0.0);
    if e.marine.heading.length_squared() < 0.5 { e.marine.heading = Vec3::NEG_Z; }
    let offset = eye - e.pos;
    let distance = offset.length();
    let unavailable = interrupted || !wet(world, e.pos);
    let passive = p.name == "Whale";
    let target = !passive && !unavailable && target_visible && distance < 24.0 + p.length
        && wet(world, eye)
        && (e.marine.phase != Phase::Cruise || expedition_depth(world, eye))
        && crate::world::trace::resident_clear(world, e.pos, eye);
    let attacking = matches!(e.marine.phase, Phase::Prepare | Phase::Jet | Phase::Capture);
    if unavailable || (!target && attacking) {
        if e.marine.phase != Phase::Recover {
            e.marine.enter(Phase::Recover);
            e.cooldown = e.cooldown.max(p.recovery);
        }
        e.tell = 0.0;
        e.velocity = Vec3::ZERO;
        if unavailable {
            e.marine.animate(p, dt);
            return (0.0, Vec3::ZERO);
        }
    }
    let mut direction = e.marine.heading;
    let mut speed = 0.0;
    let mut hit = 0.0;
    let escaping = e.marine.phase == Phase::Escape;
    match e.marine.phase {
        Phase::Cruise => {
            let desired = if target { offset } else if passive {
                // Fixed-step slow loop around home; dips and rises like a breathing cycle.
                let t = e.marine.clock * 0.05;
                // Every 120 s it rises for a breath over 20 s, then returns to depth.
                let rise = if e.marine.clock % 120.0 < 20.0 { 18.0 }
                    // Krill-feeding dive: sink below home for 40 s after each breath.
                    else if e.marine.clock % 120.0 < 60.0 { -14.0 } else { 0.0 };
                e.home + Vec3::new(t.cos() * 30.0, (e.marine.clock * 0.08).sin() * 6.0 + rise, t.sin() * 30.0) - e.pos
            } else { e.home - e.pos };
            if desired.length_squared() > 0.2 {
                // A slow lateral/vertical stalk instead of a rigid straight chase.
                let orbit = Vec3::new(-offset.z, 0.0, offset.x).normalize_or_zero();
                let drift = if target {orbit * (p.length * 0.22) * (e.marine.clock * 0.37).sin()
                    + Vec3::Y * (p.length * 0.08) * (e.marine.clock * 0.53).sin()} else {Vec3::ZERO};
                let hover = p.name == "Cuttlefish";
                let drift = if hover { Vec3::new(drift.x, 0.0, drift.z) } else { drift };
                direction = steer(direction, (desired + drift).normalize_or_zero(), dt, 1.5);
                speed = p.cruise * (0.82 + 0.18 * (e.marine.clock * 2.2).sin());
                // Far-swim budget: distant passive whales drift at reduced speed.
                if passive && distance > 192.0 { speed *= 0.5; }
                // LOD tier: very distant passive whales crawl at a quarter of the near-tier rate.
                if passive && distance > 384.0 { speed *= 0.5; }
                if passive && distance > 768.0 { speed *= 0.5; }
                // Krill feeding: whales glide at 60% speed during the dive window.
                if passive && (20.0..60.0).contains(&(e.marine.clock % 120.0)) { speed *= 0.6; }
                // Surfacing breath: whales ease off while rising for air (first 20 s of cycle).
                if passive && e.marine.clock % 120.0 < 20.0 { speed *= 0.8; }
                // Song window: whales hold a slow glide while singing (90-110 s of cycle).
                if passive && (90.0..110.0).contains(&(e.marine.clock % 120.0)) { speed *= 0.7; }
                // Fin hover: creep slowly once within strike range of the target.
                if hover && target && distance < p.length * 0.65 + p.jet * 0.8 { speed *= 0.25; }
            }
            if target && distance < p.length * 0.65 + p.jet * 0.5 && e.cooldown <= 0.0 {
                e.marine.enter(Phase::Prepare);
                e.marine.locked = offset.normalize_or_zero();
            }
        }
        Phase::Prepare => {
            // Track only the first half of the mantle-inflation tell.
            if e.marine.age < p.windup * 0.5 { e.marine.locked = offset.normalize_or_zero(); }
            direction = steer(direction, e.marine.locked, dt, 5.0);
            e.tell = (p.windup - e.marine.age).max(0.0);
            if e.marine.age >= p.windup {
                e.marine.locked = direction;
                e.marine.enter(Phase::Jet); e.tell = 0.0;
            }
        }
        Phase::Jet => {
            direction = e.marine.locked;
            speed = p.jet * if e.slow > 0.0 { 0.5 } else { 1.0 };
            if e.marine.age >= 0.42 { e.marine.enter(Phase::Capture); }
        }
        Phase::Capture => {
            // Feeding tentacles project forward. No homing after commitment,
            // no repeated damage while held in range, and walls cancel contact.
            let along = offset.dot(e.marine.locked);
            let lateral = (offset - e.marine.locked * along).length();
            if target && along >= 0.0 && along < p.length * 0.65 + 0.5 && lateral < p.length * 0.14 + 0.25 {
                hit = p.damage;
            }
            e.marine.enter(Phase::Recover);
            e.cooldown = p.recovery;
        }
        Phase::Recover => {
            if e.marine.age >= p.recovery {
                e.marine.enter(if e.health < e.max_health() * 0.25 { Phase::Escape } else { Phase::Cruise });
            }
        }
        Phase::Escape => {
            // Mantle-first escape: body still faces the threat, jet reverses.
            direction = -e.marine.heading;
            speed = p.jet * 0.65;
            if e.marine.age >= 0.8 { e.marine.enter(Phase::Recover); }
        }
    }
    let turn = if escaping {0.0} else {e.marine.heading.cross(direction).y / dt};
    e.marine.bank += ((-turn * 0.16).clamp(-0.22, 0.22) - e.marine.bank) * (1.0 - (-dt * 4.0).exp());
    let previous_heading = e.marine.heading;
    if !escaping {
        e.marine.heading = direction.normalize_or_zero();
    }
    let response = if matches!(e.marine.phase, Phase::Jet | Phase::Escape) {14.0} else {4.0};
    let velocity = e.velocity.lerp(direction * speed, 1.0 - (-dt * response).exp());
    if !swim(e, world, velocity, dt, p, previous_heading) {
        hit = 0.0;
    }
    e.marine.animate(p, dt);
    e.yaw = (-e.marine.heading.x).atan2(-e.marine.heading.z);
    (hit, -offset.normalize_or_zero() * hit)
}

pub(super) fn model(e: &Enemy, m: &mut Model) {
    let Some(p) = profile(e.kind) else { return; };
    let heading = if e.marine.heading.length_squared() > 0.5 { e.marine.heading } else { Vec3::NEG_Z };
    let roll = e.marine.bank + (e.marine.clock * 0.61).sin() * 0.025 * (1.0 - e.marine.fin_fold);
    rig::draw(m, e.pos, Quat::from_rotation_arc(Vec3::NEG_Z, heading) * Quat::from_rotation_z(roll), p, &e.marine, e.flash > 0.0);
}

/// Export the actual native rig without a window, GPU, world or save. Each
/// pose supplies its simulation state explicitly; this does not run combat.
pub(crate) fn export_art(folder: &std::path::Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(folder)?;
    let mut frames = Vec::new();
    for (index,p) in PROFILES.iter().enumerate() {
        for (label,phase) in [("Cruise",Phase::Cruise),("Prepare",Phase::Prepare),("Jet",Phase::Jet),
            ("Capture",Phase::Capture),("Recover",Phase::Recover),("Escape",Phase::Escape)] {
            let state=State {phase,age:p.windup*0.8,clock:0.37,heading:Vec3::NEG_Z,
                extension:if matches!(phase,Phase::Jet|Phase::Capture) {1.0} else if phase==Phase::Recover {0.35} else {0.0},
                contraction:if matches!(phase,Phase::Jet|Phase::Escape) {-0.12} else if phase==Phase::Prepare {0.10} else {0.0},
                fin_fold:if matches!(phase,Phase::Jet|Phase::Escape) {1.0} else {0.0},
                threat:if phase==Phase::Prepare {0.8} else {0.0},
                ..State::default()};
            let mut mesh=Model::with_vertices(1.0,Vec::with_capacity(6000));
            rig::draw(&mut mesh,Vec3::ZERO,Quat::IDENTITY,p,&state,false);
            let vertices: Vec<_> = mesh.vertices.iter().map(|v| {
                let pos=Vec3::from_array(v.pos)/p.length;
                serde_json::json!([pos.to_array(),v.normal,v.color])
            }).collect();
            let file=format!("{}-{}.json",900+index,label.to_lowercase());
            std::fs::write(folder.join(&file),serde_json::to_vec(&vertices)?)?;
            frames.push(serde_json::json!({"kind":900+index,"pose":label,"file":file,"triangles":vertices.len()/3}));
        }
    }
    std::fs::write(folder.join("index.json"),serde_json::to_vec_pretty(&serde_json::json!({
        "moduleSource":include_str!("marine.rs"),"rigSource":include_str!("marine/rig.rs"),"frames":frames,
        "scope":"Actual native rig vertices; CPU design rendering, not a gameplay capture"
    }))?)?;
    println!("Exported {} native marine poses to {}",frames.len(),folder.display());
    Ok(())
}
