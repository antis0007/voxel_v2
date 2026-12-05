//! Bounded contact patches and accumulated sequential impulses.
use crate::simulation::sandbox::RigidBody;
use crate::world::BlockId;
use glam::{IVec3, Mat3, Vec2, Vec3};

const MAX_PATCHES: usize = 16;
const ITERATIONS: usize = 8;

#[derive(Clone, Copy)]
pub(super) struct Contact {
    pub cell: IVec3,
    pub obstacle_cell: IVec3,
    pub other: Option<usize>,
    pub point: Vec3,
    pub normal: Vec3,
    pub material: BlockId,
    pub obstacle: BlockId,
}

struct Patch {
    other: Option<usize>,
    normal: Vec3,
    corners: [Contact; 4],
}

#[derive(Default)]
pub(super) struct Manifold {
    patches: Vec<Patch>,
}

pub(super) struct Checkpoint(Vec<(usize, Vec3, Vec3, f32)>);

impl Checkpoint {
    pub fn restore(&self, bodies: &mut [RigidBody]) {
        for &(index, velocity, angular, settle_time) in &self.0 {
            bodies[index].velocity = velocity;
            bodies[index].angular = angular;
            bodies[index].settle_time = settle_time;
        }
    }
}

fn tangents(n: Vec3) -> [Vec3; 2] {
    let t = n.cross(if n.y.abs() < 0.9 { Vec3::Y } else { Vec3::X });
    [t, n.cross(t)]
}

impl Manifold {
    /// Residency can defer the entire sweep after support has been solved.
    /// Its equal-and-opposite impulses must then be rolled back together.
    pub fn checkpoint(&self, bodies: &[RigidBody]) -> Checkpoint {
        let mut saved = Vec::new();
        for patch in &self.patches {
            if let Some(index) = patch.other {
                if saved.iter().any(|(i, _, _, _)| *i == index) {
                    continue;
                }
                let body = &bodies[index];
                saved.push((index, body.velocity, body.angular, body.settle_time));
            }
        }
        Checkpoint(saved)
    }

    pub fn push(&mut self, contact: Contact) {
        let [a, b] = tangents(contact.normal);
        for offset in [a + b, a - b, -a + b, -a - b] {
            let mut corner = contact;
            corner.point += offset * 0.48;
            self.insert(corner);
        }
    }

    fn insert(&mut self, contact: Contact) {
        if let Some(patch) = self
            .patches
            .iter_mut()
            .find(|p| p.other == contact.other && p.normal == contact.normal)
        {
            let [a, b] = tangents(contact.normal);
            // Keep the footprint's extreme points, rather than its first cells.
            // A wide slab therefore receives a distributed support impulse.
            let axes = [a + b, a - b, -a + b, -a - b];
            for (corner, axis) in patch.corners.iter_mut().zip(axes) {
                if contact.point.dot(axis) > corner.point.dot(axis) {
                    *corner = contact;
                }
            }
        } else if self.patches.len() < MAX_PATCHES {
            self.patches.push(Patch {
                other: contact.other,
                normal: contact.normal,
                corners: [contact; 4],
            });
        }
    }

    pub fn is_empty(&self) -> bool {
        self.patches.is_empty()
    }

    /// Contact patches held (report counters only).
    pub fn patch_count(&self) -> usize {
        self.patches.len()
    }

    /// Far-body contact cap: body-pair patches are kept in ascending other-body
    /// index order while `budget` lasts; the rest are deferred, solved as a fixed
    /// obstacle with no impulse to the other body. Returns the deferred count.
    pub fn defer_far_pairs(&mut self, budget: &mut u32) -> u32 {
        let mut pairs: Vec<(usize, usize)> = self.patches.iter().enumerate()
            .filter_map(|(i, p)| p.other.map(|o| (o, i))).collect();
        pairs.sort_unstable();
        let mut deferred = 0;
        for (_, i) in pairs {
            if *budget > 0 {
                *budget -= 1;
                continue;
            }
            if let Some(patch) = self.patches.get_mut(i) {
                patch.other = None;
                for corner in &mut patch.corners { corner.other = None; }
                deferred += 1;
            }
        }
        deferred
    }

