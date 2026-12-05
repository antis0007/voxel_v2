//! Working flowers: mature plots that feed wand mana or gather loose stacks into a chest.
use super::table::{self, Aura};
use super::{World, conditions, resident};
use crate::world::inventory::ItemStack;
use glam::{IVec3, Vec3};

/// Flowers act once a second; the effect is scaled to the whole second.
const PERIOD: u64 = 120;
/// Flowers checked per period, so a large garden costs a bounded slice.
const MAX_FLOWERS: usize = 64;
pub(super) const SIDES: [IVec3; 6] = [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z, IVec3::Y, IVec3::NEG_Y];

/// Runs every mature working flower; `feet` is the player's position in metres.
pub fn service(world: &mut World, feet: Vec3) {
    if !world.farming.mist_ready {
        // A fresh load has no mist list yet; plots must not roll dry before the first pulse.
        rebuild_mist(world);
    }
    if !world.farming.clock.is_multiple_of(PERIOD) || world.farming.plots.is_empty() {
        return;
    }
    let mana_pulse = world.farming.clock.is_multiple_of(2 * PERIOD);
    pulse(world, feet, mana_pulse);
}

/// What one flower pass did; the dev panel reports it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Pulse {
    /// Loose items mana flowers ate.
    pub eaten: u32,
    /// Mana sent to habitat receivers.
    pub stored: u32,
    /// Mana restored to the player.
    pub to_player: f32,
    /// Plots tending flowers hurried.
    pub tended: u32,
    /// Flowers that planted a copy beside themselves.
    pub spread: u32,
}

/// `assets/field_ops.ron` row tending flowers evaluate while `State::field_emitters` is on.
const FIELD_TEND: &str = "growth_pulse";

fn hit_is_other(k: super::Key, p: IVec3) -> bool {
    k != super::key(p)
}

/// `assets/field_ops.ron` row mana flowers evaluate while `State::field_emitters` is on.
const FIELD_MANA: &str = "mana_bloom";

/// The mana row and its rate while the field path is on; `None` keeps the crop table's Aura.
fn field_mana(world: &World) -> Option<(u16, &'static crate::world::field::FieldDef, f32)> {
    let (def, row) = world.farming.field_emitters.then(|| crate::world::field::by_id(FIELD_MANA)).flatten()?;
    let crate::world::field::Op::Mana { per_second } = row.op else { return None };
    (per_second.is_finite() && per_second >= 0.0).then_some((def, row, per_second))
}

/// Whether the mana row's cells around the flower at `p` hold the player's feet.
/// False off the row's period or once the pass has run its emitter cap.
fn field_feeds(world: &mut World, def: u16, row: &crate::world::field::FieldDef, p: IVec3, feet: Vec3) -> bool {
    if !world.farming.clock.is_multiple_of(u64::from(row.period.max(1))) || !world.farming.field_stats.admit() {
        return false;
    }
    let emitter = crate::world::field::Emitter { def, origin: p, facing: 0 };
    let mut hits = Vec::new();
    let spent = crate::world::field::evaluate(world, &emitter, crate::world::field::cost_mj(row), &mut hits);
    world.farming.field_stats.record(hits.len(), spent);
    let at = (feet / world.voxel_scale.meters()).floor().as_ivec3();
    hits.iter().any(|hit| hit.cell == at)
}

