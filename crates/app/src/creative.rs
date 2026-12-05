use glam::{IVec3, Vec3};
use std::collections::{HashSet, VecDeque};

use crate::fluid::VoxelScalePreset;
use crate::material::BlockId;
use crate::player::Player;
use crate::world::{World, WorldSampleConfig, player_aabb};
use std::cell::RefCell;

pub const HOTBAR_SLOTS: usize = 9;
pub mod builder_wand;
pub mod catalogue;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolKind {
    Hand,
    Brush,
    BuildersWand,
    DestructorWand,
    AreaTool,
    ExplosiveWand,
    Grab,
}

impl ToolKind {
    pub const ALL: [Self; 7] = [
        Self::Hand,
        Self::Brush,
        Self::BuildersWand,
        Self::DestructorWand,
        Self::AreaTool,
        Self::ExplosiveWand,
        Self::Grab,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Hand => "Hand",
            Self::Brush => "Brush",
            Self::BuildersWand => "Builder Wand",
            Self::DestructorWand => "Destructor Wand",
            Self::AreaTool => "Area Tool",
            Self::ExplosiveWand => "Explosive Wand",
            Self::Grab => "Grab Tool",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrushMode {
    Place,
    Erase,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrushShape {
    Cube,
    Sphere,
}

impl BrushShape {
    pub const ALL: [Self; 2] = [Self::Cube, Self::Sphere];

    pub fn label(self) -> &'static str {
        match self {
            Self::Cube => "Cube",
            Self::Sphere => "Sphere",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AreaFootprintShape {
    Circle,
    Square,
}

impl AreaFootprintShape {
    pub const ALL: [Self; 2] = [Self::Circle, Self::Square];

    pub fn label(self) -> &'static str {
        match self {
            Self::Circle => "Circle",
            Self::Square => "Square",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct AreaToolSettings {
    pub radius: i32,
    pub thickness: i32,
    pub shape: AreaFootprintShape,
}

impl Default for AreaToolSettings {
    fn default() -> Self {
        Self {
            radius: 0,
            thickness: 1,
            shape: AreaFootprintShape::Circle,
        }
    }
}

#[derive(Clone, Debug)]
pub struct CreativeState {
    pub size_in_metres: bool,
    pub hand_size_m: f32,
    pub active_voxel_m: f32,
    pending: Option<EditStroke>,
    blast_preview: Option<(PreviewResult, f32)>,
    preview_cache: RefCell<Option<(PreviewKey, PreviewResult)>>,
    builder_plan: builder_wand::PlanCache,
    pub show_panel: bool,
    pub show_palette: bool,
    pub show_material_editor: bool,
    pub show_quick_select: bool,
    pub show_wand_atelier: bool,
    pub show_world_map: bool,
    pub show_blueprints: bool,
    pub show_records: bool,
    pub show_system_map: bool,
    /// Whole-planet globe map (the map hub's Planet tab).
    pub show_planet_map: bool,
    /// Sign, lectern or chest whose page is open.
    pub block_page: Option<IVec3>,
    /// Villager whose trade page is open.
    pub trade_page: Option<u32>,
    /// Overhead command view; open while `Some`.
    pub command_view: Option<crate::egui_ui::command_view::View>,
    pub tool: ToolKind,
    pub brush_shape: BrushShape,
    pub brush_radius: i32,
    pub area_tool: AreaToolSettings,
    pub explosion_radius: i32,
    /// How far in front of the eye the grab tool holds its assembly, in metres.
    pub grab_distance_m: f32,
    /// The grab tool took the sandbox grip and must let go of it.
    grab_holding: bool,
    pub wand_max_blocks: usize,
    pub builder_wand: builder_wand::Settings,
    pub placement_distance: f32,
    pub preview_cap: usize,
    pub selected_slot: usize,
    pub palette_search: String,
    /// Ctrl+Shift build: fill dips up to the clicked plane instead of laying a course.
    pub surface_fill: bool,
    /// Courses stacked per Ctrl raise click (Ctrl+Alt+wheel), 1..=MAX_SURFACE_COURSES.
    pub surface_courses: u8,
    /// Ctrl raise uses only the rim of the patch (Ctrl+H): a ring wall.
    pub surface_hollow: bool,
    hotbar: [BlockId; HOTBAR_SLOTS],
    /// Set from the world's game mode; see `mode_gate`.
    locked: bool,
}

impl Default for CreativeState {
    fn default() -> Self {
        let defaults = BlockId::hotbar_defaults();
        let fallback = defaults.first().copied().unwrap_or(BlockId::Grass);
        let mut hotbar = [fallback; HOTBAR_SLOTS];
        for (slot, block) in hotbar.iter_mut().zip(defaults.iter().copied()) {
            *slot = block;
        }
        Self {
            size_in_metres: true,
            hand_size_m: 1.0,
            active_voxel_m: 1.0,
            pending: None,
            blast_preview: None,
            preview_cache: RefCell::new(None),
            builder_plan: builder_wand::PlanCache::default(),
            show_panel: false,
            show_palette: false,
            show_material_editor: false,
            show_quick_select: false,
            show_wand_atelier: false,
            show_world_map: false,
            show_blueprints: false,
            show_records: false,
            show_system_map: false,
            show_planet_map: false,
            block_page: None,
            trade_page: None,
            command_view: None,
            tool: ToolKind::Hand,
            brush_shape: BrushShape::Cube,
            brush_radius: 0,
            area_tool: AreaToolSettings::default(),
            explosion_radius: 4,
            grab_distance_m: 4.0,
            grab_holding: false,
            wand_max_blocks: 64,
            surface_fill: false,
            surface_courses: 1,
            surface_hollow: false,
            builder_wand: builder_wand::Settings::default(),
            placement_distance: 5.0,
            preview_cap: 512,
            selected_slot: 0,
            palette_search: String::new(),
            hotbar,
            locked: false,
        }
    }
}

// Largest supported 8 m brush at 0.25 m: 65^3 cells. Never truncate a stroke.
const MAX_TOOL_CELLS: usize = 524288;
pub mod blueprint;
mod grab;
pub use grab::{GRAB_FAR_M, GRAB_NEAR_M, GrabInput};
mod mode_gate;
mod preview;
#[derive(Clone, Debug)]
struct EditStroke {
    creative_only: bool,
    cfg: WorldSampleConfig,
    mode: BrushMode,
    block: BlockId,
    cells: VecDeque<IVec3>,
    surface_material: Option<BlockId>,
    surface_slot: Option<usize>,
    surface_mining_tool: Option<crate::world::mining::Tool>,
    /// Ctrl flatten cut: mixed materials, no ore-vein chaining below the plane.
    surface_flatten: bool,
    explosive: bool,
    /// Spell craters skip the mining/harvest pipeline; the player explosive
    /// wand keeps its recoverable rubble path.
    spell_blast: bool,
    blast_radius_m: f32,
    blast_origin: Vec3,
    rubble_left: u8,
    hull_energy: f32,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct PreviewKey {
    cfg: WorldSampleConfig,
    revision: u64,
    target: RaycastTarget,
    settings: [u64; 12],
    builder_wand: builder_wand::Settings,
}
impl CreativeState {
    pub fn sync_world_scale(&mut self, metres: f32) {
        if self.active_voxel_m == metres {
            return;
        }
        self.active_voxel_m = metres;
        self.hand_size_m =
            ((self.hand_size_m / metres).round().max(1.0) * metres).min(self.hand_width_limit());
        self.brush_radius = self.brush_radius.min(self.radius_limit());
        self.area_tool.radius = self.area_tool.radius.min(self.radius_limit());
        self.explosion_radius = self.explosion_radius.min(self.radius_limit());
        self.pending = None;
        self.blast_preview = None;
        *self.preview_cache.borrow_mut() = None;
    }
    pub fn radius_cells(&self, units: i32, scale: VoxelScalePreset) -> i32 {
        let factor = if self.size_in_metres {
            scale.meters().recip()
        } else {
            1.0
        };
        (units.max(0) as f32 * factor).round().clamp(0.0, 32.0) as i32
    }
    pub fn radius_limit(&self) -> i32 {
        8
    }
    pub fn size_unit(&self) -> &'static str {
        if self.size_in_metres { "m" } else { "voxels" }
    }
    pub fn thickness_cells(&self, units: i32, scale: VoxelScalePreset) -> i32 {
        let factor = if self.size_in_metres {
            scale.meters().recip()
        } else {
            1.0
        };
        (units.max(1) as f32 * factor).round().clamp(1.0, 32.0) as i32
    }
    pub fn hand_side(&self, scale: VoxelScalePreset) -> i32 {
        if self.size_in_metres {
            (self.hand_size_m / scale.meters()).round().clamp(1.0, 8.0) as i32
        } else {
            1
        }
    }
    pub fn hand_width_limit(&self) -> f32 {
        (8.0 * self.active_voxel_m).min(2.0)
    }
    pub fn pending_cells(&self) -> usize {
        self.pending.as_ref().map_or(0, |e| e.cells.len())
    }
    pub fn pending_mode(&self) -> Option<BrushMode> {
        self.pending.as_ref().map(|e| e.mode)
    }
    pub fn pending_explosive(&self) -> bool {
        self.pending.as_ref().is_some_and(|e| e.explosive)
    }
    pub fn pending_spell_blast(&self) -> bool {
        self.pending.as_ref().is_some_and(|e| e.spell_blast)
    }
    pub fn blast_ready(&self) -> bool {
        self.pending_cells() == 0 && self.blast_preview.is_none()
    }
    pub fn update_feedback(&mut self, dt: f32) {
        if let Some((_, time)) = &mut self.blast_preview {
            *time -= dt;
        }
        if self.pending_cells() == 0 && self.blast_preview.as_ref().is_some_and(|(_, t)| *t <= 0.0)
        {
            self.blast_preview = None;
        }
    }
    pub fn queue_blast(
        &mut self,
        world: &World,
        cells: Vec<IVec3>,
        preview: Option<PreviewResult>,
    ) {
        if self.locked || !world.rules.mode.creative_tools() || self.pending_cells() > 0 {
            return;
        }
        self.queue_edit(world, BrushMode::Erase, BlockId::Air, cells);
        if let Some(e) = &mut self.pending {
            e.creative_only = true;
            e.explosive = true;
        }
        self.blast_preview = preview.map(|p| (p, 0.45));
    }

    pub fn queue_spell_blast(&mut self, world: &World, cells: Vec<IVec3>, point: Vec3, radius_m: f32) {
        if self.pending_cells() > 0 || !point.is_finite() || !radius_m.is_finite() || radius_m <= 0.0 {
            return;
        }
        self.enqueue_edit(world, BrushMode::Erase, BlockId::Air, cells);
        if let Some(e) = &mut self.pending {
            e.creative_only = false;
            e.explosive = true;
            e.spell_blast = true;
            e.blast_radius_m = radius_m;
            e.blast_origin = point;
            e.rubble_left = 8;
            e.hull_energy = radius_m.powi(3) * 20.0;
        }
        self.blast_preview = None;
    }
    pub fn queue_edit(
        &mut self,
        world: &World,
        mode: BrushMode,
        block: BlockId,
        cells: Vec<IVec3>,
    ) {
        if self.tool != ToolKind::Hand && (self.locked || !world.rules.mode.creative_tools()) {
            return;
        }
        self.enqueue_edit(world, mode, block, cells);
    }
    fn enqueue_edit(&mut self, world: &World, mode: BrushMode, block: BlockId, cells: Vec<IVec3>) {
        if self.pending_cells() == 0 {
            self.pending = Some(EditStroke {
                creative_only: self.tool != ToolKind::Hand,
                cfg: world.sample_config(),
                mode,
                block,
                cells: cells.into(),
                surface_material: None,
                surface_slot: None,
                surface_mining_tool: None,
                surface_flatten: false,
                explosive: false,
                spell_blast: false,
                blast_radius_m: 0.0,
                blast_origin: Vec3::ZERO,
                rubble_left: 0,
                hull_energy: 0.0,
            });
        }
    }
    pub fn next_edit_position(&mut self, cfg: WorldSampleConfig) -> Option<IVec3> {
        if self.pending.as_ref().is_some_and(|e| e.cfg != cfg) {
            self.pending = None;
        }
        self.pending.as_ref()?.cells.front().copied()
    }

    pub fn queue_surface_edit(
        &mut self,
        world: &World,
        mode: BrushMode,
        block: BlockId,
        cells: Vec<IVec3>,
        _source: BlockId,
        mining_tool: Option<crate::world::mining::Tool>,
    ) -> bool {
        if self.pending_cells() != 0 || cells.is_empty() || !world.rules.mode.edits_blocks() {
            return false;
        }
        self.enqueue_edit(world, mode, block, cells);
        if let Some(stroke) = &mut self.pending {
            // Erase is the flatten cut: it spans every material proud of the plane.
            stroke.surface_material = None;
            stroke.surface_flatten = mode == BrushMode::Erase;
            stroke.surface_slot = (mode == BrushMode::Place && self.locked).then_some(self.selected_slot);
            stroke.surface_mining_tool = mining_tool;
        }
        true
    }

    pub fn surface_flatten(&self) -> bool {
        self.pending.as_ref().is_some_and(|s| s.surface_flatten)
    }

    pub fn surface_edit(&self) -> Option<(Option<BlockId>, Option<usize>, Option<crate::world::mining::Tool>)> {
        let stroke = self.pending.as_ref()?;
        Some((stroke.surface_material, stroke.surface_slot, stroke.surface_mining_tool))
    }
    pub fn spell_blast_cell(&mut self, world: &mut World, cell: IVec3,
        blocks: &mut std::collections::HashSet<IVec3>,
        chunks: &mut std::collections::HashSet<IVec3>) -> bool {
        use crate::world::{orbital::habitat, effects};
        if habitat::ordinary_spell_allowed(world, cell) {
            if let Some(stroke) = self.pending.as_mut() {
                let point = (cell.as_vec3() + Vec3::splat(0.5)) * world.voxel_scale.meters();
                let delta = point - stroke.blast_origin;
                let r = stroke.blast_radius_m;
                if stroke.rubble_left > 0 && delta.length_squared() >= (r * 0.55).powi(2)
                    && crate::world::expedition::eject_terrain(world, cell,
                        delta.normalize_or_zero() + Vec3::Y * 0.45, (3.0 + r).min(7.0))
                {
                    stroke.rubble_left -= 1;
                    return true;
                }
                let before = world.sandbox.bodies.len();
                let changed = crate::world::expedition::spell_blast(world, cell, blocks, chunks);
                // A trunk captured by this edit did not exist when the projectile hit.
                let scale = world.voxel_scale.meters();
                for body in world.sandbox.bodies.iter_mut().skip(before).filter(|b| b.felled_tree) {
                    body.velocity += (delta.normalize_or_zero() + Vec3::Y * 0.35).normalize_or_zero()
                        * ((2.0 + r).min(6.0) / scale);
                }
                return changed;
            }
            return crate::world::expedition::spell_blast(world, cell, blocks, chunks);
        }
        let Some(stroke) = self.pending.as_mut() else { return false };
        let cost = habitat::config().hull_cost_per_m3 * world.voxel_scale.meters().powi(3);
        if stroke.blast_radius_m < habitat::config().minimum_breach_radius_m
            || !stroke.hull_energy.is_finite() || stroke.hull_energy < cost { return false; }
        let Ok(commit) = effects::replace(world, cell, world.get(cell), BlockId::Air) else { return false };
        commit.publish(world, blocks, chunks);
        stroke.hull_energy -= cost;
        true
    }
    pub fn next_edit(&mut self, cfg: WorldSampleConfig) -> Option<(BrushMode, IVec3, BlockId)> {
        let edit = self.pending.as_mut()?;
        if edit.cfg != cfg {
            self.pending = None;
            return None;
        }
        if let Some(cell) = edit.cells.pop_front() {
            Some((edit.mode, cell, edit.block))
        } else {
            self.pending = None;
            None
        }
    }
    pub fn close_panels(&mut self) {
        *self.preview_cache.borrow_mut() = None;
        self.show_panel = false;
        self.show_palette = false;
        self.show_material_editor = false;
        self.show_quick_select = false;
        self.show_wand_atelier = false;
        self.show_world_map = false;
        self.show_blueprints = false;
        self.show_records = false;
        self.show_system_map = false;
        self.show_planet_map = false;
        self.block_page = None;
        self.trade_page = None;
        self.command_view = None;
    }
    pub fn cancel_edits(&mut self) {
        self.pending = None;
        self.blast_preview = None;
        *self.preview_cache.borrow_mut() = None;
        self.builder_plan.clear();
    }

    pub fn pick_block(&mut self, block: BlockId) -> BlockId {
        let block = if block.is_torch() {
            BlockId::Torch
        } else {
            block
        };
        if let Some(slot) = self.hotbar.iter().position(|&item| item == block) {
            self.select_slot(slot)
        } else {
            self.assign_hotbar_slot(self.selected_slot, block);
            block
        }
    }
    pub fn hotbar(&self) -> &[BlockId; HOTBAR_SLOTS] {
        &self.hotbar
    }

    pub fn selected_block(&self) -> BlockId {
        self.hotbar[self.selected_slot.min(HOTBAR_SLOTS - 1)]
    }

    pub fn select_slot(&mut self, slot: usize) -> BlockId {
        self.selected_slot = slot.min(HOTBAR_SLOTS - 1);
        self.selected_block()
    }

    pub fn assign_hotbar_slot(&mut self, slot: usize, block: BlockId) {
        if slot >= HOTBAR_SLOTS {
            return;
        }
        self.hotbar[slot] = block;
        self.selected_slot = slot;
    }

    pub fn swap_hotbar_slots(&mut self, a: usize, b: usize) {
        if a >= HOTBAR_SLOTS || b >= HOTBAR_SLOTS || a == b {
            return;
        }
        self.hotbar.swap(a, b);
        if self.selected_slot == a {
            self.selected_slot = b;
        } else if self.selected_slot == b {
            self.selected_slot = a;
        }
    }

    pub fn cycle_hotbar_slot(&mut self, dir: i32) -> BlockId {
        let next = (self.selected_slot as i32 + dir).rem_euclid(HOTBAR_SLOTS as i32) as usize;
        self.selected_slot = next;
        self.selected_block()
    }

    pub fn any_ui_open(&self) -> bool {
        self.show_panel
            || self.show_palette
            || self.show_quick_select
            || self.show_material_editor
            || self.show_wand_atelier
            || self.show_world_map
            || self.show_blueprints
            || self.show_records
            || self.show_system_map
            || self.show_planet_map
            || self.block_page.is_some()
            || self.trade_page.is_some()
            || self.command_view.is_some()
    }

    pub fn reach_distance_blocks(&self, voxel_scale: VoxelScalePreset) -> f32 {
        self.placement_distance / voxel_scale.meters().max(1e-6)
    }

    pub fn preview_mode(
        &self,
        place_pressed: bool,
        break_pressed: bool,
        preview_pressed: bool,
    ) -> BrushMode {
        match self.tool {
            ToolKind::BuildersWand => BrushMode::Place,
            ToolKind::DestructorWand | ToolKind::ExplosiveWand => BrushMode::Erase,
            _ if place_pressed => BrushMode::Place,
            _ if break_pressed => BrushMode::Erase,
            _ if preview_pressed => BrushMode::Place,
            _ => BrushMode::Erase,
        }
    }

    pub fn adjust_cursor_size(&mut self, delta: i32) {
        match self.tool {
            ToolKind::Hand => {
                self.size_in_metres = true;
                self.hand_size_m = (self.hand_size_m + delta as f32 * self.active_voxel_m)
                    .clamp(self.active_voxel_m, self.hand_width_limit());
            }
            ToolKind::Brush => {
                self.brush_radius = (self.brush_radius + delta).clamp(0, self.radius_limit());
            }
            ToolKind::AreaTool => {
                self.area_tool.radius =
                    (self.area_tool.radius + delta).clamp(0, self.radius_limit());
            }
            ToolKind::BuildersWand | ToolKind::DestructorWand => {
                self.adjust_wand_size(delta);
            }
            ToolKind::ExplosiveWand => {
                self.explosion_radius =
                    (self.explosion_radius + delta).clamp(1, self.radius_limit());
            }
            ToolKind::Grab => self.adjust_grab_distance(delta),
        }
    }

    pub fn adjust_range(&mut self, delta: i32) {
        self.placement_distance = (self.placement_distance + delta as f32 * 0.5).clamp(2.0, 24.0);
    }

    pub fn adjust_wand_size(&mut self, delta: i32) {
        let step = if self.wand_max_blocks <= 16 { 1 } else { 8 };
        self.wand_max_blocks = (self.wand_max_blocks as i32 + delta * step).clamp(1, 512) as usize;
    }

    pub fn edit_repeat_interval_seconds(&self) -> f32 {
        match self.tool {
            ToolKind::Hand => 0.22,
            ToolKind::Brush => 0.16,
            ToolKind::AreaTool => 0.14,
            ToolKind::DestructorWand => 0.12,
            ToolKind::BuildersWand => f32::INFINITY,
            // Explosions are deliberate clicks, never an automatic held-button stream.
            ToolKind::ExplosiveWand => 3600.0,
            // The grab tool reads the buttons itself and never queues edits.
            ToolKind::Grab => f32::INFINITY,
        }
    }

    pub fn cursor_summary(&self) -> String {
        match self.tool {
            ToolKind::Hand => format!(
                "Build {:.2}m | reach {:.1}m",
                if self.size_in_metres {
                    self.hand_size_m
                } else {
                    self.active_voxel_m
                },
                self.placement_distance
            ),
            ToolKind::Brush => {
                format!(
                    "Brush radius {} {} | reach {:.1}m",
                    self.brush_radius,
                    self.size_unit(),
                    self.placement_distance
                )
            }
            ToolKind::AreaTool => format!(
                "Area radius {} {}, depth {} {} | reach {:.1}m",
                self.area_tool.radius,
                self.size_unit(),
                self.area_tool.thickness,
                self.size_unit(),
                self.placement_distance
            ),
            ToolKind::BuildersWand | ToolKind::DestructorWand => {
                let brush = if self.tool == ToolKind::BuildersWand {
                    format!("{} · {} layers", self.builder_wand.spread.label(), self.builder_wand.layers)
                } else {
                    "Wand".to_owned()
                };
                format!(
                    "{brush} · {} {} | reach {:.1}m",
                    self.wand_max_blocks,
                    if self.size_in_metres { "m²" } else { "faces" },
                    self.placement_distance
                )
            }
            ToolKind::ExplosiveWand => format!(
                "Blast radius {} {} | reach {:.1}m",
                self.explosion_radius,
                self.size_unit(),
                self.placement_distance
            ),
            ToolKind::Grab => format!(
                "Hold {:.1}m | reach {:.1}m",
                self.grab_distance_m,
                self.placement_distance
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RaycastTarget {
    pub hit: Option<IVec3>,
    pub place: Option<IVec3>,
}

impl From<Option<(IVec3, IVec3)>> for RaycastTarget {
    fn from(value: Option<(IVec3, IVec3)>) -> Self {
        match value {
            Some((hit, place)) => Self {
                hit: Some(hit),
                place: Some(place),
            },
            None => Self::default(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct PreviewResult {
    pub blocks: Vec<IVec3>,
    pub segments: Vec<[Vec3; 2]>,
    pub total_cells: usize,
    pub color: [f32; 4],
    pub invert_blend: bool,
    pub center_block: Option<IVec3>,
}

impl PreviewResult {
    pub fn line_vertices(&self, eye: Vec3, voxel_m: f32) -> Vec<crate::mesh::LineVertex> {
        self.segments.iter().flatten().map(|&p| {
            let p = p + (eye - p).normalize_or_zero() * (0.003 / voxel_m);
            crate::mesh::LineVertex { pos: p.to_array(), color: self.color }
        }).collect()
    }
}

pub fn get_preview(
    creative: &CreativeState,
    world: &World,
    raycast: RaycastTarget,
    place_pressed: bool,
    break_pressed: bool,
    preview_pressed: bool,
    is_executing: bool,
) -> PreviewResult {
    preview_for_tool(creative, creative.tool, world, raycast, place_pressed, break_pressed, preview_pressed, is_executing)
}

pub fn surface_preview(creative: &CreativeState, world: &World, raycast: RaycastTarget, mode: BrushMode) -> PreviewResult {
    let tool = if mode == BrushMode::Place { ToolKind::BuildersWand } else { ToolKind::DestructorWand };
    preview_for_tool(creative, tool, world, raycast, false, false, false, false)
}

fn preview_for_tool(
    creative: &CreativeState,
    tool: ToolKind,
    world: &World,
    raycast: RaycastTarget,
    place_pressed: bool,
    break_pressed: bool,
    preview_pressed: bool,
    is_executing: bool,
) -> PreviewResult {
    if creative.tool == ToolKind::ExplosiveWand
        && let Some((preview, _)) = &creative.blast_preview {
            return preview.clone();
        }
    let input_flags = if tool == ToolKind::BuildersWand {
        0
    } else {
        ((place_pressed as u64) << 1) | ((break_pressed as u64) << 2)
            | ((preview_pressed as u64) << 3) | ((is_executing as u64) << 4)
    };
    let key = PreviewKey {
        cfg: world.sample_config(),
        revision: if matches!(
            tool,
            ToolKind::BuildersWand | ToolKind::DestructorWand | ToolKind::Hand
        ) {
            world.revision()
        } else {
            0
        },
        target: raycast,
        builder_wand: creative.builder_wand,
        settings: [
            tool as u64,
            creative.brush_shape as u64,
            creative.brush_radius as u64,
            creative.area_tool.radius as u64,
            creative.area_tool.thickness as u64,
            creative.area_tool.shape as u64,
            creative.explosion_radius as u64,
            creative.wand_max_blocks as u64,
            creative.hand_size_m.to_bits() as u64,
            creative.preview_cap as u64,
            creative.selected_block().as_u32() as u64,
            (creative.size_in_metres as u64) | input_flags | ((creative.surface_fill as u64) << 5)
                | ((creative.surface_courses as u64) << 6) | ((creative.surface_hollow as u64) << 14),
        ],
    };
    if let Some((cached, result)) = creative.preview_cache.borrow().as_ref()
        && *cached == key {
            return result.clone();
        }
    let result = if tool != creative.tool {
        let build = tool == ToolKind::BuildersWand;
        let mut blocks = surface_targets(creative, world, raycast, build);
        let total_cells = blocks.len();
        let segments = preview::contour(&blocks);
        blocks = cap_blocks(blocks, creative.preview_cap);
        PreviewResult {
            blocks, total_cells, segments, center_block: raycast.hit, invert_blend: false,
            color: if build { [0.1, 0.5, 1.0, 1.0] } else { [1.0, 0.05, 0.05, 1.0] },
        }
    } else {
        generate_preview(creative, world, raycast, place_pressed, break_pressed, preview_pressed, is_executing, true)
    };
    *creative.preview_cache.borrow_mut() = Some((key, result.clone()));
    result
}
fn generate_preview(
    creative: &CreativeState,
    world: &World,
    raycast: RaycastTarget,
    place_pressed: bool,
    break_pressed: bool,
    preview_pressed: bool,
    _is_executing: bool,
    limit_preview: bool,
) -> PreviewResult {
    let mode = creative.preview_mode(place_pressed, break_pressed, preview_pressed);
    let show_placement = mode == BrushMode::Place;
    if limit_preview
        && matches!(
            creative.tool,
            ToolKind::Brush | ToolKind::AreaTool | ToolKind::ExplosiveWand
        )
    {
        return preview::volume(creative, world.voxel_scale, raycast, mode, show_placement);
    }

    let (mut blocks, color, invert_blend, center_block) = match creative.tool {
        ToolKind::Hand => {
            let target = match mode {
                BrushMode::Place if show_placement => {
                    if preview_pressed {
                        raycast.place.or(raycast.hit)
                    } else {
                        raycast.hit.and(raycast.place)
                    }
                }
                BrushMode::Erase => raycast.hit,
                _ => raycast.hit,
            };
            let mut blocks = Vec::new();
            if let Some(target) = target {
                let target_block = world.get(target);
                let object = target_block.is_model()
                    || target_block.is_torch()
                    || (mode == BrushMode::Place
                        && (creative.selected_block().is_model()
                            || creative.selected_block().is_torch()));
                let side = if object {
                    1
                } else {
                    creative.hand_side(world.voxel_scale)
                };
                let mut origin = IVec3::new(
                    target.x.div_euclid(side),
                    target.y.div_euclid(side),
                    target.z.div_euclid(side),
                ) * side;
                if side > 1
                    && let (Some(hit), Some(place)) = (raycast.hit, raycast.place) {
                        let normal = place - hit;
                        for axis in 0..3 {
                            if normal[axis] > 0 {
                                origin[axis] = if mode == BrushMode::Place {
                                    hit[axis] + 1
                                } else { hit[axis] + 1 - side };
                            } else if normal[axis] < 0 {
                                origin[axis] = if mode == BrushMode::Place {
                                    hit[axis] - side
                                } else { hit[axis] };
                            }
                        }
                    }
                // Both operations start at the aimed face, including a group
                // placed flush against a surface between metre grid lines.
                blocks.reserve((side * side * side) as usize);
                for z in 0..side {
                    for y in 0..side {
                        for x in 0..side {
                            blocks.push(origin + IVec3::new(x, y, z));
                        }
                    }
                }
            }
            let color = if mode == BrushMode::Place {
                [0.3, 0.85, 1.0, 1.0]
            } else {
                [1.0, 0.42, 0.32, 1.0]
            };
            (blocks, color, false, None)
        }
        ToolKind::Brush => {
            let center = match mode {
                BrushMode::Place if show_placement => raycast.place.or(raycast.hit),
                _ => raycast.hit.or(raycast.place),
            };
            let mut blocks = Vec::new();
            let mut actual_center = None;
            if let Some(center) = center {
                actual_center = Some(center);
                let radius = creative.radius_cells(creative.brush_radius, world.voxel_scale);
                if creative.brush_shape == BrushShape::Sphere {
                    blocks = sphere_cells(center, radius);
                } else {
                    blocks.reserve((2 * radius + 1).pow(3) as usize);
                    for dz in -radius..=radius {
                        for dy in -radius..=radius {
                            for dx in -radius..=radius {
                                blocks.push(center + IVec3::new(dx, dy, dz));
                            }
                        }
                    }
                }
            }
            (blocks, [1.0, 1.0, 1.0, 1.0], true, actual_center)
        }
        ToolKind::AreaTool => {
            let mut blocks = Vec::new();
            let mut actual_center = None;
            if let (Some(hit), Some(place)) = (raycast.hit, raycast.place) {
                let center = match mode {
                    BrushMode::Place if show_placement => place,
                    _ => hit,
                };
                actual_center = Some(center);
                let normal = place - hit;
                if normal != IVec3::ZERO {
                    let (axis_u, axis_v) = if normal.y != 0 {
                        (IVec3::X, IVec3::Z)
                    } else if normal.x != 0 {
                        (IVec3::Y, IVec3::Z)
                    } else {
                        (IVec3::X, IVec3::Y)
                    };
                    let radius =
                        creative.radius_cells(creative.area_tool.radius, world.voxel_scale);
                    let thickness =
                        creative.thickness_cells(creative.area_tool.thickness, world.voxel_scale);
                    for dv in -radius..=radius {
                        for du in -radius..=radius {
                            let include = match creative.area_tool.shape {
                                AreaFootprintShape::Circle => du * du + dv * dv <= radius * radius,
                                AreaFootprintShape::Square => true,
                            };
                            if include {
                                for depth in 0..thickness {
                                    blocks.push(
                                        center
                                            + axis_u * du
                                            + axis_v * dv
                                            + normal
                                                * depth
                                                * if mode == BrushMode::Erase { -1 } else { 1 },
                                    );
                                }
                            }
                        }
                    }
                }
            }
            (blocks, [1.0, 1.0, 1.0, 1.0], true, actual_center)
        }
        ToolKind::BuildersWand => {
            let blocks = creative.builder_plan.cells(world, raycast, creative.builder_wand, wand_face_limit(creative, world)).to_vec();
            let center = raycast.hit;
            (blocks, [0.28, 0.85, 1.0, 1.0], false, center)
        }
        ToolKind::DestructorWand => {
            let blocks = destructor_targets(creative, world, raycast);
            let center = raycast.hit;
            (blocks, [1.0, 0.05, 0.05, 1.0], false, center)
        }
        ToolKind::Grab => {
            // The held voxel while carrying, otherwise the aimed block.
            let center = world.sandbox.grip.map(|grip| grip.cell).or(raycast.hit);
            (center.into_iter().collect(), [0.45, 0.9, 1.0, 1.0], false, center)
        }
        ToolKind::ExplosiveWand => {
            let center = raycast.hit;
            let mut blocks = Vec::new();
            if let Some(center) = center {
                let radius = creative
                    .radius_cells(creative.explosion_radius, world.voxel_scale)
                    .max(1);
                blocks = sphere_cells(center, radius);
            }
            (blocks, [1.0, 0.38, 0.08, 1.0], false, center)
        }
    };

    let segments = if limit_preview {
        preview::boundary(creative, world.voxel_scale, raycast, &blocks)
    } else {
        Vec::new()
    };
    let total_cells = blocks.len();
    if limit_preview {
        blocks = cap_blocks(blocks, creative.preview_cap);
    }
    PreviewResult {
        blocks,
        segments,
        total_cells,
        color,
        invert_blend,
        center_block,
    }
}

pub fn blast_targets(c: &CreativeState, w: &World, ray: RaycastTarget) -> Vec<IVec3> {
    let mut cells = generate_preview(c, w, ray, false, true, false, true, false).blocks;
    if let Some(center) = ray.hit {
        cells.sort_unstable_by_key(|p| (*p - center).length_squared());
    }
    cells
}

/// Enumerate only occupied scanlines, retaining the original z/y/x order.
/// Allocate the exact payload once instead of repeatedly growing fine brushes.
fn sphere_cells(center: IVec3, radius: i32) -> Vec<IVec3> {
    let mut rows = Vec::with_capacity((2 * radius + 1).pow(2) as usize);
    let mut count = 0;
    for z in -radius..=radius {
        for y in -radius..=radius {
            let remaining = radius * radius - y * y - z * z;
            if remaining >= 0 {
                let half = (remaining as f64).sqrt() as i32;
                rows.push((y, z, half));
                count += (2 * half + 1) as usize;
            }
        }
    }
    let mut cells = Vec::with_capacity(count);
    for (y, z, half) in rows {
        cells.extend((-half..=half).map(|x| center + IVec3::new(x, y, z)));
    }
    cells
}

pub fn spell_blast_targets(scale: f32, point: Vec3, radius: f32) -> Vec<IVec3> {
    let center = (point / scale).floor().as_ivec3();
    let radius = (radius / scale).ceil().clamp(1.0, 32.0) as i32;
    let mut cells = sphere_cells(center, radius);
    cells.sort_unstable_by_key(|p| (*p - center).length_squared());
    cells
}

pub fn edit_blocks(
    creative: &CreativeState,
    world: &World,
    _player: &Player,
    raycast: RaycastTarget,
    place_pressed: bool,
    break_pressed: bool,
    preview_pressed: bool,
) -> Option<(BrushMode, Vec<IVec3>)> {
    if creative.pending_cells() > 0
        || (creative.tool != ToolKind::Hand
            && (creative.locked || !world.rules.mode.creative_tools())) {
        return None;
    }
    let mode = match creative.tool {
        ToolKind::Hand if place_pressed => Some(BrushMode::Place),
        ToolKind::Hand if break_pressed => Some(BrushMode::Erase),
        ToolKind::BuildersWand if place_pressed => Some(BrushMode::Place),
        ToolKind::DestructorWand if break_pressed => Some(BrushMode::Erase),
        ToolKind::Brush | ToolKind::AreaTool if place_pressed => Some(BrushMode::Place),
        ToolKind::Brush | ToolKind::AreaTool if break_pressed => Some(BrushMode::Erase),
        _ => None,
    }?;

    if creative.tool == ToolKind::BuildersWand {
        let cells = creative.builder_plan.cells(world, raycast, creative.builder_wand, wand_face_limit(creative, world));
        return Some((mode, cells.to_vec()));
    }
    let preview = generate_preview(
        creative,
        world,
        raycast,
        place_pressed,
        break_pressed,
        preview_pressed,
        true,
        false,
    );
    let mut targets = preview.blocks;
    if mode == BrushMode::Place {
        targets.retain(|&cell| {
            // Unloaded targets enter the existing budgeted admission queue.
            // Sampling all of them here stalls a fine-scale brush before its
            // first edit. Occupancy is checked again after admission, before
            // any inventory consumption or special placement side effects.
            world.resident_block(cell).is_none_or(|b| b.is_empty() || b.is_liquid())
        });
        // Body overlap is checked per block in `placement_traps_body` at commit,
        // where the block kind is known (torches may sit inside the body).
    }
    Some((mode, targets))
}

fn cap_blocks(mut blocks: Vec<IVec3>, cap: usize) -> Vec<IVec3> {
    if blocks.len() > cap {
        let length = blocks.len();
        blocks = (0..cap).map(|i| blocks[i * length / cap]).collect();
    }
    blocks
}

pub fn surface_targets(c: &CreativeState, world: &World, ray: RaycastTarget, build: bool) -> Vec<IVec3> {
    let area = wand_face_limit(c, world).min(MAX_TOOL_CELLS);
    // With metre sizing a course is a metre and the reach is in metres too,
    // so the brush builds the same structure at every voxel scale.
    let per_metre = if c.size_in_metres { world.voxel_scale.meters().recip().round().max(1.0) as i32 } else { 1 };
    let reach = FLATTEN_MAX_HEIGHT * per_metre;
    match (build, c.surface_fill) {
        (true, true) => level_fill(world, ray, area, MAX_TOOL_CELLS, reach),
        (true, false) => surface_raise(world, ray, area, i32::from(c.surface_courses) * per_metre, c.surface_hollow, MAX_TOOL_CELLS),
        (false, _) => flatten_cut(world, ray, area, MAX_TOOL_CELLS, reach),
    }
}

/// In-plane axes perpendicular to a unit face normal.
fn plane_axes(normal: IVec3) -> (IVec3, IVec3) {
    if normal.x != 0 { (IVec3::Y, IVec3::Z) } else if normal.y != 0 { (IVec3::X, IVec3::Z) } else { (IVec3::X, IVec3::Y) }
}

/// Ctrl+Shift build: fill a round footprint up to the clicked face's plane.
/// Each column fills the air run below the plane down to the first solid
/// block, deepest first so every block lands on support. Columns with no
/// floor within `FLATTEN_MAX_HEIGHT` (cliff drops, caves) are skipped
/// rather than hung in mid-air.
fn level_fill(world: &World, ray: RaycastTarget, max_columns: usize, max_cells: usize, reach: i32) -> Vec<IVec3> {
    let (Some(hit), Some(place)) = (ray.hit, ray.place) else { return Vec::new() };
    let normal = place - hit;
    if max_columns == 0 || normal.abs().element_sum() != 1 {
        return Vec::new();
    }
    let (u, v) = plane_axes(normal);
    let open = |b: BlockId| b.is_empty() || b.is_liquid();
    let radius = ((max_columns as f32) / std::f32::consts::PI).sqrt().ceil() as i32;
    let mut ring: Vec<(i32, i32)> = (-radius..=radius)
        .flat_map(|a| (-radius..=radius).map(move |b| (a, b)))
        .collect();
    ring.sort_by_key(|&(a, b)| (a * a + b * b, a, b));
    ring.truncate(max_columns);
    let mut out = Vec::new();
    let mut column = Vec::new();
    for (a, b) in ring {
        let top = hit + u * a + v * b;
        column.clear();
        let mut floor = false;
        for k in 0..reach {
            let cell = top - normal * k;
            if !open(world.get(cell)) {
                floor = true;
                break;
            }
            column.push(cell);
        }
        if !floor || out.len() + column.len() > max_cells {
            continue;
        }
        out.extend(column.iter().rev());
    }
    out
}

pub const MAX_SURFACE_COURSES: u8 = 16;

impl CreativeState {
    pub fn adjust_surface_courses(&mut self, dir: i32) {
        self.surface_courses = (i32::from(self.surface_courses) + dir).clamp(1, i32::from(MAX_SURFACE_COURSES)) as u8;
    }
}

/// Ctrl raise: stack `courses` layers on the matching-material patch, one
/// whole course before the next so each block lands on the one below. A
/// column stops at its first occupied cell. `hollow` keeps only the patch
/// rim, so a round patch becomes a ring wall.
fn surface_raise(world: &World, ray: RaycastTarget, area: usize, courses: i32, hollow: bool, max_cells: usize) -> Vec<IVec3> {
    let (Some(hit), Some(place)) = (ray.hit, ray.place) else { return Vec::new() };
    let normal = place - hit;
    let mut base = surface_patch(world, ray, false, area);
    if hollow && base.len() > 1 {
        let set: HashSet<IVec3> = base.iter().copied().collect();
        let (u, v) = plane_axes(normal);
        let inside = |q: IVec3| set.contains(&q) || set.contains(&(q + normal)) || set.contains(&(q - normal));
        base.retain(|&p| [u, -u, v, -v].iter().any(|&d| !inside(p + d)));
    }
    let open = |b: BlockId| b.is_empty() || b.is_liquid();
    let mut alive = vec![true; base.len()];
    let mut out = Vec::new();
    for k in 1..=courses.max(1) {
        for (p, live) in base.iter().zip(alive.iter_mut()) {
            if !*live || out.len() >= max_cells {
                continue;
            }
            let cell = *p + normal * k;
            if open(world.get(cell)) { out.push(cell); } else { *live = false; }
        }
    }
    out
}

/// Tallest run a flatten cut removes above one footprint column.
const FLATTEN_MAX_HEIGHT: i32 = 32;

/// Ctrl erase: level a round footprint to the clicked face's plane. Each
/// column loses the solid run standing directly on the plane (hills, walls,
/// trunks); material behind an air gap, like a ceiling, is left alone. The
/// footprint spreads only over columns whose plane cell is solid, nearest
/// first, up to `max_columns`, so it stops at cliff edges and holes.
fn flatten_cut(world: &World, ray: RaycastTarget, max_columns: usize, max_cells: usize, reach: i32) -> Vec<IVec3> {
    use std::cmp::Reverse;
    use std::collections::BinaryHeap;
    let (Some(hit), Some(place)) = (ray.hit, ray.place) else { return Vec::new() };
    let normal = place - hit;
    if max_columns == 0 || normal.abs().element_sum() != 1 {
        return Vec::new();
    }
    // Two in-plane axes perpendicular to the face normal.
    let (u, v) = plane_axes(normal);
    let solid = |b: BlockId| !b.is_empty() && !b.is_liquid();
    let mut visited = HashSet::new();
    let mut heap = BinaryHeap::new();
    let mut out = Vec::new();
    let mut columns = 0usize;
    visited.insert((0i32, 0i32));
    heap.push(Reverse((0i32, 0i32, 0i32)));
    while let Some(Reverse((_, a, b))) = heap.pop() {
        if columns >= max_columns || out.len() >= max_cells {
            break;
        }
        columns += 1;
        let base = hit + u * a + v * b;
        for k in 1..=reach {
            let cell = base + normal * k;
            if !solid(world.get(cell)) || out.len() >= max_cells {
                break;
            }
            out.push(cell);
        }
        for db in -1..=1 {
            for da in -1..=1 {
                let (na, nb) = (a + da, b + db);
                if visited.insert((na, nb)) && solid(world.get(hit + u * na + v * nb)) {
                    heap.push(Reverse((na * na + nb * nb, na, nb)));
                }
            }
        }
    }
    out
}

/// Ctrl build brush: a round patch nearest-first around the hit that follows
/// the exposed surface over steps and slopes, instead of one flat plane.
/// It rests only on the clicked material, so clicking the top of a laid
/// outline raises that outline one course without spilling onto the ground.
fn surface_patch(world: &World, ray: RaycastTarget, build: bool, max_blocks: usize) -> Vec<IVec3> {
    use std::cmp::Reverse;
    use std::collections::BinaryHeap;
    let (Some(hit), Some(place)) = (ray.hit, ray.place) else { return Vec::new() };
    let normal = place - hit;
    if max_blocks == 0 || normal.abs().element_sum() != 1 {
        return Vec::new();
    }
    let source = world.get(hit);
    if source.is_empty() || source.is_liquid() {
        return Vec::new();
    }
    let accepts = |b: BlockId| b == source;
    let exposed = |p: IVec3| {
        let front = world.get(p + normal);
        front.is_empty() || front.is_liquid()
    };
    let search_budget = max_blocks.saturating_mul(8);
    let mut visited = HashSet::new();
    let mut heap = BinaryHeap::new();
    let mut out = Vec::with_capacity(max_blocks);
    visited.insert(hit);
    heap.push(Reverse((0i32, hit.x, hit.y, hit.z)));
    while let Some(Reverse((_, x, y, z))) = heap.pop() {
        if out.len() >= max_blocks {
            break;
        }
        let p = IVec3::new(x, y, z);
        out.push(if build { p + normal } else { p });
        if visited.len() > search_budget {
            continue;
        }
        for dz in -1..=1 {
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let next = p + IVec3::new(dx, dy, dz);
                    if visited.insert(next) && accepts(world.get(next)) && exposed(next) {
                        heap.push(Reverse(((next - hit).length_squared(), next.x, next.y, next.z)));
                    }
                }
            }
        }
    }
    out
}

fn wand_face_limit(c: &CreativeState, world: &World) -> usize {
    let area_scale = if c.size_in_metres { world.voxel_scale.meters().recip().powi(2) } else { 1.0 };
    (c.wand_max_blocks as f32 * area_scale) as usize
}

fn destructor_targets(c: &CreativeState, world: &World, ray: RaycastTarget) -> Vec<IVec3> {
    let thickness = c.thickness_cells(1, world.voxel_scale);
    let count = wand_face_limit(c, world).min(MAX_TOOL_CELLS / thickness as usize);
    let normal = match (ray.hit, ray.place) {
        (Some(h), Some(p)) => p - h,
        _ => return Vec::new(),
    };
    let mut out = Vec::new();
    for p in preview_wand_blocks(world, ray, false, count) {
        for depth in 0..thickness {
            out.push(p - normal * depth);
        }
    }
    out
}
fn preview_wand_blocks(
    world: &World,
    raycast: RaycastTarget,
    build_mode: bool,
    max_blocks: usize,
) -> Vec<IVec3> {
    if max_blocks == 0 {
        return Vec::new();
    }
    let Some(hit) = raycast.hit else {
        return Vec::new();
    };
    let Some(place) = raycast.place else {
        return Vec::new();
    };
    let normal = place - hit;
    if normal == IVec3::ZERO {
        return Vec::new();
    }

    let source_mat = world.get(hit);
    if source_mat == BlockId::Air {
        return Vec::new();
    }

    let axis = if normal.x != 0 {
        0
    } else if normal.y != 0 {
        1
    } else {
        2
    };

    let mut visited = HashSet::new();
    let mut queue = VecDeque::new();
    let mut out = Vec::new();
    // Cap traversal separately from output count so blocked faces cannot flood-fill
    // across an effectively unbounded support plane.
    let search_budget = max_blocks.saturating_mul(16).max(max_blocks);
    let mut supports = 1;
    queue.push_back(hit);
    visited.insert(hit);

    while let Some(p) = queue.pop_front() {
        if out.len() >= max_blocks || supports > search_budget {
            break;
        }

        let target = if build_mode { p + normal } else { p };
        let front = world.get(p + normal);
        let exposed = front.is_empty() || front.is_liquid();
        if exposed
        {
            out.push(target);
        }

        for dir in [
            IVec3::X,
            -IVec3::X,
            IVec3::Y,
            -IVec3::Y,
            IVec3::Z,
            -IVec3::Z,
        ] {
            if dir[axis] != 0 {
                continue;
            }
            let next = p + dir;
            if !visited.insert(next) || world.get(next) != source_mat {
                continue;
            }
            supports += 1;
            queue.push_back(next);
        }
    }

    out
}

/// True when `block` placed at `cell` would trap the body in `min..max`.
/// Torches and ladder-like thin blocks have no collision, so they never trap.
pub(crate) fn placement_traps_body(block: BlockId, cell: IVec3, min: Vec3, max: Vec3) -> bool {
    !(block.is_torch() || engine_content::thin::is_climbable(block))
        && block_overlaps_aabb(cell, min, max)
}

/// Lift that seats the body on top of `cell` when the block only fills its feet.
///
/// Pillaring places a block under a jumping body; requiring the feet to clear
/// the whole cell first left a window of a few frames at the jump apex. A lift
/// of at most one cell into free space is a step up, not a trap.
pub(crate) fn pillar_lift(world: &World, player: &Player, cell: IVec3) -> Option<f32> {
    if player.up_dir().y < 0.999 {
        return None;
    }
    let (min, max) = player.bounds(world.voxel_scale);
    let lift = (cell.y + 1) as f32 - min.y;
    let column = min.x < (cell.x + 1) as f32 && max.x > cell.x as f32
        && min.z < (cell.z + 1) as f32 && max.z > cell.z as f32;
    if !column || lift <= 0.0 || lift > 1.0 {
        return None;
    }
    let (lo, hi) = player_aabb(player.pos + Vec3::Y * lift, world.voxel_scale, player.scale, player.crouch_t);
    (!crate::world::collides_world(world, lo, hi)).then_some(lift)
}

/// Moves the body up by `lift` cells without a camera jump.
pub(crate) fn apply_pillar_lift(player: &mut Player, lift: f32, voxel_meters: f32) {
    player.pos.y += lift;
    player.precise_pos.y += lift as f64;
    player.vel.y = player.vel.y.max(0.0);
    player.step_camera_offset -= lift * voxel_meters;
}

pub(crate) fn block_overlaps_aabb(block: IVec3, min: Vec3, max: Vec3) -> bool {
    let block_min = block.as_vec3();
    let block_max = block_min + Vec3::ONE;
    min.x < block_max.x
        && max.x > block_min.x
        && min.y < block_max.y
        && max.y > block_min.y
        && min.z < block_max.z
        && max.z > block_min.z
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pillar_place_lifts_body_only_with_headroom() {
        let mut world = World::new(
            crate::world::WorldType::Superflat,
            crate::fluid::VoxelScalePreset::OneMeter,
        );
        let mut player = Player::new();
        player.pos = Vec3::new(0.5, 300.4, 0.5);
        player.precise_pos = player.pos.as_dvec3();
        let feet = IVec3::new(0, 300, 0);
        let lift = pillar_lift(&world, &player, feet).expect("free headroom lifts");
        assert!((lift - 0.6).abs() < 1e-4);
        assert_eq!(pillar_lift(&world, &player, IVec3::new(0, 301, 0)), None);
        assert_eq!(pillar_lift(&world, &player, IVec3::new(1, 300, 0)), None);
        world.set(IVec3::new(0, 302, 0), BlockId::Stone);
        assert_eq!(pillar_lift(&world, &player, feet), None);
    }

    #[test]
    fn hand_targets_single_place_block() {
        let creative = CreativeState::default();
        let preview = generate_preview(
            &creative,
            &World::new(
                crate::world::WorldType::Superflat,
                crate::fluid::VoxelScalePreset::OneMeter,
            ),
            RaycastTarget {
                hit: Some(IVec3::new(4, 5, 6)),
                place: Some(IVec3::new(4, 6, 6)),
            },
            true,
            false,
            false,
            false,
            false,
        );
        assert_eq!(preview.blocks, vec![IVec3::new(4, 6, 6)]);
    }

    /// The click path end to end: preview target, queued stroke, drained
    /// stroke, harvest. A stuck queue front used to refuse every later click.
    #[test]
    fn queued_break_reaches_the_world_and_frees_the_queue() {
        let mut world = World::with_seed(
            crate::world::WorldType::Hills,
            crate::fluid::VoxelScalePreset::OneMeter,
            7,
        );
        let cfg = world.sample_config();
        let spawn = crate::world::suggested_spawn(&cfg).expect("hills spawn");
        let column = IVec3::new(
            (spawn.x + 20.0).floor() as i32,
            (spawn.y - 1.0).floor() as i32,
            (spawn.z + 20.0).floor() as i32,
        );
        let cell = (0..=8)
            .map(|dy| column - IVec3::Y * dy)
            .find(|&p| world.get(p) != BlockId::Air)
            .expect("ground under the probe column");
        assert!(!world.get(cell).is_liquid());

        let mut creative = CreativeState::default();
        let player = Player::new();
        let ray = RaycastTarget { hit: Some(cell), place: Some(cell + IVec3::Y) };
        let (mode, targets) = edit_blocks(&creative, &world, &player, ray, false, true, false)
            .expect("hand erase targets");
        assert_eq!(mode, BrushMode::Erase);
        assert!(targets.contains(&cell), "preview misses the aimed block: {targets:?}");

        // What `WorldSimulation::prepare_tool_edit` does before the drain: the
        // edited chunk must be resident or `harvest` refuses the write.
        assert!(world.admit_edit_chunk(crate::world::chunk_coord_from_world_block(cell)));

        creative.queue_edit(&world, mode, BlockId::Air, targets);
        let (mut blocks, mut chunks) = (HashSet::new(), HashSet::new());
        while let Some((mode, p, _)) = creative.next_edit(cfg) {
            if mode == BrushMode::Erase {
                crate::world::expedition::harvest(&mut world, p, &mut blocks, &mut chunks);
            }
        }
        assert_eq!(world.get(cell), BlockId::Air);
        assert_eq!(creative.pending_cells(), 0, "the stroke queue must drain");
    }

    #[test]
    fn hotbar_selection_cycles_within_slot_count() {
        let mut creative = CreativeState::default();
        creative.selected_slot = HOTBAR_SLOTS - 1;
        creative.cycle_hotbar_slot(1);
        assert_eq!(creative.selected_slot, 0);
    }

    #[test]
    fn builder_wand_limits_search_on_blocked_superflat_surface() {
        let world = World::new(
            crate::world::WorldType::Superflat,
            crate::fluid::VoxelScalePreset::OneMeter,
        );
        let stone_y = 0;
        let blocks = preview_wand_blocks(
            &world,
            RaycastTarget {
                hit: Some(IVec3::new(0, stone_y, 0)),
                place: Some(IVec3::new(1, stone_y, 0)),
            },
            true,
            64,
        );
        assert!(blocks.is_empty());
    }

    #[test]
    fn assigning_hotbar_slot_updates_selected_block() {
        let mut creative = CreativeState::default();
        creative.assign_hotbar_slot(2, BlockId::Torch);
        assert_eq!(creative.selected_slot, 2);
        assert_eq!(creative.selected_block(), BlockId::Torch);
    }
}
