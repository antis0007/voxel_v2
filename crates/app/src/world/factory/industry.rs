//! Gas handling shares factory placement, inventories and authority.
use super::{DIRS, Factory, Kind, Node, World};
use crate::world::{
    industry::{self, FUEL, OXYGEN, SPECIES, STEAM, State, config::CONFIG},
    inventory::{Item, ItemStack, SurvivalInventory},
};
use glam::IVec3;
pub(crate) mod routing;
pub mod kinetic;
pub mod failure;
pub mod turbine;
pub mod boiler;
pub mod compressor;
pub mod magmatic;
pub mod wind;
pub use routing::route;

pub const GAS_CAPACITY: u32 = 131_072;
pub const WASTE_CAPACITY: u32 = 1_000_000;
pub const FILTER_CAPACITY: u32 = 8192;
pub const WATER_UNIT_MG: u32 = crate::world::effects::WATER_UNIT_UL as u32;
pub const FUEL_CELL_MG: u32 = 512;
pub(crate) const PROCESS_MG: u32 = 1152;
pub(crate) const PROCESS_POWER: u32 = 24;
/// Chemical tank tiers; each step holds four times the gas and moves it four
/// times faster per face. The upgrade is applied in place and keeps the stock.
pub const TANK_TIERS: [&str; 3] = ["Basic", "Advanced", "Elite"];
pub(crate) const PORT_FLOW_MG: u32 = 4096;

fn tank_scale(n: &Node) -> u32 {
    if n.kind == Kind::GasTank { 4u32.pow(n.upgrade.min(2)) } else { 1 }
}

/// Gas a node can hold; only chemical tanks grow with their tier.
pub fn gas_capacity(n: &Node) -> u32 {
    GAS_CAPACITY * tank_scale(n)
}

/// Largest mass one face of this node pushes per gas step.
pub fn port_flow(n: &Node) -> u32 {
    PORT_FLOW_MG * tank_scale(n)
}

/// First chemical tank mode; modes from here hold infusion, pigment or slurry,
/// one class per tank, dissolved from the feedstock its `processes.ron` row names.
pub const CHEMICAL_MODE: u32 = 4;
pub const CHEMICAL_CAPACITY: u32 = 16_384;

pub fn chemical_capacity(n: &Node) -> u32 {
    CHEMICAL_CAPACITY * tank_scale(n)
}

/// Essence reservoir (parity B-BM-03): a chemical tank whose stock leaks.
pub const ESSENCE_MODE: u32 = 8;
/// Essence lost per fixed step from a non-empty reservoir.
pub const ESSENCE_LEAK: u32 = 1;

pub fn essence_tank(n: &Node) -> bool {
    n.kind == Kind::GasTank && n.mode == ESSENCE_MODE
}

/// One fixed step of every essence reservoir: leak first, then dissolve.
/// Returns the essence lost this step.
pub fn hold_essence(factory: &mut Factory) -> u32 {
    let mut lost = 0;
    let tank_cells = factory.tank_cells();
    for tank_cell in tank_cells.iter() {
        let Some(n) = factory.nodes.get_mut(tank_cell).filter(|n| essence_tank(n)) else { continue };
        let leak = n.chemical.min(ESSENCE_LEAK);
        n.chemical -= leak;
        lost += leak;
        dissolve_one(n);
    }
    lost
}

/// Habitat oxygen tank: vents oxygen through every open (non-solid) face.
pub const HABITAT_MODE: u32 = 10;
/// Oxygen lost per fixed step per open face.
pub const HABITAT_LEAK: u32 = 2;
/// Energy and oxygen per water unit electrolysed in a sealed habitat tank.
pub const HABITAT_ELECTROLYSIS_ENERGY: u32 = 4;
pub const HABITAT_ELECTROLYSIS_O2: u32 = 8;

pub fn habitat_tank(n: &Node) -> bool {
    n.kind == Kind::GasTank && n.mode == HABITAT_MODE
}

/// Number of open faces around a habitat tank; 0 means sealed.
pub fn habitat_open_faces(world: &World, at: IVec3) -> u32 {
    DIRS.iter().filter(|d| !world.solid(at + **d)).count() as u32
}

/// One fixed step: unsealed habitat tanks vent. Returns oxygen lost.
pub fn vent_habitats(world: &mut World) -> u32 {
    let spots: Vec<IVec3> = world.factory.tank_cells().iter().copied()
        .filter(|p| world.factory.nodes.get(p).is_some_and(habitat_tank)).collect();
    let mut lost = 0;
    for at in spots {
        let open = habitat_open_faces(world, at);
        let leak = open * HABITAT_LEAK;
        if let Some(n) = world.factory.nodes.get_mut(&at) {
            // Sealed tank electrolyses stored water into breathable oxygen.
            if open == 0 && n.water >= 1 && n.energy >= HABITAT_ELECTROLYSIS_ENERGY && n.chemical < gas_capacity(n) {
                n.water -= 1;
                n.energy -= HABITAT_ELECTROLYSIS_ENERGY;
                n.chemical += HABITAT_ELECTROLYSIS_O2;
            }
            let l = n.chemical.min(leak);
            n.chemical -= l;
            lost += l;
        }
    }
    lost
}

/// Personal essence store bound to an owner id (blood orb), kept apart from
/// factory essence tanks. Transfers reconcile both endpoints.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SoulNetwork {
    pub stock: std::collections::BTreeMap<u64, u32>,
    pub capacity: u32,
}

