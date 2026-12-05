use super::{B, IVec3, Player, Vec3, World, f, world};
use crate::perf::CpuFrameStats;
use glam::Vec3Swizzles;
use std::{collections::HashSet, path::PathBuf, time::Instant};

const GENERATOR_LAYER: [&[u8; 9]; 9] = [
    b"#########",
    b"###H#I###",
    b"##IGHGI##",
    b"#HGIGHGI#",
    b"##HGIGH#C",
    b"#IGHGIGH#",
    b"##IGHGI##",
    b"###I#H###",
    b"#########",
];
const CABLE_LAYER: [&[u8; 9]; 9] = [
    b"#########",
    b"#########",
    b"###CCC###",
    b"##CCCCC##",
    b"##CCCCCCC",
    b"##CCCCC##",
    b"###CCC###",
    b"#########",
    b"#########",
];
const MODULES: i32 = 20;
const GENERATORS: usize = 480;
const FURNACES: usize = 640;
const RATING: u64 = 3_840;
const FACTORY_TICKS_PER_SECOND: u64 = engine_content::fabrication::TICKS_PER_SECOND as u64;
const DUST: usize = 9;
const INGOT: usize = 6;
const TRAVEL_METERS: f32 = 1_280.0;
const FLIGHT_SPEED: f32 = 120.0;
const STEADY_SECONDS: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Near,
    Departing,
    Travel,
    Away,
    Saving,
    Reload,
    Done,
}

pub(super) struct Review {
    phase: Phase,
    started: Instant,
    origin: IVec3,
    tower_chunks: HashSet<IVec3>,
    furnaces: Vec<IVec3>,
    last_second: usize,
    steady: usize,
    starting_output: u64,
    archived_samples: usize,
    capture: Option<&'static str>,
    flight: f32,
    worst_travel_generated: u64,
    worst_travel_delivered: u64,
    perf: Perf,
}

impl Review {
    pub(super) fn new(reload: bool) -> Self {
        Self {
            phase: if reload { Phase::Reload } else { Phase::Near },
            started: Instant::now(),
            origin: IVec3::ZERO,
            tower_chunks: HashSet::new(),
            furnaces: Vec::new(),
            last_second: 0,
            steady: 0,
            starting_output: 0,
            archived_samples: 0,
            capture: None,
            flight: 0.0,
            worst_travel_generated: RATING * FACTORY_TICKS_PER_SECOND,
            worst_travel_delivered: RATING * FACTORY_TICKS_PER_SECOND,
            perf: Perf::default(),
        }
    }

    pub(super) fn install(&mut self, w: &mut World, p: &mut Player) {
        assert_eq!(f::step(w), 1, "this tower layout uses one-metre blocks");
        world::storage::set_autosave_enabled(false);
        if self.phase == Phase::Reload {
            let Some(y) = w
                .factory
                .nodes
                .iter()
                .filter(|(_, node)| {
                    node.kind == f::Kind::Generator && node.mode == f::power::THERMOELECTRIC_MODE
                })
                .map(|(cell, _)| cell.y)
                .min()
            else {
                eprintln!("[thermoelectric] no saved thermal generators; reload skipped");
                return;
            };
            self.origin = IVec3::new(16, y - 1, 16);
            assert!(
                self.distance(p) >= TRAVEL_METERS,
                "save did not restore the remote player"
            );
        } else {
            assert!(
                !world::storage::quicksave_path().exists(),
                "use an empty save directory for the build pass"
            );
            let cfg = w.sample_config();
            self.origin = IVec3::new(16, world::terrain_height(&cfg, 16, 16) + 1, 16);
            assert!(
                w.factory.nodes.is_empty(),
                "use a fresh scratch world to build the tower"
            );
            self.build(w);
            p.pos = self.camera();
            look_at(p, self.origin.as_vec3() + Vec3::new(8.0, 28.0, 0.0));
        }
        p.vel = Vec3::ZERO;
        p.flying = true;
        let mut generators = 0;
        for (cell, node) in &w.factory.nodes {
            match node.kind {
                f::Kind::Generator => {
                    assert_eq!(node.mode, f::power::THERMOELECTRIC_MODE);
                    generators += 1;
                }
                f::Kind::Furnace => self.furnaces.push(*cell),
                _ => {}
            }
        }
        assert_eq!(generators, GENERATORS);
        assert_eq!(self.furnaces.len(), FURNACES);
        for y in 0..=MODULES * 3 {
            self.tower_chunks
                .insert(world::chunk_coord_from_world_block(
                    self.origin + IVec3::Y * y,
                ));
        }
        if self.phase == Phase::Reload {
            self.assert_archived(w);
            println!(
                "[thermoelectric] loaded far checkpoint distance_m={:.0} archived_tower_chunks={} ingots={}",
                self.distance(p),
                self.tower_chunks.len(),
                self.output(w)
            );
        } else {
            println!(
                "[thermoelectric] built modules={MODULES} height_m={} generators={GENERATORS} furnaces={FURNACES} rated_kw={RATING} assemblies={}",
                MODULES * 3 + 1,
                w.factory.nodes.len()
            );
        }
        self.started = Instant::now();
    }

