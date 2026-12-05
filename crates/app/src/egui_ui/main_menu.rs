//! Title menu: the wordmark and one list of actions over the vista.
//!
//! Vanilla register (UI_RULES): a name, a pixel rule under it, and a short
//! stack of rows. No tagline, no icons, no cards. The wordmark is a two-tone
//! pixel face with an outline and stepped extrusion (block-game logo weight);
//! rows are bare pixel text (Noita) until hovered, when an accent strip fades
//! in from the left and the label slides along it (Hades). The default action
//! carries a pixel caret so Enter's target is visible.
use egui::{Rect, RichText, vec2};

#[derive(Default)]
pub(super) enum Intent {
    #[default]
    None,
    Continue,
    Load,
    New,
    Online,
    Settings,
    Quit,
}

#[derive(Clone, Copy, PartialEq)]
enum Weight { Primary, Secondary, Quiet }

impl Weight {
    fn height(self) -> f32 {
        match self { Self::Primary => 40.0, Self::Secondary => 36.0, Self::Quiet => 30.0 }
    }
    fn size(self) -> f32 {
        match self { Self::Primary => 22.0, Self::Secondary => 20.0, Self::Quiet => 16.0 }
    }
}

/// Rows are narrower than the title column: a short measure reads as a list,
/// a wide one as a form.
const LIST_WIDTH: f32 = 300.0;
const WORDMARK_SIZE: f32 = 76.0;
/// Labels start after the caret gutter; notes under the list align with them.
const LABEL_INSET: f32 = 26.0;
/// Space between the rule and the first row, and before the utility rows.
const TITLE_GAP: f32 = 22.0;
const GROUP_GAP: f32 = 18.0;
/// Pixel rule under the wordmark.
const RULE_HEIGHT: f32 = 22.0;
/// How far a hovered label slides right.
const SLIDE: f32 = 6.0;
/// Extra row height for a quiet second line under a label.
const NOTE_HEIGHT: f32 = 16.0;

pub(super) fn draw(
    root: &mut egui::Ui, recent: Option<(&str, &str)>, busy: bool, status: Option<&str>,
) -> Intent {
    let ctx = root.ctx().clone();
    let palette = super::themes::current(&ctx);
    let mut result = Intent::None;
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(palette.recess).inner_margin(egui::Margin::same(24)))
        .show(root, |ui| {
            let screen = ctx.content_rect();
            // The loading screen shares this column so the vista continues without a cut.
            let (left, column_width, quiet_edge) = super::menu_scene::column(screen);
            let width = column_width.min(LIST_WIDTH);
            let indent = (left - ui.max_rect().left()).max(0.0);
            super::menu_scene::paint(ui.painter(), screen, quiet_edge, 0.0);
            // Build version in the far corner, as quiet as the vista allows.
            let version = concat!("v", env!("CARGO_PKG_VERSION"));
            let corner = screen.right_bottom() - vec2(16.0, 12.0);
            for (offset, color) in [(vec2(1.0, 1.0), egui::Color32::from_black_alpha(170)),
                (vec2(0.0, 0.0), palette.muted())] {
                ui.painter().text(corner + offset, egui::Align2::RIGHT_BOTTOM, version,
                    egui::FontId::proportional(12.0), color);
            }

            // Each row: label, world name beside it, a quiet second line, weight, intent.
            let continue_note: String;
            let mut rows: Vec<(&str, Option<&str>, Option<&str>, Weight, Intent)> = Vec::new();
            match recent {
                Some((world, summary)) => {
                    // One quiet line under Continue: which world Enter resumes and
                    // when it was saved. Default names already lead with the world
                    // type, so the summary's type would repeat it.
                    let age = summary.rsplit(" · ").next().unwrap_or(summary);
                    continue_note = format!("{world} · {age}");
                    rows.push(("Continue", None, Some(continue_note.as_str()), Weight::Primary, Intent::Continue));
                    rows.push(("Worlds", None, None, Weight::Secondary, Intent::Load));
                    rows.push(("New World", None, None, Weight::Secondary, Intent::New));
                }
                None => {
                    rows.push(("New World", None, None, Weight::Primary, Intent::New));
                    rows.push(("Worlds", None, None, Weight::Secondary, Intent::Load));
                }
            }
            rows.push(("Multiplayer", None, None, Weight::Secondary, Intent::Online));
            let list: f32 = rows.iter().map(|r| r.3.height() + if r.2.is_some() { NOTE_HEIGHT } else { 0.0 }).sum();
            let stack_height = WORDMARK_SIZE + RULE_HEIGHT + TITLE_GAP + list + GROUP_GAP
                + 2.0 * Weight::Quiet.height()
                + if busy { 26.0 } else { 0.0 }
                + if status.is_some() { 40.0 } else { 0.0 };
            // A title block reads as centred slightly above the true middle.
            ui.add_space(((ui.available_height() - stack_height) * 0.44).max(0.0));
            let column = Rect::from_min_size(
                egui::pos2(ui.max_rect().left() + indent, ui.cursor().top()),
                vec2(column_width, ui.available_height()));
            ui.scope_builder(egui::UiBuilder::new().max_rect(column), |ui| {
                ui.set_max_width(column_width);
                egui::ScrollArea::vertical().id_salt("title_menu").show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(column_width);
                        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                        wordmark(ui, column_width, &palette);
                        rule(ui, width, &palette);
                        ui.add_space(TITLE_GAP);
                        for (label, detail, note, weight, intent) in rows {
                            let response = action(ui, width, label, detail, note, weight, !busy);
                            if weight == Weight::Primary {
                                // The exporter uses the real primary hit target for focus captures.
                                ctx.data_mut(|d| d.insert_temp(egui::Id::new("title-primary-rect"), response.rect));
                            }
                            if response.clicked() || (weight == Weight::Primary && !busy
                                && ctx.memory(|m| m.focused().is_none())
                                && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter))) {
                                result = intent;
                            }
                        }
                        ui.add_space(GROUP_GAP);
                        if action(ui, width, "Settings", None, None, Weight::Quiet, true).clicked() {
                            result = Intent::Settings;
                        }
                        if action(ui, width, "Quit", None, None, Weight::Quiet, true).clicked() {
                            result = Intent::Quit;
                        }
                        if busy {
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.add_space(LABEL_INSET);
                                ui.label(RichText::new("Loading").color(palette.muted()));
                            });
                        }
                        if let Some(status) = status {
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.add_space(LABEL_INSET);
                                ui.label(RichText::new(status).color(super::presentation::DANGER));
                            });
                        }
                    });
                });
            });
        });
    result
}

