//! Faction reputation tiers and unlock lists (assets/reputation.ron).
use serde::Deserialize;

#[derive(Clone, Debug, Deserialize)]
pub struct Tier {
    pub faction: String,
    pub tier: String,
    pub min: i32,
    pub unlocks: Vec<String>,
}

const SRC: &str = include_str!("../../../assets/reputation.ron");

pub static TIERS: std::sync::LazyLock<Vec<Tier>> =
    std::sync::LazyLock::new(|| ron::from_str(SRC).unwrap_or_default());

/// Highest tier of `faction` whose threshold `value` reaches.
pub fn tier_for(faction: &str, value: i32) -> Option<&'static Tier> {
    TIERS.iter().filter(|t| t.faction == faction && t.min <= value).max_by_key(|t| t.min)
}

/// Reputation still needed for the next tier of `faction`, or None at the top.
pub fn points_to_next(faction: &str, value: i32) -> Option<i32> {
    TIERS.iter().filter(|t| t.faction == faction && t.min > value).map(|t| t.min - value).min()
}

/// Number of distinct unlocks `value` reputation with `faction` grants.
pub fn unlock_count(faction: &str, value: i32) -> usize {
    tier_for(faction, value).map_or(0, |t| t.unlocks.len())
}

/// Tier name for `value` reputation with `faction`, empty if none.
pub fn tier_name(faction: &str, value: i32) -> &'static str {
    tier_for(faction, value).map_or("", |t| t.tier.as_str())
}

/// Lowest reputation at which `faction` grants `unlock`, if any tier does.
pub fn min_for_unlock(faction: &str, unlock: &str) -> Option<i32> {
    TIERS
        .iter()
        .filter(|t| t.faction == faction && t.unlocks.iter().any(|u| u == unlock))
        .map(|t| t.min)
        .min()
}

/// True when `value` reputation with `faction` grants `unlock`.
pub fn unlocked(faction: &str, value: i32, unlock: &str) -> bool {
    tier_for(faction, value).is_some_and(|t| t.unlocks.iter().any(|u| u == unlock))
}
