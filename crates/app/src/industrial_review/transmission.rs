use super::{B, IVec3, Item, ItemStack, Player, Vec3, World, f, world};
use crate::world::inventory::{ArmorTier, EquipSlot, SurvivalInventory};
use crate::world::rules::{GameMode, Rules};
use std::{collections::HashSet, path::PathBuf, time::Instant};

const QUARRY_PNG: &str = "quarry-red-preview.png";
const FACTORY_PNG: &str = "factory-wall-reroute.png";
const QUARRY_RIM: IVec3 = IVec3::new(24, 0, 0);
const UPPER: IVec3 = IVec3::new(20, 12, 0);
const RELAY: IVec3 = IVec3::new(8, 14, 12);
const BENCH: IVec3 = IVec3::new(-4, 0, -4);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Initial,
    Wall,
    Capture,
    QuarryPlaced,
    Done,
}

pub(super) struct Review {
    quarry: bool,
    phase: Phase,
    started: Instant,
    origin: IVec3,
    camera: Vec3,
    focus: Vec3,
    cut: IVec3,
    capture: Option<&'static str>,
    delivered: bool,
    directory: Option<PathBuf>,
}

impl Review {
    pub fn new(quarry: bool) -> Self {
        Self {
            quarry,
            phase: Phase::Initial,
            started: Instant::now(),
            origin: IVec3::ZERO,
            camera: Vec3::ZERO,
            focus: Vec3::ZERO,
            cut: IVec3::ZERO,
            capture: None,
            delivered: false,
            directory: std::env::var_os("VOXEL_CAPTURE_DIR").map(PathBuf::from),
        }
    }

    fn has_file(&self, name: &str) -> bool {
        self.directory
            .as_ref()
            .is_some_and(|d| d.join(name).is_file())
    }

    fn fill(&self, w: &mut World, lo: IVec3, hi: IVec3, block: B) {
        let cells = (lo.x..hi.x)
            .flat_map(|x| {
                (lo.y..hi.y).flat_map(move |y| {
                    (lo.z..hi.z).map(move |z| (self.origin + IVec3::new(x, y, z), block))
                })
            })
            .collect::<Vec<_>>();
        w.set_many(&cells);
    }

    fn place(
        &self,
        w: &mut World,
        player: &Player,
        local: IVec3,
        blocks: &mut HashSet<IVec3>,
        chunks: &mut HashSet<IVec3>,
    ) {
        let p = self.origin + local;
        let placed = f::place(
            w,
            p,
            B::TransmissionTower,
            player,
            Some(Item::Block(B::TransmissionTower)),
            blocks,
            chunks,
        );
        if !placed {
            return;
        }
        debug_assert!(w
            .factory
            .nodes
            .get(&p)
            .is_some_and(|n| n.kind == f::Kind::TransmissionTower));
    }

