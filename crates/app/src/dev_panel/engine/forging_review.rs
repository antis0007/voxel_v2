//! In-game acceptance for A02-01. Fixture provisioning is separate from station gameplay.
use crate::player::Player;
use crate::world::{
    BlockId, World, factory, mining,
    inventory::{Item, ItemStack, SlotAddr},
    rules::GameMode,
    tool_workshop,
};
use engine_tools::{MATERIALS, PARTS};
use glam::{IVec3, Vec3};
use serde_json::{Value, json};
use std::collections::HashSet;

fn observation(world: &World) -> Value {
    let bank: Vec<_> = world.adventure.tool_bank.iter().map(|assembly| {
        let stats = assembly.stats().ok();
        json!({"schema": assembly.schema, "parts": assembly.parts,
            "mining_speed": stats.as_ref().map(|row| row.mining_speed),
            "attack": stats.as_ref().map(|row| row.attack)})
    }).collect();
    let equipped: Vec<_> = world.inventory.equipment.iter().flatten().filter_map(|stack| {
        let Item::Assembled { id, schema } = stack.item else { return None; };
        Some(json!({"id":id, "schema":PARTS.schemas.get(usize::from(schema)).map(|row| &row.id),
            "slot":stack.item.equip_slot().map(|slot| slot as u8), "count":stack.count}))
    }).collect();
    let inventory: Vec<_> = world.inventory.hotbar.iter().chain(&world.inventory.pack)
        .flatten().filter_map(|stack| {
            let Item::Assembled { id, .. } = stack.item else { return None; };
            Some(json!({"id":id,"count":stack.count}))
        }).collect();
    json!({"bank":bank,"equipment":equipped,"inventory":inventory,
        "armor_reduction":world.inventory.armor_reduction_with_assemblies(&world.adventure.tool_bank)})
}

pub(crate) fn forge_review_active() -> bool {
    std::env::var_os("VOXEL_FORGE_PARITY_REVIEW").is_some_and(|value| value == "1")
        && std::env::var_os("VOXEL_CAPTURE_DIR").map(std::path::PathBuf::from)
            .is_some_and(|root| std::env::var_os("VOXEL_SAVE_DIR").map(std::path::PathBuf::from)
                == Some(root.join("disposable-saves")))
}