    fn build(&self, w: &mut World) {
        let mut masonry = Vec::new();
        for y in 0..=MODULES * 3 {
            let separator = y % 3 == 0;
            let layer = if separator {
                CABLE_LAYER
            } else {
                GENERATOR_LAYER
            };
            for (z, row) in layer.into_iter().enumerate() {
                for (x, tile) in row.iter().enumerate() {
                    let cell = self.origin + IVec3::new(x as i32 - 4, y, z as i32 - 4);
                    match tile {
                        b'G' => {
                            if let Some(g) = f::fixture_place(w, cell, f::Kind::Generator) {
                                g.mode = f::power::THERMOELECTRIC_MODE;
                            }
                        }
                        b'C' => cable(w, cell),
                        b'H' => masonry.push((cell, B::ThermalHotBlock)),
                        b'I' => masonry.push((cell, B::ThermalColdBlock)),
                        _ => {
                            let outer = x == 0 || x == 8 || z == 0 || z == 8;
                            let corner = (x == 0 || x == 8) && (z == 0 || z == 8);
                            let block = if corner || y % 12 == 0 {
                                B::SteelPlate
                            } else if !separator {
                                B::WindowGlass
                            } else if outer {
                                B::Concrete
                            } else {
                                B::StoneBricks
                            };
                            masonry.push((cell, block));
                        }
                    }
                }
            }
        }
        for x in 5..8 {
            cable(w, self.origin + IVec3::new(x, 0, 0));
        }
        for y in 0..16 {
            for x in 8..28 {
                cable(w, self.origin + IVec3::new(x, y, 0));
                for (z, facing) in [(-1, -IVec3::Z), (1, IVec3::Z)] {
                    let Some(node) =
                        f::fixture_place(w, self.origin + IVec3::new(x, y, z), f::Kind::Furnace)
                    else {
                        continue;
                    };
                    node.input[DUST] = f::CAPACITY;
                    node.facing = facing;
                }
            }
        }
        for x in -6..30 {
            for z in -6_i32..=6 {
                let block = if z.abs() == 6 || x == -6 || x == 29 {
                    B::HazardPaint
                } else {
                    B::Concrete
                };
                masonry.push((self.origin + IVec3::new(x, -1, z), block));
            }
        }
        w.set_many(&masonry);
    }

    fn camera(&self) -> Vec3 {
        self.origin.as_vec3() + Vec3::new(42.0, 36.0, 48.0)
    }

    fn distance(&self, p: &Player) -> f32 {
        (p.pos - self.origin.as_vec3()).xz().length()
    }

    fn archived(&self, w: &World) -> bool {
        self.tower_chunks.iter().all(|chunk| {
            !w.chunks.contains_key(chunk) && w.regions.view.records.contains_key(chunk)
        })
    }

    fn assert_archived(&self, w: &World) {
        assert!(
            self.archived(w),
            "tower terrain must be archived and outside active world chunks"
        );
    }

    fn output(&self, w: &World) -> u64 {
        self.furnaces
            .iter()
            .map(|cell| u64::from(w.factory.nodes[cell].output[INGOT]))
            .sum::<u64>()
            / u64::from(engine_content::fabrication::UNITS_PER_ITEM)
    }

