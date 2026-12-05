//! Brazier ritual (parity L100). Tuning lives in `assets/ritual.ron`.
//! A transmission-tower node in the ritual mode burns one soul shard per period
//! to keep a ward over its area and converts a bounded craft input into output.
//! With the offering stocked, a period summons one creature instead of crafting.
use super::Kind;
use crate::world::World;
use glam::IVec3;
use serde::Deserialize;

#[derive(Deserialize)]
struct Config {
    mode: u32,
    shard_resource: usize,
    period_ticks: u32,
    ward_radius: i32,
    craft_in_resource: usize,
    craft_in_count: u32,
    craft_out_resource: usize,
    craft_out_count: u32,
    /// Offering resource that summons one creature per period (0 count disables).
    #[serde(default)]
    summon_resource: usize,
    #[serde(default)]
    summon_count: u32,
    #[serde(default)]
    summon_kind: u32,
}

const RITUAL_RON: &str = include_str!("../../../../../assets/ritual.ron");
static CONFIG: std::sync::LazyLock<Option<Config>> = std::sync::LazyLock::new(|| ron::from_str(RITUAL_RON).ok());

#[derive(Deserialize)]
struct Row {
    #[allow(dead_code)]
    id: String,
    ticks: u32,
    inputs: Vec<(usize, u32)>,
    mana: f32,
    output: (usize, u32),
    fail_loss_pct: u32,
}

#[derive(Deserialize)]
struct Infusions {
    mode: u32,
    rows: Vec<Row>,
}

static INFUSIONS: std::sync::LazyLock<Option<Infusions>> =
    std::sync::LazyLock::new(|| ron::from_str(include_str!("../../../../../assets/infusions.ron")).ok());

/// Atomic infusion: inputs, mana and output change only on the last tick.
fn step_infusion(world: &mut World) {
    if !world.rules.systems.enabled("rituals") {
        return;
    }
    let Some(cfg) = INFUSIONS.as_ref() else { return };
    let mut mana = world.adventure.mana;
    let mut keys: Vec<IVec3> = world.factory.nodes.keys().copied().collect();
    keys.sort_by_key(|k| (k.x, k.y, k.z));
    for k in keys {
        let Some(n) = world.factory.nodes.get_mut(&k) else { continue };
        if n.kind != Kind::TransmissionTower || n.mode != cfg.mode {
            continue;
        }
        let valid = |r: &&Row| {
            r.ticks > 0 && r.output.0 < n.output.len() && r.inputs.iter().all(|&(i, _)| i < n.input.len())
        };
        let Some(row) = cfg.rows.iter().filter(valid)
            .find(|r| r.inputs.iter().all(|&(i, c)| n.input[i] >= c)) else {
            n.status = "Needs reagents";
            n.progress = 0;
            continue;
        };
        if n.output[row.output.0].checked_add(row.output.1).is_none() {
            n.status = "Output full";
            continue;
        }
        if mana < row.mana {
            if n.progress > 0 && row.fail_loss_pct > 0 {
                // Backfire: an interrupted infusion forfeits a share of its reagents.
                for &(i, c) in &row.inputs {
                    n.input[i] -= (c * row.fail_loss_pct.min(100)).div_ceil(100).min(n.input[i]);
                }
                n.progress = 0;
            }
            n.status = "Needs mana";
            continue;
        }
        n.progress += 1;
        n.status = "Infusing";
        if n.progress >= row.ticks {
            for &(i, c) in &row.inputs {
                n.input[i] -= c;
            }
            mana -= row.mana;
            n.output[row.output.0] += row.output.1;
            n.progress = 0;
        }
    }
    world.adventure.mana = mana;
}

