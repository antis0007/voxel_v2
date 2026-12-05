//! A bounded fermentation request. The existing Cultivator target word is
//! zero for continuous operation, otherwise remaining delivery units plus one.
//!
//! A11-07 reference batch using the existing factory chain:
//! Start with a reusable culture, 0.50 fibre, a powered Cultivator with room
//! for its output, and a combustion Generator connected to a load. Route the
//! outputs to storage or transfer them before starting the next stage.
//!
//! 1. Run Cultivator mode 0 for one cycle. Feed 1 reusable culture and
//!    0.25 fibre and collect 2 biomass. Keep the culture for the next cycle.
//! 2. Run Cultivator mode 2 for one cycle. Feed 2 biomass and 0.25 fibre
//!    and collect 1 bio-ethanol (64 internal units). The recipe label lists
//!    no separate residue. Use direct mode selection for this one cycle.
//!    The bounded delivery request is four cycles, or 256 internal units.
//! 3. Collect the ethanol into inventory. Connect a Generator in Combustion
//!    mode by cable to a load and provide a clear exhaust route. Load the
//!    ethanol, with no other fuel in the Generator, and enable it. Expect
//!    Generating and up to 16 kW supplied to the connected load.
//!    The recipe and the Generator both use resource 21. One ethanol pays
//!    for four 16-unit fuel portions, each yielding 600 burn units. Work
//!    adds gas exhaust at the ethanol rates and creates no solid residue.
//!
//! `recipes::process` dispatches the machine recipe. Factory persistence
//! owns the saved delivery target. For a bounded order, queued ethanol is
//! tracked in machine output and transit, and the target falls when storage
//! accepts delivery. The order view exposes Paused, In Transit, and
//! Check Pipe / Storage when applicable.
//!
//! Mode 0 uses 32 processing steps at 8 energy units per step (256 total).
//! Mode 2 uses 40 steps at 6 energy units per step (240 total). A full
//! machine output buffer or insufficient buffered power pauses progress with
//! inputs still in place. Work already spent stays charged. Completion debits
//! the recipe inputs and credits the machine output together, then clears
//! progress. Mode 0 keeps the culture. Mode 2 declares no separate residue.
//! Save/load preserves the recipe, progress, energy, and machine buffers.
//! Completed product stays in machine output until collected or routed. Pipe
//! launch reserves destination space, and saves settle shipments into that
//! space. A live delivery that can no longer fit queues the remainder for
//! refund. Generator starvation shows Needs fuel once paid burn is empty
//! and less than one portion is available. Exhaust blocked and Buffer full
//! stop generation without debiting more fuel or spending paid burn.
//! Disabling the Generator stops generation and power delivery. Buffered
//! fuel and remaining paid burn stay in the machine. Collect returns buffered
//! fuel as inventory space permits, and restarting resumes remaining burn
//! when power buffer and exhaust room allow. Unlocks and player observations
//! still need verification.
//!
//! The existing plot harvest checks room for the primary yield, replaces the
//! crop cell, removes the tracked plot, then credits inventory. The reference
//! machine batch does not specify a plot, substrate, growing conditions, or
//! harvest waste. A bog-earth harvest and heated still contract, or explicit
//! acceptance of this machine substitute, is required for A11-07 acceptance.
use super::{ETHANOL, Factory, Kind, Node, World, near, transit};
use glam::{IVec3, Vec3};

pub const MODE: u32 = 2;
pub const BATCH: u32 = 4;
pub(super) const MAX_TARGET: u32 = BATCH * 64 + 1;
pub const REQUEST: u32 = MAX_TARGET;

pub(super) fn valid_request(target: u32) -> bool {
    target == REQUEST
}

pub(super) fn is_batch(node: &Node) -> bool {
    node.kind == Kind::Cultivator && (1..=MAX_TARGET).contains(&node.target)
}

pub(super) fn after_delivery(target: u32, amount: u32) -> u32 {
    target.saturating_sub(amount).max(1)
}

pub(super) fn in_flight(packets: &[transit::Packet], source: IVec3) -> u32 {
    packets
        .iter()
        .filter(|p| p.src == source && p.item == ETHANOL)
        .map(|p| p.amount)
        .sum()
}

pub(super) fn saved_target(factory: &Factory, pos: IVec3, node: &Node) -> u32 {
    if !is_batch(node) || node.target <= 1 {
        return node.target;
    }
    let arriving = factory
        .packets
        .iter()
        .filter(|p| {
            p.src == pos
                && p.item == ETHANOL
                && factory
                    .nodes
                    .get(&p.dst)
                    .is_some_and(|dst| dst.kind == Kind::Storage)
        })
        .map(|p| p.amount)
        .sum();
    after_delivery(node.target, arriving)
}

#[derive(Clone)]
pub struct View {
    pub pos: IVec3,
    pub target: u32,
    pub stock: [u32; 2],
    pub batches_needed: u32,
    pub status: &'static str,
    pub ready: bool,
}

pub(super) fn view(world: &World, player: Vec3) -> Option<View> {
    let factory = &world.factory;
    let (&pos, node) = factory
        .nodes
        .iter()
        .filter(|(p, n)| n.kind == Kind::Cultivator && near(world, **p, player)
            && super::stock_order::read(n.kind, n.mode, n.target).is_none())
        .min_by(|(a, _), (b, _)| {
            a.as_vec3()
                .distance_squared(player)
                .total_cmp(&b.as_vec3().distance_squared(player))
                .then_with(|| (a.x, a.y, a.z).cmp(&(b.x, b.y, b.z)))
        })?;
    let transit = in_flight(&factory.packets, pos);
    let status = if node.target == 1 {
        "Delivered"
    } else if !node.enabled {
        "Paused"
    } else if node.target > 1 && transit > 0 {
        "In Transit"
    } else if node.target > 1 && node.output[ETHANOL] > 0 {
        "Check Pipe / Storage"
    } else {
        node.status
    };
    Some(View {
        pos,
        target: node.target,
        status,
        stock: [node.input[13], node.input[4]],
        batches_needed: if node.target > 1 {
            (node.target - 1)
                .saturating_sub(node.output[ETHANOL].saturating_add(transit))
                .div_ceil(64)
        } else {
            BATCH
        },
        ready: node.target <= 1
            && node.recipe.is_none()
            && node.progress == 0
            && node.output[ETHANOL] == 0
            && transit == 0,
    })
}
