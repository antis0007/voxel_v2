//! Fast traversal layered on the walk controller, after Mycopunk's movement
//! kit: slide, slide-jump, dash / air dash, air jumps and carried momentum.
//!
//! Tunables are metres and seconds; `update_player_local` converts them with
//! `speed_blocks` / `acceleration_blocks` so every voxel scale feels the same.
//! Below walk speed nothing here changes the old controller: `carry_momentum`
//! is the previous lerp exactly, so ordinary walking is bit-identical.
use glam::Vec2;

/// Horizontal speed needed to start a slide (sprint is 8.5, walk 5.5).
pub const SLIDE_MIN_SPEED: f32 = 4.5;
/// A slide never starts slower than this, so a jog still gets a real slide (Ultrakill).
pub const SLIDE_FLOOR_SPEED: f32 = 9.5;
/// Seconds after a boosted slide before the next one boosts again (Titanfall
/// slide-boost cooldown): chained slides keep speed but cannot farm it.
pub const SLIDE_BOOST_COOLDOWN: f32 = 1.6;
/// Low-friction opening of a slide, seconds, and its friction (1/s).
pub const SLIDE_GLIDE_TIME: f32 = 0.45;
pub const SLIDE_GLIDE_FRICTION: f32 = 0.2;
/// Speed added when a slide starts.
pub const SLIDE_BOOST: f32 = 3.0;
/// A slide start never pushes speed past this (it keeps a faster entry).
pub const SLIDE_MAX_SPEED: f32 = 14.0;
/// Exponential slide friction, 1/s. Ice multiplies it by its grip.
pub const SLIDE_FRICTION: f32 = 0.95;
/// The slide ends below this speed.
pub const SLIDE_END_SPEED: f32 = 3.5;
pub const SLIDE_MAX_TIME: f32 = 3.0;
pub const SLIDE_COOLDOWN: f32 = 0.2;
/// Speed a slide gains per second while dropping down steps, and the cap it gains toward.
pub const SLIDE_SLOPE_ACCEL: f32 = 10.0;
pub const SLIDE_SLOPE_MAX_SPEED: f32 = 18.0;
/// How fast the slide direction turns toward the held direction, 1/s.
pub const SLIDE_STEER: f32 = 4.5;
/// Forward speed a jump out of a slide adds.
pub const SLIDE_JUMP_FORWARD: f32 = 2.5;
/// Eye drop below the crouch while sliding, metres at body scale 1.
pub const SLIDE_EYE_DROP_M: f32 = 0.55;
/// Slide pose easing, 1/s: a quick drop in, a softer rise back to the crouch.
pub const SLIDE_POSE_IN: f32 = 20.0;
pub const SLIDE_POSE_OUT: f32 = 6.5;
/// The crouch is held until the slide pose has risen past this.
pub const SLIDE_POSE_CROUCH_HOLD: f32 = 0.02;

pub const DASH_SPEED: f32 = 16.0;
pub const DASH_TIME: f32 = 0.16;
pub const DASH_COOLDOWN: f32 = 0.75;
/// Dashes available per landing; one ground dash or one air dash.
pub const DASH_CHARGES: u8 = 1;

/// Extra jumps per airtime.
pub const AIR_JUMPS: u8 = 1;
/// Air jump launch speed as a fraction of the ground jump.
pub const AIR_JUMP_FACTOR: f32 = 0.9;

/// Horizontal speed cap by gear. Bare legs top out at a slide-jump; greaves
/// allow a full dash; boots allow strafe and wall-run chains (Quake, Titanfall).
pub const BASE_SPEED_CAP: f32 = 14.0;
pub const THRUSTER_SPEED_CAP: f32 = 17.0;
pub const MOMENTUM_SPEED_CAP: f32 = 24.0;

pub fn speed_cap(gear: crate::world::inventory::Mobility) -> f32 {
    if gear.wallrun {
        MOMENTUM_SPEED_CAP
    } else if gear.thrusters {
        THRUSTER_SPEED_CAP
    } else {
        BASE_SPEED_CAP
    }
}

