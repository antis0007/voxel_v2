//! Powders on the integer kernel (ENG-SIM-10, slice 1), behind the `kernel_powders` world rule.
//!
//! A sparse `engine_sim::BrickStore` mirrors the chunks within `RING` of a player. One chunk in
//! from its edge the kernel moves loose powders and the legacy rule never does; everywhere else,
//! and for every other material, the legacy rules stay in charge. A kernel tick is import, step,
//! export, in that order on the simulation thread, so the store has one writer and so has every
//! powder cell:
//!
//! - import reads the bricks the world changed since their last read, and the bricks next to
//!   awake ones, one chunk source at a time;
//! - the step runs only blocks whose eight cells are mirrored;
//! - export writes the powders the step moved through `World::set_many`.
//!
//! The world grid stays the saved state and what every other system reads. Nothing here reaches
//! a save, so switching the rule off just drops the mirror.
mod export;
mod lens;

pub(crate) use lens::owned;

use super::residency::Residency;
use crate::fast_hash::FastMap;
use crate::world::World;
use engine_sim::{BRICK_CELLS, BRICK_SIZE, BRICKS_PER_AXIS, BrickCoord, BrickStore, Cell, brick_and_cell, split_voxel};
use glam::{IVec3, Vec3};

/// Chunks around each player the store may mirror. Powders one chunk inside this are the
/// kernel's, so every brick next to a kernel powder can itself be mirrored.
const RING: i32 = 6;
/// Pool limit: 8,192 bricks of 4 KiB is 32 MiB. The pool only grows to what is mirrored.
const CAPACITY: u32 = 8192;
/// Awake bricks stepped per tick, 131,072 cells. The legacy cap is 8,192 cells per tick, but a
/// legacy cell costs map probes and a world write where a kernel cell costs a few compares.
const STEP_BRICKS: usize = 256;
/// Bricks read for the first time per tick. Reading a brick again because the world changed it
/// is not capped: stepping on a stale brick would only have its moves refused at export.
const IMPORT_BRICKS: usize = 512;
/// Ticks between sweeps that drop chunks with nothing awake nearby.
const COLLECT_TICKS: u32 = 256;

/// Running counts, printed with `VOXEL_KERNEL_POWDERS_LOG=1`.
#[derive(Clone, Copy, Debug, Default)]
struct Stats {
    ticks: u64,
    imported: u64,
    /// Powder cells written to the world.
    moved: u64,
    /// Moves the world refused or the mirror got wrong; the bricks were read again.
    cancelled: u64,
    /// Cells a failed write could not put back. Should stay zero.
    lost: u64,
}

pub(crate) struct Field {
    on: bool,
    store: BrickStore,
    /// Bricks read from the world, one mask per chunk. An all-empty brick is mirrored but not stored.
    mirrored: FastMap<IVec3, u64>,
    /// Bricks to read again before the next step: the world wrote into them.
    stale: FastMap<IVec3, u64>,
    /// Bricks the step may have changed and the world has not been told about.
    unexported: FastMap<IVec3, u64>,
    /// Bricks holding a powder the legacy scheduler woke.
    claims: FastMap<IVec3, u64>,
    /// Player chunks the ring is built around.
    centers: Vec<IVec3>,
    /// The pool ran out during an import; sweep before the next one.
    pool_full: bool,
    stats: Stats,
    // Reused per tick.
    order: Vec<IVec3>,
    woken: Vec<BrickCoord>,
    held: Vec<BrickCoord>,
    skipped: Vec<IVec3>,
    plan: export::Plan,
}

impl Default for Field {
    fn default() -> Self {
        Self {
            on: false,
            store: BrickStore::new(CAPACITY),
            mirrored: FastMap::default(),
            stale: FastMap::default(),
            unexported: FastMap::default(),
            claims: FastMap::default(),
            centers: Vec::new(),
            pool_full: false,
            stats: Stats::default(),
            order: Vec::new(),
            woken: Vec::new(),
            held: Vec::new(),
            skipped: Vec::new(),
            plan: export::Plan::default(),
        }
    }
}

