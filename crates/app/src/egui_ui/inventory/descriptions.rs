//! Shared copy presentation for inventory slots, recipes and creative items.
use super::Item;

pub(super) fn details(ui: &mut egui::Ui, item: Item) {
    super::super::description_copy::item(ui, item);
    // Holding Shift over an item examines it; the scan log is session memory
    // and never counts as demonstrated (C-S1).
    if expanded(ui) {
        let id = egui::Id::new("observed_scan_log");
        let name = item.name();
        let receipt = ui.data_mut(|data| {
            data.get_temp_mut_or_default::<engine_content::descriptions::Observed>(id).scan(&name)
        });
        ui.label(egui::RichText::new(receipt).size(12.0).weak());
    }
}

pub(super) fn expanded(ui: &egui::Ui) -> bool {
    ui.input(|input| input.modifiers.shift)
}
