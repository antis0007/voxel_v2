//! Presentation springs driven by fixed-step player and equipment state.
use crate::mesh::models::fingers::{self, Fingers};
use glam::Vec2;

pub mod clips;

#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spring {
    pub value: Vec2,
    velocity: Vec2,
}

impl Spring {
    pub fn step(&mut self, target: Vec2, rate: f32, dt: f32) {
        if !target.is_finite() || !dt.is_finite() || dt <= 0.0 { return; }
        let delta = self.value - target;
        let impulse = self.velocity + delta * rate;
        let decay = (-rate * dt).exp();
        self.value = target + (delta + impulse * dt) * decay;
        self.velocity = (self.velocity - impulse * rate * dt) * decay;
    }
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub sway: Spring,
    pub aim: f32,
    pub inspect: f32,
    pub interact: f32,
    pub equip: f32,
    pub gait: f32,
    pub speed: f32,
    pub hit: f32,
    pub fidget: f32,
    /// Seconds into the mining chop clip; 0 at rest.
    #[serde(default)]
    pub mine: f32,
    pub sky: f32,
    pub tier: u32,
    pub seed: u32,
    previous_angles: Vec2,
    previous_health: f32,
    idle: f32,
    interaction_time: f32,
    #[serde(skip)]
    mine_queued: bool,
    /// Cumulative chop contacts, also used by audio when several ticks run in one frame.
    #[serde(skip)]
    pub mine_contacts: u32,
    /// One-shot clip on the held item and its time in clip seconds.
    #[serde(skip)]
    pub clip: Option<(clips::Name, f32)>,
    /// Eased finger openness of the main hand (see `mesh::models::fingers`).
    #[serde(skip)]
    pub fingers: Fingers,
    #[serde(skip)]
    breath: f32,
    #[serde(skip)]
    move_blend: f32,
    #[serde(skip)]
    move_phase: f32,
    #[serde(skip)]
    move_sprint: bool,
    #[serde(skip)]
    equip_time: f32,
    #[serde(skip)]
    held_seen: Option<crate::world::inventory::Item>,
    /// Contact pause in clip seconds, held for this stroke's recovery.
    #[serde(skip)]
    hit_stop: f32,
    #[serde(skip)]
    landed_seen: u32,
    sky_clock: f32,
    sky_target: f32,
    initialized: bool,
    /// Rapid-fire tip heat, 0..1; only builds when the comfort switch is on.
    #[serde(skip)]
    pub heat: f32,
    #[serde(skip)]
    cast_seen: bool,
}

impl Default for State {
    fn default() -> Self {
        Self { sway: Spring::default(), aim: 0.0, inspect: 0.0, interact: 0.0,
            equip: 0.0, gait: 0.0, speed: 0.0, hit: 0.0, fidget: 0.0, mine: 0.0, sky: 1.0,
            tier: 0, seed: 0, previous_angles: Vec2::ZERO, previous_health: 100.0,
            idle: 0.0, interaction_time: 0.0, mine_queued: false, mine_contacts: 0, clip: None, fingers: Fingers::CLOSED, breath: 0.0, move_blend: 0.0, move_phase: 0.0, move_sprint: false, equip_time: 0.0, held_seen: None, hit_stop: 0.0, landed_seen: 0, sky_clock: 0.0, sky_target: 1.0, initialized: false, heat: 0.0, cast_seen: false }
    }
}

impl State {
    pub(super) fn checkpoint_valid(&self) -> bool {
        self.sway.value.is_finite() && self.sway.velocity.is_finite()
            && self.previous_angles.is_finite()
            && [self.aim, self.inspect, self.interact, self.equip, self.gait, self.speed,
                self.hit, self.fidget, self.mine, self.sky, self.previous_health, self.idle,
                self.interaction_time, self.sky_clock, self.sky_target, self.heat]
                .into_iter().all(f32::is_finite)
    }
}

impl State {
    /// Authored walk/sprint loop scaled by the move blend; None when a clip plays or standing.
    pub fn move_pose(&self) -> Option<clips::Pose> {
        let w = self.move_blend.clamp(0.0, 1.0);
        if self.clip.is_some() || !(w > 0.0) { return None; }
        let m = clips::move_clip(self.move_sprint)?.sample(self.move_phase);
        Some(clips::Pose { offset: m.offset * w, rotation: glam::Quat::IDENTITY.slerp(m.rotation, w), strike: 0.0 })
    }

    /// Held-item pose: idle breathing under the active clip, or a benchmark review clip.
    pub fn pose(&self, style: clips::MeleeStyle) -> clips::Pose {
        let mut idle = clips::Name::Idle.clip().sample(self.breath);
        if self.move_blend > 0.0 && self.clip.is_none() {
            if let Some(clip) = clips::move_clip(self.move_sprint) {
                let m = clip.sample(self.move_phase);
                let w = self.move_blend.clamp(0.0, 1.0);
                idle = idle.then(clips::Pose { offset: m.offset * w, rotation: glam::Quat::IDENTITY.slerp(m.rotation, w), strike: 0.0 });
            }
        }
        clips::review().or(self.clip).map_or(idle, |(name, t)| idle.then(name.presentation(t, style)))
    }
}

