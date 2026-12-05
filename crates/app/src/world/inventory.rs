//! Persistent survival inventory: item stacks with stack limits, 9-slot hotbar,
//! Expandable backpack, 4 equipment slots, hand crafting, and lossless transfers.
use super::{BlockId, expedition, factory};
mod crafting;
mod selected_crafting;
#[cfg(test)]
mod selected_crafting_tests;
pub mod datapack;
mod descriptions;
pub mod food;
pub mod resources;
pub mod sorting;
pub mod stacks;
#[cfg(test)]
mod qol_tests;
#[cfg(test)]
mod recipe_selection_tests;
pub use crafting::{CraftBlocker, CraftOutput};
pub use selected_crafting::MAX_SELECTED_BATCHES;
#[cfg(feature = "multiplayer")]
pub use selected_crafting::selected_recipe_key;

pub const HOTBAR_SLOTS: usize = 9;
/// Stable saved weapon IDs; new weapons append without renumbering existing gear.
pub const INFERNO_BLADE: u8 = 6;
pub const STORMGLASS_SABRE: u8 = 7;
pub const VENOMTHORN: u8 = 8;
pub const LAST_WEAPON: u8 = VENOMTHORN;
pub const PACK_SLOTS: usize = 27;
pub const PACK_ROW: usize = 9;
pub const MAX_PACK_SLOTS: usize = PACK_SLOTS + 3 * PACK_ROW;
pub const PACK_AUGMENT_COST: [(Item, u32); 2] = [(Item::Resource(4), 8), (Item::Resource(6), 4)];
const _: () = assert!(MAX_PACK_SLOTS + HOTBAR_SLOTS <= u64::BITS as usize);
pub const EQUIP_SLOTS: usize = 4;
/// The crafting grid is 3 × 3. Away from a workbench only the top-left 2 × 2
/// (slots 0, 1, 3, 4) is usable, as in Minecraft's inventory.
pub const CRAFT_SLOTS: usize = 9;
pub const HAND_GRID: [usize; 4] = [0, 1, 3, 4];

/// Base melee damage, shared by combat and item stats before modifiers.
pub fn weapon_damage(tier: u32) -> f32 {
    match tier {
        1 => 22.0,
        2 => 32.0,
        3 => 38.0,
        4 => 28.0,
        5 => 44.0,
        6 => 32.0,
        7 => 27.0,
        8 => 26.0,
        _ => 14.0,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum EquipSlot {
    Head = 0,
    Chest = 1,
    Legs = 2,
    Feet = 3,
}

/// A slot in the equipment reference schema, in display order.
pub struct EquipmentSlotDefinition {
    id: String,
    label: String,
    rule: EquipmentSlotRule,
}

/// Eligibility is separate from storage and item creation.
pub enum EquipmentSlotRule {
    Armor(EquipSlot),
    Accessory(Vec<Item>),
}

impl EquipmentSlotDefinition {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn rule(&self) -> &EquipmentSlotRule {
        &self.rule
    }

    pub fn accepts(&self, item: Item) -> bool {
        match &self.rule {
            EquipmentSlotRule::Armor(slot) => item.equip_slot() == Some(*slot),
            EquipmentSlotRule::Accessory(items) => items.contains(&item),
        }
    }
}

static EQUIPMENT_SLOT_SCHEMA: std::sync::OnceLock<Vec<EquipmentSlotDefinition>> =
    std::sync::OnceLock::new();

const BUILTIN_EQUIPMENT_SLOTS: [(&str, EquipSlot); EQUIP_SLOTS] = [
    ("head", EquipSlot::Head),
    ("chest", EquipSlot::Chest),
    ("legs", EquipSlot::Legs),
    ("feet", EquipSlot::Feet),
];

/// Configured slots in display order. IDs are independent of that order.
/// Reading this schema does not touch any inventory.
pub fn equipment_slot_schema() -> &'static [EquipmentSlotDefinition] {
    EQUIPMENT_SLOT_SCHEMA.get_or_init(|| {
        BUILTIN_EQUIPMENT_SLOTS
            .into_iter()
            .map(|(id, slot)| EquipmentSlotDefinition {
                id: id.into(),
                label: slot.label().into(),
                rule: EquipmentSlotRule::Armor(slot),
            })
            // Without a datapack schema, each implant zone is one accessory slot.
            .chain(super::implants::table().zones.iter().take(MAX_ACCESSORY_SLOTS).filter_map(
                |(id, label)| {
                    let items = super::implants::zone_items(id);
                    (!items.is_empty()).then(|| EquipmentSlotDefinition {
                        id: id.clone(),
                        label: label.clone(),
                        rule: EquipmentSlotRule::Accessory(items),
                    })
                },
            ))
            .collect()
    })
}

/// The screen has room for this many accessory slots beside the figure.
pub const MAX_ACCESSORY_SLOTS: usize = 2;

/// Accessory definitions in display order; `SlotAddr::Equipment(EQUIP_SLOTS + k)` is the k-th.
pub fn accessory_slots() -> impl Iterator<Item = &'static EquipmentSlotDefinition> {
    equipment_slot_schema()
        .iter()
        .filter(|d| matches!(d.rule, EquipmentSlotRule::Accessory(_)))
}

pub fn accessory_slot(k: usize) -> Option<&'static EquipmentSlotDefinition> {
    accessory_slots().nth(k)
}

static ARMOR_OVERRIDES: std::sync::RwLock<std::collections::BTreeMap<(u32, u32), f32>> =
    std::sync::RwLock::new(std::collections::BTreeMap::new());

/// Rows are `(item_kind, item_payload, damage_reduction)`; reduction is 0.0..=0.9.
/// Items without a row keep the built-in value.
fn install_armor_values(source: &str) -> Result<usize, String> {
    let rows: Vec<(u32, u32, f32)> = ron::from_str(source).map_err(|e| e.to_string())?;
    let mut map = std::collections::BTreeMap::new();
    for (kind, payload, value) in rows {
        let item = Item::decode_u32(kind, payload).map_err(|e| e.to_string())?;
        if item.encode_u32() != (kind, payload) || !(0.0..=0.9).contains(&value) {
            return Err(format!("invalid armor row ({kind}, {payload}, {value})"));
        }
        if map.insert((kind, payload), value).is_some() {
            return Err(format!("duplicate armor row ({kind}, {payload})"));
        }
    }
    let n = map.len();
    *ARMOR_OVERRIDES.write().map_err(|e| e.to_string())? = map;
    Ok(n)
}

/// Each RON row is `(id, label, [(item_kind, item_payload), ...])`.
/// Include each built-in ID once with an empty item list to keep its armor rule.
/// Additional IDs are accessory slots and require an explicit item list.
fn install_equipment_slot_schema(source: &str) -> Result<(), String> {
    type Row = (String, String, Vec<(u32, u32)>);
    let rows: Vec<Row> = ron::from_str(source).map_err(|err| err.to_string())?;
    let mut ids = std::collections::HashSet::new();
    let mut schema = Vec::with_capacity(rows.len());
    for (id, label, items) in rows {
        if id.is_empty()
            || !id.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
            || !ids.insert(id.clone())
            || label.trim().is_empty()
        {
            return Err(format!("invalid or duplicate equipment slot {id:?}"));
        }
        let rule = if let Some((_, slot)) = BUILTIN_EQUIPMENT_SLOTS
            .into_iter()
            .find(|(builtin, _)| *builtin == id.as_str())
        {
            if !items.is_empty() {
                return Err(format!("{id}: built-in armor eligibility cannot be overridden"));
            }
            EquipmentSlotRule::Armor(slot)
        } else {
            if items.is_empty() {
                return Err(format!("{id}: accessory eligibility is empty"));
            }
            let mut allowed = Vec::with_capacity(items.len());
            for (kind, payload) in items {
                let item = Item::decode_u32(kind, payload)
                    .map_err(|err| format!("{id}: {err}"))?;
                if item.encode_u32() != (kind, payload) {
                    return Err(format!("{id}: noncanonical item ID ({kind}, {payload})"));
                }
                allowed.push(item);
            }
            EquipmentSlotRule::Accessory(allowed)
        };
        schema.push(EquipmentSlotDefinition { id, label, rule });
    }
    let accessories = schema
        .iter()
        .filter(|d| matches!(d.rule, EquipmentSlotRule::Accessory(_)))
        .count();
    if accessories > MAX_ACCESSORY_SLOTS {
        return Err(format!("at most {MAX_ACCESSORY_SLOTS} accessory slots fit the screen"));
    }
    for (id, _) in BUILTIN_EQUIPMENT_SLOTS {
        if !ids.contains(id) {
            return Err(format!("missing built-in equipment slot {id}"));
        }
    }
    EQUIPMENT_SLOT_SCHEMA
        .set(schema)
        .map_err(|_| "equipment slot schema already initialized".into())
}

impl EquipSlot {
    pub const ALL: [Self; 4] = [Self::Head, Self::Chest, Self::Legs, Self::Feet];

    pub fn from_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::Head),
            1 => Some(Self::Chest),
            2 => Some(Self::Legs),
            3 => Some(Self::Feet),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Head => "Head",
            Self::Chest => "Chest",
            Self::Legs => "Legs",
            Self::Feet => "Feet",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::Head => "Head slot · Equip a Copper, Steel, or Lumen helm",
            Self::Chest => "Chest slot · Equip a Copper or Steel cuirass",
            Self::Legs => "Legs slot · Equip Copper or Steel greaves",
            Self::Feet => "Feet slot · Equip Copper or Steel boots",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum ArmorTier {
    Copper = 1,
    Steel = 2,
    Lumen = 3,
    /// Movement rigs: legs and feet only. Light armour that unlocks traversal.
    Kinetic = 4,
    Ballast = 5,
    Burner = 6,
    Induction = 7,
    Slime = 8,
    Glider = 9,
    Survey = 10,
    /// Crystal lenses that show each rune in its element's colour.
    Runesight = 11,
    Electrician = 12,
    /// Boots whose soles grip metal faces; `assets/traversal.ron` holds the grip.
    Magnetic = 13,
    /// Sealed radiation gear; `assets/isotope_decay.ron` names it as the sealed set.
    Hazmat = 14,
}

impl ArmorTier {
    pub fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            1 => Some(Self::Copper),
            2 => Some(Self::Steel),
            3 => Some(Self::Lumen),
            4 => Some(Self::Kinetic),
            5 => Some(Self::Ballast),
            6 => Some(Self::Burner),
            7 => Some(Self::Induction),
            8 => Some(Self::Slime),
            9 => Some(Self::Glider),
            10 => Some(Self::Survey),
            11 => Some(Self::Runesight),
            12 => Some(Self::Electrician),
            13 => Some(Self::Magnetic),
            14 => Some(Self::Hazmat),
            _ => None,
        }
    }
}

/// Traversal unlocked by equipped gear; read by the player controller.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mobility {
    /// Kinetic greaves: dash, air dash and the air jump.
    pub thrusters: bool,
    /// Kinetic boots: wall run, wall jump, air strafing and bunny hops.
    pub wallrun: bool,
}

impl Mobility {
    /// Everything on: creative play and movement tests.
    pub const ALL: Self = Self { thrusters: true, wallrun: true };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum FoodKind {
    FungalRation = 0,
    RoastedCap = 1,
    Trailcake = 2,
    RawMutton = 3,
    CookedMutton = 4,
    RegenerationPotion = 5,
    SpeedPotion = 6,
    StrengthPotion = 7,
    FireResistancePotion = 8,
    RawFish = 9,
    Bread = 10,
    RootStew = 11,
    CookedFish = 12,
    HarvestCake = 13,
    HealingPotion = 14,
    ResistancePotion = 15,
    LeapingPotion = 16,
    HastePotion = 17,
    VegetableStew = 18,
    BakedPotato = 19,
    FruitSalad = 20,
    PumpkinPie = 21,
    RiceBowl = 22,
    CocoaBiscuit = 23,
    Egg = 24,
    FriedEgg = 25,
    Omelet = 26,
    PotatoSoup = 27,
    ApplePie = 28,
    TomatoSoup = 29,
    CabbageSoup = 30,
    OnionSoup = 31,
    BerryJam = 32,
    BerryPie = 33,
    BerryToast = 34,
    FishStew = 35,
    MuttonStew = 36,
    Coconut = 37,
}

impl FoodKind {
    pub const ALL: [Self; 38] = [
        Self::FungalRation,
        Self::RoastedCap,
        Self::Trailcake,
        Self::RawMutton,
        Self::CookedMutton,
        Self::RegenerationPotion,
        Self::SpeedPotion,
        Self::StrengthPotion,
        Self::FireResistancePotion,
        Self::RawFish,
        Self::Bread,
        Self::RootStew,
        Self::CookedFish,
        Self::HarvestCake,
        Self::HealingPotion,
        Self::ResistancePotion,
        Self::LeapingPotion,
        Self::HastePotion,
        Self::VegetableStew,
        Self::BakedPotato,
        Self::FruitSalad,
        Self::PumpkinPie,
        Self::RiceBowl,
        Self::CocoaBiscuit,
        Self::Egg,
        Self::FriedEgg,
        Self::Omelet,
        Self::PotatoSoup,
        Self::ApplePie,
        Self::TomatoSoup,
        Self::CabbageSoup,
        Self::OnionSoup,
        Self::BerryJam,
        Self::BerryPie,
        Self::BerryToast,
        Self::FishStew,
        Self::MuttonStew,
        Self::Coconut,
    ];

    /// Drunk for its effects; restores no hunger and ignores the well-fed check.
    pub fn is_potion(self) -> bool {
        matches!(
            self,
            Self::RegenerationPotion
                | Self::SpeedPotion
                | Self::StrengthPotion
                | Self::FireResistancePotion
                | Self::HealingPotion
                | Self::ResistancePotion
                | Self::LeapingPotion
                | Self::HastePotion
        )
    }

    pub fn from_u8(raw: u8) -> Option<Self> {
        Self::ALL.get(raw as usize).copied()
    }

    pub fn name(self) -> &'static str {
        food::get(self).map_or("Food", |f| f.name.as_str())
    }

    pub fn hunger_restore(self) -> f32 {
        food::get(self).map_or(0.0, |f| f.hunger)
    }

    pub fn health_restore(self) -> f32 {
        food::get(self).map_or(0.0, |f| f.health)
    }
}

