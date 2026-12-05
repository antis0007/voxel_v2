//! Player progression: item wear, experience, hunger saturation and status effects.
//! Persists in `sidecar::FILE` beside the world, not in the save body.
pub mod check;
pub mod effects;
pub mod perks;
pub mod sidecar;
pub mod thresholds;
pub(crate) mod study;
pub mod table;
#[cfg(test)]
mod tests;
pub mod wear;
pub mod xp;

use super::World;
use super::inventory::{FoodKind, Item};
use crate::audio::{Cue, Event};
pub use effects::{Effects, Kind};
pub use wear::{Slot, Wear};

pub(crate) const MAX_PICKUP_RECEIPTS: usize = 128;

#[derive(Clone, Debug, Default)]
pub struct State {
    /// Stable item kind and payload mapped to the first walk-over insertion quantity.
    pub(crate) pickup_receipts: std::collections::BTreeMap<(u32, u32), u32>,
    /// Total experience points; the level is derived from it.
    pub xp: u32,
    /// Permanent field records travel with the actor, including across realms.
    pub lore: u32,
    pub(crate) lessons: u8,
    pub(crate) horticulture: bool,
    /// Unlocked perk rows of `assets/constellations.ron`, one bit per row.
    pub perks: u32,
    /// Hidden hunger buffer drained before hunger, never above hunger.
    pub saturation: f32,
    pub effects: Effects,
    pub wear: Wear,
    /// Kill XP queued while the adventure is detached from the world; granted in `step`.
    pub pending_xp: u32,
    /// Health and strike timer after the previous step, to detect hits taken and landed.
    last_health: Option<f32>,
    last_hit: f32,
    was_dead: bool,
    /// Seconds toward the next Self-repair point; runtime only.
    regrow: f32,
    /// Implant upkeep clock and power state; runtime only.
    pub implants: super::implants::Upkeep,
}

/// Seconds between Self-repair ticks.
pub(crate) const REGROW_SECONDS: f32 = 10.0;
pub(crate) const REGROW_BIOMASS_PER_POINT: u32 = 1;

/// Living parts repair owned, unbroken assemblies using carried Fungal biomass.
fn regrow_living_tools(world: &mut World) {
    let biomass = super::farming::sapling::BIOMASS;
    let available = world.inventory.count_item_with_transient(biomass, false);
    let mut remaining = available;
    for (id, tool) in world.adventure.tool_bank.iter_mut().enumerate() {
        if remaining < REGROW_BIOMASS_PER_POINT {
            break;
        }
        if tool.is_broken() || !super::tool_workshop::owns(&world.inventory, id as u16) {
            continue;
        }
        let stacks: u32 = tool.traits().unwrap_or_default().iter()
            .filter(|t| t.effect == engine_tools::TraitEffect::SelfRepair)
            .map(|t| u32::from(t.stacks)).sum();
        if stacks == 0 {
            continue;
        }
        if let Ok(stats) = tool.stats() {
            let missing = stats.durability.saturating_sub(tool.durability_left);
            let restored = stacks.min(missing).min(remaining / REGROW_BIOMASS_PER_POINT);
            let cost = restored * REGROW_BIOMASS_PER_POINT;
            if cost > 0 && world.inventory.remove_item(biomass, cost) {
                tool.durability_left += restored;
                remaining -= cost;
            }
        }
    }
    if remaining < available {
        world.sync_from_inventory();
    }
}

/// HUD snapshot published to the UI each frame.
#[derive(Clone, Debug, Default)]
pub struct View {
    pub level: u32,
    pub progress: f32,
    pub effects: Vec<effects::Active>,
    /// Remaining and maximum durability for every durable stack.
    pub durability: Vec<(Slot, u32, u32)>,
}

impl State {
    pub fn level(&self) -> u32 {
        xp::level_of(self.xp).0
    }

