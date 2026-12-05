//! Weather in play near the player: snow cover and still-water ice in cold
//! precipitation, and lightning in thunderstorms.
//!
//! Every roll hashes the world seed with the farming clock, the fixed-step
//! counter the save keeps, so replaying the same steps makes the same edits.
//! Nothing here is saved: snow and ice are ordinary blocks once placed.
use super::{Budget, STEP_SECONDS, sandbox::ThermalCell};
use crate::audio::{Cue, Event};
use crate::player::Player;
use crate::world::{
    BlockId as B, ChunkData, DayNightCycle, LightingState, World, adventure::death::Cause,
    chunk_coord_from_world_block as chunk_of, effects, synoptic,
};
use engine_core::hash::hash_u32;
use glam::{IVec3, Vec2, Vec3, Vec3Swizzles};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

/// Columns rolled per fixed step, about 480 a second.
const COLUMNS_PER_STEP: u32 = 4;
const RADIUS_M: f32 = 48.0;
/// Columns are scanned down from this far above the player; a roof higher up is not seen.
const SCAN_UP_M: f32 = 24.0;
const SCAN_DOWN_M: f32 = 32.0;
pub(crate) const SNOW_BELOW_C: f32 = 0.0;
/// Snow settles only where the day's mean air is this cold: a frosty night
/// over a mild meadow does not leave white slabs on the grass.
const SNOW_MEAN_BELOW_C: f32 = 1.0;
const MELT_ABOVE_C: f32 = 0.0;
const FREEZE_BELOW_C: f32 = -4.0;
const THAW_ABOVE_C: f32 = 0.0;
/// Torch light at which snow melts, Minecraft's block light 12 on a 0..15 scale.
const TORCH_MELT: u8 = 11;
/// Chances per sampled column, per mille. Settling scales with precipitation.
const SETTLE_PER_MILLE: f32 = 300.0;
const MELT_PER_MILLE: u32 = 250;
const FREEZE_PER_MILLE: u32 = 120;
const THAW_PER_MILLE: u32 = 120;
/// Cumulonimbus share from which a storm throws lightning.
pub const THUNDER_CUMULONIMBUS: f32 = 0.7;
/// One strike per this many fixed steps on average: 20 s at 120 Hz.
const STRIKE_STEPS: u32 = 2400;
const STRIKE_RANGE_M: f32 = 64.0;
const STRIKE_HIT_M: f32 = 2.5;
const STRIKE_DAMAGE: f32 = 25.0;
const FLASH_SECONDS: f32 = 0.4;
const DIRTY_LIMIT: usize = 2048;
/// Wall time per fixed step for the column scan.

/// Runtime storm state kept beside the day clock.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pulse {
    flash_s: f32,
    /// Farming clock of the last weather step. A peer whose clock does not
    /// advance never repeats a strike.
    last_clock: Option<u64>,
}

impl Pulse {
    /// Lightning flash strength, 0..1.
    pub fn flash(self) -> f32 {
        (self.flash_s / FLASH_SECONDS).clamp(0.0, 1.0)
    }
}

/// Rain or snow amount, 0..1, from the cumulonimbus share. Matches the rain bed.
pub fn precipitation(cumulonimbus: f32) -> f32 {
    ((cumulonimbus - 0.10) / 0.65).clamp(0.0, 1.0)
}

/// Rain or snow share reaching the ground at `xz_m`. Near the camera this is
/// the drawn cloud field (`weather::local_rain`), so precipitation starts and
/// stops with the bank overhead; elsewhere the regional storm share stands in.
pub fn local_precipitation(day: &DayNightCycle, planet: synoptic::Planet, xz_m: Vec2) -> f32 {
    crate::world::local_rain(xz_m)
        .unwrap_or_else(|| precipitation(local_cumulonimbus(day, planet, xz_m)))
}

