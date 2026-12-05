//! Shared casing for every single-block machine, from voxel assets on the
//! same 8-per-metre grid as the conduits. Per-kind machinery is drawn on top
//! of it by the caller; a kind with an authored mesh uses that instead.
use super::{Model, posed};
use super::wand_asset::Mesh;
use super::voxel_asset::{Tint, VoxelModel};
use crate::world::factory::{self, Kind, Node};
use glam::{IVec3, Quat, Vec3};
use std::sync::LazyLock;


macro_rules! machine {
    ($name:literal) => {
        LazyLock::new(|| Mesh::load(include_str!(concat!("../../../../../assets/models/machines/", $name, ".ron")), $name))
    };
}

static FURNACE: LazyLock<Mesh> = machine!("furnace");
static CRUSHER: [LazyLock<Mesh>; 2] = [machine!("crusher"), machine!("crusher_1")];
static GENERATOR: [LazyLock<Mesh>; 2] = [machine!("generator"), machine!("generator_1")];
static PUMP: [LazyLock<Mesh>; 2] = [machine!("pump"), machine!("pump_1")];
static FABRICATOR: [LazyLock<Mesh>; 2] = [machine!("fabricator"), machine!("fabricator_1")];

/// Authored block casing for a node, when its kind has one. It replaces the
/// procedural casing and modules; animated kinds step between two frames
/// while running, as the voxel modules do.
pub(super) fn authored(n: &Node, active: bool) -> Option<&'static Mesh> {
    // VOXEL_REVIEW_LEGACY_CASING=1 keeps the procedural casing on the newly
    // authored kinds, for same-exe before/after captures.
    static LEGACY: LazyLock<bool> = LazyLock::new(|| std::env::var("VOXEL_REVIEW_LEGACY_CASING").is_ok_and(|v| v == "1"));
    if *LEGACY && n.kind != Kind::Furnace {
        return None;
    }
    authored_frame(n.kind, if active { (n.phase * 3.0) as usize & 1 } else { 0 })
}

fn authored_frame(kind: Kind, frame: usize) -> Option<&'static Mesh> {
    let frame = frame & 1;
    match kind {
        Kind::Furnace => Some(&FURNACE),
        Kind::Crusher => Some(&CRUSHER[frame]),
        Kind::Generator => Some(&GENERATOR[frame]),
        Kind::Pump => Some(&PUMP[frame]),
        Kind::Fabricator => Some(&FABRICATOR[frame]),
        _ => None,
    }
}

/// Places an authored casing on its cell with the front toward the facing. The
/// asset is one unit block, so its corner is the cell corner and the rotation
/// pivots on the block centre.
/// The status ink is the furnace's fire colour, or the family trim for the
/// other kinds; the arcane pile keeps its core light above the casing.
pub(super) fn draw_authored(mesh: &mut Model, asset: &Mesh, o: Vec3, n: &Node, active: bool, time: f32) {
    let block = Vec3::splat(mesh.scale_meters());
    let front = if n.facing.y.abs() > 0 { Vec3::NEG_Z } else { n.facing.as_vec3() };
    let rotation = Quat::from_rotation_arc(Vec3::Z, front);
    let origin = o + block * 0.5 - rotation * (block * 0.5);
    let lit = if n.kind == Kind::Furnace { [1.0, 0.70, 0.25] } else { trim(n.kind, n.mode) };
    let status = if !n.enabled {
        [0.42, 0.12, 0.10]
    } else if active {
        lit
    } else {
        lit.map(|c| c * 0.55)
    };
    // Tint 2 is the family trim band, so a mode that changes the trim (the
    // arcane pile) recolours the authored casing too.
    let trim = trim(n.kind, n.mode);
    if super::share_factory_geometry() {
        let asset_id = asset as *const Mesh as usize as u64;
        let [sr, sg, sb] = status.map(f32::to_bits);
        let [tr, tg, tb] = trim.map(f32::to_bits);
        let key = posed::key(&[0x4d41_4348, asset_id as u32, (asset_id >> 32) as u32,
            block.x.to_bits(), sr, sg, sb, tr, tg, tb]);
        let range = posed::intern(key, || {
            let mut model = Model::with_vertices(1.0, Vec::new());
            asset.draw(&mut model, Vec3::ZERO, Quat::IDENTITY, block, status, trim);
            model.vertices
        });
        posed::place(mesh, range, rotation, origin);
    } else {
        asset.draw(mesh, origin, rotation, block, status, trim);
    }
    if n.kind == Kind::Generator && n.mode == 1 {
        pile_core(mesh, o, n, time);
    }
}

