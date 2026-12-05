//! Avatar appearance: a part id per slot plus palette indices, checked against assets/avatar_parts.ron.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Appearance {
    pub head: u8,
    pub body: u8,
    pub accessory: u8,
    pub primary: u8,
    pub secondary: u8,
}

/// Number of choices per slot.
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct PartCatalog {
    pub heads: u8,
    pub bodies: u8,
    pub accessories: u8,
    pub palettes: u8,
}

impl Default for PartCatalog {
    fn default() -> Self {
        Self { heads: 1, bodies: 1, accessories: 1, palettes: 1 }
    }
}

impl PartCatalog {
    /// Reads the bundled table; a damaged table falls back to one choice per slot.
    pub fn bundled() -> Self {
        ron::from_str(include_str!("../../../../assets/avatar_parts.ron")).unwrap_or_default()
    }
}

impl Appearance {
    /// Any id outside the catalogue becomes 0, the default look.
    pub fn validate(&self, cat: &PartCatalog) -> Appearance {
        let fit = |v: u8, n: u8| if v < n { v } else { 0 };
        Appearance {
            head: fit(self.head, cat.heads),
            body: fit(self.body, cat.bodies),
            accessory: fit(self.accessory, cat.accessories),
            primary: fit(self.primary, cat.palettes),
            secondary: fit(self.secondary, cat.palettes),
        }
    }

    /// Seeded FNV-1a over the five ids.
    pub fn hash(&self) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in [self.head, self.body, self.accessory, self.primary, self.secondary] {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h
    }
}
