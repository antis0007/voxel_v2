//! Rule `loose_blocks_fall`: a structural block left with no structural face neighbour after
//! a committed removal becomes a one-cell rigid body. No flood fill; at most 36 reads per cell.
use super::{DIRS, Residency, World, capture, chunk, structural};
use glam::IVec3;

/// Cells checked per fixed step; the rest wait in the queue.
const CELLS_PER_STEP: usize = 8;

pub(super) fn drain(s: &mut Residency, w: &mut World) {
    if w.loose_checks.is_empty() {
        return;
    }
    if !w.rules.loose_blocks_fall {
        w.loose_checks.clear();
        return;
    }
    let mut queue = std::mem::take(&mut w.loose_checks);
    queue.sort_unstable_by_key(|c| (c.x, c.y, c.z));
    queue.dedup();
    let rest = queue.split_off(queue.len().min(CELLS_PER_STEP));
    for p in queue {
        for d in DIRS {
            let n = p + d;
            if !s.read(w, n).is_some_and(|(b, _)| structural(b)) {
                continue;
            }
            if !isolated(s, w, n) {
                continue;
            }
            let before = w.sandbox.bodies.len();
            capture(s, w, n);
            if w.sandbox.bodies.len() > before {
                super::LOOSE_CAPTURES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }
    // Removals queued during capture land after the carried-over cells.
    let added = std::mem::replace(&mut w.loose_checks, rest);
    w.loose_checks.extend(added);
    if w.loose_checks.len() > 64 {
        super::note_loose_dropped((w.loose_checks.len() - 64) as u64);
        w.loose_checks.truncate(64);
    }
}

/// True when every face neighbour of `n` is loaded and none is structural.
fn isolated(s: &mut Residency, w: &mut World, n: IVec3) -> bool {
    DIRS.iter().all(|d| {
        let q = n + *d;
        s.request_for(w, chunk(q), chunk(n)) && s.read(w, q).is_some_and(|(b, _)| !structural(b))
    })
}
