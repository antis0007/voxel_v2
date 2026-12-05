//! Planet ledger beside the loading globe: whole-planet figures, the start
//! site and the point under the cursor, and data layers drawn on the globe.
//!
//! Every number is read from the map source the globe is drawing. A source
//! that does not carry a field leaves its row out; nothing is estimated here.
use std::f64::consts::FRAC_PI_4;
use std::sync::{Arc, Mutex};

use egui::epaint::Mesh;
use egui::{Align2, Color32, FontId, Id, Painter, Rect, Stroke, pos2, vec2};
use engine_core::cube_sphere::{Face, Projection};
use engine_worldgen::geo::Planet;
use engine_worldgen::planetary::{DriftFrame, SolveAtlas};
use glam::Vec3;

use super::super::themes::Palette;
use super::surface::{self, Surface};
use crate::world::stats::grouped;

const TITLE_H: f32 = 22.0;
const ROW_H: f32 = 19.0;
const GAP: f32 = 12.0;
const CHIP_H: f32 = 24.0;
const SITE_COLUMN: f32 = 132.0;
/// Clear space under the progress bar's group names.
const TOP: f32 = 10.0;

/// Where the readings come from; the same data the globe is shading.
#[derive(Clone, Copy)]
pub(super) enum Source<'a> {
    /// Whole-planet solve fields.
    Atlas(&'a SolveAtlas),
    /// Finished drainage solve of one face.
    Solved(&'a Planet),
    /// One epoch of the plate history.
    Frame(&'a DriftFrame),
    /// Surveyed globe texels; `metres` is false for a normalised solve preview,
    /// whose relief is not in real units. A region world fills the spawn face
    /// only, so `whole` is false and the other faces are not counted.
    Surface { texels: &'a Surface, metres: bool, whole: bool },
}

/// One reading; a field the source does not carry is NaN.
#[derive(Clone, Copy)]
struct Sample {
    /// Ground above sea in metres; negative is sea depth.
    height_m: f32,
    /// 1 for sea, 0 for land.
    sea: f32,
    /// Standing fresh water over the ground, metres.
    inland_m: f32,
    annual_c: f32,
    winter_c: f32,
    /// Moisture in 0..1.
    wet: f32,
    slope: f32,
    sea_ice: f32,
    ocean_age_myr: f32,
}

impl Sample {
    const BLANK: Self = Self {
        height_m: f32::NAN, sea: 0.0, inland_m: 0.0, annual_c: f32::NAN, winter_c: f32::NAN,
        wet: f32::NAN, slope: f32::NAN, sea_ice: 0.0, ocean_age_myr: f32::NAN,
    };

    fn mix(a: Self, b: Self, t: f32) -> Self {
        let m = |x: f32, y: f32| x + (y - x) * t;
        Self {
            height_m: m(a.height_m, b.height_m), sea: m(a.sea, b.sea), inland_m: m(a.inland_m, b.inland_m),
            annual_c: m(a.annual_c, b.annual_c), winter_c: m(a.winter_c, b.winter_c), wet: m(a.wet, b.wet),
            slope: m(a.slope, b.slope), sea_ice: m(a.sea_ice, b.sea_ice), ocean_age_myr: m(a.ocean_age_myr, b.ocean_age_myr),
        }
    }

    fn is_sea(self) -> bool {
        self.sea > 0.5
    }
}

fn face_index(face: Face) -> usize {
    Face::ALL.iter().position(|f| *f == face).unwrap_or(0)
}

/// Bilinear reading from six `n`-texel faces laid out like `Surface::texels`.
fn on_faces(n: usize, dir: Vec3, at: impl Fn(usize) -> Sample) -> Sample {
    let (face, s, t) = Projection::Tangent.from_sphere(dir.as_dvec3());
    let base = face_index(face) * n * n;
    let m = (n - 1) as f32;
    let x = ((s as f32 + 1.0) * 0.5 * m).clamp(0.0, m);
    let z = ((t as f32 + 1.0) * 0.5 * m).clamp(0.0, m);
    let (x0, z0) = (x.floor() as usize, z.floor() as usize);
    let (x1, z1) = ((x0 + 1).min(n - 1), (z0 + 1).min(n - 1));
    let row = |z: usize| Sample::mix(at(base + z * n + x0), at(base + z * n + x1), x - x0 as f32);
    Sample::mix(row(z0), row(z1), z - z0 as f32)
}

/// Solid angle of a tangent-projection texel at face coordinates `(s, t)`, up to a constant.
fn solid(s: f64, t: f64) -> f64 {
    let (x, y) = ((s * FRAC_PI_4).tan(), (t * FRAC_PI_4).tan());
    (1.0 + x * x) * (1.0 + y * y) / (1.0 + x * x + y * y).powf(1.5)
}

fn atlas_sample(t: &engine_worldgen::planetary::SolveTexel) -> Sample {
    let sea = t.height_m + t.inland_depth_m < 0.0;
    Sample {
        height_m: t.height_m,
        sea: if sea { 1.0 } else { 0.0 },
        inland_m: if sea { 0.0 } else { t.inland_depth_m },
        annual_c: t.annual_c,
        winter_c: t.winter_c,
        wet: t.wet,
        slope: t.slope,
        sea_ice: if sea { super::sphere::sea_ice_cover(t.winter_c) } else { 0.0 },
        ocean_age_myr: f32::NAN,
    }
}

fn frame_sample(t: &engine_worldgen::planetary::DriftTexel) -> Sample {
    let sea = t.height_m < 0.0;
    let (wet, annual_c) = t.climate.map_or((f32::NAN, f32::NAN), |[w, a]| (w, a));
    Sample {
        height_m: t.height_m,
        sea: if sea { 1.0 } else { 0.0 },
        annual_c,
        wet,
        winter_c: t.winter_c.unwrap_or(f32::NAN),
        sea_ice: if sea { t.winter_c.map_or(0.0, super::sphere::sea_ice_cover) } else { 0.0 },
        ocean_age_myr: if sea { t.ocean_age_myr } else { f32::NAN },
        ..Sample::BLANK
    }
}

fn solved_sample(p: &Planet, i: usize) -> Sample {
    let land = p.land[i];
    let lake = p.lake[i];
    Sample {
        // The solve fixes sea cells at the sea line; their depth is not a solve output.
        height_m: if land { p.height[i] - engine_voxel::WATER_LEVEL_METERS } else { f32::NAN },
        sea: if land { 0.0 } else { 1.0 },
        inland_m: if land && lake > f32::MIN { (lake - p.height[i]).max(0.0) } else { 0.0 },
        annual_c: p.maat[i],
        wet: p.wet[i],
        ..Sample::BLANK
    }
}

fn surface_sample(t: &surface::Texel, metres: bool) -> Sample {
    Sample {
        height_m: if metres { t.height_km * 1000.0 } else { f32::NAN },
        sea: if t.height_km < 0.0 { 1.0 } else { 0.0 },
        sea_ice: t.sea_ice,
        ..Sample::BLANK
    }
}

/// Fields a source can report for one site.
#[derive(Clone, Copy)]
struct Fields {
    elevation: bool,
    temperature: bool,
    winter: bool,
    moisture: bool,
    canopy: bool,
}

impl<'a> Source<'a> {
    fn key(self) -> u64 {
        match self {
            Source::Atlas(a) => std::ptr::from_ref(a) as u64 ^ u64::from(a.revision),
            Source::Solved(p) => std::ptr::from_ref(p) as u64,
            Source::Frame(f) => std::ptr::from_ref(f) as u64,
            Source::Surface { texels, metres, whole } => texels.key ^ u64::from(metres) ^ u64::from(whole) << 1,
        }
    }

    fn fields(self) -> Fields {
        match self {
            Source::Atlas(_) => Fields { elevation: true, temperature: true, winter: true, moisture: true, canopy: true },
            Source::Solved(_) => Fields { elevation: true, temperature: true, winter: false, moisture: true, canopy: true },
            Source::Frame(f) => {
                let climate = f.texels.first().is_some_and(|t| t.climate.is_some());
                let winter = f.texels.first().is_some_and(|t| t.winter_c.is_some());
                Fields { elevation: true, temperature: climate, winter, moisture: climate, canopy: false }
            }
            Source::Surface { metres, .. } => Fields { elevation: metres, temperature: false, winter: false, moisture: false, canopy: false },
        }
    }

    /// Layers this source can colour; fewer than two means no layer keys.
    pub(super) fn layers(self) -> &'static [Layer] {
        match self {
            Source::Atlas(_) | Source::Solved(_) => &Layer::ALL,
            Source::Surface { metres: true, .. } => &[Layer::Terrain, Layer::Elevation],
            _ => &[],
        }
    }

    fn sample(self, dir: Vec3) -> Option<Sample> {
        if !dir.is_finite() || dir.length_squared() < 1.0e-6 {
            return None;
        }
        match self {
            Source::Atlas(a) => (a.texels.len() == 6 * a.n * a.n && a.n > 1)
                .then(|| on_faces(a.n, dir, |i| atlas_sample(&a.texels[i]))),
            Source::Frame(f) => (f.texels.len() == 6 * f.n * f.n && f.n > 1)
                .then(|| on_faces(f.n, dir, |i| frame_sample(&f.texels[i]))),
            Source::Surface { texels: s, metres, .. } => (s.texels.len() == 6 * s.n * s.n && s.n > 1)
                .then(|| on_faces(s.n, dir, |i| surface_sample(&s.texels[i], metres))),
            Source::Solved(p) => {
                // The solve covers the spawn face only.
                let (face, s, t) = Projection::Tangent.from_sphere(dir.as_dvec3());
                let n = p.grid.n;
                if face != Face::PosX || n == 0 || p.land.len() != n * n {
                    return None;
                }
                let cell = |v: f64| (((v + 1.0) * 0.5 * n as f64).floor() as usize).min(n - 1);
                Some(solved_sample(p, cell(t) * n + cell(s)))
            }
        }
    }

    /// Readings at `dir`, in the same order for every site of this source.
    pub(super) fn site(self, dir: Option<Vec3>) -> Vec<Row> {
        let f = self.fields();
        let s = dir.and_then(|d| self.sample(d));
        let value = |on: bool, label: &'static str, text: &dyn Fn(Sample) -> Option<String>| {
            on.then(|| Row { label, value: s.and_then(text).unwrap_or_else(|| "–".to_owned()) })
        };
        let finite = |v: f32| v.is_finite().then_some(v);
        [
            value(f.elevation, "Elevation", &|s| Some(finite(s.height_m).map_or_else(|| "Sea".to_owned(), metres))),
            value(f.temperature, "Temperature", &|s| finite(s.annual_c).map(celsius)),
            value(f.winter, "Winter", &|s| finite(s.winter_c).map(celsius)),
            value(f.moisture, "Moisture", &|s| finite(s.wet).filter(|_| !s.is_sea()).map(|w| format!("{:.0}%", w.clamp(0.0, 1.0) * 100.0))),
            value(f.canopy, "Canopy", &|s| {
                let (annual, wet) = (finite(s.annual_c)?, finite(s.wet)?);
                (!s.is_sea()).then(|| {
                    let cover = engine_worldgen::planetary::ecoregion::potential(annual, wet, finite(s.slope).unwrap_or(0.0));
                    format!("{:.0}%", cover.clamp(0.0, 1.0) * 100.0)
                })
            }),
            value(true, "Surface", &|s| Some(if s.sea_ice > 0.5 {
                "Sea Ice"
            } else if s.is_sea() {
                "Ocean"
            } else if s.inland_m > 0.2 {
                "Inland Water"
            } else {
                "Land"
            }.to_owned())),
        ].into_iter().flatten().collect()
    }
}

pub(super) struct Row {
    pub label: &'static str,
    pub value: String,
}

pub(super) struct Section {
    pub title: &'static str,
    pub rows: Vec<Row>,
}

/// Whole-map figures for one source.
pub(super) struct Ledger {
    pub sections: Vec<Section>,
    /// Highest ground in metres, the top of the elevation scale.
    pub peak_m: f32,
}

fn metres(v: f32) -> String {
    let r = v.round() as i64;
    format!("{}{} m", if r < 0 { "-" } else { "" }, grouped(r.unsigned_abs()))
}

fn celsius(v: f32) -> String {
    format!("{v:.1}°C")
}

fn share(part: f64, whole: f64) -> String {
    format!("{:.1}%", 100.0 * part / whole.max(1.0e-9))
}

/// Area-weighted totals over every reading of a source.
struct Tally {
    area: f64,
    land: f64,
    sea_ice: f64,
    inland: f64,
    temp: f64,
    temp_area: f64,
    wet: f64,
    wet_area: f64,
    peak: f32,
    deep: f32,
    cold: f32,
    warm: f32,
    winter: f32,
    oldest_floor: f32,
}

impl Tally {
    fn new() -> Self {
        Self {
            area: 0.0, land: 0.0, sea_ice: 0.0, inland: 0.0, temp: 0.0, temp_area: 0.0, wet: 0.0, wet_area: 0.0,
            peak: f32::NEG_INFINITY, deep: f32::INFINITY, cold: f32::INFINITY, warm: f32::NEG_INFINITY,
            winter: f32::INFINITY, oldest_floor: f32::NEG_INFINITY,
        }
    }

    fn add(&mut self, s: Sample, w: f64) {
        self.area += w;
        if s.is_sea() {
            if s.height_m.is_finite() {
                self.deep = self.deep.min(s.height_m);
            }
            if s.ocean_age_myr.is_finite() {
                self.oldest_floor = self.oldest_floor.max(s.ocean_age_myr);
            }
            self.sea_ice += w * f64::from(s.sea_ice.clamp(0.0, 1.0));
        } else {
            self.land += w;
            if s.height_m.is_finite() {
                self.peak = self.peak.max(s.height_m);
            }
            if s.inland_m > 0.2 {
                self.inland += w;
            }
            if s.wet.is_finite() {
                self.wet += w * f64::from(s.wet);
                self.wet_area += w;
            }
        }
        if s.annual_c.is_finite() {
            self.temp += w * f64::from(s.annual_c);
            self.temp_area += w;
            self.cold = self.cold.min(s.annual_c);
            self.warm = self.warm.max(s.annual_c);
        }
        if s.winter_c.is_finite() {
            self.winter = self.winter.min(s.winter_c);
        }
    }

    /// Totals over the first `faces` faces of an `n`-texel cube sphere.
    fn faces(&mut self, n: usize, faces: usize, at: impl Fn(usize) -> Sample) {
        let edge = |i: usize| if i == 0 || i + 1 == n { 0.5 } else { 1.0 };
        for face in 0..faces {
            for j in 0..n {
                for i in 0..n {
                    // Edge texels are shared with the neighbouring face.
                    // One face is a flat region of equal cells, not part of a sphere.
                    let w = edge(i) * edge(j) * if faces == 1 { 1.0 } else { solid(surface::grid(i, n), surface::grid(j, n)) };
                    self.add(at(face * n * n + j * n + i), w);
                }
            }
        }
    }
}

fn build(source: Source, history: Option<&DriftFrame>) -> Ledger {
    let mut t = Tally::new();
    match source {
        Source::Atlas(a) if a.texels.len() == 6 * a.n * a.n => t.faces(a.n, 6, |i| atlas_sample(&a.texels[i])),
        Source::Frame(f) if f.texels.len() == 6 * f.n * f.n => t.faces(f.n, 6, |i| frame_sample(&f.texels[i])),
        Source::Surface { texels: s, metres, whole } if s.texels.len() == 6 * s.n * s.n => {
            t.faces(s.n, if whole { 6 } else { 1 }, |i| surface_sample(&s.texels[i], metres));
        }
        Source::Solved(p) if p.land.len() == p.grid.n * p.grid.n => {
            for i in 0..p.land.len() {
                t.add(solved_sample(p, i), 1.0);
            }
        }
        _ => {}
    }
    let row = |label: &'static str, value: String| Row { label, value };
    let mut geology = Vec::new();
    let mut climate = Vec::new();
    // A one-face surface is a surveyed square around the start, not a planet.
    // The ocean drawn past its edge is backdrop and is not counted, so the
    // share needs its extent beside it or it reads as a whole-world figure.
    let region_km = match source {
        Source::Surface { texels, whole: false, .. } => Some(f64::from(texels.radius_km) * std::f64::consts::FRAC_PI_2),
        _ => None,
    };
    if let Some(km) = region_km {
        geology.push(row("Surveyed Region", format!("{} km", grouped(km.round() as u64))));
    }
    if t.area > 0.0 {
        geology.push(row(if region_km.is_some() { "Land In Region" } else { "Land" }, share(t.land, t.area)));
    }
    if t.peak.is_finite() {
        geology.push(row("Highest Peak", metres(t.peak)));
    }
    if t.deep.is_finite() {
        geology.push(row("Deepest Sea", metres(-t.deep)));
    }
    match source {
        Source::Frame(f) => {
            if let Some(b) = f.budget {
                geology.push(row("Plates", b.plates.to_string()));
            }
            if t.oldest_floor.is_finite() {
                geology.push(row("Oldest Seafloor", format!("{:.0} Myr", t.oldest_floor)));
            }
            let eruptions = f.events.iter().filter(|e| e.eruption).count();
            geology.push(row("Eruptions", eruptions.to_string()));
            geology.push(row("Ruptures", (f.events.len() - eruptions).to_string()));
            climate.push(row("Sea Level", format!("{:+.1} m", f.sea_m - engine_voxel::WATER_LEVEL_METERS)));
        }
        Source::Solved(p) => {
            let edge_km = p.grid.n as f64 * p.grid.cell_m / 1000.0;
            geology.push(row("Region", format!("{} km", grouped(edge_km.round() as u64))));
            let basin = p.discharge.iter().zip(&p.land).filter(|(_, land)| **land).map(|(d, _)| *d).fold(0.0_f32, f32::max);
            if basin > 0.0 {
                geology.push(row("Largest Basin", format!("{} km²", grouped((f64::from(basin) / 1.0e6).round() as u64))));
            }
            let iced = p.ice.iter().filter(|v| **v > 0.5).count();
            if iced > 0 {
                climate.push(row("Former Ice", share(iced as f64, p.ice.len() as f64)));
            }
        }
        Source::Atlas(_) => {
            if let Some(f) = history {
                if let Some(b) = f.budget {
                    geology.push(row("Plates", b.plates.to_string()));
                }
                geology.push(row("History", format!("{} Myr", grouped(u64::from(f.duration_myr)))));
            }
        }
        Source::Surface { .. } => {}
    }
    if t.temp_area > 0.0 {
        climate.push(row("Mean Temperature", celsius((t.temp / t.temp_area) as f32)));
        climate.push(row("Annual Range", format!("{:.0} / {:.0}°C", t.cold, t.warm)));
    } else if let Source::Frame(DriftFrame { annual_range_c: Some([cold, warm]), .. }) = source {
        climate.push(row("Annual Range", format!("{cold:.0} / {warm:.0}°C")));
    }
    if t.winter.is_finite() {
        climate.push(row("Coldest Winter", celsius(t.winter)));
    }
    if t.wet_area > 0.0 {
        climate.push(row("Land Moisture", format!("{:.0}%", 100.0 * t.wet / t.wet_area)));
    }
    // A share that rounds to 0.0% is not a row.
    if t.sea_ice > t.area * 5.0e-4 {
        climate.push(row("Sea Ice", share(t.sea_ice, t.area)));
    }
    if t.inland > t.area * 5.0e-4 {
        climate.push(row("Inland Water", share(t.inland, t.area)));
    }
    let sections = [("Geology", geology), ("Climate", climate)]
        .into_iter()
        .filter(|(_, rows)| !rows.is_empty())
        .map(|(title, rows)| Section { title, rows })
        .collect();
    Ledger { sections, peak_m: if t.peak.is_finite() { t.peak.max(1.0) } else { 1.0 } }
}

/// Figures for `source`, rebuilt only when the source changes.
pub(super) fn summary(ctx: &egui::Context, source: Source, history: Option<&DriftFrame>) -> Arc<Ledger> {
    let id = Id::new("world_loader_ledger");
    let key = source.key() ^ history.map_or(0, |f| (std::ptr::from_ref(f) as u64).rotate_left(21));
    if let Some((_, ledger)) = ctx.data(|d| d.get_temp::<(u64, Arc<Ledger>)>(id)).filter(|(k, _)| *k == key) {
        return ledger;
    }
    let ledger = Arc::new(build(source, history));
    ctx.data_mut(|d| d.insert_temp(id, (key, Arc::clone(&ledger))));
    ledger
}

/// What the globe's land is coloured by.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(crate) enum Layer {
    #[default]
    Terrain,
    Elevation,
    Temperature,
    Moisture,
}