    /// Takes `amount` of hunger drain out of saturation first and returns what reaches hunger.
    pub fn absorb_drain(&mut self, amount: f32) -> f32 {
        let amount = amount.max(0.0) * if study::Lesson::Wayfaring.learned(self.lessons, self.horticulture) { 0.85 } else { 1.0 };
        let amount = amount * (1.0 - perks::total_pct(self.perks, |p| p.drain_pct).min(90) as f32 / 100.0);
        let from_saturation = amount.min(self.saturation);
        self.saturation -= from_saturation;
        amount - from_saturation
    }

    /// Adds the food's saturation (capped by `hunger`) and its effects.
    pub fn eat(&mut self, food: FoodKind, hunger: f32) {
        let Some(row) = super::inventory::food::get(food) else { return };
        let bonus = if !food.is_potion() && study::Lesson::Provisioning.learned(self.lessons, self.horticulture) { 1.25 } else { 1.0 };
        self.saturation = (self.saturation + row.saturation * bonus).min(hunger).max(0.0);
        for grant in &row.effects {
            self.effects.add(grant.kind, grant.seconds, grant.level);
        }
    }

    /// Death loses all XP unless the world keeps inventories; effects and saturation always end.
    pub fn on_death(&mut self, keep_inventory: bool) {
        if !keep_inventory {
            self.xp = 0;
        }
        self.effects.clear();
        self.saturation = 0.0;
    }

    pub fn view(&self, inv: &super::inventory::SurvivalInventory) -> View {
        let (level, _) = xp::level_of(self.xp);
        let durability = [Slot::Offhand, Slot::Cursor]
            .into_iter()
            .chain((0..super::inventory::HOTBAR_SLOTS as u8).map(Slot::Hotbar))
            .chain((0..inv.pack.len() as u8).map(Slot::Pack))
            .chain((0..super::inventory::EQUIP_SLOTS as u8).map(Slot::Equipment))
            .filter_map(|s| self.wear.durability(inv, s).map(|(left, max)| (s, left, max)))
            .collect();
        View { level, progress: xp::progress(self.xp), effects: self.effects.list.clone(), durability }
    }
}

fn cue(world: &mut World, cue: Cue, gain: f32) {
    if world.adventure.sounds.len() < 32 {
        world.adventure.sounds.push(Event { cue, pos: None, gain, pitch: 1.0 });
    }
}

/// Adds experience and plays the level cue on each level gained.
pub fn grant_xp(world: &mut World, amount: u32) {
    if amount == 0 || world.adventure.creative || world.rules.mode.creative_tools() {
        return;
    }
    let before = world.progression.level();
    let bonus = perks::total_pct(world.progression.perks, |p| p.xp_pct);
    let amount = amount.saturating_add((u64::from(amount) * u64::from(bonus) / 100) as u32);
    world.progression.xp = world.progression.xp.saturating_add(amount);
    if world.progression.level() > before {
        cue(world, Cue::Treasure, 0.6);
    }
}

/// Wears the stack in `slot`; announces and removes it when it breaks.
pub fn spend(world: &mut World, slot: Slot, amount: u32) {
    if world.adventure.creative || world.rules.mode.creative_tools() {
        return;
    }
    if let Slot::Hotbar(i)=slot {
        if let Some(item @ Item::Assembled{id,..})=world.inventory.hotbar.get(i as usize).copied().flatten().map(|s|s.item) {
            let mut reached = None;
            if let Some(tool)=world.adventure.tool_bank.get_mut(id as usize) {
                if !tool.is_broken() {
                    tool.wear(amount);
                    if tool.gain_xp(amount) > 0 { reached = Some(tool.level); }
                    // Mending: deterministic 1-in-4 step restores `rank` durability, capped at max.
                    let mend = engine_tools::modifiers::stat(tool, "auto_repair", 0.0).clamp(0.0, 8.0) as u32;
                    if mend > 0 && !tool.is_broken() && tool.xp % 4 == 0 && world.rules.systems.enabled("forging") {
                        if let Ok(s) = tool.stats() {
                            tool.durability_left = tool.durability_left.saturating_add(mend).min(s.durability);
                        }
                    }
                }
            }
            if let Some(level) = reached {
                cue(world, Cue::Treasure, 0.5);
                world.expedition.say(format!("{} Level {} · Modifier Slot Unlocked", item.name(), level));
            }
            return;
        }
    }
    if let Some(item) = world.progression.wear.spend(&mut world.inventory, slot, amount) {
        broke(world, item);
        if let Slot::Hotbar(i) = slot
            && world.inventory.refill_hotbar(i as usize, item) {
            // The replacement keeps its own wear; rebind its entry to the hotbar slot.
            world.progression.wear.reconcile(&world.inventory);
            world.sync_from_inventory();
        }
    }
}

