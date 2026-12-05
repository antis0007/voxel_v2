//! EMP tower (parity A06-06). Tuning lives in `assets/emp.ron`.
//! A tower in the EMP mode drains a bounded amount of stored energy from every
//! other powered machine in range each fixed tick and interrupts its cycle.
//! The drained energy is lost as heat in the field (not credited anywhere).
use super::Kind;
use crate::world::World;
use glam::IVec3;
use serde::Deserialize;

#[derive(Deserialize)]
struct Config {
    mode: u32,
    radius: i32,
    drain_per_tick: u32,
}

const EMP_RON: &str = include_str!("../../../../../assets/emp.ron");
static CONFIG: std::sync::LazyLock<Option<Config>> = std::sync::LazyLock::new(|| ron::from_str(EMP_RON).ok());

#[derive(Deserialize)]
struct Reagent {
    name: String,
    radius_bonus: i32,
    #[serde(default)]
    min_chemical: u32,
    #[serde(default)]
    drain_bonus: u32,
}

/// Extra drain per tick for a reagent (0 when unknown).
fn drain_bonus(reagent: Option<&str>) -> u32 {
    let (Some(w), Some(r)) = (WILL.as_ref(), reagent) else { return 0 };
    w.reagents.iter().find(|x| x.name == r).map_or(0, |x| x.drain_bonus)
}

/// Name of the reagent with the highest `min_chemical` the tank amount reaches (chemical > 0).
fn reagent_for(chemical: u32) -> Option<&'static str> {
    if chemical == 0 {
        return None;
    }
    let w = WILL.as_ref()?;
    w.reagents.iter().filter(|r| r.min_chemical > 0 && chemical >= r.min_chemical)
        .max_by_key(|r| r.min_chemical).map(|r| r.name.as_str())
        .or(Some("corrosive"))
}

#[derive(Deserialize)]
struct WillBounds {
    area_min: i32,
    area_max: i32,
    reagents: Vec<Reagent>,
}

const WILL_RON: &str = include_str!("../../../../../assets/demon_will.ron");
static WILL: std::sync::LazyLock<Option<WillBounds>> = std::sync::LazyLock::new(|| ron::from_str(WILL_RON).ok());

/// Emitter radius with an optional reagent bonus, clamped to the RON area bounds.
/// A missing or invalid bounds file leaves the radius unchanged.
pub(super) fn tuned_radius(base: i32, reagent: Option<&str>) -> i32 {
    let Some(w) = WILL.as_ref().filter(|w| w.area_min <= w.area_max) else { return base };
    let bonus = reagent
        .and_then(|r| w.reagents.iter().find(|x| x.name == r))
        .map_or(0, |x| x.radius_bonus);
    base.saturating_add(bonus).clamp(w.area_min, w.area_max)
}

/// Read-only probe: (tower found, tank chemical used, reagent, radius, drain_bonus, drain_per_tick).
/// `chemical` overrides the tank amount on a scratch value; the live tank is never written.
pub fn emp_probe(world: &World, cell: IVec3, chemical: Option<u32>) -> Option<(u32, Option<&'static str>, i32, u32, u32)> {
    let cfg = CONFIG.as_ref()?;
    let n = world.factory.nodes.get(&cell).filter(|n| n.kind == Kind::TransmissionTower)?;
    let chem = chemical.unwrap_or(n.chemical as u32);
    let r = if world.rules.systems.enabled("magic") { reagent_for(chem) } else { None };
    Some((chem, r, tuned_radius(cfg.radius, r), drain_bonus(r), cfg.drain_per_tick))
}

/// One fixed tick: returns total energy drained this tick.
pub(super) fn pulse(world: &mut World) -> u64 {
    apply(world, true)
}

/// Re-marks machines in range after the machine tick so a stunned cycle stays interrupted.
pub(super) fn mark(world: &mut World) {
    apply(world, false);
}

fn apply(world: &mut World, drain: bool) -> u64 {
    if !world.rules.systems.enabled("automation") {
        return 0;
    }
    let Some(cfg) = CONFIG.as_ref() else { return 0 };
    // A tower holding chemical in its tank applies the "corrosive" reagent bonus
    // when the magic system is on; otherwise the base radius is used.
    let magic = world.rules.systems.enabled("magic");
    let towers: Vec<(IVec3, i32, u32)> = world.factory.nodes.iter()
        .filter(|(_, n)| n.enabled && n.kind == Kind::TransmissionTower && n.mode == cfg.mode)
        .map(|(p, n)| {
            let r = if magic { reagent_for(n.chemical as u32) } else { None };
            (*p, tuned_radius(cfg.radius, r), drain_bonus(r))
        })
        .collect();
    if towers.is_empty() {
        return 0;
    }
    let mut drained = 0u64;
    let mut keys: Vec<IVec3> = world.factory.nodes.keys().copied().collect();
    keys.sort_by_key(|p| (p.x, p.y, p.z));
    for p in &keys {
        let Some(n) = world.factory.nodes.get_mut(p) else { continue };
        if n.kind == Kind::TransmissionTower || !n.kind.powered() {
            continue;
        }
        let mut extra: Option<u32> = None;
        for (t, radius, bonus) in &towers {
            let d = *p - *t;            if d.x.abs().max(d.y.abs()).max(d.z.abs()) <= *radius {
                extra = Some(extra.map_or(*bonus, |e| e.max(*bonus)));
            }
        }
        let Some(extra) = extra else { continue };
        let take = if drain { n.energy.min(cfg.drain_per_tick.saturating_add(extra)) } else { 0 };
        n.energy -= take;
        drained += u64::from(take);
        n.progress = 0;
        n.status = "Disrupted by a pulse";
    }
    drained
}