fn approach(value: &mut f32, target: f32, rate: f32, dt: f32) {
    *value += (target - *value) * (1.0 - (-rate * dt).exp());
}

pub fn tick(player: &mut super::Player, world: &crate::world::World,
    input: &super::Input, dt: f32) {
    if !dt.is_finite() || dt <= 0.0 { return; }
    let scale = world.voxel_scale.meters();
    let velocity = player.vel * scale;
    let speed = if player.on_ground { velocity.xz().length() } else { 0.0 };
    // Body inertia: the held kit trails strafes, rises in a fall and dips on a jump.
    let inertia = (Vec2::new(-velocity.dot(player.right_dir()) * 0.0025, -velocity.y * 0.0022))
        .clamp(Vec2::splat(-0.02), Vec2::splat(0.02));
    let angles = Vec2::new(player.yaw, player.pitch);
    if !angles.is_finite() || !speed.is_finite() { return; }
    let eye = player.eye(world.voxel_scale).floor().as_ivec3();
    let held = crate::mesh::models::held_item::held(world, player);
    let sway_rate = crate::mesh::models::held_item::sway_rate(held);
    let adv = &world.adventure;
    let swing = adv.swing();
    let grip_item = if swing > 0.0 { crate::mesh::models::held_item::swung(world, held) } else { held };
    let grip_target = fingers::review_override()
        .unwrap_or_else(|| {
            if swing > 0.0 && grip_item.is_none() { Fingers::CLOSED }
            else { fingers::preset(crate::mesh::models::held_item::grip(grip_item)) }
        });
    let state = &mut player.viewmodel;
    if !state.initialized {
        state.previous_angles = angles;
        state.previous_health = adv.health;
        state.held_seen = held;
        state.equip_time = clips::Name::Equip.clip().duration;
        state.fingers = grip_target;
        state.initialized = true;
    }
    if state.held_seen != held {
        state.held_seen = held;
        state.equip_time = 0.0;
    }
    state.equip_time = (state.equip_time + dt).min(clips::Name::Equip.clip().duration);
    let mut turn = angles - state.previous_angles;
    turn.x = (turn.x + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
        - std::f32::consts::PI;
    state.previous_angles = angles;
    let target = (-turn / dt * 0.007).clamp(Vec2::splat(-0.035), Vec2::splat(0.035))
        + if inertia.is_finite() { inertia } else { Vec2::ZERO };
    state.sway.step(target * crate::comfort::camera_motion(), sway_rate, dt);
    approach(&mut state.speed, speed.min(14.0), 10.0, dt);
    let sway_on = crate::comfort::moving_item_sway() && speed > 0.5;
    state.move_sprint = input.sprint;
    state.move_blend = if sway_on { (state.move_blend + dt / 0.15).min(1.0) } else { (state.move_blend - dt / 0.15).max(0.0) };
    if sway_on { state.move_phase += dt; }
    state.fingers.approach(grip_target, fingers::PRESETS.ease_rate, dt);
    state.gait = (state.gait + speed * dt * 1.8).rem_euclid(std::f32::consts::TAU);
    let wand_held = adv.wand > 0 && swing <= 0.0;
    if adv.wand > 0 {
        if state.seed != adv.loadout.seed && state.tier != 0 { state.equip = 0.0; }
        state.tier = adv.wand;
        state.seed = adv.loadout.seed;
    }
    approach(&mut state.equip, u8::from(wand_held) as f32, 12.0, dt);
    approach(&mut state.aim, u8::from(wand_held && input.cast_spell) as f32, 11.0, dt);
    approach(&mut state.inspect,
        u8::from(wand_held && input.inspect_equipment && speed < 0.3 && !adv.casting()) as f32, 8.0, dt);
    let use_clip = clips::Name::Use.clip();
    if input.interact { state.interaction_time = use_clip.duration; }
    state.interaction_time = (state.interaction_time - dt).max(0.0);
    approach(&mut state.interact, u8::from(state.interaction_time > 0.0) as f32, 14.0, dt);
    let casting_now = adv.casting();
    if crate::comfort::rapid_fire_heat() {
        if casting_now && !state.cast_seen { state.heat = (state.heat + 0.25).min(1.0); }
        state.heat = (state.heat - dt / 1.5).max(0.0);
    } else {
        state.heat = 0.0;
    }
    state.cast_seen = casting_now;
    let chop = clips::Name::Chop.clip();
    if swing > 0.0 || adv.casting() {
        state.mine = 0.0;
        state.mine_queued = false;
    } else {
        state.mine_queued |= input.break_pressed;
        let previous = state.mine;
        let repeat = input.break_block || state.mine_queued;
        let next = previous + dt;
        state.mine = if previous == 0.0 && repeat {
            state.mine_queued = false;
            next
        } else if previous > 0.0 && next <= chop.duration {
            next
        } else if previous > 0.0 && repeat {
            state.mine_queued = false;
            next - chop.duration
        } else {
            0.0
        };
        if let Some(contact) = chop.impact
            && (previous < contact && next >= contact && (previous > 0.0 || repeat)
                || next >= chop.duration && state.mine >= contact)
        {
            state.mine_contacts = state.mine_contacts.wrapping_add(1);
        }
    }
    let landed = adv.melee_landed != state.landed_seen;
    state.landed_seen = adv.melee_landed;
    state.breath = (state.breath + dt).rem_euclid(clips::Name::Idle.clip().duration);
    let equip_clip = clips::Name::Equip.clip();
    state.clip = if swing > 0.0 {
        let stroke = clips::Name::stroke(adv.backswing(), adv.finisher(), adv.heavy_swing());
        if state.clip.is_none_or(|(previous, _)| previous != stroke) {
            state.hit_stop = 0.0;
        }
        let clip = stroke.clip();
        let mut time = (1.0 - swing) * clip.duration;
        if let Some(impact) = clip.impact {
            let recovery = clip.duration - impact;
            if landed {
                let pause = match stroke {
                    clips::Name::HeavySlam => 0.085,
                    clips::Name::HeavyForehand | clips::Name::HeavyBackhand => 0.065,
                    _ => 0.05,
                };
                state.hit_stop = (pause * clip.duration / adv.swing_duration()).min(recovery * 0.5);
            }
            if state.hit_stop > 0.0 {
                // Hold the authored contact pose, then fit recovery into the remaining cooldown.
                let progress = ((time - impact - state.hit_stop) / (recovery - state.hit_stop))
                    .clamp(0.0, 1.0);
                // Blend out of the freeze before returning to the authored recovery speed.
                let release = (progress / 0.18).min(1.0);
                time = impact + recovery * progress * release * (2.0 - release);
            }
        }
        Some((stroke, time))
    } else if state.mine > 0.0 {
        Some((clips::Name::Chop, state.mine))
    } else if state.interaction_time > 0.0 {
        Some((clips::Name::Use, use_clip.duration - state.interaction_time))
    } else if state.equip_time < equip_clip.duration {
        Some((clips::Name::Equip, state.equip_time))
    } else { None };
    let loss = (state.previous_health - adv.health).max(0.0);
    state.previous_health = adv.health;
    state.hit = (state.hit * (-12.0 * dt).exp() + loss * 0.025).min(1.0);
    state.idle = if speed > 0.2 || adv.casting() || input.inspect_equipment { 0.0 }
        else { state.idle + dt };
    let fidget_time = (state.idle - 16.0).rem_euclid(32.0);
    state.fidget = if state.idle > 16.0 && fidget_time < 1.8 {
        (fidget_time / 1.8 * std::f32::consts::PI).sin().powi(2)
    } else { 0.0 };
    // A bounded roof query prevents full outdoor ambient on a hand in a cave.
    state.sky_clock -= dt;
    if state.sky_clock <= 0.0 {
        state.sky_clock = 0.125;
        let reach = (24.0 / scale).ceil().clamp(1.0, 96.0) as i32;
        let mut column = world.column_reader(eye.x, eye.z);
        let covered = (1..=reach).any(|dy| column(eye.y + dy).is_opaque());
        state.sky_target = if covered { 0.06 } else { 1.0 };
    }
    approach(&mut state.sky, state.sky_target, 6.0, dt);
}

use glam::Vec3Swizzles;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewmodel_spring_is_partition_independent_and_finite() {
        let target = Vec2::new(0.03, -0.02);
        let mut a = Spring::default();
        let mut b = Spring::default();
        for _ in 0..60 { a.step(target, 16.0, 1.0/60.0); }
        for _ in 0..240 { b.step(target, 16.0, 1.0/240.0); }
        assert!(a.value.distance(b.value) < 1e-6);
        let before = a.value;
        a.step(Vec2::splat(f32::NAN), 16.0, 0.01);
        a.step(target, 16.0, f32::NAN);
        assert_eq!(a.value, before);
    }

    #[test]
    fn mining_animates_immediately_and_settles_on_release() {
        let world = crate::world::World::new(
            crate::world::WorldType::Superflat,
            crate::fluid::VoxelScalePreset::OneMeter,
        );
        let mut player = crate::player::Player::new();
        let mut input = crate::player::Input { break_block: true, ..Default::default() };
        tick(&mut player, &world, &input, 1.0 / 120.0);
        // The chop clip starts on the first tick.
        assert!(player.viewmodel.mine != 0.0);
        input.break_block = false;
        for _ in 0..120 {
            tick(&mut player, &world, &input, 1.0 / 120.0);
        }
        assert!(player.viewmodel.mine.abs() < 1e-5);
    }
}
