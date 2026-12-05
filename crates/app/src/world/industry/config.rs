use super::super::factory::Kind;
use super::SPECIES;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;
#[derive(Deserialize)]
pub struct Species {
    pub name: String,
    pub color: [f32; 3],
    pub rise_m_s: f32,
    pub deposition_s: f32,
    pub decay_s: f32,
    pub harm_mg_m3: f32,
}
#[derive(Deserialize)]
pub struct Fuel {
    pub resource: u32,
    pub rates: [u32; SPECIES],
}
#[derive(Deserialize)]
pub struct Emission {
    pub kind: Kind,
    pub rates: [u32; SPECIES],
}
#[derive(Deserialize, Serialize, Debug, PartialEq)]
pub struct SteamTurbine {
    pub steam_mg_per_energy: u32,
    pub max_energy_per_tick: u32,
    #[serde(default)]
    pub layouts: Vec<TurbineLayout>,
}

/// Rotor or coil attachment over the shared steam conversion.
#[derive(Deserialize, Serialize, Debug, PartialEq)]
pub struct TurbineLayout {
    pub name: String,
    pub steam_mg_per_energy: u32,
    pub max_energy_per_tick: u32,
    pub rpm_per_energy: u32,
    pub freewheel_rpm: u32,
}

#[derive(Deserialize, Serialize, Debug, PartialEq)]
pub struct FiredBoiler {
    pub steam_mg_per_energy: u32,
    pub max_fuel_per_tick: u32,
    /// Stored steam above this vents to air; 0 disables the relief valve.
    #[serde(default)]
    pub vent_above_mg: u32,
}

/// Fuel-fired compressor: air mass per paid energy, heat lost as a fraction of
/// the work, and the stored-gas level above which the relief valve vents.
#[derive(Deserialize, Serialize, Debug, PartialEq)]
pub struct Compressor {
    pub compressed_mg_per_energy: u32,
    pub heat_loss_permille: u32,
    pub max_fuel_per_tick: u32,
    pub vent_above_mg: u32,
}

impl Default for Compressor {
    fn default() -> Self {
        Self { compressed_mg_per_energy: 64, heat_loss_permille: 250, max_fuel_per_tick: 16, vent_above_mg: 0 }
    }
}

/// Magmatic dynamo: energy and slag per fuel cycle; disabled by default.
#[derive(Deserialize, Serialize, Debug, PartialEq)]
#[serde(default)]
pub struct Magmatic {
    pub enabled: bool,
    pub energy_per_cycle: u32,
    pub cycle_ticks: u32,
    pub heat_loss_permille: u32,
    pub slag_mg_per_cycle: u32,
    pub max_energy_per_tick: u32,
}

impl Default for Magmatic {
    fn default() -> Self {
        Self { enabled: false, energy_per_cycle: 400, cycle_ticks: 100, heat_loss_permille: 300, slag_mg_per_cycle: 250, max_energy_per_tick: 8 }
    }
}

/// One battery cell chemistry: storage in Wh and charge/discharge limit in kW.
#[derive(Deserialize)]
pub struct BatteryTier {
    pub name: String,
    pub capacity_wh: u32,
    pub rate_kw: u32,
}

/// One solar collector tier. Output is `peak_kw` scaled by daylight and open
/// sky; below `min_light_per_mille` the collector yields nothing.
#[derive(Deserialize)]
pub struct SolarTier {
    pub label: String,
    pub peak_kw: u32,
    pub min_light_per_mille: u32,
    pub open_sky_m: u32,
    /// World system that must be enabled for this tier to produce (e.g. "space").
    #[serde(default)]
    pub requires_system: Option<String>,
}

/// Formed induction matrices lose `parts_per_million` of their stored charge
/// every `period_ticks` fixed steps. Zero period disables the loss.
#[derive(Deserialize, Default)]
pub struct MatrixLeak {
    pub period_ticks: u32,
    pub parts_per_million: u32,
}

/// Paired energy crystals move `rate_per_period` every `period_ticks` steps.
#[derive(Deserialize, Default)]
pub struct PylonLink {
    pub period_ticks: u32,
    pub rate_per_period: u32,
    pub enabled: bool,
}

