use egui::{Align2, Color32, RichText};
mod adventure;
mod tooltip_schema;
pub mod blueprints;
pub mod block_page;
pub mod storage_scan;
mod brew_view;
mod station_page;
mod slot_grid;
pub mod trade_page;
pub mod command_view;
mod chip_art;
mod chip_canvas;
mod chip_editor;
mod chip_fab;
mod semiconductor;
mod chip_panel;
mod chip_report;
mod chip_tools;
mod debug_overlay;
mod controls;
mod event_log;
#[cfg(test)]
mod text_rules;
mod description_copy;
mod factory;
mod habitats;
mod hud_style;
pub(crate) mod hud_layout;
mod front_end;
mod grimoire;
pub(crate) mod held_art;
pub(crate) mod icons;
mod icons_spells;
mod inventory;
pub(crate) mod workshop;
pub(crate) use inventory::creative_items;
pub(crate) mod look_at;
mod pickup_feed;
mod loading_screen;
mod planet_loading;
mod planet_editor;
pub mod world_loader;
mod main_menu;
mod menu_scene;
pub(crate) use menu_scene::lazy_hits as menu_lazy_pipeline_hits;
pub(crate) use menu_scene::lazy_report as menu_lazy_pipeline_report;
mod schematics;
mod online_browser;
pub mod coop_panel;
pub mod chat;
pub(crate) mod menu_capture;
pub(crate) mod image_golden;
mod orbital;
mod lift_panel;
pub mod flight_hud;
pub mod system_map;
pub mod map_hub;
pub mod nav_console;
mod magic_fx;
mod motion;
pub mod map;
pub(crate) mod quest_log;
mod mortality;
pub(crate) mod magic_style;
pub(crate) mod pixel_art;
mod presentation;
mod fertility_legend;
mod crop_panel;
pub(crate) mod progression_hud;
pub(crate) mod records;
pub mod goals_hud;
mod prism;
mod sigils;
pub mod subtitles;
mod production;
mod magic_guide;
mod recipe_book;
pub(crate) use recipe_book::{open_magic_guide, publish_guide, publish_study};

/// Points the inventory's recipe browser at `item` (its uses when `uses`), as
/// JEI's R and U do; the caller opens the inventory, which takes the request.
pub(crate) fn show_recipe(ctx: &egui::Context, item: crate::world::inventory::Item, uses: bool) {
    recipe_book::request(ctx, item, uses);
}
mod relics;
mod resonance;
mod settings;
mod tool_station;
mod projects;
mod tool_hud;
pub(crate) mod typography;
pub(crate) mod themes;
mod wand_atelier;
mod wand_xmb;
pub(crate) mod wands;
mod wand_icon;
mod world_browser;
mod world_rules;
use egui_wgpu::{Renderer, RendererOptions, ScreenDescriptor};
use glam::Vec3Swizzles;
use glam::{IVec3, Mat4, Quat, Vec3};
use winit::{event::WindowEvent, window::Window};

use crate::creative::{AreaFootprintShape, BrushShape, CreativeState, ToolKind};
use crate::fluid::{FluidStats, VoxelScalePreset};
use crate::material::material_defs;
use crate::perf::{PerfSample, PerfSnapshot};
use crate::player::{FlyMode, Player};
use crate::render::{AtmosphereMode, RenderDebugView, RenderDistanceSettings};
use crate::world::{BlockId, CloudControls, WorldType};

/// Up to 16 `(fixed step, °C)` samples of one target cell, for the look-at trend.
#[derive(Default)]
pub struct TemperatureTrend {
    cell: Option<IVec3>,
    samples: std::collections::VecDeque<(u64, f32)>,
}

impl TemperatureTrend {
    pub fn clear(&mut self) {
        self.cell = None;
        self.samples.clear();
    }
    /// One sample per fixed step; the ring resets when the cell changes.
    pub fn push(&mut self, cell: IVec3, tick: u64, temp_c: f32) {
        if self.cell != Some(cell) {
            self.clear();
            self.cell = Some(cell);
        }
        if self.samples.back().is_some_and(|s| s.0 >= tick) {
            return;
        }
        if self.samples.len() == 16 {
            self.samples.pop_front();
        }
        self.samples.push_back((tick, temp_c));
    }
    /// Least-squares slope in °C/min; `None` under 8 samples.
    pub fn slope_c_per_min(&self, step_s: f32) -> Option<f32> {
        let n = self.samples.len();
        if n < 8 {
            return None;
        }
        let t0 = self.samples[0].0;
        let nf = n as f64;
        let (mut sx, mut sy, mut sxx, mut sxy) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        for &(t, v) in &self.samples {
            let x = (t - t0) as f64;
            let y = f64::from(v);
            sx += x;
            sy += y;
            sxx += x * x;
            sxy += x * y;
        }
        let d = nf * sxx - sx * sx;
        if d.abs() < 1e-9 {
            return None;
        }
        let per_step = (nf * sxy - sx * sy) / d;
        Some((per_step / f64::from(step_s) * 60.0) as f32)
    }
}

/// The world border state line shows within this many metres of it.
const BORDER_NOTICE_M: f32 = 16.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum UiMode {
    Loading,
    WorldSelect,
    Paused,
    Playing,
}

