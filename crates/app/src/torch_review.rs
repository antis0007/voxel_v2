//! Opt-in deterministic visual fixture. Runs only in an unsaved benchmark world.
use crate::{
    player::{FlyMode, Player},
    world::{BlockId, World},
};
use glam::{IVec3, Vec3};

// Opt-in renderer integration replay: feeds the same egui events as native
// mouse input, using rectangles recorded by the real inventory layout.
#[derive(Default)]
struct DragReview {
    started: Option<std::time::Instant>,
    last_step: Option<usize>,
    checked: usize,
    before_cancel: Option<[BlockId; 9]>,
}
static DRAG: std::sync::Mutex<DragReview> = std::sync::Mutex::new(DragReview {
    started: None,
    last_step: None,
    checked: 0,
    before_cancel: None,
});

pub fn drag_input(ctx: &egui::Context, input: &mut egui::RawInput) {
    let rect = |id| ctx.data_mut(|d| d.get_temp::<egui::Rect>(id));
    let (Some(card), Some(slot1), Some(slot4)) = (
        rect(egui::Id::new("review_torch_card")),
        rect(egui::Id::new(("review_hotbar", 1usize))),
        rect(egui::Id::new(("review_hotbar", 4usize))),
    ) else {
        return;
    };
    input.focused = true;
    let mut review = DRAG.lock().unwrap_or_else(|e| e.into_inner());
    let elapsed = review
        .started
        .get_or_insert_with(std::time::Instant::now)
        .elapsed()
        .as_secs_f32();
    let step = (elapsed / 0.35) as usize;
    if review.last_step == Some(step) {
        return;
    }
    review.last_step = Some(step);
    let mut pointer = |pos, pressed| {
        input.events.push(egui::Event::PointerMoved(pos));
        input.events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
    };
    match step {
        3 | 17 => pointer(card.center(), true),
        4 | 18 => input.events.push(egui::Event::PointerMoved(
            card.center() + egui::vec2(14.0, 0.0),
        )),
        5 => input.events.push(egui::Event::PointerMoved(slot4.center())),
        6 => pointer(slot4.center(), false),
        10 | 24 => pointer(slot4.center(), true),
        11 | 25 => input.events.push(egui::Event::PointerMoved(
            slot4.center() + egui::vec2(14.0, 0.0),
        )),
        12 => input.events.push(egui::Event::PointerMoved(slot1.center())),
        13 => pointer(slot1.center(), false),
        19 => input
            .events
            .push(egui::Event::PointerMoved(egui::pos2(1.0, 1.0))),
        20 => pointer(egui::pos2(1.0, 1.0), false),
        26 => {
            input.focused = false;
            input.events.push(egui::Event::WindowFocused(false));
        }
        27 => pointer(slot1.center(), false),
        _ => {}
    }
}

pub fn check_drag(creative: &crate::creative::CreativeState, dragging: bool) {
    let mut review = DRAG.lock().unwrap_or_else(|e| e.into_inner());
    let step = review.last_step.unwrap_or(0);
    let checkpoint = if step >= 28 {
        4
    } else if step >= 21 {
        3
    } else if step >= 14 {
        2
    } else if step >= 7 {
        1
    } else {
        0
    };
    if checkpoint <= review.checked {
        return;
    }
    let passed = match checkpoint {
        1 => creative.hotbar()[4] == BlockId::Torch && creative.selected_slot == 4 && !dragging,
        2 => {
            creative.hotbar()[1] == BlockId::Torch
                && creative.hotbar()[4] == BlockId::Grass
                && creative.selected_slot == 1
                && !dragging
        }
        _ => review.before_cancel.as_ref() == Some(creative.hotbar()) && !dragging,
    };
    if checkpoint == 2 {
        review.before_cancel = Some(*creative.hotbar());
    }
    let name = [
        "",
        "palette_to_hotbar",
        "hotbar_swap",
        "outside_cancel",
        "focus_loss_cancel",
    ][checkpoint];
    println!(
        "[torch-drag] {name} {} hotbar={:?} selected={} dragging={dragging}",
        if passed { "PASS" } else { "FAIL" },
        creative.hotbar(),
        creative.selected_slot
    );
    review.checked = checkpoint;
}

pub fn mode() -> &'static str {
    static MODE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    MODE.get_or_init(|| std::env::var("VOXEL_TORCH_REVIEW_MODE").unwrap_or_default())
}

pub fn motion_camera(player: &mut Player, scale: f32, elapsed: f32) {
    camera(player, scale);
    if mode() == "station" {
        station_camera(player, scale, ((elapsed / 3.0) as usize).min(4));
        return;
    }
    if mode() == "motion" {
        // Retreat across the detail bands, then return through the same boundaries.
        let t = ((elapsed - 8.0) / 72.0).clamp(0.0, 1.0);
        player.pos.z += (56.0 * (std::f32::consts::PI * t).sin()) / scale;
        player.pitch = -0.04;
    }
}

