//! Shared world creation and pause-menu graphics controls.
use super::{
    PhysicsUiState, RenderUiState, TimeUiState, UiAction, cloud_controls_ui, format_clock,
};
use crate::render::{AtmosphereMode, RenderDebugView, RenderDistanceSettings};

/// Terrain presets in metres, with chunk floors. Chunks are 32 voxels, so a
/// metre-only preset collapsed to 4 chunks at 1 m voxels and put 4 m LOD cells
/// 96 m from the camera. "Fast" saves frame time on clouds and bounce lighting
/// instead of turning nearby trees into blocks.
struct TerrainPreset {
    name: &'static str,
    hint: &'static str,
    view_m: f32,
    full_detail_m: f32,
    min_view_chunks: i32,
    min_full_chunks: i32,
    lod_levels: u8,
    cloud_scale: u32,
    clouds: bool,
    render_scale: u32,
    indirect: bool,
    horizon_m: u32,
    ground_detail: crate::mesh::GroundDetail,
}

impl TerrainPreset {
    fn settings(&self, chunk_meters: f32) -> RenderDistanceSettings {
        let view = ((self.view_m / chunk_meters).round() as i32)
            .max(self.min_view_chunks)
            .clamp(4, 64);
        RenderDistanceSettings {
            view_distance_chunks: view,
            lod_start_chunks: ((self.full_detail_m / chunk_meters).round() as i32)
                .max(self.min_full_chunks)
                .clamp(2, view - 1),
            lod_levels: self.lod_levels,
        }
    }
}

/// Distances measured 2026-11-16 (hills seed 74, orbit): GPU terrain memory
/// grows with the square of the radius (about 0.85 MiB per resident chunk),
/// and on an integrated GPU pixels cost far more than distance, so the cheap
/// presets lower resolution as well. Every preset fits a 2 GiB card's terrain
/// share except Far view; the automatic memory step shortens the rest.
const TERRAIN_PRESETS: [TerrainPreset; 4] = [
    TerrainPreset {
        name: "Low",
        hint: "160 m · 60% Resolution · No Clouds",
        view_m: 160.0,
        full_detail_m: 96.0,
        min_view_chunks: 5,
        min_full_chunks: 3,
        lod_levels: 2,
        cloud_scale: 4,
        clouds: false,
        render_scale: 60,
        indirect: false,
        horizon_m: 2048,
        ground_detail: crate::mesh::GroundDetail::Reduced,
    },
    TerrainPreset {
        name: "Fast",
        hint: "192 m · 85% Resolution",
        view_m: 192.0,
        full_detail_m: 128.0,
        min_view_chunks: 6,
        min_full_chunks: 4,
        lod_levels: 2,
        cloud_scale: 4,
        clouds: true,
        render_scale: 85,
        indirect: false,
        horizon_m: 2048,
        ground_detail: crate::mesh::GroundDetail::Full,
    },
    TerrainPreset {
        name: "Balanced",
        hint: "256 m · Native Resolution",
        view_m: 256.0,
        full_detail_m: 160.0,
        min_view_chunks: 8,
        min_full_chunks: 5,
        lod_levels: 2,
        cloud_scale: 4,
        clouds: true,
        render_scale: 100,
        indirect: false,
        horizon_m: 4096,
        ground_detail: crate::mesh::GroundDetail::Full,
    },
    TerrainPreset {
        name: "Far view",
        hint: "Maximum terrain radius. Needs memory and a fast GPU.",
        view_m: 2048.0,
        full_detail_m: 384.0,
        min_view_chunks: 32,
        min_full_chunks: 8,
        lod_levels: 4,
        cloud_scale: 3,
        clouds: true,
        render_scale: 100,
        indirect: true,
        horizon_m: 24576,
        ground_detail: crate::mesh::GroundDetail::Full,
    },
];