/// Cumulonimbus share over world point `xz_m`: the day's share, raised in storm
/// cores and cut over dry ground (`world::ground_controls`). On a planet world the storms are the shell's catalogue (`synoptic::regional_at`).
pub fn local_cumulonimbus(day: &DayNightCycle, planet: synoptic::Planet, xz_m: Vec2) -> f32 {
    match planet {
        Some(cfg) => crate::world::ground_controls(day, cfg, xz_m.as_dvec2()).cumulonimbus,
        None => synoptic::controls_at(day.cloud_controls(), None, xz_m.as_dvec2(), synoptic::days(day), day.weather_seed()).cumulonimbus,
    }
}

/// Thunder share near a tornado: its parent supercell strikes often, so the
/// share rises toward full as the core nears.
fn tornado_thunder(cumulonimbus: f32, tornado: f32) -> f32 {
    if tornado <= 0.0 { cumulonimbus } else { cumulonimbus.max(THUNDER_CUMULONIMBUS + (1.0 - THUNDER_CUMULONIMBUS) * tornado) }
}

fn roll(seed: u32, clock: u64, salt: u32) -> u32 {
    hash_u32(seed ^ hash_u32(clock as u32 ^ hash_u32((clock >> 32) as u32 ^ salt)))
}

fn cells(metres: f32, scale: f32) -> i32 {
    (metres / scale).round().max(1.0) as i32
}

/// Runs one fixed step of weather near the player.
pub(crate) fn tick(world: &mut World, player: &Player, day: &mut DayNightCycle, budget: Budget) {
    day.storm.flash_s = (day.storm.flash_s - STEP_SECONDS).max(0.0);
    let clock = world.farming.clock;
    if world.ca_view.is_some() || day.storm.last_clock == Some(clock) {
        return;
    }
    day.storm.last_clock = Some(clock);
    let centre = player.pos.floor().as_ivec3();
    let scale = world.voxel_scale.meters();
    let planet = Some(world.sample_config());
    let xz_m = player.pos.xz() * scale;
    let cumulonimbus = local_cumulonimbus(day, planet, xz_m);
    cover(world, centre, precipitation(cumulonimbus), clock, budget);
    let tornado = synoptic::tornado_at(planet, xz_m.as_dvec2(), synoptic::days(day), day.weather_seed());
    if let Some(column) = strike_column(world.seed, clock, centre, scale, tornado_thunder(cumulonimbus, tornado)) {
        let drawn = drawn_to_holder(world, centre, clock);
        let column = if drawn { centre } else { column };
        strike(world, player.pos, day, column);
        if drawn {
            // The current arcs from the conductive holder to creatures close by.
            let from = player.pos * scale;
            // `enemies` is a Vec, so this visits creatures in a fixed order.
            for e in world.adventure.enemies.iter_mut() {
                if e.health > 0.0 && e.center().distance(from) < ARC_REACH_M {
                    e.hurt(ARC_DAMAGE);
                }
            }
        }
    }
}

/// Reach in metres and damage of the arc a drawn strike throws at nearby creatures.
const ARC_REACH_M: f32 = 4.0;
const ARC_DAMAGE: f32 = 6.0;

/// Share of strikes, per mille, a conductive tool held under open sky draws onto its holder.
const CONDUCTIVE_DRAW_PER_MILLE: u32 = 600;

/// Whether this step's strike lands on the player: the held assembly is
/// Conductive, tool forging is on, and no block stands over the player's column.
fn drawn_to_holder(world: &World, centre: IVec3, clock: u64) -> bool {
    world.rules.systems.enabled("forging")
        && world.adventure.blade.conductive
        && roll(world.seed, clock, 0x7417_C0DE) % 1000 < CONDUCTIVE_DRAW_PER_MILLE
        && surface(world, centre, world.voxel_scale.meters()).is_some_and(|top| top.y < centre.y)
}

/// Near ring radius of the opt-in column quota (`--storms-column-quota`), processed first.
const QUOTA_NEAR_M: f32 = 64.0;
/// Outer edge of the far ring the quota walks round-robin.
const QUOTA_FAR_M: f32 = 96.0;
/// Far ring columns visited per fixed step; the rest wait for later steps.
pub(crate) const QUOTA_FAR_CAP: u32 = 64;

