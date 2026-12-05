//! Walled street-grid towns and cities (`CITY_DISTRICTS_GENERATOR`).
//!
//! One candidate per 2048 m cell. Siting is the only expensive step and runs once per
//! cell; every voxel after that is closed-form arithmetic on the position relative to
//! the city centre (block index, lot hash, storey count), so a 480-lot city costs the
//! same per column as a hamlet. Residents keep the hamlet id scheme; cities are fabric,
//! map data and horizon silhouettes until the live ledger learns about them.
use super::*;
use crate::ColumnSample;

pub mod citizens;
pub mod economy;
mod flora;

const CITY_CELL: f32 = 2048.0;
/// Block pitch: 16 m block (two 8 m lots) plus a 6 m street centred on the cell boundary.
const PITCH: f32 = 22.0;
const BLOCK_HALF: f32 = 8.0;
const LOT_HALF: f32 = 3.2;
const STOREY: f32 = 3.2;
/// Shoulder that grades the flattened core back into natural terrain.
pub const APRON: f32 = 18.0;
const MAX_RELIEF: f32 = 3.0;
/// Candidate grid per cell edge.
const SCAN: usize = 9;
const MAX_BLOCKS: i32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    Town,
    City,
}

impl Tier {
    /// Blocks on each side of the central plaza.
    fn blocks(self) -> i32 {
        match self {
            Self::Town => 2,
            Self::City => MAX_BLOCKS,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Town => "Walled town",
            Self::City => "Walled city",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct City {
    pub id: u32,
    pub center: Vec2,
    pub datum: f32,
    /// Half side of the walled square in metres.
    pub half: f32,
    pub tier: Tier,
    seed: u32,
}

impl City {
    /// Building lots inside the wall, excluding the plaza block.
    pub fn lots(self) -> u32 {
        let side = (2 * self.tier.blocks() + 1) as u32;
        (side * side - 1) * 4
    }
}

pub fn enabled(cfg: &WorldSampleConfig) -> bool {
    super::enabled(cfg) && cfg.generator_version >= engine_voxel::CITY_DISTRICTS_GENERATOR
}

fn key_at(p: Vec2) -> IVec2 {
    (p / CITY_CELL).floor().as_ivec2()
}

fn mix(cfg: &WorldSampleConfig, key: IVec2, salt: u32) -> u32 {
    hash(cfg, key, salt ^ 0xC17E_0000)
}

/// Cheap, terrain-free part of the siting: where the survey searches and which tier it prefers.
fn zone(cfg: &WorldSampleConfig, key: IVec2) -> Option<(Vec2, Tier)> {
    let roll = mix(cfg, key, 1);
    if roll % 100 >= 45 {
        return None;
    }
    let jitter = |salt| (mix(cfg, key, salt) % 1200) as f32 - 600.0;
    let centre = (key.as_vec2() + Vec2::splat(0.5)) * CITY_CELL;
    let tier = if (roll / 100) % 100 < 40 { Tier::City } else { Tier::Town };
    Some((centre + Vec2::new(jitter(2), jitter(3)), tier))
}

type Slot = (WorldSampleConfig, IVec2, Arc<OnceLock<Option<City>>>);
static SHARED: Mutex<Vec<Slot>> = Mutex::new(Vec::new());
type Local = (Option<WorldSampleConfig>, HashMap<IVec2, Option<City>>);
thread_local! {
    static LOCAL: RefCell<Local> = RefCell::new((None, HashMap::new()));
}

fn physical(cfg: &WorldSampleConfig) -> WorldSampleConfig {
    WorldSampleConfig { voxel_scale: engine_core::VoxelScalePreset::OneMeter, ..*cfg }
}

fn plan(cfg: &WorldSampleConfig, key: IVec2) -> Option<City> {
    let cfg = physical(cfg);
    if let Some(hit) = LOCAL.with(|local| {
        let local = local.borrow();
        (local.0 == Some(cfg)).then(|| local.1.get(&key).copied()).flatten()
    }) {
        return hit;
    }
    let slot = {
        let mut shared = SHARED.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, _, slot)) = shared.iter().find(|(c, k, _)| *c == cfg && *k == key) {
            Arc::clone(slot)
        } else {
            if shared.len() >= 128 {
                shared.remove(0);
            }
            let slot = Arc::new(OnceLock::new());
            shared.push((cfg, key, Arc::clone(&slot)));
            slot
        }
    };
    // No lock is held while terrain is sampled; concurrent workers block on the same cell.
    let city = *slot.get_or_init(|| survey(&cfg, key));
    LOCAL.with(|local| {
        let mut local = local.borrow_mut();
        if local.0 != Some(cfg) || local.1.len() >= 256 {
            *local = (Some(cfg), HashMap::new());
        }
        local.1.insert(key, city);
    });
    city
}

fn survey(cfg: &WorldSampleConfig, key: IVec2) -> Option<City> {
    let (anchor, preferred) = zone(cfg, key)?;
    // Hills are steep, so flat ground is found by scanning the whole cell on a coarse grid.
    // The anchor only decides which candidates win a tie; it never limits the search.
    let corner = key.as_vec2() * CITY_CELL;
    let mut spots: Vec<Vec2> = (0..SCAN)
        .flat_map(|z| (0..SCAN).map(move |x| (x, z)))
        .map(|(x, z)| corner + (Vec2::new(x as f32, z as f32) + Vec2::splat(0.5)) * (CITY_CELL / SCAN as f32))
        .collect();
    spots.sort_by(|a, b| a.distance(anchor).total_cmp(&b.distance(anchor)));
    let tiers: &[Tier] = if preferred == Tier::City { &[Tier::City, Tier::Town] } else { &[Tier::Town] };
    for &tier in tiers {
        let half = tier.blocks() as f32 * PITCH + 13.0;
        let mut best: Option<(f32, Vec2, f32)> = None;
        for &centre in &spots {
            if !plausible(cfg, centre) {
                continue;
            }
            if let Some((datum, relief)) = fits(cfg, centre, half) && best.is_none_or(|(r, ..)| relief < r - 0.25) {
                best = Some((relief, centre, datum));
            }
        }
        if let Some((_, centre, datum)) = best {
            let code = (key.x as u32).wrapping_mul(0x9e37_79b9) ^ (key.y as u32).wrapping_mul(0x85eb_ca6b);
            return Some(City { id: code, center: centre, datum, half, tier, seed: mix(cfg, key, 9) });
        }
    }
    None
}

/// One probe that discards sea, steep and frozen candidates before the 25-point check.
fn plausible(cfg: &WorldSampleConfig, p: Vec2) -> bool {
    let g = crate::geo::ground(cfg, p.x, p.y, 1.0);
    g.water_m.is_none() && !g.permafrost && g.slope <= 0.22 && g.top_m >= crate::WATER_LEVEL_METERS + 2.5
}

/// Dry, gentle, unreserved ground over the whole walled square. Returns the street datum and relief.
fn fits(cfg: &WorldSampleConfig, centre: Vec2, half: f32) -> Option<(f32, f32)> {
    let (_, local) = atlas::split(DVec3::new(centre.x.into(), 0.0, centre.y.into()));
    if planetary::active(cfg) && local.x.abs().max(local.z.abs()) > atlas::HALF_M - f64::from(half + APRON + 100.0) {
        return None;
    }
    if crate::planet_freight::site(cfg).is_some_and(|site| (site.origin.xz() - centre).length() < half + 140.0) {
        return None;
    }
    let mut tops = Vec::with_capacity(25);
    for z in -2_i32..=2 {
        for x in -2_i32..=2 {
            let p = centre + Vec2::new(x as f32, z as f32) * (half / 2.0);
            let g = crate::geo::ground(cfg, p.x, p.y, 1.0);
            if g.water_m.is_some() || g.permafrost || g.slope > 0.22 || g.top_m < crate::WATER_LEVEL_METERS + 2.5 {
                return None;
            }
            // Every probe owns a disc that overlaps its neighbours, so no ruin line slips between them.
            if crate::ruins::reserves(cfg, p.x, p.y, half * 0.4 + APRON) || crate::surveyor::reserves(cfg, p.x, p.y) {
                return None;
            }
            tops.push(g.top_m);
        }
    }
    tops.sort_by(f32::total_cmp);
    let median = tops[tops.len() / 2];
    let relief = tops.iter().map(|t| (t - median).abs()).fold(0.0, f32::max);
    (relief <= MAX_RELIEF).then(|| (median.ceil(), relief))
}

/// The city whose wall plus `margin` covers `point`, if any. Terrain-free until the point
/// falls inside a candidate zone, so almost every call returns after a hash and a compare.
pub fn at(cfg: &WorldSampleConfig, point: Vec2, margin: f32) -> Option<City> {
    if !enabled(cfg) {
        return None;
    }
    let key = key_at(point);
    zone(cfg, key)?;
    let city = plan(cfg, key)?;
    ((point - city.center).abs().max_element() < city.half + margin).then_some(city)
}

pub fn covers(cfg: &WorldSampleConfig, point: Vec2, margin: f32) -> bool {
    at(cfg, point, margin).is_some()
}

/// Cities whose centre lies within `radius` of `point`.
pub fn near(cfg: &WorldSampleConfig, point: Vec3, radius: f32) -> Vec<City> {
    if !enabled(cfg) {
        return Vec::new();
    }
    let low = key_at(point.xz() - Vec2::splat(radius + 160.0));
    let high = key_at(point.xz() + Vec2::splat(radius + 160.0));
    let mut out = Vec::new();
    for z in low.y..=high.y {
        for x in low.x..=high.x {
            if let Some(city) = plan(cfg, IVec2::new(x, z)) && city.center.distance(point.xz()) <= radius {
                out.push(city);
            }
        }
    }
    out
}

pub(crate) fn block(cfg: &WorldSampleConfig, p: IVec3, column: ColumnSample) -> Option<B> {
    if !enabled(cfg) {
        return None;
    }
    let depth = cfg.world_y(column.height - p.y);
    if !(-16.0..=17.0).contains(&depth) {
        return None;
    }
    let m = (p.as_vec3() + Vec3::splat(0.5)) * cfg.voxel_meters();
    let city = at(cfg, m.xz(), APRON)?;
    city.sample(cfg, m.xz() - city.center, m.y, cfg.world_y(column.height + 1), column.surface == B::Sand)
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Position inside a 22 m cell centred on a block: the cell index and local offset.
fn cell(v: f32) -> (i32, f32) {
    let i = ((v + PITCH / 2.0) / PITCH).floor();
    (i as i32, v - i * PITCH)
}

/// What a 16 m block is used for. `core` draws from the same rolls; keep the two in step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockUse {
    Plaza,
    Guildhall,
    Market,
    Farm,
    Green,
    Homes,
}

impl City {
    pub fn block_use(self, ci: i32, cj: i32) -> BlockUse {
        let ring = ci.abs().max(cj.abs());
        let bh = self.lot_hash(ci * 2 + 1000, cj * 2 + 1000);
        if ring == 0 {
            BlockUse::Plaza
        } else if ring == 1 && bh % 3 == 0 {
            BlockUse::Guildhall
        } else if (ring == 1 && bh % 3 == 1) || (ring >= 2 && bh % 11 == 0) {
            BlockUse::Market
        } else if ring == self.tier.blocks() && ring >= 2 && bh % 2 == 0 {
            BlockUse::Farm
        } else if ring >= 2 && bh % 13 == 1 {
            BlockUse::Green
        } else {
            BlockUse::Homes
        }
    }