/// Generated-wing poses in metres: spine, airlock, hull from outside, trade room.
/// The habitat sits at (0, 100, 0); the wing starts 29 m along +x.
fn station_camera(player: &mut Player, scale: f32, phase: usize) {
    use std::f32::consts::{FRAC_PI_2, PI};
    // `VOXEL_REVIEW_FLAT_WING=1` builds the drum and flat wing the poses below were set for.
    let deck = std::env::var_os("VOXEL_REVIEW_FLAT_WING").is_none();
    let (pos, yaw, pitch) = match phase {
        // Ring deck, bore axis along +x at y = 116: down the bore from the lift end.
        0 if deck => (Vec3::new(12.0, 101.5, 0.0), FRAC_PI_2, 0.10),
        // From the arrival strip, past the cargo booth, at the airlock hatch six metres up the floor.
        1 if deck => (Vec3::new(31.0, 100.1, -1.0), 3.97, 0.10),
        // Feet on the spine corridor floor, 18 m of arc up the wall, looking on round the ring.
        2 if deck => (Vec3::new(24.5, 109.1, 14.43), PI, 0.0),
        // Back down the bore from the far endcap.
        3 if deck => (Vec3::new(36.0, 104.0, 0.0), -FRAC_PI_2, 0.30),
        // From the weightless axis straight at the rooms on the side wall.
        _ if deck => (Vec3::new(24.0, 114.0, 0.0), PI, 0.0),
        0 => (Vec3::new(38.0, 100.05, 0.5), -std::f32::consts::FRAC_PI_2, -0.05),
        1 => (Vec3::new(35.5, 100.05, -0.5), std::f32::consts::FRAC_PI_2, -0.05),
        2 => (Vec3::new(52.0, 102.4, -34.0), 0.0 + std::f32::consts::PI, -0.12),
        3 => (Vec3::new(44.0, 100.05, 0.5), -std::f32::consts::FRAC_PI_2, -0.05),
        // Down the length of the spun drum, from just inside the cabin-side endcap.
        _ => (Vec3::new(12.0, 101.5, 0.0), std::f32::consts::FRAC_PI_2, -0.05),
    };
    // `VOXEL_REVIEW_CAMERA` (applied by `camera`) replaces the phase pose.
    if std::env::var_os("VOXEL_REVIEW_CAMERA").is_none() {
        player.pos = pos / scale; // feet; the eye sits above
        player.yaw = yaw;
        player.pitch = pitch;
    }
    player.vel = Vec3::ZERO;
    player.flying = true;
    player.fly_mode = FlyMode::Noclip;
    player.crouch_t = 0.0;
}

pub fn camera(player: &mut Player, scale: f32) {
    if mode() == "combustion" {
        player.pos = Vec3::new(15.5, 100.95, 3.8) / scale;
        player.yaw = 0.0;
        player.pitch = -0.10;
        player.vel = Vec3::ZERO;
        player.flying = true;
        player.fly_mode = FlyMode::Noclip;
        player.crouch_t = 0.0;
        return;
    }
    let z_dist = match mode() {
        "minerals" => 10.5,
        "survival" | "ui" => 2.2,
        "factory" => 7.5,
        _ => 4.5,
    };
    // VOXEL_REVIEW_DIST=<m> overrides the stand-off, for close torch-on-wall reads.
    let z_dist = std::env::var("VOXEL_REVIEW_DIST").ok().and_then(|v| v.parse().ok()).unwrap_or(z_dist);
    player.pos = if crate::bin_review::enabled() {
        Vec3::new(0.5, 100.10, 2.65) / scale
    } else if mode() == "factory" {
        Vec3::new(-0.5, 101.0, 3.6) / scale
    } else {
        Vec3::new(0.5 * scale, 100.0, z_dist + 0.5 * scale) / scale
    };
    player.yaw = 0.0;
    player.pitch = if mode() == "factory" { -0.22 } else { -0.15 };
    player.vel = Vec3::ZERO;
    player.flying = mode() != "ui";
    player.fly_mode = FlyMode::Noclip;
    player.crouch_t = 0.0;
    player.selected_block = BlockId::Stone;
    if mode() == "factory"
        && let Some(offset) = factory_review_focus() {
            player.pos = (Vec3::new(offset.x as f32 + 0.5, 101.5 + offset.y as f32, offset.z as f32 + 3.5)) / scale;
        }
    // VOXEL_REVIEW_CAMERA=x,y,z,yaw,pitch places the feet in metres, for
    // same-pose machine captures from any side of the fixture.
    if let Some(v) = std::env::var("VOXEL_REVIEW_CAMERA").ok().map(|s| {
        s.split(',').filter_map(|p| p.trim().parse::<f32>().ok()).collect::<Vec<_>>()
    }) && v.len() == 5
    {
        player.pos = Vec3::new(v[0], v[1], v[2]) / scale;
        player.yaw = v[3];
        player.pitch = v[4];
    }
}

