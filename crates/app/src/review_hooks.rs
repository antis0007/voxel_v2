//! Compile-time shim for review and probe harnesses.
//!
//! Debug and test builds keep every review module active; release builds compile
//! them out and turn these hooks into zero-cost no-ops.

use crate::{
    cli::Cli,
    creative::CreativeState,
    perf::CpuFrameStats,
    player::{Input, Player},
    render::{ChunkCache, ChunkStreamer},
    simulation::WorldSimulation,
    world::{
        BlockId, DayNightCycle, PickHit, Readiness, World,
        factory::transmission::Summary as WirePlanSummary,
        storage::SaveService,
    },
};
use anyhow::Result;
use glam::{DVec3, IVec3, Vec3};
use std::{collections::HashSet, path::PathBuf};

/// Dispatch CLI-only review flags. Returns `None` in release builds or when no
/// review flag was requested.
#[cfg(any(test, debug_assertions))]
pub fn run_cli(_cli: &Cli) -> Option<Result<()>> {
    None
}

#[cfg(not(any(test, debug_assertions)))]
pub fn run_cli(_cli: &Cli) -> Option<Result<()>> {
    None
}

/// Per-session state for gated review harnesses.
#[cfg(any(test, debug_assertions))]
pub struct ReviewHooks {
    latency_probe: Option<crate::latency_probe::Probe>,
    readonly_picker: crate::world::ReadOnlyPicker,
    readonly_pick_review: bool,
    workshop_review: Option<crate::workshop_review::Review>,
    industrial_review: Option<crate::industrial_review::Review>,
    sandbox_review: Option<crate::sandbox_review::SandboxReview>,
}

#[cfg(not(any(test, debug_assertions)))]
pub struct ReviewHooks;

impl ReviewHooks {
    #[cfg(any(test, debug_assertions))]
    pub fn from_env(benchmark: bool, sandbox_review: bool) -> Self {
        Self {
            latency_probe: crate::latency_probe::Probe::from_env(benchmark),
            readonly_picker: crate::world::ReadOnlyPicker::default(),
            readonly_pick_review: std::env::var_os("AXIOM_READONLY_PICK_REVIEW")
                .is_some_and(|v| v == "1"),
            workshop_review: crate::workshop_review::Review::from_env(benchmark),
            industrial_review: crate::industrial_review::Review::enabled(benchmark),
            sandbox_review: sandbox_review.then(crate::sandbox_review::SandboxReview::default),
        }
    }

    #[cfg(not(any(test, debug_assertions)))]
    pub fn from_env(_benchmark: bool, _sandbox_review: bool) -> Self {
        Self
    }

    #[cfg(any(test, debug_assertions))]
    pub fn latency_active(&self) -> bool {
        self.latency_probe.is_some()
    }

    #[cfg(not(any(test, debug_assertions)))]
    pub fn latency_active(&self) -> bool {
        false
    }

    #[cfg(any(test, debug_assertions))]
    pub fn workshop_active(&self) -> bool {
        self.workshop_review.is_some()
    }

    #[cfg(not(any(test, debug_assertions)))]
    pub fn workshop_active(&self) -> bool {
        false
    }

