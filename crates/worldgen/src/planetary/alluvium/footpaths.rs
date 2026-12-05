//! Dry routes surveyed along the banks and terraces of the solved river network.
use super::{Reach, SEA, bin, on_sphere};
use crate::geo::Ground;
use glam::{DVec3, IVec3};
use std::collections::HashMap;

const GRADE: f64 = 0.27;
const VERGE: f64 = 3.5;
const OFFSETS: [f64; 5] = [4.5, 8.0, 13.0, 20.0, 31.0];
const WIDE_OFFSETS: [f64; 7] = [4.5, 8.0, 13.0, 20.0, 31.0, 43.0, 56.0];

#[derive(Default)]
pub(in crate::planetary) struct Index {
    segments: Vec<Segment>,
    bins: HashMap<IVec3, Vec<usize>>,
    landing_bins: HashMap<IVec3, Vec<Segment>>,
    trace: bool,
}

#[derive(Clone, Copy)]
struct Station {
    at: DVec3,
    height: f64,
}

#[derive(Clone, Copy)]
struct Segment {
    a: Station,
    b: Station,
}

enum Discovery {
    Placer,
    Talus,
    Pool,
}

impl Index {
    pub(super) fn survey(reaches: &[Reach], connected: bool, ground: impl Fn(DVec3) -> Ground) -> Self {
        let mut result = Self {
            trace: connected && std::env::var_os("VOXEL_WATERSHED_ROUTE_TRACE").is_some(),
            ..Self::default()
        };
        let mut routes = 0;
        let mut metres = 0.0;
        let mut first = None;
        let mut ends = HashMap::<IVec3, Vec<Station>>::new();
        let mut links = 0;
        let mut fords = 0;
        let mut placer_spurs = 0;
        let mut talus_spurs = 0;
        let mut pool_spurs = 0;
        let mut examples = [None; 4];
        for (i, reach) in reaches.iter().enumerate() {
            let Some(&length) = reach.arc_lengths.last() else { continue };
            if reach.headwater || reach.start.width < 4.0 || length < 92.0
                || reach.profile.len() != reach.curve.len() || reach.levels[1] < SEA + 2.0 {
                continue;
            }
            // Keep local walks dense and bound the planet-wide survey work.
            let chart = super::atlas::from_body(reach.curve[reach.curve.len() / 2]);
            if chart.x.hypot(chart.z) > 18_000.0 && i % 5 != 0 { continue; }
            let banks = [-1.0, 1.0].map(|side| survey_bank(reach, length, side, connected, &ground));
            if connected && reach.gravel_ford
                && let Some(crossing) = survey_ford(reach, i as u32, length, &banks, &ground)
            {
                let [left, ford, right] = crossing.route;
                examples[0].get_or_insert(ford.a.at.lerp(ford.b.at, 0.5));
                result.trace_segment("ford", ford);
                for segment in [left, ford, right] {
                    metres += segment.a.at.distance(segment.b.at);
                    result.add(segment);
                }
                for ramp in crossing.landings {
                    let [min, max] = bounds(ramp);
                    for x in min.x..=max.x {
                        for y in min.y..=max.y {
                            for z in min.z..=max.z {
                                result.landing_bins.entry(IVec3::new(x,y,z)).or_default().push(ramp);
                            }
                        }
                    }
                }
                fords += 1;
            }
            for paths in banks {
                for path in paths {
                    if connected && let Some((spur, kind)) = discovery_spur(&path, &ground) {
                        metres += spur.a.at.distance(spur.b.at);
                        result.add(spur);
                        let (counter, example) = match kind {
                            Discovery::Placer => (&mut placer_spurs, 1),
                            Discovery::Talus => (&mut talus_spurs, 2),
                            Discovery::Pool => (&mut pool_spurs, 3),
                        };
                        result.trace_segment(["", "placer", "talus", "pool"][example], spur);
                        *counter += 1;
                        examples[example].get_or_insert(spur.b.at);
                    }
                    routes += 1;
                    first.get_or_insert(path[path.len() / 2].at);
                    for pair in path.windows(2) {
                        metres += pair[0].at.distance(pair[1].at);
                        result.add(Segment { a: pair[0], b: pair[1] });
                    }
                    for end in [path[0], path[path.len() - 1]] {
                        let cell = bin(end.at);
                        let mut best: Option<(f64, Station)> = None;
                        for x in -1..=1 {
                            for y in -1..=1 {
                                for z in -1..=1 {
                                    let key = cell + IVec3::new(x, y, z);
                                    for &other in ends.get(&key).into_iter().flatten() {
                                        let distance = end.at.distance(other.at);
                                        if distance < 28.0
                                            && best.is_none_or(|(old, _)| distance < old)
                                            && grade_ok(end, other, &ground)
                                        {
                                            best = Some((distance, other));
                                        }
                                    }
                                }
                            }
                        }
                        if let Some((distance, other)) = best {
                            links += 1;
                            metres += distance;
                            result.add(Segment { a: end, b: other });
                        }
                        ends.entry(cell).or_default().push(end);
                    }
                }
            }
        }
        if let Some(at) = first {
            let at = super::atlas::from_body(at);
            eprintln!("[worldgen] riverside_trails routes={routes} links={links} fords={fords} placer_spurs={placer_spurs} talus_spurs={talus_spurs} pool_spurs={pool_spurs} length_m={metres:.0} example_x={:.1} example_z={:.1}", at.x, at.z);
        }
        for (kind, at) in ["ford", "placer", "talus", "pool"].into_iter().zip(examples) {
            if let Some(at) = at {
                let at = super::atlas::from_body(at);
                eprintln!("[worldgen] riverside_discovery kind={kind} x={:.1} z={:.1}", at.x, at.z);
            }
        }
        result
    }

