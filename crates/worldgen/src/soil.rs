//! Pedogenic soil profiles (gate `engine_voxel::SOIL_PROFILES_GENERATOR`).
//!
//! Every column gets a soil order and a horizon sequence from `assets/soils.ron`,
//! chosen by the five classic state factors read from position alone:
//! climate (lapse-corrected heat and precipitation), relief (slope and hollow
//! curvature, giving the catena), parent material (surface sandiness), time
//! (a low-frequency surface-age field, young on floodplains) and the water
//! table that topography implies. The same `Profile` drives the generated
//! blocks and `soil_at`, so what the overlay and crops read is what you dig.
use crate::{WorldSampleConfig, saturate, value_noise2, value_noise3};
use engine_content::soils::{self, Order, SoilTable};
use crate::BlockId;
use std::cell::RefCell;

/// Maximum horizons per order the profile tracks.
const MAX_HORIZONS: usize = 8;
const SALT: u32 = 0x5011_7a3d;

/// Soil properties at one column, for overlays, crops and inspection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SoilSample {
    /// Row index into `assets/soils.ron` `orders`.
    pub order: usize,
    /// Order name from the table ("Mollisol", "Spodosol"...).
    pub order_name: &'static str,
    /// Fine-earth texture fractions of the A/B horizons, summing to 1.
    pub sand: f32,
    pub silt: f32,
    pub clay: f32,
    /// Organic matter of the A horizon, percent by mass.
    pub organic_pct: f32,
    /// Soil reaction (1:1 water).
    pub ph: f32,
    /// Plant-available nutrient indices 0..1.
    pub nitrogen: f32,
    pub phosphorus: f32,
    pub potassium: f32,
    /// Agronomic fertility 0..1 (nutrients, rooting depth, water, pH, aeration).
    pub fertility: f32,
    /// Drainage class 0 (very poorly drained) .. 1 (excessively drained).
    pub drainage: f32,
    /// Plant-available moisture 0..1 (climate plus topographic wetness).
    pub moisture: f32,
    /// Seasonal-high water table depth below the surface, metres.
    pub water_table_m: f32,
    /// Depth from the surface to the bottom of the last horizon, metres.
    pub solum_m: f32,
    /// Thickness of the topmost mineral or organic A/O horizons, metres.
    pub topsoil_m: f32,
    pub slope: f32,
    pub wetness: f32,
    pub temperature_c: f32,
}

#[derive(Clone, Copy, Debug)]
struct Profile {
    order: usize,
    /// Bottom depth of each horizon, metres, before boundary waviness.
    bottoms: [f32; MAX_HORIZONS],
    count: usize,
    water_table_m: f32,
    sample: SoilSample,
}

/// What the soil model says about one voxel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cell {
    /// Inside a horizon: generate this block.
    Horizon(BlockId),
    /// Below the profile: the column's rock host owns it.
    Rock,
}

fn within(r: (f32, f32), v: f32) -> bool {
    v >= r.0 && v <= r.1
}

fn classify(table: &SoilTable, t: f32, wet: f32, slope: f32, wetness: f32, sand: f32, age: f32) -> usize {
    table
        .orders
        .iter()
        .position(|o| {
            within(o.temperature_c, t) && within(o.wet, wet) && within(o.slope, slope)
                && within(o.wetness, wetness) && within(o.sand, sand) && within(o.age, age)
        })
        .unwrap_or(table.orders.len() - 1)
}

fn surface_m(cfg: &WorldSampleConfig, x: i32, z: i32) -> (f32, BlockId) {
    let (h, b) = crate::landscape::preview_surface_lod(cfg, x, z, 8.0);
    (h * cfg.voxel_meters(), b)
}

fn sandy(b: BlockId) -> bool {
    matches!(b, BlockId::Sand | BlockId::Sandstone | BlockId::OchreSandstone | BlockId::AlbicSilt)
}

