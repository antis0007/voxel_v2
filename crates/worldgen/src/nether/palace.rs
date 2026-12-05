//! Seeded infernal palaces: three receding orders over an arcaded embankment.
//! The reference is a compositional language, not a copy of a named building.
use super::*;
use crate::romantic::{self, INFERNAL as A};
use glam::{Vec2, Vec3};
use std::cell::RefCell;

const CELL: f32 = 448.0;
const REACH: f32 = 224.0;

#[derive(Clone, Copy)]
struct Site {
    centre: Vec2,
    base: f32,
    turn: bool,
    seed: u32,
    /// Seeded plan: no two palaces share proportions or routes.
    half: f32,
    keep_x: f32,
    three_tiers: bool,
    /// Centre of the collapsed colonnade bays (a climbable breach), if any.
    breach: Option<f32>,
    /// Share of undercroft bays holding sunken furnace pools.
    pools: f32,
}

fn site(cfg: &WorldSampleConfig, ix: i32, iz: i32) -> Option<Site> {
    thread_local! {
        static SITES: RefCell<(Option<WorldSampleConfig>, Vec<(i32,i32,Option<Site>)>)> = const { RefCell::new((None,Vec::new())) };
    }
    SITES.with_borrow_mut(|cache| {
        if cache.0 != Some(*cfg) {
            cache.0 = Some(*cfg);
            cache.1.clear();
        }
        if let Some((_, _, s)) = cache.1.iter().find(|(x, z, _)| *x == ix && *z == iz) {
            return *s;
        }
        let s = site_uncached(cfg, ix, iz);
        if cache.1.len() == 32 {
            cache.1.remove(0);
        }
        cache.1.push((ix, iz, s));
        s
    })
}

fn site_uncached(cfg: &WorldSampleConfig, ix: i32, iz: i32) -> Option<Site> {
    let h = |salt| hash3(ix, salt, iz, cfg.seed ^ 0x5041_4c41);
    if (ix != 0 || iz != 0) && h(0) < 0.42 {
        return None;
    }
    let centre = Vec2::new(
        ix as f32 * CELL + (h(1) - 0.5) * 55.0,
        iz as f32 * CELL + 162.0 + (h(2) - 0.5) * 35.0,
    );
    // Sample the unmodified ground, not a column including this palace.
    let p = (centre / cfg.voxel_meters()).floor().as_ivec2();
    let ground = hell_column(cfg, p.x, p.y);
    let base = ((ground.height as f32 + 1.0) * cfg.voxel_meters())
        .max(14.0)
        .ceil()
        + 8.0;
    Some(Site {
        centre,
        base,
        turn: ix != 0 && h(3) > 0.5,
        seed: cfg.seed ^ h(4).to_bits(),
        half: (126.0 + h(5) * 40.0).floor(),
        keep_x: if h(6) < 0.5 { -118.0 } else { 118.0 },
        three_tiers: h(7) > 0.3,
        // Breaches fall on whole bays on the side away from the keep.
        breach: (h(8) > 0.25).then(|| {
            let side = if h(6) < 0.5 { 1.0 } else { -1.0 };
            side * (28.0 + (h(9) * 7.0).floor() * 8.0)
        }),
        pools: 0.18 + h(10) * 0.3,
    })
}

/// Review aid: the origin palace's centre (metres), podium height, facade
/// half-length, keep side and tier count, for capture poses and plan dumps.
pub fn origin_plan(cfg: &WorldSampleConfig) -> Option<(Vec2, f32, f32, f32, bool, bool)> {
    if cfg.generator_version != engine_voxel::ROMANTIC_REALMS_GENERATOR {
        return None;
    }
    site(cfg, 0, 0).map(|s| (s.centre, s.base, s.half, s.keep_x, s.three_tiers, s.breach.is_some()))
}

fn local(s: Site, x: f32, z: f32) -> Vec2 {
    let p = Vec2::new(x, z) - s.centre;
    if s.turn { Vec2::new(p.y, -p.x) } else { p }
}

