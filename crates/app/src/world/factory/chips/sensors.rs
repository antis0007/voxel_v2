//! What a controller reads on its machine: tanks or crates on the machine's
//! networks, or its own heat, and which tasks fit which machines.
use super::super::{Kind, Network, Node, extraction::WATER_CAPACITY};
use crate::fast_hash::FastMap;
use engine_chip::firmware::{Sensor, Task};
use glam::IVec3;

/// Switch `chip_channel_readout` (`VOXEL_CHIP_CHANNEL_READOUT=1`): the chip
/// panel shows each sensor's first source and sample age. Off by default.
pub fn chip_channel_readout() -> bool {
    crate::dev_switches::is("VOXEL_CHIP_CHANNEL_READOUT", "1")
}

/// First source, sample age in ticks, and whether the source is missing.
pub fn channel_readout(found: &[IVec3], last_seen: u64, tick: u64) -> (Option<IVec3>, u64, bool) {
    (found.first().copied(), tick.saturating_sub(last_seen), found.is_empty())
}

#[cfg(test)]
mod channel_readout_tests {
    use super::*;

    #[test]
    fn reads_source_and_age() {
        let (s, age, missing) = channel_readout(&[IVec3::new(1, 2, 3)], 4, 10);
        assert_eq!((s, age, missing), (Some(IVec3::new(1, 2, 3)), 6, false));
    }

    #[test]
    fn reports_missing() {
        assert_eq!(channel_readout(&[], 10, 4), (None, 0, true));
    }

    #[test]
    fn age_saturates_and_empty_reports_missing() {
        assert_eq!(channel_readout(&[IVec3::ZERO], u64::MAX, 0), (Some(IVec3::ZERO), 0, false));
        assert_eq!(channel_readout(&[], 0, u64::MAX), (None, u64::MAX, true));
    }
}

/// Whether a firmware task has sensors and an output on this machine.
pub fn fits(task: Task, node: &Node) -> bool {
    match task {
        Task::FillBand => node.kind == Kind::Pump,
        Task::StockBand => node.kind.processor(),
        Task::HeatGuard => super::super::pile::is_pile(node),
    }
}

/// Channel sources for a task, in position order: tanks on the machine's
/// fluid networks, crates on its item networks, or the machine itself.
pub(super) fn sensors(fluids: &[Network], items: &[Network], nodes: &FastMap<IVec3, Node>, p: IVec3, sensor: Sensor) -> Vec<IVec3> {
    let (networks, kind) = match sensor {
        Sensor::TankLevel => (fluids, Kind::Tank),
        Sensor::CrateLevel => (items, Kind::Storage),
        Sensor::CoreHeat => return vec![p],
    };
    let mut found: Vec<IVec3> = networks
        .iter()
        .filter(|n| n.ports.contains(&p))
        .flat_map(|n| n.ports.iter().copied())
        .filter(|q| *q != p && nodes.get(q).is_some_and(|n| n.kind == kind))
        .collect();
    found.sort_by_key(|q| (q.x, q.y, q.z));
    found.dedup();
    found
}

/// How a machine reacts to a shared signal level (0..=15). The threshold
/// comes from the caller's data, not from this module.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ControlMode {
    #[default]
    Ignore,
    RunWhenOn,
    RunWhenOff,
    RunAtOrAbove(u8),
}

impl ControlMode {
    /// Whether the machine may run this step. Pure: no clock, no state.
    pub fn allows(self, signal: u8) -> bool {
        match self {
            Self::Ignore => true,
            Self::RunWhenOn => signal > 0,
            Self::RunWhenOff => signal == 0,
            Self::RunAtOrAbove(t) => signal >= t,
        }
    }
}

/// Radar lock state: the held target and the last tick it was seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct RadarLock {
    pub target: Option<IVec3>,
    pub last_seen: u64,
}

/// What a lock reads as on a signal input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockState {
    Locked,
    Stale,
    Lost,
}

impl RadarLock {
    /// Deterministic pick: nearest by squared distance, ties by (x, y, z).
    pub fn pick(origin: IVec3, candidates: &[IVec3]) -> Option<IVec3> {
        candidates.iter().copied().min_by_key(|c| ((*c - origin).length_squared(), c.x, c.y, c.z))
    }
    /// One bounded service step. A visible held target refreshes; otherwise a
    /// new pick is made only when nothing is held. Limits come from data.
    pub fn update(&mut self, tick: u64, origin: IVec3, visible: &[IVec3], stale_after: u64, lost_after: u64) -> LockState {
        if let Some(t) = self.target {
            if visible.contains(&t) {
                self.last_seen = tick;
            }
        } else if let Some(t) = Self::pick(origin, visible) {
            self.target = Some(t);
            self.last_seen = tick;
        }
        let age = tick.saturating_sub(self.last_seen);
        if self.target.is_some() && age > lost_after {
            self.target = None;
        }
        match (self.target, age) {
            (None, _) => LockState::Lost,
            (Some(_), a) if a > stale_after => LockState::Stale,
            _ => LockState::Locked,
        }
    }
}

/// Per-target adaptation to visible pollution gas. Exposure above `adapted`
/// is felt; sustained exposure raises `adapted` toward it, decay lowers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ExposureAdaptation {
    pub adapted: u16,
}

impl ExposureAdaptation {
    /// One fixed step; returns the felt exposure (0 when fully adapted).
    pub fn step(&mut self, exposure: u16, gain: u16, decay: u16) -> u16 {
        let felt = exposure.saturating_sub(self.adapted);
        if exposure > self.adapted {
            self.adapted = (self.adapted + gain).min(exposure);
        } else {
            self.adapted = self.adapted.saturating_sub(decay);
        }
        felt
    }
}

impl RadarLock {
    /// Keep only candidates whose felt exposure is at or below `limit`.
    pub fn filter_exposed(candidates: &[(IVec3, u16)], adapted: u16, limit: u16) -> Vec<IVec3> {
        candidates.iter().filter(|(_, e)| e.saturating_sub(adapted) <= limit).map(|(p, _)| *p).collect()
    }
}

/// A channel reading in permille: tank water, the fullest crate
/// compartment, or pile heat.
pub(super) fn level(sensor: Sensor, n: &Node) -> u16 {
    let (v, max) = match sensor {
        Sensor::TankLevel => (n.water, super::super::extraction::water_capacity(n.kind, n.upgrade)),
        Sensor::CrateLevel => (n.input.iter().copied().max().unwrap_or(0), super::super::CAPACITY),
        Sensor::CoreHeat => (n.progress, super::super::pile::MAX_HEAT),
    };
    (u64::from(v.min(max)) * 1000 / u64::from(max.max(1))) as u16
}
