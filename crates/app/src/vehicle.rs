//! Multi-vehicle physics, suspension, anti-gravity hover, flight, bipedal Titan kinematics,
//! multi-seat co-op occupancy, and ordnance simulation inspired by Halo, Halo 2, and Titanfall.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};
use glam::{DVec3, Quat, Vec3};
use serde::Deserialize;

use crate::mesh::smooth_terrain::{sample_smooth_ground, sample_smooth_sdf, surface_traction};
use crate::player::{Input, Player};
use crate::world::block_data::tnt::detonate;
use crate::world::{GRAVITY, World, collides_world, raycast_block};

/// Runtime A/B toggle for modern 4-wheel substepped XPBD + oriented SDF vehicle physics
/// (`VOXEL_MODERN_VEHICLE_PHYSICS=0` switches back to legacy AABB + step-up).
static MODERN_VEHICLE_PHYSICS_OVERRIDE: AtomicU8 = AtomicU8::new(0);

fn default_modern_vehicle_physics() -> bool {
    static ENV: OnceLock<bool> = OnceLock::new();
    *ENV.get_or_init(|| {
        std::env::var("VOXEL_MODERN_VEHICLE_PHYSICS")
            .ok()
            .map_or(true, |v| v.trim() != "0" && !v.trim().eq_ignore_ascii_case("false"))
    })
}

pub fn modern_vehicle_physics_enabled() -> bool {
    match MODERN_VEHICLE_PHYSICS_OVERRIDE.load(Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => default_modern_vehicle_physics(),
    }
}

pub fn set_modern_vehicle_physics_enabled(on: bool) {
    MODERN_VEHICLE_PHYSICS_OVERRIDE.store(if on { 2 } else { 1 }, Ordering::Relaxed);
}

/// Seat-entry reach from the player, in metres.
const BOARD_RANGE_M: f32 = 5.5;

/// Wheel / corner indices: Front-Left, Front-Right, Rear-Left, Rear-Right.
pub const WHEEL_FL: usize = 0;
pub const WHEEL_FR: usize = 1;
pub const WHEEL_RL: usize = 2;
pub const WHEEL_RR: usize = 3;

/// Warthog reference constants in meters (also exported for 3D model builder).
pub const WHEELBASE_HALF: f32 = 1.65;
pub const TRACK_HALF: f32 = 1.15;
pub const WHEEL_RADIUS: f32 = 0.52;
pub const SUSPENSION_REST: f32 = 0.55;
pub const SUSPENSION_TRAVEL: f32 = 0.42;

pub const WHEEL_MOUNTS: [Vec3; 4] = [
    Vec3::new(-TRACK_HALF, 0.25, WHEELBASE_HALF),  // FL
    Vec3::new(TRACK_HALF, 0.25, WHEELBASE_HALF),   // FR
    Vec3::new(-TRACK_HALF, 0.25, -WHEELBASE_HALF), // RL
    Vec3::new(TRACK_HALF, 0.25, -WHEELBASE_HALF),  // RR
];

/// Reserved occupant ID when offline; in multiplayer, `net.local_peer_id` is used.
#[allow(dead_code)]
pub const LOCAL_OFFLINE_PEER_ID: u64 = 1;

/// Vehicle classes available in the sandbox & multiplayer fleet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[repr(u8)]
pub enum VehicleKind {
    /// UNSC M12 LRV Warthog — 4x4 independent suspension, powerslides, 3-barrel chaingun turret.
    Warthog = 0,
    /// Covenant Type-32 Ghost — anti-gravity repulsor hover scout, omnidirectional strafe & boost.
    Ghost = 1,
    /// UNSC M808B Scorpion — heavy 4-track main battle tank, pivot-steer, 90mm high-velocity cannon.
    Scorpion = 2,
    /// Covenant Type-26 Banshee — agile ground-support flyer, bank-to-turn aerobatics & fuel rod bomb.
    Banshee = 3,
    /// Vanguard-Class Strider Titan — agile bipedal mech with dash charges, jump jets & orbital Titanfall.
    Titan = 4,
}

impl VehicleKind {
    pub const ALL: [Self; 5] = [
        Self::Warthog,
        Self::Ghost,
        Self::Scorpion,
        Self::Banshee,
        Self::Titan,
    ];

    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Warthog,
            1 => Self::Ghost,
            2 => Self::Scorpion,
            3 => Self::Banshee,
            4 => Self::Titan,
            _ => Self::Warthog,
        }
    }

    pub fn next(self) -> Self {
        Self::from_u8((self as u8 + 1) % 5)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Warthog => "M12 Warthog LRV",
            Self::Ghost => "Type-32 Ghost",
            Self::Scorpion => "M808B Scorpion MBT",
            Self::Banshee => "Type-26 Banshee",
            Self::Titan => "Vanguard Titan",
        }
    }

    /// Approximate mass in kg for vehicle-to-vehicle momentum collisions (data-driven via `assets/vehicles.ron`).
    pub fn mass_kg(self) -> f32 {
        vehicle_spec(self).map_or_else(
            || match self {
                Self::Warthog => 3_250.0,
                Self::Ghost => 680.0,
                Self::Scorpion => 66_000.0,
                Self::Banshee => 1_150.0,
                Self::Titan => 28_000.0,
            },
            |s| s.mass_kg,
        )
    }

    /// Approximate bounding collision radius in meters (data-driven via `assets/vehicles.ron`).
    pub fn collision_radius_m(self) -> f32 {
        vehicle_spec(self).map_or_else(
            || match self {
                Self::Warthog => 2.1,
                Self::Ghost => 1.65,
                Self::Scorpion => 3.1,
                Self::Banshee => 2.2,
                Self::Titan => 2.0,
            },
            |s| s.collision_radius_m,
        )
    }
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[allow(dead_code)]
pub struct VehicleSpec {
    pub mass_kg: f32,
    pub collision_radius_m: f32,
    pub max_speed_mps: f32,
    pub boost_mult: f32,
    pub turn_rate: f32,
}

#[derive(Debug, Deserialize)]
struct VehicleTable {
    vehicles: HashMap<VehicleKind, VehicleSpec>,
}

pub fn vehicle_spec(kind: VehicleKind) -> Option<VehicleSpec> {
    static TABLE: OnceLock<Option<VehicleTable>> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        ron::from_str::<VehicleTable>(include_str!("../../../assets/vehicles.ron")).ok()
    });
    table.as_ref().and_then(|t| t.vehicles.get(&kind).copied())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum SeatRole {
    Driver = 0,
    Gunner = 1,
    Passenger = 2,
}

