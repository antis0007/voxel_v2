//! Hostiles that rise in the dark in a ring around the player and leave when far.
//!
//! Spawns are a pure function of the world seed, the player's chunk and a pass
//! counter, so two runs from the same state spawn the same bodies in the same
//! places. Night bodies carry `NIGHT_Z` as their site row and never write a
//! site record, so they leave nothing in the save.
use super::{Adventure, Enemy, MAX_ENEMIES, World, bestiary, difficulty::Difficulty, flying, free, habitat, is_boss, mobs, wildlife};
use crate::world::BlockId;
use engine_core::{Budget, hash::hash_u32};
use glam::{IVec3, Vec3};

mod roof;

pub(super) const NIGHT_Z: i32 = -29;
pub(super) const RING_MIN_M: f32 = 24.0;
pub(super) const RING_MAX_M: f32 = 44.0;
pub(super) const DESPAWN_M: f32 = 64.0;
/// No new body within `AREA_M` of this many night bodies.
pub(super) const AREA_M: f32 = 16.0;
pub(super) const AREA_CAP: usize = 2;
/// A light source keeps this radius clear of spawns.
pub(super) const LIGHT_M: f32 = 10.0;
/// Candidate columns per pass: the deterministic half of the search bound.
const ATTEMPTS: u32 = 6;
/// Ground search above and below the player's feet.
const SEARCH_M: f32 = 12.0;
/// Opaque cover overhead that counts as darkness by day.
const ROOF_M: f32 = 2.0;
const ROOF_SCAN_M: f32 = 24.0;

/// Spawn pass counter; not saved, as night bodies are not saved either.
#[derive(Clone, Debug, Default)]
pub(crate) struct State {
    passes: u32,
    roofs: roof::Cache,
}

/// Night bodies alive at once around the player.
pub(super) fn cap(level: Difficulty) -> usize {
    match level {
        Difficulty::Peaceful => 0,
        Difficulty::Normal => 4,
        Difficulty::Hard => 7,
    }
}

/// Daytime bodies only rise under cover; half the night cap keeps caves from
/// being as crowded as the open ground after dark.
fn limit(level: Difficulty, night: bool) -> usize {
    if night { cap(level) } else { cap(level) / 2 }
}

pub(super) fn is_night_body(e: &Enemy) -> bool {
    e.site.z == NIGHT_Z
}

/// Anything Peaceful removes: not a farm resident, grazer or awakened boss.
pub(super) fn hostile(e: &Enemy) -> bool {
    e.habitat.is_none() && e.hostile() && !is_boss(e.kind)
}

/// Dead night bodies leave quietly: no record, loot or site completion.
pub(super) fn reap(enemies: &mut Vec<Enemy>) {
    enemies.retain(|e| !is_night_body(e) || e.health > 0.0);
}

/// Resolve transient night deaths before removing them; never create a site
/// clear record. An exploded seed pod has already scattered in the blast.
pub(super) fn fall(adv: &mut Adventure, world: &mut World) {
    use crate::world::inventory::{DroppedStack, ItemStack};
    for e in adv.enemies.iter().filter(|e| is_night_body(e) && e.health <= 0.0) {
        if e.attack == mobs::ATTACK_SPENT && e.kind == mobs::CREEPER { continue; }
        super::sound(&mut adv.sounds, super::Cue::Defeat, Some(e.center()), 0.65);
        if adv.remains.len() < 24 {
            adv.remains.push(super::Remains {
                pos: e.center(),
                kind: e.kind,
                life: 1.4,
                yaw: e.yaw,
                vel: e.knock,
                spin: glam::Vec3::new(0.0, 0.6, 2.4),
                pitch: 0.0,
                roll: 0.0,
                age: 0.0,
                settled: false,
                floor: e.pos.y,
            });
        }
        let Some(species) = bestiary::species(e.kind) else { continue };
        let looting = looting_ranks(adv, world);
        for (i, drop) in species.drops.iter().enumerate() {
            let h = hash_u32(world.seed ^ e.slot ^ (i as u32).wrapping_mul(0x9e37_79b9));
            let mut count = drop.min + h % (drop.max.saturating_sub(drop.min) + 1);
            if looting > 0 && drop.max > 0 {
                // Looting: 0..=ranks extra per stack from a second seeded roll.
                count += hash_u32(h ^ 0x27d4_eb2f) % (looting + 1);
            }
            let mut item = drop.item;
            if let (true, Some(cooked), crate::world::inventory::Item::Food(_)) = (e.status.burn > 0.0 && world.rules.systems.enabled("kill_method_yields"), species.cooked, item) {
                item = cooked;
            }
            if count > 0 && world.inventory.dropped.len() < 1024 {
                world.inventory.dropped.push(DroppedStack { pos: e.center(), stack: ItemStack::new(item, count) });
            }
        }
        if let Some((item, mut count)) = bestiary::roll_table(species.pool, world.seed, e.slot) {
            if looting > 0 {
                count += hash_u32(world.seed ^ e.slot ^ 0x70_01) % (looting + 1);
            }
            if world.inventory.dropped.len() < 1024 {
                world.inventory.dropped.push(DroppedStack { pos: e.center(), stack: ItemStack::new(item, count) });
            }
        }
    }
}

