//! Integer-only isotope decay chains. Rows come from assets/isotopes.ron.
//! Decay is deterministic: a lot loses `lots` by a seeded hash of (seed, tick).

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IsotopeRow {
    pub id: String,
    pub half_life_ticks: u64,
    pub decay_to: Option<String>,
}

/// Stored waste of one isotope, in whole lots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WasteLot {
    pub isotope: String,
    pub lots: u32,
}

/// RTG output per lot of one isotope (rows from assets/rtg.ron).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RtgRow {
    pub isotope: String,
    pub mw_per_lot: u32,
}

/// Total RTG milliwatts from stored lots; decay already shrinks the lots.
pub fn rtg_milliwatts(rows: &[RtgRow], lots: &[WasteLot]) -> u32 {
    lots.iter()
        .filter_map(|l| rows.iter().find(|r| r.isotope == l.isotope).map(|r| r.mw_per_lot.saturating_mul(l.lots)))
        .fold(0u32, |a, b| a.saturating_add(b))
}

fn mix(mut x: u64) -> u64 {
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^= x >> 33;
    x = x.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    x ^ (x >> 33)
}

/// Advance one tick: each lot decays with probability ~ ln2 / half_life
/// (approximated as 693/1000 per half-life ticks). Returns decayed lots moved.
pub fn decay_step(rows: &[IsotopeRow], lots: &mut Vec<WasteLot>, seed: u64, tick: u64) -> u32 {
    let mut moved = 0u32;
    let mut gains: Vec<(String, u32)> = Vec::new();
    for (i, lot) in lots.iter_mut().enumerate() {
        let Some(row) = rows.iter().find(|r| r.id == lot.isotope) else { continue };
        if row.half_life_ticks == 0 {
            continue;
        }
        let mut gone = 0u32;
        for k in 0..lot.lots {
            let h = mix(seed ^ tick.wrapping_mul(0x9e37_79b9) ^ ((i as u64) << 40) ^ k as u64);
            if h % (row.half_life_ticks.saturating_mul(1000)) < 693 {
                moved += 1;
                gone += 1;
                if let Some(to) = &row.decay_to {
                    match gains.iter_mut().find(|g| &g.0 == to) {
                        Some(g) => g.1 += 1,
                        None => gains.push((to.clone(), 1)),
                    }
                }
            }
        }
        lot.lots -= gone;
    }
    for (id, n) in gains {
        match lots.iter_mut().find(|l| l.isotope == id) {
            Some(l) => l.lots += n,
            None => lots.push(WasteLot { isotope: id, lots: n }),
        }
    }
    moved
}

// ---- M14 owner: positioned lots with exact fixed-point decay (no RNG). ----

/// Decay runs once every this many fixed steps.
pub const DECAY_PERIOD: u64 = 20;
/// Hard cap on positioned sources; `add` and daughter appends refuse beyond it.
pub const MAX_SOURCES: usize = 4096;

/// One isotope of a decay chain, resolved from the data table at load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainRow {
    /// Row index of the daughter; `None` ends the chain (atoms leave).
    pub decay_to: Option<u16>,
    /// Fraction decaying per period, in 1/65536 units.
    pub p16: u32,
    /// Dose per 1000 atoms (read by the later emission pass).
    pub emit: u32,
    pub heat_mw: u32,
    /// Percent of dose removed per crossed cell: rock, metal, anything else.
    pub shield: [u32; 3],
}

