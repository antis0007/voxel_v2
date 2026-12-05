//! Movement routing at the last integrated orbital tick, not orbital propulsion tuning.
use super::*;
use crate::planet::influence::{self, Frame};
use crate::player::{Input, Player, update_player};
use crate::world::{World, WorldType};

const STEP: f32 = 1.0 / 120.0;
const START: u64 = 40_000;

fn world() -> World {
    let mut world = World::new(WorldType::Planet, engine_core::VoxelScalePreset::OneMeter);
    world.orbital.planet_tick = START;
    world.rules.mode = crate::world::rules::GameMode::Creative;
    world.adventure.creative = true;
    world
}

/// An established orbital state, outside the receiving frame at START.
fn orbit_at(point: DVec3, inward_mps: f64) -> Orbit {
    let rot = turn(START).unwrap();
    let pos = rot * atlas::to_body(point);
    // Carry home's rotation plus a bounded inward drift. At the moon's far side
    // this crosses the band without an unrelated high-speed braking impulse.
    let carried = turn(START + 1).unwrap() * atlas::to_body(point);
    Orbit {
        pos,
        vel: (carried - pos) / f64::from(STEP) - pos.normalize() * inward_mps,
        upright: axes(rot, point).inverse(),
        shown: point,
        age: 1.0,
        boost_held: 0.0,
    }
}

fn player_in(orbit: Orbit) -> Player {
    let mut player = Player::new();
    player.flying = true;
    player.flight.camera_direction = true;
    player.precise_pos = orbit.shown;
    player.pos = player.precise_pos.as_vec3();
    player.orbit = Some(orbit);
    player
}

fn assert_same_motion(actual: &Player, expected: &Player) {
    assert_eq!(actual.precise_pos, expected.precise_pos);
    assert_eq!(actual.pos, expected.pos);
    assert_eq!(actual.vel, expected.vel);
    assert_eq!(actual.yaw, expected.yaw);
    assert_eq!(actual.pitch, expected.pitch);
    assert_eq!(actual.gravity_frame, expected.gravity_frame);
    assert_eq!(actual.on_ground, expected.on_ground);
    assert_eq!(actual.flying, expected.flying);
    assert_eq!(actual.orbit, expected.orbit);
    assert_eq!(actual.anchor, expected.anchor);
    assert_eq!(actual.void, expected.void);
    assert!(actual.precise_pos.is_finite() && actual.vel.is_finite());
}

/// Compare the public dispatcher with one orbital step, including release's
/// velocity/view conversion. The position oracle is exactly one integration,
/// independent of the return value or the dispatcher's fall-through behavior.
fn one_consumed_release(world: &World, orbit: Orbit) -> (Player, Player) {
    assert_eq!(world.orbital.planet_tick, START + 1);
    assert!(orbit.shown.y > ceiling_m());
    assert!(
        orbit.pos.length() < super::super::void::home_reach(influence::system().unwrap()).unwrap()
    );
    assert!(influence::approached_body(orbit.shown, START).is_none());
    assert!(!near_structure(world, orbit.shown, orbit.shown));
    let mut predicted = orbit;
    integrate(
        &mut predicted.pos,
        &mut predicted.vel,
        DVec3::ZERO,
        f64::from(STEP),
    );
    let expected_point = atlas_of(turn(world.orbital.planet_tick).unwrap(), predicted.pos);
    assert_ne!(
        expected_point, orbit.shown,
        "the boundary tick must really move"
    );

    let mut direct = player_in(orbit);
    let consumed = step(&mut direct, &Input::default(), world, STEP);
    assert_eq!(direct.precise_pos, expected_point);
    assert!(direct.orbit.is_none() && direct.anchor.is_none() && direct.void.is_none());

    let mut dispatched = player_in(orbit);
    update_player(&mut dispatched, &mut Input::default(), world, STEP);
    assert_eq!(
        dispatched.precise_pos, expected_point,
        "release must not integrate dt twice"
    );
    assert_same_motion(&dispatched, &direct);
    assert!(consumed, "a released orbital step has already consumed dt");
    (dispatched, direct)
}

#[test]
fn orbit_to_atmosphere_consumes_the_boundary_tick_once() {
    let mut world = world();
    let initial = orbit_at(DVec3::new(3_000.0, ceiling_m() + 1.0, -2_000.0), 240.0);
    world.orbital.planet_tick += 1;
    let (mut player, mut direct) = one_consumed_release(&world, initial);
    assert!(
        player.precise_pos.y < ceiling_m(),
        "must cross into the atmosphere"
    );
    assert!(influence::approached_body(player.precise_pos, world.orbital.planet_tick).is_none());

    // A fresh tick below the entry margin is not consumed by orbit. Cruise
    // must resume then, rather than freezing after the one consumed release.
    world.orbital.planet_tick += 1;
    let before = player.precise_pos;
    assert!(!step(&mut direct, &Input::default(), &world, STEP));
    assert_same_motion(&direct, &player);
    update_player(&mut player, &mut Input::default(), &world, STEP);
    assert!(
        player.precise_pos.y < before.y,
        "descent must resume next tick"
    );
    assert!(player.precise_pos.is_finite() && player.vel.is_finite());
    assert!(player.orbit.is_none() && player.anchor.is_none() && player.void.is_none());
}

