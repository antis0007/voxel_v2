//! Visualize net transfers on a deterministic tree of an existing cable grid.
//! The accounting still owns energy. The tree only picks which valid arms
//! show the committed transfers, and leaves unused spurs and loops dark.
use super::{DIRS, Kind, Network, Node};
use crate::fast_hash::FastMap;
use glam::IVec3;
use std::collections::{HashMap, HashSet};

struct Vertex {
    cell: IVec3,
    parent: Option<(usize, Edge)>,
}

#[derive(Clone, Copy)]
enum Edge {
    Face(usize),
    Span(usize),
    Coverage,
}

pub(super) struct Trace {
    tree: Vec<Vertex>,
    at: HashMap<IVec3, usize>,
    balance: Vec<i32>,
}

impl Trace {
    pub(super) fn new(net: &Network, step: i32, nodes: &FastMap<IVec3, Node>) -> Self {
        let ports: HashSet<_> = net.ports.iter().copied().collect();
        let mut spans = HashMap::<IVec3, Vec<(IVec3, usize)>>::new();
        for (i, &(a, b)) in net.overhead.iter().enumerate() {
            spans.entry(a).or_default().push((b, i));
            spans.entry(b).or_default().push((a, i));
        }
        let root = net.conduits.first().copied().unwrap_or_default();
        let mut tree = vec![Vertex {
            cell: root,
            parent: None,
        }];
        let mut at = HashMap::from([(root, 0)]);
        let mut current = 0;
        while current < tree.len() {
            let p = tree[current].cell;
            if net.pipes.contains(&p) {
                let tower = nodes.get(&p).is_some_and(|n| n.kind.tower_tier().is_some());
                let mut connect = |q, edge| {
                    if let std::collections::hash_map::Entry::Vacant(entry) = at.entry(q) {
                        entry.insert(tree.len());
                        tree.push(Vertex {
                            cell: q,
                            parent: Some((current, edge)),
                        });
                    }
                };
                for &(q, i) in spans.get(&p).into_iter().flatten() {
                    connect(q, Edge::Span(i));
                }
                for &q in net.tower_ports.get(&p).into_iter().flatten() {
                    connect(q, Edge::Coverage);
                }
                for (side, d) in DIRS.into_iter().enumerate() {
                    let q = p + d * step;
                    let conductor =
                        net.pipes.contains(&q) && (!tower || nodes.get(&q).is_some_and(|n| n.kind == Kind::Cable));
                    if (conductor || (!tower && ports.contains(&q)))
                        && !net.closed.contains(&(p, q))
                        && !net.closed.contains(&(q, p))
                    {
                        connect(q, Edge::Face(side));
                    }
                }
            }
            current += 1;
        }
        let balance = vec![0; tree.len()];
        Self { tree, at, balance }
    }

    pub(super) fn transfer(&mut self, source: IVec3, target: IVec3, units: u32) {
        if units != 0
            && let (Some(&source), Some(&target)) = (self.at.get(&source), self.at.get(&target))
        {
            self.balance[source] += units as i32;
            self.balance[target] -= units as i32;
        }
    }

    pub(super) fn publish(&mut self, nodes: &mut FastMap<IVec3, Node>, overhead: &mut [u32]) {
        overhead.fill(0);
        for vertex in &self.tree {
            if let Some(cable) = nodes
                .get_mut(&vertex.cell)
                .filter(|n| n.kind == Kind::Cable)
            {
                cable.cable_trace = Some([0; 6]);
            }
        }
        for (i, vertex) in self.tree.iter().enumerate().skip(1).rev() {
            let Some((parent, edge)) = vertex.parent else {
                continue;
            };
            let Some(&flow) = self.balance.get(i) else {
                continue;
            };
            if let Some(slot) = self.balance.get_mut(parent) {
                *slot += flow;
            }
            if let Edge::Span(span) = edge {
                if let Some(slot) = overhead.get_mut(span) {
                    *slot = flow.unsigned_abs();
                }
            } else if let Edge::Face(side) = edge
                && flow != 0
            {
                let flow = flow.clamp(-i32::from(i16::MAX), i32::from(i16::MAX)) as i16;
                if let Some(trace) = nodes
                    .get_mut(&vertex.cell)
                    .and_then(|n| n.cable_trace.as_mut())
                    && let Some(slot) = trace.get_mut(side ^ 1)
                {
                    *slot = flow;
                }
                if let Some(parent_cell) = self.tree.get(parent).map(|v| v.cell)
                    && let Some(trace) = nodes
                        .get_mut(&parent_cell)
                        .and_then(|n| n.cable_trace.as_mut())
                    && let Some(slot) = trace.get_mut(side)
                {
                    *slot = -flow;
                }
            }
        }
        self.balance.fill(0);
    }
}
