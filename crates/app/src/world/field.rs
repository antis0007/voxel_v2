//! Field emitters: one bounded evaluator for shape, filter and operation rows from
//! `assets/field_ops.ron`, with an integer cost. No clocks, no randomness.
//! `evaluate` only lists hits; the caller applies them, so the world is never mutated here.

use glam::IVec3;
use serde::Deserialize;

/// Largest shape dimension, in voxels.
pub const MAX_DIM: u8 = 32;
/// Most cells one evaluation visits.
pub const MAX_CELLS: usize = 4096;

/// Most emitters one caller pass evaluates.
pub const MAX_EMITTERS: u32 = 64;

/// What a caller's emitters did this session; never saved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Emitters evaluated in the current pass; the caller clears it each pass.
    pub pass_emitters: u32,
    pub emitters: u64,
    /// Cells that passed a row's filter and were paid for.
    pub cells: u64,
    pub spent_mj: u64,
    /// Emitters turned away because their pass had already run `MAX_EMITTERS`.
    pub refused: u64,
}

impl Stats {
    /// Claims one emitter slot in this pass; false once `MAX_EMITTERS` have run.
    pub fn admit(&mut self) -> bool {
        if self.pass_emitters >= MAX_EMITTERS {
            self.refused = self.refused.saturating_add(1);
            return false;
        }
        self.pass_emitters += 1;
        true
    }

    pub fn record(&mut self, cells: usize, spent_mj: u32) {
        self.emitters = self.emitters.saturating_add(1);
        self.cells = self.cells.saturating_add(cells as u64);
        self.spent_mj = self.spent_mj.saturating_add(u64::from(spent_mj));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum Shape {
    /// Cells within `r` voxels of the origin.
    Sphere { r: u8 },
    /// Half extents on each axis.
    Box { x: u8, y: u8, z: u8 },
    /// A slab `half` wide across `axis` (0 x, 1 y, 2 z) and `thick` deep along it;
    /// an odd emitter facing runs it down the negative side.
    Plane { axis: u8, half: u8, thick: u8 },
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub enum Filter {
    Any,
    /// A block's source name, such as `Sand`.
    Material(String),
    Air,
    /// Any cell that is not air.
    Solid,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub enum Op {
    /// Brings a growing plot this many fixed steps closer to its next roll.
    Tend { ticks: u32 },
    Mana { per_second: f32 },
    Push { accel_mm_s2: i32 },
    Modifier { id: String, secs: u16 },
    /// Loose stacks lying in a hit cell are the caller's to move; the caller picks where.
    Gather,
    /// Ripe plots in reach are the caller's to reap and replant.
    Harvest,
    /// Creatures in reach are the caller's to draw in and strike for this much health, in thousandths.
    Harm { damage_milli: u32 },
    /// Hit cells are where the caller may plant a new sprout; the caller checks the ground.
    Sow,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct FieldDef {
    pub id: String,
    pub shape: Shape,
    pub filter: Filter,
    pub op: Op,
    pub cost_per_cell_mj: u32,
    /// Fixed steps between evaluations on the caller's clock.
    pub period: u16,
}

const FIELDS_RON: &str = include_str!("../../../../assets/field_ops.ron");

/// Rows in file order; an emitter stores its row index.
/// A parse failure leaves no field rows, so every caller keeps its old path.
pub static FIELDS: std::sync::LazyLock<Vec<FieldDef>> = std::sync::LazyLock::new(|| {
    ron::from_str(FIELDS_RON).unwrap_or_else(|error| {
        eprintln!("[field] assets/field_ops.ron: {error}");
        Vec::new()
    })
});

/// Row index and row for `id`.
pub fn by_id(id: &str) -> Option<(u16, &'static FieldDef)> {
    FIELDS.iter().enumerate().find(|(_, d)| d.id == id).map(|(i, d)| (i as u16, d))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Emitter {
    /// Row index in `FIELDS`.
    pub def: u16,
    pub origin: IVec3,
    pub facing: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub cell: IVec3,
    /// Row index in `FIELDS` whose operation applies to the cell.
    pub op_index: u16,
}

/// Cells `shape` covers around `origin`, sorted by x, then y, then z, capped at `MAX_CELLS`.
pub fn cells(shape: Shape, origin: IVec3, facing: u8) -> Vec<IVec3> {
    let c = |v: u8| i32::from(v.min(MAX_DIM));
    let (mut lo, mut hi, sphere) = match shape {
        Shape::Sphere { r } => (IVec3::splat(-c(r)), IVec3::splat(c(r)), Some(c(r))),
        Shape::Box { x, y, z } => {
            let half = IVec3::new(c(x), c(y), c(z));
            (-half, half, None)
        }
        Shape::Plane { half, .. } => (IVec3::splat(-c(half)), IVec3::splat(c(half)), None),
    };
    if let Shape::Plane { axis, thick, .. } = shape {
        let a = usize::from(axis.min(2));
        let (near, far) = if facing & 1 == 0 { (0, c(thick)) } else { (-c(thick), 0) };
        lo[a] = near;
        hi[a] = far;
    }
    let mut out = Vec::new();
    for x in lo.x..=hi.x {
        for y in lo.y..=hi.y {
            for z in lo.z..=hi.z {
                if sphere.is_some_and(|r| x * x + y * y + z * z > r * r) {
                    continue;
                }
                if out.len() >= MAX_CELLS {
                    return out;
                }
                out.push(origin + IVec3::new(x, y, z));
            }
        }
    }
    out
}

/// Energy to cover every cell of the row once, in millijoules.
pub fn cost_mj(def: &FieldDef) -> u32 {
    (cells(def.shape, IVec3::ZERO, 0).len() as u32).saturating_mul(def.cost_per_cell_mj)
}

/// Lists the cells of `emitter` that `pass` accepts, charging the row's cost per accepted
/// cell and stopping before `budget_mj` would be exceeded. Returns the energy spent.
pub fn evaluate_with(def: &FieldDef, emitter: &Emitter, budget_mj: u32,
                     mut pass: impl FnMut(IVec3) -> bool, out: &mut Vec<Hit>) -> u32 {
    let mut spent = 0u32;
    for cell in cells(def.shape, emitter.origin, emitter.facing) {
        if !pass(cell) {
            continue;
        }
        let Some(next) = spent.checked_add(def.cost_per_cell_mj).filter(|&n| n <= budget_mj) else {
            break;
        };
        spent = next;
        out.push(Hit { cell, op_index: emitter.def });
    }
    spent
}

/// `evaluate_with` using the row's own filter against the world's blocks.
pub fn evaluate(world: &super::World, emitter: &Emitter, budget_mj: u32, out: &mut Vec<Hit>) -> u32 {
    let Some(def) = FIELDS.get(usize::from(emitter.def)) else {
        return 0;
    };
    evaluate_with(def, emitter, budget_mj, |cell| match &def.filter {
        Filter::Any => true,
        Filter::Air => world.get(cell) == super::BlockId::Air,
        Filter::Solid => world.get(cell) != super::BlockId::Air,
        Filter::Material(name) => format!("{:?}", world.get(cell)) == *name,
    }, out)
}
