//! Ballast working harnesses, Founders' propulsion and Keepers' elastic gear.
use super::{Input, Player, movement};
use crate::world::{
    World,
    inventory::{ArmorTier, EquipSlot, Item},
    speed_blocks, try_move_local,
};
use glam::{IVec3, Vec3};

pub const ARM_REACH: f32 = 3.0;
pub const BURN_SECONDS: f32 = 12.0;
pub const CHARGE_CAPACITY: f32 = 120_000.0;
pub const POWER_PER_SECOND: f32 = 4_000.0;
/// Tinkers' Construct 1.12 peaks at six blocks/tick, at 20 ticks/s.
const SLING_TICKS_PER_SECOND: f32 = 20.0;
const SLING_MAX_FORCE: f32 = 6.0;
pub const SLING_SPEED: f32 = SLING_MAX_FORCE * SLING_TICKS_PER_SECOND;
// Solve 4 * (t² + 2t) / 3 = 6 for full stretch (sqrt(5.5) - 1).
pub const SLING_SECONDS: f32 = 1.345_208;
const SLING_MIN_DRAW: f32 = 1.0 / SLING_TICKS_PER_SECOND;
const SLING_COOLDOWN: f32 = 0.15;
/// Headroom for carried speed on top of a full-strength release.
pub(super) const SLING_CARRY_CAP: f32 = SLING_SPEED + movement::MOMENTUM_SPEED_CAP;
/// Landing rebound share, and the cap for an untimed bounce (m/s).
const BOUNCE_KEEP: f32 = 0.82;
pub const BOUNCE_CAP: f32 = 20.0;
/// Falls slower than this settle instead of rebounding (m/s).
const BOUNCE_MIN: f32 = 4.0;
/// Jump pressed just before touchdown pumps the rebound: more kept, a kick added, a higher cap.
const PUMP_KEEP: f32 = 0.96;
const PUMP_KICK: f32 = 3.0;
const PUMP_CAP: f32 = 24.0;
/// Airborne wall hits faster than this rebound off slime soles (m/s into the wall).
const WALL_BOUNCE_MIN: f32 = 7.0;
const WALL_BOUNCE_KEEP: f32 = 0.72;
/// Upward pop added by a wall rebound (m/s), so wall-to-wall chains climb a little.
const WALL_BOUNCE_LIFT: f32 = 3.0;

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Traversal {
    // Reservoirs belong to the wearer, so changing packs never refills them.
    pub fuel_seconds: f32,
    pub charge_fe: f32,
    #[serde(skip)]
    pub octo: bool,
    #[serde(skip)]
    pub jet: u8,
    #[serde(skip)]
    pub slime_boots: bool,
    #[serde(skip)]
    pub sling: bool,
    #[serde(skip)]
    pub attached: bool,
    #[serde(skip)]
    pub contacts: [Option<Vec3>; 8],
    #[serde(skip)]
    pub thrust: bool,
    #[serde(skip)]
    pub hover: bool,
    #[serde(skip)]
    hover_was_down: bool,
    #[serde(skip)]
    sling_draw: f32,
    #[serde(skip)]
    sling_was_down: bool,
    #[serde(skip)]
    sling_cooldown: f32,
    /// The single airborne release has been spent; landing restores it.
    #[serde(skip)]
    pub sling_air_used: bool,
    /// The launch raised the speed budget until it runs out or the player settles.
    #[serde(skip)]
    pub(super) sling_carry: bool,
}

impl Traversal {
    pub fn sling_charge(&self) -> f32 {
        let t = self.sling_draw;
        ((t * t + 2.0 * t) * (4.0 / 3.0) / SLING_MAX_FORCE).min(1.0)
    }

    pub(super) fn keep_sling_carry(&mut self, speed_mps: f32) -> bool {
        self.sling_carry &= speed_mps >= movement::SLIDE_MIN_SPEED;
        self.sling_carry
    }

    pub(crate) fn checkpoint_valid(&self) -> bool {
        (0.0..=BURN_SECONDS).contains(&self.fuel_seconds)
            && (0.0..=CHARGE_CAPACITY).contains(&self.charge_fe)
    }
}