fn build(cfg: &WorldSampleConfig, table: &'static SoilTable, x: i32, z: i32) -> Profile {
    let c = table.catena;
    let vm = cfg.voxel_meters();
    let (mx, mz) = (cfg.world_x(x), cfg.world_z(z));
    let r = cfg.blocks_for_span(c.neighbour_m).max(1);
    let (h, cover) = surface_m(cfg, x, z);
    let e = surface_m(cfg, x + r, z).0;
    let w = surface_m(cfg, x - r, z).0;
    let n = surface_m(cfg, x, z + r).0;
    let s = surface_m(cfg, x, z - r).0;
    let span = 2.0 * r as f32 * vm;
    let slope = ((e - w) / span).hypot((n - s) / span);
    // Positive in hollows and footslopes (colluvium sinks), negative on crests.
    let hollow = (e + w + n + s) * 0.25 - h;
    let hollow01 = saturate(hollow / c.hollow_m);
    let above_water = h - cfg.world_y(cfg.water_level());
    let low01 = if above_water < 0.0 { 1.0 } else { saturate(1.0 - above_water / 4.0) };

    let (heat, wet, _) = crate::landscape::visual_ecology(cfg, mx, mz, h);
    let t = crate::ecology::heat_celsius(heat);
    let seed = cfg.seed ^ SALT;
    let wetness = saturate(wet * 0.35 + hollow01 * 0.35 + low01 * 0.45 - slope * 0.6);
    let lith = value_noise2(mx / 1100.0, mz / 1100.0, seed.wrapping_add(11)) * 0.7
        + value_noise2(mx / 260.0, mz / 260.0, seed.wrapping_add(13)) * 0.3;
    let sand = if sandy(cover) { 1.0 } else { saturate((lith - 0.25) * 1.4) };
    let flat = saturate(1.0 - slope / 0.08);
    let age = saturate(
        value_noise2(mx / 1500.0, mz / 1500.0, seed.wrapping_add(17)) * 0.8 + 0.2 - low01 * flat * 0.55,
    );
    let order_i = classify(table, t, wet, slope, wetness, sand, age);
    let order: &'static Order = &table.orders[order_i];

    let development = saturate(age * 0.7 + 0.3);
    let factor = (1.0 - slope / c.slope_thin).max(c.min_factor);
    let mut bottoms = [0.0; MAX_HORIZONS];
    let mut depth = 0.0;
    let mut topsoil = 0.0;
    let count = order.horizons.len().min(MAX_HORIZONS);
    for (i, hz) in order.horizons.iter().take(count).enumerate() {
        let jitter = value_noise2(mx / 37.0, mz / 37.0, seed.wrapping_add(31 + i as u32));
        let mut thick = (hz.min_m + (hz.max_m - hz.min_m) * (development * 0.7 + jitter * 0.3)) * factor;
        if hz.cumulic {
            thick *= 1.0 + c.colluvium_gain * hollow01;
        }
        depth = (depth + thick).min(c.max_depth_m);
        bottoms[i] = depth;
        let surface_horizon = hz.name.starts_with('A') || hz.name.starts_with('O');
        if (i == 0 || surface_horizon) && (i == 0 || topsoil == bottoms[i - 1]) {
            topsoil = depth;
        }
    }
    let g = table.gley;
    let water_table_m = g.dry_table_m + (g.wet_table_m - g.dry_table_m) * wetness;

    // Properties: the order's modal pedon nudged by the local factors.
    let parent_sand = sand * 90.0;
    let mut sp = order.sand_pct + (parent_sand - order.sand_pct) * 0.3;
    let mut cp = order.clay_pct * (1.0 - (sp - order.sand_pct) / 100.0);
    sp = sp.clamp(1.0, 98.0);
    cp = cp.clamp(1.0, 90.0);
    let mut si = (100.0 - sp - cp).max(1.0);
    let sum = sp + cp + si;
    sp /= sum;
    cp /= sum;
    si /= sum;
    let cold = 1.0 + saturate((10.0 - t) / 20.0) * 0.5;
    let organic_pct = (order.organic_pct * (0.6 + 0.8 * wet) * cold * (1.0 + hollow01 * 0.5)).min(80.0);
    let ph = (order.ph - (wet - 0.5) * 0.8).clamp(3.5, 9.5);
    let moisture = saturate(wet * 0.6 + wetness * 0.5 + cp * 0.3 - sp * 0.2);
    let drainage = saturate(1.0 - wetness * 0.9 + sp * 0.5 - cp * 0.4 + slope * 0.5);
    let nitrogen = saturate(organic_pct / 6.0) * 0.8 + 0.2 * order.fertility;
    let phosphorus = saturate(order.fertility * (1.2 - age * 0.5));
    let potassium = saturate(cp * 1.4 + 0.3 - age * 0.25) * (0.5 + 0.5 * order.fertility);
    let ph_fit = 1.0 - saturate((ph - 6.5).abs() / 3.0) * 0.6;
    let rooting = saturate(depth.min(water_table_m) / 1.0).sqrt();
    let water_fit = 1.0 - (moisture - 0.55).abs() * 0.9;
    let aeration = if water_table_m < 0.3 { 0.6 } else { 1.0 };
    let nutrients = nitrogen * 0.4 + phosphorus * 0.3 + potassium * 0.3;
    let fertility = saturate(
        (order.fertility * 0.55 + nutrients * 0.45) * ph_fit * rooting.max(0.2) * water_fit.max(0.2) * aeration,
    );
    let sample = SoilSample {
        order: order_i,
        order_name: order.name.as_str(),
        sand: sp,
        silt: si,
        clay: cp,
        organic_pct,
        ph,
        nitrogen,
        phosphorus,
        potassium,
        fertility,
        drainage,
        moisture,
        water_table_m,
        solum_m: depth,
        topsoil_m: topsoil,
        slope,
        wetness,
        temperature_c: t,
    };
    Profile { order: order_i, bottoms, count, water_table_m, sample }
}

