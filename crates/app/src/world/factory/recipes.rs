use super::{GOLD_CONCENTRATE, Kind, Node, blocks::Material};

pub const GOLD_MODE: u32 = 2;
/// Electric arc furnace mode: raw ore and steel recipes 12..16.
pub const ARC_MODE: u32 = 3;
pub const ARC_RECIPES: std::ops::Range<usize> = 12..16;
pub const GOLD_RECIPE: usize = 22;
pub const QUARTZ_RECIPE: usize = 3;
/// Crusher recipe ids that grind an ingot back to dust.
const INGOT_PULVERIZE: std::ops::Range<usize> = 4..7;
/// Crusher screening mode: slower grinding that keeps a secondary output.
/// It runs quartz, pulverizing and the screened ore rows (3..8), not 0..3.
pub const SCREEN_MODE: u32 = 1;
/// Crusher efficiency mode: one ore row (8) with a higher dust yield.
pub const EFFICIENT_MODE: u32 = 2;
const EFFICIENT_RECIPE: usize = 8;
const SCREEN_RECIPES: std::ops::Range<usize> = QUARTZ_RECIPE..8;
/// Crusher combine mode: dust plus a stone block presses back into ore (rows 9..12).
pub const COMBINE_MODE: u32 = 3;
pub const COMBINE_RECIPES: std::ops::Range<usize> = 9..12;
/// Crusher mix mode: two dusts blend into a third (row 12).
pub const MIX_MODE: u32 = 4;
const MIX_RECIPE: usize = 12;
pub const PRESS_MODE: u32 = 5;
const PRESS_RECIPE: usize = 13;
/// Crusher steel press mode: iron ingots compact into steel.
pub const STEEL_PRESS_MODE: u32 = 6;
const STEEL_PRESS_RECIPE: usize = 14;
pub const CONCENTRATE_PER_INGOT: u32 = 16 * 64;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Process {
    pub inputs: [(usize, u32); 3],
    pub block_input: Option<Material>,
    pub output: (usize, u32),
    /// Second product of the same batch; a full byproduct buffer stalls the machine.
    pub byproduct: Option<(usize, u32)>,
    pub ticks: u32,
    pub power: u32,
    /// Minimum heat level (0 = none) and backfire `(chance/256, waste, count)`; crucible rows.
    pub heat: u32,
    pub risk: Option<(u32, usize, u32)>,
}
impl Process {
    pub fn block_cost(self, cells_per_metre: i32) -> Option<(Material, u32)> {
        self.block_input.map(|material| (material, cells_per_metre.max(1).pow(3) as u32))
    }

    pub fn ready(self, n: &Node, size: i32) -> bool {
        self.inputs.iter().all(|&(i, count)| n.input[i] >= count)
            && self.block_cost(size).is_none_or(|(material, count)| n.blocks.input[material.index()] >= count)
    }

    /// Inputs the node is short of, as (resource, have, need).
    pub fn missing_inputs(self, n: &Node) -> Vec<(usize, u32, u32)> {
        self.inputs
            .iter()
            .filter(|&&(i, need)| need > 0 && n.input[i] < need)
            .map(|&(i, need)| (i, n.input[i], need))
            .collect()
    }
}

/// One diagnostic line per processor: which ingredients are short, or None when none are.
pub fn missing_summary(n: &Node, name: impl Fn(usize) -> String) -> Option<String> {
    let process = n.process()?;
    let missing = process.missing_inputs(n);
    if missing.is_empty() {
        // Ingredients are present: report the other blocker, if any.
        let cap = super::pile::CAPACITY;
        if n.output[process.output.0] > cap.saturating_sub(process.output.1)
            || process.byproduct.is_some_and(|(s, a)| n.output[s] > cap.saturating_sub(a))
        {
            return Some("Blocked: output full".into());
        }
        return (n.energy < process.power).then(|| format!("Blocked: needs power {}/{}", n.energy, process.power));
    }
    let parts: Vec<String> = missing.iter().map(|&(i, have, need)| format!("{} {}/{}", name(i), have, need)).collect();
    Some(format!("Missing ingredients: {}", parts.join(", ")))
}

