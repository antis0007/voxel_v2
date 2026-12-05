//! Buried history (spec `docs/superpowers/specs/2026-11-30-buried-history-design.md`,
//! slice H1): a record of mass-wasting and flood events over the last
//! `SPAN_YEARS`, drawn per 512 m region from terrain susceptibility, and the
//! cover that has built up on any column since a given year.
//!
//! Everything is a pure function of the world config and the region: events
//! come from positional hashes (no stepping), runouts follow the present
//! ground by steepest descent, and `cover` sums deposits in closed form.
//! Gate 737 (`civilization::fabric`) buries each hold's old storehouse with
//! `column_summary`; `examples/burial_census.rs` prints the record's census.
use crate::{WorldSampleConfig, geo, hash2, hash3};
use glam::{IVec2, Vec2};

/// Bumped when event rules change, so cached records are never mixed.
pub const MODEL_REVISION: u32 = 1;
/// Years of history the record covers, ending now.
pub const SPAN_YEARS: u32 = 12_000;
/// Region edge, metres; the civilisation cell, so holds and events share keys.
pub const REGION: f32 = 512.0;
/// Source lattice inside a region, metres.
const SOURCE_STEP: f32 = 32.0;
/// Runout walk step, metres.
const WALK_STEP: f32 = 8.0;
const MAX_WALK: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Rockfall,
    Landslide,
    DebrisFlow,
    Avalanche,
    Flood,
}

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Rockfall, Kind::Landslide, Kind::DebrisFlow, Kind::Avalanche, Kind::Flood];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Rockfall => "rockfall",
            Kind::Landslide => "landslide",
            Kind::DebrisFlow => "debris flow",
            Kind::Avalanche => "avalanche",
            Kind::Flood => "flood",
        }
    }

    /// Slope (rise over run) below which a moving mass stops and deposits.
    fn stop_slope(self) -> f32 {
        match self {
            Kind::Rockfall => 0.6,
            Kind::Landslide => 0.25,
            Kind::DebrisFlow => 0.09,
            Kind::Avalanche => 0.18,
            Kind::Flood => 0.0,
        }
    }

    /// Mean events per year at a fully susceptible source sample.
    fn rate(self) -> f32 {
        match self {
            Kind::Rockfall => 2.0e-4,
            Kind::Landslide => 2.0e-5,
            Kind::DebrisFlow => 8.0e-5,
            Kind::Avalanche => 6.0e-4,
            Kind::Flood => 1.5e-3,
        }
    }

    /// (thickness, half-width) ranges in metres for a deposit.
    fn size(self) -> ((f32, f32), (f32, f32)) {
        match self {
            Kind::Rockfall => ((0.8, 3.0), (6.0, 14.0)),
            Kind::Landslide => ((3.0, 12.0), (25.0, 60.0)),
            Kind::DebrisFlow => ((0.5, 3.0), (10.0, 25.0)),
            // Snow melts out; what stays is boulders and broken timber.
            Kind::Avalanche => ((0.05, 0.4), (12.0, 30.0)),
            Kind::Flood => ((0.05, 0.35), (0.0, 0.0)),
        }
    }
}

/// How likely each kind is to start at a column, 0..1.
#[derive(Clone, Copy, Debug, Default)]
pub struct Susceptibility {
    pub rockfall: f32,
    pub landslide: f32,
    pub debris_flow: f32,
    pub avalanche: f32,
    pub flood: f32,
}

impl Susceptibility {
    pub fn at(g: &geo::Ground) -> Self {
        let ramp = |v: f32, lo: f32, hi: f32| ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
        let snow = ramp(2.0 - g.maat_c, 0.0, 8.0) * g.moisture;
        let flood = (g.delta.max(g.riparian) * (1.0 - g.slope)).clamp(0.0, 1.0);
        let dry = g.water_m.is_none();
        let loose = (g.sediment + g.scree_m / 3.0).clamp(0.0, 1.0);
        Self {
            rockfall: if dry { ramp(g.slope, 0.7, 1.2) * (1.0 + g.scree_m / 2.0).min(2.0) * 0.5 } else { 0.0 },
            landslide: if dry { ramp(g.slope, 0.35, 0.75) * g.moisture * (0.5 + g.sediment).min(1.0) } else { 0.0 },
            debris_flow: if dry { ramp(g.slope, 0.25, 0.75) * g.moisture * g.moisture * loose } else { 0.0 },
            avalanche: if dry { ramp(g.slope, 0.53, 0.8) * (1.0 - ramp(g.slope, 1.0, 1.4)) * snow } else { 0.0 },
            flood,
        }
    }

