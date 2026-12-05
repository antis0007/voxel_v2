//! Pure pulse parts: observer edge detection and piston push/pull planning.
//! Not yet called from the tick; callers supply a snapshot of the line of blocks.

/// Most blocks one piston may push in a line.
pub const PUSH_LIMIT: usize = 12;

/// Observer: emits a one-tick pulse when the watched value changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Observer {
    pub last: Option<u32>,
}

impl Observer {
    /// Returns true for one tick when `seen` differs from the previous sample.
    pub fn step(&mut self, seen: u32) -> bool {
        let fire = self.last.is_some_and(|l| l != seen);
        self.last = Some(seen);
        fire
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cell { Empty, Movable, Fixed }

/// Count blocks to push along `line` (first = cell in front of the head).
/// None when blocked by a fixed block or the chain exceeds `PUSH_LIMIT`.
pub fn push_plan(line: &[Cell]) -> Option<usize> {
    let mut n = 0;
    for c in line {
        match c {
            Cell::Empty => return Some(n),
            Cell::Fixed => return None,
            Cell::Movable => {
                n += 1;
                if n > PUSH_LIMIT {
                    return None;
                }
            }
        }
    }
    // Line ends in open space past the snapshot.
    (n <= PUSH_LIMIT).then_some(n)
}

/// Pull (sticky) moves only the one block adjacent to the head, if movable.
pub fn pull_plan(adjacent: Cell) -> bool {
    adjacent == Cell::Movable
}