impl SeatRole {
    pub fn label(self) -> &'static str {
        match self {
            Self::Driver => "Driver / Pilot",
            Self::Gunner => "Turret Gunner",
            Self::Passenger => "Passenger",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SeatSlot {
    pub role: SeatRole,
    /// Offset in vehicle local space (meters).
    pub local_offset_m: Vec3,
    /// Network peer ID occupying this seat, if any.
    pub occupant: Option<u64>,
}

/// Control packet supplied by an occupant (local player or networked peer).
#[derive(Clone, Copy, Debug, Default)]
pub struct VehicleControl {
    pub throttle: f32,
    pub strafe: f32,
    pub jump: bool,
    pub boost: bool,
    pub primary_fire: bool,
    pub secondary_fire: bool,
    pub aim_yaw: f32,
    pub aim_pitch: f32,
}

impl VehicleControl {
    pub fn from_input(input: &Input, aim_yaw: f32, aim_pitch: f32) -> Self {
        let throttle: f32 = (if input.forward { 1.0 } else { 0.0 })
            - (if input.back { 1.0 } else { 0.0 });
        let strafe: f32 = (if input.left { 1.0 } else { 0.0 })
            - (if input.right { 1.0 } else { 0.0 });
        Self {
            throttle,
            strafe,
            jump: input.jump,
            boost: input.sprint || input.sneak || input.alt_down,
            primary_fire: input.break_block,
            secondary_fire: input.place_block || input.cast_spell,
            aim_yaw,
            aim_pitch,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ProjectileKind {
    ChaingunTracer = 0,
    PlasmaBolt = 1,
    TankShell = 2,
    FuelRod = 3,
    MicroRocket = 4,
}

#[derive(Clone, Debug)]
pub struct VehicleProjectile {
    #[allow(dead_code)]
    pub id: u64,
    pub owner_vehicle_id: u64,
    pub kind: ProjectileKind,
    /// Position in world blocks.
    pub pos: Vec3,
    /// Velocity in world blocks / second.
    pub vel: Vec3,
    pub age: f32,
    pub max_age: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct ImpactEvent {
    /// Impact center in world blocks.
    pub pos: Vec3,
    /// Crater radius in meters (0.0 for non-destructive kinetic/plasma sparks).
    pub crater_radius_m: f32,
    #[allow(dead_code)]
    pub kind: ProjectileKind,
}

/// Authoritative + interpolated state of a single vehicle in the world.
#[derive(Clone, Debug)]
pub struct Vehicle {
    pub id: u64,
    pub kind: VehicleKind,
    /// World-space position in blocks.
    pub pos: Vec3,
    pub prev_pos: Vec3,
    pub precise_pos: DVec3,
    /// World-space velocity in blocks/sec.
    pub vel: Vec3,
    pub yaw: f32,
    pub prev_yaw: f32,
    pub pitch: f32,
    pub prev_pitch: f32,
    pub roll: f32,
    pub prev_roll: f32,
    /// Angular velocity (rad/s): x = pitch rate, y = yaw rate, z = roll rate.
    pub ang_vel: Vec3,
    /// Sleep optimization for parked/unoccupied vehicles (zero chunk lookups while asleep).
    pub sleeping: bool,
    pub idle_timer: f32,
    pub steer_angle: f32,
    pub wheel_spin: f32,
    pub suspension_compression: [f32; 4],
    pub wheel_grounded: [bool; 4],
    /// Relative turret / upper-torso yaw (radians, relative to chassis `yaw`).
    pub turret_yaw: f32,
    pub turret_pitch: f32,
    pub turret_spin: f32,
    pub turret_spin_vel: f32,
    /// Cannon recoil [0.0..1.0].
    pub cannon_recoil: f32,
    pub handbrake: bool,
    pub braking: bool,
    pub boosting: bool,
    pub boost_energy: f32,
    pub engine_rpm: f32,
    /// Titan bipedal stride phase & dash state.
    pub stride_phase: f32,
    pub dash_charges: f32,
    pub dash_cooldown: f32,
    /// Orbital Titanfall drop-in timer (> 0 while falling from orbit; shockwave at 0).
    pub drop_active: bool,
    pub impact_flash: f32,
    /// Weapon cooldowns in seconds.
    pub primary_cooldown: f32,
    pub secondary_cooldown: f32,
    pub barrel_toggle: u8,
    /// Smoothed 3rd-person chase camera distance in meters (updated once per fixed step).
    pub chase_dist_m: f32,
    pub prev_chase_dist_m: f32,
    pub seats: Vec<SeatSlot>,
    /// Stored per-seat control inputs (updated locally or from network peers).
    pub seat_controls: Vec<VehicleControl>,
}

impl Vehicle {
    pub fn default_chase_distance_m(kind: VehicleKind) -> f32 {
        match kind {
            VehicleKind::Warthog => 6.4,
            VehicleKind::Ghost => 5.2,
            VehicleKind::Scorpion => 9.2,
            VehicleKind::Banshee => 7.2,
            VehicleKind::Titan => 7.6,
        }
    }

    pub fn new(id: u64, kind: VehicleKind, pos: Vec3, yaw: f32) -> Self {
        let seats = default_seats(kind);
        let seat_count = seats.len();
        let mut v = Self {
            id,
            kind,
            pos,
            prev_pos: pos,
            precise_pos: pos.as_dvec3(),
            vel: Vec3::ZERO,
            yaw,
            prev_yaw: yaw,
            pitch: 0.0,
            prev_pitch: 0.0,
            roll: 0.0,
            prev_roll: 0.0,
            ang_vel: Vec3::ZERO,
            sleeping: false,
            idle_timer: 0.0,
            steer_angle: 0.0,
            wheel_spin: 0.0,
            suspension_compression: [0.3; 4],
            wheel_grounded: [false; 4],
            turret_yaw: 0.0,
            turret_pitch: 0.05,
            turret_spin: 0.0,
            turret_spin_vel: 0.0,
            cannon_recoil: 0.0,
            handbrake: false,
            braking: false,
            boosting: false,
            boost_energy: 1.0,
            engine_rpm: 0.08,
            stride_phase: 0.0,
            dash_charges: 2.0,
            dash_cooldown: 0.0,
            drop_active: false,
            impact_flash: 0.0,
            primary_cooldown: 0.0,
            secondary_cooldown: 0.0,
            barrel_toggle: 0,
            chase_dist_m: Self::default_chase_distance_m(kind),
            prev_chase_dist_m: Self::default_chase_distance_m(kind),
            seats,
            seat_controls: vec![VehicleControl::default(); seat_count],
        };
        if kind == VehicleKind::Titan {
            v.drop_active = true;
        }
        v
    }

    pub fn orientation(&self) -> Quat {
        Quat::from_rotation_y(self.yaw)
            * Quat::from_rotation_x(self.pitch)
            * Quat::from_rotation_z(self.roll)
    }

    /// Interpolated render pose `(pos, yaw, pitch, roll, chase_dist_m)` between the previous and
    /// current fixed-step states, eliminating 120 Hz / variable-FPS visual jitter.
    pub fn interpolated_pose(&self, alpha: f32) -> (Vec3, f32, f32, f32, f32) {
        let a = alpha.clamp(0.0, 1.0);
        let pos = self.prev_pos.lerp(self.pos, a);
        let yaw = wrap_angle(self.prev_yaw + wrap_angle(self.yaw - self.prev_yaw) * a);
        let pitch = self.prev_pitch + (self.pitch - self.prev_pitch) * a;
        let roll = self.prev_roll + (self.roll - self.prev_roll) * a;
        let dist = self.prev_chase_dist_m + (self.chase_dist_m - self.prev_chase_dist_m) * a;
        (pos, yaw, pitch, roll, dist)
    }

    pub fn snapshot_prev(&mut self) {
        self.prev_pos = self.pos;
        self.prev_yaw = self.yaw;
        self.prev_pitch = self.pitch;
        self.prev_roll = self.roll;
        self.prev_chase_dist_m = self.chase_dist_m;
    }

    pub fn forward_flat(&self) -> Vec3 {
        Vec3::new(self.yaw.sin(), 0.0, self.yaw.cos()).normalize_or_zero()
    }

    pub fn right_flat(&self) -> Vec3 {
        // Right-handed (+Y up) cross product: forward (sin, 0, cos) x up (0, 1, 0) = (-cos, 0, sin).
        Vec3::new(-self.yaw.cos(), 0.0, self.yaw.sin()).normalize_or_zero()
    }

    pub fn is_occupied(&self) -> bool {
        self.seats.iter().any(|s| s.occupant.is_some())
    }

    pub fn seat_of_peer(&self, peer_id: u64) -> Option<usize> {
        self.seats.iter().position(|s| s.occupant == Some(peer_id))
    }

    pub fn seat_world_pos(&self, seat_idx: usize, scale: f32) -> Vec3 {
        let slot = self.seats.get(seat_idx).copied().unwrap_or(SeatSlot {
            role: SeatRole::Driver,
            local_offset_m: Vec3::new(0.0, 1.2, 0.0),
            occupant: None,
        });
        // If turret seat on Warthog, rotate seat around turret pivot!
        if self.kind == VehicleKind::Warthog && slot.role == SeatRole::Gunner {
            let pivot = Vec3::new(0.0, 0.90, -1.38);
            let rel = slot.local_offset_m - pivot;
            let rotated = pivot + Quat::from_rotation_y(self.turret_yaw) * rel;
            return self.pos + (self.orientation() * rotated) / scale.max(0.01);
        }
        self.pos + (self.orientation() * slot.local_offset_m) / scale.max(0.01)
    }

    fn chase_camera_params(&self) -> (f32, f32, f32) {
        match self.kind {
            VehicleKind::Warthog => (1.70, 6.4, 0.72),
            VehicleKind::Ghost => (1.35, 5.2, 0.62),
            VehicleKind::Scorpion => (2.30, 9.2, 1.15),
            VehicleKind::Banshee => (1.50, 7.2, 0.80),
            VehicleKind::Titan => (3.40, 7.6, 0.92),
        }
    }

    fn chase_ray(
        &self,
        scale: f32,
        cam_yaw: f32,
        cam_pitch: f32,
    ) -> (Vec3, Vec3, Vec3, f32) {
        let m_to_b = 1.0 / scale.max(0.01);
        let (pivot_h_m, dist_m, shoulder_up_m) = self.chase_camera_params();
        let target = self.pos + Vec3::new(0.0, pivot_h_m * m_to_b, 0.0);
        // Match Player::forward_dir convention: (+sin(yaw)*cos(pitch), sin(pitch), -cos(yaw)*cos(pitch))
        let look_dir = Vec3::new(
            cam_yaw.sin() * cam_pitch.cos(),
            cam_pitch.sin(),
            -cam_yaw.cos() * cam_pitch.cos(),
        )
        .normalize_or_zero();
        let desired_offset = -look_dir * (dist_m * m_to_b) + Vec3::new(0.0, shoulder_up_m * m_to_b, 0.0);
        let offset_len = desired_offset.length().max(1e-4);
        let ray_dir = desired_offset / offset_len;
        (target, look_dir, ray_dir, offset_len * scale.max(0.01))
    }

    /// Update smoothed chase-camera distance once per fixed step so terrain clips
    /// pull in promptly and recover without per-frame snapping.
    pub fn step_camera(&mut self, world: &World, scale: f32, dt: f32, cam_yaw: f32, cam_pitch: f32) {
        let m_to_b = 1.0 / scale.max(0.01);
        let (target, _look, ray_dir, desired_m) = self.chase_ray(scale, cam_yaw, cam_pitch);
        let mut target_dist_m = desired_m;
        if let Some((hit_block, _)) = raycast_block(world, target, ray_dir, desired_m * m_to_b) {
            let hit_center = hit_block.as_vec3() + Vec3::splat(0.5);
            let clear_m = (hit_center - target).length() * scale - 0.75;
            target_dist_m = clear_m.clamp(1.35, desired_m);
        }
        let rate = if target_dist_m < self.chase_dist_m { 26.0 } else { 7.5 };
        self.chase_dist_m += (target_dist_m - self.chase_dist_m) * (rate * dt).clamp(0.0, 1.0);
    }

    /// Realistic first-person eye position `(eye_blocks, forward_dir)` inside the vehicle cockpit/seat.
    pub fn cockpit_camera(&self, seat_idx: usize, scale: f32, cam_yaw: f32, cam_pitch: f32, alpha: f32) -> (Vec3, Vec3) {
        let m_to_b = 1.0 / scale.max(0.01);
        let (interp_pos, yaw, pitch, roll, _) = self.interpolated_pose(alpha);
        let orient = Quat::from_rotation_y(yaw) * Quat::from_rotation_x(pitch) * Quat::from_rotation_z(roll);
        let role = self.seats.get(seat_idx).map_or(SeatRole::Driver, |s| s.role);
        let local_eye_m = match (self.kind, role) {
            (VehicleKind::Warthog, SeatRole::Driver) => Vec3::new(0.46, 1.46, 0.14),
            (VehicleKind::Warthog, SeatRole::Passenger) => Vec3::new(-0.46, 1.46, 0.14),
            (VehicleKind::Warthog, SeatRole::Gunner) => {
                let pivot = Vec3::new(0.0, 0.90, -1.38);
                pivot + Quat::from_rotation_y(self.turret_yaw) * Vec3::new(0.0, 0.98, -0.28)
            }
            (VehicleKind::Ghost, _) => Vec3::new(0.0, 1.34, -0.22),
            (VehicleKind::Scorpion, SeatRole::Driver) => Vec3::new(0.0, 1.66, 1.18),
            (VehicleKind::Scorpion, _) => self.seats.get(seat_idx).map_or(Vec3::new(0.0, 1.66, 0.0), |s| s.local_offset_m + Vec3::new(0.0, 0.55, 0.0)),
            (VehicleKind::Banshee, _) => Vec3::new(0.0, 1.24, 0.58),
            (VehicleKind::Titan, SeatRole::Driver) => {
                let torso_pivot = Vec3::new(0.0, 2.35, 0.0);
                torso_pivot + Quat::from_rotation_y(self.turret_yaw) * Vec3::new(0.0, 0.88, 0.56)
            }
            (VehicleKind::Titan, _) => Vec3::new(0.55, 4.55, -0.25),
            _ => Vec3::new(0.0, 1.45, 0.0),
        };
        let eye = interp_pos + (orient * local_eye_m) * m_to_b;
        let look_dir = Vec3::new(
            cam_yaw.sin() * cam_pitch.cos(),
            cam_pitch.sin(),
            -cam_yaw.cos() * cam_pitch.cos(),
        )
        .normalize_or_zero();
        (eye, look_dir)
    }

    /// Compute 3rd-person chase view `(eye_blocks, forward_dir)` using smoothed & interpolated pose.
    pub fn chase_camera(&self, _world: &World, scale: f32, cam_yaw: f32, cam_pitch: f32, alpha: f32) -> (Vec3, Vec3) {
        let m_to_b = 1.0 / scale.max(0.01);
        let (interp_pos, _y, _p, _r, interp_dist_m) = self.interpolated_pose(alpha);
        let (pivot_h_m, dist_m, shoulder_up_m) = self.chase_camera_params();
        let target = interp_pos + Vec3::new(0.0, pivot_h_m * m_to_b, 0.0);
        let look_dir = Vec3::new(
            cam_yaw.sin() * cam_pitch.cos(),
            cam_pitch.sin(),
            -cam_yaw.cos() * cam_pitch.cos(),
        )
        .normalize_or_zero();
        let desired_offset = -look_dir * (dist_m * m_to_b) + Vec3::new(0.0, shoulder_up_m * m_to_b, 0.0);
        let offset_len = desired_offset.length().max(1e-4);
        let ray_dir = desired_offset / offset_len;
        let desired_m = offset_len * scale.max(0.01);
        let dist = interp_dist_m.clamp(1.35, desired_m);
        let eye = target + ray_dir * (dist * m_to_b);
        (eye, look_dir)
    }

    /// Step physics and emit any newly fired projectiles.
    pub fn step(
        &mut self,
        world: &World,
        scale: f32,
        dt: f32,
        next_proj_id: &mut u64,
        out_projectiles: &mut Vec<VehicleProjectile>,
        out_impacts: &mut Vec<ImpactEvent>,
    ) {
        self.snapshot_prev();
        let dt = dt.min(0.05);
        if dt <= 0.0 {
            return;
        }
        let m_to_b = 1.0 / scale.max(0.01);

        self.primary_cooldown = (self.primary_cooldown - dt).max(0.0);
        self.secondary_cooldown = (self.secondary_cooldown - dt).max(0.0);
        self.cannon_recoil = (self.cannon_recoil - 2.8 * dt).max(0.0);
        self.impact_flash = (self.impact_flash - 2.2 * dt).max(0.0);

        let driver_ctrl = self
            .seats
            .iter()
            .position(|s| s.role == SeatRole::Driver && s.occupant.is_some())
            .map(|i| self.seat_controls[i]);

        let gunner_ctrl = self
            .seats
            .iter()
            .position(|s| s.role == SeatRole::Gunner && s.occupant.is_some())
            .map(|i| self.seat_controls[i])
            .or(driver_ctrl);

        match self.kind {
            VehicleKind::Warthog => self.step_warthog(
                world,
                scale,
                m_to_b,
                dt,
                driver_ctrl,
                gunner_ctrl,
                next_proj_id,
                out_projectiles,
            ),
            VehicleKind::Ghost => self.step_ghost(
                world,
                scale,
                m_to_b,
                dt,
                driver_ctrl,
                next_proj_id,
                out_projectiles,
            ),
            VehicleKind::Scorpion => self.step_scorpion(
                world,
                scale,
                m_to_b,
                dt,
                driver_ctrl,
                next_proj_id,
                out_projectiles,
            ),
            VehicleKind::Banshee => self.step_banshee(
                world,
                scale,
                m_to_b,
                dt,
                driver_ctrl,
                next_proj_id,
                out_projectiles,
            ),
            VehicleKind::Titan => self.step_titan(
                world,
                scale,
                m_to_b,
                dt,
                driver_ctrl,
                next_proj_id,
                out_projectiles,
                out_impacts,
            ),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn step_warthog(
        &mut self,
        world: &World,
        scale: f32,
        m_to_b: f32,
        dt: f32,
        driver: Option<VehicleControl>,
        gunner: Option<VehicleControl>,
        next_proj_id: &mut u64,
        out_projectiles: &mut Vec<VehicleProjectile>,
    ) {
        if modern_vehicle_physics_enabled() {
            self.step_warthog_modern(
                world,
                scale,
                m_to_b,
                dt,
                driver,
                gunner,
                next_proj_id,
                out_projectiles,
            );
            return;
        }
        let rot_y = Quat::from_rotation_y(self.yaw);
        let (ground_heights, grounded_count) = self.sample_four_corners(
            world,
            rot_y,
            WHEEL_MOUNTS,
            SUSPENSION_REST,
            SUSPENSION_TRAVEL,
            WHEEL_RADIUS,
            m_to_b,
            dt,
        );
        let any_grounded = grounded_count > 0;

        let ctrl = driver.unwrap_or_default();
        let throttle: f32 = if driver.is_some() { ctrl.throttle } else { 0.0 };
        let steer_in: f32 = if driver.is_some() { ctrl.strafe } else { 0.0 };
        self.handbrake = driver.is_some() && ctrl.jump;
        self.braking = driver.is_some() && (throttle < -0.05 || self.handbrake);
        self.boosting = false;

        // Forward vector in vehicle local +Z (matching 3D model orientation)
        let fwd = self.forward_flat();
        let right = self.right_flat();
        let fwd_speed_m = self.vel.dot(fwd) * scale;
        let lat_speed_m = self.vel.dot(right) * scale;
        let speed_abs = fwd_speed_m.abs();

        let max_steer = 0.60;
        let speed_factor = 1.0 / (1.0 + speed_abs * 0.042);
        let target_steer = steer_in * max_steer * speed_factor;
        self.steer_angle += (target_steer - self.steer_angle) * (11.0 * dt).min(1.0);

        if any_grounded {
            let accel_m = 24.0;
            let max_speed_m = 29.0;
            if throttle.abs() > 0.01 && !self.handbrake {
                let drive = if throttle > 0.0 && fwd_speed_m < max_speed_m {
                    throttle
                } else if throttle < 0.0 && fwd_speed_m > -15.0 {
                    throttle * 0.78
                } else {
                    0.0
                };
                self.vel += fwd * (drive * accel_m * m_to_b * dt);
            } else if self.handbrake {
                let drag = (-fwd_speed_m * 1.35).clamp(-16.0, 16.0);
                self.vel += fwd * (drag * m_to_b * dt);
            } else {
                self.vel += fwd * (-fwd_speed_m * 0.85 * m_to_b * dt);
            }

            let grip = if self.handbrake { 1.55 } else { 7.8 };
            self.vel += right * (-lat_speed_m * grip * m_to_b * dt);

            let turn_sign = if fwd_speed_m >= -0.5 { 1.0 } else { -1.0 };
            let drift_boost = if self.handbrake { 1.5 } else { 1.0 };
            let yaw_rate = self.steer_angle * (fwd_speed_m.abs().min(19.0) * 0.165) * turn_sign * drift_boost;
            self.yaw += yaw_rate * dt;
        } else {
            self.yaw += steer_in * 0.55 * dt;
        }

        self.apply_suspension_and_move(
            world,
            &ground_heights,
            grounded_count,
            SUSPENSION_REST + WHEEL_RADIUS - 0.18,
            Vec3::new(1.15, 0.75, 1.85),
            0.95,
            WHEELBASE_HALF,
            TRACK_HALF,
            m_to_b,
            dt,
        );

        self.wheel_spin += (fwd_speed_m / WHEEL_RADIUS) * dt;
        self.engine_rpm = (speed_abs / 27.0).clamp(0.08, 1.0);

        // M41 LAAG Turret aiming & firing (independent gunner or solo driver!)
        if let Some(g_ctrl) = gunner {
            // Convert Player camera yaw convention (+sin(yaw), -cos(yaw)) to chassis +Z yaw convention
            let desired_world_yaw = std::f32::consts::PI - g_ctrl.aim_yaw;
            let target_rel = wrap_angle(desired_world_yaw - self.yaw);
            let diff = wrap_angle(target_rel - self.turret_yaw);
            self.turret_yaw = wrap_angle(self.turret_yaw + diff * (9.0 * dt).min(1.0));
            self.turret_pitch = (-g_ctrl.aim_pitch).clamp(-0.48, 0.35);

            if g_ctrl.primary_fire {
                self.turret_spin_vel = (self.turret_spin_vel + 38.0 * dt).min(30.0);
                if self.primary_cooldown <= 0.0 && self.turret_spin_vel > 8.0 {
                    self.primary_cooldown = 0.075;
                    let world_turret_yaw = self.yaw + self.turret_yaw;
                    let pitch = -self.turret_pitch;
                    let aim_dir = Vec3::new(
                        world_turret_yaw.sin() * pitch.cos(),
                        pitch.sin(),
                        world_turret_yaw.cos() * pitch.cos(),
                    )
                    .normalize_or_zero();
                    let muzzle_local = Vec3::new(0.0, 1.55, -1.38)
                        + Quat::from_rotation_y(self.turret_yaw) * Vec3::new(0.0, 0.0, 1.35);
                    let muzzle = self.pos + (self.orientation() * muzzle_local) * m_to_b;
                    *next_proj_id += 1;
                    out_projectiles.push(VehicleProjectile {
                        id: *next_proj_id,
                        owner_vehicle_id: self.id,
                        kind: ProjectileKind::ChaingunTracer,
                        pos: muzzle,
                        vel: self.vel + aim_dir * (115.0 * m_to_b),
                        age: 0.0,
                        max_age: 1.6,
                    });
                }
            } else {
                self.turret_spin_vel *= (1.0 - 4.0 * dt).max(0.0);
            }
        } else {
            self.turret_spin_vel *= (1.0 - 4.0 * dt).max(0.0);
        }
        self.turret_spin += self.turret_spin_vel * dt;
    }

    /// Modern 4-wheel substepped XPBD + oriented multi-point SDF Warthog simulation:
    /// - Queries the exact Natural-Only Surface Nets SDF & analytic normals.
    /// - Projects drive thrust along the terrain slope tangent for smooth hill climbing.
    /// - Resolves 8 oriented chassis probe points via XPBD position projection (zero uphill clipping).
    /// - Applies material-aware tire traction, correct roll sign, and dynamic weight transfer.
    #[allow(clippy::too_many_arguments)]
    fn step_warthog_modern(
        &mut self,
        world: &World,
        scale: f32,
        m_to_b: f32,
        dt: f32,
        driver: Option<VehicleControl>,
        gunner: Option<VehicleControl>,
        next_proj_id: &mut u64,
        out_projectiles: &mut Vec<VehicleProjectile>,
    ) {
        let ctrl = driver.unwrap_or_default();
        let occupied = driver.is_some() || gunner.is_some() || self.is_occupied();
        if occupied {
            self.sleeping = false;
            self.idle_timer = 0.0;
        } else if self.sleeping {
            // Parked & unoccupied: zero chunk lookups until bumped or boarded!
            self.engine_rpm = 0.0;
            self.boosting = false;
            self.braking = false;
            self.handbrake = false;
            return;
        }

        let throttle: f32 = if driver.is_some() { ctrl.throttle } else { 0.0 };
        let steer_in: f32 = if driver.is_some() { ctrl.strafe } else { 0.0 };
        self.handbrake = driver.is_some() && ctrl.jump;
        self.braking = driver.is_some() && throttle < -0.05;

        // Turbo boost management (Halo-style off-road overdrive)
        if driver.is_some() && ctrl.boost && throttle > 0.1 && self.boost_energy > 0.08 {
            self.boosting = true;
            self.boost_energy = (self.boost_energy - 0.30 * dt).max(0.0);
        } else {
            self.boosting = false;
            self.boost_energy = (self.boost_energy + 0.24 * dt).min(1.0);
        }

        let spec = vehicle_spec(VehicleKind::Warthog);
        let base_max_speed = spec.map_or(28.0, |s| s.max_speed_mps);
        let boost_mult = spec.map_or(1.35, |s| s.boost_mult);
        let spec_turn_rate = spec.map_or(2.2, |s| s.turn_rate);
        let max_speed_m = if self.boosting { base_max_speed * boost_mult } else { base_max_speed };

        // 2 substeps at 120 Hz = 240 Hz rigid-body suspension (2x cheaper than 480 Hz, rock-solid).
        const SUBSTEPS: usize = 2;
        let sub_dt = dt / SUBSTEPS as f32;
        let wheel_r_b = WHEEL_RADIUS * m_to_b;
        let smooth_on = crate::mesh::smooth_terrain::enabled();

        // High-clearance chassis probes (pulled inside wheel approach angle so bumpers never
        // snag on 1-block steps before the front wheels climb them!).
        const CHASSIS_PROBES_M: [Vec3; 6] = [
            Vec3::new(-0.82, 0.86, 1.50),  // front-left high bumper
            Vec3::new(0.82, 0.86, 1.50),   // front-right high bumper
            Vec3::new(-0.82, 0.86, -1.50), // rear-left bumper
            Vec3::new(0.82, 0.86, -1.50),  // rear-right bumper
            Vec3::new(-0.68, 1.72, 0.20),  // roof-left cage
            Vec3::new(0.68, 1.72, 0.20),   // roof-right cage
        ];

        // Swept wheel-sphere / virtual-ramp contact probe that climbs 1-block steps smoothly
        // on BOTH blocky Minecraft-style terrain and smooth Surface Nets terrain!
        let sample_wheel_ramp = |world: &World, mount_w: Vec3, travel_dir: Vec3, probe_b: f32| {
            let hub = sample_smooth_ground(world, mount_w, probe_b);
            // Leading-edge tire probe ahead along motion/facing direction (0.72 * wheel radius)
            let lead_offset = travel_dir * (wheel_r_b * 0.72);
            let lead = sample_smooth_ground(world, mount_w + lead_offset + Vec3::new(0.0, 0.55 * m_to_b, 0.0), probe_b + 0.55 * m_to_b);
            match (hub, lead) {
                (Some((hy, hn, hb)), Some((ly, ln, lb))) => {
                    let step_h = ly - hy;
                    // Climbable curb / 1-block step (up to 1.18 blocks above current wheel ground):
                    // synthesize a smooth virtual ramp contact & climb normal!
                    if step_h > 0.08 * m_to_b && step_h <= 1.18 * m_to_b.max(1.0) {
                        let ramp_y = hy + step_h * 0.68;
                        let slope_angle = (step_h / (wheel_r_b * 1.45).max(0.25)).atan().clamp(0.0, 0.78);
                        let ramp_n = (Vec3::Y * slope_angle.cos() - travel_dir * slope_angle.sin()).normalize_or(Vec3::Y);
                        let blended_n = if smooth_on { (hn + ln + ramp_n).normalize_or(ramp_n) } else { ramp_n };
                        Some((ramp_y, blended_n, lb))
                    } else if ly > hy && step_h <= 0.08 * m_to_b {
                        Some((ly, (hn + ln).normalize_or(hn), lb))
                    } else {
                        Some((hy, hn, hb))
                    }
                }
                (Some(h), None) => Some(h),
                (None, Some((ly, ln, lb))) => Some((ly, ln, lb)),
                (None, None) => None,
            }
        };

        for _ in 0..SUBSTEPS {
            let orient = self.orientation();
            let fwd_flat = self.forward_flat();
            let right_flat = self.right_flat();
            let up_chassis = orient * Vec3::Y;

            let mut ground_heights = [self.pos.y - 2.0 * m_to_b; 4];
            let mut grounded_count = 0usize;
            let mut avg_normal = Vec3::ZERO;
            let mut avg_grip = 0.0f32;
            let mut avg_drag = 0.0f32;

            // Direction the tire's leading edge faces (forward when moving/accelerating forward, else reverse)
            let fwd_sign = if self.vel.dot(fwd_flat) >= -0.25 && throttle >= -0.1 { 1.0 } else { -1.0 };
            let tire_lead_dir = fwd_flat * fwd_sign;

            // Independent 4-wheel spring-damper forces & 6-DOF pitch/roll torques!
            let mut total_susp_vy = 0.0f32;
            let mut pitch_torque = 0.0f32;
            let mut roll_torque = 0.0f32;

            // Lively Halo off-road suspension tuning (damping ratio ~0.52: bouncy, responsive, absorbs jumps)
            let susp_k = 46.0f32;
            let susp_c = 7.2f32;
            let rest_len_b = (SUSPENSION_REST + WHEEL_RADIUS) * m_to_b;
            let travel_b = (SUSPENSION_TRAVEL + 0.28) * m_to_b;

            for (i, &mount) in WHEEL_MOUNTS.iter().enumerate() {
                let local_mount_b = mount * m_to_b;
                let arm_world = orient * local_mount_b;
                let world_mount = self.pos + arm_world;
                let probe_b = rest_len_b + travel_b + 0.9 * m_to_b;

                if let Some((gy, gnorm, block)) = sample_wheel_ramp(world, world_mount, tire_lead_dir, probe_b) {
                    ground_heights[i] = gy;
                    let wheel_bottom = world_mount.y - rest_len_b;
                    let comp_b = gy - wheel_bottom;
                    if comp_b >= -0.12 * m_to_b {
                        self.wheel_grounded[i] = true;
                        grounded_count += 1;
                        avg_normal += gnorm;
                        let (g, d) = surface_traction(block);
                        avg_grip += g;
                        avg_drag += d;

                        let clamped_comp = comp_b.clamp(0.0, travel_b * 1.45);
                        // Point vertical velocity at this wheel corner including pitch & roll angular velocity
                        let corner_vy = self.vel.y
                            - self.ang_vel.x * (mount.z * m_to_b)
                            + self.ang_vel.z * (mount.x * m_to_b);
                        let force_y = (clamped_comp * susp_k - corner_vy * susp_c).max(0.0) * 0.25;
                        total_susp_vy += force_y;
                        // Pitch > 0 tips nose (+Z) down, so upward force at front (+Z) produces NEGATIVE pitch torque!
                        // Roll > 0 lifts right (+X) up, so upward force at right (+X) produces POSITIVE roll torque!
                        pitch_torque += -force_y * (mount.z / (WHEELBASE_HALF * 1.35)) * scale;
                        roll_torque += force_y * (mount.x / (TRACK_HALF * 1.25)) * scale;

                        let norm = (comp_b / (SUSPENSION_TRAVEL * m_to_b)).clamp(0.0, 1.0);
                        self.suspension_compression[i] +=
                            (norm - self.suspension_compression[i]) * (24.0 * sub_dt).min(1.0);
                    } else {
                        self.wheel_grounded[i] = false;
                        self.suspension_compression[i] *= (1.0 - 10.0 * sub_dt).max(0.0);
                    }
                } else {
                    self.wheel_grounded[i] = false;
                    self.suspension_compression[i] *= (1.0 - 10.0 * sub_dt).max(0.0);
                }
            }

            let ground_normal = if grounded_count > 0 {
                (avg_normal / grounded_count as f32).normalize_or(Vec3::Y)
            } else {
                Vec3::Y
            };
            let grip_mult = if grounded_count > 0 { avg_grip / grounded_count as f32 } else { 1.0 };
            let drag_mult = if grounded_count > 0 { avg_drag / grounded_count as f32 } else { 1.0 };

            // Tangent basis aligned with terrain slope / virtual ramp so climbing hills & 1-block steps has full torque!
            let fwd_slope = (fwd_flat - ground_normal * fwd_flat.dot(ground_normal)).normalize_or(fwd_flat);
            let right_slope = (right_flat - ground_normal * right_flat.dot(ground_normal)).normalize_or(right_flat);

            let fwd_speed_m = self.vel.dot(fwd_slope) * scale;
            let lat_speed_m = self.vel.dot(right_slope) * scale;
            let speed_abs = fwd_speed_m.abs();

            // Halo-style camera-directed steering + crisp A/D override:
            // When driving with W/S, gently steer toward camera aim yaw; A/D overrides directly!
            let cam_steer = if driver.is_some() && throttle.abs() > 0.05 && steer_in.abs() < 0.05 {
                let desired_yaw = std::f32::consts::PI - ctrl.aim_yaw;
                let yaw_err = wrap_angle(desired_yaw - self.yaw);
                let dir_sign = if throttle >= 0.0 { 1.0 } else { -1.0 };
                (yaw_err * dir_sign * 1.15).clamp(-1.0, 1.0)
            } else {
                steer_in
            };

            let max_steer = 0.65;
            let speed_factor = 1.0 / (1.0 + speed_abs * 0.028);
            let target_steer = cam_steer * max_steer * speed_factor;
            self.steer_angle += (target_steer - self.steer_angle) * (15.0 * sub_dt).min(1.0);

            // Gravity + 4-wheel suspension lift
            self.vel.y += (total_susp_vy - GRAVITY * m_to_b) * sub_dt;

            if grounded_count > 0 {
                // Prevent bottoming out on steep landings or 1-block steps
                let max_ground_y = ground_heights
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| self.wheel_grounded[*i])
                    .map(|(_, &y)| y)
                    .fold(f32::NEG_INFINITY, f32::max);
                let min_chassis_y = max_ground_y + (WHEEL_RADIUS * 0.55) * m_to_b;
                if self.pos.y < min_chassis_y {
                    self.pos.y = min_chassis_y;
                    if self.vel.y < 0.0 {
                        self.vel.y = 0.0;
                    }
                }

                // Drive / brake / Halo powerslide (Space keeps 78% throttle active for real drifting!)
                let accel_m = if self.boosting { 38.0 } else { 27.0 } * grip_mult.clamp(0.50, 1.25);
                if throttle.abs() > 0.01 {
                    let drift_scale = if self.handbrake { 0.78 } else { 1.0 };
                    let drive = if throttle > 0.0 && fwd_speed_m < max_speed_m {
                        throttle * drift_scale
                    } else if throttle < 0.0 && fwd_speed_m > -16.0 {
                        throttle * 0.82 * drift_scale
                    } else {
                        0.0
                    };
                    self.vel += fwd_slope * (drive * accel_m * m_to_b * sub_dt);
                    // Weight transfer: squat nose up on throttle, dive on reverse/brake
                    pitch_torque += -drive * 2.2;
                } else if self.handbrake {
                    let brake = (-fwd_speed_m * 2.1 * grip_mult).clamp(-22.0, 22.0);
                    self.vel += fwd_slope * (brake * m_to_b * sub_dt);
                    pitch_torque += 2.6 * fwd_speed_m.signum();
                } else {
                    self.vel += fwd_slope * (-fwd_speed_m * 0.65 * drag_mult * m_to_b * sub_dt);
                }

                // Lateral tire grip (low during Space handbrake for sweeping Halo powerslides!)
                let base_grip = if self.handbrake { 1.35 } else { 7.8 };
                let lat_grip = (base_grip * grip_mult).clamp(0.75, 11.0);
                self.vel += right_slope * (-lat_speed_m * lat_grip * m_to_b * sub_dt);
                // Body roll into corners from lateral acceleration
                roll_torque += (lat_speed_m * 0.24).clamp(-2.8, 2.8);

                // Yaw angular dynamics (real yaw momentum so powerslides whip and counter-steer!)
                let turn_sign = if fwd_speed_m >= -0.4 { 1.0 } else { -1.0 };
                let drift_boost = if self.handbrake { 1.65 } else { 1.0 };
                let target_yaw_rate = self.steer_angle
                    * (fwd_speed_m.abs().min(22.0) * 0.095 * spec_turn_rate)
                    * turn_sign
                    * drift_boost
                    * (0.70 + 0.30 * grip_mult);
                let yaw_resp = if self.handbrake { 5.2 } else { 11.5 };
                self.ang_vel.y += (target_yaw_rate - self.ang_vel.y) * (yaw_resp * sub_dt).min(1.0);

                // Apply 6-DOF pitch & roll angular acceleration + off-road angular damping
                self.ang_vel.x += pitch_torque * sub_dt;
                self.ang_vel.z += roll_torque * sub_dt;
                // Gentle upright self-stabilization (Halo Warthog anti-rollover feel)
                let upright_k = if up_chassis.y < 0.35 { 5.5 } else { 2.4 };
                self.ang_vel.x += -self.pitch * upright_k * sub_dt;
                self.ang_vel.z += -self.roll * upright_k * sub_dt;
                self.ang_vel.x *= (1.0 - 4.8 * sub_dt).max(0.0);
                self.ang_vel.z *= (1.0 - 5.2 * sub_dt).max(0.0);
            } else {
                // Mid-air: preserve jump momentum + fun Halo air pitch/yaw/roll control!
                if driver.is_some() {
                    self.ang_vel.y += (steer_in * 1.35 - self.ang_vel.y) * (2.6 * sub_dt).min(1.0);
                    self.ang_vel.x += (throttle * 0.95 - self.pitch * 1.1) * sub_dt;
                    self.ang_vel.z += (-steer_in * 0.55 - self.roll * 1.6) * sub_dt;
                } else {
                    self.ang_vel.x += -self.pitch * 1.8 * sub_dt;
                    self.ang_vel.z += -self.roll * 1.8 * sub_dt;
                }
                self.ang_vel *= (1.0 - 1.4 * sub_dt).max(0.0);
            }

            // Integrate orientation from real angular velocity
            self.yaw = wrap_angle(self.yaw + self.ang_vel.y * sub_dt);
            self.pitch = (self.pitch + self.ang_vel.x * sub_dt).clamp(-0.78, 0.78);
            self.roll = (self.roll + self.ang_vel.z * sub_dt).clamp(-0.72, 0.72);

            // Integrate position
            self.pos += self.vel * sub_dt;

            // Consistent chassis collision: smooth SDF when smooth terrain is active,
            // clean discrete voxel slide when blocky terrain is active!
            let orient_after = self.orientation();
            if smooth_on {
                let probe_margin = 0.14 * m_to_b;
                let mut accum_push = Vec3::ZERO;
                let mut push_hits = 0usize;
                for &local_probe in &CHASSIS_PROBES_M {
                    let world_pt = self.pos + (orient_after * local_probe) * m_to_b;
                    let (sdf, normal) = sample_smooth_sdf(world, world_pt);
                    if sdf < probe_margin {
                        let pen = probe_margin - sdf;
                        accum_push += normal * pen;
                        push_hits += 1;
                        let vn = self.vel.dot(normal);
                        if vn < 0.0 {
                            // Zero-bounce inelastic slide (1.0 instead of 1.08 eliminates corner jitter)
                            self.vel -= normal * vn;
                        }
                    }
                }
                if push_hits > 0 {
                    self.pos += (accum_push / push_hits as f32) * 0.85;
                }
            } else {
                // High-clearance blocky chassis collision (above 1-block step height so wheels climb!)
                let half_ext = Vec3::new(0.95, 0.55, 0.95) * m_to_b;
                let center_y = 1.35 * m_to_b;
                let center_off = Vec3::new(0.0, center_y, 0.0);
                if collides_world(world, self.pos + center_off - half_ext, self.pos + center_off + half_ext) {
                    // Gently back out horizontally without killing vertical wheel climb
                    self.pos.x -= self.vel.x * sub_dt;
                    self.pos.z -= self.vel.z * sub_dt;
                    self.vel.x *= 0.25;
                    self.vel.z *= 0.25;
                }
            }

            self.precise_pos = self.pos.as_dvec3();
        }

        // Sleep check for unoccupied parked vehicles
        if !occupied
            && self.wheel_grounded.iter().any(|&g| g)
            && self.vel.length_squared() < 0.004 * m_to_b * m_to_b
            && self.ang_vel.length_squared() < 0.004
        {
            self.idle_timer += dt;
            if self.idle_timer > 0.8 {
                self.vel = Vec3::ZERO;
                self.ang_vel = Vec3::ZERO;
                self.sleeping = true;
            }
        } else {
            self.idle_timer = 0.0;
        }

        let fwd = self.forward_flat();
        let fwd_speed_m = self.vel.dot(fwd) * scale;
        self.wheel_spin += (fwd_speed_m / WHEEL_RADIUS) * dt;
        self.engine_rpm = (fwd_speed_m.abs() / max_speed_m).clamp(0.08, 1.0);

        // M41 LAAG Turret aiming & firing (independent gunner or solo driver)
        if let Some(g_ctrl) = gunner {
            let desired_world_yaw = std::f32::consts::PI - g_ctrl.aim_yaw;
            let target_rel = wrap_angle(desired_world_yaw - self.yaw);
            let diff = wrap_angle(target_rel - self.turret_yaw);
            self.turret_yaw = wrap_angle(self.turret_yaw + diff * (10.5 * dt).min(1.0));
            self.turret_pitch = (-g_ctrl.aim_pitch).clamp(-0.52, 0.38);

            if g_ctrl.primary_fire {
                self.turret_spin_vel = (self.turret_spin_vel + 42.0 * dt).min(32.0);
                if self.primary_cooldown <= 0.0 && self.turret_spin_vel > 8.0 {
                    self.primary_cooldown = 0.072;
                    let world_turret_yaw = self.yaw + self.turret_yaw;
                    let pitch = -self.turret_pitch;
                    let aim_dir = Vec3::new(
                        world_turret_yaw.sin() * pitch.cos(),
                        pitch.sin(),
                        world_turret_yaw.cos() * pitch.cos(),
                    )
                    .normalize_or_zero();
                    let muzzle_local = Vec3::new(0.0, 1.55, -1.38)
                        + Quat::from_rotation_y(self.turret_yaw) * Vec3::new(0.0, 0.0, 1.35);
                    let muzzle = self.pos + (self.orientation() * muzzle_local) * m_to_b;
                    *next_proj_id += 1;
                    out_projectiles.push(VehicleProjectile {
                        id: *next_proj_id,
                        owner_vehicle_id: self.id,
                        kind: ProjectileKind::ChaingunTracer,
                        pos: muzzle,
                        vel: self.vel + aim_dir * (118.0 * m_to_b),
                        age: 0.0,
                        max_age: 1.6,
                    });
                }
            } else {
                self.turret_spin_vel *= (1.0 - 4.0 * dt).max(0.0);
            }
        } else {
            self.turret_spin_vel *= (1.0 - 4.0 * dt).max(0.0);
        }
        self.turret_spin += self.turret_spin_vel * dt;
    }

    fn step_ghost(
        &mut self,
        world: &World,
        scale: f32,
        m_to_b: f32,
        dt: f32,
        driver: Option<VehicleControl>,
        next_proj_id: &mut u64,
        out_projectiles: &mut Vec<VehicleProjectile>,
    ) {
        let hover_mounts = [
            Vec3::new(-0.95, 0.30, 1.15),
            Vec3::new(0.95, 0.30, 1.15),
            Vec3::new(-0.95, 0.30, -1.15),
            Vec3::new(0.95, 0.30, -1.15),
        ];
        let rot_y = Quat::from_rotation_y(self.yaw);
        let (ground_heights, grounded_count) = self.sample_four_corners(
            world,
            rot_y,
            hover_mounts,
            0.95,
            0.65,
            0.35,
            m_to_b,
            dt,
        );

        let ctrl = driver.unwrap_or_default();
        // Halo 2 Ghost: yaw smoothly tracks camera look direction!
        if driver.is_some() {
            let desired_yaw = std::f32::consts::PI - ctrl.aim_yaw;
            let yaw_err = wrap_angle(desired_yaw - self.yaw);
            let max_turn = if self.boosting { 2.4 } else { 5.2 };
            self.yaw = wrap_angle(self.yaw + yaw_err.clamp(-max_turn * dt, max_turn * dt));
            // Banking into strafes & yaw turns
            let target_roll = (-ctrl.strafe * 0.28 + yaw_err * 0.32).clamp(-0.48, 0.48);
            self.roll += (target_roll - self.roll) * (8.5 * dt).min(1.0);
        } else {
            self.roll += (0.0 - self.roll) * (5.0 * dt).min(1.0);
        }

        // Boost management
        if driver.is_some() && ctrl.boost && self.boost_energy > 0.08 {
            self.boosting = true;
            self.boost_energy = (self.boost_energy - 0.38 * dt).max(0.0);
        } else {
            self.boosting = false;
            self.boost_energy = (self.boost_energy + 0.26 * dt).min(1.0);
        }

        let fwd = self.forward_flat();
        let right = self.right_flat();
        if driver.is_some() {
            if self.boosting {
                // Halo 2 Boost Overdrive: explosive forward thrust, reduced strafe
                self.vel += fwd * (38.0 * m_to_b * dt);
                self.vel += right * (-ctrl.strafe * 8.0 * m_to_b * dt);
            } else {
                // Omnidirectional hover thrust + strafe!
                self.vel += fwd * (ctrl.throttle * 25.0 * m_to_b * dt);
                self.vel += right * (-ctrl.strafe * 20.0 * m_to_b * dt);
                if ctrl.jump {
                    // Extra repulsor hop over boulders
                    self.vel.y += 14.0 * m_to_b * dt;
                }
            }
        }

        // Smooth aerodynamic/repulsor drag
        let horiz_vel = Vec3::new(self.vel.x, 0.0, self.vel.z);
        let max_spd = if self.boosting { 36.0 } else { 23.0 };
        let drag_rate = if driver.is_some() { 1.15 } else { 2.4 };
        self.vel.x -= horiz_vel.x * drag_rate * dt;
        self.vel.z -= horiz_vel.z * drag_rate * dt;
        let cur_spd_m = Vec3::new(self.vel.x, 0.0, self.vel.z).length() * scale;
        if cur_spd_m > max_spd {
            let clamp_ratio = max_spd / cur_spd_m;
            self.vel.x *= clamp_ratio;
            self.vel.z *= clamp_ratio;
        }

        // Repulsor hover cushion (glides ~1.15m above terrain or water!)
        self.apply_suspension_and_move(
            world,
            &ground_heights,
            grounded_count,
            1.22,
            Vec3::new(1.05, 0.58, 1.45),
            0.75,
            1.15,
            0.95,
            m_to_b,
            dt,
        );
        if self.boosting {
            self.pitch += (0.14 - self.pitch) * (7.0 * dt).min(1.0);
        }
        self.engine_rpm = (cur_spd_m / 32.0).clamp(0.18, 1.0);

        // Twin Rapid Plasma Cannons (disabled while boosting, just like Halo 2!)
        if let Some(c) = driver {
            if c.primary_fire && !self.boosting && self.primary_cooldown <= 0.0 {
                self.primary_cooldown = 0.11;
                self.barrel_toggle ^= 1;
                let side = if self.barrel_toggle == 0 { -0.42 } else { 0.42 };
                let pitch = c.aim_pitch.clamp(-0.35, 0.45);
                let aim_dir = Vec3::new(
                    self.yaw.sin() * pitch.cos(),
                    pitch.sin(),
                    self.yaw.cos() * pitch.cos(),
                )
                .normalize_or_zero();
                let muzzle = self.pos + (self.orientation() * Vec3::new(side, 0.62, 1.65)) * m_to_b;
                *next_proj_id += 1;
                out_projectiles.push(VehicleProjectile {
                    id: *next_proj_id,
                    owner_vehicle_id: self.id,
                    kind: ProjectileKind::PlasmaBolt,
                    pos: muzzle,
                    vel: self.vel + aim_dir * (78.0 * m_to_b),
                    age: 0.0,
                    max_age: 1.8,
                });
            }
        }
    }

    fn step_scorpion(
        &mut self,
        world: &World,
        scale: f32,
        m_to_b: f32,
        dt: f32,
        driver: Option<VehicleControl>,
        next_proj_id: &mut u64,
        out_projectiles: &mut Vec<VehicleProjectile>,
    ) {
        let track_mounts = [
            Vec3::new(-1.55, 0.35, 2.10),
            Vec3::new(1.55, 0.35, 2.10),
            Vec3::new(-1.55, 0.35, -2.10),
            Vec3::new(1.55, 0.35, -2.10),
        ];
        let rot_y = Quat::from_rotation_y(self.yaw);
        let (ground_heights, grounded_count) = self.sample_four_corners(
            world,
            rot_y,
            track_mounts,
            0.60,
            0.45,
            0.58,
            m_to_b,
            dt,
        );

        let ctrl = driver.unwrap_or_default();
        let throttle: f32 = if driver.is_some() { ctrl.throttle } else { 0.0 };
        let steer_in: f32 = if driver.is_some() { ctrl.strafe } else { 0.0 };

        let fwd = self.forward_flat();
        let right = self.right_flat();
        let fwd_speed_m = self.vel.dot(fwd) * scale;
        let lat_speed_m = self.vel.dot(right) * scale;

        if grounded_count > 0 {
            // Scorpion neutral-steer pivot turning in place + heavy torque!
            let turn_rate = 1.15;
            let rev_flip = if throttle < -0.1 { -1.0 } else { 1.0 };
            self.yaw = wrap_angle(self.yaw + steer_in * turn_rate * rev_flip * dt);

            let max_tank_speed = 13.5;
            if throttle.abs() > 0.01 {
                if fwd_speed_m.abs() < max_tank_speed || throttle.signum() != fwd_speed_m.signum() {
                    self.vel += fwd * (throttle * 18.0 * m_to_b * dt);
                }
            } else {
                self.vel += fwd * (-fwd_speed_m * 3.2 * m_to_b * dt);
            }
            // Extremely high lateral track grip (tanks don't drift sideways!)
            self.vel += right * (-lat_speed_m * 14.0 * m_to_b * dt);
        }

        self.apply_suspension_and_move(
            world,
            &ground_heights,
            grounded_count,
            0.98,
            Vec3::new(1.75, 0.95, 2.55),
            1.15,
            2.10,
            1.55,
            m_to_b,
            dt,
        );
        self.wheel_spin += (fwd_speed_m / 0.58) * dt;
        self.engine_rpm = (fwd_speed_m.abs() / 13.5).clamp(0.15, 1.0);

        if let Some(c) = driver {
            let desired_world_yaw = std::f32::consts::PI - c.aim_yaw;
            let target_rel = wrap_angle(desired_world_yaw - self.yaw);
            let diff = wrap_angle(target_rel - self.turret_yaw);
            self.turret_yaw = wrap_angle(self.turret_yaw + diff.clamp(-1.8 * dt, 1.8 * dt));
            self.turret_pitch = (-c.aim_pitch).clamp(-0.52, 0.22);

            let world_turret_yaw = self.yaw + self.turret_yaw;
            let pitch = -self.turret_pitch;
            let aim_dir = Vec3::new(
                world_turret_yaw.sin() * pitch.cos(),
                pitch.sin(),
                world_turret_yaw.cos() * pitch.cos(),
            )
            .normalize_or_zero();

            // Primary: 90mm High-Velocity Tank Cannon (with chassis recoil impulse!)
            if c.primary_fire && self.primary_cooldown <= 0.0 {
                self.primary_cooldown = 2.1;
                self.cannon_recoil = 1.0;
                self.vel -= Vec3::new(aim_dir.x, 0.0, aim_dir.z) * (2.6 * m_to_b);
                self.pitch -= 0.055;
                let muzzle_local = Vec3::new(0.0, 1.92, -0.35)
                    + Quat::from_rotation_y(self.turret_yaw) * Vec3::new(0.0, 0.15, 3.65);
                let muzzle = self.pos + (self.orientation() * muzzle_local) * m_to_b;
                *next_proj_id += 1;
                out_projectiles.push(VehicleProjectile {
                    id: *next_proj_id,
                    owner_vehicle_id: self.id,
                    kind: ProjectileKind::TankShell,
                    pos: muzzle,
                    vel: self.vel + aim_dir * (135.0 * m_to_b),
                    age: 0.0,
                    max_age: 4.0,
                });
            }

            // Secondary: Coaxial Machine Gun
            if c.secondary_fire && self.secondary_cooldown <= 0.0 {
                self.secondary_cooldown = 0.09;
                let muzzle_local = Vec3::new(0.0, 1.85, -0.35)
                    + Quat::from_rotation_y(self.turret_yaw) * Vec3::new(0.35, 0.05, 2.2);
                let muzzle = self.pos + (self.orientation() * muzzle_local) * m_to_b;
                *next_proj_id += 1;
                out_projectiles.push(VehicleProjectile {
                    id: *next_proj_id,
                    owner_vehicle_id: self.id,
                    kind: ProjectileKind::ChaingunTracer,
                    pos: muzzle,
                    vel: self.vel + aim_dir * (105.0 * m_to_b),
                    age: 0.0,
                    max_age: 1.6,
                });
            }
        }
    }

    fn step_banshee(
        &mut self,
        world: &World,
        scale: f32,
        m_to_b: f32,
        dt: f32,
        driver: Option<VehicleControl>,
        next_proj_id: &mut u64,
        out_projectiles: &mut Vec<VehicleProjectile>,
    ) {
        if let Some(c) = driver {
            // Aerodynamic Halo 2 Banshee flight: mouse look steers yaw & pitch, yaw rate banks roll!
            let desired_yaw = std::f32::consts::PI - c.aim_yaw;
            let yaw_err = wrap_angle(desired_yaw - self.yaw);
            let turn_speed = if self.boosting { 1.7 } else { 2.8 };
            let yaw_step = yaw_err.clamp(-turn_speed * dt, turn_speed * dt);
            self.yaw = wrap_angle(self.yaw + yaw_step);

            // Pitch follows aim_pitch (positive aim_pitch = nose up -> negative X-rot in +Z forward convention)
            let desired_pitch = (-c.aim_pitch).clamp(-0.95, 0.95);
            self.pitch += (desired_pitch - self.pitch) * (4.5 * dt).min(1.0);

            // Bank roll into turns + manual strafe roll
            let target_roll = (yaw_err * 0.65 - c.strafe * 0.55).clamp(-1.05, 1.05);
            self.roll += (target_roll - self.roll) * (6.0 * dt).min(1.0);

            if c.boost && self.boost_energy > 0.06 {
                self.boosting = true;
                self.boost_energy = (self.boost_energy - 0.34 * dt).max(0.0);
            } else {
                self.boosting = false;
                self.boost_energy = (self.boost_energy + 0.24 * dt).min(1.0);
            }

            let flight_dir = self.orientation() * Vec3::Z;
            // Banshees maintain minimum cruise airspeed unless braking (`S` / throttle < 0)
            let target_speed_m = if self.boosting {
                44.0
            } else if c.throttle < -0.1 {
                6.5
            } else if c.throttle > 0.1 {
                30.0
            } else {
                19.0
            };
            let desired_vel = flight_dir * (target_speed_m * m_to_b)
                + Vec3::Y * (if c.jump { 9.5 * m_to_b } else { 0.0 });
            self.vel += (desired_vel - self.vel) * (4.2 * dt).min(1.0);

            // Weapons
            if c.primary_fire && !self.boosting && self.primary_cooldown <= 0.0 {
                self.primary_cooldown = 0.12;
                self.barrel_toggle ^= 1;
                let side = if self.barrel_toggle == 0 { -0.85 } else { 0.85 };
                let muzzle = self.pos + (self.orientation() * Vec3::new(side, 0.35, 1.75)) * m_to_b;
                *next_proj_id += 1;
                out_projectiles.push(VehicleProjectile {
                    id: *next_proj_id,
                    owner_vehicle_id: self.id,
                    kind: ProjectileKind::PlasmaBolt,
                    pos: muzzle,
                    vel: self.vel + flight_dir * (88.0 * m_to_b),
                    age: 0.0,
                    max_age: 2.0,
                });
            }
            if c.secondary_fire && !self.boosting && self.secondary_cooldown <= 0.0 {
                self.secondary_cooldown = 2.6;
                let muzzle = self.pos + (self.orientation() * Vec3::new(0.0, 0.15, 2.05)) * m_to_b;
                *next_proj_id += 1;
                out_projectiles.push(VehicleProjectile {
                    id: *next_proj_id,
                    owner_vehicle_id: self.id,
                    kind: ProjectileKind::FuelRod,
                    pos: muzzle,
                    vel: self.vel + flight_dir * (64.0 * m_to_b),
                    age: 0.0,
                    max_age: 3.5,
                });
            }
        } else {
            // Unoccupied Banshee gently settles to the ground on landing skids
            self.boosting = false;
            self.pitch += (0.0 - self.pitch) * (3.5 * dt).min(1.0);
            self.roll += (0.0 - self.roll) * (3.5 * dt).min(1.0);
            self.vel.x *= (1.0 - 2.5 * dt).max(0.0);
            self.vel.z *= (1.0 - 2.5 * dt).max(0.0);
            self.vel.y -= GRAVITY * 0.55 * m_to_b * dt;
            if let Some(gy) = sample_ground_y(world, self.pos + Vec3::Y * m_to_b, 3.0 * m_to_b) {
                let rest_y = gy + 0.85 * m_to_b;
                if self.pos.y < rest_y {
                    self.pos.y = rest_y;
                    if self.vel.y < 0.0 {
                        self.vel.y = 0.0;
                    }
                }
            }
        }

        self.move_aabb_colliding(world, Vec3::new(1.35, 0.65, 1.65) * m_to_b, 0.75 * m_to_b, dt);
        self.engine_rpm = ((self.vel.length() * scale) / 40.0).clamp(0.20, 1.0);
    }

    #[allow(clippy::too_many_arguments)]
    fn step_titan(
        &mut self,
        world: &World,
        scale: f32,
        m_to_b: f32,
        dt: f32,
        driver: Option<VehicleControl>,
        next_proj_id: &mut u64,
        out_projectiles: &mut Vec<VehicleProjectile>,
        out_impacts: &mut Vec<ImpactEvent>,
    ) {
        // Regenerate Titanfall Dash Charges (up to 2.0)
        self.dash_charges = (self.dash_charges + 0.36 * dt).min(2.0);
        self.dash_cooldown = (self.dash_cooldown - dt).max(0.0);

        // Orbital Titanfall Drop-In!
        if self.drop_active {
            self.vel = Vec3::new(0.0, -78.0 * m_to_b, 0.0);
            self.pitch = 0.0;
            self.roll = 0.0;
            let prev_y = self.pos.y;
            self.move_aabb_colliding(world, Vec3::new(1.25, 1.9, 1.25) * m_to_b, 2.0 * m_to_b, dt);
            if (self.pos.y - prev_y).abs() < 0.25 * dt * 78.0 * m_to_b || self.vel.y == 0.0 {
                // TITANFALL LANDING IMPACT!
                self.drop_active = false;
                self.vel = Vec3::ZERO;
                self.impact_flash = 1.0;
                out_impacts.push(ImpactEvent {
                    pos: self.pos,
                    crater_radius_m: 2.2,
                    kind: ProjectileKind::TankShell,
                });
            }
            return;
        }

        let ground_y = sample_smooth_ground(world, self.pos + Vec3::Y * (1.5 * m_to_b), 3.2 * m_to_b)
            .map(|(gy, _, _)| gy);
        let grounded = ground_y.is_some_and(|gy| self.pos.y - gy <= 0.35 * m_to_b);
        self.wheel_grounded = [grounded; 4];

        if let Some(c) = driver {
            let desired_world_yaw = std::f32::consts::PI - c.aim_yaw;
            // Pelvis turns quickly toward movement/look, upper torso tracks aim immediately.
            let yaw_diff = wrap_angle(desired_world_yaw - self.yaw);
            self.yaw = wrap_angle(self.yaw + yaw_diff * (10.0 * dt).min(1.0));
            self.turret_yaw = wrap_angle(desired_world_yaw - self.yaw).clamp(-1.1, 1.1);
            self.turret_pitch = (-c.aim_pitch).clamp(-0.65, 0.65);

            let fwd = self.forward_flat();
            let right = self.right_flat();
            let wish_dir = (fwd * c.throttle + right * (-c.strafe)).normalize_or_zero();

            // Titan Directional Dash!
            if c.boost && self.dash_charges >= 1.0 && self.dash_cooldown <= 0.0 {
                let dash_dir = if wish_dir.length_squared() > 0.01 {
                    wish_dir
                } else {
                    fwd
                };
                self.dash_charges -= 1.0;
                self.dash_cooldown = 0.42;
                self.boosting = true;
                self.vel.x = dash_dir.x * (34.0 * m_to_b);
                self.vel.z = dash_dir.z * (34.0 * m_to_b);
            } else if self.dash_cooldown <= 0.1 {
                self.boosting = false;
            }

            let walk_speed = 16.5;
            if !self.boosting {
                let target_vx = wish_dir.x * (walk_speed * m_to_b);
                let target_vz = wish_dir.z * (walk_speed * m_to_b);
                let accel = if grounded { 20.0 } else { 9.0 };
                self.vel.x += (target_vx - self.vel.x) * (accel * dt).min(1.0);
                self.vel.z += (target_vz - self.vel.z) * (accel * dt).min(1.0);
            }

            // VTOL Jump Jets (`Space`)
            if c.jump && self.boost_energy > 0.05 {
                self.boost_energy = (self.boost_energy - 0.45 * dt).max(0.0);
                self.vel.y = (self.vel.y + 46.0 * m_to_b * dt).min(13.0 * m_to_b);
            } else if grounded {
                self.boost_energy = (self.boost_energy + 0.40 * dt).min(1.0);
            }

            // Weapons: XO-16 Accelerator Cannon + Shoulder Micro-Rocket Salvo
            let aim_yaw = self.yaw + self.turret_yaw;
            let aim_pitch = -self.turret_pitch;
            let aim_dir = Vec3::new(
                aim_yaw.sin() * aim_pitch.cos(),
                aim_pitch.sin(),
                aim_yaw.cos() * aim_pitch.cos(),
            )
            .normalize_or_zero();

            if c.primary_fire && self.primary_cooldown <= 0.0 {
                self.primary_cooldown = 0.11;
                self.cannon_recoil = 0.65;
                let muzzle = self.pos
                    + (Quat::from_rotation_y(aim_yaw) * Vec3::new(1.15, 2.85, 1.85)) * m_to_b;
                *next_proj_id += 1;
                out_projectiles.push(VehicleProjectile {
                    id: *next_proj_id,
                    owner_vehicle_id: self.id,
                    kind: ProjectileKind::ChaingunTracer,
                    pos: muzzle,
                    vel: self.vel + aim_dir * (125.0 * m_to_b),
                    age: 0.0,
                    max_age: 1.8,
                });
            }

            if c.secondary_fire && self.secondary_cooldown <= 0.0 {
                self.secondary_cooldown = 1.65;
                for i in 0..3 {
                    let spread = Vec3::new((i as f32 - 1.0) * 0.035, (i as f32 % 2.0) * 0.025, 0.0);
                    let dir = (aim_dir + Quat::from_rotation_y(aim_yaw) * spread).normalize_or_zero();
                    let pod = self.pos
                        + (Quat::from_rotation_y(aim_yaw) * Vec3::new(-0.95, 3.85, 0.45)) * m_to_b;
                    *next_proj_id += 1;
                    out_projectiles.push(VehicleProjectile {
                        id: *next_proj_id,
                        owner_vehicle_id: self.id,
                        kind: ProjectileKind::MicroRocket,
                        pos: pod,
                        vel: self.vel + dir * (74.0 * m_to_b),
                        age: 0.0,
                        max_age: 2.8,
                    });
                }
            }
        } else {
            // Auto-Titan guard stance
            self.vel.x *= (1.0 - 6.0 * dt).max(0.0);
            self.vel.z *= (1.0 - 6.0 * dt).max(0.0);
            self.boosting = false;
        }

        // Gravity & step-up over 1.2m ledges
        self.vel.y -= GRAVITY * m_to_b * dt;
        if let Some(gy) = ground_y {
            if self.pos.y < gy && (gy - self.pos.y) < 1.25 * m_to_b {
                self.pos.y = gy;
                if self.vel.y < 0.0 {
                    self.vel.y = 0.0;
                }
            }
        }
        self.move_aabb_colliding(world, Vec3::new(1.15, 1.90, 1.15) * m_to_b, 1.98 * m_to_b, dt);

        let horiz_spd_m = Vec3::new(self.vel.x, 0.0, self.vel.z).length() * scale;
        if grounded && horiz_spd_m > 0.3 {
            self.stride_phase = (self.stride_phase + horiz_spd_m * 0.52 * dt) % std::f32::consts::TAU;
        }
        self.engine_rpm = (horiz_spd_m / 18.0).clamp(0.12, 1.0);
    }

    #[allow(clippy::too_many_arguments)]
    fn sample_four_corners(
        &mut self,
        world: &World,
        rot_y: Quat,
        mounts: [Vec3; 4],
        rest_m: f32,
        travel_m: f32,
        radius_m: f32,
        m_to_b: f32,
        dt: f32,
    ) -> ([f32; 4], usize) {
        let mut ground_heights = [self.pos.y - 2.0 * m_to_b; 4];
        let mut grounded_count = 0usize;
        for (i, mount) in mounts.iter().enumerate() {
            let world_mount = self.pos + (rot_y * *mount) * m_to_b;
            let probe = (rest_m + travel_m + radius_m + 1.4) * m_to_b;
            if let Some(gy) = sample_ground_y(world, world_mount, probe) {
                ground_heights[i] = gy;
                let rest_bottom = world_mount.y - (rest_m + radius_m) * m_to_b;
                let comp_b = gy - rest_bottom;
                if comp_b >= -0.18 * m_to_b {
                    self.wheel_grounded[i] = true;
                    grounded_count += 1;
                    let norm = (comp_b / (travel_m * m_to_b)).clamp(0.0, 1.0);
                    self.suspension_compression[i] +=
                        (norm - self.suspension_compression[i]) * (14.0 * dt).min(1.0);
                } else {
                    self.wheel_grounded[i] = false;
                    self.suspension_compression[i] *= (1.0 - 8.0 * dt).max(0.0);
                }
            } else {
                self.wheel_grounded[i] = false;
                self.suspension_compression[i] *= (1.0 - 8.0 * dt).max(0.0);
            }
        }
        (ground_heights, grounded_count)
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_suspension_and_move(
        &mut self,
        world: &World,
        ground_heights: &[f32; 4],
        grounded_count: usize,
        ride_height_m: f32,
        half_ext_m: Vec3,
        center_y_m: f32,
        wheelbase_half_m: f32,
        track_half_m: f32,
        m_to_b: f32,
        dt: f32,
    ) {
        self.vel.y -= GRAVITY * m_to_b * dt;
        if grounded_count > 0 {
            let avg_y = ground_heights
                .iter()
                .enumerate()
                .filter(|(i, _)| self.wheel_grounded[*i])
                .map(|(_, &y)| y)
                .sum::<f32>()
                / grounded_count as f32;
            let target_y = avg_y + ride_height_m * m_to_b;
            let diff = target_y - self.pos.y;
            if diff > -0.35 * m_to_b {
                let spring = diff * 50.0 - self.vel.y * 11.5;
                self.vel.y += spring * dt;
            }
        }

        self.move_aabb_colliding(world, half_ext_m * m_to_b, center_y_m * m_to_b, dt);

        if grounded_count >= 2 {
            let front_y = (ground_heights[WHEEL_FL] + ground_heights[WHEEL_FR]) * 0.5;
            let rear_y = (ground_heights[WHEEL_RL] + ground_heights[WHEEL_RR]) * 0.5;
            let left_y = (ground_heights[WHEEL_FL] + ground_heights[WHEEL_RL]) * 0.5;
            let right_y = (ground_heights[WHEEL_FR] + ground_heights[WHEEL_RR]) * 0.5;

            let target_pitch = ((rear_y - front_y) / (2.0 * wheelbase_half_m * m_to_b))
                .atan()
                .clamp(-0.48, 0.48);
            // Fixed roll sign when modern physics is enabled; retain legacy sign only in legacy mode for A/B.
            let roll_delta = if modern_vehicle_physics_enabled() {
                right_y - left_y
            } else {
                left_y - right_y
            };
            let target_roll = (roll_delta / (2.0 * track_half_m * m_to_b))
                .atan()
                .clamp(-0.48, 0.48);
            self.pitch += (target_pitch - self.pitch) * (8.5 * dt).min(1.0);
            if self.kind != VehicleKind::Ghost {
                self.roll += (target_roll - self.roll) * (8.5 * dt).min(1.0);
            }
        } else {
            self.pitch += (0.0 - self.pitch) * (2.5 * dt).min(1.0);
            if self.kind != VehicleKind::Ghost {
                self.roll += (0.0 - self.roll) * (2.5 * dt).min(1.0);
            }
        }
    }

    fn move_aabb_colliding(&mut self, world: &World, half_ext: Vec3, center_y: f32, dt: f32) {
        let delta = self.vel * dt;
        let center_offset = Vec3::new(0.0, center_y, 0.0);
        // Clear full 1-block voxel steps cleanly on Ghost, Scorpion, and legacy Warthog.
        let step_up = Vec3::new(0.0, 1.08f32.max(half_ext.y * 0.85), 0.0);

        // X axis (with full 1-block voxel ledge step-up!)
        let next_x = self.pos + Vec3::new(delta.x, 0.0, 0.0);
        if !collides_world(world, next_x + center_offset - half_ext, next_x + center_offset + half_ext) {
            self.pos.x = next_x.x;
        } else if !collides_world(
            world,
            next_x + step_up + center_offset - half_ext,
            next_x + step_up + center_offset + half_ext,
        ) {
            self.pos.x = next_x.x;
            self.pos.y += step_up.y;
        } else {
            self.vel.x *= -0.05;
        }

        // Z axis
        let next_z = self.pos + Vec3::new(0.0, 0.0, delta.z);
        if !collides_world(world, next_z + center_offset - half_ext, next_z + center_offset + half_ext) {
            self.pos.z = next_z.z;
        } else if !collides_world(
            world,
            next_z + step_up + center_offset - half_ext,
            next_z + step_up + center_offset + half_ext,
        ) {
            self.pos.z = next_z.z;
            self.pos.y += step_up.y;
        } else {
            self.vel.z *= -0.05;
        }

        // Y axis
        let next_y = self.pos + Vec3::new(0.0, delta.y, 0.0);
        if !collides_world(world, next_y + center_offset - half_ext, next_y + center_offset + half_ext) {
            self.pos.y = next_y.y;
        } else if self.vel.y < 0.0 {
            self.vel.y = 0.0;
        } else {
            self.vel.y *= -0.15;
        }

        self.precise_pos = self.pos.as_dvec3();
    }
}

/// Hard cap on live vehicles per world (sandbox spam stays cheap).
pub const MAX_FLEET: usize = 12;

/// Manages all active vehicles, seats, collisions, and projectiles in the world.
#[derive(Clone, Debug)]
pub struct VehicleFleet {
    pub vehicles: Vec<Vehicle>,
    pub projectiles: Vec<VehicleProjectile>,
    pub selected_kind: VehicleKind,
    /// Toggle between 3rd-person chase camera and 1st-person cockpit view (`F5`).
    pub first_person: bool,
    /// Brief hysteresis after mounting/dismounting so a single interact press cannot strobe.
    pub embark_cooldown: f32,
    next_vehicle_id: u64,
    next_projectile_id: u64,
}

impl Default for VehicleFleet {
    fn default() -> Self {
        Self::new()
    }
}

impl VehicleFleet {
    pub fn new() -> Self {
        Self {
            vehicles: Vec::new(),
            projectiles: Vec::new(),
            selected_kind: VehicleKind::Warthog,
            first_person: false,
            embark_cooldown: 0.0,
            next_vehicle_id: 1,
            next_projectile_id: 1,
        }
    }

    pub fn cycle_selected(&mut self) -> VehicleKind {
        self.selected_kind = self.selected_kind.next();
        self.selected_kind
    }

    /// True when a spawn can succeed: under the cap, or an unoccupied vehicle can be recycled.
    pub fn has_room(&self) -> bool {
        self.vehicles.len() < MAX_FLEET || self.vehicles.iter().any(|v| !v.is_occupied())
    }

    /// Spawn a vehicle in front of `player_pos` (or drop a Titan from orbit!).
    /// Callers check `has_room` first so an occupied fleet is never grown past the cap.
    pub fn spawn_in_front(
        &mut self,
        kind: VehicleKind,
        player_pos: Vec3,
        player_yaw: f32,
        scale: f32,
        owner_seed: u64,
    ) -> u64 {
        let m_to_b = 1.0 / scale.max(0.01);
        // Player forward horizontal in blocks: (+sin(yaw), 0, -cos(yaw))
        let player_fwd = Vec3::new(player_yaw.sin(), 0.0, -player_yaw.cos()).normalize_or_zero();
        let dist_m = match kind {
            VehicleKind::Scorpion => 6.5,
            VehicleKind::Titan => 5.5,
            _ => 4.8,
        };
        // Titans arrive by orbital drop; every other vehicle spawns just above
        // the surface and is snapped to the ground by the caller.
        let drop_height_m = if kind == VehicleKind::Titan { 42.0 } else { 0.25 };
        let pos = player_pos + player_fwd * (dist_m * m_to_b) + Vec3::new(0.0, drop_height_m * m_to_b, 0.0);
        // Align vehicle +Z with player_fwd -> yaw = PI - player_yaw
        let veh_yaw = wrap_angle(std::f32::consts::PI - player_yaw);

        let id = (owner_seed << 20) | self.next_vehicle_id;
        self.next_vehicle_id += 1;

        // Keep fleet bounded so sandbox spamming stays fast; recycle the oldest idle vehicle
        if self.vehicles.len() >= MAX_FLEET {
            if let Some(idx) = self.vehicles.iter().position(|v| !v.is_occupied()) {
                self.vehicles.remove(idx);
            }
        }
        self.vehicles.push(Vehicle::new(id, kind, pos, veh_yaw));
        id
    }

    /// Find which `(vehicle_index, seat_index)` a given peer currently occupies.
    pub fn find_occupant(&self, peer_id: u64) -> Option<(usize, usize)> {
        for (vi, v) in self.vehicles.iter().enumerate() {
            if let Some(si) = v.seat_of_peer(peer_id) {
                return Some((vi, si));
            }
        }
        None
    }

    /// Embark nearest open vehicle within 5.2m, or disembark if already seated!
    /// Returns `Some(disembark_world_pos)` when exiting a vehicle.
    pub fn toggle_embark(&mut self, peer_id: u64, player_pos: Vec3, scale: f32) -> Option<Vec3> {
        if let Some((vi, si)) = self.find_occupant(peer_id) {
            let v = &mut self.vehicles[vi];
            v.seats[si].occupant = None;
            v.seat_controls[si] = VehicleControl::default();
            let exit_side = if si % 2 == 0 { -2.4 } else { 2.4 };
            let exit_pos = v.pos
                + v.right_flat() * (exit_side / scale.max(0.01))
                + Vec3::new(0.0, 0.65 / scale.max(0.01), 0.0);
            return Some(exit_pos);
        }

        let max_dist_m = BOARD_RANGE_M;
        let mut best: Option<(usize, usize, f32)> = None;
        for (vi, v) in self.vehicles.iter().enumerate() {
            if v.drop_active {
                continue;
            }
            // Pick the closest open seat to the player (preferring the seat they walk up to!)
            for (si, seat) in v.seats.iter().enumerate() {
                if seat.occupant.is_some() {
                    continue;
                }
                let seat_pos = v.seat_world_pos(si, scale);
                let d_m = (seat_pos - player_pos).length() * scale;
                let center_m = (v.pos - player_pos).length() * scale;
                let eff_d = d_m.min(center_m);
                if eff_d > max_dist_m {
                    continue;
                }
                // Slight preference for Driver seat if distances are nearly tied
                let score = eff_d + if seat.role == SeatRole::Driver { -0.35 } else { 0.0 };
                if best.is_none_or(|(_, _, bd)| score < bd) {
                    best = Some((vi, si, score));
                }
            }
        }
        if let Some((vi, si, _)) = best {
            let v = &mut self.vehicles[vi];
            v.seats[si].occupant = Some(peer_id);
            // Auto-upright if a vehicle was rolled steeply when boarding
            if v.roll.abs() > 0.65 || v.pitch.abs() > 0.65 {
                v.roll = 0.0;
                v.pitch = 0.0;
                v.pos.y += 0.5 / scale.max(0.01);
                v.precise_pos = v.pos.as_dvec3();
            }
        }
        None
    }

    /// Cycle to the next open seat in the vehicle currently occupied by `peer_id`.
    pub fn cycle_seat(&mut self, peer_id: u64) -> bool {
        let Some((vi, cur_si)) = self.find_occupant(peer_id) else {
            return false;
        };
        let v = &mut self.vehicles[vi];
        let n = v.seats.len();
        if n <= 1 {
            return false;
        }
        for offset in 1..n {
            let next_si = (cur_si + offset) % n;
            if v.seats[next_si].occupant.is_none() {
                v.seats[cur_si].occupant = None;
                v.seat_controls[cur_si] = VehicleControl::default();
                v.seats[next_si].occupant = Some(peer_id);
                return true;
            }
        }
        false
    }

    /// Supply control inputs for `peer_id`'s current seat.
    pub fn set_peer_control(&mut self, peer_id: u64, ctrl: VehicleControl) {
        if let Some((vi, si)) = self.find_occupant(peer_id) {
            self.vehicles[vi].seat_controls[si] = ctrl;
        }
    }

    /// Step all vehicles, sleep idle unoccupied vehicles, unload far unoccupied vehicles,
    /// and resolve collisions and projectiles.
    pub fn step_all(&mut self, world: &World, scale: f32, dt: f32) -> Vec<ImpactEvent> {
        self.embark_cooldown = (self.embark_cooldown - dt).max(0.0);
        if self.vehicles.is_empty() && self.projectiles.is_empty() {
            return Vec::new();
        }
        let mut impacts = Vec::new();
        let mut newly_spawned = Vec::new();
        let m_to_b = 1.0 / scale.max(0.01);

        for v in &mut self.vehicles {
            // A loaded or legacy spawn can sit above the surface with no wheel
            // contact. Settle it onto the terrain once instead of hovering forever.
            if !v.drop_active && v.kind != VehicleKind::Banshee
                && v.vel.length_squared() < 0.04
                && !v.wheel_grounded.iter().any(|&g| g)
            {
                let probe = v.pos + Vec3::Y * (2.5 * m_to_b);
                if let Some((gy, _, _)) = sample_smooth_ground(world, probe, 8.0 * m_to_b) {
                    let rest = gy + 0.55 * m_to_b;
                    if v.pos.y > rest + 1.2 * m_to_b {
                        v.pos.y = rest;
                        v.precise_pos = v.pos.as_dvec3();
                        v.vel = Vec3::ZERO;
                        v.snapshot_prev();
                    }
                }
            }
            // Sleep parked, unoccupied, grounded vehicles to avoid running 4-substep SDF queries
            // on every idle vehicle in the world at 120 Hz.
            let any_grounded = v.wheel_grounded.iter().any(|&g| g);
            if !v.is_occupied()
                && !v.drop_active
                && any_grounded
                && v.vel.length_squared() < 0.02
                && v.turret_spin_vel < 0.1
            {
                v.snapshot_prev();
                v.vel = Vec3::ZERO;
                v.engine_rpm = (v.engine_rpm - 0.5 * dt).max(0.0);
                v.primary_cooldown = (v.primary_cooldown - dt).max(0.0);
                v.secondary_cooldown = (v.secondary_cooldown - dt).max(0.0);
                v.cannon_recoil = (v.cannon_recoil - 2.8 * dt).max(0.0);
                v.impact_flash = (v.impact_flash - 2.2 * dt).max(0.0);
                continue;
            }
            v.step(
                world,
                scale,
                dt,
                &mut self.next_projectile_id,
                &mut newly_spawned,
                &mut impacts,
            );
        }
        self.projectiles.append(&mut newly_spawned);

        // Pairwise elastic momentum collisions between vehicles!
        let n = self.vehicles.len();
        for i in 0..n {
            for j in (i + 1)..n {
                let r_sum = (self.vehicles[i].kind.collision_radius_m()
                    + self.vehicles[j].kind.collision_radius_m())
                    * m_to_b;
                let diff = self.vehicles[j].pos - self.vehicles[i].pos;
                let dist = diff.length();
                if dist < r_sum && dist > 1e-4 {
                    let normal = diff / dist;
                    let overlap = r_sum - dist;
                    let m1 = self.vehicles[i].kind.mass_kg();
                    let m2 = self.vehicles[j].kind.mass_kg();
                    let inv_total = 1.0 / (m1 + m2);

                    self.vehicles[i].sleeping = false;
                    self.vehicles[j].sleeping = false;
                    self.vehicles[i].idle_timer = 0.0;
                    self.vehicles[j].idle_timer = 0.0;
                    self.vehicles[i].pos -= normal * (overlap * (m2 * inv_total));
                    self.vehicles[j].pos += normal * (overlap * (m1 * inv_total));
                    self.vehicles[i].precise_pos = self.vehicles[i].pos.as_dvec3();
                    self.vehicles[j].precise_pos = self.vehicles[j].pos.as_dvec3();

                    let rel_vel = self.vehicles[j].vel - self.vehicles[i].vel;
                    let sep_speed = rel_vel.dot(normal);
                    if sep_speed < 0.0 {
                        let restitution = 0.45;
                        let j_imp = -(1.0 + restitution) * sep_speed / (1.0 / m1 + 1.0 / m2);
                        self.vehicles[i].vel -= normal * (j_imp / m1);
                        self.vehicles[j].vel += normal * (j_imp / m2);
                    }
                }
            }
        }

        // Step projectiles
        let grav_b = GRAVITY * m_to_b;
        let mut alive = Vec::with_capacity(self.projectiles.len());
        for mut p in self.projectiles.drain(..) {
            p.age += dt;
            if p.age >= p.max_age {
                continue;
            }
            match p.kind {
                ProjectileKind::TankShell => p.vel.y -= grav_b * 0.22 * dt,
                ProjectileKind::FuelRod => p.vel.y -= grav_b * 0.55 * dt,
                ProjectileKind::MicroRocket => p.vel.y -= grav_b * 0.12 * dt,
                _ => {}
            }
            let next_pos = p.pos + p.vel * dt;

            // Check vehicle hit
            let mut hit_pos: Option<Vec3> = None;
            for v in &mut self.vehicles {
                if v.id == p.owner_vehicle_id {
                    continue;
                }
                let center = v.pos + Vec3::new(0.0, 1.1 * m_to_b, 0.0);
                let hit_r = v.kind.collision_radius_m() * m_to_b;
                if (next_pos - center).length() < hit_r {
                    let knock = match p.kind {
                        ProjectileKind::TankShell => 180_000.0,
                        ProjectileKind::FuelRod => 95_000.0,
                        ProjectileKind::MicroRocket => 38_000.0,
                        ProjectileKind::PlasmaBolt => 8_500.0,
                        ProjectileKind::ChaingunTracer => 5_500.0,
                    };
                    let dir = p.vel.normalize_or_zero();
                    v.vel += (dir + Vec3::new(0.0, 0.35, 0.0)) * ((knock / v.kind.mass_kg()) * m_to_b);
                    v.impact_flash = 0.85;
                    hit_pos = Some(next_pos);
                    break;
                }
            }

            // Check world terrain hit
            if hit_pos.is_none() {
                let r = Vec3::splat(0.08 * m_to_b);
                if collides_world(world, next_pos - r, next_pos + r) {
                    hit_pos = Some(next_pos);
                }
            }

            if let Some(hp) = hit_pos {
                let crater_m = match p.kind {
                    ProjectileKind::TankShell => 2.4,
                    ProjectileKind::FuelRod => 1.8,
                    ProjectileKind::MicroRocket => 1.1,
                    _ => 0.0,
                };
                if crater_m > 0.0 {
                    // Radial blast impulse on nearby vehicles (Warthog physics launches!)
                    for v in &mut self.vehicles {
                        let delta = v.pos - hp;
                        let dist_m = delta.length() * scale;
                        if dist_m < crater_m * 3.5 && dist_m > 0.05 {
                            let falloff = 1.0 - (dist_m / (crater_m * 3.5));
                            let push_dir = (delta.normalize_or_zero() + Vec3::Y * 0.65).normalize_or_zero();
                            let blast_imp = 120_000.0 * falloff;
                            v.vel += push_dir * ((blast_imp / v.kind.mass_kg()) * m_to_b);
                        }
                    }
                    impacts.push(ImpactEvent {
                        pos: hp,
                        crater_radius_m: crater_m,
                        kind: p.kind,
                    });
                }
            } else {
                p.pos = next_pos;
                alive.push(p);
            }
        }
        self.projectiles = alive;
        impacts
    }
}

fn default_seats(kind: VehicleKind) -> Vec<SeatSlot> {
    match kind {
        VehicleKind::Warthog => vec![
            // +X is vehicle-left when facing +Z: driver sits on the left behind the steering wheel!
            SeatSlot {
                role: SeatRole::Driver,
                local_offset_m: Vec3::new(0.46, 1.06, 0.08),
                occupant: None,
            },
            SeatSlot {
                role: SeatRole::Gunner,
                local_offset_m: Vec3::new(0.0, 1.38, -1.78),
                occupant: None,
            },
            SeatSlot {
                role: SeatRole::Passenger,
                local_offset_m: Vec3::new(-0.46, 1.06, 0.08),
                occupant: None,
            },
        ],
        VehicleKind::Ghost => vec![SeatSlot {
            role: SeatRole::Driver,
            local_offset_m: Vec3::new(0.0, 0.92, -0.32),
            occupant: None,
        }],
        VehicleKind::Scorpion => vec![
            SeatSlot {
                role: SeatRole::Driver,
                local_offset_m: Vec3::new(0.0, 1.48, 0.92),
                occupant: None,
            },
            SeatSlot {
                role: SeatRole::Passenger,
                local_offset_m: Vec3::new(1.35, 1.35, -0.45),
                occupant: None,
            },
            SeatSlot {
                role: SeatRole::Passenger,
                local_offset_m: Vec3::new(-1.35, 1.35, -0.45),
                occupant: None,
            },
        ],
        VehicleKind::Banshee => vec![SeatSlot {
            role: SeatRole::Driver,
            local_offset_m: Vec3::new(0.0, 0.92, 0.25),
            occupant: None,
        }],
        VehicleKind::Titan => vec![
            SeatSlot {
                role: SeatRole::Driver,
                local_offset_m: Vec3::new(0.0, 3.05, 0.35),
                occupant: None,
            },
            SeatSlot {
                role: SeatRole::Passenger,
                local_offset_m: Vec3::new(0.55, 4.15, -0.35),
                occupant: None,
            },
        ],
    }
}

pub fn wrap_angle(mut a: f32) -> f32 {
    while a > std::f32::consts::PI {
        a -= std::f32::consts::TAU;
    }
    while a < -std::f32::consts::PI {
        a += std::f32::consts::TAU;
    }
    a
}

fn sample_ground_y(world: &World, origin: Vec3, max_dist: f32) -> Option<f32> {
    let steps = 16;
    let step = max_dist / steps as f32;
    let mut prev_solid = false;
    for i in 0..=steps {
        let p = origin - Vec3::new(0.0, i as f32 * step, 0.0);
        let r = Vec3::splat(0.05);
        let solid = collides_world(world, p - r, p + r);
        if solid && !prev_solid && i > 0 {
            return Some(p.y + step * 0.5);
        }
        prev_solid = solid;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_seat_embark_and_cycle_across_all_vehicles() {
        let mut fleet = VehicleFleet::new();
        for kind in VehicleKind::ALL {
            let vid = fleet.spawn_in_front(kind, Vec3::new(0.0, 10.0, 0.0), 0.0, 1.0, 1);
            let v = fleet.vehicles.iter_mut().find(|v| v.id == vid).unwrap();
            if v.kind == VehicleKind::Titan {
                assert!(v.drop_active);
                v.drop_active = false; // simulate completed orbital drop for embark check
            }
        }

        // Spawn a Warthog right next to two co-op players (Peer 10 and Peer 20)
        let mut coop_fleet = VehicleFleet::new();
        coop_fleet.spawn_in_front(VehicleKind::Warthog, Vec3::ZERO, 0.0, 1.0, 1);
        let hog_pos = coop_fleet.vehicles[0].pos;

        // Peer 10 embarks -> gets Driver (seat 0)
        assert!(coop_fleet.toggle_embark(10, hog_pos, 1.0).is_none());
        assert_eq!(coop_fleet.find_occupant(10), Some((0, 0)));

        // Peer 20 embarks -> gets Gunner (seat 1) automatically!
        assert!(coop_fleet.toggle_embark(20, hog_pos, 1.0).is_none());
        assert_eq!(coop_fleet.find_occupant(20), Some((0, 1)));

        // Peer 20 cycles seat -> moves to Passenger (seat 2), leaving Gunner open!
        assert!(coop_fleet.cycle_seat(20));
        assert_eq!(coop_fleet.find_occupant(20), Some((0, 2)));

        // Disembark returns valid exit position
        assert!(coop_fleet.toggle_embark(10, hog_pos, 1.0).is_some());
        assert_eq!(coop_fleet.find_occupant(10), None);
    }
}

/// Pick a safe non-colliding disembark point beside or behind the vehicle.
fn safe_exit_pos(world: &World, v: &Vehicle, seat_idx: usize, scale: f32) -> Vec3 {
    let m_to_b = 1.0 / scale.max(0.01);
    let side = if seat_idx % 2 == 0 { -2.45 } else { 2.45 };
    let candidates = [
        Vec3::new(side, 0.55, 0.0),
        Vec3::new(-side, 0.55, 0.0),
        Vec3::new(0.0, 0.55, -3.3),
        Vec3::new(0.0, 0.55, 3.3),
        Vec3::new(side, 1.55, 0.0),
        Vec3::new(-side, 1.55, 0.0),
        Vec3::new(0.0, 2.75, 0.0),
    ];
    let right = v.right_flat();
    let fwd = v.forward_flat();
    let half = Vec3::new(0.32, 0.9, 0.32) * m_to_b;
    let is_clear = |feet: Vec3| -> bool {
        let center = feet + Vec3::new(0.0, 0.95 * m_to_b, 0.0);
        if collides_world(world, center - half, center + half) {
            return false;
        }
        if crate::mesh::smooth_terrain::enabled() {
            let (sdf_feet, _) = sample_smooth_sdf(world, feet + Vec3::new(0.0, 0.25 * m_to_b, 0.0));
            let (sdf_head, _) = sample_smooth_sdf(world, feet + Vec3::new(0.0, 1.65 * m_to_b, 0.0));
            if sdf_feet < -0.08 * m_to_b || sdf_head < 0.0 {
                return false;
            }
        }
        true
    };
    for c in candidates {
        let mut base = v.pos + right * (c.x * m_to_b) + fwd * (c.z * m_to_b) + Vec3::new(0.0, c.y * m_to_b, 0.0);
        // Snap gently onto smooth terrain if ground is right underneath this exit spot.
        if let Some((gy, _, _)) = sample_smooth_ground(world, base + Vec3::new(0.0, 0.8 * m_to_b, 0.0), 2.2 * m_to_b) {
            if gy > base.y - 1.2 * m_to_b && gy < base.y + 1.4 * m_to_b {
                base.y = gy + 0.08 * m_to_b;
            }
        }
        if is_clear(base) {
            return base;
        }
    }
    // Guaranteed unclipped fallback straight above the vehicle roof.
    v.pos + Vec3::new(0.0, 3.0 * m_to_b, 0.0)
}

/// True when the local offline player is currently occupying a vehicle seat.
pub fn is_local_seated(world: &World) -> bool {
    world.vehicles.find_occupant(LOCAL_OFFLINE_PEER_ID).is_some()
}

/// Prompt shown while standing on foot near a vehicle.
#[derive(Clone, Debug)]
pub struct VehiclePrompt {
    pub title: String,
    pub action: String,
}

/// Live HUD readout shown while driving/piloting a vehicle.
#[derive(Clone, Debug)]
pub struct VehicleHudStatus {
    pub vehicle: &'static str,
    pub seat: &'static str,
    pub speed_kmh: f32,
    pub boost_01: f32,
    pub dash_charges: Option<f32>,
    pub has_multi_seat: bool,
    pub controls: String,
}

/// Closest boardable (or inbound Titanfall) vehicle within interaction range.
pub fn nearby_prompt(world: &World, player: &Player) -> Option<VehiclePrompt> {
    if is_local_seated(world) {
        return None;
    }
    let scale = world.voxel_scale.meters();
    let mut best: Option<(f32, &Vehicle, Option<SeatRole>)> = None;
    for v in &world.vehicles.vehicles {
        let dist_m = (v.pos - player.pos).length() * scale;
        let reach = if v.drop_active { BOARD_RANGE_M + 46.0 } else { BOARD_RANGE_M };
        if dist_m > reach {
            continue;
        }
        let open_role = v.seats.iter().find(|s| s.occupant.is_none()).map(|s| s.role);
        if best.is_none_or(|(bd, _, _)| dist_m < bd) {
            best = Some((dist_m, v, open_role));
        }
    }
    let (_, v, open_role) = best?;
    let interact_key = crate::keybinds::hint(crate::keybinds::Action::Interact);
    let action = if v.drop_active {
        "Stand clear — Titanfall inbound".to_string()
    } else if let Some(role) = open_role {
        format!("[{interact_key}] Enter ({})", role.label())
    } else {
        "All seats occupied".to_string()
    };
    Some(VehiclePrompt {
        title: v.kind.label().to_string(),
        action,
    })
}

/// Telemetry & control hints while the local player occupies a vehicle seat.
pub fn seated_hud(world: &World) -> Option<VehicleHudStatus> {
    let (vi, si) = world.vehicles.find_occupant(LOCAL_OFFLINE_PEER_ID)?;
    let v = &world.vehicles.vehicles[vi];
    let scale = world.voxel_scale.meters();
    let speed_kmh = v.vel.length() * scale * 3.6;
    let interact_key = crate::keybinds::hint(crate::keybinds::Action::Interact);
    let seat_key = crate::keybinds::hint(crate::keybinds::Action::VehicleSeat);
    let multi_seat = v.seats.len() > 1;
    let role = v.seats[si].role;
    let primary = match (v.kind, role) {
        (VehicleKind::Warthog, SeatRole::Gunner) | (VehicleKind::Warthog, SeatRole::Driver) => "[LMB] Chaingun",
        (VehicleKind::Ghost, _) => "[LMB] Twin Plasma",
        (VehicleKind::Scorpion, _) => "[LMB] 90mm Cannon",
        (VehicleKind::Banshee, _) => "[LMB] Plasma  [RMB] Fuel Rod",
        (VehicleKind::Titan, _) => "[LMB] XO-16  [RMB] Rocket Pod",
        (_, SeatRole::Passenger) => "Passenger",
    };
    let move_hint = match (v.kind, role) {
        (_, SeatRole::Gunner) | (_, SeatRole::Passenger) => "[Mouse] Aim Turret",
        (VehicleKind::Banshee, _) => "[W/S] Thrust  [A/D] Bank  [Shift] Boost",
        (VehicleKind::Titan, _) => "[WASD] Walk  [Space] Jump Jets  [Shift] Dash",
        (VehicleKind::Ghost, _) => "[WASD] Hover  [Shift] Boost",
        (VehicleKind::Scorpion, _) => "[W/S] Drive  [A/D] Turn",
        (VehicleKind::Warthog, _) => "[W/S] Drive  [A/D] Steer  [Space] Handbrake  [Shift] Boost",
    };
    let seat_part = if multi_seat {
        format!("  [{seat_key}] Seat")
    } else {
        String::new()
    };
    Some(VehicleHudStatus {
        vehicle: v.kind.label(),
        seat: role.label(),
        speed_kmh,
        boost_01: v.boost_energy.clamp(0.0, 1.0),
        dash_charges: (v.kind == VehicleKind::Titan).then_some(v.dash_charges),
        has_multi_seat: multi_seat,
        controls: format!("{move_hint}  {primary}{seat_part}  [{interact_key}] Exit"),
    })
}

/// One fixed step of local vehicle control. Handles seat entry and exit on the
/// interact press, feeds the local seat, steps the whole fleet, and carries the
/// player with their seat. Returns true while the player is seated, so the
/// on-foot movement step is skipped.
pub fn drive_local(world: &mut World, player: &mut Player, input: &mut Input, dt: f32) -> bool {
    let scale = world.voxel_scale.meters();
    let mut fleet = std::mem::take(&mut world.vehicles);
    if input.interact && fleet.embark_cooldown <= 0.0 {
        let was_seated = fleet.find_occupant(LOCAL_OFFLINE_PEER_ID);
        let near = fleet.vehicles.iter().any(|v| {
            !v.drop_active
                && ((v.pos - player.pos).length() * scale <= BOARD_RANGE_M
                    || v.seats.iter().enumerate().any(|(si, s)| {
                        s.occupant.is_none()
                            && (v.seat_world_pos(si, scale) - player.pos).length() * scale <= BOARD_RANGE_M
                    }))
        });
        if let Some((vi, si)) = was_seated {
            let safe_exit = safe_exit_pos(world, &fleet.vehicles[vi], si, scale);
            let exit_vel = Vec3::new(fleet.vehicles[vi].vel.x, 0.0, fleet.vehicles[vi].vel.z) * 0.20;
            let _ = fleet.toggle_embark(LOCAL_OFFLINE_PEER_ID, player.pos, scale);
            fleet.embark_cooldown = 0.28;
            player.pos = safe_exit;
            player.precise_pos = safe_exit.as_dvec3();
            player.vel = exit_vel;
            player.on_ground = false;
            player.seated = false;
            player.seat = None;
            input.interact = false;
        } else if near {
            let _ = fleet.toggle_embark(LOCAL_OFFLINE_PEER_ID, player.pos, scale);
            if fleet.find_occupant(LOCAL_OFFLINE_PEER_ID).is_some() {
                fleet.embark_cooldown = 0.28;
                player.seated = false;
                player.seat = None;
                input.interact = false;
            }
        }
    }
    fleet.set_peer_control(LOCAL_OFFLINE_PEER_ID, VehicleControl::from_input(input, player.yaw, player.pitch));
    // Auto-unload unoccupied vehicles that are far from the player (> 320 m) so abandoned fleets
    // never accumulate forever and tank CPU/GPU performance.
    let unload_r_sq = (320.0 / scale.max(0.01)).powi(2);
    fleet.vehicles.retain(|v| v.is_occupied() || (v.pos - player.pos).length_squared() <= unload_r_sq);
    let impacts = fleet.step_all(world, scale, dt);
    let seated = match fleet.find_occupant(LOCAL_OFFLINE_PEER_ID) {
        Some((vi, si)) => {
            fleet.vehicles[vi].step_camera(world, scale, dt, player.yaw, player.pitch);
            let v = &fleet.vehicles[vi];
            let seat = v.seat_world_pos(si, scale);
            player.pos = seat;
            player.precise_pos = seat.as_dvec3();
            player.vel = v.vel;
            player.on_ground = true;
            true
        }
        None => false,
    };
    world.vehicles = fleet;
    if !impacts.is_empty() {
        let eye_m = player.eye(world.voxel_scale) * scale;
        for imp in impacts.iter().filter(|i| i.crater_radius_m > 0.0) {
            detonate(world, imp.pos.floor().as_ivec3(), eye_m, scale);
        }
    }
    seated
}

/// Seated view `(eye, forward)` in voxel units while the player is seated; `None` on foot.
/// Supports both first-person cockpit/driver view and third-person chase camera with zero jitter.
pub fn seated_view(world: &World, player: &Player, alpha: f32) -> Option<(Vec3, Vec3)> {
    let (vi, si) = world.vehicles.find_occupant(LOCAL_OFFLINE_PEER_ID)?;
    let scale = world.voxel_scale.meters();
    if world.vehicles.first_person {
        Some(world.vehicles.vehicles[vi].cockpit_camera(si, scale, player.yaw, player.pitch, alpha))
    } else {
        Some(world.vehicles.vehicles[vi].chase_camera(world, scale, player.yaw, player.pitch, alpha))
    }
}

/// Toggle between first-person cockpit view and third-person chase camera while seated in a vehicle.
pub fn toggle_camera_view(world: &mut World) -> String {
    world.vehicles.first_person = !world.vehicles.first_person;
    if world.vehicles.first_person {
        "Vehicle view: First-Person Cockpit.".into()
    } else {
        "Vehicle view: Third-Person Chase.".into()
    }
}

/// Emit twin forward headlight pools for occupied vehicles (Warthog, Scorpion, Titan)
/// into the dynamic light list so dusk, night, and cave drives illuminate the road ahead.
pub fn append_headlights(world: &World, scale: f32, out: &mut Vec<crate::render::TorchLight>, max_lights: usize) {
    for v in &world.vehicles.vehicles {
        if !v.is_occupied() {
            continue;
        }
        let has_headlights = matches!(v.kind, VehicleKind::Warthog | VehicleKind::Scorpion | VehicleKind::Titan);
        if !has_headlights {
            continue;
        }
        let rot = v.orientation();
        let origin_m = v.pos * scale;
        let fwd = (rot * Vec3::Z).normalize_or(v.forward_flat());
        let up = (rot * Vec3::Y).normalize_or(Vec3::Y);
        // Near pool (immediate foreground & bumper glow) + far beam pool (road ahead)
        let pools = [
            (origin_m + fwd * 4.2 + up * 1.15, 9.5f32, 1.35f32),
            (origin_m + fwd * 12.5 + up * 1.45, 14.5f32, 1.10f32),
        ];
        for (pos, radius, strength) in pools {
            if out.len() >= max_lights {
                out.pop();
            }
            out.insert(
                0,
                crate::render::TorchLight {
                    temperature_c: 5200.0,
                    flame: false,
                    position: pos,
                    radius,
                    color: [1.0, 0.94, 0.80],
                    strength,
                    moving: true,
                },
            );
        }
    }
}

const FLEET_FULL_MSG: &str = "Fleet full: every vehicle is occupied. Get out of one first.";

/// Place a freshly spawned vehicle on the terrain surface so it never hovers.
pub fn snap_to_ground(world: &mut World, id: u64, scale: f32) {
    let m_to_b = 1.0 / scale.max(0.01);
    let Some(vi) = world.vehicles.vehicles.iter().position(|v| v.id == id) else { return; };
    let probe = world.vehicles.vehicles[vi].pos + Vec3::Y * (2.5 * m_to_b);
    let Some((gy, _, _)) = sample_smooth_ground(world, probe, 6.0 * m_to_b) else { return; };
    let v = &mut world.vehicles.vehicles[vi];
    v.pos.y = gy + 0.55 * m_to_b;
    v.precise_pos = v.pos.as_dvec3();
    v.vel = Vec3::ZERO;
    v.wheel_grounded = [false; 4];
    v.snapshot_prev();
}

/// Summon `kind` in front of the player. Returns the line to show the player.
pub fn summon(world: &mut World, player: &Player, kind: VehicleKind) -> String {
    if !world.vehicles.has_room() {
        return FLEET_FULL_MSG.into();
    }
    let scale = world.voxel_scale.meters();
    world.vehicles.selected_kind = kind;
    let id = world.vehicles.spawn_in_front(kind, player.pos, player.yaw, scale, LOCAL_OFFLINE_PEER_ID & 0xFFF);
    // Titans keep their orbital drop; ground vehicles start planted on the surface.
    if kind != VehicleKind::Titan {
        snap_to_ground(world, id, scale);
    }
    format!("Summoned {}. Interact to board.", kind.label())
}

/// Step the selected vehicle kind to the next one. Returns the line to show.
pub fn cycle_selected(world: &mut World) -> String {
    let next = world.vehicles.cycle_selected();
    format!("Selected {}. The deploy key summons it.", next.label())
}

/// Move the local player to the next open seat of the vehicle they occupy.
pub fn switch_seat(world: &mut World) -> String {
    if !world.vehicles.cycle_seat(LOCAL_OFFLINE_PEER_ID) {
        return "No other free seat here.".into();
    }
    match world.vehicles.find_occupant(LOCAL_OFFLINE_PEER_ID) {
        Some((vi, si)) => format!("Switched to {}.", world.vehicles.vehicles[vi].seats[si].role.label()),
        None => String::new(),
    }
}