type Stops = &'static [(f32, [u8; 3])];
/// Land height as a share of the highest peak.
const LAND: Stops = &[(0.0, [74, 122, 78]), (0.22, [164, 170, 104]), (0.5, [182, 146, 98]), (0.8, [140, 118, 110]), (1.0, [240, 240, 242])];
/// Annual mean in degrees C.
const TEMPERATURE: Stops = &[(-30.0, [58, 86, 188]), (-10.0, [116, 178, 230]), (5.0, [132, 196, 150]), (18.0, [240, 204, 96]), (35.0, [204, 68, 48])];
/// Moisture in 0..1.
const MOISTURE: Stops = &[(0.0, [206, 172, 116]), (0.35, [172, 178, 98]), (0.65, [70, 140, 92]), (1.0, [38, 102, 142])];

/// Display colour along `stops`, 0..1 per channel.
fn ramp(stops: Stops, v: f32) -> [f32; 3] {
    let byte = |c: [u8; 3]| c.map(|x| f32::from(x) / 255.0);
    let Some(&(first, low)) = stops.first() else { return [0.0; 3] };
    if !(v > first) {
        return byte(low);
    }
    for pair in stops.windows(2) {
        let ((a, ca), (b, cb)) = (pair[0], pair[1]);
        if v <= b {
            let t = (v - a) / (b - a).max(1.0e-6);
            let (ca, cb) = (byte(ca), byte(cb));
            return [0, 1, 2].map(|k| ca[k] + (cb[k] - ca[k]) * t);
        }
    }
    stops.last().map_or([0.0; 3], |&(_, c)| byte(c))
}

