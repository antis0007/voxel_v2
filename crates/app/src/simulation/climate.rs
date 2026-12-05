//! Local ambient temperature for the sparse thermal lattice. A cell without a
//! record is at this temperature; a recorded cell relaxes toward it.
use crate::fast_hash::FastMap;
use crate::world::BlockId;
use engine_worldgen::{WorldSampleConfig, WorldType, landscape};
use glam::IVec3;
use std::cell::RefCell;

/// Ambient where no climate applies: superflat worlds and bare sandboxes.
pub const FLAT_C: f32 = 20.0;
/// Natural water stays liquid under its ice; only a colder neighbour freezes it.
pub const WATER_FLOOR_C: f32 = 1.0;
/// Below the natural surface, °C per metre.
const GEOTHERMAL_C_PER_M: f32 = 0.03;
/// The day/night swing falls by 1/e per this many metres of ground.
const SKIN_M: f32 = 1.0;
/// Time of day (0 midnight, 0.5 noon) of the warmest air.
const WARMEST: f32 = 0.625;
const COLUMNS: usize = 16_384;

#[derive(Clone, Copy)]
struct Column {
    /// Lowland climate heat and wetness, 0..1.
    heat: f32,
    wet: f32,
    /// Top of the generated ground, metres.
    surface_m: f32,
    /// Half the warm-to-cold swing of the day's mean air, °C.
    season_c: f32,
    /// +1 north of the climate equator, -1 south: summer comes half a year apart.
    /// Ramps through zero across the equator so the mean air never steps there.
    hemisphere: f32,
}

/// The year at one place: what the seasonal grade and the clock read there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LocalSeason {
    /// Annual mean air at the ground, °C.
    pub mean_c: f32,
    /// Half the warm-to-cold swing of the day's mean air, °C.
    pub swing_c: f32,
    /// +1 north of the climate equator, -1 south, ramping through zero at it.
    pub hemisphere: f32,
}

/// Calendar days in the sky calendar's year (four five-day seasons).
pub const YEAR_DAYS: u32 = 20;
/// Day of the year (fractional, northern calendar) of the warmest mean air:
/// midway through the second season.
const WARMEST_DAY: f32 = 7.5;
/// Sine of latitude over which the seasonal swing fades out toward the
/// climate equator (about 6 degrees), where the two half-year phases meet.
const EQUATOR_RAMP: f64 = 0.1;

/// Columns are a pure function of the config, so evicting them never changes
/// a result.
pub struct Climate {
    cfg: Option<WorldSampleConfig>,
    /// Ambient when `cfg` is `None`.
    flat_c: f32,
    time_of_day: f32,
    cloud: f32,
    day_index: u32,
    columns: RefCell<FastMap<(i32, i32), Column>>,
    /// Hemisphere a flat climate reports to `sun_season` (probes only);
    /// `None` keeps flat climates season-free.
    probe_hemisphere: Option<f32>,
    /// Fixed-step wind share 0..1 from the weather controls (`set_air_motion`).
    wind: f32,
    /// Fixed-step rain share 0..1 reaching the ground (`set_air_motion`).
    rain: f32,
    /// Probes only: a flat climate reports every cell below the weather line
    /// (a cave), so `open_to_weather` is false. Default false.
    probe_sheltered: bool,
}

impl Default for Climate {
    fn default() -> Self {
        Self::flat(FLAT_C)
    }
}

impl Climate {
    /// The same ambient everywhere, at every hour.
    pub fn flat(celsius: f32) -> Self {
        Self { cfg: None, flat_c: celsius, time_of_day: 0.0, cloud: 0.0, day_index: 0, columns: RefCell::default(), probe_hemisphere: None, wind: 0.0, rain: 0.0, probe_sheltered: false }
    }

    /// Makes a flat climate report every cell as sheltered from wind and rain
    /// (probes only, cave A/B for the weather air film).
    pub fn set_probe_sheltered(&mut self, sheltered: bool) {
        self.probe_sheltered = sheltered;
    }

    /// Sets the fixed-step wind and rain shares (each clamped 0..1). Called
    /// once per fixed step from the weather state; probes set it directly.
    pub fn set_air_motion(&mut self, wind: f32, rain: f32) {
        let share = |v: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        self.wind = share(wind);
        self.rain = share(rain);
    }

    /// Wind share 0..1 from the last `set_air_motion`.
    pub fn wind(&self) -> f32 { self.wind }

    /// Rain share 0..1 from the last `set_air_motion`.
    pub fn rain(&self) -> f32 { self.rain }

