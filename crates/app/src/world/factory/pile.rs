//! Arcane pile: a Generator mode that burns arcane cores for four times coal's
//! power, and runs hot. Heat lives in `Node::progress`, coolant is the same
//! water the washers use, and an overheated pile melts down. Demand is the
//! control rod: a full power buffer stops fission, so an idle pile cools.
use super::{Kind, Node};

/// Resource index of arcane cores.
pub const FUEL: usize = 17;
pub const MAX_HEAT: u32 = 1000;
pub const WARN_HEAT: u32 = 750;
/// Fuel taken per fission portion, and energy that portion yields.
pub const PORTION: u32 = 8;
pub const CAPACITY: u32 = 1800;
/// Energy released per 0.25 s tick while running.
pub const RATE: u32 = 64;
const BUFFER: u32 = 2000;
/// Coolant drawn per tick (1/512 m³ units) and the heat it removes.
const COOLANT: u32 = 8;

/// Reflector weight of a neighbouring pile: coolant-filled ones moderate (2), dry ones 1.
pub fn reflector_weight(n: &Node) -> u32 {
    if n.water >= COOLANT { 2 } else { 1 }
}
const COOLANT_REMOVES: u32 = 11;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    NeedsFuel,
    Generating,
    Overheating,
    BufferFull,
    Meltdown,
    Held,
}

impl Outcome {
    pub fn status(self) -> &'static str {
        match self {
            Self::NeedsFuel => "Needs fuel",
            Self::Generating => "Generating",
            Self::Overheating => "Overheating",
            Self::BufferFull => "Buffer full",
            Self::Meltdown => "Meltdown",
            Self::Held => "Held by controller",
        }
    }
}

pub fn is_pile(n: &Node) -> bool {
    n.kind == Kind::Generator && n.mode == 1
}

/// Read-only reactor port values: heat and fuel and coolant as 0..=15 signal
/// levels, plus whether the core is hot with too little coolant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Readout {
    pub temperature: u8,
    pub fuel: u8,
    pub coolant: u8,
    pub coolant_lost: bool,
}

pub fn readout(n: &Node) -> Readout {
    let fuel_units = n.input[FUEL] + n.burn / (CAPACITY / PORTION).max(1);
    Readout {
        temperature: (n.progress.min(MAX_HEAT) * 15 / MAX_HEAT) as u8,
        fuel: (fuel_units.min(64) * 15 / 64) as u8,
        coolant: (n.water.min(COOLANT * 16) * 15 / (COOLANT * 16)) as u8,
        coolant_lost: n.progress > 0 && n.water < COOLANT,
    }
}

/// Steam output port level 0..=15 (gas buffer fill) for coolant export.
pub fn steam_port(n: &Node) -> u8 {
    let cap = super::industry::GAS_CAPACITY.max(1);
    (n.exhaust[crate::world::industry::STEAM].min(cap) as u64 * 15 / cap as u64) as u8
}

/// Power output port level 0..=15 (stored energy of a 2000 buffer).
pub fn power_port(n: &Node) -> u8 {
    (n.energy.min(2000) as u64 * 15 / 2000) as u8
}

/// Temperature port level 0..=15 (heat scaled to the meltdown threshold).
pub fn temperature_port(n: &Node) -> u8 {
    (n.progress.min(MAX_HEAT) as u64 * 15 / MAX_HEAT as u64) as u8
}

/// Cooling mode label: coolant export while coolant is flowing, else direct
/// generation only.
pub fn cooling_mode(n: &Node) -> &'static str {
    if n.water >= COOLANT {
        "Coolant export and direct power"
    } else if n.progress > 0 {
        "Coolant lost: direct power only"
    } else {
        "Direct power only"
    }
}

/// Coolant that carried heat away leaves as steam (mass-conserving up to the
/// gas buffer; the excess vents). Draws coolant and debits heat.
fn draw_coolant(n: &mut Node) {
    n.water -= COOLANT;
    n.progress = n.progress.saturating_sub(COOLANT_REMOVES);
    let steam = COOLANT * super::industry::WATER_UNIT_MG;
    let room = super::industry::GAS_CAPACITY.saturating_sub(n.exhaust.iter().sum());
    n.exhaust[crate::world::industry::STEAM] += steam.min(room);
}

/// Passive decay for any generator that is not actively fissioning.
pub fn cool_idle(n: &mut Node) {
    if n.kind == Kind::Generator {
        n.progress = n.progress.saturating_sub(if n.enabled { 1 } else { 2 });
    }
}

/// One tick with the rods held in by a controller: coolant still works and
/// the core cools as when demand is satisfied.
pub fn hold(n: &mut Node) -> Outcome {
    if n.water >= COOLANT && n.progress > 0 {
        draw_coolant(n);
    }
    n.progress = n.progress.saturating_sub(1);
    Outcome::Held
}

/// Neutron share (0..=256) the rods absorb at the pile's current buffer.
pub fn rod_insertion(n: &Node) -> u32 {
    let span = BUFFER - RATE - BUFFER / 2;
    (n.energy.saturating_sub(BUFFER / 2) * 256 / span).min(256)
}

/// Advance one 0.25 s tick for an enabled pile.
pub fn step(n: &mut Node) -> Outcome {
    step_adjacent(n, 0)
}