impl Layer {
    pub(crate) const ALL: [Layer; 4] = [Layer::Terrain, Layer::Elevation, Layer::Temperature, Layer::Moisture];

    fn name(self) -> &'static str {
        match self {
            Layer::Terrain => "Terrain",
            Layer::Elevation => "Elevation",
            Layer::Temperature => "Temperature",
            Layer::Moisture => "Moisture",
        }
    }

    /// Colour stops with the value range they span and its end labels.
    fn scale(self, peak_m: f32) -> Option<(Stops, [f32; 2], [String; 2])> {
        match self {
            Layer::Terrain => None,
            Layer::Elevation => Some((LAND, [0.0, 1.0], ["0 m".to_owned(), metres(peak_m)])),
            Layer::Temperature => Some((TEMPERATURE, [-30.0, 35.0], ["-30°C".to_owned(), "35°C".to_owned()])),
            Layer::Moisture => Some((MOISTURE, [0.0, 1.0], ["0%".to_owned(), "100%".to_owned()])),
        }
    }

    fn colour(self, s: Sample, peak_m: f32) -> Option<[f32; 3]> {
        let (stops, value) = match self {
            Layer::Terrain => return None,
            Layer::Elevation => (LAND, s.height_m / peak_m),
            Layer::Temperature => (TEMPERATURE, s.annual_c),
            Layer::Moisture => (MOISTURE, s.wet),
        };
        value.is_finite().then(|| ramp(stops, value))
    }
}