/// Looting ranks on the held assembled tool; 0 outside survival forging.
pub(super) fn looting_ranks(adv: &Adventure, world: &World) -> u32 {
    if adv.creative || !world.rules.systems.enabled("forging") { return 0; }
    let Some(Some(stack)) = world.inventory.hotbar.get(adv.hand_slot) else { return 0 };
    let crate::world::inventory::Item::Assembled { id, .. } = stack.item else { return 0 };
    let Some(tool) = adv.tool_bank.get(id as usize).filter(|t| !t.is_broken()) else { return 0 };
    engine_tools::modifiers::stat(tool, "looting", 0.0).clamp(0.0, 8.0) as u32
}

impl Adventure {
    /// Read-only night state for the `night_probe` dev op.
    pub(crate) fn night_probe_json(&self, world: &World, position: Option<[f32; 3]>) -> serde_json::Value {
        let bodies: Vec<_> = self.enemies.iter().filter(|e| is_night_body(e)).collect();
        let positions: Vec<_> = bodies.iter().take(16).map(|e| { let c = e.center(); [c.x, c.y, c.z] }).collect();
        let mut v = serde_json::json!({
            "night_z": NIGHT_Z, "ring_min_m": RING_MIN_M, "ring_max_m": RING_MAX_M, "despawn_m": DESPAWN_M,
            "area_m": AREA_M, "area_cap": AREA_CAP, "light_m": LIGHT_M,
            "cap": cap(self.difficulty), "night_bodies": bodies.len(), "positions": positions,
            "creative": self.creative, "forging": world.rules.systems.enabled("forging"),
            "looting_ranks": looting_ranks(self, world), "dropped": world.inventory.dropped.len(),
        });
        if let Some(o) = v.as_object_mut() {
            let night = world.world_type.realm() == Some(engine_voxel::RealmKind::Gloaming)
                || crate::world::bed::is_night(world.sandbox.climate.time_of_day());
            o.insert("is_night".into(), serde_json::json!(night));
            o.insert("limit".into(), serde_json::json!(limit(self.difficulty, night)));
            o.insert("mob_spawning".into(), serde_json::json!(world.rules.mob_spawning));
            o.insert("passes".into(), serde_json::json!(self.night.passes));
            o.insert("within_limit".into(), serde_json::json!(bodies.len() <= limit(self.difficulty, night)));
            o.insert("peaceful".into(), serde_json::json!(self.difficulty == Difficulty::Peaceful));
            let max_near = bodies.iter().map(|a| bodies.iter().filter(|b| flat(a.pos - b.pos).length() < AREA_M).count()).max().unwrap_or(0);
            o.insert("max_near_area".into(), serde_json::json!(max_near));
            o.insert("hostile_total".into(), serde_json::json!(self.enemies.iter().filter(|e| hostile(e)).count()));
            o.insert("wild_total".into(), serde_json::json!(self.enemies.iter().filter(|e| e.habitat.is_none() && !wildlife::passive(e.kind)).count()));
            let wild = self.enemies.iter().filter(|e| e.habitat.is_none() && !wildlife::passive(e.kind)).count();
            o.insert("wild_within_max".into(), serde_json::json!(wild <= MAX_ENEMIES));
            o.insert("area_cap_ok".into(), serde_json::json!(max_near <= AREA_CAP.max(1) || bodies.len() <= AREA_CAP));
            o.insert("bodies_lit".into(), serde_json::json!(bodies.iter().filter(|e| lit(world, e.center())).count()));
            o.insert("bodies_within_despawn".into(), serde_json::json!(bodies.len() <= self.enemies.len()));
        }
        if let (Some(p), Some(o)) = (position, v.as_object_mut()) {
            let pos = Vec3::new(p[0], p[1], p[2]);
            o.insert("lit".into(), serde_json::json!(lit(world, pos)));
        }
        v
    }

