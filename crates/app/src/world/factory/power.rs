//! Electrical units and battery banks.
//!
//! The factory simulates in fixed 0.25 s ticks and counts energy in integer
//! units. One unit is 250 J, which makes the bookkeeping read directly in SI:
//! a flow of one unit per tick is exactly 1 kW, and 14.4 units are 1 Wh.
//! Every number the interface shows (W, kW, Wh, kWh) comes from here.
use super::{Factory, Kind, Node, World};
use crate::world::{BlockId, chunk_coord_from_world_block};
use crate::world::adventure::hedrons;
use glam::IVec3;

pub const JOULES_PER_UNIT: f64 = 250.0;
pub const TICK_SECONDS: f64 = 1.0 / engine_content::fabrication::TICKS_PER_SECOND as f64;
/// Units in one watt-hour (3600 J / 250 J).
pub const UNITS_PER_WH: f64 = 3600.0 / JOULES_PER_UNIT;

/// Forge-energy-style flux units per factory unit (1:1, lossless).
pub const FLUX_PER_UNIT: u32 = 1;
/// Converts external flux to factory units (integer, saturating).
pub fn flux_to_units(flux: u32) -> u32 { flux / FLUX_PER_UNIT }
/// Converts factory units to external flux (inverse of `flux_to_units`).
pub fn units_to_flux(units: u32) -> u32 { units.saturating_mul(FLUX_PER_UNIT) }
/// Every consumer keeps a small local buffer it fills from the grid.
pub use engine_content::fabrication::CONSUMER_BUFFER;
/// Generator output buffer (500 kJ).
pub const GENERATOR_BUFFER: u32 = 2000;

pub const THERMOELECTRIC_MODE: u32 = 3;
const WATERWHEEL_MODE: u32 = 4;

pub fn passive_rating(mode: u32) -> Option<u32> {
    match mode {
        THERMOELECTRIC_MODE => Some(8),
        WATERWHEEL_MODE => Some(6),
        hedrons::TAP_MODE => Some(hedrons::TAP_RATING),
        _ => solar_tier(mode).map(|t| t.peak_kw),
    }
}

#[derive(Clone, Copy)]
pub struct ThermalPair {
    pub faces: [Option<BlockId>; 2],
    pub rate: u32,
}

fn horizontal_faces(size: i32) -> [[IVec3; 2]; 2] {
    let mid = size / 2;
    [
        [IVec3::new(-1, mid, mid), IVec3::new(size, mid, mid)],
        [IVec3::new(mid, mid, -1), IVec3::new(mid, mid, size)],
    ]
}

pub(super) fn thermal_pairs(p: IVec3, size: i32, mut read: impl FnMut(IVec3) -> Option<BlockId>) -> [ThermalPair; 2] {
    horizontal_faces(size).map(|offsets| {
        let faces = offsets.map(|offset| read(p + offset));
        let rate = match faces {
            [Some(BlockId::ThermalHotBlock), Some(BlockId::ThermalColdBlock)]
            | [Some(BlockId::ThermalColdBlock), Some(BlockId::ThermalHotBlock)]
            => 4,
            [Some(BlockId::Lava), Some(BlockId::Ice)]
            | [Some(BlockId::Ice), Some(BlockId::Lava)] => 4,
            [Some(BlockId::Lava), Some(BlockId::Water)]
            | [Some(BlockId::Water), Some(BlockId::Lava)] => 2,
            _ => 0,
        };
        ThermalPair { faces, rate }
    })
}

