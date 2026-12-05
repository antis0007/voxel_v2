//! Assembles grid recipes with factory resources and supported bulk blocks.
//! Resources move by item pipe or adjacent chest; supported bulk blocks
//! enter through chests. Finished items return to adjacent chests.
use super::{CAPACITY, Factory, Kind, Node, blocks::Material};
use crate::world::inventory::{CraftingRecipe, Item, all_recipes};

/// Seconds per craft at the base drive.
pub const CRAFT_TICKS: u32 = 8;
/// Draw while crafting: 5 kW at the base drive.
pub const POWER: u32 = 5;
pub const STOCK_LIMIT: u32 = 256;
pub const SINGLE_BATCH: u32 = 1;
/// Mode 2: commit up to `GROUP_MAX` crafts at once, same cost as serial.
pub const GROUPED: u32 = 2;
pub const GROUP_MAX: u32 = 4;
/// Mode 3: runs no recipe of its own; it is the "step_crafter" machine that
/// assets/autocraft.ron rows bind crafting jobs to (autocraft system only).
pub const STEP_CRAFTER: u32 = 3;

pub fn automatable(recipe: &CraftingRecipe) -> bool {
    recipe
        .ingredients
        .iter()
        .all(|&(item, _)| match item {
            Item::Resource(_) => true,
            Item::Block(block) => Material::from_block(block).is_some(),
            _ => false,
        })
        && matches!(recipe.output.item, Item::Resource(_) | Item::Block(_) | Item::Food(_)
            | Item::Tool(_) | Item::Weapon(_) | Item::Armor(..) | Item::Bucket(0))
}

/// Bound for a saved `target` (recipe index + 1).
pub fn recipe_count() -> usize {
    all_recipes().len()
}

/// Recipes an assembler can be set to, as indices into `all_recipes`.
pub fn choices() -> Vec<usize> {
    all_recipes()
        .iter()
        .enumerate()
        .filter(|(_, r)| automatable(r))
        .map(|(i, _)| i)
        .collect()
}

pub fn recipe(n: &Node) -> Option<&'static CraftingRecipe> {
    n.target
        .checked_sub(1)
        .and_then(|i| all_recipes().get(i as usize))
        .filter(|r| automatable(r))
}

/// Resource units per craft for each ingredient.
fn needs(recipe: &CraftingRecipe) -> impl Iterator<Item = (usize, u32)> + '_ {
    recipe.ingredients.iter().filter_map(|&(item, n)| match item {
        Item::Resource(i) => Some((i as usize, n * 64)),
        _ => None,
    })
}

pub fn accepts(n: &Node, i: usize) -> bool {
    recipe(n).is_some_and(|r| needs(r).any(|(j, _)| j == i))
}

#[derive(serde::Deserialize)]
struct TierRow {
    recipe: String,
    min_drive: u32,
}

const TIERS_RON: &str = include_str!("../../../../../assets/assembler_tiers.ron");
static TIERS: std::sync::LazyLock<Vec<TierRow>> = std::sync::LazyLock::new(|| {
    ron::from_str(TIERS_RON).unwrap_or_else(|error| {
        eprintln!("[assets] assembler_tiers.ron refused: {error}");
        Vec::new()
    })
});

/// Drive upgrade level an assembler needs before it admits `recipe`.
pub fn min_drive(recipe: &CraftingRecipe) -> u32 {
    TIERS.iter().find(|row| row.recipe == recipe.name).map_or(0, |row| row.min_drive)
}

/// Why the assembler is stopped on the pre-craft checks: tier, then inputs.
fn admission(n: &Node, recipe: &CraftingRecipe) -> Option<crate::world::interaction::Text> {
    if n.upgrade < min_drive(recipe) {
        return Some(match min_drive(recipe) {
            1 => "Needs drive upgrade 1",
            2 => "Needs drive upgrade 2",
            _ => "Needs drive upgrade 3",
        });
    }
    let items_ok = needs(recipe).all(|(i, k)| n.input[i] >= k);
    let blocks_ok = block_needs(recipe).all(|(material, count)| n.blocks.input[material.index()] >= count);
    if !items_ok && !blocks_ok {
        return Some("Needs input: items and blocks");
    }
    if !items_ok {
        return Some("Needs input: item ingredients");
    }
    if !blocks_ok {
        return Some("Needs input: block ingredients");
    }
    None
}

pub fn block_needs(recipe: &CraftingRecipe) -> impl Iterator<Item = (Material, u32)> + '_ {
    recipe.ingredients.iter().filter_map(|&(item, count)| match item {
        Item::Block(block) => Material::from_block(block).map(|material| (material, count)),
        _ => None,
    })
}

