//! Creative portal summoners: `/portal <dimension>` puts a working route to
//! that dimension at the player's position, without its survival requirements
//! (rock cover, open sky, woods, wardens, a Spark cast). Travel itself still
//! runs through `hell_gate::Travel` and `hall_gate::Travel`, so a summoned
//! portal crosses, checkpoints and links exactly like an earned one.
use super::{BlockId as B, World, WorldType, hell_gate, lightless_gate};
use super::portals::gates::Aperture;
use crate::{player::Player, world_commands};
use engine_voxel::RealmKind;
use engine_worldgen::hall::{self, Chart};
use glam::{IVec3, Vec3};

pub(crate) const USAGE: &str = "/portal home|crystal|hell|nether|lightless|gilded|highfold|gloaming|hall|manyfold";
pub(crate) const DESTINATIONS: &[&str] = &[
    "home", "crystal", "hell", "nether", "lightless", "gilded", "highfold", "gloaming", "hall", "manyfold",
];

/// Reach for placement and the ground search, in metres.
const GROUND_M: f32 = 48.0;
/// Hell frame opening, in metres; inside the bounds `hell_gate::built::aimed` accepts.
const HELL_WIDTH_M: f32 = 3.0;
const HELL_HEIGHT_M: f32 = 4.0;
/// Distance from the player to the frame plane.
const HELL_AHEAD_M: f32 = 3.0;

pub(crate) fn command(world: &mut World, player: &mut Player, args: &str) -> String {
    if !world.rules.mode.creative_tools() {
        return "Portals: Creative Only".into();
    }
    if player.anchor.is_some() || world.adventure.is_dead() {
        return "Portals: Unavailable".into();
    }
    match args.trim() {
        "home" => match world.world_type {
            WorldType::Nether if hell_gate::has_built_parent(world) => hell(world, player),
            WorldType::Nether | WorldType::Manyfold if super::hall_gate::has_return_arch(world) => {
                return_shaft(world, player, "the Hall")
            }
            WorldType::Nether if hell_gate::has_sanctuary_parent(world) => return_shaft(world, player, "the surface"),
            WorldType::Nether => hell(world, player),
            WorldType::Hall if super::hall_gate::has_return_arch(world) => arch(world, player, Chart::Hills),
            kind => match kind.realm() {
                Some(realm) => realm_gate(world, player, realm),
                None => "No return portal for this world".into(),
            },
        },
        "crystal" => crystal_pair(world, player),
        "hell" => hell(world, player),
        "nether" if world.world_type == WorldType::Hall => arch(world, player, Chart::Nether),
        "nether" => hell(world, player),
        "lightless" => realm_gate(world, player, RealmKind::Lightless),
        "gilded" => realm_gate(world, player, RealmKind::Gilded),
        "highfold" => realm_gate(world, player, RealmKind::Highfold),
        "gloaming" => realm_gate(world, player, RealmKind::Gloaming),
        "hall" => arch(world, player, Chart::Hall),
        "manyfold" => arch(world, player, Chart::Manyfold),
        _ => USAGE.into(),
    }
}