const CACHE: usize = 1024;
type Slot = Option<(WorldSampleConfig, i32, i32, Profile)>;
thread_local! {
    static PROFILES: RefCell<Vec<Slot>> = RefCell::new(vec![None; CACHE]);
}

fn profile(cfg: &WorldSampleConfig, table: &'static SoilTable, x: i32, z: i32) -> Profile {
    let key = (crate::hash_u32((x as u32).wrapping_mul(0x9e37_79b9) ^ (z as u32).wrapping_mul(0x85eb_ca6b)) as usize)
        % CACHE;
    let hit = PROFILES.with(|c| {
        c.borrow()[key].as_ref().and_then(|(k, kx, kz, p)| (k == cfg && *kx == x && *kz == z).then_some(*p))
    });
    if let Some(p) = hit {
        return p;
    }
    let p = build(cfg, table, x, z);
    PROFILES.with(|c| c.borrow_mut()[key] = Some((*cfg, x, z, p)));
    p
}

/// Soil properties at voxel column (`x`, `z`). Deterministic in position and
/// `cfg`; valid on every world (the gate only decides whether blocks follow it).
/// Costs five preview-height samples and one climate read, cached per thread.
pub fn soil_at(cfg: &WorldSampleConfig, x: i32, z: i32) -> Option<SoilSample> {
    let table = soils::table()?;
    Some(profile(cfg, table, x, z).sample)
}

/// Agronomic fertility 0..1 at a voxel column; 0.5 when the table failed to load.
pub fn fertility_at(cfg: &WorldSampleConfig, x: i32, z: i32) -> f32 {
    soil_at(cfg, x, z).map_or(0.5, |s| s.fertility)
}

fn mottled(m: glam::Vec3, cell: f32, fraction: f32, seed: u32) -> bool {
    if fraction <= 0.0 {
        return false;
    }
    let q = m / cell;
    // Value noise piles up near 0.5; spread it so `fraction` reads as area.
    let v = saturate((value_noise3(q.x, q.y, q.z, seed) - 0.5) * 2.2 + 0.5);
    v < fraction
}

