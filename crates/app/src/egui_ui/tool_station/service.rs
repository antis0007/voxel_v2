//! Part Builder and Service tabs of the workbench page.
use super::*;

/// Part kinds as a pickable row, then every material that can make one, with its cost.
pub(super) fn parts(ui:&mut egui::Ui,inv:&SurvivalInventory,bench:bool,action:&mut UiAction){
    let id=egui::Id::new("tool_station_part");
    let mut kind=ui.ctx().data_mut(|d|d.get_temp::<usize>(id).unwrap_or(0)).min(PARTS.part_kinds.len()-1);
    ui.horizontal_wrapped(|ui|{
        for (i,p) in PARTS.part_kinds.iter().enumerate(){
            let response=icon(ui,icons::Icon::ToolPart(i as u8,0),40.0).on_hover_text(&p.display_name);
            if kind==i {ui.painter().rect_stroke(response.rect,0.0,egui::Stroke::new(1.0,presentation::AMBER),egui::StrokeKind::Inside);}
            if response.clicked(){kind=i;}
        }
    });
    let units=u32::from(PARTS.part_kinds[kind].material_cost)*64;
    ui.horizontal(|ui|{
        ui.strong(&PARTS.part_kinds[kind].display_name);
        ui.weak(format!("Material ×{}",units/64));
    });
    egui::Grid::new("part_materials").min_col_width(36.0).striped(true).show(ui,|ui|{
        for (m,row) in MATERIALS.iter().enumerate().filter(|(i,_)|tool_workshop::supply(*i).is_some()){
            let cast=tool_workshop::supply(m).is_some_and(|r|r.cast);
            let paid=tool_workshop::pay(&mut inv.clone(),m,units);
            let response=icon(ui,icons::Icon::ToolPart(kind as u8,m as u8),32.0);
            recipe_links::item(ui,&response,Item::Part{kind:kind as u8,material:m as u8});
            ui.label(&row.display_name);
            let cost=tool_workshop::material_cost(m,units,inv.voxel_m)
                .map_or_else(||"Unavailable".into(),|(item,n)|format!("{} ×{n:.0}",item.name()));
            let response=ui.label(RichText::new(cost).color(if paid {presentation::MUTED} else {presentation::DANGER}));
            if let Some((item,_))=tool_workshop::material_cost(m,units,inv.voxel_m) {recipe_links::item(ui,&response,item);}
            if cast {ui.weak("Casting Required");}
            else if ui.add_enabled(bench&&paid,egui::Button::new("Build")).clicked(){send(action,Action::Part(kind as u8,m as u8));}
            ui.end_row();
        }
    });
    ui.add_space(6.0);
    ui.horizontal(|ui|{
        let response=icon(ui,icons::Icon::ToolCast(kind as u8),36.0);
        recipe_links::item(ui,&response,Item::Cast(kind as u8));
        let clay=format!("Clay ×{}",tool_workshop::mold_cost(inv.voxel_m));
        let response=ui.add_enabled(bench,egui::Button::new("Clay Mold")).on_hover_text(&clay);
        let browsing=recipe_links::item(ui,&response,Item::Cast(kind as u8));
        if !browsing&&response.clicked(){send(action,Action::Mold(kind as u8));}
        let response=ui.add_enabled(bench,egui::Button::new("Ingot Mold")).on_hover_text(&clay);
        let browsing=recipe_links::item(ui,&response,Item::Cast(255));
        if !browsing&&response.clicked(){send(action,Action::Mold(255));}
    });
    ui.ctx().data_mut(|d|d.insert_temp(id,kind));
}