    pub(crate) fn report_night_roof_stats(&self) {
        let stats = self.night.roofs.stats;
        println!("[night-roof] queries={} mask_hits={} mask_builds={} resident_reads={} scalar_reads={}",
            stats.queries, stats.mask_hits, stats.mask_builds, stats.resident_reads, stats.scalar_reads);
    }
}

/// One spawn pass at `feet` (metres). Runs once per adventure spawn second.
pub(super) fn tick(adv: &mut Adventure, world: &World, feet: Vec3, _budget: Budget) {
    adv.night.passes = adv.night.passes.wrapping_add(1);
    if adv.difficulty == Difficulty::Peaceful {
        // Residents are saved herd members: calm them instead of removing them.
        for e in adv.enemies.iter_mut() {
            if wildlife::passive(e.kind) {
                e.provoked = false;
            }
        }
        adv.enemies.retain(|e| !hostile(e));
        return;
    }
    adv.enemies
        .retain(|e| !is_night_body(e) || flat(e.pos - feet).length() < DESPAWN_M);
    let realm = world.world_type.realm();
    let night = realm == Some(engine_voxel::RealmKind::Gloaming)
        || crate::world::bed::is_night(world.sandbox.climate.time_of_day());
    if !night {
        daylight(adv, world);
    }
    if !world.rules.mob_spawning {
        return;
    }
    let alive = adv.enemies.iter().filter(|e| is_night_body(e)).count();
    let wild = adv.enemies.iter().filter(|e| e.habitat.is_none() && !wildlife::passive(e.kind)).count();
    if alive >= limit(adv.difficulty, night) || wild >= MAX_ENEMIES {
        return;
    }
    let s = world.voxel_scale.meters();
    let cfg = world.sample_config();
    let shrine = (realm == Some(engine_voxel::RealmKind::Gloaming))
        .then(|| engine_worldgen::gloaming::shrine_pool(cfg.generator_version))
        .flatten()
        .map(|(centre, _)| flat(centre))
        .filter(|&centre| flat(feet).distance_squared(centre) < 13.0_f32.powi(2));
    // The ordinary encounter ring skips over most of the flooded court.
    // Watch its outer bank while visiting the shrine, with usual light and
    // gate protection and enough room between the player and a new enemy.
    let (ring_min, ring_max) = if shrine.is_some() { (15.0, 28.0) } else { (RING_MIN_M, RING_MAX_M) };
    // Fresh planets have no floors in orbit. Skip the surface biome and
    // voxel probes when the entire spawn search is above the build volume.
    if cfg.world_type == crate::world::WorldType::Planet
        && feet.y > cfg.world_y(cfg.max_world_y()) + SEARCH_M + s
        && world.orbital.habitats.habitats.is_empty()
    {
        return;
    }
    let chunk = (feet / (s * crate::world::CHUNK_SIZE as f32)).floor().as_ivec3();
    let pass = hash_u32(world.seed ^ adv.night.passes.wrapping_mul(0x9e37_79b9))
        ^ hash_u32((chunk.x as u32).wrapping_mul(0x85eb_ca6b) ^ (chunk.z as u32).wrapping_mul(0xc2b2_ae35));
    for attempt in 0..ATTEMPTS {
        let h = hash_u32(pass ^ attempt.wrapping_mul(0x27d4_eb2f));
        let angle = (h & 0xffff) as f32 / 65536.0 * std::f32::consts::TAU;
        let radius = ring_min + ((h >> 16) & 0xff) as f32 / 255.0 * (ring_max - ring_min);
        let column = feet + Vec3::new(angle.cos(), 0.0, angle.sin()) * radius;
        // The habitat is read at the player's height in this column; the body
        // then lands on the nearest floor there.
        let probe = (column / s).floor().as_ivec3();
        let mut trace = crate::gameplay_trace::Trace::new();
        let covered = !realm.is_some_and(|kind| kind.has_sky())
            && roofed_cached(&mut adv.night.roofs, world, probe);
        trace.mark("night-roof");
        let mut ctx = habitat::Context::at(world, probe, night, covered);
        if shrine.is_some_and(|centre| flat(column).distance_squared(centre) < 21.0_f32.powi(2)) {
            ctx.biome = Some(engine_worldgen::landscape::Biome::OvergrownGardens);
        }
        // Without a recorded spawn point the land counts as home ground.
        let from_spawn = adv.realm_spawn().point.map_or(0.0, |p| flat(column - p).length());
        let depth = if ctx.realm == habitat::Realm::Underground { habitat::depth_m(world, probe) } else { 0.0 };
        ctx.danger = habitat::danger_below(from_spawn, ctx.biome, depth);
        trace.mark("night-habitat");
        // DS-14: depth-banded deep-sea bodies, only with the world switch on and
        // the DS-08 marine release gate open. Same caps as night bodies; a
        // crowded or too-near pick is skipped, never queued.
        if crate::world::habitats::natural_marine_spawns_released(world) {
            if let Some((kind, pos)) = super::marine::natural_spawn(world, probe, hash_u32(h ^ 0x0d5e_a14b) as u64) {
                let crowded = adv.enemies.iter().filter(|e| is_night_body(e) && (e.pos - pos).length() < AREA_M).count() >= AREA_CAP;
                let min_sq = (24.0 * s).powi(2);
                let clear = flat(pos - feet).length_squared() >= min_sq
                    && world.multiplayer.as_ref().is_none_or(|c| c.players.iter().filter(|p| p.alive).all(|p| flat(pos - p.feet).length_squared() >= min_sq));
                if !crowded && clear {
                    let cell = (pos / s).floor().as_ivec3();
                    adv.enemies.push(Enemy::new(IVec3::new(cell.x, cell.z, NIGHT_Z), adv.night.passes, kind, pos, 0));
                    return;
                }
            }
        }
        let Some(kind) = habitat::pick(&ctx, hash_u32(h ^ 0x5bd1_e995), hostile_kind) else { continue };
        let candidate = ground(world, column, feet.y, kind);
        trace.mark("night-ground");
        // One ground search per pass: in fresh terrain each search samples the
        // generator on the frame thread, and six of them cost tens of ms a step.
        // A miss waits for the next pass, which hashes a new ring position.
        let Some((cell, pos)) = candidate else { return };
        let crowded = adv
            .enemies
            .iter()
            .filter(|e| is_night_body(e) && (e.pos - pos).length() < AREA_M)
            .count()
            >= AREA_CAP;
        let night_cap = night || wild_by_day(ctx.danger);
        let spawn_clear = |candidate| {
            let min_distance_sq = (24.0 * s).powi(2);
            flat(candidate - feet).length_squared() >= min_distance_sq
                && world.multiplayer.as_ref().is_none_or(|context| {
                    context.players.iter().filter(|p| p.alive).all(|p| {
                        flat(candidate - p.feet).length_squared() >= min_distance_sq
                    })
                })
                && !lit(world, candidate)
        };
        let blocked = crowded || gate_refuge(world, pos)
            || (shrine.is_some() && adv.safety_guards(pos))
            || engine_worldgen::fernwake::refuge(&cfg, pos)
            || !spawn_clear(pos) || !(night_cap || open_sky_patrol(world) || roofed_cached(&mut adv.night.roofs, world, cell));
        trace.mark("night-safety");
        if blocked {
            continue;
        }
        let site = IVec3::new(cell.x, cell.z, NIGHT_Z);
        // Dangerous land fields tougher bodies: tiers 2 and 3 each add a step.
        let mut menace = u8::from(adv.difficulty == Difficulty::Hard) + ctx.danger.saturating_sub(1).min(2);
        // A seeded mutation row (assets/mutations.ron) adds one tougher step to the lead body.
        if world.rules.systems.enabled("creature_mutations") {
            if let Some(m) = habitat::mutation(kind, hash_u32(h ^ 0x9e37_79b9)) {
                // One step per 50% of extra health or damage (at least one).
                let extra = m.health_pct.max(m.damage_pct).saturating_sub(100) / 50;
                menace = menace.saturating_add(extra.clamp(1, 3) as u8);
            }
        }
        adv.enemies.push(Enemy::new(site, adv.night.passes, kind, pos, menace));
        // Packs in dangerous land rise by day under the same rule as their lead.
        pack(adv, world, h, kind, pos, cell, night_cap, menace, spawn_clear);
        return;
    }
}