/// `VOXEL_KERNEL_POWDERS=1` plays every world with the rule on, for captures and headless runs.
fn forced() -> bool {
    static FORCED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FORCED.get_or_init(|| std::env::var("VOXEL_KERNEL_POWDERS").is_ok_and(|v| v == "1"))
}

fn logging() -> bool {
    static LOG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *LOG.get_or_init(|| std::env::var("VOXEL_KERNEL_POWDERS_LOG").is_ok_and(|v| v == "1"))
}

fn near(centers: &[IVec3], chunk: IVec3, radius: i32) -> bool {
    centers.iter().any(|&c| (chunk - c).abs().max_element() <= radius)
}

/// Brick coordinate, in bricks, of a world cell.
fn brick_coord(p: IVec3) -> IVec3 {
    IVec3::new(p.x.div_euclid(BRICK_SIZE), p.y.div_euclid(BRICK_SIZE), p.z.div_euclid(BRICK_SIZE))
}

/// Chunk and brick index of a brick coordinate.
fn brick_at(coord: IVec3) -> (IVec3, u8) {
    let per = BRICKS_PER_AXIS;
    let chunk = IVec3::new(coord.x.div_euclid(per), coord.y.div_euclid(per), coord.z.div_euclid(per));
    let local = coord - chunk * per;
    (chunk, (local.x + per * (local.z + per * local.y)) as u8)
}

/// Every brick within one of `brick`, itself included.
fn around(chunk: IVec3, brick: u8) -> impl Iterator<Item = (IVec3, u8)> {
    let center = brick_coord(lens::cell_at(chunk, brick, 0));
    (0..27).map(move |i| brick_at(center + IVec3::new(i % 3 - 1, i / 9 - 1, i / 3 % 3 - 1)))
}

/// The one to eight bricks a block's cells lie in.
fn block_bricks(anchor: IVec3) -> impl Iterator<Item = (IVec3, u8)> {
    let lo = brick_coord(anchor);
    let span = brick_coord(anchor + IVec3::ONE) - lo;
    let corners = if span == IVec3::ZERO { 1 } else { 8 };
    (0..corners)
        .map(|i| IVec3::new(i & 1, i >> 2, (i >> 1) & 1))
        .filter(move |d| d.cmple(span).all())
        .map(move |d| brick_at(lo + d))
}

impl Field {
    fn in_ring(&self, chunk: IVec3) -> bool {
        near(&self.centers, chunk, RING)
    }

    /// Chunks whose powders are the kernel's.
    fn interior(&self, chunk: IVec3) -> bool {
        near(&self.centers, chunk, RING - 1)
    }

    fn is_mirrored(&self, chunk: IVec3, brick: u8) -> bool {
        self.mirrored.get(&chunk).is_some_and(|mask| mask >> brick & 1 != 0)
    }

    fn mark_stale(&mut self, chunk: IVec3, brick: u8) {
        *self.stale.entry(chunk).or_insert(0) |= 1 << brick;
    }

    /// The legacy step asks this for every woken powder cell. True when the cell is the kernel's:
    /// the caller must then leave it where it is.
    pub(crate) fn claim(&mut self, p: IVec3) -> bool {
        let (chunk, local) = split_voxel(p);
        if !self.on || !self.interior(chunk) {
            return false;
        }
        *self.claims.entry(chunk).or_insert(0) |= 1 << brick_and_cell(local).0;
        true
    }

    /// Cells the world committed, from `World::publish_changes`. Their mirrored bricks are read
    /// again before the next step. Water moving through a mirrored brick lands here too and the
    /// second read finds nothing changed.
    pub(crate) fn world_changed(&mut self, cells: &[IVec3]) {
        if self.mirrored.is_empty() {
            return;
        }
        let mut last = (IVec3::MAX, 0);
        for &p in cells {
            let (chunk, local) = split_voxel(p);
            if chunk != last.0 {
                last = (chunk, self.mirrored.get(&chunk).copied().unwrap_or(0));
            }
            let bit = 1 << brick_and_cell(local).0;
            if last.1 & bit != 0 {
                *self.stale.entry(chunk).or_insert(0) |= bit;
            }
        }
    }