/// Owned tools as a row; the chosen one shows wear, repair, part swaps and modifiers.
pub(super) fn service(ui:&mut egui::Ui,view:&crate::world::adventure::View,inv:&SurvivalInventory,bench:bool,action:&mut UiAction){
    let owned:Vec<_>=view.tool_bank.iter().enumerate().filter(|(i,_)|tool_workshop::owns(inv,*i as u16)).collect();
    let selected_id=egui::Id::new("serviced_tool");
    let mut chosen=ui.ctx().data_mut(|d|d.get_temp::<usize>(selected_id).unwrap_or(0));
    if !owned.iter().any(|(i,_)|*i==chosen){chosen=owned.first().map_or(0,|(i,_)|*i);}
    ui.horizontal_wrapped(|ui|{for (i,t) in &owned {
        let response=icon(ui,held_art::tool_icon(t),40.0);
        let browsing=recipe_links::owned(ui,&response,inv,*i as u16);
        if response.clicked()&&!browsing {chosen=*i;}
        if chosen==*i {ui.painter().rect_stroke(response.rect,0.0,egui::Stroke::new(1.0,presentation::AMBER),egui::StrokeKind::Inside);}
    }});
    let Some((_,tool))=owned.iter().find(|(i,_)|*i==chosen) else {ui.weak("No Tools");return};
    let slot_id = selected_id.with(chosen);
    let mut slot = ui.ctx().data_mut(|d| d.get_temp::<u8>(slot_id).unwrap_or(0));
    if usize::from(slot) >= tool.parts.len() { slot = 0; }
    ui.separator();
    ui.horizontal_top(|ui|{
        ui.vertical(|ui|{
            ui.strong(tool.schema_def().map_or("Tool",|s|s.display_name.as_str()));
            let response=icon(ui,held_art::tool_icon(tool),96.0);
            recipe_links::owned(ui,&response,inv,chosen as u16);
            stats(ui,tool);
            let full=tool.stats().map_or(1,|s|s.durability);
            ui.add(egui::ProgressBar::new(tool.durability_left as f32/full as f32).desired_width(180.0).text(format!("{} / {}",tool.durability_left,full)));
            ui.label(format!("Level {} · XP {} · Free Slots {}",tool.level,tool.xp,usize::from(tool.modifier_slots().unwrap_or(0)).saturating_sub(tool.modifiers.len())));
            ui.label("Component");
            for (index, (kind, id)) in tool.parts.iter().enumerate() {
                let Ok(index) = u8::try_from(index) else { break };
                let name = &PARTS.part_kinds[kind_index(kind)].display_name;
                let material = MATERIALS.iter().find(|m| &m.id == id)
                    .map_or(id.0.as_str(), |m| m.display_name.as_str());
                ui.selectable_value(&mut slot, index, format!("{}: {name} · {material}", usize::from(index) + 1));
            }
            ui.ctx().data_mut(|d| d.insert_temp(slot_id, slot));
            match tool_workshop::prepare_repair(tool, &mut inv.clone(), chosen as u16, slot) {
                Ok(tool_workshop::RepairQuote { material, cost: (item, count), next, paid }) => {
                    let can_repair = bench && paid;
                    ui.horizontal_wrapped(|ui| {
                        if ui.add_enabled(can_repair, egui::Button::new("Repair")).clicked() {
                            send(action, Action::RepairComponent {
                                id: chosen as u16, slot, material: material as u32,
                                before: tool.durability_left, after: next.durability_left,
                            });
                        }
                        let response = ui.weak(format!("{} ×{count:.0}", item.name()));
                        recipe_links::item(ui, &response, item);
                        ui.weak(format!("+{} durability", next.durability_left - tool.durability_left));
                    });
                }
                Err(reason) => { ui.weak(reason); }
            }
        });
        ui.separator();
        ui.vertical(|ui|{
            ui.label(RichText::new("Replace Part").color(presentation::AMBER));
            ui.horizontal_wrapped(|ui| {
                let mut available = false;
                for (index, row) in MATERIALS.iter().enumerate() {
                    let Ok(material) = u8::try_from(index) else { break };
                    let Ok((spare, next)) = tool_workshop::preview_replacement(tool, inv, chosen as u16, slot, material) else { continue };
                    let Item::Part { kind, .. } = spare else { continue };
                    available = true;
                    let response = icon(ui, icons::Icon::ToolPart(kind, material), 32.0).on_hover_ui(|ui| {
                        ui.strong(&row.display_name);
                        compare(ui, tool, &next);
                        ui.weak(format!("Remaining durability: {} → {}", tool.durability_left, next.durability_left));
                        ui.weak("Uses one spare. Old part consumed.");
                    });
                    let browsing = recipe_links::item(ui, &response, spare);
                    if bench && !browsing && response.clicked() {
                        send(action, Action::Replace(chosen as u16, slot, material));
                    }
                }
                if !available {
                    ui.weak("No compatible spare for this component");
                }
            });
            ui.add_space(6.0);
            ui.label(RichText::new("Modifiers").color(presentation::AMBER));
            if !tool.modifiers.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.strong("Active:");
                    for row in engine_tools::modifiers::ROWS.iter() {
                        let rank = tool.modifiers.iter().filter(|id| *id == &row.id).count();
                        if rank > 0 {
                            ui.label(format!("{} ×{}", row.display_name, rank));
                        }
                    }
                });
                let mut baseline = (**tool).clone();
                baseline.modifiers.clear();
                ui.weak("Compared with no modifiers");
                compare(ui, &baseline, tool);
                let reforge = tool_workshop::prepare_reforge(tool, &mut inv.clone(), chosen as u16);
                let enabled = bench && matches!(&reforge, Ok((_, true)));
                let button = ui.add_enabled(enabled, egui::Button::new("Reforge"));
                if button.on_hover_ui(|ui| {
                    ui.label("Rerolls every modifier into new ones. Costs the first modifier's material.");
                    match &reforge {
                        Ok((next, paid)) => {
                            compare(ui, tool, next);
                            if !*paid { ui.label("Missing Material"); }
                        }
                        Err(reason) => { ui.label(reason); }
                    }
                }).clicked() {
                    send(action, Action::Reforge { id: chosen as u16, expected_count: tool.modifiers.len() as u8 });
                }
            }
            egui::Grid::new("tool_modifiers").min_col_width(36.0).show(ui,|ui|{
                for(i,row)in engine_tools::modifiers::ROWS.iter().enumerate(){
                    let preview = tool_workshop::prepare_modifier(tool, &mut inv.clone(), chosen as u16, row);
                    let hint=engine_content::descriptions::hint(&row.display_name);
                    let rank = tool.modifiers.iter().filter(|id| *id == &row.id).count();
                    let cost = Item::Resource(row.resource as u8);
                    let quantity = f64::from(row.units) / 64.0;
                    let label = format!("{} {}/{} · {} ×{}", row.display_name, rank, row.max_rank, cost.name(), quantity);
                    let enabled = bench && matches!(&preview, Ok((_, true)));
                    let button = ui.add_enabled(enabled, egui::Button::new(label));
                    if button.on_hover_ui(|ui| {
                        if let Some(line) = hint {
                            ui.label(line);
                        }
                        match &preview {
                            Ok((next, paid)) => {
                                compare(ui, tool, next);
                                if !*paid {
                                    ui.label("Missing Material");
                                }
                            }
                            Err(reason) => { ui.label(reason); }
                        }
                    }).clicked() {
                        send(action, Action::ModifyAt {
                            id: chosen as u16,
                            index: i as u8,
                            expected_count: tool.modifiers.len() as u8,
                        });
                    }
                    ui.weak(format!("{} ×{:.2}",crate::world::expedition::NAMES[row.resource],row.units as f32/64.0));
                    if let Some(line)=hint{ui.label(RichText::new(line).size(12.0).weak());}
                    ui.end_row();
                }
            });
        });
    });
    ui.ctx().data_mut(|d|d.insert_temp(selected_id,chosen));
}
