//! Wind strength table (`assets/wind_scale.ron`): what each wind speed does.
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

const SOURCE: &str = include_str!("../../../assets/wind_scale.ron");

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindRow {
    pub speed: f32,
    pub bed: f32,
    pub force: f32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindScale {
    pub rows: Vec<WindRow>,
}

impl WindScale {
    /// Linear blend between neighbouring rows; clamps outside the table.
    pub fn row(&self, speed: f32) -> WindRow {
        let r = &self.rows;
        let (Some(first), Some(last)) = (r.first(), r.last()) else {
            return WindRow { speed, bed: 1.0, force: 0.0 };
        };
        if speed <= first.speed {
            return WindRow { speed, ..*first };
        }
        for w in r.windows(2) {
            if speed <= w[1].speed {
                let span = (w[1].speed - w[0].speed).max(f32::EPSILON);
                let t = (speed - w[0].speed) / span;
                return WindRow {
                    speed,
                    bed: w[0].bed + (w[1].bed - w[0].bed) * t,
                    force: w[0].force + (w[1].force - w[0].force) * t,
                };
            }
        }
        WindRow { speed, ..*last }
    }
}

pub fn wind_scale() -> &'static WindScale {
    static TABLE: OnceLock<WindScale> = OnceLock::new();
    TABLE.get_or_init(|| {
        ron::from_str(SOURCE).unwrap_or_else(|e| {
            eprintln!("[wind] assets/wind_scale.ron: {e}");
            WindScale::default()
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_matches_old_literals() {
        let t = wind_scale();
        let text = ron::to_string(t).unwrap();
        assert_eq!(&ron::from_str::<WindScale>(&text).unwrap(), t);
        for s in [3.0f32, 10.0, 25.0] {
            let old_bed = 0.18 + 0.82 * (s / 8.0).clamp(0.0, 1.0);
            let old_force = ((s - 8.0) / 40.0).clamp(0.0, 1.0);
            assert!((t.row(s).bed - old_bed).abs() < 1e-5);
            assert!((t.row(s).force - old_force).abs() < 1e-5);
        }
    }
}
