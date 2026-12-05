//! Authoritative part construction and persistent tool ownership.
use super::{World, BlockId, inventory::{Item, ItemStack, SurvivalInventory, resources}};
use engine_tools::{ToolAssembly, PARTS, MATERIALS};
use std::sync::LazyLock;

pub const MAX_TOOLS: usize = 4096;
/// Tool attack ratings share the world's 100-health combat scale.
pub fn attack_damage(tool:&ToolAssembly)->f32 {
    if tool.is_broken(){1.0}else{tool.stats().map_or(1.0,|s|s.attack.max(0.0)*4.0)}
}
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
pub enum Action {
    Part(u8,u8), Mold(u8), Assemble(u16,[u8;8]), Repair(u16), Modify(u16,u8),
    Replace(u16,u8,u8),
    RepairComponent { id: u16, slot: u8, material: u32, before: u32, after: u32 },
    ModifyAt { id: u16, index: u8, expected_count: u8 },
    Reforge { id: u16, expected_count: u8 },
}
#[derive(serde::Deserialize)]
pub struct Supply { pub material: String, pub block: Option<BlockId>, pub resource: Option<usize>, pub cast: bool }
pub static SUPPLIES: LazyLock<Vec<Supply>> = LazyLock::new(|| {
    let mut rows:Vec<Supply>=match ron::from_str(include_str!("../../../../assets/tools/workshop.ron")) {
        Ok(rows)=>rows,
        Err(e)=>{eprintln!("assets/tools/workshop.ron: bad supply rows, using none: {e}"); Vec::new()}
    };
    for m in MATERIALS.iter() {
        if rows.iter().any(|r|r.material==m.id.0) {continue;}
        if let Some(name)=&m.block {if let Ok(block)=ron::from_str::<BlockId>(name) {
            rows.push(Supply{material:m.id.0.clone(),block:Some(block),resource:None,cast:block.material().sim.melts_into.is_some()});
        }}
    }
    let resources = engine_content::factory_resources::resource_table();
    rows.retain_mut(|r| {
        let Some(material) = engine_tools::material(&r.material) else {
            eprintln!("assets/tools/workshop.ron: unknown tool material {:?}, row dropped", r.material);
            return false;
        };
        if r.cast {
            if let Some(ingot) = resources.material_form_id(material.id.as_str(), "ingot") {
                if r.resource.is_some_and(|id| id != ingot) {
                    eprintln!("assets/tools/workshop.ron: {:?} uses resource {:?}, expected ingot form {ingot}; row dropped", r.material, r.resource);
                    return false;
                }
                let speed = material.props.mining_speed;
                if !(speed.is_finite() && speed >= 0.0) {
                    eprintln!("assets/tools/materials.ron: {:?} mining_speed invalid ({speed}); row dropped", r.material);
                    return false;
                }
                r.resource = Some(ingot);
            }
        }
        if r.resource.is_some_and(|i| i >= super::factory::RESOURCE_COUNT) {
            eprintln!("assets/tools/workshop.ron: {:?} references unknown resource {:?}; row dropped", r.material, r.resource);
            return false;
        }
        true
    });
    rows
});
pub fn supply(material: usize) -> Option<&'static Supply> {
    let id=&MATERIALS.get(material)?.id.0;
    SUPPLIES.iter().find(|r| &r.material==id)
}
/// The same physical block-volume conversion used by payment, for cost displays.
pub fn material_cost(material:usize,units:u32,voxel_m:f32)->Option<(Item,f64)> {
    let row=supply(material)?;
    if let Some(resource)=row.resource {Some((Item::Resource(resource as u8),f64::from(units)/64.0))}
    else {row.block.map(|b|(Item::Block(b),(f64::from(units)/(64.0*f64::from(voxel_m).powi(3))).ceil()))}
}
pub fn mold_cost(voxel_m:f32)->u32 {(1.0/voxel_m.powi(3)).round() as u32}
pub fn pay(inv:&mut SurvivalInventory, material:usize, units:u32)->bool {
    let Some(row)=supply(material) else {return false};
    if let Some(resource)=row.resource { resources::exchange(inv,&[(resource,units)],&[]) }
    else if let Some((item,count))=material_cost(material,units,inv.voxel_m) { inv.remove_item(item,count as u32) } else {false}
}
pub const REPAIR_COST_UNITS: u32 = 64;

