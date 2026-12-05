//! Controls screen: camera comfort scales and the rebindable action table.

use crate::keybinds::{self, Action, Bindings, SLOTS};
use egui::RichText;

pub(super) fn comfort(ui: &mut egui::Ui) {
    let mut motion = crate::comfort::camera_motion_percent();
    if ui.add(egui::Slider::new(&mut motion, 0..=100).suffix("%").text("Camera Motion")).changed() {
        crate::comfort::set_camera_motion_percent(motion);
    }
    let mut fov = crate::comfort::fov_effects_percent();
    if ui.add(egui::Slider::new(&mut fov, 0..=100).suffix("%").text("FOV Effects")).changed() {
        crate::comfort::set_fov_effects_percent(fov);
    }
    let mut flash = crate::comfort::flash_percent();
    if ui.add(egui::Slider::new(&mut flash, 0..=100).suffix("%").text("Flash Strength")).changed() {
        crate::comfort::set_flash_percent(flash);
    }
    let mut zoom_toggle = crate::comfort::zoom_toggle();
    if ui.checkbox(&mut zoom_toggle, "Toggle Zoom").changed() {
        crate::comfort::set_zoom_toggle(zoom_toggle);
    }
    let mut dim = crate::comfort::low_mana_wand_dim();
    if ui.checkbox(&mut dim, "Dim wand at low mana").changed() {
        crate::comfort::set_low_mana_wand_dim(dim);
    }
    let mut sprint_toggle = crate::comfort::sprint_toggle();
    if ui.checkbox(&mut sprint_toggle, "Toggle Sprint").changed() {
        crate::comfort::set_sprint_toggle(sprint_toggle);
    }
    let mut safe_palette = crate::comfort::safe_palette();
    if ui.checkbox(&mut safe_palette, "Colour-Blind Palette").changed() {
        crate::comfort::set_safe_palette(safe_palette);
    }
    let mut sneak_toggle = crate::comfort::sneak_toggle();
    if ui.checkbox(&mut sneak_toggle, "Toggle Sneak").changed() {
        crate::comfort::set_sneak_toggle(sneak_toggle);
    }
    let mut item_sway = crate::comfort::moving_item_sway();
    if ui.checkbox(&mut item_sway, "Held Item Sway").changed() {
        crate::comfort::set_moving_item_sway(item_sway);
    }
    let mut fail_pose = crate::comfort::wand_failed_cast_pose();
    if ui.checkbox(&mut fail_pose, "Recoil on refused cast").changed() {
        crate::comfort::set_wand_failed_cast_pose(fail_pose);
    }
    let mut emote_pose = crate::mesh::models::wand_pose::emote_hand_pose_state().0;
    if ui.checkbox(&mut emote_pose, "Hand gesture on emotes").changed() {
        crate::mesh::models::wand_pose::set_emote_hand_pose(emote_pose);
    }
    let mut light_work = crate::render::light_background_work();
    if ui.checkbox(&mut light_work, "Limit background work on slow CPUs").changed() {
        crate::render::set_light_background_work(light_work);
        crate::render::set_cloud_layer_skip(light_work);
        crate::render::set_mesh_planner_core_cap(light_work);
    }
    let mut near_fine = crate::render::near_fine_first();
    if ui.checkbox(&mut near_fine, "Sharpen nearby terrain first").changed() {
        crate::render::set_near_fine_first(near_fine);
    }
    let mut hover_card =crate::comfort::machine_hover_card();
    if ui.checkbox(&mut hover_card, "Machine details on hover").changed() {
        crate::comfort::set_machine_hover_card(hover_card);
    }
    let mut fixed_chart = crate::world::orbital::passes::orbital_pass_unit_flag();
    if ui
        .checkbox(&mut fixed_chart, "Fixed orbit chart budget")
        .on_hover_text("Limits orbit chart updates by a set count each frame instead of by elapsed time.")
        .changed()
    {
        crate::world::orbital::passes::set_orbital_pass_unit_budget(fixed_chart);
    }
    let mut temp_trend =crate::comfort::look_at_temperature_trend();
    if ui
        .checkbox(&mut temp_trend, "Show temperature trend when looking")
        .on_hover_text("Shows whether the targeted cell is warming or cooling, in °C per minute.")
        .changed()
    {
        crate::comfort::set_look_at_temperature_trend(temp_trend);
    }
    let mut deck_marks = crate::comfort::wand_deck_marks();
    if ui.checkbox(&mut deck_marks, "Show spell order on wand").changed() {
        crate::comfort::set_wand_deck_marks(deck_marks);
    }
    let mut draws = crate::world::adventure::wands::wand_draw_budget();
    if ui
        .add(egui::Slider::new(&mut draws, 0..=64).text("Most draws per cast"))
        .on_hover_text("Most cards one cast may draw. 0 means no limit.")
        .changed()
    {
        crate::world::adventure::wands::set_wand_draw_budget(draws);
    }
    let mut cost_recoil = crate::comfort::wand_recoil_by_cost();
    if ui.checkbox(&mut cost_recoil, "Recoil scales with mana cost").changed() {
        crate::comfort::set_wand_recoil_by_cost(cost_recoil);
    }
    let mut hold_sway = crate::comfort::wand_cast_hold_sway();
    if ui.checkbox(&mut hold_sway, "Wand sway while casting").changed() {
        crate::comfort::set_wand_cast_hold_sway(hold_sway);
    }
    let mut rapid_heat =crate::comfort::rapid_fire_heat();
    if ui.checkbox(&mut rapid_heat, "Wand Tip Glow Buildup").changed() {
        crate::comfort::set_rapid_fire_heat(rapid_heat);
    }
    let mut subtitles =super::subtitles::enabled();
    if ui.checkbox(&mut subtitles, "Subtitles").changed() {
        super::subtitles::set_enabled(subtitles);
    }
    let mut guide_tab = crate::world::guidebook::tab_enabled();
    if ui.checkbox(&mut guide_tab, "Guide Tab").changed() {
        crate::world::guidebook::set_tab_enabled(guide_tab);
    }
    let mut guide_notices = crate::world::guidebook::notice_enabled();
    if ui.checkbox(&mut guide_notices, "Guide Notices").changed() {
        crate::world::guidebook::set_notice_enabled(guide_notices);
    }
    let mut chisel_shapes = crate::world::chisel::shapes_enabled();
    if ui.checkbox(&mut chisel_shapes, "Chisel Shapes").changed() {
        crate::world::chisel::set_shapes_enabled(chisel_shapes);
    }
    let mut sequence_list = crate::world::factory::chips::sequence::list_enabled();
    if ui.checkbox(&mut sequence_list, "Utility Sequences").changed() {
        crate::world::factory::chips::sequence::set_list_enabled(sequence_list);
    }
}

