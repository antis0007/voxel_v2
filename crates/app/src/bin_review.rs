//! Native bin acceptance replay. Mouse edges enter the normal gameplay input
//! loop, and the checkpoint uses the same worker and decoder as a solo save.
use crate::{
    creative::{CreativeState, ToolKind},
    player::{Input, Player},
    world::{
        BlockId, DayNightCycle, World,
        factory::{self, Kind, bin},
        inventory::{self, CraftOutput, Item, ItemStack, SurvivalInventory},
        scanner::policy,
        storage::{self, SaveService},
    },
};
use anyhow::{Context, Result, ensure};
use glam::IVec3;

const BIN: IVec3 = IVec3::new(0, 101, 0);
const CHEST: IVec3 = IVec3::new(0, 100, 0);
const SLOT: usize = 8;
const STOCK: u32 = 620;
const ITEM: Item = Item::Block(BlockId::SearedBrick);
const TORCH: Item = Item::Block(BlockId::Torch);
const AUGMENTED_SLOT: inventory::SlotAddr = inventory::SlotAddr::Pack(inventory::PACK_SLOTS);

pub(crate) fn torch_recipe() -> Result<usize> {
    inventory::all_recipes().iter().position(|recipe| recipe.name == "Torch (Coal)")
        .context("Missing coal torch recipe")
}

pub(crate) fn seed_inventory(inv: &mut SurvivalInventory) -> Result<()> {
    let recipe = &inventory::all_recipes()[torch_recipe()?];
    for (item, count) in inventory::PACK_AUGMENT_COST
        .into_iter().chain(recipe.ingredients.iter().map(|&(item, count)| (item, count * 2)))
    {
        ensure!(inv.try_insert_pack_first(ItemStack::new(item, count)).1 == 0, "Review materials did not fit");
    }
    Ok(())
}

fn review_inventory(w: &mut World, player: &Player, day: &DayNightCycle) -> Result<()> {
    seed_inventory(&mut w.inventory)?;
    crate::world_actions::Action::InstallPackAugment.apply(
        w, player, day, SLOT, &mut Default::default(), &mut Default::default(),
    )?;
    ensure!(w.inventory.pack.len() == inventory::PACK_SLOTS + inventory::PACK_ROW, "Pack Augment did not add one row");
    let recipe_id = torch_recipe()?;
    let recipe = &inventory::all_recipes()[recipe_id];
    let slot = w.inventory.cursor;
    let coal = Item::Resource(3);
    let before = w.inventory.count_item(coal);
    let stock = w.inventory.count_item(TORCH);
    ensure!(
        w.inventory.craft_selected_recipe_with_output(recipe_id, CraftOutput::Inventory, false)
            == Ok(recipe.output),
        "Recipe book did not craft one batch to inventory"
    );
    ensure!(w.inventory.count_item(coal) + 1 == before, "Craft used more than one batch of coal");
    for (index, item, count) in recipe.cells(false, 2).context("Torch recipe needs a bench")? {
        w.inventory.craft_grid[index] = Some(ItemStack::new(item, count));
    }
    ensure!(w.inventory.craft_from_grid_with_output(CraftOutput::Inventory, false) == Some(recipe.output),
        "Grid did not craft one batch to inventory");
    ensure!(w.inventory.matching_grid_recipe(false).is_some_and(|(_, remaining)| remaining == 1),
        "Grid did not retain the second batch");
    ensure!(w.inventory.cursor == slot && w.inventory.count_item(TORCH) == stock + recipe.output.count * 2,
        "Inventory craft moved the cursor or produced the wrong amount");
    w.inventory.pack[inventory::PACK_SLOTS] = Some(ItemStack::new(Item::Block(BlockId::Stone), 1));
    w.inventory.toggle_protected(AUGMENTED_SLOT);
    println!("[bin-review] inventory-crafting pack={} recipe_batch={} grid_batch={} remaining_grid_batches=1",
        w.inventory.pack.len(), recipe.output.count, recipe.output.count);
    Ok(())
}

pub(crate) fn enabled() -> bool {
    crate::torch_review::mode() == "bin"
}

pub(crate) fn install(world: &mut World) {
    let mut edits = Vec::new();
    for z in -2..4 {
        for y in 99..104 {
            for x in -4..5 {
                let block = if y == 99 || z < 0 || (z == 0 && (x != 0 || y >= 102)) {
                    BlockId::StoneBricks
                } else {
                    BlockId::Air
                };
                edits.push((IVec3::new(x, y, z), block));
            }
        }
    }
    edits.push((CHEST, BlockId::Chest));
    world.set_many(&edits);
    let Some(node) = factory::fixture_place(world, BIN, Kind::Storage) else {
        eprintln!("[bin-review] placement failed at {BIN:?}");
        return;
    };
    node.mode = bin::MODE;
    node.bin_stock = Some(ItemStack::new(ITEM, STOCK));
    world.inventory.hotbar[SLOT] = None;
    world.sync_from_inventory();
    assert!(policy::set(
        world,
        CHEST,
        policy::Policy {
            target: world.inventory.stack_limit(ITEM),
            ..Default::default()
        }
    ));
}