/// Spaced capitals in the heading face with a hard drop shadow; shrinks to fit
/// narrow windows instead of wrapping.
fn wordmark(ui: &mut egui::Ui, width: f32, palette: &super::themes::Palette) {
    use egui::text::{LayoutJob, TextFormat};
    let mut font = egui::TextStyle::Heading.resolve(ui.style());
    let layout = |ui: &egui::Ui, size: f32, font: &mut egui::FontId| {
        font.size = size;
        let mut job = LayoutJob::default();
        job.append("AXIOM", 0.0, TextFormat {
            font_id: font.clone(),
            color: palette.text(),
            extra_letter_spacing: (size * 0.14).round(),
            ..Default::default()
        });
        ui.painter().layout_job(job)
    };
    let mut galley = layout(ui, WORDMARK_SIZE, &mut font);
    if galley.size().x > width {
        let fitted = (WORDMARK_SIZE * width / galley.size().x).floor().max(24.0);
        galley = layout(ui, fitted, &mut font);
    }
    let step = (galley.size().y / 40.0).round().max(1.0);
    // Outline and extrusion are part of the mark, so the row makes room for them.
    let (r, _) = ui.allocate_exact_size(vec2(width, galley.size().y + 6.0 * step), egui::Sense::hover());
    let origin = r.min + vec2(step, step);
    let p = ui.painter();
    let a = palette.accent;
    let ink = egui::Color32::from_rgb(a.r() / 7, a.g() / 7, a.b() / 8);
    let depth = egui::Color32::from_rgb(a.r() / 3, a.g() / 3, a.b() / 3);
    let deep = egui::Color32::from_rgb(a.r() / 5, a.g() / 5, a.b() / 5);
    let around = [vec2(-1.0, 0.0), vec2(1.0, 0.0), vec2(0.0, -1.0), vec2(0.0, 1.0)];
    // Soft drop shadow, then an outlined four-step extrusion whose last step is
    // darker, so the letters read as cut blocks rather than a font.
    p.galley_with_override_text_color(origin + vec2(5.0, 6.0) * step, galley.clone(),
        egui::Color32::from_black_alpha(150));
    for i in (1..=4).rev() {
        let at = origin + vec2(i as f32, i as f32) * step;
        for o in around {
            p.galley_with_override_text_color(at + o * step, galley.clone(), ink);
        }
        p.galley_with_override_text_color(at, galley.clone(), if i == 4 { deep } else { depth });
    }
    for o in around {
        p.galley_with_override_text_color(origin + o * step, galley.clone(), ink);
    }
    // Two-tone face: a warm accent-tinted body and a pale lit band over the
    // upper half of each letter.
    let body = super::themes::blend(palette.text(), a, 0.38);
    let lit = super::themes::blend(egui::Color32::from_rgb(0xfa, 0xf6, 0xea), a, 0.10);
    p.galley_with_override_text_color(origin, galley.clone(), body);
    let band = Rect::from_min_max(origin - vec2(step, step),
        egui::pos2(r.right(), (origin.y + galley.size().y * 0.5).round()));
    p.with_clip_rect(band).galley_with_override_text_color(origin, galley, lit);
}

