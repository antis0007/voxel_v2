//! Exact recipe-book transactions without an ambiguous intermediate grid.
use super::*;

pub const MAX_SELECTED_BATCHES: u32 = 64;

/// Guards selected-recipe commands against differing local datapacks.
#[cfg(feature = "multiplayer")]
pub fn selected_recipe_key(id: usize) -> Option<u64> {
    let recipe = all_recipes().get(id)?;
    let mut hash = 0xcbf29ce484222325u64;
    let mut word = |n: u32| { for byte in n.to_le_bytes() { hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3); } };
    let (kind, value) = recipe.output.item.encode_u32();
    for n in [kind, value, recipe.output.count, u32::from(RECIPES.bench.contains(recipe)), recipe.pattern.len() as u32] { word(n); }
    for row in recipe.pattern { word(row.chars().count() as u32); }
    word(recipe.ingredients.len() as u32);
    for &(item, count) in recipe.ingredients {
        let (kind, value) = item.encode_u32();
        for n in [kind, value, count] { word(n); }
    }
    Some(hash)
}

impl SurvivalInventory {
    /// Crafts the selected catalog entry, committing only complete batches.
    pub fn craft_selected_recipe(&mut self, id: usize, to_pack: bool, bench: bool) -> Result<ItemStack, CraftBlocker> {
        self.craft_selected_recipe_with_output(id, CraftOutput::legacy(to_pack), bench)
    }

    pub fn craft_selected_recipe_with_output(&mut self, id: usize, target: CraftOutput, bench: bool) -> Result<ItemStack, CraftBlocker> {
        #[cfg(feature = "multiplayer")]
        let _net_record = {
            use crate::multiplayer::inventory::{Command, record};
            let key = selected_recipe_key(id).unwrap_or(0);
            record(match target {
                CraftOutput::Inventory => Command::CraftRecipeOnceToInventory(id, key),
                _ => Command::CraftRecipe(id, key, target == CraftOutput::InventoryMax),
            })
        };
        let recipe = all_recipes().get(id).ok_or(CraftBlocker::Ingredients)?;
        self.craft_batches(recipe, target != CraftOutput::Cursor, bench,
            if target == CraftOutput::InventoryMax { MAX_SELECTED_BATCHES } else { 1 })
    }

    #[cfg(test)]
    fn craft_selected(&mut self, recipe: &CraftingRecipe, to_pack: bool, bench: bool) -> Result<ItemStack, CraftBlocker> {
        self.craft_batches(recipe, to_pack, bench, if to_pack { MAX_SELECTED_BATCHES } else { 1 })
    }

    pub(crate) fn craft_machine_kit(&mut self, kind: factory::Kind) -> Result<ItemStack, CraftBlocker> {
        let recipe = all_recipes().iter()
            .find(|recipe| recipe.output.item == Item::Block(kind.block()))
            .ok_or(CraftBlocker::Ingredients)?;
        self.craft_batches(recipe, true, true, 1)
    }

    fn craft_batches(&mut self, recipe: &CraftingRecipe, to_pack: bool, bench: bool, maximum: u32) -> Result<ItemStack, CraftBlocker> {
        let _units = recipe.ingredients.iter().try_fold(0u32, |total, &(_, n)| total.checked_add(n)).ok_or(CraftBlocker::Ingredients)?;
        if recipe.needs_bench() && !bench { return Err(CraftBlocker::Workbench); }
        if recipe.output.count == 0 || recipe.cells(bench, 1).is_none() { return Err(CraftBlocker::Ingredients); }
        let mut requirements = Vec::<(Item, u32)>::new();
        for &(item, count) in recipe.ingredients {
            if count == 0 { return Err(CraftBlocker::Ingredients); }
            if let Some((_, total)) = requirements.iter_mut().find(|(other, _)| *other == item) {
                *total = total.checked_add(count).ok_or(CraftBlocker::Ingredients)?;
            } else { requirements.push((item, count)); }
        }
        // Bound work and prevent outputs from extending their own initial supply.
        let available = requirements.iter().map(|&(item, count)| self.count_item(item) / count).min().unwrap_or(0);
        let limit = available.min(maximum);
        // Only carried slots participate in a transaction. Reuse the rollback
        // buffer across batches without cloning drops, notices, or overflow.
        let mut previous_pack = Vec::with_capacity(self.pack.len());
        let mut produced = 0u32;
        let mut blocker = CraftBlocker::Ingredients;
        for _ in 0..limit {
            let output = recipe.output;
            let Some(total) = produced.checked_add(output.count) else { break; };
            previous_pack.clone_from(&self.pack);
            let previous = (self.hotbar, self.craft_grid, self.cursor);
            if let Err(reason) = self.craft_selected_batch(&requirements, output, to_pack) {
                std::mem::swap(&mut self.pack, &mut previous_pack);
                (self.hotbar, self.craft_grid, self.cursor) = previous;
                blocker = reason;
                break;
            }
            produced = total;
        }
        if produced == 0 { return Err(blocker); }
        self.crafted = self.crafted.saturating_add(produced);
        Ok(ItemStack::new(recipe.output.item, produced))
    }

    fn craft_selected_batch(
        &mut self, requirements: &[(Item, u32)], output: ItemStack, to_pack: bool,
    ) -> Result<(), CraftBlocker> {
        if !requirements.iter().all(|&(item, count)| self.remove_item(item, count)) {
            return Err(CraftBlocker::Ingredients);
        }
        if to_pack {
            return if self.try_insert_pack_first(output).1 == 0 { Ok(()) } else { Err(CraftBlocker::OutputSpace) };
        }
        let held = match self.cursor {
            None => 0,
            Some(stack) if stack.item == output.item => stack.count,
            _ => return Err(CraftBlocker::Cursor),
        };
        if output.count > self.stack_limit(output.item).saturating_sub(held) {
            return Err(CraftBlocker::OutputSpace);
        }
        self.cursor = Some(ItemStack::new(output.item, held + output.count));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selected_crafting_duplicate_self_input_does_not_extend_initial_supply() {
        let recipe = CraftingRecipe { name: "Test", output: ItemStack::new(Item::Resource(4), 2),
            pattern: &[], key: &[], ingredients: &[(Item::Resource(4), 1), (Item::Resource(4), 1)], description: "" };
        let mut inv = SurvivalInventory::empty();
        inv.pack[0] = Some(ItemStack::new(Item::Resource(4), 4));
        assert_eq!(inv.craft_selected(&recipe, true, true), Ok(ItemStack::new(Item::Resource(4), 4)));
        assert_eq!(inv.count_item(Item::Resource(4)), 4);
        assert_eq!(inv.crafted, 4);
    }
    #[test]
    fn selected_crafting_oversized_datapack_input_is_rejected_without_overflow() {
        let recipe = CraftingRecipe { name: "Test", output: ItemStack::new(Item::Resource(4), 1),
            pattern: &[], key: &[], ingredients: &[(Item::Resource(4), u32::MAX), (Item::Resource(6), 1)], description: "" };
        let mut inv = SurvivalInventory::empty();
        let before = inv.clone();
        assert_eq!(inv.craft_selected(&recipe, true, true), Err(CraftBlocker::Ingredients));
        assert_eq!(inv, before);
    }
}
