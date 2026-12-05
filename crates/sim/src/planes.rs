//! Optional per-brick field planes (ADR 0015, parity A15-01).
//! A brick carries a 16-bit presence mask; a plane's bytes exist only while its bit is set.
//! Allocation is on demand and admitted against a byte budget. `PlaneManager` steps them
//! from the app's fixed step while the session rule `planes` is on.
use crate::cell::BRICK_CELLS;
use std::collections::BTreeMap;

/// Plane ids are bit positions in the presence mask: append only, never reorder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum Plane {
    Charge = 0,
    Pressure,
    Mana,
    Aspect,
    Scent,
    LightSky,
    LightBlock,
    Moisture,
    Fertility,
    Neutron,
    Radiation,
    GhostPlan,
}

impl Plane {
    pub const COUNT: usize = 12;
    pub const ALL: [Plane; Plane::COUNT] = [
        Plane::Charge, Plane::Pressure, Plane::Mana, Plane::Aspect, Plane::Scent, Plane::LightSky,
        Plane::LightBlock, Plane::Moisture, Plane::Fertility, Plane::Neutron, Plane::Radiation, Plane::GhostPlan,
    ];
    /// The plane whose variant name is `name`, as written in `assets/planes.ron`.
    pub fn from_name(name: &str) -> Option<Plane> {
        Plane::ALL.into_iter().find(|p| format!("{p:?}") == name)
    }
    pub const fn bit(self) -> u16 {
        1 << self as u8
    }
    /// Bytes per cell: 1 for every plane in this slice.
    pub const fn bytes_per_cell(self) -> usize {
        1
    }
}

/// 16-bit presence mask; bits 12..16 are reserved and always clear.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlaneMask(pub u16);