    fn add(&mut self, segment: Segment) {
        self.trace_segment("edge", segment);
        let [min, max] = bounds(segment);
        let id = self.segments.len();
        for x in min.x..=max.x {
            for y in min.y..=max.y {
                for z in min.z..=max.z {
                    self.bins.entry(IVec3::new(x, y, z)).or_default().push(id);
                }
            }
        }
        self.segments.push(segment);
    }

    fn trace_segment(&self, kind: &str, segment: Segment) {
        if !self.trace { return; }
        let a = super::atlas::from_body(segment.a.at);
        let b = super::atlas::from_body(segment.b.at);
        eprintln!("[watershed-route] {kind} {:.3},{:.3},{:.3} {:.3},{:.3},{:.3}",
            a.x, segment.a.height, a.z, b.x, segment.b.height, b.z);
    }

    pub(super) fn sample(&self, p: DVec3, limit: f64) -> Option<(f64, f64)> {
        nearest(p, self.bins.get(&bin(p))?.iter().map(|&id| self.segments[id]), limit)
    }

    pub(super) fn landing(&self, p: DVec3) -> Option<(f64, f64)> {
        nearest(p, self.landing_bins.get(&bin(p))?.iter().copied(), VERGE)
    }
}

fn bounds(segment: Segment) -> [IVec3; 2] {
    let pad = DVec3::splat(VERGE + 2.0);
    [bin(segment.a.at.min(segment.b.at) - pad), bin(segment.a.at.max(segment.b.at) + pad)]
}

fn nearest(p: DVec3, segments: impl Iterator<Item = Segment>, limit: f64) -> Option<(f64, f64)> {
    segments.filter_map(|Segment { a, b }| {
        let edge = b.at - a.at;
        let t = ((p - a.at).dot(edge) / edge.length_squared()).clamp(0.0, 1.0);
        let distance = p.distance(a.at + edge * t);
        (distance < limit).then_some((a.height + (b.height - a.height) * t, distance))
    }).min_by(|a, b| a.1.total_cmp(&b.1))
}

