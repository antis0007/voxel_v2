//! Generator 357: the neighbourhoods an Anchor city left behind. The frayed
//! lanes of generator 299 become a street network: every city street carries
//! on as a suburb street, and ring streets parallel to the deck close them
//! into blocks. Lots front those streets in rows, set back behind a yard, and
//! the sprawl ends on a lobed outline instead of a fixed distance.
//!
//! A home is a place someone lived: a fenced yard with a path to the door, two
//! rooms split by a timber partition, a bed, a counter, a brick chimney that
//! outlasts the walls and a tiled gable roof; taller ones have a stair to an
//! upper floor. Avenues carry shopfronts with shelving and a back storeroom,
//! and gaps in the rows are allotments gone wild. Things to find: cellars down a
//! ladder with the household cache, workbenches and bookcases that still work,
//! storeroom stock, berry bushes, woodpiles and crop rows to harvest. Everything is plain voxels
//! on levelled natural ground, so it breaks and salvages like any other wall.
//! Homes near the deck stand almost whole; the outer rows are shells.
use super::*;

/// Yard between a home's walls and its fence: toward the street and the back, and to each side.
const YARD_F: f32 = 2.6;
const YARD_S: f32 = 1.5;
/// Ring streets run parallel to the deck at these distances from its edge, metres.
const RINGS: [f32; 3] = [46.0, 100.0, 154.0];
const RING_ODDS: [f32; 3] = [0.92, 0.72, 0.5];
/// Roof rise per metre of run on a single-storey home.
const PITCH: f32 = 0.55;
const SHOP_HEIGHT: f32 = 4.2;

/// How far the neighbourhood reaches at `c`, metres from the deck edge.
fn reach(seed: u32, c: Vec2) -> f32 {
    let n = ((value_noise2(c.x / 150.0, c.y / 150.0, seed ^ 0x5b0b) - 0.25) / 0.5).clamp(0.0, 1.0);
    80.0 + (REACH - 80.0) * n * n * (3.0 - 2.0 * n)
}

/// A lot's local offset as (toward the door wall, along that wall).
fn frame(door: u8, d: Vec2) -> (f32, f32) {
    match door {
        0 => (-d.x, d.y),
        1 => (d.x, d.y),
        2 => (-d.y, d.x),
        _ => (d.y, d.x),
    }
}

fn unframe(door: u8, f: f32, s: f32) -> Vec2 {
    match door {
        0 => Vec2::new(-f, s),
        1 => Vec2::new(f, s),
        2 => Vec2::new(s, -f),
        _ => Vec2::new(s, f),
    }
}

/// The wall facing local direction `t`.
fn door_toward(t: Vec2) -> u8 {
    if t.x.abs() > t.y.abs() {
        if t.x < 0.0 { 0 } else { 1 }
    } else if t.y < 0.0 {
        2
    } else {
        3
    }
}

