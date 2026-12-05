//! Player requests applied by the local world or by the multiplayer host.
use crate::{
    player::Player,
    world::{self, BlockId, DayNightCycle, World, factory, inventory},
};
use anyhow::{Result, ensure};
use glam::{IVec2, IVec3};
use std::collections::HashSet;

#[derive(Clone)]
#[cfg_attr(feature = "multiplayer", derive(serde::Serialize, serde::Deserialize))]
pub enum Action {
    Factory(factory::Action),
    Chip(factory::chips::Action),
    Radio(world::orbital::radio::Action),
    Receiver(world::orbital::receiver::Action),
    RequestOrbital(IVec2, world::orbital::Channel),
    Study(world::progression::study::Lesson),
    StudyMaterials(world::progression::study::Lesson, bool),
    DropInventory(usize),
    InstallPackAugment,
    /// Destroys the stack on the cursor for a small mana refund.
    RecycleCursor,
}

/// Mana refunded per recycled item, and the most one stack can return.
pub const RECYCLE_MANA_PER_ITEM: f32 = 0.5;
pub const RECYCLE_MANA_CAP: f32 = 15.0;

#[derive(Default)]
pub struct Outcome {
    pub selected: Option<BlockId>,
    pub save: bool,
    pub accepted: bool,
}

impl Action {
    pub fn apply(
        self,
        w: &mut World,
        player: &Player,
        day: &DayNightCycle,
        hand_slot: usize,
        blocks: &mut HashSet<IVec3>,
        chunks: &mut HashSet<IVec3>,
    ) -> Result<Outcome> {
        let mut outcome = Outcome::default();
        let mut changed = Vec::new();
        match self {
            Self::Factory(action) => {
                ensure!(hand_slot < inventory::HOTBAR_SLOTS, "Invalid hand slot");
                if let Some(cell) = factory_cell(&action) {
                    let eye = player.eye(w.voxel_scale) * w.voxel_scale.meters();
                    ensure!(in_reach(w, eye, cell), "Machine out of reach");
                }
                let previous = std::mem::replace(&mut w.adventure.hand_slot, hand_slot);
                outcome.selected = factory::action(w, player.pos, action);
                w.adventure.hand_slot = previous;
                w.reconcile_legacy_to_inventory();
                w.sync_from_inventory();
            }
            Self::Chip(action) => {
                let eye = player.eye(w.voxel_scale) * w.voxel_scale.meters();
                ensure!(chip_cells(&action).iter().all(|c| in_reach(w, eye, *c)), "Machine out of reach");
                factory::chips::chip_action(w, player.pos, action)
            }
            Self::RequestOrbital(cell, channel) => {
                let message = world::orbital::radio::request(w, day, player, cell, channel);
                w.expedition.say(message);
                outcome.save = true;
            }
            Self::Study(lesson) => {
                outcome.accepted = world::progression::study::buy(w, player, lesson);
                outcome.save = outcome.accepted;
            }
            Self::StudyMaterials(lesson, research) => {
                outcome.accepted =
                    world::progression::study::buy_materials(w, player, lesson, research);
                outcome.save = outcome.accepted;
            }
            Self::DropInventory(slot) => outcome.accepted = drop_stack(w, player, slot)?,
            Self::RecycleCursor => {
                if let Some(stack) = w.inventory.cursor.take() {
                    let refund = (stack.count as f32 * RECYCLE_MANA_PER_ITEM).min(RECYCLE_MANA_CAP);
                    let max = w.adventure.max_mana();
                    w.adventure.mana = (w.adventure.mana + refund).min(max);
                    w.sync_from_inventory();
                    outcome.accepted = true;
                    outcome.save = true;
                }
            }
            Self::InstallPackAugment => {
                w.inventory.install_pack_augment()?;
                w.sync_from_inventory();
                w.expedition
                    .say(format!("Pack expanded to {} slots", w.inventory.pack.len()));
                outcome.save = true;
            }
            Self::Radio(action) => {
                changed = world::orbital::radio::action(w, day, player, action);
                outcome.save = true;
            }
            Self::Receiver(action) => {
                changed = world::orbital::receiver::action(w, day, player, action);
                outcome.save = true;
            }
        }
        for cell in changed {
            blocks.insert(cell);
            world::mark_chunk_and_neighbors_dirty(chunks, cell);
        }
        Ok(outcome)
    }
}