fn gate_refuge(world: &World, pos: Vec3) -> bool {
    world.world_type.realm().is_some_and(|kind| kind.has_sky())
        && flat(pos).length_squared() < 16.0_f32.powi(2)
}

fn open_sky_patrol(world: &World) -> bool {
    world.world_type.realm() == Some(engine_voxel::RealmKind::Highfold)
}

/// Bodies that rise beside the first one, within `PACK_M`, up to the species
/// pack size and the night cap. Pack members share the area, not the crowd rule.
const PACK_M: f32 = 3.5;
#[allow(clippy::too_many_arguments)]
fn pack(adv: &mut Adventure, world: &World, h: u32, kind: u32, pos: Vec3, cell: IVec3, night: bool, menace: u8, spawn_clear: impl Fn(Vec3) -> bool) {
    let size = bestiary::species(kind).map_or(0, |s| s.pack);
    for extra in 1..u32::from(size.max(1)) {
        if adv.enemies.iter().filter(|e| is_night_body(e)).count() >= limit(adv.difficulty, night) {
            return;
        }
        let k = hash_u32(h ^ extra.wrapping_mul(0x1656_67b1));
        let angle = (k & 0xffff) as f32 / 65536.0 * std::f32::consts::TAU;
        let radius = 1.2 + ((k >> 16) & 0xff) as f32 / 255.0 * (PACK_M - 1.2);
        let column = pos + Vec3::new(angle.cos(), 0.0, angle.sin()) * radius;
        let Some((c, p)) = ground(world, column, pos.y, kind) else { continue };
        if gate_refuge(world, p) || engine_worldgen::fernwake::refuge(&world.sample_config(), p)
            || !spawn_clear(p) || !(night || open_sky_patrol(world) || roofed_cached(&mut adv.night.roofs, world, c)) {
            continue;
        }
        let site = IVec3::new(cell.x, cell.z, NIGHT_Z);
        adv.enemies.push(Enemy::new(site, adv.night.passes.wrapping_add(extra << 20), kind, p, menace));
    }
}

