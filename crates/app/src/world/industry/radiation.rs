//! Waste decay (owner M14): loads `assets/isotope_decay.ron` and drives the
//! integer field in `engine_sim::radiation`. Callers check the world system
//! `radiation_decay`; while it is off no lot is created and nothing steps.
//! Lots are kept in the `radiation_lots.ron` file beside the world.
use engine_sim::radiation::{ChainRow, DECAY_PERIOD, RadSource, RadiationField, p16};
use glam::IVec3;
use std::sync::{LazyLock, RwLock};

/// Atoms one packed waste item starts with.
pub const ATOMS_PER_ITEM: u32 = 1000;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawShield {
    rock: u32,
    metal: u32,
    default: u32,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRow {
    id: String,
    half_life_ticks: u64,
    decay_to: Option<String>,
    emit: u32,
    heat_mw: u32,
    shield: RawShield,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTable {
    packed: String,
    rows: Vec<RawRow>,
    #[serde(default)]
    exposure: RawExposure,
    #[serde(default)]
    heat: RawHeat,
    #[serde(default)]
    ledger: RawLedger,
    #[serde(default)]
    plane: RawPlane,
    #[serde(default)]
    gear: Vec<RawGear>,
    #[serde(default)]
    beam: RawBeam,
    /// Armour tier whose full set removes all harm; omitted = none.
    #[serde(default)]
    sealed_tier: Option<crate::world::inventory::ArmorTier>,
}

/// Omitted: period 0 and no ring machine, so no beam ring ever forms.
#[derive(Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBeam {
    ring_kind: String,
    period_ticks: u64,
    min_ring: u32,
    cost_per_lap: u32,
    laps_per_pass: u32,
    lap_cap: u32,
    #[serde(default)]
    energy_per_lap: u32,
}

/// One armour tier whose pieces shield more or less than a plain piece.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGear {
    tier: crate::world::inventory::ArmorTier,
    percent_of_cut: u32,
}

/// Most a gear row may scale a piece's cut, in percent.
const MAX_GEAR_SCALE: u32 = 500;

/// Omitted: 0 cells, so a lot feeds only its own voxel of the dose plane.
#[derive(Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPlane {
    spread_cells: u32,
    /// Head gear tier that shows the dose cells without the debug overlay; omitted = none.
    #[serde(default)]
    sight_tier: Option<crate::world::inventory::ArmorTier>,
}

/// Omitted: period 0, so the chunk exposure ledger stays empty.
#[derive(Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLedger {
    period_ticks: u64,
    dose_per_exposure: u32,
    #[serde(default)]
    harm_above: u16,
    #[serde(default)]
    harm_period_ticks: u64,
    #[serde(default)]
    harm_milli: u32,
    #[serde(default)]
    gear_cut_percent: u32,
}

/// Omitted: 0 per unit, so decay heat charges nothing.
#[derive(Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHeat {
    mw_ticks_per_energy: u64,
    charge_cap: u32,
    #[serde(default)]
    share_neighbours: bool,
    #[serde(default)]
    generator_charge_cap: u32,
}

/// Omitted: reach 0, so the emission pass reads no source.
#[derive(Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawExposure {
    reach_cells: u32,
    safe_dose: u32,
    hurt_milli_per_dose: u32,
    #[serde(default)]
    gear_cut_percent: u32,
    /// Dose per period everywhere on a planet whose `radiation` constant is 1; omitted = 0.
    #[serde(default)]
    planet_dose: u32,
}

/// Most background dose per period a table may ask for.
const MAX_PLANET_DOSE: u32 = 10_000;

/// Background dose per period from the home planet's `radiation` constant
/// (`assets/planets.ron`, 0 to 1) scaled by the table's `planet_dose`.
/// 0 while world system `dimensions` is off, the constant is 0 or the table omits it.
pub fn planet_dose(world: &crate::world::World) -> u32 {
    let per = table().planet_dose;
    if per == 0 || !world.rules.systems.enabled("dimensions") {
        return 0;
    }
    let level = engine_content::climate::planet("home").map_or(0.0, |p| p.radiation);
    if !level.is_finite() || level <= 0.0 {
        return 0;
    }
    // Thousandths, so the product stays in integers.
    let milli = (level.clamp(0.0, 1.0) * 1000.0).round() as u64;
    u32::try_from(u64::from(per) * milli / 1000).unwrap_or(u32::MAX)
}

