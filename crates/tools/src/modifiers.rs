use crate::ToolAssembly;
use engine_core::modifiers::{evaluate_attachments, Effect};
#[derive(serde::Deserialize)]
pub struct Modifier {pub id:String,pub display_name:String,pub resource:usize,pub units:u32,pub max_rank:usize,pub min_level:u8,pub effects:Vec<Effect>}
pub fn load_rows(src: &str) -> Result<Vec<Modifier>, String> {
    let rows: Vec<Modifier> = ron::from_str(src).map_err(|e| e.to_string())?;
    for (i, r) in rows.iter().enumerate() {
        if r.max_rank == 0 || r.units == 0 {
            return Err(format!("modifier {i} ({}): invalid rank or units", r.id));
        }
        if rows[..i].iter().any(|p| p.id == r.id) {
            return Err(format!("modifier {i} ({}): duplicate id", r.id));
        }
        for e in &r.effects {
            if !e.add.is_finite() || !e.multiply.is_finite() || e.multiply <= 0.0 {
                return Err(format!("modifier {i} ({}): invalid effect", r.id));
            }
        }
    }
    Ok(rows)
}
pub static ROWS: std::sync::LazyLock<Vec<Modifier>> = std::sync::LazyLock::new(|| {
    match load_rows(include_str!("../../../assets/tools/modifiers.ron")) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("tool modifiers: {e}");
            Vec::new()
        }
    }
});
pub fn stat(tool:&ToolAssembly,name:&str,base:f32)->f32 {
    evaluate_attachments(
        name,
        base,
        &tool.modifiers,
        ROWS.iter().map(|row| (row.id.as_str(), row.effects.as_slice())),
    )
}
pub fn validate_tool(tool:&ToolAssembly)->Result<(),String> {
    if tool.modifiers.len()>tool.modifier_slots().map_err(|e|e.to_string())? as usize {return Err("Modifier Slots Full".into())}
    for id in &tool.modifiers {
        let row=ROWS.iter().find(|r|&r.id==id).ok_or("Unknown Modifier")?;
        if tool.modifiers.iter().filter(|m|*m==id).count()>row.max_rank || tool.level<row.min_level {return Err("Modifier Limit".into())}
    }
    Ok(())
}
pub fn apply(tool:&mut ToolAssembly,id:&str)->Result<(),String> {
    let mut next=tool.clone();next.modifiers.push(id.to_owned());validate_tool(&next)?;
    // Added capacity starts empty; sharpening cannot leave durability above its new cap.
    next.durability_left=next.durability_left.min(next.stats().map_err(|e|e.to_string())?.durability);
    *tool=next;Ok(())
}