/// Called by local gameplay and the client's prediction before movement.
pub fn prepare(world: &mut World, player: &mut Player, input: &Input, dt: f32) {
    player.glide.available = world.inventory.glide_frame();
    let worn = |slot, tier| {
        world.inventory.equipment[slot as usize].is_some_and(|s| s.item == Item::Armor(slot, tier))
    };
    let t = &mut player.traversal;
    t.octo = worn(EquipSlot::Chest, ArmorTier::Ballast);
    t.jet = if worn(EquipSlot::Chest, ArmorTier::Induction) {
        2
    } else if worn(EquipSlot::Chest, ArmorTier::Burner) {
        1
    } else {
        0
    };
    t.slime_boots = worn(EquipSlot::Feet, ArmorTier::Slime);
    t.sling = world.adventure.wand == 0
        && world
            .inventory
            .hotbar
            .get(world.adventure.hand_slot)
            .copied()
            .flatten()
            .is_some_and(|s| s.item == Item::Tool(19));
    t.thrust = false;
    if !t.octo || player.flying || player.swimming {
        t.attached = false;
        t.contacts = [None; 8];
    }
    let can_sling = !player.flying && !player.swimming && !world.adventure.is_dead();
    if !t.sling || !can_sling {
        t.sling_draw = 0.0;
        t.sling_was_down = false;
    }
    if !can_sling {
        t.sling_carry = false;
        t.sling_air_used = false;
    }
    let hover_down = input.alt_down && input.sneak;
    if t.jet != 0 && hover_down && !t.hover_was_down {
        t.hover = !t.hover;
    }
    t.hover_was_down = hover_down;
    if t.jet == 0 {
        t.hover = false;
    }
    let requesting = t.jet != 0
        && !player.flying
        && !player.swimming
        && !world.adventure.is_dead()
        && (input.jump || t.hover && !player.on_ground);
    if !requesting || world.adventure.creative {
        return;
    }
    if t.jet == 1
        && t.fuel_seconds < dt
        && (crate::world::factory::industry::use_fuel_cell(&mut world.inventory)
            || world.inventory.remove_item(Item::Resource(crate::world::factory::ETHANOL as u8), 1))
    {
        t.fuel_seconds = BURN_SECONDS;
        world.sync_from_inventory();
    }
    if t.jet == 2 && t.charge_fe < POWER_PER_SECOND * dt {
        // Only a charged portable battery pays; an ordinary battery block is empty.
        let mut changed = false;
        for stack in world
            .inventory
            .pack
            .iter_mut()
            .chain(world.inventory.hotbar.iter_mut())
            .chain(std::iter::once(&mut world.inventory.offhand))
            .flatten()
        {
            if let Item::PowerKit(mut kit) = stack.item
                && kit.kind == crate::world::factory::Kind::Battery
                && kit.energy > 0
            {
                let transfer = kit
                    .energy
                    .min((CHARGE_CAPACITY - t.charge_fe).floor() as u32);
                kit.energy -= transfer;
                t.charge_fe += transfer as f32;
                stack.item = Item::PowerKit(kit);
                changed |= transfer > 0;
                if t.charge_fe >= POWER_PER_SECOND * dt {
                    break;
                }
            }
        }
        if changed {
            world.sync_from_inventory();
        }
    }
}

/// Eight bounded rays: feet on the floor, claws on walls or overhead.
pub fn octo_step(
    player: &mut Player,
    input: &Input,
    world: &World,
    dt: f32,
    origin: IVec3,
    fresh_jump: bool,
) -> bool {
    if !octo_velocity(player, input, world, dt, origin, fresh_jump) {
        return false;
    }
    player.on_ground = false;
    for delta in [
        Vec3::new(player.vel.x, 0.0, player.vel.z) * dt,
        Vec3::Y * player.vel.y * dt,
    ] {
        try_move_local(
            origin,
            world,
            player.scale,
            player.crouch_t,
            &mut player.pos,
            delta,
            &mut player.on_ground,
            false,
        );
    }
    true
}

