//! Nuclear hazard ledger (owner X03): per-chunk exposure on a fixed cadence.
//! Integer only, no wall-clock. The first writer is stored waste (system
//! `radiation_decay`); while that system is off nothing steps and the map
//! stays empty. Saved beside the waste lots in `radiation_lots.ron`, outside
//! the save body; a world with no lot left keeps no file and reloads at zero.
use std::collections::BTreeMap;

/// Chunk column (x, z) in chunk coordinates.
pub type ChunkKey = (i32, i32);
/// Exposure a chunk can hold.
pub const EXPOSURE_CAP: u16 = 255;
/// Most chunks tracked at once; further new chunks are skipped until one clears.
pub const MAX_CHUNKS: usize = 4096;

#[derive(Default)]
pub struct NuclearLedger {
    pub exposure: BTreeMap<ChunkKey, u16>,
    pub tick: u64,
    /// Beams held by closed machine rings, keyed by the ring's lowest cell.
    /// Not saved: a reload starts every ring without a beam.
    pub beams: BTreeMap<[i32; 3], BeamState>,
}

/// One beam circling a closed ring of powered machines.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BeamState {
    pub energy: u32,
    pub laps: u32,
}

/// Beam ring numbers from the decay table; `period` 0 switches rings off.
#[derive(Clone, Copy, Debug, Default)]
pub struct BeamRule {
    pub period: u64,
    pub min_ring: u32,
    pub cost_per_lap: u32,
    pub laps_per_pass: u32,
    pub lap_cap: u32,
    pub energy_per_lap: u32,
}

/// Most ring machines read per pass, and most beams held at once.
pub const MAX_RING_CELLS: usize = 4096;
pub const MAX_BEAMS: usize = 64;

/// Closed rings among `cells`: components on one level where every cell
/// touches exactly two others (the four level sides), at least `min` long.
/// Each ring's cells come back in ascending order.
fn rings(cells: &BTreeMap<[i32; 3], u32>, min: u32) -> Vec<Vec<[i32; 3]>> {
    let sides = |c: [i32; 3]| {
        [[1, 0], [-1, 0], [0, 1], [0, -1]]
            .map(|d: [i32; 2]| [c[0].saturating_add(d[0]), c[1], c[2].saturating_add(d[1])])
    };
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for &start in cells.keys() {
        if !seen.insert(start) {
            continue;
        }
        let (mut ring, mut stack, mut closed) = (Vec::new(), vec![start], true);
        while let Some(c) = stack.pop() {
            ring.push(c);
            let near: Vec<_> = sides(c).into_iter().filter(|n| cells.contains_key(n)).collect();
            closed &= near.len() == 2;
            for n in near {
                if seen.insert(n) {
                    stack.push(n);
                }
            }
        }
        if closed && ring.len() >= min.max(4) as usize {
            ring.sort_unstable();
            out.push(ring);
        }
    }
    out
}

impl NuclearLedger {
    /// One beam pass over the ring machines in `cells` (cell to stored
    /// energy, at most `MAX_RING_CELLS` read). Every closed ring whose
    /// machines can all pay runs laps, capped per pass and in total; a ring
    /// that cannot pay or is broken loses its beam. Returns the energy each
    /// machine must give up. Runs every call; the caller keeps the cadence.
    pub fn beam_pass(&mut self, rule: &BeamRule, cells: &BTreeMap<[i32; 3], u32>) -> Vec<([i32; 3], u32)> {
        let mut drains = Vec::new();
        let mut live = BTreeMap::new();
        if cells.len() <= MAX_RING_CELLS {
            for ring in rings(cells, rule.min_ring) {
                let Some(&key) = ring.first() else { continue };
                if live.len() >= MAX_BEAMS {
                    break;
                }
                let floor = ring.iter().filter_map(|c| cells.get(c)).copied().min().unwrap_or(0);
                let len = u32::try_from(ring.len()).unwrap_or(u32::MAX);
                let held = self.beams.get(&key).copied().unwrap_or_default();
                let room = rule.lap_cap.saturating_sub(held.laps).min(rule.laps_per_pass);
                let (run, _) = super::field_emitter::beam_lap(floor, len, rule.cost_per_lap, room, floor > 0);
                // A full beam coasts unpaid while the ring stays powered.
                if run == 0 && (held.laps == 0 || held.laps < rule.lap_cap || floor == 0) {
                    continue;
                }
                let laps = held.laps.saturating_add(run);
                live.insert(key, BeamState { energy: laps.saturating_mul(rule.energy_per_lap), laps });
                if run > 0 {
                    let pay = run.saturating_mul(rule.cost_per_lap);
                    drains.extend(ring.into_iter().map(|c| (c, pay)));
                }
            }
        }
        self.beams = live;
        drains
    }

    pub fn beam_peak(&self) -> u32 {
        self.beams.values().map(|b| b.laps).max().unwrap_or(0)
    }

    /// One fixed step. Every `period` steps each `(chunk, amount)` is added to
    /// its chunk (capped), then every chunk decays by one and empty chunks are
    /// dropped. A `period` of 0 switches the ledger off and clears it.
    pub fn step(&mut self, period: u64, emitters: impl IntoIterator<Item = (ChunkKey, u32)>) {
        if period == 0 {
            self.exposure.clear();
            return;
        }
        self.tick = self.tick.saturating_add(1);
        if self.tick % period != 0 {
            return;
        }
        for (chunk, amount) in emitters {
            if amount == 0 || (!self.exposure.contains_key(&chunk) && self.exposure.len() >= MAX_CHUNKS) {
                continue;
            }
            let level = self.exposure.entry(chunk).or_insert(0);
            let add = u16::try_from(amount).unwrap_or(u16::MAX);
            *level = level.saturating_add(add).min(EXPOSURE_CAP);
        }
        self.exposure.retain(|_, level| {
            *level = level.saturating_sub(1);
            *level > 0
        });
    }

    pub fn at(&self, chunk: ChunkKey) -> u16 {
        self.exposure.get(&chunk).copied().unwrap_or(0)
    }

    /// True on the steps where a body standing in `chunk` takes exposure harm:
    /// every `period` steps while the chunk holds more than `above`. A
    /// `period` of 0 never harms.
    pub fn harms(&self, chunk: ChunkKey, above: u16, period: u64) -> bool {
        period != 0 && self.tick % period == 0 && self.at(chunk) > above
    }

    pub fn peak(&self) -> u16 {
        self.exposure.values().copied().max().unwrap_or(0)
    }
}