impl Factory {
    pub(super) fn run_assemblers(&mut self) {
        let mut keys: Vec<_> = self.nodes.keys().copied().collect();
        keys.sort_by_key(|p| (p.x, p.y, p.z));
        for key in keys {
            let Some(n) = self.nodes.get_mut(&key) else { continue };
            if n.kind != Kind::Assembler || !n.enabled {
                continue;
            }
            if n.mode == STEP_CRAFTER {
                n.progress = 0;
                n.status = "Ready";
                continue;
            }
            let Some(recipe) = recipe(n) else {
                n.status = "No recipe";
                continue;
            };
            if let Some(reason) = admission(n, recipe) {
                n.progress = 0;
                n.status = reason;
                continue;
            }
            let out = recipe.output;
            let room = match out.item {
                Item::Resource(r) => n.output[r as usize] + out.count * 64 <= CAPACITY,
                _ => n.stock + out.count <= STOCK_LIMIT,
            };
            if !room {
                n.status = "Output blocked";
                continue;
            }
            let steps = super::power::machine_steps(1 + n.upgrade).min(CRAFT_TICKS - n.progress);
            let cost = POWER * steps;
            if n.energy < cost {
                n.status = if n.energy == 0 { "Needs power: no energy stored" } else { "Needs power: not enough energy for this step" };
                continue;
            }
            n.energy -= cost;
            self.stats.power(0, cost);
            n.progress += steps;
            n.status = "Processing";
            if n.progress >= CRAFT_TICKS {
                for (i, k) in needs(recipe) {
                    n.input[i] -= k;
                }
                for (material, count) in block_needs(recipe) {
                    n.blocks.input[material.index()] -= count;
                }
                match out.item {
                    Item::Resource(r) => n.output[r as usize] += out.count * 64,
                    _ => n.stock += out.count,
                }
                n.progress = 0;
                if n.mode == GROUPED {
                    // Extra crafts commit now, each paying full serial power.
                    for _ in 1..GROUP_MAX {
                        let extra = POWER * CRAFT_TICKS;
                        let fits = match out.item {
                            Item::Resource(r) => n.output[r as usize] + out.count * 64 <= CAPACITY,
                            _ => n.stock + out.count <= STOCK_LIMIT,
                        };
                        if !fits || n.energy < extra
                            || !needs(recipe).all(|(i, k)| n.input[i] >= k)
                            || !block_needs(recipe).all(|(m, c)| n.blocks.input[m.index()] >= c) {
                            break;
                        }
                        n.energy -= extra;
                        self.stats.power(0, extra);
                        for (i, k) in needs(recipe) {
                            n.input[i] -= k;
                        }
                        for (material, count) in block_needs(recipe) {
                            n.blocks.input[material.index()] -= count;
                        }
                        match out.item {
                            Item::Resource(r) => n.output[r as usize] += out.count * 64,
                            _ => n.stock += out.count,
                        }
                    }
                }
                if n.mode == SINGLE_BATCH {
                    n.enabled = false;
                    n.status = "Batch Complete";
                }
            }
        }
    }
}

/// The finished item held in the assembler's inventory output.
pub fn stock_item(n: &Node) -> Option<Item> {
    let item = recipe(n)?.output.item;
    (!matches!(item, Item::Resource(_))).then_some(item)
}

pub(crate) mod review_fixture;
pub(crate) mod window_review;
#[cfg(test)]
mod load_tests;
#[cfg(test)]
mod batch_tests;
mod chests;
pub(super) use chests::{has_output, transfer as chests};

#[cfg(test)]
#[path = "assembler/chest_tests.rs"]
mod chest_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_assembler_builds_a_generator_kit_from_ingots() {
        let generator = all_recipes()
            .iter()
            .position(|r| r.output.item == Item::Block(Kind::Generator.block()))
            .unwrap();
        assert!(choices().contains(&generator));
        let mut f = Factory::default();
        let p = glam::IVec3::ZERO;
        let mut n = Node::new(Kind::Assembler);
        n.target = generator as u32 + 1;
        n.input[6] = 128;
        n.input[8] = 128;
        assert!(accepts(&n, 6) && !accepts(&n, 3));
        f.nodes.insert(p, n);
        for _ in 0..CRAFT_TICKS {
            f.nodes.get_mut(&p).unwrap().energy = 64;
            f.run_assemblers();
        }
        let n = &f.nodes[&p];
        assert_eq!(n.stock, 1);
        assert_eq!(n.input[6] + n.input[8], 0);
        assert_eq!(stock_item(n), Some(Item::Block(Kind::Generator.block())));
    }
}
