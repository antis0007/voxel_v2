//! Windmill shaft source: sampled wind approximation with bounded conversion.
//! Approximation: wind is a seeded hash of (tick/period, position), not a
//! simulated airflow; a fixed share of the sample is lost before the shaft.
#![allow(dead_code)]

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize)]
pub struct WindRow {
    /// Lowest sample; 0 when the row leaves it out.
    #[serde(default)]
    pub base_power: u32,
    pub max_power: u32,
    pub loss_permille: u32,
    pub period_ticks: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindOut {
    pub delivered: u32,
    pub lost: u32,
}

fn mix(mut x: u64) -> u64 {
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51afd7ed558ccd);
    x ^= x >> 33;
    x
}

/// Raw wind sample in base_power..=max_power, constant within a period.
pub fn wind_sample(tick: u64, pos_hash: u64, row: &WindRow) -> u32 {
    let period = u64::from(row.period_ticks.max(1));
    let h = mix((tick / period) ^ pos_hash.rotate_left(17));
    let base = row.base_power.min(row.max_power);
    base + (h % (u64::from(row.max_power - base) + 1)) as u32
}

pub fn parse_wind(text: &str) -> Result<WindRow, String> {
    ron::from_str(text).map_err(|e| format!("assets/wind_source.ron: {e}"))
}

/// The shipped row, parsed once. A row that fails to parse gives no wind.
pub fn row() -> Option<&'static WindRow> {
    static ROW: std::sync::OnceLock<Option<WindRow>> = std::sync::OnceLock::new();
    ROW.get_or_init(|| parse_wind(include_str!("../../../../../../assets/wind_source.ron")).ok()).as_ref()
}

/// Stable seed for one block position.
pub fn pos_hash(p: glam::IVec3) -> u64 {
    mix((p.x as u32 as u64) ^ ((p.y as u32 as u64) << 21) ^ ((p.z as u32 as u64) << 42))
}

/// Delivered plus lost always equals the sample.
pub fn wind_input(tick: u64, pos_hash: u64, row: &WindRow) -> WindOut {
    let s = wind_sample(tick, pos_hash, row);
    let lost = (u64::from(s) * u64::from(row.loss_permille.min(1000)) / 1000) as u32;
    WindOut { delivered: s - lost, lost }
}