/// Block for voxel `p` below a planet column's surface, or `None` when this
/// column keeps its historical fill (rock floor, ore, ice, sea bed, cover the
/// table does not weather).
pub(crate) fn cell(cfg: &WorldSampleConfig, p: glam::IVec3, column: &crate::ColumnSample) -> Option<Cell> {
    let table = soils::table()?;
    if p.y >= column.height || !table.applies_to.contains(&column.filler) {
        return None;
    }
    if column.height < cfg.water_level() {
        return None;
    }
    let vm = cfg.voxel_meters();
    let depth = (column.height - p.y) as f32 * vm - vm * 0.5;
    if depth > table.catena.max_depth_m + 1.0 {
        return None;
    }
    let pr = profile(cfg, table, p.x, p.z);
    let order = &table.orders[pr.order];
    let m = glam::Vec3::new(cfg.world_x(p.x), cfg.world_y(p.y), cfg.world_z(p.z));
    let c = table.catena;
    let seed = cfg.seed ^ SALT;
    let mut top = 0.0;
    for i in 0..pr.count {
        let hz = &order.horizons[i];
        let thick = pr.bottoms[i] - top;
        let wave = (value_noise2(m.x / c.boundary_cell_m, m.z / c.boundary_cell_m, seed.wrapping_add(101 + i as u32))
            - 0.5)
            * 2.0
            * hz.wavy
            * thick;
        let bottom = if i + 1 == pr.count { pr.bottoms[i] + wave.min(0.0) * 0.5 } else { pr.bottoms[i] + wave };
        if depth < bottom {
            let mut block = hz.block;
            if let Some(mb) = hz.mottle
                && mottled(m, c.mottle_cell_m, hz.mottle_fraction, seed.wrapping_add(211 + i as u32))
            {
                block = mb;
            }
            let g = table.gley;
            // Peat stays organic and caliche stays cemented below the table.
            let mineral = matches!(block.soil_equivalent(), BlockId::Dirt | BlockId::Clay | BlockId::Sand)
                && block != BlockId::GleyClay;
            if mineral && depth > pr.water_table_m {
                block = if mottled(m, c.mottle_cell_m, g.mottle_fraction * 0.5, seed.wrapping_add(307)) { g.mottle } else { g.matrix };
            } else if mineral && depth > pr.water_table_m - g.fringe_m
                && mottled(m, c.mottle_cell_m, g.mottle_fraction, seed.wrapping_add(307))
            {
                block = g.mottle;
            }
            return Some(Cell::Horizon(block));
        }
        top = pr.bottoms[i];
    }
    Some(Cell::Rock)
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::VoxelScalePreset;

    fn cfg() -> WorldSampleConfig {
        WorldSampleConfig {
            planet: None,
            generator_version: engine_voxel::SOIL_PROFILES_GENERATOR,
            seed: 7,
            world_type: crate::WorldType::Planet,
            voxel_scale: VoxelScalePreset::OneMeter,
        }
    }

    #[test]
    fn classify_follows_state_factors() {
        let t = soils::table().unwrap();
        let name = |i: usize| t.orders[i].name.as_str();
        assert_eq!(name(classify(t, 10.0, 0.45, 0.02, 0.3, 0.2, 0.7)), "Mollisol");
        assert_eq!(name(classify(t, 26.0, 0.85, 0.05, 0.3, 0.2, 0.8)), "Oxisol");
        assert_eq!(name(classify(t, 25.0, 0.1, 0.05, 0.1, 0.3, 0.7)), "Aridisol");
        assert_eq!(name(classify(t, 5.0, 0.7, 0.05, 0.3, 0.8, 0.6)), "Spodosol");
        assert_eq!(name(classify(t, -10.0, 0.5, 0.05, 0.3, 0.3, 0.6)), "Gelisol");
        assert_eq!(name(classify(t, 10.0, 0.7, 0.01, 0.9, 0.3, 0.6)), "Histosol");
        assert_eq!(name(classify(t, 10.0, 0.5, 0.9, 0.1, 0.3, 0.6)), "Entisol (Orthent)");
    }

    #[test]
    fn soil_at_is_deterministic_and_bounded() {
        let c = cfg();
        for (x, z) in [(0, 0), (900, -300), (-4000, 2500)] {
            let a = soil_at(&c, x, z).unwrap();
            assert_eq!(Some(a), soil_at(&c, x, z));
            assert!((0.0..=1.0).contains(&a.fertility), "{a:?}");
            assert!(((a.sand + a.silt + a.clay) - 1.0).abs() < 1e-3, "{a:?}");
        }
    }
}
