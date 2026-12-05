//! Sparse 2-D shallow-water ripples on the free surface of the voxel water.
//!
//! The volume field in `simulation` stays the only authority for mass and flow.
//! This layer is a visual-physics companion: one height offset and one vertical
//! velocity per open surface column, in voxel units (one column is one voxel),
//! advanced by the linearized shallow-water wave equation. Each wet edge
//! carries the mean gravity-wave speed squared for its two depths.
//!
//! ```text
//! v += Σ c²_edge · (h_neighbour − h) · dt,   v *= e^(−γ dt),   h += v · dt
//! ```
//!
//! Every column also remembers the Y of its surface cell. The caller answers
//! "is there exposed water at this column, at which Y, and how deep?" with a local lookup,
//! so the solver never scans. Only energetic columns and their neighbours are
//! visited, so cost follows the disturbed area rather than the size of the lake.
//! A closed neighbour (wall, shore, roof, or a surface at a different Y) is
//! reflective: its height is replaced by the centre's, so waves bounce instead
//! of leaking. Columns that stop being open surface lose their energy.
//!
//! Integration is in fixed sub-steps no longer than `MAX_SUBSTEP`, so the result
//! does not depend on frame rate and the CFL bound `c · dt ≤ 1/√2` holds.

use crate::fast_hash::{FastMap, FastSet};
use glam::IVec2;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

// Shared across fields so switching worlds cannot reuse an old render key.
// Zero is reserved for a newly created, empty field.
static NEXT_RENDER_REVISION: AtomicU64 = AtomicU64::new(1);

/// Hard bound on simultaneously energetic columns. Overflow drops new
/// disturbances instead of growing without limit during a storm of splashes.
pub const MAX_COLUMNS: usize = 16_384;
const MIN_COLUMN_LIMIT: usize = 1_024;
static COLUMN_LIMIT: AtomicUsize = AtomicUsize::new(MAX_COLUMNS);

/// Current bound on energetic columns (the frame governor may lower it).
pub fn column_limit() -> usize {
    COLUMN_LIMIT.load(Ordering::Relaxed)
}

pub fn set_column_limit(n: usize) {
    COLUMN_LIMIT.store(n.clamp(MIN_COLUMN_LIMIT, MAX_COLUMNS), Ordering::Relaxed);
}
/// Wave speed in columns (voxels) per second.
#[cfg(test)]
pub const WAVE_SPEED: f32 = 8.0;
const MAX_WAVE_SPEED: f32 = 32.0;
/// Exponential amplitude decay per second. Keeps a splash from ringing forever.
pub const DAMPING: f32 = 1.6;
/// Largest integration step. `MAX_WAVE_SPEED * MAX_SUBSTEP` stays under 1/√2.
pub const MAX_SUBSTEP: f32 = 1.0 / 120.0;
/// Upper bound on sub-steps per `advance` call, so a long hitch cannot stall a
/// frame. Time beyond this is dropped, which only slows the ripples down.
const MAX_SUBSTEPS_PER_CALL: u32 = 8;
const SLEEP_HEIGHT: f32 = 1e-4;
const SLEEP_SPEED: f32 = 1e-4;
/// Height of a full-strength impact at its centre column.
pub const IMPACT_VOXELS: f32 = 0.3;
/// Clamp keeps a repeated impact from pushing the explicit scheme unstable.
pub const MAX_HEIGHT: f32 = 0.5;

const NEIGHBOURS: [IVec2; 4] = [IVec2::X, IVec2::NEG_X, IVec2::Y, IVec2::NEG_Y];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Ripple {
    /// Voxels above the rest surface.
    pub height: f32,
    /// Voxels per second.
    pub velocity: f32,
    /// Y of the surface voxel this column's wave lives on.
    pub top: i32,
}

impl Ripple {
    fn is_quiet(self) -> bool {
        self.height.abs() < SLEEP_HEIGHT && self.velocity.abs() < SLEEP_SPEED
    }
}

/// Per-advance cache of "does this column have an open surface, and at which Y".
type OpenMap = FastMap<IVec2, Option<Surface>>;

#[derive(Clone, Copy)]
struct Stencil {
    top: i32,
    edge_speed_squared: [f32; 4],
}

