//! Isolated cellular region: exact cells, ordered ingress and delayed publication.
//! No conversion back into the eight-level legacy water map or ordinary saves.
mod backend;
mod checkpoint;
mod ingress;
mod ownership;
pub use ingress::{EditOutcome, EditStatus, StepResult};
use crate::world::{BlockId, World};
use engine_sim::{Cell, StepStats};
use glam::IVec3;
use std::{collections::VecDeque, sync::Arc};

pub const EDGE: i32 = 8;
pub const CELLS: usize = 512;
pub const COMMAND_CAPACITY: usize = 128;
pub const COMMANDS_PER_TICK: usize = 32;

pub fn local(index: usize) -> IVec3 {
    IVec3::new(
        (index % 8) as i32,
        (index / 64) as i32,
        ((index / 8) % 8) as i32,
    )
}

#[derive(Clone)]
pub struct Snapshot {
    pub origin: IVec3,
    /// S[0] is the imported state; S[n] is after cellular tick n.
    pub tick: u64,
    /// Last command resolved, including conflicts and no-op writes.
    pub applied_sequence: u64,
    pub cells: Box<[Cell; CELLS]>,
    pub hash: u64,
    pub stats: StepStats,
}

impl Snapshot {
    /// FNV-1a over the bytes of all cells in index order.
    pub fn cells_digest(&self) -> u64 {
        let mut h: u64 = 0xcbf29ce484222325;
        for cell in self.cells.iter() {
            for b in bytemuck::bytes_of(cell) {
                h = (h ^ u64::from(*b)).wrapping_mul(0x100000001b3);
            }
        }
        h
    }
    pub fn contains(&self, p: IVec3) -> bool {
        p.cmpge(self.origin).all() && p.cmplt(self.origin + IVec3::splat(EDGE)).all()
    }
    pub fn cell(&self, p: IVec3) -> Option<Cell> {
        if self.contains(p) {
            let q = p - self.origin;
            Some(self.cells[(q.x + 8 * q.z + 64 * q.y) as usize])
        } else if p.cmpge(self.origin - IVec3::ONE).all()
            && p.cmple(self.origin + IVec3::splat(EDGE)).all()
        {
            Some(Cell::filled(BlockId::Bedrock as u8))
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Command {
    pub sequence: u64,
    pub submitted_player_tick: u64,
    pub earliest_ca_tick: u64,
    pub at: IVec3,
    pub cell: Cell,
    pub expected: Option<Cell>,
}

/// A result is usable only under its actual tick. An asynchronous backend must
/// return unavailable before mutation when it cannot meet this exact request.
pub trait CaBackend {
    fn advance(&mut self, tick: u64, commands: &[Command]) -> Result<StepResult, String>;
}

pub struct Region {
    backend: backend::Cpu,
    gpu: Option<backend::gpu::Gpu>,
    pending: VecDeque<Command>,
    results: VecDeque<Arc<Snapshot>>,
    pub published: Arc<Snapshot>,
    pub completed: u64,
    next_sequence: u64,
    outcomes: VecDeque<EditOutcome>,
    owned: std::collections::BTreeMap<u64, ownership::Claim>,
    inventory_bound: bool,
    pub(crate) tool_slot: usize,
    pub(crate) tool_after: u64,
    pub prelaunch: bool,
    pub stats: CaStallStats,
}

/// Maximum player steps a pending GPU result may pause the clock under prelaunch.
pub const PRELAUNCH_MAX_STALL_PLAYER_STEPS: u32 = 4;

/// Not saved. Counters for the prelaunch mode.
#[derive(Clone, Copy, Default)]
pub struct CaStallStats {
    pub prelaunched: u64,
    pub waited_steps: u64,
    pub max_wait: u32,
    pub streak: u32,
}

impl Region {
    /// Prelaunch stamps edits two ticks ahead on both backends and starts the
    /// next GPU job right after a tick is taken. Off by default.
    pub fn set_prelaunch(&mut self, on: bool) {
        self.prelaunch = on;
    }

    pub fn import(world: &World, origin: IVec3) -> Result<Self, String> {
        let (backend, initial) = backend::Cpu::import(world, origin)?;
        let published = Arc::new(initial);
        Ok(Self {
            backend,
            gpu: None,
            pending: VecDeque::with_capacity(COMMAND_CAPACITY),
            results: VecDeque::from([published.clone()]),
            published,
            completed: 0,
            next_sequence: 1,
            outcomes: VecDeque::with_capacity(COMMAND_CAPACITY),
            owned: Default::default(),
            inventory_bound: false,
            tool_slot: 0,
            tool_after: 0,
            prelaunch: false,
            stats: CaStallStats::default(),
        })
    }

    /// Imports a region whose clock matches a session already at `player_tick`:
    /// the delayed snapshot history (due..=completed) holds the imported state.
    pub fn import_at(world: &World, origin: IVec3, player_tick: u64) -> Result<Self, String> {
        let completed = player_tick / engine_core::time::PLAYER_STEPS_PER_CA;
        if completed > u64::from(u32::MAX) {
            return Err("CPU region clock out of range".into());
        }
        let (backend, initial) = backend::Cpu::import_at(world, origin, completed)?;
        let due = completed.saturating_sub(2);
        let results: VecDeque<Arc<Snapshot>> = (due..=completed)
            .map(|tick| Arc::new(Snapshot { tick, ..initial.clone() }))
            .collect();
        let published = results.front().cloned().ok_or("missing imported CPU snapshot")?;
        let mut region = Self::import(world, origin)?;
        region.backend = backend;
        region.results = results;
        region.published = published;
        region.completed = completed;
        Ok(region)
    }

    /// Failure means *not accepted*: caller retains the action and its resources.
    /// Accepted commands beyond the per-tick quota stay FIFO, without coalescing.
    pub fn submit(&mut self, player_tick: u64, at: IVec3, cell: Cell) -> Result<Command, String> {
        self.enqueue(player_tick, at, cell, None)
    }

    fn enqueue(&mut self, player_tick: u64, at: IVec3, cell: Cell, expected: Option<Cell>) -> Result<Command, String> {
        if player_tick / engine_core::time::PLAYER_STEPS_PER_CA != self.completed {
            return Err("edit submitted under a different CPU clock".into());
        }
        if !self.published.contains(at) {
            return Err("edit outside CPU region (halo is immutable)".into());
        }
        backend::validate(cell)?;
        if self.pending.len() + self.outcomes.len() == COMMAND_CAPACITY {
            return Err("CPU command/outcome capacity full; consume results or advance before retrying".into());
        }
        let next = self
            .next_sequence
            .checked_add(1)
            .ok_or("command sequence exhausted")?;
        // Both backends seal the due CA batch before its player step. GPU
        // readiness can span frames; submissions must not gain a CPU-only slot.
        let next_player = player_tick.checked_add(1).ok_or("player tick exhausted")?;
        let sealed = next_player % engine_core::time::PLAYER_STEPS_PER_CA == 0
            || self.gpu.as_ref().is_some_and(|gpu| gpu.is_staging());
        let offset = if sealed || self.prelaunch { 2 } else { 1 };
        let earliest_ca_tick = self.completed.checked_add(offset).ok_or("CA tick exhausted")?;
        let command = Command {
            sequence: self.next_sequence,
            submitted_player_tick: player_tick,
            earliest_ca_tick,
            at,
            cell,
            expected,
        };
        self.pending.push_back(command);
        self.next_sequence = next;
        Ok(command)
    }

    /// True once a prelaunch wait has outlasted the soft stall bound.
    pub fn stall_exceeded(&self) -> bool {
        self.prelaunch && self.stats.streak > PRELAUNCH_MAX_STALL_PLAYER_STEPS
    }

    pub fn ready(&mut self, tick: u64) -> Result<bool, String> {
        if self.completed.checked_add(1) != Some(tick) {
            return Err("out-of-order CA tick".into());
        }
        u32::try_from(tick - 1).map_err(|_| "CPU kernel tick exhausted")?;
        let due = tick.saturating_sub(2);
        if !self.results.iter().any(|s| s.tick == due) {
            return Err(format!("authority stalled: missing CA snapshot {due}"));
        }
        let ready = match self.gpu.as_mut() {
            Some(gpu) => gpu.ready(&self.backend, tick, self.pending.iter().take(COMMANDS_PER_TICK)
                .take_while(|command| command.earliest_ca_tick <= tick).copied()),
            None => Ok(true),
        };
        match &ready {
            Ok(false) => {
                self.stats.waited_steps += 1;
                self.stats.streak += 1;
                self.stats.max_wait = self.stats.max_wait.max(self.stats.streak);
            }
            _ => self.stats.streak = 0,
        }
        ready
    }

    fn commands_for(&self, tick: u64) -> Vec<Command> {
        self.pending.iter().take(COMMANDS_PER_TICK)
            .take_while(|c| c.earliest_ca_tick <= tick).copied().collect()
    }

    pub fn enable_gpu(&mut self) -> Result<(), String> {
        if self.gpu.is_some() { return Err("GPU backend already active".into()); }
        self.gpu = Some(pollster::block_on(backend::gpu::Gpu::new(&self.backend))?);
        Ok(())
    }

    pub fn advance(&mut self, tick: u64) -> Result<(), String> {
        if !self.ready(tick)? { return Err("GPU result is still pending".into()); }
        let due = tick.saturating_sub(2);
        // Check the deadline BEFORE advancing authority or consuming commands.
        let published = self
            .results
            .iter()
            .find(|s| s.tick == due)
            .cloned()
            .ok_or_else(|| format!("authority stalled: missing CA snapshot {due}"))?;
        let result = if let Some(gpu) = self.gpu.as_mut() {
            let (backend, result) = gpu.take()?;
            self.backend = backend;
            result
        } else {
            let commands = self.commands_for(tick);
            self.backend.advance(tick, &commands)?
        };
        self.pending.drain(..result.outcomes.len());
        self.completed = tick;
        self.published = published;
        while self.results.front().is_some_and(|s| s.tick < due) {
            self.results.pop_front();
        }
        self.outcomes.extend(result.outcomes);
        self.results.push_back(Arc::new(result.snapshot));
        if self.prelaunch {
            let next = tick + 1;
            let commands = self.commands_for(next);
            if let Some(gpu) = self.gpu.as_mut() {
                // Ok(false) just means the job is in flight; errors resurface in ready().
                if gpu.ready(&self.backend, next, commands.into_iter()).is_ok() {
                    self.stats.prelaunched += 1;
                }
            }
        }
        Ok(())
    }

    pub fn summary(&self) -> String {
        let latest = self.results.back().unwrap_or(&self.published);
        format!(
            "\"ca_completed\":{},\"ca_published\":{},\"ca_applied_sequence\":{},\"ca_visible_sequence\":{},\"ca_pending\":{},\"ca_hash\":\"{:016x}\",\"ca_stalled_blocks\":{},\"ca_outcomes\":{},\"ca_owned\":{},\"ca_inventory_bound\":{},\"ca_prelaunched\":{},\"ca_wait_steps\":{},\"ca_max_wait\":{},\"ca_stall_exceeded\":{}",
            self.completed,
            self.published.tick,
            latest.applied_sequence,
            self.published.applied_sequence,
            self.pending.len(),
            latest.hash,
            latest.stats.stalled_blocks,
            self.outcomes.len(),
            self.owned.len(),
            self.inventory_bound,
            self.stats.prelaunched,
            self.stats.waited_steps,
            self.stats.max_wait,
            self.stall_exceeded()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::headless::region_probe;

    #[test]
    fn same_seed_same_hash() {
        let a = region_probe(7, 16, false).expect("probe a");
        let b = region_probe(7, 16, false).expect("probe b");
        assert_eq!(a.hash, b.hash);
    }

    #[test]
    fn submit_past_capacity_fails() {
        let world = crate::headless::Session::new(
            crate::world::WorldType::Superflat, engine_core::VoxelScalePreset::OneMeter, 1, None).world;
        let mut r = Region::import(&world, IVec3::ZERO).expect("import");
        for _ in 0..COMMAND_CAPACITY {
            r.submit(0, local(0), Cell::filled(BlockId::Stone as u8)).expect("within capacity");
        }
        assert!(r.submit(0, local(0), Cell::filled(BlockId::Stone as u8)).is_err());
    }

    #[test]
    fn prelaunch_stall_bounded() {
        let p = region_probe(7, 16, true).expect("probe");
        assert!(p.max_wait <= PRELAUNCH_MAX_STALL_PLAYER_STEPS && !p.stall_exceeded);
    }
}