fn factory_review_focus() -> Option<IVec3> {
    Some(match std::env::var("VOXEL_REVIEW_FOCUS").ok()?.as_str() {
        "battery" => IVec3::new(-2, 0, 3),
        "matrix" => IVec3::new(4, 1, -2),
        "transformer" => IVec3::new(5, 0, 2),
        "assembler" => IVec3::new(-5, 0, -1),
        "cable" => IVec3::new(5, 0, 1),
        "pump" => IVec3::new(3, 0, 0),
        "pile" => IVec3::new(-4, 0, 2),
        "quarry" => IVec3::new(-11, 6, 12),
        _ => return None,
    })
}

/// Magical-tech fixture: an extractor line, a lift that climbs a level, and a
/// powered line, so pipe traffic and machine models can be captured together.
fn install_factory(world: &mut World) {
    use crate::world::factory::{self, CAPACITY, Kind};
    let scale = world.voxel_scale.meters();
    let n = (1.0 / scale) as i32;
    let mut edits = Vec::new();
    for y in 99 * n..106 * n {
        for z in -8 * n..4 * n {
            for x in -6 * n..6 * n {
                edits.push((
                    IVec3::new(x, y, z),
                    if y < 100 * n {
                        BlockId::StoneBricks
                    } else {
                        BlockId::Air
                    },
                ));
            }
        }
    }
    world.set_many(&edits);
    let at = |x: i32, y: i32, z: i32| IVec3::new(x * n, (100 + y) * n, z * n);
    // Line A: crate -> extractor -> pipes -> furnace.
    if let Some(c) = factory::fixture_place(world, at(-4, 0, 0), Kind::Storage) {
        c.input[9] = CAPACITY;
        c.input[10] = CAPACITY;
    }
    if let Some(p) = factory::fixture_place(world, at(-3, 0, 0), Kind::Pipe) {
        p.mode = 1;
    }
    for x in -2..=1 {
        factory::fixture_place(world, at(x, 0, 0), Kind::Pipe);
    }
    factory::fixture_place(world, at(2, 0, 0), Kind::Furnace);
    // Line B: a crusher's output climbs two levels into a crate.
    if let Some(m) = factory::fixture_place(world, at(-4, 0, -2), Kind::Crusher) {
        m.output[9] = CAPACITY;
    }
    for (x, y) in [(-3, 0), (-2, 0), (-2, 1), (-2, 2), (-1, 2), (0, 2)] {
        factory::fixture_place(world, at(x, y, -2), Kind::Pipe);
    }
    factory::fixture_place(world, at(1, 2, -2), Kind::Storage);
    // Line C: generator and cable into a fabricator, plus a tank and pump.
    if let Some(g) = factory::fixture_place(world, at(-4, 0, 2), Kind::Generator) {
        g.mode = 1;
        g.input[17] = 256;
    }
    for x in -3..=0 {
        factory::fixture_place(world, at(x, 0, 2), Kind::Cable);
    }
    factory::fixture_place(world, at(1, 0, 2), Kind::Fabricator);
    factory::fixture_place(world, at(3, 0, 2), Kind::Tank);
    factory::fixture_place(world, at(3, 0, 0), Kind::Pump);
    factory::fixture_place(world, at(3, 0, 1), Kind::FluidPipe);
    // Line D: a battery bank on the generator's cable, in Mana font mode.
    if let Some(b) = factory::fixture_place(world, at(-2, 0, 3), Kind::Battery) {
        b.energy = factory::power::battery_capacity(0) * 3 / 5;
        b.mode = 3;
    }
    // Brick multiblocks behind the lines: a coke oven and a blast furnace,
    // their controllers facing the camera.
    use crate::world::factory::multiblock;
    for (kind, x, fuel) in [(Kind::CokeOven, -3, 3usize), (Kind::BlastFurnace, 1, factory::COKE)] {
        let p = at(x, 1, -5);
        if let Some(brick) = multiblock::brick_kind(kind) {
            for c in multiblock::shell(kind, p, IVec3::NEG_Z, n) {
                factory::fixture_place(world, c, brick);
            }
        }
        if let Some(c) = factory::fixture_place(world, p, kind) {
            c.input[fuel] = 8 * 64;
            if kind == Kind::BlastFurnace {
                c.input[2] = 8 * 64;
            }
        }
    }
    // Line F: a 9 m quarry part-way down its second layer.
    if let Some(d) = factory::fixture_place(world, at(-11, 0, 0), Kind::MiningDrill) {
        d.mode = 1;
        d.excavation = (factory::quarry::layer(n, 1) * 2 * n + 9 * n * 4 + 4 * n) as u32;
    }
    // Line E: a 4 x 4 x 4 induction matrix with cells and a provider,
    // a transformer onto an HV line, and an assembler building generators.
    for y in 0..4 {
        for z in -5..=-2 {
            for x in 3..=6 {
                let wall = y == 0 || y == 3 || z == -5 || z == -2 || x == 3 || x == 6;
                let kind = if (x, y, z) == (4, 1, -2) {
                    Kind::InductionPort
                } else if wall {
                    Kind::InductionCasing
                } else if (x, y, z) == (4, 1, -4) {
                    Kind::InductionProvider
                } else {
                    Kind::InductionCell
                };
                factory::fixture_place(world, at(x, y, z), kind);
            }
        }
    }
    factory::fixture_place(world, at(5, 0, 2), Kind::Transformer);
    for z in [0, 1] {
        if let Some(c) = factory::fixture_place(world, at(5, 0, z), Kind::Cable) {
            c.upgrade = 1;
        }
    }
    if let Some(a) = factory::fixture_place(world, at(-5, 0, -1), Kind::Assembler) {
        if let Some(generator) = crate::world::inventory::all_recipes()
            .iter()
            .position(|r| r.output.item == crate::world::inventory::Item::Block(Kind::Generator.block()))
        {
            a.target = generator as u32 + 1;
        } else {
            eprintln!("[torch-review] generator recipe missing; assembler target not set");
        }
        a.input[6] = 8 * 128;
        a.input[8] = 8 * 128;
        a.energy = 40;
        if std::env::var("VOXEL_REVIEW_ASSEMBLER_BATCH").as_deref() == Ok("1") {
            a.mode = factory::assembler::SINGLE_BATCH;
        }
    }
    world.factory.focus = factory_review_focus().map(|p| at(p.x, p.y, p.z));
    if std::env::var("VOXEL_REVIEW_FOCUS").is_ok_and(|f| f == "pump" || f == "pile") {
        factory::chips::review_fixture(world, at(3, 0, 0), at(3, 0, 2), at(-4, 0, 2));
    }
}

