//! Heated mixer: a recipe is available only while heat is inside its window.
//! Rows live in assets/mixing.ron. Not yet wired to a `Kind::Mixer` machine.
#![allow(dead_code)]
use serde::Deserialize;

const MIXING_RON: &str = include_str!("../../../../../assets/mixing.ron");

#[derive(Debug, Clone, Deserialize)]
pub struct MixRecipe {
    pub id: String,
    pub inputs: Vec<(String, u32)>,
    pub water: u32,
    pub output: (String, u32),
    pub byproduct: Option<(String, u32)>,
    pub min_c: u32,
    pub max_c: u32,
    pub ticks: u32,
    pub power: u32,
}

/// Parsed recipes; rows with an inverted window or zero ticks are dropped.
pub fn load_mixing() -> Vec<MixRecipe> {
    ron::from_str::<Vec<MixRecipe>>(MIXING_RON)
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r.min_c <= r.max_c && r.ticks > 0)
        .collect()
}

/// Recipe by mode index.
pub fn recipe(mode: u8) -> Option<MixRecipe> {
    load_mixing().into_iter().nth(mode as usize)
}

/// Progress after one fixed step: advances inside the window, resets outside.
pub fn step(r: &MixRecipe, heat_c: u32, progress: u32) -> u32 {
    if heat_c < r.min_c || heat_c > r.max_c {
        0
    } else {
        (progress + 1).min(r.ticks)
    }
}