    fn lot_hash(self, gx: i32, gz: i32) -> u32 {
        crate::hash_u32(self.seed ^ (gx as u32).wrapping_mul(0x9e37_79b9) ^ (gz as u32).wrapping_mul(0x85eb_ca6b))
    }

    fn sample(self, cfg: &WorldSampleConfig, q: Vec2, y: f32, natural_top: f32, sandy: bool) -> Option<B> {
        let r = q.abs().max_element();
        let reach = self.half + APRON;
        if r >= reach {
            return None;
        }
        let step = cfg.voxel_meters();
        let blend = smooth((r - self.half) / APRON);
        let grade = self.datum + (natural_top - self.datum) * blend;
        let surface = cfg.world_y(cfg.blocks_for_height(grade));
        let v = y - surface;
        let (top, above) = if r < self.half {
            self.core(q, v, step)
        } else {
            (if sandy { B::Sand } else { B::Grass }, flora::wild(self.seed, q, v, step, sandy))
        };
        if v < 0.0 {
            // Only the paved skin and any fill are ours; natural strata under a cut stay.
            return if v >= -step {
                Some(top)
            } else if y >= natural_top - 1.5 {
                Some(B::Dirt)
            } else {
                None
            };
        }
        if r >= self.half {
            return if above != B::Air { Some(above) } else { (y < natural_top + 1.0).then_some(B::Air) };
        }
        Some(above)
    }