/// Daylight burns the bodies whose row says so unless cover shields them.
fn daylight(adv: &mut Adventure, world: &World) {
    let s = world.voxel_scale.meters();
    for e in &mut adv.enemies {
        if !is_night_body(e) || e.health <= 0.0 || !bestiary::species(e.kind).is_some_and(|sp| sp.burns) {
            continue;
        }
        let cell = ((e.pos + Vec3::Y * 0.5) / s).floor().as_ivec3();
        if !roofed_cached(&mut adv.night.roofs, world, cell) {
            e.hurt(mobs::DAY_BURN);
            e.status.burn = e.status.burn.max(1.2);
            e.flash = e.flash.max(0.1);
        }
    }
}

/// Open-ground daylight keeps hostiles away only below the danger day tier.
fn wild_by_day(danger: u8) -> bool {
    danger >= habitat::day_tier()
}

fn flat(v: Vec3) -> glam::Vec2 {
    glam::Vec2::new(v.x, v.z)
}

/// Kinds the spawn table may raise against the player: never a grazer, a
/// resident or a neutral.
fn hostile_kind(kind: u32) -> bool {
    !wildlife::passive(kind) && !bestiary::species(kind).is_some_and(|s| s.neutral)
}

/// Nearest open air on solid ground in `column`, searched outward from `feet_y`.
/// Returns the cell and the body's feet in metres; flyers hover above it.
fn ground(world: &World, column: Vec3, feet_y: f32, kind: u32) -> Option<(IVec3, Vec3)> {
    let s = world.voxel_scale.meters();
    let (x, z) = ((column.x / s).floor() as i32, (column.z / s).floor() as i32);
    let base = (feet_y / s).floor() as i32;
    let reach = (SEARCH_M / s).ceil() as i32;
    let world_floor = world.sample_config().min_world_y();
    let mut read = world.column_reader(x, z);
    for i in 0..=2 * reach {
        let dy = if i % 2 == 0 { i / 2 } else { -(i + 1) / 2 };
        let cell = IVec3::new(x, base + dy, z);
        let floor = cell.y - 1;
        // Keep collision's bedrock plane while sharing the terrain column
        // sample across all procedural reads in the search.
        if read(cell.y) != BlockId::Air {
            continue;
        }
        if floor > world_floor {
            let support = read(floor);
            if !support.is_solid() || !support.is_opaque() {
                continue;
            }
        }
        let feet = (cell.as_vec3() + Vec3::new(0.5, 0.0, 0.5)) * s;
        let pos = if flying(kind) { feet + Vec3::Y * 2.5 } else { feet };
        if free(world, pos, kind) {
            return Some((cell, pos));
        }
    }
    None
}

