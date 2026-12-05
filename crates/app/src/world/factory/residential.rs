//! Directional residential service and fixed-step meter accounting.
use super::{Factory, Kind, Node, power};

pub const TRANSFORMER_KW: u32 = 32;
pub const PRIMARY: u32 = 1;
pub const SECONDARY: u32 = 0;
pub const LOAD_KW: [u32; 4] = [4, 8, 12, 16];

#[derive(Clone, Copy, Debug)]
pub struct Readout {
    pub status: (&'static str, [f32; 3]),
    pub rating: u32,
    pub requested: u32,
    pub homes: Option<[usize; 3]>,
}

pub fn wired_only(kind: Kind) -> bool {
    matches!(kind, Kind::ServiceTransformer | Kind::ServiceMeter)
}

pub fn accepts_tier(kind: Kind, tier: u32) -> bool {
    match kind {
        Kind::ServiceTransformer => matches!(tier, PRIMARY | SECONDARY),
        Kind::ServiceMeter => tier == SECONDARY,
        _ => true,
    }
}

pub fn demand(n: &Node) -> u32 {
    if n.enabled { LOAD_KW[n.mode.min(LOAD_KW.len() as u32 - 1) as usize] } else { 0 }
}

pub fn buffer(n: &Node) -> u32 {
    if n.kind == Kind::ServiceMeter { demand(n) } else { power::CONSUMER_BUFFER }
}

pub fn status(n: &Node) -> (&'static str, [f32; 3]) {
    const GREEN: [f32; 3] = [0.20, 1.00, 0.34];
    const RED: [f32; 3] = [1.00, 0.055, 0.035];
    const AMBER: [f32; 3] = [1.00, 0.57, 0.10];
    const GREY: [f32; 3] = [0.39, 0.47, 0.51];
    if !n.enabled {
        return (if n.kind == Kind::ServiceMeter { "Breaker Open" } else { "Isolated" }, GREY);
    }
    if n.kind == Kind::ServiceTransformer {
        return if n.service_requested > TRANSFORMER_KW {
            ("Overloaded", RED)
        } else if n.service_delivered > 0 || n.energy > 0 {
            ("Online", GREEN)
        } else {
            ("No Supply", GREY)
        };
    }
    if n.service_delivered >= demand(n) {
        ("Powered", GREEN)
    } else if n.service_delivered > 0 {
        ("Brownout", AMBER)
    } else {
        ("No Supply", GREY)
    }
}

impl Factory {
    pub(super) fn service_readout(&self, pos: glam::IVec3, n: &Node) -> Readout {
        let transformer = n.kind == Kind::ServiceTransformer;
        let homes = transformer.then(|| {
            let mut seen = std::collections::HashSet::new();
            let mut counts = [0; 3];
            for net in self.power.iter().filter(|net| net.tier == SECONDARY && net.ports.contains(&pos)) {
                for port in &net.ports {
                    let Some(meter) = self.nodes.get(port) else { continue };
                    if meter.kind == Kind::ServiceMeter && seen.insert(port) {
                        counts[0] += 1;
                        counts[1] += usize::from(meter.enabled && meter.service_delivered >= demand(meter));
                        counts[2] += usize::from(!meter.enabled);
                    }
                }
            }
            counts
        });
        Readout {
            status: status(n),
            rating: if transformer { TRANSFORMER_KW } else { LOAD_KW[n.mode.min(3) as usize] },
            requested: n.service_requested,
            homes,
        }
    }

    /// Capture requested residential load independently of the energy the
    /// transformer was able to deliver. Empty buffers alone are not a rating.
    pub(super) fn sample_service_requests(&mut self) {
        for node in self.nodes.values_mut().filter(|n| wired_only(n.kind)) {
            node.service_delivered = 0;
            node.service_requested = 0;
        }
        for net in &self.power {
            if net.tier != SECONDARY { continue; }
            let transformers = net.ports.iter().filter(|p| {
                self.nodes.get(*p).is_some_and(|n| n.kind == Kind::ServiceTransformer && n.enabled)
            }).count() as u32;
            if transformers == 0 { continue; }
            let requested: u32 = net.ports.iter().map(|p| {
                match self.nodes.get(p) {
                    Some(n) if n.kind == Kind::ServiceMeter => demand(n),
                    _ => 0,
                }
            }).sum();
            // Parallel units share the forecast rating. Actual delivery is
            // still metered per unit by the distributor.
            for p in &net.ports {
                let Some(n) = self.nodes.get_mut(p) else { continue };
                if n.kind == Kind::ServiceTransformer && n.enabled {
                    n.service_requested += requested.div_ceil(transformers);
                }
            }
        }
    }

    pub(super) fn settle_service(&mut self) {
        let mut keys: Vec<glam::IVec3> =
            self.nodes.iter().filter(|(_, n)| wired_only(n.kind)).map(|(p, _)| *p).collect();
        keys.sort_by_key(|p| (p.x, p.y, p.z));
        for p in keys {
            let Some(n) = self.nodes.get_mut(&p) else { continue };
            if n.kind == Kind::ServiceMeter {
                let used = n.energy.min(demand(n));
                n.energy -= used;
                n.service_delivered = used;
                n.service_requested = demand(n);
                n.service_energy = n.service_energy.saturating_add(u64::from(used));
                self.stats.power(0, used);
            }
            n.status = status(n).0;
        }
    }
}