// Wall run (Titanfall): kinetic boots, airborne, holding forward, fast, with a
// wall alongside. Gravity is nearly cancelled for a while, then returns.
pub const WALL_PROBE: f32 = 0.25;
pub const WALLRUN_MIN_SPEED: f32 = 6.0;
pub const WALLRUN_END_SPEED: f32 = 4.0;
pub const WALLRUN_SPEED: f32 = 10.5;
pub const WALLRUN_ACCEL: f32 = 6.0;
pub const WALLRUN_MAX_TIME: f32 = 1.75;
/// Low-gravity phase before gravity ramps back to full at `WALLRUN_MAX_TIME`.
pub const WALLRUN_HOLD: f32 = 0.9;
pub const WALLRUN_GRAVITY: f32 = 0.12;
/// Upward speed given when a run starts, so catching a wall feels like a lift.
pub const WALLRUN_LIFT: f32 = 1.5;
/// A body falling faster than this slips past the wall instead of catching it.
pub const WALLRUN_MAX_FALL: f32 = 9.0;
pub const WALLRUN_COOLDOWN: f32 = 0.3;
/// Speed away from the wall a wall jump adds.
pub const WALLJUMP_PUSH: f32 = 6.5;
/// Seconds a run survives without wall contact, so a block seam, a missing
/// brick or a doorway gap does not drop the runner.
pub const WALL_GRACE: f32 = 0.15;
/// Seconds after a clean landing during which ground decay eases from the air
/// rate up to the full ground rate (Mycopunk-style landing momentum).
pub const LAND_CARRY_TIME: f32 = 0.35;

// Air strafing (Quake / Source `PM_AirAccelerate`): above move speed in the
// air, acceleration is only added along the wish direction up to this small
// wish speed, so turning with the mouse while strafing gains speed.
pub const AIR_STRAFE_WISH: f32 = 0.9;
pub const AIR_STRAFE_ACCEL: f32 = 12.0;
/// Camera lean into a ground strafe at sprint speed, radians, and while sliding.
pub const STRAFE_ROLL: f32 = 0.022;
pub const SLIDE_STRAFE_ROLL: f32 = 0.05;

/// Camera sink on landing, metres, from the fall speed (m/s); soft hops barely dip.
pub fn landing_dip(fall_speed: f32) -> f32 {
    (((fall_speed - 3.0) * 0.016).max(0.0)).min(0.22)
}
/// Camera sink on a wall-jump push-off, metres.
pub const WALLJUMP_DIP: f32 = 0.06;
/// Camera lean away from the wall while running it, radians (Titanfall).
pub const WALLRUN_ROLL: f32 = 0.16;
/// Above walk speed, how fast carried speed bleeds off, m/s².
pub const AIR_MOMENTUM_DECAY: f32 = 0.6;
pub const GROUND_MOMENTUM_DECAY: f32 = 18.0;

/// Extra field of view, degrees, while dashing / sliding.
pub const DASH_FOV_KICK: f32 = 8.0;
pub const SLIDE_FOV_KICK: f32 = 4.0;
/// Sprint widens the lens a little (Minecraft / Apex), separately from the
/// dash kick so plain sprinting never turns on the speed-line boost.
pub const SPRINT_FOV_KICK: f32 = 5.0;
/// Extra lens and speed-line strength as carried speed nears the gear cap
/// (Titanfall chains read as speed, not just as numbers).
pub const MOMENTUM_FOV_KICK: f32 = 7.0;
pub const MOMENTUM_BOOST: f32 = 0.7;