#[test]
fn orbit_to_moon_consumes_the_boundary_tick_before_one_anchor_step() {
    let mut world = world();
    let system = influence::system().unwrap();
    let moon = system.id("moon").unwrap();
    let soi = system.soi(moon).unwrap();
    let point = influence::moon_point(START, 2.0 * soi + 0.25).unwrap();
    let initial = orbit_at(point, 100.0);
    let before = Frame::at(moon, START).unwrap().to_body(point);
    assert!(before.length() > 2.0 * soi);
    world.orbital.planet_tick += 1;
    let (mut player, mut direct) = one_consumed_release(&world, initial);
    assert_eq!(
        influence::approached_body(player.precise_pos, world.orbital.planet_tick),
        Some(moon)
    );
    let released = Frame::at(moon, world.orbital.planet_tick)
        .unwrap()
        .to_body(player.precise_pos);
    assert!(
        released.length() < 2.0 * soi,
        "must cross the moon's approach boundary"
    );
    let arriving_velocity = (released - before) / f64::from(STEP);

    // The receiving frame gets exactly the following tick, not the dt that
    // orbit already integrated. Compare with one explicit anchor step.
    world.orbital.planet_tick += 1;
    assert!(influence::step(
        &mut direct,
        &Input::default(),
        &world,
        STEP
    ));
    update_player(&mut player, &mut Input::default(), &world, STEP);
    assert_same_motion(&player, &direct);
    assert_eq!(
        player.anchor.expect("anchor must take over next tick").body,
        moon
    );
    assert!(player.orbit.is_none() && player.void.is_none());
    let anchored = Frame::at(moon, world.orbital.planet_tick)
        .unwrap()
        .to_body(player.precise_pos);
    assert_ne!(anchored, released, "the next tick must not be dropped");
    let anchored_velocity = (anchored - released) / f64::from(STEP);
    let jump = (anchored_velocity - arriving_velocity).length();
    assert!(
        jump < 60.0,
        "velocity relative to the moon jumped {jump:.1} m/s in one step"
    );
}

#[test]
fn atmosphere_release_consumes_varied_dt_once() {
    for dt in [1.0 / 240.0, STEP, 1.0 / 30.0, 0.1] {
        let mut world = world();
        let initial = orbit_at(
            DVec3::new(3_000.0, ceiling_m() + 60.0 * f64::from(dt), -2_000.0),
            240.0,
        );
        world.orbital.planet_tick += 1;
        let mut expected = initial;
        integrate(
            &mut expected.pos,
            &mut expected.vel,
            DVec3::ZERO,
            f64::from(dt),
        );
        let point = atlas_of(turn(world.orbital.planet_tick).unwrap(), expected.pos);
        assert!(point.y < ceiling_m(), "fixture must cross at dt={dt}");
        let mut direct = player_in(initial);
        assert!(step(&mut direct, &Input::default(), &world, dt));
        let mut dispatched = player_in(initial);
        update_player(&mut dispatched, &mut Input::default(), &world, dt);
        assert_eq!(
            dispatched.precise_pos, point,
            "single integration at dt={dt}"
        );
        assert_same_motion(&dispatched, &direct);
        assert!(dispatched.orbit.is_none());
    }
}

#[test]
fn orbital_entry_and_hysteresis_route_varied_dt_once() {
    for dt in [1.0 / 240.0, STEP, 1.0 / 30.0, 0.1] {
        let mut world = world();
        world.orbital.planet_tick += 1;
        let make_player = |height| {
            let mut player = Player::new();
            player.flying = true;
            player.precise_pos = DVec3::new(3_000.0, height, -2_000.0);
            player.pos = player.precise_pos.as_vec3();
            player.vel = glam::Vec3::Y * 240.0;
            player
        };
        let height = ceiling_m() + ENTER_MARGIN_M;
        let mut below = make_player(height - 0.01);
        let unchanged = make_player(height - 0.01);
        assert!(!step(&mut below, &Input::default(), &world, dt));
        assert_same_motion(&below, &unchanged);
        let mut direct = make_player(height);
        assert!(step(&mut direct, &Input::default(), &world, dt));
        assert!(direct.orbit.is_some());
        let mut dispatched = make_player(height);
        update_player(&mut dispatched, &mut Input::default(), &world, dt);
        assert_same_motion(&dispatched, &direct);
        assert!(
            dispatched.precise_pos.y > height,
            "entry must advance at dt={dt}"
        );
    }
}