/// Self-sacrifice: converts health into altar essence units. Always leaves at
/// least `floor` health; returns `(health_after, essence_gained)`.
/// Conditions and backfire belong to the ritual owner and are not modelled.
pub fn sacrifice_health(health: f32, cost: f32, yield_units: u32, floor: f32) -> (f32, u32) {
    if !(cost > 0.0) || health - cost < floor {
        return (health, 0);
    }
    (health - cost, yield_units)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Item {
    /// Stored water in microlitres; one bucket holds one cubic metre.
    Bucket(u32),
    Block(BlockId),
    PowerKit(factory::portable::PowerKit),
    Resource(u8),
    Food(FoodKind),
    Weapon(u8),
    Armor(EquipSlot, ArmorTier),
    Tool(u8),
    Assembled { id: u16, schema: u16 },
    Part { kind: u8, material: u8 },
    Cast(u8),
    /// A wand in the adventure's wand bank; `look` caches its icon (tier, shaft, head, glow).
    Wand { id: u16, look: u16 },
}

impl Item {
    pub const HOE: Self = Self::Tool(20);

    pub fn placeable_block(self) -> Option<BlockId> {
        match self {
            Self::Block(b) => Some(b),
            Self::PowerKit(k) => Some(k.kind.block()),
            _ => None,
        }
    }
    pub fn canonical_block(block: BlockId) -> Option<BlockId> {
        if block == BlockId::Air
            || block.is_liquid()
            || matches!(block, BlockId::Fire | BlockId::Smoke | BlockId::Steam | BlockId::SnowLayer)
        {
            return None;
        }
        if engine_content::flora::is_flora(block) { return Some(engine_content::flora::canonical(block)); }
        if let Some(b) = engine_content::fittings::canonical(block) { return Some(b); }
        if let Some(b) = engine_content::thin::canonical(block) { return Some(b); }
        if let Some(b) = engine_content::shaped::canonical(block) { return Some(b); }
        if block.is_torch() {
            Some(block.canonical_torch())
        } else {
            Some(block)
        }
    }

    pub fn max_stack(self) -> u32 {
        stacks::active().item_limit(self)
    }

    /// Pre-overhaul stack limit; fixes which recipes need a workbench.
    pub fn classic_stack(self) -> u32 {
        stacks::classic().limit(stacks::class(self))
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Assembled { schema, .. } => engine_tools::PARTS.schemas.get(schema as usize).map_or("Tool", |s| s.display_name.as_str()),
            Self::Part { kind, material } => super::tool_workshop::part_name(kind,material),
            Self::Cast(255) => crate::text::tr("item.ingot_mold.name", "Ingot Mold"),
            Self::Cast(kind) => super::tool_workshop::mold_name(kind),
            Self::Bucket(0) => crate::text::tr("item.bucket.name", "Bucket"),
            Self::Bucket(super::water_tools::LAVA_BUCKET) => crate::text::tr("item.lava_bucket.name", "Lava Bucket"),
            Self::Bucket(super::water_tools::ACID_BUCKET) => crate::text::tr("item.acid_bucket.name", "Sulfuric Acid Bucket"),
            Self::Bucket(super::water_tools::FUEL_CELL) => crate::text::tr("item.fuel_cell.name", "Jetpack Fuel Cell"),
            Self::Bucket(a) if super::water_tools::is_soul_vial(a) => crate::text::tr("item.soul_vial.name", "Soul Vial"),
            Self::Bucket(a) if super::water_tools::suit_air(a).is_some() => crate::text::tr("item.suit_tank.name", "Suit Oxygen Tank"),
            Self::Bucket(_) => crate::text::tr("item.water_bucket.name", "Water Bucket"),
            Self::PowerKit(k) => k.kind.block().display_name(),
            Self::Block(block) => block.display_name(),
            Self::Resource(index) => expedition::NAMES
                .get(index as usize)
                .copied()
                .unwrap_or("Material"),
            Self::Food(food) => food.name(),
            Self::Weapon(1) => "Copper sword",
            Self::Weapon(2) => "Steel sword",
            Self::Weapon(3) => "Cinderbrand",
            Self::Weapon(4) => "Winterglass",
            Self::Weapon(5) => "Kinetic maul",
            Self::Weapon(INFERNO_BLADE) => "Inferno Blade",
            Self::Weapon(STORMGLASS_SABRE) => "Stormglass Sabre",
            Self::Weapon(VENOMTHORN) => "Venomthorn",
            Self::Weapon(_) => "Blade",
            Self::Armor(EquipSlot::Head, ArmorTier::Copper) => "Copper helm",
            Self::Armor(EquipSlot::Chest, ArmorTier::Copper) => "Copper cuirass",
            Self::Armor(EquipSlot::Legs, ArmorTier::Copper) => "Copper greaves",
            Self::Armor(EquipSlot::Feet, ArmorTier::Copper) => "Copper boots",
            Self::Armor(EquipSlot::Head, ArmorTier::Steel) => "Steel helm",
            Self::Armor(EquipSlot::Chest, ArmorTier::Steel) => "Steel cuirass",
            Self::Armor(EquipSlot::Legs, ArmorTier::Steel) => "Steel greaves",
            Self::Armor(EquipSlot::Feet, ArmorTier::Steel) => "Steel boots",
            Self::Armor(EquipSlot::Head, ArmorTier::Lumen) => "Lumen miner's helm",
            Self::Armor(_, ArmorTier::Lumen) => "Lumen armor",
            Self::Armor(EquipSlot::Feet, ArmorTier::Kinetic) => "Kinetic boots",
            Self::Armor(_, ArmorTier::Kinetic) => "Kinetic greaves",
            Self::Armor(_, ArmorTier::Ballast) => "Ballast octo arms",
            Self::Armor(_, ArmorTier::Burner) => "Burner jetpack",
            Self::Armor(_, ArmorTier::Induction) => "Induction jetpack",
            Self::Armor(_, ArmorTier::Slime) => "Slime boots",
            Self::Armor(_, ArmorTier::Glider) => "Hang glider",
            Self::Armor(_, ArmorTier::Survey) => "Survey Goggles",
            Self::Armor(_, ArmorTier::Runesight) => "Rune Goggles",
            Self::Armor(_, ArmorTier::Electrician) => "Electrician’s Goggles",
            Self::Armor(_, ArmorTier::Magnetic) => "Magnetic boots",
            Self::Armor(EquipSlot::Head, ArmorTier::Hazmat) => "Hazmat hood",
            Self::Armor(EquipSlot::Chest, ArmorTier::Hazmat) => "Hazmat suit",
            Self::Armor(EquipSlot::Legs, ArmorTier::Hazmat) => "Hazmat leggings",
            Self::Armor(EquipSlot::Feet, ArmorTier::Hazmat) => "Hazmat boots",
            Self::Tool(1) => "Bronze bore",
            Self::Tool(2) => "Resonant bore",
            Self::Tool(6) => "Wooden pickaxe",
            Self::Tool(7) => "Stone pickaxe",
            Self::Tool(8) => "Iron pickaxe",
            Self::Tool(12) => "Wooden axe",
            Self::Tool(13) => "Stone axe",
            Self::Tool(14) => "Iron axe",
            Self::Tool(15) => "Wooden shovel",
            Self::Tool(16) => "Stone shovel",
            Self::Tool(17) => "Iron shovel",
            Self::Tool(3) => "Lumen wand",
            Self::Tool(4) => "Frost wand",
            Self::Tool(9) => "Boat",
            Self::Tool(10) => "Fishing rod",
            Self::Tool(11) => "Shears",
            Self::Tool(18) => "Gold pan",
            Self::Tool(19) => "Slime sling",
            Self::HOE => "Iron hoe",
            Self::Tool(50) => "Revolver",
            Self::Tool(51) => "Railgun",
            Self::Tool(60) => "Computer Case · Tier 1",
            Self::Tool(61) => "Computer Case · Tier 2",
            Self::Tool(62) => "Processor Card",
            Self::Tool(63) => "Photograph",
            Self::Tool(40) => "Clock",
            Self::Tool(41) => "Map",
            Self::Tool(21) => "Chisel",
            Self::Tool(_) => "Resonant wand",
            Self::Wand { look, .. } if look & super::adventure::wand_items::GRIMOIRE_LOOK != 0 => "Grimoire",
            Self::Wand { look, .. } if look & 1 << 11 != 0 => "Crafted wand",
            Self::Wand { look, .. } => match look & 3 {
                1 => "Found wand",
                2 => "Found wand · fine",
                _ => "Found wand · masterwork",
            },
        }
    }

    pub fn category(self) -> &'static str {
        match self {
            Self::Assembled { .. } => "Assembled Tool",
            Self::Part { .. } => "Tool Part",
            Self::Cast(_) => "Casting Mold",
            Self::Bucket(_) => "Fluid container",
            Self::PowerKit(k) if k.is_tank() => "Machine",
            Self::PowerKit(_) => "Packed power assembly",
            Self::Block(b) if b.is_torch() => "Lighting block",
            Self::Block(b) if factory::Kind::from_block(b).is_some() => "Machine",
            Self::Block(BlockId::Workbench | BlockId::Smelter) => "Crafting station",
            Self::Block(_) => "Building block",
            Self::Resource(0..=5 | 13) => "Raw material",
            Self::Resource(_) => "Refined component",
            Self::Food(f) if f.is_potion() => "Potion",
            Self::Food(_) => "Food",
            Self::Weapon(_) => "Melee weapon",
            Self::Armor(slot, _) => match slot {
                EquipSlot::Head => "Equipment · Head",
                EquipSlot::Chest => "Equipment · Chest",
                EquipSlot::Legs => "Equipment · Legs",
                EquipSlot::Feet => "Equipment · Feet",
            },
            Self::Tool(1 | 2) => "Excavation tool",
            Self::Tool(9) => "Vehicle",
            Self::Tool(10) => "Fishing tool",
            Self::Tool(11) => "Herding tool",
            Self::Tool(18) => "Panning tool",
            Self::Tool(19) => "Traversal tool",
            Self::HOE => "Farming tool",
            Self::Tool(50 | 51) => "Projectile weapon",
            Self::Tool(40 | 41) => "Instrument",
            Self::Tool(6..=8) => "Pickaxe",
            Self::Tool(12..=14) => "Axe",
            Self::Tool(15..=17) => "Shovel",
            Self::Tool(21) => "Building tool",
            Self::Tool(_) => "Arcane focus",
            Self::Wand { .. } => "Wand",
        }
    }

    pub fn equip_slot(self) -> Option<EquipSlot> {
        use engine_tools::parts::ArmorSlot;
        match self {
            Self::Armor(slot, _) => Some(slot),
            Self::Assembled { schema, .. } => match engine_tools::PARTS.schemas.get(usize::from(schema))?.armor_slot? {
                ArmorSlot::Head => Some(EquipSlot::Head),
                ArmorSlot::Chest => Some(EquipSlot::Chest),
                ArmorSlot::Legs => Some(EquipSlot::Legs),
                ArmorSlot::Feet => Some(EquipSlot::Feet),
            },
            _ => None,
        }
    }

    pub fn armor_reduction(self) -> f32 {
        if let Ok(guard) = ARMOR_OVERRIDES.read() {
            if let Some(v) = guard.get(&self.encode_u32()) {
                return *v;
            }
        }
        match self {
            Self::Armor(_, ArmorTier::Copper) => 0.08,
            Self::Armor(_, ArmorTier::Steel) => 0.14,
            Self::Armor(_, ArmorTier::Lumen) => 0.12,
            Self::Armor(_, ArmorTier::Kinetic) => 0.05,
            _ => 0.0,
        }
    }

    pub fn encode_u32(self) -> (u32, u32) {
        match self {
            Self::Assembled { id, schema } => (10, u32::from(id) | u32::from(schema) << 16),
            Self::Part { kind, material } => (11, u32::from(kind) | u32::from(material) << 8),
            Self::Cast(kind) => (12, u32::from(kind)),
            Self::Bucket(amount) => (9, amount),
            Self::PowerKit(k) => k.encode(),
            Self::Block(b) => (1, b.as_u32()),
            Self::Resource(i) => (2, i as u32),
            Self::Food(f) => (3, f as u32),
            Self::Weapon(w) => (4, w as u32),
            Self::Armor(slot, tier) => (5, ((slot as u32) << 8) | (tier as u32)),
            Self::Tool(t) => (6, t as u32),
            Self::Wand { id, look } => (8, id as u32 | (look as u32) << 16),
        }
    }

    pub fn decode_u32(kind: u32, payload: u32) -> anyhow::Result<Self> {
        use anyhow::ensure;
        if kind & 0xff == 7 {
            return Ok(Self::PowerKit(factory::portable::PowerKit::decode(kind, payload)?));
        }
        Ok(match kind {
            10 => {
                ensure!((payload >> 16) < engine_tools::PARTS.schemas.len() as u32, "Unknown tool schema");
                Self::Assembled { id: payload as u16, schema: (payload >> 16) as u16 }
            }
            11 => {
                ensure!(payload >> 16 == 0 && (payload & 255) < engine_tools::PARTS.part_kinds.len() as u32 && (payload >> 8) < engine_tools::MATERIALS.len() as u32, "Unknown tool part");
                Self::Part { kind: payload as u8, material: (payload >> 8) as u8 }
            }
            12 => {
                ensure!(payload == 255 || payload < engine_tools::PARTS.part_kinds.len() as u32, "Unknown mold");
                Self::Cast(payload as u8)
            }
            9 => {
                ensure!(super::water_tools::valid_bucket_payload(payload), "Invalid bucket volume");
                Self::Bucket(payload)
            }
            1 => {
                let block = BlockId::from_u32(payload);
                ensure!(
                    block.as_u32() == payload && block != BlockId::Air,
                    "Invalid block item in survival inventory"
                );
                Self::Block(Self::canonical_block(block).unwrap_or(block))
            }
            2 => {
                ensure!(
                    (payload as usize) < factory::RESOURCE_COUNT,
                    "Invalid resource index in survival inventory"
                );
                Self::Resource(payload as u8)
            }
            3 => {
                let food = FoodKind::from_u8(payload as u8)
                    .ok_or_else(|| anyhow::anyhow!("Invalid food item in survival inventory"))?;
                Self::Food(food)
            }
            4 => {
                ensure!(
                    (1..=u32::from(LAST_WEAPON)).contains(&payload),
                    "Invalid weapon tier in survival inventory"
                );
                Self::Weapon(payload as u8)
            }
            5 => {
                let slot = EquipSlot::from_index(((payload >> 8) & 0xFF) as usize)
                    .ok_or_else(|| anyhow::anyhow!("Invalid armor slot in survival inventory"))?;
                let tier = ArmorTier::from_u8((payload & 0xFF) as u8)
                    .ok_or_else(|| anyhow::anyhow!("Invalid armor tier in survival inventory"))?;
                if matches!(tier, ArmorTier::Lumen | ArmorTier::Survey | ArmorTier::Runesight | ArmorTier::Electrician) {
                    ensure!(slot == EquipSlot::Head, "Equipment requires the head slot");
                }
                if tier == ArmorTier::Kinetic {
                    ensure!(
                        matches!(slot, EquipSlot::Legs | EquipSlot::Feet),
                        "Kinetic rigs only fit legs and feet"
                    );
                }
                if matches!(tier, ArmorTier::Ballast | ArmorTier::Burner | ArmorTier::Induction | ArmorTier::Glider) {
                    ensure!(slot == EquipSlot::Chest, "Traversal packs only fit chest slot");
                }
                if tier == ArmorTier::Slime {
                    ensure!(slot == EquipSlot::Feet, "Slime boots only fit feet slot");
                }
                if tier == ArmorTier::Magnetic {
                    ensure!(slot == EquipSlot::Feet, "Magnetic boots only fit feet slot");
                }
                Self::Armor(slot, tier)
            }
            6 => {
                ensure!(
                    (1..=20).contains(&payload) || matches!(payload, 40 | 41),
                    "Invalid tool item in survival inventory"
                );
                Self::Tool(payload as u8)
            }
            8 => {
                let look = (payload >> 16) as u16;
                ensure!(look & 3 != 0 && (look >> 15 == 0 || look & 3 == 3)
                    && ((look >> 12) & 7) < 6, "Invalid wand item in survival inventory");
                Self::Wand { id: payload as u16, look }
            }
            _ => anyhow::bail!("Unknown survival item kind {kind}"),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ItemStack {
    pub item: Item,
    pub count: u32,
}

impl ItemStack {
    pub fn new(item: Item, count: u32) -> Self {
        Self {
            item,
            // Quantities are not capacities. Insertion splits to the destination's
            // rules; constructing a transfer or loading a save must never truncate.
            count,
        }
    }

}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SlotAddr {
    Hotbar(usize),
    Pack(usize),
    Equipment(usize),
    CraftGrid(usize),
    Offhand,
    Container(usize),
}

/// Who made and who owns an attached stack (mail, backpack contents).
/// Ids are caller-assigned; 0 means unowned.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Provenance {
    pub origin: u32,
    pub owner: u32,
}

/// A stack that keeps its provenance while in transit between containers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Attachment {
    pub stack: ItemStack,
    pub provenance: Provenance,
}

impl Attachment {
    /// Split off at most `room` items. Returns (delivered, remainder); the
    /// remainder keeps provenance so the sender can take it back. Counts sum
    /// to the original.
    pub fn deliver(self, room: u32) -> (Option<Attachment>, Option<Attachment>) {
        let moved = self.stack.count.min(room);
        let part = |n: u32| (n > 0).then_some(Attachment { stack: ItemStack::new(self.stack.item, n), provenance: self.provenance });
        (part(moved), part(self.stack.count - moved))
    }
}

/// How well the player knows an item: picked up, read about, or shown in use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(feature = "multiplayer", derive(serde::Serialize, serde::Deserialize))]
pub enum Knowledge {
    Found,
    Read,
    Demonstrated,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "multiplayer", derive(serde::Serialize, serde::Deserialize))]