/// The collector's front panel reads the committed extraction and buffer state.
pub(super) fn tap_panel(mesh: &mut Model, o: Vec3, n: &Node) {
    let front = if n.facing.y == 0 { n.facing.as_vec3() } else { Vec3::NEG_Z };
    let yaw = Quat::from_rotation_arc(Vec3::Z, front);
    let origin = o + Vec3::splat(0.5);
    let at = |x, y, depth| origin + yaw * Vec3::new(x, y, depth);
    mesh.cuboid(at(0.0, 0.24, 0.514), Vec3::new(0.46, 0.17, 0.035), yaw, [0.11, 0.14, 0.16], 0.0);
    let fill = (n.energy.min(factory::power::GENERATOR_BUFFER) * 4).div_ceil(factory::power::GENERATOR_BUFFER);
    for slot in 0..4 {
        let lit = slot < fill;
        let ink = if lit { [0.31, 0.75, 0.94] } else { [0.15, 0.23, 0.28] };
        mesh.cuboid(at(-0.15 + slot as f32 * 0.072, 0.24, 0.54), Vec3::new(0.048, 0.079, 0.014), yaw, ink, if lit { 0.48 } else { 0.0 });
    }
    let (ink, glow) = if !n.enabled {
        ([0.37, 0.37, 0.39], 0.0)
    } else if n.flow > 0 {
        ([0.32, 0.96, 0.64], 0.85)
    } else if matches!(n.status, "Buffer Full" | "Checking Shielding" | "Source Capacity Shared") {
        ([0.97, 0.66, 0.24], 0.44)
    } else {
        ([0.92, 0.26, 0.20], 0.5)
    };
    mesh.cuboid(at(0.155, 0.24, 0.54), Vec3::splat(0.048), yaw, ink, glow);
}

/// Arcane pile: the core runs cyan when cool and white-orange as heat climbs
/// toward meltdown, and its pulse quickens.
fn pile_core(mesh: &mut Model, o: Vec3, n: &Node, time: f32) {
    let heat = (n.progress as f32 / 1000.0).clamp(0.0, 1.0);
    let core = [0.35 + 0.65 * heat, 0.95 - 0.45 * heat, 1.0 - 0.85 * heat];
    let pulse = 0.8 + 0.2 * (time * (2.0 + 7.0 * heat)).sin();
    mesh.glow_orb(o + Vec3::new(0.5, 1.0, 0.5), 0.12 + 0.06 * heat, core, (1.6 + 3.2 * heat) * pulse, 0.85);
}

/// Trim colour per machine family, as a tier band would read in a tech mod.
pub(super) fn trim(kind: Kind, mode: u32) -> [f32; 3] {
    match kind {
        Kind::Generator if mode == 1 => [0.60, 0.35, 0.95],
        Kind::Generator if mode == factory::power::THERMOELECTRIC_MODE => [0.26, 0.68, 0.76],
        Kind::Generator | Kind::Battery | Kind::Transformer => [0.95, 0.42, 0.18],
        Kind::Crusher | Kind::Washer | Kind::MiningDrill => [0.30, 0.55, 0.95],
        Kind::Quarry => [0.92, 0.68, 0.25],
        Kind::Furnace | Kind::AlloyKiln => crate::mesh::prop_palette::BRASS,
        Kind::Pump | Kind::Tank => [0.25, 0.70, 0.85],
        Kind::Bioreactor | Kind::Cultivator => [0.35, 0.80, 0.40],
        Kind::Fabricator | Kind::Assembler => [0.80, 0.45, 0.90],
        Kind::SearedBrick | Kind::SmelteryController | Kind::SmelteryDrain | Kind::SmelteryFaucet
            | Kind::CastingTable | Kind::CastingBasin => [0.90, 0.50, 0.20],
        Kind::Feeder => [0.95, 0.85, 0.35],
        _ => [0.55, 0.60, 0.65],
    }
}

