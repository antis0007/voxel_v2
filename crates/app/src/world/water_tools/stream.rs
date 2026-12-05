//! Short ballistic flights backed by a portable water buffer.
use super::{BlockId, CAPACITY_UL, Item, World, effects};
use crate::{player::Player, simulation::WorldSimulation};
use glam::{DVec3, IVec3, Vec3};
use std::collections::HashSet;

const INTERVAL: f32 = 1.0 / 18.0;
const MAX_FLIGHTS: usize = 24;
const MAX_LIFE: f32 = 1.15;
const SPEED: f32 = 15.0;

struct Flight {
    position: DVec3,
    velocity: Vec3,
    gravity: Vec3,
    age: f32,
    amount: u32,
    impact: Option<IVec3>,
}

#[derive(Default)]
pub(crate) struct Stream {
    flights: Vec<Flight>,
    source: Option<(usize, u32)>,
    delay: f32,
}

impl Stream {
    pub(crate) fn droplets(&self) -> impl Iterator<Item = (Vec3, Vec3)> + '_ {
        self.flights.iter().filter(|flight| flight.impact.is_none() && flight.age > 0.025)
            .map(|flight| (flight.position.as_vec3(), flight.velocity))
    }
}

pub(crate) fn available(world: &World, slot: usize) -> Option<u32> {
    let stack = world.inventory.hotbar.get(slot).copied().flatten()?;
    match stack.item {
        Item::Bucket(amount) if stack.count == 1 && amount <= CAPACITY_UL => Some(amount),
        _ => None,
    }
}

pub(crate) fn step_stream(
    world: &mut World, fluid: &mut WorldSimulation, player: &Player, held: Option<usize>, dt: f32,
    dirty_blocks: &mut HashSet<IVec3>, dirty_chunks: &mut HashSet<IVec3>,
) {
    if held.is_none() && world.water_stream.flights.is_empty() {
        world.water_stream.delay = 0.0;
        return;
    }
    let mut stream = std::mem::take(&mut world.water_stream);
    if world.adventure.is_dead() || stream.source.is_some_and(|(slot, balance)| {
        available(world, slot) != Some(balance) || held.is_some_and(|current| current != slot)
    }) {
        stream.flights.clear();
        stream.source = None;
        stream.delay = 0.0;
    }
    let scale = world.voxel_scale.meters();
    stream.delay = (stream.delay - dt).max(-INTERVAL);
    if let Some(slot) = held && let Some(balance) = available(world, slot)
        && stream.delay <= 0.0 && stream.flights.len() < MAX_FLIGHTS
        && !world.adventure.is_dead()
    {
        let reserved: u32 = stream.flights.iter().map(|flight| flight.amount).sum();
        let volume = engine_core::environment::cell_volume(world.voxel_scale);
        let exact = crate::world::environment::State::enabled(world.generator_version);
        let quantum = (volume / 8).max(1);
        let max_shot = if exact { (volume / 13).clamp(100_000, 12_000_000) } else { quantum };
        let mut amount = u64::from(balance.saturating_sub(reserved)).min(max_shot);
        if !exact { amount -= amount % quantum; }
        if amount > 0 {
            let up = player.up_dir();
            stream.source = Some((slot, balance));
            stream.delay += INTERVAL;
            stream.flights.push(Flight {
                position: player.precise_eye(world.voxel_scale) * f64::from(scale) - up.as_dvec3() * 0.11,
                velocity: player.forward_dir() * SPEED,
                gravity: -up * 9.81,
                age: 0.0,
                amount: amount as u32,
                impact: None,
            });
        }
    }
    if let Some((slot, mut balance)) = stream.source {
        let mut edit_attempts = 0;
        let mut changed = false;
        stream.flights.retain_mut(|flight| {
            flight.age += dt;
            if flight.age > MAX_LIFE { return false; }
            if flight.impact.is_none() {
                let delta = (flight.velocity + flight.gravity * (0.5 * dt)) * dt;
                flight.velocity += flight.gravity * dt;
                let origin = flight.position / f64::from(scale);
                let impact = crate::world::raycast_loaded_block_precise(
                    world, origin, delta, delta.length() / scale, |cell| {
                        let material = world.get(cell);
                        Some(if material.is_solid() || matches!(material, BlockId::Water | BlockId::Fire) {
                            BlockId::Stone
                        } else { BlockId::Air })
                    },
                );
                flight.impact = impact.map(|(hit, before)| {
                    if matches!(world.get(hit), BlockId::Water | BlockId::Fire) { hit } else { before }
                });
                if flight.impact.is_none() {
                    flight.position += delta.as_dvec3();
                    return true;
                }
            }
            let Some(cell) = flight.impact else { return true };
            if edit_attempts >= 2 { return true; }
            edit_attempts += 1;
            if !fluid.prepare_tool_edit(world, cell) { return true; }
            // Charge only committed water. Unloaded, saturated or protected
            // destinations leave the unspent volume in the original bucket.
            let mut packet = flight.amount;
            match effects::exchange_water_ul(world, cell, &mut packet, CAPACITY_UL, effects::WaterDirection::IntoWorld) {
                Ok(commit) => {
                    let delivered = commit.publish(world, dirty_blocks, dirty_chunks);
                    balance -= delivered as u32;
                    let direction = glam::Vec2::new(flight.velocity.x, flight.velocity.z).normalize_or_zero();
                    let packet = engine_core::environment::cell_volume(world.voxel_scale) as f32 / 8.0;
                    let current = world.water_velocity(cell) + direction * (0.52 * delivered as f32 / packet);
                    world.set_water_velocity(cell, current.clamp_length_max(2.0));
                    changed = true;
                    false
                }
                Err(effects::Failure::Deferred) => true,
                Err(_) => false,
            }
        });
        if changed {
            if let Some(stack) = world.inventory.hotbar[slot].as_mut() { stack.item = Item::Bucket(balance); }
            world.sync_from_inventory();
        }
        stream.source = (!stream.flights.is_empty()).then_some((slot, balance));
    }
    world.water_stream = stream;
}
