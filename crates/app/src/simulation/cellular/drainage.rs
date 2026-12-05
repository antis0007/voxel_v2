//! Exact finite water with gravity-first flow and local surface levelling.
//! Soil seepage can be far smaller than one legacy eighth-cell.
use super::*;
#[cfg(test)]
#[path = "inertia_tests.rs"]
mod inertia_tests;
#[cfg(test)]
#[path = "waterfall_tests.rs"]
mod waterfall_tests;

/// Shallowest sheet that still spreads onto dry level ground, as
/// `PUDDLE_FILM / FILM_DIVISOR` legacy eighths: one sixteenth of a cell.
const PUDDLE_FILM: u64 = 1;
const FILM_DIVISOR: u64 = 2;

fn move_water(
    sources: &mut Residency,
    world: &mut World,
    from: IVec3,
    to: IVec3,
    limit: u64,
    visited: &mut HashSet<IVec3, impl std::hash::BuildHasher>,
    blocks: &mut HashSet<IVec3>,
    chunks: &mut HashSet<IVec3>,
) -> u64 {
    let Some((B::Water, source)) = sources.water_cell(world, from) else {
        return 0;
    };
    let Some((B::Air | B::Water, target)) = sources.water_cell(world, to) else {
        return 0;
    };
    let room = world.environment.water_capacity_ul(to).saturating_sub(target);
    if limit.min(source).min(room) == 0
        || (target > 0 && world.is_steady_surface_water(to))
        || world.is_steady_surface_water(from)
    {
        return 0;
    }
    let moved = commit_transfer(sources, world, from, to, source, target, room, limit, visited, blocks, chunks);
    world.activity.water_stats.moved_ul += moved;
    moved
}

/// Generator gate from which a settled pool stops re-checking its outlet on a timer.
pub(crate) const STILL_POOL_GATE: u32 = 612;

// A sweep already knows the exact volumes of its distinct adjacent cells.
// Reuse those reads until a commit changes the source or that destination.
fn commit_transfer(
    sources: &mut Residency,
    world: &mut World,
    from: IVec3,
    to: IVec3,
    source: u64,
    target: u64,
    room: u64,
    limit: u64,
    visited: &mut HashSet<IVec3, impl std::hash::BuildHasher>,
    blocks: &mut HashSet<IVec3>,
    chunks: &mut HashSet<IVec3>,
) -> u64 {
    let mut moved = source.min(limit).min(room);
    if moved == 0 {
        return 0;
    }
    // A force field that holds liquid is a wall at its edge; no fields, no change.
    if crate::world::factory::forcefield::blocks(world, from, to, crate::world::factory::forcefield::Filter::Liquid) {
        return 0;
    }
    // Suspended grains travel with their water and consume destination space.
    // Reserve their proportional volume before admitting the pair.
    let suspended = world
        .environment
        .sediment
        .get(&crate::world::environment::key(from))
        .map_or(0, |s| s.suspended);
    if suspended > 0 {
        let mixture = source + engine_core::environment::sediment_volume(suspended);
        moved = moved.min((u128::from(room) * u128::from(source) / u128::from(mixture)) as u64);
    }
    if moved == 0 {
        return 0;
    }
    if !admission(world, from, to) || !sources.prepare(world, &[from, to]) {
        world.activity.wake(from);
        return 0;
    }
    let Some([from_changed, to_changed]) = world.apply_water_transfer(from, to, moved) else {
        world.activity.wake(from);
        return 0;
    };
    let axis = Vec2::new((to.x - from.x) as f32, (to.z - from.z) as f32);
    crate::river_review::transfer(from, to, moved);
    // Keep current for sound and diagnostics. Mass flux is driven by head.
    let quantum = world.environment.quantum();
    let packet = moved as f32 / quantum as f32;
    if axis.length_squared() > 0.0 && packet >= 0.5 {
        if source > moved {
            world.set_water_velocity(from, world.water_velocity(from).lerp(axis * packet, 0.5));
        } else {
            world.remove_water_velocity(from);
        }
        world.set_water_velocity(to, world.water_velocity(to).lerp(axis * packet, 0.5));
    }
    // Newly wet cells wait for the next sweep. An already wet recipient
    // can level once in this sweep if its turn is still ahead.
    if target == 0 || from.y != to.y {
        visited.insert(to);
    }
    // `--drainage-film-settle`: a level micro-transfer between two cells that stay
    // wet and below the film depth is sub-visible, so it does not dirty meshes.
    let film = PUDDLE_FILM * quantum / FILM_DIVISOR;
    if super::drainage_film_settle_flag()
        && from.y == to.y
        && target > 0
        && source > moved
        && moved < quantum * 8 / 32
        && source < film
        && target + moved < film
    {
        super::FILM_QUIET.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // Remesh hysteresis: hidden volume accumulates per cell and flushes
        // one remesh after 1/8 cell, so a settled sheet still shows its level.
        let threshold = quantum;
        if from_changed && super::film_debt_due(from, moved, threshold) {
            changed(from, blocks, chunks);
        }
        if to_changed && super::film_debt_due(to, moved, threshold) {
            changed(to, blocks, chunks);
        }
        return moved;
    }
    if from_changed { changed(from, blocks, chunks); }
    if to_changed { changed(to, blocks, chunks); }
    moved
}

