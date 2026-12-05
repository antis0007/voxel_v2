use super::*;

#[test]
fn torch_light_survives_exact_solo_save_and_reload_then_reclaims() {
    use crate::simulation::{WorldSimulation, cpu_region::Region};
    use crate::world::{block_light::level_at, chunk_coord_from_world_block};
    use std::collections::HashSet;

    let dir = std::env::temp_dir().join(format!("axiom-c14-{}", crate::world::regions::checkpoint_id()));
    fs::create_dir(&dir).unwrap();
    let mut world = World::with_seed_in(WorldType::Superflat, VoxelScalePreset::OneMeter, 31, &dir);
    let torch = IVec3::new(7, 100, 4);
    let near = torch + IVec3::X;
    let coord = chunk_coord_from_world_block(torch);
    world.resident_edit(coord).unwrap();
    assert_eq!(world.get(torch), BlockId::Air);
    world.set(torch, BlockId::Torch);
    assert_eq!((level_at(&world, torch), level_at(&world, near)), (14, 13));
    let bytes = world.chunks[&coord].light.allocated_bytes();

    let mut sim = WorldSimulation::new();
    sim.reset_for_world(world.voxel_scale);
    let origin = IVec3::new(0, (world.sample_config().max_world_y() + 16).div_euclid(8) * 8, 0);
    let region = Region::import(&world, origin).unwrap();
    world.publish_ca_view(region.published.clone(), &mut HashSet::new(), &mut HashSet::new());
    region.publish_reservations(&mut world);
    sim.cpu_region = Some(region);
    let (player, day, input) = (Player::new(), DayNightCycle::default(), crate::player::Input::default());
    assert!(session::save(&dir, &mut world, &player, &day, &sim, &input).unwrap());
    drop(world);

    let mut loaded = session::load(&dir).unwrap().saved.world;
    loaded.resident_edit(coord).unwrap();
    assert_eq!(loaded.get(torch), BlockId::Torch);
    assert_eq!((level_at(&loaded, torch), level_at(&loaded, near)), (14, 13));
    assert_eq!(loaded.chunks[&coord].light.allocated_bytes(), bytes);
    loaded.set(torch, BlockId::Air);
    assert_eq!((level_at(&loaded, torch), level_at(&loaded, near)), (0, 0));
    assert_eq!(loaded.chunks[&coord].light.allocated_bytes(), 0);
}

#[test]
fn save_magic_preserves_both_historical_header_shapes() {
    assert_eq!(save_magic(1), *b"VXWSAVE1");
    assert_eq!(save_magic(9), *b"VXWSAVE9");
    assert_eq!(save_magic(10), *b"VXWSAV10");
    assert_eq!(save_magic(70), *b"VXWSAV70");
    assert_eq!(save_magic(71), *b"VXWSAV71");
    assert_eq!(save_magic(99), *b"VXWSAV99");
    for version in 1..=SAVE_VERSION {
        assert_eq!(save_version(&save_magic(version)).unwrap(), version);
    }
    assert!(save_version(&save_magic(SAVE_VERSION + 1)).is_err());
    assert_eq!(*MAGIC, save_magic(SAVE_VERSION));
}

#[test]
fn session_identity_labels_the_requested_version_without_fixture_rewriting() {
    let world = World::with_seed(WorldType::Superflat, VoxelScalePreset::OneMeter, 17);
    for version in [9, 10, 17, 49, 68, 70, SAVE_VERSION] {
        let header =
            session_identity(&world, &Player::new(), &DayNightCycle::default(), version).unwrap();
        assert_eq!(save_version(&header).unwrap(), version);
        assert_eq!(&header[..8], &save_magic(version));
    }
}

#[test]
fn production_header_round_trips_embedded_residents_travel_and_activity() {
    let mut world = World::with_seed(WorldType::Superflat, VoxelScalePreset::OneMeter, 71);
    world.farming.clock = 1234;
    world.farming.nursery_stock = 7;
    world.travel.day = 17;
    world.activity.tick = 791;
    world.activity.recovery = true;
    let player = Player::new();
    let day = DayNightCycle::default();
    let mut footer = session_footer(&world, SAVE_VERSION);
    world.activity.snapshot().encode(&mut footer);
    // Exactly the production header -> footer -> activity -> manifest path.
    // In particular, never rewrite the header to make the reader accept it.
    let bytes = manifest(
        session_header(&world, &player, &day).unwrap(),
        &world.regions.view,
        &footer,
        1,
    )
    .unwrap();
    assert_eq!(&bytes[..8], MAGIC);
    let slot = std::env::temp_dir()
        .join(format!("voxel-format-{}", std::process::id()))
        .join("quicksave.vxw");
    let loaded = load_bytes(&bytes, &slot).unwrap();
    assert_eq!(loaded.world.farming.clock, 1234);
    assert_eq!(loaded.world.farming.nursery_stock, 7);
    assert_eq!(loaded.world.travel.day, 17);
    assert_eq!(loaded.world.activity.tick, 791);
    assert!(loaded.world.activity.recovery);

    // Reproduce the release defect in memory. A valid checksum cannot make a
    // v71 footer into a v70 layout, and normal legacy decoding must not guess.
    let mut mislabeled = bytes;
    mislabeled[..8].copy_from_slice(&save_magic(70));
    let end = mislabeled.len() - 8;
    let hash = checksum(&mislabeled[..end]);
    mislabeled[end..].copy_from_slice(&hash.to_le_bytes());
    let error = load_bytes(&mislabeled, &slot)
        .err()
        .expect("mislabeled layout is rejected");
    assert!(
        error
            .to_string()
            .contains("Invalid simulation recovery flag"),
        "{error:#}"
    );
}
