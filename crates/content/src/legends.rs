//! Read-only world history, derived deterministically from the world seed.
use serde::Deserialize;

#[derive(Deserialize, Default)]
struct Table {
    eras: Vec<String>,
    events: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub era: String,
    pub year: u32,
    pub text: String,
}

fn mix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// Generate `per_era` events per era; same seed gives the same history.
pub fn generate(seed: u64, per_era: usize) -> Vec<Entry> {
    let table: Table = ron::from_str(include_str!("../../../assets/legends.ron")).unwrap_or_default();
    let mut out = Vec::new();
    if table.events.is_empty() {
        return out;
    }
    let mut year = 0u32;
    for (e, era) in table.eras.iter().enumerate() {
        for i in 0..per_era {
            let h = mix(seed ^ ((e as u64) << 32) ^ i as u64);
            year += 1 + (h % 40) as u32;
            let text = table.events[(h >> 8) as usize % table.events.len()].clone();
            out.push(Entry { era: era.clone(), year, text });
        }
    }
    out
}
