//! Furnishing for planned wings (Anchor Studio designs). Fixtures and the rules
//! that place them come from `assets/interiors.ron`. Placement runs once per
//! compile: per room, in a seeded order, keeping door and entrance throats, the
//! stair well and a walk lane from every door to the room centre clear. Sampling
//! is then a lookup of a few boxes per bay. Generated city wings never get an
//! interior, so world output is unchanged.
use super::{B, Wing, Windows, hash2, plan::RoomRole};
use engine_content::interiors::{self, Place};
use glam::Vec2;

/// An axis-aligned box in wing-local metres: x, y (absolute), z.
#[derive(Clone, Copy, Debug)]
struct Cube {
    lo: [f32; 3],
    hi: [f32; 3],
}

impl Cube {
    fn contains(&self, p: [f32; 3]) -> bool {
        (0..3).all(|i| p[i] >= self.lo[i] && p[i] < self.hi[i])
    }
}

#[derive(Clone, Copy, Debug)]
struct Rect {
    lo: Vec2,
    hi: Vec2,
}

impl Rect {
    fn new(a: Vec2, b: Vec2) -> Self {
        Self { lo: a.min(b), hi: a.max(b) }
    }
    fn overlaps(&self, o: &Rect) -> bool {
        self.lo.x < o.hi.x - 1e-4 && o.lo.x < self.hi.x - 1e-4 && self.lo.y < o.hi.y - 1e-4 && o.lo.y < self.hi.y - 1e-4
    }
    fn inside(&self, o: &Rect) -> bool {
        self.lo.x >= o.lo.x - 1e-4 && self.lo.y >= o.lo.y - 1e-4 && self.hi.x <= o.hi.x + 1e-4 && self.hi.y <= o.hi.y + 1e-4
    }
}

/// What placement did in one room, for `anchor_studio inspect`.
#[derive(Clone, Debug)]
pub struct RoomReport {
    pub floor: usize,
    pub room: usize,
    pub role: RoomRole,
    pub area_m2: f32,
    pub placed: Vec<String>,
    /// Required fixtures that found no space.
    pub missing: Vec<String>,
    pub lit: bool,
}

pub struct Interior {
    /// Per storey: solid boxes in placement order.
    parts: Vec<Vec<(Cube, B)>>,
    /// Per storey, per bay: indices into `parts` overlapping that bay.
    index: Vec<Vec<Vec<u32>>>,
    /// Per storey, per bay: floor finish.
    floors: Vec<Vec<Option<B>>>,
    /// Per storey: absolute height of the finished floor.
    floor_top: Vec<f32>,
    pub report: Vec<RoomReport>,
}

/// Voxel-sized snap: an extent thinner than a voxel occupies the voxel holding its middle.
fn snap(lo: f32, hi: f32, v: f32) -> (f32, f32) {
    if hi - lo >= v {
        return (lo, hi);
    }
    let k = ((lo + hi) * 0.5 / v).floor() * v;
    (k, k + v)
}

/// A fixture frame: world = origin + u * lx + w * lz.
#[derive(Clone, Copy)]
struct Frame {
    origin: Vec2,
    u: Vec2,
    w: Vec2,
}

impl Frame {
    fn rect(&self, x0: f32, z0: f32, x1: f32, z1: f32) -> Rect {
        let a = self.origin + self.u * x0 + self.w * z0;
        let b = self.origin + self.u * x1 + self.w * z1;
        Rect::new(a, b)
    }
}

struct RoomSpace {
    inner: Rect,
    /// Which inner sides are exterior walls with windows: [north z0, south z1, west x0, east x1].
    windowed: [bool; 4],
    /// Door throats and the stair well: nothing stands here.
    hard: Vec<Rect>,
    /// Walk lanes from each door to the room centre: kept clear by wall fixtures.
    lanes: Vec<Rect>,
    stair: Option<Rect>,
    placed: Vec<Rect>,
    lights: Vec<Rect>,
}

impl Wing {
    /// Bay rectangle (x0, z0, x1, z1) covering every bay of room `id` on storey `s`.
    fn room_bays(&self, s: usize, id: u8) -> Option<[usize; 4]> {
        let ids = &self.rooms[s];
        let mut b: Option<[usize; 4]> = None;
        for z in 0..self.nz {
            for x in 0..self.nx {
                if ids[z * self.nx + x] == id {
                    b = Some(match b {
                        None => [x, z, x + 1, z + 1],
                        Some([a, c, d, e]) => [a.min(x), c.min(z), d.max(x + 1), e.max(z + 1)],
                    });
                }
            }
        }
        b
    }
}