impl Outskirts {
    /// Streets and lots of the suburbs around a city deck; arguments as for `plan`.
    pub fn suburbs(urban: Urban, seed: u32, ramps: &[(Vec2, Vec2, f32)], built: impl Fn(Vec2, Vec2) -> bool) -> Self {
        let half = urban.half;
        let mut lanes: Vec<Lane> = Vec::new();
        // Per deck side (-z, +z, -x, +x): where each street leaves it and how far it runs.
        let mut crossings: [Vec<(f32, f32)>; 4] = Default::default();
        let mut street = |at: Vec2, dir: Vec2, main: bool, id: u32, side: usize, coord: f32| {
            let run = ramps.iter().find(|(edge, d, _)| edge.distance(at) < 1.0 && d.dot(dir) > 0.9).map(|r| r.2 + 2.0);
            if main && run.is_none() {
                return;
            }
            let want = if main { REACH } else { 70.0 + roll(seed, id as i32, 951) * (REACH - 70.0) };
            // A street ends where its neighbourhood does.
            let mut len = 24.0;
            while len < want && len < reach(seed, at + dir * len) + 16.0 {
                len += 8.0;
            }
            let start = run.unwrap_or(0.0);
            if len > start + 12.0 {
                lanes.push(Lane {
                    from: at + dir * start,
                    dir,
                    len: len - start,
                    half: if main { 3.2 } else { 2.4 },
                    id,
                    wear: Some(if main { 0.08 } else { 0.2 }),
                });
                crossings[side].push((coord, len));
            }
        };
        for (i, &x) in urban::CITY_X.iter().enumerate() {
            for (side, sign) in [(0usize, -1.0f32), (1, 1.0)] {
                let at = Vec2::new(urban.street_x(i, sign * half.y), sign * half.y);
                street(at, Vec2::Y * sign, x == 0.0, (i as u32) * 2 + side as u32, side, at.x);
            }
        }
        for (i, &z) in urban::CITY_Z.iter().enumerate() {
            for (side, sign) in [(2usize, -1.0f32), (3, 1.0)] {
                street(Vec2::new(sign * half.x, z), Vec2::X * sign, z == urban::CROSS_AVENUE,
                    32 + (i as u32) * 2 + (side as u32 - 2), side, z);
            }
        }

        // Ring streets join the streets that reach them, and wrap a little way round each corner.
        for (side, stops) in crossings.iter().enumerate() {
            let (axis, out, edge, along) = match side {
                0 => (Vec2::X, -Vec2::Y, half.y, half.x),
                1 => (Vec2::X, Vec2::Y, half.y, half.x),
                2 => (Vec2::Y, -Vec2::X, half.x, half.y),
                _ => (Vec2::Y, Vec2::X, half.x, half.y),
            };
            for (ring, off) in RINGS.into_iter().enumerate() {
                let wrap = along + off * 0.55;
                let mut ends: Vec<f32> = stops.iter().filter(|(_, len)| *len >= off + 4.0).map(|s| s.0).collect();
                ends.extend([-wrap, wrap]);
                ends.sort_by(f32::total_cmp);
                for (k, pair) in ends.windows(2).enumerate() {
                    let (a, b) = (pair[0], pair[1]);
                    let id = 256 + (side as u32) * 64 + (ring as u32) * 16 + k as u32;
                    let line = out * (edge + off);
                    let mid = line + axis * (a + b) * 0.5;
                    if b - a < 14.0 || roll(seed, id as i32, 953) > RING_ODDS[ring] || -urban.edge(mid) > reach(seed, mid) {
                        continue;
                    }
                    lanes.push(Lane { from: line + axis * a, dir: axis, len: b - a, half: 2.0, id, wear: Some(0.15 + 0.12 * ring as f32) });
                }
            }
        }

        let span = half + Vec2::splat(REACH);
        let cells = (span / LOT).ceil().as_ivec2();
        let mut lots: Vec<Lot> = Vec::new();
        for gz in -cells.y..=cells.y {
            for gx in -cells.x..=cells.x {
                let key = seed ^ (gx as u32).wrapping_mul(0x9e37_79b9) ^ (gz as u32).wrapping_mul(0x85eb_ca6b) ^ 0x5b75;
                let r = |salt: i32| roll(key, salt, 957);
                let mut c = Vec2::new(gx as f32, gz as f32) * LOT + (Vec2::new(r(1), r(2)) - 0.5) * 3.0;
                let out = -urban.edge(c);
                let limit = reach(seed, c);
                if !(11.0..limit).contains(&out) {
                    continue;
                }
                let far = out / limit;
                let front = lanes.iter().filter_map(|l| l.offset(c).map(|(_, across)| (across, *l)))
                    .min_by(|a, b| a.0.abs().total_cmp(&b.0.abs()))
                    .filter(|(across, _)| across.abs() < FRONTAGE);
                // Rows are nearly full by the deck and gap-toothed at the edge; back land is mostly empty.
                let odds = if front.is_some() { 0.94 * (1.0 - far.powi(3)) } else { 0.1 * (1.0 - far) };
                if r(3) > odds {
                    continue;
                }
                let k = r(4);
                let kind = match front {
                    Some((_, l)) if l.half >= 3.0 && far < 0.6 && k < 0.14 => Kind::Shop,
                    Some(_) if k < 0.68 - 0.22 * far => Kind::Home,
                    Some(_) if k < 0.76 => Kind::Garden,
                    Some(_) if k < 0.84 => Kind::Shed,
                    Some(_) if k < 0.87 => Kind::Tank,
                    Some(_) if k < 0.95 => Kind::Foundation,
                    Some(_) => Kind::Rubble,
                    None if k < 0.4 => Kind::Garden,
                    None if k < 0.62 => Kind::Shed,
                    None if k < 0.88 => Kind::Foundation,
                    None => Kind::Rubble,
                };
                // Toward the street, or toward the city where there is none.
                let facing = match front {
                    Some((across, l)) => -Vec2::new(l.dir.y, -l.dir.x) * across.signum(),
                    None if c.x.abs() * half.y > c.y.abs() * half.x => Vec2::new(-c.x.signum(), 0.0),
                    None => Vec2::new(0.0, -c.y.signum()),
                };
                let door = door_toward(facing);
                // Depth toward the street, then width along it.
                let (depth, width) = match kind {
                    Kind::Home | Kind::House => (3.2 + r(5) + YARD_F, 3.8 + r(6) * 1.4 + YARD_S),
                    Kind::Shop => (4.5 + r(5), 5.0 + r(6) * 1.8),
                    Kind::Garden => (3.5 + r(5) * 2.0, 4.0 + r(6) * 2.0),
                    Kind::Shed => (2.6 + r(6) * 1.4, 3.0 + r(5) * 2.6),
                    Kind::Tank => (2.4 + r(5) * 1.1, 2.4 + r(5) * 1.1),
                    Kind::Foundation => (2.8 + r(6) * 2.2, 3.2 + r(5) * 3.0),
                    Kind::Rubble => (2.2 + r(6) * 1.2, 2.4 + r(5) * 1.4),
                };
                let lot_half = unframe(door, depth, width).abs();
                if let Some((across, l)) = front {
                    // Line the row up behind the footway; sheds and ruins sit back unevenly.
                    let loose = if matches!(kind, Kind::Home | Kind::Shop | Kind::Garden) { 0.0 } else { r(13) * 4.0 };
                    let target = l.half + 1.6 + depth + loose;
                    c += Vec2::new(l.dir.y, -l.dir.x) * (target * across.signum() - across);
                    if -urban.edge(c) < 9.0 {
                        continue;
                    }
                }
                let (lo, hi) = (c - lot_half, c + lot_half);
                let on_lane = lanes.iter().any(|l| {
                    let delta = c - l.from;
                    let (reach_along, reach_across) = if l.dir.x != 0.0 { (lot_half.x, lot_half.y) } else { (lot_half.y, lot_half.x) };
                    let along = delta.dot(l.dir);
                    along > -reach_along && along < l.len + reach_along
                        && delta.perp_dot(l.dir).abs() < l.half + 1.0 + reach_across
                });
                let on_ramp = ramps.iter().any(|(edge, dir, run)| {
                    let d = c - *edge;
                    let along = d.dot(*dir);
                    along > -4.0 && along < run + 6.0 && d.perp_dot(*dir).abs() < urban::AVENUE + 4.0 + lot_half.max_element()
                });
                let crowded = lots.iter().any(|o| lo.x < o.c.x + o.half.x + 0.6 && hi.x > o.c.x - o.half.x - 0.6
                    && lo.y < o.c.y + o.half.y + 0.6 && hi.y > o.c.y - o.half.y - 0.6);
                if on_lane || on_ramp || crowded || lots.len() >= u16::MAX as usize
                    || built(lo - Vec2::splat(3.0), hi + Vec2::splat(3.0))
                {
                    continue;
                }
                // The rows by the deck were lived in last; the edge has stood empty longest.
                let ruin = (0.08 + 0.6 * far.powf(1.3) + 0.4 * (r(12) - 0.5)).clamp(0.03, 1.0);
                let tall = kind == Kind::Home && width - YARD_S >= 4.8 && far < 0.45 && r(8) < 0.45;
                let height = match kind {
                    Kind::Home if tall => 2.0 * STOREY,
                    // Kept under two storeys so `two_storey` can tell them apart.
                    Kind::Home | Kind::House => (STOREY + PITCH * (depth - YARD_F) + 1.0).min(6.3),
                    Kind::Shop => SHOP_HEIGHT,
                    Kind::Garden => 1.2,
                    Kind::Shed => 3.0 + r(9),
                    Kind::Tank => 4.6 + r(9) * 2.0,
                    Kind::Foundation => 0.5 + r(9) * 0.7,
                    Kind::Rubble => 3.8 + r(9) * 1.6,
                }.min(MAX_HEIGHT);
                let wall = match (kind, (r(10) * 5.0) as u32) {
                    (Kind::Shop, _) => B::Concrete,
                    (Kind::Home, 0) => B::LimePlaster,
                    (Kind::Home, 1) => B::WhitePlaster,
                    (_, 0 | 3) => B::StoneBricks,
                    (_, 1) => B::Concrete,
                    _ => B::WeatheredBricks,
                };
                // What is left to find thins out with the walls around it.
                let stash = match kind {
                    // A cellar kept its stores out of sight.
                    Kind::Home if r(11) < if cellar_roll(key, ruin) { 0.8 } else { 0.45 } * (1.0 - 0.5 * ruin) => Some(CacheLoot::Household),
                    Kind::Shop if r(11) < 0.15 => Some(CacheLoot::Clinic),
                    Kind::Shop if r(11) < 0.7 => Some(CacheLoot::Freight),
                    Kind::Shed if r(11) < 0.35 => Some(CacheLoot::Workshop),
                    _ => None,
                };
                lots.push(Lot { c, half: lot_half, kind, height, door, wall, ruin, stash, seed: key, ground: Cell::new(Ground::Unknown) });
            }
        }
        Self::index(span, lanes, lots)
    }
}

