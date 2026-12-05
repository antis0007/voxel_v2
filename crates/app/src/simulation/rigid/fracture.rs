//! Material-weighted bond cuts. Fracture changes ownership, never voxel mass.
use super::contact::Impact;
use crate::simulation::sandbox::{MAX_BODIES, MAX_BODY_VOXELS, RigidBody};
use crate::world::BlockId;
use glam::{IVec3, Quat, Vec3};

pub(super) fn split(body: &mut RigidBody, others: &mut Vec<RigidBody>, impact: Impact) -> bool {
    let limit = if body.felled_tree { super::super::sandbox::MAX_TREE_BODY_VOXELS } else { MAX_BODY_VOXELS };
    if body.voxels.len() < 4
        || body.voxels.len() > limit
        || impact.speed < MIN_FRACTURE_SPEED
        || !impact.energy.is_finite()
        || others.len() + 1 >= MAX_BODIES
    {
        return false;
    }
    let Some(hit) = body.occupied.iter().position(|(p, _)| *p == impact.cell) else {
        return false;
    };
    if IRREGULAR.load(std::sync::atomic::Ordering::Relaxed) && impact.energy >= 6.0 {
        return split_irregular(body, others, hit, impact.energy);
    }
    let indices: crate::fast_hash::FastMap<_, _> = body
        .voxels
        .iter()
        .enumerate()
        .map(|(i, (p, _))| (*p, i))
        .collect();
    let mut lo = body.voxels[0].0;
    let mut hi = lo;
    for &(p, _) in &body.voxels {
        lo = lo.min(p);
        hi = hi.max(p);
    }
    let mut best: Option<(f32, usize, i32)> = None;
    for axis in 0..3 {
        let hit_coord = body.voxels[hit].0[axis];
        let candidates = [
            lo[axis] + (hi[axis] - lo[axis]) / 2,
            hit_coord,
            hit_coord - 1,
        ];
        for (index, &cut) in candidates.iter().enumerate() {
            if cut < lo[axis] || cut >= hi[axis] || candidates[..index].contains(&cut) {
                continue;
            }
            let mut cost = 0.0;
            let mut bonds = 0;
            for &(p, a) in &body.voxels {
                if p[axis] != cut {
                    continue;
                }
                let mut q = p;
                q[axis] += 1;
                if let Some(&i) = indices.get(&q) {
                    let b = body.voxels[i].1;
                    let hardness = a
                        .material()
                        .physics
                        .hardness
                        .min(b.material().physics.hardness)
                        .max(0.05);
                    cost += 2.0 + hardness * hardness * 10.0;
                    bonds += 1;
                }
            }
            // Prefer weak necks near the strike, rather than slicing through a
            // wide, distant section simply because its bounding box is longer.
            let score = cost * (1.0 + (cut - hit_coord).unsigned_abs() as f32 * 0.12);
            if bonds > 0 && impact.energy > score.max(6.0) && best.is_none_or(|b| score < b.0) {
                best = Some((score, axis, cut));
            }
        }
    }
    let Some((_, axis, cut)) = best else {
        return false;
    };
    let mut visited = vec![false; body.voxels.len()];
    let mut groups: Vec<Vec<(IVec3, BlockId)>> = Vec::new();
    for seed in 0..body.voxels.len() {
        if visited[seed] {
            continue;
        }
        let side = body.voxels[seed].0[axis] <= cut;
        let mut queue = vec![seed];
        let mut cells = Vec::new();
        visited[seed] = true;
        let mut cursor = 0;
        while cursor < queue.len() {
            let index = queue[cursor];
            cursor += 1;
            cells.push(body.occupied[index]);
            let p = body.voxels[index].0;
            for direction in super::DIRS {
                if let Some(&index) = indices.get(&(p + direction)) {
                    if !visited[index] && (body.voxels[index].0[axis] <= cut) == side {
                        visited[index] = true;
                        queue.push(index);
                    }
                }
            }
        }
        groups.push(cells);
    }
    admit(body, others, groups)
}

/// New bodies the `bounded_fracture_budget` system lets fracture spawn per fixed step.
pub(crate) const SHARDS_PER_TICK: usize = 16;
/// Pending sites kept across steps; the farthest are dropped past this.
const QUEUE_CAP: usize = 256;
/// Nearest-first drains: a site carried this many drains jumps ahead of distance.
pub(crate) const MAX_WAIT_DRAINS: u32 = 32;