/// Build two matching frames on open ground and link them with the normal gate network.
fn crystal_pair(world: &mut World, player: &Player) -> String {
    const NAME: &str = "Crystal Gates";
    if !level(player) {
        return format!("{NAME}: Level Ground Only");
    }
    if world.portals.pending().is_some() {
        return format!("{NAME}: Finish Current Attunement");
    }
    let scale = world.voxel_scale.meters();
    let cells = |metres: f32| (metres / scale).ceil() as i32;
    let forward = player.flat_forward();
    let axis = if forward.x.abs() > forward.z.abs() { 0 } else { 2 };
    let across = 2 - axis;
    let along = if forward[axis] >= 0.0 { 1 } else { -1 };
    let here = player.pos.floor().as_ivec3();
    let mut frames = Vec::new();
    let mut layout = Vec::new();
    for distance in [3.0, 9.0] {
        let mut centre = here;
        centre[axis] += along * cells(distance);
        centre.y += 1;
        let Some(floor) = ground_below(world, centre) else {
            return format!("{NAME}: Open Ground Required");
        };
        let mut min = floor + IVec3::Y * 2;
        min[across] -= cells(2.0) / 2;
        let mut max = min + IVec3::Y * (cells(3.0) - 1);
        max[across] += cells(2.0) - 1;
        let frame = Aperture { min, max, axis };
        if world.portals.link_of(frame).is_some() {
            return format!("{NAME}: Site Already Linked");
        }
        for y in min.y..=max.y {
            for w in min[across]..=max[across] {
                let mut cell = min;
                cell.y = y;
                cell[across] = w;
                if world.get(cell) != B::Air {
                    return format!("{NAME}: Opening Obstructed");
                }
            }
        }
        layout.extend(frame.ring().into_iter().map(|p| (p, B::Crystal)));
        frames.push(frame);
    }
    if layout.iter().any(|&(p, _)| world.get(p) != B::Air)
        || !admits(world, layout.iter().map(|&(p, _)| p)) {
        return format!("{NAME}: Clear Frame Sites Required");
    }
    world.set_many(&layout);
    if frames.iter().any(|frame| !frame.intact(world)) {
        return format!("{NAME}: Frame Incomplete; No Link Created");
    }
    world.portals.attune(frames[0], along < 0, scale);
    world.portals.attune(frames[1], along > 0, scale);
    format!("{NAME} · Linked")
}

/// Edits may only land in resident, unprotected cells; checked before any write.
fn admits(world: &mut World, cells: impl IntoIterator<Item = IVec3>) -> bool {
    cells.into_iter().all(|p| {
        world.admit_edit_chunk(super::chunk_coord_from_world_block(p))
            && super::effects::admit(world, p).is_ok()
            && world.get(p) != B::Bedrock
            && !world.get(p).is_seal()
            && engine_content::fittings::state(world.get(p)).is_none()
    })
}

/// Top solid cell at or below `from`, searching down `GROUND_M`.
fn ground_below(world: &World, from: IVec3) -> Option<IVec3> {
    let steps = (GROUND_M / world.voxel_scale.meters()).ceil() as i32;
    (0..=steps).map(|d| from - IVec3::Y * d).find(|&p| world.get(p).is_solid())
}

fn level(player: &Player) -> bool {
    player.up_dir().dot(Vec3::Y) > 0.999
}

fn return_shaft(world: &mut World, player: &Player, destination: &str) -> String {
    let below = (player.pos - player.up_dir() * 0.1 / world.voxel_scale.meters()).floor().as_ivec3();
    if !world.get(below).is_solid() {
        return "Stand on solid ground to place a return shaft".into();
    }
    if world.get(below) != B::LightlessShaft {
        if !admits(world, [below]) {
            return "Return shaft site protected".into();
        }
        world.set_many(&[(below, B::LightlessShaft)]);
    }
    if world.get(below) != B::LightlessShaft {
        return "Return shaft could not be placed".into();
    }
    format!("Return shaft placed · Press F to return to {destination}")
}

/// A placed gate block as the floor under the player; the player stands on it.
fn realm_gate(world: &mut World, player: &mut Player, kind: RealmKind) -> String {
    let block = match kind {
        RealmKind::Lightless => B::LightlessShaft,
        RealmKind::Gilded => B::GildedGate,
        RealmKind::Highfold => B::HighfoldGate,
        RealmKind::Gloaming => B::GloamingGate,
        // No gate leads to the moon: landing on it does.
        RealmKind::Moon => return "The Moon: Land on it to enter".into(),
        RealmKind::Ringworld => return "The Ringworld: Launch with --world ringworld".into(),
    };
    let returning = world.world_type.realm() == Some(kind);
    if returning {
        let linked = lightless_gate::Link::read(&world.regions.view.root, kind)
            .is_ok_and(|link| link.is_some_and(|link| {
                !link.parent.is_empty() && !link.lightless.is_empty() && link.validate(world).is_ok()
            }));
        if !linked {
            return "No linked surface world".into();
        }
    } else if !lightless_gate::parent_kind(world.world_type) {
        return format!("{}: Requires the surface or its linked realm", block.display_name());
    }
    let message = returning.then_some("Return gate placed · Press F to return");
    place_floor_gate(world, player, block, message)
}