pub struct RepairQuote {
    pub material: usize,
    pub cost: (Item, f64),
    pub next: ToolAssembly,
    pub paid: bool,
}

/// Prepare a component repair against a staged inventory. An unpaid quote is display only.
pub fn prepare_repair(
    tool: &ToolAssembly,
    staged_inventory: &mut SurvivalInventory,
    id: u16,
    slot: u8,
) -> Result<RepairQuote, String> {
    let mut destinations = staged_inventory.hotbar.iter().chain(&staged_inventory.pack)
        .chain(std::iter::once(&staged_inventory.offhand))
        .chain(std::iter::once(&staged_inventory.cursor))
        .flatten().filter(|s| matches!(s.item, Item::Assembled { id: i, .. } if i == id));
    if !destinations.next().is_some_and(|stack| stack.count == 1)
        || destinations.next().is_some()
    {
        return Err("Exactly One Tool Required".into());
    }

    let slot = usize::from(slot);
    let (_, material_id) = tool.parts.get(slot).ok_or("Unknown Part")?;
    let mut next = tool.clone();
    let restored = next.repair_component(slot, 1).ok_or("Invalid Component Repair")?;
    if restored == 0 {
        return Err("Already Repaired".into());
    }
    let material = MATERIALS.iter().position(|m| &m.id == material_id).ok_or("Unknown Material")?;
    let cost = material_cost(material, REPAIR_COST_UNITS, staged_inventory.voxel_m)
        .ok_or("Material Unavailable")?;
    let paid = pay(staged_inventory, material, REPAIR_COST_UNITS);
    Ok(RepairQuote { material, cost, next, paid })
}

/// Validate a swap and compute the resulting assembly before spending the spare.
pub fn preview_replacement(
    tool: &ToolAssembly,
    inv: &SurvivalInventory,
    id: u16,
    slot: u8,
    material: u8,
) -> Result<(Item, ToolAssembly), String> {
    if !owns(inv, id) {
        return Err("Tool Required".into());
    }
    let index = usize::from(slot);
    let (part, old) = tool.parts.get(index).ok_or("Unknown Part")?;
    let row = MATERIALS.get(usize::from(material)).ok_or("Unknown Material")?;
    if old == &row.id {
        return Err("Material Unchanged".into());
    }
    let kind = PARTS.part_kinds.iter().position(|p| &p.id == part).ok_or("Unknown Part")?;
    let kind = u8::try_from(kind).map_err(|_| "Part Kind Unavailable")?;
    let spare = Item::Part { kind, material };
    if inv.count_item(spare) == 0 {
        return Err("Part Required".into());
    }
    let mut next = tool.clone();
    next.replace_part(index, &row.id).map_err(|e| e.to_string())?;
    Ok((spare, next))
}

/// Prepare a modifier against a staged inventory. An unpaid result is only a stat preview.
pub fn prepare_modifier(
    tool: &ToolAssembly,
    staged_inventory: &mut SurvivalInventory,
    id: u16,
    row: &engine_tools::modifiers::Modifier,
) -> Result<(ToolAssembly, bool), String> {
    if !owns(staged_inventory, id) {
        return Err("Tool Required".into());
    }
    let mut next = tool.clone();
    engine_tools::modifiers::apply(&mut next, &row.id)?;
    let paid = resources::exchange(staged_inventory, &[(row.resource, row.units)], &[]);
    Ok((next, paid))
}