/// Kiln mode 0 uses the same validated batch as the physical smeltery. Only
/// metals with an existing liquid-to-resource mapping can become kiln inputs.
fn bronze_process(rows: &[engine_content::reactions::ReactionRow]) -> Option<Process> {
    use engine_content::{BlockId, reactions::Reactant};
    let row = rows.iter().find(|row| row.batch_counts.is_some() && row.a_into == Some(BlockId::MoltenBronze))?;
    let (Reactant::Block(a), Some(Reactant::Block(b)), Some(product), Some((na, nb))) =
        (row.a, row.b, row.a_into, row.batch_counts) else { return None; };
    let resource = |liquid| crate::world::smeltery::DEF.metals.iter()
        .find(|metal| metal.liquid == liquid).map(|metal| metal.resource);
    // Factory resource buffers store 64 subunits per ingot. Preserve the
    // authored volume ratio and the kiln's original work and power costs.
    Some(Process {
        inputs: [(resource(a)?, u32::from(na) * 64), (resource(b)?, u32::from(nb) * 64), (0, 0)],
        block_input: None,
        output: (resource(product)?, (u32::from(na) + u32::from(nb)) * 64),
        byproduct: None,
        ticks: 24,
        power: 10,
        heat: 0,
        risk: None,
    })
}

fn bronze_label(process: Option<Process>) -> String {
    use crate::world::inventory::Item;
    let Some(process) = process else { return "Bronze: no compatible batch reaction".into(); };
    let stack = |(item, units): (usize, u32)| format!("{} × {}", units / 64, Item::Resource(item as u8).name());
    format!("Bronze: {} + {} → {}", stack(process.inputs[0]), stack(process.inputs[1]), stack(process.output))
}

static KILN_BRONZE: std::sync::LazyLock<Option<Process>> =
    std::sync::LazyLock::new(|| bronze_process(&engine_content::reactions::ROWS));
static KILN_MODES: std::sync::LazyLock<[&'static str; 2]> = std::sync::LazyLock::new(|| [
    Box::leak(bronze_label(*KILN_BRONZE).into_boxed_str()),
    "Steel: 2 iron + 1 coal → 2 steel",
]);

use engine_content::fabrication::Fabrication;

/// Factory-lab drafts read from disk in place of the compiled tables, so table
/// edits are tested without a rebuild. Set before the first process lookup.
pub static PROCESS_DRAFT: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
pub static FABRICATION_DRAFT: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// Checks and installs draft tables; every table problem is reported.
pub fn load_drafts(processes: Option<String>, fabrication: Option<String>) -> Result<(), String> {
    if let Some(text) = processes {
        super::process_table::build(&text).map_err(|errors| format!("processes: {}", errors.join("; ")))?;
        PROCESS_DRAFT.set(Box::leak(text.into_boxed_str())).map_err(|_| "process table already loaded")?;
    }
    if let Some(text) = fabrication {
        engine_content::fabrication::parse(&text).map_err(|errors| format!("fabrication: {}", errors.join("; ")))?;
        FABRICATION_DRAFT.set(Box::leak(text.into_boxed_str())).map_err(|_| "fabrication table already loaded")?;
    }
    Ok(())
}

static FABRICATION: std::sync::LazyLock<(Vec<Fabrication>, Vec<&'static str>)> =
    std::sync::LazyLock::new(|| {
        let rows = engine_content::fabrication::parse(FABRICATION_DRAFT.get().copied().unwrap_or(include_str!("../../../../../assets/fabrication.ron")))
            .unwrap_or_else(|errors| panic!("assets/fabrication.ron: {}", errors.join("; ")));
        let labels = rows.iter().map(|row| &*Box::leak(row.name.clone().into_boxed_str())).collect();
        (rows, labels)
    });

pub(super) fn fabrication_output(mode: u32) -> &'static [usize] {
    FABRICATION.0.get(mode as usize).map_or(&[], |row| std::slice::from_ref(&row.output.0))
}