/// Depth of a home cellar below the house floor, metres.
const CELLAR: f32 = 2.4;
/// Crops a garden bed may hold, one per row.
const CROPS: [B; 5] = [B::WheatCrop, B::CarrotCrop, B::BeetCrop, B::Potato, B::Lavender];

/// Which side of the front wall the door is on; the bedroom takes the other side.
fn door_side(lot: &Lot) -> f32 {
    if roll(lot.seed, 20, 957) < 0.5 { -1.0 } else { 1.0 }
}

/// Whether a home was dug a cellar under its living room; the planner reads the same roll.
fn has_cellar(lot: &Lot) -> bool {
    lot.kind == Kind::Home && cellar_roll(lot.seed, lot.ruin)
}

fn cellar_roll(seed: u32, ruin: f32) -> bool {
    ruin < 0.9 && roll(seed, 22, 957) < 0.4
}

/// A lot's extents in its door frame: the fence line, then the building body inside it.
#[derive(Clone, Copy)]
struct Shape {
    yf: f32,
    ys: f32,
    hf: f32,
    hs: f32,
    side: f32,
}

impl Shape {
    fn of(lot: &Lot) -> Self {
        let (f, s) = frame(lot.door, lot.half);
        let (yf, ys) = (f.abs(), s.abs());
        let (hf, hs) = if lot.kind == Kind::Home { (yf - YARD_F, ys - YARD_S) } else { (yf, ys) };
        Self { yf, ys, hf, hs, side: door_side(lot) }
    }

