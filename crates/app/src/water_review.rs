//! Opt-in, unsaved in-engine movement review. Uses the normal player update.
use crate::{
    player::{FlyMode, Input, Player},
    world::{BlockId, World},
};
use glam::{IVec3, Vec3};

#[derive(Default)]
pub struct WaterReview {
    elapsed: f32,
    reset_flight: bool,
    jump_max: f32,
    flew: bool,
    reported: u8,
    captured_jump: bool,
    splash_view: bool,
    seam_view: bool,
    splash_count: u32,
    drain: Option<DrainReview>,
    /// Open-air block scene instead of the walled pool.
    block: bool,
}
/// Metres above the local ground. Above the streamed surface, so the scene's
/// chunks are meshed fresh; ground-level edits to resident chunks did not show.
pub const OPEN_BLOCK_ELEVATION: i32 = 79;

#[derive(Default)]
struct DrainReview {
    opened: bool,
    next_report: f32,
    next_publication_report: f32,
    next_capture: usize,
}

impl DrainReview {
    // The hole sits at both an X and a Y chunk seam. The open front exposes
    // the drop and its lower basin from the same fixed camera.
    const RIM: IVec3 = IVec3::new(0, 96, 2);

    fn install(world: &mut World, player: &mut Player) {
        let mut edits = Vec::new();
        for z in 0..=9 {
            for x in -7i32..=7 {
                for y in 86..=104 {
                    let floor = y == 86 || y == 96;
                    let rim = y > 96 && (x.abs() == 7 || z == 0 || z == 9);
                    let basin = y < 96 && (x.abs() == 7 || z == 0 || z == 9);
                    let block = if floor || rim && y < 100 || basin && (z != 9 || y <= 89) {
                        BlockId::StoneBricks
                    } else if (97..=98).contains(&y) && !rim {
                        BlockId::Water
                    } else {
                        BlockId::Air
                    };
                    edits.push((IVec3::new(x, y, z - 5), block));
                }
            }
        }
        world.set_many(&edits);
        *player = Player::new();
        let (position, target) = if crate::terrain_review::option("VOXEL_WATER_IMPACT_VIEW") {
            (Vec3::new(4.8, 90.0, 3.7), Vec3::new(0.5, 89.4, 2.5))
        } else {
            (Vec3::new(8.2, 100.5, 15.0), Vec3::new(-0.8, 96.0, 1.5))
        };
        player.pos = position;
        player.precise_pos = player.pos.as_dvec3();
        player.fly_mode = FlyMode::Creative;
        player.flying = true;
        let look = (target - player.eye(world.voxel_scale)).normalize();
        player.yaw = look.x.atan2(-look.z);
        player.pitch = look.y.asin();
    }

    fn step(&mut self, world: &mut World, elapsed: f32) {
        if elapsed >= 4.0 && !self.opened {
            self.opened = true;
            world.set(Self::RIM, BlockId::Air);
            // Also release an unsupported parcel on the other side of the seam.
            world.set_water_volume(IVec3::new(-1, 102, 3), 8);
        }
        if !self.opened || elapsed < self.next_report {
            return;
        }
        self.next_report = elapsed + 0.5;
        let water = |y| world.water_microlitres(IVec3::new(Self::RIM.x, y, Self::RIM.z));
        let (shaft, dry_rows) = (88..=96).map(water).fold((0, 0), |(sum, dry), fill| {
            (sum + fill, dry + usize::from(fill == 0))
        });
        let parcel = world.water_microlitres(IVec3::new(-1, 102, 3));
        println!("[drain-review] t={elapsed:.2} shaft_ul={shaft} dry_rows={dry_rows} rim_ul={} parcel_ul={parcel} pending={} particles={}",
            water(97), world.activity.pending(), world.adventure.particles.len());
    }
}

impl WaterReview {
    pub fn drain_view() -> Self {
        Self { drain: Some(DrainReview::default()), ..Self::default() }
    }

    pub fn seam_view() -> Self {
        Self { seam_view: true, ..Self::default() }
    }