pub struct Table {
    /// Dose per period at planet `radiation` 1; 0 = planets add no background dose.
    pub planet_dose: u32,
    /// Armour tiers whose pieces count for this percent of a per-piece cut;
    /// a tier not listed counts for 100. Empty = every piece counts the same.
    pub gear: Vec<(crate::world::inventory::ArmorTier, u32)>,
    /// Armour tier whose full set (head, chest, legs, feet) removes all dose
    /// and exposure harm; `None` = no sealed set.
    pub sealed_tier: Option<crate::world::inventory::ArmorTier>,
    /// Percent of direct dose harm each worn armour piece removes; 0 = gear does nothing.
    pub dose_gear_cut_percent: u32,
    pub packed: u16,
    pub rows: Vec<ChainRow>,
    /// Row ids in row order; the lot file names isotopes by these.
    pub ids: Vec<String>,
    /// Sources farther than this many machine cells (Chebyshev) are ignored.
    pub reach_cells: u32,
    /// Dose per period the player takes without harm.
    pub safe_dose: u32,
    /// Thousandths of a health point per dose above `safe_dose`, per period.
    pub hurt_milli_per_dose: u32,
    /// Milliwatt-steps of decay heat that make one machine energy unit; 0 = off.
    pub mw_ticks_per_energy: u64,
    /// Decay heat stops charging a machine at this stored energy.
    pub charge_cap: u32,
    /// Cap used instead of `charge_cap` when the host is a Generator, so its
    /// output buffer fills from decay heat and feeds the grid; 0 = `charge_cap`.
    pub generator_charge_cap: u32,
    /// Heat units the host machine cannot hold charge the six machines beside it; false = dropped.
    pub share_neighbours: bool,
    /// Steps between chunk exposure passes; 0 = ledger off.
    pub ledger_period: u64,
    /// Unshielded dose in a chunk that adds one exposure per pass; 0 = ledger off.
    pub dose_per_exposure: u32,
    /// Chunk exposure above this harms a player standing in the chunk.
    pub harm_above: u16,
    /// Steps between exposure harm; 0 = chunk exposure never harms.
    pub harm_period: u64,
    /// Thousandths of a health point per exposure harm, at most 2000.
    pub harm_milli: u32,
    /// Percent of exposure harm each worn armour piece removes; 0 = gear does nothing.
    pub gear_cut_percent: u32,
    /// Machine cells the shielded dose-plane spread reaches; 0 = own voxel only.
    pub spread_cells: u32,
    /// Head gear tier that shows the dose cells while worn; `None` = debug overlay only.
    pub sight_tier: Option<crate::world::inventory::ArmorTier>,
    /// Machine kind name whose closed loops hold a beam; empty = no rings.
    pub beam_kind: String,
    /// Beam ring numbers; period 0 = rings off.
    pub beam: crate::world::factory::nuclear::BeamRule,
}

/// One fixed step of the beam rings (owner X03): on the table's period every
/// closed loop of the ring machine kind spends stored energy on beam laps.
/// Off, and every beam dropped, while the table names no kind or period.
pub fn beam_step(world: &mut crate::world::World, ledger: &mut crate::world::factory::nuclear::NuclearLedger, tick: u64) {
    let t = table();
    if t.beam.period == 0 || t.beam_kind.is_empty() || t.beam.cost_per_lap == 0 {
        ledger.beams.clear();
        return;
    }
    if tick % t.beam.period != 0 {
        return;
    }
    let size = crate::world::factory::step(world).max(1);
    let mut cells = std::collections::BTreeMap::<[i32; 3], u32>::new();
    let mut at = std::collections::BTreeMap::<[i32; 3], IVec3>::new();
    for (p, n) in world.factory.nodes.iter() {
        if !n.enabled || n.kind.name() != t.beam_kind {
            continue;
        }
        if cells.len() > crate::world::factory::nuclear::MAX_RING_CELLS {
            break;
        }
        let cell = p.to_array().map(|v| v.div_euclid(size));
        cells.insert(cell, n.energy);
        at.insert(cell, *p);
    }
    for (cell, pay) in ledger.beam_pass(&t.beam, &cells) {
        let Some(pos) = at.get(&cell) else { continue };
        if let Some(n) = world.factory.nodes.get_mut(pos) {
            n.energy = n.energy.saturating_sub(pay);
        }
    }
}

/// The table's dose sight head gear is worn now: the dose cells draw without
/// the debug overlay. Always false while the table names no tier. Read only.
pub fn dose_sight(world: &crate::world::World) -> bool {
    use crate::world::inventory::{EquipSlot, Item};
    let Some(tier) = table().sight_tier else { return false };
    world
        .inventory
        .equipment
        .get(EquipSlot::Head as usize)
        .and_then(|s| s.as_ref())
        .is_some_and(|s| s.item == Item::Armor(EquipSlot::Head, tier))
}

/// Chunk column the player's feet are in, in the ledger's key.
pub fn player_chunk(player: &crate::player::Player) -> (i32, i32) {
    let cs = engine_core::coords::CHUNK_SIZE;
    let feet = player.pos.floor().as_ivec3();
    (feet.x.div_euclid(cs), feet.z.div_euclid(cs))
}

/// Thousandths of a health point one exposure harm costs with the gear worn
/// now: each worn armour piece removes the table's `gear_cut_percent`, down
/// to nothing. With that percent at 0 this is the table's `harm_milli`.
pub fn harm_milli_worn(world: &crate::world::World) -> u32 {
    let t = table();
    t.harm_milli.min(2000) * (100 - worn_cut(world, t.gear_cut_percent)) / 100
}

/// Percent of direct dose harm the armour worn now removes, at most 100; the
/// dose badge shows it. 0 with no armour or with the table's percent at 0.
pub fn dose_gear_cut_worn(world: &crate::world::World) -> u32 {
    worn_cut(world, table().dose_gear_cut_percent)
}

/// Dose plane byte at the centre voxel of the player's machine cell, 0 to 255:
/// the shielded field `emit` and `emit_spread` write. 0 while the `planes`
/// rule is off or nothing has reached the cell. Read only.
pub fn field_dose_here(world: &crate::world::World, player: &crate::player::Player) -> u32 {
    if !world.planes.enabled {
        return 0;
    }
    let size = crate::world::factory::step(world).max(1);
    let [x, y, z] = player
        .pos
        .floor()
        .as_ivec3()
        .to_array()
        .map(|v| v.div_euclid(size).saturating_mul(size).saturating_add(size / 2));
    u32::from(world.planes.sample_at(x, y, z, engine_sim::Plane::Radiation))
}