impl SoulNetwork {
    /// Move up to `amount` from a tank into the owner's store; returns moved.
    pub fn deposit(&mut self, owner: u64, tank: &mut Node, amount: u32) -> u32 {
        if !essence_tank(tank) { return 0; }
        let have = self.stock.entry(owner).or_default();
        let moved = amount.min(tank.chemical).min(self.capacity.saturating_sub(*have));
        tank.chemical -= moved;
        *have += moved;
        moved
    }
    /// Move up to `amount` from the owner's store into a tank; returns moved.
    pub fn withdraw(&mut self, owner: u64, tank: &mut Node, amount: u32) -> u32 {
        if !essence_tank(tank) { return 0; }
        let Some(have) = self.stock.get_mut(&owner) else { return 0; };
        let moved = amount.min(*have).min(chemical_capacity(tank).saturating_sub(tank.chemical));
        *have -= moved;
        tank.chemical += moved;
        moved
    }
}

pub fn chemical_tank(n: &Node) -> bool {
    n.kind == Kind::GasTank && ((CHEMICAL_MODE..PRESSURE_MODE).contains(&n.mode) || n.mode == ESSENCE_MODE)
}

/// One digital-storage index over items, fluids and chemicals (parity PK-13).
/// Chemicals are keyed by tank mode (one class per tank mode).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StorageIndex {
    pub items: u64,
    pub fluid_units: u64,
    pub chemicals: std::collections::BTreeMap<u32, u64>,
    /// Chemical room left across all chemical tanks, scaled by tank tier.
    pub chemical_free: u64,
}

pub fn storage_index(factory: &Factory) -> StorageIndex {
    let mut out = StorageIndex::default();
    let mut keys: Vec<IVec3> = factory.nodes.keys().copied().collect();
    keys.sort_unstable_by_key(|p| (p.x, p.y, p.z));
    for n in keys.iter().filter_map(|p| factory.nodes.get(p)) {
        out.items += n.bin_stock.as_ref().map_or(0, |s| s.count as u64);
        if n.kind == Kind::Tank {
            out.fluid_units += n.water as u64;
        }
        if chemical_tank(n) {
            *out.chemicals.entry(n.mode).or_default() += n.chemical as u64;
            out.chemical_free += chemical_capacity(n).saturating_sub(n.chemical) as u64;
        }
    }
    out
}

/// Indexed request: draw up to `amount` of one chemical class from all tanks in
/// position order; returns the mass actually drawn (short when stock runs out).
pub fn storage_draw_chemical(factory: &mut Factory, mode: u32, amount: u32) -> u32 {
    let mut keys: Vec<_> = factory.nodes.iter().filter(|(_, n)| chemical_tank(n) && n.mode == mode).map(|(p, _)| *p).collect();
    keys.sort_unstable_by_key(|p| (p.x, p.y, p.z));
    let mut left = amount;
    for p in keys {
        if left == 0 {
            break;
        }
        if let Some(n) = factory.nodes.get_mut(&p) {
            let take = n.chemical.min(left);
            n.chemical -= take;
            left -= take;
        }
    }
    amount - left
}

/// Pressure chamber (parity MP20-22): a sealed gas tank that runs its
/// `processes.ron` row only while its stored gas stays above the threshold.
/// Each batch consumes an eighth of the required gas; an opened vent or a rupture lets it leak
/// out through the normal gas routing, which stops processing.
pub const PRESSURE_MODE: u32 = 7;
pub const PRESSURE_THRESHOLD_MG: u32 = 65_536;
/// Ritual chamber mode (L099, unverified constants): a gas tank mode that will run
/// sacrifice-free ritual rows from the network. Selectable only; no ritual rows yet.
pub const RITUAL_MODE: u32 = 9;
/// Runic altar mode: runs `assets/infusions.ron` rows (see ritual.rs).
pub const INFUSION_MODE: u32 = 10;

/// Pressure is air quantity over tank volume: the gate scales with tank size,
/// so a larger chamber needs proportionally more gas (same fill fraction).
pub fn pressure_threshold(n: &Node) -> u32 {
    PRESSURE_THRESHOLD_MG * tank_scale(n)
}

/// Fusion plasma conditions: hot enough, dense enough, and still confined.
/// A broken seal or open vent means confinement is lost and the hot gas leaks.
pub const FUSION_MIN_KELVIN: f32 = 1500.0;

pub enum Plasma {
    Cold,
    Thin,
    Burning,
    ConfinementLost,
}

pub fn plasma_state(n: &Node, kelvin: f32) -> Plasma {
    if n.ruptured || n.gas_vent {
        return Plasma::ConfinementLost;
    }
    if kelvin < FUSION_MIN_KELVIN {
        return Plasma::Cold;
    }
    if n.exhaust.iter().sum::<u32>() < pressure_threshold(n) {
        return Plasma::Thin;
    }
    Plasma::Burning
}

/// Hot cells released when confinement is lost: one per 500 K above the
/// fusion threshold, capped at 8 (0 when below threshold).
pub fn plasma_release_cells(kelvin: f32) -> u32 {
    if kelvin < FUSION_MIN_KELVIN {
        return 0;
    }
    (1 + ((kelvin - FUSION_MIN_KELVIN) / 500.0) as u32).min(8)
}

pub fn plasma_label(p: &Plasma) -> &'static str {
    match p {
        Plasma::Cold => "Plasma cold",
        Plasma::Thin => "Plasma too thin",
        Plasma::Burning => "Plasma burning",
        Plasma::ConfinementLost => "Containment lost",
    }
}

