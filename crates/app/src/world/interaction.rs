//! Shared diegetic interaction prompt. Reliquaries and world mechanisms both
//! use this shape so the HUD has one prompt path and one visual language.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "multiplayer", derive(serde::Serialize, serde::Deserialize))]
pub struct Prompt {
    #[cfg_attr(feature="multiplayer", serde(deserialize_with="crate::multiplayer::text::string"))]

    pub title: crate::world::interaction::Text,
#[cfg_attr(feature="multiplayer", serde(deserialize_with="crate::multiplayer::text::string"))]
    pub action: crate::world::interaction::Text,
}

/// Owned wire decoding uses a bounded interner; source prompts remain static.
pub type Text = &'static str;

use super::{World, BlockId};
use crate::player::Player;
use glam::{IVec3, Vec3};
use std::collections::HashSet;

pub const REACH: f32 = 6.0;

/// Seat under the player's interaction ray, in precise world voxel coordinates.
pub(crate) fn seat_surface(world: &World, player: &Player) -> Option<glam::DVec3> {
    let eye = player.precise_eye(world.voxel_scale);
    let dir = player.forward_dir().normalize_or_zero();
    let reach = REACH / world.voxel_scale.meters();
    let (cell, _) = super::raycast_block_precise(world, eye, dir, reach)?;
    let block = world.get(cell);
    if engine_content::fittings::state(block).is_some()
        || super::factory::conduit_bounds(world, cell).is_some()
    {
        return None;
    }
    let base = cell.as_dvec3();
    let anchor = engine_content::shaped::seat_surface(block, (eye - base).as_vec3(), dir, reach)?;
    Some(base + anchor.as_dvec3())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target { Block(IVec3), HedronTap(IVec3), Mimic(IVec3, u32), Relic, Resident(u32), ConvoyDriver(u32), StrandedCargo, Traveller }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    None,
    Taken,
    Block(IVec3),
    Inventory(u32),
    ThresholdGuide,
    Trade(u32),
}

pub fn gameplay_enabled(focused: bool, grabbed: bool, menu: bool, text: bool) -> bool {
    focused && grabbed && !menu && !text
}

pub fn block_interactable(b: BlockId) -> bool {
    b == BlockId::Workbench || b == BlockId::Bed || b == BlockId::Smelter
        || super::factory::Kind::from_block(b).is_some()
        || super::containers::is_cache(b) || super::smeltery::interactive(b)
        || super::block_data::opens_page(b) || engine_content::fittings::state(b).is_some()
        || super::dungeon_quest::is_door(b) || b == BlockId::ExposureMeter
}

/// Only callers that support observation through a shield window opt in.
pub(super) fn through_shield_window(world: &World, player: &Player, reach_m: f32) -> Option<(IVec3, IVec3)> {
    super::raycast_loaded_block_precise(
        world, player.precise_eye(world.voxel_scale), player.forward_dir(),
        reach_m / world.voxel_scale.meters(),
        |p| Some(match world.get(p) {
            BlockId::WindowGlass => BlockId::Air,
            block => block,
        }),
    )
}

/// One camera query shared by the dedicated key and contextual secondary use.
/// First-hit blocks provide occlusion; free-standing objects additionally test sightlines.
pub fn target(world: &World, player: &Player) -> Option<Target> {
    let scale = world.voxel_scale.meters();
    let eye = player.eye(world.voxel_scale);
    let forward = player.forward_dir();
    let hit = super::raycast_block(world, eye, forward, REACH / scale);
    let mut candidates = Vec::with_capacity(3);
    if let Some((cell, front)) = hit.filter(|(p, _)| block_interactable(world.get(*p)) || super::mill::is_wheel(world, *p)) {
        // Distance to the entry face, rather than the voxel's corner or centre.
        let face = (cell.as_vec3() + front.as_vec3() + Vec3::ONE) * 0.5;
        candidates.push(((face - eye).dot(forward).max(0.0) * scale, Target::Block(cell)));
    } else if hit.is_some_and(|(cell, _)| world.get(cell) == BlockId::WindowGlass)
        && let Some((cell, front)) = through_shield_window(world, player, REACH)
        && world.factory.nodes.get(&super::factory::anchor(cell, super::factory::step(world)))
            .is_some_and(|node| node.kind == super::factory::Kind::Generator
                && node.mode == super::adventure::hedrons::TAP_MODE)
    {
        let face = (cell.as_vec3() + front.as_vec3() + Vec3::ONE) * 0.5;
        candidates.push(((face - eye).dot(forward).max(0.0) * scale, Target::HedronTap(cell)));
    }
    if let Some(distance) = world.adventure.focused_relic_distance(world, eye * scale, forward) {
        candidates.push((distance, Target::Relic));
    }
    let obstruction = hit.map_or(f32::INFINITY, |(cell, front)| {
        let face = (cell.as_vec3() + front.as_vec3() + Vec3::ONE) * 0.5;
        (face - eye).dot(forward) * scale
    });
    if let Some((distance, site, slot)) = super::adventure::encounters::focused_cache(world, eye * scale, forward, REACH)
        && distance < obstruction
    {
        candidates.push((distance, Target::Mimic(site, slot)));
    }
    if let Some((distance, traveller)) = super::travel::target_distance(world, eye * scale, forward) {
        let target = match traveller {
            super::adventure::wildlife::vehicle::Target::Villager(id) => Target::Resident(id),
            super::adventure::wildlife::vehicle::Target::Driver(id) => Target::ConvoyDriver(id),
            _ => Target::Traveller,
        };
        candidates.push((distance, target));
    }
    if let Some(distance) = super::farming::planet_freight::stranded_distance(world, eye * scale, forward, REACH) {
        candidates.push((distance, Target::StrandedCargo));
    }
    candidates.into_iter().min_by(|a,b| a.0.total_cmp(&b.0)).map(|(_, t)| t)
}

