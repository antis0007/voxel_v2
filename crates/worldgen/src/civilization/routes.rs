//! Terrain-following connections between surveyed holds. Before
//! `CLIFF_STAIRS_GENERATOR` routes never reshape cliffs or place bridges:
//! unsafe edges remain disconnected, so holds on a terrace above their
//! neighbour never meet. From that gate a route may climb a cliff on a cut
//! stone stairway, at a steep cost, so holds link vertically too.
use super::*;
use std::{cmp::Reverse, collections::BinaryHeap};

/// Dormant: civilisation routes climb cliffs on carved stairways.
pub const CLIFF_STAIRS_GENERATOR: u32 = 701;
/// Steepest stair flight, rise over run. About a 42 degree pitch.
const STAIR_GRADE: f32 = 0.9;
/// Stair tread half width, metres.
const STAIR_HALF_M: f32 = 1.2;

/// One carved flight from `a` to `b`; heights are the natural tops at each end.
#[derive(Clone, Copy, Debug)]
pub(super) struct Flight { pub a: Vec3, pub b: Vec3 }

pub(super) fn find_with_flights(cfg: &WorldSampleConfig, start: Vec2, end: Vec2) -> (Vec<Vec2>, Vec<Flight>) {
    let stairs = cfg.generator_version >= CLIFF_STAIRS_GENERATOR;
    const STEP: f32 = 16.0;
    let low = start.min(end) - Vec2::splat(64.0);
    let extent = start.max(end) + Vec2::splat(64.0) - low;
    let nx = (extent.x / STEP).ceil() as usize + 1;
    let nz = (extent.y / STEP).ceil() as usize + 1;
    if nx * nz > 2048 { return (Vec::new(), Vec::new()); }
    let index = |p: Vec2| {
        let q = ((p - low) / STEP).round().as_uvec2();
        q.y as usize * nx + q.x as usize
    };
    let first = index(start);
    let last = index(end);
    let position = |i: usize| {
        if i == first { start } else if i == last { end }
        else { low + Vec2::new((i % nx) as f32, (i / nx) as f32) * STEP }
    };
    let mut sampled: Vec<Option<crate::geo::Ground>> = vec![None; nx * nz];
    let mut blocked = std::collections::HashSet::new();
    for _ in 0..4 {
        let mut costs = vec![u32::MAX; nx * nz];
        let mut previous = vec![usize::MAX; nx * nz];
        let mut queue = BinaryHeap::new();
        costs[first] = 0;
        queue.push(Reverse((0u32, first)));
        while let Some(Reverse((cost, i))) = queue.pop() {
            if cost != costs[i] { continue; }
            if i == last { break; }
            let p = position(i);
            let a = *sampled[i].get_or_insert_with(|| crate::geo::ground(cfg, p.x, p.y, STEP));
            for (dx, dz) in [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (-1, 1), (1, -1), (1, 1)] {
                let x = (i % nx) as i32 + dx;
                let z = (i / nx) as i32 + dz;
                if x < 0 || z < 0 || x >= nx as i32 || z >= nz as i32 { continue; }
                let j = z as usize * nx + x as usize;
                if blocked.contains(&(i.min(j), i.max(j))) { continue; }
                let q = position(j);
                let b = *sampled[j].get_or_insert_with(|| crate::geo::ground(cfg, q.x, q.y, STEP));
                let distance = p.distance(q).max(0.01);
                let grade = (a.top_m - b.top_m).abs() / distance;
                if !dry(&a) || !dry(&b) { continue; }
                let flight = grade > 0.48 || b.slope > 0.75;
                // A stairway is a last resort: worth about 12 extra steps of
                // walking, so routes still prefer a switchback over open ground.
                if flight && !(stairs && grade <= STAIR_GRADE) { continue; }
                let weight = if flight { distance * (14.0 + grade * 8.0) }
                    else { distance * (1.0 + grade * grade * 18.0 + b.slope * 1.5 + b.riparian * 0.25) };
                let next = cost.saturating_add((weight * 100.0).ceil() as u32);
                if next < costs[j] { costs[j] = next; previous[j] = i; queue.push(Reverse((next, j))); }
            }
        }
        if costs[last] == u32::MAX { return (Vec::new(), Vec::new()); }
        let mut indices = vec![last];
        while let Some(&cur) = indices.last() {
            if cur == first { break; }
            // Bounded: a broken predecessor chain returns no route instead of looping or panicking.
            match previous.get(cur) {
                Some(&p) if indices.len() <= previous.len() => indices.push(p),
                _ => return (Vec::new(), Vec::new()),
            }
        }
        indices.reverse();
        let mut valid = true;
        let mut flights = Vec::new();
        for edge in indices.windows(2) {
            let (p, q) = (position(edge[0]), position(edge[1]));
            if walkable(cfg, p, q) { continue; }
            // An edge too rough to walk becomes a stairway when it is dry and
            // within the flight pitch; anything else is blocked and re-planned.
            if stairs && let Some(f) = flight(cfg, p, q) { flights.push(f); continue; }
            blocked.insert((edge[0].min(edge[1]), edge[0].max(edge[1])));
            valid = false;
        }
        if valid { return (indices.into_iter().map(position).collect(), flights); }
    }
    (Vec::new(), Vec::new())
}

