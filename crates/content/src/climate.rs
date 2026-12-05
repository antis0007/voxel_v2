//! `assets/climate.ron`: dials for the synoptic storm catalogue (tropical
//! cyclones and tornadoes) in `engine_worldgen::sphere::weather::storms`.
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

const SOURCE: &str = include_str!("../../../assets/climate.ron");

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TropicalDials {
    /// Storm slots per hemisphere and the period, in days, each slot repeats over.
    pub slots: u32,
    pub period_days: f64,
    /// Chance a slot generation tries genesis at all.
    pub genesis_chance: f64,
    /// Candidate genesis points tried per generation; the first over warm open ocean wins.
    pub genesis_attempts: u32,
    pub genesis_lat_deg: (f64, f64),
    /// Sea surface (annual mean) needed for genesis and for intensification, degrees C.
    pub sst_genesis_c: f64,
    /// Below this SST the core loses strength.
    pub sst_decay_c: f64,
    /// Land fraction above which genesis is refused.
    pub max_genesis_land: f64,
    pub lifetime_days: (f64, f64),
    /// Intensity at genesis, in `0..=1` of the storm's potential.
    pub initial_intensity: f64,
    /// Intensity gain and losses per day.
    pub intensify_per_day: f64,
    pub land_decay_per_day: f64,
    pub cold_decay_per_day: f64,
    /// Potential maximum sustained wind range, m/s.
    pub potential_wind_ms: (f64, f64),
    /// Template radius range, radians of arc.
    pub radius_rad: (f64, f64),
    /// Radius of maximum wind as a fraction of the template radius, at full and zero strength.
    pub eyewall_frac: (f64, f64),
    /// Holland profile shape parameter range.
    pub holland_b: (f64, f64),
    /// Surface inflow angle across the isobars, degrees.
    pub inflow_deg: f64,
    /// Spiral band wind modulation amplitude and winding.
    pub band_gain: f64,
    pub band_wrap: f64,
    /// Steering: beta drift poleward, trade-wind westward and westerly eastward motion, degrees per day.
    pub beta_deg_per_day: f64,
    pub trade_deg_per_day: f64,
    pub westerly_deg_per_day: f64,
    /// The track recurves on the equatorward flank of the subtropical ridge: this many
    /// degrees short of `belts.high_deg`, so it follows the sun with the belts.
    pub recurve_below_ridge_deg: f64,
    /// Saffir-Simpson thresholds for categories 1..=5, m/s.
    pub category_ms: [f64; 5],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TornadoDials {
    /// Time bucket a supercell cell may spawn one tornado in, days.
    pub bucket_days: f64,
    /// Supercell cells per side of the warm-sector grid of each frontal storm.
    pub cells: u32,
    /// Spawn chance per cell and bucket at full convective index.
    pub chance: f64,
    /// Convective index (instability x shear) a storm needs before any tornado.
    pub min_convective: f64,
    /// Warm-sector annual temperature mapping to zero and full instability, degrees C.
    pub instability_c: (f64, f64),
    pub lifetime_days: (f64, f64),
    /// Core radius range, radians of arc.
    pub radius_rad: (f64, f64),
    pub max_wind_ms: (f64, f64),
    /// Motion relative to the parent storm, m/s.
    pub translate_ms: f64,
    /// Outer cut-off of the vortex wind in core radii.
    pub reach_cores: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StormDials {
    /// Flow units (radians per model unit) per m/s; maps physical winds into `CloudSky::wind`.
    pub flow_per_ms: f64,
    pub tropical: TropicalDials,
    pub tornado: TornadoDials,
    pub ground: GroundWindDials,
    pub hills: HillsSynopticDials,
    /// Shared latitude profile of the pressure belts.
    #[serde(default)]
    pub belts: BeltDials,
}

/// Belt latitudes in degrees; `sun_follow` is the share of the subsolar latitude they shift by.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BeltDials {
    pub equator_low_deg: f64,
    pub high_deg: f64,
    pub storm_low_deg: f64,
    pub sun_follow: f64,
}

impl Default for BeltDials {
    fn default() -> Self {
        Self { equator_low_deg: 0.0, high_deg: 30.0, storm_low_deg: 60.0, sun_follow: 0.35 }
    }
}

/// Ground wind as play feels it: `world::wind_at` in m/s and its consumers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GroundWindDials {
    /// m/s per unit of the day's authored `wind_speed` dial (0..1); also the calm floor on planets.
    pub day_wind_ms: f64,
    /// Multiplier on the planetary flow converted to m/s.
    pub planet_gain: f64,
    /// Extra gust share under a full cumulonimbus share.
    pub storm_gust: f64,
    /// Hard ceiling of ground wind, m/s (tornado cores reach it).
    pub max_ms: f64,
    /// Positional gust cell size, metres, and +- gust share.
    pub gust_cell_m: f64,
    pub gust_range: f64,
    /// Quadratic drag on a walking body, 1/m; acceleration = k |w - v| (w - v).
    pub push_ground: f64,
    /// Same for an airborne body that is not gliding.
    pub push_air: f64,
    /// Relative wind below this does not push a body, m/s.
    pub push_min_ms: f64,
    /// Ceiling of the wind fed to the glider frame, m/s.
    pub glide_max_ms: f64,
    /// Updraft at a tornado core, m/s, falling to zero at its reach.
    pub tornado_lift_ms: f64,
    /// Rain streak slant per m/s and snow drift share of the wind.
    pub rain_drift: f64,
    pub snow_drift: f64,
}