pub(super) fn build(wing: &Wing, roles: &[Vec<RoomRole>], v: f32) -> Result<Interior, &'static str> {
    let table = interiors::table()?;
    let (nx, nz, cell) = (wing.nx, wing.nz, wing.cell);
    let (w, d) = (wing.width(), wing.depth());
    let ext = v.max(0.6);
    let int = v.max(0.5) * 0.5;
    let slab = v.max(0.4);
    let mut out = Interior {
        parts: Vec::new(),
        index: Vec::new(),
        floors: Vec::new(),
        floor_top: Vec::new(),
        report: Vec::new(),
    };
    for s in 0..wing.storeys {
        let base = s as f32 * wing.h;
        let top = ((base + slab) / v - 0.5).ceil() * v;
        let ceiling = base + wing.h;
        let mut parts: Vec<(Cube, B)> = Vec::new();
        let mut floors = vec![None; nx * nz];
        let ids = &wing.rooms[s];
        let rooms = roles.get(s).ok_or("interior storey without room roles")?;
        let stair = wing.stair.map(|st| Rect::new(
            Vec2::new(st.sx as f32 * cell - 0.6, st.ra as f32 * cell - 0.6),
            Vec2::new((st.sx + st.len) as f32 * cell + 0.6, (st.ra + 2) as f32 * cell + 0.6),
        ));
        for (id, &role) in rooms.iter().enumerate() {
            let Some([bx0, bz0, bx1, bz1]) = wing.room_bays(s, id as u8) else { continue };
            let def = table.room(role.name());
            if let Some(f) = def.and_then(|r| r.floor) {
                for z in bz0..bz1 {
                    for x in bx0..bx1 {
                        if ids[z * nx + x] == id as u8 {
                            floors[z * nx + x] = Some(f);
                        }
                    }
                }
            }
            let inset = |edge: usize, max: usize| if edge == 0 || edge == max { ext } else { int };
            let lo = Vec2::new(bx0 as f32 * cell + inset(bx0, nx), bz0 as f32 * cell + inset(bz0, nz));
            let hi = Vec2::new(bx1 as f32 * cell - inset(bx1, nx), bz1 as f32 * cell - inset(bz1, nz));
            let lo = (lo / v).ceil() * v;
            let hi = (hi / v).floor() * v;
            let windows = wing.windows != Windows::None;
            let mut space = RoomSpace {
                inner: Rect::new(lo, hi),
                windowed: [windows && bz0 == 0, windows && bz1 == nz, windows && bx0 == 0, windows && bx1 == nx],
                hard: Vec::new(),
                lanes: Vec::new(),
                stair,
                placed: Vec::new(),
                lights: Vec::new(),
            };
            // Door throats and the walk lanes that join them through the room centre.
            let centre = (lo + hi) * 0.5;
            let mut throats: Vec<(Vec2, bool)> = Vec::new();
            let mine = |x: usize, z: usize| x < nx && z < nz && ids[z * nx + x] == id as u8;
            for z in 0..nz {
                for x in 1..nx {
                    if wing.door_x[s][z * (nx + 1) + x] && (mine(x, z) || mine(x - 1, z)) {
                        let at = Vec2::new(x as f32 * cell, (z as f32 + 0.5) * cell);
                        let into = if mine(x, z) { 1.4 } else { -1.4 };
                        space.hard.push(Rect::new(at - Vec2::new(0.0, 1.1), at + Vec2::new(into, 1.1)));
                        throats.push((at + Vec2::new(into, 0.0), true));
                    }
                }
            }
            for z in 1..nz {
                for x in 0..nx {
                    if wing.door_z[s][z * nx + x] && (mine(x, z) || mine(x, z - 1)) {
                        let at = Vec2::new((x as f32 + 0.5) * cell, z as f32 * cell);
                        let into = if mine(x, z) { 1.4 } else { -1.4 };
                        space.hard.push(Rect::new(at - Vec2::new(1.1, 0.0), at + Vec2::new(1.1, into)));
                        throats.push((at + Vec2::new(0.0, into), false));
                    }
                }
            }
            if s == 0 {
                for door in &wing.doors {
                    let (at, into) = match door.side {
                        0 => (Vec2::new(door.u, 0.0), Vec2::Y),
                        1 => (Vec2::new(door.u, d), -Vec2::Y),
                        2 => (Vec2::new(0.0, door.u), Vec2::X),
                        _ => (Vec2::new(w, door.u), -Vec2::X),
                    };
                    let bay = ((at + into * 0.5) / cell).floor();
                    if !mine(bay.x as usize, bay.y as usize) {
                        continue;
                    }
                    let side = Vec2::new(into.y.abs(), into.x.abs()) * (door.hw + 0.3);
                    space.hard.push(Rect::new(at - side, at + side + into * 1.6));
                    throats.push((at + into * 1.6, into.x != 0.0));
                }
            }
            if let Some(st) = stair {
                space.hard.push(st);
            }
            // Leave each door straight ahead, then turn to the centre.
            let half = Vec2::splat(0.45);
            for &(t, along_x) in &throats {
                let bend = if along_x { Vec2::new(centre.x, t.y) } else { Vec2::new(t.x, centre.y) };
                space.lanes.push(Rect::new(t.min(bend) - half, t.max(bend) + half));
                space.lanes.push(Rect::new(bend.min(centre) - half, bend.max(centre) + half));
            }
            let size = space.inner.hi - space.inner.lo;
            let mut report = RoomReport {
                floor: s,
                room: id,
                role,
                area_m2: (size.x.max(0.0) * size.y.max(0.0) * 10.0).round() / 10.0,
                placed: Vec::new(),
                missing: Vec::new(),
                lit: false,
            };
            let salt = wing.seed ^ (s as u32).wrapping_mul(0x9E37) ^ (id as u32).wrapping_mul(0x85EB_CA6B);
            for (ri, rule) in def.map(|r| r.rules.as_slice()).unwrap_or_default().iter().enumerate() {
                let Some(fx) = table.fixture(&rule.fixture) else { continue };
                let want = if rule.fill { 24 } else { rule.count.max(1) };
                let mut got = 0;
                for _ in 0..want {
                    let Some(frame) = place(&space, fx, rule.place, v, hash2(ri as i32, got, salt)) else { break };
                    let (sx, sy, sz) = fx.size;
                    if rule.place == Place::Light {
                        space.lights.push(frame.rect(0.0, 0.0, sx, sz));
                    } else {
                        space.placed.push(frame.rect(0.0, 0.0, sx, sz + fx.front));
                    }
                    let y0 = if rule.place == Place::Light { ceiling - sy } else { top };
                    for p in &fx.parts {
                        let r = frame.rect(p.min.0, p.min.2, p.max.0, p.max.2);
                        let (x0, x1) = snap(r.lo.x, r.hi.x, v);
                        let (z0, z1) = snap(r.lo.y, r.hi.y, v);
                        let (y0, y1) = snap(y0 + p.min.1, y0 + p.max.1, v);
                        parts.push((Cube { lo: [x0, y0, z0], hi: [x1, y1, z1] }, p.block));
                    }
                    got += 1;
                    if rule.place == Place::Light {
                        report.lit = true;
                    }
                }
                if got > 0 {
                    report.placed.push(if got > 1 { format!("{} x{got}", fx.id) } else { fx.id.clone() });
                } else if rule.required {
                    report.missing.push(fx.id.clone());
                }
            }
            out.report.push(report);
        }
        let mut index = vec![Vec::new(); nx * nz];
        for (i, (c, _)) in parts.iter().enumerate() {
            let cx0 = ((c.lo[0] / cell).floor().max(0.0) as usize).min(nx - 1);
            let cx1 = (((c.hi[0] - 1e-4) / cell).floor().max(0.0) as usize).min(nx - 1);
            let cz0 = ((c.lo[2] / cell).floor().max(0.0) as usize).min(nz - 1);
            let cz1 = (((c.hi[2] - 1e-4) / cell).floor().max(0.0) as usize).min(nz - 1);
            for z in cz0..=cz1 {
                for x in cx0..=cx1 {
                    index[z * nx + x].push(i as u32);
                }
            }
        }
        out.parts.push(parts);
        out.index.push(index);
        out.floors.push(floors);
        out.floor_top.push(top);
    }
    Ok(out)
}