struct Column {
    site: Option<Site>,
    flat: Vec2,
    outcrop: f32,
}
impl Column {
    fn new(cfg: &WorldSampleConfig, x: f32, z: f32) -> Self {
        let ix = (x / CELL).round() as i32;
        let iz = ((z - 162.0) / CELL).round() as i32;
        let s = site(cfg, ix, iz).filter(|s| {
            let p = local(*s, x, z);
            p.x.abs() < REACH && p.y.abs() < REACH
        });
        let flat = s.map_or(Vec2::ZERO, |s| local(s, x, z));
        // Low, eroded rock wings anchor the palace to its lava basin. Prepare
        // their relief once per XZ column, never once per sampled voxel.
        let outcrop = s.map_or(-28.0, |s| {
            let a = 1.0 - ((flat.x + 190.0) / 30.0).powi(2) - ((flat.y + 10.0) / 70.0).powi(2);
            let b = 1.0 - ((flat.x - 192.0) / 28.0).powi(2) - ((flat.y - 5.0) / 78.0).powi(2);
            let shape = a.max(b).max(0.0);
            if shape == 0.0 {
                return -28.0;
            }
            let erosion = value_noise2(x / 12.0, z / 12.0, s.seed ^ 0x4352_4147);
            ((-19.0 + shape.powf(0.7) * (39.0 + erosion * 14.0)) / 2.0).floor() * 2.0
        });
        Self {
            site: s,
            flat,
            outcrop,
        }
    }