pub fn pressure_chamber(n: &Node) -> bool {
    n.kind == Kind::GasTank && n.mode == PRESSURE_MODE
}

/// Tanks that run one `processes.ron` row for their mode.
pub fn batch_tank(n: &Node) -> bool {
    chemical_tank(n) || pressure_chamber(n) || crucible_tank(n) || analyzer_tank(n) || super::isotope::tank(n)
}

/// One fixed step of every pressure chamber. Inputs are spent only when a
/// batch completes, so an interrupted cycle loses progress but no items.
pub fn pressurise(factory: &mut Factory) {
    let mut made = Vec::new();
    let tank_cells = factory.tank_cells();
    for tank_cell in tank_cells.iter() {
        let Some(n) = factory.nodes.get_mut(tank_cell).filter(|n| pressure_chamber(n)) else { continue };
        let Some(row) = super::recipes::process(n.kind, n.mode as usize) else { continue };
        if n.ruptured || n.gas_vent {
            n.progress = 0;
            n.status = "Seal broken";
            continue;
        }
        if !n.enabled {
            n.status = "Paused";
            continue;
        }
        if n.exhaust.iter().sum::<u32>() < pressure_threshold(n) {
            n.progress = 0;
            n.status = "Needs pressure";
            continue;
        }
        let (out, count) = row.output;
        if n.output[out] + count > super::CAPACITY {
            n.status = "Output full";
            continue;
        }
        if row.inputs.iter().any(|&(i, c)| c > 0 && n.input[i] < c) {
            n.status = "Needs input";
            continue;
        }
        n.progress += 1;
        n.status = "Pressing";
        n.activity = 1.0;
        if n.progress < row.ticks {
            continue;
        }
        n.progress = 0;
        for &(i, c) in row.inputs.iter().filter(|r| r.1 > 0) {
            n.input[i] -= c;
        }
        n.output[out] += count;
        // Each batch vents an eighth of the required gas, so pressure falls.
        let mut spend = pressure_threshold(n) / 8;
        for g in n.exhaust.iter_mut() {
            let t = spend.min(*g);
            *g -= t;
            spend -= t;
        }
        made.push((out, count));
    }
    for (out, count) in made {
        factory.stats.made(out, count);
    }
}

/// Kinetic press (parity B-CREATE-05): GasTank mode 9 runs its `processes.ron`
/// row only while drive power is delivered each step (the node's `energy`
/// stands in for shaft power until a shaft network feeds it). Inputs are spent
/// on completion; a missing drive stalls the cycle and resets progress.
pub const PRESS_MODE: u32 = 9;
pub const PRESS_POWER: u32 = 16;

pub fn kinetic_press(n: &Node) -> bool {
    n.kind == Kind::GasTank && n.mode == PRESS_MODE
}

/// Failure ledger caller: returns delivered amount, books the loss, and reports a failure name.
pub fn apply_failure(world: &mut World, form: &str, input: u32) -> (u32, Option<String>) {
    if !world.rules.systems.enabled("automation") {
        return (input, None);
    }
    let Some(row) = failure::row_for(failure::table(), form) else { return (input, None) };
    let out = failure::ledger_step(row, input);
    world.factory.stats.ledger.book_form(form, input, &out);
    if out.failure.is_some() {
        world.factory.stats.leak(out.lost);
    }
    (out.delivered, out.failure)
}

/// Cooldown path (system `failure_cooldown`): an overloaded machine stays in
/// place, loses its stored energy and keeps losing whatever it receives until
/// the row's cooldown ends. Returns true when the machine failed or is cooling.
fn cool_down(world: &mut World, p: IVec3, form: &str, energy: u32) -> bool {
    let Some(row) = failure::row_for(failure::table(), form) else { return false };
    let mut left = world.factory.stats.cooling.get(&p).copied().unwrap_or(0);
    if left == 0 && energy <= row.limit {
        apply_failure(world, form, energy);
        return false;
    }
    let out = failure::ledger_step_cooled(row, energy, &mut left);
    let stats = &mut world.factory.stats;
    stats.ledger.book_form(form, energy, &out);
    stats.leak(out.lost);
    if left == 0 {
        stats.cooling.remove(&p);
    } else {
        stats.cooling.insert(p, left);
    }
    if let Some(n) = world.factory.nodes.get_mut(&p) {
        n.energy = out.delivered;
        // Residue: a failure leaves the row's waste in the machine, up to the waste store.
        if out.failure.is_some() {
            let room = WASTE_CAPACITY.saturating_sub(n.residue.iter().fold(0u32, |a, v| a.saturating_add(*v)));
            if let Some((species, mass)) = failure::residue_for(row, n.residue.len(), room) {
                n.residue[species] = n.residue[species].saturating_add(mass);
            }
        }
    }
    true
}

/// Break path (system `failure_residue`): a machine removed by an overload
/// leaves the row's waste in the first touching machine with room in its waste
/// store, in a fixed direction order. With no such machine nothing is left.
fn spill_residue(world: &mut World, p: IVec3, form: &str) {
    let Some(row) = failure::row_for(failure::table(), form) else { return };
    for d in [IVec3::X, IVec3::NEG_X, IVec3::Y, IVec3::NEG_Y, IVec3::Z, IVec3::NEG_Z] {
        let Some(n) = world.factory.nodes.get_mut(&(p + d)) else { continue };
        let room = WASTE_CAPACITY.saturating_sub(n.residue.iter().fold(0u32, |a, v| a.saturating_add(*v)));
        if let Some((species, mass)) = failure::residue_for(row, n.residue.len(), room) {
            n.residue[species] = n.residue[species].saturating_add(mass);
            return;
        }
    }
}