/// A generated river is a boundary reservoir. It tops up lower open water
/// beside or below it without losing its own stock, so a cut bank or a dug
/// channel draws a steady stream instead of nothing.
pub(super) fn river_feed(
    sources: &mut Residency,
    world: &mut World,
    p: IVec3,
    visited: &mut HashSet<IVec3, impl std::hash::BuildHasher>,
    blocks: &mut HashSet<IVec3>,
    chunks: &mut HashSet<IVec3>,
) -> usize {
    let quantum = world.environment.quantum();
    let volume = quantum * 8;
    let Some(source) = sources.water_amount(world, p).filter(|&amount| amount > 0) else {
        return 0;
    };
    let mut updates = 0;
    for (i, direction) in std::iter::once(IVec3::NEG_Y).chain(HORIZONTAL).enumerate() {
        let to = p + direction;
        if !allowed(world, to) {
            continue;
        }
        let Some((block, fill)) = sources.water_cell(world, to) else {
            continue;
        };
        if !matches!(block, B::Air | B::Water) || (fill > 0 && world.is_steady_surface_water(to)) {
            continue;
        }
        // Feed only cells a player opened. Generated air beside or below a
        // river is part of its steady presentation, not a breach.
        if fill == 0 && world.generated_air(to) {
            continue;
        }
        let room = world.environment.water_capacity_ul(to).saturating_sub(fill);
        // A fall passes half a cell each step; a breach passes half its head.
        let limit = if i == 0 { volume / 2 } else { source.saturating_sub(fill) / 2 };
        let moved = limit.min(room);
        if moved < quantum / 4 {
            continue;
        }
        let chunk = chunk_coord_from_world_block(to);
        if !admission(world, p, to)
            || !sources.request_environment(world, chunk, chunk)
            || !sources.prepare(world, &[to])
        {
            world.activity.wake(p);
            continue;
        }
        if !world.set_water_microlitres(to, fill + moved) {
            continue;
        }
        river_exchange(world, to, moved, true);
        world.activity.wake(to);
        visited.insert(to);
        changed(to, blocks, chunks);
        updates += 2;
    }
    if updates > 0 {
        world.activity.wake(p);
    }
    updates
}

/// Water that reaches a generated river joins it. The river neither rises
/// nor stores the inflow, so nothing piles up on or beside its surface.
fn river_absorb(
    sources: &mut Residency,
    world: &mut World,
    p: IVec3,
    amount: u64,
    blocks: &mut HashSet<IVec3>,
    chunks: &mut HashSet<IVec3>,
) -> bool {
    let old = world.water_microlitres(p);
    let amount = amount.min(old);
    if amount == 0 || !sources.prepare(world, &[p]) || !world.set_water_microlitres(p, old - amount) {
        return false;
    }
    river_exchange(world, p, amount, false);
    if amount == old {
        world.remove_water_velocity(p);
    }
    // `--drainage-film-settle`: a sub-film cell that stays wet and gives the
    // river under 1/32 cell is sub-visible; its remesh waits on the same
    // hidden-volume hysteresis (and periodic settle flush) as quiet transfers.
    let quantum = world.environment.quantum();
    if super::drainage_film_settle_flag()
        && amount < old
        && old < PUDDLE_FILM * quantum / FILM_DIVISOR
        && amount < quantum * 8 / 32
    {
        super::FILM_QUIET.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if super::film_debt_due(p, amount, quantum) {
            changed(p, blocks, chunks);
        }
        return true;
    }
    changed(p, blocks, chunks);
    true
}

