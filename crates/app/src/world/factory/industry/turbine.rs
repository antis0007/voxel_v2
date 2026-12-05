//! Steam conversion retains exact liquid mass and paid energy.
use super::{Kind, Node, WATER_UNIT_MG, replace_bucket};
use crate::world::{factory::{extraction::WATER_CAPACITY, power::GENERATOR_BUFFER},
    industry::{STEAM, config::{CONFIG, TurbineLayout}}, inventory::SurvivalInventory, water_tools};

pub fn active(n: &Node) -> bool {
    n.kind == Kind::GasGenerator && n.mode == 1
}

/// Read-only snapshot of one node for the headless turbine_probe op.
pub fn probe(n: &Node) -> serde_json::Value {
    serde_json::json!({"kind": format!("{:?}", n.kind), "enabled": n.enabled, "status": n.status,
        "mode": n.mode, "upgrade": n.upgrade, "water": n.water,
        "separator_water_mg": n.separator_water_mg, "condensate_mg": condensate(n),
        "layouts": CONFIG.steam_turbine.layouts.len(), "active": active(n),
        "max_upgrade": n.kind.max_upgrade()})
}

/// Result of one fixed step at a given steam feed.
#[derive(Debug, PartialEq)]
pub struct LayoutStep { pub steam_mg: u32, pub energy: u32, pub rpm: u32, pub bypass: bool }

/// Pure per-tick model. Unloaded: no energy drawn, steam bypassed, rpm capped at the freewheel limit.
pub fn layout_step(l: &TurbineLayout, feed_mg: u32, loaded: bool) -> LayoutStep {
    if l.steam_mg_per_energy == 0 { return LayoutStep { steam_mg: 0, energy: 0, rpm: 0, bypass: false }; }
    let energy = l.max_energy_per_tick.min(feed_mg / l.steam_mg_per_energy);
    let raw = energy.saturating_mul(l.rpm_per_energy);
    if loaded {
        LayoutStep { steam_mg: energy * l.steam_mg_per_energy, energy, rpm: raw.min(l.freewheel_rpm), bypass: false }
    } else {
        LayoutStep { steam_mg: 0, energy: 0, rpm: raw.min(l.freewheel_rpm), bypass: raw > l.freewheel_rpm }
    }
}

pub fn condensate(n: &Node) -> u64 {
    u64::from(n.water) * u64::from(WATER_UNIT_MG) + u64::from(n.separator_water_mg)
}

fn store(n: &mut Node, mass: u64) {
    n.water = (mass / u64::from(WATER_UNIT_MG)) as u32;
    n.separator_water_mg = (mass % u64::from(WATER_UNIT_MG)) as u32;
}

pub(super) fn generate(n: &mut Node) {
    let t = &CONFIG.steam_turbine;
    // Upgrade 0 keeps the base turbine; upgrade N selects layouts[N - 1], so existing turbines are unchanged.
    let (per_energy, max_energy) = match (n.upgrade as usize).checked_sub(1).and_then(|i| t.layouts.get(i)) {
        Some(l) => (l.steam_mg_per_energy, l.max_energy_per_tick),
        None => (t.steam_mg_per_energy, t.max_energy_per_tick),
    };
    let max_energy = crate::world::factory::power::generator_output(max_energy);
    let mass = condensate(n);
    let capacity = u64::from(WATER_CAPACITY) * u64::from(WATER_UNIT_MG);
    let room = capacity.saturating_sub(mass) / u64::from(per_energy);
    let energy = max_energy.min(n.exhaust[STEAM] / per_energy)
        .min(GENERATOR_BUFFER.saturating_sub(n.energy)).min(room.min(u64::from(u32::MAX)) as u32);
    if energy == 0 {
        n.status = if n.energy >= GENERATOR_BUFFER { "Power Full" }
            else if room == 0 { "Condensate Full" } else { "No Steam" };
        return;
    }
    let used = energy * per_energy;
    n.exhaust[STEAM] -= used;
    store(n, mass + u64::from(used));
    n.energy += energy;
    n.flow = energy as i32;
    n.activity = 1.0;
    n.status = "Generating";
}

pub fn bottle(n: &mut Node, inventory: &mut SurvivalInventory) -> Result<(), &'static str> {
    let mass = condensate(n);
    if mass == 0 { return Ok(()); }
    let amount = mass.min(u64::from(water_tools::CAPACITY_UL)) as u32;
    if !replace_bucket(inventory, 0, amount) { return Err("Empty Bucket Required"); }
    store(n, mass - u64::from(amount));
    n.status = "Bottled";
    Ok(())
}

#[cfg(test)]
mod tests;