fn matches(action: Action, bindings: &Bindings, needle: &str) -> bool {
    needle.is_empty()
        || action.label().to_lowercase().contains(needle)
        || action.group().to_lowercase().contains(needle)
        || bindings.slots(action).iter().flatten().any(|b| b.label().to_lowercase().contains(needle))
}

pub(super) fn bindings(ui: &mut egui::Ui) {
    keybinds::refresh_capture();
    let search_id = egui::Id::new("keybind_search");
    let mut search: String = ui.ctx().data_mut(|d| d.get_temp(search_id).unwrap_or_default());
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(&mut search).hint_text("Search").desired_width(180.0));
        if ui.button(crate::text::tr("ui.common.reset", "Reset")).clicked() {
            keybinds::cancel_capture();
            keybinds::apply(Bindings::defaults());
        }
    });
    ui.ctx().data_mut(|d| d.insert_temp(search_id, search.clone()));
    if let Some(status) = keybinds::status() {
        ui.label(RichText::new(status).small());
    }
    let current = keybinds::current();
    let defaults = Bindings::defaults();
    let capture = keybinds::capturing();
    let needle = search.trim().to_lowercase();
    let accent = ui.visuals().selection.bg_fill;
    let mut group = "";
    egui::Grid::new("keybind_grid").num_columns(1 + SLOTS).striped(true).show(ui, |ui| {
        for &action in Action::ALL {
            if !matches(action, &current, &needle) {
                continue;
            }
            if action.group() != group {
                group = action.group();
                ui.label(RichText::new(group).strong());
                ui.end_row();
            }
            let label = RichText::new(action.label());
            ui.label(if current.slots(action) == defaults.slots(action) { label } else { label.color(accent) });
            for (slot, binding) in current.slots(action).into_iter().enumerate() {
                let text = if capture == Some((action, slot)) {
                    RichText::new("Listening").strong()
                } else {
                    binding.map_or_else(|| RichText::new("Unbound").weak(), |b| RichText::new(format!("[{}]", b.label())))
                };
                let response = ui
                    .add(egui::Button::new(text).min_size(egui::vec2(104.0, 0.0)))
                    .on_hover_text("[RMB] Clear");
                if response.clicked() {
                    keybinds::begin_capture(action, slot);
                }
                if response.secondary_clicked() {
                    let mut next = current.clone();
                    next.assign(action, slot, None);
                    keybinds::apply(next);
                }
            }
            ui.end_row();
        }
    });
}
