//! Element ledger: dissolve compounds into integer atom counts and rebuild
//! whole compounds from them. Atoms never appear or vanish; what cannot form
//! a whole compound stays in the ledger until purged as waste.

use std::collections::BTreeMap;

use serde::Deserialize;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ElementLedger {
    pub atoms: BTreeMap<u8, u32>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ElementDef {
    pub id: u8,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Formula {
    pub item: String,
    pub atoms: Vec<(u8, u16)>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ElementTable {
    pub elements: Vec<ElementDef>,
    pub formulas: Vec<Formula>,
}

pub fn load_element_table() -> ElementTable {
    ron::from_str(include_str!("../../../../../assets/elements.ron")).unwrap_or_default()
}

impl ElementLedger {
    pub fn total(&self) -> u64 {
        self.atoms.values().map(|&n| n as u64).sum()
    }
}

/// Dissolve `count` of `item`; returns false when the item has no formula.
pub fn dissolve(table: &ElementTable, ledger: &mut ElementLedger, item: &str, count: u32) -> bool {
    let Some(f) = table.formulas.iter().find(|f| f.item == item) else {
        return false;
    };
    for &(id, n) in &f.atoms {
        *ledger.atoms.entry(id).or_insert(0) += n as u32 * count;
    }
    true
}

/// Recombine up to `want` of `item`; returns how many whole compounds formed.
pub fn recombine(table: &ElementTable, ledger: &mut ElementLedger, item: &str, want: u32) -> u32 {
    let Some(f) = table.formulas.iter().find(|f| f.item == item) else {
        return 0;
    };
    let mut made = want;
    for &(id, n) in &f.atoms {
        if n == 0 {
            continue;
        }
        made = made.min(ledger.atoms.get(&id).copied().unwrap_or(0) / n as u32);
    }
    for &(id, n) in &f.atoms {
        if let Some(have) = ledger.atoms.get_mut(&id) {
            *have -= n as u32 * made;
        }
    }
    ledger.atoms.retain(|_, n| *n > 0);
    made
}

/// Discard leftovers as waste; returns the atom count lost.
pub fn purge(ledger: &mut ElementLedger) -> u64 {
    let lost = ledger.total();
    ledger.atoms.clear();
    lost
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn balance() {
        let t = load_element_table();
        let mut l = ElementLedger::default();
        assert!(dissolve(&t, &mut l, "Water", 3));
        assert_eq!(l.total(), 9);
        assert_eq!(recombine(&t, &mut l, "Water", 5), 3);
        assert_eq!(l.total(), 0);
    }
}