    #[cfg(any(test, debug_assertions))]
    pub fn install_on_world_start(
        &mut self,
        world: &mut World,
        player: &mut Player,
        creative: &mut CreativeState,
        chunk_cache: &mut ChunkCache,
        chunk_streamer: &mut ChunkStreamer,
    ) {
        if let Some(review) = self.sandbox_review.as_mut() {
            review.install(world, player);
            let center = crate::world::chunk_coord_from_world_block(player.pos.floor().as_ivec3());
            let snapshot = world.snapshot_near(center, 4);
            chunk_cache.reset_with_snapshot(center, &snapshot);
            chunk_streamer.reset();
            chunk_streamer.queue_needed_visible(chunk_cache, center);
        }
        if let Some(probe) = self.latency_probe.as_mut() {
            probe.install(world, player, creative);
            let center = crate::world::chunk_coord_from_world_block(player.pos.floor().as_ivec3());
            chunk_cache.reset_with_snapshot(center, &world.snapshot_near(center, 4));
            chunk_streamer.reset();
            chunk_streamer.queue_needed_visible(chunk_cache, center);
        }
        if let Some(review) = self.industrial_review.as_mut() {
            review.install(world, player);
            let center = crate::world::chunk_coord_from_world_block(player.pos.floor().as_ivec3());
            chunk_cache.reset_with_snapshot(center, &world.snapshot_near(center, 4));
            chunk_streamer.reset();
            chunk_streamer.queue_needed_visible(chunk_cache, center);
        }
        if self.workshop_review.is_some() {
            use crate::world::rules::{GameMode, Rules};
            world.set_rules(Rules::new_world(GameMode::Survival));
            world
                .adventure
                .set_difficulty(crate::world::adventure::difficulty::Difficulty::Normal);
            println!("[workshop-loop] mode=Survival difficulty=Normal");
        }
    }

    #[cfg(not(any(test, debug_assertions)))]
    pub fn install_on_world_start(
        &mut self,
        _world: &mut World,
        _player: &mut Player,
        _creative: &mut CreativeState,
        _chunk_cache: &mut ChunkCache,
        _chunk_streamer: &mut ChunkStreamer,
    ) {
    }

    #[cfg(any(test, debug_assertions))]
    pub fn apply_world_start_flags(
        &self,
        physics_enabled: &mut bool,
        day_night: &mut DayNightCycle,
        freeze_time: &mut bool,
    ) {
        if self.workshop_review.is_some() || self.industrial_review.is_some() {
            *physics_enabled = true;
        }
        if self
            .industrial_review
            .as_ref()
            .is_some_and(crate::industrial_review::Review::daylight_site)
        {
            day_night.set_time_of_day(0.5);
            *freeze_time = true;
        }
    }

    #[cfg(not(any(test, debug_assertions)))]
    pub fn apply_world_start_flags(
        &self,
        _physics_enabled: &mut bool,
        _day_night: &mut DayNightCycle,
        _freeze_time: &mut bool,
    ) {
    }

    #[cfg(any(test, debug_assertions))]
    pub fn before_player_input(
        &mut self,
        world: &mut World,
        player: &mut Player,
        input: &mut Input,
        dt: f32,
    ) {
        if let Some(review) = self.workshop_review.as_mut() {
            review.input(world, player, input);
        }
        if let Some(review) = self.sandbox_review.as_mut() {
            review.input(player, input, dt);
        }
    }

    #[cfg(not(any(test, debug_assertions)))]
    pub fn before_player_input(
        &mut self,
        _world: &mut World,
        _player: &mut Player,
        _input: &mut Input,
        _dt: f32,
    ) {
    }

    #[cfg(any(test, debug_assertions))]
    pub fn before_adventure(&mut self, player: &mut Player) {
        if let Some(review) = self.sandbox_review.as_mut() {
            review.observe(player);
        }
    }

    #[cfg(not(any(test, debug_assertions)))]
    pub fn before_adventure(&mut self, _player: &mut Player) {}