    pub fn splash_view() -> Self {
        Self { splash_view: true, ..Self::default() }
    }

    pub fn open_block() -> Self {
        Self {
            block: true,
            ..Self::default()
        }
    }

    pub fn install(&mut self, world: &mut World, player: &mut Player) {
        if self.drain.is_some() {
            return DrainReview::install(world, player);
        }
        if self.block {
            return Self::install_block(world, player);
        }
        if self.seam_view {
            let mut edits = Vec::new();
            for z in -3..=3 {
                for x in -5..=5 {
                    let floor = if x < 0 { 95 } else { 94 };
                    edits.push((IVec3::new(x, floor, z), BlockId::StoneBricks));
                    edits.push((IVec3::new(x, floor + 1, z), BlockId::Water));
                }
            }
            world.set_many(&edits);
            for z in -3..=3 {
                for x in 0..=5 {
                    world.set_water_volume(IVec3::new(x, 95, z), 5);
                }
            }
            Self::reset(player, world.voxel_scale.meters());
            player.pos = Vec3::new(6.0, 99.0, 5.5);
            player.precise_pos = player.pos.as_dvec3();
            player.flying = true;
            let look = (Vec3::new(0.0, 95.7, 0.0) - player.pos - Vec3::Y * 1.6).normalize();
            player.yaw = look.x.atan2(-look.z);
            player.pitch = look.y.asin();
            return;
        }
        let n = (1.0 / world.voxel_scale.meters()).round() as i32;
        let mut edits = Vec::new();
        for y in 95 * n..108 * n {
            for z in -5 * n..6 * n {
                for x in -5 * n..6 * n {
                    let b = if y < 96 * n
                        || x == -5 * n
                        || x == 6 * n - 1
                        || z == -5 * n
                        || z == 6 * n - 1
                    {
                        BlockId::StoneBricks
                    } else if y < 100 * n {
                        BlockId::Water
                    } else {
                        BlockId::Air
                    };
                    edits.push((IVec3::new(x, y, z), b));
                }
            }
        }
        world.set_many(&edits);
        Self::reset(player, world.voxel_scale.meters());
        if self.splash_view {
            player.pos = Vec3::new(0.5, 100.8, 3.4) / world.voxel_scale.meters();
            player.precise_pos = player.pos.as_dvec3();
            player.flying = true;
            player.pitch = -0.64;
        }
    }