pub enum UiAction {
    LocalChat(String),
    Gameplay(crate::world_actions::Action),
    None,
    SystemMap,
    WorkshopMap(Option<(glam::IVec3, &'static str)>),
    /// Creative catalogue grant: item and requested count.
    GiveItem(crate::world::inventory::Item, u32),
    SelectCreativeItem(crate::world::inventory::Item, u32, usize),
    SelectCreativeRow(Vec<crate::world::inventory::Item>),
    StartWorld {
        name: String,
        reference: bool,
        world_type: WorldType,
        voxel_scale: VoxelScalePreset,
        seed: u32,
        planet: Option<engine_voxel::PlanetSettings>,
        difficulty: crate::world::adventure::difficulty::Difficulty,
        mode: crate::world::rules::GameMode,
        systems: crate::world::systems::Systems,
    },
    /// Replaces the open world's rules; the world folder keeps them.
    SetRules(crate::world::rules::Rules),
    /// Changes the open world's difficulty; saved with the world.
    SetDifficulty(crate::world::adventure::difficulty::Difficulty),
    SetWeatherPreset(crate::world::WeatherPreset),
    RandomizeWeather,
    /// Creative vehicles page: summon this kind in front of the player.
    SpawnVehicle(crate::vehicle::VehicleKind),
    Resume,
    /// Leave the death screen.
    Respawn,
    BackToWorldSelect,
    SaveWorld,
    OpenWorld(String),
    /// Open a saved world and host it for friends once it has spawned.
    HostWorld(String),
    RefreshWorlds,
    /// Confirmed in the world browser; clears the player's save folder.
    DeleteAllWorlds,
    RenameWorld {
        id: String,
        name: String,
    },
    FavoriteWorld {
        id: String,
        favorite: bool,
    },
    /// Open the world to friends, join, leave or close a session.
    Coop(coop_panel::Request),
    Quit,
}

impl UiAction {
    pub fn factory(action: crate::world::factory::Action) -> Self {
        Self::Gameplay(crate::world_actions::Action::Factory(action))
    }

    pub fn chip(action: crate::world::factory::chips::Action) -> Self {
        Self::Gameplay(crate::world_actions::Action::Chip(action))
    }

    pub fn orbital_radio(action: crate::world::orbital::radio::Action) -> Self {
        Self::Gameplay(crate::world_actions::Action::Radio(action))
    }

    pub fn orbital_receiver(action: crate::world::orbital::receiver::Action) -> Self {
        Self::Gameplay(crate::world_actions::Action::Receiver(action))
    }

    pub fn request_orbital(cell: glam::IVec2, channel: crate::world::orbital::Channel) -> Self {
        Self::Gameplay(crate::world_actions::Action::RequestOrbital(cell, channel))
    }

    pub fn study(lesson: crate::world::progression::study::Lesson) -> Self {
        Self::Gameplay(crate::world_actions::Action::Study(lesson))
    }

    pub fn study_materials(lesson: crate::world::progression::study::Lesson, research: bool) -> Self {
        Self::Gameplay(crate::world_actions::Action::StudyMaterials(lesson, research))
    }

    pub fn drop_inventory(slot: usize) -> Self {
        Self::Gameplay(crate::world_actions::Action::DropInventory(slot))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolUseAction {
    Place,
    Break,
}

#[derive(Clone, Debug)]
pub struct LoadingUiState {
    pub title: String,
    /// Completion of the current stage; None when the worker has no work count.
    pub progress_01: Option<f32>,
}

#[derive(Clone, Copy, Debug)]
pub struct TimeUiState {
    pub time_of_day: f32,
    pub day_length_seconds: f32,
    pub freeze_time: bool,
    pub cloud_controls: CloudControls,
}

#[derive(Clone, Copy, Debug)]
pub struct PhysicsUiState {
    pub enabled: bool,
    pub stats: FluidStats,
    pub voxel_scale: VoxelScalePreset,
}

#[derive(Clone, Copy, Debug)]
pub struct RenderUiState {
    pub fxaa_enabled: bool,
    pub vsync: bool,
    pub settings: RenderDistanceSettings,
    pub debug_view: RenderDebugView,
    pub atmosphere_mode: AtmosphereMode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DragSource {
    Hotbar(usize),
    Palette(BlockId),
}

fn format_clock(time_of_day: f32) -> String {
    let minutes = ((time_of_day.rem_euclid(1.0) * 24.0 * 60.0).round() as i32).rem_euclid(24 * 60);
    let hour = minutes / 60;
    let minute = minutes % 60;
    format!("{hour:02}:{minute:02}")
}

fn next_seed(seed: u32) -> u32 {
    let mut x = seed ^ 0x9E37_79B9;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    if x == 0 { 0xA341_316C } else { x }
}

fn format_height_m(norm: f32, min_m: f32, max_m: f32) -> String {
    let meters = egui::lerp(min_m..=max_m, norm.clamp(0.0, 1.0));
    if meters >= 1000.0 {
        format!("{:.1} km", meters / 1000.0)
    } else {
        format!("{meters:.0} m")
    }
}

fn format_span_m(norm: f32, min_m: f32, max_m: f32) -> String {
    format_height_m(norm, min_m, max_m)
}

fn cloud_controls_ui(ui: &mut egui::Ui, time_state: &mut TimeUiState, action: &mut UiAction) {
    ui.strong("Weather System");
    ui.add(
        egui::Slider::new(&mut time_state.cloud_controls.coverage, 0.0..=1.0)
            .text("Sky Coverage")
            .custom_formatter(|v, _| format!("{:.0}%", v * 100.0)),
    );
    ui.add(
        egui::Slider::new(&mut time_state.cloud_controls.density, 0.0..=1.0)
            .text("Cloud Density")
            .custom_formatter(|v, _| format!("{:.0}%", v * 100.0)),
    );
    ui.horizontal(|ui| {
        ui.add(
            egui::Slider::new(&mut time_state.cloud_controls.wind_speed, 0.0..=1.0)
                .text("Wind Speed"),
        );
        ui.add(
            egui::Slider::new(&mut time_state.cloud_controls.wind_dir_angle, 0.0..=360.0)
                .text("° Dir"),
        );
    });

    ui.separator();

    ui.strong("Low Clouds  (70 – 250 m)");
    ui.label(
        egui::RichText::new("Stratus: flat grey sheets, no vertical development")
            .small()
            .weak(),
    );
    ui.add(egui::Slider::new(&mut time_state.cloud_controls.stratus, 0.0..=1.0).text("Stratus"));
    ui.label(
        egui::RichText::new("Cumulus: puffy, flat base, cauliflower tops")
            .small()
            .weak(),
    );
    ui.add(egui::Slider::new(&mut time_state.cloud_controls.cumulus, 0.0..=1.0).text("Cumulus"));
    ui.label(
        egui::RichText::new("Cumulonimbus: tall storm towers with anvil top")
            .small()
            .weak(),
    );
    ui.add(
        egui::Slider::new(&mut time_state.cloud_controls.cumulonimbus, 0.0..=1.0)
            .text("Cumulonimbus (Storm)"),
    );
    ui.add(
        egui::Slider::new(&mut time_state.cloud_controls.anvil_spread, 0.0..=1.0)
            .text("  Anvil Spread"),
    );
    ui.add(
        egui::Slider::new(&mut time_state.cloud_controls.storm_thickness, 0.18..=1.0)
            .text("  Storm Tower Height")
            .custom_formatter(|v, _| format_span_m(v as f32, 90.0, 280.0)),
    );
    ui.add(
        egui::Slider::new(&mut time_state.cloud_controls.base_height, 0.05..=0.72)
            .text("  Low-layer Base")
            .custom_formatter(|v, _| format_height_m(v as f32, 70.0, 220.0)),
    );
    ui.add(
        egui::Slider::new(&mut time_state.cloud_controls.layer_thickness, 0.12..=1.0)
            .text("  Low-layer Depth")
            .custom_formatter(|v, _| format_span_m(v as f32, 40.0, 180.0)),
    );

    ui.separator();

    ui.strong("Mid Clouds  (180 – 340 m)");
    ui.label(
        egui::RichText::new("Altocumulus: grey/white cellular patches, mackerel sky")
            .small()
            .weak(),
    );
    ui.add(
        egui::Slider::new(&mut time_state.cloud_controls.altocumulus, 0.0..=1.0)
            .text("Altocumulus"),
    );
    ui.label(
        egui::RichText::new("Altostratus: uniform grey veil, diffuses sunlight")
            .small()
            .weak(),
    );
    ui.add(
        egui::Slider::new(&mut time_state.cloud_controls.altostratus, 0.0..=1.0)
            .text("Altostratus"),
    );
    ui.add(
        egui::Slider::new(&mut time_state.cloud_controls.mid_layer_height, 0.20..=0.65)
            .text("  Mid-layer Base")
            .custom_formatter(|v, _| format_height_m(v as f32, 180.0, 320.0)),
    );

    ui.separator();

    ui.strong("High Clouds  (300 – 480 m)");
    ui.label(
        egui::RichText::new("Cirrus: thin ice-crystal wisps, 22° halo around sun")
            .small()
            .weak(),
    );
    ui.add(egui::Slider::new(&mut time_state.cloud_controls.cirrus, 0.0..=0.75).text("Cirrus"));
    ui.add(
        egui::Slider::new(&mut time_state.cloud_controls.layer_separation, 0.08..=0.72)
            .text("  High-layer Base")
            .custom_formatter(|v, _| format_height_m(v as f32, 300.0, 460.0)),
    );

    ui.separator();

    ui.strong("Appearance");
    ui.add(
        egui::Slider::new(&mut time_state.cloud_controls.erosion, 0.0..=1.0).text("Edge Erosion"),
    );
    ui.add(
        egui::Slider::new(&mut time_state.cloud_controls.detail_strength, 0.0..=1.0)
            .text("Detail Sharpness"),
    );
    ui.add(
        egui::Slider::new(&mut time_state.cloud_controls.silver_lining, 0.0..=1.0)
            .text("Silver Lining"),
    );
    ui.add(
        egui::Slider::new(&mut time_state.cloud_controls.wind_shear, 0.0..=1.0)
            .text("Wind Shear / Layer Twist"),
    );
    ui.add(
        egui::Slider::new(&mut time_state.cloud_controls.advection, 0.0..=1.0)
            .text("Advection Speed"),
    );
    ui.add(
        egui::Slider::new(&mut time_state.cloud_controls.noise_scale, 0.0..=1.0).text("Cloud Size"),
    );

    ui.separator();

    ui.strong("Weather Presets");
    ui.horizontal(|ui| {
        if ui.button("Clear").clicked() {
            *action = UiAction::SetWeatherPreset(crate::world::WeatherPreset::Clear);
        }
        if ui.button("Partly Cloudy").clicked() {
            *action = UiAction::SetWeatherPreset(crate::world::WeatherPreset::PartlyCloudy);
        }
        if ui.button("Overcast").clicked() {
            *action = UiAction::SetWeatherPreset(crate::world::WeatherPreset::Overcast);
        }
        if ui.button("Stormy").clicked() {
            *action = UiAction::SetWeatherPreset(crate::world::WeatherPreset::Stormy);
        }
        if ui.button("Winter").clicked() {
            *action = UiAction::SetWeatherPreset(crate::world::WeatherPreset::WinterSky);
        }
    });

    if ui.button("Randomize Weather").clicked() {
        *action = UiAction::RandomizeWeather;
    }
}

fn creative_tools_ui_plain(
    ui: &mut egui::Ui,
    creative_state: &mut CreativeState,
    player: &mut Player,
) {
    ui.horizontal_wrapped(|ui| {
        for tool in ToolKind::ALL {
            if ui
                .selectable_label(
                    creative_state.tool == tool,
                    format!("{} {}", tool_shortcut_label(tool), tool.label()),
                )
                .clicked()
            {
                creative_state.tool = tool;
            }
        }
    });
    ui.separator();
    let mut brush = None;
    let mut area = None;
    tool_settings_ui(ui, creative_state, &mut brush, &mut area);
    ui.separator();
    ui.small("LMB remove · RMB place · B close");
    ui.collapsing("Flight", |ui| {
        if ui.checkbox(&mut player.flying, "Flight").changed() {
            player.vel = glam::Vec3::ZERO;
            player.movement.fall_speed = 0.0;
            player.jump_tap_timer = 0.0;
        }
        ui.add(egui::Slider::new(&mut player.flight.speed, 4.0..=64.0).text("Speed").suffix(" m/s"));
        ui.add(egui::Slider::new(&mut player.flight.boost, 1.0..=4.0).text("Sprint Boost").suffix("x"));
        ui.checkbox(&mut player.flight.camera_direction, "Camera Direction");
        ui.checkbox(&mut player.flight.land_on_descent, "Land on Descent");
        ui.small("[Ctrl] Boost · [Alt] Precision · [Shift] Descend");
        if ui.button("Reset Flight").clicked() { player.flight = Default::default(); }
        ui.add(egui::Slider::new(&mut player.scale, 0.25..=3.0).text("Player scale"));
        ui.selectable_value(&mut player.fly_mode, FlyMode::Creative, "Flight");
        ui.selectable_value(&mut player.fly_mode, FlyMode::Noclip, "Noclip");
    });
}

#[derive(Default)]
struct HeldToolPoseState {
    action_phase: f32,
    equip_phase: f32,
    bob_time: f32,
    bob_weight: f32,
    last_tool: Option<ToolKind>,
    last_action: Option<ToolUseAction>,
    action_kind: Option<ToolUseAction>,
}

impl HeldToolPoseState {
    fn update(
        &mut self,
        tool: ToolKind,
        action: Option<ToolUseAction>,
        move_speed_mps: f32,
        dt: f32,
    ) {
        if self.last_tool != Some(tool) {
            self.last_tool = Some(tool);
            self.equip_phase = 1.0;
            self.action_phase = self.action_phase.min(0.28);
        }
        if action.is_some() && self.action_phase <= 0.0 {
            self.action_phase = 1.0;
            self.action_kind = action;
        }
        self.last_action = action;
        let duration = if self.action_kind == Some(ToolUseAction::Place) {
            0.26
        } else {
            0.34
        };
        self.action_phase = (self.action_phase - dt / duration).max(0.0);
        if self.action_phase <= 0.0 {
            self.action_kind = None;
        }
        self.equip_phase = (self.equip_phase - dt * 4.8).max(0.0);

        // Advance the gait by distance, not voxel-block speed, so its cadence
        // stays stable when the world uses 0.5m or 0.25m cells.
        let speed = move_speed_mps.clamp(0.0, 8.0);
        let stride_m = 3.8 + speed * 0.12;
        self.bob_time += dt * std::f32::consts::TAU * speed / stride_m.max(1.0);
        let gait_t = ((speed - 0.15) / 0.60).clamp(0.0, 1.0);
        let gait_t = gait_t * gait_t * (3.0 - 2.0 * gait_t);
        self.bob_weight += (gait_t - self.bob_weight) * (1.0 - (-dt * 12.0).exp());
    }
}

struct ProjectedFace {
    vertices: [egui::Pos2; 4],
    uvs: Option<[egui::Pos2; 4]>,
    color: Color32,
    texture: Option<egui::TextureId>,
    depth: f32,
}

fn draw_held_tool_overlay(
    ctx: &egui::Context,
    pose: &HeldToolPoseState,
    tool: ToolKind,
) {
    // Hands belong to the Blender rig; this overlay only draws creative tools.
    if tool == ToolKind::Hand { return; }
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Background,
        egui::Id::new("held_tool_overlay"),
    ));
    let rect = ctx.content_rect();

    // 1. Timing and animation states
    // action_phase drops 1.0 -> 0.0. swing_t maps to MC's attackValue 0.0 -> 1.0
    let swing_t = if pose.action_phase > 0.0 {
        1.0 - pose.action_phase.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let equip = pose.equip_phase.clamp(0.0, 1.0);
    let walk_t = pose.bob_time;
    let bob_weight = pose.bob_weight * crate::comfort::camera_motion();

    // True 3D projection mapping
    let aspect = rect.width() / rect.height().max(1.0);
    let proj = glam::camera::rh::proj::directx::perspective(70.0_f32.to_radians(), aspect, 0.01, 10.0);

    // 2. Base camera bobbing
    let bob_x = (walk_t * 1.0).sin() * 0.006 * bob_weight;
    let bob_y = walk_t.cos() * 0.004 * bob_weight;
    let bob_pitch = walk_t.sin() * 0.002 * bob_weight;
    let bob_roll = walk_t.cos() * 0.002 * bob_weight;

    let base_mat = Mat4::from_translation(Vec3::new(bob_x, bob_y, 0.0))
        * Mat4::from_quat(Quat::from_euler(
            glam::EulerRot::YXZ,
            0.0,
            bob_pitch,
            bob_roll,
        ));

    let mut faces = Vec::new();

    // Smooth anticipation, a short committed stroke, then a slower recovery.
    // No full-axis spins: the wrist stays attached to the forearm.
    let smooth = |t: f32| {
        let t = t.clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    let stroke = if swing_t < 0.28 {
        -0.18 * smooth(swing_t / 0.28)
    } else if swing_t < 0.48 {
        -0.18 + 1.18 * smooth((swing_t - 0.28) / 0.20)
    } else {
        1.0 - smooth((swing_t - 0.48) / 0.52)
    };
    let equip_y = -equip * 0.6;

    if tool != ToolKind::Hand {
        // Solid, camera-relative wand with a quiet wrist pivot instead of a spinning sprite.
        let accent = match tool {
            ToolKind::BuildersWand => Color32::from_rgb(99, 204, 196),
            ToolKind::DestructorWand => Color32::from_rgb(225, 132, 99),
            ToolKind::ExplosiveWand => Color32::from_rgb(236, 176, 76),
            _ => Color32::from_rgb(161, 164, 216),
        };
        let mat = base_mat
            * Mat4::from_translation(Vec3::new(
                0.65 - stroke * 0.045,
                -0.48 + equip_y - stroke * 0.025,
                -1.3 - stroke * 0.14,
            ))
            * Mat4::from_rotation_z((-12.0 - stroke * 7.0).to_radians())
            * Mat4::from_rotation_x((-14.0 + stroke * 10.0).to_radians());
        let wood = Color32::from_rgb(89, 65, 48);
        let metal = Color32::from_rgb(159, 129, 80);
        for (center, size, color) in [
            (
                Vec3::new(0.0, -0.21, 0.0),
                Vec3::new(0.055, 0.58, 0.055),
                wood,
            ),
            (
                Vec3::new(0.0, -0.09, 0.0),
                Vec3::new(0.075, 0.14, 0.075),
                Color32::from_rgb(61, 47, 42),
            ),
            (
                Vec3::new(0.0, 0.06, 0.0),
                Vec3::new(0.09, 0.045, 0.09),
                metal,
            ),
            (
                Vec3::new(0.0, 0.15, 0.0),
                Vec3::new(0.085, 0.13, 0.085),
                accent,
            ),
            (
                Vec3::new(0.0, 0.23, 0.0),
                Vec3::new(0.045, 0.04, 0.045),
                accent,
            ),
            (
                Vec3::new(-0.05, 0.13, 0.0),
                Vec3::new(0.018, 0.13, 0.06),
                metal,
            ),
            (
                Vec3::new(0.05, 0.13, 0.0),
                Vec3::new(0.018, 0.13, 0.06),
                metal,
            ),
            (
                Vec3::new(0.035, -0.13, 0.045),
                Vec3::new(0.13, 0.15, 0.12),
                Color32::from_rgb(111, 83, 57),
            ),
            (
                Vec3::new(0.06, -0.35, 0.055),
                Vec3::new(0.15, 0.29, 0.15),
                Color32::from_rgb(49, 73, 66),
            ),
        ] {
            add_3d_box(&mut faces, mat, proj, rect, center, size, color);
        }
    }
    // True Depth sorting (Painter's Algorithm) guarantees perfect face overlapping
    faces.sort_by(|a, b| {
        b.depth
            .partial_cmp(&a.depth)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    for face in faces {
        if let (Some(uvs), Some(tex_id)) = (face.uvs, face.texture) {
            let mut mesh = egui::Mesh::with_texture(tex_id);
            for i in 0..4 {
                mesh.vertices.push(egui::epaint::Vertex {
                    pos: face.vertices[i],
                    uv: uvs[i],
                    color: face.color,
                });
            }
            mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
            painter.add(egui::Shape::mesh(mesh));
        } else {
            // Solid triangles avoid enormous stroke miters on edge-on seams.
            let mut mesh = egui::Mesh::default();
            for pos in face.vertices {
                mesh.colored_vertex(pos, face.color);
            }
            mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
            painter.add(egui::Shape::mesh(mesh));
        }
    }
}

fn add_3d_box(
    faces: &mut Vec<ProjectedFace>,
    transform: Mat4,
    proj: Mat4,
    rect: egui::Rect,
    center: Vec3,
    size: Vec3,
    base_color: Color32,
) {
    let h = size * 0.5;
    let c = [
        Vec3::new(-h.x, -h.y, -h.z), // 0: L B B
        Vec3::new(h.x, -h.y, -h.z),  // 1: R B B
        Vec3::new(h.x, h.y, -h.z),   // 2: R T B
        Vec3::new(-h.x, h.y, -h.z),  // 3: L T B
        Vec3::new(-h.x, -h.y, h.z),  // 4: L B F
        Vec3::new(h.x, -h.y, h.z),   // 5: R B F
        Vec3::new(h.x, h.y, h.z),    // 6: R T F
        Vec3::new(-h.x, h.y, h.z),   // 7: L T F
    ];
    let face_data = [
        ([7, 6, 5, 4], Vec3::Z, 0.95),  // Front
        ([2, 3, 0, 1], -Vec3::Z, 0.70), // Back
        ([3, 2, 6, 7], Vec3::Y, 1.15),  // Top
        ([4, 5, 1, 0], -Vec3::Y, 0.50), // Bottom
        ([6, 2, 1, 5], Vec3::X, 0.85),  // Right
        ([3, 7, 4, 0], -Vec3::X, 0.85), // Left
    ];

    for (indices, normal, shade) in face_data {
        let mut v_world = [Vec3::ZERO; 4];
        for i in 0..4 {
            v_world[i] = transform.transform_point3(center + c[indices[i]]);
        }

        // True 3D Backface Culling
        let n_world = transform.transform_vector3(normal).normalize_or_zero();
        let face_center = (v_world[0] + v_world[1] + v_world[2] + v_world[3]) * 0.25;
        if face_center.dot(n_world) > 0.0 {
            continue;
        }

        let mut v_screen = [egui::Pos2::ZERO; 4];
        let mut avg_z = 0.0;
        let mut clipped = false;

        for i in 0..4 {
            let clip = proj * v_world[i].extend(1.0);
            if clip.w <= 0.01 {
                clipped = true;
                break;
            }
            let ndc = clip.truncate() / clip.w;
            avg_z += clip.w;
            v_screen[i] = egui::pos2(
                (ndc.x * 0.5 + 0.5) * rect.width() + rect.min.x,
                (-ndc.y * 0.5 + 0.5) * rect.height() + rect.min.y,
            );
        }
        if clipped {
            continue;
        }

        faces.push(ProjectedFace {
            vertices: v_screen,
            uvs: None,
            color: shade_color(base_color, shade),
            texture: None,
            depth: avg_z * 0.25,
        });
    }
}

fn material_color32(block: BlockId) -> Color32 {
    let color = block.color(IVec3::ZERO);
    let to_u8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgba_premultiplied(to_u8(color[0]), to_u8(color[1]), to_u8(color[2]), 255)
}

fn shade_color(color: Color32, factor: f32) -> Color32 {
    let scale = |c: u8| ((c as f32 * factor).clamp(0.0, 255.0)).round() as u8;
    Color32::from_rgba_premultiplied(
        scale(color.r()),
        scale(color.g()),
        scale(color.b()),
        color.a(),
    )
}

fn hotbar_key_label(slot: usize) -> &'static str {
    match slot {
        0 => "1",
        1 => "2",
        2 => "3",
        3 => "4",
        4 => "5",
        5 => "6",
        6 => "7",
        7 => "8",
        8 => "9",
        _ => "?",
    }
}

fn status_chip(ui: &mut egui::Ui, text: impl Into<String>, accent: Color32) {
    egui::Frame::new()
        .fill(accent.linear_multiply(0.18))
        .stroke(egui::Stroke::new(1.0, accent.linear_multiply(0.72)))
        .corner_radius(egui::CornerRadius::same(0))
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.label(RichText::new(text).color(Color32::WHITE));
        });
}

fn format_compact_count(value: usize) -> String {
    match value {
        1_000_000.. => format!("{:.2}M", value as f32 / 1_000_000.0),
        10_000.. => format!("{:.1}k", value as f32 / 1_000.0),
        _ => value.to_string(),
    }
}

fn format_compact_bytes(bytes: usize) -> String {
    const KIB: f32 = 1024.0;
    const MIB: f32 = KIB * 1024.0;

    let bytes_f32 = bytes as f32;
    if bytes_f32 >= MIB {
        format!("{:.2} MiB", bytes_f32 / MIB)
    } else if bytes_f32 >= KIB {
        format!("{:.1} KiB", bytes_f32 / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn format_graph_metric(value: f32, unit: &str) -> String {
    match unit {
        "ms" => format!("{value:.2} ms"),
        "chunks" | "draws" => format!("{value:.0}"),
        "k tris" => format!("{value:.1}k"),
        _ if unit.is_empty() => format!("{value:.2}"),
        _ => format!("{value:.1} {unit}"),
    }
}

fn perf_metric_card(
    ui: &mut egui::Ui,
    label: &str,
    value: impl Into<String>,
    detail: impl Into<String>,
    accent: Color32,
) {
    egui::Frame::new()
        .fill(Color32::from_rgba_premultiplied(18, 22, 30, 236))
        .stroke(egui::Stroke::new(1.0, accent.linear_multiply(0.82)))
        .corner_radius(egui::CornerRadius::same(0))
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.set_min_size(egui::vec2(170.0, 74.0));
            ui.label(
                RichText::new(label)
                    .small()
                    .color(Color32::from_rgb(184, 192, 202)),
            );
            ui.label(
                RichText::new(value.into())
                    .size(24.0)
                    .strong()
                    .color(accent),
            );
            ui.label(
                RichText::new(detail.into())
                    .small()
                    .color(Color32::from_rgb(146, 155, 168)),
            );
        });
}

fn perf_table_header(ui: &mut egui::Ui) {
    ui.label(RichText::new("Metric").small().strong());
    ui.label(RichText::new("Avg").small().strong());
    ui.label(RichText::new("Latest").small().strong());
    ui.end_row();
}

fn perf_table_row(
    ui: &mut egui::Ui,
    label: &str,
    avg: impl Into<String>,
    latest: impl Into<String>,
) {
    ui.label(RichText::new(label).color(Color32::from_rgb(210, 216, 224)));
    ui.label(RichText::new(avg.into()).monospace());
    ui.label(RichText::new(latest.into()).monospace());
    ui.end_row();
}

fn perf_value_row(ui: &mut egui::Ui, label: &str, value: impl Into<String>) {
    ui.label(RichText::new(label).color(Color32::from_rgb(210, 216, 224)));
    ui.label(RichText::new(value.into()).monospace());
    ui.end_row();
}

fn perf_history_series<F>(history: &[PerfSample], mut map: F) -> Vec<f32>
where
    F: FnMut(&PerfSample) -> f32,
{
    history.iter().map(|sample| map(sample).max(0.0)).collect()
}

fn perf_history_count_series<F>(history: &[PerfSample], mut map: F) -> Vec<f32>
where
    F: FnMut(&PerfSample) -> usize,
{
    history.iter().map(|sample| map(sample) as f32).collect()
}

fn draw_perf_graph(
    ui: &mut egui::Ui,
    title: &str,
    subtitle: &str,
    lines: &[(&str, &[f32], Color32)],
    unit: &str,
    target_line: Option<f32>,
) {
    egui::Frame::new()
        .fill(Color32::from_rgba_premultiplied(18, 22, 30, 236))
        .stroke(egui::Stroke::new(
            1.0,
            Color32::from_rgba_premultiplied(255, 255, 255, 28),
        ))
        .corner_radius(egui::CornerRadius::same(0))
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(title).strong().size(16.0));
                for (label, values, color) in lines {
                    if let Some(last) = values.last().copied() {
                        status_chip(
                            ui,
                            format!("{label} {}", format_graph_metric(last, unit)),
                            *color,
                        );
                    }
                }
            });
            if !subtitle.is_empty() {
                ui.label(
                    RichText::new(subtitle)
                        .small()
                        .color(Color32::from_rgb(146, 155, 168)),
                );
            }
            ui.add_space(8.0);

            let desired = egui::vec2(ui.available_width().max(120.0), 156.0);
            let (rect, _) = ui.allocate_exact_size(desired, egui::Sense::hover());
            let painter = ui.painter_at(rect);
            let rounding = egui::CornerRadius::same(0);
            painter.rect_filled(
                rect,
                rounding,
                Color32::from_rgba_premultiplied(11, 14, 20, 240),
            );
            painter.rect_stroke(
                rect,
                rounding,
                egui::Stroke::new(1.0, Color32::from_rgba_premultiplied(255, 255, 255, 18)),
                egui::StrokeKind::Inside,
            );

            let sample_count = lines
                .iter()
                .map(|(_, values, _)| values.len())
                .max()
                .unwrap_or(0);
            if sample_count == 0 {
                painter.text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    "Collecting samples...",
                    egui::FontId::proportional(13.0),
                    Color32::from_rgb(136, 145, 158),
                );
                return;
            }

            let max_value = lines
                .iter()
                .flat_map(|(_, values, _)| values.iter().copied())
                .chain(target_line)
                .fold(0.0f32, f32::max)
                .max(1.0);
            let plot_rect = rect.shrink2(egui::vec2(10.0, 10.0));
            let grid_color = Color32::from_rgba_premultiplied(255, 255, 255, 14);

            for step in 0..=3 {
                let t = step as f32 / 3.0;
                let y = egui::lerp(plot_rect.bottom()..=plot_rect.top(), t);
                painter.line_segment(
                    [
                        egui::pos2(plot_rect.left(), y),
                        egui::pos2(plot_rect.right(), y),
                    ],
                    egui::Stroke::new(1.0, grid_color),
                );
            }

            if let Some(target) = target_line {
                let y = egui::lerp(
                    plot_rect.bottom()..=plot_rect.top(),
                    (target / max_value).clamp(0.0, 1.0),
                );
                painter.line_segment(
                    [
                        egui::pos2(plot_rect.left(), y),
                        egui::pos2(plot_rect.right(), y),
                    ],
                    egui::Stroke::new(1.0, Color32::from_rgba_premultiplied(255, 215, 96, 130)),
                );
                painter.text(
                    egui::pos2(plot_rect.right() - 6.0, y - 2.0),
                    Align2::RIGHT_BOTTOM,
                    format_graph_metric(target, unit),
                    egui::FontId::proportional(10.0),
                    Color32::from_rgb(255, 222, 132),
                );
            }

            painter.text(
                egui::pos2(plot_rect.left() + 4.0, plot_rect.top() + 4.0),
                Align2::LEFT_TOP,
                format!("Max {}", format_graph_metric(max_value, unit)),
                egui::FontId::proportional(10.0),
                Color32::from_rgb(126, 135, 148),
            );

            for (_label, values, color) in lines {
                if values.is_empty() {
                    continue;
                }

                let points: Vec<_> = if values.len() == 1 {
                    vec![egui::pos2(
                        plot_rect.left(),
                        egui::lerp(
                            plot_rect.bottom()..=plot_rect.top(),
                            (values[0] / max_value).clamp(0.0, 1.0),
                        ),
                    )]
                } else {
                    values
                        .iter()
                        .enumerate()
                        .map(|(index, value)| {
                            let t = index as f32 / (values.len() - 1) as f32;
                            egui::pos2(
                                egui::lerp(plot_rect.left()..=plot_rect.right(), t),
                                egui::lerp(
                                    plot_rect.bottom()..=plot_rect.top(),
                                    (*value / max_value).clamp(0.0, 1.0),
                                ),
                            )
                        })
                        .collect()
                };

                if points.len() == 1 {
                    painter.circle_filled(points[0], 3.5, *color);
                } else {
                    painter.add(egui::Shape::line(points, egui::Stroke::new(2.0, *color)));
                }
            }
        });
}