/// Reforge: reroll a tool's modifiers into the same number of seeded ones. Costs the
/// first current modifier's material. The seed hashes the tool id, xp and current
/// modifiers, so each reforge is deterministic yet differs from the last.
pub fn prepare_reforge(
    tool: &ToolAssembly,
    staged_inventory: &mut SurvivalInventory,
    id: u16,
) -> Result<(ToolAssembly, bool), String> {
    use engine_core::hash::hash_u32;
    if !owns(staged_inventory, id) {
        return Err("Tool Required".into());
    }
    let rows = &engine_tools::modifiers::ROWS;
    let first = tool.modifiers.first().ok_or("No Modifiers")?;
    let cost = rows.iter().find(|r| &r.id == first).ok_or("Unknown Modifier")?;
    let mut seed = hash_u32(u32::from(id) ^ 0x7e1f_0a2b ^ tool.xp);
    for b in tool.modifiers.iter().flat_map(|m| m.bytes()) {
        seed = hash_u32(seed ^ u32::from(b));
    }
    let mut next = tool.clone();
    next.modifiers.clear();
    for k in 0..(tool.modifiers.len() as u32 * 4) {
        if next.modifiers.len() == tool.modifiers.len() { break; }
        let pick = &rows[hash_u32(seed ^ k.wrapping_mul(0x9e37_79b9)) as usize % rows.len()].id;
        let _ = engine_tools::modifiers::apply(&mut next, pick);
    }
    if next.modifiers.is_empty() {
        return Err("Reforge Failed".into());
    }
    let paid = resources::exchange(staged_inventory, &[(cost.resource, cost.units)], &[]);
    Ok((next, paid))
}

/// Resolve the required inventory items and preview the assembly in schema order.
/// Entries beyond the required slots are padding in the workshop action.
pub(crate) fn resolve_assembly(
    schema: &engine_tools::ToolSchema,
    materials: &[u8],
) -> Result<(Vec<Item>, ToolAssembly), String> {
    let materials = materials.get(..schema.parts.len()).ok_or("Too Many Parts")?;
    let mut items = Vec::with_capacity(materials.len());
    let mut selected = Vec::with_capacity(materials.len());
    for (part, &material) in schema.parts.iter().zip(materials) {
        let kind = PARTS.part_kinds.iter().position(|p| p.id == part.kind).ok_or("Unknown Part")?;
        let kind = u8::try_from(kind).map_err(|_| "Part Kind Unavailable")?;
        let row = MATERIALS.get(usize::from(material)).ok_or("Unknown Material")?;
        items.push(Item::Part { kind, material });
        selected.push(row.id.clone());
    }
    let tool = ToolAssembly::new(&schema.id, &selected).map_err(|e| e.to_string())?;
    Ok((items, tool))
}