/// Wind source (system `wind_drive`): each enabled press holding less than the
/// wind row's `max_power` takes one wind sample per step. The sample passes the
/// wind loss, then the kinetic ledger row; whatever does not fit the store is
/// lost too. Booked so that sample = delivered + lost.
fn wind_drive(world: &mut World) {
    let Some(wind_row) = wind::row() else { return };
    let Some(row) = failure::row_for(failure::table(), "kinetic") else { return };
    let tick = world.environment.fixed_steps;
    let factory = &mut world.factory;
    // Sorted order so the seeded result does not depend on map iteration order.
    let mut keys: Vec<IVec3> = factory.nodes.keys().copied().collect();
    keys.sort_by_key(|p| (p.x, p.y, p.z));
    for p in &keys {
        let Some(n) = factory.nodes.get_mut(p) else { continue };
        if !kinetic_press(n) || !n.enabled || n.energy >= wind_row.max_power {
            continue;
        }
        let sample = wind::wind_sample(tick, wind::pos_hash(*p), wind_row);
        let shaft = wind::wind_input(tick, wind::pos_hash(*p), wind_row);
        let step = failure::ledger_step(row, shaft.delivered);
        let pass = if step.failure.is_some() { 0 } else { step.delivered };
        let delivered = pass.min(wind_row.max_power - n.energy);
        let out = failure::Outcome { delivered, lost: sample - delivered, failure: step.failure };
        n.energy += delivered;
        factory.stats.ledger.book_form("kinetic", sample, &out);
        factory.stats.leak(out.lost);
    }
}

/// Kinetic form: a press whose stored drive exceeds the ledger limit shears and is removed.
pub fn shear_presses(world: &mut World) {
    if world.rules.systems.enabled("wind_drive") {
        wind_drive(world);
    }
    // Mana form: stored player mana above the ledger limit backlashes down to the limit.
    let mana = world.adventure.mana.max(0.0) as u32;
    if apply_failure(world, "mana", mana).1.is_some() {
        world.adventure.mana = 5000.0;
    }
    let hot: Vec<(IVec3, u32, bool)> =world
        .factory
        .nodes
        .iter()
        .map(|(p, n)| (*p, n.energy as u32, kinetic_press(n)))
        .collect();
    let cooled = world.rules.systems.enabled("failure_cooldown");
    if !world.factory.stats.cooling.is_empty() {
        let factory = &mut world.factory;
        let nodes = &factory.nodes;
        factory.stats.cooling.retain(|p, _| cooled && nodes.contains_key(p));
    }
    for (p, energy, press) in hot {
        let furnace = world.factory.nodes.get(&p).is_some_and(|n| n.kind == Kind::Furnace);
        let form = if press { "kinetic" } else if furnace { "heat" } else { "electric" };
        if cooled && cool_down(world, p, form, energy) {
            continue;
        }
        if !cooled && apply_failure(world, form, energy).1.is_some() {
            world.factory.nodes.remove(&p);
            if world.rules.systems.enabled("failure_residue") {
                spill_residue(world, p, form);
            }
            continue;
        }
        // Pressure form: a gas tank holding more than the ledger limit ruptures.
        let stored = world.factory.nodes.get(&p).filter(|n| n.kind == Kind::GasTank).map_or(0, |n| n.chemical);
        if stored > 0 && apply_failure(world, "pressure", stored).1.is_some() {
            world.factory.nodes.remove(&p);
        }
    }
}

pub fn press(factory: &mut Factory) {
    // Drive link: a press short of power draws one step of drive from an
    // adjacent generator's stored energy (stand-in for a shaft connection).
    let needy: Vec<IVec3> = factory
        .tank_cells()
        .iter()
        .copied()
        .filter(|p| factory.nodes.get(p).is_some_and(|n| kinetic_press(n) && n.enabled && n.energy < PRESS_POWER))
        .collect();
    let mut overloaded: Vec<IVec3> = Vec::new();
    for &p in &needy {
        for d in [IVec3::X, IVec3::NEG_X, IVec3::Y, IVec3::NEG_Y, IVec3::Z, IVec3::NEG_Z] {
            let Some(src) = factory.nodes.get_mut(&(p + d)) else { continue };
            // A neighbouring press with a spare step of drive passes it on (chained drive).
            let spare = if kinetic_press(src) { PRESS_POWER * 2 } else { PRESS_POWER };
            if (src.kind != Kind::Generator && !kinetic_press(src)) || src.energy < spare {
                continue;
            }
            // Shaft transmission: the drive link is a shaft with a stress limit;
            // a load above it moves nothing and shows as overloaded.
            // Shared network: every needy press touching this source loads the same shaft.
            let sp = p + d;
            let demands: Vec<u32> = needy
                .iter()
                .filter(|q| (**q - sp).abs().element_sum() == 1)
                .map(|_| PRESS_POWER)
                .collect();
            let capacity = kinetic::parse_limits(include_str!("../../../../../assets/kinetic.ron"))
                .ok()
                .and_then(|t| kinetic::limit_for(&t, "Wood").map(|r| r.stress_limit))
                .unwrap_or(PRESS_POWER * 2);
            let (status, _) = kinetic::network_load(capacity, &demands);
            if status != kinetic::Status::Delivered {
                if let Some(n) = factory.nodes.get_mut(&p) {
                    n.status = "Shaft overloaded";
                }
                overloaded.push(p);
                continue;
            }
            src.energy -= PRESS_POWER;
            if let Some(n) = factory.nodes.get_mut(&p) {
                n.energy += PRESS_POWER;
            }
            break;
        }
    }
    let mut made = Vec::new();
    let tank_cells = factory.tank_cells();
    for &pos in tank_cells.iter() {
        let Some(n) = factory.nodes.get_mut(&pos).filter(|n| kinetic_press(n)) else { continue };
        let Some(row) = super::recipes::process(n.kind, n.mode as usize) else { continue };
        if overloaded.contains(&pos) && n.energy < PRESS_POWER {
            n.progress = 0;
            continue;
        }
        if !n.enabled {
            n.status = "Paused";
            continue;
        }
        let (out, count) = row.output;
        if n.output[out] + count > super::CAPACITY {
            n.status = "Output full";
            continue;
        }
        if row.inputs.iter().any(|&(i, c)| c > 0 && n.input[i] < c) {
            n.progress = 0;
            n.status = "Needs input";
            continue;
        }
        if n.energy < PRESS_POWER {
            n.progress = 0;
            n.status = "Needs power";
            continue;
        }
        n.energy -= PRESS_POWER;
        n.progress += 1;
        n.status = "Pressing";
        n.activity = 1.0;
        if n.progress < row.ticks {
            continue;
        }
        n.progress = 0;
        for &(i, c) in row.inputs.iter().filter(|r| r.1 > 0) {
            n.input[i] -= c;
        }
        n.output[out] += count;
        made.push((out, count));
    }
    for (out, count) in made {
        factory.stats.made(out, count);
    }
}