/// Experience levels a Fabricator batch costs the player (essence binding rows).
pub fn fabrication_levels(recipe: usize) -> u32 {
    FABRICATION.0.get(recipe).map_or(0, |row| row.levels)
}

pub fn process(kind: Kind, recipe: usize) -> Option<Process> {
    if (kind, recipe) == (Kind::AlloyKiln, 0) {
        return *KILN_BRONZE;
    }
    if kind == Kind::Fabricator {
        let row = FABRICATION.0.get(recipe)?;
        let mut inputs = [(0, 0); 3];
        inputs[..row.inputs.len()].copy_from_slice(&row.inputs);
        return Some(Process { inputs, block_input: None, output: row.output, byproduct: None, ticks: row.ticks, power: row.power, heat: 0, risk: None });
    }
    super::process_table::get(kind, recipe)
}

/// Washer crystallize mode and its process id (parity A13-05).
pub const CRYSTAL_MODE: u32 = 2;
pub const CRYSTAL_RECIPE: usize = 7;
/// Washer chemical modes (brine, electrolysis, lithium; parity A13-02) run recipe `mode + 5`.
pub const CHEMICAL_WASH_MODES: std::ops::Range<u32> = 3..6;
const CHEMICAL_WASH_OFFSET: usize = 5;
/// Washer solar evaporation mode (parity A13-03): brine from wash water with no power,
/// advancing only in sunlight. Runs recipe `mode + 5` like the chemical modes.
pub const SOLAR_WASH_MODE: u32 = 6;
/// Minimum light (per mille of noon on open sky) a solar washer needs to advance.
pub const SOLAR_WASH_MIN_LIGHT: u32 = 250;
/// Washer centrifuge mode (parity L040): copper dust → dust + trace gold. Runs recipe `mode + 5`.
pub const CENTRIFUGE_MODE: u32 = 7;
/// Washer water electrolysis mode (parity A13-04): wash water → hydrogen. Runs recipe `mode + 5`.
pub const WATER_ELECTROLYSIS_MODE: u32 = 8;
/// Washer polish mode (parity A13-01): a final purity stage on third-kind dust, recipe `mode + 5`.
pub const POLISH_MODE: u32 = 9;
/// Cultivator rendering mode (parity A14-030): creature drops in, runs recipe `mode`.
pub const RENDER_MODE: u32 = 9;
/// Cultivator wet fermentation mode and the vessel temperature (°C) above which it stalls.
pub const FERMENT_MODE: u32 = 4;
pub const FERMENT_MAX_C: u32 = 60;
fn single_wash_mode(mode: u32) -> bool {
    CHEMICAL_WASH_MODES.contains(&mode) || mode == SOLAR_WASH_MODE || mode == CENTRIFUGE_MODE
        || mode == WATER_ELECTROLYSIS_MODE || mode == POLISH_MODE
}