    pub fn install(&mut self, w: &mut World, player: &mut Player) {
        let stepped = f::step(w);
        debug_assert_eq!(stepped, 1);
        debug_assert!(w.factory.nodes.is_empty());
        w.set_rules(Rules::new_world(GameMode::Survival));
        w.inventory = SurvivalInventory::empty();
        world::storage::set_autosave_enabled(false);
        self.origin = IVec3::Y * (world::terrain_height(&w.sample_config(), 0, 0) + 20);
        self.fill(w, IVec3::new(-6, -3, -6), IVec3::new(7, 0, 8), B::Concrete);
        player.pos = self.origin.as_vec3() + Vec3::new(-2.0, 0.0, -2.0);
        let kit = Item::Block(B::TransmissionTower);
        let batches = if self.quarry { 1 } else { 2 };
        for (item, count) in [
            (Item::Block(B::PowerCable), batches * 4),
            (Item::Resource(8), batches * 3),
        ] {
            let _ = w.inventory.try_insert(ItemStack::new(item, count));
        }
        let bench = self.origin + BENCH;
        w.set(bench, B::Workbench);
        w.factory.bench = Some(bench);
        w.sync_from_inventory();
        for _ in 0..batches {
            let crafted = f::action(
                w,
                bench.as_vec3() + Vec3::X,
                f::Action::Craft(f::Kind::TransmissionTower),
            );
            debug_assert_eq!(crafted, Some(B::TransmissionTower));
        }
        self.place(
            w,
            player,
            IVec3::ZERO,
            &mut HashSet::new(),
            &mut HashSet::new(),
        );
        for x in 0..5 {
            let generator = self.origin + IVec3::new(x, 0, 3);
            if let Some(node) = f::fixture_place(w, generator, f::Kind::Generator) {
                node.input[3] = 8192;
            }
        }

        let (eye, look) = if self.quarry {
            self.fill(w, IVec3::new(3, -7, -7), IVec3::new(34, 0, 8), B::Stone);
            self.fill(w, IVec3::new(5, -6, -5), IVec3::new(23, 0, 6), B::Air);
            self.fill(w, IVec3::new(23, -1, -5), IVec3::new(34, 0, 7), B::Concrete);
            let p = self.origin + QUARRY_RIM - IVec3::Z * 3;
            if let Some(quarry) = f::fixture_place(w, p, f::Kind::Quarry) {
                quarry.facing = IVec3::NEG_X;
                quarry.mode = 0;
                quarry.target = 1;
                quarry.enabled = true;
            }
            self.cut = p + IVec3::new(-3, -1, -1);
            w.set(self.cut, B::Stone);
            for x in 0..4 {
                let pos = self.origin + QUARRY_RIM + IVec3::new(x, 0, 3);
                if f::fixture_place(w, pos, f::Kind::Crusher).is_none() {
                    eprintln!("[wire-survival] skipped crusher at {pos}: placement blocked");
                }
            }
            let _ = w.inventory.remove_item(kit, 1);
            w.inventory.return_transient_to_pack();
            if let Some(stack) = w.inventory.hotbar[0].take() {
                let _ = w.inventory.try_insert_pack_first(stack);
            }
            w.inventory.hotbar[0] = Some(ItemStack::new(kit, 1));
            (Vec3::new(27.9, 0.03, -1.8), Vec3::new(24.5, -0.01, 0.5))
        } else {
            self.fill(w, IVec3::new(-3, -1, -3), IVec3::new(7, 0, 8), B::Concrete);
            self.fill(
                w,
                IVec3::new(19, 11, -3),
                IVec3::new(29, 12, 8),
                B::Concrete,
            );
            self.fill(
                w,
                IVec3::new(7, 13, 11),
                IVec3::new(11, 14, 15),
                B::SteelPlate,
            );
            self.fill(
                w,
                IVec3::new(20, 0, 4),
                IVec3::new(21, 11, 5),
                B::SteelPlate,
            );
            self.fill(
                w,
                IVec3::new(27, 0, 7),
                IVec3::new(28, 11, 8),
                B::SteelPlate,
            );
            self.place(w, player, RELAY, &mut HashSet::new(), &mut HashSet::new());
            self.place(w, player, UPPER, &mut HashSet::new(), &mut HashSet::new());
            for x in 0..2 {
                if let Some(crusher) = f::fixture_place(
                    w,
                    self.origin + UPPER + IVec3::new(x, 0, 3),
                    f::Kind::Crusher,
                ) {
                    crusher.input[2] = 2048;
                }
            }
            w.inventory.equipment[EquipSlot::Head as usize] = Some(ItemStack::new(
                Item::Armor(EquipSlot::Head, ArmorTier::Electrician),
                1,
            ));
            self.fill(
                w,
                IVec3::new(23, 12, 23),
                IVec3::new(29, 13, 31),
                B::Concrete,
            );
            (Vec3::new(26.5, 13.03, 27.5), Vec3::new(10.0, 9.4, 4.5))
        };
        w.sync_from_inventory();
        if self.quarry {
            for _ in 0..8 {
                f::tick_power(w, 0.25);
            }
        }
        self.camera = self.origin.as_vec3() + eye;
        self.focus = self.origin.as_vec3() + look;
        self.frame_camera(w, player);
        self.started = Instant::now();
        println!(
            "[wire-survival] mode={:?} layout={}",
            w.rules.mode,
            if self.quarry { "quarry" } else { "factory" }
        );
    }