pub(super) fn sample_passive(world: &World, p: IVec3, size: i32, mode: u32,
    contacts: &mut super::thermal::Contacts) -> (u32, &'static str)
{
    if let Some(tier) = solar_tier(mode) {
        return sample_solar(world, p, size, tier);
    }
    if mode == THERMOELECTRIC_MODE {
        let pairs = thermal_pairs(p, size, |face| contacts.sample(world, face));
        let rate = generator_output(pairs.iter().map(|pair| pair.rate).sum());
        let waiting = pairs.iter().any(|pair| pair.faces.contains(&None));
        return (rate, if waiting { "Waiting for world data" } else { "Needs opposite hot and cold faces" });
    }
    let known = |q| world.chunks.contains_key(&chunk_coord_from_world_block(q));
    let mut waiting = false;
    let mut rate: u32 = 0;
    for offset in horizontal_faces(size).into_iter().flatten() {
        let intake = p + offset;
        let drop = intake - IVec3::Y;
        if !known(intake) || !known(drop) {
            waiting = true;
            continue;
        }
        // A drop with free capacity distinguishes a spillway from a pool.
        if !world.get(drop).is_solid() && world.water_fill(drop) < 0.75 {
            rate = rate.max((world.water_fill(intake) * 6.0).floor() as u32);
        }
    }
    let idle = if waiting {
        "Waiting for world data"
    } else {
        "Needs water over a free drop"
    };
    (generator_output(rate.min(passive_rating(mode).unwrap_or(0))), idle)
}

/// Waterwheel shaft work debits the intake water: each rate unit spent this
/// step removes 1/64 of a cell from the intake that drove it (floored at dry).
/// No-op under the cellular water view, which owns its own exchange.
pub(super) fn debit_waterwheels(world: &mut World, size: i32, rates: &std::collections::HashMap<IVec3, (u32, &'static str)>) {
    let mut debits = Vec::new();
    for (&p, node) in &world.factory.nodes {
        if !node.enabled || node.kind != Kind::Generator || node.mode != WATERWHEEL_MODE {
            continue;
        }
        let Some(&(rate, _)) = rates.get(&p) else { continue };
        if rate == 0 {
            continue;
        }
        let best = horizontal_faces(size).into_iter().flatten()
            .map(|o| p + o)
            .filter(|&i| !world.get(i - IVec3::Y).is_solid() && world.water_fill(i - IVec3::Y) < 0.75)
            .max_by_key(|&i| (world.water_microlitres(i), i.to_array()));
        if let Some(intake) = best {
            let unit = engine_core::environment::cell_volume(world.voxel_scale) / 64;
            debits.push((intake, u64::from(rate) * unit));
        }
    }
    debits.sort_unstable_by_key(|(p, _)| p.to_array());
    world.factory.waterwheel_turning |= !debits.is_empty();
    for (intake, amount) in debits {
        let have = world.water_microlitres(intake);
        world.set_water_microlitres(intake, have.saturating_sub(amount));
    }
}

pub(super) fn sample_hedron_taps(
    world: &World,
    size: i32,
    rates: &mut std::collections::HashMap<IVec3, (u32, &'static str)>,
    activity: &mut Vec<hedrons::TapActivity>,
) {
    let mut sources = std::collections::HashMap::<IVec3, (u32, Vec<(IVec3, u32)>)>::new();
    for (&p, node) in &world.factory.nodes {
        if !node.enabled || node.kind != Kind::Generator || node.mode != hedrons::TAP_MODE {
            continue;
        }
        match hedrons::tap_source(world, p, size) {
            Ok((source, capacity)) => {
                let demand = GENERATOR_BUFFER.saturating_sub(node.energy).min(hedron_draw_limit(node.target));
                if demand == 0 {
                    rates.insert(p, (0, "Buffer Full"));
                    continue;
                }
                rates.insert(p, (0, "Source Capacity Shared"));
                sources.entry(source).or_insert_with(|| (capacity, Vec::new())).1.push((p, demand));
            }
            Err(status) => { rates.insert(p, (0, status)); }
        }
    }
    for (source, (capacity, mut taps)) in sources {
        taps.sort_unstable_by_key(|(p, _)| p.to_array());
        let count = taps.len();
        taps.rotate_left(world.factory.cursor % count);
        let mut remaining = generator_output(capacity);
        while remaining > 0 {
            let before = remaining;
            for (p, demand) in &mut taps {
                if *demand > 0 && remaining > 0 {
                    if let Some(r) = rates.get_mut(p) {
                        r.0 += 1;
                    }
                    *demand -= 1;
                    remaining -= 1;
                }
            }
            if remaining == before {
                break;
            }
        }
        activity.extend(taps.into_iter().filter_map(|(collector, _)| {
            rates.get(&collector).is_some_and(|r| r.0 > 0).then_some(hedrons::TapActivity { source, collector })
        }));
    }
}

pub(crate) fn hedron_draw_limit(target: u32) -> u32 {
    if target == 0 { hedrons::TAP_RATING } else { target.min(hedrons::TAP_RATING) }
}

pub const MITHRIL_TIER: u32 = 3;
pub const MITHRIL_MIN_TIER: u32 = 1;

pub fn accepts_mithril(tier: u32) -> bool {
    (MITHRIL_MIN_TIER..MITHRIL_TIER).contains(&tier)
}

fn battery_tier(tier: u32) -> &'static crate::world::industry::config::BatteryTier {
    let tiers = &crate::world::industry::config::CONFIG.battery_tiers;
    &tiers[(tier as usize).min(tiers.len() - 1)]
}

/// Battery capacity by tier, from `assets/industry.ron`.
pub fn battery_capacity(tier: u32) -> u32 {
    (battery_tier(tier).capacity_wh as f64 * UNITS_PER_WH).round() as u32
}

/// Mana font buffer: a Battery in mode 3 holds mana at 4 units each.
/// Returns (stored, capacity, drain per second) in mana, or None otherwise.
pub fn mana_pool(n: &super::Node) -> Option<(u32, u32, u32)> {
    if n.kind != super::Kind::Battery || n.mode != 3 {
        return None;
    }
    let drain = crate::world::industry::config::CONFIG.mana_pool_drain_per_s;
    Some((n.energy / 4, battery_capacity(n.upgrade as u32) / 4, drain))
}

/// Mana pool recurring drain in mana per second (default; RON overrides).
pub const MANA_POOL_DRAIN: u32 = 20;

/// Read-time pool line: quarter bucket of fill, capacity and drain.
pub fn mana_pool_line(stored: u32, cap: u32, drain: u32) -> String {
    let q = (stored as u64 * 4 / cap.max(1) as u64).min(3);
    let fill = ["under 25%", "25-50%", "50-75%", "over 75%"][q as usize];
    format!("Mana pool {fill} of {cap} mana, drains up to {drain} mana/s")
}

/// Read-time status string for a node. For an enabled mana pool (Battery mode 3),
/// computes capacity and drain from node state so step-time writers cannot leave it stale.
pub fn display_status(n: &Node) -> String {
    if n.enabled
        && let Some((stored, cap, drain)) = mana_pool(n)
    {
        if n.status.starts_with("Mana burst ") {
            return n.status.to_string();
        }
        if stored >= cap && cap > 0 {
            return "Mana pool full".to_string();
        }
        if stored == 0 {
            return "Mana pool empty".to_string();
        }
        return mana_pool_line(stored, cap, drain);
    }
    n.status.to_string()
}

/// Result of one directed mana burst. `sent` leaves the source, `delivered`
/// reaches the receiver, `lost` dissipates in range; sent == delivered + lost + refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BurstOutcome {
    pub sent: u32,
    pub delivered: u32,
    pub lost: u32,
    pub refused: u32,
    pub status: &'static str,
}

/// Resolve a burst over `tiles` of range. `loss_permille_per_tile` is data;
/// `room` is the receiver's free capacity (None = no route). Refused mana is
/// not sent, so the source keeps it.
pub fn mana_burst(packet: u32, tiles: u32, loss_permille_per_tile: u32, room: Option<u32>) -> BurstOutcome {
    let Some(room) = room else {
        return BurstOutcome { sent: 0, delivered: 0, lost: 0, refused: packet, status: "Blocked route" };
    };
    let keep = 1000u32.saturating_sub(loss_permille_per_tile.saturating_mul(tiles)) as u64;
    let arriving = (packet as u64 * keep / 1000) as u32;
    let delivered = arriving.min(room);
    if delivered == 0 {
        return BurstOutcome { sent: 0, delivered: 0, lost: 0, refused: packet, status: if arriving == 0 { "Dissipated" } else { "Receiver full" } };
    }
    let sent = if arriving == 0 { 0 } else { (delivered as u64 * packet as u64).div_ceil(arriving as u64) as u32 };
    BurstOutcome { sent, delivered, lost: sent - delivered, refused: packet - sent, status: "Delivered" }
}

/// Charge and discharge limit by tier, from `assets/industry.ron`.
pub fn battery_rate(tier: u32) -> u32 {
    battery_tier(tier).rate_kw
}

pub fn battery_tier_name(tier: u32) -> &'static str {
    &battery_tier(tier).name
}

/// First generator mode that is a solar collector; one mode per solar tier.
pub const SOLAR_MODE: u32 = hedrons::TAP_MODE + 1;

fn solar_tier(mode: u32) -> Option<&'static crate::world::industry::config::SolarTier> {
    let index = mode.checked_sub(SOLAR_MODE)? as usize;
    crate::world::industry::config::CONFIG.solar_tiers.get(index)
}

/// Generator mode labels: fixed modes, then one per solar tier.
pub static GENERATOR_MODES: std::sync::LazyLock<Vec<&'static str>> = std::sync::LazyLock::new(|| {
    let mut modes = vec![
        "Combustion: burns coke, coal, bio-ethanol, creosote or charcoal for 16 kW",
        "Arcane pile: burns arcane cores for 64 kW. Needs coolant water or it melts down",
        "Biomass burner: burns fungal biomass, mulched logs and leaves at 12 kW",
        "Thermoelectric: hot + cold blocks, or lava + ice, give 4 kW per axis. Lava + water gives 2 kW.",
        "Waterwheel: water above a free drop beside the rotor. Up to 6 kW",
        "Fuel-fired boiler",
        "Hedron Tap · Shielded Chamber · Clear Path 8 m · Shared Capacity 6 kW",
    ];
    modes.extend(crate::world::industry::config::CONFIG.solar_tiers.iter().map(|t| t.label.as_str()));
    modes
});

/// Daylight in per-mille: zero at night, rising to 1000 at noon.
pub fn daylight_per_mille(time_of_day: f32) -> u32 {
    use crate::world::bed::{DAWN, DUSK};
    let t = time_of_day.rem_euclid(1.0);
    if !(DAWN..DUSK).contains(&t) {
        return 0;
    }
    ((std::f32::consts::PI * (t - DAWN) / (DUSK - DAWN)).sin() * 1000.0).round().clamp(0.0, 1000.0) as u32
}