/// Brings every growing plot within `radius` (metres) `ticks` closer to its next roll.
/// One beat costs `cost` mana: first from a sunlit mana flower whose reach covers this
/// one (its unspent beat in `garden`), else from the nearest habitat receiver.
fn tend(world: &mut World, p: IVec3, centre: Vec3, radius: f32, ticks: u32, cost: u32,
        garden: &mut [(Vec3, f32, f32)]) -> u32 {
    let growing = |plot: &super::Plot| {
        table::get(plot.crop).is_some_and(|c| c.aura.is_none() && plot.stage < c.mature())
    };
    let field = world.farming.field_emitters.then(|| crate::world::field::by_id(FIELD_TEND)).flatten();
    let (candidates, ticks): (Vec<super::Key>, u32) = match field {
        // Field path: the row's shape picks the cells and its Tend op sets the hurry.
        Some((def, row)) => {
            let crate::world::field::Op::Tend { ticks } = row.op else { return 0 };
            if !world.farming.clock.is_multiple_of(u64::from(row.period.max(1))) {
                return 0;
            }
            if !world.farming.field_stats.admit() {
                return 0;
            }
            let emitter = crate::world::field::Emitter { def, origin: p, facing: 0 };
            let mut hits = Vec::new();
            // One full cover of the row's shape is the most an emitter may spend per beat.
            let budget = crate::world::field::cost_mj(row);
            let spent = crate::world::field::evaluate(world, &emitter, budget, &mut hits);
            world.farming.field_stats.record(hits.len(), spent);
            let found = hits.iter()
                .map(|hit| super::key(hit.cell))
                .filter(|k| hit_is_other(*k, p) && world.farming.plots.get(k).is_some_and(growing))
                .collect();
            (found, ticks)
        }
        None => {
            let r = (radius / world.voxel_scale.meters()).floor() as i32;
            let found = world.farming.plots
                .range((p.x - r, i32::MIN, i32::MIN)..=(p.x + r, i32::MAX, i32::MAX))
                .filter(|&(&(x, y, z), plot)| {
                    let q = IVec3::new(x, y, z);
                    q != p && (q - p).length_squared() <= r * r && growing(plot)
                })
                .map(|(&k, _)| k)
                .collect();
            (found, ticks)
        }
    };
    if candidates.is_empty() {
        return 0;
    }
    let need = cost as f32;
    let paid = cost == 0
        || garden.iter_mut()
            .find(|(at, reach, left)| *left >= need && at.distance_squared(centre) <= reach * reach)
            .map(|g| g.2 -= need)
            .is_some()
        || world.habitats.draw_flower_mana(centre, radius, cost);
    if !paid {
        return 0;
    }
    for k in &candidates {
        if let Some(plot) = world.farming.plots.get_mut(k) {
            plot.planted = plot.planted.saturating_sub(u64::from(ticks));
        }
    }
    candidates.len() as u32
}

/// Same-crop plots allowed within two cells before a flower stops spreading.
const SPREAD_CROWD: usize = 2;

/// Plants one copy of the flower at `p` on free soil beside it, if its seeded roll hits.
/// Spreading stops once two of its kind stand nearby, so a bed never carpets the field.
fn spread(world: &mut World, p: IVec3, index: u8, crop: &table::Crop, changed: &mut Vec<IVec3>) -> bool {
    let hash = super::stage::roll(world.seed, p, world.farming.clock ^ 0x5157_4ead);
    if crop.spread_per_mille == 0 || hash % 1000 >= crop.spread_per_mille
        || world.farming.plots.len() >= super::MAX_PLOTS || !crop.planting.is_soil()
    {
        return false;
    }
    let crowd = world.farming.plots.range((p.x - 2, i32::MIN, i32::MIN)..=(p.x + 2, i32::MAX, i32::MAX))
        .filter(|&(&(x, y, z), plot)| plot.crop == index && (IVec3::new(x, y, z) - p).abs().max_element() <= 2)
        .count();
    if crowd > SPREAD_CROWD {
        return false;
    }
    let start = (hash / 1000) as usize;
    // Field path: the bed row's open cells replace the four sides. `None` keeps the sides.
    let field = field_spread(world, p);
    let count = field.as_ref().map_or(4, Vec::len);
    for i in 0..count {
        let q = match &field {
            Some(cells) => match cells.get((start + i) % count) {
                Some(&cell) => cell,
                None => continue,
            },
            None => p + SIDES[(start + i) % 4],
        };
        if !resident(world, q) || !resident(world, q - IVec3::Y) || world.get(q) != crate::world::BlockId::Air {
            continue;
        }
        let ground = world.get(q - IVec3::Y);
        if !(crop.grows_in(ground) || ground == super::BED) {
            continue;
        }
        if let Ok(commit) = super::effects::replace(world, q, crate::world::BlockId::Air, crop.sprout) {
            commit.publish_voxel(world, changed);
            world.farming.plots.insert(super::key(q), super::Plot::new(index, world.farming.clock));
            return true;
        }
    }
    false
}

