//! Versioned preferences with bounded decoding and a debounced, atomic background writer.

use crate::{
    egui_ui::EguiUi,
    fluid::VoxelScalePreset,
    render::{self, AtmosphereMode, RenderDistanceSettings},
    world::{WorldType, storage},
};
use anyhow::{Result, ensure};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
const MAGIC: &[u8; 8] = b"VXPRF010";
const FONT_OFFSET: usize = 26 + crate::egui_ui::magic_style::WORDS;
const THEME_OFFSET: usize = FONT_OFFSET + crate::egui_ui::typography::WORDS;
/// Trailing word after the theme word: bit 0 emote hand gesture.
const WORDS: usize = THEME_OFFSET + 2;
/// Theme word: bits 0-7 theme, bit 8 off-hand side, bits 9-10 ground detail.
/// Older builds mask the theme with 0xff, so they ignore these bits.
const GROUND_DETAIL_SHIFT: u32 = 9;
const CLOUDS_OFF_BIT: u32 = 8;
/// Bit 9 of the same word: automatic quality switched off (so old files keep it on).
const AUTO_QUALITY_OFF_BIT: u32 = 9;
/// Bits 10-17 of the same word: render resolution in percent (0 = unset = 100).
const RENDER_SCALE_SHIFT: u32 = 10;
/// Bits 18-24 and 25-31: camera motion and FOV effects stored as the percent
/// removed, so files written before the setting decode as 100%.
const CAMERA_MOTION_CUT_SHIFT: u32 = 18;
const FOV_EFFECTS_CUT_SHIFT: u32 = 25;
/// Bit 1 of the indirect-lighting word, which older files wrote as 0 or 1.
const SUBTITLES_BIT: u32 = 1;
/// Bits 2-8 and 9-15 of that word: music and ambience volume as percent + 1,
/// so the zero older files wrote there decodes as the default.
const MUSIC_SHIFT: u32 = 2;
const AMBIENCE_SHIFT: u32 = 9;
/// Bits 16-22 of that word: far horizon range in 256 m units, so the zero older
/// files wrote there decodes as the full range. Older builds ignore these bits.
const HORIZON_SHIFT: u32 = 16;
const HORIZON_UNIT_M: u32 = 256;
/// Music plays by default (owner 2026-12-04). A stored 0 is a deliberate mute.
const MUSIC_DEFAULT: f32 = 0.45;
/// The first shipped default. A file holding exactly this value never chose a
/// level, so it follows the current default.
const OLD_MUSIC_DEFAULT: f32 = 0.5;
const AMBIENCE_DEFAULT: f32 = 0.6;
fn volume_bits(volume: f32, shift: u32) -> u32 {
    ((volume.clamp(0.0, 1.0) * 100.0).round() as u32 + 1) << shift
}
fn volume_from(word: Option<&u32>, shift: u32, default: f32) -> f32 {
    match word.map_or(0, |w| w >> shift & 0x7f) {
        0 => default,
        n => (n - 1).min(100) as f32 / 100.0,
    }
}
fn horizon_bits(metres: u32) -> u32 {
    let clamped = metres.clamp(render::MIN_HORIZON_RANGE_M, render::MAX_HORIZON_RANGE_M);
    (clamped + HORIZON_UNIT_M / 2) / HORIZON_UNIT_M << HORIZON_SHIFT
}
fn horizon_from(word: Option<&u32>) -> u32 {
    match word.map_or(0, |w| w >> HORIZON_SHIFT & 0x7f) {
        0 => render::MAX_HORIZON_RANGE_M,
        n => (n * HORIZON_UNIT_M).clamp(render::MIN_HORIZON_RANGE_M, render::MAX_HORIZON_RANGE_M),
    }
}
fn path() -> PathBuf {
    storage::save_directory().join("preferences.vxp")
}
fn hash(b: &[u8]) -> u64 {
    b.iter().fold(0xcbf29ce484222325, |h, &v| {
        (h ^ v as u64).wrapping_mul(0x100000001b3)
    })
}
/// UI scale bounds and default. The old default of 1.0 was too small for the
/// recipe, production and factory screens on a 720p window, so 1.0 saved by an
/// older build is treated as unchosen and migrates to the new default.
pub const UI_SCALE_MIN: f32 = 0.75;
pub const UI_SCALE_MAX: f32 = 2.5;
pub const UI_SCALE_DEFAULT: f32 = 1.5;
/// Hotbar slots at 1.25 floor to 32 pt (2x the 16 px sprites at 1:1, 3x at 150%).
/// At 1.0 they were 26 pt, smaller than vanilla at GUI scale 3, and counts were hard to read.
pub const HOTBAR_SCALE_DEFAULT: f32 = 1.25;
/// Smallest logical screen, in egui points, the fixed-width panels are laid out for.
pub const UI_MIN_POINTS: [f32; 2] = [800.0, 450.0];

/// Window height, in pixels, at which `ui_scale` is the pixels per point.
const UI_REFERENCE_HEIGHT: f32 = 1296.0;

/// egui zoom for `ui_scale`, sized from the window like an automatic GUI scale.
///
/// Display scaling is divided out, so 150% Windows scaling no longer multiplies
/// the UI scale: a 1440p window at the default shows 1536 x 864 points, as 1080p
/// does. Pixels per point never drop below 1 (text stays sharp) and never leave
/// fewer than `UI_MIN_POINTS`, past which the inventory and workbench slide off.
pub fn fitted_ui_zoom(ui_scale: f32, physical: [f32; 2], native_ppp: f32) -> f32 {
    let wanted = ui_scale.clamp(UI_SCALE_MIN, UI_SCALE_MAX);
    let native = native_ppp.max(0.25);
    let fit = (physical[0] / UI_MIN_POINTS[0]).min(physical[1] / UI_MIN_POINTS[1]);
    if !(fit.is_finite() && fit > 0.0) {
        return wanted;
    }
    let ppp = (wanted * physical[1] / UI_REFERENCE_HEIGHT).max(1.0).min(fit.max(0.5));
    ppp / native
}