/// One fixed tick: lit braziers burn shards, craft, and set status.
pub(super) fn step(world: &mut World) {
    if !world.rules.systems.enabled("magic") {
        return;
    }
    step_infusion(world);
    let Some(cfg) = CONFIG.as_ref().filter(|c| c.period_ticks > 0) else { return };
    let mut summons: Vec<IVec3> = Vec::new();
    for (p, n) in world.factory.nodes.iter_mut() {
        if n.kind != Kind::TransmissionTower || n.mode != cfg.mode {
            continue;
        }
        if cfg.shard_resource >= n.input.len() || cfg.craft_in_resource >= n.input.len()
            || cfg.craft_out_resource >= n.output.len()
        {
            continue;
        }
        if n.input[cfg.shard_resource] == 0 && n.progress == 0 {
            n.status = "Needs a soul shard";
            continue;
        }
        n.progress += 1;
        if n.progress >= cfg.period_ticks {
            n.progress = 0;
            if n.input[cfg.shard_resource] > 0 {
                n.input[cfg.shard_resource] -= 1;
                if cfg.summon_count > 0 && cfg.summon_resource < n.input.len()
                    && n.input[cfg.summon_resource] >= cfg.summon_count
                {
                    n.input[cfg.summon_resource] -= cfg.summon_count;
                    summons.push(*p);
                } else if n.input[cfg.craft_in_resource] >= cfg.craft_in_count {
                    n.input[cfg.craft_in_resource] -= cfg.craft_in_count;
                    n.output[cfg.craft_out_resource] =
                        n.output[cfg.craft_out_resource].saturating_add(cfg.craft_out_count);
                }
            }
        }
        n.status = "Ward active";
    }
    // Ward: creatures inside a burning brazier's radius are repelled to its edge.
    let scale = world.voxel_scale.meters();
    let mut ward_cells: Vec<IVec3> = world.factory.nodes.iter()
        .filter(|(_, n)| n.kind == Kind::TransmissionTower && n.mode == cfg.mode && n.status == "Ward active")
        .map(|(p, _)| *p).collect();
    // Map iteration order is unspecified; push creatures from wards in position order.
    ward_cells.sort_by_key(|p| (p.x, p.y, p.z));
    let wards: Vec<glam::Vec3> = ward_cells.iter()
        .map(|p| (p.as_vec3() + glam::Vec3::new(0.5, 0.0, 0.5)) * scale).collect();
    let r = (cfg.ward_radius as f32 + 0.5) * scale;
    for e in world.adventure.enemies.iter_mut() {
        for c in &wards {
            let mut d = e.pos - *c;
            d.y = 0.0;
            if d.length_squared() < r * r {
                let dir = if d.length_squared() > 1e-6 { d.normalize() } else { glam::Vec3::X };
                e.pos.x = c.x + dir.x * r;
                e.pos.z = c.z + dir.z * r;
            }
        }
    }
    // Map iteration order is unspecified; summon in position order for determinism.
    summons.sort_by_key(|p| (p.x, p.y, p.z));
    for p in summons {
        let feet = (p.as_vec3() + glam::Vec3::new(0.5, 1.0, 0.5)) * world.voxel_scale.meters();
        let _ = crate::world::adventure::summon(world, cfg.summon_kind, feet);
    }
}

/// Brazier status from shards and progress; applied after the per-tick reset.
pub(super) fn apply_status(world: &mut World) {
    if !world.rules.systems.enabled("magic") {
        return;
    }
    let Some(cfg) = CONFIG.as_ref().filter(|c| c.period_ticks > 0) else { return };
    for n in world.factory.nodes.values_mut() {
        if n.kind != Kind::TransmissionTower || n.mode != cfg.mode || !n.enabled
            || cfg.shard_resource >= n.input.len()
        {
            continue;
        }
        n.status = if n.input[cfg.shard_resource] == 0 && n.progress == 0 { "Needs a soul shard" } else { "Ward active" };
    }
}

/// True when the mode is the brazier ritual mode.
pub fn is_ritual_mode(mode: u32) -> bool {
    CONFIG.as_ref().is_some_and(|c| c.mode == mode)
}

/// True when a lit brazier ward covers the position.
pub fn warded(world: &World, pos: IVec3) -> bool {
    let Some(cfg) = CONFIG.as_ref() else { return false };
    world.factory.nodes.iter().any(|(p, n)| {
        n.kind == Kind::TransmissionTower && n.mode == cfg.mode && n.status == "Ward active" && {
            let d = pos - *p;
            d.x.abs().max(d.y.abs()).max(d.z.abs()) <= cfg.ward_radius
        }
    })
}