/// Box machines are a full closed cube; kinds with moving parts keep an
/// open top above 0.62 so their machinery reads.
pub(super) fn closed(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Feeder | Kind::Storage | Kind::Battery | Kind::Transformer | Kind::Fabricator
            | Kind::Furnace | Kind::AlloyKiln | Kind::Bioreactor | Kind::Cultivator | Kind::Quarry
    )
}

macro_rules! asset {
    ($name:literal) => {
        VoxelModel::with_preview(include_str!(concat!("../../../../../assets/models/factory/", $name, ".vox")), $name)
    };
}

static SHELL_CLOSED: LazyLock<VoxelModel> = LazyLock::new(|| asset!("shell_closed"));
static SHELL_OPEN: LazyLock<VoxelModel> = LazyLock::new(|| asset!("shell_open"));
static BAR_CLOSED: LazyLock<VoxelModel> = LazyLock::new(|| asset!("bar_closed"));
static BAR_OPEN: LazyLock<VoxelModel> = LazyLock::new(|| asset!("bar_open"));

/// Per-kind parts above the open shell and the battery gauge; the `_0`/`_1`
/// pairs are the two stepped animation frames.
struct Modules {
    generator: [VoxelModel; 2],
    crusher: [VoxelModel; 2],
    drill: [VoxelModel; 2],
    washer: [VoxelModel; 2],
    assembler: [VoxelModel; 2],
    pump: VoxelModel,
    tank: [VoxelModel; 4],
    gauge: [VoxelModel; 5],
    quarry: Quarry,
}

/// Gantry parts drawn round a wide drill's footprint.
struct Quarry {
    rail: VoxelModel,
    corner: VoxelModel,
    beam: VoxelModel,
    cart: VoxelModel,
    rod: VoxelModel,
    head: VoxelModel,
}

static MODULES: LazyLock<Modules> = LazyLock::new(|| Modules {
    generator: [asset!("mod_generator_0"), asset!("mod_generator_1")],
    crusher: [asset!("mod_crusher_0"), asset!("mod_crusher_1")],
    drill: [asset!("mod_drill_0"), asset!("mod_drill_1")],
    washer: [asset!("mod_washer_0"), asset!("mod_washer_1")],
    assembler: [asset!("mod_assembler_0"), asset!("mod_assembler_1")],
    pump: asset!("mod_pump"),
    tank: [asset!("mod_tank_0"), asset!("mod_tank_1"), asset!("mod_tank_2"), asset!("mod_tank_3")],
    gauge: [asset!("gauge_0"), asset!("gauge_1"), asset!("gauge_2"), asset!("gauge_3"), asset!("gauge_4")],
    quarry: Quarry {
        rail: asset!("quarry_rail"),
        corner: asset!("quarry_corner"),
        beam: asset!("quarry_beam"),
        cart: asset!("quarry_cart"),
        rod: asset!("quarry_rod"),
        head: asset!("quarry_head"),
    },
});

/// Frame, bridge, carriage and rod round a quarry footprint; the head sits in
/// the layer being cut. Offsets are metres from the anchor cell's corner.
fn draw_quarry(mesh: &mut Model, p: IVec3, n: &Node, size: i32, tint: &Tint) {
    use std::f32::consts::{FRAC_PI_2, PI};
    let q = &MODULES.quarry;
    let path = factory::quarry::Path::new(p, n, size);
    let o = path.origin.as_vec3() / size as f32;
    let width = path.width / size - 1;
    let length = path.length / size - 1;
    let at = |x: i32, y: i32, z: i32| o + Vec3::new(x as f32, y as f32, z as f32);
    for x in 1..width {
        q.rail.draw(mesh, at(x, 0, 0), Quat::IDENTITY, tint);
        q.rail.draw(mesh, at(x, 0, length), Quat::from_rotation_y(PI), tint);
    }
    for z in 1..length {
        q.rail.draw(mesh, at(0, 0, z), Quat::from_rotation_y(FRAC_PI_2), tint);
        q.rail.draw(mesh, at(width, 0, z), Quat::from_rotation_y(-FRAC_PI_2), tint);
    }
    q.corner.draw(mesh, at(0, 0, 0), Quat::IDENTITY, tint);
    q.corner.draw(mesh, at(width, 0, 0), Quat::from_rotation_y(-FRAC_PI_2), tint);
    q.corner.draw(mesh, at(width, 0, length), Quat::from_rotation_y(PI), tint);
    q.corner.draw(mesh, at(0, 0, length), Quat::from_rotation_y(FRAC_PI_2), tint);

    let head = path.next(n.excavation).map(|(_, cell)| cell)
        .unwrap_or(path.origin + IVec3::new(path.width / 2, -path.depth, path.length / 2));
    let cursor = head - path.origin;
    let (cx, cz) = (cursor.x.div_euclid(size), cursor.z.div_euclid(size));
    for x in 0..=width {
        q.beam.draw(mesh, at(x, 0, cz), Quat::IDENTITY, tint);
    }
    q.cart.draw(mesh, at(cx, 0, cz), Quat::IDENTITY, tint);
    let depth = path.depth_m(head, size);
    for k in 1..depth {
        q.rod.draw(mesh, at(cx, -k, cz), Quat::IDENTITY, tint);
    }
    q.head.draw(mesh, at(cx, -depth, cz), Quat::IDENTITY, tint);
}