    /// Local rain intensity 0..1 at `p`: the fixed-step rain share scaled by
    /// the generated column's wetness (half in the driest columns, full in the
    /// wettest). Flat climates return `rain()` unchanged. Pure per column.
    pub fn rain_at(&self, p: IVec3) -> f32 {
        let Some(cfg) = self.cfg else { return self.rain };
        let wet = self.column(&cfg, p.x, p.z).wet;
        let wet = if wet.is_finite() { wet.clamp(0.0, 1.0) } else { 0.0 };
        (self.rain * (0.5 + 0.5 * wet)).clamp(0.0, 1.0)
    }

    /// Gives a flat climate a hemisphere for `sun_season` (probes only).
    pub fn set_probe_hemisphere(&mut self, hemisphere: Option<f32>) {
        self.probe_hemisphere = hemisphere.filter(|h| h.is_finite()).map(|h| h.clamp(-1.0, 1.0));
    }

    /// Seasonal share of the solar thaw gain at `p`: 1.0 at midsummer and on
    /// the climate equator, down to 0.5 at midwinter at full latitude. Flat
    /// climates and worlds without seasons stay 1.0. Fixed-step calendar only.
    pub fn sun_season(&self, p: IVec3) -> f32 {
        let h = match self.cfg {
            Some(cfg) => {
                let column = self.column(&cfg, p.x, p.z);
                if column.season_c <= 0.0 { return 1.0; }
                column.hemisphere
            }
            None => match self.probe_hemisphere { Some(h) => h, None => return 1.0 },
        };
        let s = 1.0 - 0.25 * (h.abs() - h * self.year_wave());
        if s.is_finite() { s.clamp(0.5, 1.0) } else { 1.0 }
    }

    /// Called once per fixed step, before the thermal pass.
    pub fn sync(&mut self, cfg: WorldSampleConfig, time_of_day: f32, cloud_cover: f32) {
        let cfg = (cfg.world_type != WorldType::Superflat).then_some(cfg);
        if self.cfg != cfg {
            self.columns.get_mut().clear();
            self.cfg = cfg;
        }
        self.time_of_day = time_of_day.rem_euclid(1.0);
        self.cloud = if cloud_cover.is_finite() { cloud_cover.clamp(0.0, 1.0) } else { 0.0 };
    }

    /// Time of day from the last `sync`: midnight 0.0, noon 0.5.
    pub fn time_of_day(&self) -> f32 {
        self.time_of_day
    }

    /// Sets the hour without a world sample (probes on a flat climate).
    pub fn set_time_of_day(&mut self, time_of_day: f32) {
        self.time_of_day = if time_of_day.is_finite() { time_of_day.rem_euclid(1.0) } else { 0.0 };
    }

    /// Share of the solar thaw gain that gets through cloud: 1.0 under clear
    /// sky, 0.25 under full overcast. Fixed-step weather state only.
    pub fn sun_share(&self) -> f32 {
        1.0 - 0.75 * self.cloud
    }

    /// Sun height share for the solar thaw gain: 0 at dawn, dusk and night,
    /// 1.0 at noon, a sine arc between. Fixed-step hour only.
    pub fn sun_height(&self) -> f32 {
        if !(0.25..0.75).contains(&self.time_of_day) {
            return 0.0;
        }
        let s = (std::f32::consts::PI * ((self.time_of_day - 0.25) / 0.5)).sin();
        if s.is_finite() { s.clamp(0.0, 1.0) } else { 0.0 }
    }

    /// Sets cloud cover without a world sample (probes on a flat climate).
    pub fn set_cloud_cover(&mut self, cloud_cover: f32) {
        self.cloud = if cloud_cover.is_finite() { cloud_cover.clamp(0.0, 1.0) } else { 0.0 };
    }

    /// Daytime and `p` at or above the column's ground top: the sun reaches it
    /// unless something above blocks it (the caller checks the cell above).
    /// Uses only the fixed-step hour and the generated column.
    pub fn sun_reaches(&self, p: IVec3) -> bool {
        if !(0.25..0.75).contains(&self.time_of_day) {
            return false;
        }
        let Some(cfg) = self.cfg else { return true };
        let column = self.column(&cfg, p.x, p.z);
        cfg.world_y(p.y + 1) >= column.surface_m
    }

    /// Wind and rain reach `p` only at or above the column's generated ground
    /// top, so cave cells stay sheltered. Flat climates are always open. Uses
    /// only the generated column; the caller still checks the cell above.
    pub fn open_to_weather(&self, p: IVec3) -> bool {
        if self.probe_sheltered {
            return false;
        }
        let Some(cfg) = self.cfg else { return true };
        let column = self.column(&cfg, p.x, p.z);
        cfg.world_y(p.y + 1) >= column.surface_m
    }

    pub fn set_day_index(&mut self, day_index: u32) { self.day_index = day_index; }

    /// Calendar day from the last `set_day_index`.
    pub fn day_index(&self) -> u32 { self.day_index }

