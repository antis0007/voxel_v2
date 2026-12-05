//! Durable sparse cellular activity. Sleeping chunks allocate no work masks.
use super::{CHUNK_SIZE, ChunkData, chunk_coord_from_world_block};
use anyhow::{Result, ensure};
use glam::IVec3;
use std::{
    collections::VecDeque,
    sync::Arc,
};

pub const MAX_ACTIVE_CHUNKS: usize = 4096;
pub const WORDS: usize = 512;
// Cells whose rules can depend on an edit: face neighbours and grains one
// level above a diagonal landing cell. Admission and wakeup use the same set.
pub(crate) const WAKE_NEIGHBORS: [IVec3; 10] = [
    IVec3::X,
    IVec3::NEG_X,
    IVec3::Y,
    IVec3::NEG_Y,
    IVec3::Z,
    IVec3::NEG_Z,
    IVec3::new(1, 1, 0),
    IVec3::new(-1, 1, 0),
    IVec3::new(0, 1, 1),
    IVec3::new(0, 1, -1),
];
const MAX_DEFERRED_REGIONS: usize = 8192;
const MAX_COARSE_REGIONS: usize = 65536;
#[derive(Clone, Copy)]
struct Sweep {
    min: IVec3,
    max: IVec3,
    cursor: IVec3,
}
pub type Mask = [u64; WORDS];
pub struct Batch {
    cells: [IVec3; 256],
    len: usize,
}
impl Batch {
    fn new() -> Self {
        Self {
            cells: [IVec3::ZERO; 256],
            len: 0,
        }
    }
    fn push(&mut self, p: IVec3) {
        self.cells[self.len] = p;
        self.len += 1;
    }
}
impl std::ops::Deref for Batch {
    type Target = [IVec3];
    fn deref(&self) -> &[IVec3] {
        &self.cells[..self.len]
    }
}
struct Work {
    bits: Arc<Mask>,
    cursor: usize,
    count: usize,
    /// Bits woken while a snapshot pins `bits`; folded in before any other access.
    late: Vec<usize>,
    /// Hint: bit w is set whenever `bits[w]` may be non-zero (cleared lazily by `take`).
    occ: [u64; WORDS / 64],
}
fn next_occ(occ: &[u64; WORDS / 64], from: usize) -> Option<usize> {
    if from >= WORDS {
        return None;
    }
    let mut g = from / 64;
    let mut m = occ[g] & (u64::MAX << (from % 64));
    loop {
        if m != 0 {
            return Some(g * 64 + m.trailing_zeros() as usize);
        }
        g += 1;
        if g >= WORDS / 64 {
            return None;
        }
        m = occ[g];
    }
}
impl Work {
    fn fold_late(&mut self) {
        if self.late.is_empty() {
            return;
        }
        let bits = Arc::make_mut(&mut self.bits);
        for i in self.late.drain(..) {
            bits[i / 64] |= 1u64 << (i % 64);
            self.occ[i / 64 / 64] |= 1u64 << ((i / 64) % 64);
        }
    }
}
/// Cumulative water-step counters; diff between ticks to get per-tick values.
#[derive(Default, Clone, Copy)]
pub struct WaterTickStats {
    pub moved_ul: u64,
    pub stepped_cells: u32,
    pub settled_cells: u32,
}
impl WaterTickStats {
    /// Zero the counters (world reset), so a diff never spans two worlds.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}
#[derive(Default)]
pub struct Activity {
    pub water_stats: WaterTickStats,
    work: crate::fast_hash::FastMap<IVec3, Work>,
    fair: VecDeque<IVec3>,
    pending: usize,
    deferred: crate::fast_hash::FastMap<IVec3, [u64; 8]>,
    sweep: Option<Sweep>,
    /// Overflow tier: super-region (8^3 regions) -> region bits.
    coarse: crate::fast_hash::FastMap<IVec3, [u64; 8]>,
    pub tick: u64,
    /// Full admission coalesces external edits into a durable rescan request.
    pub recovery: bool,
    pub recovery_generation: u64,
    /// Chunk -> `tick` at which it left residency (far-water catch-up).
    slept: crate::fast_hash::FastMap<IVec3, u64>,
    /// Session-only `activity_sleep_stamps` switch (off by default, never saved): stamp a
    /// chunk with the fixed-step `tick` when its activity bits clear, read the gap on wake.
    pub sleep_stamps: bool,
    pub sleep: SleepCounters,
    /// Session-only stamp cap for checks (0 = `MAX_SLEPT`; never above it, never saved),
    /// so a small scenario can reach the eviction path.
    pub stamp_cap: usize,
    /// `(sleep_stamps, stamp_cap)` saved while the low-power preset owns the stamps (session-only).
    low_power_prior: Option<(bool, usize)>,
}
/// Most chunks with a sleep stamp; a full map evicts the oldest stamp.
pub const MAX_SLEPT: usize = 65_536;
/// Integer totals of the sleep stamps (fixed-step ticks only).
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct SleepCounters {
    pub cells_slept: u64,
    pub cells_woken: u64,
    pub wake_gap_ticks_max: u64,
    /// Tick of the most recent sleep stamp (any chunk).
    pub last_sleep_tick: u64,
    /// Tick, gap and latest prior sleep stamp tick of the most recent wake, so a
    /// scenario can check the gap equals the ticks between that sleep and the wake.
    pub last_wake_tick: u64,
    pub last_wake_gap: u64,
    pub last_wake_after_sleep: u64,
    /// Stamps dropped because the map was at `MAX_SLEPT` (oldest first).
    pub stamps_evicted: u64,
}
pub struct Snapshot {
    masks: Vec<(IVec3, Arc<Mask>, usize)>,
    tick: u64,
    recovery: bool,
    deferred: Vec<(IVec3, [u64; 8])>,
    sweep: Option<Sweep>,
}
impl Activity {
    /// Stamp `c` as idle since `tick`. At `MAX_SLEPT` the oldest stamp (lowest tick,
    /// then lowest coordinate, so the choice never depends on hash order) is evicted.
    pub fn mark_slept(&mut self, c: IVec3, tick: u64) {
        let cap = if self.stamp_cap == 0 { MAX_SLEPT } else { self.stamp_cap.min(MAX_SLEPT) };
        if !self.slept.contains_key(&c) && self.slept.len() >= cap {
            let oldest = self.slept.iter().map(|(&k, &t)| (t, k.x, k.y, k.z)).min();
            if let Some((_, x, y, z)) = oldest {
                self.slept.remove(&IVec3::new(x, y, z));
                self.sleep.stamps_evicted += 1;
            }
        }
        self.slept.insert(c, tick);
    }
    /// The tick the chunk went idle, removing the stamp.
    pub fn take_slept(&mut self, c: IVec3) -> Option<u64> {
        self.slept.remove(&c)
    }
    /// Switch `activity_sleep_stamps`. Turning it off drops every stamp so a later
    /// re-enable never reports a gap that spans the time it was off; turning it on
    /// from off starts the counters from zero.
    pub fn set_sleep_stamps(&mut self, on: bool) {
        if on && !self.sleep_stamps {
            self.sleep = SleepCounters::default();
        }
        if !on {
            self.slept.clear();
        }
        self.sleep_stamps = on;
    }
    /// Follow the low-power preset: on turns sleep stamps on with the default cap
    /// (`MAX_SLEPT`), off restores the earlier stamp setting. Idempotent per state.
    pub fn sync_low_power(&mut self, on: bool) {
        match (on, self.low_power_prior) {
            (true, None) => {
                self.low_power_prior = Some((self.sleep_stamps, self.stamp_cap));
                self.stamp_cap = 0;
                self.set_sleep_stamps(true);
            }
            (false, Some((prior, prior_cap))) => {
                self.stamp_cap = prior_cap;
                self.set_sleep_stamps(prior);
                self.low_power_prior = None;
            }
            _ => {}
        }
    }
    fn stamp_sleep(&mut self, c: IVec3) {
        if self.sleep_stamps {
            self.mark_slept(c, self.tick);
            self.sleep.cells_slept += 1;
            self.sleep.last_sleep_tick = self.tick;
        }
    }
    fn stamp_wake(&mut self, c: IVec3) {
        if self.sleep_stamps && let Some(since) = self.take_slept(c) {
            let gap = self.tick.saturating_sub(since);
            self.sleep.cells_woken += 1;
            self.sleep.wake_gap_ticks_max = self.sleep.wake_gap_ticks_max.max(gap);
            self.sleep.last_wake_tick = self.tick;
            self.sleep.last_wake_gap = gap;
            self.sleep.last_wake_after_sleep = self.sleep.last_sleep_tick;
        }
    }
    pub fn chunks(&self) -> usize {
        self.work.len()
    }
    pub fn pending(&self) -> usize {
        self.pending
    }
    pub fn contains(&self, c: IVec3) -> bool {
        self.work.get(&c).is_some_and(|w| w.count > 0)
    }
    pub(crate) fn active_chunks(&self) -> impl Iterator<Item = IVec3> + '_ {
        self.work.iter().filter(|(_, w)| w.count > 0).map(|(&c, _)| c)
    }
    /// Read-only summary for the dev engine: (active chunks, pending, deferred regions,
    /// overflow super-regions, set overflow bits, recovery, sweep, slept stamps, max chunk count).
    pub fn summary(&self) -> [u64; 9] {
        let bits: u32 = self.coarse.values().flat_map(|m| m.iter()).map(|m| m.count_ones()).sum();
        let max = self.work.values().map(|w| w.count as u64).max().unwrap_or(0);
        [self.chunks() as u64, self.pending as u64, self.deferred.len() as u64, self.coarse.len() as u64,
            bits as u64, self.recovery as u64, self.sweep.is_some() as u64, self.slept.len() as u64, max]
    }
    pub fn has_deferred(&self) -> bool {
        !self.deferred.is_empty() || !self.coarse.is_empty() || self.sweep.is_some()
    }
    fn defer(&mut self, c: IVec3) {
        let region = IVec3::new(c.x.div_euclid(8), c.y.div_euclid(8), c.z.div_euclid(8));
        if self.deferred.contains_key(&region) || self.deferred.len() < MAX_DEFERRED_REGIONS {
            let i = (c.y.rem_euclid(8) * 64 + c.z.rem_euclid(8) * 8 + c.x.rem_euclid(8)) as usize;
            self.deferred.entry(region).or_insert([0; 8])[i / 64] |= 1u64 << (i % 64);
        } else if self.coarse.contains_key(&region.map(|v| v.div_euclid(8)))
            || self.coarse.len() < MAX_COARSE_REGIONS
        {
            // Region-level summary: one bit per 8^3-chunk region, revisited
            // one region at a time. Never a bounding-box sweep.
            let s = region.map(|v| v.div_euclid(8));
            let i = (region.y.rem_euclid(8) * 64 + region.z.rem_euclid(8) * 8 + region.x.rem_euclid(8)) as usize;
            self.coarse.entry(s).or_insert([0; 8])[i / 64] |= 1u64 << (i % 64);
        } else {
            // Emergency coarsening stays bounded even after millions of sparse
            // deferred chunks. Revisit a superset, never discard a wakeup.
            self.sweep = Some(match self.sweep {
                Some(s) => {
                    let min = s.min.min(c);
                    Sweep {
                        min,
                        max: s.max.max(c),
                        cursor: min,
                    }
                }
                None => Sweep {
                    min: c,
                    max: c,
                    cursor: c,
                },
            });
        }
    }
    pub fn promote(&mut self) {
        if self.work.len() >= MAX_ACTIVE_CHUNKS - 16 {
            return;
        }
        let first_deferred = self.deferred.keys().copied().min_by_key(|k| (k.x, k.y, k.z));
        let first_coarse = self.coarse.keys().copied().min_by_key(|k| (k.x, k.y, k.z));
        let next = if let Some((region, mask)) =
            first_deferred.and_then(|k| self.deferred.get(&k).map(|m| (k, m)))
        {
            match mask.iter().position(|&m| m != 0) {
                None => {
                    self.deferred.remove(&region);
                    return;
                }
                Some(word) => {
                    let bit = mask[word].trailing_zeros() as usize;
                    let i = word * 64 + bit;
                    if let Some(mask) = self.deferred.get_mut(&region) {
                        mask[word] &= mask[word] - 1;
                        if mask.iter().all(|&m| m == 0) {
                            self.deferred.remove(&region);
                        }
                    }
                    Some(region * 8 + IVec3::new((i % 8) as i32, (i / 64) as i32, ((i / 8) % 8) as i32))
                }
            }
        } else if let Some((s, mask)) = first_coarse.and_then(|k| self.coarse.get(&k).map(|m| (k, m))) {
            let word = mask.iter().position(|&m| m != 0);
            match word {
                None => {
                    self.coarse.remove(&s);
                }
                Some(word) => {
                    let i = word * 64 + mask[word].trailing_zeros() as usize;
                    if let Some(m) = self.coarse.get_mut(&s) {
                        m[word] &= m[word] - 1;
                        if m.iter().all(|&v| v == 0) {
                            self.coarse.remove(&s);
                        }
                    }
                    let region = s * 8 + IVec3::new((i % 8) as i32, (i / 64) as i32, ((i / 8) % 8) as i32);
                    self.deferred.insert(region, [u64::MAX; 8]);
                }
            }
            return;
        } else if let Some(s) = &mut self.sweep {
            let c = s.cursor;
            if s.cursor.x < s.max.x {
                s.cursor.x += 1;
            } else if s.cursor.z < s.max.z {
                s.cursor.x = s.min.x;
                s.cursor.z += 1;
            } else if s.cursor.y < s.max.y {
                s.cursor.x = s.min.x;
                s.cursor.z = s.min.z;
                s.cursor.y += 1;
            } else {
                self.sweep = None;
            }
            Some(c)
        } else {
            None
        };
        if let Some(c) = next {
            self.merge(c, &[u64::MAX; WORDS]);
        }
    }
    pub fn request_recovery(&mut self) {
        self.recovery = true;
        self.recovery_generation = self.recovery_generation.wrapping_add(1);
    }
    pub fn can_wake(&self, coords: &[IVec3]) -> bool {
        if self.can_wake_up_to(coords.len()) {
            return true;
        }
        let extra = coords
            .iter()
            .enumerate()
            .filter(|(i, c)| !coords[..*i].contains(c) && !self.work.contains_key(c))
            .count();
        self.work.len() + extra <= MAX_ACTIVE_CHUNKS
    }
    /// Conservative admission without enumerating or hashing chunk owners.
    /// Near the limit callers must fall back to exact owner deduplication.
    pub(crate) fn can_wake_up_to(&self, additional: usize) -> bool {
        additional <= MAX_ACTIVE_CHUNKS.saturating_sub(self.work.len())
    }
    pub(crate) fn can_wake_edit(&self, p: IVec3) -> bool {
        let mut owners = [chunk_coord_from_world_block(p); WAKE_NEIGHBORS.len() + 1];
        for (slot, offset) in owners[1..].iter_mut().zip(WAKE_NEIGHBORS.iter()) {
            *slot = chunk_coord_from_world_block(p + *offset);
        }
        self.can_wake(&owners)
    }
    pub fn wake(&mut self, p: IVec3) -> bool {
        let c = chunk_coord_from_world_block(p);
        if !self.work.contains_key(&c) {
            if self.work.len() >= MAX_ACTIVE_CHUNKS {
                self.defer(c);
                return false;
            }
            self.work.insert(
                c,
                Work {
                    bits: Arc::new([0; WORDS]),
                    cursor: 0,
                    count: 0,
                    late: Vec::new(),
                    occ: [0; WORDS / 64],
                },
            );
            self.fair.push_back(c);
            self.stamp_wake(c);
        }
        let i =ChunkData::local_index(p.x, p.y, p.z);
        let Some(w) = self.work.get_mut(&c) else {
            return false;
        };
        let bit = 1u64 << (i % 64);
        if w.bits[i / 64] & bit == 0 && !w.late.contains(&i) {
            if Arc::strong_count(&w.bits) > 1 && w.late.len() < 256 {
                w.late.push(i);
            } else {
                w.fold_late();
                Arc::make_mut(&mut w.bits)[i / 64] |= bit;
                w.occ[i / 64 / 64] |= 1u64 << ((i / 64) % 64);
            }
            w.count += 1;
            self.pending += 1;
        }
        true
    }
    pub fn merge(&mut self, c: IVec3, bits: &Mask) -> bool {
        if bits.iter().all(|&b| b == 0) {
            return true;
        }
        if !self.work.contains_key(&c) {
            if self.work.len() >= MAX_ACTIVE_CHUNKS {
                self.defer(c);
                return false;
            }
            self.work.insert(
                c,
                Work {
                    bits: Arc::new([0; WORDS]),
                    cursor: 0,
                    count: 0,
                    late: Vec::new(),
                    occ: [0; WORDS / 64],
                },
            );
            self.fair.push_back(c);
            self.stamp_wake(c);
        }
        let Some(w) = self.work.get_mut(&c) else {
            return false;
        };
        w.fold_late();
        let target = Arc::make_mut(&mut w.bits);
        for (wi, (old, &new)) in target.iter_mut().zip(bits).enumerate() {
            if new != 0 {
                w.occ[wi / 64] |= 1u64 << (wi % 64);
            }
            let added = (new & !*old).count_ones() as usize;
            w.count += added;
            self.pending += added;
            *old |= new;
        }
        true
    }
    pub fn next_fair(&mut self) -> Option<IVec3> {
        // Empty preferred-lane entries are retired here, without stale queue duplicates.
        for _ in 0..256 {
            let c = self.fair.pop_front()?;
            if self.contains(c) {
                self.fair.push_back(c);
                return Some(c);
            }
            if self.work.remove(&c).is_some() {
                self.stamp_sleep(c);
            }
        }
        None
    }
    /// Consume one foreground wake without walking the chunk's older frontier.
    pub(crate) fn take_cell(&mut self, p: IVec3) -> bool {
        let c = chunk_coord_from_world_block(p);
        let Some(w) = self.work.get_mut(&c) else { return false };
        w.fold_late();
        let i = ChunkData::local_index(p.x, p.y, p.z);
        let bit = 1u64 << (i % 64);
        if w.bits[i / 64] & bit == 0 { return false; }
        Arc::make_mut(&mut w.bits)[i / 64] &= !bit;
        w.count -= 1;
        self.pending -= 1;
        true
    }
    pub fn take(&mut self, c: IVec3, limit: usize) -> Batch {
        let limit = limit.min(256);
        let Some(w) = self.work.get_mut(&c) else {
            return Batch::new();
        };
        let mut result = Batch::new();
        if w.count == 0 || limit == 0 {
            return result;
        }
        w.fold_late();
        let bits = Arc::make_mut(&mut w.bits);
        // Advance past consumed bit positions, including bits reawakened by a
        // neighbour. Continuously moving low bits cannot starve the rest.
        for _ in 0..(WORDS + limit) {
            let word = w.cursor / 64;
            let offset = w.cursor % 64;
            let candidates = bits[word] & (u64::MAX << offset);
            if candidates == 0 {
                if bits[word] == 0 {
                    w.occ[word / 64] &= !(1u64 << (word % 64));
                }
                let next = next_occ(&w.occ, word + 1).or_else(|| next_occ(&w.occ, 0));
                let Some(next) = next else { break };
                w.cursor = next * 64;
                continue;
            }
            let b = candidates.trailing_zeros() as usize;
            let i = word * 64 + b;
            bits[word] &= !(1u64 << b);
            w.cursor = (i + 1) % (WORDS * 64);
            result.push(
                c * CHUNK_SIZE
                    + IVec3::new((i % 32) as i32, (i / 1024) as i32, ((i / 32) % 32) as i32),
            );
            w.count -= 1;
            self.pending -= 1;
            if result.len() == limit || w.count == 0 {
                break;
            }
        }
        result
    }
    pub fn restrict(&mut self, c: IVec3, candidates: &Mask) {
        let Some(w) = self.work.get_mut(&c) else {
            return;
        };
        w.fold_late();
        if w.count == 0 {
            return;
        }
        // Visit only words the occupancy hint marks (superset of non-zero words).
        let bits = Arc::make_mut(&mut w.bits);
        for (g, &group) in w.occ.iter().enumerate() {
            let mut m = group;
            while m != 0 {
                let word = g * 64 + m.trailing_zeros() as usize;
                m &= m - 1;
                let (Some(b), Some(&keep)) = (bits.get_mut(word), candidates.get(word)) else {
                    continue;
                };
                let removed = (*b & !keep).count_ones() as usize;
                *b &= keep;
                w.count -= removed;
                self.pending -= removed;
            }
        }
    }
    pub fn snapshot(&self) -> Snapshot {
        let mut masks = Vec::with_capacity(self.work.len());
        masks.extend(
            self.work
                .iter()
                .filter(|(_, w)| w.count > 0)
                .map(|(&c, w)| {
                    if w.late.is_empty() {
                        return (c, Arc::clone(&w.bits), w.cursor);
                    }
                    // Rare: copy only chunks holding deferred wakes so none are lost.
                    let mut copy = *w.bits;
                    for &i in &w.late {
                        copy[i / 64] |= 1u64 << (i % 64);
                    }
                    (c, Arc::new(copy), w.cursor)
                }),
        );
        Snapshot {
            masks,
            tick: self.tick,
            recovery: self.recovery,
            deferred: {
                let mut d: Vec<_> = self.deferred.iter().map(|(&c, &mask)| (c, mask)).collect();
                d.sort_by_key(|(c, _)| c.to_array());
                d
            },
            sweep: self.coarse_as_sweep(),
        }
    }
    /// Saves keep the old layout: fold the coarse tier into a superset sweep box.
    fn coarse_as_sweep(&self) -> Option<Sweep> {
        let mut out = self.sweep;
        if self.coarse.is_empty() {
            return out;
        }
        let mut keys: Vec<IVec3> = self.coarse.keys().copied().collect();
        keys.sort_by_key(|k| k.to_array());
        for s in keys {
            let Some(mask) = self.coarse.get(&s) else { continue };
            for (w, &m) in mask.iter().enumerate() {
                let mut m = m;
                while m != 0 {
                    let i = w * 64 + m.trailing_zeros() as usize;
                    m &= m - 1;
                    let r = s * 8 + IVec3::new((i % 8) as i32, (i / 64) as i32, ((i / 8) % 8) as i32);
                    let (lo, hi) = (r * 8, r * 8 + IVec3::splat(7));
                    out = Some(match out {
                        Some(o) => {
                            let min = o.min.min(lo);
                            Sweep { min, max: o.max.max(hi), cursor: min }
                        }
                        None => Sweep { min: lo, max: hi, cursor: lo },
                    });
                }
            }
        }
        out
    }
    pub fn decode(next: &mut impl FnMut() -> Result<u32>, extended: bool) -> Result<Self> {
        let mut state = Self::default();
        state.tick = next()? as u64 | ((next()? as u64) << 32);
        let recovery = next()?;
        ensure!(recovery <= 1, "Invalid simulation recovery flag");
        state.recovery = recovery != 0;
        let count = next()? as usize;
        ensure!(
            count <= MAX_ACTIVE_CHUNKS,
            "Too many active simulation chunks"
        );
        for _ in 0..count {
            let c = IVec3::new(next()? as i32, next()? as i32, next()? as i32);
            ensure!(
                c.to_array().iter().all(|v| v.unsigned_abs() <= 32_000),
                "Invalid simulation coordinate"
            );
            ensure!(!state.work.contains_key(&c), "Duplicate simulation chunk");
            let cursor = next()? as usize;
            ensure!(cursor < WORDS * 64, "Invalid simulation cursor");
            let n = next()? as usize;
            ensure!((1..=WORDS).contains(&n), "Invalid simulation mask size");
            let mut mask = [0; WORDS];
            for _ in 0..n {
                let i = next()? as usize;
                ensure!(i < WORDS && mask[i] == 0, "Invalid simulation mask index");
                mask[i] = next()? as u64 | ((next()? as u64) << 32);
                ensure!(mask[i] != 0, "Empty simulation mask word");
            }
            state.merge(c, &mask);
            if let Some(w) = state.work.get_mut(&c) {
                w.cursor = cursor;
            }
        }
        if extended {
            let count = next()? as usize;
            ensure!(
                count <= MAX_DEFERRED_REGIONS,
                "Too many deferred simulation regions"
            );
            for _ in 0..count {
                let c = IVec3::new(next()? as i32, next()? as i32, next()? as i32);
                ensure!(
                    c.to_array().iter().all(|v| v.unsigned_abs() <= 4000),
                    "Invalid deferred simulation region"
                );
                ensure!(
                    !state.deferred.contains_key(&c),
                    "Duplicate deferred simulation region"
                );
                let mut mask = [0u64; 8];
                for word in &mut mask {
                    *word = next()? as u64 | ((next()? as u64) << 32);
                }
                ensure!(
                    mask.iter().any(|&m| m != 0),
                    "Empty deferred simulation region"
                );
                state.deferred.insert(c, mask);
            }
            let sweep = next()?;
            ensure!(sweep <= 1, "Invalid simulation sweep flag");
            if sweep != 0 {
                let mut point = || -> Result<IVec3> {
                    let p = IVec3::new(next()? as i32, next()? as i32, next()? as i32);
                    ensure!(
                        p.to_array().iter().all(|v| v.unsigned_abs() <= 32_000),
                        "Invalid simulation sweep coordinate"
                    );
                    Ok(p)
                };
                let min = point()?;
                let max = point()?;
                let cursor = point()?;
                ensure!(
                    min.cmple(max).all() && cursor.cmpge(min).all() && cursor.cmple(max).all(),
                    "Invalid simulation sweep bounds"
                );
                state.sweep = Some(Sweep { min, max, cursor });
            }
        }
        Ok(state)
    }
}
impl Snapshot {
    /// Encoded by the save worker; capture only pins immutable 4 KiB masks.
    pub fn encode(&self, bytes: &mut Vec<u8>) {
        let push = |b: &mut Vec<u8>, v: u32| b.extend_from_slice(&v.to_le_bytes());
        push(bytes, self.tick as u32);
        push(bytes, (self.tick >> 32) as u32);
        push(bytes, self.recovery as u32);
        push(bytes, self.masks.len() as u32);
        for (c, mask, cursor) in &self.masks {
            for v in c.to_array() {
                push(bytes, v as u32);
            }
            push(bytes, *cursor as u32);
            push(bytes, mask.iter().filter(|&&v| v != 0).count() as u32);
            for (i, &word) in mask.iter().enumerate().filter(|(_, v)| **v != 0) {
                push(bytes, i as u32);
                push(bytes, word as u32);
                push(bytes, (word >> 32) as u32);
            }
        }
        push(bytes, self.deferred.len() as u32);
        for (c, mask) in &self.deferred {
            for v in c.to_array() {
                push(bytes, v as u32);
            }
            for word in mask {
                push(bytes, *word as u32);
                push(bytes, (word >> 32) as u32);
            }
        }
        push(bytes, self.sweep.is_some() as u32);
        if let Some(s) = self.sweep {
            for p in [s.min, s.max, s.cursor] {
                for v in p.to_array() {
                    push(bytes, v as u32);
                }
            }
        }
    }
}
