use super::*;
use std::collections::BTreeMap;

fn allows(n: &Node, gates: bool) -> bool {
    if n.ruptured || n.gas_vent {
        return true;
    }
    if !n.enabled {
        return false;
    }
    match n.kind {
        Kind::DustFilter => n.filter_credit > 0 && n.residue.iter().sum::<u32>() < WASTE_CAPACITY,
        Kind::WetScrubber if !processor(n) => {
            n.water > 0 && n.energy > 0 && n.residue.iter().sum::<u32>() < WASTE_CAPACITY
        }
        // Pressure gate: duct mode 1 passes gas only once it holds a minimum mass.
        Kind::ExhaustDuct if n.mode == 1 && gates => {
            n.exhaust.iter().sum::<u32>() >= PRESSURE_GATE_MIN
        }
        // Relief gate: duct mode 2 passes gas only while it holds under the ceiling.
        Kind::ExhaustDuct if n.mode == 2 && gates => {
            n.exhaust.iter().sum::<u32>() < PRESSURE_GATE_MAX
        }
        // Fuel-present gate: duct mode 9 passes gas only while it holds some fuel gas.
        Kind::ExhaustDuct if n.mode == 9 && gates => n.exhaust[FUEL] > 0,
        // Oxygen-present gate: duct mode 10 passes gas only while it holds some oxygen.
        Kind::ExhaustDuct if n.mode == 10 && gates => n.exhaust[OXYGEN] > 0,
        // Steam-present gate: duct mode 11 passes gas only while it holds some steam.
        Kind::ExhaustDuct if n.mode == 11 && gates => n.exhaust[STEAM] > 0,
        _ => true,
    }
}

const PRESSURE_GATE_MIN: u32 = 8;
const PRESSURE_GATE_MAX: u32 = 64;

fn accepts(kind: Kind, mode: u32, species: usize) -> bool {
    match kind {
        Kind::WetScrubber => mode == 0,
        Kind::GasTank => match mode {
            1 => species == FUEL,
            2 => species == OXYGEN,
            3 => species == STEAM,
            _ => true,
        },
        Kind::GasGenerator => species == if mode == 1 { STEAM } else { FUEL },
        // Species filter: duct modes 3..=5 pass only fuel, oxygen or steam.
        Kind::ExhaustDuct => match mode {
            3 => species == FUEL,
            4 => species == OXYGEN,
            5 => species == STEAM,
            6 => species != FUEL,
            7 => species != OXYGEN,
            8 => species != STEAM,
            _ => true,
        },
        _ => true,
    }
}

/// Read-only: which gas species an exhaust duct of `mode` passes (species filter) and whether
/// it passes with the given per-species mass (gate modes).
pub(crate) fn duct_probe(mode: u32, exhaust: [u32; SPECIES]) -> (Vec<bool>, bool) {
    let accepted = (0..SPECIES).map(|s| accepts(Kind::ExhaustDuct, mode, s)).collect();
    let mut n = Node::new(Kind::ExhaustDuct);
    n.mode = mode;
    n.exhaust = exhaust;
    (accepted, allows(&n, true))
}

fn selects(selection: u8, species: usize) -> bool {
    selection == 0 || usize::from(selection) == species + 1
}

struct Port {
    mass: [u32; SPECIES],
    open: bool,
    kind: Kind,
    closed: u32,
    mode: u32,
    vent: bool,
    outlet: u8,
    gas: u8,
    flow: u32,
}

