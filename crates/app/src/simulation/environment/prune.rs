//! Bounded sweep that keeps the patch table below its soft limit. It drops
//! records that regenerate identically and, under pressure, mineral residue
//! left over dug-out cells far from the player.
use super::*;
use std::ops::Bound;

/// The sweep idles until the table reaches three quarters of its soft limit.
pub(super) const PRESSURE: usize = env::MAX_PATCHES / 4 * 3;
/// Patches examined per fixed step: a full table is visited in about 8 s.
const PER_STEP: usize = 64;
/// Residue within this many cells of the player may be built on again soon.
const RESIDUE_KEEP_CELLS: i32 = 64;

/// An empty record over a non-porous cell carries nothing a later placement
/// would not recreate.
pub(super) fn inert(patch: &env::Patch, porous_cell: bool) -> bool {
    !porous_cell && patch.extent == 1 && patch.soil == Default::default()
}

enum Verdict {
    Keep,
    /// Regenerates identically; the stored water returns to the implicit reserve.
    Redundant(u64),
    /// Mineral nutrient and solver carries only, over a non-porous cell.
    Residue,
}

/// `--env-far-prune`: consecutive quiet far services before an owner is parked.
pub(super) const FAR_QUIET_SERVICES: u8 = 16;
/// Largest soil water or sediment stock change that still counts as quiet.
const FAR_QUIET_DELTA: u64 = 16;

/// `--env-far-prune` only. Records this service's soil water and sediment
/// stock for the owner of `p` and returns true once the last
/// `FAR_QUIET_SERVICES` services each moved both by at most `FAR_QUIET_DELTA`.
/// Pure state comparison: no wall time, so parking is deterministic.
pub(super) fn far_settled(world: &mut World, p: IVec3) -> bool {
    let state = &mut world.environment;
    let owner = state.owner(p);
    let water = state.patches.get(&owner).map_or(0, |patch| patch.soil.water);
    let sediment = state.sediment_at(p);
    let quiet = match state.far_quiet.get(&owner) {
        Some(&(w, s, n)) if w.abs_diff(water) <= FAR_QUIET_DELTA && s.abs_diff(sediment) <= FAR_QUIET_DELTA => {
            n.saturating_add(1)
        }
        _ => 0,
    };
    if quiet >= FAR_QUIET_SERVICES {
        state.far_quiet.remove(&owner);
        return true;
    }
    state.far_quiet.insert(owner, (water, sediment, quiet));
    false
}

/// `--env-far-prune` only: reschedules up to `PER_STEP` parked owners per step
/// that the player came back within 64 m of, and forgets parked owners an edit
/// or fluid contact already rescheduled or whose patch was dropped.
fn wake_parked(world: &mut World, player: IVec3) {
    let state = &mut world.environment;
    if state.far_parked.is_empty() {
        return;
    }
    let lower = state.far_parked_cursor.map_or(Bound::Unbounded, Bound::Excluded);
    let mut keys: Vec<env::Key> = state.far_parked.range((lower, Bound::Unbounded)).take(PER_STEP).copied().collect();
    if keys.is_empty() {
        keys = state.far_parked.iter().take(PER_STEP).copied().collect();
    }
    state.far_parked_cursor = keys.last().copied();
    let radius = RESIDUE_KEEP_CELLS * state.cells_per_metre.max(1);
    let now = state.tick;
    for k in keys {
        let gone = state.scheduled.contains_key(&k) || !state.patches.contains_key(&k);
        let near = (env::position(k) - player).abs().max_element() <= radius;
        if gone || near {
            state.far_parked.remove(&k);
        }
        if near && !gone {
            state.schedule(k, now + 1);
        }
    }
}

/// Switch off: puts up to `PER_STEP` parked owners per step back on the
/// schedule in key order, so turning `--env-far-prune` off restores the
/// existing schedule within a bounded number of steps. Quiet counters are
/// dropped once nothing is parked.
fn release_parked(world: &mut World) {
    let state = &mut world.environment;
    if state.far_parked.is_empty() {
        if !state.far_quiet.is_empty() {
            state.far_quiet.clear();
        }
        state.far_parked_cursor = None;
        return;
    }
    let keys: Vec<env::Key> = state.far_parked.iter().take(PER_STEP).copied().collect();
    let now = state.tick;
    let mut released = 0u64;
    for k in keys {
        state.far_parked.remove(&k);
        if !state.scheduled.contains_key(&k) && state.patches.contains_key(&k) {
            state.schedule(k, now + 1);
            released += 1;
        }
    }
    super::ENV_FAR_RELEASED.fetch_add(released, std::sync::atomic::Ordering::Relaxed);
}

