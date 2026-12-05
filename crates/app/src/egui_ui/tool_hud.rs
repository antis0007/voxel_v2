//! Compact, non-interactive tool readout. Detailed controls live in B / Q.
use super::presentation;
use crate::creative::{CreativeState, ToolKind};
use egui::{Align2, Color32, FontId, Stroke, pos2, vec2};

pub fn traversal(ctx: &egui::Context, player: &crate::player::Player, voxel_meters: f32) {
    let t = &player.traversal;
    let charge = t.sling_charge();
    let readout = if charge > 0.0 {
        let label = if t.sling_air_used {
            "Air release spent".to_owned()
        } else if charge >= 1.0 {
            "Full stretch".to_owned()
        } else {
            format!("Stretch {:.0}%", charge * 100.0)
        };
        Some((charge, label))
    } else if t.thrust || t.hover {
        if t.jet == 1 { Some((t.fuel_seconds / crate::player::traversal::BURN_SECONDS,
            format!("Fuel: {:.1} s", t.fuel_seconds))) }
        else { Some((t.charge_fe / crate::player::traversal::CHARGE_CAPACITY,
            format!("Charge: {:.0} FE", t.charge_fe))) }
    } else if t.attached {
        let count = t.contacts.iter().flatten().count();
        Some((count as f32 / 8.0, format!("Grip: {count}/8")))
    } else if player.glide.deployed {
        let speed=player.vel.length()*voxel_meters;
        Some(((speed/45.0).clamp(0.0,1.0),format!("Glide: {speed:.1} m/s")))
    } else { None };
    if let Some((fraction, text)) = readout {
        egui::Area::new(egui::Id::new("traversal_meter"))
            .anchor(Align2::CENTER_BOTTOM, [0.0, -148.0]).interactable(false)
            .show(ctx, |ui| { ui.add(egui::ProgressBar::new(fraction).desired_width(160.0).text(text)); });
    }
}

#[derive(Default)]
pub struct Feedback {
    pub surface_mode: Option<crate::creative::BrushMode>,
    pub material_budget: Option<u32>,
    pub distance_m: Option<f32>,
    pub out_of_range: bool,
    pub air_placement: bool,
    pub total_cells: usize,
    pub visible_cells: usize,
    pub placement_held: bool,
    /// Survival break held on the aimed cell, 0..1.
    pub break_progress: Option<f32>,
    /// Tier the aimed cell needs when the held tool is below it.
    pub break_requires: Option<u8>,
    /// Charged heavy swing preview: dig radius in metres and the most energy it may drain.
    pub break_area: Option<(f32, Option<u32>)>,
}

impl Feedback {
    pub fn color(&self) -> Color32 {
        if self
            .material_budget
            .is_some_and(|n| (n as usize) < self.total_cells)
        {
            presentation::AMBER
        } else if self.air_placement {
            Color32::from_rgb(100, 215, 245)
        } else if self.out_of_range {
            presentation::AMBER
        } else if self.total_cells > 0 {
            Color32::from_rgb(150, 220, 180)
        } else {
            presentation::MUTED
        }
    }
}

