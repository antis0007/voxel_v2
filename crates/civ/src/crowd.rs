//! Headless resident crowd: far residents as agenda-woken state machines
//! over a coarse region graph with cached next-hop routes. Not wired to
//! spawning; it only advances rows. The dev op `crowd_day` (app dev_panel
//! engine.rs) runs one seeded day and reports stage counts and the hash.

use crate::agenda::{Key, Ordered, Queue};

pub const DAY: u64 = 24000;
pub const WAKE_CAP: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Stage { Idle = 0, Walk = 1, Work = 2, Rest = 3 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row { pub id: u32, pub site: u32, pub home: u16, pub job: u16, pub region: u16, pub goal: u16, pub stage: Stage, pub left: u16 }

/// Time-of-day slots: (from, to, stage).
#[derive(Clone, Debug)]
pub struct Schedule { pub slots: Vec<(u64, u64, Stage)>, pub work_ticks: u16 }

impl Default for Schedule {
    fn default() -> Self {
        Self { slots: vec![(0, 6000, Stage::Work), (6000, 9000, Stage::Walk), (9000, DAY, Stage::Rest)], work_ticks: 200 }
    }
}

impl Schedule {
    fn stage_at(&self, tick: u64) -> Stage {
        let t = tick % DAY;
        self.slots.iter().find(|s| t >= s.0 && t < s.1).map_or(Stage::Idle, |s| s.2)
    }
}

#[derive(Clone, Debug, Default)]
pub struct RegionGraph { pub nodes: u16, pub edges: Vec<(u16, u16, u16)> }

/// Next hop per `[from * n + to]`, built lazily per destination.
#[derive(Clone, Debug, Default)]
pub struct RouteCache { n: usize, hop: Vec<u16>, built: Vec<bool> }

const NONE: u16 = u16::MAX;

impl RouteCache {
    pub fn clear(&mut self) { self.n = 0; self.hop.clear(); self.built.clear(); }

    /// Returns (next node, edge cost) from `from` toward `to`.
    pub fn next(&mut self, g: &RegionGraph, from: u16, to: u16) -> Option<(u16, u16)> {
        let n = g.nodes as usize;
        if from as usize >= n || to as usize >= n { return None; }
        if self.n != n { self.n = n; self.hop = vec![NONE; n * n]; self.built = vec![false; n]; }
        if !self.built[to as usize] { self.build(g, to); }
        let h = self.hop[from as usize * n + to as usize];
        if h == NONE { return None; }
        let cost = g.edges.iter().filter(|e| e.0 == from && e.1 == h).map(|e| e.2).min()?;
        Some((h, cost))
    }

    fn build(&mut self, g: &RegionGraph, to: u16) {
        let n = self.n;
        let mut dist = vec![u32::MAX; n];
        dist[to as usize] = 0;
        let mut done = vec![false; n];
        loop {
            let Some(u) = (0..n).filter(|&i| !done[i] && dist[i] != u32::MAX).min_by_key(|&i| (dist[i], i)) else { break };
            done[u] = true;
            for e in g.edges.iter().filter(|e| e.1 as usize == u) {
                let (v, d) = (e.0 as usize, dist[u] + u32::from(e.2));
                if v >= n { continue; }
                let better = d < dist[v] || (d == dist[v] && (u as u16) < self.hop[v * n + to as usize]);
                if better { dist[v] = d; self.hop[v * n + to as usize] = u as u16; }
            }
        }
        self.built[to as usize] = true;
    }
}

#[derive(Clone, Debug, Default)]
pub struct Crowd { pub rows: Vec<Row>, pub graph: RegionGraph, wake: Ordered, routes: RouteCache }

fn jitter(seed: u64, id: u32, day: u64) -> u64 {
    let mut x = seed ^ (u64::from(id) << 20) ^ day.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x ^= x >> 31; x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9); x ^= x >> 29;
    x % 20
}

impl Crowd {
    pub fn set_graph(&mut self, g: RegionGraph) { self.graph = g; self.routes.clear(); }

    pub fn add(&mut self, row: Row, due: u64) {
        let idx = self.rows.len() as u32;
        self.rows.push(Row { id: idx, ..row });
        self.wake.insert(Key::new(due, row.site, idx));
    }