    /// Ground-skin block and the block above the street surface at local `q`, `v` metres up.
    fn core(self, q: Vec2, v: f32, step: f32) -> (B, B) {
        let n = self.tier.blocks() as f32;
        let edge = n * PITCH + 11.0;
        let (ax, ay) = (q.x.abs(), q.y.abs());
        let r = ax.max(ay);
        let masonry = B::StoneBricks;

        if ax >= edge - 3.5 && ay >= edge - 3.5 {
            let crenel = ((q.x.floor() + q.y.floor()) as i32) & 1 == 0;
            let block = if v < 7.5 || (v < 8.25 && crenel) { masonry } else { B::Air };
            return (B::Cobblestone, block);
        }
        if r >= edge {
            let along = if ax >= ay { q.y } else { q.x };
            let (_, l) = cell(along);
            let gate = l.abs() >= BLOCK_HALF;
            if gate {
                return (B::Cobblestone, B::Air);
            }
            let crenel = ((along / 2.0).floor() as i32) & 1 == 0;
            let block = if v < 4.5 || (v < 5.25 && crenel) { masonry } else { B::Air };
            return (B::Gravel, block);
        }

        let (ci, lx) = cell(q.x);
        let (cj, lz) = cell(q.y);
        let l = Vec2::new(lx, lz);
        let (sx, sz) = (l.x.abs() >= BLOCK_HALF, l.y.abs() >= BLOCK_HALF);
        if sx || sz {
            // Distance from the street centreline, which sits on the cell boundary.
            let d = if sx && !sz { 11.0 - l.x.abs() } else if sz && !sx { 11.0 - l.y.abs() } else { 0.0 };
            let top = if d < 2.0 { B::Cobblestone } else { B::DressedStone };
            return (top, B::Air);
        }
        // Lamp posts stand on the block corner, off every walking line.
        if l.x.abs() >= BLOCK_HALF - 0.6 && l.y.abs() >= BLOCK_HALF - 0.6 && (ci + cj) & 1 == 0 && (ci, cj) != (0, 0) {
            return (B::DressedStone, if v < 3.0 { B::Log } else if v < 3.0 + step { B::Torch } else { B::Air });
        }

        let ring = ci.abs().max(cj.abs());
        let bh = self.lot_hash(ci * 2 + 1000, cj * 2 + 1000);
        if ring == 0 {
            let checker = ((l.x / 2.0).floor() as i32 + (l.y / 2.0).floor() as i32) & 1 == 0;
            let top = if checker { B::DressedStone } else { B::Cobblestone };
            let base = l.abs().max_element() < 2.0 && v < 0.6;
            let pillar = l.abs().max_element() < 1.0 && v < 9.0;
            return (top, if pillar || base { masonry } else { B::Air });
        }
        let wall_block = [B::LimePlaster, B::WhitePlaster, masonry, B::LimePlaster][((bh >> 8) & 3) as usize];
        if ring == 1 && bh % 3 == 0 {
            // Guildhall: one block-filling building with a door on every face.
            let storeys = if self.tier == Tier::City { 3 } else { 2 };
            return self.house(l, v, step, House {
                half: 6.6, storeys, door: Door::All, ridge_on_x: true, hip: true, wall: wall_block, seed: bh,
            });
        }
        if (ring == 1 && bh % 3 == 1) || (ring >= 2 && bh % 11 == 0) {
            return self.market(l, v, step);
        }
        if ring == self.tier.blocks() && ring >= 2 && bh % 2 == 0 {
            return farm(bh, l, v, step);
        }
        if ring >= 2 && bh % 13 == 1 {
            return flora::green(bh, l, v, step);
        }

        let centre = Vec2::new(if l.x >= 0.0 { 4.0 } else { -4.0 }, if l.y >= 0.0 { 4.0 } else { -4.0 });
        let m = l - centre;
        let h = self.lot_hash(ci * 2 + i32::from(l.x >= 0.0), cj * 2 + i32::from(l.y >= 0.0));
        if h % 9 == 0 {
            return flora::garden(h, m, v, step);
        }
        let central = (ci.abs() + cj.abs()) as f32 <= n;
        let max_storeys = if self.tier == Tier::City { 3 } else { 2 };
        let storeys = if central && h % 3 == 0 { max_storeys } else if h % 4 == 0 { 1 } else { 2.min(max_storeys) };
        let wall = [B::LimePlaster, B::WhitePlaster, masonry, B::LimePlaster][((h >> 8) & 3) as usize];
        self.house(m, v, step, House {
            half: LOT_HALF, storeys, door: Door::Front(centre.y.signum()), ridge_on_x: (h >> 5) & 1 == 0,
            hip: h % 5 == 0, wall, seed: h,
        })
    }