pub fn install(world: &mut World) {
    if crate::bin_review::enabled() {
        crate::bin_review::install(world);
        return;
    }
    if matches!(mode(), "combustion" | "station") {
        use crate::world::orbital::habitat;
        assert_eq!(world.voxel_scale.meters(), 1.0, "combustion review uses metre voxels");
        let origin = Vec3::new(0.0, 100.0, 0.0);
        habitat::register(world, glam::IVec2::ZERO, origin, Vec3::ZERO);
        for _ in 0..if mode() == "station" { 4000 } else { 90 } {
            habitat::tick(world, &Player::new());
            if mode() == "station" && world.orbital.habitats.habitats[0].ready { for _ in 0..30 { habitat::tick(world, &Player::new()); } break; }
        }
        assert!(world.orbital.habitats.habitats[0].ready);
        if mode() == "station" {
            return;
        }
        world.set_many_mechanism(&[
            (IVec3::new(15, 101, 0), BlockId::StoneBricks),
            (IVec3::new(16, 101, 0), BlockId::StoneBricks),
            (IVec3::new(15, 102, 0), BlockId::Torch),
            (IVec3::new(16, 102, 0), BlockId::Water),
        ]);
        return;
    }
    if mode() == "minerals" {
        // Unsaved material comparison, left to right. Uses the normal terrain
        // mesher, skylight metadata and torch BRDF, not synthetic UI swatches.
        let mut materials = [BlockId::CoalOre, BlockId::IronOre, BlockId::CopperOre,
            BlockId::TinOre, BlockId::Crystal, BlockId::CopperBlock,
            BlockId::MithrilBlock, BlockId::StarGlass];
        // VOXEL_REVIEW_STONES=1 swaps in the plain stone family for texture reads.
        if std::env::var_os("VOXEL_REVIEW_STONES").is_some() {
            materials = [BlockId::Stone, BlockId::Cobblestone, BlockId::Gravel,
                BlockId::Basalt, BlockId::Limestone, BlockId::Sandstone,
                BlockId::StoneBricks, BlockId::Cobblestone];
        }
        let n = (1.0 / world.voxel_scale.meters()) as i32;
        let mut edits = Vec::new();
        for x in -9 * n..9 * n {
            for z in -3 * n..6 * n {
                for y in 99 * n..106 * n {
                    let block = if y < 100 * n { BlockId::StoneBricks }
                        else if (-8 * n..8 * n).contains(&x)
                            && (-n..n).contains(&z) && y < 103 * n {
                            materials[((x + 8 * n) / (2 * n)) as usize]
                        } else { BlockId::Air };
                    edits.push((IVec3::new(x, y, z), block));
                }
            }
        }
        for x in [-6, -2, 2, 6] {
            edits.push((IVec3::new(x * n, 100 * n, 3 * n), BlockId::Torch));
        }
        world.set_many(&edits);
        return;
    }
    if mode() == "factory" {
        install_factory(world);
        return;
    }
    if mode() == "room" {
        // Closed plank room (floor, walls, roof) with one small window in the
        // -z wall and a door in the +x wall: interiors should need lamps.
        let mut edits = Vec::new();
        for x in -4..=4 {
            for z in -5..=4 {
                for y in 99..=104 {
                    let shell = x == -4 || x == 4 || z == -5 || z == 4 || y == 99 || y == 104;
                    let window = z == -5 && (0..=1).contains(&x) && y == 101;
                    let door = x == 4 && z == 0 && (100..=101).contains(&y);
                    let block = if shell && !window && !door { BlockId::Planks } else { BlockId::Air };
                    edits.push((IVec3::new(x, y, z), block));
                }
            }
        }
        world.set_many(&edits);
        return;
    }
    let scale = world.voxel_scale.meters();
    let n = (1.0 / scale) as i32;
    let mut edits = Vec::new();
    for y in 99 * n..104 * n {
        for z in -2 * n..3 * n {
            for x in -3 * n..3 * n {
                let block =
                    if y < 100 * n || (x >= 0 && x < 2 * n && z >= -n && z < 0 && y < 103 * n) {
                        BlockId::StoneBricks
                    } else {
                        BlockId::Air
                    };
                edits.push((IVec3::new(x, y, z), block));
            }
        }
    }
    let torch_tier=std::env::var("VOXEL_REVIEW_TORCH_TIER").ok().and_then(|v|v.parse::<u8>().ok()).unwrap_or(0).min(2);
    edits.push((IVec3::new(-n, 100 * n, 0), BlockId::Torch.with_torch_tier(torch_tier)));
    edits.push((IVec3::new(n, 101 * n, 0), BlockId::TorchWallSouth.with_torch_tier(torch_tier)));
    world.set_many(&edits);
    if let Ok(c) = std::env::var("VOXEL_REVIEW_FIRE_C").unwrap_or_default().parse::<f32>() { crate::fire_style::review_temperature(world, c); }
    // Representative collected/refined stacks for the inventory capture.
    for (i, count) in [(0, 1536), (3, 320), (4, 160), (6, 640), (12, 64), (18, 96)] {
        world.expedition.resources[i] = count;
    }
    world.reconcile_legacy_to_inventory();
    use crate::world::inventory::{ArmorTier, EquipSlot, FoodKind, Item, ItemStack};
    world.inventory.equipment[0] = Some(ItemStack::new(
        Item::Armor(EquipSlot::Head, ArmorTier::Copper),
        1,
    ));
    world.inventory.equipment[1] = Some(ItemStack::new(
        Item::Armor(EquipSlot::Chest, ArmorTier::Steel),
        1,
    ));
    // VOXEL_REVIEW_FRESH=1: a new survival player's kit, with no wand or weapon, for progressive-UI captures.
    let fresh = std::env::var_os("VOXEL_REVIEW_FRESH").is_some();
    world.inventory.hotbar[0] = if fresh { None } else { Some(ItemStack::new(Item::Weapon(2), 1)) };
    world.inventory.hotbar[1] = Some(ItemStack::new(Item::Food(FoodKind::RoastedCap), 6));
    world.inventory.hotbar[2] = Some(ItemStack::new(Item::Block(BlockId::Torch.with_torch_tier(torch_tier)), 24));
    world.inventory.hotbar[3] = Some(ItemStack::new(Item::Block(BlockId::StoneBricks), 48));
    // A held wand puts the spell deck and mana instrument on screen in phase 2.
    if !fresh {
        let wand = crate::world::adventure::wand_items::generate(world.seed, 3);
        if let Some(item) = world.adventure.mint_wand(wand) {
            world.inventory.hotbar[8] = Some(ItemStack::new(item, 1));
        }
    }
    if mode() == "ui" {
        // Unsaved visual review: legal four-digit block stacks at quarter scale.
        world.inventory.voxel_m = scale;
        world.rules.mode = crate::world::rules::GameMode::Survival;
        for (i, count) in [1, 16, 128, 999, 1024, 2048, 4096].into_iter().enumerate() {
            let item = Item::Block(BlockId::StoneBricks);
            let stack = Some(ItemStack { item, count: count.min(world.inventory.stack_limit(item)) });
            world.inventory.hotbar[i] = stack;
            world.inventory.pack[i] = stack;
        }
    }
    world.inventory.craft_grid[0] = Some(ItemStack::new(Item::Block(BlockId::Log), 3));
    // Icon review: VOXEL_REVIEW_PACK=Apple,Cherry,... fills pack slots with those blocks.
    if let Ok(list) = std::env::var("VOXEL_REVIEW_PACK") {
        let blocks = list.split(',').filter_map(|name| {
            crate::material::ALL_BLOCK_IDS.iter().copied().find(|b| format!("{b:?}") == name.trim())
        });
        for (slot, block) in world.inventory.pack.iter_mut().zip(blocks) {
            *slot = Some(ItemStack::new(Item::Block(block), 8));
        }
    }
    world.sync_from_inventory();
}

