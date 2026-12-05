//! Field agronomy: soil nutrients, pH, moisture, tilth, temperature fit and crowding,
//! all derived from the world each time they are read. Nothing here is saved.
//!
//! Ground richness comes from [`crate::fertility::fertility_at`]. N/P/K start from it and
//! shift with neighbouring plots: heavy feeders drain, nitrogen fixers add, resting tilled
//! beds (fallow) and mixed neighbours (rotation) restore. The result scales growth rolls.
use super::{BED, Key, stage, table};
use crate::world::{BlockId as B, World};
use glam::IVec3;

/// Plots this many cells away (horizontally, ±1 vertically) count as one field.
const FIELD_RADIUS: i32 = 3;
/// Same-crop neighbours beyond this raise blight pressure.
const CROWD_LIMIT: u32 = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
pub enum Moisture {
    Dry,
    Moist,
    Wet,
}

impl Moisture {
    pub fn word(self) -> &'static str {
        match self {
            Self::Dry => "Dry",
            Self::Moist => "Moist",
            Self::Wet => "Wet",
        }
    }
    fn level(self) -> i32 {
        self as i32
    }
}

#[derive(Clone, Debug, serde::Deserialize)]
pub struct Need {
    pub crop: B,
    pub ph: (f32, f32),
    pub demand: (u8, u8, u8),
    pub fixes_n: bool,
    pub moisture: Moisture,
    pub ideal_c: (i32, i32),
}

const AGRONOMY_RON: &str = include_str!("../../../../../assets/agronomy.ron");

static NEEDS: std::sync::LazyLock<Vec<Need>> = std::sync::LazyLock::new(|| {
    ron::from_str(AGRONOMY_RON).unwrap_or_else(|error| {
        eprintln!("[farming] assets/agronomy.ron: {error}");
        Vec::new()
    })
});

pub fn need(crop: B) -> Option<&'static Need> {
    NEEDS.iter().find(|n| n.crop == crop)
}

/// What holds a crop back most, in player words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    Nitrogen,
    Phosphorus,
    Potassium,
    Acidic,
    Alkaline,
    TooDry,
    TooWet,
    Waterlogged,
    TooCold,
    TooHot,
    Compacted,
    Blight,
    OutOfSeason,
    NoLight,
    WrongSoil,
}

impl Limit {
    pub fn word(self) -> &'static str {
        match self {
            Self::Nitrogen => "Nitrogen Low",
            Self::Phosphorus => "Phosphorus Low",
            Self::Potassium => "Potassium Low",
            Self::Acidic => "Soil Too Acidic",
            Self::Alkaline => "Soil Too Alkaline",
            Self::TooDry => "Too Dry",
            Self::TooWet => "Too Wet",
            Self::Waterlogged => "Waterlogged",
            Self::TooCold => "Too Cold",
            Self::TooHot => "Too Hot",
            Self::Compacted => "Compacted Soil",
            Self::Blight => "Blight Risk",
            Self::OutOfSeason => "Out of Season",
            Self::NoLight => "Light Wrong",
            Self::WrongSoil => "Wrong Soil",
        }
    }
}

/// Derived soil state under a plant cell.
#[derive(Clone, Copy, Debug)]
pub struct Soil {
    pub fertility: f32,
    pub n: f32,
    pub p: f32,
    pub k: f32,
    pub ph: f32,
    pub moisture: Moisture,
    pub tilled: bool,
    pub same_crop: u32,
    pub distinct_crops: u32,
}

fn hash01(seed: u32, p: IVec3, salt: u64) -> f32 {
    (stage::roll(seed, p, salt) % 10_000) as f32 / 10_000.0
}

fn base_ph(ground: B) -> f32 {
    match ground {
        B::Sand => 5.6,
        B::Clay => 7.8,
        B::Mud => 6.6,
        B::SnowGrass => 5.8,
        B::Grass => 6.3,
        B::FungalSoil => 6.8,
        _ => 6.6,
    }
}