static COLUMN_QUOTA: AtomicBool = AtomicBool::new(false);
static QUOTA_NEAR_DONE: AtomicU32 = AtomicU32::new(0);
static QUOTA_FAR_DONE: AtomicU32 = AtomicU32::new(0);
static QUOTA_DEFERRED: AtomicU32 = AtomicU32::new(0);
static QUOTA_STEP_US: AtomicU64 = AtomicU64::new(0);
static QUOTA_FAR_SCANNED: AtomicU32 = AtomicU32::new(0);
static QUOTA_DIRTY_CUT: AtomicU32 = AtomicU32::new(0);

/// Rolls left unprocessed in the last quota step because the dirty voxel limit was reached.
pub fn storms_column_quota_dirty_cut() -> u32 {
    QUOTA_DIRTY_CUT.load(Ordering::Relaxed)
}

/// Far ring columns that passed their chance roll and were scanned in the last quota step.
pub fn storms_column_quota_far_scanned() -> u32 {
    QUOTA_FAR_SCANNED.load(Ordering::Relaxed)
}

/// Turns the near-first weather column quota on or off. Parsed once at startup; default off.
pub fn set_storms_column_quota(on: bool) {
    COLUMN_QUOTA.store(on, Ordering::Relaxed);
}

pub fn storms_column_quota_enabled() -> bool {
    COLUMN_QUOTA.load(Ordering::Relaxed)
}

/// Fixed steps per weather timing window: 10 s at 120 Hz.
const STEP_WINDOW: u64 = 1200;
static STEP_SUM: AtomicU64 = AtomicU64::new(0);
static STEP_MAX: AtomicU64 = AtomicU64::new(0);
static STEP_COUNT: AtomicU64 = AtomicU64::new(0);
static WINDOW_MEAN: AtomicU64 = AtomicU64::new(0);
static WINDOW_MAX: AtomicU64 = AtomicU64::new(0);
static WINDOW_QUOTA_ON: AtomicBool = AtomicBool::new(false);
static WINDOWS_DONE: AtomicU64 = AtomicU64::new(0);

/// Wall time of the last weather step, measurement only (never feeds the simulation).
/// Recorded with the quota on or off so the two can be compared over a full window.
pub(crate) fn note_storm_step_us(us: u64) {
    QUOTA_STEP_US.store(us, Ordering::Relaxed);
    let sum = STEP_SUM.fetch_add(us, Ordering::Relaxed).saturating_add(us);
    let max = STEP_MAX.fetch_max(us, Ordering::Relaxed).max(us);
    let count = STEP_COUNT.fetch_add(1, Ordering::Relaxed) + 1;
    if count >= STEP_WINDOW {
        WINDOW_MEAN.store(sum / count, Ordering::Relaxed);
        WINDOW_MAX.store(max, Ordering::Relaxed);
        WINDOW_QUOTA_ON.store(storms_column_quota_enabled(), Ordering::Relaxed);
        WINDOWS_DONE.fetch_add(1, Ordering::Relaxed);
        STEP_SUM.store(0, Ordering::Relaxed);
        STEP_MAX.store(0, Ordering::Relaxed);
        STEP_COUNT.store(0, Ordering::Relaxed);
    }
}

/// Weather step timing: last full window's mean and max us, whether the quota was on for it,
/// completed windows, and steps in the current window. Measurement only.
pub fn storm_step_window() -> (u64, u64, bool, u64, u64) {
    (
        WINDOW_MEAN.load(Ordering::Relaxed),
        WINDOW_MAX.load(Ordering::Relaxed),
        WINDOW_QUOTA_ON.load(Ordering::Relaxed),
        WINDOWS_DONE.load(Ordering::Relaxed),
        STEP_COUNT.load(Ordering::Relaxed),
    )
}

/// Last quota step: near columns scanned, far columns visited, far columns deferred, step us.
pub fn storms_column_quota_stats() -> (u32, u32, u32, u64) {
    (
        QUOTA_NEAR_DONE.load(Ordering::Relaxed),
        QUOTA_FAR_DONE.load(Ordering::Relaxed),
        QUOTA_DEFERRED.load(Ordering::Relaxed),
        QUOTA_STEP_US.load(Ordering::Relaxed),
    )
}