fn tool_shortcut_label(tool: ToolKind) -> String {
    use crate::keybinds::Action;
    crate::keybinds::hint(match tool {
        ToolKind::Hand => Action::ToolHand,
        ToolKind::Brush => Action::ToolBrush,
        ToolKind::BuildersWand => Action::ToolBuilders,
        ToolKind::DestructorWand => Action::ToolDestructor,
        ToolKind::AreaTool => Action::ToolArea,
        ToolKind::ExplosiveWand => Action::ToolExplosive,
        ToolKind::Grab => Action::ToolGrab,
    })
}

fn tool_scale_ui(ui: &mut egui::Ui, c: &mut CreativeState) {
    ui.horizontal_wrapped(|ui| {
        ui.label("Tool sizes");
        ui.selectable_value(&mut c.size_in_metres, true, "World metres");
        ui.selectable_value(&mut c.size_in_metres, false, "Voxel units");
    });
    ui.small(format!(
        "Voxel size: {:.2} m. Reach stays in metres.",
        c.active_voxel_m
    ));
    if c.pending_cells() > 0 {
        ui.label(format!("Working: {} voxels remaining", c.pending_cells()));
    }
}
fn tool_settings_ui(
    ui: &mut egui::Ui,
    creative_state: &mut CreativeState,
    hovered_brush_shape: &mut Option<BrushShape>,
    hovered_area_shape: &mut Option<AreaFootprintShape>,
) {
    *hovered_brush_shape = None;
    *hovered_area_shape = None;

    ui.label(RichText::new("Reach").strong());
    ui.add(
        egui::Slider::new(&mut creative_state.placement_distance, 2.0..=24.0)
            .step_by(0.5)
            .suffix(" m")
            .text("Maximum distance"),
    );
    ui.horizontal(|ui| {
        for metres in [3.0, 5.0, 10.0, 16.0, 24.0] {
            if ui
                .selectable_label(
                    (creative_state.placement_distance - metres).abs() < 0.01,
                    format!("{metres:.0} m"),
                )
                .clicked()
            {
                creative_state.placement_distance = metres;
            }
        }
    });
    ui.small("While aiming: Ctrl + wheel or [ / ]. Alt + wheel changes size.");
    ui.separator();
    tool_scale_ui(ui, creative_state);
    let radius_limit = creative_state.radius_limit();
    let units = creative_state.size_unit();
    match creative_state.tool {
        ToolKind::Hand => {
            ui.label("Snap-aligned mining and building");
            let max_width = creative_state.hand_width_limit();
            ui.add_enabled(
                creative_state.size_in_metres,
                egui::Slider::new(
                    &mut creative_state.hand_size_m,
                    creative_state.active_voxel_m..=max_width,
                )
                .step_by(creative_state.active_voxel_m as f64)
                .text("Width (m)"),
            );
        }
        ToolKind::Brush => {
            ui.label("Brush shape");
            ui.horizontal(|ui| {
                for shape in BrushShape::ALL {
                    let response =
                        ui.selectable_label(creative_state.brush_shape == shape, shape.label());
                    if response.hovered() {
                        *hovered_brush_shape = Some(shape);
                    }
                    if response.clicked() {
                        creative_state.brush_shape = shape;
                    }
                }
            });
            ui.add(
                egui::Slider::new(&mut creative_state.brush_radius, 0..=radius_limit)
                    .text(format!("Radius ({units})")),
            );
        }
        ToolKind::BuildersWand | ToolKind::DestructorWand => {
            let builder = creative_state.tool == ToolKind::BuildersWand;
            let cap_label = if builder {
                use crate::creative::builder_wand::{MAX_LAYERS, Spread};
                let wand = &mut creative_state.builder_wand;
                ui.horizontal_wrapped(|ui| {
                    ui.label("Spread").on_hover_text(format!("[{}] · [Ctrl+Shift+Wheel]", tool_shortcut_label(ToolKind::BuildersWand)));
                    for spread in Spread::ALL {
                        let mode = ui.selectable_value(&mut wand.spread, spread, spread.label());
                        match spread {
                            Spread::Face => mode.on_hover_text("Connected Exposed Faces"),
                            Spread::Row => mode.on_hover_text("Horizontal · X on Floors and Ceilings"),
                            Spread::Column => mode.on_hover_text("Vertical · Z on Floors and Ceilings"),
                        };
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label("Support");
                    ui.selectable_value(&mut wand.match_material, true, "Same Block");
                    ui.selectable_value(&mut wand.match_material, false, "Any Solid");
                });
                ui.add(egui::Slider::new(&mut wand.layers, 1..=MAX_LAYERS).text("Depth (Layers)"))
                    .on_hover_text("[Alt+Shift+Wheel]");
                "Face Cap"
            } else {
                ui.small("Follows connected matching material on the aimed face.");
                "Removal cap"
            };
            let cap = ui.add(
                egui::Slider::new(&mut creative_state.wand_max_blocks, 1..=512).text(format!(
                    "{cap_label} ({})",
                    if creative_state.size_in_metres {
                        "m²"
                    } else {
                        "faces"
                    }
                )),
            );
            if builder {
                cap.on_hover_text(format!("[Alt+Wheel] · {} voxels per stroke max", crate::creative::builder_wand::MAX_CELLS));
            }
            ui.horizontal(|ui| {
                for cap in [1, 4, 16, 64, 256, 512] {
                    if ui
                        .selectable_label(creative_state.wand_max_blocks == cap, cap.to_string())
                        .clicked()
                    {
                        creative_state.wand_max_blocks = cap;
                    }
                }
            });
        }
        ToolKind::AreaTool => {
            ui.label("Footprint");
            ui.horizontal(|ui| {
                for shape in AreaFootprintShape::ALL {
                    let response =
                        ui.selectable_label(creative_state.area_tool.shape == shape, shape.label());
                    if response.hovered() {
                        *hovered_area_shape = Some(shape);
                    }
                    if response.clicked() {
                        creative_state.area_tool.shape = shape;
                    }
                }
            });
            ui.add(
                egui::Slider::new(&mut creative_state.area_tool.radius, 0..=radius_limit)
                    .text(format!("Radius ({units})")),
            );
            ui.add(
                egui::Slider::new(&mut creative_state.area_tool.thickness, 1..=8)
                    .text(format!("Depth ({units})")),
            );
        }
        ToolKind::ExplosiveWand => {
            ui.label("Blast size");
            ui.add(
                egui::Slider::new(&mut creative_state.explosion_radius, 1..=radius_limit)
                    .text(format!("Blast radius ({units})")),
            );
            ui.small(
                "Left click detonates. Nearby sand and gravel fall; water flows into the opening.",
            );
        }
        ToolKind::Grab => {
            ui.label("Hold distance");
            ui.add(
                egui::Slider::new(&mut creative_state.grab_distance_m, crate::creative::GRAB_NEAR_M..=crate::creative::GRAB_FAR_M)
                    .text("Distance (m)"),
            );
        }
    }
}

fn block_icon_texel(block: BlockId, color: Color32, top: bool, x: u32, y: u32) -> Color32 {
    let hash = ((x * 13 + y * 7 + block.as_u32() * 3) % 11) as f32;
    let mut tint = shade_color(color, 0.96 + hash * 0.008);
    match block {
        BlockId::Grass | BlockId::SnowGrass if !top && y > 1 + x.is_multiple_of(3) as u32 => {
            tint = shade_color(material_color32(BlockId::Dirt), 0.78 + hash * 0.012);
        }
        BlockId::Log if top => {
            tint = shade_color(
                material_color32(BlockId::Planks),
                if ((x as f32 - 3.5).hypot(y as f32 - 3.5) as u32).is_multiple_of(2) {
                    1.02
                } else {
                    0.85
                },
            );
        }
        BlockId::Log => tint = shade_color(color, if (x + y / 4).is_multiple_of(4) { 0.69 } else { 0.99 }),
        BlockId::Planks if y % 3 == 2 => tint = shade_color(color, 0.66),
        BlockId::StoneBricks | BlockId::WeatheredBricks
            if y % 4 == 3 || (x + y / 4 * 4).is_multiple_of(8) =>
        {
            tint = shade_color(color, 0.58)
        }
        BlockId::Leaves | BlockId::PineLeaves | BlockId::PalmLeaves | BlockId::Bush => {
            tint = shade_color(
                color,
                match (x % 3, y % 3) {
                    (0, 0) => 1.18,
                    (2, 2) => 0.76,
                    _ => 0.96,
                },
            );
        }
        BlockId::Sand | BlockId::Sandstone => {
            tint = shade_color(color, 0.96 + (y % 3) as f32 * 0.025)
        }
        BlockId::CoalOre if (x / 2 + y / 3) % 3 == 1 && hash < 7.0 => {
            tint = Color32::from_rgb(47, 54, 56)
        }
        BlockId::IronOre if (x / 2 + y / 3) % 3 == 1 && hash < 7.0 => {
            tint = Color32::from_rgb(164, 112, 77)
        }
        BlockId::CopperOre if (x / 2 + y / 3) % 3 == 1 && hash < 7.0 => {
            tint = Color32::from_rgb(178, 128, 78)
        }
        BlockId::Stone | BlockId::Basalt | BlockId::Limestone => {
            tint = shade_color(color, 0.89 + ((x / 3 + y / 2) % 3) as f32 * 0.065);
        }
        _ => tint = family_icon_texel(block.surface().texture_kind, color, tint, x, y, hash),
    }
    tint
}

/// Surface-family pattern for blocks without an authored icon texel, so
/// catalogue cubes of one colour still read as different materials. `x` and
/// `y` are on the 7x7 face grid; `tint` is the plain speckled colour.
fn family_icon_texel(kind: u32, color: Color32, tint: Color32, x: u32, y: u32, hash: f32) -> Color32 {
    let shade = |f: f32| shade_color(color, f);
    match kind {
        // Planks and wood-like boards: dark seam every third row.
        11 if y % 3 == 2 => shade(0.66),
        // Masonry panels: seam along the top and left edge of each tile.
        12 if x == 0 || y == 0 => shade(0.78),
        // Dressed stone: running-bond block joints.
        54 | 58 if y % 4 == 3 || (x + y / 4 * 4).is_multiple_of(8) => shade(0.72),
        // Cobble: dark gaps between lumps.
        13 if (x * 5 + y * 3) % 7 < 2 => shade(0.62),
        // Soil, moss and fungal ground: dark specks.
        2 | 16 | 17 if hash < 3.0 => shade(0.74),
        // Stone family variants: the same banding as plain stone.
        3 => shade(0.89 + ((x / 3 + y / 2) % 3) as f32 * 0.065),
        // Ores: bright flecks in the host rock.
        14 | 15 | 20 | 21 if (x / 2 + y / 3) % 3 == 1 && hash < 7.0 => shade(1.5),
        // Metal blocks: dark rim and a diagonal glint.
        47..=51 if x == 0 || y == 0 => shade(0.8),
        47..=51 if (x + y) % 6 == 0 => shade(1.28),
        // Crystal, glass and ice: pale diagonal facets.
        9 | 22 | 53 if (x + y) % 4 == 0 => shade(1.28),
        // Liquids: horizontal ripples.
        8 | 10 if y % 3 == 0 => shade(1.14),
        _ => tint,
    }
}

fn draw_voxel_icon(painter: &egui::Painter, rect: egui::Rect, block: BlockId) {
    if block.is_torch() {
        icons::paint(painter, rect, icons::Icon::Torch);
        return;
    }
    if let Some(kind) = crate::world::factory::Kind::from_block(block) {
        icons::paint(painter, rect, icons::Icon::Machine(kind));
        return;
    }
    // Plants and produce have their own sprites; a cube of leaf colour read as a block.
    if icons::sprites16::paint_block(painter, rect, block) {
        return;
    }
    // Original 14x14 isometric sprite. One mesh of logical pixels replaces
    // 192 separately allocated skewed face meshes, whose texels were subpixel.
    // Snap texels to physical pixels: whole points left the cube at 40% of a slot.
    let ppp = painter.ctx().pixels_per_point();
    let unit = ((rect.width().min(rect.height()) * 0.86 * ppp / 14.0).floor().max(1.0)) / ppp;
    let origin = ((rect.center() - egui::vec2(7.0, 7.0) * unit) * ppp).round() / ppp;
    let base = material_color32(block);
    let mut mesh = egui::Mesh::default();
    for y in 0..14 {
        for x in 0..14 {
            let dx = (x as f32 + 0.5 - 7.0).abs();
            let py = y as f32 + 0.5;
            if py < dx * 0.5 || py >= 14.0 - dx * 0.5 {
                continue;
            }
            let top = py < 7.0 - dx * 0.5;
            let shade = if top {
                1.18
            } else if x < 7 {
                0.92
            } else {
                0.74
            };
            let color = block_icon_texel(block, shade_color(base, shade), top, x / 2, y / 2);
            mesh.add_colored_rect(
                egui::Rect::from_min_size(
                    origin + egui::vec2(x as f32, y as f32) * unit,
                    egui::Vec2::splat(unit),
                ),
                color,
            );
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

fn draw_palette_material_card(ui: &mut egui::Ui, size: [f32; 2], block: BlockId) -> egui::Response {
    let desired = egui::vec2(size[0], size[1]);
    let (rect, response) = ui.allocate_exact_size(desired, egui::Sense::click_and_drag());

    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            ui.is_enabled(),
            block.display_name(),
        )
    });
    if !ui.is_rect_visible(rect) {
        return response;
    }

    let painter = ui.painter();
    let rounding = egui::CornerRadius::same(0);
    painter.rect_filled(
        rect,
        rounding,
        if response.hovered() || response.has_focus() {
            Color32::from_rgb(78, 62, 46)
        } else {
            Color32::from_rgb(42, 35, 33)
        },
    );
    painter.rect_stroke(
        rect,
        rounding,
        egui::Stroke::new(
            1.0,
            if response.hovered() || response.has_focus() {
                presentation::AMBER
            } else {
                presentation::EDGE
            },
        ),
        egui::StrokeKind::Outside,
    );

    let icon_rect = egui::Rect::from_min_max(
        rect.min + egui::vec2(10.0, 10.0),
        egui::pos2(rect.max.x - 10.0, rect.min.y + size[1] * 0.70),
    );
    draw_voxel_icon(painter, icon_rect, block);

    let name = painter.layout(
        block.display_name().to_owned(),
        egui::FontId::proportional(12.0),
        presentation::PAPER,
        rect.width() - 8.0,
    );
    painter.with_clip_rect(rect.shrink(3.0)).galley(
        egui::pos2(rect.center().x - name.size().x * 0.5, rect.bottom() - 25.0),
        name,
        Color32::WHITE,
    );
    response.on_hover_text(block.display_name())
}

fn draw_hotbar_slot_button(
    ui: &mut egui::Ui,
    block: BlockId,
    survival_stack: Option<crate::world::inventory::ItemStack>,
    use_survival: bool,
    slot: usize,
    selected: bool,
    drag_targeted: bool,
    size: f32,
) -> egui::Response {
    let ui_ratio = size / grimoire::SLOT;
    let key_font_size = (7.0 * ui_ratio).round().clamp(6.0, 9.0);
    let desired = egui::vec2(size, size);
    let hover_label = if use_survival {
        survival_stack.map_or_else(
            || format!("Slot {}: Empty", slot + 1),
            |s| format!("{} × {}", s.item.name(), s.count),
        )
    } else {
        format!("Slot {}: {}", slot + 1, block.display_name())
    };
    let (rect, response) = ui.allocate_exact_size(desired, egui::Sense::click_and_drag());
    #[cfg(test)]
    ui.ctx().data_mut(|d| {
        let id = egui::Id::new("interaction_regression_hotbar_rects");
        let mut rects = d.get_temp::<Vec<egui::Rect>>(id).unwrap_or_default();
        rects.push(rect);
        d.insert_temp(id, rects);
    });
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), &hover_label)
    });
    if !ui.is_rect_visible(rect) {
        return response;
    }

    let painter = ui.painter();
    let dpi = ui.ctx().pixels_per_point();
    // Snap outlines to physical pixels: fractional slot widths otherwise
    // double-stroke the shared edge (most visible around food icons).
    let snap = |v: f32| (v * dpi).round() / dpi;
    let layout_frame_rect = egui::Rect::from_min_max(
        egui::pos2(snap(rect.left()), snap(rect.top())),
        egui::pos2(snap(rect.left()) + snap(size), snap(rect.top()) + snap(size)),
    );
    let frame_rect = layout_frame_rect;
    icons::frame(painter, frame_rect, selected);
    if response.hovered() || response.has_focus() || drag_targeted {
        grimoire::focus(painter, frame_rect);
    }

    if use_survival {
        if let Some(stack) = survival_stack {
            let icon_size = (grimoire::ICON * ui_ratio).min(size - 4.0);
            let icon_rect = egui::Rect::from_center_size(
                egui::pos2(snap(frame_rect.center().x), snap(frame_rect.center().y)),
                egui::vec2(icon_size, icon_size),
            );
            inventory::draw_item_icon(painter, icon_rect, stack.item);
            if stack.count > 1 {
                inventory::item_stack_count(painter, frame_rect, ui_ratio, stack);
            }
            progression_hud::wear_bar(painter, frame_rect, if slot == 9 {
                crate::world::inventory::SlotAddr::Offhand
            } else { crate::world::inventory::SlotAddr::Hotbar(slot) });
        }
    } else if block != BlockId::Air {
        let icon_size = (grimoire::ICON * ui_ratio).min(size - 4.0);
        let icon_rect = egui::Rect::from_center_size(
            frame_rect.center(),
            egui::vec2(icon_size, icon_size),
        );
        draw_voxel_icon(painter, icon_rect, block);
    }

    // Quiet corner shortcuts leave the count's lower-right corner unobstructed.
    let key_pos = frame_rect.left_top() + egui::vec2(2.0, 1.0);
    let key_font = egui::FontId::monospace(key_font_size);
    painter.text(key_pos + egui::vec2(0.5, 0.5), Align2::LEFT_TOP,
        if slot == 9 { "·" } else { hotbar_key_label(slot) }, key_font.clone(), presentation::INK);
    painter.text(key_pos, Align2::LEFT_TOP, if slot == 9 { "·" } else { hotbar_key_label(slot) }, key_font,
        if selected { grimoire::GOLD_LIGHT } else { grimoire::SILVER });
    if use_survival { response } else { response.on_hover_text(hover_label) }
}