    /// Follow the players. A chunk that left the ring or changed sides of the ownership line is
    /// dropped; if it is still needed it is read again with the right owner for its powders.
    fn set_ring(&mut self, world: &mut World, centers: &[IVec3]) {
        if self.centers == centers {
            return;
        }
        let old = std::mem::replace(&mut self.centers, centers.to_vec());
        self.order.clear();
        self.order.extend(self.mirrored.keys().chain(self.claims.keys()).copied());
        for i in 0..self.order.len() {
            let chunk = self.order[i];
            if !self.in_ring(chunk) || near(&old, chunk, RING - 1) != self.interior(chunk) {
                self.release(world, chunk);
            }
        }
    }

    /// Stop mirroring a chunk. Powders the kernel was still moving, and claims it had not read
    /// yet, go back on the legacy wake list, so whichever model owns them next picks them up.
    fn release(&mut self, world: &mut World, chunk: IVec3) {
        let mut dirty = self.store.dirty_mask(chunk);
        while dirty != 0 {
            let brick = dirty.trailing_zeros() as u8;
            dirty &= dirty - 1;
            for (i, cell) in self.store.brick_cells(chunk, brick).unwrap_or_default().iter().enumerate() {
                if lens::is_powder(*cell) {
                    world.activity.wake(lens::cell_at(chunk, brick, i));
                }
            }
        }
        let mut claimed = self.claims.remove(&chunk).unwrap_or(0);
        while claimed != 0 {
            let brick = claimed.trailing_zeros() as u8;
            claimed &= claimed - 1;
            for i in 0..BRICK_CELLS {
                world.activity.wake(lens::cell_at(chunk, brick, i));
            }
        }
        self.store.remove_chunk(chunk);
        self.mirrored.remove(&chunk);
        self.stale.remove(&chunk);
        self.unexported.remove(&chunk);
    }

    fn release_all(&mut self, world: &mut World) {
        self.order.clear();
        self.order.extend(self.mirrored.keys().chain(self.claims.keys()).copied());
        for i in 0..self.order.len() {
            let chunk = self.order[i];
            self.release(world, chunk);
        }
        self.centers.clear();
    }

    /// Read one brick from the world into the store. `Some(changed)`, or `None` when it has to
    /// wait: outside the ring, source not ready, or the pool is full.
    fn import(&mut self, world: &World, sources: &mut Residency, chunk: IVec3, brick: u8) -> Option<bool> {
        if !self.in_ring(chunk) {
            return None;
        }
        let mut cells = [Cell::EMPTY; BRICK_CELLS];
        if !lens::read_brick(world, sources, chunk, brick, self.interior(chunk), &mut cells) {
            return None;
        }
        match self.store.import_brick(chunk, brick, &cells) {
            Ok(changed) => {
                *self.mirrored.entry(chunk).or_insert(0) |= 1 << brick;
                self.stats.imported += 1;
                Some(changed)
            }
            Err(_) => {
                self.pool_full = true;
                None
            }
        }
    }

    /// Turn claims into work: the claimed brick is read, and so is every mirrored brick around
    /// it, since the edit that woke the powder is within a cell of it. `refresh` then wakes it.
    fn take_claims(&mut self) {
        self.woken.clear();
        let mut claims = std::mem::take(&mut self.claims);
        let mut list: Vec<(IVec3, u64)> = claims.drain().collect();
        list.sort_unstable_by_key(|(c, _)| (c.z, c.y, c.x));
        for (chunk, mut mask) in list {
            while mask != 0 {
                let brick = mask.trailing_zeros() as u8;
                mask &= mask - 1;
                self.woken.push(BrickCoord { chunk, brick, scale: engine_sim::Scale::FINEST });
                self.mark_stale(chunk, brick);
                for (c, b) in around(chunk, brick) {
                    if self.is_mirrored(c, b) {
                        self.mark_stale(c, b);
                    }
                }
            }
        }
        self.claims = claims;
    }