/// One quota step's columns as offsets from the player column: near ring rolls first, then
/// far ring columns from a seeded round-robin cursor, capped at `QUOTA_FAR_CAP`.
/// Each entry carries its chance roll. Pure in (seed, clock, scale).
pub(crate) struct QuotaPlan {
    pub near: Vec<(IVec3, u32)>,
    pub far: Vec<(IVec3, u32)>,
    pub far_visited: u32,
    pub deferred: u32,
    /// Far ring size in columns and this step's first round-robin index into it.
    pub far_total: u32,
    pub far_first: u64,
}

pub(crate) fn quota_plan(seed: u32, clock: u64, scale: f32) -> QuotaPlan {
    let rn = cells(QUOTA_NEAR_M, scale);
    let rf = cells(QUOTA_FAR_M, scale).max(rn + 1);
    let near_span = (2 * rn + 1) as u32;
    let mut near = Vec::with_capacity(COLUMNS_PER_STEP as usize);
    for i in 0..COLUMNS_PER_STEP {
        let h = roll(seed, clock, i);
        let chance = hash_u32(h ^ 0x5EED) % 1000;
        near.push((IVec3::new((h % near_span) as i32 - rn, 0, ((h >> 16) % near_span) as i32 - rn), chance));
    }
    // Far ring: the square annulus between the near and far edges, walked as rows of the
    // outer square with the near square skipped. Indices are mapped through a seeded start.
    let far_span = (2 * rf + 1) as u64;
    let total = far_span * far_span - u64::from(near_span) * u64::from(near_span);
    let cap = u64::from(QUOTA_FAR_CAP).min(total);
    let start = u64::from(hash_u32(seed ^ 0xFA4_C0DE));
    let mut far = Vec::new();
    for j in 0..cap {
        let k = (start + clock.wrapping_mul(cap) + j) % total;
        let Some(offset) = annulus_cell(k, rn, rf) else { continue };
        let h = roll(seed, clock, 0x8000_0000 | j as u32);
        // Sparse sampling keeps far work near one scan per step on average.
        if h % QUOTA_FAR_CAP != 0 {
            continue;
        }
        far.push((offset, hash_u32(h ^ 0x5EED) % 1000));
    }
    let far_first = (start + clock.wrapping_mul(cap)) % total.max(1);
    QuotaPlan { near, far, far_visited: cap as u32, deferred: (total - cap) as u32, far_total: total as u32, far_first }
}

/// The `k`th column of the square annulus (near square of radius `rn` removed).
fn annulus_cell(k: u64, rn: i32, rf: i32) -> Option<IVec3> {
    let outer = (2 * rf + 1) as u64;
    let inner = (2 * rn + 1) as u64;
    let band = (rf - rn) as u64;
    // Rows fully outside the near square, top band then bottom band.
    let full = band * outer;
    if k < full {
        return Some(IVec3::new((k % outer) as i32 - rf, 0, (k / outer) as i32 - rf));
    }
    let k = k - full;
    let side = band * 2;
    let middle = inner * side;
    if k < middle {
        let row = (k / side) as i32;
        let c = (k % side) as i32;
        let x = if c < band as i32 { c - rf } else { rn + 1 + (c - band as i32) };
        return Some(IVec3::new(x, 0, row - rn));
    }
    let k = k - middle;
    (k < full).then(|| IVec3::new((k % outer) as i32 - rf, 0, (k / outer) as i32 + rn + 1))
}