/// Soil at plant cell `p`; `wet` is whether water reaches the plant (from `conditions`).
/// `own` is the plot's crop row, left out of the neighbour counts.
pub fn soil(world: &World, p: IVec3, wet: bool, own: Option<u8>) -> Soil {
    let fertility = crate::fertility::fertility_at(world, p).unwrap_or(0.5);
    let ground = world.get(p - IVec3::Y);
    // Patches of 8 cells share a jitter so fields read as fields, not noise.
    let patch = IVec3::new(p.x.div_euclid(8), 0, p.z.div_euclid(8));
    let jitter = |salt| 0.85 + 0.3 * hash01(world.seed, patch, salt);
    let (mut n, mut ph_, mut k) = (fertility * jitter(0x4e), fertility * jitter(0x50), fertility * jitter(0x4b));
    let ph = base_ph(ground) + (hash01(world.seed, patch, 0x7048) - 0.5) * 0.8;
    let own_crop = own.and_then(table::get).map(|c| c.crop);
    let (mut same, mut fallow, mut seen) = (0u32, 0u32, Vec::<B>::new());
    for dy in -1..=1 {
        for dz in -FIELD_RADIUS..=FIELD_RADIUS {
            for dx in -FIELD_RADIUS..=FIELD_RADIUS {
                if dx == 0 && dy == 0 && dz == 0 {
                    continue;
                }
                let at = p + IVec3::new(dx, dy, dz);
                let key: Key = (at.x, at.y, at.z);
                if let Some(plot) = world.farming.plots.get(&key) {
                    let Some(crop) = table::get(plot.crop) else { continue };
                    if Some(crop.crop) == own_crop {
                        same += 1;
                    }
                    if !seen.contains(&crop.crop) {
                        seen.push(crop.crop);
                    }
                    if let Some(nd) = need(crop.crop) {
                        n -= f32::from(nd.demand.0) * 0.015;
                        ph_ -= f32::from(nd.demand.1) * 0.015;
                        k -= f32::from(nd.demand.2) * 0.015;
                        if nd.fixes_n {
                            n += 0.05;
                        }
                    }
                } else if dy == 0 && world.get(at - IVec3::Y) == BED && world.get(at).is_empty() {
                    fallow += 1;
                }
            }
        }
    }
    // Resting beds and mixed planting restore the field.
    let rest = (fallow as f32 * 0.012).min(0.15) + if seen.len() >= 3 { 0.08 } else { 0.0 };
    let clamp = |v: f32| (v + rest).clamp(0.0, 1.0);
    let touching = [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z]
        .iter()
        .any(|&d| world.get(p + d) == B::Water || world.get(p - IVec3::Y + d) == B::Water);
    let moisture = if ground == B::Mud || (wet && touching) {
        Moisture::Wet
    } else if wet {
        Moisture::Moist
    } else {
        Moisture::Dry
    };
    Soil {
        fertility,
        n: clamp(n),
        p: clamp(ph_),
        k: clamp(k),
        ph,
        moisture,
        tilled: ground == BED,
        same_crop: same,
        distinct_crops: seen.len() as u32,
    }
}

/// How well a crop suits a soil: growth scale and the weakest factor.
#[derive(Clone, Copy, Debug)]
pub struct Fit {
    /// Growth-roll scale, per mille (1000 = table rate).
    pub scale_per_mille: u32,
    pub limit: Option<Limit>,
}

pub fn fit(world: &World, p: IVec3, crop: &table::Crop, soil: &Soil) -> Fit {
    let Some(nd) = need(crop.crop) else { return Fit { scale_per_mille: 1000, limit: None } };
    let mut factors: Vec<(f32, Limit)> = Vec::with_capacity(8);
    for (demand, supply, limit) in [
        (nd.demand.0, soil.n, Limit::Nitrogen),
        (nd.demand.1, soil.p, Limit::Phosphorus),
        (nd.demand.2, soil.k, Limit::Potassium),
    ] {
        if demand > 0 {
            factors.push(((supply / (0.25 * f32::from(demand))).clamp(0.3, 1.15), limit));
        }
    }
    let (lo, hi) = nd.ph;
    if soil.ph < lo {
        factors.push(((1.0 - 0.35 * (lo - soil.ph)).max(0.3), Limit::Acidic));
    } else if soil.ph > hi {
        factors.push(((1.0 - 0.35 * (soil.ph - hi)).max(0.3), Limit::Alkaline));
    }
    let gap = soil.moisture.level() - nd.moisture.level();
    let water = match (gap, nd.moisture) {
        (0, _) => 1.0,
        (g, _) if g < 0 => if g == -1 { 0.7 } else { 0.4 },
        (_, Moisture::Dry) => 0.55,
        _ => 0.65,
    };
    if water < 1.0 {
        let limit = if gap < 0 {
            Limit::TooDry
        } else if soil.moisture == Moisture::Wet {
            Limit::Waterlogged
        } else {
            Limit::TooWet
        };
        factors.push((water, limit));
    }
    let c = world.sandbox.climate.mean_c(p);
    let (clo, chi) = (nd.ideal_c.0 as f32, nd.ideal_c.1 as f32);
    if c < clo {
        factors.push(((1.0 - (clo - c) * 0.04).max(0.6), Limit::TooCold));
    } else if c > chi {
        factors.push(((1.0 - (c - chi) * 0.04).max(0.6), Limit::TooHot));
    } else {
        factors.push((1.1, Limit::TooCold));
    }
    if !soil.tilled {
        factors.push((0.85, Limit::Compacted));
    }
    if soil.same_crop > CROWD_LIMIT {
        factors.push(((1.0 - (soil.same_crop - CROWD_LIMIT) as f32 * 0.02).max(0.6), Limit::Blight));
    }
    let product: f32 = factors.iter().map(|f| f.0).product();
    let limit = factors
        .iter()
        .filter(|f| f.0 < 1.0)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|f| f.1);
    Fit { scale_per_mille: (product * 1000.0).round().clamp(250.0, 1300.0) as u32, limit }
}