pub(super) fn graphics_settings(ui: &mut egui::Ui, state: &mut RenderUiState, voxel_meters: f32) {
    let chunk_meters = 32.0 * voxel_meters;
    if ui.button("Reset Graphics").clicked() {
        let preset = &TERRAIN_PRESETS[if crate::low_spec::weak() { 0 } else { 2 }];
        state.settings = preset.settings(chunk_meters);
        state.fxaa_enabled = true;
        state.vsync = true;
        state.debug_view = RenderDebugView::default();
        state.atmosphere_mode = AtmosphereMode::default();
        crate::render::set_cloud_render_scale(preset.cloud_scale);
        crate::render::set_clouds_enabled(preset.clouds);
        crate::render::set_scene_scale_percent(preset.render_scale);
        crate::render::set_indirect_lighting_enabled(preset.indirect);
        crate::render::set_horizon_range_m(preset.horizon_m);
        crate::mesh::set_ground_detail(preset.ground_detail, true);
        crate::render::set_world_residency_budgets_mib(256, 0);
        crate::render::set_mesh_budget_mib(256);
        crate::render::shadow::set_enabled(!crate::render::integrated_gpu());
        crate::quality::set_auto_enabled(true);
    }
    ui.label("Quality");
    ui.horizontal_wrapped(|ui| {
        for preset in TERRAIN_PRESETS {
            if ui.button(preset.name).on_hover_text(preset.hint).clicked() {
                state.settings = preset.settings(chunk_meters);
                crate::render::set_cloud_render_scale(preset.cloud_scale);
                crate::render::set_clouds_enabled(preset.clouds);
                crate::render::set_scene_scale_percent(preset.render_scale);
                crate::render::set_indirect_lighting_enabled(preset.indirect);
                crate::render::set_horizon_range_m(preset.horizon_m);
                crate::mesh::set_ground_detail(preset.ground_detail, true);
            }
        }
    });
    let mut auto = crate::quality::auto_enabled();
    ui.checkbox(&mut auto, "Automatic Quality");
    crate::quality::set_auto_enabled(auto);
    let mut restore = crate::quality::restore_enabled();
    ui.add_enabled(auto, egui::Checkbox::new(&mut restore, "Restore Quality When Fast"));
    crate::quality::set_restore_enabled(restore);
    let mut low_power = crate::simulation::low_power_enabled();
    ui.checkbox(&mut low_power, "Low-power simulation")
        .on_hover_text("Distant water moves less often, slow frames skip catch-up work, and settled water and sand rest until disturbed.");
    crate::simulation::apply_low_power(low_power);
    // Preference `preset_auto`, default off (manual); read at the next start.
    let mut preset_auto = crate::low_spec::preset_auto();
    ui.checkbox(&mut preset_auto, "Choose Preset From Hardware");
    crate::low_spec::set_preset_auto(preset_auto);
    ui.separator();
    let mut resolution = crate::render::scene_scale_percent();
    let res_resp = ui.add(
        egui::Slider::new(&mut resolution, crate::render::min_scene_scale()..=100)
            .suffix("%")
            .text("Render Resolution"),
    );
    if !res_resp.dragged() && resolution != crate::render::scene_scale_percent() {
        crate::render::set_scene_scale_percent(resolution);
    }
    let mut clouds_on = crate::render::clouds_enabled();
    ui.checkbox(&mut clouds_on, "Clouds");
    crate::render::set_clouds_enabled(clouds_on);
    let mut stylized = crate::render::stylized_shading_enabled();
    ui.checkbox(&mut stylized, "Stylized shading (BOTW / TOTK)")
        .on_hover_text("Soft-wrapped sunlight, warm/cool azure shadows, vibrant foliage glow, turquoise shallows, and Fresnel silhouette rim highlights.");
    crate::render::set_stylized_shading_enabled(stylized);
    let mut indirect = crate::render::indirect_lighting_enabled();
    ui.checkbox(&mut indirect, "Bounce lighting and soft shadows");
    crate::render::set_indirect_lighting_enabled(indirect);
    ui.checkbox(&mut state.fxaa_enabled, "Smooth edges");
    ui.checkbox(&mut state.vsync, "VSync");
    // Radii are whole chunks; the slider works in chunks and labels metres so
    // every stop is a real setting at any voxel scale.
    let s = &mut state.settings;
    ui.add(
        egui::Slider::new(&mut s.view_distance_chunks, 4..=64)
            .custom_formatter(|v, _| format!("{:.0} m", v * chunk_meters as f64))
            .text("View distance"),
    );
    // Preference `auto_view_distance`, default off: sheds one chunk at a time
    // when frames stay slow, never below the near detail distance.
    let mut auto_view = crate::render::view_governor::enabled();
    ui.checkbox(&mut auto_view, "Lower View Distance When Slow")
        .on_hover_text("Shortens the view one step at a time while frames are slow, and brings it back when they are fast again. Nearby detail stays.");
    crate::render::view_governor::set_enabled(auto_view);
    // Preference `far_governor`, default off: coarser far land while the
    // terrain stage stays slow; nearby land never changes.
    let far_was = crate::render::far_governor_on();
    let mut far_on = far_was;
    ui.checkbox(&mut far_on, "Simplify Distant Land When Slow")
        .on_hover_text("Uses less detail for faraway land while frames are slow, and restores it when they are fast again. Nearby land stays.");
    if far_on != far_was {
        crate::render::set_far_governor(far_on);
    }
    // Preference `terrain_min_proj_px`, default 0 (off): skips faraway land
    // pieces smaller than 6 px on screen; nearby land never changes.
    let tiny_was = crate::render::terrain_min_proj_px_pref() > 0.0;
    let mut tiny_on = tiny_was;
    ui.checkbox(&mut tiny_on, "Skip Tiny Distant Land")
        .on_hover_text("Leaves out faraway land that would only cover a few pixels. Nearby land stays.");
    if tiny_on != tiny_was {
        crate::render::set_terrain_min_proj_px_pref(if tiny_on { 6.0 } else { 0.0 });
    }
    // Preference `low_power_terrain`, default off: turns the far-terrain savers on together.
    let low_was = crate::render::low_power_terrain();
    let mut low_on = low_was;
    ui.checkbox(&mut low_on, "Faster Distant Terrain")
        .on_hover_text("Draws less far terrain to keep frames smooth.");
    if low_on != low_was {
        crate::render::set_low_power_terrain(low_on);
    }
    // Preference `adaptive_horizon_budget`, default off: under heavy GPU load the
    // farthest horizon pieces are skipped first (down to a quarter drawn).
    let horizon_was = crate::render::horizon::adaptive_horizon_pref();
    let mut horizon_on = horizon_was;
    ui.checkbox(&mut horizon_on, "Thin Far Horizon When Slow")
        .on_hover_text("Leaves out the farthest horizon pieces while frames are slow, and brings them back when frames are fast again. Nearby land stays.");
    if horizon_on != horizon_was {
        crate::render::horizon::set_adaptive_horizon_pref(horizon_on);
    }
    // Preference `terrain_prepass_auto`, default off (depth prepass always on):
    // measured trials turn the prepass off only when that is cheaper.
    let prepass_was = crate::render::terrain_prepass_auto();
    let mut prepass_on = prepass_was;
    ui.checkbox(&mut prepass_on, "Measure Land Depth Pass")
        .on_hover_text("Now and then draws a few frames without the early land depth pass and keeps whichever way is faster. The picture stays the same.");
    if prepass_on != prepass_was {
        crate::render::set_terrain_prepass_auto(prepass_on);
    }
    // Preference `terrain_prepass_cutoff`, default off (prepass draws every chunk):
    // the early depth pass skips land beyond 28 chunks, 16 while frames are slow.
    let cutoff_was = crate::render::terrain_prepass_cutoff();
    let mut cutoff_on = cutoff_was;
    ui.checkbox(&mut cutoff_on, "Shorter Land Depth Pass")
        .on_hover_text("The early land depth pass skips far land, and skips more while frames are slow. Far land is still drawn.");
    if cutoff_on != cutoff_was {
        crate::render::set_terrain_prepass_cutoff(cutoff_on);
    }
    // Preference `terrain_coarse_ring_bias`, default 0 (current boundary): each
    // step starts simpler distant land 4 chunks closer, never within 64 m.
    let ring_was = crate::render::terrain_coarse_ring_bias_pref();
    let mut ring = ring_was.min(4);
    ui.add(egui::Slider::new(&mut ring, 0..=4).text("Simpler land starts closer"))
        .on_hover_text("Each step starts simpler distant land a little closer, so fewer shapes are drawn. Land within 64 m stays detailed.");
    if ring != ring_was.min(4) {
        crate::render::set_terrain_coarse_ring_bias(ring);
    }
    let full_limit = (s.view_distance_chunks - 1).max(2);
    s.lod_start_chunks = s.lod_start_chunks.clamp(2, full_limit);
    ui.collapsing("More options", |ui| {
        let mut clouds = crate::render::cloud_render_scale();
        ui.add_enabled_ui(clouds_on, |ui| {
            egui::ComboBox::from_label("Cloud detail")
                .selected_text(match clouds {
                    2 => "Ultra",
                    4 => "Low",
                    _ => "High",
                })
                .show_ui(ui, |ui| {
                    for (scale, label) in [(2, "Ultra"), (3, "High"), (4, "Low")] {
                        ui.selectable_value(&mut clouds, scale, label);
                    }
                });
        });
        crate::render::set_cloud_render_scale(clouds);
        let mut ground = crate::mesh::ground_detail();
        egui::ComboBox::from_label("Grass and small plants")
            .selected_text(ground.label())
            .show_ui(ui, |ui| {
                for level in crate::mesh::GroundDetail::ALL {
                    ui.selectable_value(&mut ground, level, level.label());
                }
            });
        crate::mesh::set_ground_detail(ground, true);
        ui.add(
            egui::Slider::new(&mut s.lod_start_chunks, 2..=full_limit)
                .custom_formatter(|v, _| format!("{:.0} m", v * chunk_meters as f64))
                .text("Sharp detail up to"),
        );
        ui.add(egui::Slider::new(&mut s.lod_levels, 1..=4).text("Distance detail levels"));
        let mut range_km = crate::render::horizon_range_m() as f32 / 1000.0;
        if ui
            .add(
                egui::Slider::new(
                    &mut range_km,
                    crate::render::MIN_HORIZON_RANGE_M as f32 / 1000.0
                        ..=crate::render::MAX_HORIZON_RANGE_M as f32 / 1000.0,
                )
                .logarithmic(true)
                .suffix(" km")
                .text("Far horizon"),
            )
            .changed()
        {
            crate::render::set_horizon_range_m((range_km * 1000.0).round() as u32);
        }
        egui::ComboBox::from_label("Sky")
            .selected_text(state.atmosphere_mode.label())
            .show_ui(ui, |ui| {
                for mode in AtmosphereMode::all() {
                    ui.selectable_value(&mut state.atmosphere_mode, mode, mode.label());
                }
            });
        ui.separator();
        ui.label("Universe Style Presets (Modular Engine Switchboard)");
        ui.horizontal_wrapped(|ui| {
            if ui
                .button("Photoreal / Halo / Titanfall")
                .on_hover_text("Smooth natural terrain, PBR lighting, clean volumetric clouds, 6-DOF Halo vehicles")
                .clicked()
            {
                crate::render::set_stylized_shading_enabled(false);
                crate::mesh::set_smooth_terrain_enabled(true);
                crate::vehicle::set_modern_vehicle_physics_enabled(true);
                crate::simulation::noita_liquids::set_enabled(true);
                state.fxaa_enabled = true;
            }
            if ui
                .button("Concept Art / Stylized")
                .on_hover_text("Painterly BOTW/TOTK lighting & dramatic clouds on smooth natural terrain")
                .clicked()
            {
                crate::render::set_stylized_shading_enabled(true);
                crate::mesh::set_smooth_terrain_enabled(true);
                crate::vehicle::set_modern_vehicle_physics_enabled(true);
                crate::simulation::noita_liquids::set_enabled(true);
                state.fxaa_enabled = true;
            }
            if ui
                .button("Blocky Voxel + Noita")
                .on_hover_text("Crisp Minecraft-style blocky terrain, 3D Noita reactive liquids, full 1-block climb vehicles")
                .clicked()
            {
                crate::render::set_stylized_shading_enabled(false);
                crate::mesh::set_smooth_terrain_enabled(false);
                crate::vehicle::set_modern_vehicle_physics_enabled(true);
                crate::simulation::noita_liquids::set_enabled(true);
                state.fxaa_enabled = true;
            }
        });
        ui.separator();
        ui.label("Modular Subsystems");
        let mut smooth_terrain = crate::mesh::smooth_terrain_enabled();
        if ui
            .checkbox(&mut smooth_terrain, "Smooth natural terrain (Surface Nets)")
            .changed()
        {
            crate::mesh::set_smooth_terrain_enabled(smooth_terrain);
        }
        let mut modern_vehicles = crate::vehicle::modern_vehicle_physics_enabled();
        if ui
            .checkbox(&mut modern_vehicles, "6-DOF Halo vehicle physics & ramp climb")
            .changed()
        {
            crate::vehicle::set_modern_vehicle_physics_enabled(modern_vehicles);
        }
        let mut noita_liquids = crate::simulation::noita_liquids::enabled();
        if ui
            .checkbox(&mut noita_liquids, "3D Noita reactive liquids & mixing")
            .changed()
        {
            crate::simulation::noita_liquids::set_enabled(noita_liquids);
        }
    });
    ui.collapsing("Memory", |ui| {
        let (mut cpu, effective_gpu) = crate::render::world_residency_budgets_mib();
        let mut gpu = crate::render::gpu_residency_limit_mib();
        let mut automatic = gpu == 0;
        if ui.checkbox(&mut automatic, "Automatic GPU memory limit").changed() {
            gpu = if automatic { 0 } else { effective_gpu };
            crate::render::set_world_residency_budgets_mib(cpu, gpu);
        }
        let changed_cpu = ui.add(egui::Slider::new(&mut cpu, 32..=2048).logarithmic(true).text("CPU cache (MiB)")).changed();
        let changed_gpu = !automatic
            && ui.add(egui::Slider::new(&mut gpu, 64..=crate::render::MAX_GPU_MIB).logarithmic(true).text("GPU limit (MiB)")).changed();
        if changed_cpu || changed_gpu {
            crate::render::set_world_residency_budgets_mib(cpu, gpu);
        }
        let budget = crate::render::gpu_residency_status();
        let fits_m = crate::quality::memory_fit_chunks(budget.limit_mib) as f32 * chunk_meters;
        if budget.detected {
            ui.small(format!(
                "Terrain memory limit {} MiB of {} MiB video memory · Fits {:.0} m view.",
                budget.limit_mib, budget.dedicated_mib, fits_m
            ));
        } else {
            ui.small(format!("Video memory size unknown; using a safe default · Fits {fits_m:.0} m view."));
        }
        if budget.deferred > 0 {
            ui.colored_label(
                egui::Color32::from_rgb(235, 190, 115),
                format!("{} chunks are waiting for memory. Lower the view distance.", budget.deferred),
            );
        }
        let mut mesh = crate::render::mesh_budget_mib();
        if ui.add(egui::Slider::new(&mut mesh, 160..=2048).logarithmic(true).text("Mesh memory (MiB)")).changed() {
            crate::render::set_mesh_budget_mib(mesh);
        }
        let mut upload_kib = crate::render::upload_budget_kib();
        if ui.add(egui::Slider::new(&mut upload_kib, 0..=crate::render::upload_budget_max_kib())
            .text("Chunk upload per frame (KiB, 0 = no limit)")).changed() {
            crate::render::set_upload_budget_kib(upload_kib);
        }
        let mut edited = crate::world::regions::edited_budget_mib();
        if ui.add(egui::Slider::new(&mut edited, 16..=1024).logarithmic(true).text("Edited chunks (MiB)")).changed() {
            crate::world::regions::set_edited_budget_mib(edited);
        }
        egui::ComboBox::from_label("Debug view")
            .selected_text(state.debug_view.label())
            .show_ui(ui, |ui| {
                for view in RenderDebugView::all() {
                    ui.selectable_value(&mut state.debug_view, view, view.label());
                }
            });
    });
}