/// Fallback synoptic cyclones of worlds without a planet sky (Hills and flat maps).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HillsSynopticDials {
    pub cyclones: u32,
    /// Half-width of a cyclone, radians.
    pub radius_rad: f32,
    pub life_days: f64,
    /// Eastward steering of the synoptic frame, radians per day.
    pub steering_rad_per_day: f64,
}

/// One world's physical constants, from `assets/planets.ron`.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct PlanetConstants {
    pub id: String,
    pub gravity_ms2: f64,
    pub surface_pressure_kpa: f64,
    pub surface_temp_k: f64,
    pub lapse_k_per_km: f64,
    pub gas: Vec<(String, f64)>,
    /// Top of the layer that cools with height; above it the air is isothermal.
    #[serde(default = "default_tropopause_m")]
    pub tropopause_m: f64,
    /// Mean molar mass of the air, g/mol.
    #[serde(default = "default_molar_mass")]
    pub molar_mass_g_per_mol: f64,
    /// Planet face edge in metres.
    #[serde(default = "default_face_edge_m")]
    pub face_edge_m: f64,
    /// Length of one day in seconds.
    #[serde(default = "default_day_length_s")]
    pub day_length_s: f64,
    /// Ambient radiation, mana and magnetic field strengths (0 = none).
    #[serde(default)]
    pub radiation: f32,
    #[serde(default)]
    pub mana: f32,
    #[serde(default)]
    pub magnetic: f32,
}

fn default_face_edge_m() -> f64 { 32_000.0 }
fn default_day_length_s() -> f64 { 1_200.0 }
fn default_tropopause_m() -> f64 { 11_000.0 }
fn default_molar_mass() -> f64 { 28.9647 }

/// Universal gas constant, J/(mol K).
const GAS_CONSTANT: f64 = 8.314_462_618;

impl PlanetConstants {
    /// Air temperature in kelvin at `height_m` above the surface: a constant
    /// lapse up to the tropopause, isothermal above it.
    pub fn temp_at(&self, height_m: f64) -> f64 {
        let h = height_m.clamp(0.0, self.tropopause_m.max(0.0));
        (self.surface_temp_k - self.lapse_k_per_km * h / 1000.0).max(1.0)
    }
    /// Pressure in kPa at `height_m`: the hydrostatic barometric formula for a
    /// constant-lapse layer, continued as an isothermal layer above the tropopause.
    pub fn pressure_at(&self, height_m: f64) -> f64 {
        let t0 = self.surface_temp_k.max(1.0);
        // g M / R, kelvin per metre: the temperature whose scale height is one metre.
        let gmr = self.gravity_ms2.max(1e-6) * self.molar_mass_g_per_mol.max(1e-3) / 1000.0 / GAS_CONSTANT;
        let top = self.tropopause_m.max(0.0);
        let h = height_m.clamp(0.0, top);
        let lapse = self.lapse_k_per_km / 1000.0;
        let t = self.temp_at(h);
        let layer = if lapse.abs() < 1e-9 { (-gmr * h / t0).exp() } else { (t / t0).powf(gmr / lapse) };
        let above = (height_m - top).max(0.0);
        self.surface_pressure_kpa * layer * (-gmr * above / t).exp()
    }
    /// Fraction of `gas` in the atmosphere, 0 when absent.
    pub fn gas_fraction(&self, gas: &str) -> f64 {
        self.gas.iter().find(|(n, _)| n == gas).map_or(0.0, |(_, f)| *f)
    }
}

/// The parsed `assets/planets.ron`, loaded once. Empty if the file is malformed.
pub fn planets() -> &'static [PlanetConstants] {
    static TABLE: OnceLock<Vec<PlanetConstants>> = OnceLock::new();
    TABLE.get_or_init(|| ron::from_str(include_str!("../../../assets/planets.ron")).unwrap_or_default())
}

/// Constants for planet `id`.
pub fn planet(id: &str) -> Option<&'static PlanetConstants> {
    planets().iter().find(|p| p.id == id)
}

/// The parsed `assets/climate.ron`, loaded once.
pub fn storm_dials() -> &'static StormDials {
    static TABLE: OnceLock<StormDials> = OnceLock::new();
    TABLE.get_or_init(|| {
        let d: StormDials = ron::from_str(SOURCE).unwrap_or_else(|e| panic!("assets/climate.ron: {e}"));
        let t = &d.tropical;
        let n = &d.tornado;
        assert!(d.flow_per_ms > 0.0, "assets/climate.ron: flow_per_ms must be positive");
        let b = &d.belts;
        assert!(b.equator_low_deg < b.high_deg && b.high_deg < b.storm_low_deg, "assets/climate.ron: belt latitudes must rise");
        assert!(t.slots > 0 && t.period_days > t.lifetime_days.1 && t.genesis_attempts > 0, "assets/climate.ron: tropical slots");
        assert!(t.category_ms.windows(2).all(|w| w[0] < w[1]), "assets/climate.ron: category thresholds must rise");
        assert!(t.eyewall_frac.0 > 0.0 && t.holland_b.0 > 0.0, "assets/climate.ron: tropical profile");
        assert!(n.cells > 0 && n.bucket_days > n.lifetime_days.1 && n.radius_rad.0 > 0.0, "assets/climate.ron: tornado");
        assert!(n.instability_c.1 > n.instability_c.0, "assets/climate.ron: instability range");
        d
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn climate_ron_round_trips() {
        let d = super::storm_dials();
        let text = ron::to_string(d).unwrap();
        let back: super::StormDials = ron::from_str(&text).unwrap();
        assert_eq!(&back, d);
    }
}