    fn block(&self, y: f32) -> Option<BlockId> {
        let s = self.site?;
        let p = Vec3::new(self.flat.x, y - s.base, self.flat.y);
        let half = s.half;
        // Each palace has a volcanic amphitheatre, not an island ceiling
        // intersecting its roofs. The ellipse opens towards the approach and
        // leaves strata framing its flanks; most Hell terrain is untouched.
        let clearing = (p.x / 210.0).powi(2) + ((p.z + 45.0) / 170.0).powi(2);
        let open_vista = clearing < 1.0 && p.y > -6.0 + 12.0 * clearing && p.y < 430.0;
        if p.y < -28.0 {
            return None;
        }
        // A lava lake lies before the quay. Its light falls upward across the
        // whole facade; only the arcaded causeway crosses it.
        let causeway = p.x.abs() < 8.0 && (-150.0..-84.0).contains(&p.z);
        if clearing < 0.95 && p.z < -86.0 && !causeway && p.y < -6.0 + 12.0 * clearing {
            if p.y < -22.0 {
                return Some(BlockId::Basalt);
            }
            if p.y < -14.0 {
                return Some(BlockId::Lava);
            }
            return Some(BlockId::Air);
        }
        if p.y > PALACE_TOP {
            return open_vista.then_some(BlockId::Air);
        }
        // The immense base grows out of a battered escarpment. A stair is
        // centred on the front; landings have full headroom at every tier.
        if p.x.abs() < 9.0 && (-88.0..-56.0).contains(&p.z) {
            let top = (p.z + 88.0).floor() * 0.25 - 8.0;
            if p.y < top && p.y > -22.0 {
                return Some(A.stone);
            }
            if (top..top + 6.0).contains(&p.y) {
                return Some(BlockId::Air);
            }
        }
        // A balustrade runs the full podium edge, broken only by the stair,
        // with a fire bowl on every eighth baluster: the long line of flame
        // that reads the palace's length from across the lake.
        if (-60.0..-58.0).contains(&p.z) && p.x.abs() < half + 2.0 && p.x.abs() > 9.5
            && (0.0..5.0).contains(&p.y)
            && !in_breach(s, p.x, 6.0)
        {
            let bay = (p.x + 4.0).rem_euclid(8.0) - 4.0;
            let across = (p.z + 59.0).abs();
            if bay.abs() < 1.6 && across < 1.0 {
                // Pedestal, spreading gilded bowl, flame.
                return Some(if p.y < 2.6 {
                    if bay.abs() < 0.9 { A.shaft } else { BlockId::Air }
                } else if p.y < 3.6 {
                    A.trim
                } else if bay.abs() < 0.9 && across < 0.6 {
                    BlockId::Fire
                } else {
                    BlockId::Air
                });
            }
            if p.y < 0.4 || (1.0..1.4).contains(&p.y) {
                return Some(A.stone);
            }
            if p.y < 1.0 {
                let baluster = (p.x * 2.0).rem_euclid(2.0) < 0.9 && across < 0.5;
                return Some(if baluster { A.shaft } else { BlockId::Air });
            }
        }
        // Rubble from the fallen bays spills across the terrace: a ramp of
        // broken drums that is also the climb into the upper gallery.
        if let Some(b) = rubble(s, p) {
            return Some(b);
        }
        if p.x.abs() < half + 4.0 && (-60.0..56.0).contains(&p.z) && p.y < 0.0 {
            if let Some(b) = undercroft(s, p) {
                return Some(b);
            }
        }
        if let Some(b) = keep(s, p) {
            return Some(b);
        }
        // Hollow belvederes break the long horizontal orders; each crown
        // holds a cache for whoever climbs the galleries to reach it.
        let upper = if s.three_tiers { 31.0 } else { 0.0 };
        for (tx, tz, base, height) in [
            (-s.keep_x.signum() * (half - 10.0), -42.0, 0.0, 58.0),
            (-s.keep_x.signum() * 70.0, 30.0, 31.0, 50.0),
            (s.keep_x.signum() * 40.0, 30.0, upper, 44.0 + 31.0 - upper),
        ] {
            let q = p - Vec3::new(tx, base, tz);
            let r = q.x.abs().max(q.z.abs());
            if r > 8.0 || q.y < 0.0 || q.y > height + 12.0 {
                continue;
            }
            let corner = q.x.abs() > 5.0 && q.z.abs() > 5.0;
            if q.y < height {
                // A tight helical stair (6 m a turn) round a newel climbs to
                // a top floor holding the cache.
                let ring = q.x.hypot(q.z);
                if r < 5.8 {
                    if ring < 1.2 {
                        return Some(A.stone);
                    }
                    let turn = (q.z.atan2(q.x) / std::f32::consts::TAU).rem_euclid(1.0) * 6.0;
                    if ring < 5.6 && q.y < height - 3.0 && (q.y - turn).rem_euclid(6.0) < 1.0 {
                        return Some(A.shaft);
                    }
                    if (height - 3.0..height - 2.0).contains(&q.y) && !(ring < 5.6 && q.z.atan2(q.x) > 2.0) {
                        return Some(A.floor);
                    }
                    if (height - 2.0..height - 1.0).contains(&q.y) && q.x.abs() < 0.5 && (q.z - 3.5).abs() < 0.5 {
                        return Some(BlockId::SurveyCache);
                    }
                }
                if q.y.rem_euclid(12.0) < 1.5 && r >= 5.8 {
                    return Some(A.trim);
                }
                let window = q.y.rem_euclid(12.0) > 4.0 && (q.x.abs() < 2.0 || q.z.abs() < 2.0);
                let door = q.y < 5.0 && q.x.abs() < 1.5;
                return Some(if r < 5.8 || window || door {
                    BlockId::Air
                } else if corner {
                    A.shaft
                } else {
                    A.stone
                });
            }
            let cap = 8.0 * (1.0 - (q.y - height) / 12.0).sqrt();
            if q.x.hypot(q.z) < cap {
                return Some(if q.y.rem_euclid(3.0) < 1.0 {
                    A.trim
                } else {
                    A.stone
                });
            }
        }
        // The council atrium: a round well cut through every upper floor
        // under the dome, so each gallery looks down on the hall (prospect)
        // and the dome is visible from the hall floor (landmark).
        let well = p.x.hypot(p.z - 25.0);
        let dome_y = if s.three_tiers { 80.0 } else { 53.0 };
        // Receding orders. The first is a colossal colonnade under a full
        // entablature (architrave, gilded frieze, dentilled cornice); the
        // upper ones are walkable arcaded galleries.
        let tiers: &[(f32, f32, f32, f32, f32)] = if s.three_tiers {
            &[(0.0, -56.0, 52.0, 0.0, 26.0), (112.0, -22.0, 48.0, 31.0, 20.0), (66.0, 8.0, 42.0, 56.0, 22.0)]
        } else {
            &[(0.0, -56.0, 52.0, 0.0, 26.0), (92.0, -22.0, 48.0, 31.0, 20.0)]
        };
        for (tier, &(tier_half, front, back, floor, height)) in tiers.iter().enumerate() {
            let th = if tier == 0 { half } else { tier_half.min(half - 20.0) };
            let q = Vec3::new(p.x, p.y - floor, p.z);
            if q.x.abs() > th + 2.5 || q.z < front - 2.5 || q.z > back + 2.5 {
                continue;
            }
            let entablature = if tier == 0 { 6.0 } else { 0.0 };
            let top = height + entablature;
            let breached = tier == 0 && in_breach(s, q.x, 0.0);
            // Slabs of this order: its floor and its roof.
            let slab = (-2.0..0.0).contains(&q.y) || (top..top + 2.0).contains(&q.y);
            if slab && well < 15.0 && (tier > 0 || q.y >= 0.0) {
                return Some(BlockId::Air);
            }
            if slab && well < 16.0 {
                return Some(A.trim);
            }
            // A gilded railing guards each gallery edge of the well.
            if well < 16.0 && (0.0..1.2).contains(&q.y) && tier > 0 {
                return Some(if (q.x.atan2(q.z - 25.0) * 24.0).rem_euclid(1.0) < 0.4 || q.y > 0.9 {
                    A.trim
                } else {
                    BlockId::Air
                });
            }
            if (-2.0..0.0).contains(&q.y) {
                return Some(A.floor);
            }
            if !(0.0..top + 4.0).contains(&q.y) {
                continue;
            }
            // A breach brings the roof down over the fallen bays.
            if breached && (top..top + 2.0).contains(&q.y) && q.z < front + 14.0 {
                return Some(BlockId::Air);
            }
            // Alternating flights climb the setback at the flanks, leaving the
            // central procession and every opening free.
            let stair_x = th - 7.0;
            if (q.x.abs() - stair_x).abs() < 3.2 && q.z > front + 8.0 && q.z < front + 50.0 {
                let tread = ((q.z - front - 8.0) * (top + 2.0) / 42.0 / 0.25).floor() * 0.25;
                if q.y < tread && q.y > tread - 2.0 {
                    return Some(A.shaft);
                }
                if q.y >= tread && q.y < tread + 5.0 {
                    return Some(BlockId::Air);
                }
            }
            if (top..top + 2.0).contains(&q.y) && (q.x.abs() - stair_x).abs() < 3.2
                && q.z > front + 36.0 && q.z < front + 50.0
            {
                return Some(BlockId::Air);
            }
            if tier == 0 {
                if let Some(b) = colonnade(Vec3::new(q.x, q.y, q.z - front), th, height, breached) {
                    return Some(b);
                }
            } else if let Some(b) =
                romantic::arcade(Vec3::new(q.x, q.y, q.z - front), th, height, 12.0, A)
            {
                return Some(b);
            }
            let middle = (front + back) * 0.5;
            if let Some(b) = romantic::arcade(
                Vec3::new(q.z - middle, q.y, q.x.abs() - th),
                (back - front) * 0.5,
                top,
                12.0,
                A,
            ) {
                return Some(b);
            }
            if q.z > back - 1.5 && q.y < top {
                let slit = (q.x + 6.0).rem_euclid(12.0) < 2.0 && (6.0..top - 3.0).contains(&q.y);
                return Some(if slit { BlockId::Air } else { A.stone });
            }
            if (top..top + 2.0).contains(&q.y) {
                return Some(A.floor);
            }
            if tier == 0 {
                // The cella wall behind the colonnade: tall round-headed
                // windows between pilasters; every fifth bay and the centre
                // open to the floor as doors into the council hall.
                if (q.z - front - 11.0).abs() < 1.2 && q.y < top && !breached {
                    let bay = (q.x + 4.0).rem_euclid(8.0) - 4.0;
                    let index = ((q.x + 4.0) / 8.0).floor() as i32;
                    let door = index.rem_euclid(5) == 0 || index == 0;
                    let sill = if door { 0.0 } else { 4.0 };
                    let opening = bay.abs() < 1.6 && q.y > sill
                        && (q.y < 15.0 || (bay / 1.6).powi(2) + ((q.y - 15.0) / 1.6).powi(2) < 1.0);
                    return Some(if opening { BlockId::Air } else if bay.abs() > 3.2 { A.shaft } else { A.stone });
                }
                if let Some(b) = council_hall(p) {
                    return Some(b);
                }
            } else if q.z < front + 9.0 {
                // A second column order behind each upper facade makes deep shadow bays.
                let bx = (q.x + 6.0).rem_euclid(12.0) - 6.0;
                if let Some(b) =
                    romantic::column(Vec3::new(bx, q.y, q.z - front - 6.0), height, 1.05, A)
                {
                    return Some(b);
                }
            }
            if q.y < top {
                return Some(BlockId::Air);
            }
        }
        let dome = Vec3::new(p.x, p.y - dome_y - 6.0, p.z - 25.0);
        let r = dome.x.hypot(dome.z);
        if r < 25.0 && (-6.0..30.0).contains(&dome.y) {
            // A drum of engaged columns lifts the dome clear of the top order.
            if dome.y < 0.0 {
                if r > 21.0 && r < 24.0 {
                    let a = dome.z.atan2(dome.x) * 24.0 / std::f32::consts::TAU;
                    return Some(if a.rem_euclid(1.0) < 0.35 { A.shaft } else { A.stone });
                }
                return (r <= 21.0).then_some(BlockId::Air);
            }
            let shell = (r / 23.0).powi(2) + (dome.y / 26.0).powi(2);
            // An open oculus at the crown keeps the well readable from below.
            if r < 3.5 && shell < 1.0 {
                return Some(BlockId::Air);
            }
            if shell < 1.0 && shell > 0.80 {
                let rib = (dome.z.atan2(dome.x) * 12.0).sin().abs() < 0.18;
                return Some(if rib || dome.y < 2.0 { A.trim } else { A.stone });
            }
            if shell <= 0.80 {
                return Some(BlockId::Air);
            }
            if r < 5.0 && r > 3.5 && dome.y < 28.0 && dome.y > 24.0 {
                return Some(if dome.y > 27.0 { A.trim } else { A.shaft });
            }
        }
        // The lower procession has a real arcaded quay. Its central causeway
        // meets the existing staircase; the outer lamps are rooted in masonry.
        if p.x.abs() < half + 4.0 && (-84.0..-60.0).contains(&p.z) && p.y < -8.0 {
            if p.y >= -10.0 {
                return Some(A.floor);
            }
            if p.z < -80.0 && p.y > -24.0 {
                if let Some(b) = romantic::arcade(
                    Vec3::new(p.x, p.y + 24.0, p.z + 82.0),
                    half + 4.0,
                    12.0,
                    16.0,
                    A,
                ) {
                    return Some(b);
                }
            }
            if p.y < -23.0 || p.x.abs() > half || p.z > -64.0 {
                return Some(A.stone);
            }
            return Some(BlockId::Air);
        }
        if causeway && (-24.0..-8.0).contains(&p.y) {
            let arch = (p.z + 6.0).rem_euclid(16.0) - 8.0;
            let opening = (arch / 5.0).powi(2) + ((p.y + 18.0).max(0.0) / 6.0).powi(2);
            if p.y > -10.0 {
                return Some(A.floor);
            }
            return Some(if opening < 1.0 { BlockId::Air } else { A.stone });
        }
        // Processional lamps and broken obelisks establish human scale.
        if (-83.0..-65.0).contains(&p.z) && p.x.abs() < half + 1.0 && p.x.abs() > 12.0 {
            let bx = (p.x + 8.0).rem_euclid(16.0) - 8.0;
            let bz = p.z + 74.0;
            let h = 5.0 + hash3((p.x / 16.0).floor() as i32, 0, 0, s.seed) * 3.0;
            if bx.abs() < 1.2 && bz.abs() < 1.2 && (-8.0..h).contains(&p.y) {
                return Some(A.shaft);
            }
            if bx.abs() < 0.6 && bz.abs() < 0.6 && (h..h + 1.0).contains(&p.y) {
                return Some(BlockId::Torch);
            }
        }
        if p.y < self.outcrop && p.y > -28.0 {
            let bed = (p.y + p.x * 0.09 - p.z * 0.05).rem_euclid(7.0);
            return Some(if self.outcrop - p.y < 1.0 && self.outcrop > 2.0 {
                BlockId::Ash
            } else if bed < 1.2 {
                BlockId::Hellstone
            } else {
                BlockId::Basalt
            });
        }
        open_vista.then_some(BlockId::Air)
    }
}

