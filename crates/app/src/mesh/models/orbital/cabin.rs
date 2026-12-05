//! Express lift cabin and its passenger guide. Open upper panels preserve the
//! view, and painted surfaces keep the close-up trim distinct from the hull.
use super::{Model, Quat, Vec3, architecture::strut, palette};
use crate::world::World;
use crate::world::orbital::express::{self, DOCK_APPROACH_M, DOOR_HALF_M, GUIDE_OFFSET_M, GUIDE_SHOE_HALF_M,
    HALF_WIDTH_M, HEIGHT_M, SHELL_TRIM_M, TETHER_WIDTH_M};
use engine_worldgen::meridian_terminal::monument::SHAFT_HEIGHT;
use crate::world::orbital::habitat::HATCH_X;
use engine_space::express::Phase;

const SLAB: f32 = SHELL_TRIM_M;
const RAIL_M: f32 = 1.05;
const AMBER: [f32; 3] = [0.95, 0.62, 0.18];
const GREEN: [f32; 3] = [0.25, 0.88, 0.64];

fn slab(mesh: &mut Model, at: Vec3, size: Vec3, colour: [f32; 3]) {
    mesh.with_surface_kind(super::super::AUTHORED_SURFACE,
        |m| m.cuboid(at, size, Quat::IDENTITY, colour, 0.0));
}

pub(super) fn build(mesh: &mut Model, world: &World, viewer: Vec3) {
    station_hatches(mesh, world, viewer);
    let Some(ride) = world.orbital.express.ride else { return };
    let mark = mesh.vertices.len();
    build_cabin(mesh, world, viewer, ride);
    // The drawn camera trails the newest step by the blend offset; a boarded
    // cabin moves with it so it does not shake around the eye.
    if !ride.deck {
        let shift = crate::simulation::fixed::drawn_offset().as_vec3();
        if shift != Vec3::ZERO {
            for v in &mut mesh.vertices[mark..] {
                v.pos = (Vec3::from(v.pos) + shift).to_array();
            }
        }
    }
}