pub struct PickupNotice {
    pub item: Item,
    pub count: u32,
    pub seconds: f32,
    pub overflow: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CraftingRecipe {
    pub name: &'static str,
    pub output: ItemStack,
    /// Grid rows of `key` characters, `' '` for an empty cell. Empty for
    /// shapeless rows, which match by summed counts anywhere in the grid.
    pub pattern: &'static [&'static str],
    pub key: &'static [(char, Item)],
    /// One craft's total inputs. Derived from the pattern for shaped rows.
    pub ingredients: &'static [(Item, u32)],
    pub description: &'static str,
}

/// A shaped recipe laid out on the 3 × 3 grid, anchored top left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub width: usize,
    pub height: usize,
    pub cells: [Option<Item>; CRAFT_SLOTS],
}

impl CraftingRecipe {
    pub fn shaped(&self) -> bool {
        !self.pattern.is_empty()
    }

    pub fn shape(&self) -> Option<Shape> {
        if !self.shaped() {
            return None;
        }
        let mut cells = [None; CRAFT_SLOTS];
        for (r, row) in self.pattern.iter().enumerate().take(3) {
            for (c, ch) in row.chars().enumerate().take(3) {
                cells[r * 3 + c] = self.key.iter().find(|(k, _)| *k == ch).map(|&(_, item)| item);
            }
        }
        let width = self.pattern.iter().map(|row| row.chars().count()).max().unwrap_or(0);
        Some(Shape { width, height: self.pattern.len(), cells })
    }

    /// Wider or taller than 2 × 2, machine kits, and rows of the bench table
    /// need the 3 × 3 grid of a workbench.
    pub fn needs_bench(&self) -> bool {
        if let Some(shape) = self.shape() {
            return shape.width > 2 || shape.height > 2 || RECIPES.bench.contains(self);
        }
        let machine = matches!(self.output.item, Item::Block(b) if factory::Kind::from_block(b).is_some());
        let slots: u32 = self.ingredients.iter().map(|&(item, n)| n.div_ceil(item.classic_stack())).sum();
        machine || self.ingredients.len() > 4 || slots > 4 || RECIPES.bench.contains(self)
    }
}

/// Owned form of a recipe as it sits in `assets/recipes.ron`. Converted once
/// into the `'static` `CraftingRecipe` rows the game uses.
#[derive(serde::Deserialize, serde::Serialize)]
struct RecipeRow {
    name: String,
    output: ItemStack,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pattern: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    key: Vec<(char, Item)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    ingredients: Vec<(Item, u32)>,
    description: String,
    /// Other-pack names that resolve to this recipe.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    aliases: Vec<String>,
}

impl From<RecipeRow> for CraftingRecipe {
    fn from(row: RecipeRow) -> Self {
        let mut ingredients = row.ingredients;
        if !row.pattern.is_empty() {
            for ch in row.pattern.iter().flat_map(|r| r.chars()).filter(|&ch| ch != ' ') {
                let Some(&(_, item)) = row.key.iter().find(|(k, _)| *k == ch) else {
                    panic!("assets/recipes.ron: {}: pattern key '{ch}' is not defined", row.name);
                };
                match ingredients.iter_mut().find(|(i, _)| *i == item) {
                    Some(entry) => entry.1 += 1,
                    None => ingredients.push((item, 1)),
                }
            }
        }
        let pattern: Vec<&'static str> =
            row.pattern.into_iter().map(|r| &*Box::leak(r.into_boxed_str())).collect();
        CraftingRecipe {
            name: Box::leak(row.name.into_boxed_str()),
            output: row.output,
            pattern: Box::leak(pattern.into_boxed_slice()),
            key: Box::leak(row.key.into_boxed_slice()),
            ingredients: Box::leak(ingredients.into_boxed_slice()),
            description: Box::leak(row.description.into_boxed_str()),
        }
    }
}

impl From<&CraftingRecipe> for RecipeRow {
    fn from(recipe: &CraftingRecipe) -> Self {
        RecipeRow {
            name: recipe.name.into(),
            output: recipe.output,
            pattern: recipe.pattern.iter().map(|r| (*r).into()).collect(),
            key: recipe.key.to_vec(),
            ingredients: if recipe.shaped() { Vec::new() } else { recipe.ingredients.to_vec() },
            description: recipe.description.into(),
            aliases: Vec::new(),
        }
    }
}

/// Hand, workbench and crystal-tech recipes from `assets/recipes.ron`.
#[derive(Debug, PartialEq)]
struct RecipeTables {
    hand: Vec<CraftingRecipe>,
    bench: Vec<CraftingRecipe>,
    crystal_tech: Vec<CraftingRecipe>,
    facility: Vec<CraftingRecipe>,
    electrical: Vec<CraftingRecipe>,
    /// Rows placed after every other recipe, so earlier recipe indices never move.
    appended: Vec<CraftingRecipe>,
    /// (lowercase alias, canonical recipe name); aliases shadowing a name are dropped.
    aliases: Vec<(String, &'static str)>,
}

#[derive(serde::Deserialize, serde::Serialize)]
struct RecipeTableRows {
    hand: Vec<RecipeRow>,
    bench: Vec<RecipeRow>,
    crystal_tech: Vec<RecipeRow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    facility: Vec<RecipeRow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    electrical: Vec<RecipeRow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    appended: Vec<RecipeRow>,
}

impl RecipeTables {
    #[cfg(test)]
    fn rows(&self) -> RecipeTableRows {
        let rows = |v: &[CraftingRecipe]| v.iter().map(RecipeRow::from).collect();
        RecipeTableRows { hand: rows(&self.hand), bench: rows(&self.bench), crystal_tech: rows(&self.crystal_tech), facility: rows(&self.facility), electrical: rows(&self.electrical), appended: rows(&self.appended) }
    }
}

const RECIPES_RON: &str = include_str!("../../../../assets/recipes.ron");
/// One recipe table generation: the parsed tables plus the combined list built from them on first use.
struct LiveRecipes {
    tables: RecipeTables,
    all: std::sync::OnceLock<Vec<CraftingRecipe>>,
}

impl LiveRecipes {
    fn all(&self) -> &[CraftingRecipe] {
        self.all.get_or_init(|| build_all(&self.tables))
    }
}

/// The live generation. Built once at first use; only a development reload swaps it.
fn recipe_store() -> &'static std::sync::RwLock<&'static LiveRecipes> {
    static STORE: std::sync::OnceLock<std::sync::RwLock<&'static LiveRecipes>> = std::sync::OnceLock::new();
    STORE.get_or_init(|| {
        let rows: RecipeTableRows = match datapack::take_recipes() {
            Some(rows) => rows,
            None => ron::from_str(RECIPES_RON).unwrap_or_else(|error| panic!("assets/recipes.ron: {error}")),
        };
        let live = LiveRecipes { tables: build_tables(rows), all: std::sync::OnceLock::new() };
        std::sync::RwLock::new(Box::leak(Box::new(live)))
    })
}

fn live_recipes() -> &'static LiveRecipes {
    match recipe_store().read() {
        Ok(guard) => *guard,
        Err(poisoned) => *poisoned.into_inner(),
    }
}

/// Reads the live recipe tables; keeps the old `RECIPES.field` call sites unchanged.
struct LiveRecipeTables;
impl std::ops::Deref for LiveRecipeTables {
    type Target = RecipeTables;
    fn deref(&self) -> &RecipeTables {
        &live_recipes().tables
    }
}
static RECIPES: LiveRecipeTables = LiveRecipeTables;

/// Most development recipe swaps per launch; bounds the tables leaked by reloads.
pub const RECIPE_RELOAD_CAP: u32 = 64;
static RECIPE_RELOADS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static RECIPE_UNCHANGED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static RECIPE_LIVE_HASH: std::sync::LazyLock<std::sync::atomic::AtomicU64> =
    std::sync::LazyLock::new(|| std::sync::atomic::AtomicU64::new(recipe_text_hash(RECIPES_RON)));

/// FNV-1a over the file bytes; only compares reload inputs, never saved.
fn recipe_text_hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// Successful development recipe reloads since launch.
pub fn recipe_reloads() -> u32 {
    RECIPE_RELOADS.load(std::sync::atomic::Ordering::Relaxed)
}
/// Recipe reloads skipped because the file matched the live table.
pub fn recipe_unchanged_reloads() -> u32 {
    RECIPE_UNCHANGED.load(std::sync::atomic::Ordering::Relaxed)
}

/// Development reload: parse and check `dir/recipes.ron` whole, then swap.
/// `in_use` holds running assembler targets (recipe index + 1); a reload that removes
/// or moves one of those recipes is refused by name. Any error keeps the current table.
/// `Ok(false)` = unchanged text, no swap.
pub fn reload_recipes_from(dir: &std::path::Path, in_use: &[u32]) -> Result<bool, String> {
    let path = dir.join(datapack::RECIPES_FILE);
    let size = std::fs::metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?.len();
    if size > 8 * 1024 * 1024 {
        return Err(format!("{}: larger than 8 MiB", path.display()));
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let hash = recipe_text_hash(&text);
    if hash == RECIPE_LIVE_HASH.load(std::sync::atomic::Ordering::Relaxed) {
        RECIPE_UNCHANGED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return Ok(false);
    }
    if recipe_reloads() >= RECIPE_RELOAD_CAP {
        return Err(format!("reload limit of {RECIPE_RELOAD_CAP} reached; restart to reload again"));
    }
    // ron errors carry line:column; pattern keys are checked before any conversion.
    let rows = datapack::parse_recipes(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let candidate = LiveRecipes { tables: build_tables(rows), all: std::sync::OnceLock::new() };
    let old = live_recipes().all();
    let new = candidate.all();
    for &target in in_use {
        let Some(name) = target.checked_sub(1).and_then(|i| old.get(i as usize)).map(|r| r.name) else { continue };
        if new.get(target as usize - 1).is_some_and(|r| r.name == name) {
            continue;
        }
        let verb = if new.iter().any(|r| r.name == name) { "moves" } else { "removes" };
        return Err(format!("{}: {verb} recipe `{name}` used by a running assembler", path.display()));
    }
    let leaked: &'static LiveRecipes = Box::leak(Box::new(candidate));
    match recipe_store().write() {
        Ok(mut guard) => *guard = leaked,
        Err(poisoned) => *poisoned.into_inner() = leaked,
    }
    RECIPE_LIVE_HASH.store(hash, std::sync::atomic::Ordering::Relaxed);
    RECIPE_RELOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Ok(true)
}

fn build_tables(rows: RecipeTableRows) -> RecipeTables {
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut convert = |v: Vec<RecipeRow>| -> Vec<CraftingRecipe> {
        for row in &v {
            pairs.extend(row.aliases.iter().map(|a| (a.to_lowercase(), row.name.clone())));
        }
        v.into_iter().map(CraftingRecipe::from).collect()
    };
    let (hand, bench, crystal_tech, facility, electrical, appended) =
        (convert(rows.hand), convert(rows.bench), convert(rows.crystal_tech), convert(rows.facility), convert(rows.electrical), convert(rows.appended));
    let mut aliases: Vec<(String, &'static str)> = Vec::new();
    for (alias, target) in pairs {
        let mut every = hand.iter().chain(&bench).chain(&crystal_tech).chain(&facility).chain(&electrical).chain(&appended);
        let taken = aliases.iter().any(|(a, _)| *a == alias) || every.clone().any(|r| r.name.to_lowercase() == alias);
        if let (false, Some(r)) = (taken, every.find(|r| r.name == target)) {
            aliases.push((alias, r.name));
        }
    }
    RecipeTables { hand, bench, crystal_tech, facility, electrical, appended, aliases }
}
/// Resolve a recipe by canonical or alias name (case-insensitive).
pub fn recipe_by_alias(name: &str) -> Option<&'static CraftingRecipe> {
    let lower = name.to_lowercase();
    let t = &*RECIPES;
    let canonical = t.aliases.iter().find(|(a, _)| *a == lower).map(|(_, n)| *n);
    t.hand.iter().chain(&t.bench).chain(&t.crystal_tech).chain(&t.facility).chain(&t.electrical).chain(&t.appended)
        .find(|r| canonical.map_or(r.name.to_lowercase() == lower, |n| r.name == n))
}
/// Ingredients still short for one craft, given a stock lookup (e.g. summed over connected stores).
pub fn missing_ingredients(recipe: &CraftingRecipe, stock: impl Fn(Item) -> u32) -> Vec<(Item, u32)> {
    recipe
        .ingredients
        .iter()
        .filter_map(|&(item, need)| {
            let short = need.saturating_sub(stock(item));
            (short > 0).then_some((item, short))
        })
        .collect()
}
/// Wireless terminal reach in blocks (squared compare, integer only).
pub const WIRELESS_RANGE: i32 = 32;
/// Ingredients short for one craft using only stores within wireless range of the player.
/// `stores` yields (cell offset from player, stock lookup result per item via closure).
pub fn missing_ingredients_wireless<S>(
    recipe: &CraftingRecipe,
    stores: &[(glam::IVec3, S)],
    stock: impl Fn(&S, Item) -> u32,
) -> Vec<(Item, u32)> {
    let r2 = (WIRELESS_RANGE as i64) * (WIRELESS_RANGE as i64);
    missing_ingredients(recipe, |item| {
        stores
            .iter()
            .filter(|(d, _)| {
                let (x, y, z) = (d.x as i64, d.y as i64, d.z as i64);
                x * x + y * y + z * z <= r2
            })
            .fold(0u32, |a, (_, s)| a.saturating_add(stock(s, item)))
    })
}
/// Encoded crafting pattern: a validated reference to a recipe by canonical name.
/// Stored by name (not index) so recipe table reordering never breaks saved patterns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatternTemplate(String);
impl PatternTemplate {
    /// Encode a pattern for a recipe name or alias; None when no such recipe exists.
    pub fn encode(name: &str) -> Option<Self> {
        recipe_by_alias(name)
            .or_else(|| all_recipes().iter().find(|r| r.name.eq_ignore_ascii_case(name)))
            .map(|r| Self(r.name.to_string()))
    }
    /// Re-validate on load: None when the recipe was removed from the tables.
    pub fn decode(&self) -> Option<&'static CraftingRecipe> {
        all_recipes().iter().find(|r| r.name == self.0)
    }
    pub fn name(&self) -> &str {
        &self.0
    }
    /// Text form for storage (`pattern:<name>`).
    pub fn to_code(&self) -> String {
        format!("pattern:{}", self.0)
    }
    /// Parse a stored code; None for bad prefix or a recipe that no longer exists.
    pub fn from_code(code: &str) -> Option<Self> {
        Self::encode(code.strip_prefix("pattern:")?)
    }
    /// Parse newline-separated codes; invalid or removed recipes are dropped.
    pub fn from_codes(text: &str) -> Vec<Self> {
        text.lines().filter_map(|l| Self::from_code(l.trim())).collect()
    }
    /// Newline-separated codes for storage.
    pub fn to_codes(list: &[Self]) -> String {
        list.iter().map(Self::to_code).collect::<Vec<_>>().join("\n")
    }
    /// Plan `times` crafts: Ok(total inputs) when stock covers them, else Err(shortfall per item).
    /// Pure; reserves nothing. Err(empty) when the recipe no longer exists.
    pub fn plan(&self, times: u32, stock: impl Fn(Item) -> u32) -> Result<Vec<(Item, u32)>, Vec<(Item, u32)>> {
        let Some(recipe) = self.decode() else { return Err(Vec::new()) };
        let mut need: Vec<(Item, u32)> = Vec::new();
        for &(item, n) in recipe.ingredients.iter() {
            let total = n.saturating_mul(times);
            match need.iter_mut().find(|(i, _)| *i == item) {
                Some(e) => e.1 = e.1.saturating_add(total),
                None => need.push((item, total)),
            }
        }
        let short: Vec<(Item, u32)> = need
            .iter()
            .filter_map(|&(i, n)| {
                let s = n.saturating_sub(stock(i));
                (s > 0).then_some((i, s))
            })
            .collect();
        if short.is_empty() { Ok(need) } else { Err(short) }
    }
    /// Reserve `times` crafts of inputs from `inv` atomically: Err(shortfall) leaves `inv` untouched.
    pub fn reserve(&self, times: u32, inv: &mut SurvivalInventory) -> Result<Vec<(Item, u32)>, Vec<(Item, u32)>> {
        let need = self.plan(times, |i| inv.count_item(i))?;
        for &(item, n) in &need { inv.remove_item(item, n); }
        Ok(need)
    }
    /// Assembler target value (1-based recipe index); None when the recipe no longer exists.
    pub fn assembler_target(&self) -> Option<u32> {
        let recipe = self.decode()?;
        all_recipes().iter().position(|r| std::ptr::eq(r, recipe)).map(|i| i as u32 + 1)
    }
}
pub fn hand_recipes() -> &'static [CraftingRecipe] {
    &RECIPES.hand
}