/// Side names for `field_dose_rise`, in its neighbour order (+X, -X, +Y, -Y, +Z, -Z).
pub const RISE_NAME: [&str; 6] = ["East", "West", "Up", "Down", "South", "North"];

/// Dose plane bytes around the player: `[here, +X, -X, +Y, -Y, +Z, -Z]`, each
/// the centre voxel of a machine cell. All 0 while the `planes` rule is off.
/// Read only.
pub fn field_dose_around(world: &crate::world::World, player: &crate::player::Player) -> [u32; 7] {
    let mut out = [0u32; 7];
    if !world.planes.enabled {
        return out;
    }
    let size = crate::world::factory::step(world).max(1);
    let c = player
        .pos
        .floor()
        .as_ivec3()
        .to_array()
        .map(|v| v.div_euclid(size).saturating_mul(size).saturating_add(size / 2));
    let offsets = [[0, 0, 0], [1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0], [0, 0, 1], [0, 0, -1]];
    for (slot, o) in out.iter_mut().zip(offsets) {
        let [x, y, z] = [0, 1, 2].map(|a| c[a].saturating_add(o[a] * size));
        *slot = u32::from(world.planes.sample_at(x, y, z, engine_sim::Plane::Radiation));
    }
    out
}

/// Neighbour cell whose dose plane byte is highest and above the player's own:
/// `(index into RISE_NAME, that byte)`. None when no neighbour is stronger, so
/// a player standing at the peak (or with the `planes` rule off) gets nothing.
/// Equal neighbours resolve to the first in `RISE_NAME` order.
pub fn field_dose_rise(world: &crate::world::World, player: &crate::player::Player) -> Option<(usize, u32)> {
    let around = field_dose_around(world, player);
    let mut best: Option<(usize, u32)> = None;
    for (i, &v) in around.iter().skip(1).enumerate() {
        if v > around[0] && best.is_none_or(|(_, b)| v > b) {
            best = Some((i, v));
        }
    }
    best
}

/// Machine cells each way the debug dose overlay samples around the player.
const OVERLAY_CELLS: i32 = 4;

/// Dose plane cells near the player that hold dose, for the debug overlay:
/// `(centre voxel, byte)` in sorted (x, y, z) order, at most 9 x 9 x 9 cells.
/// Empty while the `planes` rule is off or no dose has reached the area.
/// Read only.
pub fn field_dose_cells(world: &crate::world::World, player: &crate::player::Player) -> Vec<(IVec3, u8)> {
    let mut out = Vec::new();
    if !world.planes.enabled {
        return out;
    }
    let size = crate::world::factory::step(world).max(1);
    let c = player
        .pos
        .floor()
        .as_ivec3()
        .to_array()
        .map(|v| v.div_euclid(size).saturating_mul(size).saturating_add(size / 2));
    for dx in -OVERLAY_CELLS..=OVERLAY_CELLS {
        for dy in -OVERLAY_CELLS..=OVERLAY_CELLS {
            for dz in -OVERLAY_CELLS..=OVERLAY_CELLS {
                let [x, y, z] = [dx, dy, dz];
                let p = IVec3::new(
                    c[0].saturating_add(x.saturating_mul(size)),
                    c[1].saturating_add(y.saturating_mul(size)),
                    c[2].saturating_add(z.saturating_mul(size)),
                );
                let v = world.planes.sample_at(p.x, p.y, p.z, engine_sim::Plane::Radiation);
                if v > 0 {
                    out.push((p, v));
                }
            }
        }
    }
    out
}

/// Debug overlay line colour for one dose plane byte: amber at 1, red at 255.
pub fn field_dose_color(byte: u8) -> [f32; 4] {
    [1.0, 0.75 - 0.6 * f32::from(byte) / 255.0, 0.1, 1.0]
}

/// The table's sealed set is worn now: head, chest, legs and feet all hold a
/// piece of `sealed_tier`. Always false while the table names no tier.
pub fn sealed_worn(world: &crate::world::World) -> bool {
    use crate::world::inventory::{EquipSlot, Item};
    let Some(tier) = table().sealed_tier else { return false };
    [EquipSlot::Head, EquipSlot::Chest, EquipSlot::Legs, EquipSlot::Feet].into_iter().all(|slot| {
        world
            .inventory
            .equipment
            .get(slot as usize)
            .and_then(|s| s.as_ref())
            .is_some_and(|s| s.item == Item::Armor(slot, tier))
    })
}

/// Total percent removed by the armour worn now at `per_piece` percent each, at
/// most 100; a worn sealed set removes all of it.
fn worn_cut(world: &crate::world::World, per_piece: u32) -> u32 {
    if sealed_worn(world) {
        return 100;
    }
    let gear = &table().gear;
    let mut total = 0u32;
    for s in world.inventory.equipment.iter().flatten() {
        let crate::world::inventory::Item::Armor(_, tier) = s.item else { continue };
        let scale = gear.iter().find(|(t, _)| *t == tier).map_or(100, |(_, p)| *p);
        total = total.saturating_add(per_piece.saturating_mul(scale) / 100);
    }
    total.min(100)
}