fn survey_bank(reach: &Reach, length: f64, side: f64, connected: bool, ground: &impl Fn(DVec3) -> Ground) -> Vec<Vec<Station>> {
    let mut paths = Vec::new();
    let mut path: Vec<Station> = Vec::new();
    let mut tracks: Vec<(Vec<Station>, f64)> = Vec::new();
    let count = (length / 10.0).ceil().clamp(8.0, 34.0) as usize;
    for index in 1..count {
        let along = length * index as f64 / count as f64;
        let i = reach.arc_lengths.partition_point(|s| *s <= along).saturating_sub(1);
        let t = (along - reach.arc_lengths[i]) / (reach.arc_lengths[i + 1] - reach.arc_lengths[i]);
        let a = reach.curve[i];
        let b = reach.curve[i + 1];
        let at = a.lerp(b, t);
        let across = at.normalize().cross((b - a).normalize()) * side;
        let width = reach.start.width + (reach.end.width - reach.start.width) * along / length;
        let stage = reach.profile[i] + (reach.profile[i + 1] - reach.profile[i]) * t;
        let offsets: &[f64] = if connected { &WIDE_OFFSETS } else { &OFFSETS };
        let clearance = if connected { 34.0 } else { 24.0 };
        let candidates = offsets.iter().filter_map(|&offset| {
            let at = on_sphere(at + across * (1.25 * width + offset));
            let g = ground(at.normalize());
            let height = f64::from(g.top_m);
            if !dry(g) || height < stage + 1.1 || height > stage + clearance {
                return None;
            }
            let station = Station { at, height };
            let score = offset * 0.1 + (height - stage - 3.5).abs() * 0.35
                + path.last().map_or(0.0, |p| p.at.distance(at) * 0.12);
            Some((station, score))
        }).collect::<Vec<_>>();
        if connected {
            let next: Vec<_> = candidates.into_iter().map(|(station, score)| {
                let best = tracks.iter().filter(|(route, _)| {
                    route.last().is_some_and(|last| grade_ok(*last, station, ground))
                }).max_by(|a, b| rank(a, b));
                let (mut route, cost) = best.cloned().unwrap_or_default();
                let turn = route.last().map_or(0.0, |last| last.at.distance(station.at) * 0.12);
                route.push(station);
                (route, cost + score + turn)
            }).collect();
            if next.iter().all(|(route, _)| route.len() == 1) {
                finish_tracks(&mut paths, std::mem::take(&mut tracks));
            }
            tracks = next;
            continue;
        }
        let choice = candidates.iter().filter(|(next, _)| {
            path.last().is_none_or(|prev| grade_ok(*prev, *next, ground))
        }).min_by(|a, b| a.1.total_cmp(&b.1)).copied();
        if let Some((next, _)) = choice {
            path.push(next);
        } else {
            if path.len() >= 6 { paths.push(std::mem::take(&mut path)); }
            path.clear();
            if let Some((next, _)) = candidates.into_iter().min_by(|a, b| a.1.total_cmp(&b.1)) {
                path.push(next);
            }
        }
    }
    finish_tracks(&mut paths, tracks);
    if path.len() >= 6 { paths.push(path); }
    paths
}

fn rank(a: &(Vec<Station>, f64), b: &(Vec<Station>, f64)) -> std::cmp::Ordering {
    a.0.len().cmp(&b.0.len()).then_with(|| b.1.total_cmp(&a.1))
}

fn finish_tracks(paths: &mut Vec<Vec<Station>>, tracks: Vec<(Vec<Station>, f64)>) {
    if let Some((route, _)) = tracks.into_iter().max_by(rank) && route.len() >= 6 {
        paths.push(route);
    }
}

struct Crossing {
    route: [Segment; 3],
    landings: [Segment; 2],
}