// Sprint latch (Minecraft / Apex): once started, sprint holds while forward
// is held, until sneak, a back press or a wall stops the body.
/// Second forward press within this window starts a sprint (Minecraft).
pub const DOUBLE_TAP_WINDOW: f32 = 0.28;
/// A latched sprint ends when blocked below this fraction of walk speed.
pub const SPRINT_STALL_FRACTION: f32 = 0.35;
/// Forward speed a jump out of a sprint adds (Minecraft sprint-jump).
pub const SPRINT_JUMP_FORWARD: f32 = 0.8;
/// Airtime after which landing with sneak held drops straight into a slide (Apex).
pub const LAND_SLIDE_AIRTIME: f32 = 0.12;

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Movement {
    pub sliding: bool,
    pub slide_time: f32,
    pub slide_cooldown: f32,
    /// Remaining dash time; velocity is held while it is positive.
    pub dash_time: f32,
    pub dash_cooldown: f32,
    pub dash_charges: u8,
    /// The running dash started in the air, so gravity is suspended.
    pub air_dash: bool,
    pub air_jumps_used: u8,
    pub sneak_was_down: bool,
    fov_kick: f32,
    /// Camera roll in radians: leans away from a wall being run.
    roll: f32,
    /// One-shot cues raised this step (`EVENT_*` bits), drained by
    /// `take_events` into the sound queue after the player update.
    events: u8,
    /// Fastest downward speed (m/s) during the current airtime, for landings.
    pub fall_speed: f32,
    pub wallrunning: bool,
    pub wallrun_time: f32,
    pub wallrun_cooldown: f32,
    /// Horizontal normal of the wall being run, pointing away from it.
    pub wall_normal: Vec2,
    /// Remaining contact-loss allowance for the current run. Transient.
    #[serde(skip)]
    pub wall_grace: f32,
    /// Remaining landing carry, seconds. Transient.
    #[serde(skip)]
    pub land_carry: f32,
    /// Sprint is latched on (see `update_sprint`). Transient.
    #[serde(skip)]
    pub sprint_latched: bool,
    /// Eased sprint lens widening, degrees. Transient.
    #[serde(skip)]
    sprint_kick: f32,
    /// Seconds since forward was last released; double-tap detection. Transient.
    #[serde(skip)]
    forward_released_for: f32,
    #[serde(skip)]
    forward_was_down: bool,
    /// Seconds a latched sprint has been held back below stall speed. Transient.
    #[serde(skip)]
    stall_time: f32,
    /// A sneak/slide interrupted a sprint; releasing it resumes (Apex). Transient.
    #[serde(skip)]
    sprint_resume: bool,
    /// 0..1 carried speed above sprint toward the gear cap. Transient.
    #[serde(skip)]
    momentum: f32,
    /// Remaining slide-boost cooldown, seconds. Transient.
    #[serde(skip)]
    pub slide_boost_cooldown: f32,
    /// Seconds airborne in the current airtime. Transient.
    #[serde(skip)]
    pub air_time: f32,
    /// This step touched down after at least `LAND_SLIDE_AIRTIME`. Transient.
    #[serde(skip)]
    pub just_landed: bool,
    /// 0..1 eased slide posture for the eye drop below the crouch. Transient.
    #[serde(skip)]
    pub slide_pose: f32,
    /// Rising out of a slide toward standing (sneak released). Transient.
    #[serde(skip)]
    pub slide_rise: bool,
}

pub const EVENT_DASH: u8 = 1;
pub const EVENT_SLIDE: u8 = 2;
pub const EVENT_AIR_JUMP: u8 = 4;
pub const EVENT_LAND: u8 = 8;
pub const EVENT_WALLRUN: u8 = 16;
pub const EVENT_WALLJUMP: u8 = 32;
/// Slime rebound off a floor or wall.
pub const EVENT_BOUNCE: u8 = 64;
/// Slime sling release; a full draw layers the snap cue over the boing.
pub const EVENT_SLING: u8 = 128;
pub const EVENT_SLING_SNAP: u8 = EVENT_SLING | EVENT_AIR_JUMP;
/// Downward speed (m/s) above which a landing is heavy enough to thump.
pub const HARD_LANDING_SPEED: f32 = 11.0;

impl Default for Movement {
    fn default() -> Self {
        Self::new()
    }
}

