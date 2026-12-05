//! Validated functional copy shared by item, recipe and spell hover cards.
use super::presentation;
use egui::RichText;
use engine_content::descriptions::{self, Description, Tier};

pub(super) fn item(ui: &mut egui::Ui, item: crate::world::inventory::Item) {
    let expanded = ui.input(|input| input.modifiers.shift);
    let count = ui.data_mut(|d| d.remove_temp::<u32>(egui::Id::new("tooltip_stack_count"))).unwrap_or(1).max(1);
    if let crate::world::inventory::Item::Assembled{id,..}=item {
        if let Some(tool)=super::held_art::tool(id) {
            let mining_schema = tool.schema_def().ok().filter(|schema| schema.capabilities.mining.is_some());
            let parts = tool.resolved().unwrap_or_default();
            if let Ok(stats)=tool.stats() {
                ui.label(format!("Durability: {} / {}",tool.durability_left,stats.durability));
                if let Some(schema) = mining_schema {
                    if tool.is_broken() {
                        ui.label(RichText::new("Broken: mines as bare hands").color(presentation::DANGER));
                        if let Ok(material) = tool.head_material() {
                            ui.small(format!("Bring {} to Service at a workbench to repair", material.display_name));
                        }
                    } else {
                        ui.label(format!("Mining: {:.1} · Tier: {}",stats.mining_speed,stats.mining_level));
                        if let Some((_, (part, material))) = schema.parts.iter().zip(&parts)
                            .filter(|(slot, _)| slot.weights.mining_level)
                            .max_by_key(|(_, (_, material))| material.props.mining_level)
                        {
                            ui.small(format!("{} {} sets base tier {}", material.display_name, part.display_name, material.props.mining_level));
                            ui.small(format!("For a higher base tier, compare {} replacements in Service", part.display_name));
                        }
                    }
                } else {
                    ui.label(format!("Mining: {:.1} · Tier: {}",stats.mining_speed,stats.mining_level));
                }
                ui.label(format!("Damage: {:.1} · Slots: {} / {}",crate::world::tool_workshop::attack_damage(&tool),tool.modifiers.len(),tool.modifier_slots().unwrap_or(0)));
            }
            if expanded {
                for (index, (part, material)) in parts.into_iter().enumerate() {
                    ui.label(format!("{}: {}",part.display_name,material.display_name));
                    if let Some(slot) = mining_schema.and_then(|schema| schema.parts.get(index)) {
                        let weights = slot.weights;
                        if weights.mining_level {
                            ui.small(format!("Base tier contribution: {}", material.props.mining_level));
                        }
                        if weights.mining_speed != 0.0 {
                            ui.small(format!("Mining speed contribution: {:+.1}", weights.mining_speed * material.props.mining_speed));
                        }
                    }
                }
                for applied in tool.traits().unwrap_or_default() {
                    if let Some(rule)=engine_tools::TRAITS.iter().find(|r|r.effect==applied.effect) {ui.label(format!("{} ×{}",rule.display_name,applied.stacks));}
                }
                for row in engine_tools::modifiers::ROWS.iter() {
                    let rank=tool.modifiers.iter().filter(|m|**m==row.id).count();
                    if rank>0 {ui.label(format!("{}: {}",row.display_name,rank));}
                }
            }
            return;
        }
    }
    let stats = item.stats_line();
    if !stats.is_empty() {
        ui.label(RichText::new(stats).size(13.0).color(presentation::PAPER));
    }
    for line in crate::world::mining::stat_lines(item) {
        ui.label(RichText::new(line).size(13.0).color(presentation::PAPER));
    }
    body(ui, item.description_entry(), &item.cost_line(), expanded,
        descriptions::flavour(item.name()));
    if expanded {
        ui.label(RichText::new(item.category()).small().color(presentation::MUTED));
        if let Some(rows) = engine_content::conversions::table() {
            for r in rows.iter().filter(|r| r.consumable == item.name() || r.product == item.name()) {
                ui.label(RichText::new(r.label.clone()).small().color(presentation::MUTED));
            }
        }
        if let Some(table) = engine_content::aspects::table() {
            let tags = table.tags_of(item.name());
            if !tags.is_empty() {
                let text: Vec<String> = tags.iter().map(|(a, n)| format!("{a} {n}")).collect();
                ui.label(RichText::new(format!("Aspects: {}", text.join(" · "))).small().color(presentation::MANA));
                let totals = table.primal_totals(item.name());
                let prim: Vec<String> = table.primals.iter().zip(totals).filter(|(_, n)| *n > 0).map(|(a, n)| format!("{a} {n}")).collect();
                ui.label(RichText::new(format!("Primal: {}", prim.join(" · "))).small().color(presentation::MUTED));
            }
        }
        if let Some(block) = item.placeable_block() {
            ui.label(RichText::new(format!("Density {:.0} kg/m³",
                block.material().physics.density)).size(13.0));
            if super::tooltip_schema::rules().show_item_volume {
                ui.label(RichText::new(volume_mass_text(block.material().physics.density, count)).small().color(presentation::MUTED));
            }
        }
    }
}

/// One block is 1 m³; mass is density times count, rounded to whole kg.
pub(super) fn volume_mass_text(density: f32, count: u32) -> String {
    let kg = (density * count as f32).round();
    if count > 1 { format!("Stack {count} m³ · {kg:.0} kg") } else { format!("Volume 1 m³ · Mass {kg:.0} kg") }
}

pub(super) fn show(
    ui: &mut egui::Ui,
    entry: Option<&Description>,
    cost: &str,
    expanded: bool,
) {
    body(ui, entry, cost, expanded, None);
}

fn body(
    ui: &mut egui::Ui,
    entry: Option<&Description>,
    cost: &str,
    expanded: bool,
    flavour: Option<&str>,
) {
    if let Some(entry) = entry
        && entry.tier != Tier::Standard && !entry.text.is_empty() {
            line(ui, &entry.text);
        }
    if !cost.is_empty() {
        ui.label(RichText::new(cost).size(13.0).color(presentation::MANA));
    }
    // Flavour sits after everything a player acts on and before the codex.
    if let Some(flavour) = flavour {
        ui.label(RichText::new(flavour).size(12.5).italics()
            .color(presentation::MUTED.gamma_multiply(0.85)));
    }
    if expanded
        && let Some(entry) = entry.filter(|entry| !entry.codex.is_empty()) {
            ui.separator();
            line(ui, &entry.codex);
        }
}

fn line(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(13.0).color(presentation::MUTED))
        .on_hover_ui(|ui| {
            for keyword in descriptions::keywords(text) {
                ui.strong(&keyword.name);
                ui.label(&keyword.definition);
            }
        });
}
