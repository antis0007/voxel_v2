//! Bind a held wand in place. The item ID, seed and spell slots stay with it.
use super::{wand_items, wands};
use crate::world::{BlockId, World, inventory::Item, progression::study};
use glam::IVec3;
use std::sync::LazyLock;

/// One grimoire binding. Rows live in `assets/enchantments.ron`; every reader
/// (stats, upkeep, the wand board, the guide) goes through [`binding`].
#[derive(serde::Deserialize)]
pub(crate) struct Binding {
    /// Loadout mode stored in saves.
    pub mode: u32,
    #[serde(default)]
    pub min_level: u32,
    pub name: String,
    pub grimoire: String,
    pub effect: String,
    pub mana_capacity: f32,
    pub upkeep: f32,
    /// Stored-mana fluid points the binding holds; 0 = none.
    #[serde(default)]
    pub mana: u32,
}

#[derive(serde::Deserialize)]
pub(crate) struct Table {
    /// Fluid points per experience level; 0 = off.
    #[serde(default)]
    pub mana_per_xp: u32,
    /// Percent of a binding's mana lost when it is stripped.
    #[serde(default)]
    pub unbind_loss_pct: u32,
    pub xp: u32,
    pub crystals: u32,
    crystal_resource: u8,
    #[serde(default = "default_max_level")]
    pub max_level: u32,
    #[serde(default = "default_shelves")]
    pub shelves_for_max: u32,
    pub bindings: Vec<Binding>,
}

fn default_max_level() -> u32 { 30 }
fn default_shelves() -> u32 { 15 }

impl Table {
    /// Crystals one binding costs: the base cost plus one per ten levels required.
    pub(crate) fn cost(&self, binding: &Binding) -> u32 {
        self.crystals + binding.min_level / 10
    }
    /// Fluid points paid out when a binding is stripped (loss applied).
    #[allow(dead_code)]
    pub(crate) fn unbind_payout(&self, binding: &Binding) -> u32 {
        binding.mana - binding.mana * self.unbind_loss_pct.min(100) / 100
    }
    pub(crate) fn crystal(&self) -> Item {
        Item::Resource(self.crystal_resource)
    }
}

pub(crate) static TABLE: LazyLock<Table> = LazyLock::new(|| {
    let table: Table = ron::from_str(include_str!("../../../../../assets/enchantments.ron"))
        .unwrap_or_else(|error| panic!("assets/enchantments.ron: {error}"));
    for (i, row) in table.bindings.iter().enumerate() {
        assert!(wands::is_grimoire(row.mode), "assets/enchantments.ron: mode {} is not a grimoire mode", row.mode);
        assert!(table.bindings[..i].iter().all(|other| other.mode != row.mode), "assets/enchantments.ron: duplicate mode {}", row.mode);
        assert!(row.mana_capacity > 0.0 && row.upkeep > 0.0, "assets/enchantments.ron: {} multipliers must be positive", row.name);
    }
    table
});

/// Table level from bookcases in the ring two blocks out (y 0..=1), capped.
pub(crate) fn table_level(world: &World, station: IVec3) -> u32 {
    let mut shelves = 0u32;
    for dx in -2..=2i32 {
        for dz in -2..=2i32 {
            if dx.abs().max(dz.abs()) != 2 { continue; }
            for dy in 0..=1 {
                if world.get(station + IVec3::new(dx, dy, dz)) == BlockId::Bookcase { shelves += 1; }
            }
        }
    }
    let t = &*TABLE;
    (shelves.min(t.shelves_for_max) * t.max_level / t.shelves_for_max.max(1)).min(t.max_level)
}

/// The binding a loadout mode carries, if any.
pub(crate) fn binding(mode: u32) -> Option<&'static Binding> {
    TABLE.bindings.iter().find(|row| row.mode == mode)
}

/// A wand stat after its binding, resolved by the shared modifier evaluator
/// that tool modifiers use, so bindings stack by the same rule.
pub(crate) fn binding_stat(mode: u32, stat: &str, base: f32) -> f32 {
    let Some(row) = binding(mode) else { return base };
    let effects = [
        engine_core::modifiers::Effect { stat: "mana_capacity".into(), add: 0.0, multiply: row.mana_capacity },
        engine_core::modifiers::Effect { stat: "upkeep".into(), add: 0.0, multiply: row.upkeep },
    ];
    engine_core::modifiers::evaluate(stat, base, effects.iter())
}

