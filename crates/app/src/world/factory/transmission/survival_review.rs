use super::*;
use crate::fluid::VoxelScalePreset;
use crate::player::Player;
use crate::simulation::{Budget, residency::Residency};
use crate::world::{
    BlockId as B, WorldType, factory as f,
    inventory::{Item, ItemStack},
    rules::{GameMode, Rules},
};
use std::collections::HashSet;

const LOWER: IVec3 = IVec3::new(0, 100, 0);

struct Base {
    world: World,
    player: Player,
    size: i32,
    blocks: HashSet<IVec3>,
    chunks: HashSet<IVec3>,
}

impl Base {
    fn new(scale: VoxelScalePreset, cables: u32, ingots: u32) -> Self {
        let directory = std::env::temp_dir().join(format!(
            "axiom-wire-survival-{}-{scale:?}",
            std::process::id()
        ));
        let mut world = World::with_seed_in(WorldType::Superflat, scale, 115, &directory);
        world.rules = Rules::new_world(GameMode::Survival);
        for (item, count) in [
            (Item::Block(B::PowerCable), cables),
            (Item::Resource(8), ingots),
        ] {
            assert_eq!(world.inventory.try_insert(ItemStack::new(item, count)).1, 0);
        }
        let size = f::step(&world);
        world.sync_from_inventory();
        Self {
            world,
            player: Player::new(),
            size,
            blocks: HashSet::new(),
            chunks: HashSet::new(),
        }
    }

    fn cell(&self, metres: IVec3) -> IVec3 {
        metres * self.size
    }

    fn fill(&mut self, low: IVec3, high: IVec3, block: B) {
        let low = self.cell(low);
        let high = self.cell(high);
        let mut edits = Vec::new();
        for x in low.x..high.x {
            for y in low.y..high.y {
                for z in low.z..high.z {
                    edits.push((IVec3::new(x, y, z), block));
                }
            }
        }
        self.world.set_many(&edits);
    }

    fn pads(&mut self, p: IVec3) {
        self.fill(p - IVec3::Y, p + IVec3::new(1, 0, 1), B::Stone);
    }

    fn craft(&mut self) {
        let item = Item::Block(B::PowerCable);
        let before = self.world.inventory.count_item(item);
        let bench = self.cell(LOWER + IVec3::new(-4, 0, -4));
        self.world.set(bench, B::Workbench);
        self.world.factory.bench = Some(bench);
        let operator = bench.as_vec3() + Vec3::X * self.size as f32;
        assert_eq!(
            f::action(
                &mut self.world,
                operator,
                f::Action::Craft(Kind::TransmissionTower)
            ),
            Some(B::TransmissionTower)
        );
        assert_eq!(self.world.inventory.count_item(item), before - 4);
    }

    fn place(&mut self, p: IVec3) {
        let p = self.cell(p);
        self.player.pos = p.as_vec3() + Vec3::new(2.0, 0.0, 2.0) * self.size as f32;
        let item = Item::Block(B::TransmissionTower);
        let before = self.world.inventory.count_item(item);
        assert!(f::place(
            &mut self.world,
            p,
            B::TransmissionTower,
            &self.player,
            Some(item),
            &mut self.blocks,
            &mut self.chunks
        ));
        assert_eq!(self.world.inventory.count_item(item), before - 1);
        assert_eq!(self.world.factory.nodes[&p].kind, Kind::TransmissionTower);
    }

    fn source(&mut self) {
        self.pads(LOWER);
        self.place(LOWER);
        for x in 0..4 {
            let p = self.cell(LOWER + IVec3::new(x, 0, 3));
            f::fixture_place(&mut self.world, p, Kind::Generator)
                .unwrap()
                .input[3] = 2048;
        }
        for _ in 0..6 {
            self.tick();
        }
    }

    fn loads(&mut self, p: IVec3, count: i32) -> Vec<IVec3> {
        (0..count)
            .map(|x| {
                let p = self.cell(p + IVec3::new(x, 0, 3));
                f::fixture_place(&mut self.world, p, Kind::Crusher).unwrap();
                p
            })
            .collect()
    }

    fn tick(&mut self) {
        f::tick_power(&mut self.world, 0.25);
    }
}

