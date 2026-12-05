use super::{Reach, on_sphere, smooth};
use glam::DVec3;

const LANES: usize = 25;
const CENTRE: usize = LANES / 2;

/// Choose a continuous low route through a corridor around the drainage link.
/// The shared anchors keep tributaries attached to the same trunk.
pub(super) fn fit(
    reach: &mut Reach, a: DVec3, b: DVec3, floor: impl Fn(DVec3) -> f64, seed: u32,
    generator: u32,
) {
    let meander = generator == engine_voxel::PLANET_MEANDERING_RIVERS_GENERATOR;
    let trace_floor = generator >= engine_voxel::PLANET_VALLEY_CHANNELS_GENERATOR;
    let length = a.distance(b);
    let across = a.normalize().cross(b - a).normalize_or_zero();
    let width = reach.start.width.max(reach.end.width);
    let steps = (length / (0.8 * width).clamp(10.0, 24.0)).ceil().clamp(12.0, 64.0) as usize;
    let range = (100.0 + 5.0 * width).min(0.34 * length);
    let spacing = range / CENTRE as f64;
    let wavelength = (22.0 * width).clamp(120.0, 680.0);
    let amplitude = (4.6 * width).clamp(14.0, 100.0).min(0.55 * range);
    let phase = super::super::noise(seed, a / 930.0, 331_007) * std::f64::consts::TAU;
    let offset = |lane: usize| (lane as f64 - CENTRE as f64) * spacing;
    let point = |row, lane| on_sphere(a.lerp(b, row as f64 / steps as f64) + across * offset(lane));
    let mut costs = [f64::INFINITY; LANES];
    costs[CENTRE] = 0.0;
    let mut parents = vec![[CENTRE; LANES]; steps + 1];

    for (row, parent) in parents.iter_mut().enumerate().skip(1) {
        let t = row as f64 / steps as f64;
        let envelope = (std::f64::consts::PI * t).sin();
        let preferred = if meander {
            let wave = (t * length / (1.35 * wavelength) * std::f64::consts::TAU + phase).sin();
            wave * amplitude * envelope.powi(2)
        } else {
            0.0
        };
        let varied = reach.style.map(|style| {
            let p = on_sphere(a.lerp(b, t));
            let sweep = super::super::noise(seed, p / ((4.1 * width).max(58.0)), 336_111) - 0.5;
            let irregular = super::super::noise(seed, p / ((1.7 * width).max(28.0)), 336_113) - 0.5;
            (sweep * 1.65 + irregular * 0.55) * style.lateral_freedom()
        });
        let heights: [f64; LANES] = std::array::from_fn(|lane| floor(point(row, lane).normalize()));
        let low = heights.iter().copied().fold(f64::INFINITY, f64::min);
        let mut next = [f64::INFINITY; LANES];
        for lane in 0..LANES {
            if row == steps && lane != CENTRE {
                continue;
            }
            let rise = heights[lane] - low;
            let left = heights[lane.saturating_sub(2)];
            let right = heights[(lane + 2).min(LANES - 1)];
            let local = if trace_floor {
                // A shallow saddle on the node-to-node chord shouldn't
                // outscore the continuous low ground beside it.
                rise + 0.08 * (offset(lane) / range.max(1.0)).powi(2)
            } else if meander {
                // Broad, low banks can accommodate bends. The ground cost
                // still applies if a bend would climb the valley wall.
                let flat = 1.0 - smooth(2.0, 12.0, (left - right).abs());
                let freedom = flat * (1.0 - reach.confinement);
                let valley_cost = (offset(lane) / (width + 15.0)).powi(2);
                let bend_cost = ((offset(lane) - preferred) / (0.6 * width + 8.0)).powi(2);
                rise + valley_cost * (1.0 - freedom) + bend_cost * freedom
            } else {
                let freedom = (1.0 - reach.confinement) * (1.0 - smooth(0.5, 3.5, (left - right).abs()));
                let sweep = varied.unwrap_or_else(|| (t * length / wavelength * std::f64::consts::TAU + phase).sin());
                let bend = sweep * (width * 2.8).min(range * 0.5) * freedom * envelope;
                rise + ((offset(lane) - bend) / (width + 15.0)).powi(2)
            };
            for from in lane.saturating_sub(2)..=(lane + 2).min(LANES - 1) {
                let travel = (offset(from) - offset(lane)) / (length / steps as f64);
                let cost = costs[from] + local + 1.6 * travel.powi(2);
                if cost < next[lane] {
                    next[lane] = cost;
                    parent[lane] = from;
                }
            }
        }
        costs = next;
    }

    let mut lanes = vec![CENTRE; steps + 1];
    for row in (1..=steps).rev() {
        lanes[row - 1] = parents[row][lanes[row]];
    }
    reach.curve = (0..=steps).map(|row| {
        if row == 0 { return a; }
        if row == steps { return b; }
        // Round off the lane grid's corners only where rounding stays low.
        let p = point(row, lanes[row]);
        let rounded = on_sphere((point(row - 1, lanes[row - 1]) + 2.0 * p
            + point(row + 1, lanes[row + 1])) * 0.25);
        if floor(rounded.normalize()) <= floor(p.normalize()) + 0.35 { rounded } else { p }
    }).collect();
    if trace_floor {
        bend_along_floor(reach, &floor, width, length, phase);
    }
    reach.update_curvature();
}

fn bend_along_floor(reach: &mut Reach, floor: &impl Fn(DVec3) -> f64, width: f64, length: f64, phase: f64) {
    let axis = &reach.curve;
    let last = axis.len() - 1;
    let mobility = 1.0 - 0.72 * reach.confinement;
    let amplitude = (8.0 * width).clamp(22.0, 88.0).min(0.19 * length) * mobility;
    let wavelength = (26.0 * width).clamp(165.0, 470.0);
    let bank_rise = 1.2 + 5.3 * mobility;
    let mut distance = 0.0;
    let mut curve: Vec<_> = (0..=last).map(|row| {
        let p = axis[row];
        if row == 0 || row == last { return p; }
        distance += p.distance(axis[row - 1]);
        let tangent = axis[row + 1] - axis[row - 1];
        let across = p.normalize().cross(tangent).normalize_or_zero();
        let t = row as f64 / last as f64;
        // Blend out at junctions so independent tributaries still meet.
        let envelope = smooth(0.0, 0.18, t.min(1.0 - t));
        let angle = distance * std::f64::consts::TAU / wavelength + phase;
        let offset = amplitude * envelope * (0.77 * angle.sin() + 0.23 * (0.54 * angle + 1.4).sin());
        let base = floor(p.normalize());
        let at = |fraction| on_sphere(p + across * (offset * fraction));
        let ceiling = base + bank_rise;
        let mut previous = base;
        for step in 1..=4 {
            let fraction = f64::from(step) * 0.25;
            let height = floor(at(fraction).normalize());
            if height > ceiling {
                // Stop at the first bank the bend meets, interpolated
                // between samples so the river doesn't snap to a lane.
                return at(fraction - 0.25 * (height - ceiling) / (height - previous));
            }
            previous = height;
        }
        at(1.0)
    }).collect();
    let bent = curve.clone();
    for row in 1..last {
        let rounded = on_sphere((bent[row - 1] + 2.0 * bent[row] + bent[row + 1]) * 0.25);
        if floor(rounded.normalize()) <= floor(axis[row].normalize()) + bank_rise {
            curve[row] = rounded;
        }
    }
    reach.curve = curve.into_boxed_slice();
}