/// Within `LIGHT_M` of a placed light that can reach this point through air.
/// A one-cell step to either side still counts, so light bends around a corner
/// and a solid wall still leaves the far room dark.
pub(super) fn lit(world: &World, pos: Vec3) -> bool {
    let s = world.voxel_scale.meters();
    let chunk_m = s * crate::world::CHUNK_SIZE as f32;
    let lo = ((pos - Vec3::splat(LIGHT_M)) / chunk_m).floor().as_ivec3();
    let hi = ((pos + Vec3::splat(LIGHT_M)) / chunk_m).floor().as_ivec3();
    for cz in lo.z..=hi.z {
        for cy in lo.y..=hi.y {
            for cx in lo.x..=hi.x {
                let Some(chunk) = world.chunks.get(&IVec3::new(cx, cy, cz)) else { continue };
                let near = chunk.torches.iter().any(|&q| {
                    let torch = (q.as_vec3() + Vec3::splat(0.5)) * s;
                    (torch - pos).length() < LIGHT_M
                        && world.get(q).is_light_source()
                        && light_reaches(world, pos, torch)
                });
                if near {
                    return true;
                }
            }
        }
    }
    false
}

fn light_reaches(world: &World, from: Vec3, torch: Vec3) -> bool {
    if !crate::world::trace::opaque_between(world, from, torch) {
        return true;
    }
    let delta = torch - from;
    let mut side = delta.cross(Vec3::Y);
    if side.length_squared() < 1e-6 {
        side = delta.cross(Vec3::X);
    }
    if side.length_squared() < 1e-6 {
        return false;
    }
    let side = side.normalize() * world.voxel_scale.meters() * 0.95;
    let open = |p: Vec3| {
        let cell = (p / world.voxel_scale.meters()).floor().as_ivec3();
        !world.get(cell).is_opaque() && !crate::world::trace::opaque_between(world, p, torch)
    };
    open(from + side) || open(from - side)
}

/// Opaque cover of at least `ROOF_M` above `cell`: a cave or a roof.
fn roofed_cached(cache: &mut roof::Cache, world: &World, cell: IVec3) -> bool {
    let s = world.voxel_scale.meters();
    cache.covered(world, cell, (ROOF_SCAN_M / s).ceil() as u32, (ROOF_M / s).ceil() as u32)
}

/// Perception reads cover through the same cache as the daylight burn.
pub(super) fn sheltered(state: &mut State, world: &World, cell: IVec3) -> bool {
    roofed_cached(&mut state.roofs, world, cell)
}

#[cfg(test)]
fn roofed(world: &World, cell: IVec3) -> bool {
    roofed_cached(&mut roof::Cache::default(), world, cell)
}

#[cfg(test)]
#[path = "night_tests.rs"]
mod tests;
