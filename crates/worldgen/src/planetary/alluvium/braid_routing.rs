//! Side-channel routing around gravel bars on wide inland reaches.
use super::{Reach, Section, SEA, on_sphere};
use glam::DVec3;

pub(super) fn branches(reaches: &mut [Reach], floor: impl Fn(DVec3) -> f64, emergent: bool) -> Vec<Reach> {
    reaches.iter_mut().filter_map(|reach| branch(reach, &floor, emergent)).collect()
}

fn branch(reach: &mut Reach, floor: &impl Fn(DVec3) -> f64, emergent: bool) -> Option<Reach> {
    if !reach.gravel_ford || reach.headwater || reach.start.width < 5.0 || reach.confinement > 0.47
        || reach.profile.len() != reach.curve.len() || *reach.profile.last()? < SEA + 2.0
    {
        return None;
    }
    let end = reach.curve.len() * 3 / 4;
    let start = reach.curve.len() / 4;
    let width = reach.start.width.min(reach.end.width);
    let length = reach.arc_lengths[end] - reach.arc_lengths[start];
    if length < (12.0 * width).max(65.0) { return None; }

    let [curve, other] = [-1.0, 1.0].map(|side| {
        (start..=end).map(|i| {
            if i == start || i == end { return reach.curve[i]; }
            let p = reach.curve[i];
            let tangent = reach.curve[i + 1] - reach.curve[i - 1];
            let across = p.normalize().cross(tangent).normalize_or_zero();
            let s = (reach.arc_lengths[i] - reach.arc_lengths[start]) / length;
            let separation = 2.9 * width * (std::f64::consts::PI * s).sin().powi(2);
            on_sphere(p + across * side * separation)
        }).collect::<Box<[_]>>()
    });
    let cost = |route: &[DVec3]| {
        route.iter().enumerate().map(|(i, p)| {
            let climb = floor(p.normalize()) - reach.profile[start + i];
            (climb - 1.0).max(0.0)
        }).fold(0.0, f64::max)
    };
    let first_cost = cost(&curve);
    let second_cost = cost(&other);
    if first_cost.min(second_cost) > 9.0 { return None; }
    let (curve, side) = if first_cost <= second_cost { (curve, -1.0) } else { (other, 1.0) };
    let section = Section {
        width: width * 0.48,
        depth: (reach.start.depth.min(reach.end.depth) * 0.67).clamp(0.65, 2.1),
    };
    let profile: Box<[_]> = reach.profile[start..=end].into();
    let a = curve[0];
    let b = curve[curve.len() - 1];
    let mut thread = Reach::new(a, a, b, b, section, section,
        [profile[0], profile[profile.len() - 1]], 10.0 + width, reach.confinement);
    let mut arc = 0.0;
    thread.arc_lengths = std::iter::once(0.0).chain(curve.windows(2).map(|pair| {
        arc += pair[0].distance(pair[1]);
        arc
    })).collect();
    thread.curve = curve;
    thread.profile = profile;
    thread.connected = true;
    thread.eroded_banks = true;
    thread.seated = reach.seated;
    thread.update_curvature();
    reach.braid_span = Some([start, end]);
    if emergent { reach.braid_bar_side = side; }
    Some(thread)
}