/// FNV-1a over the parked keys in `BTreeSet` order; 0 for an empty set.
fn parked_digest(parked: &std::collections::BTreeSet<env::Key>) -> u64 {
    if parked.is_empty() {
        return 0;
    }
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &(x, y, z) in parked {
        for v in [x, y, z] {
            for b in v.to_le_bytes() {
                h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
            }
        }
    }
    h
}

/// Runs a fixed count per step, never gated on wall time: residue eviction is
/// lossy, so which patches survive must not depend on frame timing.
pub(super) fn sweep(world: &mut World, player: IVec3) {
    if super::env_far_prune_enabled() {
        wake_parked(world, player);
    } else {
        release_parked(world);
    }
    super::ENV_FAR_PARKED_NOW
        .store(world.environment.far_parked.len() as u64, std::sync::atomic::Ordering::Relaxed);
    if world.environment.fixed_steps.is_multiple_of(120) {
        super::ENV_FAR_PARKED_DIGEST.store(parked_digest(&world.environment.far_parked), std::sync::atomic::Ordering::Relaxed);
    }
    if world.environment.patches.len() < PRESSURE {
        return;
    }
    let lower = world.environment.prune_cursor.map_or(Bound::Unbounded, Bound::Excluded);
    let keys: Vec<env::Key> =
        world.environment.patches.range((lower, Bound::Unbounded)).take(PER_STEP).map(|(k, _)| *k).collect();
    world.environment.prune_cursor = keys.last().copied();
    for k in keys {
        match verdict(world, k, player) {
            Verdict::Keep => {}
            Verdict::Redundant(water) => {
                world.environment.patches.remove(&k);
                let ledger = &mut world.environment.ledger;
                ledger.initial_soil_water = ledger.initial_soil_water.saturating_sub(water);
            }
            Verdict::Residue => {
                world.environment.patches.remove(&k);
            }
        }
        if !world.environment.patches.contains_key(&k) {
            world.environment.far_quiet.remove(&k);
        }
    }
}

fn verdict(world: &World, k: env::Key, player: IVec3) -> Verdict {
    let state = &world.environment;
    let Some(patch) = state.patches.get(&k) else {
        return Verdict::Keep;
    };
    let p = env::position(k);
    if patch.extent != 1
        || state.scheduled.contains_key(&k)
        || !world.chunks.contains_key(&chunk(p))
        || !world.chunks.contains_key(&chunk(p + IVec3::Y))
    {
        return Verdict::Keep;
    }
    let Some(definition) = engine_content::environment::definition() else {
        return Verdict::Keep;
    };
    let material = world.get(p);
    let s = patch.soil;
    if definition.soil(material).is_none() {
        if inert(patch, false) {
            return Verdict::Redundant(0);
        }
        let mineral_only = s.water == 0
            && s.biomass == 0
            && s.plant_nutrient == 0
            && s.litter == 0
            && s.litter_nutrient == 0;
        let far = (p - player).abs().max_element() > RESIDUE_KEEP_CELLS;
        return if mineral_only && far && state.patches.len() >= PRESSURE { Verdict::Residue } else { Verdict::Keep };
    }
    // Cheap filters before sampling climate: a fresh natural patch carries no
    // credits, carries, litter or erosion work.
    if material != patch.material
        || s.infiltration_credit != 0
        || s.flux_carry != 0
        || s.erosion_work != 0
        || s.litter != 0
        || s.litter_nutrient != 0
        || s.growth_credit != 0
    {
        return Verdict::Keep;
    }
    let exposed = world.get(p + IVec3::Y) == B::Air;
    match state.fresh_patch(world.sample_config(), p, material, exposed, true) {
        Some(fresh) if fresh.soil == s && fresh.species == patch.species => Verdict::Redundant(s.water),
        _ => Verdict::Keep,
    }
}
