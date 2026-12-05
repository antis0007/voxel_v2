//! Rune phrase editor on the wand page: type or pick a phrase, read its compiled cost,
//! and bind it to the held wand (native rune path), draw it as a circle, or, for phrases
//! the native path cannot run yet, inscribe it onto the wand as deck cards.
use crate::egui_ui::{UiAction, presentation as style};
use crate::world::{
    adventure::{self, View, runes},
    factory::Action,
};
use egui::{Color32, RichText, vec2};
use engine_content::runes::{Attach, Role, RuneId};

static REVIEW_DRAWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
const ERROR: Color32 = Color32::from_rgb(0xd8, 0x7a, 0x5c);
const ROMAN: [&str; 5] = ["I", "II", "III", "IV", "V"];

/// Frame colour per rune role, Noita-style, so the kind reads before the name.
fn role_colour(id: RuneId) -> Color32 {
    let rune = runes::TABLE.rune(id);
    match (rune.role, rune.on) {
        (Role::Form, _) => Color32::from_rgb(88, 150, 230),
        (Role::Effect, _) => Color32::from_rgb(230, 96, 70),
        (Role::Material, _) => Color32::from_rgb(190, 150, 90),
        (Role::Qualifier, Attach::Form) => Color32::from_rgb(112, 211, 215),
        (Role::Qualifier, Attach::Effect) => Color32::from_rgb(230, 170, 70),
        (Role::Qualifier, _) => Color32::from_rgb(110, 200, 120),
        (Role::Event, _) => Color32::from_rgb(190, 120, 220),
    }
}

/// Number key 1-9 pressed this frame, consumed so the hotbar does not also switch.
fn slot_key(ui: &egui::Ui) -> Option<usize> {
    const KEYS: [egui::Key; 9] = [
        egui::Key::Num1, egui::Key::Num2, egui::Key::Num3, egui::Key::Num4, egui::Key::Num5,
        egui::Key::Num6, egui::Key::Num7, egui::Key::Num8, egui::Key::Num9,
    ];
    ui.ctx().input_mut(|i| KEYS.iter().position(|&k| i.consume_key(egui::Modifiers::NONE, k)))
}

/// A phrase as a chip: its carved glyphs, then the same phrase in plain words.
/// Clicking loads the phrase text; hover shows it as written for the grammar.
fn pick(ui: &mut egui::Ui, label: &str, phrase: &str, text: &mut String, sight: bool) {
    let table = &*runes::TABLE;
    let ids = table.compile(phrase).map(|program| table.written(&program.root)).unwrap_or_default();
    let (glyph_h, glyph_w, pad) = (16.0, 11.5, 5.0);
    let galley = ui.painter().layout_no_wrap(label.to_owned(), egui::FontId::proportional(11.0), style::PAPER);
    let glyphs = ids.len() as f32 * (glyph_w + 1.5);
    let size = vec2(pad * 2.0 + glyphs + if ids.is_empty() { 0.0 } else { 5.0 } + galley.size().x, 24.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let visuals = ui.style().interact(&response);
    ui.painter().rect(rect, visuals.corner_radius, visuals.bg_fill, visuals.bg_stroke, egui::StrokeKind::Inside);
    let mut x = rect.left() + pad;
    for &id in &ids {
        let cell = egui::Rect::from_min_size(egui::pos2(x, rect.center().y - glyph_h * 0.5), vec2(glyph_w, glyph_h));
        super::rune_glyphs::paint(ui.painter(), cell.shrink(1.0), id, super::rune_glyphs::ink(id, sight));
        x += glyph_w + 1.5;
    }
    if !ids.is_empty() {
        x += 5.0;
    }
    ui.painter().galley(egui::pos2(x, rect.center().y - galley.size().y * 0.5), galley, style::PAPER);
    if response.on_hover_text(phrase).clicked() {
        *text = phrase.to_owned();
    }
}

/// Opt-in review capture: start the editor on this phrase.
fn review_phrase() -> String {
    std::env::var("VOXEL_REVIEW_RUNES").unwrap_or_default()
}

/// Phrase source rendered as plain words: `BOLT[HOMING] then SHOCK[CHAIN]` reads as
/// `Bolt (Homing) → Shock (Chain)`. Display only; the grammar text is untouched.
fn words(code: &str) -> String {
    let mut out = String::with_capacity(code.len() + 8);
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        if word.eq_ignore_ascii_case("then") {
            out.push('→');
        } else {
            let mut chars = word.chars();
            if let Some(first) = chars.next() {
                out.extend(first.to_uppercase());
                out.push_str(&chars.as_str().to_lowercase());
            }
        }
        word.clear();
    };
    for c in code.chars() {
        if c.is_alphanumeric() || c == '_' {
            word.push(if c == '_' { ' ' } else { c });
            continue;
        }
        flush(&mut word, &mut out);
        match c {
            '[' => out.push_str(" ("),
            ']' => out.push(')'),
            ',' => out.push_str(", "),
            '{' => out.push('['),
            '}' => out.push(']'),
            c => out.push(c),
        }
    }
    flush(&mut word, &mut out);
    out
}