const KEEP_HEIGHT: f32 = 112.0;
/// Highest palace voxel above the podium floor (keep battlements).
const PALACE_TOP: f32 = KEEP_HEIGHT + 6.0;
/// Width of a collapsed breach, in colonnade bays of 8 m.
const BREACH_BAYS: f32 = 3.0;

/// Whether facade x lies in the seeded breach (widened by `margin`).
fn in_breach(s: Site, x: f32, margin: f32) -> bool {
    s.breach.is_some_and(|b| (x - b).abs() < BREACH_BAYS * 4.0 + margin)
}

/// Broken drums and entablature blocks below a breach. Heights fall off
/// with distance, forming a scramble from the terrace to the gallery roof.
fn rubble(s: Site, p: Vec3) -> Option<BlockId> {
    let b = s.breach?;
    let d = Vec2::new((p.x - b) / (BREACH_BAYS * 4.0 + 6.0), (p.z + 46.0) / 16.0).length();
    if d > 1.0 || p.y < 0.0 || p.z < -57.5 {
        return None;
    }
    let cell = hash3(p.x.floor() as i32 >> 1, 17, p.z.floor() as i32 >> 1, s.seed);
    let height = (1.0 - d).powf(0.7) * 30.0 * (0.55 + cell * 0.6);
    (p.y < height).then_some(if cell > 0.8 { A.trim } else if cell > 0.45 { A.shaft } else { A.stone })
}