/// Solar output for one tick: daylight times the share of top-face columns with
/// open sky. Reads only loaded chunks; unknown columns count as waiting.
fn sample_solar(world: &World, p: IVec3, size: i32, tier: &crate::world::industry::config::SolarTier)
    -> (u32, &'static str)
{
    if !world.rules.systems.enabled("automation") {
        return (0, "Paused");
    }
    if let Some(sys) = &tier.requires_system {
        if !world.rules.systems.enabled(sys) {
            return (0, "Orbit relay needs the space system");
        }
    }
    let light = match sky_light(world, p, size, tier.open_sky_m as f32) {
        Ok(light) => light,
        Err(status) => return (0, status),
    };
    if light < tier.min_light_per_mille {
        return (0, "Light too weak for this tier");
    }
    (generator_output((tier.peak_kw * light).div_ceil(1000)), "Generating")
}

/// Daylight on a machine's top face, per mille: daylight times the share of
/// top-face columns with `open_sky_m` metres of open sky. Reads loaded chunks only.
pub(super) fn sky_light(world: &World, p: IVec3, size: i32, open_sky_m: f32) -> Result<u32, &'static str> {
    let daylight = daylight_per_mille(world.sandbox.climate.time_of_day());
    if daylight == 0 {
        return Err("Needs daylight");
    }
    let reach = (open_sky_m / world.voxel_scale.meters()).ceil() as i32;
    let (mut open, mut total) = (0u32, 0u32);
    for dz in 0..size {
        for dx in 0..size {
            total += 1;
            let mut clear = true;
            for dy in 0..reach {
                let q = p + IVec3::new(dx, size + dy, dz);
                if !world.chunks.contains_key(&chunk_coord_from_world_block(q)) {
                    return Err("Waiting for world data");
                }
                if world.get(q).is_solid() {
                    clear = false;
                    break;
                }
            }
            open += u32::from(clear);
        }
    }
    let light = daylight * open / total.max(1);
    if light == 0 {
        return Err("Needs open sky above");
    }
    Ok(light)
}

/// Watts for a flow of `units` per tick.
pub fn watts(units_per_tick: f64) -> f64 {
    units_per_tick * JOULES_PER_UNIT / TICK_SECONDS
}

/// `16 kW`, `850 W`, `1.25 MW`.
pub fn fmt_power(units_per_tick: f64) -> String {
    let w = watts(units_per_tick);
    let a = w.abs();
    if a >= 1.0e6 {
        format!("{:.2} MW", w / 1.0e6)
    } else if a >= 1.0e3 {
        let kw = w / 1.0e3;
        if (kw - kw.round()).abs() < 0.05 {
            format!("{kw:.0} kW")
        } else {
            format!("{kw:.1} kW")
        }
    } else {
        format!("{w:.0} W")
    }
}

/// `12.5 Wh`, `3.40 kWh`.
pub fn fmt_energy(units: f64) -> String {
    let wh = units / UNITS_PER_WH;
    if wh.abs() >= 1000.0 {
        format!("{:.2} kWh", wh / 1000.0)
    } else if wh.abs() >= 10.0 {
        format!("{wh:.0} Wh")
    } else {
        format!("{wh:.1} Wh")
    }
}

/// Wall gauge for a signal strength (0..=max): `Signal 7/15 [#######--------]`.
/// Same bar grammar as other gauges; strength is clamped to the range.
pub fn fmt_signal_gauge(strength: u32, max: u32) -> String {
    let max = max.max(1);
    let s = strength.min(max);
    let bar: String = (0..max).map(|i| if i < s { '#' } else { '-' }).collect();
    format!("Signal {s}/{max} [{bar}]")
}

/// Wall lamp state for a signal strength: lit at any non-zero strength.
pub fn signal_lamp_lit(strength: u32, threshold: u32) -> bool {
    strength > 0 && strength >= threshold
}

/// `100 kJ`, `1.2 MJ`, for a batch or a fuel portion.
pub fn fmt_joules(units: f64) -> String {
    let j = units * JOULES_PER_UNIT;
    if j >= 1.0e6 {
        format!("{:.2} MJ", j / 1.0e6)
    } else if j >= 1.0e3 {
        format!("{:.0} kJ", j / 1.0e3)
    } else {
        format!("{j:.0} J")
    }
}

/// Combustion fuels for the coal generator, in the order it prefers them.
/// `(resource, portion taken, units released)`. A portion is 1/4 of an item.
/// Biomass burner (generator mode 2): 200 kJ per item of biomass at 12 kW.
pub const BIOMASS_FUEL: (usize, u32, u32) = (13, 16, 200);
pub const BIOMASS_RATE: u32 = 12;

pub const COMBUSTION_FUELS: [(usize, u32, u32); 5] = [
    (super::COKE, 16, 800),
    (3, 16, 400),
    (super::ETHANOL, 16, 600),
    (super::CREOSOTE, 16, 300),
    (super::CHARCOAL, 16, 240),
];
/// Largest portion any combustion fuel releases; bounds a saved `burn`.
pub const MAX_COMBUSTION_BURN: u32 = 800;

/// Battery behaviour, stored in `Node::mode`.
pub const BATTERY_MODES: [&str; 8] = [
    "Balanced: stores surplus and covers shortfalls",
    "Charge only: charges from generators or discharge-only banks",
    "Discharge only: feeds machines and charge-only banks",
    "Mana font: within 6 m, turns stored charge into the wielder's mana",
    "Keep-awake: spends stored charge to keep distant machines within 24 m running",
    "Energy hatch: charges from the grid and feeds only the machines it touches, up to its tier rate",
    "Bridge: joins networks; intake stops when full, cable loss on intake",
    "Converter: turns shaft or generator output into cable power; the lost share leaves as heat",
];

/// Transformer winding loss per thousand of surplus intake (leaves as heat).
pub const TRANSFORMER_LOSS_PERMILLE: u32 = 5;

/// Battery `Node::mode` for a power bridge between cable networks.
pub const BRIDGE_MODE: u32 = 6;

/// Battery `Node::mode` for a lossy kinetic/electric converter. Intake keeps
/// `efficiency_permille` of the energy; the rest is counted as heat.
pub const CONVERTER_MODE: u32 = 7;

static CONVERTER_EFFICIENCY: std::sync::LazyLock<u32> = std::sync::LazyLock::new(|| {
    #[derive(serde::Deserialize)]
    struct Row {
        #[serde(alias = "efficiency_permille")]
        generator_efficiency_permille: u32,
        #[serde(default)]
        #[allow(dead_code)]
        motor_efficiency_permille: u32,
    }
    ron::from_str::<Row>(include_str!("../../../../../assets/converters.ron"))
        .map(|r| r.generator_efficiency_permille.min(1000))
        .unwrap_or_else(|error| {
            eprintln!("[assets] converters.ron refused: {error}");
            0
        })
});

/// Heat share (permille) a converter sheds on intake at `tier`.
fn converter_loss_permille() -> u32 {
    1000 - *CONVERTER_EFFICIENCY
}