fn insert(inv:&mut SurvivalInventory,item:Item)->bool { inv.try_insert(ItemStack::new(item,1)).1==0 }
pub fn action(w:&mut World,action:Action) {
    let mut inv=w.inventory.clone();
    let result:Result<(),String>=(|| {
        match action {
            Action::Part(kind,material) => {
                let part=PARTS.part_kinds.get(kind as usize).ok_or("Unknown Part")?;
                let row=supply(material as usize).ok_or("Material Unavailable")?;
                if row.cast {return Err("Casting Required".into())}
                if !pay(&mut inv,material as usize,u32::from(part.material_cost)*64) {return Err("Missing Material".into())}
                if !insert(&mut inv,Item::Part{kind,material}) {return Err("Inventory Full".into())}
            }
            Action::Mold(kind) => {
                if kind != 255 && PARTS.part_kinds.get(kind as usize).is_none() {return Err("Unknown Part".into())}
                if !inv.remove_item(Item::Block(BlockId::Clay),mold_cost(inv.voxel_m)) {return Err("Clay Required".into())}
                if !insert(&mut inv,Item::Cast(kind)) {return Err("Inventory Full".into())}
            }
            Action::Assemble(schema,materials) => {
                if w.adventure.tool_bank.len()>=MAX_TOOLS {return Err("Tool Storage Full".into())}
                let def=PARTS.schemas.get(schema as usize).ok_or("Unknown Tool")?;
                let (parts, tool) = resolve_assembly(def, &materials)?;
                for part in parts {
                    if !inv.remove_item(part, 1) {
                        return Err("Missing Parts".into());
                    }
                }
                let id=w.adventure.tool_bank.len() as u16;
                if !insert(&mut inv,Item::Assembled{id,schema}) {return Err("Inventory Full".into())}
                w.adventure.tool_bank.push(tool);
            }
            Action::Replace(id, slot, material) => {
                let assembly = w.adventure.tool_bank.get_mut(usize::from(id)).ok_or("Unknown Tool")?;
                let (spare, next) = preview_replacement(assembly, &inv, id, slot, material)?;
                if !inv.remove_item(spare, 1) {
                    return Err("Part Required".into());
                }
                // The removed fitting is spent.
                *assembly = next;
            }
            Action::Repair(_) => return Err("Repair Preview Required".into()),
            Action::RepairComponent { id, slot, material: expected, before, after } => {
                let tool = w.adventure.tool_bank.get_mut(usize::from(id)).ok_or("Unknown Tool")?;
                let quote = prepare_repair(tool, &mut inv, id, slot)?;
                if quote.material != expected as usize || tool.durability_left != before || quote.next.durability_left != after {
                    return Err("Repair Preview Changed".into());
                }
                if !quote.paid {
                    return Err("Repair Material Required".into());
                }
                *tool = quote.next;
            }
            Action::Modify(..) => return Err("Modifier Preview Required".into()),
            Action::ModifyAt { id, index, expected_count } => {
                if !owns(&inv, id) {
                    return Err("Tool Required".into());
                }
                let row = engine_tools::modifiers::ROWS.get(usize::from(index)).ok_or("Unknown Modifier")?;
                let tool = w.adventure.tool_bank.get_mut(usize::from(id)).ok_or("Unknown Tool")?;
                if tool.modifiers.len() != usize::from(expected_count) {
                    return Err("Modifier Preview Changed".into());
                }
                let (next, paid) = prepare_modifier(tool, &mut inv, id, row)?;
                if !paid {
                    return Err("Missing Material".into());
                }
                *tool = next;
            }
            Action::Reforge { id, expected_count } => {
                let tool = w.adventure.tool_bank.get_mut(usize::from(id)).ok_or("Unknown Tool")?;
                if tool.modifiers.len() != usize::from(expected_count) {
                    return Err("Reforge Preview Changed".into());
                }
                let (next, paid) = prepare_reforge(tool, &mut inv, id)?;
                if !paid {
                    return Err("Missing Material".into());
                }
                *tool = next;
            }
        }
        Ok(())
    })();
    match result {Ok(())=>{w.inventory=inv;w.sync_from_inventory();},Err(e)=>w.expedition.say(&e)}
}
pub fn owns(inv:&SurvivalInventory,id:u16)->bool {
    inv.hotbar.iter().chain(&inv.pack).chain(std::iter::once(&inv.offhand)).chain(std::iter::once(&inv.cursor)).flatten().any(|s|matches!(s.item,Item::Assembled{id:i,..} if i==id))
}
pub fn encode(bank:&[ToolAssembly],bytes:&mut Vec<u8>)->anyhow::Result<()> {
    bytes.extend_from_slice(&(bank.len() as u32).to_le_bytes());
    for tool in bank {let mut data=Vec::new();tool.encode(&mut data)?;bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());for b in data {bytes.extend_from_slice(&u32::from(b).to_le_bytes());}}
    Ok(())
}
pub fn decode(read:&mut impl FnMut()->anyhow::Result<u32>)->anyhow::Result<Vec<ToolAssembly>> {
    let count=read()? as usize;anyhow::ensure!(count<=MAX_TOOLS,"Too many tools");
    let mut out=Vec::with_capacity(count);
    for _ in 0..count {
        let len=read()? as usize;anyhow::ensure!(len<=16384,"Tool record too large");
        let mut data=Vec::with_capacity(len);for _ in 0..len {let b=read()?;anyhow::ensure!(b<=255,"Invalid tool byte");data.push(b as u8);}
        let (mut tool, used) = ToolAssembly::decode_save_record(&data)?;
        anyhow::ensure!(used == len, "Trailing tool data");
        anyhow::ensure!(tool.level == engine_tools::progression::level_for_xp(&PARTS.progression, tool.xp), "Invalid tool level");
        engine_tools::modifiers::validate_tool(&tool).map_err(anyhow::Error::msg)?;
        tool.reconcile_durability()?;
        tool.traits()?;
        out.push(tool);
    }
    Ok(out)
}