    #[cfg(any(test, debug_assertions))]
    #[allow(clippy::too_many_arguments)]
    pub fn after_gameplay(
        &mut self,
        world: &mut World,
        player: &mut Player,
        creative: &mut CreativeState,
        day_night: &mut DayNightCycle,
        saves: &mut SaveService,
        fluid_sim: &mut WorldSimulation,
        chunk_cache: &mut ChunkCache,
        chunk_streamer: &mut ChunkStreamer,
        dirty_blocks: &mut HashSet<IVec3>,
        dirty_chunks: &mut HashSet<IVec3>,
        mut on_capture: impl FnMut(PathBuf),
    ) {
        if let Some(review) = self.industrial_review.as_mut() {
            if review.frame(world, player, day_night, saves, dirty_blocks, dirty_chunks) {
                fluid_sim.reset_for_world(world.voxel_scale);
                chunk_streamer.reset();
                let center =
                    crate::world::chunk_coord_from_world_block(player.pos.floor().as_ivec3());
                chunk_cache.reset_with_snapshot(center, &world.snapshot_near(center, 4));
                chunk_streamer.queue_needed_visible(chunk_cache, center);
            }
            if let Some(path) = review.capture() {
                on_capture(path);
            }
        }
        if let Some(review) = self.workshop_review.as_mut() {
            review.after(
                world,
                player,
                creative,
                day_night,
                saves,
                dirty_blocks,
                dirty_chunks,
            );
            if review.take_reloaded() {
                fluid_sim.reset_for_world(world.voxel_scale);
                chunk_streamer.reset();
                let center =
                    crate::world::chunk_coord_from_world_block(player.pos.floor().as_ivec3());
                chunk_cache.reset_with_snapshot(center, &world.snapshot_near(center, 4));
                chunk_streamer.queue_needed_visible(chunk_cache, center);
            }
            if let Some(path) = review.capture() {
                on_capture(path);
            }
        }
    }

    #[cfg(not(any(test, debug_assertions)))]
    #[allow(clippy::too_many_arguments)]
    pub fn after_gameplay(
        &mut self,
        _world: &mut World,
        _player: &mut Player,
        _creative: &mut CreativeState,
        _day_night: &mut DayNightCycle,
        _saves: &mut SaveService,
        _fluid_sim: &mut WorldSimulation,
        _chunk_cache: &mut ChunkCache,
        _chunk_streamer: &mut ChunkStreamer,
        _dirty_blocks: &mut HashSet<IVec3>,
        _dirty_chunks: &mut HashSet<IVec3>,
        _on_capture: impl FnMut(PathBuf),
    ) {
    }

    #[cfg(any(test, debug_assertions))]
    pub fn observe_wire_preview(
        &mut self,
        world: &World,
        hit: Option<(IVec3, IVec3)>,
        plan: Option<WirePlanSummary>,
    ) {
        if let Some(review) = self.industrial_review.as_mut() {
            review.observe_wire_preview(world, hit, plan);
        }
    }

    #[cfg(not(any(test, debug_assertions)))]
    pub fn observe_wire_preview(
        &mut self,
        _world: &World,
        _hit: Option<(IVec3, IVec3)>,
        _plan: Option<WirePlanSummary>,
    ) {
    }

    #[cfg(any(test, debug_assertions))]
    pub fn before_sim_finish(&self, fluid_sim: &mut WorldSimulation) {
        if let Some(review) = self.sandbox_review.as_ref() {
            fluid_sim.set_enabled(review.running());
        }
    }

    #[cfg(not(any(test, debug_assertions)))]
    pub fn before_sim_finish(&self, _fluid_sim: &mut WorldSimulation) {}