pub(super) fn run(world: &mut World, player: &Player, material: Option<&str>) -> Result<Value, String> {
    if !forge_review_active() {
        return Err("Forge review requires a disposable save directory".into());
    }
    let Some(material) = material else { return Ok(observation(world)); };
    if !world.adventure.tool_bank.is_empty() {
        return Err("Start the forge fixture in a fresh world".into());
    }
    let material_index = MATERIALS.iter().position(|row| row.id.as_str() == material)
        .and_then(|index| u8::try_from(index).ok()).ok_or("Unknown forge fixture material")?;
    let schema_index = |id: &str| PARTS.schemas.iter().position(|row| row.id == id)
        .and_then(|index| u16::try_from(index).ok()).ok_or("Missing forge fixture schema");
    let armor = (0..PARTS.schemas.len()).filter_map(|index| u16::try_from(index).ok())
        .find(|&schema| Item::Assembled { id: 0, schema }.equip_slot().is_some())
        .ok_or("No wearable assembly schema is registered")?;
    let schemas = [schema_index("pickaxe")?, schema_index("sword")?, armor];

    let mut rules = world.rules;
    rules.mode = GameMode::Survival;
    rules.systems.set("forging", true);
    world.set_rules(rules);
    let bench = player.pos.floor().as_ivec3() + IVec3::X * 2;
    world.set(bench, BlockId::Workbench);
    world.factory.bench = Some(bench);

    for (index, schema) in schemas.into_iter().enumerate() {
        let materials = [material_index; 8];
        let action = factory::Action::ToolWorkshop(tool_workshop::Action::Assemble(schema, materials));
        let definition = &PARTS.schemas[usize::from(schema)];
        let (requirements, expected) = tool_workshop::resolve_assembly(definition, &materials)?;
        let output = Item::Assembled { id: index as u16, schema };

        factory::action(world, player.pos, action);
        if world.adventure.tool_bank.len() != index || world.inventory.count_item(output) != 0 {
            return Err(format!("{} accepted missing parts", definition.id));
        }
        if index == 0 {
            let available = world.inventory.clone();
            let fill = Some(ItemStack::new(Item::Block(BlockId::Stone), 1));
            world.inventory.hotbar.fill(fill);
            world.inventory.pack.fill(fill);
            let mut distinct = Vec::new();
            for &part in &requirements {
                if !distinct.contains(&part) {
                    distinct.push(part);
                }
            }
            for (slot, part) in distinct.into_iter().enumerate() {
                let count = requirements.iter().filter(|&&entry| entry == part).count() as u32;
                world.inventory.hotbar[slot] = Some(ItemStack::new(part, count + 1));
            }
            let before = world.inventory.clone();
            factory::action(world, player.pos, action);
            let unchanged = world.inventory.hotbar == before.hotbar && world.inventory.pack == before.pack
                && world.adventure.tool_bank.is_empty();
            world.inventory = available;
            if !unchanged {
                return Err("A full destination consumed parts or added a bank entry".into());
            }
        }
        for &part in &requirements {
            if world.inventory.try_insert(ItemStack::new(part, 1)).1 != 0 {
                return Err("Could not stock the disposable forge fixture".into());
            }
        }
        rules.systems.set("forging", false);
        world.set_rules(rules);
        factory::action(world, player.pos, action);
        rules.systems.set("forging", true);
        world.set_rules(rules);
        if world.adventure.tool_bank.len() != index || world.inventory.count_item(output) != 0
            || requirements.iter().any(|&part| world.inventory.count_item(part)
                != requirements.iter().filter(|&&entry| entry == part).count() as u32) {
            return Err(format!("{} changed state with forging disabled", definition.id));
        }

        factory::action(world, player.pos, action);
        if world.adventure.tool_bank.get(index) != Some(&expected)
            || world.adventure.tool_bank.len() != index + 1
            || world.inventory.count_item(output) != 1
            || requirements.iter().any(|&part| world.inventory.count_item(part) != 0) {
            return Err(format!("{} did not consume its parts and make exactly one assembly", definition.id));
        }
        if let Some(slot) = output.equip_slot() {
            let from = world.inventory.hotbar.iter().position(|stack| stack.is_some_and(|s| s.item == output))
                .map(SlotAddr::Hotbar).or_else(|| {
                    world.inventory.pack.iter().position(|stack| stack.is_some_and(|s| s.item == output))
                        .map(SlotAddr::Pack)
                }).ok_or("Forged armor is missing from the inventory")?;
            if (0..4).any(|index| index != slot as usize && world.inventory.slot_accepts(SlotAddr::Equipment(index), output))
                || !world.inventory.shift_click_slot(from)
                || !world.inventory.equipment[slot as usize].is_some_and(|stack| stack.item == output && stack.count == 1) {
                return Err("Forged armor did not equip exclusively in its matching slot".into());
            }
        }
    }
    let tool = mining::tool_for_world(world, Some(Item::Assembled { id: 0, schema: schemas[0] }));
    let sample = bench + IVec3::Z;
    world.set(sample, BlockId::Stone);
    if !mining::survival_break_in(world, BlockId::Stone, tool).drops
        || !mining::harvest(world, sample, Some(tool), &mut HashSet::new(),
            &mut HashSet::new(), None, Vec3::Z)
        || world.get(sample) != BlockId::Air {
        return Err("The finished pickaxe did not harvest the stone fixture".into());
    }
    if tool_workshop::attack_damage(&world.adventure.tool_bank[1]) <= 1.0 {
        return Err("The finished sword did not resolve its melee damage".into());
    }
    world.sync_from_inventory();
    let mut result = observation(world);
    result["checks"] = json!(["missing parts rolled back", "full inventory rolled back",
        "forging disabled rejected action", "matching equipment slot only",
        "pickaxe harvested stone", "sword resolved melee damage"]);
    Ok(result)
}
