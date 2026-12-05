//! Grip rows of `assets/traversal.ron`, keyed by the boots' armour tier.
use crate::world::{
    World,
    inventory::{ArmorTier, EquipSlot, Item},
};
use serde::Deserialize;
use std::sync::OnceLock;

const TABLE_RON: &str = include_str!("../../../../../assets/traversal.ron");

/// One `magnetic_boots` row of `assets/traversal.ron`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grip {
    pub tier: String,
    pub min_conductivity: f32,
    pub pace: f32,
    pub attach_seconds: f32,
    pub release_seconds: f32,
    pub turn_rate: f32,
    pub reach: f32,
    pub ceilings: bool,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Table {
    magnetic_boots: Vec<Grip>,
}

/// Rows keyed by the armour tier they name. A broken table logs once and
/// leaves every boot without a grip.
fn rows() -> &'static [(ArmorTier, Grip)] {
    static ROWS: OnceLock<Vec<(ArmorTier, Grip)>> = OnceLock::new();
    ROWS.get_or_init(|| {
        let table = ron::from_str::<Table>(TABLE_RON).unwrap_or_else(|e| {
            eprintln!("[traversal] assets/traversal.ron: {e}");
            Table::default()
        });
        table
            .magnetic_boots
            .into_iter()
            .filter_map(|grip| {
                let tier = (0..=u8::MAX)
                    .filter_map(ArmorTier::from_u8)
                    .find(|t| format!("{t:?}") == grip.tier);
                if tier.is_none() {
                    eprintln!("[traversal] assets/traversal.ron: unknown armour tier {:?}", grip.tier);
                }
                tier.map(|t| (t, grip))
            })
            .collect()
    })
}

/// The grip of a pair of boots, if that tier has one.
pub fn grip_of(tier: ArmorTier) -> Option<&'static Grip> {
    rows().iter().find(|(t, _)| *t == tier).map(|(_, g)| g)
}

pub(super) fn worn(world: &World) -> Option<&'static Grip> {
    match world.inventory.equipment[EquipSlot::Feet as usize]?.item {
        Item::Armor(EquipSlot::Feet, tier) => grip_of(tier),
        _ => None,
    }
}