pub fn all_recipes() -> &'static [CraftingRecipe] {
    live_recipes().all()
}

fn build_all(tables: &RecipeTables) -> Vec<CraftingRecipe> {
    {
        let mut all: Vec<CraftingRecipe> = tables.hand.clone();
        all.extend_from_slice(&tables.bench);
        let kit_recipe = |kind: factory::Kind, description: &'static str| {
            let cost = kind.recipe();
            if cost.iter().any(|&(_, n)| n % 64 != 0) {
                return None;
            }
            let ingredients: Vec<(Item, u32)> = cost
                .iter()
                .map(|&(i, n)| (Item::Resource(i as u8), n / 64))
                .chain(kind.components().iter().map(|&(part, count)| (Item::Block(part.block()), count)))
                .collect();
            Some(CraftingRecipe {
                name: kind.name(),
                output: ItemStack {
                    item: Item::Block(kind.block()),
                    count: kind.yield_count(),
                },
                pattern: &[],
                key: &[],
                ingredients: Box::leak(ingredients.into_boxed_slice()),
                description,
            })
        };
        let machine_recipe = |kind: factory::Kind| {
            (!kind.structural())
                .then(|| kit_recipe(kind, "Machine assembly. Right-click to place on the metre grid."))
                .flatten()
        };
        // Assembler saves refer to indices in this list.
        let (original, appended) = factory::Kind::ALL.split_at(factory::Kind::Quarry as usize);
        all.extend(original.iter().copied().filter_map(machine_recipe));
        all.extend_from_slice(&tables.crystal_tech);
        let (quarry, appended) = appended.split_at(1);
        all.extend(quarry.iter().copied().filter_map(machine_recipe));
        all.extend_from_slice(&tables.facility);
        let (towers, appended) = appended.split_at(
            factory::Kind::ServiceTransformer as usize - factory::Kind::TransmissionTower as usize,
        );
        all.extend(towers.iter().copied().filter_map(machine_recipe));
        all.extend_from_slice(&tables.electrical);
        all.extend(appended.iter().copied().filter_map(machine_recipe));
        // Structural parts with no hand-written recipe (induction casing, cell, provider)
        // get a derived kit. Kept last so existing recipe indices stay stable.
        let explicit: Vec<Item> = all.iter().map(|r| r.output.item).collect();
        all.extend(
            factory::Kind::ALL
                .into_iter()
                .filter(|k| k.structural() && !explicit.contains(&Item::Block(k.block())))
                .filter_map(|k| kit_recipe(k, "Structural part. Right-click to place on the metre grid.")),
        );
        // After the derived kits: every index above stays where saves expect it.
        all.extend_from_slice(&tables.appended);
        all
    }
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "multiplayer", derive(serde::Serialize, serde::Deserialize))]
pub struct DroppedStack {
    pub pos: glam::Vec3,
    pub stack: ItemStack,
}
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "multiplayer", derive(serde::Serialize, serde::Deserialize))]
pub struct SurvivalInventory {
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub balance: stacks::Balance,
    /// Persistent, recoverable excess after reducing slot capacity.
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub overflow: Vec<ItemStack>,
    /// Automatic operations leave these slots and reserved quantities alone.
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub protected: u64,
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub minimums: Vec<(Item, u32)>,
    pub dropped: Vec<DroppedStack>,
    /// Brief local grace period after throwing a stack; never part of a save.
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    pub pickup_cooldown: f32,
    pub voxel_m: f32,
    pub hotbar: [Option<ItemStack>; HOTBAR_SLOTS],
    #[cfg_attr(feature = "multiplayer", serde(deserialize_with = "read_pack"))]
    pub pack: Vec<Option<ItemStack>>,
    pub equipment: [Option<ItemStack>; EQUIP_SLOTS],
    pub craft_grid: [Option<ItemStack>; CRAFT_SLOTS],
    pub cursor: Option<ItemStack>,
    pub offhand: Option<ItemStack>,
    /// Open world cache view; committed to World::caches after UI edits.
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    pub container: Option<(usize, [Option<ItemStack>; super::containers::SLOTS])>,
    #[cfg_attr(feature = "multiplayer", serde(serialize_with = "factory::write_resources", deserialize_with = "factory::read_resources"))]
    pub resource_remainders: [u32; factory::RESOURCE_COUNT],
    pub pickup_notice: Option<PickupNotice>,
    /// Loot journal: strongest knowledge level reached per item, in discovery order.
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub journal: Vec<(Item, Knowledge)>,
    pub eat_timer: f32,
    pub starve_timer: f32,
    /// Items crafted since `stats::step` last drained it.
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    pub crafted: u32,
    /// Accessory slots in schema order; grows on first use, never creates items.
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub accessories: Vec<Option<ItemStack>>,
    /// Gear dropped on the last death. Haulers, magnets and merges never see
    /// it; only this inventory's owner takes it back, by walking up to it.
    /// It never decays. A later death spills it as ordinary loose drops.
    #[cfg_attr(feature = "multiplayer", serde(default))]
    pub grave: Vec<DroppedStack>,
    /// Which player holds this inventory for shared site chests: 0 is the
    /// host, guests take a hash of their profile on joining. Never saved.
    #[cfg_attr(feature = "multiplayer", serde(skip))]
    pub loot_mark: u32,
}

impl Default for SurvivalInventory {
    fn default() -> Self {
        Self::new_starter()
    }
}

fn valid_pack_size(slots: usize) -> bool {
    (PACK_SLOTS..=MAX_PACK_SLOTS).contains(&slots) && (slots - PACK_SLOTS).is_multiple_of(PACK_ROW)
}

#[cfg(feature = "multiplayer")]
fn read_pack<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<Option<ItemStack>>, D::Error> {
    struct PackVisitor;
    impl<'de> serde::de::Visitor<'de> for PackVisitor {
        type Value = Vec<Option<ItemStack>>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a base or augmented pack")
        }

        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut input: A) -> Result<Self::Value, A::Error> {
            use serde::de::Error;
            let mut pack = Vec::with_capacity(PACK_SLOTS);
            while let Some(slot) = input.next_element()? {
                if pack.len() == MAX_PACK_SLOTS {
                    return Err(A::Error::custom("too many pack slots"));
                }
                pack.push(slot);
            }
            if !valid_pack_size(pack.len()) {
                return Err(A::Error::custom("invalid pack size"));
            }
            Ok(pack)
        }
    }
    // Older multiplayer saves wrote a fixed RON tuple. New saves write a sequence.
    deserializer.deserialize_any(PackVisitor)
}

/// What a left-button release should do with the carried stack.
///
/// A press picks a stack up immediately. Releasing on that same slot leaves it
/// on the cursor. Releasing on one other slot places the whole stack. Dragging
/// across several slots while already carrying a stack splits it evenly.
/// Releasing away from every slot throws the carried stack into the world.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerRelease {
    Keep,
    Place(SlotAddr),
    Distribute,
    /// The pointer left the slot grid with a stack in hand. The UI only turns
    /// this into a world drop when the release is outside the inventory panel,
    /// so clicking the recipe book or a tab cannot accidentally discard items.
    Drop,
}

pub fn pointer_release(
    spreading: bool,
    picked_from: Option<SlotAddr>,
    pointer: Option<SlotAddr>,
    visited_len: usize,
) -> PointerRelease {
    if spreading {
        if visited_len > 1 {
            PointerRelease::Distribute
        } else if let Some(addr) = pointer {
            PointerRelease::Place(addr)
        } else if visited_len == 0 && picked_from.is_some() {
            PointerRelease::Drop
        } else {
            // The player already distributed part of the stack. Keep the rest
            // on the cursor rather than silently throwing it on release.
            PointerRelease::Keep
        }
    } else if let (Some(from), Some(addr)) = (picked_from, pointer) {
        if from != addr {
            PointerRelease::Place(addr)
        } else {
            PointerRelease::Keep
        }
    } else if picked_from.is_some() {
        PointerRelease::Drop
    } else {
        PointerRelease::Keep
    }
}

impl SurvivalInventory {
    pub fn can_install_pack_augment(&self) -> bool {
        self.pack.len() < MAX_PACK_SLOTS
            && PACK_AUGMENT_COST.iter().all(|&(item, count)| self.count_item(item) >= count)
    }

    pub fn install_pack_augment(&mut self) -> anyhow::Result<()> {
        anyhow::ensure!(self.pack.len() < MAX_PACK_SLOTS, "Pack is fully expanded");
        anyhow::ensure!(self.can_install_pack_augment(), "Missing Pack Augment materials");
        for (item, count) in PACK_AUGMENT_COST {
            let paid = self.remove_item(item, count);
            debug_assert!(paid);
        }
        self.pack.resize(self.pack.len() + PACK_ROW, None);
        Ok(())
    }

    pub fn retrieve_nearby(&mut self, pos: glam::Vec3) -> bool {
        let Some(index) = self.dropped.iter().position(|d| d.pos.distance(pos) < 3.0) else {
            return false;
        };
        let stack = self.dropped[index].stack;
        let (inserted, remaining) = self.try_insert(stack);
        if std::env::var_os("VOXEL_TOOL_REVIEW").is_some() {
            eprintln!(
                "[tool-review] retrieved {:?} inserted={} remaining={} stack_limit={}",
                stack.item,
                inserted,
                remaining,
                self.stack_limit(stack.item)
            );
        }
        if remaining == 0 {
            self.dropped.remove(index);
        } else {
            self.dropped[index].stack.count = remaining;
        }
        if inserted > 0 {
            self.notify_pickup(stack.item, inserted);
        } else {
            self.notify_overflow(stack.item);
        }
        true
    }
    pub fn stack_limit(&self, item: Item) -> u32 {
        self.balance.limit(item, self.voxel_m)
    }
    #[cfg(test)]
    fn limit_at_scale(item: Item, voxel_m: f32) -> u32 {
        stacks::Balance::Balanced.limit(item, voxel_m)
    }
    pub fn empty() -> Self {
        Self {
            balance: stacks::Balance::default(),
            overflow: Vec::new(),
            protected: 0,
            minimums: Vec::new(),
            dropped: Vec::new(),
            pickup_cooldown: 0.0,
            voxel_m: 1.0,
            hotbar: [None; HOTBAR_SLOTS],
            pack: vec![None; PACK_SLOTS],
            equipment: [None; EQUIP_SLOTS],
            craft_grid: [None; CRAFT_SLOTS],
            cursor: None,
            offhand: None,
            container: None,
            resource_remainders: [0; factory::RESOURCE_COUNT],
            pickup_notice: None,
            journal: Vec::new(),
            eat_timer: 0.0,
            starve_timer: 0.0,
            crafted: 0,
            accessories: Vec::new(),
            grave: Vec::new(),
            loot_mark: 0,
        }
    }

    pub fn new_starter() -> Self {
        let mut inv = Self::empty();
        inv.hotbar[0] = Some(ItemStack::new(Item::Block(BlockId::Torch), 8));
        inv.hotbar[1] = Some(ItemStack::new(Item::Block(BlockId::Planks), 16));
        inv.hotbar[2] = Some(ItemStack::new(Item::Block(BlockId::Cobblestone), 16));
        inv.hotbar[3] = Some(ItemStack::new(Item::Food(FoodKind::FungalRation), 3));
        inv.hotbar[4] = Some(ItemStack::new(Item::Block(BlockId::Workbench), 1));
        inv
    }

    pub fn tick(&mut self, dt: f32) {
        let dt = dt.clamp(0.0, 0.25);
        self.eat_timer = (self.eat_timer - dt).max(0.0);
        if let Some(notice) = &mut self.pickup_notice {
            notice.seconds -= dt;
            if notice.seconds <= 0.0 {
                self.pickup_notice = None;
            }
        }
    }

    pub fn notify_pickup(&mut self, item: Item, count: u32) {
        if count == 0 {
            return;
        }
        self.journal_note(item, Knowledge::Found);
        if let Some(existing) = &mut self.pickup_notice
            && !existing.overflow && existing.item == item && existing.seconds > 0.2 {
                existing.count = existing.count.saturating_add(count);
                existing.seconds = 2.6;
                return;
            }
        self.pickup_notice = Some(PickupNotice {
            item,
            count,
            seconds: 2.6,
            overflow: false,
        });
    }

    /// Raise an item's journal entry to at least `level`; never lowers it.
    pub fn journal_note(&mut self, item: Item, level: Knowledge) {
        match self.journal.iter_mut().find(|(i, _)| *i == item) {
            Some((_, k)) => {
                if level > *k {
                    *k = level;
                }
            }
            None => self.journal.push((item, level)),
        }
    }

    pub fn notify_overflow(&mut self, item: Item) {
        self.pickup_notice = Some(PickupNotice {
            item,
            count: 0,
            seconds: 2.8,
            overflow: true,
        });
    }