/// Battery `Node::mode` for an energy hatch: one admission point that charges
/// from its cable network and powers adjacent machines directly.
pub const HATCH_MODE: u32 = 5;

impl Factory {
    /// Energy hatches feed the machines on their six faces, at most the
    /// hatch's tier rate (or its set limit) per tick, shared in face order.
    /// A hatch never feeds storage or generators, and never discharges into
    /// its cable network. Runs once per factory tick before machines work.
    pub(super) fn feed_energy_hatches(&mut self, size: i32) {
        let mut hatches: Vec<IVec3> = self
            .nodes
            .iter()
            .filter(|(_, n)| n.kind == Kind::Battery && n.enabled && n.mode == HATCH_MODE && n.energy > 0)
            .map(|(p, _)| *p)
            .collect();
        hatches.sort_unstable_by_key(|p| p.to_array());
        for hatch in hatches {
            let mut allowance = self.pool_limits(hatch).1;
            let mut delivered = 0u32;
            for d in super::DIRS {
                let target = hatch + d * size;
                let Some(store) = self.nodes.get(&hatch).map(|n| n.energy) else { break };
                if allowance == 0 || store == 0 {
                    break;
                }
                let Some(machine) = self.nodes.get_mut(&target) else { continue };
                if !machine.enabled
                    || !machine.kind.powered()
                    || machine.kind.generator()
                    || machine.kind.stores_power()
                {
                    continue;
                }
                let room = super::residential::buffer(machine).saturating_sub(machine.energy);
                let transfer = room.min(store).min(allowance);
                if transfer == 0 {
                    continue;
                }
                machine.energy += transfer;
                machine.flow -= transfer as i32;
                allowance -= transfer;
                delivered += transfer;
                if let Some(h) = self.nodes.get_mut(&hatch) {
                    h.energy -= transfer;
                    h.flow -= transfer as i32;
                }
            }
            if delivered > 0 {
                self.stats.storage(delivered, false, false);
                self.stats.delivery(delivered);
            }
        }
        if self.mana_bursts {
            self.fire_mana_bursts(size);
            if super::mana_net::CONFIG.enabled {
                super::mana_net::step_mana(&mut self.nodes, size);
            }
        }
    }

    /// Each enabled mana font (Battery mode 3) fires one burst per tick along
    /// the first axis whose nearest node within range is another mana font.
    /// A different node in the way blocks that axis. Range loss is 5% per tile.
    fn fire_mana_bursts(&mut self, size: i32) {
        const RANGE: i32 = 8;
        const PACKET_MANA: u32 = 20;
        const LOSS_PERMILLE: u32 = 50;
        // Recurring leak: each pool loses its listed drain per second (4 units per mana).
        let tps = engine_content::fabrication::TICKS_PER_SECOND as u32;
        let mut keys: Vec<IVec3> = self.nodes.keys().copied().collect();
        keys.sort_unstable_by_key(|p| p.to_array());
        for k in keys {
            if let Some(n) = self.nodes.get_mut(&k) {
                if let Some((_, _, drain)) = mana_pool(n) {
                    n.energy = n.energy.saturating_sub((drain * 4 / tps.max(1)).max(1));
                }
            }
        }
        let mut fonts: Vec<IVec3> = self
            .nodes
            .iter()
            .filter(|(_, n)| n.enabled && mana_pool(n).is_some_and(|m| m.0 > 0))
            .map(|(p, _)| *p)
            .collect();
        fonts.sort_unstable_by_key(|p| p.to_array());
        for src in fonts {
            for d in super::DIRS {
                let hit = (1..=RANGE).find_map(|t| self.nodes.get(&(src + d * size * t)).map(|n| (t, n)));
                let Some((tiles, n)) = hit else { continue };
                let room = mana_pool(n).filter(|_| n.enabled).map(|m| m.1.saturating_sub(m.0));
                let Some(room) = room else {
                    self.burst_status = ("Blocked route", 0, 0);
                    continue;
                };
                let Some(stored) = self.nodes.get(&src).and_then(mana_pool).map(|m| m.0) else { break };
                let out = mana_burst(PACKET_MANA.min(stored), tiles as u32, LOSS_PERMILLE, Some(room));
                self.burst_status = (out.status, out.delivered, out.lost);
                if out.sent == 0 {
                    continue;
                }
                if let Some(s) = self.nodes.get_mut(&src) {
                    s.energy -= out.sent * 4;
                }
                if let Some(r) = self.nodes.get_mut(&(src + d * size * tiles)) {
                    r.energy += out.delivered * 4;
                }
                break;
            }
        }
    }
}


/// Measured state of one cable network, refreshed every tick.
#[derive(Clone, Copy, Debug, Default)]
#[cfg_attr(feature = "multiplayer", derive(serde::Serialize, serde::Deserialize))]
pub struct NetStats {
    /// A generator or discharge-capable store energized the grid this tick.
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub energized: bool,
    /// Units generated this tick (kW).
    pub generation: u32,
    /// Units drawn by machines this tick (kW).
    pub load: u32,
    /// Net battery flow this tick; positive while charging.
    pub battery_flow: i32,
    pub stored: u64,
    pub capacity: u64,
    pub machines: u16,
    pub generators: u16,
    /// Storage ports: batteries, transformers, matrix ports.
    pub batteries: u16,
    /// Cable tier and the units it carried this tick.
    pub tier: u32,
    pub throughput: u32,
}

impl NetStats {
    /// Seconds of the present load the stored charge would cover, if the
    /// grid is running a deficit.
    pub fn runtime_seconds(&self) -> Option<f64> {
        let deficit = self.load as i64 - self.generation as i64;
        (deficit > 0 && self.stored > 0)
            .then(|| self.stored as f64 / deficit as f64 * TICK_SECONDS)
    }
}

#[derive(serde::Deserialize)]
struct TractionRow {
    segment_draw: u32,
    min_supply: u32,
}

static TRACTION: std::sync::LazyLock<TractionRow> = std::sync::LazyLock::new(|| {
    ron::from_str(include_str!("../../../../../assets/rail_traction.ron")).unwrap_or_else(|error| {
        eprintln!("[assets] rail_traction.ron refused: {error}");
        TractionRow { segment_draw: 4, min_supply: 4 }
    })
});

/// Traction on one rail segment fed by a cable network.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Traction {
    Powered { draw: u32 },
    Dead,
}

/// Metered traction: a segment is powered only while the network is energized
/// and its unused supply covers the segment draw. The caller debits `draw`
/// from the network load for that tick.
pub fn rail_traction(world: &World, stats: &NetStats) -> Traction {
    if !world.rules.systems.enabled("automation") {
        return Traction::Dead;
    }
    let supply = stats.generation.saturating_add(stats.stored.min(u32::MAX as u64) as u32);
    let spare = supply.saturating_sub(stats.load);
    if stats.energized && spare >= TRACTION.min_supply.max(TRACTION.segment_draw) {
        Traction::Powered { draw: TRACTION.segment_draw }
    } else {
        Traction::Dead
    }
}