// The river is outside the finite inventory; record what crosses its boundary.
fn river_exchange(world: &mut World, p: IVec3, amount: u64, added: bool) {
    let ledger = &mut world.environment.ledger;
    if added {
        ledger.edited_water_added_ul = ledger.edited_water_added_ul.saturating_add(amount);
    } else {
        ledger.edited_water_removed_ul = ledger.edited_water_removed_ul.saturating_add(amount);
    }
    #[cfg(feature = "multiplayer")]
    if world.network_host {
        world.network_changes.insert(p);
    }
    #[cfg(not(feature = "multiplayer"))]
    let _ = p;
}

pub(super) fn step(
    sources: &mut Residency,
    world: &mut World,
    p: IVec3,
    body: (Vec3, Vec3),
    visited: &mut HashSet<IVec3, impl std::hash::BuildHasher>,
    blocks: &mut HashSet<IVec3>,
    chunks: &mut HashSet<IVec3>,
) -> usize {
    let quantum = world.environment.quantum();
    let volume = quantum * 8;
    let down = p - IVec3::Y;
    let owner = chunk_coord_from_world_block(p);
    let Some((block, fill)) = sources.water_cell(world, down) else {
        sources.request_for(world, chunk_coord_from_world_block(down), owner);
        world.activity.wake(p);
        return 0;
    };
    let gravity = if matches!(block, B::Air | B::Water) && allowed(world, down) {
        let room = world.environment.water_capacity_ul(down).saturating_sub(fill);
        (room > 0 && (block == B::Air || !world.is_steady_surface_water(down)))
            .then_some((fill, room))
    } else {
        None
    };
    let mut source = sources.water_amount(world, p).unwrap_or(0);
    if block == B::Water && fill > 0 && allowed(world, down) && world.is_steady_surface_water(down) {
        // Resting on a river surface: join it.
        return if river_absorb(sources, world, p, source, blocks, chunks) { 2 } else { 0 };
    }
    if let Some((target, room)) = gravity {
        // A fed fall passes volume downstream without emptying its own row.
        // Otherwise adjacent rows can take turns emptying, leaving a chain
        // of detached blocks. Once the feed clears, send the remaining water
        // down on the next sweep. Solitary parcels always fall in full.
        let fed = sources.read(world, p + IVec3::Y).is_some_and(|(b, _)| b == B::Water);
        let discharge = if fed { source - source / 4 } else { source };
        let fallen = commit_transfer(sources, world, p, down, source, target, room, discharge, visited, blocks, chunks);
        if fallen == 0 {
            world.remove_water_velocity(p);
            return 0;
        }
        if fed && target > 0 && fallen >= quantum / 2
            && (world.activity.tick as u32 ^ p.x as u32 ^ (p.z as u32).rotate_left(1)) & 3 == 0
            && world.adventure.waterfall_spray_ready()
        {
            let scale = world.voxel_scale.meters();
            if p.as_vec3().distance_squared((body.0 + body.1) * 0.5) * scale * scale < 14.0 * 14.0 {
                // The adjacent surface must be exposed at the receiving row.
                // This excludes falling cells mid-shaft and submerged transfers.
                // Rotate above the low bits used to schedule each emission.
                let start = (world.activity.tick >> 2) as usize;
                for i in 0..4 {
                    let direction = HORIZONTAL[(start + i) & 3];
                    let side = p + direction;
                    if sources.read(world, side).is_some_and(|(b, _)| b == B::Air)
                        && let Some((B::Water, fill)) = sources.water_cell(world, side - IVec3::Y)
                        && fill >= quantum
                    {
                        let surface = down.as_vec3() + Vec3::new(0.5, crate::mesh::free_water_height(fill as f32 / volume as f32), 0.5)
                            + direction.as_vec3() * 0.52;
                        let strength = (fallen as f32 / volume as f32).sqrt();
                        world.adventure.waterfall_spray(surface * scale, direction.as_vec3(), strength, scale);
                        break;
                    }
                }
            }
        }
        // Forward only part of the packet so a fall cannot skip alternate rows.
        if fallen > 1 && move_water(
            sources, world, down, down - IVec3::Y, fallen / 2, visited, blocks, chunks,
        ) > 0 {
            return 4;
        }
        return 2;
    }
    let mut updates = 0;
    // An adjacent drop takes priority over levelling on the same floor.
    let mut room = [0u64; 4];
    let mut neighbors = [None; 4];
    let mut waiting = false;
    let mut river_sink = 0u64;
    for (i, direction) in HORIZONTAL.iter().enumerate() {
        let to = p + *direction;
        let Some((block, fill)) = sources.water_cell(world, to) else {
            sources.request_for(world, chunk_coord_from_world_block(to), owner);
            waiting = true;
            continue;
        };
        if !matches!(block, B::Air | B::Water) {
            continue;
        }
        if fill >= source || !allowed(world, to) {
            continue;
        }
        if fill > 0 && world.is_steady_surface_water(to) {
            // Standing higher than the river beside it: drain toward its level.
            river_sink = river_sink.max((source - fill) / 2);
            continue;
        }
        neighbors[i] = Some(fill);
        let below = to - IVec3::Y;
        let lower = sources.water_cell(world, below);
        if lower.is_none() && allowed(world, below) {
            sources.request_for(
                world,
                chunk_coord_from_world_block(below),
                owner,
            );
            waiting = true;
            continue;
        }
        if let Some((B::Air | B::Water, below_fill)) = lower
            && allowed(world, below)
            && (below_fill == 0 || !world.is_steady_surface_water(below))
        {
            room[i] = world.environment.water_capacity_ul(below).saturating_sub(below_fill);
        }
    }
    if waiting {
        world.activity.wake(p);
        return 0;
    }
    if river_sink >= quantum / 4 && river_absorb(sources, world, p, river_sink, blocks, chunks) {
        updates += 2;
        source -= river_sink.min(source);
        if source == 0 {
            return updates;
        }
        world.activity.wake(p);
    }
    let has_drop = room.iter().any(|&capacity| capacity > 0);
    if block == B::Water && has_drop && neighbors == [Some(0); 4] && room == [volume; 4]
        && sources.read(world, p + IVec3::Y).is_some_and(|(id, _)| id == B::Water)
        && sources.read(world, down - IVec3::Y).is_some_and(|(id, _)| matches!(id, B::Air | B::Water))
        && allowed(world, down) && !world.is_steady_surface_water(down)
    {
        // A full row in a suspended jet is still fluid support. Let it move
        // first and wake this row, rather than sending a pulse sideways into
        // empty air. At a bank or receiving pool the usual spread still runs.
        return 0;
    }
    let phase = (p.x as u32).wrapping_mul(73856093)
        ^ (p.z as u32).wrapping_mul(19349663)
        ^ world.activity.tick as u32;
    // A half-millimetre head difference can rest on level ground.
    let resting_head = (volume as f64 * 0.0005 / world.voxel_scale.meters() as f64) as u64;
    // Find the shared level of the source and all lower neighbours. Raising
    // each toward that level avoids giving the first edge an entire pair's
    // share and leaving a checkerboard that has to reverse on the next sweep.
    let mut level = source;
    if !has_drop && neighbors.iter().flatten().any(|&fill| source - fill > resting_head) {
        let shared = |neighbors: &[Option<u64>; 4]| {
            let mut fills = neighbors.map(|fill| fill.unwrap_or(source));
            fills.sort_unstable();
            let (mut level, mut sum) = (source, source);
            for (i, fill) in fills.into_iter().enumerate() {
                if level.saturating_sub(fill) <= resting_head {
                    break;
                }
                sum += fill;
                level = sum / (i as u64 + 2);
            }
            level
        };
        level = shared(&neighbors);
        // A puddle holds together on level ground. Without a floor on its
        // depth one cell of water kept thinning across thousands of dry
        // cells, each one a transfer, a wake and a remesh. Once the shared
        // level would fall under the film depth, stop wetting dry cells and
        // level only with water that is already there. Ledges still drain.
        if level < PUDDLE_FILM * quantum / FILM_DIVISOR && neighbors.contains(&Some(0)) {
            for fill in &mut neighbors {
                if *fill == Some(0) {
                    *fill = None;
                }
            }
            level = shared(&neighbors);
        }
    }
    // Set when the film settle held back a spread from this cell this sweep.
    let mut film_held = false;
    for offset in 0..4 {
        let i = (offset + phase as usize) % 4;
        if has_drop && room[i] == 0 {
            continue;
        }
        let to = p + HORIZONTAL[i];
        let Some(target) = neighbors[i] else {
            continue;
        };
        let head = source.saturating_sub(target);
        let limit = if has_drop {
            // Discharge over a lip instead of pooling beside it, but only what
            // can fall. Sending the whole head into a nearly full cell below
            // overshot, and a settled pool's surface swapped mass every tick.
            head.min(room[i] + head / 2)
        } else if head > resting_head {
            level.saturating_sub(target)
        } else {
            0
        };
        if limit == 0 {
            continue;
        }
        // `--drainage-film-settle`: two sub-film cells with under 1/32 cell of
        // head stay put on level ground, so a thin sheet stops waking neighbours.
        if !has_drop
            && super::drainage_film_settle_flag()
            && source < PUDDLE_FILM * quantum / FILM_DIVISOR
            && target < PUDDLE_FILM * quantum / FILM_DIVISOR
            && head < volume / 32
        {
            super::FILM_SETTLED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            film_held = true;
            continue;
        }
        let capacity = world.environment.water_capacity_ul(to).saturating_sub(target);
        if capacity == 0 {
            continue;
        }
        let moved = commit_transfer(sources, world, p, to, source, target, capacity, limit, visited, blocks, chunks);
        if moved == 0 {
            continue;
        }
        world.activity.water_stats.moved_ul += moved;
        updates += 2;
        source -= moved;
        // Start the drop immediately while leaving water on the lip. This
        // avoids waiting a sweep before the receiving column starts to fall.
        if has_drop && moved > 1 && move_water(
            sources, world, to, to - IVec3::Y, moved / 2, visited, blocks, chunks,
        ) > 0 {
            visited.insert(to);
            updates += 2;
        }
        if source == 0 {
            break;
        }
    }
    // `--drainage-film-settle`: a settled sub-film sheet has no head to push
    // through a submerged outlet, so it skips the bounded outlet search.
    // `volume` is a full cell; the sheet's own depth is what remains in `source`.
    let film_still = film_held && source < PUDDLE_FILM * quantum / FILM_DIVISOR;
    if film_still && updates == 0 {
        super::FILM_SETTLED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    // Retain the existing bounded hydrostatic connection for submerged outlets.
    if updates == 0
        && !film_still
        && source == volume
        && (world.activity.tick == 0
            || world.generator_version >= STILL_POOL_GATE
            || (world.activity.tick as usize)
                .wrapping_add(p.x as usize)
                .wrapping_add(p.z as usize)
                .is_multiple_of(8))
        && let Some((surface, outlet, head)) = pressure_outlet(sources, world, p, resting_head as i64)
    {
        // Pressure displaces water through the full cells. Withdraw from the
        // free surface so the bottom of the column cannot open a void.
        if move_water(sources, world, surface, outlet, (head / 2).min(volume / 2),
                visited, blocks, chunks) > 0
        {
            updates += 2;
        }
    }
    if world.activity.tick == 0 && world.activity.water_stats.stepped_cells == u32::MAX {
        world.activity.water_stats.reset();
    }
    world.activity.water_stats.stepped_cells = world.activity.water_stats.stepped_cells.saturating_add(1);
    if updates == 0 {
        world.activity.water_stats.settled_cells += 1;
        world.remove_water_velocity(p);
    }
    updates
}