/// Rolls a bounded set of columns around `centre` for snow, melt, freeze and thaw.
pub(crate) fn cover(world: &mut World, centre: IVec3, rain: f32, clock: u64, budget: Budget) {
    let scale = world.voxel_scale.meters();
    let r = cells(RADIUS_M, scale);
    let span = (2 * r + 1) as u32;
    // Work is capped by fixed counts (COLUMNS_PER_STEP, DIRTY_LIMIT, scan span),
    // not wall time, so the outcome is identical on every machine.
    let _ = budget;
    let budget = Budget::UNBOUNDED;
    let quota = storms_column_quota_enabled().then(|| quota_plan(world.seed, clock, scale));
    let rolls: Vec<(IVec3, u32, bool)> = match &quota {
        Some(plan) => plan.near.iter().map(|&(o, c)| (o, c, true))
            .chain(plan.far.iter().map(|&(o, c)| (o, c, false))).collect(),
        None => (0..COLUMNS_PER_STEP).map(|i| {
            let h = roll(world.seed, clock, i);
            let o = IVec3::new((h % span) as i32 - r, 0, ((h >> 16) % span) as i32 - r);
            (o, hash_u32(h ^ 0x5EED) % 1000, true)
        }).collect(),
    };
    let mut near_done = 0u32;
    let mut far_scanned = 0u32;
    let mut changed = Vec::new();
    let roll_count = rolls.len();
    let mut dirty_cut = 0u32;
    for (i, (offset, chance, is_near)) in rolls.into_iter().enumerate() {
        if world.adventure.dirty_voxels.len() + changed.len() >= DIRTY_LIMIT {
            // Remaining rolls wait for a later step; near rolls come first, so far rolls are cut first.
            dirty_cut = u32::try_from(roll_count - i).unwrap_or(u32::MAX);
            break;
        }
        if chance >= MELT_PER_MILLE.max(FREEZE_PER_MILLE).max(THAW_PER_MILLE)
            && (chance as f32) >= SETTLE_PER_MILLE * rain
        {
            continue;
        }
        if is_near { near_done += 1 } else { far_scanned += 1 }
        let column = centre + offset;
        // Ambient weather follows resident terrain. Leave cold columns and
        // their neighbours to normal streaming instead of synchronously
        // generating terrain or reading region files from a fixed step.
        let Some(top) = scan(world, column, scale, false, budget) else { continue };
        let Some(block) = resident_block(world, top) else { continue };
        let ice_wake = crate::simulation::heat::storm_ice_wake_enabled();
        if ice_wake && block == B::Ice && warm_ice(world, top) {
            wake_ice(world, top);
        }
        let Some((at, expected, next)) = cover_change(world, top, block, rain, chance) else {
            continue;
        };
        if !world.chunks.contains_key(&chunk_of(at)) {
            continue;
        }
        if let Ok(commit) = effects::replace(world, at, expected, next) {
            commit.publish_voxel(world, &mut changed);
            let below = at - IVec3::Y;
            if ice_wake && expected == B::SnowLayer && next == B::Air
                && resident_block(world, below) == Some(B::Ice)
            {
                wake_ice(world, below);
            }
        }
    }
    world.adventure.dirty_voxels.extend(changed);
    if let Some(plan) = quota {
        QUOTA_NEAR_DONE.store(near_done, Ordering::Relaxed);
        QUOTA_FAR_DONE.store(plan.far_visited, Ordering::Relaxed);
        QUOTA_DEFERRED.store(plan.deferred, Ordering::Relaxed);
        QUOTA_FAR_SCANNED.store(far_scanned, Ordering::Relaxed);
        QUOTA_DIRTY_CUT.store(dirty_cut, Ordering::Relaxed);
    }
}

/// Bare surface ice under warm air or strong torch light (`stormicewake`).
fn warm_ice(world: &World, top: IVec3) -> bool {
    world.sandbox.cell(top + IVec3::Y).temperature > MELT_ABOVE_C || torch_light(world, top) >= TORCH_MELT
}

/// Wakes one ice cell into thermal activity and counts it when admitted.
fn wake_ice(world: &mut World, p: IVec3) {
    if world.activity.wake(p) {
        crate::simulation::heat::note_storm_ice_wake();
    }
}

fn resident_block(world: &World, p: IVec3) -> Option<B> {
    world.chunks.get(&chunk_of(p)).map(|chunk| {
        chunk.blocks[ChunkData::local_index(p.x, p.y, p.z)]
    })
}

fn resident(world: &mut World, p: IVec3, admitted: &mut bool) -> bool {
    let c = chunk_of(p);
    if world.chunks.contains_key(&c) {
        return true;
    }
    if *admitted {
        return false;
    }
    *admitted = true;
    world.admit_edit_chunk(c)
}