/// Crucible (parity B-TC-07): GasTank mode 10 runs its `processes.ron` row while the node's
/// `energy` (heat source stand-in) holds `heat * CRUCIBLE_HEAT_UNIT`, spending `heat` per step.
/// A backfire (seeded by position and buffer state, no clock) swaps the output for the row's waste.
pub const CRUCIBLE_MODE: u32 = 10;
pub const CRUCIBLE_HEAT_UNIT: u32 = 8;

pub fn crucible_tank(n: &Node) -> bool {
    n.kind == Kind::GasTank && n.mode == CRUCIBLE_MODE
}

/// Analyzer: GasTank mode 12. Spends `ANALYZER_ENERGY` per step for `ANALYZER_STEPS` steps on the
/// sample seed in `target`, then shows allele evidence for each trait (see `analyzer_evidence`).
pub const ANALYZER_MODE: u32 = 12;
pub const ANALYZER_ENERGY: u32 = 2;
pub const ANALYZER_STEPS: u32 = 3;

pub fn analyzer_panel_evidence() -> bool {
    crate::dev_switches::is("VOXEL_ANALYZER_PANEL_EVIDENCE", "1")
}

pub fn analyzer_tank(n: &Node) -> bool {
    n.kind == Kind::GasTank && n.mode == ANALYZER_MODE
}

pub fn fixed_ambient() -> engine_content::genetics::Ambient {
    engine_content::genetics::Ambient { temp_c: 20, humidity_per_mille: 500, light: 15, flower: false }
}

pub fn analyzer_evidence(n: &Node) -> Vec<engine_content::genetics::AlleleEvidence> {
    analyzer_evidence_at(n, &fixed_ambient())
}

pub fn analyzer_evidence_at(n: &Node, amb: &engine_content::genetics::Ambient) -> Vec<engine_content::genetics::AlleleEvidence> {
    engine_content::genetics::probe_for(n.target as u64, amb).map(|r| r.0).unwrap_or_default()
}

pub fn analyze(factory: &mut Factory, mut ambient: impl FnMut(glam::IVec3) -> engine_content::genetics::Ambient) {
    let tank_cells = factory.tank_cells();
    for tank_cell in tank_cells.iter() {
        let Some(n) = factory.nodes.get_mut(tank_cell).filter(|n| analyzer_tank(n)) else { continue };
        if !n.enabled {
            n.status = "Paused";
            continue;
        }
        if n.progress >= ANALYZER_STEPS {
            n.status = if analyzer_evidence_at(n, &ambient(*tank_cell)).is_empty() { "No sample" } else { "Analyzed" };
            continue;
        }
        if n.energy < ANALYZER_ENERGY {
            n.progress = 0;
            n.status = "Needs power";
            continue;
        }
        n.energy -= ANALYZER_ENERGY;
        n.activity = 1.0;
        if n.progress < ANALYZER_STEPS {
            n.progress += 1;
            n.status = "Analyzing";
            continue;
        }
        let ev = analyzer_evidence_at(n, &ambient(*tank_cell));
        n.status = if ev.is_empty() { "No sample" } else { "Analyzed" };
    }
}

