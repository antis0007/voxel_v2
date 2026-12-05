use super::{B, IVec3, Item, ItemStack, Player, Vec3, World, f, world};
use crate::world::inventory::{ArmorTier, EquipSlot, SurvivalInventory};
use crate::world::rules::{GameMode, Rules};
use std::{collections::HashSet, path::PathBuf, time::Instant};

const OVERLOAD: &str = "residential-transformer-overload.png";
const ISOLATION: &str = "residential-breaker-isolation.png";
const HOMES: [IVec3; 3] = [IVec3::new(-4, 1, 3), IVec3::new(0, 1, 3), IVec3::new(4, 4, 3)];

#[derive(PartialEq, Eq)]
enum Phase {
    Overload,
    OpenBreaker,
    Isolation,
    Finish,
    Done,
}

pub(super) struct Review {
    origin: IVec3,
    directory: PathBuf,
    phase: Phase,
    capture: Option<&'static str>,
    started: Instant,
}

impl Review {
    pub fn new() -> Self {
        Self {
            origin: IVec3::ZERO,
            directory: std::env::var_os("VOXEL_CAPTURE_DIR").map(PathBuf::from).unwrap_or_default(),
            phase: Phase::Overload,
            capture: None,
            started: Instant::now(),
        }
    }

    pub fn install(&mut self, w: &mut World, p: &mut Player) {
        use f::Kind::{Cable, Generator, ServiceMeter, ServiceTransformer};
        assert_eq!(f::step(w), 1);
        w.set_rules(Rules::new_world(GameMode::Survival));
        w.inventory = SurvivalInventory::empty();
        world::storage::set_autosave_enabled(false);
        self.origin = IVec3::Y * (world::terrain_height(&w.sample_config(), 0, 0) + 20);
        let o = self.origin;
        let mut site = Vec::new();
        for x in -8..=8 {
            for z in -7..=10 {
                site.push((o + IVec3::new(x, -1, z), B::Concrete));
            }
        }
        for (home, siding) in HOMES.into_iter().zip([B::Planks, B::StoneBricks, B::Concrete]) {
            let height = home.y + 2;
            for y in 0..=height {
                for x in -1..=1 {
                    for z in 4..=8 {
                        let block = match (x, y, z) {
                            (0, 0 | 1, 4) => continue,
                            (_, y, _) if y == height => B::SteelPlate,
                            (0, 2 | 5, 4) => B::WindowGlass,
                            (_, 3, _) => siding,
                            (-1 | 1, _, _) | (_, _, 4 | 8) => siding,
                            _ => continue,
                        };
                        site.push((o + IVec3::new(home.x + x, y, z), block));
                    }
                }
            }
        }
        w.set_many(&site);
        self.camera(w, p);
        let bench = o + IVec3::new(-5, 0, -4);
        w.set(bench, B::Workbench);
        w.factory.bench = Some(bench);
        for (resource, count) in [(6, 8), (7, 1), (8, 3), (12, 3), (15, 4), (16, 2)] {
            assert_eq!(w.inventory.try_insert(ItemStack::new(Item::Resource(resource), count)).1, 0);
        }
        w.sync_from_inventory();
        let bench_operator = bench.as_vec3() + Vec3::X;
        for (batch, kind) in [Cable; 4].into_iter()
            .chain([ServiceTransformer, ServiceMeter, ServiceMeter, ServiceMeter]).enumerate()
        {
            assert_eq!(f::action(w, bench_operator, f::Action::Craft(kind)), Some(kind.block()),
                "workbench crafting batch {batch} for {kind:?}");
        }
        let mut blocks = HashSet::new();
        let mut chunks = HashSet::new();
        let mut place = |w: &mut World, at, kind: f::Kind| {
            let b = kind.block();
            assert!(f::place(w, o + at, b, p, Some(Item::Block(b)), &mut blocks, &mut chunks));
            assert!(w.factory.nodes.get(&(o + at)).is_some_and(|n| n.kind == kind),
                "placed {kind:?} at {at:?}");
        };
        place(w, IVec3::ZERO, ServiceTransformer);
        for x in -3..=-1 {
            place(w, IVec3::new(x, 0, 0), Cable);
            // Keep generation on the opposite side of the primary cable run
            // so the copper service cannot tap a generator directly.
            if let Some(g) = f::fixture_place(w, o + IVec3::new(x, 0, -1), Generator) {
                g.input[3] = 8192;
            }
        }
        let primary = o - IVec3::X;
        f::action(w, primary.as_vec3() + Vec3::Z, f::Action::UpgradeMachine(primary));
        assert!((-3..=-1).all(|x| w.factory.nodes[&(o + IVec3::new(x, 0, 0))].upgrade == 1));
        // Bring the secondary out the right side, then across the frontage.
        for at in [IVec3::new(1, 0, 0), IVec3::new(1, 0, 1)] {
            place(w, at, Cable);
        }
        for x in -4..=4 {
            place(w, IVec3::new(x, 0, 2), Cable);
        }
        for home in HOMES {
            for y in 0..home.y {
                place(w, IVec3::new(home.x, y, home.z), Cable);
            }
            place(w, home, ServiceMeter);
            let at = o + home;
            f::action(w, at.as_vec3() - Vec3::Z, f::Action::SetRecipe(at, 2));
            assert_eq!(f::residential::demand(&w.factory.nodes[&at]), 12);
        }
        w.inventory.equipment[EquipSlot::Head as usize] = Some(ItemStack::new(
            Item::Armor(EquipSlot::Head, ArmorTier::Electrician), 1,
        ));
        if let Some(held) = w.inventory.hotbar[0].take() {
            assert_eq!(w.inventory.try_insert_pack_first(held).1, 0);
        }
        w.sync_from_inventory();
        self.started = Instant::now();
        println!("[residential-survival] three crafted services, including an upper floor, and a 32 kW transformer");
    }