pub(super) fn octo_velocity(
    player: &mut Player,
    input: &Input,
    world: &World,
    dt: f32,
    origin: IVec3,
    fresh_jump: bool,
) -> bool {
    if !player.traversal.octo || player.flying || player.swimming {
        return false;
    }
    if fresh_jump && input.alt_down {
        player.traversal.attached = !player.traversal.attached;
    }
    if !player.traversal.attached {
        return false;
    }
    let m = world.voxel_scale.meters();
    let up = player.up_dir();
    let centre = player.pos + up * (0.85 * player.scale / m);
    let yaw = player.gravity_frame * glam::Quat::from_rotation_y(-player.yaw);
    let mut contacts = [None; 8];
    for (i, contact) in contacts.iter_mut().enumerate() {
        let angle = (i % 4) as f32 * std::f32::consts::FRAC_PI_2 + std::f32::consts::FRAC_PI_4;
        let dir =
            yaw * Vec3::new(angle.sin(), if i < 4 { -0.85 } else { 0.85 }, angle.cos()).normalize();
        if let Some((cell, _)) = crate::world::raycast_block_precise(
            world,
            origin.as_dvec3() + centre.as_dvec3(),
            dir,
            ARM_REACH / m,
        ) {
            if !world.solid(cell) {
                continue;
            }
            // Intersect the hit cell's near face, rather than sinking a claw into its centre.
            let lo = (cell - origin).as_vec3();
            let hi = lo + Vec3::ONE;
            let mut near = 0.0_f32;
            for axis in 0..3 {
                if dir[axis].abs() > 1e-5 {
                    near = near.max(
                        ((lo[axis] - centre[axis]) / dir[axis])
                            .min((hi[axis] - centre[axis]) / dir[axis]),
                    );
                }
            }
            *contact = Some((centre + dir * near - player.pos) * m);
        }
    }
    player.traversal.contacts = contacts;
    // A lone claw cannot carry the body; loss of the span returns to normal falling.
    if contacts.iter().flatten().count() < 2 {
        player.traversal.attached = false;
        return false;
    }
    let forward = player.flat_forward();
    let side = player.right_dir();
    let axis = |a: bool, b: bool| i32::from(a) as f32 - i32::from(b) as f32;
    let wish = forward * axis(input.forward, input.back)
        + side * axis(input.right, input.left)
        + up * axis(input.jump && !input.alt_down, input.sneak);
    player.vel = wish.normalize_or_zero() * speed_blocks(world.voxel_scale, 3.6);
    player.movement.settle(false, dt);
    player.movement.fall_speed = 0.0;
    player.glide.deployed = false;
    player.traversal.sling_draw = 0.0;
    player.traversal.sling_carry = false;
    player.traversal.sling_was_down = input.place_block;
    true
}

/// Steer the launch without braking toward walk speed. Air drag tapers the burst.
pub(super) fn sling_air_velocity(tangent: Vec3, wish: Vec3, cruise_speed: f32, dt: f32) -> Vec3 {
    let speed = tangent.length();
    let direction = tangent / speed;
    let steer = wish - direction * wish.dot(direction);
    let direction = (direction + steer * (1.5 * dt)).normalize_or_zero();
    let speed = if speed > cruise_speed {
        (speed * 0.91_f32.powf(dt * SLING_TICKS_PER_SECOND)).max(cruise_speed)
    } else {
        speed * (-0.15 * dt).exp()
    };
    direction * speed
}

/// Charge and release before collision. `grounded` comes from the movement controller.
pub(super) fn step_sling(
    player: &mut Player,
    input: &Input,
    world: &World,
    grounded: bool,
    dt: f32,
) -> bool {
    let t = &mut player.traversal;
    t.sling_cooldown = (t.sling_cooldown - dt).max(0.0);
    if grounded {
        t.sling_air_used = false;
    }
    if !t.sling || player.flying || player.swimming || world.adventure.is_dead() {
        return false;
    }
    let held = input.place_block;
    let released = t.sling_was_down && !held;
    t.sling_was_down = held;
    if held {
        t.sling_draw = (t.sling_draw + dt).min(SLING_SECONDS);
        return false;
    }
    let charge = t.sling_charge();
    let draw = std::mem::take(&mut t.sling_draw);
    if !released || t.sling_air_used || t.sling_cooldown > 0.0 || draw < SLING_MIN_DRAW {
        return false;
    }
    t.sling_air_used = !grounded;
    t.sling_cooldown = SLING_COOLDOWN;
    t.sling_carry = true;

    // Recoil follows the inverted look vector, with one-third strength along local up.
    let up = player.up_dir();
    let aim = -player.forward_dir();
    let lift = aim.dot(up);
    let impulse = (aim - up * (lift * (2.0 / 3.0)))
        * speed_blocks(world.voxel_scale, SLING_SPEED * charge);
    let velocity = player.vel + impulse;
    let vertical = up * velocity.dot(up);
    let cap = speed_blocks(world.voxel_scale, SLING_CARRY_CAP);
    player.vel = vertical + (velocity - vertical).clamp_length_max(cap);
    player.glide.deployed = false;
    player.on_ground = false;
    player.jump_buffer = 0.0;
    player.coyote_time = 0.0;
    player.movement.end_slide();
    player.movement.end_wallrun();
    player.movement.raise(if draw >= SLING_SECONDS {
        movement::EVENT_SLING_SNAP
    } else {
        movement::EVENT_SLING
    });
    let descent = (-player.vel.dot(up) * world.voxel_scale.meters()).max(0.0);
    player.movement.fall_speed = if grounded {
        0.0
    } else if lift > 0.0 {
        descent
    } else {
        player.movement.fall_speed.max(descent)
    };
    true
}