/// Draws the kind's own parts: voxel modules in two stepped frames, plus the
/// arcane pile core and the mana font, which are lights rather than voxels.
pub(super) fn module(mesh: &mut Model, p: IVec3, o: Vec3, n: &Node, active: bool, time: f32, size: i32) {
    let m = &*MODULES;
    let front = if n.facing.y != 0 { IVec3::NEG_Z } else { n.facing };
    let yaw = Quat::from_rotation_y((-front.z as f32).atan2(front.x as f32));
    let frame = if active { (n.phase * 3.0) as usize & 1 } else { 0 };
    let trim = trim(n.kind, n.mode);
    let tint = Tint { stripe: trim, trim, glow: 1.0 };
    match n.kind {
        Kind::Generator => {
            m.generator[frame].draw(mesh, o, yaw, &tint);
            if n.mode == 1 {
                pile_core(mesh, o, n, time);
            }
        }
        Kind::Crusher => m.crusher[frame].draw(mesh, o, yaw, &tint),
        Kind::MiningDrill => {
            m.drill[frame].draw(mesh, o, yaw, &tint);
            if n.mode > 0 {
                draw_quarry(mesh, p, n, size, &tint);
            }
        }
        Kind::Quarry => {
            m.drill[frame].draw(mesh, o, yaw, &tint);
            draw_quarry(mesh, p, n, size, &tint);
        }
        Kind::Washer => m.washer[frame].draw(mesh, o, yaw, &tint),
        Kind::Assembler => m.assembler[frame].draw(mesh, o, yaw, &tint),
        Kind::Pump => m.pump.draw(mesh, o, yaw, &tint),
        Kind::Tank => {
            let level = ((factory::tank_level(n) * 3.0).ceil() as usize).min(3);
            m.tank[level].draw(mesh, o, yaw, &tint);
        }
        Kind::Battery => {
            let charge = n.energy as f32 / factory::power::battery_capacity(n.upgrade) as f32;
            let lit = (charge.clamp(0.0, 1.0) * 4.0).ceil() as usize;
            m.gauge[lit].draw(mesh, o + yaw * Vec3::X * 0.004, yaw, &Tint { stripe: trim, trim: [0.30, 0.85, 1.0], glow: 1.0 });
            draw_battery_side_gauges(mesh, o, yaw, charge.clamp(0.0, 1.0));
            if n.mode == 3 && n.enabled && n.energy > 0 {
                // Mana font: a slow violet wisp above the bank.
                let pulse = 0.75 + 0.25 * (time * 2.2).sin();
                mesh.glow_orb(o + Vec3::new(0.5, 1.08 + 0.04 * (time * 1.3).sin(), 0.5), 0.07, [0.70, 0.45, 1.0], 2.2 * pulse, 0.85);
            }
        }
        _ => forms(mesh, o, n, yaw, active, trim),
    }
}