#[derive(Clone, Copy)]
pub(crate) struct Surface {
    pub top: i32,
    speed_squared: f32,
}

impl Surface {
    pub fn from_depth(top: i32, depth_m: f32, voxel_m: f32) -> Self {
        let speed_squared = (9.81 * depth_m / (voxel_m * voxel_m)).clamp(0.0, MAX_WAVE_SPEED * MAX_WAVE_SPEED);
        Self { top, speed_squared }
    }

    #[cfg(test)]
    fn uniform(top: i32) -> Self {
        Self { top, speed_squared: WAVE_SPEED * WAVE_SPEED }
    }
}

#[derive(Default)]
pub struct RippleField {
    cells: FastMap<IVec2, Ripple>,
    // Scratch buffers reused across sub-steps: no allocation in steady state.
    next: FastMap<IVec2, Ripple>,
    seen: FastSet<IVec2>,
    open: OpenMap,
    // Geometry is immutable during an advance; cache reflective boundaries
    // and depth coefficients once, rather than hashing five surfaces per step.
    stencils: FastMap<IVec2, Option<Stencil>>,
    leftover: f32,
    render_revision: u64,
    focus: Option<IVec2>,
    near_priority: bool,
}

impl RippleField {
    /// With `near_priority`, a full field evicts its column farthest from `focus`
    /// for a nearer new one instead of dropping the new one.
    pub(crate) fn set_focus(&mut self, focus: Option<IVec2>, near_priority: bool) {
        self.focus = focus;
        self.near_priority = near_priority;
    }

    fn key(focus: IVec2, c: IVec2) -> (i64, i32, i32) {
        let d = (c - focus).as_i64vec2();
        (d.x * d.x + d.y * d.y, c.x, c.y)
    }

    /// Frees one slot when the new column is nearer than the farthest live one.
    fn evict_for(&mut self, column: IVec2) -> bool {
        let Some(focus) = self.focus.filter(|_| self.near_priority) else { return false };
        let Some(far) = self.cells.keys().map(|&c| Self::key(focus, c)).max() else { return false };
        if Self::key(focus, column).0 >= far.0 {
            return false;
        }
        self.cells.remove(&IVec2::new(far.1, far.2));
        true
    }

    /// Largest absolute ripple height; 0.0 when empty.
    pub fn peak_height(&self) -> f32 {
        self.cells.values().fold(0.0, |m, c| m.max(c.height.abs()))
    }