impl PlaneMask {
    pub fn has(self, p: Plane) -> bool {
        self.0 & p.bit() != 0
    }
    pub fn count(self) -> u32 {
        self.0.count_ones()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaneBudgetFull;

/// One row of `assets/planes.ron`: how a plane spreads, decays and how many bytes it may hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaneRule {
    pub plane: Plane,
    pub bytes_per_cell: u8,
    /// Each cell gives `v >> diffuse_shift` to each in-brick neighbour; clamped to at least 3
    /// so six gifts never exceed the cell, which keeps the brick total exact.
    pub diffuse_shift: u8,
    /// Percent lost on each spread, rounded down, at least 1 while the cell is above zero.
    pub decay_per_100_ticks: u8,
    pub budget_bytes: u32,
    pub spread_period_ticks: u16,
}

/// Owner of the field planes (C14): a store plus per-plane rules. `step` is a no-op while
/// `enabled` is false, and a plane with no rule is stored but never spread.
/// Not saved yet. Spreading crosses brick faces only between bricks that both hold the plane.
#[derive(Debug, Default)]
pub struct PlaneManager {
    pub store: PlaneStore,
    pub rules: [Option<PlaneRule>; Plane::COUNT],
    pub enabled: bool,
    seed: u64,
    fed: u64,
    spread: u64,
}

impl PlaneManager {
    /// The store budget is the sum of the rule budgets; a later rule for the same plane wins.
    pub fn new(rules: impl IntoIterator<Item = PlaneRule>, seed: u64) -> Self {
        let mut table = [None; Plane::COUNT];
        for r in rules {
            table[r.plane as usize] = Some(r);
        }
        let budget = table.iter().flatten().fold(0usize, |n, r| n.saturating_add(r.budget_bytes as usize));
        Self { store: PlaneStore::new(budget), rules: table, enabled: false, seed, fed: 0, spread: 0 }
    }
    pub fn rule_count(&self) -> usize {
        self.rules.iter().flatten().count()
    }
    /// One fixed sim step. Planes in id order, bricks in key order; each brick spreads on its
    /// own seeded phase of the plane's period so bricks do not all work on one tick.
    pub fn step(&mut self, tick: u64) {
        if !self.enabled {
            return;
        }
        for rule in self.rules.into_iter().flatten() {
            let period = u64::from(rule.spread_period_ticks.max(1));
            let seed = self.seed;
            let due: Vec<u32> = self
                .store
                .bricks_with(rule.plane)
                .filter(|b| tick % period == phase(seed, *b, rule.plane) % period)
                .collect();
            for brick in due {
                // Cross-brick faces first, in the fixed side order. Only a neighbour that already
                // holds the plane receives, so spreading never allocates.
                if let Some(mut src) = self.store.data.remove(&(brick, rule.plane)) {
                    for side in 0..6 {
                        let other = neighbour(brick, side);
                        if other == brick {
                            continue;
                        }
                        if let Some(dst) = self.store.data.get_mut(&(other, rule.plane)) {
                            self.spread = self.spread.saturating_add(cross(&mut src, dst, side, rule.diffuse_shift));
                        }
                    }
                    self.store.data.insert((brick, rule.plane), src);
                }
                let Some(cells) = self.store.get_mut(brick, rule.plane) else { continue };
                diffuse(cells, rule.diffuse_shift);
                decay(cells, rule.decay_per_100_ticks);
                if cells.iter().all(|v| *v == 0) {
                    self.store.release(brick, rule.plane);
                }
            }
        }
    }
    /// 0 when the plane is absent or the cell is out of range.
    pub fn sample(&self, brick: u32, p: Plane, cell: usize) -> u8 {
        self.store.get(brick, p).and_then(|d| d.get(cell)).copied().unwrap_or(0)
    }
    /// Adds (saturating) to one cell, allocating the plane on demand. Refused when the plane has
    /// no rule or its own budget is spent; the caller drops the amount.
    pub fn add(&mut self, brick: u32, p: Plane, cell: usize, amount: u8) -> Result<(), PlaneBudgetFull> {
        let rule = self.rules[p as usize].ok_or(PlaneBudgetFull)?;
        if !self.store.mask(brick).has(p) {
            let held = self.store.bricks_with(p).count() * BRICK_CELLS * p.bytes_per_cell();
            if held + BRICK_CELLS * p.bytes_per_cell() > rule.budget_bytes as usize {
                return Err(PlaneBudgetFull);
            }
        }
        let d = self.store.ensure(brick, p)?;
        if let Some(c) = d.get_mut(cell) {
            *c = c.saturating_add(amount);
        }
        Ok(())
    }
    /// Store key and in-brick cell of a world voxel. The key packs the brick coordinate as
    /// x:11 | y:10 | z:11 bits, so it repeats every 16384 voxels across and 8192 up.
    pub fn locate(x: i32, y: i32, z: i32) -> (u32, usize) {
        let (bx, by, bz) = (x.div_euclid(8) as u32, y.div_euclid(8) as u32, z.div_euclid(8) as u32);
        let (cx, cy, cz) = (x.rem_euclid(8) as usize, y.rem_euclid(8) as usize, z.rem_euclid(8) as usize);
        ((bx & 0x7FF) | ((by & 0x3FF) << 11) | ((bz & 0x7FF) << 21), cx + 8 * (cz + 8 * cy))
    }
    /// `add` at a world voxel; counts accepted feeds. A no-op while the manager is off.
    pub fn feed(&mut self, x: i32, y: i32, z: i32, p: Plane, amount: u8) -> Result<(), PlaneBudgetFull> {
        if !self.enabled || amount == 0 {
            return Ok(());
        }
        let (brick, cell) = Self::locate(x, y, z);
        self.add(brick, p, cell, amount)?;
        self.fed = self.fed.saturating_add(1);
        Ok(())
    }
    /// Takes up to `amount` from one world voxel and returns what was taken. Never allocates:
    /// 0 while the manager is off or the brick holds no such plane.
    pub fn draw(&mut self, x: i32, y: i32, z: i32, p: Plane, amount: u8) -> u8 {
        if !self.enabled || amount == 0 {
            return 0;
        }
        let (brick, cell) = Self::locate(x, y, z);
        let Some(c) = self.store.get_mut(brick, p).and_then(|d| d.get_mut(cell)) else { return 0 };
        let taken = amount.min(*c);
        *c -= taken;
        taken
    }
    /// `sample` at a world voxel: 0 when the brick holds no such plane. Reads only.
    pub fn sample_at(&self, x: i32, y: i32, z: i32, p: Plane) -> u8 {
        let (brick, cell) = Self::locate(x, y, z);
        self.sample(brick, p, cell)
    }
    /// Feeds accepted since the world loaded.
    pub fn fed(&self) -> u64 {
        self.fed
    }
    /// Total amount moved across brick faces since the world loaded.
    pub fn spread(&self) -> u64 {
        self.spread
    }
    /// Sum of the rule budgets: the most bytes the store may ever hold.
    pub fn budget_bytes(&self) -> usize {
        self.store.budget
    }
    /// Order-stable FNV-1a hash of every allocated plane (brick key, plane id, bytes). Two runs
    /// with the same seed, feeds and tick count give the same value; an empty store gives the
    /// FNV offset basis. Reads only.
    pub fn digest(&self) -> u64 {
        const PRIME: u64 = 0x0000_0100_0000_01B3;
        let mut h = 0xCBF2_9CE4_8422_2325u64;
        let mut eat = |b: u8| h = (h ^ u64::from(b)).wrapping_mul(PRIME);
        for ((brick, plane), cells) in &self.store.data {
            brick.to_le_bytes().into_iter().for_each(&mut eat);
            eat(*plane as u8);
            cells.iter().copied().for_each(&mut eat);
        }
        h
    }
    /// Sum of every stored cell value.
    pub fn total(&self) -> u64 {
        self.store.data.values().flat_map(|cells| cells.iter()).map(|v| u64::from(*v)).sum()
    }
    /// A switched-on copy of this manager stepped through ticks `0..steps`. The live store is
    /// untouched. Returns the copy's digest, cell total and the most bytes it held.
    fn fork_run(&self, steps: u32) -> (u64, u64, usize) {
        let mut fork = PlaneManager {
            store: PlaneStore {
                masks: self.store.masks.clone(),
                data: self.store.data.clone(),
                bytes: self.store.bytes,
                budget: self.store.budget,
            },
            rules: self.rules,
            enabled: true,
            seed: self.seed,
            fed: self.fed,
            spread: self.spread,
        };
        let mut peak = fork.store.bytes_used();
        for tick in 0..u64::from(steps) {
            fork.step(tick);
            peak = peak.max(fork.store.bytes_used());
        }
        (fork.digest(), fork.total(), peak)
    }
    /// Determinism and budget self-check: runs two independent copies of the current store for
    /// `steps` fixed ticks (at most `PlaneReplay::MAX_STEPS`) and compares them. Reads only.
    pub fn replay(&self, steps: u32) -> PlaneReplay {
        let steps = steps.min(PlaneReplay::MAX_STEPS);
        let (first, total_after, peak_bytes) = self.fork_run(steps);
        let (second, _, _) = self.fork_run(steps);
        PlaneReplay {
            steps,
            same: first == second,
            changed: first != self.digest(),
            digest: first,
            total_before: self.total(),
            total_after,
            peak_bytes,
            within_budget: peak_bytes <= self.store.budget,
        }
    }
}

/// Result of `PlaneManager::replay`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaneReplay {
    pub steps: u32,
    /// Both copies ended with the same digest.
    pub same: bool,
    /// The copies ended different from the live store (something spread or decayed).
    pub changed: bool,
    pub digest: u64,
    pub total_before: u64,
    pub total_after: u64,
    pub peak_bytes: usize,
    pub within_budget: bool,
}