fn layer_id() -> Id {
    Id::new("world_loader_layer")
}

/// The viewer's layer for this world; a new world starts on terrain.
pub(super) fn layer(ctx: &egui::Context, world: u64) -> Layer {
    ctx.data(|d| d.get_temp::<(u64, Layer)>(layer_id())).filter(|(w, _)| *w == world).map_or(Layer::Terrain, |(_, l)| l)
}

pub(super) fn set_layer(ctx: &egui::Context, world: u64, layer: Layer) {
    ctx.data_mut(|d| d.insert_temp(layer_id(), (world, layer)));
}

static LAYER_SURFACE: Mutex<Option<(u64, Arc<Surface>)>> = Mutex::new(None);

/// `terrain` with its land recoloured by `layer`; relief, coasts, water and
/// ice stay as surveyed, so a layer never moves a shoreline.
pub(super) fn layer_surface(terrain: &Surface, source: Source, layer: Layer, peak_m: f32) -> Option<Arc<Surface>> {
    let n = terrain.n;
    if layer == Layer::Terrain || n < 2 || terrain.texels.len() != 6 * n * n {
        return None;
    }
    let key = terrain.key ^ source.key().rotate_left(29) ^ (0x1a7e_5000 + layer as u64);
    let mut slot = LAYER_SURFACE.lock().ok()?;
    if let Some((_, s)) = slot.as_ref().filter(|(k, _)| *k == key) {
        return Some(Arc::clone(s));
    }
    let mut texels = terrain.texels.clone();
    for (fi, face) in Face::ALL.into_iter().enumerate() {
        for j in 0..n {
            for i in 0..n {
                let texel = &mut texels[fi * n * n + j * n + i];
                if texel.height_km <= 0.0 {
                    continue;
                }
                let dir = Projection::Tangent.to_sphere(face, surface::grid(i, n), surface::grid(j, n)).as_vec3();
                // Ground the source has no value for goes neutral, never a guessed colour.
                texel.rgb = source.sample(dir).filter(|s| !s.is_sea()).and_then(|s| layer.colour(s, peak_m))
                    .map_or([0.10, 0.10, 0.11], surface::linear);
            }
        }
    }
    let s = Arc::new(Surface { key, n, texels, radius_km: terrain.radius_km });
    *slot = Some((key, Arc::clone(&s)));
    Some(s)
}