    /// A stone floor with one free-standing 3×2 water block in open air: the
    /// case where a water cell's side faces are exposed to the sky.
    fn install_block(world: &mut World, player: &mut Player) {
        let n = (1.0 / world.voxel_scale.meters()).round() as i32;
        // Sit on the local ground, not at a fixed Y: a floor below the grass is
        // invisible and the block then looks like it never spawned.
        let base = world.terrain_height_at(0, 0) + OPEN_BLOCK_ELEVATION;
        let mut edits = Vec::new();
        for z in -5 * n..6 * n {
            for x in -5 * n..6 * n {
                edits.push((IVec3::new(x, base * n, z), BlockId::Stone));
            }
        }
        world.set_many(&edits);
        for z in -n..n {
            for x in 0..3 * n {
                world.set_water_volume(IVec3::new(x, (base + 1) * n, z), 8);
            }
        }
        let scale = world.voxel_scale.meters();
        *player = Player::new();
        player.pos = Vec3::new(-2.5, (base + 2) as f32 + 0.4, 0.5) / scale;
        player.precise_pos = player.pos.as_dvec3();
        player.fly_mode = FlyMode::Creative;
        player.pitch = -0.12;
    }
    fn reset(player: &mut Player, scale: f32) {
        *player = Player::new();
        player.pos = Vec3::new(0.5, 97.0, 0.5) / scale;
        player.precise_pos = player.pos.as_dvec3();
        player.fly_mode = FlyMode::Creative;
        player.pitch = 0.15;
    }
    pub fn input(&mut self, player: &mut Player, input: &mut Input, world: &mut World, dt: f32) {
        self.elapsed += dt;
        if let Some(drain) = &mut self.drain {
            input.clear();
            drain.step(world, self.elapsed);
            return;
        }
        if self.seam_view {
            input.clear();
            return;
        }
        if self.splash_view {
            input.clear();
            if self.elapsed >= 4.0 + self.splash_count as f32 * 1.4
                && let Some(surface) = world.water_surface_at(Vec3::new(0.5, 99.9, 0.5))
            {
                world.adventure.splash(surface, 0.8);
                world.disturb_water_surface(surface, 0.8);
                self.splash_count += 1;
            }
            return;
        }
        if self.elapsed >= 6.0 && !self.reset_flight {
            Self::reset(player, world.voxel_scale.meters());
            self.reset_flight = true;
        }
        input.clear();
        input.jump = (2.0..4.5).contains(&self.elapsed)
            || (6.5..6.58).contains(&self.elapsed)
            || (6.68..10.5).contains(&self.elapsed);
    }
    pub fn observe(&mut self, player: &Player, scale: f32) -> Option<&'static str> {
        if let Some(drain) = &mut self.drain {
            let (at, name) = [(3.5, "drain-closed"), (4.4, "drain-opening"), (6.0, "drain-flowing"), (10.0, "drain-late")]
                .get(drain.next_capture).copied()?;
            if self.elapsed >= at {
                drain.next_capture += 1;
                return Some(name);
            }
            return None;
        }
        if self.splash_view || self.seam_view { return None; }
        let y = player.pos.y * scale;
        if self.elapsed < 6.0 {
            self.jump_max = self.jump_max.max(y);
        } else {
            self.flew |= player.flying && y > 101.0 && !player.swimming;
        }
        if self.elapsed < 6.0 && y > 100.2 && !self.captured_jump {
            self.captured_jump = true;
            return Some("jump-exit");
        }
        if self.elapsed >= 4.5 && self.reported == 0 {
            self.reported = 1;
            println!(
                "[water-review] jump={} scale={scale} peak_feet_m={:.3} surface_m=100 flying={}",
                if self.jump_max > 100.2 && !player.flying {
                    "PASS"
                } else {
                    "FAIL"
                },
                self.jump_max,
                player.flying
            );
            return None;
        }
        if self.elapsed >= 10.5 && self.reported == 1 {
            self.reported = 2;
            println!(
                "[water-review] flight={} scale={scale} feet_m={y:.3} swimming={} flying={}",
                if self.flew { "PASS" } else { "FAIL" },
                player.swimming,
                player.flying
            );
            return Some("flight-exit");
        }
        None
    }

    pub fn observe_publication(&mut self, cache: &crate::render::ChunkCache, revision: u64) {
        let Some(drain) = &mut self.drain else { return; };
        if !drain.opened || self.elapsed < drain.next_publication_report { return; }
        drain.next_publication_report = self.elapsed + 0.5;
        let surface = crate::world::chunk_coord_from_world_block(DrainReview::RIM);
        let shaft = surface - IVec3::Y;
        println!("[drain-mesh] t={:.2} world={revision} surface={:?} shaft={:?}", self.elapsed,
            cache.published_revision(surface), cache.published_revision(shaft));
    }
}

#[cfg(test)]
mod block_scene_tests {
    use super::*;
    use crate::fluid::VoxelScalePreset;
    use crate::world::WorldType;

    #[test]
    fn open_block_scene_has_water_in_air() {
        let mut world = World::with_seed(WorldType::Superflat, VoxelScalePreset::OneMeter, 7);
        let mut player = Player::new();
        WaterReview::open_block().install(&mut world, &mut player);
        let y = world.terrain_height_at(0, 0) + OPEN_BLOCK_ELEVATION + 1;
        assert_eq!(world.get(IVec3::new(1, y, 0)), BlockId::Water);
        assert_eq!(world.water_volume(IVec3::new(1, y, 0)), 8);
    }
}