/// A block read without disk I/O: resident, or generated and never edited (one
/// generator call when `pristine`). `None` for an edited chunk paged out.
fn known(world: &World, p: IVec3, pristine: bool) -> Option<B> {
    let c = chunk_of(p);
    if let Some(block) = resident_block(world, p) {
        return Some(block);
    }
    if world.regions.view.records.contains_key(&c) {
        return None;
    }
    // Warm passes only melt what weather placed, which made its chunk resident;
    // untouched cells around it count as open air instead of a generator call.
    Some(if pristine { world.get(p) } else { B::Air })
}

/// Top non-empty cell of the column through `column`, scanned down from a fixed
/// height above it. `None` when that start cell is not open air.
pub(crate) fn surface(world: &World, column: IVec3, scale: f32) -> Option<IVec3> {
    scan(world, column, scale, true, Budget::UNBOUNDED)
}

/// [`surface`] that skips untouched chunks unless `pristine`, and gives up when
/// `budget` runs out mid-column.
fn scan(world: &World, column: IVec3, scale: f32, pristine: bool, budget: Budget) -> Option<IVec3> {
    let cfg = world.sample_config();
    let start = (column.y + cells(SCAN_UP_M, scale)).min(cfg.max_world_y() - 1);
    let floor = (column.y - cells(SCAN_DOWN_M, scale)).max(cfg.min_world_y());
    let mut p = IVec3::new(column.x, start, column.z);
    if !known(world, p, pristine)?.is_empty() {
        return None;
    }
    let _ = budget;
    while p.y > floor {
        p.y -= 1;
        if !known(world, p, pristine)?.is_empty() {
            return Some(p);
        }
    }
    None
}

fn torch_light(world: &World, p: IVec3) -> u8 {
    world.chunks.get(&chunk_of(p)).map_or(0, |c| c.light.get(ChunkData::local_index(p.x, p.y, p.z)) & 0x0F)
}

/// Full opaque cubes carry snow; models, fittings and thin blocks do not.
fn holds_snow(b: B) -> bool {
    b.is_solid() && b.is_opaque() && engine_content::fittings::state(b).is_none()
}

/// Full water with no open side or open cell below; a moving front is left alone.
fn still(world: &World, p: IVec3) -> bool {
    world.water_volume(p) == 8
        && [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z, IVec3::NEG_Y]
            .iter()
            .all(|&d| resident_block(world, p + d).is_some_and(|b| b != B::Air))
}

/// The edit weather makes at `top`, the highest cell of an open column, for a
/// roll in 0..1000: the cell, the block expected there and its replacement.
#[cfg(test)]
pub(crate) fn change(world: &World, top: IVec3, rain: f32, roll: u32) -> Option<(IVec3, B, B)> {
    cover_change(world, top, world.get(top), rain, roll)
}

fn cover_change(world: &World, top: IVec3, block: B, rain: f32, roll: u32) -> Option<(IVec3, B, B)> {
    let above = top + IVec3::Y;
    let air_temperature = || world.sandbox.cell(above).temperature;
    // Snowy grass is generated cover; thawing it would edit every warm column in reach.
    match block {
        B::SnowLayer => {
            let melts = roll < MELT_PER_MILLE && (torch_light(world, top) >= TORCH_MELT
                || world.sandbox.cell(top).temperature > MELT_ABOVE_C
                || air_temperature() > MELT_ABOVE_C);
            melts.then_some((top, B::SnowLayer, B::Air))
        }
        B::Water => (roll < FREEZE_PER_MILLE && air_temperature() < FREEZE_BELOW_C && still(world, top))
            .then_some((top, B::Water, B::Ice)),
        // Only a skin over water thaws: generated ice sheets and ice masonry stay.
        B::Ice => (roll < THAW_PER_MILLE && air_temperature() > THAW_ABOVE_C
            && resident_block(world, top - IVec3::Y) == Some(B::Water))
            .then_some((top, B::Ice, B::Water)),
        b if (roll as f32) < SETTLE_PER_MILLE * rain && holds_snow(b) =>
            (torch_light(world, above) < TORCH_MELT
            && air_temperature() < SNOW_BELOW_C
            && world.sandbox.climate.mean_c(above) <= SNOW_MEAN_BELOW_C
            && world.sandbox.cell_for(top, b).temperature <= SNOW_BELOW_C)
            .then_some((above, B::Air, B::SnowLayer)),
        _ => None,
    }
}