/// A rune being dragged: from the palette, or out of a phrase slot.
#[derive(Clone, Copy)]
enum RuneDrag {
    Palette(RuneId),
    Slot(usize),
}

/// Runes in written order back to grammar text: `FORM[q] then EFFECT(MAT)[q] then EVENT { … }`.
/// Out-of-order runes are still written so the compiler can name the problem.
fn phrase_text(ids: &[RuneId]) -> String {
    fn qualifiers(table: &engine_content::runes::Table, ids: &[RuneId], i: &mut usize, out: &mut String) {
        let mut list = Vec::new();
        while let Some(&id) = ids.get(*i)
            && table.rune(id).role == Role::Qualifier
        {
            list.push(table.rune(id).key.as_str());
            *i += 1;
        }
        if !list.is_empty() {
            out.push('[');
            out.push_str(&list.join(","));
            out.push(']');
        }
    }
    fn phrase(table: &engine_content::runes::Table, ids: &[RuneId], i: &mut usize, out: &mut String, nested: bool) {
        let mut first = true;
        while let Some(&id) = ids.get(*i) {
            let rune = table.rune(id);
            if !first {
                out.push_str(" then ");
            }
            first = false;
            out.push_str(&rune.key);
            *i += 1;
            match rune.role {
                Role::Form | Role::Effect => {
                    if let Some(&next) = ids.get(*i)
                        && table.rune(next).role == Role::Material
                    {
                        out.push('(');
                        out.push_str(&table.rune(next).key);
                        out.push(')');
                        *i += 1;
                    }
                    qualifiers(table, ids, i, out);
                }
                Role::Event => {
                    out.push_str(" { ");
                    phrase(table, ids, i, out, true);
                    out.push_str(" }");
                    if nested {
                        return;
                    }
                }
                Role::Material | Role::Qualifier => {}
            }
        }
    }
    let mut out = String::new();
    phrase(&runes::TABLE, ids, &mut 0, &mut out, false);
    out
}