    /// Read every stale brick. One that changed wakes itself and its neighbours; one that cannot
    /// be read now is no longer mirrored, so no block reads it until it is.
    fn refresh(&mut self, world: &World, sources: &mut Residency, budget: &mut usize) {
        self.order.clear();
        self.order.extend(self.stale.keys().copied());
        self.order.sort_unstable_by_key(|c| (c.z, c.y, c.x));
        for i in 0..self.order.len() {
            let chunk = self.order[i];
            let mut mask = self.stale.remove(&chunk).unwrap_or(0);
            while mask != 0 {
                let brick = mask.trailing_zeros() as u8;
                mask &= mask - 1;
                let was = self.is_mirrored(chunk, brick);
                // Only a claimed brick is new here; over the budget its claim waits a tick.
                if !was && *budget == 0 {
                    continue;
                }
                *budget -= usize::from(!was);
                match self.import(world, sources, chunk, brick) {
                    Some(true) if was => {
                        for (c, b) in around(chunk, brick) {
                            self.store.wake(c, b);
                        }
                    }
                    Some(_) => {}
                    None => {
                        if let Some(bits) = self.mirrored.get_mut(&chunk) {
                            *bits &= !(1 << brick);
                        }
                    }
                }
            }
        }
        // A claimed brick that could not be read keeps its claim.
        for i in 0..self.woken.len() {
            let b = self.woken[i];
            if self.is_mirrored(b.chunk, b.brick) {
                self.store.wake(b.chunk, b.brick);
            } else if self.interior(b.chunk) {
                *self.claims.entry(b.chunk).or_insert(0) |= 1 << b.brick;
            }
        }
    }

    /// Mirror the bricks around every awake brick, so its blocks can run next tick.
    fn prefetch(&mut self, world: &World, sources: &mut Residency, budget: &mut usize) {
        self.order.clear();
        self.order.extend_from_slice(self.store.awake_chunks());
        self.order.sort_unstable_by_key(|c| (c.z, c.y, c.x));
        for i in 0..self.order.len() {
            let chunk = self.order[i];
            let mut dirty = self.store.dirty_mask(chunk);
            while dirty != 0 {
                let brick = dirty.trailing_zeros() as u8;
                dirty &= dirty - 1;
                for (c, b) in around(chunk, brick) {
                    if self.is_mirrored(c, b) {
                        continue;
                    }
                    if *budget == 0 {
                        return;
                    }
                    if self.import(world, sources, c, b).is_some() {
                        *budget -= 1;
                    }
                }
            }
        }
    }

    /// Forget chunks with nothing awake in or next to them. Their powders are at rest in the
    /// world grid, and a later wake reads them again.
    fn collect(&mut self) {
        self.pool_full = false;
        let awake = self.store.awake_chunks();
        self.order.clear();
        self.order.extend(
            self.mirrored.keys().copied().filter(|&c| !awake.iter().any(|&a| (c - a).abs().max_element() <= 1)),
        );
        for chunk in &self.order {
            self.store.remove_chunk(*chunk);
            self.mirrored.remove(chunk);
            self.stale.remove(chunk);
        }
    }

    /// Past the quota, step a window of the awake bricks that moves on every tick, so each one
    /// is stepped at the same reduced rate. The rest sleep through this tick and are woken after.
    fn hold_over_quota(&mut self, kernel_tick: u32) {
        if self.store.active_bricks() <= STEP_BRICKS {
            return;
        }
        let all = self.store.take_all_dirty();
        let start = (kernel_tick as usize).wrapping_mul(STEP_BRICKS) % all.len();
        for (i, b) in all.iter().enumerate() {
            if (i + all.len() - start) % all.len() < STEP_BRICKS {
                self.store.wake(b.chunk, b.brick);
            } else {
                self.held.push(*b);
            }
        }
    }