    /// `rigid_far_sleep_gate`: pairs whose other body is asleep are solved as a fixed
    /// obstacle with no impulse to it, so a calm far body resting on sleepers does not
    /// wake them. Returns the skipped pair count.
    pub fn skip_sleeping_pairs(&mut self, bodies: &[RigidBody]) -> u32 {
        let mut skipped = 0;
        for patch in &mut self.patches {
            let asleep = patch.other.and_then(|o| bodies.get(o)).is_some_and(|b| b.settle_time >= 0.9);
            if asleep {
                patch.other = None;
                for corner in &mut patch.corners { corner.other = None; }
                skipped += 1;
            }
        }
        skipped
    }

    /// `--rigid-step-budget` cap: like `defer_far_pairs`, but spends the budget in a
    /// deterministic body order (origin cell, then cell count, then list index) so the
    /// same pairs are kept when fracture or removal reshuffles the body list.
    pub fn defer_pairs_by_body_key(&mut self, budget: &mut u32, bodies: &[RigidBody]) -> u32 {
        let mut pairs: Vec<((i32, i32, i32, usize, usize), usize)> = self.patches.iter().enumerate()
            .filter_map(|(i, p)| p.other.map(|o| {
                let key = bodies.get(o).map_or((i32::MAX, i32::MAX, i32::MAX, usize::MAX, o), |b| {
                    (b.origin.x, b.origin.y, b.origin.z, b.voxels.len(), o)
                });
                (key, i)
            }))
            .collect();
        pairs.sort_unstable();
        let mut deferred = 0;
        for (_, i) in pairs {
            if *budget > 0 {
                *budget -= 1;
                continue;
            }
            if let Some(patch) = self.patches.get_mut(i) {
                patch.other = None;
                for corner in &mut patch.corners { corner.other = None; }
                deferred += 1;
            }
        }
        deferred
    }

    /// Weak-hardware contact quota: like `defer_pairs_by_body_key`, but pairs whose
    /// other body was deferred last tick spend the budget first (then body-key order),
    /// so deferred contacts carry to the next tick instead of starving. Tick-keyed only.
    pub fn defer_pairs_quota_carry(&mut self, budget: &mut u32, bodies: &[RigidBody]) -> u32 {
        let mut carry = quota_carry();
        let mut pairs: Vec<((bool, CarryKey), usize)> = self.patches.iter().enumerate()
            .filter_map(|(i, p)| p.other.map(|o| {
                let key = carry_key(bodies, o);
                ((carry.carried.binary_search(&key).is_err(), key), i)
            }))
            .collect();
        pairs.sort_unstable();
        let mut deferred = 0;
        for ((fresh, key), i) in pairs {
            if *budget > 0 {
                *budget -= 1;
                if !fresh {
                    carry.solved_from_carry = carry.solved_from_carry.saturating_add(1);
                }
                continue;
            }
            if let Some(patch) = self.patches.get_mut(i) {
                patch.other = None;
                for corner in &mut patch.corners { corner.other = None; }
                deferred += 1;
                if carry.pending.len() < CARRY_CAP {
                    carry.pending.push(key);
                }
            }
        }
        deferred
    }
}

/// Body key for quota carry: origin cell, cell count, list index (stable across ticks).
type CarryKey = (i32, i32, i32, usize, usize);
const CARRY_CAP: usize = 4096;

fn carry_key(bodies: &[RigidBody], o: usize) -> CarryKey {
    bodies.get(o).map_or((i32::MAX, i32::MAX, i32::MAX, usize::MAX, o), |b| {
        (b.origin.x, b.origin.y, b.origin.z, b.voxels.len(), o)
    })
}

struct QuotaCarry {
    /// Sorted, deduplicated keys deferred in the previous tick.
    carried: Vec<CarryKey>,
    /// Keys deferred so far this tick.
    pending: Vec<CarryKey>,
    solved_from_carry: u32,
}

static QUOTA_CARRY: std::sync::Mutex<QuotaCarry> =
    std::sync::Mutex::new(QuotaCarry { carried: Vec::new(), pending: Vec::new(), solved_from_carry: 0 });
static CONTACTS_CARRIED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn quota_carry() -> std::sync::MutexGuard<'static, QuotaCarry> {
    QUOTA_CARRY.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Contacts deferred by the quota one tick and solved first the next (last tick).