    pub fn len(&self) -> usize {
        self.cells.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    pub(crate) fn render_revision(&self) -> u64 {
        self.render_revision
    }

    fn mark_render_changed(&mut self) {
        self.render_revision = NEXT_RENDER_REVISION.fetch_add(1, Ordering::Relaxed);
    }

    pub fn height(&self, column: IVec2) -> f32 {
        self.cells.get(&column).map_or(0.0, |r| r.height)
    }

    pub fn get(&self, column: IVec2) -> Ripple {
        self.cells.get(&column).copied().unwrap_or_default()
    }

    pub fn clear(&mut self) {
        if !self.cells.is_empty() {
            self.mark_render_changed();
        }
        self.cells.clear();
        self.leftover = 0.0;
    }

    /// Impact at `column` (whose surface voxel is at `top`): a crest of
    /// `amount` voxels at the centre and a trough of a quarter of that on each
    /// neighbour. The impulse has zero net displacement, so a splash moves
    /// water rather than adding it, and the pool returns to its level.
    /// Returns `false` when the field is full and the centre was dropped.
    pub fn disturb(&mut self, column: IVec2, top: i32, amount: f32) -> bool {
        if !amount.is_finite() || amount == 0.0 {
            return true;
        }
        let accepted = self.add_height(column, top, amount);
        for d in NEIGHBOURS {
            self.add_height(column + d, top, -amount * 0.25);
        }
        self.mark_render_changed();
        accepted
    }

    fn add_height(&mut self, column: IVec2, top: i32, amount: f32) -> bool {
        if !self.cells.contains_key(&column) && self.cells.len() >= column_limit() {
            if !self.evict_for(column) || self.cells.len() >= column_limit() {
                return false;
            }
        }
        let cell = self.cells.entry(column).or_insert(Ripple {
            top,
            ..Ripple::default()
        });
        if cell.top != top {
            *cell = Ripple { top, ..Ripple::default() };
        }
        cell.height = (cell.height + amount).clamp(-MAX_HEIGHT, MAX_HEIGHT);
        true
    }

    /// Advance by `dt` seconds. `surface(column, hint)` returns the Y of the
    /// exposed water surface at `column` (searching near `hint`), or `None` if
    /// the column is not open surface.
    #[cfg(test)]
    pub fn advance(&mut self, dt: f32, surface: impl Fn(IVec2, i32) -> Option<i32>) {
        self.advance_shallow_water(dt, |column, hint| surface(column, hint).map(Surface::uniform));
    }

    pub(crate) fn advance_shallow_water(&mut self, dt: f32, surface: impl Fn(IVec2, i32) -> Option<Surface>) {
        if self.cells.is_empty() || !dt.is_finite() || dt <= 0.0 {
            return;
        }
        self.leftover += dt;
        self.open.clear();
        self.stencils.clear();
        let mut substeps = 0;
        while self.leftover >= MAX_SUBSTEP && substeps < MAX_SUBSTEPS_PER_CALL {
            self.leftover -= MAX_SUBSTEP;
            self.substep(MAX_SUBSTEP, DAMPING, &surface);
            substeps += 1;
        }
        if substeps == MAX_SUBSTEPS_PER_CALL {
            self.leftover = 0.0;
        }
        if substeps > 0 {
            self.mark_render_changed();
        }
        self.open.clear();
        self.stencils.clear();
    }

    fn substep(&mut self, dt: f32, damping: f32, surface: &impl Fn(IVec2, i32) -> Option<Surface>) {
        let decay = (-damping * dt).exp();
        // At high frame rates there may be only one step: do not pay for a
        // cache that cannot be reused. Later steps reuse the first's entries.
        let reuse_stencils = self.leftover >= MAX_SUBSTEP || !self.stencils.is_empty();
        let near_focus = self.focus.filter(|_| self.near_priority);
        let mut far_heap: Option<std::collections::BinaryHeap<(i64, i32, i32)>> = None;
        let Self {
            cells,
            next,
            seen,
            open,
            stencils,
            ..
        } = self;
        next.clear();
        seen.clear();
        for (&centre, centre_cell) in cells.iter() {
            for column in std::iter::once(centre).chain(NEIGHBOURS.map(|d| centre + d)) {
                if !seen.insert(column) {
                    continue;
                }
                let mut build_stencil = || {
                    let here = classify(open, cells, column, centre_cell.top, surface)?;
                    let edge_speed_squared = NEIGHBOURS.map(|d| {
                        classify(open, cells, column + d, here.top, surface)
                            .filter(|sample| sample.top == here.top)
                            .map_or(0.0, |neighbour| 0.5 * (here.speed_squared + neighbour.speed_squared))
                    });
                    Some(Stencil { top: here.top, edge_speed_squared })
                };
                let stencil = if reuse_stencils {
                    *stencils.entry(column).or_insert_with(build_stencil)
                } else {
                    build_stencil()
                };
                let Some(stencil) = stencil else {
                    continue;
                };
                let top = stencil.top;
                let old = cells.get(&column).filter(|ripple| ripple.top == top).copied().unwrap_or(Ripple {
                    top,
                    ..Ripple::default()
                });
                let h = old.height;
                let mut acceleration = 0.0;
                for (d, edge_speed_squared) in NEIGHBOURS.into_iter().zip(stencil.edge_speed_squared) {
                    let q = column + d;
                    // A closed neighbour, or one whose surface sits at another
                    // height, mirrors the centre: a reflective wall.
                    if edge_speed_squared > 0.0 {
                        let hq = cells.get(&q).filter(|ripple| ripple.top == top).map_or(0.0, |r| r.height);
                        acceleration += edge_speed_squared * (hq - h);
                    }
                }
                let velocity = (old.velocity + acceleration * dt) * decay;
                let height = (h + velocity * dt).clamp(-MAX_HEIGHT, MAX_HEIGHT);
                let updated = Ripple {
                    height,
                    velocity,
                    top,
                };
                if !updated.is_quiet() {
                    if next.len() < column_limit() {
                        next.insert(column, updated);
                    } else if let Some(f) = near_focus {
                        // Full: keep the nearer column; ties broken by (x, y).
                        // Heap built once on first overflow, so each later eviction is O(log n).
                        let heap = far_heap.get_or_insert_with(|| next.keys().map(|&c| RippleField::key(f, c)).collect());
                        let new_key = RippleField::key(f, column);
                        if let Some(far) = heap.peek().copied().filter(|far| new_key.0 < far.0) {
                            heap.pop();
                            heap.push(new_key);
                            next.remove(&IVec2::new(far.1, far.2));
                            next.insert(column, updated);
                        }
                    }
                }
            }
        }
        std::mem::swap(cells, next);
    }

    /// Dense `size × size` tile of heights with `origin` as its minimum corner,
    /// row-major by Z. This is the upload format for a GPU height texture.
    pub fn fill_tile(&self, origin: IVec2, size: usize, out: &mut [f32]) {
        assert!(out.len() >= size * size, "tile buffer too small");
        out[..size * size].fill(0.0);
        for (&column, r) in &self.cells {
            let local = column - origin;
            if local.x >= 0
                && local.y >= 0
                && (local.x as usize) < size
                && (local.y as usize) < size
            {
                out[local.y as usize * size + local.x as usize] = r.height;
            }
        }
    }

    /// Heights and surface-cell elevations for the renderer. The elevation
    /// lets it reject a wave on a different story of the same column.
    pub(crate) fn fill_render_tile(&self, origin: IVec2, size: usize, out: &mut [[f32; 2]]) -> bool {
        out.fill([0.0; 2]);
        let mut any = false;
        for (&column, ripple) in &self.cells {
            let local = column - origin;
            if local.x >= 0 && local.y >= 0 && local.x < size as i32 && local.y < size as i32 {
                out[local.y as usize * size + local.x as usize] = [ripple.height, ripple.top as f32];
                any = true;
            }
        }
        any
    }

    /// Total of `v² + c²·|∇h|²` over open columns: a proxy for wave energy.
    /// Each edge is counted once, and edges to closed columns carry no term,
    /// matching the reflective walls the integrator uses.
    #[cfg(test)]
    pub fn energy(&self, surface: impl Fn(IVec2, i32) -> Option<i32>) -> f64 {
        let c2 = (WAVE_SPEED * WAVE_SPEED) as f64;
        let mut e = 0.0;
        for (&p, r) in &self.cells {
            if surface(p, r.top) != Some(r.top) {
                continue;
            }
            e += (r.velocity as f64).powi(2);
            // Edges between two live cells are counted from the +X/+Y side.
            // Edges to an empty column (height zero) are counted from the live
            // side whichever way they face.
            for d in [IVec2::X, IVec2::Y, IVec2::NEG_X, IVec2::NEG_Y] {
                let q = p + d;
                let forward = d.x + d.y > 0;
                if (!forward && self.cells.contains_key(&q)) || surface(q, r.top) != Some(r.top) {
                    continue;
                }
                let hq = self.height(q) as f64;
                e += c2 * (hq - r.height as f64).powi(2);
            }
        }
        e
    }
}

/// Cached open-surface test. A column's surface search starts from the hint
/// of a neighbouring live cell, so sloped water keeps its walls consistent.
fn classify(
    open: &mut OpenMap,
    cells: &FastMap<IVec2, Ripple>,
    column: IVec2,
    hint: i32,
    surface: &impl Fn(IVec2, i32) -> Option<Surface>,
) -> Option<Surface> {
    *open.entry(column).or_insert_with(|| {
        let start = cells.get(&column).map_or(hint, |r| r.top);
        surface(column, start)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_plane(_: IVec2, _: i32) -> Option<i32> {
        Some(0)
    }

    fn run(f: &mut RippleField, steps: usize, surface: impl Fn(IVec2, i32) -> Option<i32>) {
        for _ in 0..steps {
            f.advance(MAX_SUBSTEP, &surface);
        }
    }

    #[test]
    fn quiet_field_stays_empty() {
        let mut f = RippleField::default();
        f.advance(1.0, open_plane);
        assert!(f.is_empty());
    }

    #[test]
    fn impulse_propagates_outward_at_wave_speed() {
        let mut f = RippleField::default();
        f.disturb(IVec2::ZERO, 0, 0.1);
        // Two seconds at WAVE_SPEED reaches about 16 columns; column 3 must move
        // and column 40 must still be untouched.
        run(&mut f, (2.0 / MAX_SUBSTEP) as usize, open_plane);
        assert!(f.height(IVec2::new(1, 0)).abs() > 0.0);
        assert!(
            f.height(IVec2::new(3, 0)).abs() > 0.0,
            "wave never left the source"
        );
        assert!(
            f.height(IVec2::new(40, 0)).abs() < 1e-6,
            "wave outran its speed"
        );
    }

    #[test]
    fn closed_basin_conserves_energy_without_damping() {
        // A 12×12 basin: outside is closed, so waves reflect. Run the scheme
        // with zero damping so any drift is discretisation error alone.
        let basin =
            |p: IVec2, _: i32| ((0..12).contains(&p.x) && (0..12).contains(&p.y)).then_some(0);
        let mut f = RippleField::default();
        f.disturb(IVec2::new(4, 5), 0, 0.08);
        // The symplectic scheme's energy error oscillates at about ω·dt around
        // the true value, so a single sample is not the invariant. What must
        // hold is no secular drift: the mean over an early window and a late
        // window of the same run agree.
        let mut trace = Vec::with_capacity(800);
        for _ in 0..800 {
            f.substep(MAX_SUBSTEP, 0.0, &|column, hint| basin(column, hint).map(Surface::uniform));
            trace.push(f.energy(basin));
        }
        let mean = |w: &[f64]| w.iter().sum::<f64>() / w.len() as f64;
        let early = mean(&trace[200..300]);
        let late = mean(&trace[700..800]);
        assert!(early > 0.0);
        let drift = ((late - early) / early).abs();
        assert!(drift < 0.02, "secular energy drift {drift:.4} exceeds 2%");
    }

    #[test]
    fn energy_decays_and_the_field_sleeps() {
        let mut f = RippleField::default();
        f.disturb(IVec2::ZERO, 0, 0.2);
        run(&mut f, (20.0 / MAX_SUBSTEP) as usize, open_plane);
        assert!(f.is_empty(), "{} columns still awake after 20 s", f.len());
    }

    #[test]
    fn columns_that_stop_being_open_drop_their_energy() {
        let mut f = RippleField::default();
        f.disturb(IVec2::new(5, 5), 0, 0.1);
        f.advance(MAX_SUBSTEP, open_plane);
        assert!(f.height(IVec2::new(5, 5)) != 0.0);
        f.advance(MAX_SUBSTEP, |p: IVec2, _| {
            (p != IVec2::new(5, 5)).then_some(0)
        });
        assert_eq!(f.get(IVec2::new(5, 5)), Ripple::default());
    }

    #[test]
    fn a_step_in_the_surface_reflects_instead_of_leaking() {
        // Left half of the lake sits at Y=0, right half at Y=1. A wave that
        // reaches the step must not pass through it as if the level matched.
        let stepped = |p: IVec2, _: i32| Some(if p.x < 8 { 0 } else { 1 });
        let mut f = RippleField::default();
        f.disturb(IVec2::new(4, 0), 0, 0.2);
        run(&mut f, (1.0 / MAX_SUBSTEP) as usize, stepped);
        let beyond = f.height(IVec2::new(9, 0)).abs();
        assert!(beyond < 1e-3, "wave leaked across a surface step: {beyond}");
    }

    #[test]
    fn large_impacts_stay_finite_and_bounded() {
        let mut f = RippleField::default();
        for i in 0..50 {
            f.disturb(IVec2::new(i % 5, i / 5), 0, 10.0);
        }
        run(&mut f, (3.0 / MAX_SUBSTEP) as usize, open_plane);
        for r in f.cells.values() {
            assert!(r.height.is_finite() && r.velocity.is_finite());
            assert!(r.height.abs() <= MAX_HEIGHT);
        }
    }

    #[test]
    fn capacity_is_bounded() {
        let mut f = RippleField::default();
        let mut dropped = 0;
        for i in 0..(MAX_COLUMNS as i32 + 200) {
            if !f.add_height(IVec2::new(i, 0), 0, 0.01) {
                dropped += 1;
            }
        }
        assert_eq!(f.len(), MAX_COLUMNS);
        assert_eq!(dropped, 200);
    }

    #[test]
    fn tile_export_matches_sparse_heights() {
        let mut f = RippleField::default();
        f.disturb(IVec2::new(2, 3), 0, 0.05);
        let mut tile = vec![9.0; 8 * 8];
        f.fill_tile(IVec2::new(0, 0), 8, &mut tile);
        assert_eq!(tile[3 * 8 + 2], f.height(IVec2::new(2, 3)));
        assert_eq!(tile[0], 0.0);
        assert_eq!(f.height(IVec2::new(9, 9)), 0.0);
    }

    #[test]
    fn advance_is_deterministic() {
        let run_once = || {
            let mut f = RippleField::default();
            f.disturb(IVec2::new(1, 1), 0, 0.07);
            for _ in 0..500 {
                f.advance(1.0 / 60.0, open_plane);
            }
            let mut v: Vec<_> = f
                .cells
                .iter()
                .map(|(p, r)| (*p, r.height.to_bits()))
                .collect();
            v.sort_by_key(|(p, _)| (p.x, p.y));
            v
        };
        assert_eq!(run_once(), run_once());
    }

    #[test]
    fn impact_displaces_no_net_volume() {
        let mut f = RippleField::default();
        f.disturb(IVec2::new(3, 3), 0, 0.3);
        let total: f32 = f.cells.values().map(|r| r.height).sum();
        assert!(total.abs() < 1e-6, "impact added volume: {total}");
    }

    #[test]
    fn clear_empties_the_field() {
        let mut f = RippleField::default();
        f.disturb(IVec2::ZERO, 0, 0.1);
        f.clear();
        assert!(f.is_empty());
    }
}

#[cfg(test)]
mod bench {
    use super::*;

    /// `cargo test ripples_step_cost -- --ignored --nocapture`
    #[test]
    #[ignore = "benchmark; run explicitly"]
    fn ripples_step_cost() {
        let mut f = RippleField::default();
        // A 40×40 lake with a scattering of impacts.
        for x in 0..40 {
            for y in 0..40 {
                if (x + y) % 9 == 0 {
                    f.disturb(IVec2::new(x, y), 0, 0.02);
                }
            }
        }
        let surface =
            |p: IVec2, _: i32| ((0..40).contains(&p.x) && (0..40).contains(&p.y)).then_some(0);
        let steps = 2000usize;
        let start = std::time::Instant::now();
        let mut column_steps = 0usize;
        for _ in 0..steps {
            column_steps += f.len();
            f.substep(MAX_SUBSTEP, DAMPING, &|column, hint| surface(column, hint).map(Surface::uniform));
        }
        let ns = start.elapsed().as_nanos() as f64;
        println!(
            "ripples: {} active columns avg, {:.1} ns per column-substep, {:.3} ms per 60 Hz frame at this load",
            column_steps / steps,
            ns / column_steps.max(1) as f64,
            ns / steps as f64 * (1.0 / 60.0 / MAX_SUBSTEP as f64) / 1e6
        );
    }
}

#[cfg(test)]
mod world_contract {
    use super::*;
    use crate::fluid::VoxelScalePreset;
    use crate::world::{BlockId as B, World, WorldType};
    use glam::{IVec3, Vec3};

    /// A stone basin with a 1-voxel-deep water pool and open air above it.
    fn pool() -> World {
        let mut world = World::with_seed(WorldType::Superflat, VoxelScalePreset::OneMeter, 7);
        let mut edits = Vec::new();
        for x in 4..17 {
            for z in 4..13 {
                edits.push((IVec3::new(x, 100, z), B::Stone));
                edits.push((IVec3::new(x, 102, z), B::Air));
                world.set_water_volume(IVec3::new(x, 101, z), 8);
            }
        }
        world.set_many(&edits);
        world
    }

    #[test]
    fn surface_top_finds_the_exposed_water_voxel() {
        let world = pool();
        assert_eq!(world.water_surface_top(IVec2::new(8, 8), 101), Some(101));
        // A hint one voxel off still finds it.
        assert_eq!(world.water_surface_top(IVec2::new(8, 8), 102), Some(101));
        // Dry air has no surface.
        assert_eq!(world.water_surface_top(IVec2::new(0, 0), 101), None);
    }

    #[test]
    fn roofed_water_is_not_a_surface() {
        let mut world = pool();
        world.set_many(&[(IVec3::new(6, 102, 6), B::Stone)]);
        assert_eq!(world.water_surface_top(IVec2::new(6, 6), 101), None);
        assert!(!world.disturb_water_surface(Vec3::new(6.5, 101.9, 6.5), 1.0));
    }

    #[test]
    fn impact_on_the_pool_spreads_and_dies_out() {
        let mut world = pool();
        assert!(world.disturb_water_surface(Vec3::new(8.5, 101.9, 8.5), 1.0));
        advance_frames(&mut world, 0.8);
        assert!(
            world.ripples.height(IVec2::new(12, 8)).abs() > 0.0,
            "wave did not travel"
        );
        assert!(
            world.ripples.height(IVec2::new(20, 8)).abs() < 1e-6,
            "wave outran its speed"
        );
        // Frame-rate stepping, as the game does, must let the pool go still.
        // The pool must come back to its level, not hold a raised plateau.
        advance_frames(&mut world, 30.0);
        assert!(world.ripples.is_empty());
    }

    /// Advance at 60 Hz. A single large `dt` is deliberately under-simulated
    /// by the sub-step cap, so tests must step like a frame loop.
    fn advance_frames(world: &mut World, seconds: f32) {
        for _ in 0..(seconds * 60.0) as usize {
            world.advance_ripples(1.0 / 60.0);
        }
    }

    #[test]
    fn a_raised_ledge_in_the_world_stops_a_wave() {
        // Raising column x=10 by one voxel turns it into a wall for the
        // level-101 surface. The wave must reach x=9 and not cross to x=11.
        let mut world = pool();
        let ledge: Vec<_> = (4..13)
            .map(|z| (IVec3::new(10, 102, z), B::Water))
            .collect();
        world.set_many(&ledge);
        for z in 4..13 {
            world.set_water_volume(IVec3::new(10, 102, z), 1);
        }
        assert_eq!(world.water_surface_top(IVec2::new(10, 8), 101), Some(102));
        world.disturb_water_surface(Vec3::new(7.5, 101.9, 8.5), 1.0);
        advance_frames(&mut world, 1.0);
        assert!(
            world.ripples.height(IVec2::new(9, 8)).abs() > 0.0,
            "wave never reached the ledge"
        );
        assert!(
            world.ripples.height(IVec2::new(11, 8)).abs() < 1e-3,
            "wave crossed the ledge"
        );
    }
}

#[cfg(test)]
mod world_bench {
    use crate::fluid::VoxelScalePreset;
    use crate::world::{BlockId as B, World, WorldType};
    use glam::{IVec3, Vec3};

    /// `cargo test ripples_world_cost -- --ignored --nocapture`
    #[test]
    #[ignore = "benchmark; run explicitly"]
    fn ripples_world_cost() {
        let mut world = World::with_seed(WorldType::Superflat, VoxelScalePreset::OneMeter, 7);
        let mut edits = Vec::new();
        for x in 4..40 {
            for z in 4..40 {
                edits.push((IVec3::new(x, 100, z), B::Stone));
                edits.push((IVec3::new(x, 102, z), B::Air));
                world.set_water_volume(IVec3::new(x, 101, z), 8);
            }
        }
        world.set_many(&edits);
        // Impacts across the whole lake, then time the per-frame advance.
        for x in (6..38).step_by(4) {
            for z in (6..38).step_by(4) {
                world.disturb_water_surface(Vec3::new(x as f32 + 0.5, 101.9, z as f32 + 0.5), 1.0);
            }
        }
        let frames = 240usize;
        let start = std::time::Instant::now();
        let mut columns = 0usize;
        for _ in 0..frames {
            columns += world.ripples.len();
            world.advance_ripples(1.0 / 60.0);
        }
        let ms = start.elapsed().as_secs_f64() * 1e3 / frames as f64;
        println!(
            "ripples world: {} active columns avg, {ms:.3} ms per 60 Hz frame",
            columns / frames
        );
    }
}
