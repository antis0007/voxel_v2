//! Stateless townsfolk. A citizen is a house lot: the id encodes the city cell and lot,
//! and everything else (trade, today's plan, where to stand, which street to take) is a
//! pure function of `(id, day, time of day, position)`. Nothing is stored or ticked, so a
//! 480-house city costs nothing until the player is close enough to see someone, and the
//! same citizen is found at the same errand after a reload or on another peer.
use super::*;
use crate::households::Household;

pub const BASE: u32 = 1 << 26;
/// Actors handed to the villager spawner at once; the rest of the city stays statistical.
const VISIBLE: usize = 36;

pub fn citizen_id(id: u32) -> bool {
    (BASE..BASE + (1 << 22)).contains(&id)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trade {
    Farmer,
    Merchant,
    Clerk,
    Townsfolk,
}

#[derive(Clone, Copy)]
struct Lot {
    ci: i32,
    cj: i32,
    sx: f32,
    sz: f32,
    hash: u32,
}

impl Lot {
    /// Standing spot outside the front door, on the edge of the street.
    fn door(self) -> Vec2 {
        Vec2::new(self.ci as f32 * PITCH + self.sx * 4.0, self.cj as f32 * PITCH + self.sz * 7.9)
    }

    fn trade(self) -> Trade {
        [Trade::Farmer, Trade::Merchant, Trade::Clerk, Trade::Townsfolk][((self.hash >> 12) & 3) as usize]
    }
}

fn lot(city: City, gx: u32, gz: u32) -> Option<Lot> {
    let n = city.tier.blocks();
    let side = (2 * (2 * n + 1)) as u32;
    if gx >= side || gz >= side {
        return None;
    }
    let (ci, cj) = ((gx / 2) as i32 - n, (gz / 2) as i32 - n);
    if city.block_use(ci, cj) != BlockUse::Homes {
        return None;
    }
    let hash = city.lot_hash(ci * 2 + (gx & 1) as i32, cj * 2 + (gz & 1) as i32);
    // One lot in nine is a garden (see `core`).
    (hash % 9 != 0).then_some(Lot {
        ci, cj, hash,
        sx: if gx & 1 == 1 { 1.0 } else { -1.0 },
        sz: if gz & 1 == 1 { 1.0 } else { -1.0 },
    })
}

fn encode(key: IVec2, gx: u32, gz: u32) -> u32 {
    BASE | ((key.x + 32) as u32 & 63) << 16 | ((key.y + 32) as u32 & 63) << 10 | gx << 5 | gz
}

fn decode(cfg: &WorldSampleConfig, id: u32) -> Option<(City, Lot)> {
    if !citizen_id(id) || !enabled(cfg) {
        return None;
    }
    let code = id - BASE;
    let key = IVec2::new(((code >> 16) & 63) as i32 - 32, ((code >> 10) & 63) as i32 - 32);
    let city = plan(cfg, key)?;
    Some((city, lot(city, (code >> 5) & 31, code & 31)?))
}

fn stand(cfg: &WorldSampleConfig, city: City, q: Vec2) -> Vec3 {
    let top = cfg.world_y(cfg.blocks_for_height(city.datum));
    Vec3::new(city.center.x + q.x, top + 0.02, city.center.y + q.y)
}

pub fn home(cfg: &WorldSampleConfig, id: u32) -> Option<Vec3> {
    let (city, lot) = decode(cfg, id)?;
    Some(stand(cfg, city, lot.door()))
}

pub fn trade(cfg: &WorldSampleConfig, id: u32) -> Option<Trade> {
    decode(cfg, id).map(|(_, lot)| lot.trade())
}

/// The nearest citizens to `player`, capped so a city never floods the actor list.
pub(crate) fn nearby(cfg: &WorldSampleConfig, player: Vec3, out: &mut Vec<Household>) {
    let Some(city) = at(cfg, player.xz(), 100.0) else { return };
    let key = key_at(city.center);
    if !(-32..32).contains(&key.x) || !(-32..32).contains(&key.y) {
        return;
    }
    let census = economy::census_of(city);
    let books = economy::ledger(city, TODAY.load(std::sync::atomic::Ordering::Relaxed));
    let side = (2 * (2 * city.tier.blocks() + 1)) as u32;
    let mut found = Vec::new();
    for gz in 0..side {
        for gx in 0..side {
            let Some(lot) = lot(city, gx, gz) else { continue };
            if !economy::occupied(census, books, lot.hash) { continue; }
            let home = stand(cfg, city, lot.door());
            let d = home.distance_squared(player);
            if d < 100.0 * 100.0 {
                found.push((d, Household { id: encode(key, gx, gz), home }));
            }
        }
    }
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    out.extend(found.into_iter().take(VISIBLE).map(|(_, h)| h));
}

pub use economy::Day;

/// Last day seen by `destination`; `nearby` has no clock of its own. Presentation only:
/// it decides which doors get an actor, never anything simulated.
static TODAY: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn day_kind(city: City, day: u32) -> Day {
    economy::ledger(city, day).today
}

/// Nearest block of `want` to the citizen's home, with a per-citizen nudge so neighbours
/// do not all pick the same stall. Falls back to the plaza.
fn pick(city: City, lot: Lot, want: BlockUse, salt: u32) -> (i32, i32) {
    let n = city.tier.blocks();
    let mut best = (f32::MAX, (0, 0));
    for cj in -n..=n {
        for ci in -n..=n {
            if city.block_use(ci, cj) != want {
                continue;
            }
            let nudge = crate::hash_u32(lot.hash ^ salt ^ (ci * 31 + cj) as u32) % 3;
            let score = ((ci - lot.ci).abs() + (cj - lot.cj).abs()) as f32 + nudge as f32;
            if score < best.0 {
                best = (score, (ci, cj));
            }
        }
    }
    best.1
}

/// A standing spot just inside a block's street edge; every such spot is reached by
/// walking straight in from the east-west street on that side.
fn spot(block: (i32, i32), use_: BlockUse, roll: u32) -> Vec2 {
    let side = if roll & 1 == 0 { 1.0 } else { -1.0 };
    let unit = ((roll >> 1) % 1000) as f32 / 999.0 * 2.0 - 1.0;
    let (x, z) = match use_ {
        BlockUse::Plaza => (unit * 6.0, 3.0 + ((roll >> 12) % 5) as f32),
        BlockUse::Guildhall => (unit * 0.5, 7.6),
        BlockUse::Market => (unit * 6.5, 6.9),
        // Outside the farm fence, on the kerb.
        _ => (unit * 6.0, 8.5),
    };
    Vec2::new(block.0 as f32 * PITCH + x, block.1 as f32 * PITCH + side * z)
}

/// Where this citizen wants to be right now, in city-local metres.
fn errand(city: City, lot: Lot, id: u32, day_fraction: f32, day: u32) -> Vec2 {
    let f = day_fraction;
    let books = economy::ledger(city, day);
    let today = books.today;
    if !economy::occupied(economy::census_of(city), books, lot.hash) {
        return lot.door();
    }
    let hour = (f * 24.0) as u32;
    let roll = crate::hash_u32(id ^ day.wrapping_mul(0x85eb_ca6b));
    let go = |use_: BlockUse, salt: u32| {
        let block = pick(city, lot, use_, salt);
        spot(block, city.block_use(block.0, block.1), crate::hash_u32(roll ^ salt))
    };
    if today == Day::Festival && (0.62..0.88).contains(&f) {
        return go(BlockUse::Plaza, 1);
    }
    if !(0.25..0.80).contains(&f) {
        return lot.door();
    }
    if today == Day::Famine {
        // Farmers stay in the fields; everyone else queues for bread, then goes home early.
        return match lot.trade() {
            Trade::Farmer => go(BlockUse::Farm, 4),
            _ if f < 0.70 => go(BlockUse::Market, 9),
            _ => lot.door(),
        };
    }
    if (0.45..0.55).contains(&f) {
        return go(BlockUse::Market, 2);
    }
    if f >= 0.72 {
        // Low spirits keep people home; high spirits fill the plaza.
        if books.mood < -3 && roll & 8 == 0 {
            return lot.door();
        }
        return go(if roll & 4 == 0 || books.mood >= 6 { BlockUse::Plaza } else { BlockUse::Guildhall }, 3);
    }
    match lot.trade() {
        Trade::Farmer => go(BlockUse::Farm, 4),
        _ if today == Day::Market => go(BlockUse::Market, 5 + hour / 2),
        Trade::Merchant => go(BlockUse::Market, 6),
        Trade::Clerk => go(BlockUse::Guildhall, 7),
        // Townsfolk drift between the public places, changing their mind every two hours.
        Trade::Townsfolk => {
            let whim = crate::hash_u32(roll ^ (hour / 2));
            go([BlockUse::Plaza, BlockUse::Market, BlockUse::Guildhall, BlockUse::Green][(whim & 3) as usize], 8 + hour / 2)
        }
    }
}

/// Next waypoint on the street grid from `p` to `t`: out to the street, along it to the
/// nearest cross street, down to the target's street, along to the target and in. Closed
/// form, so no search and no stored path.
fn route(city: City, p: Vec2, t: Vec2) -> Vec2 {
    if p.distance(t) < 0.6 {
        return t;
    }
    let lim = city.tier.blocks() as f32 * PITCH + 11.0 - 1.5;
    let line = |v: f32| (((v - 11.0) / PITCH).round() * PITCH + 11.0).clamp(-lim, lim);
    let front = |v: f32| {
        let (j, l) = cell(v);
        (j as f32 * PITCH + if l >= 0.0 { 11.0 } else { -11.0 }).clamp(-lim, lim)
    };
    let t_street = front(t.y);
    // On the last leg: lined up with the target and between it and its street.
    let span = (t.y - t_street).abs();
    if (p.x - t.x).abs() < 0.8 && (p.y - t_street).abs() <= span + 0.5 && (p.y - t.y).abs() <= span + 0.5 {
        return t;
    }
    let (_, lx) = cell(p.x);
    let (_, lz) = cell(p.y);
    // Doorsteps and kerbs count as off-street, so walkers join the centreline and clear the lamp posts.
    let on_street = lx.abs() >= BLOCK_HALF + 1.0 || lz.abs() >= BLOCK_HALF + 1.0;
    if !on_street {
        let own = front(p.y);
        return if (own - t_street).abs() < 0.1 && (p.x - t.x).abs() < 0.8 { t } else { Vec2::new(p.x, own) };
    }
    if (p.y - t_street).abs() < 1.6 {
        return if (p.x - t.x).abs() < 0.8 { t } else { Vec2::new(t.x, t_street) };
    }
    let cross = line(p.x);
    if (p.x - cross).abs() < 1.6 { Vec2::new(cross, t_street) } else { Vec2::new(cross, p.y) }
}

/// The citizen's next walking goal. `day_fraction` is 0 at midnight; `day` picks the
/// city's market days and festivals.
pub fn destination(cfg: &WorldSampleConfig, id: u32, position: Vec3, day_fraction: f32, day: u32) -> Option<Vec3> {
    TODAY.store(day, std::sync::atomic::Ordering::Relaxed);
    let (city, lot) = decode(cfg, id)?;
    let p = position.xz() - city.center;
    if p.abs().max_element() > city.half {
        return Some(stand(cfg, city, lot.door()));
    }
    let target = errand(city, lot, id, day_fraction.rem_euclid(1.0), day);
    Some(stand(cfg, city, route(city, p, target)))
}
