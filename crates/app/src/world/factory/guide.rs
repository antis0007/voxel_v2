//! Build guide: shell cells a multiblock controller still lacks. Pure function
//! of factory state; the guide is derived, never stored.
use super::{Factory, Kind, multiblock};
use glam::IVec3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GuideCell {
    pub pos: IVec3,
    pub brick: Kind,
}

/// Missing shell cells for the controller node at `anchor`, ordered by `IVec3`.
pub fn guide_cells(factory: &Factory, anchor: IVec3, size: i32) -> Vec<GuideCell> {
    let Some(n) = factory.nodes.get(&anchor) else { return Vec::new() };
    let Some(brick) = multiblock::brick_kind(n.kind) else { return Vec::new() };
    let mut cells: Vec<IVec3> = multiblock::missing_cells(n.kind, anchor, -n.facing, size, |c| {
        factory.nodes.get(&c).is_some_and(|b| b.kind == brick)
    });
    cells.sort_by_key(|c| (c.x, c.y, c.z));
    cells.into_iter().map(|pos| GuideCell { pos, brick }).collect()
}

/// One-line status for the machine panel and hammer report.
pub fn status(factory: &Factory, anchor: IVec3, size: i32) -> String {
    let total = factory.nodes.get(&anchor).map_or(0, |n| multiblock::bricks_needed(n.kind));
    format!("Bricks missing: {} of {}", guide_cells(factory, anchor, size).len(), total)
}
