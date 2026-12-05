//! Crop readings (growth, forecast, soil fit, limiting factor) as lines inside the
//! look-at card, and the field summary shown with the fertility view (F7). Data
//! comes from `farming::agronomy`.

use egui::{Align2, Color32, RichText};

use super::look_at::{label_text, row};
use super::presentation::{self, MUTED, PAPER};
use crate::world::farming::agronomy::{Reading, Summary};

const GOOD: Color32 = Color32::from_rgb(110, 200, 110);
const FAIR: Color32 = Color32::from_rgb(220, 200, 90);
const POOR: Color32 = Color32::from_rgb(225, 95, 80);

fn fit_colour(per_mille: u32) -> Color32 {
    match per_mille {
        900.. => GOOD,
        650..900 => FAIR,
        _ => POOR,
    }
}

fn pct(v: f32) -> String {
    format!("{:.0}%", v.clamp(0.0, 1.0) * 100.0)
}

/// Crop and soil lines under the look-at header. They used to be a second card
/// at the crosshair that named the soil while the look-at card named the block.
pub(super) fn lines(ui: &mut egui::Ui, r: &Reading) {
    let shift = ui.input(|i| i.modifiers.shift);
    let name = r.crop.map_or("Tilled Soil", |c| c.display_name());
    if r.candidate {
        let (word, colour) = match (r.limit, r.fit) {
            (Some(crate::world::farming::agronomy::Limit::WrongSoil), _) => ("Cannot Grow", POOR),
            (_, Some(f)) if f.scale_per_mille >= 900 => ("Good Here", GOOD),
            (_, Some(f)) if f.scale_per_mille >= 650 => ("Fair Here", FAIR),
            (_, Some(_)) => ("Poor Here", POOR),
            (Some(_), None) => ("Stalls Here", POOR),
            (None, None) => ("Grows Here", GOOD),
        };
        row(ui, name, word, colour);
    } else if r.crop.is_some() {
        let (state, colour) = if r.ready {
            ("Ready".to_owned(), GOOD)
        } else if r.stalled {
            ("Stalled".to_owned(), POOR)
        } else {
            (pct(r.growth), PAPER)
        };
        row(ui, name, &state, colour);
        if !r.ready {
            let width = ui.available_width();
            let (bar, _) = ui.allocate_exact_size(egui::vec2(width, 3.0), egui::Sense::hover());
            ui.painter().rect_filled(bar, 0.0, Color32::from_gray(40));
            let mut fill = bar;
            fill.set_width(bar.width() * r.growth.clamp(0.0, 1.0));
            ui.painter().rect_filled(fill, 0.0, if r.stalled { POOR } else { GOOD });
        }
        if let Some(d) = r.eta_days {
            row(ui, "Ripe In", &format!("{d:.1} d"), MUTED);
        }
    } else {
        ui.label(label_text(ui, name).color(PAPER));
    }
    row(ui, "Fertility", &pct(r.soil.fertility), PAPER);
    row(ui, "Moisture", r.soil.moisture.word(), PAPER);
    if let Some(f) = r.fit.map(|f| f.scale_per_mille) {
        row(ui, "Growth Rate", &format!("{}%", f / 10), fit_colour(f));
    }
    if let Some(l) = r.limit.filter(|_| !r.ready) {
        row(ui, "Limit", l.word(), POOR);
    }
    if shift {
        row(ui, "N · P · K", &format!("{} · {} · {}", pct(r.soil.n), pct(r.soil.p), pct(r.soil.k)), MUTED);
        row(ui, "pH", &format!("{:.1}", r.soil.ph), MUTED);
        row(ui, "Same Crop Nearby", &r.soil.same_crop.to_string(), MUTED);
        row(ui, "Crops Nearby", &r.soil.distinct_crops.to_string(), MUTED);
    }
}

/// Field totals within reach, under the fertility legend.
pub(super) fn draw_summary(ctx: &egui::Context, s: &Summary) {
    if s.plots == 0 {
        return;
    }
    egui::Area::new(egui::Id::new("field_summary"))
        .anchor(Align2::LEFT_BOTTOM, [16.0, -120.0])
        .interactable(false)
        .show(ctx, |ui| {
            presentation::hud_frame(ui.ctx()).show(ui, |ui| {
                ui.label("Field");
                ui.label(format!("Plots: {} · Ready: {} · Stalled: {}", s.plots, s.ready, s.stalled));
                ui.label(format!("Mean Growth: {}", pct(s.mean_growth)));
                ui.label(
                    RichText::new(format!("Soil Fit: {:.0}%", s.mean_fit * 100.0))
                        .color(fit_colour((s.mean_fit * 1000.0) as u32)),
                );
                ui.label(format!("Yield Forecast: {:.0} items", s.yield_forecast));
                if let Some(d) = s.soonest_days {
                    ui.label(format!("Next Ripe: {d:.1} d"));
                }
                if let Some((l, n)) = s.top_limit {
                    ui.label(RichText::new(format!("Limit: {} · {n} plots", l.word())).color(POOR));
                }
            });
        });
}