    pub fn slot(&self, addr: SlotAddr) -> Option<ItemStack> {
        match addr {
            SlotAddr::Hotbar(i) => self.hotbar.get(i).copied().flatten(),
            SlotAddr::Pack(i) => self.pack.get(i).copied().flatten(),
            SlotAddr::Equipment(i) if i >= EQUIP_SLOTS => {
                self.accessories.get(i - EQUIP_SLOTS).copied().flatten()
            }
            SlotAddr::Equipment(i) => self.equipment.get(i).copied().flatten(),
            SlotAddr::CraftGrid(i) => self.craft_grid.get(i).copied().flatten(),
            SlotAddr::Offhand => self.offhand,
            SlotAddr::Container(i) => self.container.as_ref().and_then(|(_, s)| s.get(i)).copied().flatten(),
        }
    }

    pub fn slot_mut(&mut self, addr: SlotAddr) -> Option<&mut Option<ItemStack>> {
        match addr {
            SlotAddr::Hotbar(i) => self.hotbar.get_mut(i),
            SlotAddr::Pack(i) => self.pack.get_mut(i),
            SlotAddr::Equipment(i) if i >= EQUIP_SLOTS => {
                let k = i - EQUIP_SLOTS;
                accessory_slot(k)?;
                if self.accessories.len() <= k {
                    self.accessories.resize(k + 1, None);
                }
                self.accessories.get_mut(k)
            }
            SlotAddr::Equipment(i) => self.equipment.get_mut(i),
            SlotAddr::CraftGrid(i) => self.craft_grid.get_mut(i),
            SlotAddr::Offhand => Some(&mut self.offhand),
            SlotAddr::Container(i) => self.container.as_mut().and_then(|(_, s)| s.get_mut(i)),
        }
    }

    pub fn slot_accepts(&self, addr: SlotAddr, item: Item) -> bool {
        match addr {
            SlotAddr::Equipment(index) if index >= EQUIP_SLOTS => {
                accessory_slot(index - EQUIP_SLOTS).is_some_and(|d| d.accepts(item))
            }
            SlotAddr::Equipment(index) => {
                EquipSlot::from_index(index).is_some_and(|slot| item.equip_slot() == Some(slot))
            }
            SlotAddr::Hotbar(i) => i < HOTBAR_SLOTS,
            SlotAddr::Pack(i) => i < self.pack.len(),
            SlotAddr::CraftGrid(i) => i < CRAFT_SLOTS,
            SlotAddr::Offhand => true,
            SlotAddr::Container(i) => self.container.is_some() && i < super::containers::SLOTS,
        }
    }

    /// Total count of `item` across hotbar and backpack (plus craft_grid/cursor if `include_transient`).
    pub fn count_item(&self, item: Item) -> u32 {
        self.count_item_with_transient(item, true)
    }

    pub fn count_item_with_transient(&self, item: Item, include_transient: bool) -> u32 {
        let mut total = 0u32;
        for slot in self.hotbar.iter().chain(self.pack.iter()) {
            if let Some(stack) = slot
                && stack.item == item {
                    total = total.saturating_add(stack.count);
                }
        }
        if include_transient {
            for slot in &self.craft_grid {
                if let Some(stack) = slot
                    && stack.item == item {
                        total = total.saturating_add(stack.count);
                    }
            }
            if let Some(stack) = self.cursor
                && stack.item == item {
                    total = total.saturating_add(stack.count);
                }
        }
        total
    }

    /// Rune goggles are worn: runes show their element colours.
    pub fn rune_sight(&self) -> bool {
        self.equipment[EquipSlot::Head as usize]
            .is_some_and(|stack| stack.item == Item::Armor(EquipSlot::Head, ArmorTier::Runesight))
    }

    pub fn electrician_goggles(&self) -> bool {
        self.equipment[EquipSlot::Head as usize]
            .is_some_and(|stack| stack.item == Item::Armor(EquipSlot::Head, ArmorTier::Electrician))
    }

    pub fn armor_reduction(&self) -> f32 {
        self.armor_reduction_with_assemblies(&[])
    }

    pub fn armor_reduction_with_assemblies(&self, bank: &[engine_tools::ToolAssembly]) -> f32 {
        self.equipment
            .iter()
            .enumerate()
            .filter_map(|(slot, stack)| stack.map(|stack| (slot, stack.item)))
            .map(|(slot, item)| {
                let Item::Assembled { id, schema } = item else {
                    return item.armor_reduction();
                };
                let Some(assembly) = bank.get(usize::from(id)) else { return 0.0 };
                if !self.slot_accepts(SlotAddr::Equipment(slot), item) || assembly.is_broken()
                    || !engine_tools::PARTS.schemas.get(usize::from(schema)).is_some_and(|row| row.id == assembly.schema)
                {
                    return 0.0;
                }
                assembly.head_material().map_or(0.0, |plate| (0.02 + 0.02 * plate.props.hardness).clamp(0.02, 0.14))
            })
            .sum::<f32>()
            .clamp(0.0, 0.65)
    }

    pub fn armor_points(&self) -> u32 {
        (self.armor_reduction() * 20.0).round() as u32
    }

    pub fn mobility(&self) -> Mobility {
        let worn = |slot: EquipSlot| {
            self.equipment[slot as usize]
                .is_some_and(|s| s.item == Item::Armor(slot, ArmorTier::Kinetic))
        };
        Mobility { thrusters: worn(EquipSlot::Legs), wallrun: worn(EquipSlot::Feet) }
    }

    /// A craftable chest frame; legacy in-memory Kinetic frames still work.
    pub fn glide_frame(&self) -> bool {
        self.equipment[EquipSlot::Chest as usize]
            .is_some_and(|s| matches!(s.item, Item::Armor(EquipSlot::Chest, ArmorTier::Glider | ArmorTier::Kinetic)))
    }

    pub fn has_lumen_helm(&self) -> bool {
        self.equipment[EquipSlot::Head as usize]
            .is_some_and(|s| s.item == Item::Armor(EquipSlot::Head, ArmorTier::Lumen))
    }

    /// Remaining capacity for `item` across hotbar and backpack.
    pub fn remaining_capacity_for(&self, item: Item) -> u32 {
        let max = self.stack_limit(item);
        let mut cap = 0u32;
        for slot in self.hotbar.iter().chain(self.pack.iter()) {
            match slot {
                Some(existing) if existing.item == item && existing.count < max => {
                    cap = cap.saturating_add(max - existing.count);
                }
                None => {
                    cap = cap.saturating_add(max);
                }
                _ => {}
            }
        }
        cap
    }

    pub fn can_insert(&self, stack: ItemStack) -> bool {
        self.remaining_capacity_for(stack.item) >= stack.count
    }

    /// Inserts as much of `stack` as fits into hotbar/pack (matching partial stacks first, then empty slots).
    /// Returns `(inserted_count, remainder_count)`. Never loses or duplicates items.
    pub fn try_insert(&mut self, stack: ItemStack) -> (u32, u32) {
        if stack.count == 0 {
            return (0, 0);
        }
        let max = self.stack_limit(stack.item);
        self.auto_stack_item(stack.item);
        let mut remaining = stack.count;

        // Pass 1: merge into existing partial stacks (hotbar first, then pack).
        for slot in self.hotbar.iter_mut().chain(self.pack.iter_mut()) {
            if remaining == 0 {
                break;
            }
            if let Some(existing) = slot
                && existing.item == stack.item && existing.count < max {
                    let add = remaining.min(max - existing.count);
                    existing.count += add;
                    remaining -= add;
                }
        }

        // Pass 2: fill empty slots (hotbar first, then pack).
        for slot in self.hotbar.iter_mut().chain(self.pack.iter_mut()) {
            if remaining == 0 {
                break;
            }
            if slot.is_none() {
                let add = remaining.min(max);
                *slot = Some(ItemStack {
                    item: stack.item,
                    count: add,
                });
                remaining -= add;
            }
        }

        (stack.count - remaining, remaining)
    }

    /// Inserts into `pack` first, then `hotbar` (used when returning crafting/equipment items).
    pub fn try_insert_pack_first(&mut self, stack: ItemStack) -> (u32, u32) {
        if stack.count == 0 {
            return (0, 0);
        }
        let max = self.stack_limit(stack.item);
        self.auto_stack_item(stack.item);
        let mut remaining = stack.count;

        for slot in self.pack.iter_mut().chain(self.hotbar.iter_mut()) {
            if remaining == 0 {
                break;
            }
            if let Some(existing) = slot
                && existing.item == stack.item && existing.count < max {
                    let add = remaining.min(max - existing.count);
                    existing.count += add;
                    remaining -= add;
                }
        }

        for slot in self.pack.iter_mut().chain(self.hotbar.iter_mut()) {
            if remaining == 0 {
                break;
            }
            if slot.is_none() {
                let add = remaining.min(max);
                *slot = Some(ItemStack {
                    item: stack.item,
                    count: add,
                });
                remaining -= add;
            }
        }

        (stack.count - remaining, remaining)
    }

    /// Removes up to `amount` of `item` across pack and hotbar (only if all `amount` are available).
    pub fn remove_item(&mut self, item: Item, amount: u32) -> bool {
        if amount == 0 {
            return true;
        }
        if self.count_item(item) < amount {
            return false;
        }
        let mut remaining = amount;
        for slot in self
            .pack
            .iter_mut()
            .chain(self.hotbar.iter_mut())
            .chain(self.craft_grid.iter_mut())
        {
            if remaining == 0 {
                break;
            }
            if let Some(stack) = slot
                && stack.item == item {
                    let take = remaining.min(stack.count);
                    stack.count -= take;
                    remaining -= take;
                    if stack.count == 0 {
                        *slot = None;
                    }
                }
        }
        if remaining > 0
            && let Some(cursor) = &mut self.cursor
                && cursor.item == item {
                    let take = remaining.min(cursor.count);
                    cursor.count -= take;
                    remaining -= take;
                    if cursor.count == 0 {
                        self.cursor = None;
                    }
                }
        debug_assert_eq!(remaining, 0);
        true
    }

    /// Consumes 1 item from a specific hotbar slot if it matches `expected_item` (or any block/food).
    pub fn consume_from_hotbar(&mut self, slot_index: usize, expected: Item) -> bool {
        let Some(slot) = self.hotbar.get_mut(slot_index) else {
            return false;
        };
        if let Some(stack) = slot
            && stack.item == expected && stack.count > 0 {
                stack.count -= 1;
                if stack.count == 0 {
                    *slot = None;
                    self.refill_hotbar(slot_index, expected);
                }
                return true;
            }
        self.remove_item(expected, 1)
    }

    /// Hotbar slot holding `item` after a pick-block, or `None` when it is not carried.
    ///
    /// Order: a hotbar stack already holding it; else the largest pack stack moves
    /// to `selected` when empty, then the first empty hotbar slot; only with a
    /// full hotbar does it swap with `selected`, so a pick never displaces a
    /// held item needlessly.
    pub fn pick_into_hotbar(&mut self, item: Item, selected: usize) -> Option<usize> {
        if let Some(slot) = self.hotbar.iter().position(|s| s.is_some_and(|st| st.item == item)) {
            return Some(slot);
        }
        let (_, std::cmp::Reverse(from)) = self.pack.iter().enumerate()
            .filter_map(|(i, s)| s.filter(|s| s.item == item).map(|s| (s.count, std::cmp::Reverse(i))))
            .max()?;
        let selected = selected.min(HOTBAR_SLOTS - 1);
        let to = if self.hotbar[selected].is_none() {
            selected
        } else {
            self.hotbar.iter().position(Option::is_none).unwrap_or(selected)
        };
        self.swap_slot_with_hotbar(SlotAddr::Pack(from), to);
        Some(to)
    }

    /// Moves the smallest pack stack of `item` into the emptied hotbar slot.
    ///
    /// The whole stack moves, never a split, so tool wear follows it like a
    /// manual move. Other hotbar slots keep their layout.
    pub fn refill_hotbar(&mut self, slot_index: usize, item: Item) -> bool {
        if self.is_protected(SlotAddr::Hotbar(slot_index)) { return false; }
        if self.hotbar.get(slot_index).is_none_or(Option::is_some) {
            return false;
        }
        let source = self.pack.iter().enumerate()
            .filter(|(i, _)| !self.is_protected(SlotAddr::Pack(*i)))
            .filter_map(|(i, s)| s.filter(|s| s.item == item).map(|s| (s.count, i)))
            .min();
        let Some((_, i)) = source else { return false };
        self.hotbar[slot_index] = self.pack[i].take();
        true
    }

    /// Left-click interaction on `addr`: pick up, place, merge, or swap with `self.cursor`.
    pub fn click_slot(&mut self, addr: SlotAddr) {
        #[cfg(feature = "multiplayer")]
        let _net_record = crate::multiplayer::inventory::record(crate::multiplayer::inventory::Command::Click(addr));
        self.edit_slot(addr, false);
    }

    /// Split a stack, or place one item.
    pub fn right_click_slot(&mut self, addr: SlotAddr) {
        #[cfg(feature = "multiplayer")]
        let _net_record = crate::multiplayer::inventory::record(crate::multiplayer::inventory::Command::Right(addr));
        self.edit_slot(addr, true);
    }

    fn edit_slot(&mut self, addr: SlotAddr, split: bool) {
        let accepts = self.cursor.is_none_or(|s| self.slot_accepts(addr, s.item));
        if !accepts { return; }
        // Accessory slots hold one item; a held stack places one.
        let accessory = matches!(addr, SlotAddr::Equipment(i) if i >= EQUIP_SLOTS);
        let mut current = self.slot(addr);
        if accessory && current.is_some() && self.cursor.map(|s| s.item) == current.map(|s| s.item) {
            return;
        }
        let split = split || (accessory && self.cursor.is_some_and(|s| s.count > 1));
        if self.slot_mut(addr).is_none() { return; }
        self.edit_cursor_stack(&mut current, split);
        *self.slot_mut(addr).unwrap() = current;
    }

    /// Shared cursor gestures for inventory and external storage slots.
    pub(crate) fn edit_cursor_stack(&mut self, slot: &mut Option<ItemStack>, split: bool) {
        match (self.cursor, *slot) {
            (None, Some(mut stored)) if split => {
                let count = stored.count.div_ceil(2);
                stored.count -= count;
                *slot = (stored.count > 0).then_some(stored);
                self.cursor = Some(ItemStack::new(stored.item, count));
            }
            (Some(mut held), stored) if stored.is_none_or(|s| s.item == held.item) => {
                let count = stored.map_or(0, |s| s.count);
                let room = self.stack_limit(held.item).saturating_sub(count);
                let transfer = room.min(if split { 1 } else { held.count });
                if transfer == 0 { return; }
                *slot = Some(ItemStack::new(held.item, count + transfer));
                held.count -= transfer;
                self.cursor = (held.count > 0).then_some(held);
            }
            _ if !split => std::mem::swap(slot, &mut self.cursor),
            _ => {}
        }
    }