fn build_cabin(mesh: &mut Model, world: &World, viewer: Vec3, ride: express::Ride) {
    let floor = ride.cabin_m().as_vec3();
    if (viewer - floor).length() > 40_000.0 { return; }
    let w = HALF_WIDTH_M;
    let h = HEIGHT_M;
    let hull = palette::STEEL;
    let trim = palette::CERAMIC;
    let dark = palette::GRAPHITE;
    let guide = Vec3::NEG_Z * GUIDE_OFFSET_M;
    let bow = express::passenger_guide_bow(world);
    let length = ride.profile.length_m;
    let rail_at = |along| {
        ride.shaft_m(along).as_vec3() + guide + express::sway_m(bow, along, length)
    };
    let approach = (length - DOCK_APPROACH_M).max(0.0);
    // On the anchor monument the rail guides only the tower well and the dock;
    // in between, the cabin's rear clamp rides the braid itself.
    let monument = express::monument_ride(world, &ride);
    let well_top = if monument { f64::from(SHAFT_HEIGHT).min(approach) } else { approach };
    let spans: &[(f64, f64, u32)] = if monument {
        &[(0.0, well_top, 2), (approach, length, 8)]
    } else {
        &[(0.0, approach, 16), (approach, length, 8)]
    };
    for &(start, end, sections) in spans {
        let step = (end - start) / f64::from(sections);
        for i in 0..sections {
            let along = start + f64::from(i) * step;
            strut(mesh, rail_at(along), rail_at(along + step), 0.28, hull);
        }
    }
    let shoe_width = GUIDE_SHOE_HALF_M * 2.0;
    slab(mesh, floor + guide + Vec3::Y * h * 0.5,
        Vec3::new(shoe_width, h, shoe_width), dark);
    for y in [0.25, h - 0.25] {
        // Yoke arms from the shoe to the cabin's -z pillars.
        for sx in [-1.0, 1.0] {
            strut(mesh, floor + guide + Vec3::new(sx * 0.38, y, 0.0), floor + Vec3::new(sx * w, y, -w), 0.25, hull);
        }
    }
    // Above the tower well the braid stands behind the shoe. Two clamp collars
    // close round it, braced back to the cabin's rear pillars and the shoe.
    let along = ride.cabin_m().y - ride.berth_m.y;
    if monument && along > well_top && along < approach {
        let line = |y: f32| express::tether_at(ride.berth_m.x as f32, ride.berth_m.z as f32,
            ride.berth_m.y, length, bow, y);
        let reach = TETHER_WIDTH_M * 0.56 + 0.2;
        let collars = [0.35, h - 0.35].map(|y| line(floor.y + y));
        for (c, y) in collars.into_iter().zip([0.35, h - 0.35]) {
            strut(mesh, c - Vec3::Y * 0.3, c + Vec3::Y * 0.3, reach, dark);
            for sx in [-1.0, 1.0] {
                let grip = c + Vec3::new(sx * reach * 0.7, 0.0, reach * 0.7);
                strut(mesh, floor + Vec3::new(sx * w, y, -w), grip, 0.22, hull);
                strut(mesh, floor + guide + Vec3::new(sx * 0.38, y, -GUIDE_SHOE_HALF_M), grip, 0.16, hull);
            }
        }
        let [low, high] = collars.map(|c| c + Vec3::Z * reach);
        strut(mesh, low, high, 0.2, hull);
    }
    // Floor and roof.
    slab(mesh, floor - Vec3::Y * SLAB * 0.5, Vec3::new(2.0 * w, SLAB, 2.0 * w), dark);
    slab(mesh, floor + Vec3::Y * (h + SLAB * 0.5), Vec3::new(2.0 * w, SLAB, 2.0 * w), hull);
    // Corner pillars and knee panels below the rail; glazing above stays open.
    for (sx, sz) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
        slab(mesh, floor + Vec3::new(sx * w, h * 0.5, sz * w), Vec3::new(0.24, h, 0.24), hull);
    }
    // The +x panel splits round the door while the cabin is docked at the crown.
    let door_open = ride.ascending && ride.docked() && express::port_ready(world, &ride);
    for (axis, sign) in [(Vec3::X, -1.0), (Vec3::X, 1.0), (Vec3::Z, -1.0), (Vec3::Z, 1.0)] {
        let across = if axis == Vec3::X { Vec3::Z } else { Vec3::X };
        let centre = floor + axis * (sign * w);
        let door = axis == Vec3::X && sign > 0.0;
        let spans: &[(f32, f32)] = if door { &[(-w, -DOOR_HALF_M), (DOOR_HALF_M, w)] } else { &[(-w, w)] };
        for &(lo, hi) in spans {
            let mid = centre + across * (lo + hi) * 0.5;
            let panel = Vec3::splat(SLAB) * axis + across * (hi - lo);
            slab(mesh, mid + Vec3::Y * RAIL_M * 0.5, panel + Vec3::Y * RAIL_M, trim);
            strut(mesh, centre + Vec3::Y * RAIL_M + across * lo, centre + Vec3::Y * RAIL_M + across * hi, 0.05, palette::COPPER);
            let strip = across * (hi - lo - 0.15) + axis * 0.03 + Vec3::Y * 0.03;
            mesh.cuboid(mid - axis * (sign * SLAB) + Vec3::Y * 0.05, strip,
                Quat::IDENTITY, [0.96, 0.70, 0.32], 0.25);
        }
        if door && !door_open {
            for z in [-DOOR_HALF_M * 0.5, DOOR_HALF_M * 0.5] {
                slab(mesh, centre + Vec3::new(0.0, h * 0.5, z),
                    Vec3::new(SLAB, h, DOOR_HALF_M - 0.025), hull);
            }
        }
        strut(mesh, centre + Vec3::Y * (h - 0.05) - across * w, centre + Vec3::Y * (h - 0.05) + across * w, 0.06, hull);
    }
    // Door threshold: amber and graphite chevrons on the floor, lit only at the crown.
    if door_open {
        let gap = express::DOCK_SILL_GAP_M;
        slab(mesh, floor + Vec3::new(w + gap * 0.5, -SLAB * 0.5, 0.0),
            Vec3::new(gap, SLAB, 2.0 * DOOR_HALF_M), dark);
        let pitch = 2.0 * DOOR_HALF_M / 6.0;
        for i in 0..6 {
            let z = -DOOR_HALF_M + (i as f32 + 0.5) * pitch;
            let lit = i % 2 == 0;
            mesh.cuboid(floor + Vec3::new(w - 0.25, 0.012, z), Vec3::new(0.5, 0.02, pitch - 0.02), Quat::IDENTITY,
                if lit { AMBER } else { [0.12, 0.12, 0.13] }, if lit { 0.35 } else { 0.0 });
        }
        for z in [-DOOR_HALF_M, DOOR_HALF_M] {
            let jamb = floor + Vec3::new(w - 0.08, (h - 0.32) * 0.5, z);
            mesh.cuboid(jamb, Vec3::new(0.06, h - 0.32, 0.04), Quat::IDENTITY, GREEN, 0.45);
        }
        mesh.cuboid(floor + Vec3::new(w - 0.08, h - 0.32, 0.0), Vec3::new(0.06, 0.06, 2.0 * DOOR_HALF_M), Quat::IDENTITY, GREEN, 0.45);
    }
    // Ceiling lamp: the keel and the terminal hall both leave the cabin in shadow.
    mesh.cuboid(floor + Vec3::Y * (h - 0.05), Vec3::new(2.4, 0.05, 0.4), Quat::IDENTITY, [0.92, 0.88, 0.78], 0.7);
    // The instrument panel follows the lift phase.
    let console = floor + Vec3::new(w - 1.4, RAIL_M + 0.45, -(w - 0.2));
    slab(mesh, console, Vec3::new(1.6, 0.9, 0.16), trim);
    let lamp = match ride.phase() {
        Phase::Docked | Phase::Arriving | Phase::Departing => [0.32, 0.78, 0.52],
        Phase::Coasting => [0.86, 0.80, 0.42],
        Phase::Accelerating | Phase::Braking => [0.45, 0.72, 0.95],
    };
    mesh.cuboid(console + Vec3::new(0.0, 0.0, 0.1), Vec3::new(1.3, 0.6, 0.04), Quat::IDENTITY, lamp, 0.8);
    // Fellow travellers from the checkpoint line ride along, standing at the
    // back wall away from the door and stepping aside from the player.
    let key = rider_key(&ride);
    if ride.deck {
        // Arrived: fellow riders have stepped out and spread across the
        // concourse, each at a seeded spot on the walkable deck, facing back
        // toward the cabin as if waiting for luggage or a friend.
        let mut placed = 0;
        for i in 0..24u32 {
            if placed >= riders(&ride) { break; }
            let h = engine_core::hash::hash_u32(key ^ i.wrapping_mul(0x85EB_CA6B));
            let r = 3.0 + (h & 0xFF) as f32 / 255.0 * (ride.hub_m - 3.0).max(1.0);
            let a = ((h >> 8) & 0xFFFF) as f32 / 65535.0 * std::f32::consts::TAU;
            let spot = glam::Vec2::new(w + r * a.cos().abs(), r * a.sin());
            if !express::deck_walkable(spot, ride.hub_m) { continue; }
            if (spot - glam::Vec2::new(ride.local_m.x, ride.local_m.z)).length() < 1.2 { continue; }
            let face = (-spot.x).atan2(-spot.y);
            super::checkpoint::traveller(mesh, floor + Vec3::new(spot.x, 0.0, spot.y), key ^ placed, 200, face);
            placed += 1;
        }
    } else {
        let spots = [Vec3::new(-(w - 0.7), 0.0, w - 0.8), Vec3::new(-(w - 0.7), 0.0, 0.2),
            Vec3::new(-(w - 1.6), 0.0, -(w - 1.2)), Vec3::new(0.4, 0.0, w - 0.7)];
        for (i, spot) in spots.iter().take(riders(&ride) as usize).enumerate() {
            if (Vec3::new(ride.local_m.x, 0.0, ride.local_m.z) - *spot).length() < 0.9 { continue; }
            // Facing the door (+x), as people in a lift do.
            super::checkpoint::traveller(mesh, floor + *spot, key ^ i as u32, 200, std::f32::consts::FRAC_PI_2);
        }
    }
}

