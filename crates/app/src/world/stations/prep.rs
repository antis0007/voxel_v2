//! Prep station: a cutting board and a pot over the shared cooking rows in `assets/prep.ron`.
//! The yield of one input depends on the tool held on the board and whether the pot is heated.
use crate::world::World;
use crate::world::inventory::{Item, ItemStack, SlotAddr};
use std::sync::LazyLock;

const PREP_RON: &str = include_str!("../../../../../assets/prep.ron");

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Prep {
    pub input: Item,
    /// Tools that qualify for this row; empty needs no tool.
    #[serde(default)]
    pub tools: Vec<Item>,
    pub heat: bool,
    pub output: Item,
    pub count: u32,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PrepTable {
    pub rows: Vec<Prep>,
}

/// Compiled in; a parse failure leaves the station inert.
pub static PREP: LazyLock<PrepTable> = LazyLock::new(|| {
    ron::from_str(PREP_RON).unwrap_or_else(|error| {
        eprintln!("[stations] assets/prep.ron: {error}");
        PrepTable::default()
    })
});

/// The row that applies to `input` with `tool` on the board and the pot `heated` or not.
/// A tool that matches no tool row falls back to the no-tool row.
pub fn resolve(input: Item, tool: Option<Item>, heated: bool) -> Option<&'static Prep> {
    PREP.rows.iter().find(|row| {
        row.input == input
            && row.heat == heated
            && (row.tools.is_empty() || tool.is_some_and(|t| row.tools.contains(&t)))
    })
}

/// A smelter on any face of the station counts as heating the pot.
pub fn heat_nearby(world: &World, p: glam::IVec3) -> bool {
    use crate::world::BlockId;
    [glam::IVec3::X, glam::IVec3::NEG_X, glam::IVec3::Y, glam::IVec3::NEG_Y, glam::IVec3::Z, glam::IVec3::NEG_Z]
        .into_iter()
        .any(|d| world.get(p + d) == BlockId::Smelter)
}

/// Yield for one unit of the stack at `input`, using the tool at `tool` if any.
pub fn preview(world: &World, input: SlotAddr, tool: Option<SlotAddr>, heated: bool) -> Option<ItemStack> {
    if !world.rules.systems.enabled("cooking") {
        return None;
    }
    let item = world.inventory.slot(input)?.item;
    let tool = tool.and_then(|addr| world.inventory.slot(addr)).map(|s| s.item);
    resolve(item, tool, heated).map(|row| ItemStack::new(row.output, row.count))
}

/// Prepares one unit from `input`; the tool is kept. Returns false and changes nothing
/// when no row applies or the output does not fit.
pub fn use_prep(world: &mut World, input: SlotAddr, tool: Option<SlotAddr>, heated: bool) -> bool {
    try_prep(world, input, tool, heated).is_ok()
}

/// Why a preparation did not happen; the input is untouched in every case.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrepBlock {
    Disabled,
    MissingInput,
    NeedsHeat,
    NoRecipe,
    OutputFull,
}

impl PrepBlock {
    pub fn message(self) -> &'static str {
        match self {
            Self::Disabled => "Cooking is off",
            Self::MissingInput => "Nothing to prepare",
            Self::NeedsHeat => "Needs heat",
            Self::NoRecipe => "No recipe for this input",
            Self::OutputFull => "Output is full",
        }
    }
}

/// As `use_prep`, returning the blocking cause on failure.
pub fn try_prep(world: &mut World, input: SlotAddr, tool: Option<SlotAddr>, heated: bool) -> Result<(), PrepBlock> {
    if !world.rules.systems.enabled("cooking") {
        return Err(PrepBlock::Disabled);
    }
    if tool == Some(input) {
        return Err(PrepBlock::MissingInput);
    }
    let item = world.inventory.slot(input).ok_or(PrepBlock::MissingInput)?.item;
    let tool_item = tool.and_then(|addr| world.inventory.slot(addr)).map(|s| s.item);
    let Some(row) = resolve(item, tool_item, heated) else {
        let needs_heat = !heated && resolve(item, tool_item, true).is_some();
        return Err(if needs_heat { PrepBlock::NeedsHeat } else { PrepBlock::NoRecipe });
    };
    let row_tools_empty = row.tools.is_empty();
    let out = ItemStack::new(row.output, row.count);
    super::take(world, input, 1);
    let (output, count) = (out.item, out.count);
    let (_, left) = world.inventory.try_insert(out);
    if left > 0 {
        let _ = world.inventory.remove_item(output, count - left);
        let _ = world.inventory.try_insert(ItemStack::new(item, 1));
        world.sync_from_inventory();
        return Err(PrepBlock::OutputFull);
    }
    world.sync_from_inventory();
    // A row that needs a tool wears the tool by one use.
    if !row_tools_empty
        && let Some(slot) = tool.and_then(crate::world::progression::wear::Slot::of_addr)
    {
        crate::world::progression::spend(world, slot, 1);
    }
    Ok(())
}
