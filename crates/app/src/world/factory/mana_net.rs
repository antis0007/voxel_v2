//! Source fuel: mana jars (Battery mode 3) push packets to machines that list a fuel row.
use super::{Kind, Node, power};
use glam::IVec3;
use serde::Deserialize;
use std::sync::LazyLock;

#[derive(Clone, Debug, Deserialize)]
pub struct FuelRow {
    pub kind: String,
    pub mana_per_cycle: u32,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ManaNetConfig {
    #[serde(default)]
    pub enabled: bool,
    pub jar_capacity: u32,
    pub relay_range_tiles: u32,
    pub link_range_tiles: u32,
    pub loss_permille_per_tile: u32,
    pub packet: u32,
    pub fuel: Vec<FuelRow>,
}

impl Default for ManaNetConfig {
    fn default() -> Self {
        Self { enabled: false, jar_capacity: 1000, relay_range_tiles: 8, link_range_tiles: 16, loss_permille_per_tile: 10, packet: 100, fuel: Vec::new() }
    }
}

const RON: &str = include_str!("../../../../../assets/mana_network.ron");
pub static CONFIG: LazyLock<ManaNetConfig> = LazyLock::new(|| ron::from_str(RON).unwrap_or_default());

/// Mana a machine kind spends per cycle, if it takes source fuel.
pub fn fuel_cost(kind: Kind) -> Option<u32> {
    let name = format!("{kind:?}");
    CONFIG.fuel.iter().find(|r| r.kind == name).map(|r| r.mana_per_cycle)
}

/// One step: each jar with a packet sends it to the nearest fuel machine in range.
/// Returns the total (sent, delivered) mana; refused mana stays in the jar.
pub fn step_mana(nodes: &mut crate::fast_hash::FastMap<IVec3, Node>, size: i32) -> (u32, u32) {
    let cfg = &*CONFIG;
    let size = size.max(1);
    let mut jars: Vec<IVec3> = nodes.iter().filter(|(_, n)| n.enabled && power::mana_pool(n).is_some_and(|m| m.0 >= cfg.packet)).map(|(p, _)| *p).collect();
    jars.sort_unstable_by_key(|p| p.to_array());
    let (mut sent_all, mut delivered_all) = (0, 0);
    let relays: Vec<IVec3> = nodes.iter().filter(|(_, n)| n.enabled && n.kind == Kind::Battery && n.mode == 6).map(|(p, _)| *p).collect();
    for j in jars {
        let tiles = |a: IVec3, b: IVec3| {
            let d = (a - b).abs();
            d.x.max(d.y).max(d.z) as u32 / size as u32
        };
        // Each relay within reach of the jar extends its range by one relay hop.
        let hops = relays.iter().filter(|r| tiles(**r, j) <= cfg.relay_range_tiles).count() as u32;
        let range = cfg.link_range_tiles + hops.min(4) * cfg.relay_range_tiles;
        let target = nodes
            .iter()
            .filter(|(_, n)| n.enabled && fuel_cost(n.kind).is_some())
            .map(|(p, n)| {
                let d = (*p - j).abs();
                (d.x.max(d.y).max(d.z) as u32 / size as u32, p.to_array(), *p, n)
            })
            .filter(|t| t.0 <= range)
            .min_by_key(|t| (t.0, t.1))
            .map(|t| (t.2, t.0, fuel_cost(t.3.kind).unwrap_or(0) * 8, t.3.energy));
        let room = target.map(|(_, _, cap_mana, energy)| (cap_mana).saturating_sub(energy / 4));
        let out = power::mana_burst(cfg.packet, target.map_or(0, |t| t.1), cfg.loss_permille_per_tile, room);
        if out.sent == 0 {
            continue;
        }
        if let Some(jar) = nodes.get_mut(&j) {
            jar.energy = jar.energy.saturating_sub(out.sent * 4);
        }
        if let Some((tp, ..)) = target {
            if let Some(m) = nodes.get_mut(&tp) {
                m.energy = m.energy.saturating_add(out.delivered * 4);
            }
        }
        sent_all += out.sent;
        delivered_all += out.delivered;
    }
    (sent_all, delivered_all)
}
