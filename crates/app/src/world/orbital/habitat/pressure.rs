use super::*;
use engine_sim::atmosphere as gas;

fn open(world: &World, p: IVec3) -> bool {
    let b = world.get(p);
    // Thin fittings are not pressure-rated seals. Airlock panels are full voxels.
    !b.is_solid() && !b.is_liquid()
}

fn geometry(world: &World, h: &Habitat, i: usize) -> (f64, [f64; 3]) {
    let n = world.voxel_scale.meters().recip().round() as i32;
    let base = (h.origin + h.grid.local(i)) * n;
    let mut volume = 0;
    let mut faces = [0; 3];
    for y in 0..n { for z in 0..n { for x in 0..n {
        let p = base + IVec3::new(x, y, z);
        if !open(world, p) { continue; }
        volume += 1;
        for (axis, boundary) in [x == n - 1, y == n - 1, z == n - 1].into_iter().enumerate() {
            if boundary && open(world, p + [IVec3::X, IVec3::Y, IVec3::Z][axis]) {
                faces[axis] += 1;
            }
        }
    } } }
    let mut faces = faces.map(|count| count as f64 / (n * n) as f64);
    // The negative-X port terminates in the moving cabin's bulk gas volume.
    // It must not also connect to the vacuum behind that frame boundary.
    if h.grid.local(i).x == 2 { faces[0] = 0.0; }
    (volume as f64 / (n * n * n) as f64, faces)
}

pub(super) fn refresh(world: &World, h: &mut Habitat) {
    let cells = h.grid.cells();
    if h.volumes.len() != cells {
        h.volumes = vec![0.0; cells];
        h.faces = vec![[0.0; 3]; cells];
        h.dirty.extend(0..cells);
    }
    let mut plan = None;
    let mut layout = None;
    // A wing grid is several drums large; first fill takes the same wall time.
    for _ in 0..128 * cells.div_ceil(geometry::LEGACY_CELLS) {
        let Some(i) = h.dirty.pop_first() else { break };
        let (v, faces) = geometry(world, h, i);
        h.volumes[i] = v;
        h.faces[i] = faces;
        if h.gas[i][0] < 0.0 {
            let cell = h.grid.local(i);
            let p = cell.as_vec3() + Vec3::splat(0.5);
            let deck = h.deck().zip(h.wing)
                .map(|(bore, seed)| &*layout.get_or_insert_with(|| geometry::Deck::new(bore, seed)));
            let wing = deck.is_none() && h.wing.is_some_and(|seed| geometry::wing_pressurised(
                plan.get_or_insert_with(|| engine_worldgen::station::plan(seed)), cell));
            // A ring deck's rooms share the drum's air, bar the sections behind their bulkheads.
            let sealed = deck.is_some_and(|deck| deck.sealed(cell));
            let radial = glam::Vec2::new(p.y - h.radius(), p.z).length();
            let inside = wing || (p.x > 5.0 && p.x < 10.0 && p.y > 0.0 && p.y < 3.0 && p.z.abs() < 2.0)
                || (!sealed && (11.0..11.0 + h.length()).contains(&p.x)
                    && h.bore.map_or(radial < h.radius() + 1.0, |bore| bore.holds_air(radial)));
            let quantity = if inside { config().pressure_pa * v } else { 0.0 };
            h.gas[i] = [quantity * 0.21, quantity * 0.79];
        }
    }
}

pub(super) fn step(h: &mut Habitat, dt: f64, docked: bool) {
    if !h.dirty.is_empty() { return; }
    for i in 0..h.gas.len() {
        // Rock and hull hold nothing and pass nothing. Most of a wheel's grid is one or the other.
        if h.volumes[i] == 0.0 { continue; }
        let empty = h.gas[i][0] + h.gas[i][1] <= 0.0;
        let local = h.grid.local(i);
        if local.x == 3 && (0..3).contains(&local.y) && (-2..2).contains(&local.z) {
            if docked {
                gas::exchange(&mut h.gas[i], h.volumes[i], &mut h.cabin,
                    cabin_volume(), h.volumes[i], dt);
            } else {
                let amount = (h.gas[i][0] + h.gas[i][1]) * (dt * 20.0).min(1.0);
                gas::transfer(&mut h.gas[i], &mut h.escaped, amount);
            }
        }
        for (axis, offset) in [IVec3::X, IVec3::Y, IVec3::Z].into_iter().enumerate() {
            let area = h.faces[i][axis];
            if area == 0.0 { continue; }
            if let Some(j) = h.index(local + offset) {
                // Vacuum beside vacuum: open space round the hull, and the hub side of a roof.
                if empty && h.gas[j][0] + h.gas[j][1] <= 0.0 { continue; }
                let (left, right) = h.gas.split_at_mut(j);
                gas::exchange(&mut left[i], h.volumes[i], &mut right[0], h.volumes[j], area, dt);
            }
        }
        // The bounded exterior is an explicit vacuum sink, with an exhaust ledger.
        let edge = [0, 1, 2].into_iter().any(|axis| {
            local[axis] == h.grid.min[axis] || local[axis] == (h.grid.min + h.grid.size)[axis] - 1
        });
        if edge && !empty { let amount = h.gas[i][0] + h.gas[i][1]; gas::transfer(&mut h.gas[i], &mut h.escaped, amount); }
    }
}

/// `VOXEL_HABITAT_DEBUG=1` logs each habitat's air every ten seconds.
fn debug() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VOXEL_HABITAT_DEBUG").is_some())
}

/// Wall clock for the debug report only; the simulation never reads it.
pub(super) fn timed() -> Option<std::time::Instant> { debug().then(std::time::Instant::now) }

pub(super) fn report(h: &Habitat, steps: u32, started: Option<std::time::Instant>) {
    let Some(started) = started else { return };
    let step_ms = started.elapsed().as_secs_f64() * 1000.0;
    if !steps.is_multiple_of(240) { return; }
    let held: f64 = h.gas.iter().map(|q| q[0].max(0.0) + q[1].max(0.0)).sum();
    let breathable = (0..h.gas.len()).filter(|&i| {
        let v = h.volumes.get(i).copied().unwrap_or(0.0);
        v > 0.5 && gas::pressure(h.gas[i], v) > MIN_BREATHING_PRESSURE_PA
    }).count();
    eprintln!("[habitat] cell={:?} bore={:?} cells={} pending={} breathable_m3={} held={:.3e} escaped={:.3e} step_ms={step_ms:.3}",
        h.cell, h.bore, h.gas.len(), h.dirty.len(), breathable, held, h.escaped[0] + h.escaped[1]);
}

pub(super) fn chamber(h: &Habitat) -> Vec<usize> {
    (0..h.grid.cells()).filter(|&i| {
        let p = h.grid.local(i);
        (5..10).contains(&p.x) && (0..3).contains(&p.y) && (-2..2).contains(&p.z)
    }).collect()
}

pub(super) fn chamber_pressure(h: &Habitat) -> f64 {
    let mut q = [0.0; 2];
    let mut v = 0.0;
    for i in chamber(h) {
        q[0] += h.gas[i][0].max(0.0); q[1] += h.gas[i][1].max(0.0);
        v += h.volumes.get(i).copied().unwrap_or(0.0);
    }
    gas::pressure(q, v)
}