/// Player text for the traction readout.
pub fn traction_text(t: Traction) -> String {
    match t {
        Traction::Powered { draw } => format!("Traction powered, drawing {draw} kW"),
        Traction::Dead => "No traction: line has no power".to_string(),
    }
}

/// A cable network status that means the span reaches no working endpoint.
fn net_isolated(status: &str) -> bool {
    matches!(status, "No connection" | "No power source" | "No load")
}

/// Transformer throughput by tier: 64 kW, 512 kW, 4 MW. It buffers two
/// ticks' worth, enough to carry energy between two cable networks.
pub fn transformer_rate(tier: u32) -> u32 {
    scale(64 * 8u32.pow(tier.min(2)), BALANCE.transformer_rate_percent)
}

#[derive(serde::Deserialize)]
struct BalanceProfile {
    cable_capacity_percent: u32,
    cable_loss_percent: u32,
    gear_loss_percent: u32,
    transformer_rate_percent: u32,
    #[serde(default = "hundred")]
    generator_output_percent: u32,
    #[serde(default = "hundred")]
    machine_speed_percent: u32,
}

fn hundred() -> u32 {
    100
}

/// Scales per-tick machine progress steps by the balance profile (at least 1).
pub fn machine_steps(steps: u32) -> u32 {
    scale(steps, BALANCE.machine_speed_percent).max(1)
}

/// Scales a generator's per-tick output by the balance profile.
pub fn generator_output(value: u32) -> u32 {
    scale(value, BALANCE.generator_output_percent)
}

static BALANCE: std::sync::LazyLock<BalanceProfile> = std::sync::LazyLock::new(|| {
    ron::from_str(include_str!("../../../../../assets/balance.ron")).unwrap_or_else(|error| {
        eprintln!("[assets] balance.ron refused: {error}");
        BalanceProfile {
            cable_capacity_percent: 100,
            cable_loss_percent: 100,
            gear_loss_percent: 100,
            transformer_rate_percent: 100,
            generator_output_percent: 100,
            machine_speed_percent: 100,
        }
    })
});

fn scale(value: u32, percent: u32) -> u32 {
    (value as u64 * percent as u64 / 100).min(u32::MAX as u64) as u32
}

/// Cable tiers. Cables of different tiers do not join; a transformer (or any
/// storage touching both) carries energy across.
pub fn cable_capacity(tier: u32) -> u32 {
    scale(
        match tier {
            0 => 256,
            1 => 2000,
            _ => 16000,
        },
        BALANCE.cable_capacity_percent,
    )
}
/// Resistive loss per thousand units delivered: higher voltage loses less.
pub fn cable_loss_permille(tier: u32) -> u32 {
    scale(
        match tier {
            0 => 20,
            1 => 10,
            _ => 0,
        },
        BALANCE.cable_loss_percent,
    )
}
/// Gear pair with an integer tooth ratio. Speed scales by in/out, torque by
/// out/in, then a permille friction loss is taken from torque, so output work
/// is input work minus the stated loss. Returns (speed, torque, lost_work),
/// all integers; lost_work = in_work - out_work. None for zero teeth.
pub fn gear_pair(speed: u32, torque: u32, in_teeth: u32, out_teeth: u32, loss_permille: u32) -> Option<(u32, u32, u64)> {
    if in_teeth == 0 || out_teeth == 0 {
        return None;
    }
    let out_speed = (speed as u64 * in_teeth as u64 / out_teeth as u64) as u32;
    let ideal = torque as u64 * out_teeth as u64 / in_teeth as u64;
    let loss_permille = scale(loss_permille, BALANCE.gear_loss_percent);
    let out_torque = (ideal * 1000u64.saturating_sub(loss_permille.min(1000) as u64) / 1000) as u32;
    let in_work = speed as u64 * torque as u64;
    let out_work = out_speed as u64 * out_torque as u64;
    Some((out_speed, out_torque, in_work.saturating_sub(out_work)))
}
pub fn cable_tier_name(tier: u32) -> &'static str {
    match tier {
        0 => "Copper cable",
        1 => "HV armoured cable",
        _ => "Resonant superconductor",
    }
}

/// A storage port's view of its energy pool.
#[derive(Clone, Copy)]
struct Store {
    pool: IVec3,
    charge: bool,
    discharge: bool,
    service_output: bool,
}

impl Store {
    fn key(self) -> (IVec3, bool) { (self.pool, self.service_output) }
}

/// Ports are in network order. Within this pass a generator can only lose
/// charge, so later consumers and storage can skip ports already exhausted.
fn draw_generation(
    nodes: &mut crate::fast_hash::FastMap<IVec3, Node>,
    sources: &mut &[IVec3],
    demand: u32,
    mut committed: impl FnMut(IVec3, u32),
) -> u32 {
    let mut left = demand;
    while left > 0 {
        let Some((&pos, rest)) = sources.split_first() else { break };
        let Some(source) = nodes.get_mut(&pos) else {
            *sources = rest;
            continue;
        };
        if source.enabled && source.kind.generator() && source.energy > 0 {
            let spent = left.min(source.energy);
            source.energy -= spent;
            left -= spent;
            committed(pos, spent);
            if source.energy > 0 {
                break;
            }
        }
        *sources = rest;
    }
    demand - left
}

impl Factory {
    fn store_of(&self, p: IVec3, tier: u32) -> Option<Store> {
        let n = self.nodes.get(&p)?;
        if !n.enabled {
            return None;
        }
        match n.kind {
            Kind::Battery => Some(Store {
                pool: p,
                charge: matches!(n.mode, 0 | 1 | 3 | HATCH_MODE | BRIDGE_MODE | CONVERTER_MODE),
                discharge: matches!(n.mode, 0 | 2 | BRIDGE_MODE | CONVERTER_MODE),
                service_output: false,
            }),
            Kind::Transformer => Some(Store {
                pool: p,
                charge: true,
                discharge: true,
                service_output: false,
            }),
            Kind::ServiceTransformer if super::residential::accepts_tier(n.kind, tier) => Some(Store {
                pool: p,
                charge: tier == super::residential::PRIMARY,
                discharge: tier == super::residential::SECONDARY,
                service_output: tier == super::residential::SECONDARY,
            }),
            Kind::InductionPort if n.formed => n.pool.map(|pool| Store {
                pool,
                charge: n.mode == 0,
                discharge: n.mode == 1,
                service_output: false,
            }),
            _ => None,
        }
    }

    /// Capacity and per-tick rate of an energy pool.
    pub fn pool_limits(&self, pool: IVec3) -> (u32, u32) {
        let Some(n) = self.nodes.get(&pool) else {
            return (0, 0);
        };
        match n.kind {
            Kind::Battery => {
                let rate = battery_rate(n.upgrade);
                let limit = if n.target > 0 { n.target.min(rate) } else { rate };
                (battery_capacity(n.upgrade), limit)
            }
            Kind::Transformer => (transformer_rate(n.upgrade) * 2, transformer_rate(n.upgrade)),
            Kind::ServiceTransformer => {
                let rating = super::residential::TRANSFORMER_KW;
                (rating * 2, rating)
            }
            Kind::InductionPort | Kind::InductionCell => (n.store_cap, n.store_rate),
            _ => (0, 0),
        }
    }

