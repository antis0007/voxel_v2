//! `assets/planes.ron`: per-plane spread, decay and byte-budget rules (ADR 0015).
//! Rows name the plane as text because this crate does not depend on the simulation;
//! the app maps each name onto `engine_sim::Plane`.
use serde::Deserialize;
use std::sync::OnceLock;

pub const PLANES_RON: &str = include_str!("../../../assets/planes.ron");

#[derive(Clone, Debug, Deserialize)]
pub struct Row {
    pub plane: String,
    pub bytes_per_cell: u8,
    pub diffuse_shift: u8,
    pub decay_per_100_ticks: u8,
    pub budget_bytes: u32,
    pub spread_period_ticks: u16,
    /// Blocks that feed this plane when placed: (block name, amount added at that cell).
    #[serde(default)]
    pub sources: Vec<(String, u8)>,
    /// Moisture only: a crop counts as watered when this plane holds at least this much at
    /// the crop or the cell under it. 0 (the default) means the plane never waters.
    #[serde(default)]
    pub wet_at: u8,
    /// Fertility only: the ground counts as soil for a crop when this plane holds at least
    /// this much at the crop or the cell under it. 0 (the default) means it never does.
    #[serde(default)]
    pub fertile_at: u8,
    /// Fertility and Moisture: each growth stage a crop gains takes this much from the plane at the
    /// cell under the crop, then the crop's own cell. 0 (the default) means crops take nothing.
    #[serde(default)]
    pub crop_draw: u8,
}

#[derive(Clone, Debug)]
pub struct Table {
    pub rows: Vec<Row>,
}

impl Table {
    pub fn parse(text: &str) -> Result<Table, String> {
        let rows: Vec<Row> = ron::from_str(text).map_err(|e| format!("assets/planes.ron:{e}"))?;
        for (i, r) in rows.iter().enumerate() {
            if r.bytes_per_cell != 1 {
                return Err(format!("assets/planes.ron: {} needs bytes_per_cell 1", r.plane));
            }
            if r.spread_period_ticks == 0 {
                return Err(format!("assets/planes.ron: {} needs spread_period_ticks above 0", r.plane));
            }
            if r.decay_per_100_ticks > 100 {
                return Err(format!("assets/planes.ron: {} decay_per_100_ticks is above 100", r.plane));
            }
            if r.sources.iter().any(|(block, amount)| block.is_empty() || *amount == 0) {
                return Err(format!("assets/planes.ron: {} has a source with no block or amount 0", r.plane));
            }
            if rows.iter().take(i).any(|o| o.plane == r.plane) {
                return Err(format!("assets/planes.ron: {} is listed twice", r.plane));
            }
        }
        Ok(Table { rows })
    }
}

/// The shipped table; `None` when the asset does not parse (planes then stay unruled and idle).
pub fn table() -> Option<&'static Table> {
    static T: OnceLock<Option<Table>> = OnceLock::new();
    T.get_or_init(|| Table::parse(PLANES_RON).ok()).as_ref()
}