/// `assets/field_ops.ron` row a spreading flower evaluates while `State::field_emitters` is on.
const FIELD_SPREAD: &str = "spread_bed";

/// Cells the bed row offers the flower at `p` for a new sprout, in the row's sorted order.
/// `None` keeps the four sides. An empty list means nothing is planted this beat (off the
/// row's period, the pass has run its emitter cap, or the row's budget covered no cell).
fn field_spread(world: &mut World, p: IVec3) -> Option<Vec<IVec3>> {
    use crate::world::field::{Emitter, Op, by_id, cost_mj, evaluate};
    let (def, row) = world.farming.field_emitters.then(|| by_id(FIELD_SPREAD)).flatten()?;
    if !matches!(row.op, Op::Sow) {
        return None;
    }
    if !world.farming.clock.is_multiple_of(u64::from(row.period.max(1))) || !world.farming.field_stats.admit() {
        return Some(Vec::new());
    }
    let mut hits = Vec::new();
    let spent = evaluate(world, &Emitter { def, origin: p, facing: 0 }, cost_mj(row), &mut hits);
    world.farming.field_stats.record(hits.len(), spent);
    Some(hits.iter().map(|hit| hit.cell).collect())
}

/// `assets/field_ops.ron` row mist flowers evaluate while `State::field_emitters` is on.
const FIELD_MIST: &str = "mist_veil";
/// Modifier id the mist row must carry: plots in reach count as watered.
const FIELD_MIST_MODIFIER: &str = "watered";

/// The mist row and its reach in voxels while the field path is on. `None` keeps the crop
/// table's radius; the mist list stores a radius, so only a sphere row qualifies.
fn field_mist(world: &World) -> Option<(u16, &'static crate::world::field::FieldDef, i32)> {
    use crate::world::field::{MAX_DIM, Op, Shape, by_id};
    let (def, row) = world.farming.field_emitters.then(|| by_id(FIELD_MIST)).flatten()?;
    let Op::Modifier { id, .. } = &row.op else { return None };
    let Shape::Sphere { r } = row.shape else { return None };
    (id == FIELD_MIST_MODIFIER).then_some((def, row, i32::from(r.min(MAX_DIM))))
}

/// Whether the mist row around the flower at `p` covers any cell this pass, within the
/// row's budget and the pass's emitter cap. The mist list is rebuilt every pass, so the
/// row's period is not applied here: skipping a pass would leave plots dry.
fn field_mist_covers(world: &mut World, def: u16, row: &crate::world::field::FieldDef, p: IVec3) -> bool {
    if !world.farming.field_stats.admit() {
        return false;
    }
    let emitter = crate::world::field::Emitter { def, origin: p, facing: 0 };
    let mut hits = Vec::new();
    let spent = crate::world::field::evaluate(world, &emitter, crate::world::field::cost_mj(row), &mut hits);
    world.farming.field_stats.record(hits.len(), spent);
    !hits.is_empty()
}

/// `assets/field_ops.ron` row harvesting flowers evaluate while `State::field_emitters` is on.
const FIELD_HARVEST: &str = "harvest_reach";