/// The undercroft beneath the podium: an entry mezzanine inside the front
/// arcade, stairs down to a hypostyle of piers with sunken furnace pools
/// behind curbs, and a back stair rising into the council hall (the second
/// loop of the route). Corner bays hold salvage for the thorough.
fn undercroft(s: Site, p: Vec3) -> Option<BlockId> {
    let half = s.half;
    if p.y > -2.0 {
        // Podium floor, opened over the back stair.
        if p.x.abs() < 4.0 && (30.0..44.0).contains(&p.z) {
            return Some(BlockId::Air);
        }
        return Some(A.floor);
    }
    if p.z < -55.0 && p.y > -20.0 {
        return romantic::arcade(Vec3::new(p.x, p.y + 24.0, p.z + 58.0), half + 4.0, 24.0, 16.0, A);
    }
    // Back stair: from the hall floor down to the undercroft, 1 in 2.
    if p.x.abs() < 4.0 && (4.0..44.0).contains(&p.z) {
        let tread = ((p.z - 44.0) * 0.5 / 0.25).floor() * 0.25;
        if p.y < tread && p.y > tread - 2.0 {
            return Some(A.shaft);
        }
        if p.y >= tread && p.y < tread + 5.0 {
            return Some(BlockId::Air);
        }
    }
    if p.x.abs() > half - 4.0 || p.z > 48.0 || p.y < -21.0 {
        return Some(A.stone);
    }
    // Entry mezzanine just inside the arches, level with the quay deck,
    // with a stair down at every fourth bay.
    if (-55.0..-46.0).contains(&p.z) && (-10.0..-8.0).contains(&p.y) {
        let bay = (p.x + 32.0).rem_euclid(64.0) - 32.0;
        if bay.abs() < 3.0 && p.z > -50.0 {
            return Some(BlockId::Air);
        }
        return Some(A.floor);
    }
    {
        let bay = (p.x + 32.0).rem_euclid(64.0) - 32.0;
        if bay.abs() < 3.0 && (-50.0..-30.0).contains(&p.z) {
            let tread = ((-50.0 - p.z) * 0.6 - 8.0).max(-20.0);
            if p.y < tread && p.y > tread - 2.0 {
                return Some(A.shaft);
            }
        }
    }
    let pier = p.x.rem_euclid(18.0) < 3.0 && p.z.rem_euclid(18.0) < 3.0;
    if pier {
        return Some(A.stone);
    }
    let cx = (p.x / 18.0).floor() as i32;
    let cz = (p.z / 18.0).floor() as i32;
    let lx = p.x.rem_euclid(18.0);
    let lz = p.z.rem_euclid(18.0);
    let near_route = p.x.abs() < 8.0 || (p.x + 32.0).rem_euclid(64.0) < 8.0 || (p.x + 32.0).rem_euclid(64.0) > 56.0;
    let pool = !near_route && cz < 2 && hash3(cx, 29, cz, s.seed) < s.pools;
    if pool && (4.5..16.5).contains(&lx) && (4.5..16.5).contains(&lz) {
        let inner = (5.5..15.5).contains(&lx) && (5.5..15.5).contains(&lz);
        if p.y < -20.0 {
            return Some(if inner { BlockId::Lava } else { A.stone });
        }
        if p.y < -19.0 && !inner {
            return Some(A.trim);
        }
    }
    if p.y < -20.0 {
        return Some(if hash3(cx, 31, cz, s.seed) < 0.3 { BlockId::Ash } else { A.floor });
    }
    // Salvage in the four corner bays.
    let corner = p.x.abs() > half - 9.0 && (p.z.abs() - 40.0).abs() < 4.0;
    if corner && p.y < -19.0 && (p.x.abs() - (half - 6.0)).abs() < 0.5 && (p.z.abs() - 40.0).abs() < 0.5 {
        return Some(BlockId::SalvageCrate);
    }
    Some(BlockId::Air)
}