/// Authored voxel forms for kinds without a module of their own. Every box
/// rests on the shell or on another box, axis-aligned in the machine frame
/// (+X is the front), so each kind reads by silhouette before its label.
fn forms(mesh: &mut Model, o: Vec3, n: &Node, yaw: Quat, active: bool, trim: [f32; 3]) {
    const METAL: [f32; 3] = [0.27, 0.33, 0.37];
    const DARK: [f32; 3] = [0.085, 0.11, 0.13];
    const SEARED: [f32; 3] = [0.33, 0.31, 0.30];
    const MOLTEN: [f32; 3] = [1.0, 0.55, 0.15];
    let c = o + Vec3::splat(0.5);
    let mut at = |pos: [f32; 3], size: [f32; 3], colour: [f32; 3], glow: f32| {
        mesh.cuboid(c + yaw * Vec3::from(pos), Vec3::from(size), yaw, colour, glow);
    };
    let (melt, heat) = if active { (MOLTEN, 1.6) } else { (DARK, 0.0) };
    match n.kind {
        Kind::Cultivator => {
            // Water-fed planter: soil tray, back trough with its inlet, crop bed.
            let dry = matches!(n.status, "Needs water" | "Intake dry");
            at([0.0, 0.54, 0.0], [0.84, 0.08, 0.84], [0.30, 0.21, 0.13], 0.0);
            let (water, glow) = if dry {
                ([0.45, 0.16, 0.12], 0.6)
            } else if active {
                ([0.18, 0.53, 0.74], 0.25)
            } else {
                ([0.14, 0.38, 0.52], 0.0)
            };
            at([-0.36, 0.62, 0.0], [0.12, 0.08, 0.84], water, glow);
            at([-0.53, 0.2, 0.0], [0.06, 0.16, 0.16], METAL, 0.0);
            let leaf = if dry { [0.45, 0.36, 0.18] } else { trim };
            for x in [0.0, 0.25] {
                for z in [-0.25, 0.0, 0.25] {
                    at([x, 0.69, z], [0.06, 0.22, 0.06], leaf.map(|v| v * 0.7), 0.0);
                    at([x, 0.83, z], [0.16, 0.06, 0.16], leaf, 0.0);
                }
            }
        }
        Kind::Bioreactor => {
            at([0.0, 0.53, 0.0], [0.6, 0.06, 0.6], METAL, 0.0);
            at([0.0, 0.74, 0.0], [0.5, 0.36, 0.5], trim, if active { 0.6 } else { 0.1 });
            at([0.0, 0.95, 0.0], [0.6, 0.06, 0.6], DARK, 0.0);
            at([0.0, 1.04, 0.0], [0.12, 0.12, 0.12], METAL, 0.0);
        }
        Kind::AlloyKiln => {
            at([0.15, 0.56, 0.0], [0.5, 0.12, 0.6], [0.50, 0.27, 0.17], 0.0);
            at([0.41, 0.56, 0.0], [0.02, 0.06, 0.3], melt, heat);
            at([-0.3, 0.8, -0.3], [0.2, 0.6, 0.2], DARK, 0.0);
            at([-0.3, 1.12, -0.3], [0.26, 0.04, 0.26], trim, 0.0);
        }
        Kind::Feeder => {
            at([0.0, 0.56, 0.0], [0.36, 0.12, 0.36], METAL, 0.0);
            at([0.0, 0.68, 0.0], [0.56, 0.12, 0.56], METAL, 0.0);
            at([0.0, 0.78, 0.0], [0.76, 0.08, 0.76], trim, 0.0);
            at([0.56, -0.1, 0.0], [0.12, 0.2, 0.3], DARK, 0.0);
        }
        Kind::Transformer => {
            for z in [-0.2, 0.2] {
                at([0.0, 0.67, z], [0.3, 0.34, 0.3], [0.72, 0.42, 0.22], 0.0);
                at([0.0, 0.96, z], [0.08, 0.16, 0.08], [0.85, 0.85, 0.80], 0.0);
            }
            at([0.0, 0.86, 0.0], [0.2, 0.04, 0.7], DARK, 0.0);
        }
        Kind::SearedBrick => at([0.0, 0.31, 0.0], [0.9, 0.38, 0.9], SEARED, 0.0),
        Kind::SmelteryController => {
            at([0.0, 0.31, 0.0], [0.9, 0.38, 0.9], SEARED, 0.0);
            at([0.46, 0.31, 0.0], [0.04, 0.18, 0.4], MOLTEN, if active { 1.6 } else { 0.2 });
        }
        Kind::SmelteryDrain => {
            at([0.0, 0.31, 0.0], [0.9, 0.38, 0.9], SEARED, 0.0);
            at([0.52, 0.31, 0.0], [0.14, 0.12, 0.2], DARK, 0.0);
            at([0.52, 0.38, 0.0], [0.12, 0.02, 0.12], melt, heat);
        }
        Kind::SmelteryFaucet => {
            at([0.0, 0.22, 0.0], [0.9, 0.2, 0.9], SEARED, 0.0);
            at([0.5, 0.36, 0.0], [0.3, 0.08, 0.12], METAL, 0.0);
            at([0.61, 0.28, 0.0], [0.08, 0.08, 0.12], METAL, 0.0);
        }
        Kind::CastingTable => {
            at([0.0, 0.16, 0.0], [0.96, 0.08, 0.96], SEARED, 0.0);
            at([0.0, 0.21, 0.0], [0.6, 0.02, 0.3], melt, heat);
        }
        Kind::CastingBasin => {
            at([0.0, 0.16, 0.0], [0.96, 0.08, 0.96], SEARED, 0.0);
            for s in [-0.43, 0.43] {
                at([s, 0.32, 0.0], [0.1, 0.24, 0.96], SEARED, 0.0);
                at([0.0, 0.32, s], [0.96, 0.24, 0.1], SEARED, 0.0);
            }
            at([0.0, 0.24, 0.0], [0.76, 0.08, 0.76], melt, heat);
        }
        _ => {}
    }
}

