//! Power assemblies carry their own charge/configuration through inventory,
//! drops, death, sorting and saves. They never substitute for ordinary recipes.
use super::{Kind, Node, induction, power};

// Seven rate bits are part of the existing portable-item save contract.
const LIMIT_MASK: u32 = 0x7f;

/// Angel support field: a floating block may be placed only inside a powered
/// field. Returns remaining energy (mJ) after one fixed-step drain, or None
/// when the field is off, out of range, or cannot pay (placement rejected).
/// Pure; no caller yet.
#[allow(dead_code)]
pub fn angel_support(enabled: bool, center: [i32; 3], radius: i32, target: [i32; 3], energy_mj: u64, cost_mj: u64) -> Option<u64> {
    let d = [0, 1, 2].map(|i| i64::from(target[i] - center[i]));
    let r = i64::from(radius);
    if !enabled || d.iter().map(|v| v * v).sum::<i64>() > r * r {
        return None;
    }
    energy_mj.checked_sub(cost_mj)
}

/// Pocket room nested budget: a child room may be placed only while the nesting
/// depth stays under `max_depth` and the parent's block budget covers the child.
/// Returns the parent's remaining budget. Pure; not wired (no shell block yet).
#[allow(dead_code)]
pub fn pocket_nest_budget(depth: u8, max_depth: u8, parent_budget: u32, child_cost: u32) -> Option<u32> {
    if depth >= max_depth { return None; }
    parent_budget.checked_sub(child_cost)
}

/// Pocket port transfer: moves up to `want` units from one side to the other,
/// limited by source stock and destination room. Conserves the total.
/// Returns (source_after, dest_after, moved). Pure; not wired.
#[allow(dead_code)]
pub fn pocket_port_transfer(src: u32, dst: u32, dst_cap: u32, want: u32) -> (u32, u32, u32) {
    let moved = want.min(src).min(dst_cap.saturating_sub(dst));
    (src - moved, dst + moved, moved)
}

/// Remote detonator: a trigger fires every payload whose channel matches and
/// whose distance (blocks) is within range. Pure; no caller yet.
#[allow(dead_code)]
pub fn detonator_targets(channel: u8, origin: [i32; 3], range: i32, payloads: &[(u8, [i32; 3])]) -> Vec<usize> {
    let r2 = i64::from(range) * i64::from(range);
    payloads.iter().enumerate().filter(|(_, (c, p))| {
        let d: i64 = (0..3).map(|i| i64::from(p[i] - origin[i]).pow(2)).sum();
        *c == channel && d <= r2
    }).map(|(i, _)| i).collect()
}

#[cfg(test)]
mod packing_tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct PowerKit {
    pub kind: Kind,
    pub energy: u32,
    pub upgrade: u8,
    pub mode: u8,
    pub limit: u8,
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
    use super::*;
    use crate::{fluid::VoxelScalePreset, world::{World, WorldType, inventory::{Item, ItemStack, SurvivalInventory}}};
    use glam::IVec3;

    #[test]
    fn portable_codec_rejects_invalid_state_and_never_stacks_charge() {
        let kit = PowerKit { kind: Kind::Battery, energy: 23_456, upgrade: 1, mode: 2, limit: 12 };
        let item = Item::PowerKit(kit);
        let (tag, payload) = item.encode_u32();
        assert_eq!(Item::decode_u32(tag, payload).unwrap(), item);
        assert!(Item::decode_u32(tag, power::battery_capacity(1) + 1).is_err());
        assert!(PowerKit::decode(tag | (1 << 31), payload).is_err());
        let mut inv = SurvivalInventory::empty();
        assert_eq!(inv.try_insert(ItemStack { item, count: 2 }), (2, 0));
        assert_eq!(inv.hotbar.iter().flatten().filter(|s|s.item == item).count(), 2);
        assert!(inv.hotbar.iter().flatten().all(|s| s.count == 1));
    }

    #[test]
    fn charged_pickup_and_replace_preserve_parts_at_every_scale() {
        for scale in [VoxelScalePreset::OneMeter, VoxelScalePreset::HalfMeter, VoxelScalePreset::QuarterMeter] {
            let mut w = World::new(WorldType::Superflat, scale);
            let size = super::super::step(&w);
            let p = IVec3::new(4, 40, 4) * size;
            let n = super::super::fixture_place(&mut w, p, Kind::Battery).unwrap();
            n.upgrade = 2; n.energy = 123_456; n.mode = 1; n.target = 17;
            let expected = PowerKit::from_node(n).unwrap().unwrap();
            let mut blocks = Default::default();
            let mut chunks = Default::default();
            assert!(super::super::dismantle(&mut w, p, &mut blocks, &mut chunks));
            assert!(!w.factory.nodes.contains_key(&p));
            let item = Item::PowerKit(expected);
            assert_eq!(w.inventory.count_item(item), 1);
            w.sync_from_inventory(); w.reconcile_legacy_to_inventory();
            assert_eq!(w.inventory.count_item(Item::Block(Kind::Battery.block())), 0);
            let mut player = crate::player::Player::new();
            player.pos = p.as_vec3() + glam::Vec3::splat(12.0 * size as f32);
            assert!(super::super::place(&mut w, p, Kind::Battery.block(), &player, Some(item), &mut blocks, &mut chunks));
            assert_eq!(PowerKit::from_node(&w.factory.nodes[&p]).unwrap(), Some(expected));
            assert_eq!(w.inventory.count_item(item), 0);
        }
    }

