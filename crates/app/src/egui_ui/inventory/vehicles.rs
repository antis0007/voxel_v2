//! Creative palette page that summons vehicles in front of the player.
//! Summoning goes through `UiAction::SpawnVehicle`; the game loop does the spawn.
use crate::egui_ui::UiAction;
use crate::vehicle::VehicleKind;

pub(super) fn page(ui: &mut egui::Ui, action: &mut UiAction) {
    ui.label("Click a vehicle to summon it ahead of you. Interact boards the nearest one.");
    ui.label("Deploy, cycle and seat keys are set under Controls.");
    ui.add_space(6.0);
    for kind in VehicleKind::ALL {
        if ui.add_sized([ui.available_width(), 34.0], egui::Button::new(kind.label())).clicked() {
            *action = UiAction::SpawnVehicle(kind);
        }
    }
}