/// Vertical charge bars sit beside the centered sockets on both side panels.
fn draw_battery_side_gauges(mesh: &mut Model, o: Vec3, yaw: Quat, charge: f32) {
    const HEIGHT: f32 = 0.52;
    let color = if charge <= 0.25 { [0.96, 0.53, 0.16] } else { [0.30, 0.88, 0.98] };
    for side in [-1.0, 1.0] {
        let panel = o + Vec3::splat(0.5) + yaw * Vec3::new(0.29, 0.0, side * 0.503);
        mesh.cuboid(panel, Vec3::new(0.118, HEIGHT + 0.05, 0.022), yaw, [0.08, 0.10, 0.12], 0.0);
        if charge > 0.0 {
            let fill = HEIGHT * charge;
            let center = panel + Vec3::Y * ((fill - HEIGHT) * 0.5) + yaw * Vec3::Z * (side * 0.014);
            mesh.cuboid(center, Vec3::new(0.07, fill, 0.014), yaw, color, 0.75);
        }
    }
}

/// Draws the shared voxel shell: seamed steel panels, a trim-coloured window
/// with a status bar on the front, and framed ports on the other three sides,
/// the same socket form the conduits end in. Returns the trim colour.
pub(super) fn draw(mesh: &mut Model, o: Vec3, n: &Node, active: bool) -> [f32; 3] {
    let trim = trim(n.kind, n.mode);
    let (shell, bar) = if closed(n.kind) { (&SHELL_CLOSED, &BAR_CLOSED) } else { (&SHELL_OPEN, &BAR_OPEN) };
    let front = if n.facing.y != 0 { IVec3::NEG_Z } else { n.facing };
    let yaw = Quat::from_rotation_y((-front.z as f32).atan2(front.x as f32));
    shell.draw(mesh, o, yaw, &Tint { stripe: trim, trim, glow: 1.0 });
    let (lamp, glow) = if !n.enabled {
        ([0.42, 0.12, 0.10], 0.0)
    } else if active {
        (trim, 1.0)
    } else {
        (trim.map(|c| c * 0.45), 0.0)
    };
    if n.kind != Kind::Battery {
        bar.draw(mesh, o + yaw * Vec3::X * 0.004, yaw, &Tint { stripe: lamp, trim: lamp, glow });
    }
    trim
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authored_furnace_casing_fills_its_unit_block() {
        let asset = authored_frame(Kind::Furnace, 0).expect("furnace has an authored casing");
        let mut model = Model::with_vertices(1.0, Vec::new());
        asset.draw(&mut model, Vec3::ZERO, Quat::IDENTITY, Vec3::ONE, [1.0; 3], [1.0; 3]);
        assert!(!model.vertices.is_empty(), "casing asset failed to load");
        let inside = |c: f32| (-1e-4..=1.0 + 1e-4).contains(&c);
        assert!(model.vertices.iter().all(|v| v.pos.iter().copied().all(inside)));
    }
}