/// Column a thunderstorm strikes on this step, if any, within range of `centre`.
pub(crate) fn strike_column(seed: u32, clock: u64, centre: IVec3, scale: f32, cumulonimbus: f32) -> Option<IVec3> {
    if cumulonimbus < THUNDER_CUMULONIMBUS {
        return None;
    }
    let h = roll(seed, clock, 0x7417_0000);
    if !h.is_multiple_of(STRIKE_STEPS) {
        return None;
    }
    let a = hash_u32(h ^ 0xA9);
    let angle = (a & 0xFFFF) as f32 / 65_536.0 * std::f32::consts::TAU;
    let distance = STRIKE_RANGE_M * (a >> 16) as f32 / 65_536.0;
    let d = Vec2::from_angle(angle) * distance / scale;
    Some(centre + IVec3::new(d.x.round() as i32, 0, d.y.round() as i32))
}

/// Flash, thunder, fire on a flammable top and harm to a player standing there.
fn strike(world: &mut World, feet: Vec3, day: &mut DayNightCycle, column: IVec3) {
    let scale = world.voxel_scale.meters();
    let Some(top) = surface(world, column, scale) else { return };
    day.storm.flash_s = FLASH_SECONDS;
    let at_m = (top.as_vec3() + Vec3::new(0.5, 1.0, 0.5)) * scale;
    if world.adventure.sounds.len() < 64 {
        world.adventure.sounds.push(Event { cue: Cue::ForgeSlam, pos: Some(at_m), gain: 1.0, pitch: 0.45 });
    }
    ignite(world, top);
    if hits(feet * scale, at_m) {
        world.adventure.environment_damage(STRIKE_DAMAGE, Cause::Contact(B::Fire));
    }
}

/// Lights a flammable `top` from the open cell above it, as fire spells do.
/// Thermal combustion then burns the block with its residue and spread rules;
/// replacing the block outright would delete a log without ash or ignition.
pub(crate) fn ignite(world: &mut World, top: IVec3) {
    let above = top + IVec3::Y;
    let mut admitted = false;
    if world.get(top).material().sim.thermal.fuel > 0.0
        && resident(world, above, &mut admitted)
        && let Ok(commit) = effects::replace(world, above, B::Air, B::Fire)
    {
        let mut changed = Vec::new();
        commit.publish_voxel(world, &mut changed);
        world.adventure.dirty_voxels.extend(changed);
        world.sandbox.set(above, ThermalCell { temperature: 820.0, fuel: 75.0, gas: 0 });
    }
}

/// Whether a strike landing at `at_m` hurts feet at `feet_m`. The vertical window
/// spares a player on a ledge above, or under a roof below, the struck surface.
pub(crate) fn hits(feet_m: Vec3, at_m: Vec3) -> bool {
    Vec2::new(feet_m.x - at_m.x, feet_m.z - at_m.z).length() < STRIKE_HIT_M
        && (feet_m.y - at_m.y).abs() < STRIKE_HIT_M
}

impl LightingState {
    /// Washes the scene toward cold white for a lightning flash of strength `f`.
    pub fn with_flash(mut self, f: f32) -> Self {
        if f <= 0.0 {
            return self;
        }
        let white = [0.78, 0.82, 0.96];
        let mix = |c: [f32; 3], t: f32| std::array::from_fn(|i| c[i] + (white[i] - c[i]) * t);
        self.sky_top = mix(self.sky_top, 0.55 * f);
        self.sky_horizon = mix(self.sky_horizon, 0.55 * f);
        self.fog_color = mix(self.fog_color, 0.45 * f);
        self.ambient_color = std::array::from_fn(|i| self.ambient_color[i] + white[i] * 0.9 * f);
        self
    }
}

#[cfg(test)]
#[path = "storms_tests.rs"]
mod tests;