fn hotbar_slot_size(scale: f32, available: f32, offhand: bool) -> f32 {
    let count = if offhand { 11.0 } else { 9.0 };
    let gaps = 8.0 * grimoire::GAP + if offhand { 16.0 } else { 0.0 };
    (grimoire::SLOT * scale).min((available - gaps) / count).floor().max(1.0)
}

fn draw_hotbar_row(
    ui: &mut egui::Ui,
    creative_state: &mut CreativeState,
    player: &mut Player,
    survival_inv: Option<&crate::world::inventory::SurvivalInventory>,
    drag_source: &mut Option<DragSource>,
    drag_target_slot: &mut Option<usize>,
) -> egui::Rect {
    *drag_target_slot = None;
    let use_survival = survival_inv.is_some()
        && creative_state.tool == ToolKind::Hand
        && !creative_state.show_panel;
    let scale = ui.ctx().data(|d| d.get_temp::<f32>(egui::Id::new("hotbar_size_scale")).unwrap_or(1.0));
    let size = hotbar_slot_size(scale, ui.ctx().content_rect().width() - 32.0, use_survival);
    let offhand_right = ui.ctx().data(|d| d.get_temp::<bool>(egui::Id::new("offhand_right")).unwrap_or(false));
    let draw_offhand = |ui: &mut egui::Ui| {
        draw_hotbar_slot_button(ui, BlockId::Air, survival_inv.and_then(|inv| inv.offhand),
            true, 9, false, false, size).on_hover_text("Offhand");
    };
    if use_survival && !offhand_right {
        draw_offhand(ui);
        ui.add_space((8.0 - ui.spacing().item_spacing.x).max(0.0));
    }
    let mut main_rect = egui::Rect::NOTHING;
    let hotbar = *creative_state.hotbar();
    for (slot, block) in hotbar.into_iter().enumerate() {
        let survival_stack = survival_inv.and_then(|inv| inv.hotbar[slot]);
        let response = draw_hotbar_slot_button(
            ui,
            block,
            survival_stack,
            use_survival,
            slot,
            slot == creative_state.selected_slot,
            *drag_target_slot == Some(slot),
            size,
        );
        main_rect = main_rect.union(response.rect);
        if use_survival {
            if let (Some(stack), Some(inv)) = (survival_stack, survival_inv) {
                inventory::show_item_tooltip(&response, stack, inv, crate::world::inventory::SlotAddr::Hotbar(slot));
            }
        }
        if response.clicked() {
            creative_state.select_slot(slot);
            if creative_state.show_palette {
                creative_state.tool = ToolKind::Hand;
            }
            if use_survival {
                if let Some(crate::world::inventory::ItemStack {
                    item: crate::world::inventory::Item::Block(b),
                    ..
                }) = survival_stack
                {
                    player.selected_block = b;
                }
            } else {
                player.selected_block = creative_state.selected_block();
            }
        }
        if response.drag_started() {
            *drag_source = Some(DragSource::Hotbar(slot));
        }
        if crate::torch_review::mode() == "drag" {
            ui.ctx()
                .data_mut(|d| d.insert_temp(egui::Id::new(("review_hotbar", slot)), response.rect));
        }
        if drag_source.is_some() && response.contains_pointer() {
            *drag_target_slot = Some(slot);
            ui.painter().rect_stroke(
                response.rect,
                0,
                egui::Stroke::new(2.0, presentation::AMBER),
                egui::StrokeKind::Inside,
            );
        }
    }
    if use_survival && offhand_right {
        ui.add_space((8.0 - ui.spacing().item_spacing.x).max(0.0));
        draw_offhand(ui);
    }
    main_rect
}

fn quick_tool_ui_plain(
    ctx: &egui::Context,
    creative_state: &mut CreativeState,
    hovered_tool: &mut Option<ToolKind>,
    hovered_brush_shape: &mut Option<BrushShape>,
    hovered_area_shape: &mut Option<AreaFootprintShape>,
) {
    *hovered_tool = None;
    *hovered_brush_shape = None;
    *hovered_area_shape = None;
    egui::Window::new("Choose tool")
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .collapsible(false)
        .resizable(false)
        .show(ctx, |ui| {
            ui.set_width(320.0);
            ui.horizontal_wrapped(|ui| {
                for tool in ToolKind::ALL {
                    let response = ui.add(
                        egui::Button::new(format!(
                            "{}  {}",
                            tool_shortcut_label(tool),
                            tool.label()
                        ))
                        .selected(creative_state.tool == tool)
                        .min_size(egui::vec2(150.0, 32.0)),
                    );
                    if response.hovered() {
                        *hovered_tool = Some(tool);
                    }
                    if response.clicked() {
                        creative_state.tool = tool;
                        creative_state.show_quick_select = false;
                    }
                }
            });
            ui.small("B adjusts reach and size. Q closes.");
        });
}

pub struct EguiUi {
    pub library_entries: std::sync::Arc<Vec<crate::world::storage::WorldEntry>>,
    pub library_busy: bool,
    pub library_loading: bool,
    pub library_status: Option<String>,
    pub library_revision: u64,
    pub preferences_status: Option<String>,
    pub new_world_name: String,
    planet_editor: planet_editor::State,
    home_page: front_end::HomePage,
    browser: world_browser::BrowserState,
    pub expedition: Option<crate::world::expedition::Expedition>,
    pub factory: crate::world::factory::View,
    pub adventure: crate::world::adventure::View,
    pub orbital: crate::world::orbital::View,
    pub lift: crate::world::orbital::express::View,
    pub survival: crate::world::inventory::SurvivalInventory,
    pub survival_eat_timer: f32,
    pub survival_armor_points: u32,
    pub biome_label: &'static str,
    /// Danger tier (0-3) under the player, for the F3 readout.
    pub danger: u8,
    pub elevation_m: f32,
    pub show_hud: bool,
    pub target_block: Option<BlockId>,
    /// The factory assembly under the crosshair, for the look-at panel.
    pub target_machine: Option<crate::world::factory::Probe>,
    pub target_wire: Option<crate::world::factory::transmission::Reading>,
    pub target_wire_plan: Option<crate::world::factory::transmission::Summary>,
    pub target_cell_temp_c: Option<f32>,
    /// Chiselled shape name of the looked-at cell (`chisel::look_shape`).
    pub target_chisel_shape: Option<&'static str>,
    /// Climate temperature at the target, so the look-at panel shows only departures from it.
    pub target_ambient_c: Option<f32>,
    pub temperature_trend: TemperatureTrend,
    /// Survival harvest facts for the target with the held tool.
    pub target_harvest: Option<look_at::Harvest>,
    pub target_volume_ul: Option<u64>,
    pub target_water: Option<crate::world::water_tools::Reading>,
    pub manyfold_hint: Option<&'static str>,
    pub target_environment: Option<crate::world::environment::inspect::Inspection>,
    /// Crop or plantable ground under the crosshair (farming agronomy card).
    pub target_crop: Option<crate::world::farming::agronomy::Reading>,
    pub environment_lag: u64,
    pub tool_feedback: tool_hud::Feedback,
    pub fov_degrees: f32,
    pub mouse_sensitivity: f32,
    pub invert_mouse: bool,
    /// Menu/HUD zoom applied on top of the native DPI correction.
    pub ui_scale: f32,
    /// Independent hotbar slot size multiplier.
    pub hotbar_scale: f32,
    pub offhand_right: bool,
    /// Session switch: pad edges become egui key events in menus. Off by default.
    pub pad_nav: bool,
    pad_events: Vec<egui::Event>,
    pad_held: Option<(crate::gamepad::NavKey, u32)>,
    pub persistence_status: Option<String>,
    /// A short message from automatic quality, with seconds left on screen.
    pub quality_notice: Option<(String, f32)>,
    /// Sky event banner: (title, line, egui time it appeared).
    pub sky_notice: Option<(&'static str, &'static str, f64)>,
    pub region_status: Option<String>,
    /// Difficulty of the open world, mirrored from the world each frame.
    pub world_difficulty: crate::world::adventure::difficulty::Difficulty,
    /// Choice on the create-world form, used by the next new world.
    pub new_world_difficulty: crate::world::adventure::difficulty::Difficulty,
    /// Rules of the open world, mirrored from the world each frame.
    pub world_rules: crate::world::rules::Rules,
    pub new_world_mode: crate::world::rules::GameMode,
    /// Systems the next new world plays with.
    pub new_world_systems: crate::world::systems::Systems,
    pub online: online_browser::BrowserState,
    /// Friends panel; the game loop fills its view each frame.
    pub coop: coop_panel::PanelState,
    pub region_error: Option<String>,
    pub ctx: egui::Context,
    state: egui_winit::State,
    renderer: Renderer,
    shapes: Vec<egui::ClippedPrimitive>,
    pending_texture_frees: Vec<egui::TextureId>,
    held_tool_pose: HeldToolPoseState,
    drag_source: Option<DragSource>,
    drag_target_slot: Option<usize>,
    hovered_palette_block: Option<BlockId>,
    hovered_quick_tool: Option<ToolKind>,
    hovered_quick_brush_shape: Option<BrushShape>,
    hovered_quick_area_shape: Option<AreaFootprintShape>,
    show_debug_performance_panel: bool,
    /// Full diagnostics window, opened from the pause screen.
    show_perf_details: bool,
    pause_page: front_end::PausePage,
    event_log: event_log::EventLog,
}

impl EguiUi {
    #[cfg(feature = "multiplayer")]
    pub fn show_friends(&mut self) {
        self.home_page = front_end::HomePage::Online;
        self.pause_page = front_end::PausePage::Online;
    }

    /// Show a sky-event banner. Repeated calls for the same event are ignored.
    pub fn announce_sky(&mut self, title: &'static str, line: &'static str) {
        // Cosmetic sky changes need no banner; meteorites are collectible.
        if line.is_empty() { return; }
        let now = self.ctx.input(|i| i.time);
        if self.sky_notice.is_none_or(|(t, l, _)| (t, l) != (title, line)) {
            self.event_log.note(title, line, None);
        }
        self.sky_notice = Some((title, line, now));
    }

    pub fn new(
        window: &Window,
        device: &wgpu::Device,
        surface_format: wgpu::TextureFormat,
    ) -> Self {
        let ctx = egui::Context::default();
        presentation::apply_theme(&ctx);

        let state = egui_winit::State::new(
            ctx.clone(),
            egui::ViewportId::ROOT,
            window,
            Some(window.scale_factor() as f32),
            window.theme(),
            None,
        );

        let mut renderer = Renderer::new(
            device,
            surface_format.remove_srgb_suffix(),
            RendererOptions::default(),
        );
        magic_fx::install(&mut renderer, device, surface_format.remove_srgb_suffix());
        prism::install(&mut renderer, device, surface_format.remove_srgb_suffix());
        menu_scene::install(&mut renderer, device, surface_format.remove_srgb_suffix());
        world_loader::install(&mut renderer, device, surface_format.remove_srgb_suffix());

        Self {
            library_entries: std::sync::Arc::default(),
            library_busy: false,
            library_loading: false,
            library_status: None,
            library_revision: 0,
            preferences_status: None,
            new_world_name: "New world".into(),
            planet_editor: Default::default(),
            home_page: front_end::HomePage::default(),
            browser: world_browser::BrowserState::default(),
            show_hud: true,
            expedition: None,
            factory: Default::default(),
            adventure: Default::default(),
            orbital: Default::default(),
            lift: Default::default(),
            survival: Default::default(),
            survival_eat_timer: 0.0,
            survival_armor_points: 0,
            biome_label: "Wilderness",
            danger: 0,
            elevation_m: 0.0,
            target_block: None,
            target_machine: None,
            target_wire: None,
            target_wire_plan: None,
            target_cell_temp_c: None,
            target_chisel_shape: None,
            target_ambient_c: None,
            temperature_trend: TemperatureTrend::default(),
            target_harvest: None,
            target_volume_ul: None,
            target_water: None,
            manyfold_hint: None,
            target_environment: None,
            target_crop: None,
            environment_lag: 0,
            tool_feedback: Default::default(),
            fov_degrees: 70.0,
            mouse_sensitivity: 0.0025,
            invert_mouse: false,
            ui_scale: crate::preferences::UI_SCALE_DEFAULT,
            hotbar_scale: crate::preferences::HOTBAR_SCALE_DEFAULT,
            offhand_right: false,
            pad_nav: false,
            pad_events: Vec::new(),
            pad_held: None,
            persistence_status: None,
            quality_notice: None,
            sky_notice: None,
            region_status: None,
            world_difficulty: Default::default(),
            world_rules: Default::default(),
            new_world_mode: crate::world::rules::GameMode::Survival,
            new_world_systems: crate::world::systems::Systems::default(),
            new_world_difficulty: Default::default(),
            online: Default::default(),
            coop: Default::default(),
            region_error: None,
            ctx,
            state,
            renderer,
            shapes: Vec::new(),
            pending_texture_frees: Vec::new(),
            held_tool_pose: HeldToolPoseState::default(),
            drag_source: None,
            drag_target_slot: None,
            hovered_palette_block: None,
            hovered_quick_tool: None,
            hovered_quick_brush_shape: None,
            hovered_quick_area_shape: None,
            // Review captures open the F3 readout without a key press.
            show_debug_performance_panel: std::env::var_os("VOXEL_REVIEW_F3").is_some(),
            show_perf_details: false,
            pause_page: front_end::PausePage::default(),
            event_log: event_log::EventLog::default(),
        }
    }