/// `top` clears the compass label and, when shown, the minimap above.
pub fn draw(ctx: &egui::Context, tool: &CreativeState, feedback: &Feedback, top: f32) {
    egui::Area::new(egui::Id::new("tool_telemetry"))
        .anchor(Align2::RIGHT_TOP, [-12.0, top])
        .interactable(false)
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(220.0, 80.0), egui::Sense::hover());
            let p = ui.painter();
            p.rect_filled(rect, 0.0, super::grimoire::LEATHER);
            super::grimoire::binding(p, rect, false);
            let left = rect.left() + 10.0;
            let right = rect.right() - 10.0;
            let top = rect.top();
            let color = feedback.color();
            let builder = tool.tool == ToolKind::BuildersWand;
            p.text(
                pos2(left, top + 9.0),
                Align2::LEFT_TOP,
                match feedback.surface_mode {
                    Some(crate::creative::BrushMode::Place) if tool.surface_fill => "Fill to level",
                    Some(crate::creative::BrushMode::Place) if tool.surface_hollow => "Raise ring",
                    Some(crate::creative::BrushMode::Place) => "Raise course",
                    Some(crate::creative::BrushMode::Erase) => "Flatten",
                    None => tool.tool.label(),
                },
                FontId::proportional(12.0),
                presentation::PAPER,
            );
            if !builder {
                p.text(
                    pos2(right, top + 10.0),
                    Align2::RIGHT_TOP,
                    if feedback.surface_mode.is_some() { "LMB flatten · RMB raise · Shift+RMB fill" } else { "B settings" },
                    FontId::proportional(10.0),
                    presentation::MUTED,
                );
            }
            let size = if feedback.surface_mode.is_some() {
                format!("Ctrl+Shift+wheel · {} {} · Ctrl+Alt+wheel · {} {} high · Ctrl+H ring", tool.wand_max_blocks,
                    if tool.size_in_metres { "m²" } else { "faces" }, tool.surface_courses,
                    if tool.size_in_metres { "m" } else { "blocks" })
            } else { match tool.tool {
                ToolKind::Hand => format!(
                    "{:.2} m wide",
                    if tool.size_in_metres {
                        tool.hand_size_m
                    } else {
                        tool.active_voxel_m
                    }
                ),
                ToolKind::BuildersWand => format!("{} · {} {}",
                    tool.builder_wand.spread.label(), tool.builder_wand.layers,
                    if tool.builder_wand.layers == 1 { "layer" } else { "layers" }
                ),
                ToolKind::DestructorWand => format!(
                    "{} {} max",
                    tool.wand_max_blocks,
                    if tool.size_in_metres { "m²" } else { "faces" }
                ),
                ToolKind::ExplosiveWand => format!(
                    "{} {} radius",
                    tool.explosion_radius,
                    if tool.size_in_metres { "m" } else { "cell" }
                ),
                ToolKind::Grab => format!("{:.1} m hold", tool.grab_distance_m),
                _ => format!("{} cells", feedback.total_cells),
            } };
            p.text(
                pos2(left, top + 27.0),
                Align2::LEFT_TOP,
                size,
                FontId::proportional(10.0),
                presentation::MUTED,
            );
            p.text(
                pos2(right, top + 27.0),
                Align2::RIGHT_TOP,
                format!("Reach {:.1} m", tool.placement_distance),
                FontId::proportional(11.0),
                presentation::PAPER,
            );
            if builder {
                for (x, align, action, label) in [
                    (left, Align2::LEFT_TOP, crate::keybinds::Action::ToolBuilders, "Mode"),
                    (right, Align2::RIGHT_TOP, crate::keybinds::Action::CreativePanel, "Settings"),
                ] {
                    p.text(
                        pos2(x, top + 63.0), align,
                        format!("[{}] {label}", crate::keybinds::hint(action)),
                        FontId::proportional(10.0), presentation::MUTED,
                    );
                }
            } else {
                let y = top + 46.0;
                p.line_segment(
                    [pos2(left, y), pos2(right, y)],
                    Stroke::new(3.0, presentation::EDGE),
                );
                p.line_segment(
                    [pos2(left, y), pos2(left + (right - left) * tool.placement_distance / 24.0, y)],
                    Stroke::new(3.0, color),
                );
                if let Some(distance) = feedback.distance_m {
                    let x = left + (right - left) * (distance / 24.0).clamp(0.0, 1.0);
                    p.line_segment(
                        [pos2(x, y - 3.0), pos2(x, y + 3.0)],
                        Stroke::new(1.5, presentation::PAPER),
                    );
                }
            }
            let status = if tool.pending_cells() > 0 {
                format!("Applying {} cells", tool.pending_cells())
            } else if builder && feedback.placement_held {
                "Placement Held".into()
            } else if let Some(n) = feedback.material_budget {
                format!("{} / {} cells available", n, feedback.total_cells)
            } else if feedback.air_placement {
                "Air placement".into()
            } else if feedback.out_of_range {
                format!(
                    "Beyond reach · {:.1} m",
                    feedback.distance_m.unwrap_or_default()
                )
            } else if feedback.total_cells > 0 {
                let count = format!(
                    "{} {}",
                    feedback.total_cells,
                    if feedback.total_cells == 1 {
                        "cell"
                    } else {
                        "cells"
                    }
                );
                if feedback.visible_cells < feedback.total_cells {
                    format!("{count} · sampled")
                } else if let Some(distance) = feedback.distance_m {
                    format!("{count} · {distance:.1} m")
                } else {
                    count
                }
            } else {
                "Aim at a surface".into()
            };
            p.text(
                pos2(left, top + if builder { 45.0 } else { 55.0 }),
                Align2::LEFT_TOP,
                status,
                FontId::proportional(10.0),
                color,
            );
        });
}

/// Break progress bar under the crosshair, shown only while a survival break is held.
pub fn draw_break_progress(ctx: &egui::Context, feedback: &Feedback) {
    let Some(progress) = feedback.break_progress else { return };
    egui::Area::new(egui::Id::new("break_progress"))
        .anchor(Align2::CENTER_CENTER, [0.0, 26.0])
        .interactable(false)
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(64.0, 18.0), egui::Sense::hover());
            let p = ui.painter();
            let bar = egui::Rect::from_min_size(rect.left_top(), vec2(rect.width(), 4.0));
            let color = if feedback.break_requires.is_some() {
                presentation::AMBER
            } else {
                presentation::PAPER
            };
            p.rect_filled(bar, 1.0, Color32::from_rgba_unmultiplied(0, 0, 0, 140));
            let filled = egui::Rect::from_min_size(bar.min, vec2(bar.width() * progress, bar.height()));
            p.rect_filled(filled, 1.0, color);
            if let Some(tier) = feedback.break_requires {
                p.text(
                    pos2(rect.center().x, bar.bottom() + 2.0),
                    Align2::CENTER_TOP,
                    format!("Requires: Tier {tier}"),
                    FontId::proportional(10.0),
                    color,
                );
            } else if let Some((radius, drain)) = feedback.break_area {
                let text = match drain {
                    Some(units) => format!("Dig: {radius:.1} m · Drain: {}", crate::world::factory::power::fmt_energy(units as f64)),
                    None => format!("Dig: {radius:.1} m"),
                };
                p.text(pos2(rect.center().x, bar.bottom() + 2.0), Align2::CENTER_TOP, text, FontId::proportional(10.0), color);
            }
        });
}