    /// One kernel tick over the awake bricks. A block with a cell in a brick that is not
    /// mirrored is left alone, so the kernel never reads empty space where the world has matter.
    /// Returns whether any block changed.
    fn step(&mut self, seed: u32, kernel_tick: u32) -> bool {
        let mirrored = &self.mirrored;
        let last = std::cell::Cell::new((IVec3::MAX, 0u64));
        let has = |(chunk, brick): (IVec3, u8)| {
            let (cached, mut mask) = last.get();
            if cached != chunk {
                mask = mirrored.get(&chunk).copied().unwrap_or(0);
                last.set((chunk, mask));
            }
            mask >> brick & 1 != 0
        };
        let skipped = std::cell::RefCell::new(std::mem::take(&mut self.skipped));
        let stats = engine_sim::step_skipping(&mut self.store, &engine_content::SIM_RULES, seed, kernel_tick, |anchor| {
            let ready = block_bricks(anchor).all(|brick| has(brick));
            if !ready {
                skipped.borrow_mut().push(anchor);
            }
            !ready
        });
        self.skipped = skipped.into_inner();
        stats.changed_blocks != 0
    }

    /// Keep awake what this tick could not step: bricks over the quota, and bricks with a block
    /// that waits for a neighbour inside the ring. A block that reaches past the ring never runs
    /// and holds no kernel powder, so it keeps nothing awake.
    fn rewake(&mut self) {
        for b in self.held.drain(..) {
            self.store.wake(b.chunk, b.brick);
        }
        for i in 0..self.skipped.len() {
            let anchor = self.skipped[i];
            if block_bricks(anchor).all(|(chunk, _)| self.in_ring(chunk)) {
                for (chunk, brick) in block_bricks(anchor) {
                    self.store.wake(chunk, brick);
                }
            }
        }
        self.skipped.clear();
    }

    fn tick(&mut self, world: &mut World, sources: &mut Residency, ca_tick: u64, body: (Vec3, Vec3)) {
        let Some(kernel_tick) = ca_tick.checked_sub(1).and_then(|t| u32::try_from(t).ok()) else { return };
        // A tick whose export had to wait is finished first: the mirror is never two ticks ahead.
        if !self.unexported.is_empty() && !self.export(world, sources, body) {
            return;
        }
        let mut budget = IMPORT_BRICKS;
        self.take_claims();
        self.refresh(world, sources, &mut budget);
        self.prefetch(world, sources, &mut budget);
        if self.pool_full || kernel_tick % COLLECT_TICKS == 0 {
            self.collect();
        }
        if self.store.active_bricks() == 0 {
            return;
        }
        self.stats.ticks += 1;
        self.hold_over_quota(kernel_tick);
        if self.step(world.seed, kernel_tick) {
            for &chunk in self.store.awake_chunks() {
                *self.unexported.entry(chunk).or_insert(0) |= self.store.dirty_mask(chunk);
            }
            self.rewake();
            self.export(world, sources, body);
        } else {
            self.rewake();
        }
        if logging() && self.stats.ticks % 120 == 0 {
            eprintln!(
                "[kernel-powders] tick={kernel_tick} awake={} bricks={} chunks={} {:?}",
                self.store.active_bricks(),
                self.store.bricks_in_use(),
                self.mirrored.len(),
                self.stats
            );
        }
    }
}

/// One player step. The rule is read here, so `/gamerule kernelPowders` takes effect on the next
/// step; a kernel tick runs on the cellular clock, every `PLAYER_STEPS_PER_CA` steps.
pub(super) fn update(
    world: &mut World,
    sources: &mut Residency,
    tick: engine_core::time::TickId,
    centers: &[IVec3],
    player: &crate::player::Player,
) {
    let on = world.rules.kernel_powders || forced();
    if !on && !world.kernel_powders.on {
        return;
    }
    // The field is taken out while it works on the world it lives in.
    let mut field = std::mem::take(&mut world.kernel_powders);
    field.on = on;
    if !on {
        field.release_all(world);
    } else {
        field.set_ring(world, centers);
        if let Some(ca_tick) = tick.cellular_tick() {
            let body = crate::world::player_aabb(player.pos, world.voxel_scale, player.scale, player.crouch_t);
            field.tick(world, sources, ca_tick, body);
        }
    }
    world.kernel_powders = field;
}