/// Reach in metres the harvest row gives the flower at `p` while the field path is on.
/// `None` keeps the crop table's radius; the harvester scans by radius, so only a sphere
/// row qualifies. `Some(None)` means this beat reaps nothing (off the row's period, the
/// pass has run its emitter cap, or the row's budget covered no cell).
fn field_harvest(world: &mut World, p: IVec3) -> Option<Option<f32>> {
    use crate::world::field::{Emitter, MAX_DIM, Op, Shape, by_id, cost_mj, evaluate};
    let (def, row) = world.farming.field_emitters.then(|| by_id(FIELD_HARVEST)).flatten()?;
    let (Op::Harvest, Shape::Sphere { r }) = (&row.op, row.shape) else { return None };
    if !world.farming.clock.is_multiple_of(u64::from(row.period.max(1))) || !world.farming.field_stats.admit() {
        return Some(None);
    }
    let mut hits = Vec::new();
    let spent = evaluate(world, &Emitter { def, origin: p, facing: 0 }, cost_mj(row), &mut hits);
    world.farming.field_stats.record(hits.len(), spent);
    Some((!hits.is_empty()).then(|| f32::from(r.min(MAX_DIM)) * world.voxel_scale.meters()))
}

/// `assets/field_ops.ron` row grinding flowers evaluate while `State::field_emitters` is on.
const FIELD_GRIND: &str = "grind_reach";

/// Draw-in reach in metres and strike the grind row gives the flower at `p` while the field
/// path is on. `None` keeps the crop table's figures; the grinder scans by radius, so only a
/// sphere row qualifies. `Some(None)` means this beat strikes nothing (off the row's period,
/// the pass has run its emitter cap, or the row's budget covered no cell).
fn field_grind(world: &mut World, p: IVec3) -> Option<Option<(f32, f32)>> {
    use crate::world::field::{Emitter, MAX_DIM, Op, Shape, by_id, cost_mj, evaluate};
    let (def, row) = world.farming.field_emitters.then(|| by_id(FIELD_GRIND)).flatten()?;
    let (&Op::Harm { damage_milli }, Shape::Sphere { r }) = (&row.op, row.shape) else { return None };
    if !world.farming.clock.is_multiple_of(u64::from(row.period.max(1))) || !world.farming.field_stats.admit() {
        return Some(None);
    }
    let mut hits = Vec::new();
    let spent = evaluate(world, &Emitter { def, origin: p, facing: 0 }, cost_mj(row), &mut hits);
    world.farming.field_stats.record(hits.len(), spent);
    Some((!hits.is_empty())
        .then(|| (f32::from(r.min(MAX_DIM)) * world.voxel_scale.meters(), damage_milli as f32 / 1000.0)))
}

/// `assets/field_ops.ron` row grinding flowers evaluate while `State::field_emitters` is on:
/// calm creatures in the row's open cells slide towards the flower. Off, nothing slides, as before.
const FIELD_DRAW: &str = "grind_draw";

/// Slides calm creatures standing in the draw row's cells towards `centre`, stopping `keep`
/// metres short. One beat covers the distance the row's acceleration gives from rest in one
/// period. The row's filter picks the cells a creature may stand in and move into.
fn field_draw(world: &mut World, p: IVec3, centre: Vec3, keep: f32) {
    use crate::world::field::{Emitter, Op, by_id, cost_mj, evaluate};
    let Some((def, row)) = world.farming.field_emitters.then(|| by_id(FIELD_DRAW)).flatten() else { return };
    let Op::Push { accel_mm_s2 } = row.op else { return };
    if accel_mm_s2 <= 0 || world.adventure.enemies.is_empty()
        || !world.farming.clock.is_multiple_of(u64::from(row.period.max(1))) || !world.farming.field_stats.admit() {
        return;
    }
    let mut hits = Vec::new();
    let spent = evaluate(world, &Emitter { def, origin: p, facing: 0 }, cost_mj(row), &mut hits);
    world.farming.field_stats.record(hits.len(), spent);
    let cells: std::collections::HashSet<IVec3> = hits.iter().map(|hit| hit.cell).collect();
    let seconds = f32::from(row.period.max(1)) / PERIOD as f32;
    let step = 0.5 * (accel_mm_s2 as f32 / 1000.0) * seconds * seconds;
    let moved = world.adventure.draw_in(centre, keep.max(0.0), step, world.voxel_scale.meters(), &cells);
    world.farming.field_pulled = world.farming.field_pulled.saturating_add(u64::from(moved));
}