#[derive(Clone, Copy, PartialEq)]
pub struct Preferences {
    pub fov: f32,
    pub sensitivity: f32,
    pub invert: bool,
    pub hud: bool,
    pub vsync: bool,
    pub fxaa: bool,
    pub atmosphere: u32,
    pub view: i32,
    pub lod: i32,
    pub levels: u8,
    pub scale: u32,
    pub world: u32,
    pub cpu: usize,
    pub gpu: usize,
    pub mesh: usize,
    pub edited: usize,
    pub autosave: bool,
    pub interval: usize,
    pub width: u32,
    pub height: u32,
    pub fullscreen: bool,
    pub effects_volume: f32,
    pub cloud_scale: u32,
    /// Stored as bit 8 of the cloud-scale word; older builds clamp that word to Balanced.
    pub clouds: bool,
    pub indirect_lighting: bool,
    /// Step settings down on its own when frames run slow.
    pub auto_quality: bool,
    /// Undo automatic steps one at a time once frames stay fast; theme word bit 24.
    pub quality_restore: bool,
    pub low_mana_wand_dim: bool,
    /// Refused-cast wand recoil; theme word bit 26.
    pub wand_failed_cast_pose: bool,
    pub emote_hand_pose: bool,
    pub light_background_work: bool,
    pub water_cell_quota: u32,
    /// Thermal cells per tick; 0 = unlimited; persisted via `preferences.keys`.
    pub thermal_cell_quota: u32,
    /// Stagger settled non-fire thermal cells 1-in-4 ticks; persisted via `preferences.keys`.
    pub thermal_idle_stagger: bool,
    /// Cellular ticks one frame may run to catch up (1..=4, default 4).
    pub cellular_catch_up_cap: u32,
    /// Eighths of chunk visits for the near lane (4..=7, default 6).
    pub near_lane_eighths: u32,
    /// Near-list radius in metres (8..=64, default 48).
    pub near_lane_radius_m: u32,
    /// Step water chunks beyond 64 m on alternate ticks; persisted via `preferences.keys`.
    pub far_water_half_rate: bool,
    /// Integrated GPUs keep ground cover within this many metres of the player (0 = old rule: none).
    pub near_ground_detail_m: u32,
    /// Build torch meshes from cells listed in the solid pass instead of a second chunk scan.
    pub mesh_listed_torches: bool,
    /// Weak CPUs cap water and granular cells per tick (4096/2048) at startup; off = unlimited.
    pub weak_sim_quota: bool,
    /// Caps exact-LOD mesh planners at worker cores - 1; off = byte budget alone.
    pub mesh_planner_core_cap: bool,
    /// Chunk upload byte budget (KiB per 60 fps frame) chosen with the settings slider;
    /// 0 = not chosen, so the `--upload-budget-kb` flag (default off) applies. Keyed file only.
    pub upload_budget_kib: usize,
    /// Measured far-region coarsening from the terrain GPU stage time (default off). Keyed file only.
    pub far_governor: bool,
    /// Screen-size cull for distant terrain chunks (px, default 0 = off). Keyed file only.
    pub terrain_min_proj_px: f32,
    /// Steps (4 chunks each) the coarse terrain ring starts closer (default 0 = off). Keyed file only.
    pub terrain_coarse_ring_bias: u32,
    /// Measured auto-select for the terrain depth prepass (default off = always on). Keyed file only.
    pub terrain_prepass_auto: bool,
    /// Depth prepass skips far chunks (28, 16 under GPU load; default off). Keyed file only.
    pub terrain_prepass_cutoff: bool,
    /// Turns the landed far-terrain savers on together (default off). Keyed file only.
    pub low_power_terrain: bool,
    /// Draw fewer far horizon batches while GPU frames run slow (default off). Keyed file only.
    pub adaptive_horizon_budget: bool,
    /// Restore per-material relief in natural_surface_blended (default off). Keyed file only.
    pub terrain_surface_relief: bool,
    /// Low-power simulation preset (far half rate, catch-up 1, half water quota); persisted via `preferences.keys`.
    pub low_power_sim: bool,
    /// Hydrostatic head pre-check for deep water outlets; persisted via `preferences.keys`.
    pub fast_pressure_head: bool,
    /// Sand/gravel/ash/fallout cells per tick; 0 = unlimited. Not persisted.
    pub granular_cell_quota: u32,
    /// Total actions one wand cast may queue; 0 = off.
    pub wand_cast_budget: u32,
    pub wand_deck_marks: bool,
    /// Mana-cost-scaled wand recoil; theme word bit 27.
    pub wand_recoil_by_cost: bool,
    pub wand_cast_hold_sway: bool,
    pub look_at_temperature_trend: bool,
    pub machine_hover_card: bool,
    pub fixed_orbit_chart_budget: bool,
    /// Preset source: off = manual (default), on = apply `low_spec::suggested` when not already low-spec.
    pub preset_auto: bool,
    /// Shed view distance automatically when frames run slow (off by default).
    pub auto_view_distance: bool,
    /// Internal render resolution as a percentage of the window (50 to 100).
    pub render_scale: u32,
    /// Menu and HUD zoom on top of the native DPI correction.
    pub ui_scale: f32,
    pub hotbar_scale: f32,
    pub offhand_right: bool,
    pub pad_nav: bool,
    /// Walk bob and held-item sway, 0 to 100 percent.
    pub camera_motion: u32,
    /// Walk and sprint sway on the held item.
    pub item_sway: bool,
    /// Sprint and dash FOV kick and zoom easing, 0 to 100 percent.
    pub fov_effects: u32,
    /// HUD flash strength, 0 to 100 percent; stored as a cut in the theme word.
    pub flash_scale: u32,
    /// Zoom key latches on press instead of holding; theme word bit 18.
    pub zoom_toggle: bool,
    /// Sprint key latches until forward is released; stored as theme word bit 19.
    pub sprint_toggle: bool,
    /// Sneak key latches on press; stored as theme word bit 20.
    pub sneak_toggle: bool,
    /// Theme word bit 21: blue instead of green for the goal-done flash.
    pub safe_palette: bool,
    pub subtitles: bool,
    pub music_volume: f32,
    pub ambience_volume: f32,
    /// Far horizon range in metres, stored to the nearest 256 m.
    pub horizon_m: u32,
    pub magic: crate::egui_ui::magic_style::Settings,
    pub typography: crate::egui_ui::typography::Settings,
    pub panel_theme: u32,
    /// Grass clumps and small plants; stored in bits 9-10 of the theme word.
    pub ground_detail: crate::mesh::GroundDetail,
}
impl Default for Preferences {
    fn default() -> Self {
        let (cpu, _) = render::world_residency_budgets_mib();
        let gpu = 0; // Automatic, resolved after selecting the adapter.
        Self {
            fov: 70.0,
            sensitivity: 0.0025,
            invert: false,
            hud: true,
            vsync: true,
            fxaa: true,
            atmosphere: 2,
            // 256 m at 1 m voxels, sharp to 160 m: the Balanced preset. The
            // automatic memory step shortens it on cards that cannot hold it.
            view: 8,
            lod: 5,
            levels: 2,
            scale: 0,
            world: 4,
            cpu,
            gpu,
            mesh: render::mesh_budget_mib(),
            edited: crate::world::regions::edited_budget_mib(),
            autosave: true,
            interval: 30,
            width: 1280,
            height: 720,
            fullscreen: false,
            effects_volume: 0.65,
            cloud_scale: 4,
            clouds: true,
            indirect_lighting: false,
            auto_quality: true,
            quality_restore: false,
            low_mana_wand_dim: false,
            wand_failed_cast_pose: false,
            emote_hand_pose: false,
            light_background_work: false,
            water_cell_quota: 0,
            thermal_cell_quota: 0,
            cellular_catch_up_cap: 4,
            near_lane_eighths: 6,
            near_lane_radius_m: 48,
            thermal_idle_stagger: false,
            fast_pressure_head: false,
            far_water_half_rate: false,
            near_ground_detail_m: 0,
            mesh_listed_torches: false,
            weak_sim_quota: false,
            mesh_planner_core_cap: false,
            upload_budget_kib: 0,
            far_governor: false,
            terrain_min_proj_px: 0.0,
            terrain_coarse_ring_bias: 0,
            terrain_prepass_auto: false,
            terrain_prepass_cutoff: false,
            low_power_terrain: false,
            adaptive_horizon_budget: false,
            terrain_surface_relief: false,
            low_power_sim: false,
            granular_cell_quota: 0,
            wand_cast_budget: 0,
            wand_deck_marks: false,
            wand_recoil_by_cost: false,
            wand_cast_hold_sway: false,
            look_at_temperature_trend: false,
            machine_hover_card: false,
            fixed_orbit_chart_budget: false,
            preset_auto: false,
            auto_view_distance: false,
            render_scale: 100,
            ui_scale: UI_SCALE_DEFAULT,
            hotbar_scale: HOTBAR_SCALE_DEFAULT,
            offhand_right: false,
            pad_nav: false,
            item_sway: false,
            camera_motion: 100,
            fov_effects: 100,
            flash_scale: 100,
            zoom_toggle: false,
            sprint_toggle: false,
            sneak_toggle: false,
            safe_palette: false,
            subtitles: false,
            music_volume: MUSIC_DEFAULT,
            ambience_volume: AMBIENCE_DEFAULT,
            horizon_m: 4096,
            magic: Default::default(),
            typography: Default::default(),
            panel_theme: crate::egui_ui::themes::DEFAULT,
            ground_detail: crate::mesh::GroundDetail::Full,
        }
    }
}
impl Preferences {
    pub fn kind(self) -> WorldType {
        match self.world {
            0 => WorldType::Superflat,
            3 => WorldType::Nether,
            5 => WorldType::Manyfold,
            6 => WorldType::Hall,
            // Older preferences can still contain the Hills and Ridged codes.
            _ => WorldType::Planet,
        }
    }
    pub fn voxel_scale(self) -> VoxelScalePreset {
        match self.scale {
            1 => VoxelScalePreset::HalfMeter,
            2 => VoxelScalePreset::QuarterMeter,
            _ => VoxelScalePreset::OneMeter,
        }
    }
    pub fn atmosphere(self) -> AtmosphereMode {
        AtmosphereMode::all()
            .get(self.atmosphere as usize)
            .copied()
            .unwrap_or_default()
    }
    pub fn apply_globals(self) {
        crate::audio::set_volume(self.effects_volume);
        crate::audio::set_music_volume(self.music_volume);
        crate::audio::set_ambience_volume(self.ambience_volume);
        render::set_cloud_render_scale(if self.cloud_scale == 3 && matches!((self.view,self.lod,self.levels), (28,10,4) | (12,6,3)) { 4 } else { self.cloud_scale });
        render::set_clouds_enabled(self.clouds);
        render::set_indirect_lighting_enabled(self.indirect_lighting);
        crate::mesh::set_ground_detail(self.ground_detail, false);
        crate::quality::set_auto_enabled(self.auto_quality);
        crate::quality::set_restore_enabled(self.quality_restore);
        crate::quality::set_cpu_cuts_enabled(std::env::var_os("AXIOM_CPU_CUTS").is_some_and(|v| v == "1"));
        crate::comfort::set_low_mana_wand_dim(self.low_mana_wand_dim);
        crate::comfort::set_wand_failed_cast_pose(self.wand_failed_cast_pose);
        crate::mesh::models::wand_pose::set_emote_hand_pose(self.emote_hand_pose);
        render::set_light_background_work(self.light_background_work);
        render::set_cloud_layer_skip(self.light_background_work);
        crate::simulation::apply_low_power(false);
        crate::simulation::set_water_cell_quota(self.water_cell_quota);
        crate::simulation::set_thermal_cell_quota(self.thermal_cell_quota);
        crate::simulation::set_cellular_catch_up_cap(self.cellular_catch_up_cap);
        crate::simulation::set_near_lane_eighths(self.near_lane_eighths);
        crate::simulation::set_near_radius_m(self.near_lane_radius_m);
        crate::simulation::set_far_half_rate(self.far_water_half_rate);
        crate::simulation::apply_low_power(self.low_power_sim);
        crate::mesh::set_near_ground_detail_m(self.near_ground_detail_m.min(256) as u16);
        crate::mesh::set_mesh_listed_torches(self.mesh_listed_torches);
        crate::simulation::set_thermal_idle_stagger(
            self.thermal_idle_stagger || crate::dev_switches::is("VOXEL_THERMAL_IDLE_STAGGER", "1"),
        );
        crate::simulation::set_fast_pressure_head(
            self.fast_pressure_head || crate::dev_switches::is("VOXEL_FAST_PRESSURE_HEAD", "1"),
        );
        crate::simulation::set_granular_cell_quota(self.granular_cell_quota);
        crate::world::adventure::wands::set_cast_budget(self.wand_cast_budget);
        crate::comfort::set_wand_deck_marks(self.wand_deck_marks);
        crate::comfort::set_wand_recoil_by_cost(self.wand_recoil_by_cost);
        crate::comfort::set_wand_cast_hold_sway(self.wand_cast_hold_sway);
        crate::comfort::set_look_at_temperature_trend(self.look_at_temperature_trend);
        crate::comfort::set_machine_hover_card(self.machine_hover_card);
        crate::world::orbital::passes::set_deterministic_chart_budget(crate::low_spec::active());
        crate::world::orbital::passes::set_orbital_pass_unit_budget(self.fixed_orbit_chart_budget);
        crate::low_spec::set_preset_auto(self.preset_auto);
        render::view_governor::set_enabled(self.auto_view_distance);
        // Restore native pixels after older automatic-quality resolution reductions.
        render::set_scene_scale_percent(if self.auto_quality && !render::integrated_gpu() && !crate::low_spec::active() && !crate::low_spec::weak() { 100 } else { self.render_scale });
        render::set_horizon_range_m(if self.horizon_m == render::MAX_HORIZON_RANGE_M { 4096 } else { self.horizon_m });
        crate::comfort::set_camera_motion_percent(self.camera_motion);
        crate::comfort::set_moving_item_sway(self.item_sway);
        crate::comfort::set_fov_effects_percent(self.fov_effects);
        crate::comfort::set_flash_percent(self.flash_scale);
        crate::comfort::set_zoom_toggle(self.zoom_toggle);
        crate::comfort::set_sprint_toggle(self.sprint_toggle);
        crate::comfort::set_sneak_toggle(self.sneak_toggle);
        crate::comfort::set_safe_palette(self.safe_palette);
        crate::egui_ui::subtitles::set_enabled(self.subtitles);
        // Move former stock profiles to the shorter default; custom distances stay intact.
        let (view, lod, levels) = if (self.view, self.lod, self.levels) == (16, 3, 3)
            || (self.view, self.lod, self.levels) == (28, 10, 4)
            || (self.view, self.lod, self.levels) == (12, 6, 3)
            || (self.view, self.lod, self.levels) == (8, 4, 3) {
            (8, 5, 2)
        } else {
            (self.view, self.lod, self.levels)
        };
        render::set_render_distance_settings(RenderDistanceSettings {
            view_distance_chunks: view,
            lod_start_chunks: lod,
            lod_levels: levels,
        });
        render::set_world_residency_budgets_mib(self.cpu, self.gpu);
        render::set_mesh_budget_mib(self.mesh);
        PLANNER_CAP_PREF.store(self.mesh_planner_core_cap, std::sync::atomic::Ordering::Relaxed);
        render::set_mesh_planner_core_cap(self.mesh_planner_core_cap);
        // 0 = never chosen with the slider: leave the startup flag (default off) in charge.
        if self.upload_budget_kib != 0 { render::set_upload_budget_kib(self.upload_budget_kib); }
        render::set_far_governor(self.far_governor);
        render::set_terrain_min_proj_px_pref(self.terrain_min_proj_px);
        render::set_terrain_coarse_ring_bias(self.terrain_coarse_ring_bias);
        render::set_terrain_prepass_auto(self.terrain_prepass_auto);
        render::set_terrain_prepass_cutoff(self.terrain_prepass_cutoff);
        render::set_low_power_terrain(self.low_power_terrain);
        render::horizon::set_adaptive_horizon_pref(self.adaptive_horizon_budget);
        render::set_terrain_surface_relief(self.terrain_surface_relief);
        crate::world::regions::set_edited_budget_mib(self.edited);
        storage::set_autosave_enabled(self.autosave);
        storage::set_autosave_seconds(self.interval);
    }
    pub fn apply_ui(self, ui: &mut EguiUi) {
        ui.fov_degrees = self.fov;
        ui.mouse_sensitivity = self.sensitivity;
        ui.invert_mouse = self.invert;
        ui.show_hud = self.hud;
        ui.ui_scale = self.ui_scale;
        ui.hotbar_scale = self.hotbar_scale;
        ui.offhand_right = self.offhand_right;
        ui.pad_nav = self.pad_nav;
        crate::egui_ui::magic_style::set(&ui.ctx, self.magic);
        crate::egui_ui::typography::set(&ui.ctx, self.typography);
        crate::egui_ui::themes::set(&ui.ctx, self.panel_theme);
    }
    pub fn capture(
        ui: &EguiUi,
        vsync: bool,
        fxaa: bool,
        atmosphere: AtmosphereMode,
        kind: WorldType,
        scale: VoxelScalePreset,
        width: u32,
        height: u32,
        fullscreen: bool,
    ) -> Self {
        let mut d = crate::quality::saved_view(render::render_distance_settings());
        // Save the player's setting, not the automatic shed.
        d.view_distance_chunks = (d.view_distance_chunks + render::view_governor::shed() as i32).min(64);
        let (cpu, _) = render::world_residency_budgets_mib();
        let gpu = render::gpu_residency_limit_mib();
        Self {
            fov: ui.fov_degrees,
            sensitivity: ui.mouse_sensitivity,
            invert: ui.invert_mouse,
            hud: ui.show_hud,
            vsync,
            fxaa,
            atmosphere: atmosphere.as_u32(),
            view: d.view_distance_chunks,
            lod: d.lod_start_chunks,
            levels: d.lod_levels,
            world: kind.code().into(),
            scale: match scale {
                VoxelScalePreset::OneMeter => 0,
                VoxelScalePreset::HalfMeter => 1,
                VoxelScalePreset::QuarterMeter => 2,
            },
            cpu,
            gpu,
            mesh: render::mesh_budget_mib(),
            edited: crate::world::regions::edited_budget_mib(),
            autosave: storage::autosave_enabled(),
            interval: storage::autosave_seconds(),
            width,
            height,
            fullscreen,
            effects_volume: crate::audio::volume(),
            cloud_scale: render::cloud_render_scale(),
            clouds: render::clouds_chosen(),
            indirect_lighting: render::indirect_lighting_enabled(),
            ground_detail: crate::mesh::ground_detail(),
            auto_quality: crate::quality::auto_enabled(),
            quality_restore: crate::quality::restore_enabled(),
            low_mana_wand_dim: crate::comfort::low_mana_wand_dim(),
            wand_failed_cast_pose: crate::comfort::wand_failed_cast_pose(),
            emote_hand_pose: crate::mesh::models::wand_pose::emote_hand_pose_state().0,
            light_background_work: render::light_background_work(),
            water_cell_quota: crate::simulation::low_power_prior().map_or_else(crate::simulation::water_cell_quota, |p| p.2),
            thermal_cell_quota: crate::simulation::thermal_cell_quota(),
            cellular_catch_up_cap: crate::simulation::low_power_prior().map_or_else(crate::simulation::cellular_catch_up_cap, |p| p.1),
            near_lane_eighths: crate::simulation::near_lane_eighths(),
            near_lane_radius_m: crate::simulation::near_radius_m(),
            thermal_idle_stagger: crate::simulation::thermal_idle_stagger_enabled(),
            fast_pressure_head: crate::simulation::fast_pressure_head_enabled(),
            far_water_half_rate: crate::simulation::low_power_prior().map_or_else(crate::simulation::far_half_rate_enabled, |p| p.0),
            near_ground_detail_m: u32::from(crate::mesh::near_ground_detail_m()),
            mesh_listed_torches: crate::mesh::mesh_listed_torches(),
            weak_sim_quota: crate::low_spec::weak_sim_quota(),
            mesh_planner_core_cap: PLANNER_CAP_PREF.load(std::sync::atomic::Ordering::Relaxed),
            upload_budget_kib: if render::upload_budget_live() { render::upload_budget_kib() } else { 0 },
            far_governor: render::far_governor_on(),
            terrain_min_proj_px: render::terrain_min_proj_px_pref(),
            terrain_coarse_ring_bias: render::terrain_coarse_ring_bias_pref(),
            terrain_prepass_auto: render::terrain_prepass_auto(),
            terrain_prepass_cutoff: render::terrain_prepass_cutoff(),
            low_power_terrain: render::low_power_terrain(),
            adaptive_horizon_budget: render::horizon::adaptive_horizon_pref(),
            terrain_surface_relief: render::terrain_surface_relief_enabled(),
            low_power_sim: crate::simulation::low_power_enabled(),
            granular_cell_quota: crate::simulation::granular_cell_quota(),
            wand_cast_budget: crate::world::adventure::wands::cast_budget(),
            wand_deck_marks: crate::comfort::wand_deck_marks(),
            wand_recoil_by_cost: crate::comfort::wand_recoil_by_cost(),
            wand_cast_hold_sway: crate::comfort::wand_cast_hold_sway(),
            look_at_temperature_trend: crate::comfort::look_at_temperature_trend(),
            machine_hover_card: crate::comfort::machine_hover_card(),
            fixed_orbit_chart_budget: crate::world::orbital::passes::orbital_pass_unit_flag(),
            preset_auto: crate::low_spec::preset_auto(),
            auto_view_distance: render::view_governor::enabled(),
            render_scale: render::scene_scale_percent(),
            ui_scale: ui.ui_scale.clamp(UI_SCALE_MIN, UI_SCALE_MAX),
            hotbar_scale: ui.hotbar_scale.clamp(0.7, 1.6),
            offhand_right: ui.offhand_right,
            pad_nav: ui.pad_nav,
            item_sway: crate::comfort::moving_item_sway(),
            camera_motion: crate::comfort::camera_motion_percent(),
            fov_effects: crate::comfort::fov_effects_percent(),
            flash_scale: crate::comfort::flash_percent(),
            zoom_toggle: crate::comfort::zoom_toggle(),
            sprint_toggle: crate::comfort::sprint_toggle(),
            sneak_toggle: crate::comfort::sneak_toggle(),
            safe_palette: crate::comfort::safe_palette(),
            subtitles: crate::egui_ui::subtitles::enabled(),
            music_volume: crate::audio::music_volume(),
            ambience_volume: crate::audio::ambience_volume(),
            horizon_m: crate::quality::saved_horizon_m(render::horizon_range_m()),
            magic: crate::egui_ui::magic_style::get(&ui.ctx),
            typography: crate::egui_ui::typography::get(&ui.ctx),
            panel_theme: crate::egui_ui::themes::get(&ui.ctx),
        }
    }
    fn words(self) -> [u32; WORDS] {
        let base = [
            self.fov.to_bits(),
            self.sensitivity.to_bits(),
            self.invert as u32,
            self.hud as u32,
            self.vsync as u32,
            self.fxaa as u32,
            self.atmosphere,
            self.view as u32,
            self.lod as u32,
            self.levels as u32,
            self.scale,
            self.world,
            self.cpu as u32,
            self.gpu as u32,
            self.mesh as u32,
            self.edited as u32,
            self.autosave as u32,
            self.interval as u32,
            self.width,
            self.height,
            self.fullscreen as u32,
            self.effects_volume.to_bits(),
            self.cloud_scale
                | u32::from(!self.clouds) << CLOUDS_OFF_BIT
                | u32::from(!self.auto_quality) << AUTO_QUALITY_OFF_BIT
                | self.render_scale.clamp(render::min_scene_scale(), 100) << RENDER_SCALE_SHIFT
                | (100 - self.camera_motion.min(100)) << CAMERA_MOTION_CUT_SHIFT
                | (100 - self.fov_effects.min(100)) << FOV_EFFECTS_CUT_SHIFT,
            u32::from(self.indirect_lighting)
                | u32::from(self.subtitles) << SUBTITLES_BIT
                | volume_bits(self.music_volume, MUSIC_SHIFT)
                | volume_bits(self.ambience_volume, AMBIENCE_SHIFT)
                | horizon_bits(self.horizon_m),
            self.ui_scale.to_bits(),
            self.hotbar_scale.to_bits(),
        ];
        let mut words = [0; WORDS];
        words[..26].copy_from_slice(&base);
        words[26..FONT_OFFSET].copy_from_slice(&self.magic.words());
        words[FONT_OFFSET..THEME_OFFSET].copy_from_slice(&self.typography.words());
        words[THEME_OFFSET] = crate::egui_ui::themes::bounded(self.panel_theme) | (u32::from(self.offhand_right) << 8)
            | (self.ground_detail as u32) << GROUND_DETAIL_SHIFT
            | (100 - self.flash_scale.min(100)) << 11
            | u32::from(self.zoom_toggle) << 18
            | u32::from(self.sprint_toggle) << 19
            | u32::from(self.sneak_toggle) << 20
            | u32::from(self.safe_palette) << 21
            | u32::from(self.pad_nav) << 22
            | u32::from(self.item_sway) << 23
            | u32::from(self.quality_restore) << 24
            | u32::from(self.low_mana_wand_dim) << 25
            | u32::from(self.wand_failed_cast_pose) << 26
            | u32::from(self.wand_deck_marks) << 27
            | u32::from(self.wand_recoil_by_cost) << 27
            | u32::from(self.wand_cast_hold_sway) << 28
            | u32::from(self.look_at_temperature_trend) << 29
            | u32::from(self.machine_hover_card) << 30
            | u32::from(self.fixed_orbit_chart_budget) << 31;
        words[THEME_OFFSET + 1] = u32::from(self.emote_hand_pose) | (u32::from(self.light_background_work) << 1)
            | (match self.water_cell_quota { 1024 => 1, 2048 => 2, 4096 => 3, _ => 0 } << 2)
            | (match self.granular_cell_quota { 1000 => 1, 2000 => 2, 4000 => 3, _ => 0 } << 4);
        words
    }
    fn decode(bytes: &[u8]) -> Result<Self> {
        ensure!(
            (bytes.len() == 8 + WORDS * 4 + 8 && bytes.get(..8) == Some(MAGIC.as_slice()))
                || (bytes.len() == 8 + (THEME_OFFSET + 1) * 4 + 8 && bytes.get(..8) == Some(MAGIC.as_slice()))
                || (bytes.len() == 8 + THEME_OFFSET * 4 + 8
                    && bytes.get(..8) == Some(b"VXPRF009".as_slice()))
                || (bytes.len() == 8 + FONT_OFFSET * 4 + 8
                    && bytes.get(..8) == Some(b"VXPRF008".as_slice()))
                || (bytes.len() == 8 + 26 * 4 + 8
                    && bytes.get(..8) == Some(b"VXPRF007".as_slice()))
                || (bytes.len() == 8 + 24 * 4 + 8
                    && bytes.get(..8) == Some(b"VXPRF005".as_slice()))
                || (bytes.len() == 8 + 25 * 4 + 8
                    && bytes.get(..8) == Some(b"VXPRF006".as_slice()))
                || (bytes.len() == 8 + 24 * 4 + 8
                    && bytes.get(..8) == Some(b"VXPRF004".as_slice()))
                || (bytes.len() == 8 + 23 * 4 + 8
                    && bytes.get(..8) == Some(b"VXPRF003".as_slice()))
                || (bytes.len() == 8 + 22 * 4 + 8
                    && bytes.get(..8) == Some(b"VXPRF002".as_slice()))
                || (bytes.len() == 8 + 21 * 4 + 8
                    && bytes.get(..8) == Some(b"VXPRF001".as_slice())),
            "Unsupported preferences format"
        );
        let end = bytes.len() - 8;
        ensure!(
            hash(&bytes[..end]) == u64::from_le_bytes(bytes[end..].try_into()?),
            "Preferences checksum mismatch"
        );
        let w: Vec<u32> = bytes[8..end]
            .chunks_exact(4)
            .map(|n| Ok(u32::from_le_bytes(n.try_into()?)))
            .collect::<Result<Vec<_>>>()?;
        let fov = f32::from_bits(w[0]);
        let sensitivity = f32::from_bits(w[1]);
        ensure!(
            fov.is_finite() && sensitivity.is_finite(),
            "Invalid input preferences"
        );
        let effects_volume = w.get(21).map_or(0.65, |n| f32::from_bits(*n));
        ensure!(effects_volume.is_finite(), "Invalid audio preferences");
        let view = w[7].clamp(4, 64) as i32;
        Ok(Self {
            fov: fov.clamp(50.0, 110.0),
            sensitivity: sensitivity.clamp(0.0005, 0.006),
            invert: w[2] != 0,
            hud: w[3] != 0,
            vsync: w[4] != 0,
            fxaa: w[5] != 0,
            atmosphere: w[6].min(2),
            view,
            lod: (w[8] as i32).clamp(2, view - 1),
            levels: w[9].clamp(1, 4) as u8,
            scale: w[10].min(2),
            world: w[11].min(4),
            cpu: w[12].clamp(32, 2048) as usize,
            // Migrate the former default, otherwise old preferences would
            // silently pin upgraded installations to the broken 512 MiB cap.
            gpu: if w[13] == 0
                || (bytes.get(..8) != Some(MAGIC.as_slice())
                    && bytes.get(..8) != Some(b"VXPRF009".as_slice())
                    && bytes.get(..8) != Some(b"VXPRF008".as_slice())
                    && bytes.get(..8) != Some(b"VXPRF007".as_slice())
                    && bytes.get(..8) != Some(b"VXPRF006".as_slice())
                    && bytes.get(..8) != Some(b"VXPRF005".as_slice())
                    && w[13] == 512)
            {
                0
            } else {
                w[13].clamp(64, render::MAX_GPU_MIB as u32) as usize
            },
            mesh: w[14].clamp(160, 2048) as usize,
            edited: w[15].clamp(16, 1024) as usize,
            autosave: w[16] != 0,
            interval: w[17].clamp(10, 300) as usize,
            width: w[18].clamp(640, 7680),
            height: w[19].clamp(480, 4320),
            fullscreen: w[20] != 0,
            effects_volume: effects_volume.clamp(0.0, 1.0),
            cloud_scale: w.get(22).map_or(3, |n| n & 0xff).clamp(2, 4),
            clouds: w.get(22).is_none_or(|n| n >> CLOUDS_OFF_BIT & 1 == 0),
            auto_quality: w.get(22).is_none_or(|n| n >> AUTO_QUALITY_OFF_BIT & 1 == 0),
            render_scale: w
                .get(22)
                .map(|n| n >> RENDER_SCALE_SHIFT & 0xff)
                .filter(|p| *p != 0)
                .map_or(100, |p| p.clamp(render::min_scene_scale(), 100)),
            indirect_lighting: w.get(23).is_none_or(|v| *v & 1 != 0),
            subtitles: w.get(23).is_some_and(|v| *v >> SUBTITLES_BIT & 1 != 0),
            music_volume: match volume_from(w.get(23), MUSIC_SHIFT, MUSIC_DEFAULT) {
                v if v == OLD_MUSIC_DEFAULT => MUSIC_DEFAULT,
                v => v,
            },
            ambience_volume: volume_from(w.get(23), AMBIENCE_SHIFT, AMBIENCE_DEFAULT),
            horizon_m: horizon_from(w.get(23)),
            camera_motion: 100 - w.get(22).map_or(0, |n| n >> CAMERA_MOTION_CUT_SHIFT & 0x7f).min(100),
            fov_effects: 100 - w.get(22).map_or(0, |n| n >> FOV_EFFECTS_CUT_SHIFT & 0x7f).min(100),
            ui_scale: w
                .get(24)
                .map(|n| f32::from_bits(*n))
                // Preserve a deliberate 100% selection in the font-capable
                // format; retain the former default migration for older files.
                .filter(|n| n.is_finite() && (bytes.get(..8) == Some(MAGIC.as_slice())
                    || bytes.get(..8) == Some(b"VXPRF009".as_slice())
                    || (*n - 1.0).abs() > 1.0e-6))
                .unwrap_or(UI_SCALE_DEFAULT)
                .clamp(UI_SCALE_MIN, UI_SCALE_MAX),
            hotbar_scale: w
                .get(25)
                .map(|n| f32::from_bits(*n))
                .filter(|n| n.is_finite())
                .unwrap_or(1.0)
                .clamp(0.7, 1.6),
            magic: crate::egui_ui::magic_style::Settings::decode(w.get(26..FONT_OFFSET).unwrap_or(&[])),
            typography: crate::egui_ui::typography::Settings::decode(w.get(FONT_OFFSET..THEME_OFFSET).unwrap_or(&[])),
            panel_theme: crate::egui_ui::themes::bounded(w.get(THEME_OFFSET).copied().unwrap_or(crate::egui_ui::themes::DEFAULT) & 0xff),
            offhand_right: w.get(THEME_OFFSET).is_some_and(|n| n & (1 << 8) != 0),
            flash_scale: 100 - w.get(THEME_OFFSET).map_or(0, |n| n >> 11 & 0x7f).min(100),
            zoom_toggle: w.get(THEME_OFFSET).is_some_and(|n| n & (1 << 18) != 0),
            sprint_toggle: w.get(THEME_OFFSET).is_some_and(|n| n & (1 << 19) != 0),
            sneak_toggle: w.get(THEME_OFFSET).is_some_and(|n| n & (1 << 20) != 0),
            safe_palette: w.get(THEME_OFFSET).is_some_and(|n| n & (1 << 21) != 0),
            pad_nav: w.get(THEME_OFFSET).is_some_and(|n| n & (1 << 22) != 0),
            item_sway: w.get(THEME_OFFSET).is_some_and(|n| n & (1 << 23) != 0),
            quality_restore: w.get(THEME_OFFSET).is_some_and(|n| n & (1 << 24) != 0),
            low_mana_wand_dim: w.get(THEME_OFFSET).is_some_and(|n| n & (1 << 25) != 0),
            wand_failed_cast_pose: w.get(THEME_OFFSET).is_some_and(|n| n & (1 << 26) != 0),
            emote_hand_pose: w.get(THEME_OFFSET + 1).is_some_and(|n| n & 1 != 0),
            light_background_work: w.get(THEME_OFFSET + 1).is_some_and(|n| n & 2 != 0),
            wand_cast_budget: 0,
            thermal_cell_quota: 0,
            cellular_catch_up_cap: 4,
            near_lane_eighths: 6,
            near_lane_radius_m: 48,
            thermal_idle_stagger: false,
            fast_pressure_head: false,
            far_water_half_rate: false,
            near_ground_detail_m: 0,
            mesh_listed_torches: false,
            weak_sim_quota: false,
            mesh_planner_core_cap: false,
            upload_budget_kib: 0,
            far_governor: false,
            terrain_min_proj_px: 0.0,
            terrain_coarse_ring_bias: 0,
            terrain_prepass_auto: false,
            terrain_prepass_cutoff: false,
            low_power_terrain: false,
            adaptive_horizon_budget: false,
            terrain_surface_relief: false,
            low_power_sim: false,
            granular_cell_quota: [0, 1000, 2000, 4000][(w.get(THEME_OFFSET + 1).copied().unwrap_or(0) >> 4 & 3) as usize],
            water_cell_quota: [0, 1024, 2048, 4096][(w.get(THEME_OFFSET + 1).copied().unwrap_or(0) >> 2 & 3) as usize],
            wand_deck_marks: w.get(THEME_OFFSET).is_some_and(|n| n & (1 << 27) != 0),
            wand_recoil_by_cost: w.get(THEME_OFFSET).is_some_and(|n| n & (1 << 27) != 0),
            wand_cast_hold_sway: w.get(THEME_OFFSET).is_some_and(|n| n & (1 << 28) != 0),
            look_at_temperature_trend: w.get(THEME_OFFSET).is_some_and(|n| n & (1 << 29) != 0),
            machine_hover_card: w.get(THEME_OFFSET).is_some_and(|n| n & (1 << 30) != 0),
            fixed_orbit_chart_budget: w.get(THEME_OFFSET).is_some_and(|n| n & (1 << 31) != 0),
            preset_auto: false,
            auto_view_distance: false,
            ground_detail: crate::mesh::GroundDetail::from_code(w.get(THEME_OFFSET).map_or(0, |n| n >> GROUND_DETAIL_SHIFT & 3)),
        })
    }
    fn bytes(self) -> Vec<u8> {
        let mut b = MAGIC.to_vec();
        for w in self.words() {
            b.extend_from_slice(&w.to_le_bytes());
        }
        b.extend_from_slice(&hash(&b).to_le_bytes());
        b
    }
}
const KEYED_VERSION: u32 = 1;
const KEYED_MAX_BYTES: u64 = 8 * 1024;
fn keyed_path() -> PathBuf {
    storage::save_directory().join("preferences.keys")
}
static PLANNER_CAP_PREF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
macro_rules! keyed_fields {
    ($m:ident) => {
        $m! {
            f fov, f sensitivity, b invert, b hud, b vsync, b fxaa, n atmosphere, n view, n lod,
            n levels, n scale, n world, n cpu, n gpu, n mesh, n edited, b autosave, n interval,
            n width, n height, b fullscreen, f effects_volume, n cloud_scale, b clouds,
            b indirect_lighting, b auto_quality, n render_scale, f ui_scale, f hotbar_scale,
            b offhand_right, n camera_motion, n fov_effects, n flash_scale, b zoom_toggle,
            b sprint_toggle, b sneak_toggle, b safe_palette, b subtitles, f music_volume,
            f ambience_volume, n horizon_m, n panel_theme, b pad_nav, b item_sway, b quality_restore, b low_mana_wand_dim, n thermal_cell_quota, n cellular_catch_up_cap, n near_lane_eighths, n near_lane_radius_m, b thermal_idle_stagger, b fast_pressure_head, b far_water_half_rate, n near_ground_detail_m, b weak_sim_quota, b mesh_planner_core_cap, b low_power_sim, b preset_auto, b auto_view_distance, n upload_budget_kib, b far_governor, f terrain_min_proj_px, n terrain_coarse_ring_bias, b terrain_prepass_auto,
            b low_power_terrain, b adaptive_horizon_budget, b terrain_prepass_cutoff, b terrain_surface_relief
        }
    };
}
impl Preferences {
    /// Readable `name = value` text for the plain numeric and flag fields.
    pub fn to_keyed(&self) -> String {
        let mut s = format!("version = {KEYED_VERSION}\n");
        macro_rules! emit {
            ($($k:ident $f:ident),*) => {{
                $(emit!(@one $k $f);)*
            }};
            (@one f $f:ident) => { s.push_str(&format!("{} = {:.3}\n", stringify!($f), self.$f)); };
            (@one b $f:ident) => { s.push_str(&format!("{} = {}\n", stringify!($f), self.$f)); };
            (@one n $f:ident) => { s.push_str(&format!("{} = {}\n", stringify!($f), self.$f)); };
        }
        keyed_fields!(emit);
        s.push_str(&format!("ground_detail = {}\n", self.ground_detail as u32));
        let join = |w: &[u32]| w.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
        s.push_str(&format!("typography_words = {}\n", join(&self.typography.words())));
        s.push_str(&format!("magic_words = {}\n", join(&self.magic.words())));
        s
    }
    /// Defaults with every recognised, parseable key applied.
    pub fn from_keyed(text: &str) -> Self {
        Self::keyed_over(Self::default(), text)
    }
    /// Read-only: (supported version, highest `version` line found, file would be ignored as newer).
    pub fn keyed_version_probe(text: &str) -> (u32, u32, bool) {
        let found = text
            .lines()
            .filter_map(|l| l.split_once('=').filter(|(k, _)| k.trim() == "version").and_then(|(_, v)| v.trim().parse::<u32>().ok()))
            .max()
            .unwrap_or(0);
        (KEYED_VERSION, found, found > KEYED_VERSION)
    }
    /// Applies keys over `base`; unknown keys and bad values are ignored.
    pub fn keyed_over(mut base: Self, text: &str) -> Self {
        let newer = text.lines().any(|l| {
            l.split_once('=')
                .is_some_and(|(k, v)| k.trim() == "version" && v.trim().parse::<u32>().is_ok_and(|n| n > KEYED_VERSION))
        });
        for line in text.lines() {
            if newer {
                break;
            }
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                keyed_apply(&mut base, k.trim(), v.trim());
            }
        }
        base.ui_scale = base.ui_scale.clamp(UI_SCALE_MIN, UI_SCALE_MAX);
        base.render_scale = base.render_scale.clamp(render::min_scene_scale(), 100);
        base.panel_theme = crate::egui_ui::themes::bounded(base.panel_theme);
        base.camera_motion = base.camera_motion.min(100);
        base.fov_effects = base.fov_effects.min(100);
        base.flash_scale = base.flash_scale.min(100);
        base.fov = base.fov.clamp(50.0, 110.0);
        base.sensitivity = base.sensitivity.clamp(0.0005, 0.006);
        base.hotbar_scale = base.hotbar_scale.clamp(0.7, 1.6);
        base.effects_volume = base.effects_volume.clamp(0.0, 1.0);
        base.music_volume = base.music_volume.clamp(0.0, 1.0);
        base.ambience_volume = base.ambience_volume.clamp(0.0, 1.0);
        base.atmosphere = base.atmosphere.min(2);
        base.view = base.view.clamp(4, 64);
        base.lod = base.lod.clamp(2, base.view - 1);
        base.levels = base.levels.clamp(1, 4);
        base.scale = base.scale.min(2);
        base.world = base.world.min(4);
        base.cpu = base.cpu.clamp(32, 2048);
        if base.gpu != 0 {
            base.gpu = base.gpu.clamp(64, render::MAX_GPU_MIB as usize);
        }
        base.mesh = base.mesh.clamp(160, 2048);
        base.edited = base.edited.clamp(16, 1024);
        base.upload_budget_kib = base.upload_budget_kib.min(render::upload_budget_max_kib());
        base.interval = base.interval.clamp(10, 300);
        base.width = base.width.clamp(640, 7680);
        base.height = base.height.clamp(480, 4320);
        base.cloud_scale = base.cloud_scale.clamp(2, 4);
        base.horizon_m = base.horizon_m.clamp(render::MIN_HORIZON_RANGE_M as u32, render::MAX_HORIZON_RANGE_M as u32);
        base
    }
}
fn keyed_apply(p: &mut Preferences, key: &str, val: &str) -> bool {
    macro_rules! apply {
        ($($k:ident $f:ident),*) => {
            match key {
                $(k if k == stringify!($f) => match val.parse() {
                    Ok(v) => { p.$f = v; true }
                    Err(_) => false,
                },)*
                _ => false,
            }
        };
    }
    if key == "ground_detail" {
        return match val.parse::<u32>() {
            Ok(code) => {
                p.ground_detail = crate::mesh::GroundDetail::from_code(code.min(3));
                true
            }
            Err(_) => false,
        };
    }
    if key == "typography_words" || key == "magic_words" {
        let words: Vec<u32> = val.split(',').filter_map(|w| w.trim().parse().ok()).take(32).collect();
        let want = if key == "magic_words" { crate::egui_ui::magic_style::WORDS } else { crate::egui_ui::typography::WORDS };
        if words.len() != want || val.split(',').count() != want {
            return false;
        }
        if key == "magic_words" {
            p.magic = crate::egui_ui::magic_style::Settings::decode(&words);
        } else {
            p.typography = crate::egui_ui::typography::Settings::decode(&words);
        }
        return true;
    }
    let before = *p;
    let ok = keyed_fields!(apply);
    let finite = [p.fov, p.sensitivity, p.effects_volume, p.ui_scale, p.hotbar_scale, p.music_volume, p.ambience_volume]
        .iter()
        .all(|f| f.is_finite());
    if !ok || !finite {
        *p = before;
    }
    ok
}
fn read(path: &std::path::Path) -> Result<(Preferences, Vec<u8>)> {
    let mut b = Vec::new();
    fs::File::open(path)?.take(1025).read_to_end(&mut b)?;
    ensure!(b.len() <= 1024, "Preferences exceed size limit");
    Ok((Preferences::decode(&b)?, b))
}