fn rider_key(ride: &express::Ride) -> u32 {
    (ride.berth_m.x.round() as i64 as u32).wrapping_mul(0x9E37_79B9) ^ (ride.berth_m.z.round() as i64 as u32)
        ^ (ride.profile.length_m as u32)
}

/// Travellers aboard with the player on this ride: one to four, fixed per trip.
/// The checkpoint line at the berth is shorter by the same number.
pub(super) fn riders(ride: &express::Ride) -> u32 {
    1 + engine_core::hash::hash_u32(rider_key(ride)) % 4
}

fn station_hatches(mesh: &mut Model, world: &World, viewer: Vec3) {
    for h in &world.orbital.habitats.habitats {
        let origin = h.origin.as_vec3();
        if !h.ready || viewer.distance_squared(origin) > 96.0 * 96.0 { continue; }
        for (door, x) in HATCH_X.into_iter().enumerate() {
            let x = x as f32;
            let colour = if h.doors_open[door] { GREEN }
                else if h.cycle == door as i8 { AMBER }
                else { [0.86, 0.26, 0.15] };
            for face in [x - 0.015, x + 1.015] {
                mesh.cuboid(origin + Vec3::new(face, 2.72, 0.0),
                    Vec3::new(0.02, 0.07, 1.2), Quat::IDENTITY, colour, 0.42);
            }
        }
    }
}