/// Applied after walking gravity, before the shared collision sweep.
pub(super) fn propel(
    player: &mut Player,
    input: &Input,
    world: &World,
    grounded: bool,
    dt: f32,
) -> bool {
    let launched = step_sling(player, input, world, grounded, dt);
    let paid = burn_jet(player, input, world, dt);
    if paid <= 0.0 {
        return launched;
    }
    let up = player.up_dir();
    let m = world.voxel_scale.meters();
    let target = if input.sneak {
        -2.5
    } else if input.jump {
        if player.traversal.jet == 2 { 9.0 } else { 7.0 }
    } else {
        0.0
    };
    let vy = player.vel.dot(up) * m;
    player.vel += up * ((target - vy).clamp(-50.0 * paid, 50.0 * paid) / m);
    // Damage tracks the speed actually arrested, not the pre-ignition peak.
    player.movement.fall_speed = (-player.vel.dot(up) * m).max(0.0);
    launched
}

/// Also runs on the host for client-owned bodies: prediction cannot refill fuel.
pub fn burn_jet(player: &mut Player, input: &Input, world: &World, dt: f32) -> f32 {
    let t = &mut player.traversal;
    if t.jet == 0 || player.flying || player.swimming || world.adventure.is_dead()
        || !(input.jump || t.hover && !player.on_ground) {
        return 0.0;
    }
    let paid = if world.adventure.creative { dt } else if t.jet == 1 {
        let burn = dt.min(t.fuel_seconds);
        t.fuel_seconds = (t.fuel_seconds - burn).max(0.0);
        burn
    } else {
        let burn = dt.min(t.charge_fe / POWER_PER_SECOND);
        t.charge_fe = (t.charge_fe - burn * POWER_PER_SECOND).max(0.0);
        burn
    };
    t.thrust = paid > 0.0;
    paid
}

/// Slime soles return a landing as a bounce. Sneak settles it; jump pressed
/// just before touchdown pumps it higher, so timed hops climb.
pub fn bounce(player: &mut Player, input: &Input, world: &World) {
    player.traversal.sling_air_used = false;
    if !player.traversal.slime_boots || input.sneak || player.swimming {
        return;
    }
    let speed = player.movement.fall_speed;
    let pumped = player.jump_buffer > 0.0;
    if speed < BOUNCE_MIN && !pumped {
        return;
    }
    let rebound = if pumped {
        player.jump_buffer = 0.0;
        (speed * PUMP_KEEP + PUMP_KICK).min(PUMP_CAP)
    } else {
        (speed * BOUNCE_KEEP).min(BOUNCE_CAP)
    };
    let up = player.up_dir();
    let rebound = speed_blocks(world.voxel_scale, rebound);
    let current = player.vel.dot(up);
    if rebound > current {
        player.vel += up * (rebound - current);
    }
    player.on_ground = false;
    player.coyote_time = 0.0;
    player.movement.raise(movement::EVENT_BOUNCE);
}

/// Slime soles rebound off a wall struck at speed in the air. `intended` is the
/// horizontal step the sweep was asked for and `moved` what it allowed.
pub fn wall_bounce(player: &mut Player, input: &Input, world: &World, intended: Vec3, moved: Vec3) {
    if !player.traversal.slime_boots || input.sneak || player.swimming || player.flying
        || player.on_ground || player.movement.wallrunning {
        return;
    }
    let m = world.voxel_scale.meters();
    let mut bounced = false;
    for axis in [0, 2] {
        let step = intended[axis];
        // A blocked axis kept less than half of its step.
        if step.abs() < 1e-6 || moved[axis] / step >= 0.5 {
            continue;
        }
        if player.vel[axis].abs() * m < WALL_BOUNCE_MIN || player.vel[axis].signum() != step.signum() {
            continue;
        }
        player.vel[axis] = -player.vel[axis] * WALL_BOUNCE_KEEP;
        bounced = true;
    }
    if bounced {
        player.vel.y = player.vel.y.max(0.0) + speed_blocks(world.voxel_scale, WALL_BOUNCE_LIFT);
        // The wall broke the fall; the next landing measures only what follows.
        player.movement.fall_speed = 0.0;
        player.movement.raise(movement::EVENT_BOUNCE);
    }
}