    pub(super) fn step(
        &mut self,
        w: &mut World,
        p: &mut Player,
        day: &mut world::DayNightCycle,
        saves: &mut world::storage::SaveService,
    ) {
        if matches!(self.phase, Phase::Departing | Phase::Done) {
            return;
        }
        assert!(
            self.started.elapsed().as_secs() < 120,
            "thermoelectric phase timed out: distance={:.0} archived={} grid={:?}",
            self.distance(p),
            self.archived(w),
            w.factory.grid(self.origin + IVec3::X * 4).map(|grid| (
                grid.generation,
                grid.load,
                grid.generators,
                grid.machines
            ))
        );
        if self.phase == Phase::Saving {
            saves.tick(Some(w), p, day);
            if !saves.busy() {
                assert!(!saves.failed, "checkpoint save failed: {:?}", saves.status);
                println!("[thermoelectric] PASS saved-away");
                self.phase = Phase::Done;
            }
            return;
        }
        if self.phase == Phase::Travel {
            self.flight =
                (self.flight + crate::simulation::STEP_SECONDS * FLIGHT_SPEED).min(TRAVEL_METERS);
            p.pos = self.camera() + Vec3::X * self.flight;
            p.vel = Vec3::ZERO;
            look_at(p, p.pos + Vec3::new(1.0, -0.36, 0.0));
        }
        let seconds = &w.factory.stats.seconds;
        if self.last_second == seconds.len() {
            return;
        }
        self.last_second = seconds.len();
        let Some(sample) = seconds.back() else {
            return;
        };
        let generated = sample.generated;
        let delivered = sample.delivered;
        let full = RATING * FACTORY_TICKS_PER_SECOND;
        if self.phase == Phase::Travel {
            self.worst_travel_generated = self.worst_travel_generated.min(generated);
            self.worst_travel_delivered = self.worst_travel_delivered.min(delivered);
            if self.flight == TRAVEL_METERS && self.archived(w) {
                self.perf.print("travel");
                println!(
                    "[thermoelectric] arrived distance_m={:.0} archived_tower_chunks={} lowest_generated_kw={:.1} lowest_delivered_kw={:.1}",
                    self.distance(p),
                    self.tower_chunks.len(),
                    self.worst_travel_generated as f64 / 4.0,
                    self.worst_travel_delivered as f64 / 4.0
                );
                assert_eq!(
                    self.worst_travel_generated, full,
                    "generation dropped during streaming"
                );
                assert_eq!(
                    self.worst_travel_delivered, full,
                    "factory power delivery dropped during streaming"
                );
                self.begin(Phase::Away);
            }
            return;
        }
        let label = match self.phase {
            Phase::Near => "near",
            Phase::Away => "away",
            _ => "reload",
        };
        if generated != full || delivered != full || sample.drawn != full {
            if self.steady == 0 && self.last_second <= 4 || self.steady != 0 {
                println!(
                    "[thermoelectric] {label} settling second={} generated_kw={:.1} delivered_kw={:.1} drawn_kw={:.1}",
                    self.last_second,
                    generated as f64 / 4.0,
                    delivered as f64 / 4.0,
                    sample.drawn as f64 / 4.0
                );
            }
            self.steady = 0;
            self.archived_samples = 0;
            self.perf = Perf::default();
            return;
        }
        if self.steady == 0 {
            self.starting_output = self.output(w);
            self.steady = 1;
            return;
        }
        // Environmental activity can legitimately bring back a chunk while
        // the player stays remote. Count cold observations and require full
        // delivery throughout the measurement, including these transitions.
        self.archived_samples += usize::from(self.phase != Phase::Near && self.archived(w));
        if self.steady < STEADY_SECONDS {
            self.steady += 1;
            return;
        }
        let produced = self.output(w) - self.starting_output;
        let Some(grid) = w.factory.grid(self.origin + IVec3::X * 4) else {
            println!("[thermoelectric] tower feeder missing");
            return;
        };
        assert_eq!(usize::from(grid.generators), GENERATORS);
        assert!(
            produced >= FURNACES as u64,
            "{produced} copper ingots under sustained load"
        );
        println!(
            "[thermoelectric] {label} steady_seconds={STEADY_SECONDS} distance_m={:.0} generated_kw={RATING} delivered_kw={RATING} consumed_kw={RATING} new_copper_ingots={produced} archived_samples={}",
            self.distance(p), self.archived_samples
        );
        self.perf.print(label);
        match self.phase {
            Phase::Near => {
                self.capture = Some("tower-under-load.png");
                self.begin(Phase::Departing);
            }
            Phase::Away => {
                self.capture = Some("checkpoint-away.png");
                saves.request(true);
                saves.tick(Some(w), p, day);
                self.begin(Phase::Saving);
            }
            Phase::Reload => {
                self.capture = Some("continued-after-reload.png");
                println!("[thermoelectric] PASS reloaded-away");
                self.phase = Phase::Done;
            }
            _ => unreachable!(),
        }
    }