/// Thousandths of a health point the direct dose `dose` costs per emission
/// pass with the gear worn now: the excess over the safe dose, capped at 2000,
/// less the table's `exposure.gear_cut_percent` per worn armour piece. With
/// that percent at 0 this is the uncut harm.
pub fn dose_hurt_milli_worn(world: &crate::world::World, dose: u32) -> u32 {
    let t = table();
    let excess = dose.saturating_sub(t.safe_dose);
    let milli = (u64::from(excess) * u64::from(t.hurt_milli_per_dose)).min(2000) as u32;
    milli * (100 - worn_cut(world, t.dose_gear_cut_percent)) / 100
}

/// Chunk exposure harm, after `ledger_step` on the same fixed step: a player
/// in a chunk above the table's threshold loses health on the harm cadence.
pub fn ledger_harm(
    world: &mut crate::world::World,
    ledger: &crate::world::factory::nuclear::NuclearLedger,
    player: &crate::player::Player,
) {
    let t = table();
    if t.harm_milli == 0 || !ledger.harms(player_chunk(player), t.harm_above, t.harm_period) {
        return;
    }
    let milli = harm_milli_worn(world);
    if milli != 0 && world.rules.mode.interacts() {
        let hurt = milli as f32 / 1000.0;
        world.adventure.environment_damage(hurt, crate::world::adventure::death::Cause::Pollution);
    }
}

/// One fixed step of the chunk exposure ledger, fed by the waste lots. Each
/// lot adds its unshielded dose to the chunk column it sits in.
pub fn ledger_step(ledger: &mut crate::world::factory::nuclear::NuclearLedger, field: &RadiationField) {
    let t = table();
    if t.ledger_period == 0 || t.dose_per_exposure == 0 {
        ledger.step(0, std::iter::empty());
        return;
    }
    let due = ledger.tick.saturating_add(1) % t.ledger_period == 0;
    let mut dose = std::collections::BTreeMap::<(i32, i32), u64>::new();
    if due {
        let cs = engine_core::coords::CHUNK_SIZE;
        for s in &field.sources {
            let Some(row) = t.rows.get(usize::from(s.lot.iso)) else { continue };
            let raw = u64::from(s.lot.atoms) * u64::from(row.emit) / 1000;
            let sum = dose.entry((s.pos[0].div_euclid(cs), s.pos[2].div_euclid(cs))).or_insert(0);
            *sum = sum.saturating_add(raw);
        }
    }
    let per = u64::from(t.dose_per_exposure);
    ledger.step(t.ledger_period, dose.into_iter().map(|(k, d)| (k, u32::try_from(d / per).unwrap_or(u32::MAX))));
}

/// Longest reach the table may ask for; bounds the line walk per source.
const MAX_REACH: u32 = 64;

pub fn build(text: &str) -> Result<Table, String> {
    let raw: RawTable = ron::from_str(text).map_err(|e| e.to_string())?;
    let index = |k: &str| {
        raw.rows
            .iter()
            .position(|r| r.id == k)
            .and_then(|i| u16::try_from(i).ok())
            .ok_or_else(|| format!("unknown isotope {k}"))
    };
    let packed = index(&raw.packed)?;
    let mut rows = Vec::new();
    for (i, r) in raw.rows.iter().enumerate() {
        if raw.rows.iter().take(i).any(|o| o.id == r.id) {
            return Err(format!("{}: duplicate id", r.id));
        }
        let decay_to = r.decay_to.as_deref().map(index).transpose()?;
        if [r.shield.rock, r.shield.metal, r.shield.default].iter().any(|s| *s > 100) {
            return Err(format!("{}: shield percent above 100", r.id));
        }
        rows.push(ChainRow {
            decay_to,
            p16: p16(r.half_life_ticks),
            emit: r.emit,
            heat_mw: r.heat_mw,
            shield: [r.shield.rock, r.shield.metal, r.shield.default],
        });
    }
    if raw.exposure.reach_cells > MAX_REACH {
        return Err(format!("exposure: reach_cells above {MAX_REACH}"));
    }
    let mut gear = Vec::new();
    for g in &raw.gear {
        if g.percent_of_cut > MAX_GEAR_SCALE {
            return Err(format!("gear {:?}: percent_of_cut above {MAX_GEAR_SCALE}", g.tier));
        }
        if gear.iter().any(|(t, _)| *t == g.tier) {
            return Err(format!("gear {:?}: duplicate tier", g.tier));
        }
        gear.push((g.tier, g.percent_of_cut));
    }
    if raw.exposure.planet_dose > MAX_PLANET_DOSE {
        return Err(format!("exposure: planet_dose above {MAX_PLANET_DOSE}"));
    }
    Ok(Table {
        planet_dose: raw.exposure.planet_dose,
        gear,
        sealed_tier: raw.sealed_tier,
        dose_gear_cut_percent: raw.exposure.gear_cut_percent.min(100),
        packed,
        rows,
        ids: raw.rows.iter().map(|r| r.id.clone()).collect(),
        reach_cells: raw.exposure.reach_cells,
        safe_dose: raw.exposure.safe_dose,
        hurt_milli_per_dose: raw.exposure.hurt_milli_per_dose,
        mw_ticks_per_energy: raw.heat.mw_ticks_per_energy,
        charge_cap: raw.heat.charge_cap,
        generator_charge_cap: raw.heat.generator_charge_cap.min(crate::world::factory::power::GENERATOR_BUFFER),
        share_neighbours: raw.heat.share_neighbours,
        ledger_period: raw.ledger.period_ticks,
        dose_per_exposure: raw.ledger.dose_per_exposure,
        harm_above: raw.ledger.harm_above,
        harm_period: raw.ledger.harm_period_ticks,
        harm_milli: raw.ledger.harm_milli,
        gear_cut_percent: raw.ledger.gear_cut_percent.min(100),
        spread_cells: raw.plane.spread_cells.min(engine_sim::radiation::MAX_SPREAD_RADIUS),
        sight_tier: raw.plane.sight_tier,
        beam_kind: raw.beam.ring_kind,
        beam: crate::world::factory::nuclear::BeamRule {
            period: raw.beam.period_ticks,
            min_ring: raw.beam.min_ring,
            cost_per_lap: raw.beam.cost_per_lap,
            laps_per_pass: raw.beam.laps_per_pass,
            lap_cap: raw.beam.lap_cap,
            energy_per_lap: raw.beam.energy_per_lap,
        },
    })
}