/// As `step`, with `adjacent` neighbouring piles reflecting neutrons: each
/// adds a quarter to the burn rate (and so the heat), up to four.
pub fn step_adjacent(n: &mut Node, adjacent: u32) -> Outcome {
    debug_assert!(is_pile(n));
    // Coolant in the core moderates reflected neutrons: they count 1.5x.
    let reflected = RATE * adjacent.min(4) / 4;
    // Without coolant they stay fast and the neighbours absorb a quarter.
    let reflected = if n.water >= COOLANT { reflected * 3 / 2 } else { reflected * 3 / 4 };
    let rate = RATE + reflected;
    // Rods slide in as the buffer fills past half: they absorb a growing
    // share of neutrons (0..=256 of 256) before the full-buffer stop.
    let inserted = rod_insertion(n);
    let rate = (rate * (256 - inserted) / 256).max(1);
    // Coolant works whether or not the pile is burning.
    if n.water >= COOLANT && n.progress > 0 {
        draw_coolant(n);
    }
    if n.energy > BUFFER - RATE {
        // Demand satisfied: control rods in, no fission.
        n.progress = n.progress.saturating_sub(1);
        return Outcome::BufferFull;
    }
    if n.burn == 0 && n.input[FUEL] >= PORTION {
        n.input[FUEL] -= PORTION;
        n.burn = CAPACITY;
    }
    let energy = n.burn.min(rate);
    n.burn -= energy;
    n.energy += energy;
    if energy == 0 {
        n.progress = n.progress.saturating_sub(1);
        return Outcome::NeedsFuel;
    }
    n.progress = (n.progress + energy / 8).min(MAX_HEAT);
    if breach_on_meltdown(n) {
        n.enabled = false;
        n.burn = 0;
        n.input[FUEL] = 0;
        // Steam-pressure breach: all remaining coolant flashes to steam
        // (up to the gas buffer; the excess vents).
        let steam = n.water * super::industry::WATER_UNIT_MG;
        let room = super::industry::GAS_CAPACITY.saturating_sub(n.exhaust.iter().sum());
        n.exhaust[crate::world::industry::STEAM] += steam.min(room);
        n.water = 0;
        // Core slumps: buffered energy is lost as heat; vessel stays at max heat.
        n.energy = 0;
        return Outcome::Meltdown;
    }
    if n.progress >= WARN_HEAT {
        Outcome::Overheating
    } else {
        Outcome::Generating
    }
}

/// Heat at which the vessel breaches.
const BREACH_HEAT: u32 = MAX_HEAT;

/// True when the pile has reached the heat that breaches its vessel.
pub fn breach_on_meltdown(n: &Node) -> bool {
    n.progress >= BREACH_HEAT
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breach_only_at_max_heat() {
        let mut n = Node::new(Kind::Generator);
        n.progress = MAX_HEAT;
        assert!(breach_on_meltdown(&n));
        n.progress = WARN_HEAT - 1;
        assert!(!breach_on_meltdown(&n));
    }

    fn pile() -> Node {
        let mut n = Node::new(Kind::Generator);
        n.mode = 1;
        n.input[FUEL] = 64;
        n
    }

    /// Drain the buffer the way a consumer would so fission keeps running.
    fn load(n: &mut Node) {
        n.energy = 0;
    }

    #[test]
    fn uncooled_pile_melts_down() {
        let mut n = pile();
        let mut ticks = 0;
        loop {
            load(&mut n);
            ticks += 1;
            if step(&mut n) == Outcome::Meltdown {
                break;
            }
            assert!(ticks < 400, "never melted down");
        }
        assert!(!n.enabled && n.burn == 0 && n.input[FUEL] == 0);
        assert!(ticks > 80, "melted too fast to react: {ticks}");
    }

    #[test]
    fn coolant_holds_the_pile_stable() {
        let mut n = pile();
        for _ in 0..600 {
            load(&mut n);
            n.input[FUEL] = 64;
            n.water = 4096;
            assert_ne!(step(&mut n), Outcome::Meltdown);
        }
        assert!(n.progress < WARN_HEAT, "heat {}", n.progress);
        assert!(n.water < 4096, "coolant was never drawn");
    }

    #[test]
    fn idle_pile_cools_without_demand() {
        let mut n = pile();
        n.progress = 800;
        n.energy = BUFFER;
        for _ in 0..100 {
            assert_eq!(step(&mut n), Outcome::BufferFull);
        }
        assert_eq!(n.progress, 700);
        assert_eq!(n.input[FUEL], 64, "no fuel burned while buffer is full");
    }

    #[test]
    fn pile_out_produces_coal() {
        let mut n = pile();
        load(&mut n);
        step(&mut n);
        // A coal generator yields 16 energy per tick.
        assert!(n.energy >= 4 * 16);
    }

    #[test]
    fn disabled_generator_cools_faster() {
        let mut n = pile();
        n.progress = 500;
        n.enabled = false;
        cool_idle(&mut n);
        assert_eq!(n.progress, 498);
    }

    #[test]
    fn hot_pile_survives_a_save_round_trip() {
        use super::super::Factory;
        let mut factory = Factory::default();
        let mut n = pile();
        n.progress = 640;
        n.burn = 900;
        n.energy = 1200;
        n.water = 4096;
        factory.nodes.insert(glam::IVec3::new(4, 8, 12), n);
        let mut bytes = Vec::new();
        factory.encode(&mut bytes);
        let mut words = bytes
            .chunks_exact(4)
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect::<Vec<_>>()
            .into_iter();
        let mut read = || words.next().ok_or_else(|| anyhow::anyhow!("short"));
        let back = Factory::decode(&mut read, 1, super::super::FACTORY_FORMAT).expect("pile must decode");
        let m = &back.nodes[&glam::IVec3::new(4, 8, 12)];
        assert_eq!(
            (m.mode, m.progress, m.burn, m.energy, m.water),
            (1, 640, 900, 1200, 4096)
        );
    }
}