/// Read-only JSON view of the loaded industry config for the dev engine.
pub fn snapshot() -> serde_json::Value {
    let c = &*CONFIG;
    serde_json::json!({
        "pylon_link": {"period_ticks": c.pylon_link.period_ticks, "rate_per_period": c.pylon_link.rate_per_period,
            "enabled": c.pylon_link.enabled},
        "species": c.species.len(), "emissions": c.emissions.len(), "fuels": c.fuels.len(),
        "filter_capture_per_mille": c.filter_capture_per_mille,
        "scrubber_capture_per_mille": c.scrubber_capture_per_mille,
    })
}

fn default_mana_pool_drain() -> u32 {
    20
}

#[derive(Deserialize)]
pub struct Config {
    #[serde(default)]
    pub pylon_link: PylonLink,
    pub species: [Species; SPECIES],
    pub emissions: Vec<Emission>,
    pub fuels: Vec<Fuel>,
    pub diffusion_m2_s: f32,
    pub filter_capture_per_mille: u32,
    pub scrubber_capture_per_mille: u32,
    pub rain_capture_s: f32,
    pub repair_cost: Vec<(usize, u32)>,
    pub steam_turbine: SteamTurbine,
    pub fired_boiler: FiredBoiler,
    #[serde(default)]
    pub compressor: Compressor,
    #[serde(default)]
    pub magmatic: Magmatic,
    pub battery_tiers: Vec<BatteryTier>,
    pub solar_tiers: Vec<SolarTier>,
    #[serde(default)]
    pub matrix_leak: MatrixLeak,
    /// Per-link-call energy cap for wireless cell links; 0 = unlimited.
    #[serde(default)]
    pub wireless_max_energy: u32,
    /// Mana pool recurring drain in mana per second.
    #[serde(default = "default_mana_pool_drain")]
    pub mana_pool_drain_per_s: u32,
}
pub static CONFIG: LazyLock<Config> = LazyLock::new(|| {
    let c: Config = ron::from_str(include_str!("../../../../../assets/industry.ron"))
        .unwrap_or_else(|e| panic!("assets/industry.ron: {e}"));
    assert!(c.diffusion_m2_s.is_finite() && (0.0..=0.05).contains(&c.diffusion_m2_s));
    assert!(c.filter_capture_per_mille <= 1000 && c.scrubber_capture_per_mille <= 1000);
    for s in &c.species {
        assert!(s.rise_m_s.is_finite() && s.rise_m_s.abs() <= 0.5);
        assert!(
            [s.deposition_s, s.decay_s, s.harm_mg_m3]
                .iter()
                .all(|v| v.is_finite() && *v >= 0.0)
        );
        assert!(
            s.color
                .iter()
                .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
        );
    }
    assert!(c.emissions.iter().all(|e| e.rates.iter().all(|&v| v <= 64)));
    let t = &c.steam_turbine;
    assert!(t.max_energy_per_tick > 0 && t.max_energy_per_tick <= 64);
    // Even a lossless pipe cannot make a self-powering boiler loop.
    assert!(u64::from(t.steam_mg_per_energy) * u64::from(crate::world::factory::industry::PROCESS_POWER)
        > u64::from(crate::world::factory::industry::PROCESS_MG));
    assert!(t.steam_mg_per_energy <= crate::world::factory::industry::GAS_CAPACITY);
    let b = &c.fired_boiler;
    assert!(b.max_fuel_per_tick > 0 && b.max_fuel_per_tick <= 64);
    // Recovered electricity cannot exceed the fuel's paid energy.
    assert!(b.steam_mg_per_energy > 0 && b.steam_mg_per_energy <= t.steam_mg_per_energy);
    assert!(c.fuels.iter().all(|f| f.rates.iter().all(|&v| v <= 64)));
    assert!(crate::world::factory::power::COMBUSTION_FUELS.iter().all(|&(id, _, _)|
        c.fuels.iter().filter(|f| f.resource == id as u32).count() == 1));
    assert_eq!(c.battery_tiers.len() as u32, crate::world::factory::power::MITHRIL_TIER + 1);
    assert!(c.matrix_leak.parts_per_million <= 1_000_000);
    assert!(c.battery_tiers.iter().all(|t| t.capacity_wh > 0 && t.capacity_wh <= 1_000_000 && t.rate_kw > 0));
    assert!(!c.solar_tiers.is_empty() && c.solar_tiers.iter().all(|t|
        t.peak_kw > 0 && t.peak_kw <= 64 && t.min_light_per_mille <= 1000 && (1..=128).contains(&t.open_sky_m)));
    c
});