fn flight(cfg: &WorldSampleConfig, p: Vec2, q: Vec2) -> Option<Flight> {
    let (a, b) = (crate::geo::ground(cfg, p.x, p.y, 1.0), crate::geo::ground(cfg, q.x, q.y, 1.0));
    if !dry(&a) || !dry(&b) || (a.top_m - b.top_m).abs() > p.distance(q) * STAIR_GRADE + 2.0 { return None; }
    Some(Flight { a: Vec3::new(p.x, a.top_m, p.y), b: Vec3::new(q.x, b.top_m, q.y) })
}

/// Stairway block at `m` (cell centre, metres): steps cut into the cliff and
/// built up as a supported masonry flight where it crosses a dip, with three
/// metres of headroom carved through the rock above each tread.
pub(super) fn stair_block(flights: &[Flight], m: Vec3, natural_top: f32) -> Option<B> {
    for f in flights {
        let ab = f.b.xz() - f.a.xz();
        let len = ab.length();
        if len < 0.5 { continue; }
        let t = (m.xz() - f.a.xz()).dot(ab) / (len * len);
        if !(0.0..=1.0).contains(&t) { continue; }
        let side = (m.xz() - (f.a.xz() + ab * t)).length();
        if side > STAIR_HALF_M + 0.8 { continue; }
        // Treads: 0.5 m risers, landings every 4 m of rise.
        let rise = (f.b.y - f.a.y) * t;
        let tread = f.a.y + (rise / 0.5).floor() * 0.5;
        let y = m.y;
        if side > STAIR_HALF_M {
            // Parapet: a low kerb either side of the flight so it reads as built.
            return (y >= tread - 1.0 && y < tread + 0.6 && y > natural_top.min(tread) - 3.0).then_some(B::DressedStone);
        }
        if y < tread && y >= tread.min(natural_top) - 1.0 { return Some(B::DressedStone); }
        if y >= tread && y < tread + 3.0 && y < natural_top { return Some(B::Air); }
    }
    None
}

fn dry(g: &crate::geo::Ground) -> bool {
    g.top_m > crate::WATER_LEVEL_METERS + 0.5 && g.water_m.is_none()
}

fn walkable(cfg: &WorldSampleConfig, start: Vec2, end: Vec2) -> bool {
    let count = (start.distance(end) / 2.0).ceil().max(1.0) as usize;
    let mut previous = None;
    for i in 0..=count {
        let p = start.lerp(end, i as f32 / count as f32);
        let g = crate::geo::ground(cfg, p.x, p.y, 1.0);
        if !dry(&g) || previous.is_some_and(|h: f32| (g.top_m - h).abs() > 1.1) { return false; }
        previous = Some(g.top_m);
    }
    true
}

pub(super) fn contains(cfg: &WorldSampleConfig, p: Vec2, radius: f32) -> bool {
    if !enabled(cfg) || !planetary::landscape_cycles(cfg.generator_version) { return false; }
    let key = key_at(p);
    let local = (p - cell_center(key)).abs();
    if local.x > 248.0 || local.y > 120.0 { return false; }
    plan(cfg, key).route.windows(2).any(|edge| {
        let ab = edge[1] - edge[0];
        let t = ((p - edge[0]).dot(ab) / ab.length_squared().max(0.01)).clamp(0.0, 1.0);
        p.distance_squared(edge[0] + ab * t) < radius * radius
    })
}

/// Stairway block at cell centre `m`, from the plan of the cell it falls in.
pub(super) fn stair_at(cfg: &WorldSampleConfig, m: Vec3, natural_top: f32) -> Option<B> {
    if !enabled(cfg) || !planetary::landscape_cycles(cfg.generator_version) { return None; }
    let key = key_at(m.xz());
    let local = (m.xz() - cell_center(key)).abs();
    if local.x > 248.0 || local.y > 120.0 { return None; }
    let plan = plan(cfg, key);
    if plan.flights.is_empty() { return None; }
    stair_block(&plan.flights, m, natural_top)
}
