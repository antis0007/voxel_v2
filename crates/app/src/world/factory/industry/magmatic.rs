//! Magmatic dynamo: one fuel portion per cycle pays out energy over a fixed
//! cycle, minus heat loss, and leaves slag in the exhaust. Off by default.
use super::{GAS_CAPACITY, Kind, Node};
use crate::world::{factory::power::{COMBUSTION_FUELS, GENERATOR_BUFFER}, industry::config::CONFIG};

pub const MODE: u32 = 64;

pub fn active(n: &Node) -> bool { CONFIG.magmatic.enabled && n.kind == Kind::Generator && n.mode == MODE }

pub(in crate::world::factory) fn step(n: &mut Node) {
    let m = &CONFIG.magmatic;
    n.flow = 0;
    if n.burn == 0 {
        let room = GAS_CAPACITY.saturating_sub(n.exhaust.iter().sum());
        if room < m.slag_mg_per_cycle { n.status = "Exhaust Full"; return; }
        let Some((id, portion, _)) = COMBUSTION_FUELS.iter().copied().find(|&(id, p, _)| n.input[id] >= p)
            else { n.status = "Needs Fuel"; return; };
        n.input[id] -= portion;
        n.burn = m.cycle_ticks.max(1);
        n.exhaust[0] += m.slag_mg_per_cycle;
    }
    let net = m.energy_per_cycle * 1000u32.saturating_sub(m.heat_loss_permille) / 1000;
    let want = m.max_energy_per_tick.min(net / m.cycle_ticks.max(1));
    let gain = want.min(GENERATOR_BUFFER.saturating_sub(n.energy));
    if gain == 0 && want > 0 { n.status = "Output Full"; return; }
    n.energy += gain;
    n.flow = gain as i32;
    n.burn -= 1;
    n.activity = 1.0;
    n.status = "Generating";
}