/// One rune cell: glyph above, its name below. Returns the response for drag/click.
fn rune_cell(ui: &mut egui::Ui, id: Option<RuneId>, sight: bool, wand: u32, salt: impl std::hash::Hash + std::fmt::Debug, accent: Option<Color32>) -> egui::Response {
    let size = vec2(46.0, 44.0);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let response = ui.interact(rect, egui::Id::new(salt), egui::Sense::click_and_drag());
    let p = ui.painter();
    let role = id.map(role_colour);
    let lift = ui.ctx().animate_bool_with_time(response.id.with("lift"), response.hovered(), 0.08);
    let base = role.map_or(Color32::from_black_alpha(60), |c| c.gamma_multiply(0.14));
    p.rect_filled(rect, 3.0, base);
    if lift > 0.0 {
        p.rect_filled(rect, 3.0, style::PAPER.gamma_multiply(0.10 * lift));
    }
    let stroke = accent.unwrap_or_else(|| role.map_or(style::PAPER.gamma_multiply(0.18), |c| c.gamma_multiply(0.55 + 0.45 * lift)));
    p.rect_stroke(rect, 3.0, egui::Stroke::new(1.0, stroke), egui::StrokeKind::Inside);
    match id {
        Some(id) => {
            let rune = runes::TABLE.rune(id);
            let ink = super::rune_glyphs::ink(id, sight);
            let ink = if super::rune_glyphs::locked(rune, wand) { ink.gamma_multiply(0.3) } else { ink };
            let glyph = egui::Rect::from_min_size(rect.min + vec2(15.0, 4.0), vec2(16.0, 24.0));
            super::rune_glyphs::paint(p, glyph, id, ink);
            let name = p.layout_no_wrap(rune.name.clone(), egui::FontId::proportional(9.0), style::PAPER);
            let at = egui::pos2(rect.center().x - name.size().x.min(44.0) * 0.5, rect.bottom() - 13.0);
            p.with_clip_rect(rect.shrink(1.0)).galley(at, name, style::PAPER);
            response.on_hover_ui(|ui| super::rune_glyphs::tooltip(ui, id, sight, wand))
        }
        None => {
            p.text(rect.center(), egui::Align2::CENTER_CENTER, "+", egui::FontId::proportional(16.0), style::PAPER.gamma_multiply(0.25));
            response.on_hover_text("Drag a rune here")
        }
    }
}

/// Slot row for the phrase being built. Drop a palette rune on a slot to insert it there,
/// drag slots to reorder, drag one off the row or right-click it to remove it.
fn slot_row(ui: &mut egui::Ui, ids: &[RuneId], view: &View, drag: &mut Option<RuneDrag>, hovered: &mut Option<usize>, verdict: Option<bool>) -> Option<usize> {
    let capacity = runes::rune_capacity(view.wand) as usize;
    let shown = capacity.max(ids.len() + 1);
    let mut removed = None;
    // The phrase frame glows mana-blue when it compiles and ember-red when it does not.
    let glow = match verdict {
        Some(true) => style::MANA,
        Some(false) => ERROR,
        None => style::PAPER.gamma_multiply(0.2),
    };
    egui::Frame::new()
        .fill(Color32::from_black_alpha(70))
        .stroke(egui::Stroke::new(1.5, glow.gamma_multiply(0.7)))
        .corner_radius(4.0)
        .inner_margin(5.0)
        .show(ui, |ui| ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(3.0, 3.0);
        for i in 0..shown {
            let id = ids.get(i).copied();
            // Runes past the wand's capacity are outlined red.
            let accent = (i >= capacity && id.is_some()).then_some(ERROR);
            let response = rune_cell(ui, id, view.rune_sight, view.wand, ("rune_slot", i), accent);
            if i < 9 {
                ui.painter().text(response.rect.left_top() + vec2(3.0, 1.0), egui::Align2::LEFT_TOP, (i + 1).to_string(),
                    egui::FontId::proportional(8.0), style::PAPER.gamma_multiply(0.3));
            }
            if drag.is_some() && response.contains_pointer() {
                *hovered = Some(i.min(ids.len()));
                // Insertion caret: the rune lands before this slot, the rest shift right.
                let r = response.rect;
                let caret = egui::Rect::from_min_size(r.left_top() - vec2(2.5, 0.0), vec2(3.0, r.height()));
                ui.painter().rect_filled(caret, 1.5, style::MANA);
                ui.painter().rect_stroke(r, 3.0, egui::Stroke::new(1.0, style::MANA.gamma_multiply(0.5)), egui::StrokeKind::Inside);
            }
            if id.is_some() {
                if response.drag_started() {
                    *drag = Some(RuneDrag::Slot(i));
                }
                if response.secondary_clicked() || (response.clicked() && ui.input(|i| i.modifiers.shift)) {
                    removed = Some(i);
                }
            }
        }
    }));
    removed
}

