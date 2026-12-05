//! `assets/landmarks.ron`: far-visible marker rows keyed by site id. Data only.
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

const SOURCE: &str = include_str!("../../../assets/landmarks.ron");

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LandmarkDef {
    pub site_id: String,
    pub min_range_m: u32,
    pub max_range_m: u32,
    pub height_m: u32,
    pub width_m: u32,
    pub color: (u8, u8, u8),
    #[serde(default)]
    pub night_glow: bool,
}

/// The parsed `assets/landmarks.ron`, loaded once. A bad file yields no rows.
pub fn landmarks() -> &'static [LandmarkDef] {
    static TABLE: OnceLock<Vec<LandmarkDef>> = OnceLock::new();
    TABLE.get_or_init(|| ron::from_str(SOURCE).unwrap_or_default())
}
