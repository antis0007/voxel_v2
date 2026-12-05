//! One latitude profile of the circulation belts, shared by the weather models:
//! pressure forcing, cloud climatology and drift, and storm genesis and steering.

use engine_content::climate::BeltDials;
use std::f64::consts::PI;

/// The belts at one moment of the year. Latitudes are degrees from the belts' own
/// equator (the equatorial low), which follows the sun by `sun_shift_deg`.
#[derive(Clone, Copy, Debug)]
pub struct Profile {
    pub equator_low_deg: f64,
    pub high_deg: f64,
    pub storm_low_deg: f64,
    /// `sun_follow` times the subsolar latitude, degrees north.
    pub sun_shift_deg: f64,
}

/// Which surface wind belt a latitude lies in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Belt {
    Trades,
    Westerlies,
    Polar,
}

impl Profile {
    pub fn at(d: &BeltDials, subsolar_deg: f64) -> Self {
        Self { equator_low_deg: d.equator_low_deg, high_deg: d.high_deg, storm_low_deg: d.storm_low_deg, sun_shift_deg: d.sun_follow * subsolar_deg }
    }

    /// Degrees from the equatorial low, positive north. Continuous across the equator.
    pub fn from_low(&self, lat_deg: f64) -> f64 {
        lat_deg - self.sun_shift_deg - self.equator_low_deg
    }

    /// Hemisphere-relative latitude (positive toward that pole) of a belt given in dial
    /// degrees, for `hemisphere` +1 north or -1 south.
    pub fn poleward(&self, belt_deg: f64, hemisphere: f64) -> f64 {
        (belt_deg - self.equator_low_deg) + hemisphere * (self.sun_shift_deg + self.equator_low_deg)
    }

    fn spans(&self) -> (f64, f64) {
        (self.high_deg - self.equator_low_deg, self.storm_low_deg - self.equator_low_deg)
    }

    /// Pressure shape in [-1, 1]: lows at the equatorial and storm lows, highs between and poleward.
    pub fn pressure(&self, lat_deg: f64) -> f64 {
        -(PI * self.from_low(lat_deg) / (self.high_deg - self.equator_low_deg)).cos()
    }

    pub fn belt(&self, lat_deg: f64) -> Belt {
        let a = self.from_low(lat_deg).abs();
        let (h, s) = self.spans();
        if a < h { Belt::Trades } else if a < s { Belt::Westerlies } else { Belt::Polar }
    }

    /// Zonal wind shape in [-1, 1], positive eastward: easterly trades below the high,
    /// westerlies to the storm low, easterlies beyond. Zero where two belts meet.
    pub fn zonal(&self, lat_deg: f64) -> f64 {
        let a = self.from_low(lat_deg).abs();
        let (h, s) = self.spans();
        match self.belt(lat_deg) {
            Belt::Trades => -(PI * a / h).sin(),
            Belt::Westerlies => (PI * (a - h) / (s - h)).sin(),
            Belt::Polar => -(PI * ((a - s) / (s - h)).min(1.0)).sin(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zonal_changes_sign_at_belts() {
        let p = Profile::at(&BeltDials::default(), 0.0);
        assert!(p.zonal(29.0) < 0.0 && p.zonal(31.0) > 0.0);
        assert!(p.zonal(59.0) > 0.0 && p.zonal(61.0) < 0.0);
        assert!(p.pressure(0.0) < p.pressure(30.0) && p.pressure(60.0) < p.pressure(30.0));
        // The belts follow the sun together and stay continuous across the equator.
        let d = BeltDials::default();
        let summer = Profile::at(&d, 20.0);
        let shift = d.sun_follow * 20.0;
        assert!(summer.zonal(29.0 + shift) < 0.0 && summer.zonal(31.0 + shift) > 0.0);
        assert!(summer.zonal(-29.0 + shift) < 0.0 && summer.zonal(-31.0 + shift) > 0.0);
        assert!((summer.zonal(1e-6) - summer.zonal(-1e-6)).abs() < 1e-6);
        assert!((summer.poleward(d.high_deg, 1.0) - (30.0 + shift)).abs() < 1e-12);
        assert!((summer.poleward(d.high_deg, -1.0) - (30.0 - shift)).abs() < 1e-12);
    }
}