pub fn prompt(
    world: &World, player: &Player, slot: usize, clock: &super::DayNightCycle,
) -> Option<Prompt> {
    if let Some(prompt) = super::orbital::habitat::prompt(world, player) { return Some(prompt); }
    if let Some(prompt) = super::prospecting::prompt(world, player, slot) { return Some(prompt); }
    if let Some(prompt) = super::adventure::hedrons::prompt(world, player) { return Some(prompt); }
    let focused = target(world, player);
    if focused.is_none() && holding_exposure_meter(world, slot) {
        return Some(Prompt { title: BlockId::ExposureMeter.display_name(), action: "[Shift+F] Measure" });
    }
    if focused.is_none()
        && let Some(cell) = super::adventure::chronicle::bookcase(world, player)
        && super::adventure::chronicle::prompt(world, player).is_none()
    {
        // A displayed stack labels the shelf with its item, so a wall of shelves reads at a glance.
        let shown = super::block_data::shelf_stack(world, cell);
        let action = if shown.is_some() { "[Sneak+F] Take stack" } else { "[Sneak+F] Display stack" };
        let title = shown.map_or(BlockId::Bookcase.display_name(), |stack| stack.item.name());
        return Some(Prompt { title, action });
    }
    match focused? {
        Target::Block(cell) => {
            if super::mill::is_wheel(world, cell) {
                return Some(Prompt { title: "Spillway Mill", action: "[F] Read Mill Ledger" });
            }
            let b = world.get(cell);
            if b == BlockId::StorageCrate {
                use super::factory::{self, bin};
                let at = factory::anchor(cell, factory::step(world));
                if let Some(node) = world.factory.nodes.get(&at).filter(|n| bin::is_bin(n)) {
                    let action = if world.inventory.hotbar.get(slot).is_some_and(Option::is_some) {
                        "[Secondary] Deposit Stack"
                    } else {
                        "[Secondary] Take Stack"
                    };
                    return Some(Prompt { title: bin::name(node.upgrade), action });
                }
            }
            Some(Prompt { title: b.display_name(), action: if b.chest_tier().is_some() || super::containers::is_cache(b) {
                "[F] Open Chest"
            } else if matches!(b, BlockId::MechanicalButton | BlockId::MechanicalButtonOn) { "[F] Press" }
            else if b == BlockId::PressurePlateOn { "[F] Reset" }
            else if b == BlockId::PressurePlate { "Step to activate" }
            else if b == BlockId::ExposureMeter { "[F] Measure" }
            else if engine_content::fittings::state(b).is_some() { "[F] Toggle" }
            else if b == BlockId::ClaimStake && super::farming::base::enabled(world) {
                super::farming::base::stake_action(world, cell)
            }
            else if b == BlockId::Bed && super::spawn::bed_binds_spawn(world) { "[F] Set spawn" }
            else if b == BlockId::Bed {
                let feet = (cell.as_vec3() + Vec3::new(0.5, 1.0, 0.5)) * world.voxel_scale.meters();
                let local = crate::planet::local_time(world.world_type, feet.as_dvec3(), clock);
                if super::bed::is_night(local) {
                    "[F] Rest · Hold left mouse to pick up"
                } else {
                    "Rest available after sunset · Hold left mouse to pick up"
                }
            }
            else if let Some(action) = super::dungeon_quest::door_action(world, cell, player.pos) { action }
            else { "[F] Use" } })
        }
        Target::HedronTap(_) => Some(Prompt { title: "Hedron Tap", action: "[F] Open Controls" }),
        Target::Relic => Some(world.adventure.interaction_prompt().unwrap_or(Prompt { title: "Shrine", action: "[F] Activate Shrine" })),
        Target::Mimic(..) => Some(Prompt { title: "Chest", action: "[F] Open Chest" }),
        Target::Resident(id) => Some(Prompt { title: super::travel::trades::name(id), action: "[F] Talk" }),
        Target::ConvoyDriver(id) => Some(Prompt { title: super::farming::planet_freight::driver_name(id)?, action: "[F] Talk" }),
        Target::StrandedCargo => Some(Prompt { title: "Stranded Cargo", action: "[F] Recover Cargo" }),
        Target::Traveller => Some(Prompt { title: "Interact", action: "[F] Talk / Ride" }),
    }
}