/// Most plane cells one spread pass may collect; later lots wait out the pass.
const MAX_SPREAD_CELLS: usize = 16384;

/// Shielded dose plane pass, after `emit` on the same decay period boundary:
/// each lot's unshielded dose spreads through neighbouring machine cells, cut
/// by every solid cell entered, and tops the centre voxel of each reached cell
/// up to the summed dose (at most 255). Off while the `planes` rule is off or
/// the table's `plane.spread_cells` is 0. A full plane budget drops the write.
/// Returns the cells written.
pub fn emit_spread(world: &mut crate::world::World, field: &RadiationField) -> u32 {
    use crate::world::BlockId as B;
    let t = table();
    if !world.planes.enabled || t.spread_cells == 0 || field.tick % DECAY_PERIOD != 0 {
        return 0;
    }
    let size = crate::world::factory::step(world).max(1);
    let mut cells = std::collections::BTreeMap::<[i32; 3], u32>::new();
    {
        let w = &*world;
        let class = |cell: [i32; 3]| {
            let b = w.get(IVec3::from_array(cell.map(|v| v.saturating_mul(size).saturating_add(size / 2))));
            if !b.is_solid() {
                return None;
            }
            let tags = b.material().reaction_tags;
            Some(if b == B::Stone || tags.contains(&"rock") {
                0
            } else if tags.contains(&"metal") {
                1
            } else {
                2
            })
        };
        for s in &field.sources {
            if cells.len() >= MAX_SPREAD_CELLS {
                break;
            }
            let Some(row) = t.rows.get(usize::from(s.lot.iso)) else { continue };
            let raw = u64::from(s.lot.atoms) * u64::from(row.emit) / 1000;
            if raw == 0 {
                continue;
            }
            let origin = s.pos.map(|v| v.div_euclid(size));
            engine_sim::radiation::spread_dose(origin, raw, t.spread_cells, &row.shield, &class, &mut cells);
        }
    }
    let plane = engine_sim::Plane::Radiation;
    let mut written = 0u32;
    for (cell, dose) in cells {
        let [x, y, z] = cell.map(|v| v.saturating_mul(size).saturating_add(size / 2));
        let add = (dose.min(255) as u8).saturating_sub(world.planes.sample_at(x, y, z, plane));
        if add > 0 && world.planes.feed(x, y, z, plane, add).is_ok() {
            written = written.saturating_add(1);
        }
    }
    written
}

/// Heat pass, on the decay period boundary: each lot's decay heat trickles
/// into the machine at its position as stored energy, up to the table's cap.
/// Returns the total heat in milliwatts; `None` between periods. `carry` holds
/// the sub-unit remainder per position and is not saved, so a reload loses
/// less than one energy unit per machine.
pub fn warm(
    world: &mut crate::world::World,
    field: &RadiationField,
    carry: &mut std::collections::BTreeMap<[i32; 3], u64>,
) -> Option<u32> {
    if field.tick % DECAY_PERIOD != 0 {
        return None;
    }
    let t = table();
    let size = crate::world::factory::step(world).max(1);
    let mut total = 0u64;
    let mut live = std::collections::BTreeMap::new();
    for s in &field.sources {
        let Some(row) = t.rows.get(usize::from(s.lot.iso)) else { continue };
        let mw = u64::from(s.lot.atoms) * u64::from(row.heat_mw) / 1000;
        total = total.saturating_add(mw);
        if mw == 0 || t.mw_ticks_per_energy == 0 {
            continue;
        }
        let Some(n) = world.factory.nodes.get_mut(&IVec3::from_array(s.pos)) else { continue };
        let bank: &mut u64 = live.entry(s.pos).or_insert_with(|| carry.get(&s.pos).copied().unwrap_or(0));
        *bank = bank.saturating_add(mw.saturating_mul(DECAY_PERIOD));
        let units = u32::try_from(*bank / t.mw_ticks_per_energy).unwrap_or(u32::MAX);
        *bank %= t.mw_ticks_per_energy;
        let mut left = units;
        let host_cap = if t.generator_charge_cap > 0 && n.kind == crate::world::factory::Kind::Generator {
            t.generator_charge_cap
        } else {
            t.charge_cap
        };
        if units > 0 && n.energy < host_cap {
            let take = (host_cap - n.energy).min(units);
            n.energy = n.energy.saturating_add(take);
            left = units - take;
        }
        if !t.share_neighbours || left == 0 {
            continue;
        }
        // Surplus heat powers the machines beside the host, in fixed side order.
        for (axis, sign) in [(0, 1), (0, -1), (1, 1), (1, -1), (2, 1), (2, -1)] {
            let mut p = s.pos;
            p[axis] = p[axis].saturating_add(size * sign);
            let Some(m) = world.factory.nodes.get_mut(&IVec3::from_array(p)) else { continue };
            if m.energy < t.charge_cap {
                let take = (t.charge_cap - m.energy).min(left);
                m.energy = m.energy.saturating_add(take);
                left -= take;
            }
            if left == 0 {
                break;
            }
        }
    }
    *carry = live;
    Some(u32::try_from(total).unwrap_or(u32::MAX))
}