/// Lists mature resident mist flowers without running any other aura.
fn rebuild_mist(world: &mut World) {
    let scale = world.voxel_scale.meters();
    let reach = field_mist(world).map(|(_, _, r)| r);
    let mist: Vec<(IVec3, i32)> = world.farming.plots.iter()
        .filter_map(|(&(x, y, z), plot)| {
            let crop = table::get(plot.crop)?;
            let Some(Aura::Mist { radius_metres }) = crop.aura else { return None };
            let p = IVec3::new(x, y, z);
            (plot.stage >= crop.mature() && resident(world, p))
                .then_some((p, reach.unwrap_or((radius_metres / scale).floor() as i32)))
        })
        .collect();
    world.farming.mist = mist;
    world.farming.mist_ready = true;
}

/// One flower pass; `mana_pulse` marks the two-second mana beat.
pub fn pulse(world: &mut World, feet: Vec3, mana_pulse: bool) -> Pulse {
    let mut report = Pulse::default();
    let scale = world.voxel_scale.meters();
    let flowers: Vec<(IVec3, Aura)> = world.farming.plots.iter()
        .filter_map(|(&(x, y, z), plot)| {
            let crop = table::get(plot.crop)?;
            let aura = crop.aura?;
            let p = IVec3::new(x, y, z);
            (plot.stage >= crop.mature() && resident(world, p)
                && (mana_pulse || !matches!(aura, Aura::Mana { .. } | Aura::Tend { .. })))
                .then_some((p, aura))
        })
        .take(MAX_FLOWERS)
        .collect();
    world.farming.mist.clear();
    world.farming.mist_ready = true;
    world.farming.field_stats.pass_emitters = 0;
    // Tending runs first so a garden's own mana flowers pay it before the player or receivers.
    let mut flowers = flowers;
    flowers.sort_by_key(|(_, a)| !matches!(a, Aura::Tend { .. }));
    // Each sunlit mana flower's beat: (centre, reach, mana left this beat).
    let mana_row = field_mana(world);
    let mut garden: Vec<(Vec3, f32, f32)> = flowers.iter()
        .filter_map(|&(p, aura)| {
            let Aura::Mana { per_second, radius_metres, .. } = aura else { return None };
            let per_second = mana_row.map_or(per_second, |(_, _, rate)| rate);
            let crop = table::get(world.farming.plots[&super::key(p)].crop)?;
            conditions(world, p, crop).is_some_and(|c| c.light >= 15)
                .then(|| ((p.as_vec3() + Vec3::splat(0.5)) * scale, radius_metres, 2.0 * per_second))
        })
        .collect();
    if mana_pulse && world.adventure.dirty_voxels.len() < super::DIRTY_LIMIT {
        let mut changed = Vec::new();
        for &(p, _) in &flowers {
            let index = world.farming.plots[&super::key(p)].crop;
            if let Some(crop) = table::get(index) && spread(world, p, index, crop, &mut changed) {
                report.spread += 1;
            }
        }
        world.adventure.dirty_voxels.extend(changed);
    }
    let mut mana = 0.0;
    for (p, aura) in flowers {
        let centre = (p.as_vec3() + Vec3::splat(0.5)) * scale;
        match aura {
            Aura::Mana { radius_metres, feed, .. } => {
                let beat = garden.iter().find(|g| g.0 == centre).map(|g| g.2);
                let player_in = match mana_row {
                    Some((def, row, _)) => field_feeds(world, def, row, p, feet),
                    None => centre.distance_squared(feet) <= radius_metres * radius_metres,
                };
                if let Some(pulse) = beat.filter(|&m| m > 0.0) {
                    // Two seconds make one whole mana at the standard flower rate, less what tending spent.
                    let d = &engine_content::aura::DIALS;
                    let region = (p.x.div_euclid(16).div_euclid(d.region_chunks), p.z.div_euclid(16).div_euclid(d.region_chunks));
                    let magic = world.rules.systems.enabled("magic");
                    // A drained region limits how much a flower can store this pulse.
                    let avail = if magic {
                        world.industry.aura.get(&region).map_or(d.base_cap, |r| r.level.saturating_sub(d.draw_floor))
                    } else {
                        u32::MAX
                    };
                    let stored = world.habitats.store_flower_mana(centre, radius_metres, (pulse.floor() as u32).min(avail));
                    report.stored += stored;
                    if stored > 0 && magic {
                        // Record the draw on the regional aura; it regenerates on fixed steps.
                        if world.industry.aura.contains_key(&region) || world.industry.aura.len() < d.max_regions {
                            world.industry.aura.entry(region)
                                .or_insert_with(|| engine_content::aura::Region::full(d.base_cap))
                                .draw(stored);
                        }
                    }
                    if player_in {
                        mana += pulse - stored as f32;
                    }
                }
                // Eating works under cover too: the item, not the sky, pays.
                if let Some(feed) = feed {
                    // Field path: the row's cells replace the reach test; an empty set eats nothing this beat.
                    let cells = field_gather_row(world, FIELD_FEED, p);
                    let Some(at) = world.inventory.dropped.iter()
                        .position(|d| d.stack.item == feed.item && d.stack.count > 0
                            && match &cells {
                                Some(cells) => cells.contains(&(d.pos / scale).floor().as_ivec3()),
                                None => d.pos.distance_squared(centre) <= feed.reach_metres * feed.reach_metres,
                            })
                    else { continue };
                    let stored = world.habitats.store_flower_mana(centre, radius_metres, feed.mana_per_item);
                    let player_wants = player_in && world.adventure.mana + mana < world.adventure.max_mana();
                    if stored == 0 && !player_wants {
                        continue;
                    }
                    report.stored += stored;
                    report.eaten += 1;
                    if player_wants {
                        mana += (feed.mana_per_item - stored) as f32;
                    }
                    let drop = &mut world.inventory.dropped[at];
                    drop.stack.count -= 1;
                    if drop.stack.count == 0 {
                        world.inventory.dropped.remove(at);
                    }
                }
            }
            Aura::Collect { radius_metres } => collect(world, p, centre, radius_metres),
            Aura::Harvest { radius_metres } => match field_harvest(world, p) {
                // Field path: the row's sphere replaces the crop table's radius.
                Some(Some(reach)) => super::harvester::service(world, p, reach),
                Some(None) => {}
                None => super::harvester::service(world, p, radius_metres),
            },
            Aura::Grind { lure_metres, kill_metres, damage } => {
                if world.rules.systems.enabled("automation") {
                    match field_grind(world, p) {
                        // Field path: the row's sphere and strike replace the crop table's.
                        Some(Some((lure, strike))) => {
                            world.adventure.grind(centre, lure.max(kill_metres), kill_metres, strike);
                        }
                        Some(None) => {}
                        None => {
                            world.adventure.grind(centre, lure_metres, kill_metres, damage);
                        }
                    }
                    // Field path only: calm creatures in the draw row's cells slide closer.
                    field_draw(world, p, centre, kill_metres);
                }
            }
            Aura::Mist { radius_metres } => {
                match field_mist(world) {
                    // Field path: the row's sphere sets the reach; an emitter over the pass cap mists nothing.
                    Some((def, row, reach)) => {
                        if field_mist_covers(world, def, row, p) {
                            world.farming.mist.push((p, reach));
                        }
                    }
                    None => world.farming.mist.push((p, (radius_metres / scale).floor() as i32)),
                }
            }
            Aura::Tend { radius_metres, ticks, mana: cost } => {
                report.tended += tend(world, p, centre, radius_metres, ticks, cost, &mut garden);
            }
        }
    }
    if mana > 0.0 {
        let cap = world.adventure.max_mana();
        let before = world.adventure.mana;
        world.adventure.mana = (before + mana).min(cap);
        report.to_player = world.adventure.mana - before;
    }
    report
}

