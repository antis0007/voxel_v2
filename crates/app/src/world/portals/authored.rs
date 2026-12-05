//! Additive compiled portal layouts. Never writes terrain, saves, or crystal links.
use super::{Frame, Network, Portal, gates};
use crate::world::WorldType;
use engine_content::portal_layout::{Dimension, LAYOUT, Layout};
use glam::{DQuat, DVec2, DVec3};
use std::{borrow::Cow, sync::LazyLock};

pub fn build(layout: &Layout, dimension: Dimension) -> anyhow::Result<Network> {
    layout
        .validate()
        .map_err(|e| anyhow::anyhow!("Invalid portal layout: {e:?}"))?;
    let mut result = Network::default();
    for link in layout.links.iter().filter(|link| link.enabled) {
        let Some(a) = layout.nodes.iter().find(|node| node.id == link.from) else {
            continue;
        };
        let Some(b) = layout.nodes.iter().find(|node| node.id == link.to) else {
            continue;
        };
        if a.dimension != dimension {
            continue;
        }
        let frame = |node: &engine_content::portal_layout::Node| Frame {
            center: DVec3::from_array(node.position),
            rotation: DQuat::from_rotation_y(node.yaw_degrees.to_radians()),
            half_size: DVec2::from_array(node.half_size),
        };
        // Stable across row reordering; reserved namespace avoids crystal/maze IDs.
        let hash = link.id.bytes().fold(0xcbf29ce484222325u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
        });
        let id = 0xf000000000000000 | ((hash & 0x07ffffffffffffff) << 1);
        let portal = Portal {
            id,
            source: gates::realm(),
            destination: gates::realm(),
            entrance: frame(a),
            exit: frame(b),
        };
        if link.two_way {
            result.portals.push(portal.reverse(id + 1));
        }
        result.portals.push(portal);
    }
    result.validate()?;
    Ok(result)
}

pub fn portals(kind: WorldType) -> &'static [Portal] {
    // A refused layout logs once and publishes no authored portals; it never panics.
    fn layout_network(dimension: Dimension, name: &str) -> Network {
        build(&LAYOUT, dimension).unwrap_or_else(|e| {
            eprintln!("[portals] {name} portal layout refused: {e:#}");
            Network::default()
        })
    }
    static SURFACE: LazyLock<Network> =
        LazyLock::new(|| layout_network(Dimension::Surface, "Surface"));
    static HELL: LazyLock<Network> = LazyLock::new(|| layout_network(Dimension::Hell, "Hell"));
    static MANYFOLD: LazyLock<Network> =
        LazyLock::new(|| layout_network(Dimension::Manyfold, "Manyfold"));
    fn slice(n: &'static Network) -> &'static [Portal] {
        &n.portals
    }
    match kind {
        WorldType::Nether => slice(&HELL),
        WorldType::Manyfold => slice(&MANYFOLD),
        WorldType::Hall | WorldType::Realm(_) => &[],
        _ => slice(&SURFACE),
    }
}

pub fn append(kind: WorldType, network: &mut Network) {
    let portals = portals(kind);
    // Existing saved gates take priority. Never publish half a two-way route.
    if network.portals.len() + portals.len() <= super::MAX_PORTALS {
        network.portals.extend_from_slice(portals);
    }
}

pub fn combined(kind: WorldType, existing: &Network) -> Cow<'_, Network> {
    if portals(kind).is_empty() || existing.portals.len() + portals(kind).len() > super::MAX_PORTALS
    {
        return Cow::Borrowed(existing);
    }
    let mut network = existing.clone();
    append(kind, &mut network);
    Cow::Owned(network)
}