    fn of(&self, kind: Kind) -> f32 {
        match kind {
            Kind::Rockfall => self.rockfall,
            Kind::Landslide => self.landslide,
            Kind::DebrisFlow => self.debris_flow,
            Kind::Avalanche => self.avalanche,
            Kind::Flood => self.flood,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Event {
    pub kind: Kind,
    /// Years before now, 1..=SPAN_YEARS.
    pub age: u32,
    pub source: Vec2,
    /// Runout from the source; the deposit lies on `path[deposit_from..]`.
    pub path: Vec<Vec2>,
    pub deposit_from: usize,
    pub thickness_m: f32,
    pub half_width_m: f32,
}

impl Event {
    /// Deposit thickness at a point, metres. Floods are handled by `cover`.
    fn thickness_at(&self, p: Vec2) -> f32 {
        let lobe = &self.path[self.deposit_from.min(self.path.len() - 1)..];
        if lobe.len() < 2 {
            let d = p.distance(lobe[0]);
            let r = self.half_width_m;
            return if d < r { self.thickness_m * (1.0 - (d / r).powi(2)) } else { 0.0 };
        }
        let total = lobe.len() as f32 - 1.0;
        let mut best = 0.0f32;
        for (i, w) in lobe.windows(2).enumerate() {
            let (a, b) = (w[0], w[1]);
            let ab = b - a;
            let t = ((p - a).dot(ab) / ab.length_squared().max(1e-6)).clamp(0.0, 1.0);
            let d = p.distance(a + ab * t);
            // A fan: narrow where the mass starts to stop, widest at its toe.
            let s = (i as f32 + t) / total;
            let r = self.half_width_m * (0.5 + s);
            if d < r {
                let profile = 1.0 - (d / r).powi(2);
                // Thickest in the middle of the lobe, thin at both ends.
                let along = 1.0 - (2.0 * s - 1.0).powi(2) * 0.6;
                best = best.max(self.thickness_m * profile * along);
            }
        }
        best
    }

    fn reach(&self) -> (Vec2, Vec2) {
        let mut lo = self.source;
        let mut hi = self.source;
        for p in &self.path {
            lo = lo.min(*p);
            hi = hi.max(*p);
        }
        let pad = Vec2::splat(self.half_width_m * 1.5);
        (lo - pad, hi + pad)
    }
}

/// All events whose source lies in one region.
#[derive(Clone, Debug)]
pub struct Record {
    pub region: IVec2,
    pub events: Vec<Event>,
    /// Mean flood susceptibility of the region's sources; floods are regional.
    pub flood_events: Vec<(u32, f32)>,
}

pub fn region_of(x: f32, z: f32) -> IVec2 {
    IVec2::new((x / REGION).floor() as i32, (z / REGION).floor() as i32)
}

fn salt(cfg: &WorldSampleConfig, kind: Kind, k: u32) -> u32 {
    cfg.seed ^ 0x4255_5249 ^ MODEL_REVISION.wrapping_mul(0x9e37_79b9) ^ ((kind as u32) << 24) ^ k
}

/// Integer draw from a Poisson distribution with mean `mean`, from hashes.
fn poisson(mean: f32, u: impl Fn(u32) -> f32) -> u32 {
    let limit = (-mean).exp();
    let mut product = 1.0;
    let mut n = 0;
    while n < 16 {
        product *= u(n).max(1e-9);
        if product <= limit {
            return n;
        }
        n += 1;
    }
    n
}

/// Steepest descent on the present ground from `from`, until the slope drops
/// under `stop` or the walk leaves the land. Returns the path and the index
/// where deposition starts.
fn runout(cfg: &WorldSampleConfig, from: Vec2, stop: f32, max_drop_ratio: f32) -> (Vec<Vec2>, usize) {
    let top = |p: Vec2| geo::ground(cfg, p.x, p.y, WALK_STEP).top_m;
    let start_h = top(from);
    let mut path = vec![from];
    let mut here = from;
    let mut h = start_h;
    let mut deposit_from = None;
    for _ in 0..MAX_WALK {
        // Down the local gradient (central differences), not an eight-way search.
        let d = WALK_STEP * 0.5;
        let grad = Vec2::new(top(here + Vec2::X * d) - top(here - Vec2::X * d), top(here + Vec2::Y * d) - top(here - Vec2::Y * d));
        if grad.length_squared() < 1e-6 {
            break;
        }
        let q = here - grad.normalize() * WALK_STEP;
        let hq = top(q);
        if hq >= h {
            break;
        }
        let slope = (h - hq) / WALK_STEP;
        if hq < crate::WATER_LEVEL_METERS {
            break;
        }
        path.push(q);
        if slope < stop && deposit_from.is_none() {
            deposit_from = Some(path.len() - 1);
        }
        here = q;
        h = hq;
        // A sliding mass travels at most `drop / ratio` (Heim's ratio).
        let travelled = path.len() as f32 * WALK_STEP;
        if max_drop_ratio > 0.0 && travelled * max_drop_ratio > start_h - h + 1.0 && deposit_from.is_some() {
            break;
        }
        if let Some(d) = deposit_from
            && path.len() - d > 8
        {
            break;
        }
    }
    let d = deposit_from.unwrap_or(path.len().saturating_sub(2));
    (path, d)
}

/// The event record of one region.
pub fn record(cfg: &WorldSampleConfig, region: IVec2) -> Record {
    let origin = region.as_vec2() * REGION;
    let n = (REGION / SOURCE_STEP) as i32;
    let mut events = Vec::new();
    let mut flood_sum = 0.0f32;
    let mut sources = 0u32;
    for j in 0..n {
        for i in 0..n {
            let cell = IVec2::new(region.x * n + i, region.y * n + j);
            let jitter = Vec2::new(hash2(cell.x, cell.y, cfg.seed ^ 0x5e1e), hash2(cell.y, cell.x, cfg.seed ^ 0x77a1));
            let p = origin + (Vec2::new(i as f32, j as f32) + jitter) * SOURCE_STEP;
            let g = geo::ground(cfg, p.x, p.y, SOURCE_STEP);
            if g.top_m < crate::WATER_LEVEL_METERS {
                continue;
            }
            sources += 1;
            let s = Susceptibility::at(&g);
            flood_sum += s.flood;
            for kind in [Kind::Rockfall, Kind::Landslide, Kind::DebrisFlow, Kind::Avalanche] {
                let mean = kind.rate() * s.of(kind) * SPAN_YEARS as f32;
                if mean <= 1e-4 {
                    continue;
                }
                let count = poisson(mean, |k| hash3(cell.x, cell.y, k as i32, salt(cfg, kind, 1)));
                if count == 0 {
                    continue;
                }
                let ratio = match kind {
                    Kind::Landslide => 0.35,
                    Kind::Rockfall => 0.6,
                    _ => 0.0,
                };
                let (path, deposit_from) = runout(cfg, p, kind.stop_slope(), ratio);
                for e in 0..count {
                    let u = |k: u32| hash3(cell.x, cell.y, (e * 8 + k) as i32, salt(cfg, kind, 2));
                    let age = 1 + (u(0) * (SPAN_YEARS - 1) as f32) as u32;
                    let ((t0, t1), (w0, w1)) = kind.size();
                    events.push(Event {
                        kind,
                        age,
                        source: p,
                        path: path.clone(),
                        deposit_from,
                        thickness_m: t0 + (t1 - t0) * u(1),
                        half_width_m: w0 + (w1 - w0) * u(2),
                    });
                }
            }
        }
    }
    let mean_flood = if sources == 0 { 0.0 } else { flood_sum / sources as f32 };
    let flood_mean = Kind::Flood.rate() * mean_flood * SPAN_YEARS as f32;
    let floods = poisson(flood_mean, |k| hash3(region.x, region.y, k as i32, salt(cfg, Kind::Flood, 1)));
    let ((t0, t1), _) = Kind::Flood.size();
    let flood_events = (0..floods)
        .map(|e| {
            let u = |k: u32| hash3(region.x, region.y, (e * 8 + k) as i32, salt(cfg, Kind::Flood, 2));
            (1 + (u(0) * (SPAN_YEARS - 1) as f32) as u32, t0 + (t1 - t0) * u(1))
        })
        .collect();
    events.sort_by_key(|e| std::cmp::Reverse(e.age));
    Record { region, events, flood_events }
}

/// Slow cover per year at a column, metres: fine deposits on low ground,
/// lowering by hillslope transport on steep ground (negative).
pub fn background_rate(g: &geo::Ground) -> f32 {
    let flat = (1.0 - g.slope / 0.15).clamp(0.0, 1.0);
    let flood = (g.delta.max(g.riparian) * (1.0 - g.slope)).clamp(0.0, 1.0);
    let gain = flat * (0.0002 * g.sediment + 0.0008 * flood);
    let loss = (g.slope - 0.3).max(0.0) * 0.0001;
    gain - loss
}

/// What one column holds since `age` years ago, by cause.
#[derive(Clone, Debug, Default)]
pub struct Cover {
    /// Event deposits laid since then, oldest first: (kind, age, metres).
    pub layers: Vec<(Kind, u32, f32)>,
    /// Slow deposition minus erosion over the same time, metres.
    pub background_m: f32,
}

impl Cover {
    /// Net metres above the ground of that time; negative means it was eroded away.
    pub fn total_m(&self) -> f32 {
        self.layers.iter().map(|l| l.2).sum::<f32>() + self.background_m
    }
}

/// Everything laid on a column since `age` years ago, from the records of
/// its region and the eight around it (runouts cross region edges).
pub fn cover(cfg: &WorldSampleConfig, records: &dyn Fn(IVec2) -> std::sync::Arc<Record>, x: f32, z: f32, age: u32) -> Cover {
    let p = Vec2::new(x, z);
    let home = region_of(x, z);
    let g = geo::ground(cfg, x, z, 4.0);
    let mut layers = Vec::new();
    for dz in -1..=1 {
        for dx in -1..=1 {
            let r = records(home + IVec2::new(dx, dz));
            for e in r.events.iter().filter(|e| e.age < age) {
                let (lo, hi) = e.reach();
                if p.cmplt(lo).any() || p.cmpgt(hi).any() {
                    continue;
                }
                let t = e.thickness_at(p);
                if t > 0.01 {
                    layers.push((e.kind, e.age, t));
                }
            }
        }
    }
    let flood = Susceptibility::at(&g).flood;
    if flood > 0.05 {
        for &(year, t) in records(home).flood_events.iter().filter(|f| f.0 < age) {
            layers.push((Kind::Flood, year, t * (flood * 3.0).min(1.0)));
        }
    }
    layers.sort_by_key(|l| std::cmp::Reverse(l.1));
    Cover { layers, background_m: background_rate(&g) * age as f32 }
}

/// Layers kept per summarised column; thinner ones fold into the background.
pub const SUMMARY_LAYERS: usize = 6;

/// A column's cover in a fixed size, for plans that must stay `Copy`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Summary {
    /// Years ago the buried thing was abandoned.
    pub age: u32,
    pub total_m: f32,
    pub background_m: f32,
    /// Oldest first: (kind, years ago, metres).
    pub layers: [Option<(Kind, u32, f32)>; SUMMARY_LAYERS],
}

impl Summary {
    pub fn of(cover: &Cover, age: u32) -> Self {
        let mut kept: Vec<(Kind, u32, f32)> = cover.layers.clone();
        kept.sort_by(|a, b| b.2.total_cmp(&a.2));
        let folded: f32 = kept.iter().skip(SUMMARY_LAYERS).map(|l| l.2).sum();
        kept.truncate(SUMMARY_LAYERS);
        kept.sort_by_key(|l| std::cmp::Reverse(l.1));
        let mut layers = [None; SUMMARY_LAYERS];
        for (slot, l) in layers.iter_mut().zip(kept) {
            *slot = Some(l);
        }
        Self { age, total_m: cover.total_m(), background_m: cover.background_m + folded, layers }
    }

    /// Kind of the deposit at `above` metres over the old ground, if it is an
    /// event layer (oldest at the bottom); `None` in background fill.
    pub fn layer_at(&self, above: f32) -> Option<Kind> {
        let mut base = 0.0;
        for (kind, _, t) in self.layers.iter().flatten() {
            if (base..base + t).contains(&above) {
                return Some(*kind);
            }
            base += t;
        }
        None
    }
}

type RecordKey = (u32, u64, u32, IVec2);
type RecordSlot = std::sync::Arc<std::sync::OnceLock<std::sync::Arc<Record>>>;
static RECORDS: std::sync::Mutex<Vec<(RecordKey, RecordSlot)>> = std::sync::Mutex::new(Vec::new());
/// Region records kept across threads; a hold needs nine.
const KEPT_RECORDS: usize = 512;

/// The region's record, built once per world and shared by every thread.
pub fn shared_record(cfg: &WorldSampleConfig, region: IVec2) -> std::sync::Arc<Record> {
    let key = (cfg.seed, cfg.planet_fingerprint(), cfg.generator_version, region);
    let slot = {
        let mut kept = RECORDS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, s)) = kept.iter().find(|(k, _)| *k == key) {
            std::sync::Arc::clone(s)
        } else {
            if kept.len() >= KEPT_RECORDS {
                kept.remove(0);
            }
            let s: RecordSlot = Default::default();
            kept.push((key, std::sync::Arc::clone(&s)));
            s
        }
    };
    std::sync::Arc::clone(slot.get_or_init(|| std::sync::Arc::new(record(cfg, region))))
}

/// The cover over a column since `age` years ago, from the shared records.
pub fn column_summary(cfg: &WorldSampleConfig, x: f32, z: f32, age: u32) -> Summary {
    Summary::of(&cover(cfg, &|r| shared_record(cfg, r), x, z, age), age)
}