    #[cfg(any(test, debug_assertions))]
    #[allow(clippy::too_many_arguments)]
    pub fn after_sim_tick(
        &mut self,
        world: &mut World,
        player: &mut Player,
        day_night: &DayNightCycle,
        fluid_sim: &mut WorldSimulation,
        chunk_cache: &mut ChunkCache,
        chunk_streamer: &mut ChunkStreamer,
        dirty_blocks: &mut HashSet<IVec3>,
        dirty_chunks: &mut HashSet<IVec3>,
    ) -> Option<PathBuf> {
        let review = self.sandbox_review.as_mut()?;
        let (reloaded, shot) =
            review.tick(world, player, day_night, fluid_sim, dirty_blocks, dirty_chunks);
        if reloaded {
            chunk_streamer.reset();
            let c = crate::world::chunk_coord_from_world_block(player.pos.floor().as_ivec3());
            chunk_cache.reset_with_snapshot(c, &world.snapshot_near(c, 4));
            chunk_streamer.queue_needed_visible(chunk_cache, c);
        }
        shot.map(|shot| {
            let root = std::env::var_os("VOXEL_CAPTURE_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| "target/sandbox-review".into());
            root.join(format!("{shot}.png"))
        })
    }

    #[cfg(not(any(test, debug_assertions)))]
    #[allow(clippy::too_many_arguments)]
    pub fn after_sim_tick(
        &mut self,
        _world: &mut World,
        _player: &mut Player,
        _day_night: &DayNightCycle,
        _fluid_sim: &mut WorldSimulation,
        _chunk_cache: &mut ChunkCache,
        _chunk_streamer: &mut ChunkStreamer,
        _dirty_blocks: &mut HashSet<IVec3>,
        _dirty_chunks: &mut HashSet<IVec3>,
    ) -> Option<PathBuf> {
        None
    }

    #[cfg(any(test, debug_assertions))]
    pub fn note_scene(&mut self, build_ms: f32, upload_ms: f32, vertices: usize) {
        if let Some(review) = self.industrial_review.as_mut() {
            review.note_scene(build_ms, upload_ms, vertices);
        }
    }

    #[cfg(not(any(test, debug_assertions)))]
    pub fn note_scene(&mut self, _build_ms: f32, _upload_ms: f32, _vertices: usize) {}

    #[cfg(any(test, debug_assertions))]
    pub fn prepare_playable_capture(&mut self) -> Option<PathBuf> {
        self.workshop_review
            .as_mut()
            .and_then(crate::workshop_review::Review::prepare_playable_capture)
    }

    #[cfg(not(any(test, debug_assertions)))]
    pub fn prepare_playable_capture(&mut self) -> Option<PathBuf> {
        None
    }

    #[cfg(any(test, debug_assertions))]
    pub fn after_present_reviews(
        &mut self,
        review_playable: bool,
        ready_for_industrial: bool,
        rendered: bool,
        raw_frame_dt: f32,
        cpu_stats: CpuFrameStats,
    ) -> bool {
        let workshop_finished = self
            .workshop_review
            .as_mut()
            .is_some_and(|review| review.after_present(review_playable, rendered));
        if ready_for_industrial
            && rendered
            && let Some(review) = self.industrial_review.as_mut()
        {
            review.presented(raw_frame_dt, cpu_stats);
        }
        workshop_finished
            || (ready_for_industrial
                && self
                    .industrial_review
                    .as_ref()
                    .is_some_and(crate::industrial_review::Review::done))
    }

    #[cfg(not(any(test, debug_assertions)))]
    pub fn after_present_reviews(
        &mut self,
        _review_playable: bool,
        _ready_for_industrial: bool,
        _rendered: bool,
        _raw_frame_dt: f32,
        _cpu_stats: CpuFrameStats,
    ) -> bool {
        false
    }

    #[cfg(any(test, debug_assertions))]
    pub fn per_frame_input(
        &mut self,
        world: &mut World,
        player: &mut Player,
        creative: &mut CreativeState,
        input: &mut Input,
        dirty_blocks: &mut HashSet<IVec3>,
        dirty_chunks: &mut HashSet<IVec3>,
        ready: bool,
    ) {
        if let Some(probe) = self.latency_probe.as_mut() {
            probe.input(world, player, creative, input, dirty_blocks, dirty_chunks, ready);
        }
    }

    #[cfg(not(any(test, debug_assertions)))]
    pub fn per_frame_input(
        &mut self,
        _world: &mut World,
        _player: &mut Player,
        _creative: &mut CreativeState,
        _input: &mut Input,
        _dirty_blocks: &mut HashSet<IVec3>,
        _dirty_chunks: &mut HashSet<IVec3>,
        _ready: bool,
    ) {
    }

    #[cfg(any(test, debug_assertions))]
    pub fn after_edit(&mut self, world: &World, cell: IVec3, before: BlockId) {
        if let Some(probe) = self.latency_probe.as_mut() {
            probe.after_edit(world, cell, before);
        }
    }

    #[cfg(not(any(test, debug_assertions)))]
    pub fn after_edit(&mut self, _world: &World, _cell: IVec3, _before: BlockId) {}

    #[cfg(any(test, debug_assertions))]
    pub fn after_sim(&mut self, world: &World, player: &Player) -> Option<PathBuf> {
        let probe = self.latency_probe.as_mut()?;
        probe.after_sim(world);
        let shot = probe.surface_capture(player)?;
        let root = std::env::var_os("VOXEL_CAPTURE_DIR")?;
        Some(PathBuf::from(root).join(shot))
    }

    #[cfg(not(any(test, debug_assertions)))]
    pub fn after_sim(&mut self, _world: &World, _player: &Player) -> Option<PathBuf> {
        None
    }

    #[cfg(any(test, debug_assertions))]
    pub fn after_upload(&mut self, chunk_cache: &ChunkCache, chunk_streamer: &ChunkStreamer) {
        if let Some(probe) = self.latency_probe.as_mut() {
            probe.after_upload(|coord| chunk_cache.published_revision(coord));
            if let Some(coord) = probe.stalled_chunk() {
                eprintln!(
                    "[player-mesh-wait] {}",
                    chunk_streamer.stalled_edit_debug(chunk_cache, coord)
                );
            }
        }
    }

    #[cfg(not(any(test, debug_assertions)))]
    pub fn after_upload(&mut self, _chunk_cache: &ChunkCache, _chunk_streamer: &ChunkStreamer) {}

    /// Runs post-present review bookkeeping; returns `true` when the active
    /// harness has completed and the process should exit.
    #[cfg(any(test, debug_assertions))]
    pub fn after_present(&mut self) -> bool {
        if let Some(probe) = self.latency_probe.as_mut() {
            probe.after_present();
            return probe.finished();
        }
        false
    }

    #[cfg(not(any(test, debug_assertions)))]
    pub fn after_present(&mut self) -> bool {
        false
    }

    #[cfg(any(test, debug_assertions))]
    #[allow(clippy::too_many_arguments)]
    pub fn poll_picking(
        &mut self,
        world: &World,
        ray_origin: DVec3,
        forward: Vec3,
        reach: f32,
        tool_hud: bool,
        pick_block: bool,
        review_action: bool,
    ) -> Option<Readiness<Option<PickHit>>> {
        let enabled = crate::picking_review_gate::enabled(
            self.readonly_pick_review,
            crate::world::ReadOnlyPicker::supports(world),
            tool_hud,
            pick_block,
            review_action,
        );
        enabled.then(|| self.readonly_picker.poll(world, ray_origin, forward, reach))
    }

    #[cfg(not(any(test, debug_assertions)))]
    #[allow(clippy::too_many_arguments)]
    pub fn poll_picking(
        &mut self,
        _world: &World,
        _ray_origin: DVec3,
        _forward: Vec3,
        _reach: f32,
        _tool_hud: bool,
        _pick_block: bool,
        _review_action: bool,
    ) -> Option<Readiness<Option<PickHit>>> {
        None
    }

    #[cfg(any(test, debug_assertions))]
    pub fn consume_pick_click(
        &self,
        click: &mut bool,
        result: &Readiness<Option<PickHit>>,
        world: &mut World,
    ) -> Option<BlockId> {
        use crate::picking_review_gate::ClickDecision;
        match crate::picking_review_gate::consume_click(click, result) {
            ClickDecision::Pick(block) => Some(block),
            ClickDecision::Pending => {
                world.expedition.say("Terrain Loading");
                None
            }
            ClickDecision::Failed => {
                world.expedition.say("Terrain Unavailable");
                None
            }
            ClickDecision::Idle | ClickDecision::Miss => None,
        }
    }

    #[cfg(not(any(test, debug_assertions)))]
    pub fn consume_pick_click(
        &self,
        _click: &mut bool,
        _result: &Readiness<Option<PickHit>>,
        _world: &mut World,
    ) -> Option<BlockId> {
        None
    }
}