/// The council hall under the dome: a ring of giant columns, an inlaid
/// gilded floor and a reliquary dais at the centre of the route.
fn council_hall(p: Vec3) -> Option<BlockId> {
    let q = Vec2::new(p.x, p.z - 25.0);
    let r = q.length();
    if r > 22.0 {
        return None;
    }
    let a = q.y.atan2(q.x);
    // Twelve columns on the well's rim carry the galleries above.
    let k = (a * 12.0 / std::f32::consts::TAU).round() * std::f32::consts::TAU / 12.0;
    let c = q - Vec2::new(k.cos(), k.sin()) * 17.0;
    if let Some(b) = romantic::column(Vec3::new(c.x, p.y, c.y), 26.0, 1.2, A) {
        return Some(b);
    }
    // Stepped dais with the reliquary cache.
    if r < 6.0 && p.y < 1.5 - (r / 3.0).floor() * 0.5 {
        return Some(if r < 4.0 { A.trim } else { A.floor });
    }
    if r < 0.5 && (1.5..2.5).contains(&p.y) {
        return Some(BlockId::SurveyCache);
    }
    None
}

/// The great keep: off-centre mass with battlements, window bands and a
/// helical stair to a treasury and the best view over the lake.
fn keep(s: Site, p: Vec3) -> Option<BlockId> {
    let q = p - Vec3::new(s.keep_x, 0.0, 14.0);
    let r = q.x.abs().max(q.z.abs());
    if r >= 19.0 || !(0.0..KEEP_HEIGHT + 5.0).contains(&q.y) {
        return None;
    }
    if q.y >= KEEP_HEIGHT {
        // Battlements: merlons alternate with open crenels.
        let along = if q.x.abs() > q.z.abs() { q.z } else { q.x };
        return Some(if r > 16.5 && along.rem_euclid(4.0) < 2.0 { A.stone } else { BlockId::Air });
    }
    if q.y >= KEEP_HEIGHT - 3.0 && r < 18.5 {
        // Machicolated parapet corbelled out from the shaft; the roof
        // platform inside holds the treasury cache.
        if r < 16.5 && q.y >= KEEP_HEIGHT - 1.0 {
            return Some(if q.x.abs() < 0.5 && q.z.abs() < 0.5 { BlockId::SalvageCrate } else { BlockId::Air });
        }
        if r < 16.5 {
            let a = (q.z.atan2(q.x) / std::f32::consts::TAU).rem_euclid(1.0);
            let ring = q.x.hypot(q.z);
            return Some(if (9.0..13.0).contains(&ring) && a > 0.7 { BlockId::Air } else { A.floor });
        }
        return Some(if q.y < KEEP_HEIGHT - 2.0 { A.trim } else { A.stone });
    }
    if r > 16.5 {
        return None;
    }
    let storey = q.y.rem_euclid(22.0);
    let face = if q.x.abs() > q.z.abs() { q.z } else { q.x };
    let toward_palace = q.x * -s.keep_x.signum() > 0.0 && q.x.abs() > q.z.abs();
    // Doors: one at the terrace, one onto the second-order gallery.
    let door = (r > 13.0) && face.abs() < 2.0
        && ((q.z < 0.0 && q.z.abs() > q.x.abs() && q.y < 7.0)
            || (toward_palace && (31.0..37.0).contains(&q.y)));
    if r > 13.0 {
        if storey < 1.6 {
            return Some(A.trim);
        }
        let window = (6.0..16.0).contains(&storey) && (face + 4.5).rem_euclid(9.0) < 2.0;
        return Some(if window || door {
            BlockId::Air
        } else if r > 15.5 && (q.x.abs() - q.z.abs()).abs() < 1.5 {
            A.shaft
        } else {
            A.stone
        });
    }
    // Inside: a central newel, a helical stair (8 m a turn) in the ring
    // around it, and a landing slab at each storey band.
    let ring = q.x.hypot(q.z);
    if ring < 2.0 {
        return Some(A.stone);
    }
    let turn = (q.z.atan2(q.x) / std::f32::consts::TAU).rem_euclid(1.0) * 8.0;
    if (2.0..13.0).contains(&ring) && ring > 8.5 && (q.y - turn).rem_euclid(8.0) < 1.0 {
        return Some(A.shaft);
    }
    if storey < 1.0 && ring < 8.5 {
        return Some(A.floor);
    }
    let toward = q.x * -s.keep_x.signum() > 0.0 && q.x.abs() > q.z.abs();
    if toward && (30.0..31.0).contains(&q.y) {
        return Some(A.floor);
    }
    Some(BlockId::Air)
}