/// `65536 * (1 - 2^(-DECAY_PERIOD / half_life_ticks))`, rounded once at load.
/// Zero half-life means stable. Floats never run in the tick.
pub fn p16(half_life_ticks: u64) -> u32 {
    if half_life_ticks == 0 {
        return 0;
    }
    let keep = 0.5f64.powf(DECAY_PERIOD as f64 / half_life_ticks as f64);
    ((1.0 - keep) * 65536.0).round().clamp(0.0, 65536.0) as u32
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Lot {
    pub iso: u16,
    pub atoms: u32,
    /// Fixed-point remainder carried between periods, so decay is exact.
    pub rem: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RadSource {
    pub pos: [i32; 3],
    pub lot: Lot,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RadiationField {
    pub sources: Vec<RadSource>,
    pub tick: u64,
}

impl RadiationField {
    /// Add atoms of `iso` at `pos`, merging with a lot already there.
    /// Returns false when the source cap or the lot's counter refuses them.
    pub fn add(&mut self, pos: [i32; 3], iso: u16, atoms: u32) -> bool {
        if atoms == 0 {
            return true;
        }
        if let Some(s) = self.sources.iter_mut().find(|s| s.pos == pos && s.lot.iso == iso) {
            let Some(sum) = s.lot.atoms.checked_add(atoms) else { return false };
            s.lot.atoms = sum;
            return true;
        }
        if self.sources.len() >= MAX_SOURCES {
            return false;
        }
        self.sources.push(RadSource { pos, lot: Lot { iso, atoms, rem: 0 } });
        true
    }

    pub fn atoms(&self) -> u64 {
        self.sources.iter().map(|s| u64::from(s.lot.atoms)).sum()
    }

    /// One fixed step. Decays on every `DECAY_PERIOD`th call; returns atoms decayed.
    pub fn step(&mut self, rows: &[ChainRow]) -> u64 {
        self.tick = self.tick.wrapping_add(1);
        if self.tick % DECAY_PERIOD != 0 {
            return 0;
        }
        decay_lots(rows, &mut self.sources)
    }
}

/// Largest radius `spread_dose` walks, whatever the caller asks for.
pub const MAX_SPREAD_RADIUS: u32 = 8;

/// Shielded 6-neighbour spread of one source's unshielded dose `raw` from
/// `origin`, out to `radius` cells. Entering a solid cell cuts the carried dose
/// by that cell's shield percent (`class`: 0 rock, 1 metal, 2 other, `None`
/// open). A cell reached by several same-length paths keeps the strongest. Each
/// reached cell adds `carried / (1 + steps)` to `out`; the origin cell is not
/// written. Integer only; all iteration is in map order.
pub fn spread_dose(
    origin: [i32; 3],
    raw: u64,
    radius: u32,
    shield: &[u32; 3],
    class: &dyn Fn([i32; 3]) -> Option<usize>,
    out: &mut std::collections::BTreeMap<[i32; 3], u32>,
) {
    use std::collections::{BTreeMap, BTreeSet};
    let mut seen = BTreeSet::from([origin]);
    let mut frontier = BTreeMap::from([(origin, raw)]);
    for depth in 1..=radius.min(MAX_SPREAD_RADIUS) {
        let mut next = BTreeMap::<[i32; 3], u64>::new();
        for (cell, carried) in &frontier {
            for (axis, dir) in [(0, 1), (0, -1), (1, 1), (1, -1), (2, 1), (2, -1)] {
                let mut n = *cell;
                n[axis] = n[axis].saturating_add(dir);
                if seen.contains(&n) {
                    continue;
                }
                let cut = class(n).map_or(0, |c| u64::from(shield.get(c).copied().unwrap_or(0).min(100)));
                let d = carried.saturating_mul(100 - cut) / 100;
                if d == 0 {
                    continue;
                }
                let best = next.entry(n).or_insert(0);
                *best = (*best).max(d);
            }
        }
        if next.is_empty() {
            break;
        }
        for (cell, carried) in &next {
            seen.insert(*cell);
            let dose = u32::try_from(carried / (1 + u64::from(depth))).unwrap_or(u32::MAX);
            if dose > 0 {
                let sum = out.entry(*cell).or_insert(0);
                *sum = sum.saturating_add(dose);
            }
        }
        frontier = next;
    }
}

/// One decay period over `sources` in Vec order. Atoms move to the daughter at
/// the same position and are conserved except at chain ends. A lot whose
/// daughter has no room (source cap or counter) keeps its atoms this period.
pub fn decay_lots(rows: &[ChainRow], sources: &mut Vec<RadSource>) -> u64 {
    let mut moved = 0u64;
    for i in 0..sources.len() {
        let Some(src) = sources.get(i).copied() else { break };
        let Some(row) = rows.get(usize::from(src.lot.iso)) else { continue };
        if row.p16 == 0 || src.lot.atoms == 0 {
            continue;
        }
        let acc = u64::from(src.lot.atoms) * u64::from(row.p16.min(65536)) + u64::from(src.lot.rem & 0xFFFF);
        let n = (acc >> 16).min(u64::from(src.lot.atoms)) as u32;
        if n > 0 {
            if let Some(to) = row.decay_to {
                let at = sources.iter().position(|s| s.pos == src.pos && s.lot.iso == to);
                if let Some(d) = at.and_then(|j| sources.get_mut(j)) {
                    let Some(sum) = d.lot.atoms.checked_add(n) else { continue };
                    d.lot.atoms = sum;
                } else if sources.len() < MAX_SOURCES {
                    sources.push(RadSource { pos: src.pos, lot: Lot { iso: to, atoms: n, rem: 0 } });
                } else {
                    continue;
                }
            }
        }
        if let Some(s) = sources.get_mut(i) {
            s.lot.atoms -= n;
            s.lot.rem = (acc & 0xFFFF) as u32;
        }
        moved += u64::from(n);
    }
    sources.retain(|s| s.lot.atoms > 0);
    moved
}