pub fn crucible(factory: &mut Factory) {
    let mut made = Vec::new();
    let tank_cells = factory.tank_cells();
    for &pos in tank_cells.iter() {
        let Some(n) = factory.nodes.get_mut(&pos).filter(|n| crucible_tank(n)) else { continue };
        let Some(row) = super::recipes::process(n.kind, n.mode as usize) else { continue };
        if !n.enabled {
            n.status = "Paused";
            continue;
        }
        let (out, count) = row.output;
        let waste = row.risk.map(|(_, w, c)| (w, c));
        if n.output[out] + count > super::CAPACITY
            || waste.is_some_and(|(w, c)| n.output[w] + c > super::CAPACITY)
        {
            n.status = "Output full";
            continue;
        }
        if row.inputs.iter().any(|&(i, c)| c > 0 && n.input[i] < c) {
            n.progress = 0;
            n.status = "Needs input";
            continue;
        }
        if n.energy < row.heat * CRUCIBLE_HEAT_UNIT {
            n.progress = 0;
            n.status = "Needs heat";
            continue;
        }
        n.energy -= row.heat;
        n.progress += 1;
        n.status = "Crucible";
        n.activity = 1.0;
        if n.progress < row.ticks {
            continue;
        }
        n.progress = 0;
        let mut h = (pos.x as u32).wrapping_mul(0x9E37_79B1)
            ^ (pos.y as u32).wrapping_mul(0x85EB_CA6B)
            ^ (pos.z as u32).wrapping_mul(0xC2B2_AE35)
            ^ n.output[out].wrapping_mul(0x27D4_EB2F)
            ^ waste.map_or(0, |(w, _)| n.output[w]).wrapping_mul(0x1656_67B1);
        h ^= h >> 15;
        h = h.wrapping_mul(0x2C1B_3C6D);
        h ^= h >> 12;
        for &(i, c) in row.inputs.iter().filter(|r| r.1 > 0) {
            n.input[i] -= c;
        }
        match (row.risk, waste) {
            (Some((chance, _, _)), Some((w, c))) if (h & 255) < chance => {
                n.output[w] += c;
                n.status = "Backfired";
                made.push((w, c));
            }
            _ => {
                n.output[out] += count;
                made.push((out, count));
            }
        }
    }
    for (out, count) in made {
        factory.stats.made(out, count);
    }
}

/// One fixed step: each chemical tank dissolves at most one batch of feedstock.
/// The row's output count is the chemical gained; its resource is not produced.
pub fn dissolve(factory: &mut Factory) {
    let tank_cells = factory.tank_cells();
    for tank_cell in tank_cells.iter() {
        let Some(n) = factory.nodes.get_mut(tank_cell).filter(|n| chemical_tank(n) && !essence_tank(n)) else { continue };
        dissolve_one(n);
    }
}

fn dissolve_one(n: &mut Node) {
    let Some(row) = super::recipes::process(n.kind, n.mode as usize) else { return };
    if !n.enabled || n.ruptured {
        return;
    }
    if n.chemical + row.output.1 > chemical_capacity(n) {
        n.status = "Tank full";
        return;
    }
    if row.inputs.iter().any(|&(i, c)| c > 0 && n.input[i] < c) {
        n.status = "Needs feedstock";
        return;
    }
    n.progress += 1;
    if n.progress < row.ticks {
        n.status = "Dissolving";
        return;
    }
    n.progress = 0;
    for &(i, c) in row.inputs.iter().filter(|r| r.1 > 0) {
        n.input[i] -= c;
    }
    n.chemical += row.output.1;
    n.status = "Dissolving";
}

pub fn tank_tier_name(tier: u32) -> &'static str {
    TANK_TIERS[tier.min(2) as usize]
}

pub fn processor(n: &Node) -> bool {
    n.kind == Kind::WetScrubber && n.mode != 0
}

pub fn process_water(factory: &mut Factory) {
    let mut spent = 0;
    let mut keys: Vec<IVec3> = factory.nodes.iter().filter(|(_, n)| processor(n)).map(|(k, _)| *k).collect();
    keys.sort_by_key(|p| (p.x, p.y, p.z));
    for key in keys {
        let Some(n) = factory.nodes.get_mut(&key) else { continue };
        if !n.enabled || n.ruptured {
            continue;
        }
        let refining = n.mode == 3;
        if n.energy < PROCESS_POWER {
            n.status = "Needs power";
        } else if refining && n.input[super::ETHANOL] < 16 {
            n.status = "Needs bio-ethanol";
        } else if !refining && n.water == 0 && n.separator_water_mg < PROCESS_MG {
            n.status = "Needs water";
        } else if n.exhaust.iter().sum::<u32>() > GAS_CAPACITY - PROCESS_MG {
            n.status = "Gas slots full";
        } else {
            n.energy -= PROCESS_POWER;
            spent += PROCESS_POWER;
            if refining {
                n.input[super::ETHANOL] -= 16;
                n.exhaust[FUEL] += 512;
                n.status = "Refining fuel";
            } else {
                if n.separator_water_mg < PROCESS_MG {
                    n.water -= 1;
                    n.separator_water_mg += WATER_UNIT_MG;
                }
                n.separator_water_mg -= PROCESS_MG;
            }
            if n.mode == 1 {
                n.exhaust[FUEL] += 128;
                n.exhaust[OXYGEN] += PROCESS_MG - 128;
                n.status = "Separating water";
            } else if n.mode == 2 {
                n.exhaust[STEAM] += PROCESS_MG;
                n.status = "Making steam";
            }
            n.activity = 1.0;
        }
    }
    factory.stats.power(0, spent);
}

pub(super) fn replace_bucket(inventory: &mut SurvivalInventory, from: u32, to: u32) -> bool {
    if let Some(stack) = inventory.pack.iter_mut().chain(&mut inventory.hotbar)
        .flatten().find(|s| s.item == Item::Bucket(from) && s.count == 1)
    {
        stack.item = Item::Bucket(to);
        true
    } else {
        false
    }
}

/// Oxygen-mode chemical tanks fill suit tanks instead of fuel cells.
pub fn fills_suit_tank(n: &Node) -> bool {
    n.kind == Kind::GasTank && n.mode == 2
}

