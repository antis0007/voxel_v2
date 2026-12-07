//! Executable per-step gameplay order shared by the window and headless drivers.
//! Tools enter between `gameplay` and `finish`; no elapsed-time batching here.
use super::{Budget, STEP_SECONDS, WorldSimulation};
use crate::{
    player::{Input, Player, update_player},
    world::{self, DayNightCycle, World},
};
use glam::IVec3;
use std::collections::HashSet;

/// Startup CLI flag `--deterministic-step-budget` (default off): every fixed step of a headless
/// or window run (applied in `finish`) gets the same counted per-step quota (world system `fixed_step_sim_quota`) and no shared
/// wall deadline, so `FrameSteps(1)` and `FrameSteps(n > 1)` spend identical work per tick.
/// Read once per process.
pub fn deterministic_step_budget() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    match DETERMINISTIC_STEP_BUDGET_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => *ON.get_or_init(|| std::env::args().any(|arg| arg == "--deterministic-step-budget")),
    }
}

/// `headless::proof_run` A/B only: 0 follows the startup flag, 1 forces it off, 2 forces it on.
/// Set and cleared around the comparison runs, so the default path never sees it.
pub(crate) static DETERMINISTIC_STEP_BUDGET_OVERRIDE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Publishes the pose the step just finished on. `start` is the player's
/// position when that step began.
pub fn publish_pose(player: &Player, start: glam::DVec3, voxel_scale: crate::fluid::VoxelScalePreset) {
    super::thread::publish(start, super::thread::Pose {
        pos: player.precise_pos,
        vel: player.vel,
        yaw: player.yaw,
        pitch: player.pitch,
        lift: player.precise_eye(voxel_scale) - player.precise_pos,
        roll: player.movement.camera_roll(),
        fov: player.movement.fov_kick_degrees(),
        ..Default::default()
    });
}

/// The pose to draw `alpha` of a step past the older of the two newest
/// published poses; none before the first step.
pub fn blend_pose(alpha: f32) -> Option<super::thread::Pose> {
    super::thread::latest().map(|[a, b]| super::thread::lerp(&a, &b, alpha))
}

/// How far to move the drawn camera from the player's stepped position, in
/// voxel units. `lead_seconds` is the part of a step the clock has banked.
/// Zero with `VOXEL_CAMERA_BLEND=0`, and zero when the newest published pose is
/// not where the player is now (moved outside a step, or no step yet). The
/// drawn camera trails by at most one step.
pub fn blend_offset(player: &Player, lead_seconds: f32) -> glam::DVec3 {
    let offset = blend_offset_inner(player, lead_seconds);
    *DRAWN_OFFSET.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = offset;
    offset
}

/// The camera offset the last drawn frame used, voxel units. Models that move
/// with the player (the express cabin) shift by it so they stay put around the eye.
static DRAWN_OFFSET: std::sync::Mutex<glam::DVec3> = std::sync::Mutex::new(glam::DVec3::ZERO);