/// Seconds the crosshair hit marker stays up after a connecting melee hit.
const HIT_MARKER_SECONDS: f64 = 0.18;

/// Four short diagonal ticks around the crosshair when `landed` changes.
pub(super) fn hit_marker(ui: &egui::Ui, center: egui::Pos2, landed: u32) {
    let id = egui::Id::new("melee_hit_marker");
    let now = ui.input(|i| i.time);
    let (seen, since) = ui.ctx().data(|d| d.get_temp::<(u32, f64)>(id)).unwrap_or((landed, f64::NEG_INFINITY));
    let since = if seen != landed { now } else { since };
    ui.ctx().data_mut(|d| d.insert_temp(id, (landed, since)));
    let age = now - since;
    if !(0.0..HIT_MARKER_SECONDS).contains(&age) { return; }
    ui.ctx().request_repaint();
    let fade = (1.0 - age / HIT_MARKER_SECONDS) as f32;
    let stroke = Stroke::new(2.0, Color32::from_rgba_unmultiplied(255, 236, 214, (230.0 * fade) as u8));
    let painter = ui.painter();
    for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
        let d = vec2(x, y);
        painter.line_segment([center + d * 5.0, center + d * 10.0], stroke);
    }
}

/// Movement readiness around the crosshair, shown only while it matters:
/// a recharge arc after a dash, a dot per spent air jump, and a shrinking
/// bar under the cross while a wall run's time runs out. No text.
pub(super) fn movement_marks(ui: &egui::Ui, center: egui::Pos2, mv: &crate::player::movement::Movement) {
    let painter = ui.painter();
    let shadow = Color32::from_rgba_unmultiplied(0, 0, 0, 150);
    let ready = mv.dash_ready();
    if ready < 1.0 {
        // Arc under the cross filling left to right as the dash recharges.
        let r = 13.0;
        let (start, sweep) = (std::f32::consts::PI * 0.75, std::f32::consts::PI * 0.5 * ready);
        let arc = |sweep: f32| -> Vec<egui::Pos2> {
            let n = 12;
            (0..=n).map(|i| {
                let a = start - sweep * i as f32 / n as f32;
                center + vec2(a.cos(), a.sin()) * r
            }).collect()
        };
        painter.add(egui::Shape::line(arc(std::f32::consts::PI * 0.5), Stroke::new(3.0, shadow)));
        if sweep > 0.0 {
            painter.add(egui::Shape::line(arc(sweep), Stroke::new(1.5, presentation::PAPER)));
        }
        ui.ctx().request_repaint();
    }
    if !mv.air_jump_left() {
        painter.circle_filled(center + vec2(0.0, -13.0), 2.5, shadow);
        painter.circle_filled(center + vec2(0.0, -13.0), 1.5, presentation::AMBER);
    }
    // Carried speed: a pair of brackets flanking the cross that grow with
    // momentum and turn amber near the gear cap.
    let momentum = mv.momentum();
    if momentum > 0.04 {
        let alpha = ((momentum - 0.04) * 6.0).clamp(0.0, 1.0);
        let base = if momentum > 0.85 { presentation::AMBER } else { presentation::PAPER };
        let color = base.gamma_multiply(alpha);
        let back = shadow.gamma_multiply(alpha);
        let half = 3.0 + 9.0 * momentum;
        let reach = 17.0 + 5.0 * momentum;
        for side in [-1.0f32, 1.0] {
            let x = center.x + side * reach;
            let pts = vec![
                pos2(x - side * 3.0, center.y - half),
                pos2(x, center.y),
                pos2(x - side * 3.0, center.y + half),
            ];
            painter.add(egui::Shape::line(pts.clone(), Stroke::new(3.0, back)));
            painter.add(egui::Shape::line(pts, Stroke::new(1.5, color)));
        }
        ui.ctx().request_repaint();
    }
    let left = mv.wallrun_left();
    if left > 0.0 {
        let w = 26.0 * left;
        let y = center.y + 18.0;
        painter.line_segment([pos2(center.x - 14.0, y), pos2(center.x + 14.0, y)], Stroke::new(3.0, shadow));
        let color = if left < 0.35 { presentation::AMBER } else { presentation::PAPER };
        painter.line_segment([pos2(center.x - w / 2.0, y), pos2(center.x + w / 2.0, y)], Stroke::new(1.5, color));
        ui.ctx().request_repaint();
    }
}