    fn frame_camera(&self, w: &World, player: &mut Player) {
        player.pos = self.camera;
        player.vel = Vec3::ZERO;
        player.flying = false;
        let direction = (self.focus - player.eye(w.voxel_scale)).normalize();
        player.yaw = direction.x.atan2(-direction.z);
        player.pitch = direction.y.asin();
    }

    pub fn observe_preview(
        &mut self,
        w: &World,
        hit: Option<(IVec3, IVec3)>,
        forecast: Option<f::transmission::Summary>,
    ) {
        if !self.quarry
            || self.phase != Phase::Initial
            || self.started.elapsed().as_secs_f32() < 4.0
        {
            return;
        }
        let rim = self.origin + QUARRY_RIM;
        if let Some(forecast) = forecast
            && hit.is_some_and(|(_, p)| p == rim)
            && forecast.grid.flow == 256
            && forecast.requested == 320
            && forecast.links == 1
        {
            assert_eq!(w.rules.mode, GameMode::Survival);
            assert!(!w.factory.nodes.contains_key(&rim));
            println!(
                "[wire-survival] CAPTURE before placement: {} kW requested, {} kW predicted",
                forecast.requested, forecast.grid.flow
            );
            self.capture = Some(QUARRY_PNG);
            self.phase = Phase::Capture;
        }
    }

    pub fn frame(
        &mut self,
        w: &mut World,
        player: &mut Player,
        blocks: &mut HashSet<IVec3>,
        chunks: &mut HashSet<IVec3>,
    ) {
        self.frame_camera(w, player);
        let link = |w: &World, a: IVec3, b: IVec3| {
            let (a, b) = (self.origin + a, self.origin + b);
            w.factory
                .tower_spans()
                .find(|(p, q, _)| (*p, *q) == (a, b) || (*p, *q) == (b, a))
                .map(|(_, _, reading)| reading.flow)
        };
        match (self.quarry, self.phase) {
            (true, Phase::Capture) if self.has_file(QUARRY_PNG) => {
                self.place(w, player, QUARRY_RIM, blocks, chunks);
                self.phase = Phase::QuarryPlaced;
            }
            (true, Phase::QuarryPlaced) => {
                self.delivered |= link(w, IVec3::ZERO, QUARRY_RIM) == Some(256);
                if self.delivered && w.get(self.cut) == B::Air {
                    println!(
                        "[wire-survival] PASS quarry: 256 kW after placement, stone excavated"
                    );
                    self.phase = Phase::Done;
                }
            }
            (false, Phase::Initial)
                if self.started.elapsed().as_secs_f32() >= 2.0
                    && link(w, IVec3::ZERO, UPPER).is_some() =>
            {
                self.fill(w, IVec3::new(9, 0, -2), IVec3::new(12, 15, 3), B::Concrete);
                w.publish_changes(blocks, chunks);
                self.started = Instant::now();
                self.phase = Phase::Wall;
                println!("[wire-survival] built wall across live direct span");
            }
            (false, Phase::Wall)
                if self.started.elapsed().as_secs_f32() >= 3.0
                    && link(w, IVec3::ZERO, UPPER).is_none()
                    && link(w, IVec3::ZERO, RELAY).is_some()
                    && link(w, RELAY, UPPER).is_some() =>
            {
                assert_eq!(w.rules.mode, GameMode::Survival);
                self.capture = Some(FACTORY_PNG);
                self.phase = Phase::Capture;
            }
            (false, Phase::Capture) if self.has_file(FACTORY_PNG) => {
                println!("[wire-survival] PASS factory: lower floor to relay to upper floor");
                self.phase = Phase::Done;
            }
            _ => {}
        }
    }

    pub fn capture(&mut self) -> Option<PathBuf> {
        let dir = self.directory.as_ref()?;
        self.capture.take().map(|name| dir.join(name))
    }

    pub fn done(&self) -> bool {
        self.phase == Phase::Done
    }
}