/// The ledger as drawn this frame.
pub(super) struct View {
    pub ledger: Arc<Ledger>,
    /// Readings at the start site, when one is known.
    pub start: Option<Vec<Row>>,
    /// Readings under the cursor; dashes while it is off the globe.
    pub cursor: Vec<Row>,
    pub layers: &'static [Layer],
    pub layer: Layer,
    pub world: u64,
}

impl View {
    fn section_rows(&self) -> usize {
        self.ledger.sections.iter().map(|s| s.rows.len()).max().unwrap_or(0)
    }

    pub(super) fn height(&self) -> f32 {
        let mut h = 0.0;
        if self.section_rows() > 0 {
            h += TITLE_H + self.section_rows() as f32 * ROW_H;
        }
        if !self.cursor.is_empty() {
            h += GAP + TITLE_H + self.cursor.len() as f32 * ROW_H;
        }
        if self.layers.len() > 1 {
            h += GAP + CHIP_H;
        }
        h + TOP + 8.0
    }

    pub(super) fn draw(&self, p: &Painter, area: Rect, theme: Palette) {
        let head = FontId::proportional(12.0);
        let label = FontId::proportional(13.0);
        let number = FontId::monospace(12.5);
        let (text, muted) = (theme.text(), theme.muted());
        let rule = Stroke::new(1.0, theme.edge.gamma_multiply(0.7));
        let mut y = area.top() + TOP;

        let count = self.ledger.sections.len();
        if self.section_rows() > 0 {
            let gutter = 28.0;
            let w = (area.width() - gutter * (count as f32 - 1.0)) / count as f32;
            for (k, section) in self.ledger.sections.iter().enumerate() {
                let x0 = area.left() + k as f32 * (w + gutter);
                p.text(pos2(x0, y), Align2::LEFT_TOP, section.title, head.clone(), theme.accent);
                p.hline(x0..=x0 + w, y + 17.0, rule);
                for (i, r) in section.rows.iter().enumerate() {
                    let ry = y + TITLE_H + i as f32 * ROW_H;
                    p.text(pos2(x0, ry), Align2::LEFT_TOP, r.label, label.clone(), muted);
                    p.text(pos2(x0 + w, ry + 1.0), Align2::RIGHT_TOP, &r.value, number.clone(), text);
                }
            }
            y += TITLE_H + self.section_rows() as f32 * ROW_H;
        }

        if !self.cursor.is_empty() {
            y += GAP;
            p.text(pos2(area.left(), y), Align2::LEFT_TOP, "Site", head.clone(), theme.accent);
            p.hline(area.x_range(), y + 17.0, rule);
            let columns: Vec<(&str, &[Row])> = self.start.as_deref().map(|s| ("Start", s)).into_iter()
                .chain(std::iter::once(("Cursor", self.cursor.as_slice()))).collect();
            let column_x = |k: usize| area.right() - (columns.len() - 1 - k) as f32 * SITE_COLUMN;
            for (k, (name, _)) in columns.iter().enumerate() {
                p.text(pos2(column_x(k), y), Align2::RIGHT_TOP, *name, head.clone(), muted);
            }
            for (i, r) in self.cursor.iter().enumerate() {
                let ry = y + TITLE_H + i as f32 * ROW_H;
                p.text(pos2(area.left(), ry), Align2::LEFT_TOP, r.label, label.clone(), muted);
                for (k, (_, rows)) in columns.iter().enumerate() {
                    if let Some(v) = rows.get(i) {
                        p.text(pos2(column_x(k), ry + 1.0), Align2::RIGHT_TOP, &v.value, number.clone(), text);
                    }
                }
            }
            y += TITLE_H + self.cursor.len() as f32 * ROW_H;
        }

        if self.layers.len() > 1 {
            y += GAP;
            self.layer_keys(p, Rect::from_min_max(pos2(area.left(), y), pos2(area.right(), y + CHIP_H)), theme);
        }
    }