/// Dose plane pass, on the decay period boundary: each lot tops its own voxel
/// of the Radiation plane up to its unshielded dose (emit x atoms / 1000, at
/// most 255). The plane manager then spreads and decays it by the Radiation
/// row of `assets/planes.ron`. Writes nothing while the `planes` rule is off;
/// a full plane budget drops the write. Returns the cells written.
pub fn emit(planes: &mut engine_sim::PlaneManager, field: &RadiationField) -> u32 {
    if !planes.enabled || field.tick % DECAY_PERIOD != 0 {
        return 0;
    }
    let t = table();
    let plane = engine_sim::Plane::Radiation;
    let mut written = 0u32;
    for s in &field.sources {
        let Some(row) = t.rows.get(usize::from(s.lot.iso)) else { continue };
        let want = (u64::from(s.lot.atoms) * u64::from(row.emit) / 1000).min(255) as u8;
        let [x, y, z] = s.pos;
        let add = want.saturating_sub(planes.sample_at(x, y, z, plane));
        if add > 0 && planes.feed(x, y, z, plane, add).is_ok() {
            written = written.saturating_add(1);
        }
    }
    written
}

/// Dose reaching cell `target` from every source within `reach` cells.
/// Integer only. `scale` is native voxels per cell. `class` names the shield
/// column (0 rock, 1 metal, 2 other) of a crossed cell, or `None` for open
/// space. The source's own cell and the target cell do not shield.
pub fn dose_at(
    sources: &[RadSource],
    rows: &[ChainRow],
    reach: u32,
    scale: i32,
    target: [i32; 3],
    class: &dyn Fn([i32; 3]) -> Option<usize>,
) -> u32 {
    let scale = scale.max(1);
    let mut sum = 0u64;
    for s in sources {
        let Some(row) = rows.get(usize::from(s.lot.iso)) else { continue };
        let mut raw = u64::from(s.lot.atoms) * u64::from(row.emit) / 1000;
        if raw == 0 {
            continue;
        }
        let mut at = s.pos.map(|v| v.div_euclid(scale));
        let d: [i64; 3] = std::array::from_fn(|i| i64::from(target[i]) - i64::from(at[i]));
        let n = d.map(i64::abs);
        if n.iter().any(|v| *v > i64::from(reach)) {
            continue;
        }
        let total = n[0] + n[1] + n[2];
        let mut done = [0i64; 3];
        // Integer line walk, one axis per step; ties go to x, then y, then z.
        for step in 0..total {
            let mut axis = usize::MAX;
            for i in 0..3 {
                if done[i] >= n[i] {
                    continue;
                }
                // Compare (2*done+1)/n between axes by cross-multiplying.
                if axis == usize::MAX || (2 * done[i] + 1) * n[axis] < (2 * done[axis] + 1) * n[i] {
                    axis = i;
                }
            }
            if axis == usize::MAX {
                break;
            }
            done[axis] += 1;
            at[axis] += if d[axis] > 0 { 1 } else { -1 };
            if step + 1 == total {
                break;
            }
            if let Some(c) = class(at) {
                let cut = u64::from(row.shield.get(c).copied().unwrap_or(0).min(100));
                raw = raw * (100 - cut) / 100;
            }
        }
        sum = sum.saturating_add(raw / (1 + total as u64));
    }
    u32::try_from(sum).unwrap_or(u32::MAX)
}

/// Emission pass, on the decay period boundary: the dose at the player's cell,
/// with harm above the safe dose. `None` between periods.
pub fn expose(world: &mut crate::world::World, field: &RadiationField, player: &crate::player::Player) -> Option<u32> {
    use crate::world::BlockId as B;
    if field.tick % DECAY_PERIOD != 0 {
        return None;
    }
    let t = table();
    if field.sources.is_empty() || t.reach_cells == 0 {
        return Some(0);
    }
    let size = crate::world::factory::step(world).max(1);
    let feet = player.pos.floor().as_ivec3().to_array().map(|v| v.div_euclid(size));
    let dose = {
        let w = &*world;
        let class = |cell: [i32; 3]| {
            let b = w.get(IVec3::from_array(cell.map(|v| v * size + size / 2)));
            if !b.is_solid() {
                return None;
            }
            let tags = b.material().reaction_tags;
            Some(if b == B::Stone || tags.contains(&"rock") {
                0
            } else if tags.contains(&"metal") {
                1
            } else {
                2
            })
        };
        dose_at(&field.sources, &t.rows, t.reach_cells, size, feet, &class)
    };
    let milli = dose_hurt_milli_worn(world, dose);
    if milli > 0 && world.rules.mode.interacts() {
        let hurt = milli as f32 / 1000.0;
        world.adventure.environment_damage(hurt, crate::world::adventure::death::Cause::Pollution);
    }
    Some(dose)
}

