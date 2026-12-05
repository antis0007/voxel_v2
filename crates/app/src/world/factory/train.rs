//! Train schedule and station reservation state. Pure fixed-step logic: a train
//! visits stops in order, dwells a fixed number of ticks, and must hold a
//! reservation on a station before entering it. Not yet wired to a rail block.
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "multiplayer", derive(serde::Serialize, serde::Deserialize))]
pub struct Stop {
    pub station: u32,
    pub dwell_ticks: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "multiplayer", derive(serde::Serialize, serde::Deserialize))]
pub enum Phase {
    Travelling,
    Waiting,
    Dwelling(u32),
    /// Left the rail on collapsed track; stays put until `rerail`.
    Derailed,
}

#[derive(Clone, Debug)]
#[cfg_attr(feature = "multiplayer", derive(serde::Serialize, serde::Deserialize))]
pub struct Train {
    pub id: u32,
    pub schedule: Vec<Stop>,
    pub next: usize,
    pub phase: Phase,
}

/// Station id -> train id holding it.
#[derive(Clone, Debug, Default)]
#[cfg_attr(feature = "multiplayer", derive(serde::Serialize, serde::Deserialize))]
pub struct Reservations(pub BTreeMap<u32, u32>);

impl Reservations {
    pub fn try_hold(&mut self, station: u32, train: u32) -> bool {
        match self.0.get(&station) {
            Some(&t) => t == train,
            None => {
                self.0.insert(station, train);
                true
            }
        }
    }
    pub fn release(&mut self, station: u32, train: u32) {
        if self.0.get(&station) == Some(&train) {
            self.0.remove(&station);
        }
    }
}

impl Train {
    /// Repaired track: a derailed train resumes travelling.
    pub fn rerail(&mut self) {
        if self.phase == Phase::Derailed {
            self.phase = Phase::Travelling;
        }
    }
    /// The train reached its next stop's platform; request entry.
    pub fn arrive(&mut self) {
        if self.phase == Phase::Travelling && !self.schedule.is_empty() {
            self.phase = Phase::Waiting;
        }
    }

    /// Fixed step with world input: a collapsed rail halts a travelling train and
    /// releases any hold; a blocked station denies the reservation and ends a dwell
    /// early without cargo exchange.
    pub fn step_with_rails(
        &mut self,
        res: &mut Reservations,
        rail_collapsed: bool,
        station_blocked: bool,
    ) -> Option<u32> {
        let stop = self.schedule.get(self.next)?.clone();
        if rail_collapsed || station_blocked {
            match self.phase {
                Phase::Dwelling(_) => {
                    res.release(stop.station, self.id);
                    self.phase = Phase::Waiting;
                    return None;
                }
                Phase::Waiting => return None,
                Phase::Travelling if rail_collapsed => {
                    self.phase = Phase::Derailed;
                    return None;
                }
                Phase::Travelling | Phase::Derailed => {}
            }
        }
        self.step(res)
    }

    /// One fixed step. Returns the station where a dwell just finished
    /// (cargo exchange point) or None.
    pub fn step(&mut self, res: &mut Reservations) -> Option<u32> {
        let stop = self.schedule.get(self.next)?.clone();
        match self.phase {
            Phase::Travelling | Phase::Derailed => None,
            Phase::Waiting => {
                if res.try_hold(stop.station, self.id) {
                    self.phase = Phase::Dwelling(stop.dwell_ticks);
                }
                None
            }
            Phase::Dwelling(0) => {
                res.release(stop.station, self.id);
                self.next = (self.next + 1) % self.schedule.len();
                self.phase = Phase::Travelling;
                Some(stop.station)
            }
            Phase::Dwelling(n) => {
                self.phase = Phase::Dwelling(n - 1);
                None
            }
        }
    }
}