/// Changes the open world's difficulty. The world saves it.
pub(super) fn difficulty_settings(
    ui: &mut egui::Ui,
    world_difficulty: crate::world::adventure::difficulty::Difficulty,
    action: &mut UiAction,
) {
    use crate::world::adventure::difficulty::Difficulty;
    ui.label("Difficulty");
    ui.horizontal_wrapped(|ui| {
        for level in Difficulty::ALL {
            let selected = world_difficulty == level;
            if ui.add(egui::Button::selectable(selected, level.label())).on_hover_text(level.hint()).clicked() && !selected {
                *action = UiAction::SetDifficulty(level);
            }
        }
    });
    ui.small(world_difficulty.hint());
}

pub(super) fn environment_settings(
    ui: &mut egui::Ui,
    time_state: &mut TimeUiState,
    physics_state: &mut PhysicsUiState,
    world_difficulty: crate::world::adventure::difficulty::Difficulty,
    action: &mut UiAction,
) {
    difficulty_settings(ui, world_difficulty, action);
    saving_settings(ui);
    ui.label(format!("Time: {}", format_clock(time_state.time_of_day)));
    ui.add(egui::Slider::new(&mut time_state.time_of_day, 0.0..=1.0).show_value(false));
    ui.horizontal_wrapped(|ui| {
        for (label, time) in [("Dawn", 0.21), ("Noon", 0.50), ("Dusk", 0.746), ("Midnight", 0.0)] {
            if ui.button(label).clicked() {
                time_state.time_of_day = time;
            }
        }
    });
    ui.checkbox(&mut time_state.freeze_time, "Freeze time");
    ui.add(
        egui::Slider::new(&mut time_state.day_length_seconds, 20.0..=1800.0)
            .logarithmic(true)
            .text("Day length (s)"),
    );
    ui.separator();
    cloud_controls_ui(ui, time_state, action);
    ui.separator();
    ui.checkbox(&mut physics_state.enabled, "Flowing water and falling sand")
        .on_hover_text("Turn off to build suspended structures.");
    let mut quota = crate::simulation::water_cell_quota();
    let label = |q: u32| if q == 0 { "Automatic".to_string() } else { q.to_string() };
    egui::ComboBox::from_label("Water updates per tick")
        .selected_text(label(quota))
        .show_ui(ui, |ui| {
            for q in [0u32, 1024, 2048, 4096] {
                ui.selectable_value(&mut quota, q, label(q));
            }
        });
    if quota != crate::simulation::water_cell_quota() {
        crate::simulation::set_water_cell_quota(quota);
    }
    // Session switch for the ambient ice warming (`--thermal-ambient-melt`,
    // default off): ice touching air warms toward a warmer local air each step.
    let ambient_was = crate::simulation::heat::ambient_melt_enabled();
    let mut ambient_on = ambient_was;
    ui.checkbox(&mut ambient_on, "Ice melts in warm air")
        .on_hover_text("Ice touching air slowly warms up to the air around it and melts where the air is above freezing.");
    if ambient_on != ambient_was {
        crate::simulation::heat::set_ambient_melt(ambient_on);
    }
    if physics_state.stats.source_failed {
        ui.colored_label(egui::Color32::LIGHT_YELLOW, "Some world data is unavailable; it will retry.");
    }
}

