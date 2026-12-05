//! Factory persistence boundary: historical layout widths, network array
//! compatibility and binary codecs. Gameplay owns the live Factory; this module
//! only translates that state without changing historical save or format gates.
use super::{
    CAPACITY, CHARCOAL, COKE, CREOSOTE, ETHANOL, Factory, GOLD_CONCENTRATE, GOLD_INGOT, Kind, MAX_ASSEMBLIES, MAX_MACHINERY,
    Node, RESOURCE_COUNT, SPECIES, anchor, assembler, biomatter, blocks, extraction, fuel_order,
    bin, deployer, induction, industry, multiblock, pile, placer, power, quarry, recipes, sides, stock_order,
};
use crate::world::inventory::{Item, ItemStack};
use glam::IVec3;

#[cfg(feature = "multiplayer")]
mod network;
#[cfg(feature = "multiplayer")]
pub(crate) use network::{read_resources, write_resources};
#[cfg(feature = "multiplayer")]
pub(super) use network::{read_counts, read_gas_counts};

/// Layout version `Factory::encode` writes for current saves.
/// Format 27 (save version 85) appends one painted-facade word per assembly.
/// Format 28 (shared save version 85) widens resource buffers for brine, hydrogen, chlorine and lithium,
/// then tree sap and rubber (ids 31 and 32).
/// Format 29 (save version 87) appends the programmable display records (V03).
/// Format 30 (save version 91) appends the active crafting job (M19); one zero word when idle.
/// Format 31 (save version 92) appends how the last crafting job ended (M19); two zero words when none.
pub const FACTORY_FORMAT: u8 = 31;
/// Resources that existed before save version 20 (coke, creosote and
/// bio-ethanol were appended after them).
pub const LEGACY_RESOURCE_COUNT: usize = 19;
/// Resources from charcoal and cordwood (format 22) until the brine chemicals (format 28).
const CORDWOOD_RESOURCES: usize = 27;

pub(super) const PRE_PLACER_RESOURCES: usize = 22;
const PLACER_RESOURCES: usize = 23;
/// Resources from save version 63 (gold ingots) until feathers.
const INGOT_RESOURCES: usize = 24;
const FEATHER_RESOURCES: usize = 25;
pub fn resources_in_save(version: u8) -> usize {
    resources_in_format(match version {
        85.. => 28,
        78..=84 => 22,
        66.. => 20,
        63..=65 => 18,
        61..=62 => 17,
        20..=60 => 9,
        _ => 8,
    })
}

// Factory format and world save version are distinct numbering schemes.
// Every binary reader/writer resolves its resource width through this owner.
fn resources_in_format(format: u8) -> usize {
    match format {
        28.. => RESOURCE_COUNT,
        22..=27 => CORDWOOD_RESOURCES,
        20..=21 => FEATHER_RESOURCES,
        18..=19 => INGOT_RESOURCES,
        17 => PLACER_RESOURCES,
        9..=16 => PRE_PLACER_RESOURCES,
        7..=8 => LEGACY_RESOURCE_COUNT,
        _ => 14,
    }
}

const LEGACY_GAS_SPECIES: usize = 5;
fn gas_species_in_format(format: u8) -> usize {
    if format >= 21 {
        SPECIES
    } else {
        LEGACY_GAS_SPECIES
    }
}

impl Kind {
    /// Number of kinds a factory layout version stores.
    pub fn count_in_format(format: u8) -> usize {
        match format {
            26.. => Self::COUNT,
            25 => Self::ServiceTransformer as usize,
            24 => Self::SteelTransmissionTower as usize,
            16..=23 => Self::TransmissionTower as usize,
            14..=15 => 39,
            12..=13 => 33,
            10..=11 => 27,
            9 => 21,
            8 => Self::LEGACY_COUNT,
            7 => 11,
            _ => 8,
        }
    }
}