/// Current table; the embedded one until a development reload swaps it.
fn store() -> &'static RwLock<&'static Table> {
    static T: LazyLock<RwLock<&'static Table>> = LazyLock::new(|| RwLock::new(embedded()));
    &T
}

/// The table built into the binary; built once and kept for [`revert_to_embedded`].
fn embedded() -> &'static Table {
    static E: LazyLock<&'static Table> = LazyLock::new(|| {
        let table = build(EMBEDDED_TEXT).unwrap_or_else(|e| panic!("assets/isotope_decay.ron: {e}"));
        Box::leak(Box::new(table))
    });
    *E
}

const EMBEDDED_TEXT: &str = include_str!("../../../../../assets/isotope_decay.ron");

/// Development revert: put the built-in table back without reading a file.
/// Leaks nothing and does not count against [`RELOAD_CAP`]. `false` = the
/// built-in table was already live.
pub fn revert_to_embedded() -> bool {
    let hash = text_hash(EMBEDDED_TEXT);
    if hash == LIVE_HASH.load(std::sync::atomic::Ordering::Relaxed) {
        return false;
    }
    match store().write() {
        Ok(mut guard) => *guard = embedded(),
        Err(poisoned) => *poisoned.into_inner() = embedded(),
    }
    LIVE_HASH.store(hash, std::sync::atomic::Ordering::Relaxed);
    REVERTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    true
}

static REVERTS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Reverts to the built-in table since launch.
pub fn reverts() -> u32 {
    REVERTS.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn table() -> &'static Table {
    match store().read() {
        Ok(guard) => *guard,
        Err(poisoned) => *poisoned.into_inner(),
    }
}