/// Scrubs then tops up one suit tank (or an empty bucket) from stored oxygen.
/// Scrubbing moves the cartridge's exhaled gas into this tank's waste slot at
/// the oxygen mass it was breathed from, so oxygen stays accounted for; the
/// tank's oxygen falls by exactly the mass the suit tank gains.
pub fn fill_suit_tank(n: &mut Node, inventory: &mut SurvivalInventory) -> Result<(), &'static str> {
    use crate::world::water_tools::{suit_air, suit_exhaled, suit_payload, SUIT_AIR_S, SUIT_O2_MG_PER_S};
    let stack = inventory.pack.iter_mut().chain(&mut inventory.hotbar).flatten()
        .filter(|s| s.count == 1)
        .filter_map(|s| match s.item {
            Item::Bucket(a) => match suit_air(a) {
                Some(left) if left < SUIT_AIR_S => Some((s, left, suit_exhaled(a))),
                None if a == 0 => Some((s, 0, 0)),
                _ => None,
            },
            _ => None,
        })
        .max_by_key(|(_, left, exhaled)| (*exhaled, *left));
    let Some((stack, left, exhaled)) = stack else { return Err("Needs an empty bucket") };
    let scrubbed = exhaled * SUIT_O2_MG_PER_S;
    if scrubbed > WASTE_CAPACITY.saturating_sub(n.residue.iter().sum::<u32>()) {
        return Err("Waste full");
    }
    let seconds = (SUIT_AIR_S - left).min(n.exhaust[OXYGEN] / SUIT_O2_MG_PER_S);
    if seconds == 0 && exhaled == 0 {
        return Err("Needs oxygen");
    }
    n.residue[OXYGEN] += scrubbed;
    n.exhaust[OXYGEN] -= seconds * SUIT_O2_MG_PER_S;
    stack.item = Item::Bucket(suit_payload(left + seconds, 0));
    Ok(())
}

/// Breathes one second from the emptiest suit tank that still has air. The
/// breath moves from the air count to the cartridge's exhaled count, so the
/// tank's total never changes until an oxygen tank scrubs it.
pub(crate) fn breathe_suit_tank(inventory: &mut SurvivalInventory) -> bool {
    use crate::world::water_tools::{suit_air, suit_exhaled, suit_payload};
    let Some((stack, left, exhaled)) = inventory.hotbar.iter_mut().chain(&mut inventory.pack).flatten()
        .filter(|s| s.count == 1)
        .filter_map(|s| match s.item {
            Item::Bucket(a) => suit_air(a).filter(|&l| l > 0).map(|l| (s, l, suit_exhaled(a))),
            _ => None,
        })
        .min_by_key(|(_, left, _)| *left)
    else { return false };
    stack.item = Item::Bucket(suit_payload(left - 1, exhaled + 1));
    true
}

pub fn fill_fuel_cell(n: &mut Node, inventory: &mut SurvivalInventory) -> Result<(), &'static str> {
    if fills_suit_tank(n) {
        return fill_suit_tank(n, inventory);
    }
    if n.exhaust[FUEL] < FUEL_CELL_MG {
        return Err("Needs fuel gas");
    }
    if !replace_bucket(inventory, 0, crate::world::water_tools::FUEL_CELL) {
        return Err("Needs an empty bucket");
    }
    n.exhaust[FUEL] -= FUEL_CELL_MG;
    Ok(())
}

pub(crate) fn use_fuel_cell(inventory: &mut SurvivalInventory) -> bool {
    replace_bucket(inventory, crate::world::water_tools::FUEL_CELL, 0)
}
pub fn component(k: Kind) -> bool {
    matches!(
        k,
        Kind::ExhaustDuct
            | Kind::Chimney
            | Kind::DustFilter
            | Kind::WetScrubber
            | Kind::GasTank
            | Kind::GasGenerator
    )
}
pub fn port(kind: Kind) -> bool {
    component(kind) || CONFIG.emissions.iter().any(|d| d.kind == kind)
}
pub fn blocked(n: &Node) -> bool {
    !turbine::active(n) && !boiler::active(n) && n.exhaust.iter().copied().sum::<u32>() > gas_capacity(n) - 16_384
}
pub fn default_fuel() -> u32 {
    3
}
pub fn produce(n: &mut Node, work: u32) {
    let Some(def) = CONFIG.emissions.iter().find(|d| d.kind == n.kind) else {
        return;
    };
    if n.kind == Kind::Generator && n.mode == 1 {
        return;
    }
    let rates = if n.kind == Kind::Generator {
        CONFIG
            .fuels
            .iter()
            .find(|f| f.resource == n.fuel_resource)
            .map_or(def.rates, |f| f.rates)
    } else {
        def.rates
    };
    for i in 0..SPECIES {
        n.exhaust[i] = n.exhaust[i].saturating_add(rates[i].saturating_mul(work));
    }
}
pub fn rupture(world: &mut World, centre: glam::Vec3, radius: f32) {
    let scale = world.voxel_scale.meters();
    for (&p, n) in &mut world.factory.nodes {
        if component(n.kind)
            && (p.as_vec3() * scale + glam::Vec3::splat(0.5)).distance(centre)
                <= radius.max(0.0) + 0.87
        {
            n.ruptured = true;
            n.gas_vent = true;
            n.enabled = true;
            n.status = "Leaking";
        }
    }
}