    pub fn on_window_event(&mut self, window: &Window, event: &WindowEvent) -> bool {
        self.state.on_window_event(window, event).consumed
    }

    /// Queue a pad navigation edge as an egui key event (drained next frame).
    pub fn push_pad_nav(&mut self, k: crate::gamepad::NavKey, pressed: bool) {
        use crate::gamepad::NavKey;
        let (key, shift) = match k {
            NavKey::Up => (egui::Key::ArrowUp, false),
            NavKey::Down => (egui::Key::ArrowDown, false),
            NavKey::Left => (egui::Key::ArrowLeft, false),
            NavKey::Right => (egui::Key::ArrowRight, false),
            NavKey::Activate => (egui::Key::Enter, false),
            NavKey::Back => (egui::Key::Escape, false),
            NavKey::TabNext => (egui::Key::Tab, false),
            NavKey::TabPrev => (egui::Key::Tab, true),
        };
        let modifiers = egui::Modifiers { shift, ..Default::default() };
        if matches!(k, NavKey::Up | NavKey::Down | NavKey::Left | NavKey::Right) {
            if pressed {
                self.pad_held = Some((k, 0));
            } else if self.pad_held.is_some_and(|(h, _)| h == k) {
                self.pad_held = None;
            }
        }
        self.pad_events.push(egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers,
        });
    }

    pub fn show_debug_overlay(&self) -> bool {
        self.show_debug_performance_panel
    }

    pub fn toggle_debug(&mut self) {
        self.show_debug_performance_panel = !self.show_debug_performance_panel;
    }

    pub fn begin_frame(&mut self, window: &Window) {
        themes::apply(&self.ctx);
        typography::apply(&self.ctx);
        // Keep widget dimensions in egui points across resolutions; only the
        // explicit user preference changes their size, capped so the panels fit.
        let size = window.inner_size();
        self.ctx.set_zoom_factor(crate::preferences::fitted_ui_zoom(
            self.ui_scale,
            [size.width as f32, size.height as f32],
            window.scale_factor() as f32,
        ));
        self.ctx.data_mut(|d| {
            d.insert_temp(
                egui::Id::new("hotbar_size_scale"),
                self.hotbar_scale.clamp(0.7, 1.6),
            )
        });
        self.ctx.data_mut(|d| d.insert_temp(egui::Id::new("offhand_right"), self.offhand_right));
        let mut raw_input = self.state.take_egui_input(window);
        // Every frame: read the review switch once, not per frame.
        static INPUT_ISOLATED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *INPUT_ISOLATED.get_or_init(|| std::env::var_os("VOXEL_REVIEW_INPUT_ISOLATED").is_some()) {
            raw_input.events.clear();
            raw_input.events.push(egui::Event::PointerGone);
            raw_input.focused = true;
        }
        if let Some((k, frames)) = self.pad_held.as_mut() {
            *frames += 1;
            // Frame-counted auto-repeat for held directions (no wall clock).
            if *frames >= 30 && (*frames - 30) % 6 == 0 {
                let key = match k {
                    crate::gamepad::NavKey::Up => egui::Key::ArrowUp,
                    crate::gamepad::NavKey::Down => egui::Key::ArrowDown,
                    crate::gamepad::NavKey::Left => egui::Key::ArrowLeft,
                    _ => egui::Key::ArrowRight,
                };
                self.pad_events.push(egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: true,
                    repeat: true,
                    modifiers: egui::Modifiers::default(),
                });
            }
        }
        if !self.pad_nav {
            // Switch turned off mid-hold: drop queued edges and the repeat.
            self.pad_events.clear();
            self.pad_held = None;
        }
        self.pad_events.truncate(64);
        raw_input.events.append(&mut self.pad_events);
        if crate::torch_review::mode() == "drag" {
            crate::torch_review::drag_input(&self.ctx, &mut raw_input);
        }
        crate::material_studio::review_input(&self.ctx, &mut raw_input);
        grimoire::review_input(&self.ctx, &mut raw_input);
        self.ctx.begin_pass(raw_input);
        magic_fx::begin_frame(&self.ctx);
        prism::begin_frame(&self.ctx);
    }

    pub fn build_loading_ui(&mut self, loading: &LoadingUiState) {
        loading_screen::draw(&self.ctx, loading);
    }

    /// World generation screen with the stage list and live globe.
    pub fn build_world_loading_ui(&mut self, report: &world_loader::WorldLoadReport) {
        world_loader::draw(&self.ctx, report);
    }

    pub fn show_title_screen(&mut self) {
        self.home_page = front_end::HomePage::Title;
    }

    /// The short view: how fast, what is limiting it, and the one thing to try.
    fn build_performance_ui(ui: &mut egui::Ui, perf: &PerfSnapshot) {
        if !perf.adapter_summary.is_empty() {
            ui.label(RichText::new(format!("GPU: {}", perf.adapter_summary)).strong());
        }
        ui.label(format!(
            "{:.0} fps · {:.1} ms average · {:.1} ms at 95% · {:.0} fps 1% low",
            perf.fps_avg, perf.frame_ms_avg, perf.frame_ms_p95, perf.fps_1p_low
        ));
        let gpu_ms = perf.render_avg.gpu_pass_total_ms;
        if perf.render_avg.gpu_timestamps_supported && perf.frame_ms_avg > 0.0 {
            let gpu_bound = gpu_ms > perf.frame_ms_avg * 0.75;
            ui.label(format!(
                "Limited by the {}: GPU {:.1} ms, CPU {:.1} ms per frame.",
                if gpu_bound { "graphics card" } else { "processor" },
                gpu_ms,
                perf.cpu_avg.total_ms
            ));
            if gpu_bound && perf.fps_avg < 50.0 {
                ui.label("Try: Settings → Clouds off, or a lower Quality preset.");
            }
        }
        ui.label(format!(
            "{}×{} · {} terrain triangles · {} draw calls",
            perf.resolution[0],
            perf.resolution[1],
            perf.counters_latest.terrain_triangles,
            perf.render_latest.terrain_draw_calls
        ));
        ui.add_space(6.0);
        ui.collapsing("Full diagnostics", |ui| Self::build_performance_details(ui, perf));
    }

    fn build_performance_details(ui: &mut egui::Ui, perf: &PerfSnapshot) {
        let history = perf.history.as_slice();
        let has_gpu_timestamps = perf.render_avg.gpu_timestamps_supported;
        let has_weather_history = history
            .iter()
            .any(|sample| sample.weather.dirty_rects > 0 || sample.weather.cpu_upload_ms > 0.0);

        if !history.is_empty() {
            let mut gaps = [("", 0.0f32); 5];
            for sample in history {
                let v = debug_overlay::stages(&sample.cpu);
                for (slot, i) in gaps.iter_mut().zip([11, 12, 13, 14, 15]) {
                    slot.0 = v[i].0;
                    slot.1 += v[i].1;
                }
            }
            gaps.sort_by(|a, b| b.1.total_cmp(&a.1));
            let n = history.len() as f32;
            ui.label(format!(
                "Outside named stages: {} {:.1}  {} {:.1}  {} {:.1}",
                gaps[0].0, gaps[0].1 / n, gaps[1].0, gaps[1].1 / n, gaps[2].0, gaps[2].1 / n
            ));
        }
        let frame_ms = perf_history_series(history, |sample| sample.cpu.total_ms);
        let render_call_ms = perf_history_series(history, |sample| sample.cpu.render_ms);
        let gpu_pass_ms = perf_history_series(history, |sample| sample.render.gpu_pass_total_ms);
        let gpu_cloud_ms =
            perf_history_series(history, |sample| sample.render.gpu_cloud_raymarch_ms);
        let gpu_terrain_ms = perf_history_series(history, |sample| sample.render.gpu_terrain_ms);
        let upload_ms = perf_history_series(history, |sample| sample.render.stream_upload_ms);
        let weather_upload_ms = perf_history_series(history, |sample| sample.weather.cpu_upload_ms);
        let visible_chunks =
            perf_history_count_series(history, |sample| sample.counters.visible_chunks);
        let draw_calls =
            perf_history_count_series(history, |sample| sample.render.terrain_draw_calls);
        let terrain_tris_k = perf_history_series(history, |sample| {
            sample.counters.terrain_triangles as f32 / 1000.0
        });

        ui.horizontal_wrapped(|ui| {
            if !perf.adapter_summary.is_empty() {
                status_chip(
                    ui,
                    format!("GPU {}", perf.adapter_summary),
                    Color32::from_rgb(96, 164, 255),
                );
            }
            status_chip(
                ui,
                format!("{}x{}", perf.resolution[0], perf.resolution[1]),
                Color32::from_rgb(128, 204, 255),
            );
            status_chip(
                ui,
                format!("{} samples", perf.sample_count),
                Color32::from_rgb(133, 212, 148),
            );
            status_chip(
                ui,
                if has_gpu_timestamps {
                    "GPU timestamps ON"
                } else {
                    "GPU timestamps OFF"
                },
                if has_gpu_timestamps {
                    Color32::from_rgb(255, 206, 120)
                } else {
                    Color32::from_rgb(184, 127, 127)
                },
            );
        });
        ui.add_space(8.0);

        ui.horizontal_wrapped(|ui| {
            perf_metric_card(
                ui,
                "Average FPS",
                format!("{:.1}", perf.fps_avg),
                format!("{:.2} ms / frame", perf.frame_ms_avg),
                Color32::from_rgb(114, 205, 136),
            );
            perf_metric_card(
                ui,
                "1% Low",
                format!("{:.1} FPS", perf.fps_1p_low),
                format!("p99 {:.2} ms", perf.frame_ms_p99),
                Color32::from_rgb(255, 202, 108),
            );
            perf_metric_card(
                ui,
                "Frame Worst",
                format!("{:.2} ms", perf.frame_ms_max),
                format!("latest {:.2} ms", perf.cpu_latest.total_ms),
                Color32::from_rgb(255, 146, 120),
            );
            perf_metric_card(
                ui,
                if has_gpu_timestamps {
                    "GPU Passes"
                } else {
                    "Render Call"
                },
                if has_gpu_timestamps {
                    format!("{:.2} ms", perf.render_latest.gpu_pass_total_ms)
                } else {
                    format!("{:.2} ms", perf.cpu_latest.render_ms)
                },
                if has_gpu_timestamps {
                    format!("avg {:.2} ms", perf.render_avg.gpu_pass_total_ms)
                } else {
                    format!("avg {:.2} ms", perf.cpu_avg.render_ms)
                },
                Color32::from_rgb(104, 168, 255),
            );
            perf_metric_card(
                ui,
                "Cloud Raymarch",
                format!("{:.2} ms", perf.render_latest.gpu_cloud_raymarch_ms),
                format!("avg {:.2} ms", perf.render_avg.gpu_cloud_raymarch_ms),
                Color32::from_rgb(186, 140, 255),
            );
        });

        ui.add_space(10.0);
        draw_perf_graph(
            ui,
            "Frame Timeline",
            "Rolling history for total frame time, CPU render call time, and measured GPU pass time.",
            &[
                (
                    "Frame",
                    frame_ms.as_slice(),
                    Color32::from_rgb(114, 205, 136),
                ),
                (
                    "Render Call",
                    render_call_ms.as_slice(),
                    Color32::from_rgb(255, 202, 108),
                ),
                (
                    "GPU Passes",
                    gpu_pass_ms.as_slice(),
                    Color32::from_rgb(104, 168, 255),
                ),
            ],
            "ms",
            Some(16.67),
        );
        ui.add_space(8.0);

        if has_gpu_timestamps {
            draw_perf_graph(
                ui,
                "GPU Hot Passes",
                "Cloud raymarch is separated from terrain so you can see when the frame is cloud-bound.",
                &[
                    (
                        "GPU Total",
                        gpu_pass_ms.as_slice(),
                        Color32::from_rgb(96, 164, 255),
                    ),
                    (
                        "Cloud",
                        gpu_cloud_ms.as_slice(),
                        Color32::from_rgb(186, 140, 255),
                    ),
                    (
                        "Terrain",
                        gpu_terrain_ms.as_slice(),
                        Color32::from_rgb(120, 216, 160),
                    ),
                ],
                "ms",
                None,
            );
            ui.add_space(8.0);
        }

        draw_perf_graph(
            ui,
            "Scene Activity",
            "Visible chunk count, terrain draw calls, and terrain triangles in thousands.",
            &[
                (
                    "Chunks",
                    visible_chunks.as_slice(),
                    Color32::from_rgb(114, 205, 136),
                ),
                (
                    "Draws",
                    draw_calls.as_slice(),
                    Color32::from_rgb(255, 202, 108),
                ),
                (
                    "Triangles (k)",
                    terrain_tris_k.as_slice(),
                    Color32::from_rgb(104, 168, 255),
                ),
            ],
            "",
            None,
        );

        egui::CollapsingHeader::new("Frame Timing Breakdown")
            .default_open(true)
            .show(ui, |ui| {
                ui.columns(2, |columns| {
                    columns[0].label(RichText::new("CPU Stages").strong());
                    egui::Grid::new("perf_cpu_grid")
                        .num_columns(3)
                        .spacing(egui::vec2(12.0, 6.0))
                        .striped(true)
                        .show(&mut columns[0], |ui| {
                            perf_table_header(ui);
                            perf_table_row(
                                ui,
                                "UI",
                                format!("{:.2} ms", perf.cpu_avg.ui_ms),
                                format!("{:.2} ms", perf.cpu_latest.ui_ms),
                            );
                            perf_table_row(
                                ui,
                                "Gameplay",
                                format!("{:.2} ms", perf.cpu_avg.gameplay_ms),
                                format!("{:.2} ms", perf.cpu_latest.gameplay_ms),
                            );
                            perf_table_row(
                                ui,
                                "World Snapshot",
                                format!("{:.2} ms", perf.cpu_avg.snapshot_ms),
                                format!("{:.2} ms", perf.cpu_latest.snapshot_ms),
                            );
                            perf_table_row(
                                ui,
                                "Streaming",
                                format!("{:.2} ms", perf.cpu_avg.streaming_ms),
                                format!("{:.2} ms", perf.cpu_latest.streaming_ms),
                            );
                            perf_table_row(
                                ui,
                                "Culling",
                                format!("{:.2} ms", perf.cpu_avg.culling_ms),
                                format!("{:.2} ms", perf.cpu_latest.culling_ms),
                            );
                            perf_table_row(
                                ui,
                                "Torches",
                                format!("{:.2} ms", perf.cpu_avg.torch_ms),
                                format!("{:.2} ms", perf.cpu_latest.torch_ms),
                            );
                            perf_table_row(
                                ui,
                                "Weather",
                                format!("{:.2} ms", perf.cpu_avg.weather_ms),
                                format!("{:.2} ms", perf.cpu_latest.weather_ms),
                            );
                            perf_table_row(
                                ui,
                                "Uniform Upload",
                                format!("{:.2} ms", perf.cpu_avg.uniform_ms),
                                format!("{:.2} ms", perf.cpu_latest.uniform_ms),
                            );
                            perf_table_row(
                                ui,
                                "Render Call",
                                format!("{:.2} ms", perf.cpu_avg.render_ms),
                                format!("{:.2} ms", perf.cpu_latest.render_ms),
                            );
                            perf_table_row(
                                ui,
                                "Frame Total",
                                format!("{:.2} ms", perf.cpu_avg.total_ms),
                                format!("{:.2} ms", perf.cpu_latest.total_ms),
                            );
                        });

                    columns[1].label(RichText::new("Render CPU Work").strong());
                    egui::Grid::new("perf_render_cpu_grid")
                        .num_columns(3)
                        .spacing(egui::vec2(12.0, 6.0))
                        .striped(true)
                        .show(&mut columns[1], |ui| {
                            perf_table_header(ui);
                            perf_table_row(
                                ui,
                                "Surface Acquire",
                                format!("{:.2} ms", perf.render_avg.surface_acquire_ms),
                                format!("{:.2} ms", perf.render_latest.surface_acquire_ms),
                            );
                            perf_table_row(
                                ui,
                                "Stream Uploads",
                                format!("{:.2} ms", perf.render_avg.stream_upload_ms),
                                format!("{:.2} ms", perf.render_latest.stream_upload_ms),
                            );
                            perf_table_row(
                                ui,
                                "Shadow Encode",
                                format!("{:.2} ms", perf.render_avg.shadow_encode_ms),
                                format!("{:.2} ms", perf.render_latest.shadow_encode_ms),
                            );
                            perf_table_row(
                                ui,
                                "Terrain Encode",
                                format!("{:.2} ms", perf.render_avg.terrain_encode_ms),
                                format!("{:.2} ms", perf.render_latest.terrain_encode_ms),
                            );
                            perf_table_row(
                                ui,
                                "Cloud Encode",
                                format!("{:.2} ms", perf.render_avg.cloud_encode_ms),
                                format!("{:.2} ms", perf.render_latest.cloud_encode_ms),
                            );
                            perf_table_row(
                                ui,
                                "UI Encode",
                                format!("{:.2} ms", perf.render_avg.ui_encode_ms),
                                format!("{:.2} ms", perf.render_latest.ui_encode_ms),
                            );
                            perf_table_row(
                                ui,
                                "Overlay Encode",
                                format!("{:.2} ms", perf.render_avg.overlay_encode_ms),
                                format!("{:.2} ms", perf.render_latest.overlay_encode_ms),
                            );
                            perf_table_row(
                                ui,
                                "Submit",
                                format!("{:.2} ms", perf.render_avg.submit_ms),
                                format!("{:.2} ms", perf.render_latest.submit_ms),
                            );
                            perf_table_row(
                                ui,
                                "Present",
                                format!("{:.2} ms", perf.render_avg.present_ms),
                                format!("{:.2} ms", perf.render_latest.present_ms),
                            );
                        });
                });
            });

        egui::CollapsingHeader::new("GPU Pass Breakdown")
            .default_open(has_gpu_timestamps)
            .show(ui, |ui| {
                if has_gpu_timestamps {
                    egui::Grid::new("perf_gpu_grid")
                        .num_columns(3)
                        .spacing(egui::vec2(12.0, 6.0))
                        .striped(true)
                        .show(ui, |ui| {
                            perf_table_header(ui);
                            perf_table_row(ui, "Total GPU Passes", format!("{:.2} ms", perf.render_avg.gpu_pass_total_ms), format!("{:.2} ms", perf.render_latest.gpu_pass_total_ms));
                            perf_table_row(ui, "Shadow", format!("{:.2} ms", perf.render_avg.gpu_shadow_ms), format!("{:.2} ms", perf.render_latest.gpu_shadow_ms));
                            if crate::render::shadow::cascade_radius_cull() {
                                let (chunks, batches) = crate::render::shadow::cascade_radius_culled_totals();
                                perf_table_row(ui, "Shadow far skip", format!("{chunks} chunks"), format!("{batches} batches"));
                            }
                            // Live A/B of the opt-in far shadow skip (startup default stays off).
                            let mut far_skip = crate::render::shadow::cascade_radius_cull();
                            if ui.checkbox(&mut far_skip, "Skip far shadow chunks").changed() {
                                crate::render::shadow::set_cascade_radius_cull(far_skip);
                            }
                            ui.label("");
                            ui.label("");
                            ui.end_row();
                            // Live A/B of the far hidden-chunk shadow skip; height
                            // ranges exist only when it was on at launch.
                            let (hidden_flag, mut hidden_skip) = crate::render::shadow::far_subsurface_cull_state();
                            if hidden_flag {
                                if ui.checkbox(&mut hidden_skip, "Skip hidden far shadow chunks").changed() {
                                    crate::render::shadow::set_far_subsurface_cull_live(Some(hidden_skip));
                                }
                                ui.label("");
                                ui.label("");
                                ui.end_row();
                            }
                            if crate::render::shadow::caster_distance_cap() {
                                let (limit, skipped, deferred) = crate::render::shadow::caster_cap_totals();
                                perf_table_row(ui, &format!("Shadow cap {limit} chunks"), format!("{skipped} chunks"), format!("{deferred} deferred"));
                            }
                            // Live A/B of the opt-in far caster cap (startup default stays off).
                            let mut caster_cap = crate::render::shadow::caster_distance_cap();
                            if ui.checkbox(&mut caster_cap, "Cap far shadow casters").changed() {
                                crate::render::shadow::set_caster_distance_cap(caster_cap);
                            }
                            ui.label("");
                            ui.label("");
                            ui.end_row();
                            perf_table_row(ui, "Terrain", format!("{:.2} ms", perf.render_avg.gpu_terrain_ms), format!("{:.2} ms", perf.render_latest.gpu_terrain_ms));
                            perf_table_row(ui, "Cloud Raymarch", format!("{:.2} ms", perf.render_avg.gpu_cloud_raymarch_ms), format!("{:.2} ms", perf.render_latest.gpu_cloud_raymarch_ms));
                            perf_table_row(ui, "Cloud Temporal", format!("{:.2} ms", perf.render_avg.gpu_cloud_temporal_ms), format!("{:.2} ms", perf.render_latest.gpu_cloud_temporal_ms));
                            perf_table_row(ui, "Sky", format!("{:.2} ms", perf.render_avg.gpu_sky_ms), format!("{:.2} ms", perf.render_latest.gpu_sky_ms));
                            perf_table_row(ui, "Cloud Composite", format!("{:.2} ms", perf.render_avg.gpu_cloud_composite_ms), format!("{:.2} ms", perf.render_latest.gpu_cloud_composite_ms));
                            perf_table_row(ui, "Outline", format!("{:.2} ms", perf.render_avg.gpu_outline_ms), format!("{:.2} ms", perf.render_latest.gpu_outline_ms));
                            perf_table_row(ui, "UI", format!("{:.2} ms", perf.render_avg.gpu_ui_ms), format!("{:.2} ms", perf.render_latest.gpu_ui_ms));
                        });
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        status_chip(
                            ui,
                            format!(
                                "shadow redraw {}",
                                if perf.render_latest.shadow_redraw {
                                    "yes"
                                } else {
                                    "cached"
                                }
                            ),
                            Color32::from_rgb(255, 202, 108),
                        );
                        status_chip(
                            ui,
                            format!("raymarch passes {}", perf.render_latest.cloud_raymarch_passes),
                            Color32::from_rgb(186, 140, 255),
                        );
                        status_chip(
                            ui,
                            format!("temporal passes {}", perf.render_latest.cloud_temporal_passes),
                            Color32::from_rgb(96, 164, 255),
                        );
                    });
                } else {
                    ui.label(
                        RichText::new(
                            "GPU timestamp queries are unavailable on the current backend, so this section only has CPU-side render timings.",
                        )
                        .small()
                        .color(Color32::from_rgb(170, 176, 188)),
                    );
                }
            });

        egui::CollapsingHeader::new("Scene and Streaming")
            .default_open(true)
            .show(ui, |ui| {
                ui.columns(2, |columns| {
                    columns[0].label(RichText::new("Scene Metrics").strong());
                    egui::Grid::new("perf_scene_grid")
                        .num_columns(2)
                        .spacing(egui::vec2(12.0, 6.0))
                        .striped(true)
                        .show(&mut columns[0], |ui| {
                            perf_value_row(
                                ui,
                                "Resolution",
                                format!("{} x {}", perf.resolution[0], perf.resolution[1]),
                            );
                            perf_value_row(
                                ui,
                                "View Distance",
                                format!("{} chunks", perf.render_settings.view_distance_chunks),
                            );
                            perf_value_row(
                                ui,
                                "LOD Start",
                                format!("{} chunks", perf.render_settings.lod_start_chunks),
                            );
                            perf_value_row(
                                ui,
                                "LOD Levels",
                                perf.render_settings.lod_levels.to_string(),
                            );
                            perf_value_row(
                                ui,
                                "Visible Chunks",
                                format_compact_count(perf.counters_latest.visible_chunks),
                            );
                            perf_value_row(
                                ui,
                                "GPU Meshes",
                                format_compact_count(perf.counters_latest.visible_meshes),
                            );
                            {
                                use crate::world::orbital::megastructures as mg;
                                let (rebuilt, builds) = mg::rebuild_totals();
                                perf_value_row(
                                    ui,
                                    "Megastructure Rebuilds",
                                    format!(
                                        "{} now / {:.1} per 600 frames",
                                        mg::rebuilds(),
                                        mg::rebuilds_per_600(rebuilt, builds)
                                    ),
                                );
                                perf_value_row(
                                    ui,
                                    "Megastructure Vertices",
                                    format_compact_count(mg::vertices_emitted()),
                                );
                            }
                            perf_value_row(
                                ui,
                                "Draw Calls",
                                format_compact_count(perf.counters_latest.draw_chunks),
                            );
                            perf_value_row(
                                ui,
                                "Terrain Triangles",
                                format_compact_count(perf.counters_latest.terrain_triangles),
                            );
                            perf_value_row(
                                ui,
                                "Nearby Torches",
                                format_compact_count(perf.counters_latest.nearby_torches),
                            );
                            perf_value_row(
                                ui,
                                "Outline Vertices",
                                format_compact_count(perf.render_latest.outline_vertices),
                            );
                            perf_value_row(
                                ui,
                                "UI Vertices",
                                format_compact_count(perf.render_latest.ui_vertices),
                            );
                        });

                    columns[1].label(RichText::new("Chunk Pipeline").strong());
                    egui::Grid::new("perf_chunk_grid")
                        .num_columns(2)
                        .spacing(egui::vec2(12.0, 6.0))
                        .striped(true)
                        .show(&mut columns[1], |ui| {
                            perf_value_row(
                                ui,
                                "Terrain Generated",
                                format_compact_count(perf.chunk_latest.terrain_generated),
                            );
                            perf_value_row(
                                ui,
                                "Terrain Scheduled",
                                format_compact_count(perf.chunk_latest.terrain_scheduled),
                            );
                            perf_value_row(
                                ui,
                                "Mesh Dispatched",
                                format_compact_count(perf.chunk_latest.mesh_dispatched),
                            );
                            perf_value_row(
                                ui,
                                "Meshes Uploaded",
                                format_compact_count(perf.chunk_latest.meshes_uploaded),
                            );
                            perf_value_row(
                                ui,
                                "Uploaded Vertices",
                                format_compact_count(perf.chunk_latest.uploaded_vertices),
                            );
                            perf_value_row(
                                ui,
                                "Uploaded Indices",
                                format_compact_count(perf.chunk_latest.uploaded_indices),
                            );
                            perf_value_row(
                                ui,
                                "Requested",
                                format_compact_count(perf.chunk_latest.requested),
                            );
                            perf_value_row(
                                ui,
                                "GPU Generating",
                                format_compact_count(perf.chunk_latest.generating),
                            );
                            perf_value_row(
                                ui,
                                "CPU Meshing",
                                format_compact_count(perf.chunk_latest.meshing),
                            );
                            perf_value_row(
                                ui,
                                "Ready Chunks",
                                format_compact_count(perf.chunk_latest.ready_chunks),
                            );
                            perf_value_row(
                                ui,
                                "Ready Meshes",
                                format_compact_count(perf.chunk_latest.ready_meshes),
                            );
                            perf_value_row(
                                ui,
                                "Mesh Time p50 / p95 / Max",
                                format!(
                                    "{:.2} / {:.2} / {:.2} ms",
                                    perf.chunk_latest.mesh_ms_p50,
                                    perf.chunk_latest.mesh_ms_p95,
                                    perf.chunk_latest.mesh_ms_max
                                ),
                            );
                            perf_value_row(
                                ui,
                                "Ground Cover Vertices",
                                format!(
                                    "{} ({})",
                                    format_compact_count(
                                        usize::try_from(crate::mesh::near_detail_vertices()).unwrap_or(usize::MAX)
                                    ),
                                    crate::mesh::ground_detail().label()
                                ),
                            );
                            perf_value_row(
                                ui,
                                "Turf Relief Vertices",
                                format!(
                                    "{} ({})",
                                    format_compact_count(
                                        usize::try_from(crate::mesh::turf_relief_vertices()).unwrap_or(usize::MAX)
                                    ),
                                    if crate::mesh::turf_relief_on() { "On" } else { "Off" }
                                ),
                            );
                            perf_value_row(
                                ui,
                                "Meshes Per Second",
                                format!("{:.1}", perf.chunk_latest.meshes_per_s),
                            );
                            perf_value_row(
                                ui,
                                "Last Catch-Up",
                                format!(
                                    "{:.0} ms / {} chunks / {} frames ({})",
                                    perf.chunk_latest.catch_up_ms,
                                    format_compact_count(
                                        usize::try_from(perf.chunk_latest.catch_up_chunks).unwrap_or(usize::MAX)
                                    ),
                                    perf.chunk_latest.catch_up_frames,
                                    if perf.chunk_latest.catch_up_active { "Running" } else { "Done" }
                                ),
                            );
                            {
                                let c = crate::render::catch_up_snapshot();
                                perf_value_row(
                                    ui,
                                    "Catch-Up Rate",
                                    format!(
                                        "{:.2} chunks/ms / first mesh {:.0} ms / view {}",
                                        crate::render::chunks_per_ms(&c),
                                        c.first_chunk_ms,
                                        c.view_distance
                                    ),
                                );
                            }
                            perf_value_row(
                                ui,
                                "Pending Schedule",
                                format_compact_count(perf.chunk_latest.pending_schedule),
                            );
                            perf_value_row(
                                ui,
                                "LOD Reuses",
                                format_compact_count(perf.chunk_latest.lod_cache_hits),
                            );
                            perf_value_row(
                                ui,
                                "CPU Voxel Cache",
                                format!(
                                    "{} / {}",
                                    format_compact_bytes(perf.chunk_latest.cpu_resident_bytes),
                                    format_compact_bytes(perf.chunk_latest.cpu_budget_bytes)
                                ),
                            );
                            perf_value_row(
                                ui,
                                "GPU Terrain Residency",
                                format!(
                                    "{} / {}",
                                    format_compact_bytes(perf.chunk_latest.gpu_resident_bytes),
                                    format_compact_bytes(perf.chunk_latest.gpu_budget_bytes)
                                ),
                            );
                            perf_value_row(
                                ui,
                                "Budget Deferred",
                                format_compact_count(perf.chunk_latest.budget_deferred),
                            );
                            perf_value_row(
                                ui,
                                "CPU / GPU Evictions",
                                format!(
                                    "{} / {}",
                                    perf.chunk_latest.cpu_evictions,
                                    perf.chunk_latest.gpu_evictions
                                ),
                            );
                            perf_value_row(
                                ui,
                                "Inactive LOD Cache",
                                format_compact_bytes(perf.chunk_latest.lod_cache_bytes),
                            );
                            perf_value_row(
                                ui,
                                "Generation Buffers",
                                format_compact_bytes(perf.chunk_latest.terrain_buffer_bytes),
                            );
                            perf_value_row(
                                ui,
                                "Terrain Uploads",
                                format!("{} · {} pending",
                                    format_compact_bytes(perf.chunk_latest.upload_staging_bytes),
                                    perf.chunk_latest.upload_staging_jobs),
                            );
                            perf_value_row(
                                ui,
                                "Mesh Workers + Results",
                                format!(
                                    "{} / {}",
                                    format_compact_bytes(perf.chunk_latest.queued_mesh_bytes),
                                    format_compact_bytes(
                                        crate::render::mesh_budget_mib() * 1024 * 1024
                                    )
                                ),
                            );
                        });
                });
            });

        egui::CollapsingHeader::new("Weather Uploads")
            .default_open(has_weather_history || perf.weather_latest.dirty_rects > 0)
            .show(ui, |ui| {
                draw_perf_graph(
                    ui,
                    "Weather and Upload Cost",
                    "CPU-side weather clipmap upload time and streaming upload encode time.",
                    &[
                        (
                            "Weather Upload",
                            weather_upload_ms.as_slice(),
                            Color32::from_rgb(96, 164, 255),
                        ),
                        (
                            "Stream Upload",
                            upload_ms.as_slice(),
                            Color32::from_rgb(255, 202, 108),
                        ),
                    ],
                    "ms",
                    None,
                );
                ui.add_space(8.0);
                egui::Grid::new("perf_weather_grid")
                    .num_columns(2)
                    .spacing(egui::vec2(12.0, 6.0))
                    .striped(true)
                    .show(ui, |ui| {
                        perf_value_row(
                            ui,
                            "Clipmap Batches",
                            format_compact_count(perf.weather_latest.clipmap_batches),
                        );
                        perf_value_row(
                            ui,
                            "Dirty Rects",
                            format_compact_count(perf.weather_latest.dirty_rects),
                        );
                        perf_value_row(
                            ui,
                            "Uploaded Bytes",
                            format_compact_bytes(perf.weather_latest.uploaded_bytes),
                        );
                        perf_value_row(
                            ui,
                            "CPU Upload",
                            format!("{:.2} ms", perf.weather_latest.cpu_upload_ms),
                        );
                    });
            });
    }

    fn build_debug_performance_panel(&mut self, mode: UiMode, perf: &PerfSnapshot) {
        let launcher_y = if matches!(mode, UiMode::Paused) {
            50.0
        } else {
            14.0
        };

        if matches!(mode, UiMode::Paused) {
            egui::Area::new(egui::Id::new("debug_perf_launcher"))
                .anchor(Align2::RIGHT_TOP, [-14.0, launcher_y])
                .show(&self.ctx, |ui| {
                    egui::Frame::new()
                        .fill(Color32::from_rgba_premultiplied(18, 22, 30, 232))
                        .stroke(egui::Stroke::new(
                            1.0,
                            if self.show_perf_details {
                                Color32::from_rgb(96, 164, 255)
                            } else {
                                Color32::from_rgba_premultiplied(255, 255, 255, 28)
                            },
                        ))
                        .corner_radius(egui::CornerRadius::same(0))
                        .inner_margin(egui::Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            let button = ui.selectable_label(
                                self.show_perf_details,
                                RichText::new("Performance").strong(),
                            );
                            if button.clicked() {
                                self.show_perf_details = !self.show_perf_details;
                            }
                        });
                });
        }

        if self.show_perf_details {
            let content_rect = self.ctx.content_rect();
            let default_pos = egui::pos2(
                (content_rect.right() - 472.0).max(content_rect.left() + 12.0),
                (content_rect.top() + launcher_y + 36.0)
                    .max(debug_overlay::right_bottom(&self.ctx).map_or(0.0, |bottom| bottom + 8.0)),
            );
            let default_height = (content_rect.height() * 0.72).clamp(360.0, 760.0);

            let panel_id = egui::Id::new("debug_performance_panel");
            let mut window = egui::Window::new("Performance");
            if let (Some(bottom), Some(last)) =
                (debug_overlay::right_bottom(&self.ctx), self.ctx.memory(|m| m.area_rect(panel_id)))
            {
                if last.top() < bottom + 8.0 && last.right() > content_rect.right() - 300.0 {
                    window = window.current_pos(egui::pos2(last.left(), bottom + 8.0));
                }
            }
            window
                .id(panel_id)
                .default_pos(default_pos)
                .default_size([460.0, default_height])
                .min_size([360.0, 260.0])
                .resizable(true)
                .movable(true)
                .collapsible(true)
                .vscroll(true)
                .open(&mut self.show_perf_details)
                .show(&self.ctx, |ui| {
                    Self::build_performance_ui(ui, perf);
                });
        }
    }

    pub fn build_ui(
        &mut self,
        mode: UiMode,
        selected_world: &mut WorldType,
        selected_voxel_scale: &mut VoxelScalePreset,
        selected_seed: &mut u32,
        fps: u32,
        frame_dt: f32,
        player: &mut Player,
        time_state: &mut TimeUiState,
        physics_state: &mut PhysicsUiState,
        render_state: &mut RenderUiState,
        perf: &PerfSnapshot,
        creative_state: &mut CreativeState,
        using_tool: Option<ToolUseAction>,
        mut world: Option<&mut crate::world::World>,
    ) -> UiAction {
        if matches!(mode, UiMode::Loading) {
            self.drag_source = None;
            self.drag_target_slot = None;
            return UiAction::None;
        }
        // Slot numbers count placements at the selected hand build size, not world cells.
        let place_cells = match (&world, creative_state.tool) {
            (Some(w), ToolKind::Hand) => (creative_state.hand_side(w.voxel_scale) as u32).pow(3),
            _ => 1,
        };
        inventory::set_place_cells(&self.ctx, place_cells);
        crate::fire_style::draw(&self.ctx, world.as_deref_mut());
        held_art::sync_tools(&self.adventure.tool_bank);
        let mut action = UiAction::None;
        // Opt-in screenshots exercise the real screens without opening a save.
        if matches!(mode, UiMode::Playing)
            && let Some(page) = grimoire::review_page() {
                creative_state.show_palette = true;
                self.ctx.data_mut(|d| d.insert_temp(egui::Id::new("inventory_page"), page));
            }
        if !creative_state.any_ui_open()
            || self
                .ctx
                .input(|i| !i.focused || i.key_pressed(egui::Key::Escape))
        {
            self.drag_source = None;
            self.drag_target_slot = None;
        }
        if matches!(mode, UiMode::Playing)
            && let Some(error) = &self.region_error {
                front_end::storage_notice(&self.ctx, error);
            }
        let time_label = format_clock(time_state.time_of_day);
        let move_speed_mps = player.vel.xz().length() * selected_voxel_scale.meters();
        player.selected_block = creative_state.selected_block();
        self.held_tool_pose
            .update(creative_state.tool, using_tool, move_speed_mps, frame_dt);

        let friends_visible = (matches!(mode, UiMode::WorldSelect) && self.home_page == front_end::HomePage::Online)
            || (matches!(mode, UiMode::Paused) && self.pause_page == front_end::PausePage::Online);
        if !friends_visible {
            self.coop.hidden();
        } else if self.coop.wants_clipboard() {
            let text = self.state.clipboard_text();
            self.coop.offer_clipboard(text);
        }
        if matches!(mode, UiMode::WorldSelect) {
            let ctx = self.ctx.clone();
            return ctx.root_ui(|root| {
                front_end::home(root, self, selected_world, selected_voxel_scale, selected_seed, render_state)
            });
        }
        if matches!(mode, UiMode::Paused) {
            let action = front_end::pause(self, time_state, physics_state, render_state, world, player);
            if self.show_debug_performance_panel {
                self.build_debug_performance_panel(mode, perf);
            }
            return action;
        }
        if matches!(mode, UiMode::Playing) {
            let mut notice_expired = false;
            if let Some((text, left)) = self.quality_notice.as_mut() {
                *left -= frame_dt;
                if *left <= 0.0 {
                    notice_expired = true;
                } else {
                    let text = text.clone();
                    egui::Area::new(egui::Id::new("quality_notice"))
                        .anchor(Align2::RIGHT_BOTTOM, [-16.0, -16.0])
                        .interactable(false)
                        .show(&self.ctx, |ui| {
                            presentation::hud_frame(ui.ctx()).show(ui, |ui| {
                                ui.label(text);
                            });
                        });
                }
            }
            if notice_expired {
                self.quality_notice = None;
            }
            subtitles::draw(&self.ctx, frame_dt);
            if render_state.debug_view == RenderDebugView::Fertility && self.show_hud {
                let here = world.as_deref().and_then(|w| {
                    crate::fertility::fertility_at(w, player.pos.floor().as_ivec3())
                });
                fertility_legend::draw(&self.ctx, here);
                if let Some(w) = world.as_deref() {
                    let summary = crate::world::farming::agronomy::summary(w, player.pos.floor().as_ivec3(), 16);
                    crop_panel::draw_summary(&self.ctx, &summary);
                }
            }
            // Below the F3 readout when it is open, else flush with the corner.
            let minimap_top = if self.show_debug_performance_panel {
                debug_overlay::right_bottom(&self.ctx).map_or(200.0, |bottom| bottom + 8.0)
            } else {
                12.0
            };
            map::pump(
                &self.ctx,
                player.pos,
                player.yaw,
                self.show_hud && !creative_state.any_ui_open(),
                minimap_top,
                self.adventure.quest.as_ref(),
                &self.orbital.receiver,
                physics_state.voxel_scale.meters(),
            );
            if self.show_hud {
                if !creative_state.any_ui_open() {
                    if let Some(prompt) = self.ctx.data(|d| d.get_temp::<Option<crate::vehicle::VehiclePrompt>>(egui::Id::new("vehicle_prompt"))).flatten() {
                        egui::Area::new(egui::Id::new("vehicle_prompt"))
                            .anchor(Align2::CENTER_CENTER, [0.0, 56.0])
                            .interactable(false)
                            .show(&self.ctx, |ui| {
                                presentation::hud_frame(ui.ctx()).show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 8.0;
                                        ui.label(RichText::new(&prompt.title).size(12.5).strong().color(presentation::AMBER));
                                        ui.label(RichText::new(&prompt.action).size(12.0).color(presentation::PAPER));
                                    });
                                });
                            });
                    }
                    if let Some(vhud) = self.ctx.data(|d| d.get_temp::<Option<crate::vehicle::VehicleHudStatus>>(egui::Id::new("vehicle_hud"))).flatten() {
                        egui::Area::new(egui::Id::new("vehicle_hud"))
                            .anchor(Align2::CENTER_BOTTOM, [0.0, -76.0])
                            .interactable(false)
                            .show(&self.ctx, |ui| {
                                presentation::hud_frame(ui.ctx()).show(ui, |ui| {
                                    ui.vertical_centered(|ui| {
                                        ui.spacing_mut().item_spacing.y = 3.0;
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 10.0;
                                            ui.label(RichText::new(vhud.vehicle).size(13.0).strong().color(presentation::AMBER));
                                            ui.label(RichText::new(vhud.seat).size(11.5).color(presentation::MUTED));
                                            ui.monospace(RichText::new(format!("{:.0} km/h", vhud.speed_kmh)).size(12.0).color(presentation::JADE));
                                            if let Some(dashes) = vhud.dash_charges {
                                                ui.label(RichText::new(format!("Dashes: {}", dashes.floor() as u32)).size(11.5).color(Color32::from_rgb(110, 224, 255)));
                                            }
                                            ui.add(
                                                egui::ProgressBar::new(vhud.boost_01)
                                                    .desired_width(68.0)
                                                    .desired_height(6.0)
                                                    .fill(Color32::from_rgb(80, 195, 255)),
                                            );
                                        });
                                        ui.label(RichText::new(&vhud.controls).size(11.0).color(presentation::MUTED));
                                    });
                                });
                            });
                    }
                    if let Some(hint) = self.manyfold_hint {
                        let text = if hint == "Toss weight" { format!("[{}] {hint}", crate::keybinds::rebound_label("F")) } else { hint.into() };
                        egui::Area::new(egui::Id::new("manyfold_focus")).anchor(Align2::CENTER_CENTER, [0.0, 48.0])
                            .interactable(false).show(&self.ctx, |ui| { presentation::hud_frame(ui.ctx()).show(ui, |ui| { ui.label(text); }); });
                    }
                }
                let mut status_rect = None;
                if self.show_debug_performance_panel {
                    status_rect = Some(debug_overlay::draw(
                        &self.ctx,
                        &debug_overlay::Readout {
                            fps,
                            perf,
                            pos: player.pos,
                            yaw: player.yaw,
                            scale_label: physics_state.voxel_scale.label(),
                            biome: self.biome_label,
                            danger: self.danger,
                            elevation_m: self.elevation_m,
                            time_label: &time_label,
                            environment_lag: self.environment_lag,
                            cave_culled: crate::render::occlusion::last_culled(),
                            cursor: creative_state.cursor_summary(),
                            pending_cells: creative_state.pending_cells(),
                            machine: self.target_machine.as_ref().map(crate::dev_panel::machine::lines).unwrap_or_default(),
                        },
                    ));
                }
                let eye = (player.pos * physics_state.voxel_scale.meters()).to_array();
                self.event_log.observe(self.expedition.as_ref(), &time_label, eye);
                front_end::journey_hud(&self.ctx,
                    self.expedition.as_ref().filter(|_| !creative_state.any_ui_open()), status_rect, eye);
                if let Some((title, _line, since)) = self.sky_notice {
                    let age = self.ctx.input(|i| i.time) - since;
                    if age < 7.0 {
                        let fade = ((age / 0.8).min(1.0) * ((7.0 - age) / 1.2).min(1.0))
                            .clamp(0.0, 1.0) as f32;
                        let slot = hud_layout::place(&self.ctx, "title_card");
                        egui::Area::new(egui::Id::new("sky_notice"))
                            .anchor(slot.align, slot.offset)
                            .interactable(false)
                            .show(&self.ctx, |ui| {
                                ui.set_opacity(fade);
                                presentation::hud_frame(ui.ctx()).show(ui, |ui| {
                                    ui.vertical_centered(|ui| {
                                        ui.label(
                                            RichText::new(title)
                                                .size(15.0)
                                                .strong()
                                                .color(presentation::AMBER),
                                        );
                                    });
                                });
                            });
                    } else {
                        self.sky_notice = None;
                    }
                }
                if let Some(left) = self
                    .world_rules
                    .border_distance(player.pos * physics_state.voxel_scale.meters())
                    .filter(|d| *d < BORDER_NOTICE_M)
                {
                    let slot = hud_layout::place(&self.ctx, "world_border");
                    let shown = egui::Area::new(egui::Id::new("world_border"))
                        .anchor(slot.align, slot.offset)
                        .interactable(false)
                        .show(&self.ctx, |ui| {
                            ui.label(
                                RichText::new(format!("World Border · {:.0} m", left.max(0.0)))
                                    .size(13.0)
                                    .color(presentation::AMBER),
                            );
                        });
                    hud_layout::claim(&self.ctx, "world_border", shown.response.rect);
                }
                if (creative_state.tool == ToolKind::BuildersWand
                    || self.ctx.input(|i| i.modifiers.alt || (i.modifiers.ctrl && self.tool_feedback.surface_mode.is_some())))
                    && !creative_state.any_ui_open() && !self.show_debug_performance_panel
                    && (creative_state.tool != ToolKind::Hand || self.adventure.wand == 0) {
                    let top = hud_layout::place(&self.ctx, "tool_hud").offset.y;
                    tool_hud::draw(&self.ctx, creative_state, &self.tool_feedback, top);
                }
                if !creative_state.any_ui_open() {
                    if let Some(enemy) = self
                        .adventure
                        .enemy_focus
                        .filter(|_| self.adventure.boss.is_none())
                    {
                        let slot = hud_layout::place(&self.ctx, "enemy_focus");
                        let shown = egui::Area::new(egui::Id::new("enemy_focus"))
                            .anchor(slot.align, slot.offset)
                            .interactable(false)
                            .show(&self.ctx, |ui| {
                                presentation::hud_frame(ui.ctx()).show(ui, |ui| {
                                    // A focused creature is a compact inspection,
                                    // not a second boss banner. Bound the actual
                                    // width: min/max alone let the row expand.
                                    ui.set_width(210.0_f32.min((ui.ctx().content_rect().width() - 32.0).max(80.0)));
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 2.0;
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(enemy.name)
                                                    .size(12.5)
                                                    .strong()
                                                    .color(presentation::PAPER),
                                            );
                                            if enemy.frozen {
                                                ui.label(
                                                    RichText::new("Frozen")
                                                        .size(11.0)
                                                        .strong()
                                                        .color(Color32::from_rgb(120, 214, 248)),
                                                );
                                            }
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    ui.monospace(
                                                        RichText::new(format!(
                                                            "{:.0}/{:.0}",
                                                            enemy.health.max(0.0),
                                                            enemy.maximum
                                                        ))
                                                        .size(11.0)
                                                        .color(presentation::AMBER),
                                                    );
                                                },
                                            );
                                        });
                                        if let Some(cue) = enemy.combat_cue {
                                            use crate::world::adventure::CombatCue;
                                            let (label, color) = match cue {
                                                CombatCue::Rush => ("Rush · Step sideways", presentation::AMBER),
                                                CombatCue::Exposed => ("Exposed · +25% damage", presentation::JADE),
                                            };
                                            ui.colored_label(color, RichText::new(label).size(11.0));
                                        }
                                        if !enemy.affixes.is_empty() || enemy.status.any() || enemy.shield > 0.0 {
                                            ui.horizontal_wrapped(|ui| {
                                                ui.spacing_mut().item_spacing.x = 6.0;
                                                for affix in enemy.affixes.list() {
                                                    let c = affix.color();
                                                    ui.label(
                                                        RichText::new(affix.name().to_uppercase())
                                                            .size(11.0)
                                                            .strong()
                                                            .color(Color32::from_rgb(
                                                                (c[0] * 255.0) as u8,
                                                                (c[1] * 255.0) as u8,
                                                                (c[2] * 255.0) as u8,
                                                            )),
                                                    )
                                                    .on_hover_text(affix.blurb());
                                                }
                                                for (on, text, el) in [
                                                    (enemy.status.burn > 0.0, "BURNING", crate::world::adventure::status::Element::Fire),
                                                    (enemy.status.poison > 0.0, "POISONED", crate::world::adventure::status::Element::Toxic),
                                                    (enemy.status.shock > 0.0, "SHOCKED", crate::world::adventure::status::Element::Shock),
                                                    (enemy.status.wet > 0.0, "WET", crate::world::adventure::status::Element::Wet),
                                                ] {
                                                    if on {
                                                        let c = el.color();
                                                        ui.label(
                                                            RichText::new(text).size(11.0).color(Color32::from_rgb(
                                                                (c[0] * 255.0) as u8,
                                                                (c[1] * 255.0) as u8,
                                                                (c[2] * 255.0) as u8,
                                                            )),
                                                        );
                                                    }
                                                }
                                                if enemy.shield > 0.0 {
                                                    ui.label(
                                                        RichText::new(format!("Ward {:.0}", enemy.shield))
                                                            .size(11.0)
                                                            .color(Color32::from_rgb(204, 140, 255)),
                                                    );
                                                }
                                            });
                                        }
                                        let ratio =
                                            (enemy.health / enemy.maximum.max(1.0)).clamp(0.0, 1.0);
                                        let (bar_r, _) = ui.allocate_exact_size(
                                            egui::vec2(ui.available_width().max(1.0), 5.0),
                                            egui::Sense::hover(),
                                        );
                                        let p = ui.painter();
                                        p.rect_filled(bar_r, 0, Color32::from_rgb(28, 16, 18));
                                        let mut fill = bar_r;
                                        fill.set_width(bar_r.width() * ratio);
                                        p.rect_filled(
                                            fill,
                                            0,
                                            if enemy.frozen {
                                                Color32::from_rgb(92, 188, 224)
                                            } else {
                                                presentation::DANGER
                                            },
                                        );
                                        p.rect_stroke(
                                            bar_r,
                                            0,
                                            egui::Stroke::new(1.0, presentation::EDGE),
                                            egui::StrokeKind::Inside,
                                        );
                                    });
                                });
                            });
                        hud_layout::claim(&self.ctx, "enemy_focus", shown.response.rect);
                    } else if let Some(plan) = self.target_wire_plan {
                        look_at::wire(&self.ctx, plan.grid, Some(plan));
                    } else if let Some(wire) = self.target_wire {
                        look_at::wire(&self.ctx, wire, None);
                    } else if let Some(block) =
                        self.target_block.filter(|block| *block != BlockId::Air)
                    {
                        let hint = self
                            .expedition
                            .as_ref()
                            .map(|e| crate::world::expedition::hint(block, e.tool_tier))
                            .unwrap_or("");
                        look_at::draw(
                            &self.ctx,
                            &look_at::LookAt {
                                block,
                                temperature_c: self.target_cell_temp_c,
                                ambient_c: self.target_ambient_c,
                                harvest: self.target_harvest,
                                volume_ul: self.target_volume_ul,
                                water: self.target_water,
                                bucket_ul: self.survival.hotbar[creative_state.selected_slot].and_then(|s| match s.item {
                                    crate::world::inventory::Item::Bucket(ul) => Some(ul), _ => None,
                                }),
                                environment: self.target_environment,
                                distance_m: self.tool_feedback.distance_m,
                                trend_c_per_min: crate::comfort::look_at_temperature_trend()
                                    .then(|| self.temperature_trend.slope_c_per_min(1.0 / 120.0))
                                    .flatten(),
                                hint,
                                machine: self
                                    .target_machine
                                    .as_ref()
                                    .filter(|m| m.node.kind.block() == block),
                                // No discovery record exists yet; every target counts as known.
                                known: true,
                                chisel_shape: self.target_chisel_shape,
                                crop: self.target_crop.as_ref(),
                            },
                        );
                    }
                }
            }
            if !creative_state.show_palette && creative_state.block_page.is_none()
                && (self.show_hud || creative_state.any_ui_open()) {
                let show_offhand = creative_state.tool == ToolKind::Hand && !creative_state.show_panel;
                let offhand_span = if show_offhand {
                    hotbar_slot_size(self.hotbar_scale.clamp(0.7, 1.6), self.ctx.content_rect().width() - 32.0, true) + 8.0
                } else { 0.0 };
                let direction = if self.offhand_right { 1.0 } else { -1.0 };
                let hotbar = egui::Area::new(egui::Id::new("hotbar_overlay"))
                    .anchor(Align2::CENTER_BOTTOM, [direction * offhand_span * 0.5, -13.0])
                    .interactable(creative_state.show_panel || creative_state.show_palette)
                    .show(&self.ctx, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = grimoire::GAP;
                            draw_hotbar_row(ui, creative_state, player, Some(&self.survival),
                                &mut self.drag_source, &mut self.drag_target_slot)
                        }).inner
                    });
                let main_hotbar_rect = hotbar.inner;
                if self.show_hud && !creative_state.any_ui_open() {
                    tool_hud::traversal(&self.ctx, player, physics_state.voxel_scale.meters());
                    let held_food =
                        self.survival.hotbar[creative_state.selected_slot].and_then(|stack| {
                            match stack.item {
                                crate::world::inventory::Item::Food(food) => Some(food),
                                _ => None,
                            }
                        });
                    let hotbar_rect = if creative_state.locked() {
                        progression_hud::xp_bar(&self.ctx, main_hotbar_rect)
                    } else {
                        main_hotbar_rect
                    };
                    lift_panel::draw(&self.ctx, &self.lift, &mut action);
                    let vitals = adventure::hud(
                        &self.ctx,
                        &self.adventure,
                        hotbar_rect,
                        player.yaw,
                        self.survival.eat_timer,
                        self.survival.armor_points(),
                        held_food,
                        self.ctx.egui_wants_pointer_input(),
                        !creative_state.locked(),
                    );
                    if creative_state.locked() { mortality::breath(&self.ctx, vitals, player.breath()); }
                    if creative_state.locked() { mortality::depth(&self.ctx, vitals, &player.deep_water); }
                    if creative_state.locked() && self.adventure.discoveries & (1 << 8) != 0 {
                        mortality::levitation(&self.ctx, main_hotbar_rect, player.levitation_seconds);
                    }
                    let use_survival = creative_state.tool == ToolKind::Hand
                        && !creative_state.show_panel;
                    // Item identity appears on selection, then clears the view.
                    let label: String = if use_survival {
                        self.survival.hotbar[creative_state.selected_slot]
                            .map_or_else(String::new, |s| s.item.name().to_owned())
                    } else if creative_state.tool == ToolKind::Hand {
                        creative_state.selected_block().display_name().to_owned()
                    } else {
                        creative_state.tool.label().to_owned()
                    };
                    let id = egui::Id::new("selected_item_notice");
                    let now = self.ctx.input(|i| i.time);
                    let mut notice = self
                        .ctx
                        .data_mut(|d| d.get_temp::<(String, f64)>(id))
                        .unwrap_or_else(|| (label.clone(), now));
                    if notice.0 != label {
                        notice = (label.clone(), now);
                    }
                    self.ctx.data_mut(|d| d.insert_temp(id, notice.clone()));
                    if !label.is_empty() && now - notice.1 < 1.5 {
                        let p = self
                            .ctx
                            .layer_painter(egui::LayerId::new(egui::Order::Foreground, id));
                        let pos =
                            egui::pos2(self.ctx.content_rect().center().x, vitals.top() - 6.0);
                        p.text(
                            pos + egui::vec2(1.0, 1.0),
                            Align2::CENTER_BOTTOM,
                            &label,
                            egui::FontId::proportional(10.0),
                            presentation::INK,
                        );
                        p.text(
                            pos,
                            Align2::CENTER_BOTTOM,
                            &label,
                            egui::FontId::proportional(10.0),
                            presentation::PAPER,
                        );
                    }

                    // Pickup feed, bottom right above the subtitles; a badge beside
                    // the hotbar read as a tenth slot.
                    pickup_feed::draw(&self.ctx, self.survival.pickup_notice.as_ref().filter(|p| {
                        inventory::unlocks::pickup_toast_open(&self.ctx, p.item, &self.adventure, creative_state.locked())
                    }));
                }
            }
        }
        match mode {
            UiMode::Playing => {
                if creative_state.show_panel {
                    egui::Window::new("Tool settings")
                        .id(egui::Id::new("compact_tools_v2"))
                        .default_pos([18.0, 18.0])
                        .default_size([350.0, 320.0])
                        .min_size([280.0, 260.0])
                        .resizable(true)
                        .movable(true)
                        .vscroll(true)
                        .max_height((self.ctx.content_rect().height() - 48.0).max(180.0))
                        .show(&self.ctx, |ui| {
                            creative_tools_ui_plain(
                                ui,
                                creative_state,
                                player,
                            );
                        });
                }

                if creative_state.show_wand_atelier {
                    wand_atelier::draw(&self.ctx, &mut creative_state.show_wand_atelier);
                }
                let workshop = self.factory.workshop.is_some() || self.factory.count > 0;
                if let Some(page) = map::panel(&self.ctx, &mut creative_state.show_world_map, workshop) {
                    creative_state.close_panels();
                    creative_state.show_palette = true;
                    self.ctx.data_mut(|d| d.insert_temp(egui::Id::new("inventory_page"), page));
                }
                if creative_state.show_material_editor {
                    crate::material_studio::draw(
                        &self.ctx,
                        &mut creative_state.show_material_editor,
                        time_state,
                        &mut action,
                    );
                }
                // VOXEL_REVIEW_PANEL=<page>: open the inventory window on that
                // page once, for captures (7 Production, 3 Machines, 6 Recipes).
                // Applied once, so the panel can still be closed normally.
                static REVIEW_PANEL: std::sync::Once = std::sync::Once::new();
                REVIEW_PANEL.call_once(|| {
                    if let Some(page) = std::env::var("VOXEL_REVIEW_PANEL")
                        .ok()
                        .and_then(|v| v.parse::<u32>().ok())
                    {
                        creative_state.show_palette = true;
                        self.ctx
                            .data_mut(|d| d.insert_temp(egui::Id::new("inventory_page"), page));
                    }
                });
                if creative_state.show_palette {
                    inventory::draw(
                        &self.ctx,
                        creative_state,
                        player,
                        &mut self.survival,
                        &mut self.drag_source,
                        &mut self.drag_target_slot,
                        &mut self.hovered_palette_block,
                        self.expedition.as_ref(),
                        &self.factory,
                        &self.adventure,
                        &self.orbital,
                        &mut action,
                    );
                    semiconductor::window(&self.ctx, &self.factory, &mut action);
                    chip_editor::window(&self.ctx, &self.factory, &mut action);
                } else {
                    self.hovered_palette_block = None;
                    if matches!(self.drag_source, Some(DragSource::Palette(_))) {
                        self.drag_source = None;
                    }
                }

                if creative_state.show_quick_select {
                    quick_tool_ui_plain(
                        &self.ctx,
                        creative_state,
                        &mut self.hovered_quick_tool,
                        &mut self.hovered_quick_brush_shape,
                        &mut self.hovered_quick_area_shape,
                    );
                } else {
                    self.hovered_quick_tool = None;
                    self.hovered_quick_brush_shape = None;
                    self.hovered_quick_area_shape = None;
                }

                if self.drag_source.is_some()
                    && self
                        .ctx
                        .input(|i| i.pointer.button_released(egui::PointerButton::Primary))
                {
                    if let (Some(source), Some(target)) =
                        (self.drag_source.take(), self.drag_target_slot)
                    {
                        match source {
                            DragSource::Palette(block) => {
                                creative_state.assign_hotbar_slot(target, block);
                                creative_state.tool = ToolKind::Hand;
                                creative_state.show_panel = false;
                                let item = crate::world::inventory::Item::Block(block);
                                action = UiAction::SelectCreativeItem(item, self.survival.stack_limit(item), target);
                            }
                            DragSource::Hotbar(from) => {
                                if creative_state.tool == ToolKind::Hand && !creative_state.show_panel {
                                    self.survival.swap_slot_with_hotbar(crate::world::inventory::SlotAddr::Hotbar(from), target);
                                } else {
                                    creative_state.swap_hotbar_slots(from, target);
                                }
                            }
                        }
                        player.selected_block = creative_state.selected_block();
                    }
                    self.drag_target_slot = None;
                }

                if self.show_hud && !creative_state.any_ui_open() {
                    egui::Area::new(egui::Id::new("crosshair_area"))
                        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                        .interactable(false)
                        .show(&self.ctx, |ui| {
                            let (rect, _resp) = ui
                                .allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::hover());
                            let center = rect.center();
                            let painter = ui.painter();

                            // A firmer dark rim: at 1.5 pt over a 120-alpha shadow the
                            // cross vanished on pale stone and overcast sky.
                            let shadow = egui::Stroke::new(
                                4.0,
                                Color32::from_rgba_premultiplied(0, 0, 0, 170),
                            );
                            painter.line_segment(
                                [center - egui::vec2(8.0, 0.0), center + egui::vec2(8.0, 0.0)],
                                shadow,
                            );
                            painter.line_segment(
                                [center - egui::vec2(0.0, 8.0), center + egui::vec2(0.0, 8.0)],
                                shadow,
                            );

                            let stroke = egui::Stroke::new(2.0, self.tool_feedback.color());
                            painter.line_segment(
                                [center - egui::vec2(7.0, 0.0), center + egui::vec2(7.0, 0.0)],
                                stroke,
                            );
                            painter.line_segment(
                                [center - egui::vec2(0.0, 7.0), center + egui::vec2(0.0, 7.0)],
                                stroke,
                            );
                            tool_hud::hit_marker(ui, center, self.adventure.melee_landed);
                            tool_hud::movement_marks(ui, center, &player.movement);
                        });
                    tool_hud::draw_break_progress(&self.ctx, &self.tool_feedback);
                    // The Blender rig owns hands. Only creative tool geometry
                    // may use this overlay when no wand is equipped.
                    let rig_owns_hand = self.adventure.wand > 0;
                    if !rig_owns_hand {
                        draw_held_tool_overlay(
                            &self.ctx,
                            &self.held_tool_pose,
                            creative_state.tool,
                        );
                    }
                    // The held weapon is drawn by the 3D viewmodel in every mode
                    // (`held_item`); the flat corner copy that used to sit here
                    // duplicated it bottom right.
                    // Last, so every element has claimed its rect this pass.
                    hud_layout::editor(&self.ctx);
                }
            }
            UiMode::Paused | UiMode::WorldSelect | UiMode::Loading => {}
        }
        if matches!(mode, UiMode::Playing) {
            mortality::mark_death(&self.ctx, self.adventure.death.is_some(), player.pos);
            if let Some(death) = &self.adventure.death {
                let death_action = mortality::death_screen(&self.ctx, death, self.world_rules.keep_inventory, self.adventure.respawn_point.is_some(),
                    self.world_rules.systems.enabled("death_grave"));
                if !matches!(death_action, UiAction::None) { action = death_action; }
            }
        }
        grimoire::state_sheet(&self.ctx);
        wands::review_spell_card(&self.ctx, &self.adventure);

        if self.show_debug_performance_panel {
            self.build_debug_performance_panel(mode, perf);
        }

        if crate::torch_review::mode() == "drag" {
            crate::torch_review::check_drag(creative_state, self.drag_source.is_some());
        }
        if let Some(block) = self.drag_source.map(|source| match source {
            DragSource::Palette(block) => block,
            DragSource::Hotbar(slot) => creative_state.hotbar()[slot],
        })
            && let Some(pointer_pos) = self.ctx.input(|i| i.pointer.interact_pos()) {
                let painter = self.ctx.layer_painter(egui::LayerId::new(
                    egui::Order::Tooltip,
                    egui::Id::new("material_drag_preview"),
                ));
                let rect = egui::Rect::from_center_size(
                    pointer_pos + egui::vec2(14.0, 14.0),
                    egui::vec2(32.0, 32.0),
                );
                draw_voxel_icon(&painter, rect, block);
            }

        let study = recipe_book::take_study(&self.ctx);
        if matches!(action, UiAction::None) && let Some((lesson, materials, research)) = study {
            action = if materials { UiAction::study_materials(lesson, research) } else { UiAction::study(lesson) };
        }
        action
    }

    pub fn end_frame(
        &mut self,
        window: &Window,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target_view: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) {
        self.release_previous_textures();
        let full_output = self.ctx.end_pass();
        self.state
            .handle_platform_output(window, full_output.platform_output);

        let mut textures = full_output.textures_delta;
        typography::prepare_textures(&self.ctx, &mut textures);
        self.shapes = self
            .ctx
            .tessellate(full_output.shapes, self.ctx.pixels_per_point());

        let screen_descriptor = ScreenDescriptor {
            size_in_pixels: [width, height],
            pixels_per_point: self.ctx.pixels_per_point(),
        };

        for (id, images) in textures.set.drain() {
            for image in &images {
                self.renderer.update_texture(device, queue, id, image);
            }
        }

        let command_buffers =
            self.renderer
                .update_buffers(device, queue, encoder, &self.shapes, &screen_descriptor);

        {
            let rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                multiview_mask: None,
                label: Some("egui pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
            });

            let mut rpass = rpass.forget_lifetime();
            self.renderer
                .render(&mut rpass, &self.shapes, &screen_descriptor);
        }

        // The enclosing frame submits its encoder immediately after this UI
        // pass. An empty submit here flushes every queued upload separately,
        // adding another GPU submission to gameplay, menus and loading alike.
        // Keep real callback command buffers ordered before the frame as usual.
        if !command_buffers.is_empty() {
            queue.submit(command_buffers);
        }

        // The frame's draw commands can still reference these textures until
        // its owner submits the encoder. The next UI pass can release them.
        self.pending_texture_frees.extend(textures.free.drain());
    }

    pub fn end_frame_no_paint(&mut self, window: &Window) {
        self.release_previous_textures();
        let full_output = self.ctx.end_pass();
        let mut textures = full_output.textures_delta;
        typography::defer_textures(&self.ctx, &mut textures);
        self.state
            .handle_platform_output(window, full_output.platform_output);
        for id in textures.free.drain() {
            self.renderer.free_texture(&id);
        }
    }

    fn release_previous_textures(&mut self) {
        for id in self.pending_texture_frees.drain(..) {
            self.renderer.free_texture(&id);
        }
    }
}

#[cfg(test)]
mod interaction_tests;
