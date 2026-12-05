//! Roads between holds of neighbouring survey cells. Before `VERSION` a cell
//! only joined its own two holds, so the country read as isolated pairs. From
//! this gate each cell also owns one road east and one road north, which
//! turns the pairs into a regional web.
//!
//! A link is planned by the cell it leaves, from the neighbour's pure site
//! survey. It never reads the neighbour's cached plan: that plan would ask
//! for its own neighbour and the chain would not end.
use super::*;

/// Dormant: holds link to neighbouring cells as a road web.
pub const VERSION: u32 = 702;

/// The route search strays at most this far outside its two ends.
const STRAY_M: f32 = 64.0;
/// Farthest a surveyed hold sits from its cell anchor on either axis.
const SURVEY_REACH_M: f32 = 48.0;
/// Distance of both anchors from the cell centre along x.
const ANCHOR_X_M: f32 = 132.0;

pub(super) struct Link {
    /// Slot of the hold this road leaves in the owning cell.
    pub from: usize,
    /// Cell and slot of the hold it reaches.
    pub to: (IVec2, usize),
    pub route: Vec<Vec2>,
    pub flights: Vec<routes::Flight>,
    low: Vec2,
    high: Vec2,
}

pub(super) fn active(cfg: &WorldSampleConfig) -> bool {
    cfg.generator_version >= VERSION && planetary::landscape_cycles(cfg.generator_version)
}

/// Cells whose holds carry an encodable id; matches `keys_near`.
fn surveyed(key: IVec2) -> bool {
    (-64..=959).contains(&key.x) && (-64..=63).contains(&key.y)
}

/// Roads leaving `key`: its east hold to the west hold of the cell to the
/// east, and one hold to a hold of the cell to the north. The seeded choice
/// of the north pair mixes straight and diagonal roads, so the web is not a
/// ruled lattice. An end that was never founded falls back to the other slot.
pub(super) fn build(cfg: &WorldSampleConfig, key: IVec2, sites: &Region) -> Vec<Link> {
    if !active(cfg) { return Vec::new(); }
    let mut links = Vec::new();
    let mut join = |from: usize, to: (IVec2, usize), end: Site| {
        let Some(start) = sites[from] else { return; };
        let (route, flights) = routes::find_with_flights(cfg, start.center, end.center);        if route.is_empty() { return; }
        let (mut low, mut high) = (route[0], route[0]);
        for &p in &route { low = low.min(p); high = high.max(p); }
        links.push(Link { from, to, route, flights, low, high });
    };
    let east = key + IVec2::X;
    if surveyed(east) {
        // Nearest facing pair first; an unfounded hold hands its road to the other slot.
        let from = if sites[1].is_some() { 1 } else { 0 };
        let end = survey(cfg, east, 0).map(|site| (0, site)).or_else(|| survey(cfg, east, 1).map(|site| (1, site)));
        if let Some((slot, end)) = end { join(from, (east, slot), end); }
    }
    let north = key + IVec2::Y;
    if surveyed(north) {
        let pick = hash(cfg, key, 0x0702_3eb1);
        let from = if sites[(pick & 1) as usize].is_some() { (pick & 1) as usize } else { 1 - (pick & 1) as usize };
        let wanted = ((pick >> 1) & 1) as usize;
        let end = survey(cfg, north, wanted).map(|site| (wanted, site))
            .or_else(|| survey(cfg, north, 1 - wanted).map(|site| (1 - wanted, site)));
        if sites[from].is_some() && let Some((slot, end)) = end {
            join(from, (north, slot), end);
        }
    }
    links
}

/// Visit every link that can pass within `radius` of `p`. A road is owned by
/// the cell it leaves, so a point may lie on a road of its own cell or of the
/// cells to the west and south. The band tests avoid loading a neighbour's
/// plan for columns its roads cannot reach.
fn near<T>(cfg: &WorldSampleConfig, p: Vec2, radius: f32, mut visit: impl FnMut(&Link) -> Option<T>) -> Option<T> {
    if !active(cfg) || !enabled(cfg) { return None; }
    let key = key_at(p);
    let local = p - cell_center(key);
    let row = SURVEY_REACH_M + STRAY_M + radius;
    let column = ANCHOR_X_M + SURVEY_REACH_M + STRAY_M + radius;
    let inner = ANCHOR_X_M - SURVEY_REACH_M - STRAY_M - radius;
    let owners = [
        (IVec2::ZERO, (local.y.abs() <= row && local.x >= inner) || (local.x.abs() <= column && local.y >= -row)),
        (-IVec2::X, local.y.abs() <= row && local.x <= -inner),
        (-IVec2::Y, local.x.abs() <= column && local.y <= row),
    ];
    for (offset, reachable) in owners {
        let owner = key + offset;
        if !reachable || !surveyed(owner) { continue; }
        let plan = plan(cfg, owner);
        for link in &plan.links {
            if p.cmplt(link.low - radius).any() || p.cmpgt(link.high + radius).any() { continue; }
            if let Some(hit) = visit(link) { return Some(hit); }
        }
    }
    None
}

pub(super) fn contains(cfg: &WorldSampleConfig, p: Vec2, radius: f32) -> bool {
    near(cfg, p, radius, |link| {
        link.route.windows(2).any(|edge| {
            let ab = edge[1] - edge[0];
            let t = ((p - edge[0]).dot(ab) / ab.length_squared().max(0.01)).clamp(0.0, 1.0);
            p.distance_squared(edge[0] + ab * t) < radius * radius
        }).then_some(())
    }).is_some()
}

pub(super) fn stair_at(cfg: &WorldSampleConfig, m: Vec3, natural_top: f32) -> Option<B> {
    near(cfg, m.xz(), 2.0, |link| routes::stair_block(&link.flights, m, natural_top))
}

/// Whether the plan of the cell that owns the pair built a road between the
/// holds `a` and `b`, each given as (cell, slot). `None`: not a web pair.
pub(super) fn joined(cfg: &WorldSampleConfig, a: (IVec2, usize), b: (IVec2, usize)) -> Option<bool> {
    if !active(cfg) || a.0 == b.0 { return None; }
    let step = b.0 - a.0;
    let (owner, other) = if step == IVec2::X || step == IVec2::Y { (a, b) }
        else if step == -IVec2::X || step == -IVec2::Y { (b, a) }
        else { return None; };
    Some(plan(cfg, owner.0).links.iter().any(|link| link.from == owner.1 && link.to == other))
}