/// Growth scale for the tick, per mille.
pub fn scale(world: &World, p: IVec3, row: u8, crop: &table::Crop, wet: bool) -> u32 {
    if need(crop.crop).is_none() {
        return 1000;
    }
    fit(world, p, crop, &soil(world, p, wet, Some(row))).scale_per_mille
}

/// Everything the look-at panel shows for a crop or plantable ground.
#[derive(Clone, Copy, Debug)]
pub struct Reading {
    /// Planted crop, or the held seed being judged.
    pub crop: Option<B>,
    /// True when `crop` is a held seed, not a planted plot.
    pub candidate: bool,
    pub growth: f32,
    pub ready: bool,
    /// Expected days to ripen; `None` when stalled or ripe.
    pub eta_days: Option<f32>,
    pub stalled: bool,
    pub soil: Soil,
    pub fit: Option<Fit>,
    pub limit: Option<Limit>,
}

fn climate_limit(world: &World, p: IVec3, crop: &table::Crop) -> Option<Limit> {
    if !world.rules.systems.enabled("crop_climate") {
        return None;
    }
    let c = world.sandbox.climate.mean_c(p);
    if !crop.warm_enough(c) {
        let [lo, _] = crop.grow_c.unwrap_or(table::GROW_C);
        return Some(if c < lo as f32 { Limit::TooCold } else { Limit::TooHot });
    }
    (!crop.in_season(world.sandbox.climate.day_index())).then_some(Limit::OutOfSeason)
}

fn enabled(world: &World) -> bool {
    world.rules.systems.enabled("crop_agronomy")
}

/// Reading for the cell under the crosshair. `held` is the held block item, judged as
/// a seed on the cell above `cell` when no plot is there.
pub fn read(world: &World, cell: IVec3, held: Option<B>) -> Option<Reading> {
    if let Some(plot) = world.farming.plots.get(&(cell.x, cell.y, cell.z)).copied()
        && let Some(crop) = table::get(plot.crop)
    {
        let c = super::conditions(world, cell, crop);
        let wet = c.is_some_and(|c| c.wet);
        let soil = soil(world, cell, wet, Some(plot.crop));
        let fit = (enabled(world) && need(crop.crop).is_some()).then(|| fit(world, cell, crop, &soil));
        let mature = crop.mature().max(1);
        let ready = plot.stage >= crop.mature();
        let mut limit = climate_limit(world, cell, crop);
        let mut chance = c.map_or(0, |c| stage::chance(crop, c));
        if chance == 0 && limit.is_none() {
            limit = Some(match c {
                Some(c) if !c.soil => Limit::WrongSoil,
                _ => Limit::NoLight,
            });
        }
        if limit.is_some() {
            chance = 0;
        }
        let scale = fit.map_or(1000, |f| f.scale_per_mille) * super::soil_scale(world, cell) / 1000;
        let chance = if chance == 0 { 0 } else { (chance * scale / 1000).clamp(1, 1000) };
        let eta_days = (!ready && chance > 0).then(|| {
            let rolls = f32::from(mature - plot.stage) * 1000.0 / chance as f32;
            rolls * crop.roll_ticks as f32 / crate::world::travel::DAY_TICKS as f32
        });
        return Some(Reading {
            crop: Some(crop.crop),
            candidate: false,
            growth: f32::from(plot.stage.min(mature)) / f32::from(mature),
            ready,
            eta_days,
            stalled: !ready && chance == 0,
            soil,
            limit: limit.or(fit.and_then(|f| f.limit)),
            fit,
        });
    }
    let ground = world.get(cell);
    if !matches!(ground, B::Grass | B::Dirt | B::SnowGrass | B::Mud | B::Clay | B::Sand) && ground != BED {
        return None;
    }
    let above = cell + IVec3::Y;
    if !world.get(above).is_empty() {
        return None;
    }
    let candidate = held.and_then(table::by_seed).filter(|(_, c)| c.planting == table::Planting::Soil);
    let (wet, crop_fit, limit) = match candidate {
        Some((_, crop)) => {
            let c = super::conditions(world, above, crop);
            let wet = c.is_some_and(|c| c.wet);
            let s = soil(world, above, wet, None);
            let f = enabled(world).then(|| fit(world, above, crop, &s));
            let soil_ok = c.is_some_and(|c| c.soil) || crop.grows_in(ground);
            let lim = climate_limit(world, above, crop)
                .or((!soil_ok).then_some(Limit::WrongSoil))
                .or(f.and_then(|f| f.limit));
            (wet, f, lim)
        }
        None => (water_near(world, above), None, None),
    };
    // Show plain ground only on tilled beds or with seeds in hand.
    if candidate.is_none() && ground != BED {
        return None;
    }
    Some(Reading {
        crop: candidate.map(|(_, c)| c.crop),
        candidate: candidate.is_some(),
        growth: 0.0,
        ready: false,
        eta_days: None,
        stalled: false,
        soil: soil(world, above, wet, None),
        fit: crop_fit,
        limit,
    })
}

