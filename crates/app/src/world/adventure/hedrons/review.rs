//! Scripted native playtest. Only armed by the disposable receiver review.
use super::{Hedron, TAP_MODE, TAP_RATING, chamber, exposure, report};
use crate::{
    player::Player,
    world::{
        self, BlockId as B, DayNightCycle, World, effects,
        factory::{self, Action, Kind},
        interaction,
        inventory::{Item, ItemStack},
    },
};
use glam::{IVec3, Quat, Vec3};
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};
mod survival;

pub(crate) struct Facility {
    large: bool,
    survival: Option<survival::Run>,
    core: IVec3,
    taps: Vec<IVec3>,
    crushers: Vec<IVec3>,
    hole: IVec3,
    pressure_at: Vec3,
    baseline: f32,
    phase: Phase,
    changed: Instant,
    product_before_repair: u32,
    sampled_frames: u64,
    loaded_frames: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    Survey,
    Production,
    Capture,
    Breach,
    Repair,
    Recovered,
    Done,
}

impl Facility {
    pub(crate) fn from_env() -> Option<Self> {
        let (large, survival) = match std::env::var("VOXEL_HEDRON_FACILITY_REVIEW").ok()?.as_str() {
            "playtest" => (false, None),
            "large" => (true, None),
            "survival" => (false, Some(survival::Run::default())),
            _ => return None,
        };
        Some(Self {
            large,
            survival,
            core: IVec3::ZERO,
            taps: Vec::new(),
            crushers: Vec::new(),
            hole: IVec3::ZERO,
            pressure_at: Vec3::ZERO,
            baseline: 0.0,
            phase: Phase::Survey,
            changed: Instant::now(),
            product_before_repair: 0,
            sampled_frames: 0,
            loaded_frames: 0,
        })
    }