#[test]
fn survival_quarry_preview_predicts_red_span_and_supplies_excavation() {
    let mut base = Base::new(VoxelScalePreset::OneMeter, 4, 3);
    base.fill(
        LOWER + IVec3::new(-4, -3, -5),
        LOWER + IVec3::new(31, 0, 7),
        B::Stone,
    );
    base.fill(
        LOWER + IVec3::new(5, -2, -3),
        LOWER + IVec3::new(23, 0, 3),
        B::Air,
    );
    base.craft();
    base.source();
    let rim = LOWER + IVec3::X * 24;
    base.pads(rim);
    let quarry = base.cell(rim + IVec3::new(0, 0, -3));
    let n = f::fixture_place(&mut base.world, quarry, Kind::Quarry).unwrap();
    n.facing = IVec3::NEG_X;
    n.mode = 0;
    n.target = 1;
    n.enabled = true;
    let cut = f::quarry::Path::new(quarry, n, base.size).cell(0);
    base.world.set(cut, B::Stone);
    let loads = base.loads(rim, 4);
    let receiver = base.cell(rim);
    let lower = base.cell(LOWER);
    let mut lines = Vec::new();
    base.player.pos = receiver.as_vec3() + Vec3::new(3.0, 0.0, 1.0);
    let summary = crate::mesh::models::transmission::overlay(
        &base.world,
        &base.player,
        Some((receiver - IVec3::Y, receiver)),
        Some(B::TransmissionTower),
        &mut lines,
    )
    .unwrap();
    assert_eq!(summary.links, 1);
    assert_eq!(summary.requested, 320);
    assert_eq!(summary.grid.flow, 256);
    assert!(
        lines
            .iter()
            .any(|v| v.color[0] == 1.0 && v.color[1] < 0.1 && v.color[3] > 2.0)
    );
    assert!(!base.world.factory.nodes.contains_key(&receiver));
    assert!(
        loads
            .iter()
            .all(|p| base.world.factory.nodes[p].energy == 0)
    );
    base.place(rim);
    base.tick();
    let (a, b, wire) = base.world.factory.tower_spans().next().unwrap();
    assert!([a, b].contains(&receiver) && [a, b].contains(&lower));
    assert_eq!(wire.flow, summary.grid.flow);

    let mut sources = Residency::default();
    let mut cursor = 0;
    for _ in 0..4 {
        f::extraction::tick_world(
            &mut base.world,
            &base.player,
            0.25,
            &mut sources,
            &mut cursor,
            Budget::UNBOUNDED,
            &mut base.blocks,
            &mut base.chunks,
        );
        if base.world.get(cut) == B::Air {
            break;
        }
        base.tick();
    }
    assert_eq!(base.world.get(cut), B::Air);
    assert_eq!(
        base.world.factory.nodes[&quarry].blocks.output[f::blocks::Material::Stone.index()],
        1
    );
    println!(
        "Quarry survival: {} kW requested, {} kW forecast and delivered across the span, stone excavated",
        summary.requested, wire.flow
    );
}

#[test]
fn survival_multifloor_routes_around_wall_and_replans_after_terrain_edit() {
    let mut base = Base::new(VoxelScalePreset::HalfMeter, 8, 6);
    base.fill(
        LOWER + IVec3::new(-4, -1, -4),
        LOWER + IVec3::new(7, 0, 7),
        B::Stone,
    );
    base.fill(
        LOWER + IVec3::new(20, 11, -4),
        LOWER + IVec3::new(26, 12, 8),
        B::Stone,
    );
    base.craft();
    base.craft();
    base.source();
    let upper = LOWER + IVec3::new(20, 12, 0);
    let relay = LOWER + IVec3::new(8, 14, 12);
    let low = LOWER + IVec3::new(9, 8, -2);
    let high = LOWER + IVec3::new(12, 15, 3);
    base.fill(low, high, B::Stone);
    base.pads(upper);
    base.pads(relay);
    let upper_cell = base.cell(upper);
    let lower_cell = base.cell(LOWER);
    let relay_cell = base.cell(relay);
    let loads = base.loads(upper, 2);

    {
        let plan = preview(&base.world, upper_cell, Kind::TransmissionTower);
        assert!(plan.summary.blocked);
        assert!(plan.spans.is_empty());
        assert_eq!(plan.summary.grid.flow, 0);
    }
    base.place(relay);
    base.tick();
    {
        let plan = preview(&base.world, upper_cell, Kind::TransmissionTower);
        assert!(plan.summary.blocked);
        assert_eq!(plan.summary.links, 1);
        let (a, b, reading) = plan.spans[0];
        assert!([a, b].contains(&relay_cell) && [a, b].contains(&upper_cell));
        assert_eq!(reading.status().0, "Flowing");
        assert_eq!(reading.flow, 128);
    }
    base.place(upper);
    base.tick();
    assert!(loads.iter().all(|p| base.world.factory.nodes[p].energy > 0));
    assert!(
        base.world
            .factory
            .tower_spans()
            .all(|(a, b, _)| !([a, b].contains(&upper_cell) && [a, b].contains(&lower_cell)))
    );

    base.fill(low, high, B::Air);
    base.tick();
    assert!(
        base.world
            .factory
            .tower_spans()
            .any(|(a, b, _)| [a, b].contains(&upper_cell) && [a, b].contains(&lower_cell))
    );
    base.fill(low, high, B::Stone);
    base.tick();
    assert!(
        base.world
            .factory
            .tower_spans()
            .any(|(a, b, _)| [a, b].contains(&upper_cell) && [a, b].contains(&relay_cell))
    );
    println!(
        "Multi-floor survival: 128 kW forecast around an obstruction, direct span restored after opening and relay restored after rebuilding"
    );
}
