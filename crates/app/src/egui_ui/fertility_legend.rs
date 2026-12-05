//! Legend for the fertility analysis view (F7): a smooth barren-to-fertile bar
//! and the reading for the ground underfoot.

use egui::{Align2, Color32, Pos2, Rect, Sense, Vec2};

use super::presentation;

const BARREN: Color32 = Color32::from_rgb(217, 31, 20);
const NEUTRAL: Color32 = Color32::from_rgb(128, 128, 128);
const FERTILE: Color32 = Color32::from_rgb(31, 204, 46);

pub(super) fn draw(ctx: &egui::Context, here: Option<f32>) {
    egui::Area::new(egui::Id::new("fertility_legend"))
        .anchor(Align2::LEFT_BOTTOM, [16.0, -16.0])
        .interactable(false)
        .show(ctx, |ui| {
            presentation::hud_frame(ui.ctx()).show(ui, |ui| {
                ui.label("Fertility");
                let (rect, _) = ui.allocate_exact_size(Vec2::new(180.0, 10.0), Sense::hover());
                // Two vertex-coloured quads: one continuous gradient, no bands.
                let mut mesh = egui::Mesh::default();
                let mid = rect.center().x;
                for (x0, x1, c0, c1) in [(rect.left(), mid, BARREN, NEUTRAL), (mid, rect.right(), NEUTRAL, FERTILE)] {
                    let base = mesh.vertices.len() as u32;
                    for (pos, colour) in [
                        (Pos2::new(x0, rect.top()), c0),
                        (Pos2::new(x1, rect.top()), c1),
                        (Pos2::new(x1, rect.bottom()), c1),
                        (Pos2::new(x0, rect.bottom()), c0),
                    ] {
                        mesh.colored_vertex(pos, colour);
                    }
                    mesh.add_triangle(base, base + 1, base + 2);
                    mesh.add_triangle(base, base + 2, base + 3);
                }
                ui.painter().add(mesh);
                if let Some(f) = here {
                    let x = rect.left() + rect.width() * f.clamp(0.0, 1.0);
                    let marker = Rect::from_center_size(Pos2::new(x, rect.center().y), Vec2::new(2.0, 14.0));
                    ui.painter().rect_filled(marker, 0.0, Color32::WHITE);
                }
                ui.horizontal(|ui| {
                    ui.small("Barren");
                    ui.add_space(ui.available_width() - 40.0);
                    ui.small("Fertile");
                });
                let word = here.map_or("None", crate::fertility::fertility_word);
                ui.label(format!("Ground: {word}"));
            });
        });
}