impl PlaneReplay {
    pub const MAX_STEPS: u32 = 4000;
}

/// Key of the brick next to `brick` on `side` (-x, +x, -y, +y, -z, +z), in the packing used by
/// `PlaneManager::locate`; each axis wraps inside its own bit field.
fn neighbour(brick: u32, side: usize) -> u32 {
    let (mut x, mut y, mut z) = (brick & 0x7FF, (brick >> 11) & 0x3FF, brick >> 21);
    let d = if side % 2 == 1 { 1 } else { u32::MAX };
    match side / 2 {
        0 => x = x.wrapping_add(d) & 0x7FF,
        1 => y = y.wrapping_add(d) & 0x3FF,
        _ => z = z.wrapping_add(d) & 0x7FF,
    }
    x | (y << 11) | (z << 21)
}

/// Moves `v >> shift` from each cell on one face of `src` into the touching cell of `dst`,
/// clamped to the room left there, so the two-brick total is exact. Returns the amount moved.
fn cross(src: &mut [u8], dst: &mut [u8], side: usize, shift: u8) -> u64 {
    const N: usize = crate::cell::BRICK_SIZE as usize;
    if src.len() != BRICK_CELLS || dst.len() != BRICK_CELLS || shift >= 8 {
        return 0;
    }
    let shift = shift.max(3);
    // Cell layout of `locate`: x + N * (z + N * y).
    let strides = [1, N * N, N];
    let axis = (side / 2).min(2);
    let (a, b) = (strides[(axis + 1) % 3], strides[(axis + 2) % 3]);
    let (from, to) = if side % 2 == 1 { (N - 1, 0) } else { (0, N - 1) };
    let mut moved = 0u64;
    for i in 0..N {
        for j in 0..N {
            let base = i * a + j * b;
            let (Some(s), Some(d)) = (src.get_mut(base + from * strides[axis]), dst.get_mut(base + to * strides[axis])) else { continue };
            let gift = (*s >> shift).min(255 - *d);
            *s -= gift;
            *d += gift;
            moved += u64::from(gift);
        }
    }
    moved
}