    #[test]
    fn full_pack_leaves_charged_machine_in_world() {
        let mut w = World::new(WorldType::Superflat, VoxelScalePreset::OneMeter);
        for s in w.inventory.hotbar.iter_mut().chain(w.inventory.pack.iter_mut()) {
            *s = Some(ItemStack::new(Item::Block(crate::world::BlockId::Stone), 64));
        }
        let p = IVec3::new(4, 40, 4);
        super::super::fixture_place(&mut w, p, Kind::Battery).unwrap().energy = 1234;
        super::super::dismantle(&mut w, p, &mut Default::default(), &mut Default::default());
        assert_eq!(w.factory.nodes[&p].energy, 1234);
        assert_eq!(w.get(p), Kind::Battery.block());
    }
}

impl PowerKit {
    pub fn supports(kind: Kind) -> bool {
        matches!(kind, Kind::Battery | Kind::Transformer | Kind::ServiceTransformer | Kind::InductionPort | Kind::InductionCell | Kind::Tank)
    }

    /// Tanks carry whole water units in the payload word; power kits carry charge.
    pub fn is_tank(self) -> bool {
        self.kind == Kind::Tank
    }

    pub fn tank_capacity(self) -> u32 {
        super::extraction::water_capacity(self.kind, self.upgrade as u32)
    }

    /// Construct only a kit that the existing item codec can preserve exactly.
    /// A rejected pickup leaves the installed machine and inventory untouched.
    pub fn from_node(n: &Node) -> anyhow::Result<Option<Self>> {
        use anyhow::{Context, ensure};
        if !Self::supports(n.kind) {
            return Ok(None);
        }
        ensure!(n.target <= LIMIT_MASK,
            "Portable I/O Limit: Unlimited or 1-{LIMIT_MASK} kW");
        let tank = n.kind == Kind::Tank;
        // Packing must keep contents exactly: fractional or foreign buffers stay installed.
        ensure!(!tank || (n.separator_water_mg == 0 && n.energy == 0),
            "Tank Holds Partial Water");
        let kit = Self {
            kind: n.kind,
            energy: if tank { n.water } else { n.energy },
            upgrade: n.upgrade.try_into().context("Portable Upgrade Invalid")?,
            mode: n.mode.try_into().context("Portable Mode Invalid")?,
            limit: n.target as u8,
        };
        let (header, energy) = kit.encode();
        ensure!(Self::decode(header, energy).ok() == Some(kit),
            "Portable Configuration Invalid");
        Ok(Some(kit))
    }

    pub(super) fn node(self) -> Node {
        let mut n = Node::new(self.kind);
        if self.is_tank() { n.water = self.energy; } else { n.energy = self.energy; }
        n.upgrade = self.upgrade as u32;
        n.mode = self.mode as u32;
        n.target = self.limit as u32;
        n
    }

    // High kind bit follows the historic rate field. The second word is J/250.
    pub fn encode(self) -> (u32, u32) {
        let kind = self.kind as u32;
        (7 | (kind & 31) << 8 | (kind >> 5) << 24 | (self.upgrade as u32) << 13
            | (self.mode as u32) << 15 | (self.limit as u32) << 17, self.energy)
    }

    pub fn decode(header: u32, energy: u32) -> anyhow::Result<Self> {
        use anyhow::{Context, ensure};
        ensure!(header & 0xff == 7 && header >> 25 == 0, "Invalid power kit header");
        let kind = *Kind::ALL.get((((header >> 8) & 31) | (header >> 24) << 5) as usize).context("Unknown power kit")?;
        ensure!(Self::supports(kind), "Assembly cannot be packed");
        let kit = Self { kind, energy, upgrade: ((header >> 13) & 3) as u8,
            mode: ((header >> 15) & 3) as u8, limit: ((header >> 17) & LIMIT_MASK) as u8 };
        ensure!(u32::from(kit.upgrade) <= kind.max_upgrade() && (kind.upgradable() || kit.upgrade == 0),
            "Invalid portable upgrade");
        ensure!((kit.mode as usize) < kind.modes().len().max(1), "Invalid portable mode");
        ensure!(kit.limit == 0 || (kind == Kind::Battery && kit.limit as u32 <= power::battery_rate(kit.upgrade as u32)), "Invalid portable I/O limit");
        let cap = match kind {
            Kind::Battery => power::battery_capacity(kit.upgrade as u32),
            Kind::Transformer => power::transformer_rate(kit.upgrade as u32) * 2,
            Kind::ServiceTransformer => super::residential::TRANSFORMER_KW * 2,
            Kind::InductionCell => induction::CELL_CAPACITY,
            Kind::Tank => kit.tank_capacity(),
            _ => induction::MAX_CAPACITY, // legacy pools may still live on ports
        };
        ensure!(energy <= cap, "Portable charge exceeds capacity");
        Ok(kit)
    }
}