pub(crate) fn plank_placement(
    world: &World, player: &Player, selected: BlockId, hit: Option<(IVec3, IVec3)>,
) -> Result<(IVec3, BlockId), Text> {
    let (support, destination) = hit.ok_or("Place blocked: aim at a solid face in reach")?;
    if !world.get(support).is_solid() {
        return Err("Place blocked: requires a solid face");
    }
    let block = engine_content::shaped::placed(selected, destination - support, player.look_axis())
        .ok_or("Place blocked: invalid face")?;
    if world.resident_block(destination).is_some_and(|old| !old.is_empty() && !old.is_liquid()) {
        return Err("Place blocked: destination occupied");
    }
    let (min, max) = player.bounds(world.voxel_scale);
    if crate::creative::placement_traps_body(block, destination, min, max)
        && crate::creative::pillar_lift(world, player, destination).is_none()
    {
        return Err("Place blocked: destination obstructed by player");
    }
    Ok((destination, block))
}

pub fn secondary_targets_world(world: &World, player: &Player) -> bool {
    matches!(target(world, player), Some(Target::Block(_) | Target::HedronTap(_) | Target::Mimic(..) | Target::Resident(_) | Target::ConvoyDriver(_) | Target::StrandedCargo | Target::Traveller))
}

fn holding_exposure_meter(world: &World, slot: usize) -> bool {
    world.inventory.hotbar.get(slot).and_then(|stack| stack.as_ref())
        .is_some_and(|stack| stack.item == super::inventory::Item::Block(BlockId::ExposureMeter))
}

fn measure_exposure(world: &mut World, at: Vec3) -> Effect {
    let pressure = super::adventure::hedrons::exposure(world, at);
    let state = if pressure >= super::adventure::hedrons::POISONING_THRESHOLD {
        "Hazardous"
    } else {
        "Safe"
    };
    world.expedition.say_for(format!("Exposure {pressure:.2} · {state}"), 4.0);
    Effect::Taken
}

/// Admission for the currently mounted actor, shared by world use and queued
/// machine commands. Multiplayer mounts the requesting actor before dispatch.
pub(crate) fn actor_can_interact(world: &World) -> bool {
    world.rules.mode.interacts() && world.adventure.health > 0.0
}