    /// Air or ground temperature at `p`, °C.
    pub fn ambient_c(&self, p: IVec3) -> f32 {
        self.ambient_parts(p, true)
    }

    /// `ambient_c` without the day/night swing: the day's mean at `p`, °C.
    /// Weather reads it so one cold night does not snow over a mild meadow.
    pub fn mean_c(&self, p: IVec3) -> f32 {
        self.ambient_parts(p, false)
    }

    fn ambient_parts(&self, p: IVec3, diurnal: bool) -> f32 {
        let Some(cfg) = self.cfg else { return self.flat_c };
        let column = self.column(&cfg, p.x, p.z);
        let y = cfg.world_y(p.y);
        let depth = (column.surface_m - y).max(0.0);
        let heat = landscape::lapse_heat(&cfg, column.heat, y.max(column.surface_m));
        // Dry air swings further; cloud cover holds the night warmth in.
        let swing = (3.0 + 5.0 * (1.0 - column.wet)) * (1.0 - 0.6 * self.cloud);
        let day = (std::f32::consts::TAU * (self.time_of_day - WARMEST)).cos();
        // Deep ground damps seasonal swings; the south runs half a year behind.
        let seasonal = column.season_c * column.hemisphere * self.year_wave() * (-depth / 8.0).exp();
        let diurnal = if diurnal { swing * day * (-depth / SKIN_M).exp() } else { 0.0 };
        landscape::heat_to_celsius(&cfg, heat) + seasonal + GEOTHERMAL_C_PER_M * depth + diurnal
    }

    /// Northern-calendar seasonal phase: +1 at the warmest mean air, -1 at the coldest.
    fn year_wave(&self) -> f32 {
        let year = ((self.day_index % YEAR_DAYS) as f32 + self.time_of_day - WARMEST_DAY) / YEAR_DAYS as f32;
        (std::f32::consts::TAU * year).cos()
    }

    /// The year at ground level under `p`; `None` where no climate applies.
    pub fn season_at(&self, p: IVec3) -> Option<LocalSeason> {
        let cfg = self.cfg?;
        let column = self.column(&cfg, p.x, p.z);
        let heat = landscape::lapse_heat(&cfg, column.heat, column.surface_m);
        // The swing felt here fades with the ramp, so the tropics read evergreen.
        let swing_c = column.season_c * column.hemisphere.abs();
        Some(LocalSeason { mean_c: landscape::heat_to_celsius(&cfg, heat), swing_c, hemisphere: column.hemisphere })
    }

    /// `ambient_c` as seen by `block`: liquid water does not sit below its floor.
    pub fn ambient_for(&self, p: IVec3, block: BlockId) -> f32 {
        let t = self.ambient_c(p);
        if block == BlockId::Water { t.max(WATER_FLOOR_C) } else { t }
    }

    /// `ambient_for`, except that water with open air above (`open`) sees the
    /// unfloored air when the `freeze_surface_water` switch is on.
    pub fn ambient_open(&self, p: IVec3, block: BlockId, open: bool) -> f32 {
        if open && super::heat::freeze_surface_water_enabled() { self.ambient_c(p) } else { self.ambient_for(p, block) }
    }

    fn column(&self, cfg: &WorldSampleConfig, x: i32, z: i32) -> Column {
        if let Some(c) = self.columns.borrow().get(&(x, z)) {
            return *c;
        }
        let (heat, wet) = landscape::lowland_climate(cfg, cfg.world_x(x), cfg.world_z(z));
        let surface_m = cfg.world_y(engine_worldgen::terrain_height(cfg, x, z) + 1);
        let (wx, wz) = (f64::from(cfg.world_x(x)), f64::from(cfg.world_z(z)));
        let side = |sin_lat: f64| (sin_lat / EQUATOR_RAMP).clamp(-1.0, 1.0) as f32;
        let (season_c, hemisphere) = if engine_worldgen::planetary::active(cfg) {
            let d = engine_worldgen::planetary::direction(cfg, wx, wz);
            let c = engine_worldgen::planetary::climate_at(cfg, d);
            ((c.annual_c - c.winter_c).max(0.0) as f32, side(engine_core::planet_frame::PlanetAxis::EARTHLIKE.latitude(d).sin()))
        } else if engine_worldgen::geo::integrated(cfg) {
            let p = engine_worldgen::geo::planet_for(cfg);
            (p.grid.bilinear(&p.season, wx, wz) as f32, side(engine_worldgen::geo::sin_latitude(cfg, wx, wz)))
        } else { (0.0, 1.0) };
        let c = Column { heat, wet, surface_m, season_c, hemisphere };
        let mut columns = self.columns.borrow_mut();
        if columns.len() >= COLUMNS {
            columns.clear();
        }
        columns.insert((x, z), c);
        c
    }
}

#[cfg(test)]
#[path = "climate_tests.rs"]
mod tests;
