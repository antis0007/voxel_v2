//! Body implants: zoned accessory slots whose item keeps a status effect active while carried
//! charged batteries pay its upkeep. Rows live in `assets/implants.ron`; nothing is hidden, the
//! slot hover shows the effect, its upkeep and whether it is powered.
use super::World;
use super::inventory::{EQUIP_SLOTS, Item, SlotAddr};
use super::progression::Kind;

const SOURCE: &str = include_str!("../../../../assets/implants.ron");
/// Upkeep is paid once per second of fixed-step time.
const PAY_SECONDS: f32 = 1.0;
/// The granted effect outlasts one payment so it never flickers between steps.
const EFFECT_SECONDS: f32 = 2.0;

#[derive(serde::Deserialize)]
pub struct Row {
    pub item: (u32, u32),
    pub zone: String,
    pub effect: Kind,
    pub level: u8,
    pub upkeep: u32,
}

#[derive(serde::Deserialize, Default)]
pub struct Table {
    pub zones: Vec<(String, String)>,
    pub implants: Vec<Row>,
}

pub fn table() -> &'static Table {
    static TABLE: std::sync::OnceLock<Table> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        ron::from_str(SOURCE).unwrap_or_else(|e| {
            eprintln!("[implants] assets/implants.ron refused: {e}");
            Table::default()
        })
    })
}

/// Items a zone accepts, in table order.
pub fn zone_items(zone: &str) -> Vec<Item> {
    table()
        .implants
        .iter()
        .filter(|r| r.zone == zone)
        .filter_map(|r| Item::decode_u32(r.item.0, r.item.1).ok())
        .collect()
}

/// The row for an item fitted in `zone`, if it is an implant there.
pub fn row(zone: &str, item: Item) -> Option<&'static Row> {
    table().implants.iter().find(|r| r.zone == zone && r.item == item.encode_u32())
}

/// Runtime implant state; never saved, so a reload starts a fresh payment.
#[derive(Clone, Debug, Default)]
pub struct Upkeep {
    clock: f32,
    /// Whether the last payment covered every fitted implant.
    pub powered: bool,
    /// FE per second the fitted implants draw.
    pub draw: u32,
}

/// Fitted implant rows with their accessory slot index.
pub fn fitted(world: &World) -> Vec<(usize, &'static Row)> {
    super::inventory::accessory_slots()
        .enumerate()
        .filter_map(|(k, def)| {
            let stack = world.inventory.slot(SlotAddr::Equipment(EQUIP_SLOTS + k))?;
            Some((k, row(def.id(), stack.item)?))
        })
        .collect()
}

/// Display-only copy of the last step's state for the inventory screen, which has no world.
/// 0 = off in world rules, 1 = unpowered, 2 = powered.
static SHOWN: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(1);
static SHOWN_DRAW: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn publish(world: &World) {
    use std::sync::atomic::Ordering::Relaxed;
    let state = if !world.rules.systems.enabled("implants") { 0 } else if world.progression.implants.powered { 2 } else { 1 };
    SHOWN.store(state, Relaxed);
    SHOWN_DRAW.store(world.progression.implants.draw, Relaxed);
}

/// Charge carried in portable batteries, in FE.
pub fn carried_charge(world: &World) -> u64 {
    battery_charge(&world.inventory)
}

fn battery_charge(inv: &super::inventory::SurvivalInventory) -> u64 {
    inv.pack.iter().chain(inv.hotbar.iter()).chain(std::iter::once(&inv.offhand)).flatten()
        .filter_map(|s| match s.item {
            Item::PowerKit(k) if k.kind == super::factory::Kind::Battery => Some(u64::from(k.energy)),
            _ => None,
        })
        .sum()
}

/// Takes `amount` FE from carried batteries only if they hold all of it.
fn pay(world: &mut World, mut amount: u32) -> bool {
    if carried_charge(world) < u64::from(amount) {
        return false;
    }
    let inv = &mut world.inventory;
    for stack in inv.pack.iter_mut().chain(inv.hotbar.iter_mut())
        .chain(std::iter::once(&mut inv.offhand)).flatten()
    {
        if amount == 0 {
            break;
        }
        if let Item::PowerKit(mut kit) = stack.item
            && kit.kind == super::factory::Kind::Battery
        {
            let take = kit.energy.min(amount);
            kit.energy -= take;
            amount -= take;
            stack.item = Item::PowerKit(kit);
        }
    }
    world.sync_from_inventory();
    true
}

/// Fixed-step tick: pays upkeep each second and refreshes the implants' effects while powered.
pub fn step(world: &mut World, dt: f32) {
    tick(world, dt);
    publish(world);
}

fn tick(world: &mut World, dt: f32) {
    let rows = fitted(world);
    let draw: u32 = rows.iter().map(|(_, r)| r.upkeep).sum();
    world.progression.implants.draw = draw;
    if rows.is_empty() || !world.rules.systems.enabled("implants") || world.adventure.health <= 0.0 {
        world.progression.implants.powered = false;
        world.progression.implants.clock = 0.0;
        return;
    }
    world.progression.implants.clock -= dt;
    if world.progression.implants.clock > 0.0 {
        return;
    }
    world.progression.implants.clock += PAY_SECONDS;
    let free = world.adventure.creative || world.rules.mode.creative_tools();
    let powered = free || pay(world, draw);
    world.progression.implants.powered = powered;
    if powered {
        for (_, r) in rows {
            world.progression.effects.add(r.effect, EFFECT_SECONDS, r.level);
        }
    }
}

/// Hover text for an implant slot: the zone, what is fitted, its upkeep and power state.
pub fn slot_hint(inv: &super::inventory::SurvivalInventory, k: usize) -> Option<String> {
    use std::sync::atomic::Ordering::Relaxed;
    let def = super::inventory::accessory_slot(k)?;
    let label = def.label();
    let Some(stack) = inv.slot(SlotAddr::Equipment(EQUIP_SLOTS + k)) else {
        let options: Vec<&str> = zone_items(def.id()).iter().map(|i| i.name()).collect();
        return Some(if options.is_empty() { label.into() } else { format!("{label}\nFits: {}", options.join(", ")) });
    };
    let Some(r) = row(def.id(), stack.item) else { return Some(label.into()) };
    let state = match SHOWN.load(Relaxed) {
        0 => "Off in world rules",
        2 => "Powered",
        _ => "Unpowered: carry a charged battery",
    };
    Some(format!(
        "{label}\n{} {}: {} FE/s\nTotal draw {} FE/s, carried {} FE\n{state}",
        r.effect.name(), r.level, r.upkeep, SHOWN_DRAW.load(Relaxed), battery_charge(inv)
    ))
}