/// Development reload: parse and check `dir/isotope_decay.ron` whole, then swap.
/// Any error keeps the current table. Each reload leaks one table, so swaps
/// stop at [`RELOAD_CAP`] per launch.
/// `Ok(false)` = the file text matches the live table's source, so nothing is
/// swapped, leaked or counted against the cap.
pub fn reload_from(dir: &std::path::Path) -> Result<bool, String> {
    let path = dir.join(RELOAD_FILE);
    // Check the size before reading so an oversized file is never allocated.
    let size = std::fs::metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?.len();
    if size > 1024 * 1024 {
        return Err(format!("{}: larger than 1 MiB", path.display()));
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    if text.len() > 1024 * 1024 {
        return Err(format!("{}: larger than 1 MiB", path.display()));
    }
    let hash = text_hash(&text);
    if hash == LIVE_HASH.load(std::sync::atomic::Ordering::Relaxed) {
        UNCHANGED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return Ok(false);
    }
    if reloads() >= RELOAD_CAP {
        return Err(format!("reload limit of {RELOAD_CAP} reached; restart to reload again"));
    }
    let table = build(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let leaked: &'static Table = Box::leak(Box::new(table));
    match store().write() {
        Ok(mut guard) => *guard = leaked,
        Err(poisoned) => *poisoned.into_inner() = leaked,
    }
    LIVE_HASH.store(hash, std::sync::atomic::Ordering::Relaxed);
    RELOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Ok(true)
}

/// FNV-1a over the source text; only compares reload inputs, never saved.
fn text_hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

static RELOADS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static UNCHANGED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Source hash of the live table; seeded from the embedded text on first reload.
static LIVE_HASH: LazyLock<std::sync::atomic::AtomicU64> = LazyLock::new(|| {
    std::sync::atomic::AtomicU64::new(text_hash(EMBEDDED_TEXT))
});

/// Reloads skipped because the file matched the live table.
pub fn unchanged_reloads() -> u32 {
    UNCHANGED.load(std::sync::atomic::Ordering::Relaxed)
}

/// Most development swaps per launch; bounds the tables leaked by reloads.
pub const RELOAD_CAP: u32 = 64;

/// File a reload of the radiation table reads under the asset directory.
pub const RELOAD_FILE: &str = "isotope_decay.ron";

/// True while the live table's source text is the built-in one (at launch,
/// after a revert, or after a reload of a file identical to the built-in text).
pub fn built_in_live() -> bool {
    LIVE_HASH.load(std::sync::atomic::Ordering::Relaxed) == text_hash(EMBEDDED_TEXT)
}

/// Successful development reloads since launch; reverts do not lower it, so
/// use [`built_in_live`] to tell which table is live.
pub fn reloads() -> u32 {
    RELOADS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Record `items` freshly packed waste items as a decaying lot at the machine.
pub fn pack(field: &mut RadiationField, p: IVec3, items: u32) {
    field.add(p.to_array(), table().packed, items.saturating_mul(ATOMS_PER_ITEM));
}

/// Lots persist beside the world, not in the save body, so the save version is
/// unchanged. A missing or damaged file means no lots. An empty field keeps no
/// file, so a world with the system off writes nothing new.
pub const FILE: &str = "radiation_lots.ron";
const FILE_VERSION: u32 = 1;
const MAX_FILE_BYTES: usize = 256 * 1024;

#[derive(serde::Serialize, serde::Deserialize)]
struct Stored {
    version: u32,
    tick: u64,
    /// (x, y, z, isotope id, atoms, remainder), in field order.
    lots: Vec<(i32, i32, i32, String, u32, u32)>,
    /// Chunk exposure ledger step count; left out while the ledger is empty.
    #[serde(default, skip_serializing_if = "is_zero")]
    ledger_tick: u64,
    /// (chunk x, chunk z, exposure); left out while the ledger is empty, so a
    /// file written without exposure is unchanged and older files still load.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    exposure: Vec<(i32, i32, u16)>,
}

fn is_zero(v: &u64) -> bool {
    *v == 0
}

type Ledger = crate::world::factory::nuclear::NuclearLedger;

/// Empty bytes for a field with no lots. Isotopes are stored by id so the
/// table can gain or reorder rows without changing old files.
#[allow(dead_code)]
pub fn encode(field: &RadiationField, ids: &[String]) -> Vec<u8> {
    encode_with(field, &Ledger::default(), ids)
}

/// `encode` plus the chunk exposure ledger. Exposure is kept only alongside
/// lots: with no lot left there is no file and the remaining exposure, which
/// only decays, restarts at zero.
pub fn encode_with(field: &RadiationField, ledger: &Ledger, ids: &[String]) -> Vec<u8> {
    let exposure: Vec<_> = ledger
        .exposure
        .iter()
        .filter(|(_, level)| **level > 0)
        .take(crate::world::factory::nuclear::MAX_CHUNKS)
        .map(|((x, z), level)| (*x, *z, *level))
        .collect();
    let ledger_tick = if exposure.is_empty() { 0 } else { ledger.tick };
    let lots: Vec<_> = field
        .sources
        .iter()
        .filter(|s| s.lot.atoms > 0)
        .filter_map(|s| {
            let id = ids.get(usize::from(s.lot.iso))?.clone();
            Some((s.pos[0], s.pos[1], s.pos[2], id, s.lot.atoms, s.lot.rem & 0xFFFF))
        })
        .take(engine_sim::radiation::MAX_SOURCES)
        .collect();
    if lots.is_empty() {
        return Vec::new();
    }
    ron::to_string(&Stored { version: FILE_VERSION, tick: field.tick, lots, ledger_tick, exposure })
        .unwrap_or_default()
        .into_bytes()
}

/// Lots with an id the table no longer has are dropped; duplicates merge.
#[allow(dead_code)]
pub fn decode(bytes: &[u8], ids: &[String]) -> Result<RadiationField, String> {
    decode_with(bytes, ids).map(|(field, _)| field)
}

/// `decode` plus the chunk exposure ledger; a file without exposure gives an
/// empty ledger. Levels are capped and chunks beyond the ledger limit refused.
pub fn decode_with(bytes: &[u8], ids: &[String]) -> Result<(RadiationField, Ledger), String> {
    use crate::world::factory::nuclear::{EXPOSURE_CAP, MAX_CHUNKS};
    if bytes.len() > MAX_FILE_BYTES {
        return Err("Radiation lot file exceeds size limit".into());
    }
    let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
    let stored: Stored = ron::from_str(text).map_err(|e| e.to_string())?;
    if stored.version != FILE_VERSION {
        return Err("Unsupported radiation lot file version".into());
    }
    if stored.lots.len() > engine_sim::radiation::MAX_SOURCES {
        return Err("Radiation lot file has too many lots".into());
    }
    if stored.exposure.len() > MAX_CHUNKS {
        return Err("Radiation lot file has too many exposed chunks".into());
    }
    let mut ledger = Ledger::default();
    for (x, z, level) in stored.exposure {
        if level > 0 {
            ledger.exposure.insert((x, z), level.min(EXPOSURE_CAP));
        }
    }
    if !ledger.exposure.is_empty() {
        ledger.tick = stored.ledger_tick;
    }
    let mut field = RadiationField { sources: Vec::new(), tick: stored.tick };
    for (x, y, z, id, atoms, rem) in stored.lots {
        let Some(iso) = ids.iter().position(|k| *k == id).and_then(|i| u16::try_from(i).ok()) else { continue };
        let before = field.sources.len();
        if field.add([x, y, z], iso, atoms) && field.sources.len() > before {
            if let Some(s) = field.sources.last_mut() {
                s.lot.rem = rem & 0xFFFF;
            }
        }
    }
    Ok((field, ledger))
}

/// Replaces the file through a temporary; empty bytes remove it.
pub fn save(world_dir: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    let path = world_dir.join(FILE);
    if bytes.is_empty() {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    let temporary = path.with_extension("ron.tmp");
    std::fs::write(&temporary, bytes)?;
    std::fs::rename(&temporary, &path)
}

#[allow(dead_code)]
pub fn load(field: &mut RadiationField, world_dir: &std::path::Path) {
    load_with(field, &mut Ledger::default(), world_dir);
}

/// `load` plus the chunk exposure ledger stored in the same file.
pub fn load_with(field: &mut RadiationField, ledger: &mut Ledger, world_dir: &std::path::Path) {
    let Ok(bytes) = std::fs::read(world_dir.join(FILE)) else { return };
    match decode_with(&bytes, &table().ids) {
        Ok((saved, exposure)) => {
            *field = saved;
            *ledger = exposure;
        }
        Err(e) => eprintln!("[radiation] ignored invalid {FILE}: {e}"),
    }
}

/// One fixed step of the decay field.
pub fn tick(field: &mut RadiationField) {
    field.step(&table().rows);
}