/// `assets/field_ops.ron` row gathering flowers evaluate while `State::field_emitters` is on.
const FIELD_GATHER: &str = "gather_reach";

/// Cells the gather row covers around the flower at `p` while the field path is on.
/// `None` keeps the crop table's radius; an empty set means this beat gathers nothing
/// (off the row's period, or the pass has run its emitter cap).
fn field_gather(world: &mut World, p: IVec3) -> Option<std::collections::HashSet<IVec3>> {
    field_gather_row(world, FIELD_GATHER, p)
}

/// `assets/field_ops.ron` row a feeding mana flower evaluate while `State::field_emitters` is on:
/// the cells a loose item must lie in to be eaten. The item and its worth stay in crops.ron.
const FIELD_FEED: &str = "feed_reach";

/// `field_gather` for the Gather row named `id`.
fn field_gather_row(world: &mut World, id: &str, p: IVec3) -> Option<std::collections::HashSet<IVec3>> {
    let (def, row) = world.farming.field_emitters.then(|| crate::world::field::by_id(id)).flatten()?;
    if !matches!(row.op, crate::world::field::Op::Gather) {
        return None;
    }
    if !world.farming.clock.is_multiple_of(u64::from(row.period.max(1))) || !world.farming.field_stats.admit() {
        return Some(Default::default());
    }
    let emitter = crate::world::field::Emitter { def, origin: p, facing: 0 };
    let mut hits = Vec::new();
    let spent = crate::world::field::evaluate(world, &emitter, crate::world::field::cost_mj(row), &mut hits);
    world.farming.field_stats.record(hits.len(), spent);
    Some(hits.iter().map(|hit| hit.cell).collect())
}