pub fn drawn_offset() -> glam::DVec3 {
    *DRAWN_OFFSET.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn blend_offset_inner(player: &Player, lead_seconds: f32) -> glam::DVec3 {
    // In open space or on another body consecutive atlas poses sit on different home
    // turns (`planet::drawn_tick`), so a blend between them is not a path; draw the newest step.
    if !super::thread::blend_enabled() || player.void.is_some() || player.anchor.is_some() {
        return glam::DVec3::ZERO;
    }
    let Some([_, newest]) = super::thread::latest() else { return glam::DVec3::ZERO };
    if newest.pos != player.precise_pos {
        return glam::DVec3::ZERO;
    }
    let offset = blend_pose(lead_seconds / STEP_SECONDS)
        .map_or(glam::DVec3::ZERO, |pose| pose.pos + pose.lift - newest.pos - newest.lift);
    // A jump far beyond what the step's velocity explains is a teleport inside
    // the step (portal, respawn): draw it at once instead of sweeping across.
    let reach = f64::from(newest.vel.length() * STEP_SECONDS) * 4.0 + 2.0;
    if offset.is_finite() && offset.length() <= reach { offset } else { glam::DVec3::ZERO }
}

/// Camera roll (radians) and lens widening (degrees) to draw this frame:
/// blended between the two newest steps like the eye, so a wall-run lean or a
/// dash kick eases every frame. The stepped values when blending is off.
pub fn blend_view(player: &Player, lead_seconds: f32) -> (f32, f32) {
    let stepped = (player.movement.camera_roll(), player.movement.fov_kick_degrees());
    if !super::thread::blend_enabled() {
        return stepped;
    }
    match super::thread::latest() {
        Some([_, newest]) if newest.pos == player.precise_pos && newest.roll == stepped.0 => {
            blend_pose(lead_seconds / STEP_SECONDS)
                .filter(|p| p.roll.is_finite() && p.fov.is_finite())
                .map_or(stepped, |p| (p.roll, p.fov))
        }
        _ => stepped,
    }
}

/// Share of the newest step to draw stepped bodies at, on the camera's timeline:
/// the eye is `lerp(previous, newest, alpha)`, so a body drawn from its own two
/// step poses with this alpha moves every frame and stays put relative to the
/// ground the camera sees. 1 (the newest step) when camera blending is off.
pub fn drawn_alpha(lead_seconds: f32) -> f32 {
    if super::thread::blend_enabled() && lead_seconds.is_finite() {
        (lead_seconds / STEP_SECONDS).clamp(0.0, 1.0)
    } else {
        1.0
    }
}

/// CLI flag `--trace-subsystem-hash` (default off, read once): read-only digests of each 120 Hz stage's
/// state, taken right after that stage ran on the last fixed step. Never feeds the simulation.
pub mod stage_hash {
    use crate::{player::Player, world::{DayNightCycle, World}};
    use glam::IVec3;
    pub const COUNT: usize = 10;
    /// The last four split the `simulation` stage into its subsystems (same step, same point).
    pub const STAGES: [&str; COUNT] = ["expedition", "factory", "player", "adventure", "simulation", "day_night",
        "cellular", "rigid", "thermal", "environment"];
    /// Index of the first `simulation` sub-digest in `STAGES`.
    pub const SUBSYSTEM_FIRST: usize = 6;
    static LAST: std::sync::Mutex<[u64; COUNT]> = std::sync::Mutex::new([0; COUNT]);

    pub fn enabled() -> bool {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| determinism_diff() || std::env::args().any(|a| a == "--trace-subsystem-hash"))
    }

    /// CLI flag `--headless-determinism-diff` (default off, read once): turns stage digests on
    /// and makes every headless scenario run its `FrameSteps(1)` reference comparison.
    pub fn determinism_diff() -> bool {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| std::env::args().any(|a| a == "--headless-determinism-diff"))
    }

    /// CLI flag `--report-trace-divergence` (default off, read once): a `TraceMatches` check
    /// also prints every section's first diverging tick and its hash delta at the first
    /// diverging tick. Report only; pass/fail output is unchanged.
    pub fn report_trace_divergence() -> bool {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| std::env::args().any(|a| a == "--report-trace-divergence"))
    }

    /// Digests of the last step, in `STAGES` order (zero for a stage that did not run).
    pub fn last() -> [u64; COUNT] {
        LAST.lock().map_or([0; COUNT], |g| *g)
    }

    fn store(i: usize, h: u64) {
        if let Ok(mut g) = LAST.lock() && let Some(slot) = g.get_mut(i) { *slot = h; }
    }

    struct Fnv(u64);
    impl Fnv {
        fn new() -> Self { Self(0xcbf2_9ce4_8422_2325) }
        fn bytes(&mut self, bytes: &[u8]) {
            for &b in bytes {
                self.0 ^= u64::from(b);
                self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
        fn word(&mut self, w: u64) { self.bytes(&w.to_le_bytes()); }
    }

    pub(super) fn clear() {
        if let Ok(mut g) = LAST.lock() { *g = [0; COUNT]; }
    }

    pub(super) fn expedition(world: &World) {
        let mut h = Fnv::new();
        for r in world.expedition.resources { h.word(u64::from(r)); }
        h.word(u64::from(world.expedition.tool_tier));
        store(0, h.0);
    }

    pub(super) fn factory(world: &World) {
        let mut h = Fnv::new();
        let mut nodes: Vec<IVec3> = world.factory.nodes.keys().copied().collect();
        nodes.sort_unstable_by_key(|c| (c.y, c.z, c.x));
        h.word(nodes.len() as u64);
        for c in nodes {
            for v in [c.x, c.y, c.z] { h.bytes(&v.to_le_bytes()); }
            // Per-machine state, so a buffer/energy/progress-only divergence is attributed here.
            if let Some(n) = world.factory.nodes.get(&c) {
                for &r in n.input.iter().chain(n.output.iter()) { h.word(u64::from(r)); }
                for w in [n.energy, n.chemical, n.burn, n.progress, n.service_delivered, n.service_requested] {
                    h.word(u64::from(w));
                }
                h.word(n.service_energy);
                h.word(n.recipe.map_or(u64::MAX, |r| r as u64));
                h.word(n.lab_recipe.map_or(u64::MAX, u64::from));
            }
        }
        for r in world.expedition.resources { h.word(u64::from(r)); }
        store(1, h.0);
    }

    pub(super) fn player(player: &Player) {
        let mut h = Fnv::new();
        let p = player.precise_pos;
        for v in [p.x, p.y, p.z] { h.word(v.to_bits()); }
        for v in [player.vel.x, player.vel.y, player.vel.z, player.yaw, player.pitch] {
            h.word(u64::from(v.to_bits()));
        }
        store(2, h.0);
    }

    pub(super) fn adventure(world: &World) {
        let mut h = Fnv::new();
        let a = &world.adventure;
        h.word((a.hunger as f64).to_bits());
        h.word(a.wand as u64);
        h.word(a.sounds.len() as u64);
        h.word(u64::from(a.is_dead()));
        h.word(u64::from(a.health.to_bits()));
        h.word(u64::from(a.mana.to_bits()));
        // Enemies and projectiles (moved by this stage), in list order, so a creature- or
        // shot-only divergence is attributed to `adventure`.
        h.word(a.enemies.len() as u64);
        for e in &a.enemies {
            h.word(u64::from(e.id));
            h.word(u64::from(e.kind));
            for v in [e.pos.x, e.pos.y, e.pos.z, e.health] { h.word(u64::from(v.to_bits())); }
        }
        h.word(a.projectiles.len() as u64);
        for p in &a.projectiles {
            for v in [p.pos.x, p.pos.y, p.pos.z, p.velocity.x, p.velocity.y, p.velocity.z, p.life] {
                h.word(u64::from(v.to_bits()));
            }
            h.word(u64::from(p.spell));
            h.word(u64::from(p.hostile));
        }
        let inv = &world.inventory;
        for stack in inv.hotbar.iter().chain(inv.pack.iter()).chain(inv.equipment.iter()).flatten() {
            let (x, y) = stack.item.encode_u32();
            h.word(x as u64);
            h.word(y as u64);
            h.word(stack.count as u64);
        }
        h.word(world.vehicles.vehicles.len() as u64);
        for v in &world.vehicles.vehicles {
            h.word(v.id);
            h.word(v.kind as u64);
            for f in [
                v.pos.x, v.pos.y, v.pos.z,
                v.vel.x, v.vel.y, v.vel.z,
                v.yaw, v.pitch, v.roll,
                v.ang_vel.x, v.ang_vel.y, v.ang_vel.z,
            ] {
                h.word(u64::from(f.to_bits()));
            }
        }
        store(3, h.0);
    }

    pub(super) fn simulation(world: &World) {
        let mut h = Fnv::new();
        // CPU region mirror (cellular water/sand), as the trace's `water` section hashes it,
        // so a cell-only divergence is attributed to this stage too.
        if let Some(view) = &world.ca_view {
            h.bytes(&view.tick.to_le_bytes());
            h.bytes(bytemuck::cast_slice(&view.cells[..]));
        }
        let mut coords: Vec<IVec3> = world.chunks.keys().copied().collect();
        coords.sort_unstable_by_key(|c| (c.y, c.z, c.x));
        for c in coords {
            for v in [c.x, c.y, c.z] { h.bytes(&v.to_le_bytes()); }
            if let Some(chunk) = world.chunks.get(&c) {
                for &b in chunk.blocks.iter() { h.bytes(&(b as u16).to_le_bytes()); }
            }
        }
        // Rigid assemblies (moved by this stage), in list order, so a body-only divergence
        // that has not yet written blocks is still attributed to `simulation`.
        h.word(world.bodies.bodies.len() as u64);
        for b in &world.bodies.bodies {
            h.word(u64::from(b.id));
            for v in b.origin { h.bytes(&v.to_le_bytes()); }
            h.word(b.cells.len() as u64);
            for c in &b.cells { for v in c { h.bytes(&v.to_le_bytes()); } }
            h.word(u64::from(b.blocked));
        }
        // Sandbox rigid bodies (rigid.rs, `--rigid-step-budget` path), in body order, bit-exact,
        // so a capped-contact or settle-sleep divergence is attributed to `simulation`.
        h.word(world.sandbox.bodies.len() as u64);
        for b in &world.sandbox.bodies {
            h.word(b.occupied.len() as u64);
            for v in b.position.to_array().into_iter().chain(b.velocity.to_array()).chain(b.angular.to_array()) {
                h.word(u64::from(v.to_bits()));
            }
            h.word(u64::from(b.settle_time.to_bits()));
        }
        store(4, h.0);
        subsystems(world);
    }

    /// Per-subsystem digests of the `simulation` stage: cellular (region mirror and voxel
    /// blocks), rigid (assemblies and sandbox bodies), thermal (sparse heat lattice, sorted)
    /// and environment (patch clock and records). Read-only.
    fn subsystems(world: &World) {
        let mut cellular = Fnv::new();
        if let Some(view) = &world.ca_view {
            cellular.bytes(&view.tick.to_le_bytes());
            cellular.bytes(bytemuck::cast_slice(&view.cells[..]));
        }
        let mut coords: Vec<IVec3> = world.chunks.keys().copied().collect();
        coords.sort_unstable_by_key(|c| (c.y, c.z, c.x));
        for c in coords {
            for v in [c.x, c.y, c.z] { cellular.bytes(&v.to_le_bytes()); }
            if let Some(chunk) = world.chunks.get(&c) {
                for &b in chunk.blocks.iter() { cellular.bytes(&(b as u16).to_le_bytes()); }
            }
        }
        store(SUBSYSTEM_FIRST, cellular.0);

        let mut rigid = Fnv::new();
        rigid.word(world.bodies.bodies.len() as u64);
        for b in &world.bodies.bodies {
            rigid.word(u64::from(b.id));
            for v in b.origin { rigid.bytes(&v.to_le_bytes()); }
            rigid.word(b.cells.len() as u64);
            for c in &b.cells { for v in c { rigid.bytes(&v.to_le_bytes()); } }
            rigid.word(u64::from(b.blocked));
        }
        rigid.word(world.sandbox.bodies.len() as u64);
        for b in &world.sandbox.bodies {
            rigid.word(b.occupied.len() as u64);
            for v in b.position.to_array().into_iter().chain(b.velocity.to_array()).chain(b.angular.to_array()) {
                rigid.word(u64::from(v.to_bits()));
            }
            rigid.word(u64::from(b.settle_time.to_bits()));
        }
        store(SUBSYSTEM_FIRST + 1, rigid.0);

        let mut thermal = Fnv::new();
        let mut cells: Vec<_> = world.sandbox.cells.iter().map(|(k, c)| (*k, c.temperature, c.fuel, c.gas)).collect();
        cells.sort_unstable_by_key(|c| c.0);
        thermal.word(cells.len() as u64);
        for (k, t, f, g) in cells {
            for v in [k.0, k.1, k.2] { thermal.bytes(&v.to_le_bytes()); }
            thermal.word(u64::from(t.to_bits()));
            thermal.word(u64::from(f.to_bits()));
            thermal.word(u64::from(g));
        }
        store(SUBSYSTEM_FIRST + 2, thermal.0);

        let mut env = Fnv::new();
        let e = &world.environment;
        for w in [e.tick, e.target_tick, e.fixed_steps, e.serviced, e.blocked] { env.word(w); }
        env.word(e.patches.len() as u64);
        for p in e.patches.values() {
            env.word(u64::from(p.material as u16));
            env.word(u64::from(p.species));
            env.word(p.revision);
            env.word(p.last_tick);
        }
        env.word(e.sediment.len() as u64);
        for (_, w) in e.hydraulic_work.iter() { env.word(*w); }
        store(SUBSYSTEM_FIRST + 3, env.0);
    }

    pub(super) fn day_night(world: &World, day: &DayNightCycle) {
        let mut h = Fnv::new();
        h.word(u64::from(day.time_of_day().to_bits()));
        h.word(u64::from(day.day_index()));
        h.word(world.orbital.planet_tick as u64);
        store(5, h.0);
    }
}

pub enum Hook {
    BeforePlayer,
    BeforeAdventure,
}

#[derive(Default)]
pub struct Actions {
    pub cast: bool,
    pub cycle: bool,
    pub melee: bool,
}

/// The callback only supplies driver-specific input/review hooks. All gameplay
/// system calls and their fixed duration live here, rather than in stage names.
/// Movement kit cues (dash, slide, air jump, hard landing) into the shared
/// sound queue. Non-positional: they are the listener's own body.
fn movement_sounds(world: &mut World, player: &mut Player) {
    use crate::{audio::{Cue, Event}, player::movement as mv};
    let events = player.movement.take_events();
    if events == 0 {
        return;
    }
    let land_gain = (player.movement.fall_speed / 30.0).clamp(0.45, 1.0);
    for (bit, cue, gain, pitch) in [
        (mv::EVENT_DASH, Cue::Dash, 0.70, 1.0),
        (mv::EVENT_SLIDE, Cue::Slide, 0.55, 1.0),
        (mv::EVENT_AIR_JUMP, Cue::AirJump, 0.55, 1.0),
        (mv::EVENT_LAND, Cue::Land, land_gain, 0.95),
        // Wall run reuses the gritty slide bed, pitched up into a skid.
        (mv::EVENT_WALLRUN, Cue::Slide, 0.45, 1.35),
        (mv::EVENT_WALLJUMP, Cue::AirJump, 0.65, 0.85),
        // Slime gear: a wobbling gel boing; the sling's is tighter and higher.
        // A snap release also sets the air-jump bit, layering a puff over the boing.
        (mv::EVENT_BOUNCE, Cue::Boing, 0.60, 1.0),
        (mv::EVENT_SLING, Cue::Boing, 0.55, 1.35),
    ] {
        if events & bit != 0 && world.adventure.sounds.len() < 64 {
            world.adventure.sounds.push(Event { cue, pos: None, gain, pitch });
        }
    }
}

pub fn gameplay(
    world: &mut World,
    player: &mut Player,
    input: &mut Input,
    move_player: bool,
    mut hook: impl FnMut(Hook, &mut World, &mut Player, &mut Input) -> Actions,
) -> bool {
    // The development region owns an isolated application session. Unmigrated
    // factory/spell writers are suspended there, not run against its mirror.
    let mut trace=crate::gameplay_trace::Trace::new();
    let legacy = world.ca_view.is_none();
    let stage_hashes = stage_hash::enabled();
    if stage_hashes { stage_hash::clear(); }
    if legacy {
        world.mining_fractures.tick(STEP_SECONDS);
        world.expedition.tick(STEP_SECONDS);
        if stage_hashes { stage_hash::expedition(world); }
        // A world without the machines system never runs a factory tick.
        if world.rules.systems.automation() {
            world::factory::tick_power(world, STEP_SECONDS);
        } else {
            world::adventure::hedrons::advance_containment(world);
        }
    }
    trace.mark("factory-clock");
    if stage_hashes { stage_hash::factory(world); }
    hook(Hook::BeforePlayer, world, player, input);
    world.adventure.creative = world.rules.mode.creative_tools();
    let seated = move_player && crate::vehicle::drive_local(world, player, input, STEP_SECONDS);
    let riding = seated || legacy && (world::orbital::express::step(world, player, input, move_player)
        || world::travel::step(world, player, input, move_player, STEP_SECONDS));
    if move_player && !riding && !world.adventure.is_dead() {
        // Worn Kinetic greaves / boots gate the fast traversal. OR keeps any
        // grant a driver made (tests, reviews) on top of the gear.
        player.gear = world.inventory.mobility();
        player.gear.thrusters |= player.gear_override.thrusters;
        player.gear.wallrun |= player.gear_override.wallrun;
        player.glide.available = world.inventory.glide_frame();
        crate::player::traversal::prepare(world, player, input, STEP_SECONDS);
        if !world.rules.mode.flight() {
            // A cleared double-tap window can never toggle flight on.
            player.flying = false;
            player.jump_tap_timer = 0.0;
            if world.sample_config().is_hell() && player.anchor.take().is_some() {
                let scale = world.voxel_scale.meters();
                let mut feet = world.adventure.respawn_point
                    .filter(|p| p.is_finite()).map_or_else(|| world.suggested_spawn(), |p| p / scale);
                for _ in 0..32 {
                    let (lo, hi) = world::player_aabb(feet, world.voxel_scale, player.scale, 0.0);
                    if !world::collides_world(world, lo, hi) { break; }
                    feet.y = feet.y.floor() + 1.0;
                }
                player.pos = feet;
                player.precise_pos = feet.as_dvec3();
                player.vel = glam::Vec3::ZERO;
                player.gravity_frame = glam::Quat::IDENTITY;
                world.expedition.say("Returned to Hell: Flight Unavailable");
            }
        }
        let spectating = !world.rules.mode.interacts();
        if spectating {
            player.flying = true;
            player.fly_mode = crate::player::FlyMode::Noclip;
        }
        let before = world::portals::traverse::before(world, player);
        update_player(player, input, world, STEP_SECONDS);
        world::orbital::habitat::rim::collide(world, player);
        if player.manyfold_crossing == 0 && player.anchor.is_none() {
            world::portals::traverse::step(world, player, before);
        }
        crate::manyfold::weave::feedback(world, player);
        if legacy { crate::manyfold::undercroft::tick(world, player, STEP_SECONDS); }
        let scale = world.voxel_scale.meters();
        if player.anchor.is_none() && let Some(feet_m) = world.rules.border_clamp(player.pos * scale) {
            player.pos = feet_m / scale;
            player.precise_pos = player.pos.as_dvec3();
            player.anchor = None;
            player.gravity_frame = glam::Quat::IDENTITY;
            player.vel.x = 0.0;
            player.vel.z = 0.0;
        }
        if spectating {
            let _ = player.take_pending_harm();
        }
        if std::mem::take(&mut player.roll_spent) {
            let cost = crate::player::roll_hunger_cost(&world.inventory);
            let a = &mut world.adventure;
            a.hunger = (a.hunger - cost).max(0.0);
        }
        movement_sounds(world, player);
        // Environmental harm is decided by the player step and applied here, where
        // health lives. The host path runs this same call, so authority matches.
        if let Some((amount, cause)) = player.take_pending_harm() {
            let burning = matches!(cause, world::adventure::death::Cause::Contact(_));
            if !(burning && world.progression.effects.fire_immune()) {
                world.adventure.environment_damage(amount, cause);
            }
        }
    }
    trace.mark("player");
    if stage_hashes { stage_hash::player(player); }
    if legacy { world::mill::tick(world, player); }
    if legacy { world::industry::presentation::player_exposure(world, player, STEP_SECONDS); }
    let on_hell_moon = player.anchor.is_some() && world.sample_config().is_hell();
    let actions = if on_hell_moon { Actions::default() } else { hook(Hook::BeforeAdventure, world, player, input) };
    if legacy { world::orbital::cargo::tick(world, player); }
    trace.mark("input-hooks");
    if legacy {
        let mut gates = std::mem::take(&mut world.portals);
        gates.audit(world);
        world.portals = gates;
    }
    world.adventure.shield_raised = input.place_block && !player.traversal.sling;
    // Science-only world (magic switched off): the cast is refused before it
    // reaches the wand, so no mana is spent; say why once per press.
    if legacy && input.cast_pressed && world.adventure.wand != 0
        && world.rules.systems.discipline() == world::systems::Discipline::ScienceOnly
    {
        world.adventure.refuse_cast();
        world.expedition.say("Magic is off in this world");
    }
    let consumed = legacy
        && world::adventure::tick(
            world,
            player,
            STEP_SECONDS,
            actions.cast && world.rules.systems.magic(),
            actions.cycle,
            actions.melee,
        );
    trace.mark("adventure");
    if stage_hashes { stage_hash::adventure(world); }
    crate::player::viewmodel::tick(player, world, input, STEP_SECONDS);
    world::pickups::tick(world, player, STEP_SECONDS);
    world::entity_transport::tick(world, STEP_SECONDS);
    trace.mark("viewmodel-pickup");
    input.cast_pressed = false;
    input.dash_pressed = false;
    input.cycle_spell = false;
    input.place_pressed = false;
    input.break_pressed = false;
    consumed
}

pub fn finish(
    sim: &mut WorldSimulation,
    world: &mut World,
    player: &Player,
    day: &mut DayNightCycle,
    blocks: &mut HashSet<IVec3>,
    chunks: &mut HashSet<IVec3>,
    budget: Budget,
    settle: bool,
    advance_day: bool,
) {
    // `--deterministic-step-budget` (default off): the window and multiplayer drivers get the
    // same per-step counted quota as headless, so grouped frames drop the shared wall deadline.
    let budget = if deterministic_step_budget() {
        if !world.rules.systems.enabled("fixed_step_sim_quota") {
            world.rules.systems.set("fixed_step_sim_quota", true);
        }
        Budget::UNBOUNDED
    } else {
        budget
    };
    let mut trace=crate::gameplay_trace::Trace::new();
    world.environment.player_edit=false;
    let local = crate::planet::local_time(
        world.world_type,
        player.precise_eye(world.voxel_scale) * world.voxel_scale.meters() as f64,
        day,
    );
    world.sandbox.climate.sync(world.sample_config(), local, day.cloud_controls().coverage);
    let air = day.cloud_controls();
    world.sandbox.climate.set_air_motion(air.wind_speed, crate::simulation::storms::precipitation(air.cumulonimbus));
    if world.ca_view.is_none() {
        let eye = player.eye(world.voxel_scale) * world.voxel_scale.meters();
        #[cfg(feature = "multiplayer")]
        let hosted = world.network_host;
        #[cfg(not(feature = "multiplayer"))]
        let hosted = false;
        if !hosted { world::fittings::step(world, player, blocks, chunks); }
        world::block_data::tnt::tick(world, eye, blocks, chunks, budget);
        world::stations::brewing::tick(world);
        world::volcanism::tick(world, eye, day, blocks, chunks);
    }
    world.sandbox.climate.set_day_index(day.day_index());
    // The seasonal grade and the clock follow the year where the player stands.
    day.set_local_season(world.sandbox.climate.season_at(player.pos.floor().as_ivec3()));
    static HEAT_ENV: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *HEAT_ENV.get_or_init(|| std::env::var_os("AXIOM_HEAT_INTEGER").is_some_and(|v| v == "1"))
        && !world.sandbox.heat_integer
    {
        world.sandbox.heat_integer = true;
        // Fire source: a small hot cube under the player, seeded once.
        let c = (player.eye(world.voxel_scale) * world.voxel_scale.meters()).floor().as_ivec3();
        for dx in -2..=2 {
            for dy in -2..=0 {
                for dz in -2..=2 {
                    world.sandbox.heat_field.set((c.x + dx, c.y + dy - 1, c.z + dz), 4000);
                }
            }
        }
    }
    if world.sandbox.heat_integer {
        world.sandbox.heat_field.heat_step(0, world.activity.tick as u64);
        if world.activity.tick % 1200 == 0 {
            eprintln!(
                "heat_field tick={} cells={} digest={:016x}",
                world.activity.tick,
                world.sandbox.heat_field.len(),
                world.sandbox.heat_field.digest()
            );
        }
    }
    trace.mark("pre-weather");
    // Measurement only, quota on or off: the wall time never feeds the simulation.
    let storm_t0 = std::time::Instant::now();
    super::storms::tick(world, player, day, budget);
    super::storms::note_storm_step_us(u64::try_from(storm_t0.elapsed().as_micros()).unwrap_or(u64::MAX));
    trace.mark("storms");
    crate::manyfold::tick(world, player, STEP_SECONDS, blocks, chunks);
    trace.mark("manyfold");
    world::chests::carry_tick(world, player.pos, player.forward_dir(), blocks, chunks);
    trace.mark("chests-carry");
    world::lightless_life::tick(world, player, day, STEP_SECONDS);
    trace.mark("lightless-life");
    world::orbital::habitat::tick(world, player);
    // Orbital pass chart: fixed-step refresh under `deterministic_orbital_passes` only.
    world::orbital::passes::tick(world, day, player.pos * world.voxel_scale.meters());
    trace.mark("habitat");
    world::orbital::habitat::rim::refresh(world, player, day);
    trace.mark("realm-and-habitat");
    if world.ca_view.is_none() { world::industry::tick(world, player, day, budget, blocks, chunks); }
    trace.mark("industrial-air");
    // Measurement only (no branch reads it): time the cellular step while a drainage budget is on.
    let timed = (crate::simulation::cellular_drainage_budget() != 0 || crate::simulation::water_transfer_quota() != 0)
        .then(std::time::Instant::now);
    sim.update(world, player, STEP_SECONDS, blocks, chunks, budget);
    if let Some(started) = timed {
        // Each recorder gates itself on its own switch; measurement only, never read back.
        let us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
        crate::simulation::note_drainage_step_us(us);
        crate::simulation::note_water_transfer_step_us(us);
    }
    crate::simulation::drainage_settle_step(world.activity.tick);
    crate::simulation::water_quota_begin_tick(world.activity.tick);
    super::cellular::drainage_film_tick(world.activity.tick, world.activity.water_stats.moved_ul, blocks, chunks);
    world::workshop::tick(world);
    trace.mark("world-simulation");
    if settle {
        sim.settle(world);
    }
    let stage_hashes = stage_hash::enabled();
    if stage_hashes { stage_hash::simulation(world); }
    if advance_day && world.rules.daylight_cycle && sim.authority_error.is_none() {
        day.advance(STEP_SECONDS * world::ambience::planet_day_rate(world));
    }
    world.orbital.placed_tick = world.orbital.planet_tick;
    world.orbital.planet_tick = crate::planet::tick_of(day);
    if sim.authority_error.is_none() {world.orbital.dynamics.tick(world.seed,day,STEP_SECONDS);}
    let orbital = &mut world.orbital;
    if orbital.station_run.fixed_step(&mut orbital.station) {
        // VOXEL_MODULAR_STATIONS=1: stepped on its divider above.
    } else if world.rules.systems.enabled("space") && !world.orbital.station.modules.is_empty() {
        world.orbital.station.tick_pressure(1);
    }
    trace.mark("orbital");
    if stage_hashes { stage_hash::day_night(world, day); }
    world.publish_changes(blocks, chunks);
}