/// The colossal front order: columns on an 8 m rhythm carrying a full
/// entablature. X runs along the facade, Z through it (0 = column line).
/// Inside a breach the columns are snapped and the entablature has fallen.
fn colonnade(p: Vec3, half: f32, height: f32, breached: bool) -> Option<BlockId> {
    if p.x.abs() > half + 2.0 || !(-2.0..9.0).contains(&p.z) || !(0.0..height + 6.0).contains(&p.y) {
        return None;
    }
    if p.y >= height {
        if breached {
            return Some(BlockId::Air);
        }
        let e = p.y - height;
        // Cornice projects furthest, with dentils under its lip.
        if e >= 4.8 {
            return (p.z > -1.6).then_some(A.trim);
        }
        if e >= 4.0 {
            let dentil = (p.x * 2.0).rem_euclid(2.0) < 1.0;
            return (p.z > -1.0 || (p.z > -1.4 && dentil)).then_some(A.stone);
        }
        if p.z < -0.6 {
            return None;
        }
        // Frieze: gilded metopes between dark triglyphs, one pair per bay.
        if e >= 1.8 {
            let along = (p.x + 4.0).rem_euclid(4.0);
            return Some(if along < 1.0 {
                if (p.x * 3.0).rem_euclid(1.0) < 0.5 { A.stone } else { BlockId::Basalt }
            } else {
                A.trim
            });
        }
        // Architrave in two fasciae.
        return Some(if e < 0.9 && p.z < -0.3 { A.stone } else { A.shaft });
    }
    if p.z > 2.5 {
        return Some(BlockId::Air);
    }
    let bay = (p.x + 4.0).rem_euclid(8.0) - 4.0;
    let index = ((p.x + 4.0) / 8.0).floor() as i32;
    let h = if breached { height * (0.18 + 0.12 * (index.rem_euclid(3) as f32)) } else { height };
    romantic::column(Vec3::new(bay, p.y, p.z), h, 1.35, A).or(Some(BlockId::Air))
}