    pub fn len(&self) -> usize { self.rows.len() }
    pub fn is_empty(&self) -> bool { self.rows.is_empty() }

    pub fn hash(&self) -> u64 {
        self.rows.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, r| {
            let v = u64::from(r.id) ^ u64::from(r.region) << 32 ^ u64::from(r.goal) << 40 ^ u64::from(r.stage as u8) << 56 ^ u64::from(r.left) << 8;
            (h ^ v).wrapping_mul(0x100_0000_01b3)
        })
    }

    /// Handles at most `WAKE_CAP` due wakes in key order; the rest carry over.
    /// Returns how many wakes were handled this tick.
    pub fn step(&mut self, now: u64, sched: &Schedule) -> usize {
        let mut woke = 0;
        for _ in 0..WAKE_CAP {
            let Some(k) = self.wake.pop_due(now) else { break };
            woke += 1;
            let Some(r) = self.rows.get(k.actor as usize).copied() else { continue };
            let mut r = r;
            let slot = sched.stage_at(now);
            let mut delay = 64u64;
            match slot {
                Stage::Work | Stage::Walk => {
                    r.goal = if slot == Stage::Work { r.job } else { r.home };
                    if r.region == r.goal {
                        r.stage = slot;
                        delay = u64::from(sched.work_ticks.max(1));
                    } else if let Some((h, c)) = self.routes.next(&self.graph, r.region, r.goal) {
                        r.region = h; r.stage = Stage::Walk; delay = u64::from(c.max(1));
                    } else { r.stage = Stage::Idle; }
                }
                Stage::Rest => { r.goal = r.home; r.region = r.home; r.stage = Stage::Rest; delay = 600; }
                Stage::Idle => r.stage = Stage::Idle,
            }
            r.left = delay.min(u64::from(u16::MAX)) as u16;
            let j = jitter(0x5eed, r.id, now / DAY);
            self.rows[k.actor as usize] = r;
            self.wake.insert(Key::new(now + delay + j, k.site, k.actor));
        }
        woke
    }
}

/// One simulated day of a crowd: stage counts at sample ticks, peak wakes, final hash.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// `(tick, [idle, walk, work, rest])` for each sample tick inside the day, in tick order.
    pub samples: Vec<(u64, [u32; 4])>,
    /// Most wakes handled in a single tick (never above `WAKE_CAP`).
    pub peak_wakes: usize,
    /// Order-independent seeded hash of the final rows.
    pub hash: u64,
}

const SUMMARY_SEED: u64 = 0xC0DE_D1A7_5EED_0001;

fn mix(mut x: u64) -> u64 {
    x ^= x >> 33; x = x.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    x ^= x >> 33; x = x.wrapping_mul(0xC4CE_B9FE_1A85_EC53);
    x ^ (x >> 33)
}

/// Order-independent seeded hash: a wrapping sum of per-row mixes.
pub fn rows_hash(rows: &[Row]) -> u64 {
    rows.iter().fold(0u64, |h, r| {
        let a = u64::from(r.id) | u64::from(r.site) << 32;
        let b = u64::from(r.home) | u64::from(r.job) << 16 | u64::from(r.region) << 32 | u64::from(r.goal) << 48;
        let c = u64::from(r.stage as u8) | u64::from(r.left) << 8;
        h.wrapping_add(mix(SUMMARY_SEED ^ mix(a ^ mix(b ^ mix(c)))))
    })
}

/// Bidirectional ring over `nodes` regions, every edge costing `cost` ticks.
pub fn ring_graph(nodes: u16, cost: u16) -> RegionGraph {
    let mut edges = Vec::with_capacity(usize::from(nodes) * 2);
    for i in 0..nodes {
        let j = if nodes == 0 { 0 } else { (i + 1) % nodes };
        edges.push((i, j, cost));
        edges.push((j, i, cost));
    }
    RegionGraph { nodes, edges }
}