fn broke(world: &mut World, item: Item) {
    cue(world, Cue::Shatter, 0.8);
    world.expedition.say(format!("{} Broken", item.name()));
}

/// Survival block break: wears the held tool and grants the block's mining XP.
pub fn on_harvest(world: &mut World, block: super::BlockId) {
    let hand = world.adventure.hand_slot as u8;
    spend(world, Slot::Hotbar(hand), 1);
    let base = table::mined_xp(block);
    let bonus = u32::from(base > 0 && study::Lesson::Prospecting.learned(world.progression.lessons, world.progression.horticulture));
    grant_xp(world, base.saturating_add(bonus));
}

/// Per fixed step, after the adventure update: wear from hits, death loss, effect ticks.
pub fn step(world: &mut World, dt: f32) {
    let pending = std::mem::take(&mut world.progression.pending_xp);
    grant_xp(world, pending);
    let p = &mut world.progression;
    p.wear.reconcile(&world.inventory);
    let dead = world.adventure.health <= 0.0;
    if dead && !p.was_dead {
        p.on_death(world.rules.keep_inventory);
    }
    p.was_dead = dead;
    let health = world.adventure.health;
    let taken = p.last_health.map_or(0.0, |last| last - health);
    let struck = world.adventure.hit > p.last_hit;
    p.last_hit = world.adventure.hit;
    if !dead && struck {
        let hand = world.adventure.hand_slot as u8;
        spend(world, Slot::Hotbar(hand), 1);
    }
    if !dead && taken > 0.5 {
        // One point per piece for every 20 health lost, at least one.
        let amount = ((taken / 20.0).floor() as u32).max(1);
        for i in 0..super::inventory::EQUIP_SLOTS as u8 {
            spend(world, Slot::Equipment(i), amount);
        }
    }
    super::implants::step(world, dt);
    let p = &mut world.progression;
    for (kind, seconds, level) in world.adventure.pending_effects.drain(..) {
        if !dead {
            p.effects.add(kind, seconds, level);
        }
    }
    if !dead {
        let delta = p.effects.tick(dt, world.adventure.health);
        if delta != 0.0 && !world.adventure.creative && !world.rules.mode.creative_tools() {
            let max = world.adventure.max_health();
            world.adventure.health = (world.adventure.health + delta).clamp(0.0, max.max(world.adventure.health));
        }
    }
    p.saturation = p.saturation.min(world.adventure.hunger).max(0.0);
    world.adventure.resist_level = p.effects.level(Kind::Resistance);
    world.adventure.absorption = world.adventure.absorption.clamp(0.0, p.effects.absorption_cap());
    p.last_health = Some(world.adventure.health);
    p.regrow += dt;
    if p.regrow >= REGROW_SECONDS {
        p.regrow -= REGROW_SECONDS;
        if !dead && world.rules.systems.enabled("forging") {
            regrow_living_tools(world);
        }
    }
}

/// Absorption fills to its cap when the effect is gained, not while it lasts.
pub fn fill_absorption(world: &mut World) {
    let cap = world.progression.effects.absorption_cap();
    world.adventure.absorption = world.adventure.absorption.max(cap);
}