impl Movement {
    pub(super) fn checkpoint_valid(&self) -> bool {
        [self.slide_time, self.slide_cooldown, self.dash_time, self.dash_cooldown,
            self.fov_kick, self.roll, self.fall_speed, self.wallrun_time,
            self.wallrun_cooldown, self.wall_grace, self.land_carry, self.sprint_kick,
            self.air_time, self.momentum, self.slide_boost_cooldown, self.slide_pose].into_iter().all(f32::is_finite)
            && self.wall_normal.is_finite()
    }
    pub fn new() -> Self {
        Self {
            sliding: false,
            slide_time: 0.0,
            slide_cooldown: 0.0,
            dash_time: 0.0,
            dash_cooldown: 0.0,
            dash_charges: DASH_CHARGES,
            air_dash: false,
            air_jumps_used: 0,
            sneak_was_down: false,
            fov_kick: 0.0,
            roll: 0.0,
            events: 0,
            fall_speed: 0.0,
            wallrunning: false,
            wallrun_time: 0.0,
            wallrun_cooldown: 0.0,
            wall_normal: Vec2::ZERO,
            wall_grace: WALL_GRACE,
            land_carry: 0.0,
            sprint_latched: false,
            sprint_kick: 0.0,
            forward_released_for: f32::INFINITY,
            forward_was_down: false,
            stall_time: 0.0,
            sprint_resume: false,
            momentum: 0.0,
            slide_boost_cooldown: 0.0,
            air_time: 0.0,
            just_landed: false,
            slide_pose: 0.0,
            slide_rise: false,
        }
    }

    /// Latched sprint, once per walking step. Sprint starts on the sprint key
    /// or a forward double-tap and then holds without the key until forward is
    /// released, back or sneak is pressed, or the body is stopped by a wall.
    /// `held` is the raw sprint input (already toggled when toggle-sprint is on).
    pub fn update_sprint(&mut self, held: bool, forward: bool, back: bool, sneak: bool,
        slow: bool, dt: f32) -> bool {
        self.stall_time = if self.sprint_latched && slow { self.stall_time + dt } else { 0.0 };
        let stalled = self.stall_time > 0.3;
        let tapped = forward && !self.forward_was_down
            && self.forward_released_for <= DOUBLE_TAP_WINDOW;
        if forward || self.forward_was_down {
            self.forward_released_for = 0.0;
        } else {
            self.forward_released_for += dt;
        }
        self.forward_was_down = forward;
        if !forward || back || stalled {
            self.sprint_latched = false;
            self.sprint_resume = false;
        } else if sneak {
            self.sprint_resume |= self.sprint_latched;
            self.sprint_latched = false;
        } else if held || tapped || self.sprint_resume {
            self.sprint_latched = true;
            self.sprint_resume = false;
        }
        self.sprint_latched
    }

    pub fn start_wallrun(&mut self, normal: Vec2) {
        self.wallrunning = true;
        self.wallrun_time = 0.0;
        self.wall_normal = normal;
        self.wall_grace = WALL_GRACE;
        self.sliding = false;
        self.raise(EVENT_WALLRUN);
    }

    pub fn end_wallrun(&mut self) {
        if self.wallrunning {
            self.wallrunning = false;
            self.wallrun_cooldown = WALLRUN_COOLDOWN;
        }
    }

    /// Gravity multiplier for the current wall run (1 when not running).
    pub fn wallrun_gravity(&self) -> f32 {
        if !self.wallrunning {
            return 1.0;
        }
        let late = ((self.wallrun_time - WALLRUN_HOLD) / (WALLRUN_MAX_TIME - WALLRUN_HOLD))
            .clamp(0.0, 1.0);
        WALLRUN_GRAVITY + (1.0 - WALLRUN_GRAVITY) * late * late
    }

    pub fn raise(&mut self, event: u8) {
        self.events |= event;
    }

    /// Events since the last call; clears them.
    pub fn take_events(&mut self) -> u8 {
        std::mem::take(&mut self.events)
    }

    /// 0..1 screen "boost" strength: full while dashing, part while sliding.
    pub fn boost(&self) -> f32 {
        (self.fov_kick / DASH_FOV_KICK).max(MOMENTUM_BOOST * self.momentum).clamp(0.0, 1.0)
    }

    /// 0..1 carried speed above sprint toward the gear cap, for the HUD.
    pub fn momentum(&self) -> f32 {
        self.momentum
    }