pub fn rigid_contacts_carried() -> u32 {
    CONTACTS_CARRIED.load(std::sync::atomic::Ordering::Relaxed)
}

static CONTACT_QUOTA: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static CONTACTS_LAST_TICK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static CONTACTS_DEFERRED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Weak-hardware per-tick body-pair contact cap; 0 = unlimited (the old path).
/// Pairs past it are solved as fixed obstacles that tick, kept in body-key order.
pub fn set_rigid_contact_quota(n: u32) {
    CONTACT_QUOTA.store(n, std::sync::atomic::Ordering::Relaxed);
}

pub fn rigid_contact_quota() -> u32 {
    CONTACT_QUOTA.load(std::sync::atomic::Ordering::Relaxed)
}

static FAR_BODY_QUOTA: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static FAR_BODY_CURSOR: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// `--rigid-far-contact-quota <n>` (set once at startup; 0 = unlimited, the old path):
/// far bodies whose body-pair contacts are solved per fixed tick. Near bodies always solve.
pub fn set_rigid_far_contact_quota(n: u32) {
    FAR_BODY_QUOTA.store(n, std::sync::atomic::Ordering::Relaxed);
    // A fresh quota restarts the round-robin at body 0 so a replay from here repeats.
    reset_rigid_far_quota_cursor();
}

