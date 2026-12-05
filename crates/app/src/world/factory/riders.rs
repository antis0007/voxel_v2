//! Rider conduit layer: one cell holds a primary conduit plus one rider conduit
//! of a different kind. Riders are not saved or sent on the network.
use super::{Factory, Kind, Node, ports};
use glam::IVec3;

impl Factory {
    /// Adds a rider conduit at `p`. Needs a primary conduit of a different
    /// kind there, and a conduit `kind`; returns whether it was placed.
    pub fn add_rider(&mut self, p: IVec3, kind: Kind) -> bool {
        if ports::conduit(kind).is_none() || self.riders.contains_key(&p) {
            return false;
        }
        let Some(primary) = self.nodes.get(&p) else { return false };
        if primary.kind == kind || ports::conduit(primary.kind).is_none() {
            return false;
        }
        self.riders.insert(p, Node::new(kind));
        true
    }

    /// Rider conduit kind sharing the cell at `p`, if any.
    pub fn rider_kind(&self, p: IVec3) -> Option<Kind> {
        self.riders.get(&p).map(|n| n.kind)
    }

    /// Removes and returns the rider kind at `p`.
    pub fn remove_rider(&mut self, p: IVec3) -> Option<Kind> {
        self.riders.remove(&p).map(|n| n.kind)
    }

    /// Riders whose primary conduit is gone are dropped; call after removals.
    pub(super) fn prune_riders(&mut self) {
        let nodes = &self.nodes;
        self.riders.retain(|p, _| nodes.contains_key(p));
    }
}