pub(super) fn saving_settings(ui: &mut egui::Ui) {
    ui.collapsing("Saving", |ui| {
        let mut enabled = crate::world::storage::autosave_enabled();
        if ui.checkbox(&mut enabled, "Autosave world").changed() {
            crate::world::storage::set_autosave_enabled(enabled);
        }
        let mut seconds = crate::world::storage::autosave_seconds();
        if ui
            .add(egui::Slider::new(&mut seconds, 10..=300).text("Autosave interval (seconds)"))
            .changed()
        {
            crate::world::storage::set_autosave_seconds(seconds);
        }
        ui.small("Keeps recent recovery checkpoints. Closing the game waits for a final save.");
    });
}

pub(super) fn audio_settings(ui: &mut egui::Ui) {
    let mut master = crate::audio::master_volume();
    if ui
        .add(egui::Slider::new(&mut master, 0.0..=1.0).text("Master"))
        .changed()
    {
        crate::audio::set_master_volume(master);
    }
    let mut volume = crate::audio::volume();
    if ui
        .add(egui::Slider::new(&mut volume, 0.0..=1.0).text("Sound effects"))
        .changed()
    {
        crate::audio::set_volume(volume);
    }
    let mut music = crate::audio::music_volume();
    if ui.add(egui::Slider::new(&mut music, 0.0..=1.0).text("Music")).changed() {
        crate::audio::set_music_volume(music);
    }
    let mut ambience = crate::audio::ambience_volume();
    if ui.add(egui::Slider::new(&mut ambience, 0.0..=1.0).text("Ambience")).changed() {
        crate::audio::set_ambience_volume(ambience);
    }
    ui.small(crate::audio::status());
}