/// Rewinds the far-body round-robin cursor and its report counters (replay parity).
pub fn reset_rigid_far_quota_cursor() {
    FAR_BODY_CURSOR.store(0, std::sync::atomic::Ordering::Relaxed);
    FAR_QUOTA_PAIRS.store(0, std::sync::atomic::Ordering::Relaxed);
    FAR_QUOTA_PAIRS_TOTAL.store(0, std::sync::atomic::Ordering::Relaxed);
    FAR_QUOTA_TICKS.store(0, std::sync::atomic::Ordering::Relaxed);
    FAR_QUOTA_DIGEST.store(FAR_QUOTA_DIGEST_SEED, std::sync::atomic::Ordering::Relaxed);
    for slot in &FAR_QUOTA_TICK_US {
        slot.store(0, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Report-only wall time of rigid ticks planned under the far-body quota, µs:
/// `[last, peak, sum]` since the last cursor reset. The simulation never reads it.
static FAR_QUOTA_TICK_US: [std::sync::atomic::AtomicU64; 3] = [
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
];

pub(super) fn store_far_quota_tick_us(us: u64) {
    let [last, peak, sum] = &FAR_QUOTA_TICK_US;
    last.store(us, std::sync::atomic::Ordering::Relaxed);
    peak.fetch_max(us, std::sync::atomic::Ordering::Relaxed);
    let _ = sum.fetch_update(std::sync::atomic::Ordering::Relaxed, std::sync::atomic::Ordering::Relaxed,
        |s| Some(s.saturating_add(us)));
}

/// `[last, peak, mean]` µs of far-quota ticks since the last reset (report only).
pub fn rigid_far_quota_tick_us() -> [u64; 3] {
    let [last, peak, sum] = &FAR_QUOTA_TICK_US;
    let ticks = FAR_QUOTA_TICKS.load(std::sync::atomic::Ordering::Relaxed).max(1);
    [
        last.load(std::sync::atomic::Ordering::Relaxed),
        peak.load(std::sync::atomic::Ordering::Relaxed),
        sum.load(std::sync::atomic::Ordering::Relaxed) / ticks,
    ]
}

/// Body-pair contacts skipped by the far-body quota: last tick and running total.
static FAR_QUOTA_PAIRS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static FAR_QUOTA_PAIRS_TOTAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub(super) fn store_far_quota_pairs(pairs: u64) {
    FAR_QUOTA_PAIRS.store(pairs, std::sync::atomic::Ordering::Relaxed);
    FAR_QUOTA_PAIRS_TOTAL.fetch_add(pairs, std::sync::atomic::Ordering::Relaxed);
}

/// `[last tick, running total]` body-pair contacts the far-body quota deferred.
pub fn rigid_far_quota_pairs() -> [u64; 2] {
    [
        FAR_QUOTA_PAIRS.load(std::sync::atomic::Ordering::Relaxed),
        FAR_QUOTA_PAIRS_TOTAL.load(std::sync::atomic::Ordering::Relaxed),
    ]
}

pub fn rigid_far_contact_quota() -> u32 {
    FAR_BODY_QUOTA.load(std::sync::atomic::Ordering::Relaxed)
}

/// Last tick's far-quota body counts `[near, far solved, far deferred]` (report only).
static FAR_QUOTA_STATS: [std::sync::atomic::AtomicU32; 3] = [
    std::sync::atomic::AtomicU32::new(0),
    std::sync::atomic::AtomicU32::new(0),
    std::sync::atomic::AtomicU32::new(0),
];

pub(super) fn store_far_quota_stats(plan: &[u8], len: usize) {
    let mut counts = [0u32; 3];
    if plan.is_empty() {
        counts[0] = u32::try_from(len).unwrap_or(u32::MAX);
    } else {
        for &p in plan {
            if let Some(c) = counts.get_mut(usize::from(p)) {
                *c = c.saturating_add(1);
            }
        }
    }
    for (slot, c) in FAR_QUOTA_STATS.iter().zip(counts) {
        slot.store(c, std::sync::atomic::Ordering::Relaxed);
    }
    if !plan.is_empty() {
        // Replay parity: fold this tick's plan into a running FNV-1a digest, one per fixed tick.
        let mut h = FAR_QUOTA_DIGEST.load(std::sync::atomic::Ordering::Relaxed);
        for &p in plan.iter().chain(&[0xFFu8]) {
            h = (h ^ u64::from(p)).wrapping_mul(0x0000_0100_0000_01B3);
        }
        FAR_QUOTA_DIGEST.store(h, std::sync::atomic::Ordering::Relaxed);
        FAR_QUOTA_TICKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

const FAR_QUOTA_DIGEST_SEED: u64 = 0xCBF2_9CE4_8422_2325;
/// Fixed ticks planned under the far-body quota and the running digest of their plans
/// since the last cursor reset; two replays from the same reset must report equal values.
static FAR_QUOTA_TICKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static FAR_QUOTA_DIGEST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(FAR_QUOTA_DIGEST_SEED);

/// `[planned ticks, plan digest]` since the last far-quota reset (report only).
pub fn rigid_far_quota_replay() -> [u64; 2] {
    [
        FAR_QUOTA_TICKS.load(std::sync::atomic::Ordering::Relaxed),
        FAR_QUOTA_DIGEST.load(std::sync::atomic::Ordering::Relaxed),
    ]
}

/// `[near, far solved, far deferred]` bodies in the most recent rigid tick.
pub fn rigid_far_quota_stats() -> [u32; 3] {
    let mut out = [0u32; 3];
    for (o, slot) in out.iter_mut().zip(FAR_QUOTA_STATS.iter()) {
        *o = slot.load(std::sync::atomic::Ordering::Relaxed);
    }
    out
}

/// Persistent round-robin cursor of the far-body quota (report only).
pub fn rigid_far_quota_cursor() -> usize {
    FAR_BODY_CURSOR.load(std::sync::atomic::Ordering::Relaxed)
}

/// Per-body plan for one tick: 0 near (always solved), 1 far and solved, 2 far and deferred.
/// `far` lists far bodies in body-index order; up to `quota` of them, starting at a persistent
/// round-robin cursor that advances by the number solved, keep their body-pair contacts.
pub(super) fn far_quota_plan(len: usize, far: &[usize], quota: usize) -> Vec<u8> {
    let mut plan = vec![0u8; len];
    if far.is_empty() || quota == 0 {
        return plan;
    }
    let take = quota.min(far.len());
    let start = FAR_BODY_CURSOR.load(std::sync::atomic::Ordering::Relaxed) % far.len();
    FAR_BODY_CURSOR.store(start.wrapping_add(take), std::sync::atomic::Ordering::Relaxed);
    for (k, &i) in far.iter().enumerate() {
        let offset = (k + far.len() - start) % far.len();
        if let Some(slot) = plan.get_mut(i) {
            *slot = if offset < take { 1 } else { 2 };
        }
    }
    plan
}

/// Body-pair contacts solved under the quota in the most recent tick.
pub fn rigid_contacts_last_tick() -> u32 {
    CONTACTS_LAST_TICK.load(std::sync::atomic::Ordering::Relaxed)
}

/// Body-pair contacts deferred by the quota in the most recent tick.
pub fn rigid_contacts_deferred() -> u32 {
    CONTACTS_DEFERRED.load(std::sync::atomic::Ordering::Relaxed)
}

pub(super) fn store_contact_quota_stats(used: u32, deferred: u32) {
    CONTACTS_LAST_TICK.store(used, std::sync::atomic::Ordering::Relaxed);
    CONTACTS_DEFERRED.store(deferred, std::sync::atomic::Ordering::Relaxed);
    // End of tick: this tick's deferred keys become next tick's carry.
    let mut carry = quota_carry();
    let mut pending = std::mem::take(&mut carry.pending);
    pending.sort_unstable();
    pending.dedup();
    carry.carried = pending;
    CONTACTS_CARRIED.store(carry.solved_from_carry, std::sync::atomic::Ordering::Relaxed);
    carry.solved_from_carry = 0;
}

#[derive(Clone, Copy)]
struct Properties {
    center: Vec3,
    inverse_mass: f32,
    inverse_inertia: Mat3,
}

impl Properties {
    fn of(body: &RigidBody) -> Self {
        let (mass, center, inverse) = body.mass_properties();
        let rotation = Mat3::from_quat(body.rotation);
        Self {
            center: body.origin.as_vec3()
                + body.position
                + body.rotation * center
                + Vec3::splat(0.5),
            inverse_mass: mass.recip(),
            inverse_inertia: rotation * inverse * rotation.transpose(),
        }
    }

    fn response(self, arm: Vec3, axis: Vec3) -> f32 {
        self.inverse_mass + axis.dot((self.inverse_inertia * arm.cross(axis)).cross(arm))
    }

    fn apply(self, body: &mut RigidBody, arm: Vec3, impulse: Vec3) {
        body.velocity += impulse * self.inverse_mass;
        body.angular += self.inverse_inertia * arm.cross(impulse);
        if impulse.length_squared() > 1e-12 {
            body.settle_time = 0.0;
        }
    }
}

struct Constraint {
    contact: Contact,
    arm: Vec3,
    other_arm: Vec3,
    other_properties: Option<Properties>,
    normal_mass: f32,
    tangent_mass: Vec2,
    tangents: [Vec3; 2],
    friction: f32,
    bounce: f32,
    normal_impulse: f32,
    tangent_impulse: Vec2,
}

fn relative(body: &RigidBody, other: Option<&RigidBody>, arm: Vec3, other_arm: Vec3) -> Vec3 {
    body.velocity + body.angular.cross(arm)
        - other.map_or(Vec3::ZERO, |b| b.velocity + b.angular.cross(other_arm))
}

/// Persistent contact impulses keyed by cell pair; seeds the next step's solve.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct ManifoldKey {
    cell: IVec3,
    obstacle_cell: IVec3,
    other: Option<usize>,
    normal: IVec3,
    point_q: IVec3,
}

#[derive(Clone, Copy)]
struct Warm {
    normal_impulse: f32,
    tangent_impulse: Vec2,
    age: u32,
}

thread_local! {
    static WARM_TICK: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static WARM: std::cell::RefCell<crate::fast_hash::FastMap<ManifoldKey, Warm>> =
        std::cell::RefCell::new(Default::default());
}

fn warm_key(c: &Contact) -> ManifoldKey {
    ManifoldKey {
        cell: c.cell,
        obstacle_cell: c.obstacle_cell,
        other: c.other,
        normal: c.normal.round().as_ivec3(),
        point_q: (c.point * 16.0).round().as_ivec3(),
    }
}

/// Read-only: (enabled, entries in this thread's warm cache, MAX_PATCHES).
pub fn warm_probe() -> (bool, usize, usize) {
    (warm_enabled(), WARM.with(|w| w.borrow().len()), MAX_PATCHES)
}

/// 0 = follow AXIOM_RIGID_WARM, 1 = forced off, 2 = forced on (headless `MeasureRigid` only).
static WARM_OVERRIDE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Force warm contacts on/off, or `None` to return to the env default. Clears the patch cache
/// so a switched run never reuses impulses from the other path.
pub fn set_warm_override(on: Option<bool>) {
    let v = match on { None => 0, Some(false) => 1, Some(true) => 2 };
    WARM_OVERRIDE.store(v, std::sync::atomic::Ordering::Relaxed);
    WARM.with(|w| w.borrow_mut().clear());
}

/// Off unless AXIOM_RIGID_WARM=1 (or a headless override), so the default solve is unchanged.
fn warm_enabled() -> bool {
    match WARM_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed) {
        1 => return false,
        2 => return true,
        _ => {}
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("AXIOM_RIGID_WARM").is_some_and(|v| v == "1"))
}

#[derive(Clone, Copy)]
pub(super) struct Impact {
    pub cell: IVec3,
    pub terrain: Option<(IVec3, Vec3)>,
    pub energy: f32,
    pub speed: f32,
}

/// Collision energy uses metre velocities and density-normalized voxel mass.
/// Resting support solve. The impulse that holds a body up against one substep of gravity is
/// not a disturbance, so the settle timers of the body and of the bodies under it are kept;
/// the caller's calm check still resets them on real motion. Without this a grounded body
/// had its timer zeroed every substep and could never sleep.
pub(super) fn solve_support(
    body: &mut RigidBody,
    others: &mut [RigidBody],
    manifold: &Manifold,
    scale: f32,
) -> Option<Impact> {
    let mut kept: Vec<(usize, f32)> = Vec::new();
    for patch in &manifold.patches {
        if let Some(index) = patch.other
            && !kept.iter().any(|(i, _)| *i == index)
            && let Some(other) = others.get(index)
        {
            kept.push((index, other.settle_time));
        }
    }
    let settle = body.settle_time;
    let impact = solve_inner(body, others, manifold, scale, true);
    body.settle_time = settle;
    for (index, settle) in kept {
        if let Some(other) = others.get_mut(index) {
            other.settle_time = settle;
        }
    }
    impact
}

/// Shape tensors are evaluated once per participant, outside the iteration loop.
pub(super) fn solve(
    body: &mut RigidBody,
    others: &mut [RigidBody],
    manifold: &Manifold,
    scale: f32,
) -> Option<Impact> {
    solve_inner(body, others, manifold, scale, false)
}

fn solve_inner(
    body: &mut RigidBody,
    others: &mut [RigidBody],
    manifold: &Manifold,
    scale: f32,
    static_sleepers: bool,
) -> Option<Impact> {
    let properties = Properties::of(body);
    let mut other_properties: Vec<(usize, Properties)> = Vec::new();
    let mut constraints = Vec::with_capacity(manifold.patches.len() * 4);
    let mut impact: Option<Impact> = None;
    for patch in &manifold.patches {
        for (index, &contact) in patch.corners.iter().enumerate() {
            if patch.corners[..index]
                .iter()
                .any(|c| c.point == contact.point)
            {
                continue;
            }
            let other_index = match contact.other {
                Some(index)
                    if static_sleepers
                        && others[index].settle_time >= 0.9
                        && others[index].velocity == Vec3::ZERO
                        && others[index].angular == Vec3::ZERO =>
                {
                    None
                }
                other => other,
            };
            let other = other_index.map(|index| {
                if let Some((_, p)) = other_properties.iter().find(|(i, _)| *i == index) {
                    return *p;
                }
                let p = Properties::of(&others[index]);
                other_properties.push((index, p));
                p
            });
            let arm = contact.point - properties.center;
            let other_arm = other.map_or(Vec3::ZERO, |p| contact.point - p.center);
            let effective_mass = |axis| {
                (properties.response(arm, axis)
                    + other.map_or(0.0, |p| p.response(other_arm, axis)))
                .max(1e-6)
                .recip()
            };
            let normal_mass = effective_mass(contact.normal);
            let velocity = relative(body, contact.other.map(|i| &others[i]), arm, other_arm);
            let speed = (-velocity.dot(contact.normal) * scale).max(0.0);
            let energy = 0.5 * normal_mass * speed * speed;
            if impact.is_none_or(|i| energy > i.energy) {
                impact = Some(Impact {
                    cell: contact.cell,
                    terrain: contact.other.is_none().then_some((contact.obstacle_cell, contact.normal)),
                    energy,
                    speed,
                });
            }
            let a = contact.material.material().physics;
            let b = contact.obstacle.material().physics;
            let restitution = (a.restitution.max(0.0) * b.restitution.max(0.0))
                .sqrt()
                .clamp(0.0, 0.8);
            let tangents = tangents(contact.normal);
            constraints.push(Constraint {
                contact,
                arm,
                other_arm,
                other_properties: other,
                normal_mass,
                tangent_mass: Vec2::new(effective_mass(tangents[0]), effective_mass(tangents[1])),
                tangents,
                friction: (a.friction.max(0.0) * b.friction.max(0.0)).sqrt().min(2.0),
                bounce: if speed > 1.0 {
                    speed / scale * restitution
                } else {
                    0.0
                },
                normal_impulse: 0.0,
                tangent_impulse: Vec2::ZERO,
            });
        }
    }
    let warm_on = warm_enabled();
    if warm_on {
        WARM.with(|w| {
            let w = w.borrow();
            for c in &mut constraints {
                let Some(s) = w.get(&warm_key(&c.contact)) else { continue };
                c.normal_impulse = s.normal_impulse.max(0.0);
                c.tangent_impulse = s.tangent_impulse.clamp_length_max(c.friction * c.normal_impulse);
                let impulse = c.contact.normal * c.normal_impulse
                    + c.tangents[0] * c.tangent_impulse.x
                    + c.tangents[1] * c.tangent_impulse.y;
                properties.apply(body, c.arm, impulse);
                if let (Some(i), Some(p)) = (c.contact.other, c.other_properties) {
                    p.apply(&mut others[i], c.other_arm, -impulse);
                }
            }
        });
    }
    for _ in 0..ITERATIONS {
        for c in &mut constraints {
            let mut other = c.contact.other.map(|i| &mut others[i]);
            let velocity = relative(body, other.as_deref(), c.arm, c.other_arm);
            let old_normal = c.normal_impulse;
            c.normal_impulse =
                (old_normal + (c.bounce - velocity.dot(c.contact.normal)) * c.normal_mass).max(0.0);
            let impulse = c.contact.normal * (c.normal_impulse - old_normal);
            properties.apply(body, c.arm, impulse);
            if let (Some(b), Some(p)) = (other.as_deref_mut(), c.other_properties) {
                p.apply(b, c.other_arm, -impulse);
            }

            let velocity = relative(body, other.as_deref(), c.arm, c.other_arm);
            let old_tangent = c.tangent_impulse;
            let slip = Vec2::new(velocity.dot(c.tangents[0]), velocity.dot(c.tangents[1]));
            c.tangent_impulse = (old_tangent - slip * c.tangent_mass)
                .clamp_length_max(c.friction * c.normal_impulse);
            let delta = c.tangent_impulse - old_tangent;
            let impulse = c.tangents[0] * delta.x + c.tangents[1] * delta.y;
            properties.apply(body, c.arm, impulse);
            if let (Some(b), Some(p)) = (other.as_deref_mut(), c.other_properties) {
                p.apply(b, c.other_arm, -impulse);
            }
        }
    }
    if warm_on {
        WARM.with(|w| {
            let mut w = w.borrow_mut();
            let tick = WARM_TICK.with(|t| {
                t.set(t.get().wrapping_add(1));
                t.get()
            });
            if w.len() > 4096 {
                w.retain(|_, s| tick.wrapping_sub(s.age) < 512);
                if w.len() > 4096 {
                    w.clear();
                }
            }
            for c in &constraints {
                w.insert(
                    warm_key(&c.contact),
                    Warm {
                        normal_impulse: c.normal_impulse,
                        tangent_impulse: c.tangent_impulse,
                        age: tick,
                    },
                );
            }
        });
    }
    body.velocity = body.velocity.clamp_length_max(120.0 / scale);
    body.angular = body.angular.clamp_length_max(12.0);
    for (i, _) in other_properties {
        others[i].velocity = others[i].velocity.clamp_length_max(120.0 / scale);
        others[i].angular = others[i].angular.clamp_length_max(12.0);
    }
    impact
}