/// One deferred collision break, keyed by the body's fixed origin and the struck local voxel.
#[derive(Clone, Copy)]
struct Pending {
    origin: IVec3,
    local: IVec3,
    energy: f32,
    speed: f32,
    /// Deferred by the weak-hardware quota last tick; drained first under the quota.
    carried: bool,
    /// Drains this site has been carried through (starvation check; saturating).
    waited: u32,
}

#[derive(Default)]
struct Queue {
    pending: Vec<Pending>,
    /// Sites still queued after the last drain (carried to the next step).
    deferred_last: u64,
    deferred_peak: u64,
    spawned_last: u64,
    spawned_total: u64,
    drains: u64,
    drain_us_last: u64,
    drain_us_peak: u64,
    /// Farthest sites discarded past `QUEUE_CAP` in the last drain / since start.
    dropped_last: u64,
    dropped_total: u64,
    /// Sites whose body or struck voxel was gone by drain time (last drain / since start).
    stale_last: u64,
    stale_total: u64,
    /// Longest carry (drains) among sites still queued after the last drain / ever seen.
    wait_last: u64,
    wait_peak: u64,
    /// Sites promoted ahead of distance by the starvation bound (last drain / since start).
    aged_last: u64,
    aged_total: u64,
    /// FNV-1a fold of the site keys split in the last drain, in drain order
    /// (repeat runs with the same seed must match; 0 before the first drain).
    order_hash_last: u64,
    /// Most bodies one drain spawned, and bodies spawned past `SHARDS_PER_TICK` since
    /// start (the last split before the cap can add several; report only).
    spawned_peak: u64,
    overshoot_total: u64,
    /// Bodies spawned past the cap not yet repaid; the next drain's cap shrinks by it,
    /// so spawns average at most `SHARDS_PER_TICK` per step.
    debt: u64,
}

static QUEUE: std::sync::Mutex<Queue> = std::sync::Mutex::new(Queue {
    pending: Vec::new(),
    deferred_last: 0,
    deferred_peak: 0,
    spawned_last: 0,
    spawned_total: 0,
    drains: 0,
    drain_us_last: 0,
    drain_us_peak: 0,
    dropped_last: 0,
    dropped_total: 0,
    stale_last: 0,
    stale_total: 0,
    wait_last: 0,
    wait_peak: 0,
    aged_last: 0,
    aged_total: 0,
    order_hash_last: 0,
    spawned_peak: 0,
    overshoot_total: 0,
    debt: 0,
});

/// Switch off: sites queued while `bounded_fracture_budget` was on are discarded
/// (counted as dropped) so re-enabling never splits bodies from an old step.
pub(super) fn discard_pending() {
    with_queue(|q| {
        q.debt = 0;
        if q.pending.is_empty() {
            return;
        }
        let n = q.pending.len() as u64;
        q.pending.clear();
        q.dropped_last = n;
        q.dropped_total = q.dropped_total.saturating_add(n);
        q.deferred_last = 0;
        q.wait_last = 0;
    });
}

fn with_queue<R>(f: impl FnOnce(&mut Queue) -> R) -> R {
    let mut guard = QUEUE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    f(&mut guard)
}

/// Rule `bounded_fracture_budget`: record a collision break for the end-of-step drain.
pub(super) fn enqueue(body: &RigidBody, impact: Impact) {
    let Some(hit) = body.occupied.iter().position(|(p, _)| *p == impact.cell) else { return };
    let Some(&(local, _)) = body.voxels.get(hit) else { return };
    let site = Pending { origin: body.origin, local, energy: impact.energy, speed: impact.speed, carried: false, waited: 0 };
    with_queue(|q| {
        if !q.pending.iter().any(|p| p.origin == site.origin) {
            q.pending.push(site);
        }
    });
}

fn site_hash(seed: u32, p: IVec3) -> u32 {
    let mut h = seed ^ 0x9e37_79b9;
    for v in [p.x, p.y, p.z] {
        h = (h ^ v as u32).wrapping_mul(0x85eb_ca6b);
        h ^= h >> 13;
    }
    h
}