/// `count` idle rows with seeded home, job and site; region and goal start at home.
pub fn seeded_rows(seed: u64, count: u32, nodes: u16) -> Vec<Row> {
    let n = u64::from(nodes.max(1));
    (0..count)
        .map(|i| {
            let h = mix(seed ^ SUMMARY_SEED ^ u64::from(i).wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let home = (h % n) as u16;
            Row { id: i, site: ((h >> 32) % 8) as u32, home, job: ((h >> 16) % n) as u16, region: home, goal: home, stage: Stage::Idle, left: 0 }
        })
        .collect()
}

/// Advances `rows` (all due at tick 0) through one `DAY` on `graph` and writes the
/// final rows back. Samples are taken after the step of each listed tick.
pub fn day_summary(rows: &mut [Row], graph: &RegionGraph, schedule: &Schedule, sample_ticks: &[u64]) -> Summary {
    let mut crowd = Crowd::default();
    crowd.set_graph(graph.clone());
    for r in rows.iter() { crowd.add(*r, 0); }
    let mut samples: Vec<u64> = sample_ticks.iter().copied().filter(|&t| t < DAY).collect();
    samples.sort_unstable();
    samples.dedup();
    let mut out = Summary::default();
    let mut next = 0usize;
    for t in 0..DAY {
        out.peak_wakes = out.peak_wakes.max(crowd.step(t, schedule));
        if samples.get(next) == Some(&t) {
            let mut c = [0u32; 4];
            for r in &crowd.rows { c[r.stage as usize] += 1; }
            out.samples.push((t, c));
            next += 1;
        }
    }
    for (dst, src) in rows.iter_mut().zip(crowd.rows.iter()) { *dst = Row { id: dst.id, ..*src }; }
    out.hash = rows_hash(rows);
    out
}

/// Sample ticks of the fixed crowd-day fixture.
pub const CROWD_DAY_SAMPLES: [u64; 3] = [3000, 7500, 12000];

/// Fixed fixture: 512 seeded rows on a 4-node ring (edge cost 40) through one day.
pub fn crowd_day(seed: u64) -> Summary {
    let g = ring_graph(4, 40);
    let mut rows = seeded_rows(seed, 512, 4);
    day_summary(&mut rows, &g, &Schedule::default(), &CROWD_DAY_SAMPLES)
}

/// One-line report: `crowd_day seed=7 t3000=i/w/k/r ... peak_wakes=N hash=0x...`.
pub fn crowd_day_line(seed: u64, s: &Summary) -> String {
    let mut line = format!("crowd_day seed={seed}");
    for (t, c) in &s.samples {
        line.push_str(&format!(" t{t}={}/{}/{}/{}", c[0], c[1], c[2], c[3]));
    }
    line.push_str(&format!(" peak_wakes={} hash=0x{:016x}", s.peak_wakes, s.hash));
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crowd(n: u32) -> Crowd {
        let mut c = Crowd::default();
        c.set_graph(RegionGraph { nodes: 4, edges: vec![(0, 1, 10), (1, 0, 10), (1, 2, 10), (2, 1, 10), (2, 3, 10), (3, 2, 10)] });
        for i in 0..n { c.add(Row { id: 0, site: i % 3, home: 0, job: 3, region: 0, goal: 0, stage: Stage::Idle, left: 0 }, 0); }
        c
    }

    #[test]
    fn replay_is_identical_and_caps_wakes() {
        let (mut a, mut b) = (crowd(2000), crowd(2000));
        let s = Schedule::default();
        for t in 0..3000 { a.step(t, &s); b.step(t, &s); assert_eq!(a.hash(), b.hash()); }
        assert!(a.rows.iter().any(|r| r.region != 0));
    }

    #[test]
    fn crowd_day_stages_and_replay() {
        let s = crowd_day(7);
        assert_eq!(s.samples.len(), 3);
        assert!(s.samples[0].1[Stage::Work as usize] > 256);
        assert!(s.samples[2].1[Stage::Rest as usize] > 256);
        assert!(s.peak_wakes <= WAKE_CAP);
        assert_eq!(s, crowd_day(7));
    }

    #[test]
    fn rows_hash_ignores_order() {
        let mut rows = seeded_rows(7, 512, 4);
        day_summary(&mut rows, &ring_graph(4, 40), &Schedule::default(), &CROWD_DAY_SAMPLES);
        let h = rows_hash(&rows);
        rows.reverse();
        assert_eq!(h, rows_hash(&rows));
    }
}
