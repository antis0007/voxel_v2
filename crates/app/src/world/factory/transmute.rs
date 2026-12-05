//! Transmutation table: declared item values and a known-template set.
//! Converting costs the full source value and yields floor(value/target), so
//! no cycle is profitable. Data: assets/transmute.ron.
use serde::Deserialize;
use std::collections::BTreeSet;

const TRANSMUTE_RON: &str = include_str!("../../../../../assets/transmute.ron");

#[derive(Clone, Debug, Deserialize)]
pub struct Row {
    pub item: String,
    pub value: u32,
}

pub fn load() -> Vec<Row> {
    ron::from_str(TRANSMUTE_RON).unwrap_or_default()
}

/// Items the table has learned; only known items can be a target.
#[derive(Clone, Debug, Default)]
pub struct Known(pub BTreeSet<String>);

impl Known {
    pub fn learn(&mut self, rows: &[Row], item: &str) -> bool {
        rows.iter().any(|r| r.item == item) && self.0.insert(item.to_string())
    }
}

/// Returns (made, leftover_value) for converting `count` of `from` to `to`.
/// `to` must be known and both must have declared values.
pub fn convert(rows: &[Row], known: &Known, from: &str, to: &str, count: u32) -> Option<(u32, u64)> {
    if !known.0.contains(to) {
        return None;
    }
    let v = |n: &str| rows.iter().find(|r| r.item == n).map(|r| r.value as u64);
    let (src, dst) = (v(from)?, v(to)?);
    if dst == 0 {
        return None;
    }
    let total = src * count as u64;
    Some(((total / dst) as u32, total % dst))
}