pub fn combustion_phase(world: &mut World, phase: usize) {
    let torch = IVec3::new(15, 102, 0);
    let habitat = &mut world.orbital.habitats.habitats[0];
    let Some(index) = habitat.index(torch - habitat.origin) else {
        eprintln!("[torch-review] torch outside habitat");
        return;
    };
    habitat.gas[index] = if phase == 1 { [0.0; 2] } else { [21_278.25, 80_046.75] };
    let side = torch + IVec3::X;
    let block = if phase == 0 { BlockId::Water } else { BlockId::Air };
    if world.get(side) != block {
        world.set_many_mechanism(&[(side, block)]);
    }
}

pub fn apply_survival_phase(
    world: &mut World,
    player: &mut Player,
    creative: &mut crate::creative::CreativeState,
    egui_ctx: &egui::Context,
    phase: usize,
) {
    let craft_review = std::env::var("VOXEL_REVIEW_COPPER_HELM").as_deref() == Ok("1");
    let phase = if craft_review { 7 } else { phase };
    player.flying = false;
    creative.show_panel = false;
    creative.tool = crate::creative::ToolKind::Hand;
    // HUD phases run in survival so vitals draw; later phases keep creative.
    // VOXEL_REVIEW_SURVIVAL=1 keeps survival rules for the inventory phases too.
    world.rules.mode = if phase <= 2 || std::env::var_os("VOXEL_REVIEW_SURVIVAL").is_some() {
        crate::world::rules::GameMode::Survival
    } else {
        crate::world::rules::GameMode::Creative
    };
    world.adventure.review_affinity = match phase {
        1 => Some(1.6),
        2 => Some(2.3),
        _ => None,
    };
    if phase == 2 {
        world.adventure.review_cooldown(2.0);
    }
    review_effects(world, phase);
    // A/B hook: VOXEL_REVIEW_RUNESIGHT=1 wears Rune Goggles so glyphs show their colours.
    if std::env::var_os("VOXEL_REVIEW_RUNESIGHT").is_some() {
        use crate::world::inventory::{ArmorTier, EquipSlot, Item, ItemStack};
        world.inventory.equipment[EquipSlot::Head as usize] =
            Some(ItemStack { item: Item::Armor(EquipSlot::Head, ArmorTier::Runesight), count: 1 });
    }
    match phase {
        0 => {
            // Phase 0: HUD gameplay - full health & hunger, aimed at StoneBricks block (HWYLA top pill + hotbar + hearts + haunches)
            creative.show_palette = false;
            // A fresh kit holds the torch (slot 3), as a new player does.
            creative.selected_slot = if std::env::var_os("VOXEL_REVIEW_FRESH").is_some() { 2 } else { 0 };
            world.adventure.health = 100.0;
            world.adventure.hunger = 100.0;
            world.inventory.eat_timer = 0.0;
            world.inventory.starve_timer = 0.0;
        }
        1 => {
            // Phase 1: HUD gameplay - partial hunger + eating flash + pickup toast
            creative.show_palette = false;
            creative.selected_slot = 1;
            world.adventure.health = 85.0;
            world.adventure.hunger = 65.0;
            world.inventory.eat_timer = 0.75;
            world.inventory.notify_pickup(
                crate::world::inventory::Item::Block(BlockId::StoneBricks),
                4,
            );
        }
        2 => {
            // Phase 2: HUD gameplay - low hunger / starvation state + full pack overflow notice
            creative.show_palette = false;
            creative.selected_slot = 8;
            world.adventure.health = 45.0;
            world.adventure.hunger = 5.0;
            world.inventory.eat_timer = 0.0;
            world.inventory.starve_timer = 0.85;
            world
                .inventory
                .notify_overflow(crate::world::inventory::Item::Block(BlockId::Stone));
        }
        3 => {
            // Phase 3: E-key survival inventory screen open with 2x2 crafting grid & armor preview
            creative.show_palette = true;
            world.adventure.health = 90.0;
            world.adventure.hunger = 80.0;
            world.inventory.eat_timer = 0.0;
            world.inventory.starve_timer = 0.0;
            egui_ctx.data_mut(|d| d.insert_temp(egui::Id::new("inventory_page"), 2u32));
        }
        4 | 5 => {
            // Phases 4-5: the recipe browser. Coal coke's recipes, then the
            // crafting tree for a battery bank.
            use crate::world::inventory::Item;
            creative.show_palette = true;
            let (item, tab) = if phase == 4 {
                (Item::Resource(crate::world::factory::COKE as u8), 0u8)
            } else {
                (Item::Block(BlockId::BatteryBank), 2u8)
            };
            egui_ctx.data_mut(|d| {
                d.insert_temp(egui::Id::new("inventory_page"), 6u32);
                d.insert_temp(egui::Id::new("jei_selected"), Some(item));
                d.insert_temp(egui::Id::new("jei_tab"), tab);
            });
        }
        6 => {
            // Phase 6: the factory health tab, with one assembly of each kind of trouble.
            creative.show_palette = true;
            health_sample(world);
            egui_ctx.data_mut(|d| {
                d.insert_temp(egui::Id::new("inventory_page"), 7u32);
                d.insert_temp(egui::Id::new("production_mode"), true);
            });
        }
        7 => {
            // Phase 7: a workbench beside the player and the bed pattern
            // staged in its 3 × 3 grid.
            use crate::world::inventory::{Item, ItemStack, all_recipes};
            creative.show_palette = true;
            let bench = player.pos.floor().as_ivec3() + IVec3::new(0, 0, -2);
            if world.factory.bench != Some(bench) {
                world.set_many(&[(bench, BlockId::Workbench)]);
                world.factory.bench = Some(bench);
                let _ = world.inventory.try_insert(ItemStack::new(Item::Block(BlockId::Planks), 8));
                let _ = world.inventory.try_insert(ItemStack::new(Item::Resource(4), 8));
                if craft_review {
                    world.inventory = crate::world::inventory::SurvivalInventory::empty();
                    let _ = world.inventory.try_insert(ItemStack::new(Item::Resource(6), 4));
                    let _ = world.inventory.try_insert(ItemStack::new(Item::Resource(4), 2));
                    if let Some(helm) = all_recipes().iter().find(|r| r.name == "Copper helm") {
                        let staged = world.inventory.stage_recipe_into_grid(helm, true);
                        let matched = world.inventory.matching_grid_recipe(true).map(|(r, _)| r.name);
                        let produced = world.inventory.craft_from_grid(true, true);
                        let displayed = world.inventory.stage_recipe_into_grid(helm, true);
                        eprintln!("[crafting-review] requested=Copper helm staged={staged} matched={matched:?} produced={produced:?} displayed={displayed} copper={} fibre={}",
                            world.inventory.count_item(Item::Resource(6)), world.inventory.count_item(Item::Resource(4)));
                    }
                } else if let Some(bed) = all_recipes().iter().find(|r| r.name == "Bed") {
                    world.inventory.stage_recipe_into_grid(bed, true);
                    world.inventory.stage_recipe_into_grid(bed, true);
                }
            }
            egui_ctx.data_mut(|d| d.insert_temp(egui::Id::new("inventory_page"), 2u32));
        }
        8 => {
            // Phase 8: the recipe browser on a shaped grid recipe.
            creative.show_palette = true;
            egui_ctx.data_mut(|d| {
                d.insert_temp(egui::Id::new("inventory_page"), 6u32);
                d.insert_temp(egui::Id::new("jei_selected"), Some(crate::world::inventory::Item::Weapon(1)));
                d.insert_temp(egui::Id::new("jei_tab"), 0u8);
            });
        }
        9 => {
            // Phase 9: the wand page.
            creative.show_palette = true;
            egui_ctx.data_mut(|d| d.insert_temp(egui::Id::new("inventory_page"), 1u32));
        }
        10 => {
            // Phase 10: one of each block-data and partial block in the room, in view.
            creative.show_palette = false;
            let n = (1.0 / world.voxel_scale.meters()) as i32;
            block_row(world, IVec3::new(0, 100 * n, 0));
        }
        11 | 12 => {
            // Phases 11 and 12: the stations in the front row, then the brewing and anvil pages.
            creative.show_palette = false;
            let n = (1.0 / world.voxel_scale.meters()) as i32;
            let at = IVec3::new(0, 100 * n, 0);
            station_row(world, at);
            let page = at + IVec3::new(if phase == 11 { -2 } else { -3 }, 0, 0);
            creative.block_page = Some(page);
            if phase == 12 {
                use crate::world::inventory::SlotAddr;
                let inputs = (page, [Some(SlotAddr::Hotbar(0)), Some(SlotAddr::Hotbar(4))]);
                egui_ctx.data_mut(|d| d.insert_temp(egui::Id::new("station_inputs"), inputs));
            }
        }
        13 | 14 => {
            // Phase 13: a villager and a floating boat in view; phase 14: the villager's trade page.
            creative.show_palette = false;
            creative.block_page = None;
            player.pitch = if phase == 13 { -0.5 } else { -0.15 };
            travel_scene(world);
            if phase == 14 && creative.trade_page.is_none() {
                creative.trade_page = Some(0);
            }
        }
        15 => {
            // Phase 15: the creative catalogue, with its Materials button on the tab row.
            creative.show_palette = true;
            egui_ctx.data_mut(|d| d.insert_temp(egui::Id::new("inventory_page"), 4u32));
        }
        _ => {
            creative.show_palette = false;
        }
    }
}