/// Dispatch exactly one world action. This API deliberately has no equipment-use callback.
pub fn activate(world: &mut World, player: &Player, slot: usize, sneak: bool,
    blocks: &mut HashSet<IVec3>, chunks: &mut HashSet<IVec3>) -> Effect {
    if !actor_can_interact(world) { return Effect::None; }
    if super::orbital::habitat::interact(world, player) { return Effect::Taken; }
    let scale = world.voxel_scale.meters();
    let eye = player.eye(world.voxel_scale) * scale;
    if sneak && holding_exposure_meter(world, slot) {
        return measure_exposure(world, eye);
    }
    if sneak && super::prospecting::inspect(world, player, slot) { return Effect::Taken; }
    if super::adventure::hedrons::inspect(world, player, sneak) { return Effect::Taken; }
    let forward = player.forward_dir();
    if sneak && let Some((cell, _)) = super::raycast_block(world, eye / scale, forward, REACH / scale)
        && world.get(cell).is_mirage()
    {
        let changed = super::mirage::reveal(world, cell);
        if !changed.is_empty() {
            for p in changed {
                blocks.insert(p);
                super::mark_chunk_and_neighbors_dirty(chunks, p);
            }
            world.adventure.spawn_voxel_burst((cell.as_vec3() + Vec3::splat(0.5)) * scale,
                [0.58, 0.37, 0.91], 18, 2.2, 0.035);
            return Effect::Taken;
        }
    }
    match target(world, player) {
        Some(Target::Block(cell)) => {
            if world.get(cell) == BlockId::ExposureMeter {
                let sensor = (cell.as_vec3() + Vec3::new(0.5, 1.0, 0.5)) * scale + Vec3::Y * 0.02;
                return measure_exposure(world, sensor);
            }
            if super::mill::is_wheel(world, cell) {
                let status = super::mill::command(world, player, "status");
                world.expedition.say_for(status, 9.0);
                return Effect::Taken;
            }
            if world.get(cell) == BlockId::ClaimStake && super::farming::base::enabled(world) {
                super::farming::base::use_stake(world, cell, sneak);
                return Effect::Taken;
            }
            if world.get(cell) == BlockId::Bed && super::spawn::bed_binds_spawn(world) {
                if super::spawn::bind_bed(world, player, cell) {
                    world.expedition.say("Spawn set");
                } else {
                    world.expedition.say("Bed obstructed");
                }
                return Effect::Taken;
            }
            if sneak && super::chests::toggle_carry(world, cell) { return Effect::Taken; }
            if sneak && let Some((_, front)) = super::raycast_block(world, eye / scale, forward, REACH / scale)
                && let Some((p, side)) = super::factory::sides::side_toward(world, cell, front) {
                super::factory::action(world, player.pos, super::factory::Action::ToggleSide(p, side));
                return Effect::Taken;
            }
            if super::fittings::interact(world, cell, player, blocks, chunks) { return Effect::Taken; }
            return Effect::Block(cell);
        }
        Some(Target::HedronTap(cell)) => return Effect::Block(cell),
        Some(Target::Relic) => {
            super::adventure::reliquaries::interact(world, player);
            return Effect::Taken;
        }
        Some(Target::Mimic(site, id)) => {
            super::adventure::encounters::open_cache(world, site, id, player.pos * scale);
            return Effect::Taken;
        }
        Some(Target::Resident(id)) => return Effect::Trade(id),
        Some(Target::ConvoyDriver(id)) => {
            super::farming::planet_freight::talk(world, id);
            return Effect::Taken;
        }
        Some(Target::StrandedCargo) => {
            super::farming::planet_freight::recover(world);
            return Effect::Taken;
        }
        Some(Target::Traveller) => {
            let target = super::travel::target_distance(world, eye, forward).map(|(_, t)| t);
            return match super::travel::interact_target(world, target) {
                super::travel::Use::OpenTrade(id) => Effect::Trade(id),
                _ => Effect::Taken,
            };
        }
        None => {}
    }
    if super::adventure::chronicle::interact(world, player) { return Effect::Taken; }
    if sneak && let Some(cell) = super::adventure::chronicle::bookcase(world, player) {
        super::block_data::use_shelf(world, cell, slot);
        return Effect::Taken;
    }
    if super::orbital::cargo::console_focused(world, player) || super::orbital::receiver::focused(world, player) {
        return Effect::Inventory(8);
    }
    if super::orbital::express::interact(world, player)
        || super::adventure::reliquaries::interact(world, player)
        || crate::manyfold::use_weight(world, player, true)
        || super::portals::gates::interact(world, player).is_some() { return Effect::Taken; }
    let outcome = super::undercrown::interact(world, player);
    if outcome.used {
        for cell in outcome.changed {
            blocks.insert(cell);
            super::mark_chunk_and_neighbors_dirty(chunks, cell);
        }
        if let Some(message) = outcome.message { world.expedition.say(message); }
        return Effect::Taken;
    }
    if super::progression::study::guide_focused(world, player) {
        super::progression::thresholds::Milestone::ReadGuide.record(&mut world.progression);
        world.expedition.say("Field guide · Inventory → Recipes → Portals");
        return Effect::ThresholdGuide;
    }
    if let Some((cell, _)) = super::raycast_block(world, eye / scale, forward, REACH / scale) {
        if super::environment::inspect::clear(world, cell)
            || super::environment::cultivation::compost(world, cell, slot) { return Effect::Taken; }
    }
    let near = player.pos * scale;
    let before = world.inventory.dropped.iter().find(|d| d.pos.distance(near) < 3.0).map(|d| (d.stack.item, d.stack.count));
    if world.inventory.retrieve_nearby(near) {
        if let Some((item, was)) = before {
            // Pickup moves the inserted part of a dropped stack back into the pack.
            let left = world.inventory.dropped.iter().find(|d| d.pos.distance(near) < 3.0 && d.stack.item == item).map_or(0, |d| d.stack.count.min(was));
            let taken = was - left;
            let (key, seq) = (super::item_ledger::item_key(&item), world.item_ledger.seq);
            if taken > 0 {
                world.item_ledger.record(seq, 0, key, taken as i32, super::item_ledger::Reason::Pickup);
            }
        }
        world.sync_from_inventory();
        return Effect::Taken;
    }
    Effect::None
}