    fn camera(&self, w: &World, p: &mut Player) {
        let o = self.origin.as_vec3();
        // Keep the transformer within the normal five-metre inspection ray.
        p.pos = o + Vec3::new(0.5, 0.03, -4.8);
        p.vel = Vec3::ZERO;
        p.flying = false;
        let aim = (o + Vec3::new(0.5, 0.87, 0.05) - p.eye(w.voxel_scale)).normalize();
        p.yaw = aim.x.atan2(-aim.z);
        p.pitch = aim.y.asin();
    }

    pub fn frame(&mut self, w: &mut World, p: &mut Player) {
        self.camera(w, p);
        assert_eq!(w.rules.mode, GameMode::Survival);
        let transformer = &w.factory.nodes[&self.origin];
        let meters = HOMES.map(|at| &w.factory.nodes[&(self.origin + at)]);
        match self.phase {
            Phase::Overload if self.started.elapsed().as_secs_f32() >= 4.0
                && transformer.service_requested == 36 && transformer.service_delivered == 32 =>
            {
                assert_eq!(f::residential::status(transformer).0, "Overloaded");
                assert_eq!(meters.iter().filter(|n| n.service_delivered == 12).count(), 2);
                println!("[residential-survival] CAPTURE overload: 36 kW requested, 32 kW delivered, two homes fully powered");
                self.capture = Some(OVERLOAD);
                self.phase = Phase::OpenBreaker;
            }
            Phase::OpenBreaker if self.directory.join(OVERLOAD).is_file() => {
                let at = self.origin + HOMES[0];
                f::action(w, at.as_vec3() - Vec3::Z, f::Action::Toggle(at));
                assert!(!w.factory.nodes[&at].enabled);
                self.started = Instant::now();
                self.phase = Phase::Isolation;
            }
            Phase::Finish if self.directory.join(ISOLATION).is_file() => {
                println!("[residential-survival] PASS: breaker open, two homes remain at 12 kW each");
                self.phase = Phase::Done;
            }
            Phase::Isolation if self.started.elapsed().as_secs_f32() >= 2.0
                && transformer.service_requested == 24 && transformer.service_delivered == 24
                && !meters[0].enabled && meters[0].service_delivered == 0
                && meters[1..].iter().all(|n| n.enabled && n.service_delivered == 12 && n.service_energy > 0) =>
            {
                assert_eq!(f::residential::status(transformer).0, "Online");
                self.capture = Some(ISOLATION);
                self.phase = Phase::Finish;
            }
            _ => {}
        }
    }

    pub fn capture(&mut self) -> Option<PathBuf> {
        self.capture.take().map(|name| self.directory.join(name))
    }

    pub fn done(&self) -> bool {
        self.phase == Phase::Done
    }
}