/// Largest reach any tool setting may request (metres), plus one cell of slack.
const MAX_REACH_M: f32 = 25.0;

fn in_reach(w: &World, eye_m: glam::Vec3, cell: IVec3) -> bool {
    reach_check(w.voxel_scale.meters(), eye_m, cell)
}

/// Read-only reach rule shared with the dev probe: (max metres, accepted).
pub fn reach_check(scale_m: f32, eye_m: glam::Vec3, cell: IVec3) -> bool {
    let centre = (cell.as_vec3() + glam::Vec3::splat(0.5)) * scale_m;
    eye_m.is_finite() && eye_m.distance(centre) <= MAX_REACH_M
}

pub const fn max_reach_m() -> f32 {
    MAX_REACH_M
}

fn factory_cell(action: &factory::Action) -> Option<IVec3> {
    use factory::Action as A;
    match action {
        A::SetTarget(c, _) | A::Load(c) | A::Collect(c) | A::BufferMove(c, ..)
        | A::ContainerClick(c, ..) | A::Toggle(c) | A::ToggleSide(c, _) | A::SetRecipe(c, _)
        | A::SetFilter(c, _) | A::UpgradeMachine(c) | A::Drain(c) | A::QuickStack(c)
        | A::SetFace(c, ..) | A::PackWaste(c) | A::VentGas(c) | A::GasOutlet(c, ..)
        | A::FillFuelCell(c) | A::RepairGas(c) | A::CleanPollution(c)
        | A::SetQuarryDirection(c, _) | A::SetPlacer(c, _) | A::FlushSediment(c)
        | A::InstallMithril(c) | A::BinSlot(c, _) | A::ConfigureQuarry(c, _)
        | A::Paint(c) | A::NetworkSlot(c, ..) | A::Autocraft(c, ..) | A::AutocraftCancel(c)
        | A::AutocraftCancelWaiting(c, _) => Some(*c),
        _ => None,
    }
}

fn chip_cells(action: &factory::chips::Action) -> Vec<IVec3> {
    use factory::chips::Action as A;
    match action {
        A::Install(c, _) | A::Remove(c) | A::Thresholds(c, ..) | A::Reset(c)
        | A::FeedOrder(c) | A::ClearOrder(c) => vec![*c],
        A::Manufacture { site, .. } | A::ResumeLot { site, .. } | A::SetOrder { site, .. } => vec![*site],
        A::MoveBatch { from, site } | A::MoveOrder { from, site } => vec![*from, *site],
        _ => Vec::new(),
    }
}

fn drop_stack(w: &mut World, player: &Player, slot: usize) -> Result<bool> {
    ensure!(slot < inventory::HOTBAR_SLOTS, "Invalid drop slot");
    ensure!(
        w.inventory.dropped.len() < 1024,
        "Retrieve some dropped stacks first"
    );
    let Some(stack) = w
        .inventory
        .cursor
        .take()
        .or_else(|| w.inventory.hotbar[slot].take())
    else {
        return Ok(false);
    };
    let scale = w.voxel_scale.meters();
    let origin = player.eye(w.voxel_scale) * scale;
    let toss = (player.forward_dir() + player.right_dir() * 0.45).normalize_or_zero();
    let mut pos = origin;
    for step in 1..=8 {
        let candidate = origin + toss * (step as f32 * 0.2);
        if !w.get((candidate / scale).floor().as_ivec3()).is_empty() {
            break;
        }
        pos = candidate;
    }
    if std::env::var_os("VOXEL_TOOL_REVIEW").is_some() {
        eprintln!(
            "[tool-review] dropped {:?} count={} at={pos:?}",
            stack.item, stack.count
        );
    }
    // Drops are conserved: ledger nets out the stack while it lies in the world.
    let (key, n) = (crate::world::item_ledger::item_key(&stack.item), stack.count as i32);
    let seq = w.item_ledger.seq;
    w.item_ledger.record(seq, 0, key, -n, crate::world::item_ledger::Reason::Drop);
    w.inventory
        .dropped
        .push(inventory::DroppedStack { pos, stack });
    w.inventory.pickup_cooldown = 0.6;
    w.sync_from_inventory();
    w.expedition.say("Stack dropped");
    Ok(true)
}