    /// Shift-click quick transfer between hotbar, backpack, equipment, and crafting grid.
    /// Preserves exact item counts; if target region is full, retains remaining items in the source slot.
    pub fn shift_click_slot(&mut self, addr: SlotAddr) -> bool {
        #[cfg(feature = "multiplayer")]
        let _net_record = crate::multiplayer::inventory::record(crate::multiplayer::inventory::Command::Shift(addr));
        let Some(mut stack) = self.slot(addr) else {
            return false;
        };

        if self.container.is_some() && matches!(addr, SlotAddr::Hotbar(_) | SlotAddr::Pack(_)) {
            let original = stack.count;
            let max = self.stack_limit(stack.item);
            let (_, slots) = self.container.as_mut().unwrap();
            for target in slots.iter_mut().filter(|s| s.is_some_and(|s| s.item == stack.item)) {
                let existing = target.as_mut().unwrap();
                let n = stack.count.min(max.saturating_sub(existing.count));
                existing.count += n; stack.count -= n;
            }
            for target in slots.iter_mut().filter(|s| s.is_none()) {
                let n = stack.count.min(max);
                if n > 0 { *target = Some(ItemStack::new(stack.item, n)); stack.count -= n; }
            }
            *self.slot_mut(addr).unwrap() = (stack.count > 0).then_some(stack);
            return stack.count < original;
        }
        // 1. If the item is armor and not already in Equipment, try moving to its matching Equipment slot first.
        if !matches!(addr, SlotAddr::Equipment(_))
            && let Some(equip_slot) = stack.item.equip_slot() {
                let equip_idx = equip_slot as usize;
                if self.equipment[equip_idx].is_none() {
                    self.equipment[equip_idx] = Some(ItemStack {
                        item: stack.item,
                        count: 1,
                    });
                    stack.count -= 1;
                    if let Some(src) = self.slot_mut(addr) {
                        *src = if stack.count > 0 { Some(stack) } else { None };
                    }
                    return true;
                }
            }

        let original_count = stack.count;
        let max = self.stack_limit(stack.item);

        match addr {
            SlotAddr::Hotbar(_) => {
                // Move from Hotbar -> Pack (merge first, then empty).
                for dst in &mut self.pack {
                    if stack.count == 0 {
                        break;
                    }
                    if let Some(existing) = dst
                        && existing.item == stack.item && existing.count < max {
                            let add = stack.count.min(max - existing.count);
                            existing.count += add;
                            stack.count -= add;
                        }
                }
                for dst in &mut self.pack {
                    if stack.count == 0 {
                        break;
                    }
                    if dst.is_none() {
                        let add = stack.count.min(max);
                        *dst = Some(ItemStack {
                            item: stack.item,
                            count: add,
                        });
                        stack.count -= add;
                    }
                }
            }
            SlotAddr::Pack(_) => {
                // Move from Pack -> Hotbar (merge first, then empty).
                for dst in &mut self.hotbar {
                    if stack.count == 0 {
                        break;
                    }
                    if let Some(existing) = dst
                        && existing.item == stack.item && existing.count < max {
                            let add = stack.count.min(max - existing.count);
                            existing.count += add;
                            stack.count -= add;
                        }
                }
                for dst in &mut self.hotbar {
                    if stack.count == 0 {
                        break;
                    }
                    if dst.is_none() {
                        let add = stack.count.min(max);
                        *dst = Some(ItemStack {
                            item: stack.item,
                            count: add,
                        });
                        stack.count -= add;
                    }
                }
            }
            SlotAddr::Equipment(_) | SlotAddr::CraftGrid(_) | SlotAddr::Offhand | SlotAddr::Container(_) => {
                let (_, rem) = self.try_insert_pack_first(stack);
                stack.count = rem;
            }
        }

        let moved = stack.count < original_count;
        if let Some(src) = self.slot_mut(addr) {
            *src = if stack.count > 0 { Some(stack) } else { None };
        }
        moved
    }

    /// Swaps a hovered slot with `hotbar[hotbar_idx]` when pressing keys `1–9`.
    pub fn swap_slot_with_hotbar(&mut self, addr: SlotAddr, hotbar_idx: usize) {
        #[cfg(feature = "multiplayer")]
        let _net_record = crate::multiplayer::inventory::record(crate::multiplayer::inventory::Command::Swap(addr,hotbar_idx));
        if hotbar_idx >= HOTBAR_SLOTS || addr == SlotAddr::Hotbar(hotbar_idx) {
            return;
        }
        let a = self.slot(addr);
        let b = self.hotbar[hotbar_idx];
        if let Some(stack_b) = b
            && !self.slot_accepts(addr, stack_b.item) {
                return;
            }
        if let Some(target) = self.slot_mut(addr) {
            *target = b;
            self.hotbar[hotbar_idx] = a;
        }
    }

    /// Double-click gather (Minecraft / Mouse Tweaks): pulls loose partial stacks of the held
    /// cursor item (or the item in `addr` if cursor is empty) into `self.cursor` up to its stack limit.
    pub fn gather_to_cursor(&mut self, addr: SlotAddr) {
        #[cfg(feature = "multiplayer")]
        let _net_record = crate::multiplayer::inventory::record(crate::multiplayer::inventory::Command::Gather(addr));
        if self.cursor.is_none()
            && let Some(stack) = self.slot(addr) {
                if let Some(slot) = self.slot_mut(addr) {
                    *slot = None;
                }
                self.cursor = Some(stack);
            }
        self.gather_matching_to_cursor();
    }

    pub(crate) fn gather_matching_to_cursor(&mut self) {
        let Some(mut cursor) = self.cursor else {
            return;
        };
        let max = self.stack_limit(cursor.item);
        if cursor.count >= max {
            return;
        }
        // Pull from partial stacks first so full stacks remain undisturbed unless needed.
        for partial_only in [true, false] {
            for slot in self
                .craft_grid
                .iter_mut()
                .chain(self.pack.iter_mut())
                .chain(self.hotbar.iter_mut())
                .chain(self.container.iter_mut().flat_map(|(_, slots)| slots.iter_mut()))
            {
                if cursor.count >= max {
                    break;
                }
                if let Some(st) = slot
                    && st.item == cursor.item && (!partial_only || st.count < max) {
                        let take = (max - cursor.count).min(st.count);
                        st.count -= take;
                        cursor.count += take;
                        if st.count == 0 {
                            *slot = None;
                        }
                    }
            }
        }
        self.cursor = Some(cursor);
    }

    /// Mouse Tweaks wheel interaction on `addr`:
    /// - `delta > 0` (scroll up): push 1 item from `addr` into the opposite inventory region (or cursor).
    /// - `delta < 0` (scroll down): pull 1 matching item into `addr` from the pack/hotbar (or cursor).
    pub fn wheel_slot(&mut self, addr: SlotAddr, delta: i32) {
        #[cfg(feature = "multiplayer")]
        let _net_record = crate::multiplayer::inventory::record(crate::multiplayer::inventory::Command::Wheel(addr,delta));
        if delta == 0 {
            return;
        }
        if self.cursor.is_some() {
            if delta < 0 {
                // Deposit 1 item from cursor into slot
                if self
                    .cursor
                    .is_some_and(|c| self.slot(addr).is_none_or(|s| s.item == c.item))
                {
                    self.right_click_slot(addr);
                }
            } else if let (Some(mut cursor), Some(mut slot_stack)) = (self.cursor, self.slot(addr))
            {
                // Pull 1 item from slot onto cursor
                let max = self.stack_limit(cursor.item);
                if cursor.item == slot_stack.item && cursor.count < max {
                    cursor.count += 1;
                    slot_stack.count -= 1;
                    if let Some(target) = self.slot_mut(addr) {
                        *target = if slot_stack.count > 0 {
                            Some(slot_stack)
                        } else {
                            None
                        };
                    }
                    self.cursor = Some(cursor);
                }
            }
            return;
        }

        if delta > 0 {
            // Scroll up: push 1 item from `addr` to opposite container
            let Some(mut src) = self.slot(addr) else {
                return;
            };
            let one = ItemStack {
                item: src.item,
                count: 1,
            };
            let max = self.stack_limit(src.item);
            let mut moved = false;
            match addr {
                SlotAddr::Hotbar(_) => {
                    for dst in &mut self.pack {
                        if let Some(ex) = dst
                            && ex.item == one.item && ex.count < max {
                                ex.count += 1;
                                moved = true;
                                break;
                            }
                    }
                    if !moved {
                        for dst in &mut self.pack {
                            if dst.is_none() {
                                *dst = Some(one);
                                moved = true;
                                break;
                            }
                        }
                    }
                }
                _ => {
                    for dst in &mut self.hotbar {
                        if let Some(ex) = dst
                            && ex.item == one.item && ex.count < max {
                                ex.count += 1;
                                moved = true;
                                break;
                            }
                    }
                    if !moved {
                        for dst in &mut self.hotbar {
                            if dst.is_none() {
                                *dst = Some(one);
                                moved = true;
                                break;
                            }
                        }
                    }
                }
            }
            if moved {
                src.count -= 1;
                if let Some(target) = self.slot_mut(addr) {
                    *target = if src.count > 0 { Some(src) } else { None };
                }
            }
        } else {
            // Scroll down: pull 1 matching item into `addr`
            let Some(mut dst_stack) = self.slot(addr) else {
                return;
            };
            let max = self.stack_limit(dst_stack.item);
            if dst_stack.count >= max {
                return;
            }
            let target_item = dst_stack.item;
            let mut found = false;
            match addr {
                SlotAddr::Hotbar(_) => {
                    for src in &mut self.pack {
                        if let Some(st) = src
                            && st.item == target_item {
                                st.count -= 1;
                                if st.count == 0 {
                                    *src = None;
                                }
                                found = true;
                                break;
                            }
                    }
                }
                _ => {
                    for src in self.pack.iter_mut().chain(self.hotbar.iter_mut()) {
                        if let Some(st) = src
                            && st.item == target_item {
                                st.count -= 1;
                                if st.count == 0 {
                                    *src = None;
                                }
                                found = true;
                                break;
                            }
                    }
                }
            }
            if found {
                dst_stack.count += 1;
                if let Some(target) = self.slot_mut(addr) {
                    *target = Some(dst_stack);
                }
            }
        }
    }

    /// Merges, sorts and compacts the pack; the hotbar keeps its layout.
    pub fn sort_pack(&mut self) {
        #[cfg(feature = "multiplayer")]
        let _net_record = crate::multiplayer::inventory::record(crate::multiplayer::inventory::Command::Sort);
        let voxel_m = self.voxel_m;
        let balance = self.balance;
        let mut movable: Vec<_> = self.pack.iter().enumerate()
            .filter(|(i, _)| !self.is_protected(SlotAddr::Pack(*i))).map(|(_, s)| *s).collect();
        sorting::sort_slots(&mut movable, |item| balance.limit(item, voxel_m));
        let mut sorted = movable.into_iter();
        for i in 0..self.pack.len() {
            if !self.is_protected(SlotAddr::Pack(i)) { self.pack[i] = sorted.next().flatten(); }
        }
    }

    /// Quick-Stacks backpack items into any existing matching partial stacks in the hotbar,
    /// then compacts the backpack.
    pub fn quick_stack_to_hotbar(&mut self) {
        #[cfg(feature = "multiplayer")]
        let _net_record = crate::multiplayer::inventory::record(crate::multiplayer::inventory::Command::Stack);
        for p_idx in 0..self.pack.len() {
            if self.is_protected(SlotAddr::Pack(p_idx)) { continue; }
            let Some(mut pack_st) = self.pack[p_idx] else {
                continue;
            };
            let max = self.stack_limit(pack_st.item);
            for (h_idx, h_slot) in self.hotbar.iter_mut().enumerate() {
                if self.protected & (1 << h_idx) != 0 { continue; }
                if pack_st.count == 0 {
                    break;
                }
                if let Some(hot_st) = h_slot
                    && hot_st.item == pack_st.item && hot_st.count < max {
                        let add = pack_st.count.min(max - hot_st.count);
                        hot_st.count += add;
                        pack_st.count -= add;
                    }
            }
            self.pack[p_idx] = if pack_st.count > 0 {
                Some(pack_st)
            } else {
                None
            };
        }
        self.auto_stack();
    }

    fn stash_stack(&mut self, stack: ItemStack) -> Option<ItemStack> {
        let (_, rem) = self.try_insert(stack);
        (rem > 0).then_some(ItemStack {
            item: stack.item,
            count: rem,
        })
    }

    /// Ctrl + Left-Click (or Ctrl + Shift + Click): Quick-transfers EVERY matching stack of the
    /// item in `addr` across that entire inventory region (Hotbar <-> Pack) in one action.
    pub fn ctrl_click_slot(&mut self, addr: SlotAddr) -> bool {
        #[cfg(feature = "multiplayer")]
        let _net_record = crate::multiplayer::inventory::record(crate::multiplayer::inventory::Command::Ctrl(addr));
        let Some(target_stack) = self.slot(addr) else {
            return false;
        };
        let target_item = target_stack.item;
        let mut any_moved = self.shift_click_slot(addr);
        match addr {
            SlotAddr::Hotbar(_) => {
                for i in 0..HOTBAR_SLOTS {
                    if self.hotbar[i].is_some_and(|s| s.item == target_item) {
                        any_moved |= self.shift_click_slot(SlotAddr::Hotbar(i));
                    }
                }
            }
            SlotAddr::Pack(_) => {
                for i in 0..self.pack.len() {
                    if self.pack[i].is_some_and(|s| s.item == target_item) {
                        any_moved |= self.shift_click_slot(SlotAddr::Pack(i));
                    }
                }
            }
            SlotAddr::CraftGrid(_) => {
                for i in 0..CRAFT_SLOTS {
                    if self.craft_grid[i].is_some_and(|s| s.item == target_item) {
                        any_moved |= self.shift_click_slot(SlotAddr::CraftGrid(i));
                    }
                }
            }
            SlotAddr::Equipment(_) | SlotAddr::Offhand | SlotAddr::Container(_) => {}
        }
        any_moved
    }

    /// Middle-click (clone / pick full stack): if cursor is empty and `addr` has an item,
    /// gathers a full stack of that item into `self.cursor`.
    pub fn middle_click_slot(&mut self, addr: SlotAddr) {
        #[cfg(feature = "multiplayer")]
        let _net_record = crate::multiplayer::inventory::record(crate::multiplayer::inventory::Command::Middle(addr));
        if self.cursor.is_none() && self.slot(addr).is_some() {
            self.gather_to_cursor(addr);
        }
    }

    /// Left-click-drag even distribution (Vanilla Minecraft / Mouse Tweaks):
    /// Splits `origin_stack` evenly across `visited_slots` and leaves any remainder on `self.cursor`.
    pub fn distribute_even_across(&mut self, origin: Option<ItemStack>, visited: &[SlotAddr]) {
        #[cfg(feature = "multiplayer")]
        let _net_record = crate::multiplayer::inventory::record(crate::multiplayer::inventory::Command::Distribute(visited.to_vec()));
        let Some(origin_stack) = origin else {
            return;
        };
        if visited.len() <= 1 {
            return;
        }
        // Filter to valid destination slots that are either empty or hold the same item below max_stack
        let max = self.stack_limit(origin_stack.item);
        let valid: Vec<SlotAddr> = visited
            .iter()
            .copied()
            .filter(|&addr| {
                self.slot_accepts(addr, origin_stack.item)
                    && self
                        .slot(addr)
                        .is_none_or(|s| s.item == origin_stack.item && s.count < max)
            })
            .collect();
        if valid.len() <= 1 {
            return;
        }
        let per_slot = (origin_stack.count / valid.len() as u32).max(1);
        let mut remaining = origin_stack.count;
        for addr in valid {
            if remaining == 0 {
                break;
            }
            let current = self.slot(addr).map_or(0, |s| s.count);
            let add = per_slot.min(remaining).min(max.saturating_sub(current));
            if add > 0 {
                if let Some(slot) = self.slot_mut(addr) {
                    *slot = Some(ItemStack {
                        item: origin_stack.item,
                        count: current + add,
                    });
                }
                remaining -= add;
            }
        }
        self.cursor = if remaining > 0 {
            Some(ItemStack {
                item: origin_stack.item,
                count: remaining,
            })
        } else {
            None
        };
    }