    /// A walled building of `half` metres with a pitched roof; `m` is relative to its centre.
    fn house(self, m: Vec2, v: f32, step: f32, b: House) -> (B, B) {
        let reach = m.abs().max_element();
        let inside = reach < b.half;
        if reach >= b.half + 0.4 {
            return (B::Grass, B::Air);
        }
        let height = b.storeys as f32 * STOREY;
        let top = if inside { B::Planks } else { B::Grass };
        if v < height {
            if !inside {
                let along = if m.x.abs() >= b.half { m.y.abs() } else { m.x.abs() };
                let window = along >= 0.8 && along < b.half - 1.2 && (along - 0.8).rem_euclid(2.4) < 1.0;
                let door = match b.door {
                    Door::Front(side) => m.y * side >= b.half && m.x.abs() < 1.0,
                    Door::All => along < 1.2,
                };
                return (top, flora::wall(b.seed, m, v, step, b.half, height, window, door));
            }
            let thick = b.half - 0.8;
            let wall = m.x.abs() >= thick || m.y.abs() >= thick;
            let door = v < 2.2 && match b.door {
                Door::Front(side) => m.y * side >= thick && m.x.abs() < 0.7,
                Door::All => (m.y.abs() >= thick && m.x.abs() < 0.9) || (m.x.abs() >= thick && m.y.abs() < 0.9),
            };
            let block = if !wall {
                let k = (v / STOREY).round();
                let slab = STOREY.max(step * 2.0);
                if k >= 1.0 && (v - k * STOREY).abs() < slab / 2.0 && k < b.storeys as f32 { B::Planks } else { B::Air }
            } else if door {
                B::Air
            } else if m.x.abs() >= thick && m.y.abs() >= thick {
                B::Log
            } else {
                let along = if m.x.abs() >= thick { m.y.abs() } else { m.x.abs() };
                let lit = (1.0..2.2).contains(&v.rem_euclid(STOREY))
                    && along >= 0.8 && along < b.half - 1.2 && (along - 0.8).rem_euclid(2.4) < 1.0;
                if lit { B::WindowGlass } else { b.wall }
            };
            return (top, block);
        }
        // Roof over a small eave: gable along one axis, or a hip rising from all four.
        let rv = v - height;
        let eave = b.half + 0.4;
        let ridge_dist = if b.hip { m.x.abs().max(m.y.abs()) } else if b.ridge_on_x { m.y.abs() } else { m.x.abs() };
        let rh = (eave - ridge_dist) * if b.hip { 0.8 } else { 0.7 };
        let gable_end = !b.hip && inside && (if b.ridge_on_x { m.x.abs() } else { m.y.abs() }) >= b.half - 0.8;
        let block = if rv >= rh {
            B::Air
        } else if rv >= rh - 0.5 {
            B::RoofTiles
        } else if gable_end {
            b.wall
        } else {
            B::Air
        };
        (top, block)
    }