    /// One key per layer, then the colour scale of the layer shown.
    fn layer_keys(&self, p: &Painter, row: Rect, theme: Palette) {
        let ctx = p.ctx();
        let font = FontId::proportional(13.0);
        let (pointer, clicked) = ctx.input(|i| (i.pointer.interact_pos(), i.pointer.primary_clicked()));
        let mut x = row.left();
        for &layer in self.layers {
            let selected = layer == self.layer;
            let colour = if selected { theme.accent } else { theme.muted() };
            let galley = p.layout_no_wrap(layer.name().to_owned(), font.clone(), colour);
            let key = Rect::from_min_size(pos2(x, row.top()), vec2(galley.size().x + 16.0, CHIP_H));
            let hovered = pointer.is_some_and(|q| key.contains(q));
            if selected {
                p.rect_filled(key, 3.0, theme.selection());
                p.rect_filled(Rect::from_min_max(pos2(key.left() + 3.0, key.bottom() - 2.0), pos2(key.right() - 3.0, key.bottom())), 1.0, theme.accent);
            } else if hovered {
                p.rect_filled(key, 3.0, theme.hover());
            }
            if hovered {
                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                if clicked && !selected {
                    set_layer(ctx, self.world, layer);
                }
            }
            p.galley(pos2(key.left() + 8.0, key.center().y - galley.size().y * 0.5), galley, colour);
            x = key.right() + 4.0;
        }

        let Some((stops, [low, high], [low_text, high_text])) = self.layer.scale(self.ledger.peak_m) else { return };
        let number = FontId::monospace(11.5);
        let high_galley = p.layout_no_wrap(high_text, number.clone(), theme.muted());
        let low_galley = p.layout_no_wrap(low_text, number, theme.muted());
        let mid = row.center().y;
        let bar_right = row.right() - high_galley.size().x - 6.0;
        let bar_left = (bar_right - 120.0).max(x + low_galley.size().x + 18.0);
        if bar_right - bar_left < 40.0 {
            return;
        }
        p.galley(pos2(row.right() - high_galley.size().x, mid - high_galley.size().y * 0.5), high_galley, theme.muted());
        p.galley(pos2(bar_left - low_galley.size().x - 6.0, mid - low_galley.size().y * 0.5), low_galley, theme.muted());
        let bar = Rect::from_min_max(pos2(bar_left, mid - 3.0), pos2(bar_right, mid + 3.0));
        let mut mesh = Mesh::default();
        const STEPS: u32 = 24;
        for k in 0..=STEPS {
            let t = k as f32 / STEPS as f32;
            let c = ramp(stops, low + (high - low) * t).map(|v| (v * 255.0).round() as u8);
            let colour = Color32::from_rgb(c[0], c[1], c[2]);
            let px = bar.left() + bar.width() * t;
            mesh.colored_vertex(pos2(px, bar.top()), colour);
            mesh.colored_vertex(pos2(px, bar.bottom()), colour);
            if k > 0 {
                let i = k * 2;
                mesh.add_triangle(i - 2, i - 1, i);
                mesh.add_triangle(i - 1, i + 1, i);
            }
        }
        p.add(mesh);
        p.rect_stroke(bar.expand(0.5), 1.0, Stroke::new(1.0, theme.edge), egui::StrokeKind::Outside);
    }
}