/// Splits queued sites nearest `eye` (cells) first, seeded hash breaking ties, until
/// `SHARDS_PER_TICK` new bodies spawned; the rest carry to the next fixed step.
/// `quota` is the per-tick fracture-site cap (0 = shard limit only, nearest first).
pub(super) fn drain(bodies: &mut Vec<RigidBody>, eye: Vec3, seed: u32, quota: u32) {
    // Report-only wall time of this drain; never read back by the simulation.
    let started = std::time::Instant::now();
    let (mut pending, debt) = with_queue(|q| (std::mem::take(&mut q.pending), q.debt));
    // Last drain's overshoot shrinks this drain's cap (0 = nothing splits this step).
    let cap = SHARDS_PER_TICK.saturating_sub(usize::try_from(debt).unwrap_or(usize::MAX));
    let quota = quota as usize;
    if quota > 0 {
        // Weak-hardware quota: last tick's carried sites first, then stable body-key
        // order (origin, then struck voxel), no eye, so no site starves.
        pending.sort_by_key(|p| (!p.carried, p.origin.x, p.origin.y, p.origin.z, p.local.x, p.local.y, p.local.z));
    } else {
        // Starvation bound: sites carried `MAX_WAIT_DRAINS` drains or more go first
        // (longest wait first), then nearest; the seeded hash breaks ties.
        let key = |p: &Pending| {
            let d = (p.origin + p.local).as_vec3() - eye;
            let d = d.length_squared();
            let age = if p.waited >= MAX_WAIT_DRAINS { u32::MAX - p.waited } else { u32::MAX };
            (age, if d.is_finite() { d } else { f32::MAX }, site_hash(seed, p.origin + p.local))
        };
        pending.sort_by(|a, b| {
            let (aa, da, ha) = key(a);
            let (ab, db, hb) = key(b);
            aa.cmp(&ab).then(da.total_cmp(&db)).then(ha.cmp(&hb))
        });
    }
    let mut skipped = 0u32;
    if quota > 0 {
        // Under the quota, sites `split` would reject on impact alone never take a slot.
        pending.retain(|p| {
            let keep = p.speed >= MIN_FRACTURE_SPEED && p.energy.is_finite();
            skipped += u32::from(!keep);
            keep
        });
    }
    let aged = if quota > 0 { 0 } else { pending.iter().filter(|p| p.waited >= MAX_WAIT_DRAINS).count() as u64 };
    let mut spawned = 0usize;
    let mut fractures = 0usize;
    let mut from_carry = 0usize;
    let mut stale = 0u64;
    let mut carried = Vec::new();
    let mut order_hash = 0xcbf2_9ce4_8422_2325u64;
    for mut site in pending {
        if spawned >= cap || (quota > 0 && fractures >= quota) {
            site.carried = quota > 0;
            site.waited = site.waited.saturating_add(1);
            carried.push(site);
            continue;
        }
        for v in [site.origin.x, site.origin.y, site.origin.z, site.local.x, site.local.y, site.local.z] {
            for b in v.to_le_bytes() {
                order_hash = (order_hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
            }
        }
        let Some(index) = bodies.iter().position(|b| b.origin == site.origin) else {
            stale += 1;
            continue;
        };
        let Some(hit) = bodies[index].voxels.iter().position(|(p, _)| *p == site.local) else {
            stale += 1;
            continue;
        };
        let Some(&(cell, _)) = bodies[index].occupied.get(hit) else {
            stale += 1;
            continue;
        };
        fractures += 1;
        from_carry += usize::from(site.carried);
        let before = bodies.len();
        let mut body = bodies.remove(index);
        split(&mut body, bodies, Impact { cell, terrain: None, energy: site.energy, speed: site.speed });
        bodies.insert(index, body);
        spawned += bodies.len().saturating_sub(before);
    }
    // Sorted nearest-first (or carry-first under the quota), so the cap drops the tail.
    let dropped = carried.len().saturating_sub(QUEUE_CAP) as u64;
    carried.truncate(QUEUE_CAP);
    if quota > 0 {
        FRACTURES_LAST_TICK.store(fractures as u32, std::sync::atomic::Ordering::Relaxed);
        FRACTURES_DEFERRED.store(carried.len() as u32, std::sync::atomic::Ordering::Relaxed);
        FRACTURES_CARRIED.store(from_carry as u32, std::sync::atomic::Ordering::Relaxed);
        FRACTURES_SKIPPED.store(skipped, std::sync::atomic::Ordering::Relaxed);
        FRACTURES_PEAK.fetch_max(fractures as u32, std::sync::atomic::Ordering::Relaxed);
        FRACTURES_DEFERRED_PEAK.fetch_max(carried.len() as u32, std::sync::atomic::Ordering::Relaxed);
        FRACTURE_QUOTA_TICKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    with_queue(|q| {
        q.deferred_last = carried.len() as u64;
        q.deferred_peak = q.deferred_peak.max(q.deferred_last);
        q.spawned_last = spawned as u64;
        q.spawned_total = q.spawned_total.saturating_add(spawned as u64);
        q.drains = q.drains.saturating_add(1);
        q.dropped_last = dropped;
        q.dropped_total = q.dropped_total.saturating_add(dropped);
        q.stale_last = stale;
        q.stale_total = q.stale_total.saturating_add(stale);
        q.wait_last = carried.iter().map(|p| u64::from(p.waited)).max().unwrap_or(0);
        q.wait_peak = q.wait_peak.max(q.wait_last);
        q.aged_last = aged;
        q.aged_total = q.aged_total.saturating_add(aged);
        q.order_hash_last = order_hash;
        q.spawned_peak = q.spawned_peak.max(spawned as u64);
        q.overshoot_total = q.overshoot_total.saturating_add(spawned.saturating_sub(SHARDS_PER_TICK) as u64);
        q.debt = debt.saturating_add(spawned as u64).saturating_sub(SHARDS_PER_TICK as u64);
        let micros = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
        q.drain_us_last = micros;
        q.drain_us_peak = q.drain_us_peak.max(micros);
        // Sites enqueued during this drain cannot exist (single caller), so replace.
        q.pending = carried;
    });
}

/// Cumulative budget report: drains run, bodies spawned, last/peak drain wall time (µs).
/// Wall time is report only (the owner's peak-tick measurement), never fed back.
#[derive(Clone, Copy, Debug, Default)]
pub struct BudgetReport {
    pub drains: u64,
    pub spawned_total: u64,
    pub drain_us_last: u64,
    pub drain_us_peak: u64,
    pub queued: u64,
    pub queue_cap: u64,
    pub dropped_last: u64,
    pub dropped_total: u64,
    pub stale_last: u64,
    pub stale_total: u64,
    pub wait_last: u64,
    pub wait_peak: u64,
    pub aged_last: u64,
    pub aged_total: u64,
    pub order_hash_last: u64,
    pub spawned_peak: u64,
    pub overshoot_total: u64,
    pub debt: u64,
}

pub fn budget_report() -> BudgetReport {
    with_queue(|q| BudgetReport {
        debt: q.debt,
        order_hash_last: q.order_hash_last,
        spawned_peak: q.spawned_peak,
        overshoot_total: q.overshoot_total,
        aged_last: q.aged_last,
        aged_total: q.aged_total,
        wait_last: q.wait_last,
        wait_peak: q.wait_peak,
        stale_last: q.stale_last,
        stale_total: q.stale_total,
        queue_cap: QUEUE_CAP as u64,
        dropped_last: q.dropped_last,
        dropped_total: q.dropped_total,
        drains: q.drains,
        spawned_total: q.spawned_total,
        drain_us_last: q.drain_us_last,
        drain_us_peak: q.drain_us_peak,
        queued: q.pending.len() as u64,
    })
}

static FRACTURE_QUOTA: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static FRACTURES_LAST_TICK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static FRACTURES_DEFERRED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static FRACTURES_CARRIED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static FRACTURES_SKIPPED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static FRACTURES_PEAK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static FRACTURES_DEFERRED_PEAK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static FRACTURE_QUOTA_TICKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Quota telemetry since the last reset: `(peak sites split in one tick, peak sites
/// deferred after one tick, quota-active drains)`. Deterministic counts, report only;
/// the peak split count never exceeds the installed quota.
pub fn rigid_fracture_quota_peaks() -> (u32, u32, u64) {
    (
        FRACTURES_PEAK.load(std::sync::atomic::Ordering::Relaxed),
        FRACTURES_DEFERRED_PEAK.load(std::sync::atomic::Ordering::Relaxed),
        FRACTURE_QUOTA_TICKS.load(std::sync::atomic::Ordering::Relaxed),
    )
}

/// Zero the quota peaks (the dev probe's `reset_peaks` field) before a collapse run.
pub fn reset_rigid_fracture_quota_peaks() {
    FRACTURES_PEAK.store(0, std::sync::atomic::Ordering::Relaxed);
    FRACTURES_DEFERRED_PEAK.store(0, std::sync::atomic::Ordering::Relaxed);
    FRACTURE_QUOTA_TICKS.store(0, std::sync::atomic::Ordering::Relaxed);
}

/// Minimum impact speed (m/s) for a fracture site; matches the `split` rejection.
pub const MIN_FRACTURE_SPEED: f32 = 3.0;

/// Queued sites dropped below `MIN_FRACTURE_SPEED` before using a slot (most recent quota-active tick).
pub fn rigid_fractures_skipped() -> u32 {
    FRACTURES_SKIPPED.load(std::sync::atomic::Ordering::Relaxed)
}

/// Sites deferred by the quota one tick and split first the next (most recent quota-active tick).
pub fn rigid_fractures_carried() -> u32 {
    FRACTURES_CARRIED.load(std::sync::atomic::Ordering::Relaxed)
}

/// Per-tick fracture-site cap the `--rigid-fracture-quota` startup flag installs (default off).
pub const MAX_FRACTURE_CHECKS_PER_TICK: u32 = 16;

/// Weak-hardware per-tick fracture cap; 0 = unlimited (the old path). Non-zero
/// queues collision breaks and drains at most `n` sites per tick, the rest carry over.
pub fn set_rigid_fracture_quota(n: u32) {
    FRACTURE_QUOTA.store(n, std::sync::atomic::Ordering::Relaxed);
}

pub fn rigid_fracture_quota() -> u32 {
    FRACTURE_QUOTA.load(std::sync::atomic::Ordering::Relaxed)
}

/// Fracture sites split under the quota in the most recent quota-active tick.
pub fn rigid_fractures_last_tick() -> u32 {
    FRACTURES_LAST_TICK.load(std::sync::atomic::Ordering::Relaxed)
}

/// Fracture sites carried to the next tick by the quota in the most recent quota-active tick.
pub fn rigid_fractures_deferred() -> u32 {
    FRACTURES_DEFERRED.load(std::sync::atomic::Ordering::Relaxed)
}

/// `(spawned last step, deferred last step, peak deferred)` for the budget (report only).
pub fn budget_stats() -> (u64, u64, u64) {
    with_queue(|q| (q.spawned_last, q.deferred_last, q.deferred_peak))
}

/// Session switch for `split_irregular` (gamerule `irregularFracture`); off keeps the plane cut.
pub(crate) static IRREGULAR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[derive(serde::Deserialize, Clone, Copy)]
struct FractureTuning {
    max_seeds: u8,
    energy_per_seed: f32,
    min_fragment_voxels: u16,
    #[serde(default = "default_debris_voxels")]
    debris_voxels: u16,
    #[serde(default = "default_debris_kick")]
    debris_kick: f32,
    #[serde(default = "default_debris_budget")]
    debris_budget: u16,
}
fn default_debris_budget() -> u16 { 64 }
fn default_debris_voxels() -> u16 { 3 }
fn default_debris_kick() -> f32 { 1.5 }

fn tuning() -> FractureTuning {
    static T: std::sync::OnceLock<FractureTuning> = std::sync::OnceLock::new();
    *T.get_or_init(|| {
        ron::from_str(include_str!("../../../../../assets/fracture.ron"))
            .unwrap_or(FractureTuning { max_seeds: 4, energy_per_seed: 40.0, min_fragment_voxels: 2, debris_voxels: 3, debris_kick: 1.5, debris_budget: 64 })
    })
}

/// Energy-seeded partition of the bond graph: seeds at the strike and farthest cells, grown
/// breadth-first, so fragments follow the bonds rather than one plane.
fn split_irregular(body: &mut RigidBody, others: &mut Vec<RigidBody>, hit: usize, energy: f32) -> bool {
    let t = tuning();
    let n = body.voxels.len();
    let indices: crate::fast_hash::FastMap<_, _> =
        body.voxels.iter().enumerate().map(|(i, (p, _))| (*p, i)).collect();
    let want = (1.0 + energy / t.energy_per_seed.max(1.0)).min(f32::from(t.max_seeds)) as usize;
    let mut seeds = vec![hit];
    while seeds.len() < want.min(n) {
        let far = (0..n)
            .filter(|i| !seeds.contains(i))
            .max_by_key(|&i| {
                let d = seeds.iter().map(|&s| (body.voxels[i].0 - body.voxels[s].0).length_squared()).min().unwrap_or(0);
                (d, std::cmp::Reverse(i))
            });
        match far { Some(i) => seeds.push(i), None => break }
    }
    while seeds.len() >= 2 {
        let mut label = vec![usize::MAX; n];
        let mut queue: Vec<usize> = Vec::with_capacity(n);
        for (k, &s) in seeds.iter().enumerate() {
            label[s] = k;
            queue.push(s);
        }
        let mut cursor = 0;
        while cursor < queue.len() {
            let i = queue[cursor];
            cursor += 1;
            for d in super::DIRS {
                if let Some(&j) = indices.get(&(body.voxels[i].0 + d)) {
                    if label[j] == usize::MAX {
                        label[j] = label[i];
                        queue.push(j);
                    }
                }
            }
        }
        let mut seen = vec![false; n];
        let mut groups: Vec<Vec<(IVec3, BlockId)>> = Vec::new();
        for start in 0..n {
            if seen[start] { continue; }
            let mut q = vec![start];
            seen[start] = true;
            let mut c = 0;
            let mut cells = Vec::new();
            while c < q.len() {
                let i = q[c];
                c += 1;
                cells.push(body.occupied[i]);
                for d in super::DIRS {
                    if let Some(&j) = indices.get(&(body.voxels[i].0 + d)) {
                        if !seen[j] && label[j] == label[i] {
                            seen[j] = true;
                            q.push(j);
                        }
                    }
                }
            }
            groups.push(cells);
        }
        if groups.len() >= 2 && groups.iter().all(|g| g.len() >= usize::from(t.min_fragment_voxels)) {
            return admit(body, others, groups);
        }
        seeds.pop();
    }
    false
}

fn admit(body: &mut RigidBody, others: &mut Vec<RigidBody>, mut groups: Vec<Vec<(IVec3, BlockId)>>) -> bool {
    if groups.len() < 2 || others.len() + groups.len() > MAX_BODIES {
        return false;
    }
    // Debris pool: irregular breaks stop once the live small-shard budget is full.
    if IRREGULAR.load(std::sync::atomic::Ordering::Relaxed) {
        let t = tuning();
        let small = usize::from(t.debris_voxels);
        let live = others.iter().filter(|b| b.voxels.len() <= small).count();
        let added = groups.iter().filter(|g| g.len() <= small).count();
        if live + added > usize::from(t.debris_budget) {
            return false;
        }
    }
    // Stable largest-first admission retains the main assembly as the parent.
    groups.sort_by_key(|g| std::cmp::Reverse(g.len()));
    let old_center = body.occupied_center();
    let mut fragments = groups
        .into_iter()
        .map(|cells| {
            let origin = cells[0].0;
            let mut fragment = RigidBody {
                felled_tree: body.felled_tree,
                origin,
                position: Vec3::ZERO,
                velocity: body.velocity,
                rotation: Quat::IDENTITY,
                angular: body.angular,
                debt: body.debt,
                settle_time: 0.0,
                was_submerged: body.was_submerged,
                voxels: cells.iter().map(|&(p, b)| (p - origin, b)).collect(),
                occupied: cells,
            };
            let (_, center, _) = fragment.mass_properties();
            fragment.velocity += body.angular.cross(origin.as_vec3() + center - old_center);
            // Debris tier: small shards of an irregular break are pushed outward from the break.
            let t = tuning();
            if IRREGULAR.load(std::sync::atomic::Ordering::Relaxed) && fragment.voxels.len() <= usize::from(t.debris_voxels) {
                let out = origin.as_vec3() + center - old_center;
                fragment.velocity += out.normalize_or_zero() * t.debris_kick;
            }
            fragment
        })
        .collect::<Vec<_>>();
    *body = fragments.remove(0);
    others.extend(fragments);
    true
}