fn write(value: Preferences) -> Result<()> {
    // A read-only review keeps preference changes for this session only.
    if storage::read_only() {
        return Ok(());
    }
    fs::create_dir_all(storage::save_directory())?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(storage::save_directory().join(".preferences-lock"))?;
    lock.lock()?;
    let serial = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let atomic = |path: PathBuf, bytes: &[u8], tag: &str| -> Result<()> {
        let temp = path.with_extension(format!("{}-{serial}-{tag}.tmp", std::process::id()));
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(temp, path)?;
        Ok(())
    };
    if let Ok((_, old)) = read(&path()) {
        atomic(path().with_extension("prev.vxp"), &old, "previous")?;
    }
    atomic(path(), &value.bytes(), "current")?;
    atomic(keyed_path(), value.to_keyed().as_bytes(), "keys")
}
pub struct PreferenceStore {
    pub loaded: Preferences,
    /// The player has a saved preferences file, so first-run hardware
    /// defaults (see `low_spec::apply_integrated`) must not override it.
    pub from_file: bool,
    pub status: Option<String>,
    failed: bool,
    tx: Option<mpsc::SyncSender<Preferences>>,
    rx: mpsc::Receiver<(Preferences, Result<()>)>,
    wanted: Preferences,
    saved: Preferences,
    in_flight: bool,
    last_change: Instant,
    retry: Instant,
    enabled: bool,
}
impl PreferenceStore {
    pub fn new(enabled: bool) -> Self {
        let (mut loaded, mut status) = (Preferences::default(), None);
        let mut from_file = false;
        let load_path = storage::preference_read_path();
        if enabled && (load_path.is_file() || load_path.with_extension("prev.vxp").is_file()) {
            match read(&load_path) {
                Ok((p, _)) => (loaded, from_file) = (p, true),
                Err(error) => match read(&load_path.with_extension("prev.vxp")) {
                    Ok((p, _)) => {
                        (loaded, from_file) = (p, true);
                        status = Some("Recovered your previous preferences".into());
                    }
                    Err(_) => {
                        status = Some(format!(
                            "Preferences could not be read; defaults are active: {error:#}"
                        ))
                    }
                },
            }
        }
        if enabled {
            let mut text = String::new();
            if let Ok(f) = fs::File::open(keyed_path()) {
                if f.take(KEYED_MAX_BYTES + 1).read_to_string(&mut text).is_ok()
                    && text.len() as u64 <= KEYED_MAX_BYTES
                    && text.lines().any(|l| l.trim().starts_with("version"))
                {
                    loaded = Preferences::keyed_over(loaded, &text);
                    from_file = true;
                }
            }
        }
        let (tx, jobs) = mpsc::sync_channel(1);
        let (done, rx) = mpsc::sync_channel(1);
        let tx = if enabled {
            match std::thread::Builder::new()
                .name("preferences".into())
                .spawn(move || {
                    while let Ok(p) = jobs.recv() {
                        if done.send((p, write(p))).is_err() {
                            break;
                        }
                    }
                }) {
                Ok(_) => Some(tx),
                Err(e) => {
                    status = Some(format!("Cannot start preferences writer: {e}"));
                    None
                }
            }
        } else {
            None
        };
        Self {
            loaded,
            from_file,
            status,
            failed: false,
            tx,
            rx,
            wanted: loaded,
            saved: loaded,
            in_flight: false,
            last_change: Instant::now(),
            retry: Instant::now(),
            enabled,
        }
    }
    pub fn busy(&self) -> bool {
        self.enabled && (self.in_flight || (!self.failed && self.wanted != self.saved))
    }
    pub fn tick(&mut self, value: Preferences, flush: bool) {
        if !self.enabled {
            return;
        }
        if value != self.wanted {
            self.wanted = value;
            self.last_change = Instant::now();
        }
        if self.in_flight {
            match self.rx.try_recv() {
                Ok((p, Ok(()))) => {
                    self.saved = p;
                    self.in_flight = false;
                    self.failed = false;
                    self.status = None;
                }
                Ok((_, Err(e))) => {
                    self.in_flight = false;
                    self.failed = true;
                    self.retry = Instant::now() + Duration::from_secs(5);
                    self.status = Some(format!("Cannot save preferences: {e:#}"));
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.in_flight = false;
                    self.failed = true;
                    self.retry = Instant::now() + Duration::from_secs(5);
                    self.status = Some("Preferences writer stopped".into());
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if !self.in_flight
            && self.wanted != self.saved
            && Instant::now() >= self.retry
            && (flush || self.last_change.elapsed() >= Duration::from_millis(500))
        {
            if self
                .tx
                .as_ref()
                .is_some_and(|tx| tx.try_send(self.wanted).is_ok())
            {
                self.in_flight = true;
            } else {
                self.status = Some("Preferences writer unavailable".into());
                self.failed = true;
                self.retry = Instant::now() + Duration::from_secs(5);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interaction_regression_offhand_side_round_trips_without_changing_theme() {
        for right in [false, true] {
            let p = Preferences { offhand_right: right, ..Default::default() };
            let decoded = Preferences::decode(&p.bytes()).unwrap();
            assert_eq!(decoded.offhand_right, right);
            assert_eq!(decoded.panel_theme, p.panel_theme);
        }
    }

    #[test]
    fn ui_scale_round_trips() {
        let mut preferences = Preferences::default();
        preferences.ui_scale = 1.35;
        let bytes = preferences.bytes();
        let decoded = Preferences::decode(&bytes).expect("preferences must decode");
        assert!((decoded.ui_scale - 1.35).abs() < 1.0e-6);
    }

    #[test]
    fn version_five_preferences_default_to_full_scale() {
        let bytes = Preferences::default().bytes();
        let mut body = bytes[..8 + 24 * 4].to_vec();
        body[..8].copy_from_slice(b"VXPRF005");
        body.extend_from_slice(&hash(&body).to_le_bytes());
        let decoded = Preferences::decode(&body).expect("legacy preferences must decode");
        assert_eq!(decoded.ui_scale, UI_SCALE_DEFAULT);
    }

    #[test]
    fn ui_zoom_keeps_the_preference_until_the_panels_would_not_fit() {
        // 1080p and 720p at 100% display scaling keep the chosen scale.
        let points = |scale: f32, size: [f32; 2], native: f32| {
            let ppp = fitted_ui_zoom(scale, size, native) * native;
            [size[0] / ppp, size[1] / ppp]
        };
        // The default lays out the same logical screen at 1080p and 1440p,
        // whatever the display scaling.
        for native in [1.0, 1.25, 1.5] {
            for size in [[1920.0, 1080.0], [2560.0, 1440.0]] {
                let [w, h] = points(UI_SCALE_DEFAULT, size, native);
                assert!((w - 1536.0).abs() < 0.5 && (h - 864.0).abs() < 0.5, "{size:?} @ {native}: {w} x {h}");
            }
        }
        // Small windows keep one pixel per point, then shrink only to fit.
        assert_eq!(points(UI_SCALE_DEFAULT, [1280.0, 720.0], 1.0), [1280.0, 720.0]);
        let [w, h] = points(UI_SCALE_MAX, [1280.0, 720.0], 1.5);
        assert!(w >= UI_MIN_POINTS[0] - 1e-3 && h >= UI_MIN_POINTS[1] - 1e-3);
        // A larger scale gives fewer, larger points.
        assert!(points(2.0, [2560.0, 1440.0], 1.5)[1] < 864.0);
        // A minimised window has no size to fit.
        assert_eq!(fitted_ui_zoom(2.0, [0.0, 0.0], 1.0), 2.0);
    }

    #[test]
    fn a_saved_one_point_zero_scale_migrates_to_the_default() {
        let mut preferences = Preferences::default();
        preferences.ui_scale = 1.0;
        let bytes = preferences.bytes();
        let mut body = bytes[..8 + FONT_OFFSET * 4].to_vec();
        body[..8].copy_from_slice(b"VXPRF008");
        body.extend_from_slice(&hash(&body).to_le_bytes());
        let decoded = Preferences::decode(&body).expect("version eight preferences must decode");
        assert_eq!(decoded.ui_scale, UI_SCALE_DEFAULT);
        // The font-capable format keeps a deliberate 100% selection.
        let current = Preferences::decode(&bytes).expect("preferences must decode");
        assert_eq!(current.ui_scale, 1.0);
    }

    #[test]
    fn clouds_off_round_trips_beside_the_cloud_scale() {
        let mut preferences = Preferences::default();
        preferences.clouds = false;
        preferences.cloud_scale = 4;
        let decoded = Preferences::decode(&preferences.bytes()).expect("preferences must decode");
        assert!(!decoded.clouds);
        assert_eq!(decoded.cloud_scale, 4);
        let decoded = Preferences::decode(&Preferences::default().bytes()).expect("decode");
        assert!(decoded.clouds);
        assert_eq!(decoded.cloud_scale, 3);
    }

    #[test]
    fn render_scale_defaults_to_full_and_round_trips_beside_the_other_flags() {
        assert_eq!(Preferences::default().render_scale, 100);
        let mut preferences = Preferences::default();
        preferences.render_scale = 70;
        preferences.clouds = false;
        preferences.auto_quality = false;
        preferences.cloud_scale = 4;
        let decoded = Preferences::decode(&preferences.bytes()).expect("preferences must decode");
        assert_eq!(decoded.render_scale, 70);
        assert!(!decoded.clouds && !decoded.auto_quality);
        assert_eq!(decoded.cloud_scale, 4);
        // An older file has no scale in those bits: it reads as full resolution.
        let mut old = Preferences::default();
        old.render_scale = 100;
        let mut bytes = old.bytes();
        let word = 8 + 22 * 4;
        bytes[word..word + 4].copy_from_slice(&3u32.to_le_bytes());
        let end = bytes.len() - 8;
        let checksum = hash(&bytes[..end]).to_le_bytes();
        bytes[end..].copy_from_slice(&checksum);
        assert_eq!(Preferences::decode(&bytes).expect("decode").render_scale, 100);
    }

    #[test]
    fn comfort_scales_round_trip_and_old_files_read_full_motion() {
        let mut preferences = Preferences::default();
        preferences.camera_motion = 0;
        preferences.fov_effects = 35;
        preferences.render_scale = 60;
        preferences.clouds = false;
        let decoded = Preferences::decode(&preferences.bytes()).expect("preferences must decode");
        assert_eq!((decoded.camera_motion, decoded.fov_effects), (0, 35));
        assert_eq!(decoded.render_scale, 60);
        assert!(!decoded.clouds);
        let mut captions = Preferences::default();
        captions.subtitles = true;
        captions.indirect_lighting = false;
        let captioned = Preferences::decode(&captions.bytes()).expect("decode");
        assert!(captioned.subtitles && !captioned.indirect_lighting);
        assert!(!Preferences::decode(&Preferences::default().bytes()).expect("decode").subtitles);
        // A file from before the setting has zero in the high bits of word 22.
        let mut bytes = Preferences::default().bytes();
        let word = 8 + 22 * 4;
        bytes[word..word + 4].copy_from_slice(&(3u32 | 80 << RENDER_SCALE_SHIFT).to_le_bytes());
        let end = bytes.len() - 8;
        let checksum = hash(&bytes[..end]).to_le_bytes();
        bytes[end..].copy_from_slice(&checksum);
        let old = Preferences::decode(&bytes).expect("decode");
        assert_eq!((old.camera_motion, old.fov_effects, old.render_scale), (100, 100, 80));
    }

    #[test]
    fn music_and_ambience_volumes_round_trip_and_old_files_keep_defaults() {
        let mut preferences = Preferences::default();
        preferences.music_volume = 0.0;
        preferences.ambience_volume = 0.83;
        preferences.subtitles = true;
        preferences.indirect_lighting = false;
        let decoded = Preferences::decode(&preferences.bytes()).expect("preferences must decode");
        assert_eq!(decoded.music_volume, 0.0);
        assert!((decoded.ambience_volume - 0.83).abs() < 1.0e-6);
        assert!(decoded.subtitles && !decoded.indirect_lighting);
        let full = Preferences { music_volume: 1.0, ..Preferences::default() };
        assert_eq!(Preferences::decode(&full.bytes()).expect("decode").music_volume, 1.0);
        let old_default = Preferences { music_volume: OLD_MUSIC_DEFAULT, ..Preferences::default() };
        assert_eq!(Preferences::decode(&old_default.bytes()).expect("decode").music_volume, MUSIC_DEFAULT);
        // Files from before the sliders wrote only bits 0 and 1 of word 23.
        let mut bytes = Preferences::default().bytes();
        let word = 8 + 23 * 4;
        bytes[word..word + 4].copy_from_slice(&3u32.to_le_bytes());
        let end = bytes.len() - 8;
        let checksum = hash(&bytes[..end]).to_le_bytes();
        bytes[end..].copy_from_slice(&checksum);
        let old = Preferences::decode(&bytes).expect("decode");
        assert_eq!((old.music_volume, old.ambience_volume), (MUSIC_DEFAULT, AMBIENCE_DEFAULT));
        assert!(old.subtitles && old.indirect_lighting);
        // A version-three file has no word 23 at all.
        let mut body = Preferences::default().bytes()[..8 + 23 * 4].to_vec();
        body[..8].copy_from_slice(b"VXPRF003");
        body.extend_from_slice(&hash(&body).to_le_bytes());
        let ancient = Preferences::decode(&body).expect("version three decodes");
        assert_eq!((ancient.music_volume, ancient.ambience_volume), (MUSIC_DEFAULT, AMBIENCE_DEFAULT));
    }

    #[test]
    fn automatic_quality_defaults_on_and_round_trips_beside_clouds() {
        assert!(Preferences::default().auto_quality);
        let mut preferences = Preferences::default();
        preferences.auto_quality = false;
        preferences.clouds = false;
        preferences.cloud_scale = 4;
        let decoded = Preferences::decode(&preferences.bytes()).expect("preferences must decode");
        assert!(!decoded.auto_quality && !decoded.clouds);
        assert_eq!(decoded.cloud_scale, 4);
        let decoded = Preferences::decode(&Preferences::default().bytes()).expect("decode");
        assert!(decoded.auto_quality && decoded.clouds);
    }

    #[test]
    fn horizon_range_round_trips_and_old_files_read_full_range() {
        assert_eq!(Preferences::default().horizon_m, render::MAX_HORIZON_RANGE_M);
        let mut preferences = Preferences::default();
        preferences.horizon_m = 12_288;
        preferences.music_volume = 0.4;
        preferences.subtitles = true;
        let decoded = Preferences::decode(&preferences.bytes()).expect("preferences must decode");
        assert_eq!(decoded.horizon_m, 12_288);
        assert!((decoded.music_volume - 0.4).abs() < 1.0e-6 && decoded.subtitles);
        // Rounded to 256 m and clamped to the offered range.
        let odd = Preferences { horizon_m: 5_000, ..Preferences::default() };
        assert_eq!(Preferences::decode(&odd.bytes()).expect("decode").horizon_m, 5_120);
        let short = Preferences { horizon_m: 100, ..Preferences::default() };
        assert_eq!(Preferences::decode(&short.bytes()).expect("decode").horizon_m, render::MIN_HORIZON_RANGE_M);
        // Files from before the setting have zero in bits 16-22 of word 23.
        let mut bytes = Preferences::default().bytes();
        let word = 8 + 23 * 4;
        bytes[word..word + 4].copy_from_slice(&3u32.to_le_bytes());
        let end = bytes.len() - 8;
        let checksum = hash(&bytes[..end]).to_le_bytes();
        bytes[end..].copy_from_slice(&checksum);
        assert_eq!(Preferences::decode(&bytes).expect("decode").horizon_m, render::MAX_HORIZON_RANGE_M);
    }

    #[test]
    fn out_of_range_ui_scale_is_clamped() {
        let mut preferences = Preferences::default();
        preferences.ui_scale = 9.0;
        let decoded = Preferences::decode(&preferences.bytes()).expect("preferences must decode");
        assert_eq!(decoded.ui_scale, UI_SCALE_MAX);
    }
}