    /// The door's offset along the front wall.
    fn door_s(self) -> f32 {
        self.side * self.hs * 0.45
    }

    /// A home cellar's walls in (f, u): the living-room half, inside the house walls.
    fn cellar(self, thick: f32) -> (f32, f32, f32) {
        (self.hf - thick, -(self.hs - thick), 0.3 + 0.5 * thick)
    }
}

/// Where a suburban lot keeps its cache, as an offset from the lot centre and floor.
pub(super) fn stash(lot: &Lot, v: f32) -> Vec3 {
    let thick = v.max(0.5);
    let sh = Shape::of(lot);
    let at = |f: f32, u: f32, y: f32| {
        let p = unframe(lot.door, f, -sh.side * u);
        Vec3::new(p.x, y + 0.5 * v, p.y)
    };
    match lot.kind {
        // In the far corner of the cellar from its ladder.
        Kind::Home if has_cellar(lot) => {
            let (cf, cu, _) = sh.cellar(thick);
            at(cf - thick - 0.5, cu + thick + 0.5, -CELLAR)
        }
        // Bedroom, against the back wall beside the partition.
        Kind::Home => at(-sh.hf + thick + 0.5, sh.hs * 0.45 - 0.6, 0.0),
        // Back storeroom.
        _ => at(-sh.hf + thick + 1.0, sh.hs * 0.5, 0.0),
    }
}

pub(super) fn sample(lot: &Lot, q: Vec3, floor: f32, ground: f32, v: f32) -> Option<B> {
    let d = Vec2::new(q.x - lot.c.x, q.z - lot.c.y);
    let (f, s) = frame(lot.door, d);
    let sh = Shape::of(lot);
    let view = View {
        lot, sh, q, f, s, u: -sh.side * s, y: q.y - floor, v, thick: v.max(0.5),
        cut: (q.y < ground).then_some(B::Air), raise: q.y >= ground,
    };
    match lot.kind {
        Kind::Home => view.home(),
        Kind::Shop => view.shop(),
        _ => view.garden(),
    }
}