fn block_row(world: &mut World, at: IVec3) {
    use BlockId as B;
    if world.get(at) == B::SignPostSouth {
        return;
    }
    let front = [B::PlankStairsSouth, B::BrickStairsSouth, B::Chest, B::SignPostSouth, B::Lectern, B::Tnt];
    let back = [B::PlankSlab, B::PlankFence, B::PlankFence, B::BrickFence, B::CobbleSlab, B::CobbleStairsSouth];
    let mut edits = Vec::new();
    for (i, (f, b)) in front.into_iter().zip(back).enumerate() {
        let x = i as i32 - 3;
        edits.push((at + IVec3::new(x, 0, 0), f));
        edits.push((at + IVec3::new(x, 0, -2), b));
    }
    world.set_many(&edits);
    // Review edits bypass the tool path; queue the cells for remeshing.
    world.adventure.dirty_voxels.extend(edits.iter().map(|&(p, _)| p));
    let text = ["North gate", "12 m", "", "Copper mine"].map(String::from);
    crate::world::block_data::set_text(world, at, &text);
}

fn station_row(world: &mut World, at: IVec3) {
    use crate::world::block_data::Stand;
    use crate::world::inventory::{FoodKind, Item, ItemStack};
    use BlockId as B;
    if world.get(at + IVec3::new(-3, 0, 0)) == B::Anvil {
        return;
    }
    let row = [B::Anvil, B::BrewingStand, B::Water, B::Stonecutter, B::Grindstone, B::Air];
    let edits: Vec<_> = row.into_iter().enumerate().map(|(i, b)| (at + IVec3::new(i as i32 - 3, 0, 0), b)).collect();
    world.set_many(&edits);
    world.adventure.dirty_voxels.extend(edits.iter().map(|&(p, _)| p));
    let stand = Stand {
        base: Some(ItemStack::new(Item::Resource(18), 3)),
        modifier: Some(ItemStack::new(Item::Resource(4), 2)),
        output: Some(ItemStack::new(Item::Food(FoodKind::SpeedPotion), 3)),
        steps: crate::world::stations::brewing::brew_steps() / 2,
    };
    world.block_data.set_stand(at + IVec3::new(-2, 0, 0), stand);
    // A worn sword in hotbar 0 and steel ingots for the anvil page.
    world.inventory.hotbar[4] = Some(ItemStack::new(Item::Resource(15), 6));
    world.progression.wear.reconcile(&world.inventory);
    let _ = world.progression.wear.spend(&mut world.inventory, crate::world::progression::Slot::Hotbar(0), 180);
    world.progression.xp = 160;
}

