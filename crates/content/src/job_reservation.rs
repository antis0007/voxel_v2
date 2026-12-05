//! Pure reservation bookkeeping for builder/filler jobs: planned cells and held materials.
//! Not serialized. `cancel` frees everything a job holds and is idempotent.
use std::collections::BTreeMap;

pub type JobId = u32;
pub type ResourceId = u32;
pub type Cell = (i32, i32, i32);

#[derive(Default, Debug, Clone)]
pub struct JobReservations {
    cells: BTreeMap<Cell, JobId>,
    materials: BTreeMap<(JobId, ResourceId), u32>,
}

impl JobReservations {
    pub fn reserve_cell(&mut self, job: JobId, cell: Cell) -> bool {
        if self.cells.contains_key(&cell) {
            return false;
        }
        self.cells.insert(cell, job);
        true
    }

    /// Holds `amount` of a resource for the job; refused if the job already holds that resource.
    pub fn reserve_material(&mut self, job: JobId, res: ResourceId, amount: u32) -> bool {
        if amount == 0 || self.materials.contains_key(&(job, res)) {
            return false;
        }
        self.materials.insert((job, res), amount);
        true
    }

    /// Frees all holds of the job; returns the unused materials.
    pub fn cancel(&mut self, job: JobId) -> Vec<(ResourceId, u32)> {
        self.cells.retain(|_, j| *j != job);
        let keys: Vec<_> = self.materials.range((job, 0)..=(job, ResourceId::MAX)).map(|(k, _)| *k).collect();
        keys.into_iter().filter_map(|k| self.materials.remove(&k).map(|n| (k.1, n))).collect()
    }

    /// Number of cells and held material entries a job holds.
    pub fn held_by(&self, job: JobId) -> (usize, usize) {
        let cells = self.cells.values().filter(|j| **j == job).count();
        let mats = self.materials.range((job, 0)..=(job, ResourceId::MAX)).count();
        (cells, mats)
    }

    /// Marks a planned cell built, consuming one unit of `res` if given.
    pub fn complete_cell(&mut self, job: JobId, cell: Cell, res: Option<ResourceId>) -> bool {
        if self.cells.get(&cell) != Some(&job) {
            return false;
        }
        if let Some(r) = res {
            match self.materials.get_mut(&(job, r)) {
                Some(n) if *n > 1 => *n -= 1,
                Some(_) => {
                    self.materials.remove(&(job, r));
                }
                None => return false,
            }
        }
        self.cells.remove(&cell);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_is_idempotent() {
        let mut r = JobReservations::default();
        assert!(r.reserve_cell(1, (0, 0, 0)));
        assert!(!r.reserve_cell(2, (0, 0, 0)));
        assert!(r.reserve_material(1, 5, 3));
        assert_eq!(r.cancel(1), vec![(5, 3)]);
        assert!(r.cancel(1).is_empty());
        assert!(r.reserve_cell(2, (0, 0, 0)));
    }
}