    fn begin(&mut self, phase: Phase) {
        self.phase = phase;
        self.started = Instant::now();
        self.steady = 0;
        self.archived_samples = 0;
    }

    pub(super) fn presented(&mut self, seconds: f32, cpu: CpuFrameStats) {
        if self.phase == Phase::Departing {
            self.begin(Phase::Travel);
            return;
        }
        if self.steady > 0 || self.phase == Phase::Travel {
            self.perf.frame_ms.push(seconds * 1000.0);
            self.perf.gameplay_ms.push(cpu.gameplay_ms);
            self.perf.deferred_steps += cpu.simulation_work.fixed_steps_deferred_by_budget;
        }
    }

    pub(super) fn note_scene(&mut self, build_ms: f32, upload_ms: f32, vertices: usize) {
        if self.phase == Phase::Near && self.steady > 0 {
            self.perf.scene_build_ms.push(build_ms);
            self.perf.scene_upload_ms.push(upload_ms);
            self.perf.scene_vertices += vertices;
        }
    }

    pub(super) fn capture(&mut self) -> Option<PathBuf> {
        Some(PathBuf::from(std::env::var_os("VOXEL_CAPTURE_DIR")?).join(self.capture.take()?))
    }

    pub(super) fn done(&self) -> bool {
        self.phase == Phase::Done
    }
}

fn cable(w: &mut World, p: IVec3) {
    if let Some(node) = f::fixture_place(w, p, f::Kind::Cable) {
        node.upgrade = 2;
    }
}

fn look_at(p: &mut Player, target: Vec3) {
    let d = (target - p.pos - Vec3::Y * 1.6).normalize();
    p.yaw = d.x.atan2(-d.z);
    p.pitch = d.y.asin();
}

#[derive(Default)]
struct Perf {
    frame_ms: Vec<f32>,
    gameplay_ms: Vec<f32>,
    scene_build_ms: Vec<f32>,
    scene_upload_ms: Vec<f32>,
    scene_vertices: usize,
    deferred_steps: usize,
}

impl Perf {
    fn print(&mut self, phase: &str) {
        self.frame_ms.sort_unstable_by(f32::total_cmp);
        self.gameplay_ms.sort_unstable_by(f32::total_cmp);
        if !self.scene_build_ms.is_empty() {
            self.scene_build_ms.sort_unstable_by(f32::total_cmp);
            self.scene_upload_ms.sort_unstable_by(f32::total_cmp);
            println!("[thermoelectric] scene {phase} build_p50_ms={:.2} build_p95_ms={:.2} upload_p50_ms={:.2} upload_p95_ms={:.2} mean_dynamic_vertices={}",
                percentile(&self.scene_build_ms, 50), percentile(&self.scene_build_ms, 95),
                percentile(&self.scene_upload_ms, 50), percentile(&self.scene_upload_ms, 95),
                self.scene_vertices / self.scene_build_ms.len());
        }
        let count = self.frame_ms.len();
        let avg = self.frame_ms.iter().sum::<f32>() / count.max(1) as f32;
        println!(
            "[thermoelectric] perf {phase} frames={count} avg_fps={:.1} frame_p50_ms={:.2} frame_p95_ms={:.2} frame_p99_ms={:.2} gameplay_cpu_p95_ms={:.2} deferred_fixed_steps={}",
            1000.0 / avg,
            percentile(&self.frame_ms, 50),
            percentile(&self.frame_ms, 95),
            percentile(&self.frame_ms, 99),
            percentile(&self.gameplay_ms, 95),
            self.deferred_steps
        );
        *self = Self::default();
    }
}

fn percentile(samples: &[f32], pct: usize) -> f32 {
    samples
        .get((samples.len() * pct).div_ceil(100).saturating_sub(1))
        .copied()
        .unwrap_or_default()
}
