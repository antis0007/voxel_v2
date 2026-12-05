//! Hive cycle (A11-04): a pure, seeded function of flowers, climate and smoke.
//! Driven by `assets/bees.ron`; gated by the default-off `bees` system.
use serde::Deserialize;
use std::sync::OnceLock;

#[derive(Clone, Debug, Deserialize)]
pub struct Params {
    pub cycle_steps: u64,
    pub flowers_per_bee: u32,
    pub scan_radius_m: u32,
    pub smoke_floor_c: f32,
    pub smoke_radius_m: u32,
    pub comb_per_cycle: u32,
    pub wax_per_comb_pct: u32,
    pub honey_per_comb: u32,
    pub habitat_min: f32,
    pub climate_band_c: (f32, f32),
    pub humidity_min: f32,
}

pub fn params() -> &'static Params {
    static P: OnceLock<Params> = OnceLock::new();
    P.get_or_init(|| {
        ron::from_str(include_str!("../../../../assets/bees.ron")).unwrap_or_else(|e| {
            eprintln!("[bees] assets/bees.ron: {e}");
            Params { cycle_steps: 14400, flowers_per_bee: 4, scan_radius_m: 12, smoke_floor_c: 60.0,
                smoke_radius_m: 6, comb_per_cycle: 2, wax_per_comb_pct: 50, honey_per_comb: 3,
                habitat_min: 0.25, climate_band_c: (8.0, 30.0), humidity_min: 0.2 }
        })
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hive { Working, Smoked, Cold, Barren, Blocked }

#[derive(Clone, Copy, Debug)]
pub struct Inputs { pub flowers: u32, pub temp_c: f32, pub humidity: f32, pub smoke: bool, pub habitat: f32,
    pub output_full: bool }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Outcome { pub comb: u32, pub wax: u32, pub pollinated: u32, pub state: Hive }

fn hash(a: u32, b: u64) -> u32 {
    let mut x = (a as u64) ^ b.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x ^= x >> 31; x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9); x ^= x >> 29;
    x as u32
}

/// Habitat fraction: flowers over the scan volume, clamped to 0..1.
pub fn habitat(p: &Params, flowers: u32) -> f32 {
    let r = p.scan_radius_m as f32;
    (flowers as f32 / (r * r * r * 0.5).max(1.0)).clamp(0.0, 1.0)
}

/// True on the fixed step where this hive (identified by `cell_hash`) finishes a cycle.
pub fn due(p: &Params, seed: u32, cell_hash: u32, step: u64) -> bool {
    p.cycle_steps > 0 && (step + hash(seed, cell_hash as u64) as u64) % p.cycle_steps == 0
}

pub fn cycle(p: &Params, i: &Inputs, seed: u32, step: u64) -> Outcome {
    let none = |state| Outcome { comb: 0, wax: 0, pollinated: 0, state };
    if i.output_full { return none(Hive::Blocked); }
    if i.smoke { return none(Hive::Smoked); }
    if i.temp_c < p.climate_band_c.0 || i.temp_c > p.climate_band_c.1 || i.humidity < p.humidity_min {
        return none(Hive::Cold);
    }
    if i.habitat < p.habitat_min { return none(Hive::Barren); }
    let h = i.habitat.clamp(0.0, 1.0);
    let raw = p.comb_per_cycle as f32 * h;
    let mut comb = raw.floor() as u32;
    let frac = raw - raw.floor();
    if (hash(seed, step) % 1000) as f32 / 1000.0 < frac { comb += 1; }
    // Shared genetics evaluator: a dominant high-yield allele adds one comb.
    let ambient = engine_content::genetics::Ambient { temp_c: i.temp_c as i32, humidity_per_mille: (i.humidity * 1000.0) as u32, light: 15, flower: true };
    let gene_seed = (u64::from(seed) << 32) ^ step / p.cycle_steps.max(1) ^ 0x6265_6573;
    comb += engine_content::genetics::yield_bonus_for(gene_seed, &ambient);
    let bees = i.flowers / p.flowers_per_bee.max(1);
    Outcome { comb, wax: comb * p.wax_per_comb_pct / 100, pollinated: i.flowers.min(bees * p.flowers_per_bee),
        state: Hive::Working }
}

/// Hive-site check for one fixed step: `None` unless this foot cell's cycle ends now.
pub fn survey(p: &Params, seed: u32, step: u64, cell_hash: u32, flowers: u32, temp_c: f32, humidity: f32,
    smoke: bool) -> Option<Outcome> {
    if !due(p, seed, cell_hash, step) { return None; }
    let i = Inputs { flowers, temp_c, humidity, smoke, habitat: habitat(p, flowers), output_full: false };
    Some(cycle(p, &i, seed, step))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ok() -> Inputs { Inputs { flowers: 400, temp_c: 20.0, humidity: 0.5, smoke: false, habitat: 1.0, output_full: false } }
    #[test]
    fn states() {
        let p = params();
        assert_eq!(cycle(p, &ok(), 1, 0).state, Hive::Working);
        assert_eq!(cycle(p, &Inputs { smoke: true, ..ok() }, 1, 0).comb, 0);
        assert_eq!(cycle(p, &Inputs { temp_c: 50.0, ..ok() }, 1, 0).state, Hive::Cold);
        assert_eq!(cycle(p, &Inputs { habitat: 0.0, ..ok() }, 1, 0).state, Hive::Barren);
        assert_eq!(cycle(p, &Inputs { output_full: true, ..ok() }, 1, 0).state, Hive::Blocked);
        assert_eq!(cycle(p, &ok(), 7, 9), cycle(p, &ok(), 7, 9));
    }
}
