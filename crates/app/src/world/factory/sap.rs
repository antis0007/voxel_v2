//! Tree tap and rubber curing (parity MP20-20). A Cultivator in tap mode
//! beside a living tree (a log column topped by leaves) draws sap until the
//! tree is spent, then the tree rests for the same number of ticks. Curing
//! is the ordinary process row in mode 8. Rates live in `assets/processes.ron`.
use super::{CAPACITY, Kind, Node, recipes};
use crate::world::{BlockId, World};
use glam::IVec3;

pub const TAP_MODE: u32 = 7;
pub const CURE_MODE: u32 = 8;
pub const SAP: usize = 31;
pub const RUBBER: usize = 32;
const TALLEST_TRUNK: i32 = 32;

fn tap() -> Option<recipes::Process> {
    recipes::process(Kind::Cultivator, TAP_MODE as usize)
}

/// Highest valid saved progress: a full draw plus a full rest.
pub fn valid_progress(n: &Node) -> bool {
    n.kind == Kind::Cultivator && n.mode == TAP_MODE && tap().is_some_and(|t| n.progress < 2 * t.ticks)
}

fn living_tree(world: &World, log: IVec3) -> bool {
    if world.get(log) != BlockId::Log {
        return false;
    }
    let mut top = log;
    while world.get(top + IVec3::Y) == BlockId::Log {
        top += IVec3::Y;
        if top.y - log.y > TALLEST_TRUNK {
            return false;
        }
    }
    let crown = world.get(top + IVec3::Y);
    crown.is_leaf_cutout() && crown != BlockId::Bush
}

/// Tap machines touching a living tree on a side face. Empty while automation is off.
pub(super) fn sample(world: &World, size: i32) -> Vec<IVec3> {
    if !world.rules.systems.enabled("automation") {
        return Vec::new();
    }
    let mut found: Vec<IVec3> = world.factory.nodes.iter()
        .filter(|(_, n)| n.enabled && n.kind == Kind::Cultivator && n.mode == TAP_MODE)
        .filter(|(p, _)| {
            let p = **p;
            (0..size).any(|y| (0..size).any(|i| [
                IVec3::new(p.x - 1, p.y + y, p.z + i),
                IVec3::new(p.x + size, p.y + y, p.z + i),
                IVec3::new(p.x + i, p.y + y, p.z - 1),
                IVec3::new(p.x + i, p.y + y, p.z + size),
            ].into_iter().any(|c| living_tree(world, c))))
        })
        .map(|(p, _)| *p)
        .collect();
    found.sort_unstable_by_key(|p| p.to_array());
    found
}

/// One fixed factory tick of a tap. Recovery runs whether or not a tree is present.
pub(super) fn step(n: &mut Node, tree: bool) {
    let Some(tap) = tap() else {
        n.status = "Needs input";
        return;
    };
    let (sap, units) = tap.output;
    if n.progress >= tap.ticks {
        n.progress += 1;
        if n.progress >= 2 * tap.ticks {
            n.progress = 0;
        }
        n.status = "Tree recovering";
        return;
    }
    if !tree {
        n.status = "Needs a living tree";
        return;
    }
    if n.output[sap] + units > CAPACITY {
        n.status = "Output blocked";
        return;
    }
    n.output[sap] += units;
    n.progress += 1;
    n.status = if n.progress >= tap.ticks { "Tree exhausted" } else { "Tapping" };
}
