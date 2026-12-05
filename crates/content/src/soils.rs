//! Soil orders and horizon sequences (`assets/soils.ron`). No runtime file IO.
use crate::BlockId;
use std::sync::LazyLock;

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
pub struct Horizon {
    pub name: String,
    pub block: BlockId,
    pub min_m: f32,
    pub max_m: f32,
    #[serde(default)]
    pub mottle: Option<BlockId>,
    #[serde(default)]
    pub mottle_fraction: f32,
    #[serde(default)]
    pub wavy: f32,
    #[serde(default)]
    pub cumulic: bool,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
pub struct Order {
    pub name: String,
    #[serde(default)]
    pub note: String,
    pub temperature_c: (f32, f32),
    pub wet: (f32, f32),
    pub slope: (f32, f32),
    pub wetness: (f32, f32),
    pub sand: (f32, f32),
    pub age: (f32, f32),
    pub horizons: Vec<Horizon>,
    pub sand_pct: f32,
    pub silt_pct: f32,
    pub clay_pct: f32,
    pub organic_pct: f32,
    pub ph: f32,
    pub fertility: f32,
}

#[derive(Clone, Copy, Debug, serde::Deserialize, serde::Serialize)]
pub struct Catena {
    pub neighbour_m: f32,
    pub slope_thin: f32,
    pub min_factor: f32,
    pub colluvium_gain: f32,
    pub hollow_m: f32,
    pub max_depth_m: f32,
    pub mottle_cell_m: f32,
    pub boundary_cell_m: f32,
}

#[derive(Clone, Copy, Debug, serde::Deserialize, serde::Serialize)]
pub struct Gley {
    pub matrix: BlockId,
    pub mottle: BlockId,
    pub mottle_fraction: f32,
    pub fringe_m: f32,
    pub dry_table_m: f32,
    pub wet_table_m: f32,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
pub struct SoilTable {
    pub applies_to: Vec<BlockId>,
    pub catena: Catena,
    pub gley: Gley,
    pub orders: Vec<Order>,
}

impl SoilTable {
    pub fn validate(&self) -> Result<(), String> {
        if self.orders.is_empty() {
            return Err("soils: no orders".into());
        }
        if self.catena.mottle_cell_m <= 0.0 || self.catena.boundary_cell_m <= 0.0 || self.catena.neighbour_m <= 0.0 {
            return Err("soils: catena cell sizes must be positive".into());
        }
        for o in &self.orders {
            if o.horizons.is_empty() {
                return Err(format!("soils: {} has no horizons", o.name));
            }
            let texture = o.sand_pct + o.silt_pct + o.clay_pct;
            if (texture - 100.0).abs() > 0.5 {
                return Err(format!("soils: {} texture sums to {texture}", o.name));
            }
            for h in &o.horizons {
                if h.min_m < 0.0 || h.max_m < h.min_m || !(0.0..=1.0).contains(&h.mottle_fraction) {
                    return Err(format!("soils: {} {} has a bad range", o.name, h.name));
                }
            }
        }
        Ok(())
    }
}

/// Fail closed: a broken table leaves soil profiles off rather than guessing.
pub static SOILS: LazyLock<Result<SoilTable, String>> = LazyLock::new(|| {
    let table: SoilTable = ron::from_str(include_str!("../../../assets/soils.ron")).map_err(|e| e.to_string())?;
    table.validate()?;
    Ok(table)
});

pub fn table() -> Option<&'static SoilTable> {
    SOILS.as_ref().ok()
}

#[cfg(test)]
mod tests {
    #[test]
    fn soils_ron_round_trips() {
        let table = super::SOILS.as_ref().unwrap();
        let encoded = ron::to_string(table).unwrap();
        let decoded: super::SoilTable = ron::from_str(&encoded).unwrap();
        assert_eq!(decoded.orders.len(), table.orders.len());
    }
}
