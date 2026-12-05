//! Stable string keys for numbered items, from `assets/items.ron`. Saves keep the numbers.
use crate::world::inventory::Item;
use std::collections::HashMap;
use std::sync::OnceLock;

const RON: &str = include_str!("../../../../assets/items.ron");

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
pub enum ItemFamily {
    Tool,
    Weapon,
    Resource,
}

#[derive(Clone, Debug, serde::Deserialize)]
pub struct ItemDef {
    pub key: String,
    pub kind: ItemFamily,
    pub num: u8,
    pub name: String,
}

impl ItemDef {
    pub fn item(&self) -> Item {
        match self.kind {
            ItemFamily::Tool => Item::Tool(self.num),
            ItemFamily::Weapon => Item::Weapon(self.num),
            ItemFamily::Resource => Item::Resource(self.num),
        }
    }
}

#[derive(Debug, Default)]
pub struct ItemKeys {
    by_key: HashMap<String, Item>,
    by_item: HashMap<Item, String>,
}

impl ItemKeys {
    pub fn parse(text: &str) -> Result<Self, String> {
        let defs: Vec<ItemDef> = ron::from_str(text).map_err(|e| format!("assets/items.ron: {e}"))?;
        let mut keys = Self::default();
        for def in &defs {
            let item = def.item();
            if keys.by_key.insert(def.key.clone(), item).is_some() {
                return Err(format!("assets/items.ron: duplicate key {}", def.key));
            }
            if keys.by_item.insert(item, def.key.clone()).is_some() {
                return Err(format!("assets/items.ron: duplicate number for key {}", def.key));
            }
        }
        Ok(keys)
    }

    pub fn get() -> &'static ItemKeys {
        static KEYS: OnceLock<ItemKeys> = OnceLock::new();
        KEYS.get_or_init(|| {
            let keys = Self::parse(RON).unwrap_or_else(|error| {
                eprintln!("[items] {error}");
                Self::default()
            });
            let defs: Vec<ItemDef> = ron::from_str(RON).unwrap_or_default();
            for def in &defs {
                if def.item().name() != def.name {
                    eprintln!("[items] key {}: name differs from the in-game name", def.key);
                }
            }
            keys
        })
    }

    pub fn resolve(&self, key: &str) -> Option<Item> {
        self.by_key.get(key).copied()
    }

    pub fn key_of(&self, item: Item) -> Option<&str> {
        self.by_item.get(&item).map(String::as_str)
    }
}