    /// Moves energy over each cable network for one tick: generators feed
    /// machines, storage covers what generators cannot, and any surplus
    /// charges storage. A network carries at most its cable tier's capacity.
    /// Consumer priority rotates so an undersized grid still lets every
    /// machine work some of the time. Each storage pool has one rate
    /// allowance per tick, shared by every network it touches.
    pub(super) fn distribute_power(&mut self, size: i32) {
        self.sample_service_requests();
        let mut allowance: std::collections::HashMap<(IVec3, bool), u32> = Default::default();
        let mut stats = vec![NetStats::default(); self.power.len()];
        let mut order: Vec<_> = (0..self.power.len()).collect();
        // Charge the directional transformer from the primary before the
        // secondary draws. Legacy bidirectional banks retain their ordering.
        order.sort_by_key(|&i| {
            let net = &self.power[i];
            let service_primary = net.tier == super::residential::PRIMARY
                && net.ports.iter().any(|p| self.nodes.get(p).is_some_and(|n| n.kind == Kind::ServiceTransformer));
            (!service_primary, i)
        });
        for ni in order {
            let ports = self.power[ni].ports.clone();
            let mut budget = cable_capacity(self.power[ni].tier);
            let mut net = NetStats {
                tier: self.power[ni].tier,
                ..NetStats::default()
            };
            if ports.is_empty() {
                stats[ni] = net;
                continue;
            }
            let network = &mut self.power[ni];
            let mut trace = network.trace.take().unwrap_or_else(|| {
                super::power_trace::Trace::new(network, size, &self.nodes)
            });
            let mut record = |source, target, amount| {
                trace.transfer(source, target, amount);
            };
            let stores: Vec<(IVec3, Store)> = ports
                .iter()
                .filter_map(|&p| self.store_of(p, net.tier).map(|s| (p, s)))
                .collect();
            for (_, s) in &stores {
                let rate = self.pool_limits(s.pool).1;
                allowance.entry(s.key()).or_insert(rate);
            }
            net.energized = ports.iter().any(|p| {
                self.nodes
                    .get(p)
                    .is_some_and(|n| n.enabled && n.kind.generator() && n.energy > 0)
            }) || stores.iter().any(|(_, s)| {
                s.discharge
                    && self.nodes.get(&s.pool).is_some_and(|n| n.energy > 0)
                    && allowance.get(&s.key()).is_some_and(|a| *a > 0)
            });
            let mut moved = false;
            let mut sources = ports.as_slice();
            for k in 0..ports.len() {
                if budget == 0 {
                    break;
                }
                let p = ports[(k + self.cursor) % ports.len()];
                let Some(n) = self.nodes.get(&p) else { continue };
                if !n.enabled || !n.kind.powered() {
                    continue;
                }
                let mut need = super::residential::buffer(n).saturating_sub(n.energy).min(budget);
                let mut received = draw_generation(&mut self.nodes, &mut sources, need, |source, units| {
                    record(source, p, units);
                });
                need -= received;
                for &(port, s) in &stores {
                    if need == 0 {
                        break;
                    }
                    if !s.discharge {
                        continue;
                    }
                    let Some(left) = allowance.get_mut(&s.key()) else {
                        continue;
                    };
                    let Some(pool) = self.nodes.get_mut(&s.pool) else {
                        continue;
                    };
                    let transfer = need.min(pool.energy).min(*left);
                    pool.energy -= transfer;
                    if pool.mode == BRIDGE_MODE {
                        pool.bridge[1] += transfer as u64;
                    }
                    if s.service_output {
                        pool.service_delivered += transfer;
                    }
                    self.stats.storage(transfer, false, matches!(pool.kind, Kind::Transformer | Kind::ServiceTransformer));
                    *left -= transfer;
                    need -= transfer;
                    received += transfer;
                    if let Some(port_node) = self.nodes.get_mut(&port) {
                        port_node.flow -= transfer as i32;
                    }
                    record(port, p, transfer);
                }
                let Some(consumer) = self.nodes.get_mut(&p) else {
                    continue;
                };
                // Resistive cable loss leaves the delivered energy as heat.
                // Rounded up so small deliveries still lose their share.
                let lost = (received * cable_loss_permille(net.tier)).div_ceil(1000).min(received);
                consumer.energy += received - lost;
                self.stats.leak(lost);
                consumer.flow -= received as i32;
                budget -= received;
                net.load += received;
                moved |= received > 0;
            }
            // Surplus: whatever generators still hold tops up storage.
            for &(port, s) in &stores {
                if !s.charge || budget == 0 {
                    continue;
                }
                let (Some(port_node), Some(pool_energy)) =
                    (self.nodes.get(&port), self.nodes.get(&s.pool).map(|n| n.energy))
                else {
                    continue;
                };
                let reserve = port_node.kind == Kind::Battery && port_node.mode == 1;
                let cap = self.pool_limits(s.pool).0;
                let mut room = cap
                    .saturating_sub(pool_energy)
                    .min(allowance.get(&s.key()).copied().unwrap_or(0))
                    .min(budget);
                let transfer = draw_generation(&mut self.nodes, &mut sources, room, |source, units| {
                    record(source, port, units);
                });
                if transfer > 0 {
                    room -= transfer;
                    if let Some(a) = allowance.get_mut(&s.key()) {
                        *a -= transfer;
                    }
                    budget -= transfer;
                    let Some((pool_kind, pool_mode)) = self.nodes.get(&s.pool).map(|n| (n.kind, n.mode)) else { continue; };
                    let bridge = pool_mode == BRIDGE_MODE && pool_kind == Kind::Battery;
                    let converter = pool_mode == CONVERTER_MODE && pool_kind == Kind::Battery;
                    let lost = if bridge {
                        (transfer * cable_loss_permille(net.tier)).div_ceil(1000).min(transfer)
                    } else if converter {
                        (transfer * converter_loss_permille()).div_ceil(1000).min(transfer)
                    } else if matches!(pool_kind, Kind::Transformer | Kind::ServiceTransformer) {
                        // Transformer winding loss: 0.5% of intake, rounded up.
                        (transfer * TRANSFORMER_LOSS_PERMILLE).div_ceil(1000).min(transfer)
                    } else {
                        0
                    };
                    let transformer_loss = matches!(pool_kind, Kind::Transformer | Kind::ServiceTransformer);
                    let Some(pool) = self.nodes.get_mut(&s.pool) else { continue; };
                    pool.energy += transfer - lost;
                    if converter || transformer_loss {
                        self.stats.leak(lost);
                    }
                    if converter {
                        pool.bridge[0] += transfer as u64;
                        pool.bridge[1] += (transfer - lost) as u64;
                        pool.bridge[2] += lost as u64;
                    }
                    if bridge {
                        pool.bridge[0] += transfer as u64;
                        pool.bridge[2] += lost as u64;
                        self.stats.leak(lost);
                    }
                    self.stats.storage(transfer - lost, true, transformer_loss);
                    if let Some(n) = self.nodes.get_mut(&port) {
                        n.flow += transfer as i32;
                    }
                    moved = true;
                }
                // Explicit reserve transfers happen after loads and generator surplus.
                // Only discharge-only banks can feed charge-only banks, so no cycle forms.
                if !reserve {
                    continue;
                }
                for &(donor, _) in &stores {
                    if room == 0 {
                        break;
                    }
                    let Some(source) = self.nodes.get_mut(&donor) else {
                        continue;
                    };
                    if source.kind != Kind::Battery || source.mode != 2 {
                        continue;
                    }
                    let transfer = room.min(source.energy).min(allowance.get(&(donor, false)).copied().unwrap_or(0));
                    if !self.nodes.contains_key(&s.pool) {
                        continue;
                    }
                    let Some(source) = self.nodes.get_mut(&donor) else {
                        continue;
                    };
                    source.energy -= transfer;
                    source.flow -= transfer as i32;
                    let Some(dest) = self.nodes.get_mut(&s.pool) else {
                        continue;
                    };
                    dest.energy += transfer;
                    dest.flow += transfer as i32;
                    if let Some(a) = allowance.get_mut(&(donor, false)) {
                        *a -= transfer;
                    }
                    if let Some(a) = allowance.get_mut(&s.key()) {
                        *a -= transfer;
                    }
                    self.stats.storage(transfer, false, false);
                    self.stats.storage(transfer, true, false);
                    record(donor, port, transfer);
                    budget -= transfer;
                    room -= transfer;
                    moved |= transfer > 0;
                }
            }
            let mut pools = Vec::new();
            for p in &ports {
                let Some(n) = self.nodes.get(p) else {
                    continue;
                };
                if n.kind.generator() {
                    net.generators += 1;
                    net.generation += n.flow.max(0) as u32;
                } else if n.kind.stores_power() {
                    net.batteries += 1;
                    net.battery_flow += n.flow;
                    if let Some(s) = self.store_of(*p, net.tier)
                        && !pools.contains(&s.pool) {
                            pools.push(s.pool);
                        }
                } else if n.kind.powered() {
                    net.machines += 1;
                }
            }
            for pool in pools {
                net.stored += self.nodes.get(&pool).map_or(0, |n| n.energy as u64);
                net.capacity += self.pool_limits(pool).0 as u64;
            }
            net.throughput = cable_capacity(net.tier) - budget;
            net.energized |= moved;
            self.stats.delivery(net.load);
            if moved {
                for c in &self.power[ni].conduits {
                    if let Some(node) = self.nodes.get_mut(c) {
                        node.activity = 1.0;
                    }
                }
            }
            let network = &mut self.power[ni];
            network.overhead_flow.resize(network.overhead.len(), 0);
            trace.publish(&mut self.nodes, &mut network.overhead_flow);
            network.trace = Some(trace);
            stats[ni] = net;
        }
        // Storage status lines, once every network has had its turn.
        let storage: Vec<IVec3> = self
            .nodes
            .iter()
            .filter(|(_, n)| n.kind.stores_power())
            .map(|(p, _)| *p)
            .collect();
        for p in storage {
            let pool = self.store_of(p, 0).map(|s| s.pool).unwrap_or(p);
            let (cap, _) = self.pool_limits(pool);
            let energy = self.nodes.get(&pool).map_or(0, |n| n.energy);
            let Some(n) = self.nodes.get_mut(&p) else {
                continue;
            };
            n.status = if n.kind == Kind::InductionPort && !n.formed {
                "Matrix incomplete"
            } else if !n.enabled {
                "Paused"
            } else if let Some((stored, mana_cap, _)) = mana_pool(n) {
                if stored >= mana_cap && mana_cap > 0 {
                    "Mana pool full"
                } else if stored == 0 {
                    "Mana pool empty"
                } else if self.mana_bursts && self.burst_status.0 == "Blocked route" {
                    "Mana burst blocked: route blocked or receiver full"
                } else if self.mana_bursts && self.burst_status.0 == "Dissipated" {
                    "Mana burst dissipated: route too long, energy lost in range"
                } else if self.mana_bursts && self.burst_status.0 == "Delivered" && self.burst_status.2 > 0 {
                    "Mana burst delivered, part lost in range"
                } else {
                    "Mana pool"
                }
            } else if n.flow > 0 {
                "Charging"
            } else if n.flow < 0 {
                "Discharging"
            } else if energy >= cap && cap > 0 {
                "Full"
            } else if energy == 0 {
                "Empty"
            } else {
                "Holding"
            };
        }
        self.power_stats = stats;
    }