impl Factory {
    #[cfg(test)]
    pub fn encode(&self, bytes: &mut Vec<u8>) {
        self.encode_format(bytes, FACTORY_FORMAT);
    }
    /// Writes an older layout (format 8: 16 kinds, 19 resources). Saves never
    /// go backwards; this exists so tests can build genuine legacy files.
    pub fn encode_format(&self, bytes: &mut Vec<u8>, format: u8) {
        let kinds = Kind::count_in_format(format);
        // The existing fixture writer emits the extended layout even for a
        // lower requested format. Only decoding supports pre-8 layouts.
        let resources = resources_in_format(format.max(8));
        let mut put = |n: u32| bytes.extend_from_slice(&n.to_le_bytes());
        for &n in &self.kits[..kinds] {
            put(n);
        }
        put(self.nodes.len() as u32);
        let mut nodes: Vec<_> = self.nodes.iter().collect();
        nodes.sort_by_key(|(p, _)| (p.x, p.y, p.z));
        for (p, n) in nodes {
            for v in p.to_array() {
                put(v as u32);
            }
            put(n.kind as u32);
            for (i, v) in n.input.into_iter().enumerate().take(resources) {
                // Items still in a pipe are saved as delivered: capacity was
                // reserved at launch, so this always fits.
                put(v + self.reserved.get(&(*p, i)).copied().unwrap_or(0));
            }
            for v in n.output.into_iter().take(resources) {
                put(v);
            }
            for v in [
                n.energy,
                n.burn,
                n.progress,
                n.recipe.map_or(0, |i| i as u32 + 1),
                u32::from(n.enabled),
            ] {
                put(v);
            }
            for v in [
                n.mode,
                n.upgrade,
                n.filter.map_or(0, |i| i as u32 + 1),
                n.water,
                n.excavation,
            ] {
                put(v);
            }
            if format >= 10 {
                // Reserved shipments are saved in destination stock, so their
                // receipts must be reflected in the corresponding saved order.
                put(fuel_order::saved_target(self, *p, n));
                put(n.stock);
            }
            if format >= 11 {
                blocks::encode(n, &mut put, format);
            }
            if format >= 13 {
                put(n.faces);
            }
            if format >= 14 {
                let species = gas_species_in_format(format);
                for v in n.exhaust[..species].iter().chain(&n.residue[..species]) {
                    put(*v);
                }
                put(n.filter_credit);
                put(u32::from(n.gas_vent));
                put(n.fuel_resource);
                put(u32::from(n.ruptured));
                if format >= 21 {
                    put(u32::from(n.gas_vent_side));
                    put(u32::from(n.gas_vent_species));
                    put(n.separator_water_mg);
                }
            }
            if format >= 16 && n.kind == Kind::Quarry {
                put(quarry::direction(n) as u32);
                if format >= 24 {
                    put(u32::from_le_bytes([
                        n.quarry.width, n.quarry.length,
                        n.quarry.shape.code(), n.quarry.throttle,
                    ]));
                }
            }
            if format >= 17 {
                placer::encode(n, &mut put);
            }
            if format >= 23 && n.kind == Kind::Storage {
                put(bin::FACES.iter().position(|&facing| facing == n.facing).unwrap_or(0) as u32);
                // Deployer (Storage mode 4) reuses the bin's stack words; older saves have no mode 4.
                if bin::is_bin(n) || deployer::is(n) {
                    if let Some(stack) = n.bin_stock {
                        let (tag, item) = stack.item.encode_u32();
                        put(stack.count);
                        put(tag);
                        put(item);
                    } else {
                        put(0);
                    }
                }
            }
            if format >= 26 && n.kind == Kind::ServiceMeter {
                put(n.service_energy as u32);
                put((n.service_energy >> 32) as u32);
            }
            if format >= 27 {
                put(n.skin.map_or(0, |b| b as u32 + 1));
            }
            if format >= 27 && industry::chemical_tank(n) {
                put(n.chemical);
            }
        }
        // Format 28 tail: crude drawn per reservoir cell (parity PK-20).
        if format >= 28 {
            put(self.oil_drawn.len() as u32);
            for (&(x, z), &drawn) in &self.oil_drawn {
                put(x as u32);
                put(z as u32);
                put(drawn);
            }
        }
        // Format 29 tail: programmable display state (V03); empty unless `vm_blocks` ran.
        if format >= 29 {
            super::vm::encode_displays(self, &mut put);
        }
        // Format 30 tail: active crafting job (M19).
        if format >= 30 {
            super::autocraft::encode_job(&self.autocraft, &mut put);
        }
        // Format 31 tail: last crafting job outcome (M19).
        if format >= 31 {
            super::autocraft::encode_outcome(&self.autocraft_last, self.autocraft_stored, &mut put);
        }
    }
    pub fn decode(
        read: &mut impl FnMut() -> anyhow::Result<u32>,
        size: i32,
        version: u8,
    ) -> anyhow::Result<Self> {
        use anyhow::ensure;
        let mut factory = Self::default();
        let extended = version >= 7;
        let kinds = Kind::count_in_format(version);
        let resources = resources_in_format(version);
        for k in &mut factory.kits[..kinds] {
            *k = read()?;
            ensure!(*k <= 65536, "Invalid factory kit count");
        }
        let count = read()? as usize;
        ensure!(count <= MAX_ASSEMBLIES, "Factory exceeds assembly limit");
        let mut live_nodes = 0;
        for _ in 0..count {
            let p = IVec3::new(read()? as i32, read()? as i32, read()? as i32);
            ensure!(
                p.to_array().iter().all(|v| v.unsigned_abs() <= 1_000_000) && anchor(p, size) == p,
                "Invalid assembly coordinate"
            );
            let k = read()? as usize;
            ensure!(k < kinds, "Unknown factory assembly");
            let mut n = Node::new(Kind::ALL[k]);
            live_nodes += usize::from(!n.kind.structural());
            ensure!(live_nodes <= MAX_MACHINERY, "Factory exceeds machinery and conduit limit");
            // Mode-dependent stock (batch tanks run a `processes.ron` row per mode) is
            // checked once the mode is known, just before the node is inserted.
            let (mut mode_inputs, mut mode_outputs) = (Vec::new(), Vec::new());
            for i in 0..resources {
                n.input[i] = read()?;
                ensure!(n.input[i] <= CAPACITY, "Invalid machine input");
                if !(n.input[i] == 0
                    || n.kind == Kind::Fabricator
                    || (n.kind == Kind::Crusher && (9..12).contains(&i))
                    || (n.kind != Kind::Feeder && n.kind.accepts(i)))
                {
                    mode_inputs.push(i);
                }
            }
            for i in 0..resources {
                n.output[i] = read()?;
                let valid = match n.kind {
                    Kind::Feeder => n.kind.accepts(i),
                    Kind::Crusher => i < 3 || (9..12).contains(&i) || i == GOLD_CONCENTRATE,
                    Kind::Washer => (9..12).contains(&i) || i == GOLD_CONCENTRATE,
                    Kind::MiningDrill => i < 4 || i == 5,
                    Kind::Furnace => (6..9).contains(&i) || i == 15 || i == GOLD_INGOT,
                    Kind::AlloyKiln => matches!(i, 14 | 15),
                    Kind::Fabricator => true, // keep buffered items after catalog edits
                    Kind::Cultivator => matches!(i, 4 | 13 | ETHANOL | super::sap::SAP | super::sap::RUBBER),
                    Kind::CokeOven => matches!(i, COKE | CREOSOTE | CHARCOAL)
                        || (super::petroleum::HEAVY_OIL..=super::petroleum::PLASTIC).contains(&i),
                    Kind::BlastFurnace => matches!(i, 8 | 15),
                    Kind::Pump => i == super::petroleum::CRUDE_OIL,
                    Kind::Assembler => true, // validated against its target below
                    _ => false,
                };
                ensure!(n.output[i] <= CAPACITY, "Invalid machine output");
                if n.output[i] > 0 && !valid {
                    mode_outputs.push(i);
                }
            }
            n.energy = read()?;
            n.burn = read()?;
            n.progress = read()?;
            let recipe = read()?;
            let mut enabled = read()?;
            if extended {
                n.mode = read()?;
                n.upgrade = read()?;
                let filter = read()?;
                ensure!(
                    n.mode < n.kind.modes().len().max(1) as u32
                        && n.upgrade <= n.kind.max_upgrade()
                        && (version >= 23 || !bin::is_bin(&n))
                        && filter <= RESOURCE_COUNT as u32,
                    "Invalid machine configuration"
                );
                ensure!(
                    n.upgrade == 0 || (n.kind.upgradable() && (version >= 23 || n.kind != Kind::Storage)),
                    "Invalid drive upgrade"
                );
                ensure!(
                    filter == 0 || matches!(n.kind, Kind::Feeder | Kind::Storage | Kind::Pipe),
                    "Invalid machine filter"
                );
                n.filter = filter.checked_sub(1).map(|v| v as usize);
            }
            if version >= 8 {
                n.water = read()?;
                n.excavation = read()?;
                ensure!(
                    n.water <= extraction::water_capacity(n.kind, n.upgrade)
                        && (version >= 17
                            || n.water.is_multiple_of(64 / (size * size * size) as u32))
                        && (n.water == 0 || n.kind.water_port()),
                    "Invalid fluid buffer"
                );
                ensure!(
                    n.excavation
                        <= match n.kind {
                            Kind::SmelteryController => 15_624,
                            Kind::Quarry if version >= 24 => u32::MAX, // footprint follows below
                            k if k.excavates() && version >= 15 =>
                                quarry::max_limit(size, n.mode) as u32,
                            Kind::MiningDrill => quarry::limit(size, n.mode, 0) as u32,
                            _ => 0,
                        },
                    "Invalid drill depth"
                );
            }
            if version >= 10 {
                n.target = read()?;
                n.stock = read()?;
                let obsolete_fabrication_order = n.kind == Kind::Fabricator
                    && stock_order::saved_order(n.target).is_some()
                    && stock_order::read(n.kind, n.mode, n.target).is_none();
                if obsolete_fabrication_order {
                    n.target = 0;
                    enabled = 0;
                }
                let target_ok = match n.kind {
                    Kind::CastingTable => {
                        n.target == 256 || n.target <= engine_tools::PARTS.part_kinds.len() as u32
                    }
                    Kind::SmelteryController => n.target <= RESOURCE_COUNT as u32,
                    Kind::Assembler => n.target == 0 || assembler::recipe(&n).is_some(),
                    Kind::Battery => n.target <= power::battery_rate(n.upgrade),
                    Kind::Storage if bin::is_bin(&n) => n.target <= 1,
                    Kind::Generator if n.mode == crate::world::adventure::hedrons::TAP_MODE =>
                        n.target <= crate::world::adventure::hedrons::TAP_RATING,
                    k if k.excavates() && version >= 15 => n.target <= quarry::MAX_DEPTH_M as u32,
                    Kind::Cultivator => {
                        n.target == 0
                            || (n.mode == fuel_order::MODE && n.target <= fuel_order::MAX_TARGET)
                    }
                    k if sides::is_conduit(k) => n.target <= sides::SIDE_BITS,
                    _ => n.target == 0,
                };
                ensure!(
                    target_ok || stock_order::read(n.kind, n.mode, n.target).is_some(),
                    "Invalid machine target"
                );
                ensure!(
                    deployer::is(&n) || (n.stock <= assembler::STOCK_LIMIT
                        && (n.stock == 0 || n.kind == Kind::Assembler)),
                    "Invalid assembler stock"
                );
                if n.kind == Kind::Assembler {
                    let output = assembler::recipe(&n).map(|r| r.output.item);
                    ensure!(
                        n.stock == 0 || assembler::stock_item(&n).is_some(),
                        "Assembler stock has no output identity"
                    );
                    ensure!(
                        n.output.iter().enumerate().all(|(i, &v)| v == 0
                            || output == Some(super::super::inventory::Item::Resource(i as u8))),
                        "Assembler output does not match target"
                    );
                    ensure!(
                        n.progress < assembler::CRAFT_TICKS
                            && (n.progress == 0 || output.is_some()),
                        "Invalid assembler progress"
                    );
                }
            }
            if version >= 11 {
                blocks::decode(&mut n, read, version)?;
            }
            if version >= 13 {
                n.faces = read()?;
                ensure!(
                    n.faces <= 0xFF_FFFF
                        && (n.faces == 0 || (!n.kind.conduit() && !n.kind.structural())),
                    "Invalid machine faces"
                );
            }
            if version >= 14 {
                let species = gas_species_in_format(version);
                for v in n.exhaust[..species]
                    .iter_mut()
                    .chain(&mut n.residue[..species])
                {
                    *v = read()?;
                }
                n.filter_credit = read()?;
                let vent = read()?;
                ensure!(
                    vent <= 1 && (vent == 0 || industry::port(n.kind)),
                    "Invalid gas vent"
                );
                n.gas_vent = vent != 0;
                n.fuel_resource = read()?;
                let ruptured = read()?;
                ensure!(
                    ruptured <= 1 && (ruptured == 0 || industry::component(n.kind)),
                    "Invalid gas damage"
                );
                n.ruptured = ruptured != 0;
                ensure!(!n.ruptured || n.gas_vent, "Ruptured component without leak");
                if version >= 21 {
                    let side = read()?;
                    let gas = read()?;
                    let water = read()?;
                    ensure!(
                        side <= 6
                            && gas <= SPECIES as u32
                            && ((side == 0 && gas == 0) || industry::port(n.kind))
                            && (water == 0
                                || (matches!(
                                    n.kind,
                                    Kind::WetScrubber | Kind::GasGenerator | Kind::Generator
                                ) && water < industry::WATER_UNIT_MG)),
                        "Invalid gas outlet or process water"
                    );
                    n.gas_vent_side = side as u8;
                    n.gas_vent_species = gas as u8;
                    n.separator_water_mg = water;
                    ensure!(
                        !matches!(n.kind, Kind::GasGenerator | Kind::Generator)
                            || industry::turbine::condensate(&n)
                                <= u64::from(extraction::WATER_CAPACITY)
                                    * u64::from(industry::WATER_UNIT_MG),
                        "Invalid condensate capacity"
                    );
                }
                ensure!(
                    n.fuel_resource == 13
                        || power::COMBUSTION_FUELS.iter().any(|&(id, _, _)| id as u32 == n.fuel_resource),
                    "Invalid combustion fuel"
                );
                ensure!(
                    n.exhaust.iter().map(|&v| u64::from(v)).sum::<u64>()
                        <= industry::gas_capacity(&n) as u64
                        && n.residue.iter().map(|&v| u64::from(v)).sum::<u64>()
                            <= industry::WASTE_CAPACITY as u64
                        && n.filter_credit <= industry::FILTER_CAPACITY,
                    "Invalid industrial stocks"
                );
            }
            if version >= 16 && n.kind == Kind::Quarry {
                n.facing = quarry::DIRECTIONS
                    .get(read()? as usize)
                    .ok_or_else(|| anyhow::anyhow!("Invalid quarry direction"))?
                    .1;
                if version >= 24 {
                    let [width, length, shape, throttle] = read()?.to_le_bytes();
                    let shape = quarry::Shape::from_code(shape)
                        .ok_or_else(|| anyhow::anyhow!("Invalid quarry shape"))?;
                    n.quarry = quarry::Settings { width, length, shape, throttle };
                    ensure!(n.quarry.valid(), "Invalid quarry settings");
                    let path = quarry::Path::new(p, &n, size);
                    ensure!(n.excavation <= path.layer() * (quarry::MAX_DEPTH_M * size) as u32,
                        "Invalid quarry depth");
                }
            }
            if version >= 17 {
                placer::decode(&mut n, size, read)?;
            }
            if version >= 23 && n.kind == Kind::Storage {
                n.facing = *bin::FACES.get(read()? as usize)
                    .ok_or_else(|| anyhow::anyhow!("Invalid storage facing"))?;
                if bin::is_bin(&n) {
                    ensure!(n.input.iter().all(|&v| v == 0), "Invalid bin resource buffer");
                    let count = read()?;
                    if count != 0 {
                        let tag = read()?;
                        let payload = read()?;
                        let item = Item::decode_u32(tag, payload)?;
                        ensure!(bin::accepts(item) && item.encode_u32() == (tag, payload)
                            && count <= bin::capacity(n.upgrade), "Invalid bin contents");
                        n.bin_stock = Some(ItemStack::new(item, count));
                    }
                }
                if deployer::is(&n) {
                    ensure!(n.input.iter().all(|&v| v == 0), "Invalid deployer resource buffer");
                    let count = read()?;
                    if count != 0 {
                        let tag = read()?;
                        let payload = read()?;
                        let item = Item::decode_u32(tag, payload)?;
                        ensure!(item.encode_u32() == (tag, payload), "Invalid deployer tool");
                        n.bin_stock = Some(ItemStack::new(item, count));
                    }
                    ensure!(deployer::valid(&n), "Invalid deployer tool");
                }
            }
            ensure!(!deployer::is(&n) || version >= 23, "Invalid deployer state");
            if version >= 26 && n.kind == Kind::ServiceMeter {
                n.service_energy = u64::from(read()?) | (u64::from(read()?) << 32);
            }
            // Painted facades are appended in format 27; older machines load unpainted.
            if version >= 27 {
                let skin = read()?;
                if skin != 0 {
                    let b = engine_content::ALL_BLOCK_IDS
                        .get(skin as usize - 1)
                        .copied()
                        .filter(|&b| super::paintable(b))
                        .ok_or_else(|| anyhow::anyhow!("Invalid machine facade"))?;
                    n.skin = Some(b);
                }
            }
            // Chemical stock follows the facade in format 27; older tanks load empty.
            if version >= 27 && industry::chemical_tank(&n) {
                n.chemical = read()?;
                ensure!(n.chemical <= industry::chemical_capacity(&n), "Invalid chemical stock");
            }
            // The old gold mode charged for a block and had no recipe ID.
            // Its unconsumed concentrate remains in the input for normal smelting.
            if version < 18 && n.kind == Kind::Furnace && n.mode == recipes::GOLD_MODE {
                n.progress = 0;
            }
            let processing = n.kind.powered();
            ensure!(
                n.energy
                    <= if n.kind.generator() {
                        power::GENERATOR_BUFFER
                    } else if processing {
                        power::CONSUMER_BUFFER
                    } else if n.kind == Kind::Battery {
                        power::battery_capacity(n.upgrade)
                    } else if n.kind == Kind::Transformer {
                        power::transformer_rate(n.upgrade) * 2
                    } else if n.kind == Kind::ServiceTransformer {
                        super::residential::TRANSFORMER_KW * 2
                    } else if matches!(n.kind, Kind::InductionPort | Kind::InductionCell) {
                        induction::MAX_CAPACITY
                    } else {
                        0
                    },
                "Invalid stored power"
            );
            ensure!(
                n.burn
                    <= if n.kind == Kind::Generator {
                        if n.mode == 1 {
                            pile::CAPACITY
                        } else {
                            power::MAX_COMBUSTION_BURN
                        }
                    } else if n.kind == Kind::SmelteryController {
                        2400
                    } else if n.kind == Kind::CokeOven {
                        multiblock::COKE_OVEN_MAX_C
                    } else if n.kind == Kind::BlastFurnace {
                        multiblock::BLAST_MAX_C
                    } else if n.kind.excavates() {
                        (size * size * size) as u32
                    } else if n.kind == Kind::Bioreactor {
                        800
                    } else {
                        0
                    },
                "Invalid stored fuel"
            );
            ensure!(
                enabled <= 1
                    && (recipe > 0
                        || n.progress == 0
                        || n.kind == Kind::Assembler
                        || (n.kind == Kind::Generator && n.progress <= pile::MAX_HEAT)
                        || (n.kind == Kind::SmelteryController
                            && n.progress < super::super::smeltery::pool_capacity(size))
                        || (n.kind == Kind::Cultivator
                            && biomatter::recipe(n.mode).is_some_and(|r| n.progress < r.ticks))
                        || super::sap::valid_progress(&n)
                        || placer::valid_progress(&n)
                        || (industry::batch_tank(&n)
                            && recipes::process(n.kind, n.mode as usize).is_some_and(|r| n.progress < r.ticks))
                        || (n.kind == Kind::Crusher
                            && n.progress < blocks::TICKS
                            && blocks::recipe(&n).is_some())),
                "Invalid {:?} state at {p}: progress {}, recipe {recipe}, enabled {enabled}",
                n.kind,
                n.progress
            );
            n.enabled = enabled != 0;
            if recipe > 0 {
                ensure!(!placer::sluice(&n), "Unexpected placer recipe");
                let i = (recipe - 1) as usize;
                let process = recipes::process(n.kind, i)
                    .ok_or_else(|| anyhow::anyhow!("Invalid processing recipe"))?;
                if n.kind == Kind::Fabricator && n.progress >= process.ticks {
                    n.progress = 0;
                }
                ensure!(n.progress < process.ticks, "Invalid processing progress");
                ensure!(
                    n.kind.modes().is_empty()
                        || n.kind == Kind::Furnace
                        || n.kind == Kind::Crusher
                        || (n.kind == Kind::Washer && (n.mode == 0 || n.recipe_candidates().contains(&i)))
                        || i == n.mode as usize,
                    "Recipe does not match machine mode"
                );
                n.recipe = Some(i);
            }
            // Saving settles reserved fuel shipments into storage. Restore
            // their completion receipt even if the live callback never ran.
            factory.workshop_delivery |=
                n.kind == Kind::Cultivator && n.mode == fuel_order::MODE && n.target == 1;
            ensure!(
                mode_inputs.iter().all(|&i| n.kind != Kind::Feeder && n.accepts(i)),
                "Invalid machine input"
            );
            // Batch tanks keep any buffered product, as a mode change may leave
            // another row's products, side products or backfire refunds behind.
            ensure!(mode_outputs.is_empty() || industry::batch_tank(&n), "Invalid machine output");
            ensure!(
                factory.nodes.insert(p, n).is_none(),
                "Duplicate factory assembly"
            );
        }
        // Older formats load with untouched reservoirs.
        if version >= 28 {
            let count = read()? as usize;
            ensure!(count <= super::petroleum::MAX_RECORDS, "Too many reservoir records");
            for _ in 0..count {
                let cell = (read()? as i32, read()? as i32);
                let drawn = read()?;
                ensure!(drawn <= super::petroleum::MAX_UNITS, "Invalid reservoir drawdown");
                ensure!(factory.oil_drawn.insert(cell, drawn).is_none(), "Duplicate reservoir record");
            }
        }
        // Older formats load with blank displays.
        if version >= 29 {
            super::vm::decode_displays(&mut factory, read)?;
        }
        // Older formats load with no crafting job.
        if version >= 30 {
            factory.autocraft = super::autocraft::decode_job(read)?;
        }
        // Older formats load with no crafting outcome.
        if version >= 31 {
            (factory.autocraft_last, factory.autocraft_stored) = super::autocraft::decode_outcome(read)?;
        }
        Ok(factory)
    }
}

#[cfg(test)]
mod tests;