/// Every rune grouped by role, as named cells. Click appends; drag drops into a slot.
fn palette(ui: &mut egui::Ui, view: &View, drag: &mut Option<RuneDrag>) -> Option<(RuneId, Option<usize>)> {
    let table = &*runes::TABLE;
    let groups: [(&str, &str, Role, Option<Attach>); 7] = [
        ("Form", "How it travels — start here", Role::Form, None),
        ("Effect", "What it does on arrival", Role::Effect, None),
        ("Material", "Goes right after Place", Role::Material, None),
        ("Shape", "Modifies the form before it", Role::Qualifier, Some(Attach::Form)),
        ("Power", "Modifies the effect before it", Role::Qualifier, Some(Attach::Effect)),
        ("Either", "Modifies whatever comes before", Role::Qualifier, Some(Attach::Either)),
        ("Trigger", "Starts a second phrase", Role::Event, None),
    ];
    let mut clicked = None;
    for (label, help, role, attach) in groups {
        let members: Vec<_> = table
            .runes
            .iter()
            .enumerate()
            .filter(|(_, rune)| rune.role == role && attach.is_none_or(|attach| rune.on == attach))
            .map(|(id, _)| id as RuneId)
            .collect();
        if members.is_empty() {
            continue;
        }
        let tint = role_colour(members[0]);
        ui.horizontal(|ui| {
            let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), egui::Sense::hover());
            ui.painter().rect_filled(dot, 2.0, tint);
            ui.label(RichText::new(label).size(12.0).color(style::PAPER));
            ui.label(RichText::new(help).size(10.5).weak());
        });
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(3.0, 3.0);
            for id in members {
                let response = rune_cell(ui, Some(id), view.rune_sight, view.wand, ("rune_palette", id), None);
                if response.drag_started() {
                    *drag = Some(RuneDrag::Palette(id));
                }
                if response.clicked() {
                    clicked = Some((id, None));
                }
                // Hover a rune and press 1-9 to put it in that slot.
                if response.hovered() && drag.is_none()
                    && let Some(slot) = slot_key(ui)
                {
                    clicked = Some((id, Some(slot)));
                }
            }
        });
    }
    clicked
}

/// Ends a rune drag on release: insert, move, or (dropped off the row) remove.
fn finish_rune_drag(ui: &egui::Ui, ids: &mut Vec<RuneId>, drag: &mut Option<RuneDrag>, hovered: Option<usize>, sight: bool, discard: egui::Rect) -> bool {
    let Some(current) = *drag else { return false };
    let pointer = ui.ctx().input(|i| i.pointer.interact_pos());
    let from_slot = matches!(current, RuneDrag::Slot(_));
    let over_discard = from_slot && pointer.is_some_and(|pos| discard.contains(pos));
    if from_slot && discard.is_positive() {
        let p = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("rune_discard")));
        let glow = ui.ctx().animate_bool_with_time(egui::Id::new("rune_discard_glow"), over_discard, 0.12);
        p.rect_filled(discard, 4.0, Color32::from_black_alpha(90 + (70.0 * glow) as u8));
        p.rect_stroke(discard.shrink(1.0), 4.0, egui::Stroke::new(1.5, ERROR.gamma_multiply(0.4 + 0.6 * glow)), egui::StrokeKind::Inside);
        p.text(discard.center(), egui::Align2::CENTER_CENTER, "Drop To Remove", egui::FontId::proportional(14.0), style::PAPER.gamma_multiply(0.6 + 0.4 * glow));
    }
    let shown = match current {
        RuneDrag::Palette(id) => Some(id),
        RuneDrag::Slot(i) => ids.get(i).copied(),
    };
    if let (Some(id), Some(pos)) = (shown, pointer) {
        let p = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("rune_ghost")));
        // Lifted ghost in the rune's role colour, with its name; red over the discard zone.
        let card = egui::Rect::from_center_size(pos + vec2(8.0, 8.0), vec2(48.0, 46.0));
        let edge = if over_discard { ERROR } else { role_colour(id) };
        p.rect_filled(card.translate(vec2(3.0, 4.0)), 4.0, Color32::from_black_alpha(110));
        p.rect_filled(card, 4.0, Color32::from_black_alpha(200));
        p.rect_filled(card, 4.0, edge.gamma_multiply(0.2));
        p.rect_stroke(card, 4.0, egui::Stroke::new(1.5, edge), egui::StrokeKind::Inside);
        let glyph = egui::Rect::from_min_size(card.min + vec2(15.0, 4.0), vec2(18.0, 26.0));
        super::rune_glyphs::paint(&p, glyph, id, super::rune_glyphs::ink(id, sight));
        p.text(egui::pos2(card.center().x, card.bottom() - 7.0), egui::Align2::CENTER_CENTER, &runes::TABLE.rune(id).name,
            egui::FontId::proportional(9.0), style::PAPER);
    }
    if !ui.ctx().input(|i| i.pointer.button_released(egui::PointerButton::Primary)) {
        return false;
    }
    *drag = None;
    match (current, hovered) {
        (RuneDrag::Palette(id), Some(to)) => {
            ids.insert(to.min(ids.len()), id);
            true
        }
        (RuneDrag::Slot(from), Some(to)) if from < ids.len() => {
            let id = ids.remove(from);
            ids.insert(to.min(ids.len()), id);
            true
        }
        (RuneDrag::Slot(from), None) if from < ids.len() && over_discard => {
            ids.remove(from);
            true
        }
        _ => false,
    }
}