    /// Cable status lines: why a span carries nothing. A cable beside a cable
    /// of another tier names the unjoined face; otherwise the whole network
    /// reports its endpoints (none, no source, no load) or what it carried.
    pub(super) fn cable_status(&mut self, size: i32) {
        for ni in 0..self.power.len() {
            let net = &self.power[ni];
            let (mut source, mut load) = (false, false);
            for p in &net.ports {
                let Some(n) = self.nodes.get(p) else { continue };
                source |= n.kind.generator() || n.kind.stores_power();
                load |= n.kind.stores_power() || (n.kind.powered() && !n.kind.generator());
            }
            let carried = self.power_stats.get(ni).is_some_and(|s| s.throughput > 0);
            let energized = self.power_stats.get(ni).is_some_and(|s| s.energized);
            let shared = if net.ports.is_empty() {
                if net.closed.is_empty() { "No connection" } else { "Face closed" }
            } else if !source {
                "No power source"
            } else if !load {
                "No load"
            } else if carried {
                "Powered"
            } else {
                "Idle"
            };
            let tier = net.tier;
            let conduits = net.conduits.clone();
            for c in conduits {
                let mismatch = super::DIRS.iter().any(|d| {
                    self.nodes.get(&(c + *d * size))
                        .is_some_and(|o| o.kind == Kind::Cable && o.upgrade != tier)
                });
                if let Some(n) = self.nodes.get_mut(&c) {
                    if n.kind == Kind::TransmissionTower && n.mode == super::industry::INFUSION_MODE {
                        continue;
                    }
                    if n.kind == Kind::TransmissionTower && super::ritual::is_ritual_mode(n.mode) {
                        continue;
                    }
                    n.status = if n.kind.tower_tier().is_some() {
                        if energized { "Live" } else { "Unpowered" }
                    } else if mismatch && net_isolated(shared) {
                        "Tier mismatch"
                    } else {
                        shared
                    };
                }
            }
        }
    }

    /// Stored energy and capacity of whatever pool a storage assembly uses.
    pub fn pool_of(&self, p: IVec3) -> Option<(u32, u32, u32)> {
        let n = self.nodes.get(&p)?;
        let pool = match n.kind {
            Kind::InductionPort => n.pool?,
            k if k.stores_power() => p,
            _ => return None,
        };
        let (cap, rate) = self.pool_limits(pool);
        Some((self.nodes.get(&pool)?.energy, cap, rate))
    }

