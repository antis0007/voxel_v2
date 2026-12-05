//! Shared authored mana-source rules. Generation and gameplay read one table.
use crate::BlockId;
use std::sync::LazyLock;

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Deserialize)]
pub enum Essence {
    Fire,
    Frost,
    Shock,
    Toxic,
    Wet,
}

#[derive(serde::Deserialize)]
pub struct Row {
    pub element: Essence,
    pub pylon: BlockId,
    pub mana_per_second: f32,
}

#[derive(serde::Deserialize)]
pub struct Table {
    pub share: f32,
    pub reach_m: f32,
    pub tap_m: f32,
    pub matched: f32,
    pub hover: i32,
    pub pylon_offset: i32,
    pub pylon_height: i32,
    pub essences: Vec<Row>,
}

pub static TABLE: LazyLock<Table> = LazyLock::new(|| {
    let table: Table = ron::from_str(include_str!("../../../assets/mana_sources.ron"))
        .unwrap_or_else(|error| panic!("assets/mana_sources.ron: {error}"));
    assert!(
        !table.essences.is_empty()
            && table.hover >= 1
            && table.pylon_height > 0
            && table.pylon_offset >= 2
            && (0.0..=1.0).contains(&table.share),
        "assets/mana_sources.ron: invalid placement or capture dimensions"
    );
    table
});
