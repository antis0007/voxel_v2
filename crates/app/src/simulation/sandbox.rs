//! Persistent sparse thermodynamics and voxel rigid assemblies.
use crate::world::BlockId;
use anyhow::{Result, ensure};
use glam::{IVec3, Quat, Vec3};
use std::collections::HashSet;
pub const MAX_CELLS: usize = 32768;

/// 0 = unread (launch flag), 1 = forced off, 2 = forced on (session rule).
static KEEP_MELTING_ICE_AWAKE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Keep meltable solids in air above their melt point in the thermal set until
/// they melt, without the warm-air film boost (default off;
/// `--keep-melting-ice-awake`, read once, or the `keepmeltingiceawake` rule).
pub fn keep_melting_ice_awake() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    match KEEP_MELTING_ICE_AWAKE.load(std::sync::atomic::Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => *FLAG.get_or_init(|| std::env::args().skip(1).any(|a| a == "--keep-melting-ice-awake")),
    }
}
pub fn set_keep_melting_ice_awake(on: bool) {
    KEEP_MELTING_ICE_AWAKE.store(if on { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
}
/// 0 = unread (launch flag), 1 = forced off, 2 = forced on (headless probe).
static ICE_SOLAR_SHORTWAVE_MELT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Direct solar shortwave gain on sky-exposed meltable solids in warm air
/// (default off; `--ice-solar-shortwave-melt`, read once, or the
/// `icesolarshortwavemelt` session rule).
pub fn ice_solar_shortwave_melt() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    match ICE_SOLAR_SHORTWAVE_MELT.load(std::sync::atomic::Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => *FLAG.get_or_init(|| std::env::args().skip(1).any(|a| a == "--ice-solar-shortwave-melt")),
    }
}
pub fn set_ice_solar_shortwave_melt(on: bool) {
    ICE_SOLAR_SHORTWAVE_MELT.store(if on { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
}
/// 0 = unread (launch flag), 1 = forced off, 2 = forced on (session rule).
static ICE_MULTIFACE_MELT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Multi-face warm-air melt (default off; `--ice-multiface-melt`, read once, or
/// the `icemultifacemelt` session rule): a meltable solid's air film scales
/// with its warm gas faces and it stays awake until it melts.
pub fn ice_multiface_melt() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    match ICE_MULTIFACE_MELT.load(std::sync::atomic::Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => *FLAG.get_or_init(|| std::env::args().skip(1).any(|a| a == "--ice-multiface-melt")),
    }
}
pub fn set_ice_multiface_melt(on: bool) {
    ICE_MULTIFACE_MELT.store(if on { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
}
/// Film multiplier for `warm_faces` warm gas neighbours:
/// `(1 + 0.25 (warm_faces - 1)).min(2.25)`, 1x for zero or one face. Pure.
pub fn ice_multiface_scale(warm_faces: u32) -> f32 {
    (1.0 + 0.25 * warm_faces.saturating_sub(1) as f32).min(2.25)
}
pub const MAX_BODIES: usize = 64;
pub const MAX_BODY_VOXELS: usize = 1024;
pub const MAX_TREE_BODY_VOXELS: usize = 4096;

/// Integer shears preserve unique cells through rotation. Motion and snapshot
/// validation both compute the trigonometry once per pose.
pub(super) struct VoxelRotation([(f32, f32, u32, usize, usize); 3]);
impl VoxelRotation {
    pub(super) fn new(rotation: Quat) -> Self {
        let (x, y, z) = super::detmath::to_euler_xyz(rotation);
        Self([(z, 0, 1), (y, 2, 0), (x, 1, 2)].map(|(angle, a, b)| {
            let steps = (angle.abs() / std::f32::consts::FRAC_PI_2).ceil().max(1.0) as u32;
            let theta = angle / steps as f32;
            if super::detmath::enabled() {
                (super::detmath::tan(theta * 0.5), super::detmath::sin(theta), steps, a, b)
            } else {
                ((theta * 0.5).tan(), theta.sin(), steps, a, b)
            }
        }))
    }
    pub(super) fn apply(&self, mut q: IVec3) -> IVec3 {
        for &(shear, sine, steps, a, b) in &self.0 {
            for _ in 0..steps {
                q[a] -= (shear * q[b] as f32).round() as i32;
                q[b] += (sine * q[a] as f32).round() as i32;
                q[a] -= (shear * q[b] as f32).round() as i32;
            }
        }
        q
    }
}
#[derive(Clone, Copy)]
pub struct ThermalCell {
    pub temperature: f32,
    pub fuel: f32,
    pub gas: u8,
}
impl Default for ThermalCell {
    fn default() -> Self {
        Self {
            temperature: 20.0,
            fuel: 0.0,
            gas: 0,
        }
    }
}
/// Integer heat cell, quarter-degree Celsius steps (range -2000..=8000).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct HeatCell {
    pub t: i16,
}
/// Uncapped fixed-point heat lattice; opt-in via `Sandbox::heat_integer`.
#[derive(Default)]
pub struct HeatField {
    cells: crate::fast_hash::FastMap<(i32, i32, i32), HeatCell>,
}
impl HeatField {
    const AMBIENT: i16 = 80; // 20 C
    /// Hard cap on tracked cells (well above the old 32,768 float cap).
    const MAX_CELLS: usize = 262_144;
    pub fn set(&mut self, p: (i32, i32, i32), t: i16) {
        self.cells.insert(p, HeatCell { t: t.clamp(-2000, 8000) });
    }
    pub fn len(&self) -> usize {
        self.cells.len()
    }
    /// One deterministic diffusion step: each cell relaxes 1/8 toward the
    /// mean of its six neighbours (absent = ambient); cooled cells are dropped.
    pub fn heat_step(&mut self, _seed: u64, _tick: u64) {
        let mut keys: Vec<(i32, i32, i32)> = self.cells.keys().copied().collect();
        // Heat spreads into absent (ambient) neighbours too.
        let mut all = keys.clone();
        for k in &keys {
            for d in [(1, 0, 0), (-1, 0, 0), (0, 1, 0), (0, -1, 0), (0, 0, 1), (0, 0, -1)] {
                all.push((k.0 + d.0, k.1 + d.1, k.2 + d.2));
            }
        }
        all.sort_unstable();
        all.dedup();
        let keys = all;
        let mut next = crate::fast_hash::FastMap::default();
        for k in keys {
            let t = self.cells.get(&k).map_or(Self::AMBIENT, |c| c.t) as i32;
            let mut sum = 0i32;
            for d in [(1, 0, 0), (-1, 0, 0), (0, 1, 0), (0, -1, 0), (0, 0, 1), (0, 0, -1)] {
                let n = (k.0 + d.0, k.1 + d.1, k.2 + d.2);
                sum += self.cells.get(&n).map_or(Self::AMBIENT, |c| c.t) as i32;
            }
            let nt = (t + (sum / 6 - t) / 8).clamp(-2000, 8000) as i16;
            // Integer division stalls once a cell is within 8 of its mean, so a
            // deadband of 8 around ambient lets a fire burn out and be dropped.
            if (nt - Self::AMBIENT).abs() >= 8 {
                next.insert(k, HeatCell { t: nt });
            }
        }
        // Bound memory: keep the MAX_CELLS cells farthest from ambient (ties by position).
        if next.len() > Self::MAX_CELLS {
            let mut v: Vec<_> = next.iter().map(|(k, c)| ((Self::AMBIENT - c.t).abs(), *k)).collect();
            v.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
            for (_, k) in &v[Self::MAX_CELLS..] {
                next.remove(k);
            }
        }
        self.cells = next;
    }
    /// FNV-1a over cells sorted by position.
    pub fn digest(&self) -> u64 {
        let mut v: Vec<_> = self.cells.iter().map(|(k, c)| (*k, c.t)).collect();
        v.sort_unstable();
        let mut h = 0xcbf29ce484222325u64;
        for ((x, y, z), t) in v {
            for b in x.to_le_bytes().into_iter().chain(y.to_le_bytes()).chain(z.to_le_bytes()).chain(t.to_le_bytes()) {
                h = (h ^ b as u64).wrapping_mul(0x100000001b3);
            }
        }
        h
    }
}
pub struct RigidBody {
    /// Only chopped trees dissolve into loot; player-built log assemblies persist.
    pub felled_tree: bool,
    pub origin: IVec3,
    pub position: Vec3,
    pub velocity: Vec3,
    pub rotation: Quat,
    pub angular: Vec3,
    pub debt: f32,
    /// Felled-tree bodies hold the wood and crown while they fall. This is runtime-only
    /// presentation state; it is not serialized and restarts at zero on load.
    pub settle_time: f32,
    /// Runtime-only water-contact edge for splash emission.
    pub was_submerged: bool,
    pub voxels: Vec<(IVec3, BlockId)>,
    pub occupied: Vec<(IVec3, BlockId)>,
}
impl RigidBody {
    /// Centre of the material actually represented in the world lattice.
    /// Rebasing fragments around this point preserves total linear momentum
    /// even when the parent's continuous pose has sub-voxel displacement.
    pub(super) fn occupied_center(&self) -> Vec3 {
        let (weighted, mass) = self.occupied.iter().fold((Vec3::ZERO, 0.0_f32), |(sum, mass), (p, b)| {
            let m = (b.material().physics.density / 1000.0).max(0.01);
            (sum + p.as_vec3() * m, mass + m)
        });
        weighted / mass.max(0.01)
    }

    /// Mass in water-density voxel units; inertia in mass * voxel-length squared.
    /// Keep the full tensor: long diagonal beams must resist torque along their
    /// actual principal axes, rather than along the world grid.
    pub(super) fn mass_properties(&self) -> (f32, Vec3, glam::Mat3) {
        let mass = self.voxels.iter().map(|(_, b)|
            (b.material().physics.density / 1000.0).max(0.01)).sum::<f32>().max(0.01);
        let center = self.voxels.iter().map(|(p, b)|
            p.as_vec3() * (b.material().physics.density / 1000.0).max(0.01))
            .sum::<Vec3>() / mass;
        let mut inertia = glam::Mat3::ZERO;
        for (p, b) in &self.voxels {
            let m = (b.material().physics.density / 1000.0).max(0.01);
            let r = p.as_vec3() - center;
            let outer = glam::Mat3::from_cols(r * r.x, r * r.y, r * r.z);
            inertia += (glam::Mat3::IDENTITY * (r.length_squared() + 1.0 / 6.0) - outer) * m;
        }
        (mass, center, inertia.inverse())
    }

    pub(super) fn inverse_inertia(&self, inverse: glam::Mat3, torque: Vec3) -> Vec3 {
        self.rotation * (inverse * (self.rotation.conjugate() * torque))
    }
}
/// Mass (water-density voxels) at which a grip's pull is halved; heavier assemblies lag more.
const GRIP_HALF_MASS: f32 = 200.0;

/// One held assembly: the grab tool's pull on a single voxel of a body.
/// Runtime only; a grip is never saved and ends when its voxel is lost.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grip {
    /// Index of the held voxel in the body's voxel lists.
    pub voxel: usize,
    /// World cell that voxel occupies now.
    pub cell: IVec3,
    /// Where the voxel's centre is pulled to, in voxel coordinates.
    pub target: Vec3,
}
impl Grip {
    pub(super) fn holds(&self, body: &RigidBody) -> bool {
        body.occupied.get(self.voxel).is_some_and(|(p, _)| *p == self.cell)
    }
    /// Share of the pull an assembly of `mass` receives.
    pub(super) fn authority(mass: f32) -> f32 {
        GRIP_HALF_MASS / (GRIP_HALF_MASS + mass.max(0.0))
    }
}
pub const MAX_VOLUME_BODIES: usize = 4096;
pub const MAX_VOLUME_BODY_VOXELS: usize = 512;
const MAX_VOLUME_HULL: usize = 96;

/// Opt-in dense body: never written into the world grid while awake.
pub struct VolumeBody {
    pub origin: IVec3,
    pub size: [u8; 3],
    /// Dense, x-major (x + size.x * (y + size.y * z)).
    pub cells: Vec<BlockId>,
    pub pos: Vec3,
    pub vel: Vec3,
    pub rot: Quat,
    pub ang: Vec3,
    pub sleep_ticks: u16,
    /// Surface cell centres relative to the brick, at most MAX_VOLUME_HULL.
    pub hull: Vec<Vec3>,
}
#[derive(Default)]
pub struct Sandbox {
    /// Runtime switch for volume bodies; off keeps the legacy path.
    pub volume_bodies_enabled: bool,
    /// Opt-in integer heat lattice (default off keeps the float path).
    pub heat_integer: bool,
    pub heat_field: HeatField,
    pub volume_bodies: Vec<VolumeBody>,
    /// Sparse thermal lattice. Hash lookup is materially cheaper than a
    /// B-tree for the per-neighbour heat solve and fluid sandbox queries.
    /// Encoding sorts keys, so save bytes remain deterministic.
    pub cells: crate::fast_hash::FastMap<(i32, i32, i32), ThermalCell>,
    pub bodies: Vec<RigidBody>,
    pub body_cursor: usize,
    /// The assembly the grab tool holds, if any.
    pub grip: Option<Grip>,
    /// Opt-in: spend the rigid step quota on bodies nearest the player first.
    pub rigid_near_first: bool,
    /// Bounded burning-cell index used only to feed local lights. Entries are
    /// validated against the world before use and are never serialized.
    pub fire_lights: HashSet<IVec3>,
    /// Runtime ambient; synced from the world and day clock every fixed step.
    pub climate: super::climate::Climate,
}
pub fn key(p: IVec3) -> (i32, i32, i32) {
    (p.x, p.y, p.z)
}
impl Sandbox {
    /// Adds a dense volume body; false when disabled, full, malformed or non-finite.
    pub fn add_volume_body(&mut self, origin: IVec3, cells: Vec<BlockId>, size: [u8; 3], vel: Vec3) -> bool {
        let n = size.iter().map(|&s| s as usize).product::<usize>();
        if !self.volume_bodies_enabled || !vel.is_finite() || n == 0 || n != cells.len()
            || n > MAX_VOLUME_BODY_VOXELS || self.volume_bodies.len() >= MAX_VOLUME_BODIES
        {
            return false;
        }
        let [sx, sy, sz] = size.map(|s| s as usize);
        let mut hull = Vec::new();
        let air = |x: i64, y: i64, z: i64| {
            x < 0 || y < 0 || z < 0 || x >= sx as i64 || y >= sy as i64 || z >= sz as i64
                || cells[x as usize + sx * (y as usize + sy * z as usize)] == BlockId::Air
        };
        for z in 0..sz as i64 { for y in 0..sy as i64 { for x in 0..sx as i64 {
            if air(x, y, z) { continue; }
            let edge = air(x - 1, y, z) || air(x + 1, y, z) || air(x, y - 1, z)
                || air(x, y + 1, z) || air(x, y, z - 1) || air(x, y, z + 1);
            if edge && hull.len() < MAX_VOLUME_HULL {
                hull.push(Vec3::new(x as f32 + 0.5, y as f32 + 0.5, z as f32 + 0.5));
            }
        }}}
        if hull.is_empty() { return false; }
        self.volume_bodies.push(VolumeBody {
            origin, size, cells, pos: origin.as_vec3(), vel, rot: Quat::IDENTITY,
            ang: Vec3::ZERO, sleep_ticks: 0, hull,
        });
        true
    }
    /// Detaches existing world cells into a free-flying body; false when full or overlapping.
    pub fn add_debris(&mut self, origin: IVec3, cells: &[(IVec3, BlockId)], velocity: Vec3) -> bool {
        if !velocity.is_finite() || cells.is_empty()
            || cells.len() > MAX_BODY_VOXELS
            || self.bodies.len() >= MAX_BODIES
            || {
                let wanted: crate::fast_hash::FastSet<IVec3> = cells.iter().map(|(p, _)| *p).collect();
                self.bodies.iter().any(|b| b.occupied.iter().any(|(q, _)| wanted.contains(q)))
            }
        {
            return false;
        }
        self.bodies.push(RigidBody {
            felled_tree: false,
            origin,
            position: Vec3::ZERO,
            velocity,
            rotation: Quat::IDENTITY,
            angular: Vec3::ZERO,
            debt: 0.0,
            settle_time: 0.0,
            was_submerged: false,
            voxels: cells.iter().map(|&(p, b)| (p - origin, b)).collect(),
            occupied: cells.to_vec(),
        });
        true
    }
    /// The recorded cell, or one at the local air or ground ambient.
    pub fn cell(&self, p: IVec3) -> ThermalCell {
        self.cells.get(&key(p)).copied().unwrap_or_else(|| self.ambient_cell(p, BlockId::Air))
    }
    /// The recorded cell, or one at the ambient `block` sees at `p`.
    pub fn cell_for(&self, p: IVec3, block: BlockId) -> ThermalCell {
        self.cells.get(&key(p)).copied().unwrap_or_else(|| self.ambient_cell(p, block))
    }
    pub fn ambient_cell(&self, p: IVec3, block: BlockId) -> ThermalCell {
        ThermalCell { temperature: self.climate.ambient_for(p, block), ..ThermalCell::default() }
    }
    /// True when the cell carries nothing its absence would not.
    pub fn settled(&self, p: IVec3, block: BlockId, c: ThermalCell) -> bool {
        let ambient = self.climate.ambient_for(p, block);
        // Latent fusion progress lives in `fuel`, which already blocks settling below.
        if super::heat::warm_air_melt_enabled() || keep_melting_ice_awake() || ice_multiface_melt() {
            // A meltable solid in air above its melt point stays active until it melts.
            let h = super::heat::of(block);
            if !h.gas && h.melt_c.is_some_and(|m| ambient > m) {
                return false;
            }
        }
        // Direct sun (`icesolarshortwavemelt` on): a meltable solid in warm air the
        // sun reaches stays active, so low-sun steps with no gain yet do not drop it.
        if ice_solar_shortwave_melt() && self.climate.sun_reaches(p) {
            let h = super::heat::of(block);
            if !h.gas && h.melt_c.is_some_and(|m| ambient > m) {
                return false;
            }
        }
        (c.temperature - ambient).abs() < 0.25 && c.fuel <= 0.0 && c.gas == 0
    }
    pub fn set(&mut self, p: IVec3, c: ThermalCell) -> bool {
        let k = key(p);
        if self.settled(p, BlockId::Air, c) {
            self.cells.remove(&k);
            return true;
        }
        if !self.cells.contains_key(&k) && self.cells.len() >= MAX_CELLS {
            return false;
        }
        self.cells.insert(k, c);
        true
    }
    pub fn can_admit(&self, positions: &[IVec3]) -> bool {
        // The common case needs no duplicate detection or allocation at all.
        if self.cells.len().saturating_add(positions.len()) <= MAX_CELLS {
            return true;
        }
        let mut incoming = crate::fast_hash::FastSet::default();
        for &p in positions {
            if !self.cells.contains_key(&key(p)) {
                incoming.insert(p);
                if self.cells.len() + incoming.len() > MAX_CELLS { return false; }
            }
        }
        true
    }

    pub fn note_fire(&mut self, p: IVec3) {
        if self.fire_lights.contains(&p) || self.fire_lights.len() < 64 {
            self.fire_lights.insert(p);
        }
    }

    pub fn clear_fire(&mut self, p: IVec3) {
        self.fire_lights.remove(&p);
    }

    /// Take hold of the assembly owning `cell`; false when no assembly owns it.
    /// `target` is in voxel coordinates.
    pub fn grip_at(&mut self, cell: IVec3, target: Vec3) -> bool {
        if !target.is_finite() { return false; }
        let Some(voxel) = self.bodies.iter()
            .find_map(|b| b.occupied.iter().position(|(p, _)| *p == cell)) else { return false };
        self.grip = Some(Grip { voxel, cell, target });
        true
    }

    /// Move the point the held assembly is pulled to.
    pub fn grip_target(&mut self, target: Vec3) {
        if target.is_finite() && let Some(grip) = &mut self.grip { grip.target = target; }
    }

    /// Re-find the held voxel after its body split or was re-indexed; drops a lost grip.
    pub(super) fn refresh_grip(&mut self) {
        let Some(grip) = self.grip else { return };
        if self.bodies.iter().any(|b| grip.holds(b)) { return; }
        self.grip = self.bodies.iter()
            .find_map(|b| b.occupied.iter().position(|(p, _)| *p == grip.cell))
            .map(|voxel| Grip { voxel, ..grip });
    }

    /// Let go. `throw` is added to the body's velocity (voxels per second),
    /// scaled down by its mass like the pull itself.
    pub fn release_grip(&mut self, throw: Vec3, scale: f32) {
        let Some(grip) = self.grip.take() else { return };
        if !throw.is_finite() || throw == Vec3::ZERO || !scale.is_finite() || scale <= 0.0 { return; }
        let Some(body) = self.bodies.iter_mut().find(|b| grip.holds(b)) else { return };
        let (mass, _, _) = body.mass_properties();
        body.velocity = (body.velocity + throw * Grip::authority(mass)).clamp_length_max(120.0 / scale);
        body.settle_time = 0.0;
    }

    /// Strike the assembly owning a cell, with torque about its centre of mass.
    /// Direction and strength are world-space metres per second of impulse.
    pub fn strike_body(&mut self, cell: IVec3, direction: Vec3, strength: f32, scale: f32) -> bool {
        if !direction.is_finite() || direction.length_squared() < 1e-8
            || !strength.is_finite() || strength <= 0.0 || !scale.is_finite() || scale <= 0.0 {
            return false;
        }
        let Some(index) = self.bodies.iter().position(|b| b.occupied.iter().any(|(p, _)| *p == cell)) else {
            return false;
        };
        let body = &mut self.bodies[index];
        let (mass, center, inverse) = body.mass_properties();
        let arm = cell.as_vec3() - (body.origin.as_vec3() + body.position + body.rotation * center);
        let impulse = direction.normalize() * (strength.min(40.0) / scale);
        let axis = direction.normalize();
        let response = (1.0 / mass + axis.dot(body.inverse_inertia(inverse, arm.cross(axis)).cross(arm))).max(0.0);
        let strength = strength.min(40.0);
        body.velocity = (body.velocity + impulse / mass).clamp_length_max(120.0 / scale);
        body.angular = (body.angular + body.inverse_inertia(inverse, arm.cross(impulse))).clamp_length_max(12.0);
        body.settle_time = 0.0;
        super::rigid::fracture_at(&mut self.bodies, index, cell,
            0.5 * strength * strength * response, strength * response);
        true
    }

    /// Apply a bounded radial impulse to every assembly in range.
    ///
    /// Positions and radii are in metres; body velocities are stored in voxel
    /// units per second, so the caller supplies the current voxel scale. This
    /// is the shared hook used by kinetic weapons and blasts. It deliberately
    /// changes motion and may split weak bonds. No blocks are edited or minted.
    pub fn apply_radial_impulse(
        &mut self,
        centre: Vec3,
        radius: f32,
        strength: f32,
        voxel_scale: f32,
    ) {
        if !centre.is_finite()
            || !radius.is_finite()
            || !strength.is_finite()
            || radius <= 0.0
            || strength <= 0.0
            || !voxel_scale.is_finite()
            || voxel_scale <= 0.0
        {
            return;
        }
        let scale = voxel_scale.max(1e-6);
        let radius_sq = radius * radius;
        let mut fractures = Vec::new();
        for (index, body) in self.bodies.iter_mut().enumerate() {
            if body.occupied.is_empty() {
                continue;
            }
            let (mass, local_center, inverse) = body.mass_properties();
            let center_cells = body.origin.as_vec3() + body.position
                + body.rotation * local_center + Vec3::splat(0.5);
            let mut impulse = Vec3::ZERO;
            let mut torque = Vec3::ZERO;
            let mut strongest: Option<(IVec3, f32, f32)> = None;
            // Integrate pressure over the actual cells. A blast can hit the end
            // of a beam even when its centre of mass lies outside the radius.
            for (p, material) in &body.occupied {
                let point = p.as_vec3() + Vec3::splat(0.5);
                let delta = point * scale - centre;
                let d2 = delta.length_squared();
                if d2 >= radius_sq { continue; }
                let falloff = 1.0 - d2.sqrt() / radius;
                let direction = if d2 > 1e-6 { delta / d2.sqrt() } else { Vec3::Y };
                let push = if super::detmath::enabled() {
                    super::detmath::normalize_or_zero(direction + Vec3::Y * 0.28)
                } else {
                    (direction + Vec3::Y * 0.28).normalize_or_zero()
                }
                    * (strength * falloff / scale);
                impulse += push;
                torque += (point - center_cells).cross(push);
                let cell_mass = (material.material().physics.density / 1000.0).max(0.01);
                let speed = push.length() * scale / cell_mass;
                let energy = 0.5 * cell_mass * speed * speed;
                if strongest.is_none_or(|(_, e, _)| energy > e) { strongest = Some((*p, energy, speed)); }
            }
            body.velocity = (body.velocity + impulse / mass).clamp_length_max(120.0 / scale);
            body.angular = (body.angular + body.inverse_inertia(inverse, torque)).clamp_length_max(12.0);
            if impulse != Vec3::ZERO { body.settle_time = 0.0; }
            if let Some((cell, energy, speed)) = strongest { fractures.push((index, cell, energy, speed)); }
        }
        for (index, cell, energy, speed) in fractures {
            super::rigid::fracture_at(&mut self.bodies, index, cell, energy, speed);
        }
    }
    pub fn encode(&self, out: &mut Vec<u8>) {
        self.encode_cells(out);
        self.encode_bodies(out, |_| true);
    }

    #[cfg(feature = "multiplayer")]
    pub(crate) fn encode_thermal_image(&self, out: &mut Vec<u8>) {
        self.encode_cells(out);
        out.extend_from_slice(&0_u32.to_le_bytes());
    }

    #[cfg(feature = "multiplayer")]
    pub(crate) fn encode_rigid_image(&self, out: &mut Vec<u8>, listener: Vec3, reach: f32) {
        out.extend_from_slice(&0_u32.to_le_bytes());
        let r2 = reach * reach;
        self.encode_bodies(out, |body| {
            body.origin.as_vec3().distance_squared(listener) <= r2
                || body.occupied.iter().any(|(p, _)| p.as_vec3().distance_squared(listener) <= r2)
        });
    }

    fn encode_cells(&self, out: &mut Vec<u8>) {
        fn push(o: &mut Vec<u8>, v: u32) {
            o.extend_from_slice(&v.to_le_bytes());
        }
        fn pos(o: &mut Vec<u8>, p: IVec3) {
            for v in p.to_array() {
                push(o, v as u32);
            }
        }
        push(out, self.cells.len() as u32);
        let mut cells: Vec<_> = self.cells.iter().collect();
        cells.sort_unstable_by_key(|entry| *entry.0);
        for (&(x, y, z), c) in cells {
            pos(out, IVec3::new(x, y, z));
            for v in [c.temperature, c.fuel] {
                push(out, v.to_bits());
            }
            push(out, c.gas as u32);
        }
    }

    fn encode_bodies(&self, out: &mut Vec<u8>, include: impl Fn(&RigidBody) -> bool) {
        fn push(o: &mut Vec<u8>, v: u32) { o.extend_from_slice(&v.to_le_bytes()); }
        fn pos(o: &mut Vec<u8>, p: IVec3) { for v in p.to_array() { push(o, v as u32); } }
        let selected: Vec<_> = self.bodies.iter().filter(|b| include(b)).collect();
        push(out, selected.len() as u32);
        for b in selected {
            pos(out, b.origin);
            for v in b
                .position
                .to_array()
                .into_iter()
                .chain(b.velocity.to_array())
                .chain(b.rotation.to_array())
                .chain(b.angular.to_array())
                .chain([b.debt])
            {
                push(out, v.to_bits());
            }
            for (index, list) in [&b.voxels, &b.occupied].into_iter().enumerate() {
                // Tag the first list count without adding words to the save.
                // Untagged older bodies retain their legacy all-log meaning.
                let flags = if index == 0 { 0x8000_0000 | ((b.felled_tree as u32) << 30) } else { 0 };
                push(out, list.len() as u32 | flags);
                for &(p, id) in list {
                    pos(out, p);
                    push(out, id.as_u32());
                }
            }
        }
    }
    pub fn decode(next: &mut impl FnMut() -> Result<u32>) -> Result<Self> {
        fn pos(n: &mut impl FnMut() -> Result<u32>) -> Result<IVec3> {
            let p = IVec3::new(n()? as i32, n()? as i32, n()? as i32);
            ensure!(
                p.as_i64vec3().abs().max_element() <= 2_000_000,
                "Physics coordinate out of range"
            );
            Ok(p)
        }
        fn float(n: &mut impl FnMut() -> Result<u32>) -> Result<f32> {
            let v = f32::from_bits(n()?);
            ensure!(v.is_finite(), "Invalid physics value");
            Ok(v)
        }
        fn vec(n: &mut impl FnMut() -> Result<u32>) -> Result<Vec3> {
            Ok(Vec3::new(float(n)?, float(n)?, float(n)?))
        }
        let mut s = Self::default();
        let count = next()? as usize;
        ensure!(count <= MAX_CELLS, "Thermal state too large");
        for _ in 0..count {
            let p = pos(next)?;
            let c = ThermalCell {
                temperature: float(next)?,
                fuel: float(next)?,
                gas: next()?.try_into()?,
            };
            ensure!(
                (-273.0..=5000.0).contains(&c.temperature)
                    && (0.0..=10000.0).contains(&c.fuel)
                    && c.gas <= 8,
                "Invalid thermal cell"
            );
            ensure!(
                s.cells.insert(key(p), c).is_none(),
                "Duplicate thermal cell"
            );
        }
        let count = next()? as usize;
        ensure!(count <= MAX_BODIES, "Too many rigid bodies");
        let mut claimed = crate::fast_hash::FastSet::default();
        for _ in 0..count {
            let origin = pos(next)?;
            let position = vec(next)?;
            let velocity = vec(next)?;
            let rotation = Quat::from_xyzw(float(next)?, float(next)?, float(next)?, float(next)?);
            let angular = vec(next)?;
            let debt = float(next)?;
            ensure!((0.0..=0.25).contains(&debt), "Invalid rigid clock");
            ensure!(
                (0.9..=1.1).contains(&rotation.length())
                    && position.abs().max_element() < 4096.0
                    && velocity.length() < 10000.0
                    && angular.length() < 100.0,
                "Invalid rigid transform"
            );
            let rotation = rotation.normalize();
            let lattice = VoxelRotation::new(rotation);
            let base = origin + position.round().as_ivec3();
            let mut lists = Vec::new();
            let mut tree_tag = None;
            for index in 0..2 {
                let raw_count = next()?;
                if index == 0 && raw_count & 0x8000_0000 != 0 {
                    tree_tag = Some(raw_count & 0x4000_0000 != 0);
                }
                let n = if index == 0 && tree_tag.is_some() { raw_count & 0x3fff_ffff } else { raw_count } as usize;
                ensure!(n > 0 && n <= MAX_TREE_BODY_VOXELS, "Invalid rigid voxel count");
                let mut list = Vec::with_capacity(n);
                let mut seen = crate::fast_hash::FastSet::default();
                for _ in 0..n {
                    let p = pos(next)?;
                    let raw = next()?;
                    ensure!((raw as usize) < BlockId::COUNT, "Invalid rigid material");
                    ensure!(seen.insert(p), "Duplicate rigid voxel");
                    list.push((p, BlockId::from_u32(raw)));
                }
                lists.push(list);
            }
            let occupied = lists
                .pop()
                .ok_or_else(|| anyhow::anyhow!("Missing rigid occupancy list"))?;
            let voxels = lists
                .pop()
                .ok_or_else(|| anyhow::anyhow!("Missing rigid voxel list"))?;
            ensure!(occupied.len() == voxels.len(), "Rigid mass mismatch");
            let all_logs = voxels.iter().all(|(_, b)| *b == BlockId::Log);
            let tree = tree_tag.unwrap_or(all_logs);
            let tree_material = |b| matches!(b, BlockId::Log | BlockId::Leaves | BlockId::PineLeaves | BlockId::PalmLeaves);
            ensure!(!tree || voxels.iter().all(|(_, b)| tree_material(*b)), "Invalid felled tree material");
            ensure!(tree || all_logs || voxels.len() <= MAX_BODY_VOXELS, "Oversized rigid assembly");
            ensure!(
                voxels.iter().zip(&occupied).all(|((p, b), (q, id))| b == id
                    && ((tree && tree_material(*b)) || matches!(b, BlockId::RigidCore | BlockId::Log | BlockId::Planks) || b.is_solid())
                    && p.as_i64vec3().abs().max_element() <= if tree || all_logs { MAX_TREE_BODY_VOXELS as i64 } else { MAX_BODY_VOXELS as i64 }
                    && (base + lattice.apply(*p) == *q || origin
                        + (position + rotation * p.as_vec3())
                            .round()
                            .as_ivec3()
                        == *q)),
                "Rigid geometry disagrees with transform"
            );
            ensure!(
                occupied.iter().all(|(p, _)| claimed.insert(*p)),
                "Overlapping rigid bodies"
            );
            s.bodies.push(RigidBody {
                felled_tree: tree,
                origin,
                position,
                velocity,
                rotation,
                angular,
                debt,
                settle_time: 0.0,
                was_submerged: false,
                voxels,
                occupied,
            });
        }
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(center: IVec3) -> RigidBody {
        RigidBody {
            felled_tree: false,
            origin: center,
            position: Vec3::ZERO,
            velocity: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            angular: Vec3::ZERO,
            debt: 0.0,
            settle_time: 0.0,
            was_submerged: false,
            voxels: vec![(IVec3::ZERO, BlockId::Planks)],
            occupied: vec![(center, BlockId::Planks)],
        }
    }

    #[test]
    fn fire_light_index_deduplicates_and_clears() {
        let mut sandbox = Sandbox::default();
        let p = IVec3::new(4, 5, 6);
        sandbox.note_fire(p);
        sandbox.note_fire(p);
        assert_eq!(sandbox.fire_lights.len(), 1);
        sandbox.clear_fire(p);
        assert!(sandbox.fire_lights.is_empty());
    }

    #[test]
    fn radial_impulse_moves_near_bodies_and_ignores_far_ones() {
        let mut sandbox = Sandbox::default();
        sandbox.bodies.push(body(IVec3::new(1, 1, 0)));
        sandbox.bodies.push(body(IVec3::new(20, 1, 0)));
        sandbox.apply_radial_impulse(Vec3::ZERO, 4.0, 6.0, 1.0);
        assert!(sandbox.bodies[0].velocity.length() > 0.0);
        assert!(sandbox.bodies[0].velocity.y > 0.0);
        assert_eq!(sandbox.bodies[1].velocity, Vec3::ZERO);
    }
}