    /// The measured cable network a machine, battery or cable belongs to.
    pub fn grid(&self, cell: IVec3) -> Option<NetStats> {
        self.power_net
            .get(&cell)
            .and_then(|&i| self.power_stats.get(i))
            .copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::factory::Node;

    fn grid(parts: &[(i32, Kind)]) -> Factory {
        let mut f = Factory::default();
        for &(x, kind) in parts {
            f.nodes.insert(IVec3::new(x, 0, 0), Node::new(kind));
            f.nodes.insert(IVec3::new(x, 1, 0), Node::new(Kind::Cable));
        }
        f
    }

    #[test]
    fn surplus_charges_a_battery_and_the_battery_covers_a_deficit() {
        let mut f = grid(&[(0, Kind::Generator), (1, Kind::Battery), (2, Kind::Furnace)]);
        f.nodes.get_mut(&IVec3::ZERO).unwrap().input[3] = 64 * 8;
        for _ in 0..40 {
            f.tick(0.25, 1);
        }
        let stored = f.nodes[&IVec3::X].energy;
        assert!(stored > 0, "battery never charged");
        let grid = f.grid(IVec3::X).unwrap();
        assert_eq!(grid.batteries, 1);
        assert_eq!(grid.generators, 1);
        // Take the generator offline: the furnace now runs on the battery.
        f.nodes.get_mut(&IVec3::ZERO).unwrap().enabled = false;
        f.nodes.get_mut(&IVec3::new(2, 0, 0)).unwrap().energy = 0;
        f.tick(0.25, 1);
        assert!(f.nodes[&IVec3::X].energy < stored);
        assert!(f.nodes[&IVec3::new(2, 0, 0)].energy > 0);
        assert!(f.nodes[&IVec3::X].flow < 0);
    }

    #[test]
    fn a_transformer_carries_power_between_cable_tiers() {
        // Generator on copper cable at x 0..1; furnace on HV cable at x 3;
        // the transformer at x 2 touches both lines from below.
        let mut f = Factory::default();
        f.nodes.insert(IVec3::new(0, 0, 0), Node::new(Kind::Generator));
        f.nodes.get_mut(&IVec3::ZERO).unwrap().input[3] = 64 * 8;
        for x in 0..=2 {
            f.nodes.insert(IVec3::new(x, 1, 0), Node::new(Kind::Cable));
        }
        f.nodes.insert(IVec3::new(2, 0, 0), Node::new(Kind::Transformer));
        let mut hv = Node::new(Kind::Cable);
        hv.upgrade = 1;
        f.nodes.insert(IVec3::new(2, -1, 0), hv.clone());
        f.nodes.insert(IVec3::new(3, -1, 0), hv);
        f.nodes.insert(IVec3::new(3, -2, 0), Node::new(Kind::Furnace));
        for _ in 0..12 {
            f.tick(0.25, 1);
        }
        assert!(f.nodes[&IVec3::new(3, -2, 0)].energy > 0, "no power crossed");
        let copper = f.grid(IVec3::new(0, 1, 0)).unwrap();
        let steel = f.grid(IVec3::new(3, -1, 0)).unwrap();
        assert_eq!((copper.tier, steel.tier), (0, 1));
    }

    #[test]
    fn a_copper_line_caps_its_throughput() {
        let mut f = Factory::default();
        f.nodes.insert(IVec3::ZERO, Node::new(Kind::Generator));
        f.nodes.get_mut(&IVec3::ZERO).unwrap().energy = GENERATOR_BUFFER;
        f.nodes.insert(IVec3::Y, Node::new(Kind::Cable));
        for x in 1..=9 {
            f.nodes.insert(IVec3::new(x, 1, 0), Node::new(Kind::Cable));
            f.nodes.insert(IVec3::new(x, 0, 0), Node::new(Kind::Crusher));
        }
        f.tick(0.25, 1);
        let g = f.grid(IVec3::Y).unwrap();
        assert!(g.load <= cable_capacity(0));
        // Nine empty 64-unit buffers want 576; copper carries 256.
        assert_eq!(g.load, cable_capacity(0));
    }

    #[test]
    fn an_induction_matrix_stores_through_its_ports() {
        let mut f = Factory::default();
        let port = IVec3::new(0, 1, 1);
        crate::world::factory::induction::tests::build(&mut f, IVec3::ZERO, 4, port);
        f.nodes.insert(IVec3::new(-1, 1, 1), Node::new(Kind::Cable));
        f.nodes.insert(IVec3::new(-1, 0, 1), Node::new(Kind::Generator));
        f.nodes.get_mut(&IVec3::new(-1, 0, 1)).unwrap().input[3] = 64 * 4;
        for _ in 0..20 {
            f.tick(0.25, 1);
        }
        let (stored, cap, rate) = f.pool_of(port).unwrap();
        assert!(stored > 0);
        assert_eq!(cap, 7 * crate::world::factory::induction::CELL_CAPACITY);
        assert_eq!(rate, crate::world::factory::induction::PROVIDER_RATE);
    }

    #[test]
    fn charge_only_batteries_hold_their_reserve() {
        let mut f = grid(&[(0, Kind::Battery), (1, Kind::Furnace)]);
        let b = f.nodes.get_mut(&IVec3::ZERO).unwrap();
        b.mode = 1;
        b.energy = 1000;
        f.tick(0.25, 1);
        assert_eq!(f.nodes[&IVec3::ZERO].energy, 1000);
        assert_eq!(f.nodes[&IVec3::X].energy, 0);
    }

    #[test]
    fn one_unit_per_tick_is_a_kilowatt() {
        assert_eq!(watts(1.0), 1000.0);
        assert_eq!(fmt_power(16.0), "16 kW");
        assert_eq!(fmt_power(0.5), "500 W");
    }

    #[test]
    fn production_measures_work_instead_of_buffer_fills_or_duplicate_networks() {
        let mut f = grid(&[(0, Kind::Generator), (1, Kind::Battery), (2, Kind::Assembler)]);
        let generator = IVec3::ZERO;
        let machine = IVec3::new(2, 0, 0);
        f.nodes.get_mut(&generator).unwrap().input[13] = 64;
        f.nodes.get_mut(&generator).unwrap().mode = 2;
        // A second isolated cable also touches the generator. Its source
        // membership must not count another 12 kW of production.
        f.nodes.insert(IVec3::NEG_Y, Node::new(Kind::Cable));
        let initial: u64 = f.nodes.values().map(|n| n.energy as u64).sum();
        for _ in 0..4 { f.tick(0.25, 1); }
        let (s, _) = f.stats.window(false);
        assert_eq!(s.generated, 48);
        assert_eq!(s.drawn, 0); // no recipe; idle buffers still fill
        assert!(f.nodes[&machine].energy > 0);
        assert!(s.delivered > 0);
        let stored: u64 = f.nodes.values().map(|n| n.energy as u64).sum();
        assert_eq!(initial + s.generated, stored + s.drawn);
    }

    #[test]
    fn battery_tiers_are_one_four_sixteen_kwh() {
        assert_eq!(fmt_energy(battery_capacity(0) as f64), "1.00 kWh");
        assert_eq!(fmt_energy(battery_capacity(1) as f64), "4.00 kWh");
        assert_eq!(fmt_energy(battery_capacity(2) as f64), "16.00 kWh");
        assert_eq!(fmt_power(battery_rate(2) as f64), "64 kW");
    }

    #[test]
    fn energy_formats_in_watt_hours() {
        assert_eq!(fmt_energy(14.4), "1.0 Wh");
        assert_eq!(fmt_joules(400.0), "100 kJ");
    }
}