pub fn route(world: &mut World, state: &mut State) {
    let gates = world.rules.systems.enabled("automation");
    let size = super::super::step(world);
    let mut energy_used = 0;
    let mut scrubbers: Vec<IVec3> = world
        .factory
        .nodes
        .iter()
        .filter(|(_, n)| matches!(n.kind, Kind::DustFilter | Kind::WetScrubber))
        .map(|(&p, _)| p)
        .collect();
    scrubbers.sort_by_key(|p| (p.x, p.y, p.z));
    for p in scrubbers {
        let Some(n) = world.factory.nodes.get_mut(&p) else { continue };
        let before = n.energy;
        capture(n);
        energy_used += before.saturating_sub(n.energy);
    }
    world.factory.stats.power(0, energy_used);
    let before: BTreeMap<_, _> = world
        .factory
        .nodes
        .iter()
        .filter(|(_, n)| super::super::ports::supports(n.kind, super::super::ports::Domain::Gas))
        .map(|(&p, n)| ((p.x, p.y, p.z), Port {
            mass: n.exhaust,
            open: allows(n, gates),
            kind: n.kind,
            closed: n.target,
            mode: n.mode,
            vent: n.gas_vent,
            outlet: if n.ruptured { 0 } else { n.gas_vent_side },
            gas: if n.ruptured { 0 } else { n.gas_vent_species },
            flow: port_flow(n),
        }))
        .collect();
    for (&(x, y, z), source) in &before {
        let p = IVec3::new(x, y, z);
        let Port { mass, open: enabled, kind, closed, vent, outlet: vent_side, gas, flow, .. } = *source;
        if !enabled || mass.iter().all(|&v| v == 0) {
            continue;
        }
        for (side, d) in DIRS.iter().enumerate() {
            let q = p + *d * size;
            let Some(other) = before.get(&(q.x, q.y, q.z)) else {
                continue;
            };
            if !component(other.kind) {
                continue;
            }
            if !other.open
                || (kind == Kind::ExhaustDuct && closed >> side & 1 != 0)
                || (other.kind == Kind::ExhaustDuct && other.closed >> (side ^ 1) & 1 != 0)
            {
                continue;
            }
            let target_room = world
                .factory
                .nodes
                .get(&q)
                .map_or(0, |n| gas_capacity(n).saturating_sub(n.exhaust.iter().sum()));
            let mut room = target_room.min(flow.max(other.flow));
            for i in 0..SPECIES {
                if !accepts(other.kind, other.mode, i) {
                    continue;
                }
                if selects(gas, i) && ((vent_side != 0 && usize::from(vent_side) != side + 1)
                    || (vent && vent_side == 0))
                {
                    continue;
                }
                let available = world.factory.nodes.get(&p).map_or(0, |n| n.exhaust[i]);
                let pressure = if component(kind) {
                    mass[i].saturating_sub(other.mass[i])
                } else {
                    mass[i]
                };
                let moved = available
                    .min(room)
                    .min(pressure.div_ceil(4));
                if moved == 0 {
                    continue;
                }
                if let Some(n) = world.factory.nodes.get_mut(&p) {
                    n.exhaust[i] -= moved;
                    n.activity = 1.0;
                }
                if let Some(n) = world.factory.nodes.get_mut(&q) {
                    n.exhaust[i] += moved;
                    n.activity = 1.0;
                }
                room -= moved;
            }
        }
    }
    // Newly received gas must reach an outlet before the next pressure snapshot.
    for (&(x, y, z), source) in &before {
        if !source.open {
            continue;
        }
        let p = IVec3::new(x, y, z);
        let Port { kind, vent, outlet: vent_side, gas, .. } = *source;
        let Some(n) = world.factory.nodes.get(&p) else {
            continue;
        };
        if n.exhaust.iter().all(|&mass| mass == 0) {
            continue;
        }
        let draining = n.gas_vent;
        let release = kind == Kind::Chimney || draining || (!component(kind) && !DIRS.iter().any(|d| {
            let q = p + *d * size;
            before.get(&(q.x, q.y, q.z)).is_some_and(|port| component(port.kind))
        }));
        if !release {
            continue;
        }
        let target = if n.ruptured {
            outlet(world, p)
        } else if vent_side != 0 {
            let side = usize::from(vent_side) - 1;
            let adjacent = p + DIRS[side] * size;
            if before.get(&(adjacent.x, adjacent.y, adjacent.z)).is_some_and(|port| component(port.kind)) {
                continue;
            }
            face_outlet(world, p, side)
        } else if kind == Kind::Chimney {
            let top = p + IVec3::new(size / 2, size, size / 2);
            (!world.get(top).is_solid()).then_some(top)
        } else {
            outlet(world, p)
        };
        let Some(target) = target else {
            if vent && let Some(n) = world.factory.nodes.get_mut(&p) {
                n.status = "Vent blocked";
            }
            continue;
        };
        let mut stock = n.exhaust;
        if !n.ruptured && draining {
            for (i, amount) in stock.iter_mut().enumerate() {
                if !selects(gas, i) {
                    *amount = 0;
                }
            }
        }
        if kind == Kind::Chimney && vent_side == 0 && !n.ruptured && world.rules.systems.enabled("automation") {
            // Draft grows with the flue stack height: each stacked chimney block below adds pull.
            let mut height = 1u32;
            while height < 16 && before.get(&(p.x, p.y - size * height as i32, p.z)).is_some_and(|port| port.kind == Kind::Chimney) {
                height += 1;
            }
            // Flue heat: a working furnace directly under the stack doubles the pull.
            let base = p.y - size * height as i32;
            let heat = world.factory.nodes.get(&IVec3::new(p.x, base, p.z)).map_or(0.0, |f| if f.kind == Kind::Furnace { (f.activity as f32).clamp(0.0, 1.0) } else { 0.0 });
            // Pull scales with flue heat up to double.
            let draft = ((8 * height) as f32 * (1.0 + heat)).round() as u32;
            let mut left = draft;
            for amount in stock.iter_mut() {
                *amount = (*amount).min(left);
                left -= *amount;
            }
        }
        if stock.iter().all(|&mass| mass == 0) {
            continue;
        }
        let released = stock;
        if industry::accept(world, state, target, &mut stock) {
            if let Some(n) = world.factory.nodes.get_mut(&p) {
                for (i, amount) in released.into_iter().enumerate() {
                    state.imported[i] += u64::from(amount);
                    n.exhaust[i] -= amount;
                }
                if component(kind) {
                    n.status = if n.ruptured { "Leaking" } else { "Venting" };
                }
            }
        }
    }
    // Intake fans remove local airborne stock into the same capture chamber.
    for &(x, y, z) in before.keys() {
        let p = IVec3::new(x, y, z);
        let Some(n) = world.factory.nodes.get(&p) else {
            continue;
        };
        if !matches!(n.kind, Kind::DustFilter | Kind::WetScrubber) || processor(n) || !allows(n, gates) {
            continue;
        }
        let Some(q) = outlet(world, p) else {
            continue;
        };
        let key = crate::world::industry::geometry::owner(world, state, q);
        let Some(m) = state.air.get_mut(&key) else {
            continue;
        };
        let Some(n) = world.factory.nodes.get_mut(&p) else {
            continue;
        };
        let mut room = GAS_CAPACITY.saturating_sub(n.exhaust.iter().sum());
        for i in 0..SPECIES {
            let amount = m[i].min(u64::from(room.min(256))) as u32;
            m[i] -= u64::from(amount);
            n.exhaust[i] += amount;
            state.withdrawn[i] += u64::from(amount);
            room -= amount;
        }
    }
}

#[cfg(test)]
mod tests;