/// `assets/field_ops.ron` row a gathering flower with no touching chest evaluates while
/// `State::field_emitters` is on. With the switch off such a flower does nothing, as before.
const FIELD_PULL: &str = "gather_pull";

/// Slides loose stacks lying in the pull row's cells towards `centre`. One beat moves a stack
/// the distance the row's acceleration covers from rest in one period, never past the centre
/// and never into a cell that is not air. Positions only; no clock or roll is read.
fn field_pull(world: &mut World, p: IVec3, centre: Vec3) {
    use crate::world::field::{Emitter, Op, by_id, cost_mj, evaluate};
    let Some((def, row)) = world.farming.field_emitters.then(|| by_id(FIELD_PULL)).flatten() else { return };
    let Op::Push { accel_mm_s2 } = row.op else { return };
    if accel_mm_s2 <= 0 || world.inventory.dropped.is_empty()
        || !world.farming.clock.is_multiple_of(u64::from(row.period.max(1))) || !world.farming.field_stats.admit() {
        return;
    }
    let mut hits = Vec::new();
    let spent = evaluate(world, &Emitter { def, origin: p, facing: 0 }, cost_mj(row), &mut hits);
    world.farming.field_stats.record(hits.len(), spent);
    let cells: std::collections::HashSet<IVec3> = hits.iter().map(|hit| hit.cell).collect();
    let scale = world.voxel_scale.meters();
    let seconds = f32::from(row.period.max(1)) / PERIOD as f32;
    let step = 0.5 * (accel_mm_s2 as f32 / 1000.0) * seconds * seconds;
    for at in 0..world.inventory.dropped.len() {
        let pos = world.inventory.dropped[at].pos;
        let from = (pos / scale).floor().as_ivec3();
        let gap = centre - pos;
        let far = gap.length();
        // A stack in the flower's own cell has arrived.
        if from == p || !cells.contains(&from) || !far.is_finite() || far <= f32::EPSILON {
            continue;
        }
        let next = pos + gap * (step.min(far) / far);
        let to = (next / scale).floor().as_ivec3();
        if to == from || to == p || world.get(to) == crate::world::BlockId::Air {
            world.inventory.dropped[at].pos = next;
            world.farming.field_pulled = world.farming.field_pulled.saturating_add(1);
        }
    }
}

