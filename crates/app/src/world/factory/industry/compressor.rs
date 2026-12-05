//! Fuel-fired compressor: paid fuel energy becomes stored air, minus heat loss.
use super::{GAS_CAPACITY, Kind, Node};
use crate::world::{factory::power::COMBUSTION_FUELS, industry::{OXYGEN, config::CONFIG}};

pub const MODE: u32 = 6;

pub fn active(n: &Node) -> bool { n.kind == Kind::Generator && n.mode == MODE }

pub(in crate::world::factory) fn step(n: &mut Node) {
    n.flow = 0;
    if !n.enabled { n.status = "Paused"; return; }
    let c = &CONFIG.compressor;
    let fuel = if n.burn > 0 { Some((n.fuel_resource as usize, 0, n.burn)) }
        else { COMBUSTION_FUELS.iter().copied().find(|&(id, portion, _)| n.input[id] >= portion) };
    let Some((id, portion, credit)) = fuel else { n.status = "Needs Fuel"; return; };
    let per = c.compressed_mg_per_energy.max(1);
    let room = GAS_CAPACITY.saturating_sub(n.exhaust.iter().sum());
    let work = c.max_fuel_per_tick.min(credit).min(room / per);
    if work == 0 { n.status = "Exhaust Full"; return; }
    if n.burn == 0 { n.input[id] -= portion; }
    n.fuel_resource = id as u32;
    n.burn = credit - work;
    let lost = (u64::from(work) * u64::from(c.heat_loss_permille.min(1000)) / 1000) as u32;
    n.exhaust[OXYGEN] += (work - lost) * per;
    n.activity = 1.0;
    n.status = "Compressing";
    if c.vent_above_mg > 0 && n.exhaust[OXYGEN] > c.vent_above_mg {
        n.exhaust[OXYGEN] = c.vent_above_mg;
        n.status = "Venting";
    }
}
