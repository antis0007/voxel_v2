//! Selected body card: physical data, range, transfer figures, target control.
use super::super::flight_hud::body_color;
use super::super::presentation::{AMBER, MUTED};
use super::View;
use crate::space_nav::{self, Fix, TICKS_PER_SECOND, Transfer, text};
use egui::RichText;
use engine_space::{BodyId, System};

fn row(ui: &mut egui::Ui, label: &str, value: String) {
    ui.label(RichText::new(label).color(MUTED));
    ui.label(RichText::new(value).monospace());
    ui.end_row();
}

/// Surface gravity shown for a body, m/s²; home's is the game's own.
fn surface_gravity(system: &System, body: BodyId) -> f64 {
    if system.name(body) == "home" { 9.81 } else { system.surface_gravity(body) }
}

const DROP_HEIGHT_M: f64 = 10.0;

/// Seconds to fall `height_m` from rest under gravity `g`; None when undefined.
fn drop_time_s(g: f64, height_m: f64) -> Option<f64> {
    if !(g > 0.0) { return None; }
    let t = (2.0 * height_m / g).sqrt();
    t.is_finite().then_some(t)
}

/// Escape speed at the surface, m/s, from mu = g·r².
fn escape_speed(system: &System, body: BodyId) -> Option<f64> {
    let r = space_nav::surface_radius(system, body);
    if !(r > 0.0) || !r.is_finite() {
        return None;
    }
    let v = engine_space::escape_speed(surface_gravity(system, body) * r * r, r);
    v.is_finite().then_some(v)
}

pub(super) fn draw(ui: &mut egui::Ui, system: &System, fix: &Fix, view: &mut View, plan: Option<Transfer>, target: Option<BodyId>) {
    let body = view.selected;
    let kind = system.kind(body);
    ui.label(RichText::new(text::name(system, body)).color(body_color(kind)).size(20.0));
    ui.label(RichText::new(text::kind(kind)).color(MUTED).small());
    ui.add_space(4.0);
    egui::Grid::new("system_map_body").num_columns(2).spacing([14.0, 3.0]).show(ui, |ui| {
        row(ui, "Radius", text::range(space_nav::surface_radius(system, body)));
        row(ui, "Gravity", format!("{:.2} m/s²", surface_gravity(system, body)));
        if view.show_drop {
            if let Some(t) = drop_time_s(surface_gravity(system, body), DROP_HEIGHT_M) {
                row(ui, "Drop 10 m", text::duration(t));
            }
        }
        if view.show_escape {
            if let Some(v) = escape_speed(system, body) {
                row(ui, "Escape Speed", text::speed(v));
            }
        }
        if let Some(spin) = system.spin(body) {
            row(ui, "Day", text::duration(spin.period_ticks as f64 / TICKS_PER_SECOND));
        }
        if let Some(orbit) = system.orbit(body) {
            row(ui, "Orbit", text::duration(system.period_ticks(body) as f64 / TICKS_PER_SECOND));
            row(ui, "Orbit Radius", text::range(orbit.a));
        }
        if let Some(soi) = system.soi(body) {
            row(ui, "Influence", text::range(soi));
        }
        row(ui, "Range Now", text::range(fix.contact(system, body).range_m));
    });
    if let Some(plan) = plan {
        ui.separator();
        ui.label(RichText::new("Transfer Estimate").color(AMBER));
        egui::Grid::new("system_map_transfer").num_columns(2).spacing([14.0, 3.0]).show(ui, |ui| {
            row(ui, "From", text::name(system, plan.from));
            row(ui, "Depart", text::speed(plan.depart_mps));
            row(ui, "Capture", text::speed(plan.capture_mps));
            row(ui, "Total Δv", text::speed(plan.depart_mps + plan.capture_mps));
            row(ui, "Coast", text::duration(plan.coast_s));
            let window = match plan.window_s {
                Some(s) if s >= 1.0 => text::duration(s),
                Some(_) => "Open".to_owned(),
                None if plan.child => "Open".to_owned(),
                None => "None".to_owned(),
            };
            row(ui, "Window", window);
        });
        if let Some(wait) = plan.window_s.filter(|s| *s >= 1.0)
            && ui.button("Show Window").clicked()
        {
            let tick = view.preview_tick.unwrap_or(fix.tick).saturating_add((wait * TICKS_PER_SECOND).round() as u64);
            view.preview_tick = Some(tick);
            view.offset_s = tick.saturating_sub(fix.tick) as f64 / TICKS_PER_SECOND;
        }
    } else {
        ui.separator();
        ui.label(RichText::new(if body == fix.reference { "Local Body" } else { "No Direct Transfer" }).color(MUTED));
    }
    ui.separator();
    ui.horizontal(|ui| {
        if Some(body) == target {
            if ui.button("Clear Target").clicked() {
                space_nav::set_target(None);
            }
        } else if ui.button("Set Target").clicked() {
            space_nav::set_target(Some(body));
        }
        if view.focus != body && ui.button("Focus").clicked() {
            view.focus_on(body);
        }
        ui.checkbox(&mut view.show_escape, "Show Escape Speed");
        ui.checkbox(&mut view.show_drop, "Show Drop Time");
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn home_gravity_is_the_ground_pull_and_the_moon_is_lighter() {
        let system = crate::space_nav::system().unwrap();
        let (home, moon) = (system.id("home").unwrap(), system.id("moon").unwrap());
        assert_eq!(super::surface_gravity(system, home), 9.81);
        let g = super::surface_gravity(system, moon);
        assert!(g > 0.1 && g < 9.81, "moon {g}");
    }
}