    pub(crate) fn install(
        &mut self,
        world: &mut World,
        player: &mut Player,
        day: &mut DayNightCycle,
    ) {
        assert_eq!(
            world.voxel_scale.meters(),
            1.0,
            "facility fixture uses metre blocks"
        );
        let cfg = world.sample_config();
        let Some(source) = (-3..=3)
            .flat_map(|z| (-3..=3).filter_map(move |x| super::site_for(&cfg, x, z)))
            .min_by_key(|h| i64::from(h.base.x).pow(2) + i64::from(h.base.z).pow(2))
        else {
            eprintln!("hills review: no natural hedron within 3 sites of origin; facility review disabled");
            self.survival = None;
            self.large = false;
            self.phase = Phase::Done;
            return;
        };
        world.rules.mode = world::rules::GameMode::Creative;
        self.core = source.placement().core(1.0);
        let radius = if self.large {
            10
        } else if self.survival.is_some() {
            5
        } else {
            6
        };
        // Keep the shielding above the original soil and below the socket.
        let floor = source.base.y - 2 - self.core.y;
        self.hole = self.core + IVec3::Z * radius;
        self.pressure_at = self.hole.as_vec3() + Vec3::new(0.5, 0.5, 1.0);
        let work_edge = if self.large { 25 } else { 12 };
        let mut edits = Vec::new();
        for x in -radius - 2..=work_edge {
            for y in floor..=5 {
                for z in -radius - 2..=radius + 3 {
                    let cell = self.core + IVec3::new(x, y, z);
                    let chamber = (-radius..=radius).contains(&x) && z.abs() <= radius;
                    let shell =
                        chamber && (x.abs() == radius || z.abs() == radius || y == floor || y == 5);
                    let block = if shell {
                        if y == 0 && (x == radius || z == radius) && cell != self.hole {
                            B::WindowGlass
                        } else {
                            B::SteelPlate
                        }
                    } else if chamber {
                        source.placement().material(cell, 1.0).unwrap_or(B::Air)
                    } else if y == floor || (x > radius + 1 && y == -1) {
                        B::Concrete
                    } else {
                        B::Air
                    };
                    edits.push((cell, block));
                }
            }
        }
        Self::stabilize(source, self.core.y + floor + 1, &mut edits);
        // Excavate the footprint before placing impervious blocks. This also
        // lets a soil cell drain before it is replaced by the sealed floor.
        let excavation: Vec<_> = edits
            .iter()
            .filter_map(|&(cell, _)| (cell.y == self.core.y + floor).then_some((cell, B::Air)))
            .collect();
        world.set_many(&excavation);
        world.set_many(&edits);
        for y in floor..=5 {
            for x in -radius..=radius {
                for z in -radius..=radius {
                    if x.abs() == radius || z.abs() == radius || y == floor || y == 5 {
                        let cell = self.core + IVec3::new(x, y, z);
                        assert!(
                            chamber::shields(world.get(cell)),
                            "shield cell {cell:?} was {:?}",
                            world.get(cell)
                        );
                    }
                }
            }
        }
        assert_eq!(
            world.get(self.hole),
            B::SteelPlate,
            "shield fixture was not placed"
        );
        assert!(
            report(world, self.core.as_vec3(), 2.0)
                .first()
                .is_some_and(|row| row.captured),
            "authored pylons did not stabilize natural hedron"
        );

        if let Some(survival) = &mut self.survival {
            survival.install(world, player, self.core, radius);
            day.set_time_of_day(0.49);
            return;
        }

        let mut cables = HashSet::new();
        let tap_rows: &[i32] = if self.large { &[-5, -2, 2, 5] } else { &[0] };
        let feeder_x = radius + 2;
        for &z in tap_rows {
            let tap = self.core + IVec3::new(4, 0, z);
            world.set(tap - IVec3::Y, B::StoneBricks);
            if factory::fixture_place(world, tap, Kind::Generator).is_none() {
                eprintln!("review: tap fixture not placed at {tap:?}");
            }
            self.taps.push(tap);
            for x in 4..=feeder_x {
                cables.insert(self.core + IVec3::new(x, 0, z + 1));
            }
        }
        let work_rows: &[i32] = if self.large {
            &[-9, -6, -3, 0, 3, 6, 9]
        } else {
            &[0]
        };
        let work_cols: &[i32] = if self.large { &[16, 20, 24] } else { &[10] };
        let work_first = work_rows.first().copied().unwrap_or(0);
        let work_last = work_rows.last().copied().unwrap_or(0);
        let tap_last = tap_rows.last().copied().unwrap_or(0);
        for z in work_first..=work_last.max(tap_last + 1) {
            cables.insert(self.core + IVec3::new(feeder_x, 0, z));
        }
        for &z in work_rows {
            for x in feeder_x..=work_cols.last().copied().unwrap_or(10) {
                cables.insert(self.core + IVec3::new(x, 0, z));
            }
            for &x in work_cols {
                let crusher = self.core + IVec3::new(x, 0, z + 1);
                let Some(n) = factory::fixture_place(world, crusher, Kind::Crusher) else {
                    eprintln!("review: crusher fixture not placed at {crusher:?}");
                    continue;
                };
                // Crusher recipe 0 consumes 64 units of copper ore per batch.
                n.input[0] = 100 * 64;
                self.crushers.push(crusher);
                if self.large {
                    let battery = self.core + IVec3::new(x, 0, z - 1);
                    if factory::fixture_place(world, battery, Kind::Battery).is_none() {
                        eprintln!("review: battery fixture not placed at {battery:?}");
                    }
                }
            }
        }
        for &cell in &cables {
            if factory::fixture_place(world, cell, Kind::Cable).is_none() {
                eprintln!("hedron review: cable fixture not placed at {cell:?}");
            }
        }
        chamber::request(world, self.core);
        world.inventory.hotbar[0] = Some(ItemStack::new(Item::Block(B::SteelPlate), 1));
        world.sync_from_inventory();
        day.set_time_of_day(0.49);
        Self::look(
            world,
            player,
            self.hole.as_vec3() + Vec3::splat(0.5),
            Vec3::new(1.0, 0.0, 4.0),
        );
        self.changed = Instant::now();
        println!(
            "[hedron-facility] staged large={} core={:?} shell_edge_m={} taps={} crushers={} cable_cells={} factory_nodes={}",
            self.large,
            self.core,
            2 * radius + 1,
            self.taps.len(),
            self.crushers.len(),
            cables.len(),
            world.factory.nodes.len()
        );
    }

    fn stabilize(h: Hedron, bottom: i32, edits: &mut Vec<(IVec3, B)>) {
        let table = &*engine_content::mana_sources::TABLE;
        for foot in h.pylons() {
            for y in bottom..bottom + table.pylon_height {
                edits.push((IVec3::new(foot.x, y, foot.z), table.essences[h.row].pylon));
            }
        }
    }