    /// Extracts either 1 item (`full_stack == false`) or the entire stack (`full_stack == true`)
    /// from `addr` so it can be dropped into the world.
    pub fn take_for_drop(&mut self, addr: SlotAddr, full_stack: bool) -> Option<ItemStack> {
        #[cfg(feature = "multiplayer")]
        let _net_record = crate::multiplayer::inventory::record(crate::multiplayer::inventory::Command::TakeDrop(addr,full_stack));
        let mut stack = self.slot(addr)?;
        if full_stack || stack.count <= 1 {
            if let Some(slot) = self.slot_mut(addr) {
                *slot = None;
            }
            Some(stack)
        } else {
            stack.count -= 1;
            if let Some(slot) = self.slot_mut(addr) {
                *slot = Some(stack);
            }
            Some(ItemStack {
                item: stack.item,
                count: 1,
            })
        }
    }

    /// Returns any held cursor stack or 2×2 crafting grid stacks back into the pack/hotbar when closing UI.
    /// If pack/hotbar are full, keeps remainder in `craft_grid` or `cursor` so zero items are ever lost.
    pub fn return_transient_to_pack(&mut self) {
        #[cfg(feature = "multiplayer")]
        let _net_record = crate::multiplayer::inventory::record(crate::multiplayer::inventory::Command::Return);
        let mut leftover: Vec<ItemStack> = Vec::new();
        if let Some(cursor) = self.cursor.take()
            && let Some(rest) = self.stash_stack(cursor) {
                leftover.push(rest);
            }
        let grid = std::mem::take(&mut self.craft_grid);
        for stack in grid.into_iter().flatten() {
            if let Some(rest) = self.stash_stack(stack) {
                leftover.push(rest);
            }
        }
        for rest in leftover {
            if let Some(slot) = self.craft_grid.iter_mut().find(|s| s.is_none()) {
                *slot = Some(rest);
            } else {
                self.cursor = Some(rest);
                break;
            }
        }
    }

    /// Evaluates the crafting grid and returns the matching recipe and how many
    /// batches it can produce. Away from a workbench only hand recipes match.
    /// Shaped rows are tried first, so a pattern wins over a shapeless kit
    /// that happens to use the same items.
    pub fn matching_grid_recipe(&self, bench: bool) -> Option<(&'static CraftingRecipe, u32)> {
        let usable = |r: &&CraftingRecipe| bench || !r.needs_bench();
        let shaped = all_recipes().iter().filter(|r| r.shaped()).filter(usable);
        if let Some(found) = shaped.into_iter().find_map(|r| self.shaped_batches(r).map(|b| (r, b))) {
            return Some(found);
        }
        let mut present: Vec<(Item, u32)> = Vec::new();
        for stack in self.craft_grid.iter().flatten() {
            if let Some(entry) = present.iter_mut().find(|(i, _)| *i == stack.item) {
                entry.1 += stack.count;
            } else {
                present.push((stack.item, stack.count));
            }
        }
        if present.is_empty() {
            return None;
        }
        for recipe in all_recipes() {
            if recipe.shaped() || recipe.ingredients.len() != present.len() || (!bench && recipe.needs_bench()) {
                continue;
            }
            let mut batches = u32::MAX;
            let mut all_match = true;
            for &(req_item, req_count) in recipe.ingredients {
                if let Some(&(_, have_count)) = present.iter().find(|(i, _)| *i == req_item) {
                    if have_count < req_count {
                        all_match = false;
                        break;
                    }
                    batches = batches.min(have_count / req_count);
                } else {
                    all_match = false;
                    break;
                }
            }
            if all_match && batches > 0 && batches != u32::MAX {
                return Some((recipe, batches));
            }
        }
        None
    }

    /// Crafts 1 batch from `craft_grid` onto `self.cursor` (or into inventory if `shift_to_pack`).
    /// Never consumes ingredients unless the output is guaranteed to fit without loss.
    pub fn craft_from_grid(&mut self, shift_to_pack: bool, bench: bool) -> Option<ItemStack> {
        self.craft_from_grid_with_output(CraftOutput::legacy(shift_to_pack), bench)
    }

    pub fn craft_from_grid_with_output(&mut self, target: CraftOutput, bench: bool) -> Option<ItemStack> {
        #[cfg(feature = "multiplayer")]
        let _net_record = crate::multiplayer::inventory::record(match target {
            CraftOutput::Inventory => crate::multiplayer::inventory::Command::CraftOnceToInventory,
            _ => crate::multiplayer::inventory::Command::Craft(target == CraftOutput::InventoryMax),
        });
        let batches_to_craft = self.grid_craft_batches_with_output(target, bench).ok()?;
        let (recipe, _) = self.matching_grid_recipe(bench)?;
        let out = recipe.output;
        // A shaped craft takes one item from every occupied cell per batch.
        if recipe.shaped() {
            for slot in &mut self.craft_grid {
                if let Some(stack) = slot {
                    stack.count -= batches_to_craft;
                    if stack.count == 0 {
                        *slot = None;
                    }
                }
            }
        }
        let summed = if recipe.shaped() { &[][..] } else { recipe.ingredients };
        for &(req_item, req_count) in summed {
            let mut needed = req_count * batches_to_craft;
            for slot in &mut self.craft_grid {
                if needed == 0 {
                    break;
                }
                if let Some(stack) = slot
                    && stack.item == req_item {
                        let take = needed.min(stack.count);
                        stack.count -= take;
                        needed -= take;
                        if stack.count == 0 {
                            *slot = None;
                        }
                    }
            }
            debug_assert_eq!(needed, 0);
        }

        let produced = ItemStack {
            item: out.item,
            count: out.count * batches_to_craft,
        };
        self.crafted = self.crafted.saturating_add(produced.count);
        self.journal_note(produced.item, Knowledge::Demonstrated);
        if target != CraftOutput::Cursor {
            let (inserted, leftover) = self.try_insert_pack_first(produced);
            debug_assert_eq!(leftover, 0);
            debug_assert_eq!(inserted, produced.count);
        } else {
            match &mut self.cursor {
                None => self.cursor = Some(produced),
                Some(cursor) => cursor.count += produced.count,
            }
        }
        Some(produced)
    }

    /// Stages `recipe` from the player's inventory into the crafting grid (the
    /// 2 × 2 corner away from a bench, all nine slots at one). Staging the
    /// recipe already in the grid adds one more batch, as the vanilla recipe
    /// book does. Returns `true` if the ingredients were available and staged.
    pub fn stage_recipe_into_grid(&mut self, recipe: &CraftingRecipe, bench: bool) -> bool {
        #[cfg(feature = "multiplayer")]
        let _net_record = crate::multiplayer::inventory::record(crate::multiplayer::inventory::Command::Stage(all_recipes().iter().position(|r| r==recipe).unwrap_or(usize::MAX)));
        let mut staged = self.clone();
        if !staged.stage_recipe_in_place(recipe, bench)
            || !staged.matching_grid_recipe(bench).is_some_and(|(matched, _)| matched == recipe) {
            return false;
        }
        *self = staged;
        true
    }

    fn stage_recipe_in_place(&mut self, recipe: &CraftingRecipe, bench: bool) -> bool {
        if recipe.needs_bench() && !bench {
            return false;
        }
        let staged = self
            .matching_grid_recipe(bench)
            .filter(|(r, _)| *r == recipe)
            .map_or(0, |(_, batches)| batches);
        // First return any existing craft_grid items to pack/hotbar if they fit.
        for i in 0..CRAFT_SLOTS {
            if let Some(stack) = self.craft_grid[i]
                && !self.can_insert(stack) {
                    return false;
                }
        }
        for i in 0..CRAFT_SLOTS {
            if let Some(stack) = self.craft_grid[i].take() {
                let (_, rem) = self.try_insert_pack_first(stack);
                if rem > 0 {
                    self.craft_grid[i] = Some(ItemStack {
                        item: stack.item,
                        count: rem,
                    });
                    return false;
                }
            }
        }

        [staged + 1, staged.max(1)].into_iter().any(|batches| self.place_recipe(recipe, bench, batches))
    }

    #[cfg(test)]
    pub fn encode(&self, bytes: &mut Vec<u8>) {
        self.encode_versioned(bytes, crate::world::storage::SAVE_VERSION);
    }
    /// Before save version 20: a 2 × 2 grid and 19 resource remainders.
    pub fn encode_versioned(&self, bytes: &mut Vec<u8>, version: u8) {
        let mut put = |n: u32| bytes.extend_from_slice(&n.to_le_bytes());
        let encode_slot = |slot: Option<ItemStack>, put: &mut dyn FnMut(u32)| {
            if let Some(stack) = slot {
                let (kind, payload) = stack.item.encode_u32();
                put(kind);
                put(payload);
                put(stack.count);
            } else {
                put(0);
                put(0);
                put(0);
            }
        };
        for slot in self.hotbar {
            encode_slot(slot, &mut put);
        }
        for &slot in &self.pack[..PACK_SLOTS] {
            encode_slot(slot, &mut put);
        }
        if version >= 42 { encode_slot(self.offhand, &mut put); }
        for slot in self.equipment {
            encode_slot(slot, &mut put);
        }
        if version >= 20 {
            for slot in self.craft_grid {
                encode_slot(slot, &mut put);
            }
        } else {
            for i in HAND_GRID {
                encode_slot(self.craft_grid[i], &mut put);
            }
        }
        encode_slot(self.cursor, &mut put);
        let resources = factory::resources_in_save(version);
        for &rem in &self.resource_remainders[..resources] {
            put(rem.min(63));
        }
        if version >= 45 {
            put(self.balance.code());
            put(self.overflow.len() as u32);
            for stack in &self.overflow { encode_slot(Some(*stack), &mut put); }
            put(self.protected as u32);
            put((self.protected >> 32) as u32);
            put(self.minimums.len() as u32);
            for &(item, count) in &self.minimums {
                let (kind, payload) = item.encode_u32();
                put(kind); put(payload); put(count);
            }
        }
        if version >= super::storage::PACK_AUGMENT_VERSION {
            let extra = &self.pack[PACK_SLOTS..];
            put(extra.len() as u32);
            for &slot in extra {
                encode_slot(slot, &mut put);
            }
        }
        if version >= super::storage::ACCESSORY_SLOT_VERSION {
            // Keyed by slot ID so a reordered or edited schema keeps each item.
            let filled: Vec<(&str, ItemStack)> = self
                .accessories
                .iter()
                .enumerate()
                .filter_map(|(k, s)| Some((accessory_slot(k)?.id(), (*s)?)))
                .collect();
            put(filled.len() as u32);
            for (id, stack) in filled {
                put(id.len() as u32);
                for b in id.bytes() {
                    put(u32::from(b));
                }
                encode_slot(Some(stack), &mut put);
            }
        }
    }