fn travel_scene(world: &mut World) {
    let n = (1.0 / world.voxel_scale.meters()) as i32;
    if world.get(IVec3::new(0, 100 * n - 1, 0)) != BlockId::Water {
        // The front row gives way to a villager on the left and a floor pool on the right.
        let mut edits: Vec<_> = (-3 * n..3 * n).map(|x| (IVec3::new(x, 100 * n, 0), BlockId::Air)).collect();
        edits.extend((0..3 * n).flat_map(|x| (0..2 * n).map(move |z| (IVec3::new(x, 100 * n - 1, z), BlockId::Water))));
        world.set_many(&edits);
        world.adventure.dirty_voxels.extend(edits.iter().map(|&(p, _)| p));
    }
    crate::world::adventure::wildlife::vehicle::review_scene(world, Vec3::new(-1.5, 100.02, 0.5), Vec3::new(1.5, 99.88, 1.0));
    for _ in 0..8 {
        world.inventory.try_insert(crate::world::inventory::ItemStack::new(crate::world::inventory::Item::Resource(13), 64));
    }
}

/// Pins status effects for the HUD phases: buffs mid-sweep in phase 1, an
/// expiring debuff beside the mana poisoning badge in phase 2.
fn review_effects(world: &mut World, phase: usize) {
    use crate::world::progression::effects::{Active, Kind};
    let pin = |kind, seconds, level, total| Active { kind, seconds, level, total };
    world.progression.effects.list = match phase {
        1 => vec![
            pin(Kind::Regeneration, 30.0, 2, 45.0),
            pin(Kind::Resistance, 90.0, 1, 120.0),
            pin(Kind::Absorption, 100.0, 1, 120.0),
            pin(Kind::Haste, 170.0, 1, 180.0),
        ],
        2 => vec![pin(Kind::Strength, 60.0, 1, 180.0), pin(Kind::Poison, 3.0, 1, 4.0), pin(Kind::Slowness, 20.0, 1, 30.0)],
        _ => Vec::new(),
    };
    world.adventure.absorption = if phase == 1 { 14.0 } else { 0.0 };
}

/// A row of assemblies on the survival room's floor, one per health state:
/// two starved crushers, a starved generator, a paused furnace, an unpowered
/// furnace, an unconfigured assembler and an idle battery.
fn health_sample(world: &mut World) {
    use crate::world::factory::{self, Kind};
    if !world.factory.nodes.is_empty() {
        return;
    }
    let at = |x: i32| IVec3::new(x, 100, -6);
    for x in [-6, -4] {
        factory::fixture_place(world, at(x), Kind::Crusher);
    }
    if let Some(n) = factory::fixture_place(world, at(-2), Kind::Furnace) {
        n.enabled = false;
    }
    factory::fixture_place(world, at(0), Kind::Assembler);
    factory::fixture_place(world, at(2), Kind::Generator);
    factory::fixture_place(world, at(4), Kind::Battery);
    if let Some(f) = factory::fixture_place(world, at(6), Kind::Furnace) {
        f.input[9] = 64;
    }
}