fn water_near(world: &World, p: IVec3) -> bool {
    (-1..=0).any(|dy| (-4..=4).any(|dz| (-4..=4).any(|dx| world.get(p + IVec3::new(dx, dy, dz)) == B::Water)))
}

/// Totals for plots near a point, for the field panel.
#[derive(Clone, Copy, Debug, Default)]
pub struct Summary {
    pub plots: u32,
    pub ready: u32,
    pub stalled: u32,
    pub mean_growth: f32,
    /// Expected harvest items from every plot in range.
    pub yield_forecast: f32,
    pub mean_fit: f32,
    /// Most common limit and how many plots it holds back.
    pub top_limit: Option<(Limit, u32)>,
    pub soonest_days: Option<f32>,
}

/// At most this many plots are read per summary, nearest first by scan order.
const SUMMARY_CAP: usize = 256;

pub fn summary(world: &World, centre: IVec3, radius: i32) -> Summary {
    let mut s = Summary::default();
    let mut limits: Vec<(Limit, u32)> = Vec::new();
    let (mut growth, mut fit_sum, mut fit_n) = (0.0, 0.0, 0u32);
    let r2 = radius * radius;
    let cells: Vec<IVec3> = world
        .farming
        .plots
        .keys()
        .map(|k| IVec3::new(k.0, k.1, k.2))
        .filter(|p| (*p - centre).length_squared() <= r2)
        .take(SUMMARY_CAP)
        .collect();
    for p in cells {
        let Some(r) = read(world, p, None) else { continue };
        let Some(crop) = r.crop.and_then(|b| table::CROPS.iter().find(|c| c.crop == b)) else { continue };
        s.plots += 1;
        s.ready += u32::from(r.ready);
        s.stalled += u32::from(r.stalled);
        growth += r.growth;
        s.yield_forecast += (crop.yield_min + crop.yield_max) as f32 * 0.5;
        if let Some(f) = r.fit {
            fit_sum += f.scale_per_mille as f32 / 1000.0;
            fit_n += 1;
        }
        if let Some(d) = r.eta_days {
            s.soonest_days = Some(s.soonest_days.map_or(d, |m: f32| m.min(d)));
        }
        if let Some(l) = r.limit.filter(|_| !r.ready) {
            match limits.iter_mut().find(|e| e.0 == l) {
                Some(e) => e.1 += 1,
                None => limits.push((l, 1)),
            }
        }
    }
    if s.plots > 0 {
        s.mean_growth = growth / s.plots as f32;
    }
    s.mean_fit = if fit_n > 0 { fit_sum / fit_n as f32 } else { 1.0 };
    s.top_limit = limits.into_iter().max_by_key(|e| e.1);
    s
}

#[cfg(test)]
mod tests {
    #[test]
    fn agronomy_ron_parses_and_names_crops() {
        let needs: Vec<super::Need> = ron::from_str(super::AGRONOMY_RON).unwrap();
        assert!(!needs.is_empty());
        for n in &needs {
            assert!(super::table::by_seed(n.crop).is_some(), "{:?} has no crops.ron row", n.crop);
            assert!(n.ph.0 < n.ph.1 && n.ideal_c.0 < n.ideal_c.1);
        }
    }
}