pub fn burn_gas(factory: &mut Factory) {
    for n in factory
        .nodes
        .values_mut()
        .filter(|n| n.kind == Kind::GasGenerator)
    {
        if !n.enabled || n.ruptured || blocked(n) {
            continue;
        }
        if turbine::active(n) {
            turbine::generate(n);
            continue;
        }
        let fuel = n.exhaust[3]
            .min(128)
            .min(super::power::GENERATOR_BUFFER.saturating_sub(n.energy) * 8);
        let fuel = fuel / 8 * 8;
        if fuel == 0 {
            n.status = "Needs fuel gas";
            continue;
        }
        n.exhaust[3] -= fuel;
        n.exhaust[1] += fuel / 32;
        n.exhaust[4] += fuel / 8;
        n.energy += fuel / 8;
        n.flow = (fuel / 8) as i32;
        n.status = "Generating";
    }
}

/// Returns the number of waste items that reached the inventory.
pub fn pack_waste(n: &mut Node, inventory: &mut SurvivalInventory) -> u32 {
    let mut packed = 0u32;
    for i in 0..SPECIES {
        if n.residue[i] == 0 {
            continue;
        }
        let count = n.residue[i].div_ceil(1000);
        let (inserted, _) = inventory.try_insert(ItemStack::new(
            Item::Block(crate::world::BlockId::IndustrialWaste),
            count,
        ));
        n.residue[i] = n.residue[i].saturating_sub(inserted * 1000);
        packed = packed.saturating_add(u32::try_from(inserted).unwrap_or(u32::MAX));
    }
    packed
}

pub fn clean(world: &mut World, p: IVec3, player: glam::Vec3) {
    let scale = world.voxel_scale.meters();
    if ((p.as_vec3() - player) * scale).length() > 7.0 {
        return;
    }
    let keys: Vec<_> = world
        .industry
        .deposits
        .keys()
        .copied()
        .filter(|k| ((IVec3::new(k.0, k.1, k.2) - p).as_vec3() * scale).length() <= 3.0)
        .collect();
    for k in keys {
        let Some(m) = world.industry.deposits.get_mut(&k) else {
            continue;
        };
        for i in 0..SPECIES {
            if m[i] == 0 {
                continue;
            }
            let count = m[i].div_ceil(1000).min(64) as u32;
            let (n, _) = world.inventory.try_insert(ItemStack::new(
                Item::Block(crate::world::BlockId::IndustrialWaste),
                count,
            ));
            let removed = u64::from(n) * 1000;
            let actual = m[i].min(removed);
            m[i] -= actual;
            world.industry.packed[i] += actual;
        }
    }
    world
        .industry
        .deposits
        .retain(|_, m| industry::total(m) > 0);
}

pub(crate) fn capture(n: &mut Node) {
    if n.ruptured {
        n.status = "Leaking";
        return;
    }
    if !n.enabled {
        n.status = "Paused";
        return;
    }
    if processor(n) {
        return;
    }
    let filter = n.kind == Kind::DustFilter;
    if !filter && n.kind != Kind::WetScrubber {
        return;
    }
    if n.residue.iter().sum::<u32>() >= WASTE_CAPACITY {
        n.status = "Waste full";
        return;
    }
    if filter && n.filter_credit == 0 && n.input[4] >= 16 {
        n.input[4] -= 16;
        n.filter_credit = FILTER_CAPACITY;
    }
    if (filter && n.filter_credit == 0) || (!filter && (n.water == 0 || n.energy < 1)) {
        n.status = if filter {
            "Needs filter media"
        } else {
            "Needs water / power"
        };
        return;
    }
    let efficiency = if filter {
        CONFIG.filter_capture_per_mille
    } else {
        CONFIG.scrubber_capture_per_mille
    };
    let mut room = WASTE_CAPACITY - n.residue.iter().sum::<u32>();
    let mut used = 0;
    let mut treatment = if filter {
        n.filter_credit
    } else {
        (n.water * 64).min(4096)
    };
    for i in 0..3 {
        if filter && i == 2 {
            continue;
        }
        let amount = (n.exhaust[i] * efficiency / 1000).min(room).min(treatment);
        treatment -= amount;
        n.exhaust[i] -= amount;
        n.residue[i] += amount;
        room -= amount;
        used += amount;
        if filter {
            n.filter_credit -= amount;
        }
    }
    if used > 0 {
        n.status = "Filtering";
        n.activity = 1.0;
        if !filter {
            n.water -= used.div_ceil(64);
            n.energy -= 1;
        }
    } else {
        n.status = "Ready";
    }
}

pub(crate) fn outlet(world: &World, p: IVec3) -> Option<IVec3> {
    [0, 1, 2, 4, 5].into_iter().find_map(|side| face_outlet(world, p, side))
}

pub(crate) fn face_outlet(world: &World, p: IVec3, side: usize) -> Option<IVec3> {
    let size = super::step(world);
    let direction = DIRS[side];
    let face = p + (IVec3::ONE - direction.abs()) * (size / 2)
        + direction.max(IVec3::ZERO) * size + direction.min(IVec3::ZERO);
    if industry::geometry::open(world, face) {
        return Some(face);
    }
    // A formed coke oven vents through its upper front course when a pipe
    // or loading chest occupies the door. A wall above the connection can
    // still obstruct this outlet.
    let node = world.factory.nodes.get(&p)?;
    let above = face + IVec3::Y * size;
    (node.kind == Kind::CokeOven && node.formed && direction == node.facing
        && industry::geometry::open(world, above)).then_some(above)
}
