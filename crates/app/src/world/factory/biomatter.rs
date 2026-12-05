use super::{CAPACITY, Node, blocks::Material};

pub const RESOURCE: usize = 13;
pub const FIRST_MODE: u32 = 3;

pub struct Recipe {
    pub material: Material,
    pub output: usize,
    pub grass: u32,
    pub water: u32,
    pub ticks: u32,
    pub power: u32,
}

pub const RECIPES: [Recipe; 4] = [
    Recipe { material: Material::Grass, output: RESOURCE, grass: 2, water: 0, ticks: 16, power: 8 },
    Recipe { material: Material::Grass, output: RESOURCE, grass: 1, water: 128, ticks: 32, power: 12 },
    // Oil press: bush seed is pressed and refined into fuel; husks are lost as waste.
    Recipe { material: Material::Bush, output: super::ETHANOL, grass: 4, water: 32, ticks: 48, power: 12 },
    // Compost: leaf litter rots slowly into biomass; three of four parts are lost as residue.
    // `step` checks the output before debiting, so a full buffer stalls without spending leaves.
    Recipe { material: Material::Leaves, output: RESOURCE, grass: 4, water: 16, ticks: 64, power: 4 },
];

pub fn recipe(mode: u32) -> Option<&'static Recipe> {
    RECIPES.get(mode.checked_sub(FIRST_MODE)? as usize)
}

pub(super) fn step(n: &mut Node, recipe: &Recipe) -> u32 {
    let grass = recipe.material.index();
    if n.blocks.input[grass] < recipe.grass {
        n.progress = 0;
        n.status = "Needs input";
        return 0;
    }
    if n.output[recipe.output] > CAPACITY - 64 {
        n.status = "Output blocked";
        return 0;
    }
    if n.water < recipe.water {
        n.status = "Needs water";
        return 0;
    }
    let steps = super::power::machine_steps(1 + n.upgrade).min(recipe.ticks - n.progress);
    let cost = recipe.power * steps;
    if n.energy < cost {
        n.status = "Needs cable / power";
        return 0;
    }
    n.energy -= cost;
    n.progress += steps;
    super::industry::produce(n, steps);
    n.status = "Processing";
    if n.progress == recipe.ticks {
        n.blocks.input[grass] -= recipe.grass;
        n.water -= recipe.water;
        n.output[recipe.output] += 64;
        n.progress = 0;
    }
    cost
}