/// Pixel rule under the wordmark: a diamond stud, then an accent line that
/// fades out across the column in hard steps.
fn rule(ui: &mut egui::Ui, width: f32, palette: &super::themes::Palette) {
    let (r, _) = ui.allocate_exact_size(vec2(width, RULE_HEIGHT), egui::Sense::hover());
    let p = ui.painter();
    let y = r.center().y.round();
    let x = r.left() + 4.0;
    let shadow = egui::Color32::from_black_alpha(160);
    for (dx, half) in [(0.0, 1.5), (3.0, 4.5), (6.0, 7.5), (9.0, 4.5), (12.0, 1.5)] {
        let cell = Rect::from_min_max(egui::pos2(x + dx, y - half), egui::pos2(x + dx + 3.0, y + half));
        p.rect_filled(super::grimoire::snap(cell.translate(vec2(1.0, 1.0))), 0, shadow);
        p.rect_filled(super::grimoire::snap(cell), 0, palette.accent);
    }
    // Eight segments, each dimmer, so the fade stays pixel-hard.
    let start = x + 20.0;
    let span = (r.right() - start - 8.0).max(0.0);
    const SEGMENTS: usize = 8;
    for k in 0..SEGMENTS {
        let fade = 1.0 - k as f32 / SEGMENTS as f32;
        let seg = Rect::from_min_max(
            egui::pos2(start + span * k as f32 / SEGMENTS as f32, y - 1.0),
            egui::pos2(start + span * (k + 1) as f32 / SEGMENTS as f32, y + 1.0));
        p.rect_filled(super::grimoire::snap(seg.translate(vec2(1.0, 1.0))), 0, shadow.gamma_multiply(fade));
        p.rect_filled(super::grimoire::snap(seg), 0, palette.accent.gamma_multiply(0.85 * fade));
    }
}

/// Chunky three-point pixel caret pointing right, centred on `y`.
fn caret(p: &egui::Painter, x: f32, y: f32, color: egui::Color32) {
    for (column, half) in [(0.0, 7.5), (3.0, 4.5), (6.0, 1.5)] {
        let r = Rect::from_min_max(egui::pos2(x + column, y - half), egui::pos2(x + column + 3.0, y + half));
        p.rect_filled(super::grimoire::snap(r), 0, color);
    }
}