thread_local! { static LAST: RefCell<Option<(WorldSampleConfig,i32,i32,Column)>> = const { RefCell::new(None) }; }
pub(super) fn block(cfg: &WorldSampleConfig, p: IVec3) -> Option<BlockId> {
    if cfg.generator_version != engine_voxel::ROMANTIC_REALMS_GENERATOR {
        return None;
    }
    let vm = cfg.voxel_meters();
    LAST.with_borrow_mut(|last| {
        if last
            .as_ref()
            .is_none_or(|(c, x, z, _)| c != cfg || *x != p.x || *z != p.z)
        {
            *last = Some((
                *cfg,
                p.x,
                p.z,
                Column::new(cfg, (p.x as f32 + 0.5) * vm, (p.z as f32 + 0.5) * vm),
            ));
        }
        last.as_ref()
            .and_then(|(_, _, _, c)| c.block((p.y as f32 + 0.5) * vm))
    })
}

pub(super) fn bounds(cfg: &WorldSampleConfig, min: Vec2, max: Vec2) -> Option<(f32, f32)> {
    if cfg.generator_version != engine_voxel::ROMANTIC_REALMS_GENERATOR {
        return None;
    }
    let a = (min / CELL).floor().as_ivec2();
    let b = (max / CELL).ceil().as_ivec2();
    let mut bounds: Option<(f32, f32)> = None;
    for z in a.y - 1..=b.y + 1 {
        for x in a.x - 1..=b.x + 1 {
            if let Some(s) = site(cfg, x, z)
                && s.centre.distance(s.centre.clamp(min, max)) < REACH * 1.42
            {
                bounds = Some(bounds.map_or((s.base - 28.0, s.base + PALACE_TOP), |(lo, hi)| {
                    (lo.min(s.base - 28.0), hi.max(s.base + PALACE_TOP))
                }));
            }
        }
    }
    bounds
}
