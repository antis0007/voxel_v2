//! District ledger: integer resident/labour/stock counts, O(districts) per step.
//! Opt-in (off by default). Bodies are not spawned here; `quota` is pure.
use serde::Deserialize;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;

pub(crate) const BODY_CAP: u32 = 64;
const STEP_TICKS: u64 = 20;
const DAY_TICKS: u64 = 24_000;
const YIELD_PER_WORKER: u64 = 1;

static ENABLED: AtomicBool = AtomicBool::new(false);
static CLOCK: AtomicU64 = AtomicU64::new(0);
static LEDGER: Mutex<Option<DistrictLedger>> = Mutex::new(None);

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct DistrictDef {
    pub id: u32,
    pub center: (i32, i32, i32),
    pub residents: u32,
    pub jobs_per_100: u32,
    pub ration_per_resident_per_day: u32,
    pub stock_cap: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct District {
    pub id: u32,
    pub center: [i32; 3],
    pub residents: u32,
    pub employed: u32,
    pub stock: u64,
    pub stock_cap: u64,
    jobs_per_100: u32,
    ration: u32,
    /// Consumption remainder in resident-ration units, carried so totals do not drift.
    carry: u64,
    pub body_ids: Vec<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct DistrictLedger {
    pub districts: Vec<District>,
    pub tick: u64,
}

const DISTRICTS_RON: &str = include_str!("../../../../../../assets/districts.ron");

pub(crate) fn load_defs() -> Vec<DistrictDef> {
    ron::from_str(DISTRICTS_RON).unwrap_or_default()
}

impl DistrictLedger {
    pub(crate) fn from_defs(defs: &[DistrictDef]) -> Self {
        let mut districts: Vec<District> = defs.iter().map(|d| District {
            id: d.id,
            center: [d.center.0, d.center.1, d.center.2],
            residents: d.residents,
            employed: 0,
            stock: 0,
            stock_cap: u64::from(d.stock_cap),
            jobs_per_100: d.jobs_per_100,
            ration: d.ration_per_resident_per_day,
            carry: 0,
            body_ids: Vec::new(),
        }).collect();
        districts.sort_by_key(|d| d.id);
        districts.dedup_by_key(|d| d.id);
        Self { districts, tick: 0 }
    }

    /// One 1 s step, in id order, integer maths only.
    pub(crate) fn step(&mut self) {
        self.tick += 1;
        for d in &mut self.districts {
            d.employed = (u64::from(d.residents) * u64::from(d.jobs_per_100) / 100) as u32;
            let made = u64::from(d.employed) * YIELD_PER_WORKER;
            d.carry += u64::from(d.residents) * u64::from(d.ration) * STEP_TICKS;
            let eaten = d.carry / DAY_TICKS;
            d.carry %= DAY_TICKS;
            d.stock = (d.stock + made).saturating_sub(eaten).min(d.stock_cap);
        }
    }

    /// Pure: (district id, body count) for the nearest districts, total <= BODY_CAP.
    pub(crate) fn quota(&self, viewer: [i32; 3]) -> Vec<(u32, u32)> {
        let dist = |d: &District| -> i64 {
            (0..3).map(|i| { let v = i64::from(d.center[i]) - i64::from(viewer[i]); v * v }).sum()
        };
        let mut order: Vec<&District> = self.districts.iter().collect();
        order.sort_by_key(|d| (dist(d), d.id));
        let mut left = BODY_CAP;
        let mut out = Vec::new();
        for d in order {
            let n = d.residents.min(left);
            if n == 0 { continue; }
            out.push((d.id, n));
            left -= n;
        }
        out.sort_by_key(|&(id, _)| id);
        out
    }
}

pub(crate) fn set_enabled(on: bool) { ENABLED.store(on, Ordering::Relaxed); }

/// Per-tick hook; steps the shared ledger once per STEP_TICKS when enabled.
pub(crate) fn service(viewer: [i32; 3]) {
    if !ENABLED.load(Ordering::Relaxed) { return; }
    if CLOCK.fetch_add(1, Ordering::Relaxed) % STEP_TICKS != 0 { return; }
    if let Ok(mut guard) = LEDGER.lock() {
        let ledger = guard.get_or_insert_with(|| DistrictLedger::from_defs(&load_defs()));
        ledger.step();
        ledger.reconcile(viewer);
    }
}

impl DistrictLedger {
    /// Make each district's body id list match the viewer quota (ids are
    /// `district_id << 8 | slot`, so they are stable and bounded by BODY_CAP).
    pub(crate) fn reconcile(&mut self, viewer: [i32; 3]) {
        let quota = self.quota(viewer);
        for d in &mut self.districts {
            let want = quota.iter().find(|&&(id, _)| id == d.id).map_or(0, |&(_, n)| n) as usize;
            d.body_ids.truncate(want);
            while d.body_ids.len() < want {
                let slot = d.body_ids.len() as u32;
                d.body_ids.push(d.id << 8 | slot);
            }
        }
    }

    pub(crate) fn body_total(&self) -> usize { self.districts.iter().map(|d| d.body_ids.len()).sum() }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> DistrictLedger {
        DistrictLedger::from_defs(&[
            DistrictDef { id: 1, center: (0, 0, 0), residents: 2000, jobs_per_100: 40, ration_per_resident_per_day: 1, stock_cap: 20000 },
            DistrictDef { id: 2, center: (50, 0, 0), residents: 30, jobs_per_100: 40, ration_per_resident_per_day: 1, stock_cap: 100 },
        ])
    }
    #[test]
    fn repeatable() {
        let (mut a, mut b) = (fixture(), fixture());
        for _ in 0..1000 { a.step(); b.step(); }
        assert_eq!(a, b);
    }
    #[test]
    fn quota_capped() {
        let q = fixture().quota([0, 0, 0]);
        assert!(q.iter().map(|&(_, n)| n).sum::<u32>() <= BODY_CAP);
    }
    #[test]
    fn shipped_rows_load() { assert!(!load_defs().is_empty()); }
}