fn survey_ford(reach: &Reach, index: u32, length: f64, banks: &[Vec<Vec<Station>>; 2],
    ground: &impl Fn(DVec3) -> Ground) -> Option<Crossing>
{
    if banks.iter().any(Vec::is_empty) { return None; }
    let station = reach.ford_station(index, length);
    let i = reach.arc_lengths.partition_point(|s| *s <= station).saturating_sub(1);
    let t = (station - reach.arc_lengths[i]) / (reach.arc_lengths[i + 1] - reach.arc_lengths[i]);
    let a = reach.curve[i];
    let b = reach.curve[i + 1];
    let centre = a.lerp(b, t);
    let across = centre.normalize().cross((b - a).normalize());
    let width = reach.start.width + (reach.end.width - reach.start.width) * station / length;
    for offset in [2.0, 5.0, 9.0, 14.0] {
        let [left, right] = [-1.0, 1.0].map(|side| {
            let at = on_sphere(centre + across * (side * (width + offset)));
            let g = ground(at.normalize());
            dry(g).then_some(Station { at, height: f64::from(g.top_m) })
        });
        let Some((a, b)) = left.zip(right) else { continue };
        let length = a.at.distance(b.at);
        if !(8.0..=64.0).contains(&length) { continue; }
        let steps = (length / 1.5).ceil() as usize;
        let mut last = a.height;
        let mut wetted = 0;
        let mut gravel = 0;
        let mut first_wet = None;
        let mut last_wet = None;
        let valid = (1..=steps).all(|i| {
            let at = on_sphere(a.at.lerp(b.at, i as f64 / steps as f64));
            let g = ground(at.normalize());
            let height = f64::from(g.top_m);
            let grade = (height - last).abs() <= 0.90;
            last = height;
            let Some(stage) = g.water_m else { return grade && dry(g) };
            let shore = Station { at, height: f64::from(stage) + 0.15 };
            first_wet.get_or_insert(shore);
            last_wet = Some(shore);
            wetted += 1;
            gravel += usize::from(g.river_gravel);
            grade && (0.0..=0.85).contains(&(stage - g.top_m))
        });
        if !valid || wetted < 2 || gravel * 2 < wetted { continue; }
        let link = |landing: Station, paths: &[Vec<Station>]| {
            paths.iter().flatten().copied().filter(|&p| grade_ok(landing, p, ground))
                .min_by(|p, q| landing.at.distance_squared(p.at).total_cmp(&landing.at.distance_squared(q.at)))
                .map(|b| Segment { a: landing, b })
        };
        if let Some((left, right)) = link(a, &banks[0]).zip(link(b, &banks[1]))
            && let Some((near, far)) = first_wet.zip(last_wet)
        {
            return Some(Crossing {
                route: [left, Segment { a, b }, right],
                landings: [Segment { a, b: near }, Segment { a: b, b: far }],
            });
        }
    }
    None
}

fn discovery_spur(path: &[Station], ground: &impl Fn(DVec3) -> Ground) -> Option<(Segment, Discovery)> {
    let mut talus_spur = None;
    let mut pool_spur = None;
    for pair in path.windows(2).step_by(4) {
        let a = pair[0];
        let across = a.at.normalize().cross((pair[1].at - a.at).normalize());
        for side in [-1.0, 1.0] {
            for distance in [8.0, 14.0, 22.0] {
                let at = on_sphere(a.at + across * (side * distance));
                let g = ground(at.normalize());
                let b = Station { at, height: f64::from(g.top_m) };
                if !dry(g) { continue; }
                let placer = g.placer >= crate::placer::PAYDIRT_GRADE;
                // A talus apron at the foot of an exposed cut gives hikers
                // a view into the ravine from its gentler side.
                let talus = g.scree_m > 1.0 && g.riparian > 0.15;
                let pool = pool_spur.is_none() && [3.0, 6.0].into_iter().any(|reach| {
                    let downstream = ground((at + across * (side * reach)).normalize());
                    downstream.water_m.is_some_and(|head| head - downstream.top_m >= 2.0)
                });
                if (placer || (talus_spur.is_none() && talus) || pool) && grade_ok(a, b, ground) {
                    let spur = Segment { a, b };
                    if placer { return Some((spur, Discovery::Placer)); }
                    if talus && talus_spur.is_none() {
                        talus_spur = Some((spur, Discovery::Talus));
                    }
                    if pool { pool_spur = Some((spur, Discovery::Pool)); }
                }
            }
        }
    }
    talus_spur.or(pool_spur)
}

fn dry(ground: Ground) -> bool {
    ground.water_m.is_none() && f64::from(ground.top_m) > SEA + 1.0
}

fn grade_ok(a: Station, b: Station, ground: &impl Fn(DVec3) -> Ground) -> bool {
    let distance = a.at.distance(b.at);
    if !(3.0..=31.0).contains(&distance) || (a.height - b.height).abs() > distance * GRADE {
        return false;
    }
    [0.25, 0.5, 0.75].into_iter().all(|t| {
        let point = ground(a.at.lerp(b.at, t).normalize());
        let grade = a.height + (b.height - a.height) * t;
        dry(point) && (f64::from(point.top_m) - grade).abs() < 1.35
    })
}