/// Seeded integer mix (splitmix64 finaliser); no wall clock, no global state.
fn phase(seed: u64, brick: u32, p: Plane) -> u64 {
    let mut x = seed ^ (u64::from(brick) << 8) ^ p as u64;
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// Six-neighbour spread inside one brick. With a shift of 3 or more a cell gives away at most
/// 6/8 of itself and can receive at most what brings it to 255, so the total is conserved.
fn diffuse(cells: &mut [u8], shift: u8) {
    const N: usize = crate::cell::BRICK_SIZE as usize;
    if cells.len() != BRICK_CELLS || shift >= 8 {
        return;
    }
    let shift = shift.max(3);
    let mut next = [0u16; BRICK_CELLS];
    for (i, v) in cells.iter().enumerate() {
        let (x, y, z) = (i % N, i / N % N, i / (N * N));
        let gift = u16::from(*v >> shift);
        let mut kept = u16::from(*v);
        // Fixed order: -x, +x, -y, +y, -z, +z.
        let sides = [(x > 0, i.wrapping_sub(1)), (x + 1 < N, i + 1), (y > 0, i.wrapping_sub(N)), (y + 1 < N, i + N),
            (z > 0, i.wrapping_sub(N * N)), (z + 1 < N, i + N * N)];
        for (inside, j) in sides {
            if inside && gift > 0 {
                if let Some(slot) = next.get_mut(j) {
                    *slot += gift;
                    kept -= gift;
                }
            }
        }
        next[i] += kept;
    }
    for (c, n) in cells.iter_mut().zip(next) {
        *c = n.min(255) as u8;
    }
}

fn decay(cells: &mut [u8], percent: u8) {
    if percent == 0 {
        return;
    }
    for c in cells.iter_mut().filter(|c| **c > 0) {
        let lost = (u16::from(*c) * u16::from(percent.min(100)) / 100).max(1);
        *c = (u16::from(*c).saturating_sub(lost)) as u8;
    }
}

/// Sparse plane storage keyed by brick id; empty planes cost nothing.
#[derive(Debug, Default)]
pub struct PlaneStore {
    masks: BTreeMap<u32, PlaneMask>,
    data: BTreeMap<(u32, Plane), Vec<u8>>,
    bytes: usize,
    budget: usize,
}

impl PlaneStore {
    pub fn new(budget_bytes: usize) -> Self {
        Self { budget: budget_bytes, ..Self::default() }
    }
    pub fn mask(&self, brick: u32) -> PlaneMask {
        self.masks.get(&brick).copied().unwrap_or_default()
    }
    pub fn bytes_used(&self) -> usize {
        self.bytes
    }
    /// Bricks that hold plane `p`, in key order.
    pub fn bricks_with(&self, p: Plane) -> impl Iterator<Item = u32> + '_ {
        self.masks.iter().filter(move |(_, m)| m.has(p)).map(|(b, _)| *b)
    }
    /// Allocate (zeroed) if absent; refuses when the budget would be exceeded.
    pub fn ensure(&mut self, brick: u32, p: Plane) -> Result<&mut [u8], PlaneBudgetFull> {
        let size = BRICK_CELLS * p.bytes_per_cell();
        if !self.mask(brick).has(p) {
            if self.bytes + size > self.budget {
                return Err(PlaneBudgetFull);
            }
            self.bytes += size;
            self.masks.entry(brick).or_default().0 |= p.bit();
            self.data.insert((brick, p), vec![0; size]);
        }
        Ok(self.data.get_mut(&(brick, p)).map(|v| v.as_mut_slice()).unwrap_or_default())
    }
    pub fn get(&self, brick: u32, p: Plane) -> Option<&[u8]> {
        self.data.get(&(brick, p)).map(|v| v.as_slice())
    }
    /// Mutable bytes of an allocated plane, if any.
    pub fn get_mut(&mut self, brick: u32, p: Plane) -> Option<&mut [u8]> {
        self.data.get_mut(&(brick, p)).map(|v| v.as_mut_slice())
    }
    /// Free one plane; drops the mask entry when it empties.
    pub fn release(&mut self, brick: u32, p: Plane) {
        if self.data.remove(&(brick, p)).is_some() {
            self.bytes -= BRICK_CELLS * p.bytes_per_cell();
            if let Some(m) = self.masks.get_mut(&brick) {
                m.0 &= !p.bit();
                if m.0 == 0 {
                    self.masks.remove(&brick);
                }
            }
        }
    }
}