    /// Records carried horizontal speed (m/s) for the momentum lens and speed lines.
    pub fn note_speed(&mut self, speed: f32, sprint: f32, cap: f32, dt: f32) {
        let target = ((speed - sprint - 0.5) / (cap - sprint).max(1.0)).clamp(0.0, 1.0);
        let target = if target.is_finite() { target } else { 0.0 };
        let rate = if target > self.momentum { 8.0 } else { 3.0 };
        self.momentum += (target - self.momentum) * (1.0 - (-rate * dt).exp());
    }

    /// Cooldowns, slide clock and landing refills; once per walking step.
    pub fn tick(&mut self, on_ground: bool, dt: f32) {
        self.slide_cooldown = (self.slide_cooldown - dt).max(0.0);
        self.slide_boost_cooldown = (self.slide_boost_cooldown - dt).max(0.0);
        self.dash_cooldown = (self.dash_cooldown - dt).max(0.0);
        self.dash_time = (self.dash_time - dt).max(0.0);
        self.wallrun_cooldown = (self.wallrun_cooldown - dt).max(0.0);
        self.land_carry = (self.land_carry - dt).max(0.0);
        if self.dash_time <= 0.0 {
            self.air_dash = false;
        }
        if self.sliding {
            self.slide_time += dt;
        }
        if self.wallrunning {
            self.wallrun_time += dt;
        }
        self.just_landed = on_ground && self.air_time >= LAND_SLIDE_AIRTIME;
        if on_ground {
            self.air_time = 0.0;
        } else {
            self.air_time += dt;
        }
        if on_ground {
            self.end_wallrun();
            self.wallrun_cooldown = 0.0;
            self.air_jumps_used = 0;
            if self.dash_cooldown <= 0.0 {
                self.dash_charges = DASH_CHARGES;
            }
        }
    }

    /// Every step, in every mode. Outside walking (flight, swimming) slides and
    /// dashes stop; the view kick eases toward the current action.
    pub fn settle(&mut self, walking_mode: bool, dt: f32) {
        if !walking_mode {
            self.sliding = false;
            self.dash_time = 0.0;
            self.air_dash = false;
            self.wallrunning = false;
            self.sprint_latched = false;
        }
        let sprint_target = if self.sprint_latched && !self.sliding { SPRINT_FOV_KICK } else { 0.0 }
            + MOMENTUM_FOV_KICK * self.momentum;
        self.sprint_kick += (sprint_target - self.sprint_kick) * (1.0 - (-6.0 * dt).exp());
        let target = if self.dashing() {
            DASH_FOV_KICK
        } else if self.sliding || self.wallrunning {
            SLIDE_FOV_KICK
        } else {
            0.0
        };
        let pose_target = if self.sliding { 1.0 } else { 0.0 };
        let pose_rate = if self.sliding { SLIDE_POSE_IN } else { SLIDE_POSE_OUT };
        self.slide_pose += (pose_target - self.slide_pose) * (1.0 - (-pose_rate * dt).exp());
        let rate = if target > self.fov_kick { 30.0 } else { 8.0 };
        self.fov_kick += (target - self.fov_kick) * (1.0 - (-rate * dt).exp());
    }

    /// Ease the camera roll toward `target` radians (set by the wall side).
    pub fn ease_roll(&mut self, target: f32, dt: f32) {
        self.roll += (target - self.roll) * (1.0 - (-10.0 * dt).exp());
    }

    pub fn camera_roll(&self) -> f32 {
        self.roll
    }

    pub fn dashing(&self) -> bool {
        self.dash_time > 0.0
    }

    pub fn can_dash(&self) -> bool {
        self.dash_charges > 0 && self.dash_cooldown <= 0.0 && !self.dashing()
    }

    pub fn start_dash(&mut self, airborne: bool) {
        self.dash_charges = self.dash_charges.saturating_sub(1);
        self.dash_time = DASH_TIME;
        self.dash_cooldown = DASH_COOLDOWN;
        self.air_dash = airborne;
        self.sliding = false;
        self.raise(EVENT_DASH);
    }

    pub fn start_slide(&mut self) {
        self.sliding = true;
        self.slide_time = 0.0;
        self.raise(EVENT_SLIDE);
    }

    /// Holds the crouch through a slide and its rise back out of it.
    pub fn holds_crouch(&self) -> bool {
        self.sliding || self.slide_pose > SLIDE_POSE_CROUCH_HOLD
    }