/// Grinding media `(resource, units per batch)` the node's recipes can spend
/// to double their byproduct (parity A03-08).
pub fn grinding_media(n: &Node) -> Option<(usize, u32)> {
    n.recipe.into_iter().chain(n.recipe_candidates())
        .find_map(|recipe| super::process_table::media(n.kind, recipe))
}
impl Kind {
    pub fn processor(self) -> bool {
        matches!(
            self,
            Self::Washer
                | Self::Crusher
                | Self::Furnace
                | Self::AlloyKiln
                | Self::Fabricator
                | Self::Cultivator
        )
    }
    pub fn modes(self) -> &'static [&'static str] {
        match self {
            Self::ServiceMeter => &["4 kW", "8 kW", "12 kW", "16 kW"],
            Self::WetScrubber => &["Wet scrubber", "Water separator", "Steam boiler", "Fuel processor"],
            Self::GasGenerator => &["Fuel Combustion", "Steam Turbine"],
            Self::ExhaustDuct => &["Open", "Pressure gate", "Relief gate", "Fuel gas only", "Oxygen only", "Steam only", "No fuel gas", "No oxygen", "No steam", "Fuel present gate", "Oxygen present gate", "Steam present gate"],
            Self::GasTank => &["All gases", "Fuel gas", "Oxygen", "Steam", "Infusion", "Pigment", "Slurry", "Pressure chamber", "Essence reservoir", "Ritual chamber", "Crucible"],
            Self::AlloyKiln => &*KILN_MODES,
            // Index 3 is assembler::STEP_CRAFTER; offered only while the autocraft system is on.
            Self::Assembler => &["Continuous", "Single Batch", "Grouped Batch", "Step Crafter"],
            Self::Feeder => &["Manual loading", "Chest intake"],
            Self::Pump => &["Water intake", "Oil well"],
            Self::Fabricator => &FABRICATION.1,
            Self::Pipe => &[
                "Transfer: routes machine output to accepting inputs",
                "Extract: pulls from a connected container or output",
                "Distribute: balances connected containers",
            ],
            Self::Storage => &[
                "Crate: logistics box on the item bus. A filter dedicates it to one resource",
                "Chest: 27 slots · Transfer In · Extract Out",
                "Barrel: bulk storage for one item. The first item locks it until the barrel is empty",
                "Bin: tiered single-item storage with a bottom outlet",
                "Deployer: one durable tool · breaks the block in front",
                "Bin Controller: bins within 8 metres form one combined inventory",
            ],
            Self::Generator => &super::power::GENERATOR_MODES,
            Self::InductionPort => &super::induction::PORT_MODES,
            Self::Cultivator => &[
                "Biomass: 1 reusable culture + 0.25 fibre → 2 biomass",
                "Lumen: 32 biomass → 3 fibre",
                "Fermenter: 2 biomass + 0.25 fibre → 1 bio-ethanol",
                "Grass Press",
                "Wet Fermentation",
                "Oil Press: 4 bush + water → 1 bio-ethanol",
                "Compost: 4 leaves + water → 1 biomass, slow",
                "Tree tap: draws sap from a living tree beside it, then lets the tree recover",
                "Cure: 4 tree sap → 1 rubber",
                "Render: 4 feathers → 0.25 fibre, slow",
            ],
            Self::Furnace => &[
                "Dust: 1 dust → 1 ingot",
                "Ore: 1 ore → 1 ingot, slower, no yield bonus",
                "Gold",
                "Arc: 1 ore → 1.5 ingots at 32 kW · 1 iron + 0.25 coke → 1 steel",
            ],
            Self::Washer => &[
                "Ore",
                "Sluice",
                "Crystallize: 2 wild essence + 1 copper dust → 1 resonant crystal",
                "Brine: wash water → 1 brine",
                "Electrolysis: 2 brine → 1 chlorine + 1 hydrogen",
                "Lithium: 4 brine → 0.25 lithium, slow",
                "Solar evaporation: wash water → 1 brine, no power, needs daylight and open sky, slow",
                "Centrifuge: 1 copper dust → 0.875 dust + trace gold concentrate",
                // Oxygen vents and is not stored: there is no oxygen resource yet.
                "Water electrolysis: wash water → 1 hydrogen, oxygen vents",
                "Polish: 1 third-kind dust → 0.9375 dust + trace gold concentrate",
            ],
            Self::Crusher => &[
                "Grind: 1 ore → 2 dust",
                "Screen: 1 copper ore → 2 dust + trace gold concentrate, slower",
                "Efficient: 1 copper ore → 2.5 dust, much slower at a higher draw",
                "Combine: 2 dust + 1 stone block → 1 ore",
                "Mix: 1 copper dust + 1 iron dust → 2 dust of the third kind",
                "Press: 2 iron dust → 1 iron ingot",
                "Steel press: 2 iron ingots → 1 steel ingot",
            ],
            Self::CokeOven => &[
                "Coal coking",
                "Wood carbonization",
                "Distillation: 4 crude oil → 3 heavy oil + 1 sulfur",
                "Cracking: 2 heavy oil + 1 hydrogen → 3 light oil",
                "Plastic: 2 light oil + 1 coal → 3 plastic",
            ],
            Self::BlastFurnace => &[
                "Ironmaking: 2 iron ore + 0.5 coke → 3 iron ingots",
                "Steelmaking: 2 iron ingots + 0.5 coke → 2 steel ingots",
            ],
            Self::Battery => &super::power::BATTERY_MODES,
            Self::MiningDrill => &[
                "3 m Shaft",
                "9 m Quarry",
                "15 m Quarry",
                "1 m Laser bore",
            ],
            Self::Quarry => &["3 m", "9 m", "15 m"],
            _ => &[],
        }
    }
}