fn place_floor_gate(world: &mut World, player: &mut Player, block: B, message: Option<&str>) -> String {
    if !level(player) {
        return format!("{}: Level Ground Only", block.display_name());
    }
    let scale = world.voxel_scale.meters();
    let start = (player.pos - Vec3::Y * 0.1 / scale).floor().as_ivec3();
    let Some(mut floor) = ground_below(world, start) else {
        return format!("{}: No Ground Within {GROUND_M:.0} m", block.display_name());
    };
    // A gate on the bed of a flooded cell has footing but cannot be used.
    for _ in 0..(GROUND_M / scale).ceil() as i32 {
        if world.get(floor + IVec3::Y) != B::Water {
            break;
        }
        floor += IVec3::Y;
    }
    let feet = floor.as_vec3() + Vec3::new(0.5, 1.0, 0.5);
    if super::hall_gate::clear_body(world, player, feet * scale).is_err() {
        return format!("{}: Clear Standing Room Required", block.display_name());
    }
    if !admits(world, [floor]) {
        return format!("{}: Site Protected", block.display_name());
    }
    world.set_many(&[(floor, block)]);
    if world.get(floor) != block {
        return format!("{}: Not Placed", block.display_name());
    }
    world_commands::place(player, feet);
    message.map_or_else(|| format!("{} · Placed", block.display_name()), str::to_owned)
}

/// A basalt frame ahead of the player, lit as a Spark cast would light it.
fn hell(world: &mut World, player: &mut Player) -> String {
    let returning = world.world_type == WorldType::Nether;
    let name = if returning { "Return Portal" } else { "Hell Portal" };
    if returning && (world.portals.hell.is_empty() || !hell_gate::has_built_parent(world)) {
        return "No linked surface portal".into();
    }
    if !returning && !matches!(world.world_type, WorldType::Planet | WorldType::Hills) {
        return format!("{name}: Hills or Planet Only");
    }
    if !level(player) {
        return format!("{name}: Level Ground Only");
    }
    let scale = world.voxel_scale.meters();
    let cells = |metres: f32| (metres / scale).ceil() as i32;
    let (width, height, ahead) = (cells(HELL_WIDTH_M), cells(HELL_HEIGHT_M), cells(HELL_AHEAD_M));
    let forward = player.flat_forward();
    let axis = if forward.x.abs() > forward.z.abs() { 0 } else { 2 };
    let across = 2 - axis;
    let along = if forward[axis] >= 0.0 { 1 } else { -1 };
    let here = player.pos.floor().as_ivec3();
    let mut min = here;
    min[axis] += along * ahead;
    min[across] -= width / 2;
    let mut centre = min;
    centre[across] += width / 2;
    let Some(floor) = ground_below(world, IVec3::new(centre.x, here.y + 1, centre.z)) else {
        return format!("{name}: No Ground Within {GROUND_M:.0} m");
    };
    min.y = floor.y + 1;
    let mut max = min;
    max[across] += width - 1;
    max.y += height - 1;
    let opening = Aperture { min, max, axis };
    let cfg = world.sample_config();
    if min.y <= cfg.min_world_y() || max.y >= cfg.max_world_y() - 1 {
        return format!("{name}: Outside World Height");
    }
    if let Some(gate) = world.portals.hell.iter().find(|g| g.local == opening) {
        return if gate.intact(world) { format!("{name} · Active") }
            else { format!("{name}: Existing Frame Damaged") };
    }
    if world.portals.hell.len() >= hell_gate::built::MAX_GATES {
        return format!("{name}: Portal Limit Reached");
    }
    let mut layout: Vec<(IVec3, B)> = opening.ring().into_iter().map(|p| (p, B::Basalt)).collect();
    for (w, y) in [(min[across] - 1, min.y - 1), (max[across] + 1, min.y - 1), (min[across] - 1, max.y + 1), (max[across] + 1, max.y + 1)] {
        let mut p = min;
        p[across] = w;
        p.y = y;
        layout.push((p, B::Basalt));
    }
    for y in min.y..=max.y {
        for w in min[across]..=max[across] {
            let mut p = min;
            p[across] = w;
            p.y = y;
            layout.push((p, B::Air));
        }
    }
    layout.retain(|&(p, block)| world.get(p) != block);
    if !admits(world, layout.iter().map(|&(p, _)| p)) {
        return format!("{name}: Site Protected");
    }
    world.set_many(&layout);
    if layout.iter().any(|&(p, block)| world.get(p) != block) {
        return format!("{name}: Frame Incomplete; Not Lit");
    }
    if hell_gate::built::ignite_aperture(world, opening) {
        return format!("{name} · Lit");
    }
    format!("{name}: Not Lit")
}