/// One sampled voxel of a suburban lot in the lot's door frame.
struct View<'a> {
    lot: &'a Lot,
    sh: Shape,
    q: Vec3,
    /// Toward the door wall, along it, and along it from the partition into the bedroom.
    f: f32,
    s: f32,
    u: f32,
    /// Height above the lot floor, metres.
    y: f32,
    v: f32,
    thick: f32,
    /// Empty space: carve terrain that stands above the floor, leave open air alone.
    cut: Option<B>,
    /// Below the floor and above natural ground: the lot is built up here.
    raise: bool,
}

/// Within `half` of `c` on one axis.
fn near(x: f32, c: f32, half: f32) -> bool {
    (x - c).abs() <= half
}

impl View<'_> {
    fn noise(&self, salt: u32, scale: f32) -> f32 {
        value_noise2(self.q.x / scale, self.q.z / scale, self.lot.seed ^ salt)
    }

    fn roll(&self, salt: i32) -> f32 {
        roll(self.lot.seed, salt, 957)
    }

    /// Half a voxel's worth of slack so thin features never fall between samples.
    fn slack(&self, w: f32) -> f32 {
        w.max(0.5 * self.v)
    }

    /// A post-and-rail fence on the lot line, with a gate gap toward the street at `gate`.
    fn fence(&self, gate: f32) -> bool {
        let Shape { yf, ys, .. } = self.sh;
        let (f, s) = (self.f, self.s);
        let edge = (yf - f.abs()).min(ys - s.abs());
        if edge >= self.thick || self.y >= 1.0_f32.max(self.v) {
            return false;
        }
        if f > 0.0 && (s - gate).abs() < 1.0_f32.max(self.v) {
            return false;
        }
        let run = if yf - f.abs() < ys - s.abs() { s + f.signum() * 50.0 } else { f + s.signum() * 150.0 };
        value_noise2(run / 2.4, 0.5, self.lot.seed ^ 23) > 0.15 + 0.6 * self.lot.ruin
    }

    /// Distance in from the building's outer walls.
    fn from_wall(&self) -> f32 {
        (self.sh.hf - self.f.abs()).min(self.sh.hs - self.s.abs())
    }

    /// Position along the building perimeter and which wall it is: 0 front, 1 back, 2 and 3 the ends.
    fn perimeter(&self) -> (f32, u8) {
        let Shape { hf, hs, .. } = self.sh;
        if hf - self.f.abs() < hs - self.s.abs() {
            (self.s, if self.f > 0.0 { 0 } else { 1 })
        } else {
            (self.f, if self.s > 0.0 { 2 } else { 3 })
        }
    }

    /// Whether an outer wall reaching `top` when whole has broken away at this voxel.
    fn broken(&self, top: f32) -> bool {
        let (along, face) = self.perimeter();
        let bite = value_noise2((along + f32::from(face) * 37.0) / 3.4, 0.5, self.lot.seed ^ 11);
        self.y >= top * (1.0 - self.lot.ruin * (0.25 + 0.75 * bite)).max(0.18)
    }

    /// Solid wall, mantled with ivy on its outer layer once the house has stood empty a while.
    fn masonry(&self) -> Option<B> {
        let (along, face) = self.perimeter();
        let ivy = value_noise2((along + f32::from(face) * 37.0) / 2.2, self.y / 3.0, self.lot.seed ^ 16);
        let outer = self.v < 0.5 && self.from_wall() < self.v;
        let climbs = outer && self.lot.ruin > 0.3 && ivy > 1.1 - self.lot.ruin && self.y < 4.0 * ivy;
        Some(if climbs { B::Leaves } else { self.lot.wall })
    }

    /// Masonry fallen along the walls inside, thicker with ruin.
    fn debris(&self, salt: u32) -> bool {
        self.y < self.v && self.from_wall() < self.thick + 1.6 && self.noise(salt, 3.0) > 0.64 - 0.2 * self.lot.ruin
    }

    /// A small tree: a trunk at (f, s) and a round crown, both clipped to the lot.
    fn tree(&self, f: f32, s: f32, crown: f32, r: f32) -> Option<B> {
        let d = Vec2::new(self.f - f, self.s - s).length();
        let r = r + 0.3 * self.roll(26);
        if d <= self.slack(0.25) && self.y < crown {
            return Some(B::Log);
        }
        let lobe = 0.25 * self.noise(27, 1.2);
        (Vec2::new(d, (self.y - crown) * 1.3).length() < r + lobe).then_some(B::Leaves)
    }

    fn home(&self) -> Option<B> {
        let &Self { lot, f, s, u, y, v, thick, .. } = self;
        let Shape { hf, hs, side, .. } = self.sh;
        let open = Some(B::Air);
        let door_s = self.sh.door_s();
        if f.abs() > hf || s.abs() > hs {
            return self.yard(door_s);
        }
        let from_wall = self.from_wall();
        let cellar = has_cellar(lot);
        let (cf, cu, cp) = self.sh.cellar(thick);
        let in_cellar = cellar && f.abs() < cf && (cu..cp).contains(&u);
        // The hatch to the cellar, by the back wall next to the partition; its ladder runs up the back.
        let hatch = in_cellar && (-1.4..-0.4).contains(&u) && (-cf + thick..-cf + thick + 1.0).contains(&f);
        if y < -v {
            if !in_cellar || y < -CELLAR - v {
                return self.raise.then_some(B::Cobblestone);
            }
            if y < -CELLAR || f.abs() > cf - thick || u < cu + thick || u > cp - thick {
                return Some(if y >= -CELLAR && self.noise(17, 1.8) > 0.8 { B::Dirt } else { B::Cobblestone });
            }
            return self.cellar_room(cf, cu, cp);
        }
        if y < 0.0 {
            if hatch {
                return Some(if f < -cf + thick + v { B::Ladder } else { B::Air });
            }
            return Some(if from_wall < thick {
                B::Cobblestone
            } else if self.noise(24, 2.5) > 0.1 + 0.5 * lot.ruin {
                B::Planks
            } else {
                B::Gravel
            });
        }
        let two_storey = lot.height > 6.35;
        let eave = if two_storey { lot.height - thick } else { STOREY };
        // Underside of the roof: flat on a two-storey house, a gable with its ridge along the street otherwise.
        let roof_y = if two_storey { eave } else { eave + PITCH * (hf - f.abs()) };
        // The chimney stands on the back wall of the living room and outlasts the house.
        let stack = side * hs * 0.5;
        if (s - stack).abs() <= self.slack(0.5) && f < -hf + 1.0_f32.max(v) {
            let top = (eave + if two_storey { thick + 0.8 } else { PITCH * hf + thick + 0.7 }).min(MAX_HEIGHT);
            if y < top {
                let hearth = v < 0.6 && y < 1.0 && (s - stack).abs() < 0.3 && f > -hf + thick;
                return if hearth { open } else { Some(B::WeatheredBricks) };
            }
        }
        // Long-empty houses have a tree in the bedroom where the roof fell in.
        let wild = lot.ruin > 0.7 && self.roll(25) < 0.5;
        if wild && from_wall >= thick && let Some(b) = self.tree(0.0, -side * hs * 0.5, (roof_y - 0.6).min(4.4), 1.3) {
            return Some(b);
        }
        if y >= roof_y + thick {
            return self.cut;
        }
        let cover = self.noise(12, 3.0) + 0.25 * (1.0 - from_wall / hf);
        if y >= roof_y {
            let whole = lot.ruin < 0.75 && cover > 0.3 + 0.6 * lot.ruin;
            return if whole { Some(if two_storey { B::Planks } else { B::RoofTiles }) } else { open };
        }
        if from_wall < thick {
            if self.broken(roof_y) {
                return open;
            }
            let (along, face) = self.perimeter();
            if face == 0 && (s - door_s).abs() < self.slack(0.6) && y < 2.2 {
                return open;
            }
            let bay = along.rem_euclid(3.2);
            if y < eave && (1.0..2.2).contains(&y.rem_euclid(STOREY)) && (1.0..2.2).contains(&bay) {
                // A few panes survive, mostly near the deck.
                let pane = value_noise2((along + f32::from(face) * 37.0) / 1.3, y / 1.3, lot.seed ^ 12);
                return if pane > 0.45 + 0.5 * lot.ruin { Some(B::WindowGlass) } else { open };
            }
            return self.masonry();
        }
        if two_storey {
            // A stair climbs along the front wall of the bedroom to the upper floor.
            let stair = f > hf - thick - 1.1 && (0.8..4.0).contains(&u);
            if stair && y < STOREY {
                return if y < (u - 0.8) / 3.2 * STOREY { Some(B::Planks) } else { open };
            }
            if (STOREY - thick..STOREY).contains(&y) {
                return if cover > 0.2 + 0.5 * lot.ruin { Some(B::Planks) } else { open };
            }
        }
        let ceiling = if two_storey { STOREY - thick } else { eave };
        if y >= ceiling {
            return open;
        }
        // The partition between living room and bedroom, with a doorway mid-house.
        if (u - 0.3).abs() < 0.5 * thick && !(f.abs() < self.slack(0.6) && y < 2.2) {
            let board = value_noise2(f / 2.0, y / 2.0, lot.seed ^ 14);
            return if board > 0.55 * lot.ruin { Some(B::Planks) } else { open };
        }
        if let Some(b) = self.furniture() {
            return Some(b);
        }
        if self.debris(13) {
            return Some(B::Gravel);
        }
        if y < v && lot.ruin > 0.4 && !two_storey && self.noise(15, 1.5) > 0.74 {
            return Some(B::RoofTiles);
        }
        open
    }

    /// Fittings that still stand where the family left them; the bench and the books still work.
    fn furniture(&self) -> Option<B> {
        let &Self { lot, f, u, y, v, thick, .. } = self;
        let Shape { hf, hs, .. } = self.sh;
        if lot.ruin >= 0.85 {
            return None;
        }
        let low = y < v.max(0.6);
        let back = -hf + thick + 0.5;
        let end = hs - thick - 0.5;
        // Bedroom: the bed against the back wall, a bookcase in front of it on the end wall.
        if low && near(f, back, 0.5) && near(u, end, 0.5) {
            return Some(B::Bed);
        }
        if y < 1.8 && near(f, back + 1.5, 0.5) && near(u, end, 0.5) && self.roll(28) < 0.7 {
            return Some(B::Bookcase);
        }
        // Living room: a counter along the end wall, its first metre a workbench.
        let run = (-hf + thick + 1.6..(-hf + thick + 3.6).min(hf - thick - 1.0)).contains(&f);
        if low && run && near(-u, end, 0.5) {
            return Some(if f < -hf + thick + 2.6 && self.roll(29) < 0.6 { B::Workbench } else { B::Planks });
        }
        None
    }

    /// Below the living room: crates of what the household put by, and its ladder.
    fn cellar_room(&self, cf: f32, cu: f32, cp: f32) -> Option<B> {
        let &Self { f, u, y, v, thick, .. } = self;
        if (-1.4..-0.4).contains(&u) && f < -cf + thick + v {
            return Some(B::Ladder);
        }
        let crates = near(f, cf - thick - 0.5, 0.5) && near(u, cp - thick - 0.5, 0.5) && y < -CELLAR + 1.0 + self.roll(30);
        if crates {
            return Some(B::SalvageCrate);
        }
        // Root-store shelving down the long wall.
        if near(u, cu + thick + 0.3, 0.3) && (-cf + thick + 1.2..cf - thick - 1.2).contains(&f) && (y + CELLAR).rem_euclid(0.8) < v {
            return Some(B::Planks);
        }
        Some(B::Air)
    }

    /// The yard: turf, a worn path from the gate to the door, the fence, and what grew or was stacked there.
    fn yard(&self, door_s: f32) -> Option<B> {
        let &Self { f, s, y, v, .. } = self;
        let Shape { yf, hf, hs, side, .. } = self.sh;
        if y < -v {
            return self.raise.then_some(B::Dirt);
        }
        let path = f > hf && (s - door_s).abs() < self.slack(0.7);
        if y < 0.0 {
            return Some(if path && self.noise(21, 2.0) > 0.3 {
                B::Gravel
            } else if self.noise(22, 3.0) > 0.7 {
                B::GroveMoss
            } else {
                B::Grass
            });
        }
        if self.fence(door_s) {
            return Some(B::TimberPost);
        }
        let mid = 0.5 * (hf + yf);
        // Berry bushes under the front windows, across the path from the door.
        if f > hf && near(f, mid, 0.5) && near(s, -door_s, 0.9) && y < 1.0 && self.roll(31) < 0.6 {
            return Some(B::BerryBush);
        }
        // A woodpile against the back wall by the chimney, and a tree at the far end of the garden.
        if f < -hf {
            if near(f, -hf - 0.5, 0.5) && near(s, side * hs * 0.5, 0.8) && y < 0.4 + 0.6 * self.roll(32) {
                return Some(B::Log);
            }
            if self.roll(33) < 0.55 && let Some(b) = self.tree(-mid, -side * hs * 0.55, 2.6, 0.9) {
                return Some(b);
            }
        }
        self.cut
    }

    fn shop(&self) -> Option<B> {
        let &Self { lot, f, s, y, v, thick, .. } = self;
        let open = Some(B::Air);
        let Shape { hf, hs, side, .. } = self.sh;
        let from_wall = self.from_wall();
        if y < -v {
            return self.raise.then_some(B::Concrete);
        }
        if y < 0.0 {
            return Some(if from_wall >= thick && self.noise(31, 2.5) > 0.3 + 0.4 * lot.ruin { B::GlazedTiles } else { B::Concrete });
        }
        if y >= lot.height {
            return self.cut;
        }
        let roof_y = lot.height - thick;
        if y >= roof_y {
            let cover = self.noise(32, 3.0) + 0.25 * (1.0 - from_wall / hf);
            return if lot.ruin < 0.8 && cover > 0.2 + 0.6 * lot.ruin { Some(B::Concrete) } else { open };
        }
        if from_wall < thick {
            if self.broken(roof_y) {
                return open;
            }
            if self.perimeter().1 == 0 && s.abs() < hs * 0.62 {
                // The shopfront: a doorway between two display windows under a painted fascia.
                if y >= 2.6 {
                    return Some(if value_noise2(s / 1.7, y, lot.seed ^ 33) > 0.35 { B::HazardPaint } else { lot.wall });
                }
                if s.abs() < self.slack(0.8) {
                    return open;
                }
                if v < 0.6 && y < 0.6 {
                    return Some(lot.wall);
                }
                let pane = value_noise2(s / 1.3, y / 1.3, lot.seed ^ 34);
                return if pane > 0.5 + 0.5 * lot.ruin { Some(B::WindowGlass) } else { open };
            }
            return self.masonry();
        }
        // The storeroom wall, with its doorway on the far side from the stash.
        let store = -hf + thick + 2.0 + 0.5 * thick;
        let along = s * side;
        if (f - store).abs() < 0.5 * thick {
            let doorway = (along - 1.6).abs() < self.slack(0.6) && y < 2.2;
            return if doorway { open } else { Some(B::SteelPlate) };
        }
        if f < store {
            // Unopened stock stacked past the doorway.
            let stock = along > 2.8 && along < hs - thick && y < 1.0 + self.noise(37, 1.1);
            if stock && lot.ruin < 0.8 {
                return Some(B::SalvageCrate);
            }
        } else {
            // Shelving in rows running back from the window, and a counter by the door.
            let rack = (s.rem_euclid(2.6) - 1.3).abs() < 0.5 * thick && s.abs() < hs - thick - 0.8
                && f > store + 0.5 * thick + 1.2 && f < hf - thick - 3.0 && y < 1.8;
            if rack {
                let shelf = value_noise2(f / 1.6, s, lot.seed ^ 35);
                return if shelf > 0.1 + 0.5 * lot.ruin { Some(B::RustedSteel) } else { open };
            }
            let till = near(f, hf - thick - 1.9, 0.5) && (1.4..hs - thick - 0.4).contains(&-along);
            if till && y < v.max(0.9) {
                return Some(B::Planks);
            }
        }
        if self.debris(36) {
            return Some(B::Gravel);
        }
        open
    }

    fn garden(&self) -> Option<B> {
        let &Self { lot, f, s, y, v, thick, .. } = self;
        let Shape { yf, ys, .. } = self.sh;
        if y < -v {
            return self.raise.then_some(B::Dirt);
        }
        // Beds run back from the gate, each row its own crop; some have gone to grass.
        let row = (s / 2.0).floor();
        let bed = (yf - f.abs()).min(ys - s.abs()) > thick + 0.5 && s.rem_euclid(2.0) < 1.0 && self.noise(41, 4.0) < 0.72;
        if y < 0.0 {
            return Some(if bed { B::Dirt } else { B::Grass });
        }
        if self.fence(0.0) {
            return Some(B::TimberPost);
        }
        if bed && y < v && self.noise(42, 1.4) > 0.58 {
            let pick = roll(lot.seed ^ row as i32 as u32, 21, 957);
            return Some(CROPS[((pick * CROPS.len() as f32) as usize).min(CROPS.len() - 1)]);
        }
        // A scarecrow on the middle path still keeps watch.
        if v < 0.5 && lot.ruin < 0.7 && near(f, 0.0, 0.13) && near(s, 1.5, 0.13) && y < 1.9 {
            return Some(B::TimberPost);
        }
        if v < 0.5 && lot.ruin < 0.7 && near(f, 0.0, 0.13) && near(s, 1.5, 0.6) && (1.3..1.5).contains(&y) {
            return Some(B::TimberPost);
        }
        self.cut
    }
}