    fn look(world: &World, player: &mut Player, target: Vec3, offset: Vec3) {
        player.gravity_frame = Quat::IDENTITY;
        player.pos = target + offset
            - Vec3::Y * world::player_eye_height_blocks(world.voxel_scale, player.scale);
        player.precise_pos = player.pos.as_dvec3();
        player.vel = Vec3::ZERO;
        player.flying = true;
        let aim = -offset.normalize();
        player.yaw = aim.x.atan2(-aim.z);
        player.pitch = aim.y.asin();
    }

    fn enter(&mut self, phase: Phase) {
        self.phase = phase;
        self.changed = Instant::now();
    }

    pub(crate) fn frame(
        &mut self,
        world: &mut World,
        player: &mut Player,
        blocks: &mut HashSet<IVec3>,
        chunks: &mut HashSet<IVec3>,
    ) -> Option<String> {
        if let Some(survival) = &mut self.survival {
            return survival.frame(world, player, blocks, chunks);
        }
        let (load, active_taps) = self.taps.iter().fold((0, 0), |(load, active), p| {
            let flow = world.factory.nodes[p].flow.max(0) as u32;
            (load + flow, active + usize::from(flow > 0))
        });
        if self.phase == Phase::Done {
            if self.large {
                assert!(
                    load <= TAP_RATING,
                    "collectors exceeded one source's capacity"
                );
                self.sampled_frames += 1;
                self.loaded_frames +=
                    u64::from(load == TAP_RATING && active_taps == self.taps.len());
            }
            return None;
        }
        let status = chamber::status(world, self.core);
        let throughput = world
            .factory
            .grid(self.taps[0])
            .map_or(0, |grid| grid.throughput);
        let product = self
            .crushers
            .iter()
            .map(|p| world.factory.nodes[p].output.iter().sum::<u32>())
            .sum::<u32>();
        assert!(
            load <= TAP_RATING,
            "collectors exceeded one source's capacity"
        );
        assert!(
            self.changed.elapsed() < Duration::from_secs(55),
            "phase {:?} stalled: shielding={:?}, collector={}, load={load}, throughput={throughput}, product={product}",
            self.phase,
            status.extraction_fault(),
            world.factory.nodes[&self.taps[0]].status,
        );

        match self.phase {
            Phase::Survey if matches!(status, chamber::Status::Sealed) => {
                assert_eq!(load, 0, "uncommissioned generator drew from the source");
                if !self.large {
                    let tap = self.taps[0].as_vec3() + Vec3::splat(0.5);
                    Self::look(world, player, tap, Vec3::X);
                    let effect = interaction::activate(world, player, 0, false, blocks, chunks);
                    println!("[hedron-facility] installer_interaction={effect:?}");
                }
                for &tap in &self.taps {
                    let at = if self.large {
                        tap.as_vec3() + Vec3::Y
                    } else {
                        player.pos
                    };
                    factory::action(world, at, Action::SetRecipe(tap, TAP_MODE));
                    assert_eq!(world.factory.nodes[&tap].mode, TAP_MODE);
                }
                let through_glass = if !self.large {
                    let tap = self.taps[0].as_vec3() + Vec3::splat(0.5);
                    Self::look(world, player, tap, Vec3::X * 2.9);
                    let effect = interaction::activate(world, player, 0, false, blocks, chunks);
                    println!("[hedron-facility] window_interaction={effect:?}");
                    matches!(effect, interaction::Effect::Block(cell) if cell == self.taps[0])
                } else {
                    false
                };
                for &tap in &self.taps {
                    let at = if self.large {
                        tap.as_vec3() + Vec3::Y
                    } else {
                        player.pos
                    };
                    factory::action(world, at, Action::SetTarget(tap, TAP_RATING));
                    assert_eq!(world.factory.nodes[&tap].target, TAP_RATING);
                }
                self.baseline = exposure(world, self.pressure_at);
                assert!(
                    self.baseline <= 0.005,
                    "intact wall failed to block exposure"
                );
                println!(
                    "[hedron-facility] commissioned exposure={:.4} through_shield_glass={}",
                    self.baseline, through_glass
                );
                self.enter(Phase::Production);
            }
            Phase::Production
                if load > 0 && throughput > 0 && product > 0 && active_taps == self.taps.len() =>
            {
                println!(
                    "[hedron-facility] operating taps_active={active_taps} load_kw={load} delivery_kw={throughput} product_units={product}"
                );
                if self.large {
                    let front = self.core.as_vec3() + Vec3::new(12.0, 0.0, 0.0);
                    Self::look(world, player, front, Vec3::new(16.0, 10.0, 18.0));
                    self.enter(Phase::Done);
                } else {
                    Self::look(
                        world,
                        player,
                        self.taps[0].as_vec3() + Vec3::splat(0.5),
                        Vec3::X * 2.9,
                    );
                    self.enter(Phase::Capture);
                    return Some("01-operating.png".into());
                }
            }
            Phase::Capture if self.changed.elapsed() >= Duration::from_secs(2) && load > 0 => {
                Self::look(
                    world,
                    player,
                    self.hole.as_vec3() + Vec3::splat(0.5),
                    Vec3::new(1.0, 0.0, 3.5),
                );
                match effects::replace(world, self.hole, B::SteelPlate, B::Air) {
                    Ok(commit) => {
                        commit.publish(world, blocks, chunks);
                    }
                    Err(effects::Failure::Deferred) => return None,
                    Err(error) => panic!("breach edit rejected: {error:?}"),
                }
                let pressure = exposure(world, self.pressure_at);
                assert!(matches!(
                    chamber::status(world, self.core),
                    chamber::Status::Pending
                ));
                assert!(
                    pressure > self.baseline + 0.10,
                    "breach did not expose exterior meter"
                );
                println!(
                    "[hedron-facility] breached cell={:?} before_load_kw={load} immediate_exposure={pressure:.4}",
                    self.hole
                );
                self.enter(Phase::Breach);
            }
            Phase::Breach
                if matches!(status, chamber::Status::Open(Some(chamber::Breach::Opening { cell, .. })) if cell == self.hole)
                    && world.factory.nodes[&self.taps[0]].status == "Shield Breach" =>
            {
                assert_eq!(load, 0);
                assert!(chamber::fault_history(world, self.core).into_iter().flatten()
                    .any(|fault| matches!(fault, chamber::Breach::Opening { cell, .. } if cell == self.hole)));
                println!(
                    "[hedron-facility] isolated load_kw=0 delivery_kw={throughput} fault_history=verified"
                );
                self.enter(Phase::Repair);
                return Some("02-breached.png".into());
            }
            Phase::Repair if self.changed.elapsed() >= Duration::from_secs(2) => {
                match effects::place(
                    world,
                    self.hole,
                    B::Air,
                    B::SteelPlate,
                    Some(0),
                    blocks,
                    chunks,
                ) {
                    Ok(()) => {}
                    Err(effects::Failure::Deferred) => return None,
                    Err(error) => panic!("repair edit rejected: {error:?}"),
                }
                assert!(
                    world.inventory.hotbar[0].is_none(),
                    "repair did not consume exactly one shield block"
                );
                let pressure = exposure(world, self.pressure_at);
                assert!(matches!(
                    chamber::status(world, self.core),
                    chamber::Status::Pending
                ));
                assert!(
                    pressure <= 0.005,
                    "repair did not restore passive shielding"
                );
                self.product_before_repair = product;
                println!(
                    "[hedron-facility] repaired immediate_exposure={pressure:.4} spent_steel=1"
                );
                self.enter(Phase::Recovered);
            }
            Phase::Recovered
                if matches!(status, chamber::Status::Sealed)
                    && load > 0
                    && throughput > 0
                    && product > self.product_before_repair =>
            {
                println!(
                    "[hedron-facility] PASS recovered load_kw={load} delivery_kw={throughput} product_units={product} post_repair_product_units={}",
                    product - self.product_before_repair
                );
                self.enter(Phase::Done);
                return Some("03-recovered.png".into());
            }
            _ => {}
        }
        None
    }
}

impl Drop for Facility {
    fn drop(&mut self) {
        if self.large {
            println!(
                "[hedron-facility] running_frames={} all_taps_at_capacity_frames={}",
                self.sampled_frames, self.loaded_frames
            );
        }
    }
}
