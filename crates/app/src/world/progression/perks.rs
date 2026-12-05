//! Perk tree rows from `assets/constellations.ron`, bought with experience points.
use std::sync::LazyLock;

const RON: &str = include_str!("../../../../../assets/constellations.ron");

#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct Perk {
    pub name: String,
    pub cost_xp: u32,
    pub requires: Option<u8>,
    pub drain_pct: u32,
    pub xp_pct: u32,
    /// Perks sharing a group are mutually exclusive; `None` stacks freely.
    #[serde(default)]
    pub exclusive_group: Option<String>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Table {
    pub perks: Vec<Perk>,
}

pub static TABLE: LazyLock<Table> = LazyLock::new(|| {
    ron::from_str(RON).unwrap_or_else(|error| {
        eprintln!("[progression] assets/constellations.ron: {error}");
        Table::default()
    })
});

/// Bits of `mask` that name a real row.
pub fn valid_mask() -> u32 {
    let n = TABLE.perks.len().min(32) as u32;
    if n >= 32 { u32::MAX } else { (1u32 << n) - 1 }
}

/// Summed percent of the unlocked perks, by selector.
pub fn total_pct(mask: u32, pick: fn(&Perk) -> u32) -> u32 {
    TABLE.perks.iter().enumerate().take(32).filter(|(i, _)| mask >> i & 1 == 1).map(|(_, p)| pick(p)).sum()
}

/// Buys perk `index`: needs its prerequisite and enough XP. Returns whether it was bought.
pub fn buy(state: &mut super::State, index: usize) -> bool {
    let Some(p) = TABLE.perks.get(index).filter(|_| index < 32) else { return false };
    if state.perks >> index & 1 == 1 || state.xp < p.cost_xp {
        return false;
    }
    if p.requires.is_some_and(|r| state.perks >> r.min(31) & 1 == 0) {
        return false;
    }
    if let Some(group) = &p.exclusive_group {
        let clash = TABLE.perks.iter().enumerate().take(32).any(|(i, o)| {
            i != index && state.perks >> i & 1 == 1 && o.exclusive_group.as_ref() == Some(group)
        });
        if clash {
            return false;
        }
    }
    state.xp -= p.cost_xp;
    state.perks |= 1 << index;
    true
}