pub(super) fn draw(ui: &mut egui::Ui, view: &View, action: &mut UiAction, width: f32) {
    let id = egui::Id::new("wand_rune_phrase");
    let drag_id = egui::Id::new("wand_rune_drag");
    let mut text = ui.ctx().data_mut(|d| d.get_temp::<String>(id)).unwrap_or_else(review_phrase);
    let mut drag = ui.ctx().data_mut(|d| d.get_temp::<Option<RuneDrag>>(drag_id)).flatten();
    let table = &*runes::TABLE;
    // Slots mirror the text: compiled phrases read back in written order; a broken phrase
    // keeps whatever runes it names so the slots never silently empty.
    let mut ids: Vec<RuneId> = match table.compile(&text) {
        Ok(program) => table.written(&program.root),
        Err(_) => text
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .filter(|word| !word.eq_ignore_ascii_case("then"))
            .filter_map(|word| table.find(word))
            .collect(),
    };
    ui.label(RichText::new("Rune Phrase").size(13.0).color(style::PAPER));
    ui.label(RichText::new("Drag runes into the slots: a Form, then an Effect. [1-9] Put In Slot · [Right-click] Remove").size(11.0).weak());
    let mut hovered = None;
    let mut changed = false;
    let verdict = (!text.trim().is_empty()).then(|| table.compile(&text).is_ok());
    if let Some(i) = slot_row(ui, &ids, view, &mut drag, &mut hovered, verdict) {
        ids.remove(i);
        changed = true;
    }
    ui.horizontal(|ui| {
        if ui.add_enabled(!ids.is_empty(), egui::Button::new("Clear").min_size(vec2(0.0, 22.0))).clicked() {
            ids.clear();
            changed = true;
        }
    });
    if let Some(bound) = &view.rune_phrase {
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Bound: {}", words(bound))).size(12.0).color(style::PAPER));
            if ui.add(egui::Button::new("Release").min_size(vec2(0.0, 22.0))).clicked() {
                *action = UiAction::factory(Action::BindRunes(u64::MAX));
            }
        });
        if let Ok(program) = table.compile(bound) {
            super::rune_glyphs::strip(ui, &program.root, view.rune_sight, 22.0);
        }
    }
    if changed {
        text = phrase_text(&ids);
    }
    let (compiled, deck, native) = ui.horizontal(|ui| {
        let compiled = (!text.trim().is_empty()).then(|| table.compile(&text));
        let deck = match &compiled {
            Some(Ok(program)) => Some(runes::deck_for(program, view)),
            _ => None,
        };
        let packed = deck.as_ref().and_then(|deck| deck.as_ref().ok()).and_then(|cards| runes::pack(cards));
        let native = match &compiled {
            Some(Ok(program)) if !program.circle => Some(
                adventure::rune_cast::check(program, view.wand, &|card| view.can_wield(card))
                    .and_then(|()| runes::pack_program(program).ok_or_else(|| "Too Long To Bind".to_owned())),
            ),
            _ => None,
        };
        let circle = match &compiled {
            Some(Ok(program)) if program.circle => Some(runes::pack_phrase(program)),
            _ => None,
        };
        if let Some(Some(word)) = circle
            && std::env::var_os("VOXEL_REVIEW_RUNES").is_some()
            && !REVIEW_DRAWN.swap(true, std::sync::atomic::Ordering::Relaxed)
        {
            // Review capture: start the ritual once without a click.
            *action = UiAction::factory(Action::DrawCircle(word));
        }
        if let Some(word) = circle {
            // A circle phrase is cast on the ground, not stored on the wand.
            if ui.add_enabled(word.is_some() && view.wand > 0, egui::Button::new("Draw Circle").min_size(vec2(84.0, 30.0))).clicked()
                && let Some(word) = word
            {
                *action = UiAction::factory(Action::DrawCircle(word));
            }
        } else if let Some(Ok(word)) = native {
            // The native path runs the phrase as written, events included.
            if ui.add(egui::Button::new("Bind").min_size(vec2(84.0, 30.0))).clicked() {
                *action = UiAction::factory(Action::BindRunes(word));
            }
        } else if ui.add_enabled(packed.is_some(), egui::Button::new("Inscribe").min_size(vec2(84.0, 30.0))).clicked()
            && let Some(word) = packed
        {
            *action = UiAction::factory(Action::InscribeWand(word));
        }
        (compiled, deck, native)
    })
    .inner;
    let used: Vec<_> = match &compiled {
        Some(Ok(program)) => table.written(&program.root),
        _ => Vec::new(),
    };
    match compiled {
        None => {}
        Some(Err(error)) => {
            ui.label(RichText::new(error.message).size(12.0).color(ERROR));
        }
        Some(Ok(program)) => {
            // Caster stats are neutral until shape groups supply them.
            let (mana, upkeep, _power) = program.for_caster(1.0, 1.0);
            let mut line = format!("Runes: {}  ·  Mana: {:.0}", program.slots, mana);
            if program.sustained() {
                line += &format!("  ·  Upkeep: {:.0}/s", upkeep);
            }
            match program.tier {
                Some(tier) => line += &format!("  ·  Tier: {}", ROMAN[(tier as usize - 1).min(4)]),
                None => line += "  ·  Tier: Ritual Core",
            }
            if std::env::var_os("VOXEL_REVIEW_RUNES").is_some() && std::env::var_os("VOXEL_REVIEW_RUNEKEY").is_none() {
                ui.scroll_to_cursor(Some(egui::Align::TOP));
            }
            ui.label(RichText::new(line).size(12.0).color(style::PAPER));
            ui.label(RichText::new(words(&text)).size(13.0).color(style::PAPER));
            super::rune_glyphs::strip(ui, &program.root, view.rune_sight, 26.0);
            let slots = format!("Rune Slots: {}/{}", program.slots, runes::rune_capacity(view.wand));
            match &native {
                Some(Ok(_)) => {
                    ui.label(RichText::new(format!("Ready To Bind  ·  {slots}")).size(12.0).color(style::PAPER));
                }
                Some(Err(reason)) => {
                    // Red only when nothing else can carry the phrase; with a deck fallback it is a note.
                    let text = RichText::new(format!("{reason}  ·  {slots}")).size(12.0);
                    ui.label(if matches!(deck, Some(Ok(_))) { text.weak() } else { text.color(ERROR) });
                }
                None => {}
            }
            match deck {
                // A native phrase binds as written; its deck form is not offered.
                Some(Ok(_)) if matches!(native, Some(Ok(_))) => {}
                // The deck's own reason is noise next to a native verdict.
                Some(Err(_)) if native.is_some() && !program.circle => {}
                Some(Ok(cards)) => {
                    let names = cards.iter().map(|&card| adventure::spell_name(card)).collect::<Vec<_>>().join(" → ");
                    ui.label(RichText::new(format!("Deck: {names}")).size(12.0).weak());
                }
                Some(Err(_)) if program.circle => {
                    let (seconds, radius) = adventure::circles::preview(&program);
                    ui.label(RichText::new(format!("Ritual: {seconds:.0}s  ·  Radius: {radius:.1} m  ·  Mana: {:.0}", program.mana)).size(12.0).weak());
                    let missing = program.circle_missing(&table);
                    if !missing.is_empty() {
                        ui.label(RichText::new(format!("Ritual needs {}", missing.join(", "))).size(12.0).color(ERROR));
                    }
                    if view.wand == 0 {
                        ui.label(RichText::new("Ritual needs a held wand").size(12.0).color(ERROR));
                    }
                    ui.label(RichText::new("Condition: stay at the centre while it runs; one circle at a time").size(12.0).weak());
                    if program.sustained() {
                        ui.label(RichText::new("Condition: held circle needs a grimoire and the Wards lesson").size(12.0).weak());
                    }
                }
                Some(Err(reason)) => {
                    ui.label(RichText::new(reason).size(12.0).color(ERROR));
                }
                None => {}
            }
        }
    }
    let discard = egui::CollapsingHeader::new(RichText::new("Runes").size(12.0).color(style::PAPER))
        .id_salt("wand_rune_palette")
        .default_open(true)
        .show(ui, |ui| {
            if let Some((rune, slot)) = palette(ui, view, &mut drag) {
                match slot {
                    Some(at) => ids.insert(at.min(ids.len()), rune),
                    None => ids.push(rune),
                }
                text = phrase_text(&ids);
            }
        })
        .body_response
        .map_or(egui::Rect::NOTHING, |body| body.rect);
    egui::CollapsingHeader::new(RichText::new("Spellbook").size(12.0).color(style::PAPER))
        .id_salt("wand_rune_spellbook")
        .default_open(false)
        .show(ui, |ui| {
            ui.label(RichText::new("Example Phrases").size(11.0).weak());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                for phrase in &table.presets {
                    pick(ui, &words(phrase), phrase, &mut text, view.rune_sight);
                }
            });
            let known: Vec<_> = table.recipes.iter().filter(|recipe| view.can_wield(recipe.spell)).collect();
            if !known.is_empty() {
                ui.label(RichText::new("Known Spells").size(11.0).weak());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                    for recipe in known {
                        pick(ui, adventure::spell_name(recipe.spell), &recipe.phrase, &mut text, view.rune_sight);
                    }
                });
            }
        });
    egui::CollapsingHeader::new(RichText::new("Advanced: Write As Text").size(12.0).color(style::PAPER))
        .id_salt("wand_rune_text")
        .default_open(false)
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::singleline(&mut text)
                    .font(egui::TextStyle::Monospace)
                    .char_limit(160)
                    .hint_text("BOLT then FIRE")
                    .desired_width(width - 8.0),
            );
            super::rune_glyphs::key(ui, view.rune_sight, view.wand, &used, &mut text);
        });
    if finish_rune_drag(ui, &mut ids, &mut drag, hovered, view.rune_sight, discard) {
        text = phrase_text(&ids);
    }
    ui.ctx().data_mut(|d| {
        d.insert_temp(id, text);
        d.insert_temp(drag_id, drag);
    });
    if std::env::var_os("VOXEL_REVIEW_RUNEKEY").is_some() {
        ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
    }
}