    pub fn end_slide(&mut self) {
        if self.sliding {
            self.sliding = false;
            self.slide_cooldown = SLIDE_COOLDOWN;
        }
    }

    /// Spends an air jump if one is left.
    pub fn take_air_jump(&mut self) -> bool {
        if self.air_jumps_used < AIR_JUMPS {
            self.air_jumps_used += 1;
            self.raise(EVENT_AIR_JUMP);
            true
        } else {
            false
        }
    }

    pub fn air_jump_left(&self) -> bool {
        self.air_jumps_used < AIR_JUMPS
    }

    /// Lens widening: the action kick plus the sprint ease (they never stack
    /// past the dash kick plus a little, so a sprint-dash does not fisheye).
    pub fn fov_kick_degrees(&self) -> f32 {
        self.fov_kick.max(self.sprint_kick) + 0.35 * self.fov_kick.min(self.sprint_kick)
    }

    /// 0..1 dash readiness for the HUD: 1 when a charge is ready.
    pub fn dash_ready(&self) -> f32 {
        if self.dash_charges == 0 && self.dash_cooldown <= 0.0 {
            return 0.0;
        }
        (1.0 - self.dash_cooldown / DASH_COOLDOWN).clamp(0.0, 1.0)
    }

    /// 0..1 wall-run time left (1 at the start of a run, 0 when not running).
    pub fn wallrun_left(&self) -> f32 {
        if !self.wallrunning {
            return 0.0;
        }
        (1.0 - self.wallrun_time / WALLRUN_MAX_TIME).clamp(0.0, 1.0)
    }
}

/// Quake / Source air acceleration. Only the part of the wish direction that
/// the velocity does not already cover is accelerated, up to `wish_speed`.
/// Strafing perpendicular to the velocity therefore adds speed while turning,
/// and holding straight ahead adds nothing once above `wish_speed`.
/// Ground decay rate (m/s²) blended toward `air` while a landing carry runs.
pub fn slide_friction(slide_time: f32) -> f32 {
    let t = ((slide_time - SLIDE_GLIDE_TIME) / 0.25).clamp(0.0, 1.0);
    SLIDE_GLIDE_FRICTION + (SLIDE_FRICTION - SLIDE_GLIDE_FRICTION) * t
}

pub fn landing_decay(ground: f32, air: f32, land_carry: f32) -> f32 {
    let t = (land_carry / LAND_CARRY_TIME).clamp(0.0, 1.0);
    ground + (air - ground) * t
}

/// Advances the wall-contact allowance; false once the run should end.
pub fn keep_wall_contact(grace: &mut f32, touching: bool, dt: f32) -> bool {
    if touching {
        *grace = WALL_GRACE;
        true
    } else {
        *grace -= dt;
        *grace > 0.0
    }
}

pub fn air_accelerate(vel: Vec2, wish_dir: Vec2, wish_speed: f32, accel: f32, dt: f32) -> Vec2 {
    let current = vel.dot(wish_dir);
    let add = wish_speed - current;
    if add <= 0.0 {
        return vel;
    }
    vel + wish_dir * (accel * wish_speed * dt).min(add)
}

/// Horizontal velocity after steering toward `desired` with blend `t`.
///
/// At or below `target_speed` this is the old `horiz.lerp(desired, t)`. Above
/// it (after a dash, slide or slide-jump) steering may still turn the velocity,
/// but speed only bleeds off at `decay` (blocks/s²) instead of snapping back to
/// walk speed, and never below `target_speed`.
pub fn carry_momentum(
    horiz: Vec2,
    desired: Vec2,
    t: f32,
    target_speed: f32,
    decay: f32,
    dt: f32,
) -> Vec2 {
    let steered = horiz.lerp(desired, t);
    let speed = horiz.length();
    if speed <= target_speed.max(desired.length()) {
        return steered;
    }
    let keep = (speed - decay * dt).max(target_speed);
    let s = steered.length();
    if s < keep && s > 1e-6 {
        steered * (keep / s)
    } else {
        steered
    }
}

