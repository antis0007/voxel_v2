use glam::IVec3;
use std::{hint::black_box, time::Instant};

mod before;
mod after;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind { Quarry, MiningDrill, Storage }

impl Kind {
    fn excavates(self) -> bool { matches!(self, Self::MiningDrill | Self::Quarry) }
}

#[derive(Clone, Copy)]
struct Node {
    kind: Kind,
    facing: IVec3,
    mode: u32,
    target: u32,
    excavation: u32,
}

fn previous(p: IVec3, node: &Node, size: i32) -> Option<IVec3> {
    if !node.kind.excavates() || node.excavation >= before::limit(size, node.mode, node.target) as u32 {
        return None;
    }
    Some(before::cell(p, node, size))
}

fn measure(trace: &[(IVec3, Node, i32)], mut next: impl FnMut(IVec3, &Node, i32) -> Option<IVec3>) -> u128 {
    let start = Instant::now();
    for _ in 0..64 {
        for (anchor, node, size) in trace {
            black_box(next(black_box(*anchor), black_box(node), black_box(*size)));
        }
    }
    start.elapsed().as_nanos()
}

fn main() {
    let trace: Vec<_> = (0..2048).map(|index| {
        let kind = [Kind::Quarry, Kind::MiningDrill, Kind::Storage][index as usize % 3];
        let size = 1 << (index % 3);
        let facing = before::DIRECTIONS[(index / 3) as usize % 4].1;
        let node = Node { kind, facing, mode: (index / 13) % 3, target: index % 49, excavation: index * 5 };
        (IVec3::new(-22, 48, 80), node, size)
    }).collect();
    for (p, n, s) in &trace { assert_eq!(previous(*p, n, *s), after::next_cell(*p, n, *s)); }
    for index in 0..18 {
        let a = || measure(&trace, previous);
        let b = || measure(&trace, after::next_cell);
        let (old, new) = if index % 2 == 0 { (a(), b()) } else {
            let new = b();
            (a(), new)
        };
        if index >= 2 { println!("excavation_path {old} {new}"); }
    }
}