#[derive(Default)]
pub(crate) struct Review {
    tick: u32,
    saves: Option<SaveService>,
    done: bool,
}

impl Review {
    pub(crate) fn input(
        &mut self,
        world: &mut World,
        player: &Player,
        day: &DayNightCycle,
        creative: &mut CreativeState,
        input: &mut Input,
    ) -> Result<()> {
        if self.done {
            return Ok(());
        }
        input.clear();
        creative.tool = ToolKind::Hand;
        creative.select_slot(SLOT);
        self.tick += 1;
        let stack = world.inventory.stack_limit(ITEM);
        match self.tick {
            8 => {
                review_inventory(world, player, day)?;
                check(world, STOCK, 0, 0, false, "start")?;
                click(input, false);
            }
            12 => {
                check(world, STOCK - stack, stack, 0, false, "withdrawn")?;
                click(input, false);
            }
            16 => {
                check(world, STOCK, 0, 0, false, "deposited")?;
                click(input, true);
            }
            20 => {
                ensure!(
                    bin::ejecting(world.factory.nodes.get(&BIN).context("Missing bin")?),
                    "Shift-click did not enable automatic ejection"
                );
            }
            100 => {
                check(world, STOCK - stack, 0, stack, true, "ejected")?;
                click(input, true);
            }
            104 => {
                check(world, STOCK - stack, 0, stack, false, "ejection-off")?;
                click(input, true);
            }
            108 => {
                check(world, STOCK - stack, 0, stack, true, "ready-to-save")?;
                let mut saves = SaveService::new();
                saves.request(true);
                self.saves = Some(saves);
            }
            _ => {}
        }
        if let Some(saves) = self.saves.as_mut() {
            saves.tick(Some(world), player, day);
            ensure!(!saves.failed, "{:?}", saves.status);
            if !saves.busy() {
                let mut restored =
                    storage::load_review_checkpoint().context("Reopen solo quicksave")?;
                let chunk = crate::world::chunk_coord_from_world_block(BIN);
                ensure!(
                    restored.world.admit_edit_chunk(chunk),
                    "Load bin checkpoint chunk {chunk}"
                );
                check(&restored.world, STOCK - stack, 0, stack, true, "reloaded")?;
                let inventory = &restored.world.inventory;
                ensure!(
                    inventory.pack.len() == crate::world::inventory::PACK_SLOTS + crate::world::inventory::PACK_ROW
                        && inventory.slot(AUGMENTED_SLOT) == Some(ItemStack::new(Item::Block(BlockId::Stone), 1))
                        && inventory.is_protected(AUGMENTED_SLOT),
                    "Expanded slot, its stack, or its lock did not survive reload"
                );
                println!("[bin-review] inventory-reloaded pack={} extra_slot_locked=true", inventory.pack.len());
                self.done = true;
                println!("[bin-review] PASS");
            }
        }
        Ok(())
    }
}

fn click(input: &mut Input, sneak: bool) {
    input.place_pressed = true;
    input.place_block = true;
    input.sneak = sneak;
}

fn check(
    world: &World,
    expected_bin: u32,
    expected_hand: u32,
    expected_chest: u32,
    expected_eject: bool,
    step: &str,
) -> Result<()> {
    let node = world.factory.nodes.get(&BIN).context("Missing bin")?;
    ensure!(
        world.get(BIN) == Kind::Storage.block() && world.get(CHEST) == BlockId::Chest,
        "{step}: bin or chest block missing from the world"
    );
    ensure!(
        bin::is_bin(node) && node.upgrade == 0 && node.facing == IVec3::Z,
        "{step}: Basic Bin identity or facing changed"
    );
    let count = |slot: Option<ItemStack>| -> Result<u32> {
        match slot {
            None => Ok(0),
            Some(stack) => {
                ensure!(stack.item == ITEM, "{step}: unexpected {:?}", stack.item);
                Ok(stack.count)
            }
        }
    };
    let bin = count(node.bin_stock)?;
    let hand = count(world.inventory.hotbar[SLOT])?;
    let chest = world
        .block_data
        .chest(CHEST)
        .into_iter()
        .try_fold(0, |total, slot| count(slot).map(|n| total + n))?;
    let eject = bin::ejecting(node);
    println!("[bin-review] {step} bin={bin} hand={hand} chest={chest} auto_eject={eject}");
    ensure!(
        (bin, hand, chest, eject) == (expected_bin, expected_hand, expected_chest, expected_eject),
        "{step}: expected bin={expected_bin} hand={expected_hand} chest={expected_chest} auto_eject={expected_eject}"
    );
    ensure!(
        bin + hand + chest == STOCK,
        "{step}: stock was not conserved"
    );
    ensure!(
        world.inventory.count_item(ITEM) == hand,
        "{step}: unexpected pack stock"
    );
    Ok(())
}