#[derive(serde::Deserialize)]
pub struct LootTier { pub tier: u32, pub chance: f32, pub materials: Vec<String>, pub affixes: usize, pub rarity: String, #[serde(default)] pub sockets: usize, #[serde(default)] pub gems: Vec<String> }
pub static LOOT: LazyLock<Vec<LootTier>> = LazyLock::new(|| {
    let mut rows:Vec<LootTier>=match ron::from_str(include_str!("../../../../assets/tools/loot.ron")) {
        Ok(rows)=>rows,
        Err(err)=>{eprintln!("assets/tools/loot.ron: {err}; no tool loot"); return Vec::new();}
    };
    rows.retain(|r|{
        let ok=!r.materials.is_empty() && (0.0..=1.0).contains(&r.chance);
        if !ok {eprintln!("assets/tools/loot.ron: dropping bad tier {}",r.tier);}
        ok
    });
    rows
});
/// Seeded part-built gear for one loot roll: a random schema in a tier material
/// with up to `affixes` modifiers that pass the same checks a save load applies.
pub fn roll_loot_gear(seed:u32,tier:u32)->Option<(ToolAssembly,&'static str)> {
    use engine_core::hash::{hash01, hash_u32};
    let row=LOOT.iter().find(|r|r.tier==tier)?;
    if hash01(hash_u32(seed^0x51ed_270b))>=row.chance {return None}
    let material=engine_tools::MaterialId::new(&row.materials[hash_u32(seed^0x0a1b) as usize%row.materials.len()]);
    let start=hash_u32(seed^0x2c3d) as usize;
    let mut tool=(0..PARTS.schemas.len()).find_map(|i| {
        let def=&PARTS.schemas[(start+i)%PARTS.schemas.len()];
        ToolAssembly::new(&def.id,&vec![material.clone();def.parts.len()]).ok()
    })?;
    let rows=&engine_tools::modifiers::ROWS;
    for k in 0..row.affixes as u32 {
        if rows.is_empty() {break}
        let id=&rows[hash_u32(seed^k.wrapping_mul(0x9e37_79b9)^0x4e5f) as usize%rows.len()].id;
        let _=engine_tools::modifiers::apply(&mut tool,id);
    }
    if !row.gems.is_empty() {
        for k in 0..row.sockets as u32 {
            let id=&row.gems[hash_u32(seed^k.wrapping_mul(0x85eb_ca6b)^0x7a11) as usize%row.gems.len()];
            let _=engine_tools::modifiers::apply(&mut tool,id);
        }
    }
    Some((tool,row.rarity.as_str()))
}
/// Drops rolled gear at `at`, banking it like an assembled tool.
/// `bank` is the live tool bank (the adventure may be lent out of `w` while it ticks).
pub fn drop_loot_gear(bank:&mut Vec<ToolAssembly>,w:&mut World,seed:u32,tier:u32,at:glam::Vec3) {
    if !w.rules.systems.enabled("forging") || bank.len()>=MAX_TOOLS {return}
    let Some((tool,rarity))=roll_loot_gear(seed,tier) else {return};
    let Some(schema)=PARTS.schemas.iter().position(|s|s.id==tool.schema).and_then(|s|u16::try_from(s).ok()) else {return};
    let name=PARTS.schemas[usize::from(schema)].display_name.to_lowercase();
    let id=bank.len() as u16;
    bank.push(tool);
    w.inventory.dropped.push(super::inventory::DroppedStack{pos:at,stack:ItemStack::new(Item::Assembled{id,schema},1)});
    w.expedition.say(format!("A {rarity} {name} clatters to the ground."));
}

static PART_NAMES: LazyLock<Vec<Vec<String>>> =LazyLock::new(|| PARTS.part_kinds.iter().map(|p|MATERIALS.iter().map(|m|format!("{} {}",m.display_name,p.display_name)).collect()).collect());
static MOLD_NAMES: LazyLock<Vec<String>> = LazyLock::new(|| PARTS.part_kinds.iter().map(|p|format!("{} Mold",p.display_name)).collect());
pub fn part_name(kind:u8,material:u8)->&'static str {PART_NAMES.get(kind as usize).and_then(|v|v.get(material as usize)).map_or("Part",String::as_str)}
pub fn mold_name(kind:u8)->&'static str {if kind==255 {"Ingot Mold"} else {MOLD_NAMES.get(kind as usize).map_or("Mold",String::as_str)}}
