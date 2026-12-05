//! Side table for kind-specific actor state, keyed by `Enemy::id`.
//! Order of the table never affects simulation: lookups are by id only.
use std::collections::HashMap;

/// Lazily filled map from stable actor id to cold state of type `T`.
pub struct ColdTable<T> {
    rows: HashMap<u32, T>,
}

impl<T> Default for ColdTable<T> {
    fn default() -> Self { Self { rows: HashMap::new() } }
}

impl<T: Default> ColdTable<T> {
    /// State of `id`, created on first use.
    pub fn boss_mut(&mut self, id: u32) -> &mut T { self.rows.entry(id).or_default() }
    pub fn get(&self, id: u32) -> Option<&T> { self.rows.get(&id) }
    /// Drop an actor's entry on death or despawn.
    pub fn remove(&mut self, id: u32) { self.rows.remove(&id); }
    pub fn len(&self) -> usize { self.rows.len() }
    pub fn is_empty(&self) -> bool { self.rows.is_empty() }
}

#[derive(serde::Deserialize, Clone, Debug)]
pub struct BossGate {
    pub area: String,
    pub requires: Vec<String>,
}

/// Reliquary reward kind placed in a gated area; `boss` is the label used in
/// `requires` lists.
#[derive(serde::Deserialize, Clone, Debug)]
pub struct BossArea {
    pub kind: u32,
    pub area: String,
    pub boss: String,
}

/// Top level of assets/boss_gates.ron. `enforce: false` keeps the old path.
#[derive(serde::Deserialize, Clone, Debug, Default)]
pub struct BossGateTable {
    #[serde(default)]
    pub enforce: bool,
    #[serde(default)]
    pub areas: Vec<BossArea>,
    #[serde(default)]
    pub gates: Vec<BossGate>,
}

const GATES_SRC: &str = include_str!("../../../../../assets/boss_gates.ron");

pub fn boss_gate_table() -> BossGateTable { ron::from_str(GATES_SRC).unwrap_or_default() }

pub fn boss_gates() -> Vec<BossGate> { boss_gate_table().gates }

/// True when `area` has no gate row or all required bosses are defeated.
pub fn area_unlocked(area: &str, defeated: &std::collections::HashSet<String>) -> bool {
    boss_gates()
        .iter()
        .filter(|g| g.area == area)
        .all(|g| g.requires.iter().all(|b| defeated.contains(b)))
}

/// When the table is enforced and the reliquary reward `kind` sits in a locked
/// area, the reward kind of the first missing gate boss. `defeated_kinds`
/// lists reward kinds whose guardians are defeated. `rule_on` is the world's
/// `boss_area_gate` system switch; either it or the asset `enforce` applies.
pub fn area_gate_blocker(kind: u32, defeated_kinds: &[u32], rule_on: bool) -> Option<u32> {
    let table = boss_gate_table();
    if !(table.enforce || rule_on) {
        return None;
    }
    let area = &table.areas.iter().find(|a| a.kind == kind)?.area;
    let defeated: std::collections::HashSet<String> = table
        .areas
        .iter()
        .filter(|a| defeated_kinds.contains(&a.kind))
        .map(|a| a.boss.clone())
        .collect();
    if area_unlocked(area, &defeated) {
        return None;
    }
    let missing = table
        .gates
        .iter()
        .filter(|g| &g.area == area)
        .flat_map(|g| g.requires.iter())
        .find(|b| !defeated.contains(*b))?;
    // A required label with no area row still locks; `UNNAMED_GATE` marks it.
    Some(table.areas.iter().find(|a| &a.boss == missing).map_or(UNNAMED_GATE, |a| a.kind))
}

/// Blocker value for a missing gate boss that has no area row (no name).
pub const UNNAMED_GATE: u32 = u32::MAX;

/// Area kinds that `kind`'s defeat opens: locked without it, open with it.
pub fn areas_opened_by(kind: u32, defeated_kinds: &[u32], rule_on: bool) -> Vec<u32> {
    let before: Vec<u32> = defeated_kinds.iter().copied().filter(|k| *k != kind).collect();
    let mut after = before.clone();
    after.push(kind);
    boss_gate_table()
        .areas
        .iter()
        .map(|a| a.kind)
        .filter(|k| area_gate_blocker(*k, &before, rule_on).is_some() && area_gate_blocker(*k, &after, rule_on).is_none())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lazily_filled_and_removed() {
        let mut t: ColdTable<u32> = ColdTable::default();
        assert!(t.is_empty());
        *t.boss_mut(7) += 3;
        assert_eq!(t.get(7), Some(&3));
        t.remove(7);
        assert!(t.get(7).is_none());
    }
}