fn action(ui: &mut egui::Ui, width: f32, label: &str, detail: Option<&str>, note: Option<&str>,
    weight: Weight, enabled: bool) -> egui::Response {
    let height = weight.height() + if note.is_some() { NOTE_HEIGHT } else { 0.0 };
    let (r, response) = ui.allocate_exact_size(vec2(width, height),
        if enabled { egui::Sense::click() } else { egui::Sense::hover() });
    // The label line keeps the row's usual height; a note sits under it.
    let line = Rect::from_min_size(r.min, vec2(r.width(), weight.height()));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled,
        detail.map_or_else(|| label.to_owned(), |world| format!("{label}: {world}"))));
    let palette = super::themes::current(ui.ctx());
    let feedback = super::motion::feedback(&response, false, enabled);
    let lift = if enabled { feedback.hover } else { 0.0 };
    let pressed = enabled && response.is_pointer_button_down_on();
    let p = ui.painter();
    if lift > 0.01 {
        // Accent strip fading out to the right, deeper while pressed, with a
        // solid 3 px edge on the left.
        let tint = super::themes::blend(palette.recess, palette.accent, 0.45 - 0.2 * feedback.press);
        let solid = egui::Color32::from_rgba_unmultiplied(tint.r(), tint.g(), tint.b(), (210.0 * lift) as u8);
        let mid_tone = solid.gamma_multiply(0.75);
        let mut mesh = egui::Mesh::default();
        let mid = r.left() + r.width() * 0.35;
        for (x0, x1, c0, c1) in [(r.left(), mid, solid, mid_tone),
            (mid, r.right(), mid_tone, egui::Color32::TRANSPARENT)] {
            let base = mesh.vertices.len() as u32;
            mesh.colored_vertex(egui::pos2(x0, r.top()), c0);
            mesh.colored_vertex(egui::pos2(x1, r.top()), c1);
            mesh.colored_vertex(egui::pos2(x1, r.bottom()), c1);
            mesh.colored_vertex(egui::pos2(x0, r.bottom()), c0);
            mesh.add_triangle(base, base + 1, base + 2);
            mesh.add_triangle(base, base + 2, base + 3);
        }
        p.add(mesh);
        p.rect_filled(Rect::from_min_size(r.min, vec2(3.0, r.height())), 0,
            palette.accent.gamma_multiply(lift));
    }
    let default_target = weight == Weight::Primary && ui.memory(|m| m.focused().is_none());
    if enabled && (default_target || response.has_focus() || response.hovered()) {
        caret(p, r.left() + 8.0, line.center().y.round(), palette.accent);
    }
    let text = if !enabled {
        palette.muted().gamma_multiply(0.7)
    } else if weight == Weight::Quiet && lift < 0.5 {
        palette.muted()
    } else {
        // Hovered labels warm toward a pale accent.
        let warm = super::themes::blend(egui::Color32::from_rgb(0xff, 0xf8, 0xe8), palette.accent, 0.25);
        super::themes::blend(palette.text(), warm, lift)
    };
    let offset = if pressed { 1.0 } else { 0.0 };
    let font = egui::FontId::proportional(weight.size());
    let at = egui::pos2((r.left() + LABEL_INSET + SLIDE * lift).round(), line.center().y + offset);
    let clip = p.with_clip_rect(Rect::from_min_max(egui::pos2(r.left(), r.top()), r.max - vec2(8.0, 0.0)));
    let galley = clip.layout_no_wrap(label.to_owned(), font, text);
    let top = egui::pos2(at.x, (at.y - galley.size().y * 0.5).round());
    // Hard shadow only while the row is bare; on glass it would read as a blur.
    if lift < 0.5 {
        clip.galley_with_override_text_color(top + vec2(1.0, 2.0), galley.clone(),
            egui::Color32::from_black_alpha(170));
    }
    let label_right = top.x + galley.size().x;
    clip.galley(top, galley, text);
    if let Some(detail) = detail {
        // The world name follows the label on its baseline, cut to the row.
        let room = (r.right() - 12.0 - label_right - 14.0).max(1.0);
        let font = egui::FontId::proportional(14.0);
        let mut job = egui::text::LayoutJob::simple(detail.to_owned(), font.clone(), palette.muted(), room);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        job.wrap.overflow_character = Some('…');
        let galley = clip.layout_job(job);
        let at = egui::pos2(label_right + 14.0, (line.center().y + offset - galley.size().y * 0.5 + 2.0).round());
        if lift < 0.5 {
            clip.galley_with_override_text_color(at + vec2(1.0, 1.0), galley.clone(),
                egui::Color32::from_black_alpha(170));
        }
        clip.galley(at, galley, palette.muted());
        let full = clip.layout_no_wrap(detail.to_owned(), font, palette.muted()).size().x;
        if full > room { response.clone().on_hover_text(detail); }
    }
    if let Some(note) = note {
        let galley = clip.layout_no_wrap(note.to_owned(), egui::FontId::proportional(12.0), palette.muted());
        let at = egui::pos2((r.left() + LABEL_INSET + SLIDE * lift).round(), (line.bottom() - 6.0 + offset).round());
        if lift < 0.5 {
            clip.galley_with_override_text_color(at + vec2(1.0, 1.0), galley.clone(),
                egui::Color32::from_black_alpha(170));
        }
        clip.galley(at, galley, palette.muted());
    }
    response
}