#[cfg(test)]
#[path = "recipes_tests.rs"]
mod tests;
impl Node {
    pub fn accepts(&self, i: usize) -> bool {
        if self.kind == Kind::WetScrubber && self.mode == 3 {
            return i == super::ETHANOL;
        }
        if self.kind == Kind::Fabricator && let Some(recipe) = self.lab_recipe {
            return i < super::RESOURCE_COUNT && super::chips::production::OPERATIONS.get(recipe as usize).is_some_and(|op|
                op.raw.iter().any(|(item, _)| *item == crate::world::inventory::Item::Resource(i as u8)));
        }
        if self.kind == Kind::Storage {
            if super::bin::is_bin(self) || super::deployer::is(self) || super::bin_network::is(self) {
                return false;
            }
            if self.mode == 2 {
                let locked = self
                    .filter
                    .or_else(|| self.input.iter().position(|&n| n > 0));
                if let Some(locked) = locked {
                    return i == locked;
                }
            }
            return self.filter.is_none_or(|filter| filter == i) && i < super::RESOURCE_COUNT;
        }
        if self.filter.is_some_and(|filter| filter != i) {
            return false;
        }
        if self.kind == Kind::Feeder {
            return self.kind.accepts(i);
        }
        if super::industry::batch_tank(self) {
            return process(self.kind, self.mode as usize)
                .is_some_and(|r| r.inputs.iter().any(|&(item, n)| item == i && n > 0));
        }
        if let Some(order) = super::stock_order::read(self.kind, self.mode, self.target) {
            return process(self.kind, super::stock_order::recipe(self, order))
                .is_some_and(|r| r.inputs.iter().any(|&(item, n)| item == i && n > 0));
        }
        if self.kind == Kind::Generator {
            return if self.mode == 1 {
                i == super::pile::FUEL
            } else if self.mode == 2 {
                i == super::power::BIOMASS_FUEL.0
            } else {
                (self.mode == 0 || super::industry::boiler::active(self))
                    && super::power::COMBUSTION_FUELS.iter().any(|f| f.0 == i)
            };
        }
        if self.kind == Kind::Furnace {
            return match self.mode {
                1 => i < 3,
                GOLD_MODE => i == GOLD_CONCENTRATE,
                ARC_MODE => i < 3 || i == 8 || i == super::COKE,
                _ => (9..12).contains(&i),
            };
        }
        if self.kind == Kind::Washer {
            if self.mode == CRYSTAL_MODE {
                return process(self.kind, CRYSTAL_RECIPE)
                    .is_some_and(|p| p.inputs.iter().any(|&(item, n)| n > 0 && item == i));
            }
            if single_wash_mode(self.mode) {
                return process(self.kind, self.mode as usize + CHEMICAL_WASH_OFFSET)
                    .is_some_and(|p| p.inputs.iter().any(|&(item, n)| n > 0 && item == i));
            }
            // Crushed dust (9..12) is accepted for the second wash (recipes 4-6, A13-01).
            return !super::placer::sluice(self) && (self.kind.accepts(i) || (9..12).contains(&i));
        }
        if self.kind == Kind::Crusher {
            if self.mode == EFFICIENT_MODE {
                return i == 0;
            }
            if self.mode == COMBINE_MODE {
                return (9..12).contains(&i);
            }
            if self.mode == MIX_MODE {
                return process(self.kind, MIX_RECIPE)
                    .is_some_and(|p| p.inputs.iter().any(|&(item, n)| n > 0 && item == i));
            }
            if self.mode == PRESS_MODE || self.mode == STEEL_PRESS_MODE {
                let recipe = if self.mode == PRESS_MODE { PRESS_RECIPE } else { STEEL_PRESS_RECIPE };
                return process(self.kind, recipe)
                    .is_some_and(|p| p.inputs.iter().any(|&(item, n)| n > 0 && item == i));
            }
            // Screening also takes the grinding media its rows name (parity A03-08).
            if self.mode == SCREEN_MODE
                && SCREEN_RECIPES.clone().any(|r| super::process_table::media(self.kind, r).is_some_and(|(item, _)| item == i))
            {
                return true;
            }
            return self.kind.accepts(i)
                && (self.mode != SCREEN_MODE
                    || SCREEN_RECIPES.clone().any(|r| process(self.kind, r)
                        .is_some_and(|p| p.inputs.iter().any(|&(item, n)| n > 0 && item == i))));
        }
        if self.kind == Kind::CokeOven {
            return process(self.kind, self.mode as usize)
                .is_some_and(|p| p.inputs.iter().any(|&(item, count)| count > 0 && item == i));
        }
        if self.kind == Kind::Assembler {
            return super::assembler::accepts(self, i);
        }
        if self.kind.modes().is_empty() {
            return self.kind.accepts(i);
        }
        process(self.kind, self.mode as usize)
            .is_some_and(|r| r.inputs.iter().any(|&(item, n)| n > 0 && item == i))
    }
    pub fn process(&self) -> Option<Process> {
        self.recipe.and_then(|r| process(self.kind, r))
    }
    /// The same candidates drive automatic processing and physical chest intake.
    pub fn recipe_candidates(&self) -> std::ops::Range<usize> {
        if let Some(order) = super::stock_order::read(self.kind, self.mode, self.target) {
            let recipe = super::stock_order::recipe(self, order);
            return recipe..recipe + 1;
        }
        let (start, end) = match self.kind {
            Kind::Furnace if self.mode == GOLD_MODE => (GOLD_RECIPE, GOLD_RECIPE + 1),
            Kind::Washer if super::placer::sluice(self) => return 0..0,
            Kind::Washer if self.mode == CRYSTAL_MODE => (CRYSTAL_RECIPE, CRYSTAL_RECIPE + 1),
            Kind::Washer if single_wash_mode(self.mode) => {
                let recipe = self.mode as usize + CHEMICAL_WASH_OFFSET;
                (recipe, recipe + 1)
            }
            Kind::Crusher if self.mode == EFFICIENT_MODE => (EFFICIENT_RECIPE, EFFICIENT_RECIPE + 1),
            Kind::Crusher if self.mode == SCREEN_MODE => (SCREEN_RECIPES.start, SCREEN_RECIPES.end),
            Kind::Crusher if self.mode == COMBINE_MODE => (COMBINE_RECIPES.start, COMBINE_RECIPES.end),
            Kind::Crusher if self.mode == MIX_MODE => (MIX_RECIPE, MIX_RECIPE + 1),
            Kind::Crusher if self.mode == PRESS_MODE => (PRESS_RECIPE, PRESS_RECIPE + 1),
            Kind::Crusher if self.mode == STEEL_PRESS_MODE => (STEEL_PRESS_RECIPE, STEEL_PRESS_RECIPE + 1),
            // Ids 4..7 are ingot pulverizing, crusher only.
            Kind::Crusher => (0, INGOT_PULVERIZE.end),
            // Ids 4..7 wash crushed dust a second time (parity A13-01).
            Kind::Washer => (0, 7),
            Kind::Furnace if self.mode == 1 => (0, 3),
            Kind::Furnace if self.mode == ARC_MODE => (ARC_RECIPES.start, ARC_RECIPES.end),
            Kind::Furnace => (9, 12),
            _ => (self.mode as usize, self.mode as usize + 1),
        };
        start..end
    }
    pub fn choose_recipe(&self, size: i32) -> Option<usize> {
        self.recipe_candidates().find(|&i| {
            process(self.kind, i).is_some_and(|recipe| recipe.ready(self, size))
        })
    }
}