/// Moves loose stacks near `centre` into the first touching chest with room.
fn collect(world: &mut World, p: IVec3, centre: Vec3, radius: f32) {
    let Some(chest) = SIDES.iter().map(|&d| p + d).find(|&q| world.get(q).chest_tier().is_some()) else {
        // Field path only: with no chest to fill, the flower draws loose stacks towards itself.
        field_pull(world, p, centre);
        return;
    };
    // Field path: the row's cells replace the radius test. Membership only, so set order never matters.
    let cells = field_gather(world, p);
    if cells.as_ref().is_some_and(|c| c.is_empty()) {
        return;
    }
    let scale = world.voxel_scale.meters();
    let slots_len = world.get(chest).chest_slots();
    let mut slots = world.block_data.chest(chest);
    slots.resize(slots_len, None);
    let mut moved = false;
    let mut kept = Vec::with_capacity(world.inventory.dropped.len());
    for mut drop in std::mem::take(&mut world.inventory.dropped) {
        let inside = match &cells {
            Some(cells) => cells.contains(&(drop.pos / scale).floor().as_ivec3()),
            None => drop.pos.distance(centre) <= radius,
        };
        if inside {
            let limit = world.inventory.stack_limit(drop.stack.item);
            drop.stack.count = store(&mut slots, drop.stack, limit);
            moved = true;
        }
        if drop.stack.count > 0 {
            kept.push(drop);
        }
    }
    world.inventory.dropped = kept;
    if moved && world.block_data.ensure_chest(chest) {
        world.block_data.set_chest(chest, slots);
    }
}

/// Adds `stack` to matching then empty slots; returns the count left over.
pub(crate) fn store(slots: &mut [Option<ItemStack>], stack: ItemStack, limit: u32) -> u32 {
    let mut left = stack.count;
    for slot in slots.iter_mut().flatten().filter(|s| s.item == stack.item) {
        let add = left.min(limit.saturating_sub(slot.count));
        slot.count += add;
        left -= add;
    }
    for slot in slots.iter_mut().filter(|s| s.is_none()) {
        if left == 0 {
            break;
        }
        let add = left.min(limit.max(1));
        *slot = Some(ItemStack::new(stack.item, add));
        left -= add;
    }
    left
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::inventory::Item;

    #[test]
    fn store_fills_matching_stacks_before_empty_slots() {
        let apple = Item::Block(crate::world::BlockId::Apple);
        let mut slots = vec![Some(ItemStack::new(apple, 60)), None, None];
        assert_eq!(store(&mut slots, ItemStack::new(apple, 10), 64), 0);
        assert_eq!(slots[0].map(|s| s.count), Some(64));
        assert_eq!(slots[1].map(|s| s.count), Some(6));
        let mut full = vec![Some(ItemStack::new(apple, 64))];
        assert_eq!(store(&mut full, ItemStack::new(apple, 3), 64), 3);
    }

    #[test]
    fn working_flowers_have_auras() {
        for b in [crate::world::BlockId::ManaFlower, crate::world::BlockId::CollectorFlower] {
            assert!(table::by_seed(b).is_some_and(|(_, c)| c.aura.is_some()), "{b:?}");
        }
    }
}
