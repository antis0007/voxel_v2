//! Durable build plan: planned cells that complete only when materials are
//! delivered (place) or a removal is committed (deconstruct). Pure state; the
//! world side feeds it observations and delivered counts each fixed step.
use super::{Blueprint, BlockId};
use glam::IVec3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Task {
    Place(BlockId),
    Remove,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Planned {
    pub pos: IVec3,
    pub task: Task,
    pub done: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildPlan {
    cells: Vec<Planned>,
}

impl BuildPlan {
    /// Ghost every non-air cell of `bp` at `origin`.
    pub fn from_blueprint(bp: &Blueprint, origin: IVec3) -> Self {
        let mut cells = Vec::new();
        for i in 0..bp.volume() {
            let b = bp.cells()[i];
            if b != BlockId::Air {
                cells.push(Planned { pos: origin + bp.local(i), task: Task::Place(b), done: false });
            }
        }
        Self { cells }
    }

    /// Mark every cell of a box for removal (deconstruction planner).
    pub fn deconstruct(a: IVec3, b: IVec3) -> Self {
        let (lo, hi) = (a.min(b), a.max(b));
        let mut cells = Vec::new();
        for y in lo.y..=hi.y {
            for z in lo.z..=hi.z {
                for x in lo.x..=hi.x {
                    cells.push(Planned { pos: IVec3::new(x, y, z), task: Task::Remove, done: false });
                }
            }
        }
        Self { cells }
    }

    pub fn cells(&self) -> &[Planned] {
        &self.cells
    }

    pub fn remaining(&self) -> usize {
        self.cells.iter().filter(|c| !c.done).count()
    }

    pub fn is_complete(&self) -> bool {
        self.remaining() == 0
    }

    /// Cancel the plan at a cell; returns whether one was removed.
    pub fn cancel_at(&mut self, pos: IVec3) -> bool {
        let n = self.cells.len();
        self.cells.retain(|c| c.pos != pos);
        self.cells.len() != n
    }

    /// Materials still needed, per block, for unfinished place cells.
    pub fn needed(&self, block: BlockId) -> usize {
        self.cells.iter().filter(|c| !c.done && c.task == Task::Place(block)).count()
    }

    /// Spend up to `delivered` of `block`, completing place cells in order.
    /// `present` reports the world's block at a cell. Returns materials used.
    pub fn deliver(&mut self, block: BlockId, delivered: usize, mut commit: impl FnMut(IVec3, BlockId) -> bool) -> usize {
        let mut used = 0;
        for c in self.cells.iter_mut() {
            if used >= delivered {
                break;
            }
            if !c.done && c.task == Task::Place(block) && commit(c.pos, block) {
                c.done = true;
                used += 1;
            }
        }
        used
    }

    /// Complete removals the world committed; returns how many finished.
    pub fn commit_removals(&mut self, mut remove: impl FnMut(IVec3) -> bool) -> usize {
        let mut n = 0;
        for c in self.cells.iter_mut() {
            if !c.done && c.task == Task::Remove && remove(c.pos) {
                c.done = true;
                n += 1;
            }
        }
        n
    }
}