    /// Cobbled square with four awning stalls.
    fn market(self, l: Vec2, v: f32, step: f32) -> (B, B) {
        let top = if ((l.x.floor() + l.y.floor()) as i32) & 3 == 0 { B::DressedStone } else { B::Cobblestone };
        let stall = Vec2::new(l.x.signum() * 4.0, l.y.signum() * 4.0);
        let m = l - stall;
        if m.abs().max_element() >= 2.0 || l.abs().max_element() >= 7.0 {
            return (top, B::Air);
        }
        let post = m.x.abs() >= 1.5 && m.y.abs() >= 1.5;
        let counter = m.y.abs() >= 1.5 && v < 0.9;
        let awning = (2.4..2.4 + step.max(0.25)).contains(&v);
        let goods = m.y.abs() >= 1.5 && !post && (0.9..0.9 + step.min(0.5)).contains(&v);
        (top, if post && v < 2.4 {
            B::Log
        } else if counter || awning {
            B::Planks
        } else if goods {
            flora::produce(self.seed, l, step)
        } else {
            B::Air
        })
    }
}

/// Fenced crop plots inside the outer wall: one crop per block, a scarecrow in some.
fn farm(bh: u32, l: Vec2, v: f32, step: f32) -> (B, B) {
    let edge = l.abs().max_element();
    if edge >= 7.0 {
        // A gate in the middle of each side.
        let gate = l.x.abs() < 1.0 || l.y.abs() < 1.0;
        return (B::Dirt, if edge < 7.4 && v < 1.0 && !gate { B::PlankFence } else { B::Air });
    }
    if bh % 3 == 0 && l.abs().max_element() < step.max(0.5) {
        return (B::Dirt, if v < 1.5 { B::TimberPost } else if v < 1.5 + step.max(0.5) { B::Pumpkin } else { B::Air });
    }
    let (crop, tall) = flora::field_crop(bh);
    let row = l.y.rem_euclid(1.0) < 0.5_f32.max(step.min(0.5));
    let tall = (tall / step).ceil().max(1.0) * step;
    (if row { B::FungalSoil } else { B::Dirt }, if row && v < tall { crop } else { B::Air })
}

#[derive(Clone, Copy)]
enum Door {
    Front(f32),
    All,
}

#[derive(Clone, Copy)]
struct House {
    half: f32,
    storeys: u32,
    door: Door,
    ridge_on_x: bool,
    hip: bool,
    wall: B,
    seed: u32,
}

/// Horizon silhouettes: one box per block, matching the village emitter's nine-point ring.
pub fn visit_skylines(
    cfg: &WorldSampleConfig,
    point: Vec2,
    radius: f32,
    cancel: &std::sync::atomic::AtomicBool,
    emit: &mut impl FnMut([Vec3; 9], f32, B, B),
) {
    let ring = [(-1., -1.), (0., -1.), (1., -1.), (1., 0.), (1., 1.), (0., 1.), (-1., 1.), (-1., 0.), (0., 0.)];
    for city in near(cfg, Vec3::new(point.x, 0.0, point.y), radius) {
        let n = city.tier.blocks();
        for cj in -n..=n {
            for ci in -n..=n {
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    return;
                }
                let c = city.center + Vec2::new(ci as f32, cj as f32) * PITCH;
                if point.distance_squared(c) > radius * radius {
                    continue;
                }
                if ci == 0 && cj == 0 {
                    continue;
                }
                let storeys = if (ci.abs() + cj.abs()) <= n { 2.0 } else { 1.5 };
                let roof = city.datum + storeys * STOREY + 1.2;
                emit(
                    ring.map(|(x, z)| Vec3::new(c.x + x * 7.0, roof, c.y + z * 7.0)),
                    city.datum - 2.0,
                    B::LimePlaster,
                    B::RoofTiles,
                );
            }
        }
    }
}