/// Finds a frame for one fixture, or `None` when the room has no space left.
fn place(space: &RoomSpace, fx: &interiors::Fixture, how: Place, v: f32, roll: f32) -> Option<Frame> {
    let (sx, sy, sz) = fx.size;
    let Rect { lo, hi } = space.inner;
    let free = |frame: &Frame, front: f32, lanes: bool| {
        let foot = frame.rect(0.0, 0.0, sx, sz);
        let reach = frame.rect(0.0, 0.0, sx, sz + front);
        foot.inside(&space.inner)
            && reach.inside(&space.inner)
            && !space.hard.iter().any(|b| b.overlaps(&foot))
            && (!lanes || !space.lanes.iter().any(|b| b.overlaps(&foot)))
            && !space.placed.iter().any(|p| p.overlaps(&foot) || p.overlaps(&reach))
    };
    match how {
        Place::Wall | Place::Corner => {
            // North, south, west and east walls; the fixture's back is on the wall.
            let walls = [
                (Vec2::new(lo.x, lo.y), Vec2::X, Vec2::Y, hi.x - lo.x),
                (Vec2::new(hi.x, hi.y), -Vec2::X, -Vec2::Y, hi.x - lo.x),
                (Vec2::new(lo.x, hi.y), -Vec2::Y, Vec2::X, hi.y - lo.y),
                (Vec2::new(hi.x, lo.y), Vec2::Y, -Vec2::X, hi.y - lo.y),
            ];
            let start = (roll * 4.0) as usize;
            for k in 0..4 {
                let side = (start + k) % 4;
                let (corner, u, w, len) = walls[side];
                if space.windowed[side] && sy > 0.85 {
                    continue;
                }
                let steps = ((len - sx) / v).floor();
                if steps < 0.0 {
                    continue;
                }
                let n = steps as usize + 1;
                let offsets: Vec<usize> = if how == Place::Corner {
                    vec![0, n - 1]
                } else {
                    let first = (roll * 977.0).fract();
                    let s0 = (first * n as f32) as usize % n;
                    (0..n).map(|i| (s0 + i) % n).collect()
                };
                for i in offsets {
                    let frame = Frame { origin: corner + u * (i as f32 * v), u, w };
                    if free(&frame, fx.front, true) {
                        return Some(frame);
                    }
                }
            }
            None
        }
        Place::Centre => {
            let mid = (lo + hi) * 0.5;
            let turn = roll < 0.5;
            let (u, w) = if turn { (Vec2::Y, -Vec2::X) } else { (Vec2::X, Vec2::Y) };
            let half = u * sx * 0.5 + w * sz * 0.5;
            // Spiral out from the centre on a voxel grid.
            for ring in 0..12i32 {
                for dz in -ring..=ring {
                    for dx in -ring..=ring {
                        if dx.abs() != ring && dz.abs() != ring {
                            continue;
                        }
                        let at = ((mid + Vec2::new(dx as f32, dz as f32) * v.max(0.5) - half) / v).round() * v;
                        let frame = Frame { origin: at, u, w };
                        let around = frame.rect(-fx.front, -fx.front, sx + fx.front, sz + fx.front);
                        let clear = !space.placed.iter().any(|p| p.overlaps(&around));
                        if free(&frame, 0.0, false) && clear && around.inside(&space.inner) {
                            return Some(frame);
                        }
                    }
                }
            }
            None
        }
        Place::Light => {
            // Lights hang along the long axis, clear of the stair well only.
            let long = hi - lo;
            let along = if long.x >= long.y { Vec2::X } else { Vec2::Y };
            // Preferred spots split the long axis in thirds; when the stair or another
            // lamp takes them, sweep the axis outward from the first preferred spot.
            let span = along.dot(long);
            let n = space.lights.len() + (roll * 3.0) as usize;
            let mut spots: Vec<f32> = (0..3).map(|i| (((n + i) % 3) as f32 + 0.5) / 3.0 * span).collect();
            let mut sweep: Vec<f32> = (0..=(span / 0.5) as usize).map(|i| i as f32 * 0.5).collect();
            sweep.sort_by(|a, b| (a - spots[0]).abs().total_cmp(&(b - spots[0]).abs()));
            spots.extend(sweep);
            let mid = (lo + hi) * 0.5;
            for offset in spots {
                let at = mid + along * (offset - span * 0.5);
                let at = ((at - Vec2::new(sx, sz) * 0.5) / v).round() * v;
                let frame = Frame { origin: at, u: Vec2::X, w: Vec2::Y };
                let foot = frame.rect(0.0, 0.0, sx, sz);
                let over_stair = space.stair.is_some_and(|st| st.overlaps(&foot));
                let crowded = space.lights.iter().any(|p| (p.lo - foot.lo).length() < 2.0);
                if foot.inside(&space.inner) && !over_stair && !crowded {
                    return Some(frame);
                }
            }
            None
        }
    }
}

impl Interior {
    /// The fixture block at `p` on storey `s` in bay (`cx`, `cz`), if any.
    pub(super) fn sample(&self, s: usize, cx: usize, cz: usize, nx: usize, p: glam::Vec3) -> Option<B> {
        let q = [p.x, p.y, p.z];
        let parts = self.parts.get(s)?;
        self.index.get(s)?.get(cz * nx + cx)?.iter().map(|&i| &parts[i as usize]).find(|(c, _)| c.contains(q)).map(|(_, b)| *b)
    }

    /// Floor finish for the top voxel layer of the slab under bay (`cx`, `cz`).
    pub(super) fn floor(&self, s: usize, cx: usize, cz: usize, nx: usize, y: f32, v: f32) -> Option<B> {
        let top = *self.floor_top.get(s)?;
        if y < top - v {
            return None;
        }
        *self.floors.get(s)?.get(cz * nx + cx)?
    }
}