    #[cfg(test)]
    pub fn decode(read: &mut impl FnMut() -> anyhow::Result<u32>) -> anyhow::Result<Self> {
        Self::decode_at_scale(read, 1.0)
    }
    #[cfg(test)]
    pub fn decode_at_scale(
        read: &mut impl FnMut() -> anyhow::Result<u32>,
        voxel_m: f32,
    ) -> anyhow::Result<Self> {
        Self::decode_versioned(read, voxel_m, crate::world::storage::SAVE_VERSION)
    }
    /// Saves before version 20 hold a 2 × 2 grid and 19 resource remainders.
    pub fn decode_versioned(
        read: &mut impl FnMut() -> anyhow::Result<u32>,
        voxel_m: f32,
        version: u8,
    ) -> anyhow::Result<Self> {
        use anyhow::ensure;
        let mut inv = Self::empty();
        inv.voxel_m = voxel_m;
        let decode_slot =
            |read: &mut dyn FnMut() -> anyhow::Result<u32>| -> anyhow::Result<Option<ItemStack>> {
                let kind = read()?;
                let payload = read()?;
                let count = read()?;
                if kind == 0 {
                    ensure!(payload == 0 && count == 0, "Non-zero empty survival slot");
                    return Ok(None);
                }
                let item = Item::decode_u32(kind, payload)?;
                ensure!(
                    (1..=1_048_576).contains(&count),
                    "Survival stack count {count} exceeds limit {} for {:?}",
                    item.max_stack(),
                    item
                );
                Ok(Some(ItemStack { item, count }))
            };

        for slot in &mut inv.hotbar {
            *slot = decode_slot(read)?;
        }
        for slot in &mut inv.pack {
            *slot = decode_slot(read)?;
        }
        if version >= 42 { inv.offhand = decode_slot(read)?; }
        for i in 0..inv.equipment.len() {
            let decoded = decode_slot(read)?;
            if let Some(stack) = decoded {
                ensure!(
                    inv.slot_accepts(SlotAddr::Equipment(i), stack.item),
                    "Invalid item in survival equipment slot {i}"
                );
            }
            inv.equipment[i] = decoded;
        }
        if version >= 20 {
            for slot in &mut inv.craft_grid {
                *slot = decode_slot(read)?;
            }
        } else {
            for i in HAND_GRID {
                inv.craft_grid[i] = decode_slot(read)?;
            }
        }
        inv.cursor = decode_slot(read)?;
        let resources = factory::resources_in_save(version);
        for rem in &mut inv.resource_remainders[..resources] {
            let v = read()?;
            ensure!(v < 64, "Invalid survival resource remainder");
            *rem = v;
        }
        if version >= 45 {
            inv.balance = stacks::Balance::decode(read()?)?;
            let count = read()?;
            ensure!(count <= super::block_data::MAX_ENTRIES as u32 * 54u32, "Too many overflow stacks");
            for _ in 0..count { inv.overflow.push(decode_slot(read)?.ok_or_else(|| anyhow::anyhow!("Empty overflow stack"))?); }
            inv.protected = u64::from(read()?) | (u64::from(read()?) << 32);
            let count = read()?;
            ensure!(count <= 256, "Too many inventory minimums");
            for _ in 0..count {
                let item = Item::decode_u32(read()?, read()?)?;
                inv.minimums.push((item, read()?));
            }
        }
        if version >= super::storage::PACK_AUGMENT_VERSION {
            let size = PACK_SLOTS.checked_add(read()? as usize)
                .ok_or_else(|| anyhow::anyhow!("Invalid pack size"))?;
            ensure!(valid_pack_size(size), "Invalid pack size");
            while inv.pack.len() < size {
                inv.pack.push(decode_slot(read)?);
            }
        }
        if version >= super::storage::ACCESSORY_SLOT_VERSION {
            let count = read()?;
            ensure!(count <= 256, "Too many accessory entries");
            for _ in 0..count {
                let len = read()?;
                ensure!((1..=64).contains(&len), "Invalid accessory slot ID");
                let mut id = String::with_capacity(len as usize);
                for _ in 0..len {
                    let b = u8::try_from(read()?).map_err(|_| anyhow::anyhow!("Invalid accessory slot ID"))?;
                    id.push(char::from(b));
                }
                let stack = decode_slot(read)?.ok_or_else(|| anyhow::anyhow!("Empty accessory entry"))?;
                // A slot removed from the schema returns its item as recoverable overflow.
                let k = accessory_slots().position(|d| d.id() == id);
                match k.filter(|&k| inv.slot_accepts(SlotAddr::Equipment(EQUIP_SLOTS + k), stack.item)) {
                    Some(k) if inv.slot(SlotAddr::Equipment(EQUIP_SLOTS + k)).is_none() => {
                        if let Some(slot) = inv.slot_mut(SlotAddr::Equipment(EQUIP_SLOTS + k)) {
                            *slot = Some(stack);
                        }
                    }
                    _ => inv.overflow.push(stack),
                }
            }
        }
        Ok(inv)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaled_stacks_survive_transfers_save_and_retrieval() {
        let item = Item::Block(BlockId::Stone);
        let base = item.max_stack();
        for (voxel_m, capacity) in [(1.0, base), (0.5, base * 8), (0.25, base * 64)] {
            let mut inv = SurvivalInventory::empty();
            inv.voxel_m = voxel_m;
            assert_eq!(inv.stack_limit(item), capacity);
            assert_eq!(
                inv.try_insert(ItemStack {
                    item,
                    count: capacity
                }),
                (capacity, 0)
            );
            assert_eq!(inv.hotbar.iter().flatten().count(), 1);
            inv.shift_click_slot(SlotAddr::Hotbar(0));
            assert_eq!(inv.pack[0].unwrap().count, capacity);
            inv.right_click_slot(SlotAddr::Pack(0));
            inv.click_slot(SlotAddr::Pack(0));
            assert_eq!(inv.pack[0].unwrap().count, capacity);
            let mut bytes = Vec::new();
            inv.encode(&mut bytes);
            let mut words = bytes.chunks_exact(4);
            let mut restored = SurvivalInventory::decode_at_scale(
                &mut || {
                    Ok(u32::from_le_bytes(
                        words.next().unwrap().try_into().unwrap(),
                    ))
                },
                voxel_m,
            )
            .unwrap();
            let stack = restored.pack[0].take().unwrap();
            restored.dropped.push(DroppedStack {
                pos: glam::Vec3::ZERO,
                stack,
            });
            assert!(!restored.retrieve_nearby(glam::Vec3::splat(5.0)));
            assert!(restored.retrieve_nearby(glam::Vec3::ZERO));
            assert_eq!(restored.count_item(item), capacity);
            assert!(restored.dropped.is_empty());
        }
    }

    #[test]
    fn stack_insertion_merges_partials_and_clamps_overflow() {
        let mut inv = SurvivalInventory::empty();
        let max = Item::Block(BlockId::Stone).max_stack();
        inv.hotbar[0] = Some(ItemStack::new(Item::Block(BlockId::Stone), max - 14));
        let (inserted, rem) = inv.try_insert(ItemStack::new(Item::Block(BlockId::Stone), 30));
        assert_eq!(inserted, 30);
        assert_eq!(rem, 0);
        assert_eq!(inv.hotbar[0].unwrap().count, max);
        assert_eq!(inv.hotbar[1].unwrap().count, 16);

        // Fill all remaining slots to test overflow protection.
        for slot in inv.hotbar.iter_mut().chain(inv.pack.iter_mut()) {
            *slot = Some(ItemStack::new(Item::Block(BlockId::Dirt), 64));
        }
        inv.hotbar[0] = Some(ItemStack::new(Item::Block(BlockId::Stone), max - 4));
        let (inserted, rem) = inv.try_insert(ItemStack::new(Item::Block(BlockId::Stone), 10));
        assert_eq!(inserted, 4);
        assert_eq!(rem, 6);
        assert_eq!(inv.hotbar[0].unwrap().count, max);
    }

    #[test]
    fn click_split_and_shift_transfer_preserve_item_counts() {
        let mut inv = SurvivalInventory::empty();
        inv.hotbar[0] = Some(ItemStack::new(Item::Block(BlockId::Log), 15));

        // Right-click picks up half (8), leaving 7.
        inv.right_click_slot(SlotAddr::Hotbar(0));
        assert_eq!(inv.cursor.unwrap().count, 8);
        assert_eq!(inv.hotbar[0].unwrap().count, 7);

        // Place cursor into Pack(0), then right-click Pack(1) after picking up again.
        inv.click_slot(SlotAddr::Pack(0));
        assert!(inv.cursor.is_none());
        assert_eq!(inv.pack[0].unwrap().count, 8);

        // Shift-click Pack(0) merges back into Hotbar(0) -> 7 + 8 = 15.
        assert!(inv.shift_click_slot(SlotAddr::Pack(0)));
        assert!(inv.pack[0].is_none());
        assert_eq!(inv.hotbar[0].unwrap().count, 15);
    }

    #[test]
    fn armor_shift_clicks_to_matching_equipment_slot() {
        let mut inv = SurvivalInventory::empty();
        let helm = Item::Armor(EquipSlot::Head, ArmorTier::Copper);
        inv.pack[3] = Some(ItemStack::new(helm, 1));
        assert!(inv.shift_click_slot(SlotAddr::Pack(3)));
        assert!(inv.pack[3].is_none());
        assert_eq!(inv.equipment[0].unwrap().item, helm);
        assert!(inv.armor_reduction() > 0.0);
    }

    #[test]
    fn crafting_2x2_consumes_exact_ingredients_and_prevents_loss() {
        let mut inv = SurvivalInventory::empty();
        inv.craft_grid[0] = Some(ItemStack::new(Item::Block(BlockId::Log), 2));
        let (recipe, batches) = inv.matching_grid_recipe(false).expect("Log should match planks");
        assert_eq!(recipe.output.item, Item::Block(BlockId::Planks));
        assert_eq!(batches, 2);

        let crafted = inv
            .craft_from_grid(false, false)
            .expect("Should craft 1 batch to cursor");
        assert_eq!(crafted.count, 4);
        assert_eq!(inv.cursor.unwrap().count, 4);
        assert_eq!(inv.craft_grid[0].unwrap().count, 1);
    }

    #[test]
    fn machine_kits_need_the_workbench_grid() {
        let mut inv = SurvivalInventory::empty();
        // Coal generator: 2 copper + 2 iron ingots.
        inv.craft_grid[0] = Some(ItemStack::new(Item::Resource(6), 2));
        inv.craft_grid[1] = Some(ItemStack::new(Item::Resource(8), 2));
        assert!(inv.matching_grid_recipe(false).is_none());
        let (recipe, _) = inv.matching_grid_recipe(true).expect("bench crafts the generator");
        assert_eq!(recipe.output.item, Item::Block(BlockId::CoalGenerator));
        assert!(recipe.needs_bench());
    }

    #[test]
    fn staging_by_hand_stays_in_the_two_by_two_corner() {
        let mut inv = SurvivalInventory::empty();
        inv.pack[0] = Some(ItemStack::new(Item::Block(BlockId::Planks), 8));
        let bench = all_recipes()
            .iter()
            .find(|r| r.output.item == Item::Block(BlockId::Workbench))
            .unwrap();
        assert!(inv.stage_recipe_into_grid(bench, false));
        for (i, slot) in inv.craft_grid.iter().enumerate() {
            assert_eq!(slot.is_some(), HAND_GRID.contains(&i), "slot {i}");
        }
    }

    #[test]
    fn version_19_grid_lands_in_the_hand_corner() {
        let mut inv = SurvivalInventory::empty();
        inv.craft_grid[4] = Some(ItemStack::new(Item::Block(BlockId::Log), 3));
        let mut bytes = Vec::new();
        inv.encode_versioned(&mut bytes, 19);
        // Exercise the actual legacy writer, independent of current slot layout.
        let words: Vec<u32> = bytes
            .chunks_exact(4)
            .map(|w| u32::from_le_bytes(w.try_into().unwrap()))
            .collect();
        let mut it = words.into_iter();
        let back = SurvivalInventory::decode_versioned(&mut || Ok(it.next().unwrap()), 1.0, 19)
            .unwrap();
        assert!(it.next().is_none());
        assert_eq!(back.craft_grid[4].unwrap().count, 3);
    }

    #[test]
    fn kinetic_rigs_grant_mobility_and_round_trip() {
        let mut inv = SurvivalInventory::empty();
        assert_eq!(inv.mobility(), Mobility::default());
        let greaves = Item::Armor(EquipSlot::Legs, ArmorTier::Kinetic);
        let boots = Item::Armor(EquipSlot::Feet, ArmorTier::Kinetic);
        inv.equipment[EquipSlot::Legs as usize] = Some(ItemStack::new(greaves, 1));
        assert_eq!(inv.mobility(), Mobility { thrusters: true, wallrun: false });
        inv.equipment[EquipSlot::Feet as usize] = Some(ItemStack::new(boots, 1));
        assert_eq!(inv.mobility(), Mobility::ALL);
        for item in [greaves, boots] {
            let (kind, payload) = item.encode_u32();
            assert_eq!(Item::decode_u32(kind, payload).unwrap(), item);
        }
        // A kinetic chest piece is not a real item.
        let (kind, payload) = Item::Armor(EquipSlot::Chest, ArmorTier::Kinetic).encode_u32();
        assert!(Item::decode_u32(kind, payload).is_err());
    }

    #[test]
    fn encode_decode_roundtrip_preserves_inventory() {
        let mut inv = SurvivalInventory::new_starter();
        inv.pack[5] = Some(ItemStack::new(Item::Resource(6), 42));
        inv.equipment[0] = Some(ItemStack::new(
            Item::Armor(EquipSlot::Head, ArmorTier::Lumen),
            1,
        ));
        inv.resource_remainders[0] = 24;

        let mut bytes = Vec::new();
        inv.encode(&mut bytes);
        let mut offset = 0usize;
        let decoded = SurvivalInventory::decode(&mut || {
            let word = u32::from_le_bytes(bytes[offset..offset + 4].try_into()?);
            offset += 4;
            Ok(word)
        })
        .expect("decode should succeed");

        assert_eq!(decoded.hotbar, inv.hotbar);
        assert_eq!(decoded.pack, inv.pack);
        assert_eq!(decoded.equipment, inv.equipment);
        assert_eq!(decoded.resource_remainders, inv.resource_remainders);
    }

    #[test]
    fn mouse_tweaks_gather_wheel_sort_and_quick_stack() {
        let mut inv = SurvivalInventory::empty();
        let stone = Item::Block(BlockId::Stone);
        let wood = Item::Block(BlockId::Log);
        inv.pack[0] = Some(ItemStack::new(stone, 12));
        inv.pack[5] = Some(ItemStack::new(stone, 18));
        inv.pack[9] = Some(ItemStack::new(wood, 7));

        // Double-click gather collects partial stone stacks into cursor (12 + 18 = 30)
        inv.gather_to_cursor(SlotAddr::Pack(0));
        assert_eq!(inv.cursor, Some(ItemStack::new(stone, 30)));
        assert!(inv.pack[0].is_none());
        assert!(inv.pack[5].is_none());

        // Mouse wheel down (-1) deposits 1 item from cursor into Pack(0); up (+1) pulls 1 back
        inv.wheel_slot(SlotAddr::Pack(0), -1);
        assert_eq!(inv.pack[0], Some(ItemStack::new(stone, 1)));
        assert_eq!(inv.cursor, Some(ItemStack::new(stone, 29)));
        inv.wheel_slot(SlotAddr::Pack(0), 1);
        assert!(inv.pack[0].is_none());
        assert_eq!(inv.cursor, Some(ItemStack::new(stone, 30)));

        // Place cursor into Pack(12) and test sort_pack + quick_stack_to_hotbar
        inv.click_slot(SlotAddr::Pack(12));
        inv.pack[20] = Some(ItemStack::new(stone, 10));
        inv.sort_pack();
        // Pack should now be compacted into two slots (stone=40, wood=7)
        assert_eq!(inv.count_item(stone), 40);
        assert_eq!(inv.count_item(wood), 7);
        assert!(inv.pack[0].is_some());
        assert!(inv.pack[1].is_some());
        assert!(inv.pack[2].is_none());

        // Quick-stack merges matching pack items into existing hotbar partial stacks
        inv.hotbar[2] = Some(ItemStack::new(stone, 10));
        inv.quick_stack_to_hotbar();
        assert_eq!(inv.hotbar[2], Some(ItemStack::new(stone, 50)));
        assert_eq!(inv.count_item(stone), 50);

        // Ctrl-click transfers all matching stacks across regions at once
        inv.hotbar[3] = Some(ItemStack::new(stone, 14));
        assert!(inv.ctrl_click_slot(SlotAddr::Hotbar(2)));
        assert!(inv.hotbar[2].is_none());
        assert!(inv.hotbar[3].is_none());
        assert_eq!(inv.count_item(stone), 64);

        // Middle-click gathers a full stack & left-drag splits evenly across visited slots
        let stone_slot = inv
            .pack
            .iter()
            .position(|s| s.is_some_and(|st| st.item == stone))
            .unwrap();
        inv.middle_click_slot(SlotAddr::Pack(stone_slot));
        assert_eq!(inv.cursor, Some(ItemStack::new(stone, 64)));
        let origin = inv.cursor.take();
        inv.distribute_even_across(
            origin,
            &[
                SlotAddr::Hotbar(0),
                SlotAddr::Hotbar(1),
                SlotAddr::Hotbar(2),
            ],
        );
        assert_eq!(inv.hotbar[0], Some(ItemStack::new(stone, 21)));
        assert_eq!(inv.hotbar[1], Some(ItemStack::new(stone, 21)));
        assert_eq!(inv.hotbar[2], Some(ItemStack::new(stone, 21)));
        assert_eq!(inv.cursor, Some(ItemStack::new(stone, 1)));

        let hotbar = SlotAddr::Hotbar(0);
        let pack = SlotAddr::Pack(0);
        assert_eq!(
            pointer_release(false, Some(hotbar), Some(hotbar), 0),
            PointerRelease::Keep
        );
        assert_eq!(
            pointer_release(false, Some(hotbar), Some(pack), 0),
            PointerRelease::Place(pack)
        );
        assert_eq!(
            pointer_release(false, Some(hotbar), None, 0),
            PointerRelease::Drop
        );
        assert_eq!(
            pointer_release(true, Some(hotbar), Some(hotbar), 1),
            PointerRelease::Place(hotbar)
        );
        assert_eq!(
            pointer_release(true, Some(hotbar), Some(pack), 3),
            PointerRelease::Distribute
        );
        // Releasing an untouched drag away from the grid throws the stack.
        assert_eq!(
            pointer_release(true, Some(hotbar), None, 0),
            PointerRelease::Drop
        );
        // After partially distributing, an off-grid release keeps the remainder.
        assert_eq!(
            pointer_release(true, Some(hotbar), None, 1),
            PointerRelease::Keep
        );
    }
}

#[cfg(test)]
mod recipe_table {
    use super::*;

    /// Serialising the loaded tables reproduces the file (minus its comment
    /// header), so the file is the single source of truth.
    #[test]
    fn recipes_ron_round_trips() {
        let text = ron::ser::to_string_pretty(&RECIPES.rows(), ron::ser::PrettyConfig::new()).unwrap().replace('\r', "");
        let file = RECIPES_RON.replace('\r', "");
        let body = match file.find("\n(\n") {
            Some(i) => &file[i + 1..],
            None => file.as_str(),
        };
        let (a, b) = (text.trim_end(), body.trim_end());
        if a != b {
            let i = a.bytes().zip(b.bytes()).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
            let lo = i.saturating_sub(60);
            panic!(
                "assets/recipes.ron differs from the loaded tables at byte {i}; run `cargo test dump_recipes_ron -- --ignored`.\n table: {:?}\n  file: {:?}",
                &a[lo..(i + 60).min(a.len())],
                &b[lo..(i + 60).min(b.len())]
            );
        }
    }

    /// Rewrites assets/recipes.ron from the loaded tables (keeps the header).
    #[test]
    #[ignore = "writes assets/recipes.ron"]
    fn dump_recipes_ron() {
        let header = RECIPES_RON.find("\n(").map_or("", |i| &RECIPES_RON[..=i]);
        let text = ron::ser::to_string_pretty(&RECIPES.rows(), ron::ser::PrettyConfig::new()).unwrap();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/recipes.ron");
        std::fs::write(path, format!("{header}{text}")).unwrap();
    }
}