/// Stand the player in an arch of the Hall; the crossing itself is the usual
/// `F` on the arch, with the warden seals waived in Creative.
fn arch(world: &mut World, player: &mut Player, chart: Chart) -> String {
    let cfg = world.sample_config();
    let chart_name = match chart {
        Chart::Nether => "Nether Arch",
        Chart::Hills => "Return Arch",
        _ => "Manyfold Arch",
    };
    let (name, feet) = match (chart, world.world_type) {
        (Chart::Hall, WorldType::Hills) if cfg.generator_version >= hall::VERSION => ("Hall Arch", hall::departure_metres(&cfg)),
        (Chart::Hall, _) => return "Hall Arch: Hills Generator 106+ Only".into(),
        (_, WorldType::Hall) => match hall::arch_feet(chart) {
            Some(feet) => (chart_name, feet),
            None => return format!("{chart_name}: Unavailable"),
        },
        _ => return "Manyfold Arch: Hall Only".into(),
    };
    if super::hall_gate::clear_stand(world, player, feet).is_err() {
        return format!("{name}: Clear Standing Room Required");
    }
    world_commands::place(player, feet / world.voxel_scale.meters());
    format!("{name} · Ready")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::rules::GameMode;
    use engine_core::VoxelScalePreset;

    fn fixture(scale: VoxelScalePreset) -> (World, Player, IVec3) {
        let mut world = World::with_seed(WorldType::Superflat, scale, 7);
        world.rules.mode = GameMode::Creative;
        let floor = IVec3::new(0, (200.0 / scale.meters()) as i32, 0);
        world.set(floor, B::Stone);
        let mut player = Player::new();
        world_commands::place(&mut player, floor.as_vec3() + Vec3::new(0.5, 1.0, 0.5));
        (world, player, floor)
    }

    #[test]
    fn portal_summon_requires_creative_and_reports_usage() {
        let (mut world, mut player, floor) = fixture(VoxelScalePreset::OneMeter);
        for mode in [GameMode::Survival, GameMode::Adventure, GameMode::Spectator] {
            world.rules.mode = mode;
            assert_eq!(command(&mut world, &mut player, "lightless"), "Portals: Creative Only");
            assert_eq!(world.get(floor), B::Stone);
        }
        world.rules.mode = GameMode::Creative;
        assert_eq!(command(&mut world, &mut player, ""), USAGE);
        assert_eq!(command(&mut world, &mut player, "unknown"), USAGE);
    }

    #[test]
    fn portal_summon_floor_gates_are_usable_at_every_scale() {
        for scale in [VoxelScalePreset::OneMeter, VoxelScalePreset::HalfMeter, VoxelScalePreset::QuarterMeter] {
            for (name, kind) in [("lightless", RealmKind::Lightless), ("gilded", RealmKind::Gilded),
                ("highfold", RealmKind::Highfold), ("gloaming", RealmKind::Gloaming)] {
                let (mut world, mut player, _) = fixture(scale);
                let result = command(&mut world, &mut player, name);
                assert!(result.ends_with("Placed"), "{name} {scale:?}: {result}");
                assert_eq!(lightless_gate::realm_under(&world, &player), Some(kind));
                assert!(lightless_gate::usable(&world, &player), "{name} {scale:?}");
            }
        }
    }

    #[test]
    fn portal_summon_never_claims_or_moves_after_protected_floor() {
        let (mut world, mut player, floor) = fixture(VoxelScalePreset::OneMeter);
        world.set(floor, B::Bedrock);
        player.pos.y += 2.0;
        let before = player.pos;
        let result = command(&mut world, &mut player, "lightless");
        assert!(result.contains("Protected"), "{result}");
        assert_eq!(world.get(floor), B::Bedrock);
        assert_eq!(player.pos, before);
        assert_eq!(lightless_gate::realm_under(&world, &player), None);
    }

    #[test]
    fn portal_summon_crystal_pair_links_only_intact_frames() {
        let (mut world, mut player, floor) = fixture(VoxelScalePreset::OneMeter);
        let forward = player.flat_forward();
        let axis = if forward.x.abs() > forward.z.abs() { 0 } else { 2 };
        let along = if forward[axis] >= 0.0 { 1 } else { -1 };
        for distance in [3, 9] {
            let mut support = floor;
            support[axis] += along * distance;
            world.set(support, B::Stone);
        }
        let result = command(&mut world, &mut player, "crystal");
        assert!(result.ends_with("Linked"), "{result}");
        assert_eq!(world.portals.links.len(), 1);
        let link = world.portals.links[0];
        assert!(link.a.intact(&world) && link.b.intact(&world));
        let _ = command(&mut world, &mut player, "crystal");
        assert_eq!(world.portals.links.len(), 1, "repeating must not toggle or duplicate a link");
    }

    #[test]
    fn portal_summon_hell_lights_when_the_player_is_above_spark_reach() {
        let (mut world, mut player, floor) = fixture(VoxelScalePreset::OneMeter);
        world.world_type = WorldType::Hills;
        let forward = player.flat_forward();
        let axis = if forward.x.abs() > forward.z.abs() { 0 } else { 2 };
        let along = if forward[axis] >= 0.0 { 1 } else { -1 };
        let mut support = floor;
        support[axis] += along * HELL_AHEAD_M as i32;
        world.set(support, B::Stone);
        player.pos.y += 10.0;
        let result = command(&mut world, &mut player, "hell");
        assert!(result.ends_with("Lit"), "{result}");
        assert_eq!(world.portals.hell.len(), 1);
        assert!(world.portals.hell[0].intact(&world));
    }

    #[test]
    fn portal_summon_refuses_an_obstructed_arch_without_moving() {
        let mut world = World::with_seed(WorldType::Hall, VoxelScalePreset::OneMeter, 7);
        world.rules.mode = GameMode::Creative;
        let mut player = Player::new();
        let before = player.pos;
        let feet = hall::arch_feet(Chart::Manyfold).unwrap();
        world.set(feet.floor().as_ivec3(), B::Stone);
        let result = command(&mut world, &mut player, "manyfold");
        assert!(result.contains("Clear Standing Room Required"), "{result}");
        assert_eq!(player.pos, before);
    }

    #[test]
    fn portal_summon_hall_arches_waive_wardens_only_in_creative() {
        let mut world = World::with_seed(WorldType::Hall, VoxelScalePreset::OneMeter, 7);
        let mut player = Player::new();
        world.rules.mode = GameMode::Creative;
        for (name, chart) in [("nether", Chart::Nether), ("manyfold", Chart::Manyfold)] {
            let result = command(&mut world, &mut player, name);
            assert!(result.ends_with("Ready"), "{result}");
            assert_eq!(super::super::hall_gate::standing(&world, &player), Some(chart));
            assert!(super::super::hall_gate::usable(&world, &player));
            world.rules.mode = GameMode::Survival;
            assert!(!super::super::hall_gate::usable(&world, &player));
            world.rules.mode = GameMode::Creative;
        }
    }
}