pub(crate) fn held(world: &World) -> Option<(usize, u16, wand_items::WandRecord)> {
    let slot = world.adventure.hand_slot;
    let Item::Wand { id, .. } = world.inventory.hotbar.get(slot)?.as_ref()?.item else {
        return None;
    };
    let record = *world.adventure.wand_record(id)?;
    (record.tier == 3).then_some((slot, id, record))
}

/// Read-only dev-engine view of the table at `station` for loadout `mode`.
pub(crate) fn probe(world: &World, station: IVec3, mode: u32, bound: Option<bool>) -> serde_json::Value {
    let table = &*TABLE;
    let row = binding(mode);
    let held_mode = held(world).map(|(_, _, r)| r.loadout.mode);
    serde_json::json!({
        "is_table": world.get(station) == BlockId::EnchantingTable,
        "table_level": table_level(world, station),
        "binding": row.map(|r| r.name.clone()),
        "min_level": row.map(|r| r.min_level),
        "crystal_cost": row.map(|r| table.cost(r)),
        "xp_cost": table.xp,
        "payout_xp": row.map(|r| table.unbind_payout(r) / table.mana_per_xp.max(1)),
        "bound": bound,
        "xp": world.progression.xp,
        "held_mode": held_mode,
    })
}

pub(crate) fn bind(world: &mut World, station: IVec3, mode: u32) -> bool {
    if !study::available(world) || world.adventure.health <= 0.0
        || world.get(station) != BlockId::EnchantingTable || binding(mode).is_none()
    {
        return false;
    }
    let Some(row) = binding(mode) else { return false };
    if table_level(world, station) < row.min_level {
        return false;
    }
    let Some((slot, id, mut record)) = held(world) else { return false };
    if world.adventure.active_wand == Some(id) {
        record.loadout = world.adventure.loadout;
    }
    let table = &*TABLE;
    if record.loadout.mode == mode || world.progression.xp < table.xp
        || !world.inventory.remove_item(table.crystal(), table.cost(row))
    {
        return false;
    }
    world.progression.xp -= table.xp;
    // Stripping the old binding returns its stored mana as xp, minus the loss.
    if let Some(old) = binding(record.loadout.mode) {
        world.progression.xp += table.unbind_payout(old) / table.mana_per_xp.max(1);
    }
    record.loadout.mode = mode;
    world.adventure.wand_bank[id as usize] = record;
    world.adventure.spell_log.add(super::fieldcraft::SALVAGE);
    if world.adventure.active_wand == Some(id) {
        world.adventure.loadout.mode = mode;
        world.adventure.mana = world.adventure.mana.min(world.adventure.max_mana());
        world.adventure.cancel_cast_input();
    }
    if let Some(stack) = &mut world.inventory.hotbar[slot] {
        stack.item = Item::Wand { id, look: wand_items::look(&record) };
    }
    world.sync_from_inventory();
    true
}

/// Strip the held wand's binding at the table: stored mana returns as xp
/// (minus the loss); the crystals are consumed. The wand reverts to mode 0.
pub(crate) fn strip(world: &mut World, station: IVec3) -> bool {
    if world.adventure.health <= 0.0 || world.get(station) != BlockId::EnchantingTable {
        return false;
    }
    let Some((slot, id, mut record)) = held(world) else { return false };
    if world.adventure.active_wand == Some(id) {
        record.loadout = world.adventure.loadout;
    }
    let Some(old) = binding(record.loadout.mode) else { return false };
    let table = &*TABLE;
    world.progression.xp += table.unbind_payout(old) / table.mana_per_xp.max(1);
    record.loadout.mode = 0;
    world.adventure.wand_bank[id as usize] = record;
    if world.adventure.active_wand == Some(id) {
        world.adventure.loadout.mode = 0;
        world.adventure.mana = world.adventure.mana.min(world.adventure.max_mana());
        world.adventure.cancel_cast_input();
    }
    if let Some(stack) = &mut world.inventory.hotbar[slot] {
        stack.item = Item::Wand { id, look: wand_items::look(&record) };
    }
    world.sync_from_inventory();
    true
}

/// Parse and check the table now; called once at startup.
pub fn validate() {
    LazyLock::force(&TABLE);
}
