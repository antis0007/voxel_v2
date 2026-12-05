use super::*;
use crate::{
    fluid::VoxelScalePreset,
    mesh::models,
    player::Player,
    world::{self, DayNightCycle, World, WorldType},
};
use glam::{IVec2, IVec3};

fn bits(v: &Vertex3) -> [u32; 14] {
    bytemuck::cast(*v)
}

/// The deferred scene plus its placements, posed on the CPU, must hold
/// exactly the vertices of the direct scene. Placed vertices skip the
/// caller's surface passes, so this catches a baked pass drifting from
/// `orbital::build`.
#[test]
fn posed_scene_matches_cpu_scene() {
    let world = World::with_seed(WorldType::Hills, VoxelScalePreset::OneMeter, 74);
    let day = DayNightCycle::new(0.5, 600.0);
    let mut placed_total = 0;
    for cell in [IVec2::ZERO, IVec2::new(1, 0), IVec2::new(0, 1), IVec2::new(-1, -1), IVec2::new(2, -1)] {
        let Some(site) = world::orbital::site(world.seed, cell) else { continue };
        let mut player = Player::new();
        player.pos = Vec3::new(site.x + 400.0, 120.0, site.z - 300.0) / world.voxel_scale.meters();
        player.precise_pos = player.pos.as_dvec3();
        models::orbital::prepare_exact_terrain_for_test(&world, &day, player.pos * world.voxel_scale.meters());
        set_enabled(false);
        let cpu = models::build(&world, &player, &day, 0.0005, &crate::render::ChunkCache::new(IVec3::ZERO), 1.0);
        let repeat = models::build(&world, &player, &day, 0.0005, &crate::render::ChunkCache::new(IVec3::ZERO), 1.0);
        let mut direct_bits: Vec<_> = cpu.iter().map(bits).collect();
        let mut repeat_bits: Vec<_> = repeat.iter().map(bits).collect();
        direct_bits.sort_unstable();
        repeat_bits.sort_unstable();
        if direct_bits != repeat_bits { diagnose(&format!("repeat direct cell {cell}"), &direct_bits, &repeat_bits); }
        assert!(direct_bits == repeat_bits, "cell {cell}: identical prepared direct scenes differ");
        set_enabled(true);
        let mut deferred = models::build(&world, &player, &day, 0.0005, &crate::render::ChunkCache::new(IVec3::ZERO), 1.0);
        set_enabled(false);
        let placed: Vec<Vertex3> = with_frame(|placements, pool, _| {
            placements
                .iter()
                .flat_map(|p| {
                    pool[p.first as usize..(p.first + p.count) as usize]
                        .iter()
                        .map(move |v| pose(v, p))
                })
                .collect()
        });
        placed_total += placed.len();
        deferred.extend(placed);
        let mut a: Vec<_> = cpu.iter().map(bits).collect();
        let mut b: Vec<_> = deferred.iter().map(bits).collect();
        a.sort_unstable();
        b.sort_unstable();
        if a != b { diagnose(&format!("full scene cell {cell}"), &a, &b); }
        assert_eq!(a.len(), b.len(), "cell {cell}: vertex count");
        assert!(a == b, "cell {cell}: deferred scene differs from the direct scene");
    }
    assert!(placed_total > 0, "no anchorage was in view of any probe");
}

// Diagnostic only: keep the existing full-scene exact contract above intact.
fn diagnose(label: &str, a: &[[u32; 14]], b: &[[u32; 14]]) {
    use std::collections::BTreeMap;
    let mut delta = BTreeMap::<[u32; 14], i64>::new();
    for v in a { *delta.entry(*v).or_default() -= 1; }
    for v in b { *delta.entry(*v).or_default() += 1; }
    let mut missing = 0i64;
    let mut extra = 0i64;
    for &count in delta.values() {
        if count < 0 { missing -= count; } else { extra += count; }
    }
    eprintln!("[posed-parity] {label}: direct={} deferred={} missing={missing} extra={extra}", a.len(), b.len());
    for (vertex, count) in delta.iter().filter(|(_, count)| **count != 0).take(12) {
        let decoded: Vertex3 = bytemuck::cast(*vertex);
        eprintln!("[posed-parity] delta={count} pos={:?} surface={:?} all_bits={vertex:?}", decoded.pos, decoded.surface);
    }
    LIBRARY.with(|library| {
        let library = library.borrow();
        let mut prototypes: Vec<_> = library.ranges.iter().collect();
        prototypes.sort_by_key(|(key, _)| **key);
        for (key, (first, count)) in prototypes {
            eprintln!("[posed-parity] prototype={key:016x} first={first} count={count}");
        }
    });
    with_frame(|placements, _, generation| {
        eprintln!("[posed-parity] generation={generation} placements={}", placements.len());
        for p in placements { eprintln!("[posed-parity] placement first={} count={} translation={:?} rotation={:?} scale={}", p.first, p.count, p.translation, p.rotation, p.scale); }
    });
}

#[test]
fn orbital_section_matches_cpu_scene_exactly() {
    let world = World::with_seed(WorldType::Hills, VoxelScalePreset::OneMeter, 74);
    let day = DayNightCycle::new(0.5, 600.0);
    let site = world::orbital::site(world.seed, IVec2::ZERO).expect("original failing site");
    let viewer = Vec3::new(site.x + 400.0, 120.0, site.z - 300.0);
    models::orbital::prepare_exact_terrain_for_test(&world, &day, viewer);
    let draw = |enabled: bool| {
        set_enabled(enabled);
        begin_frame();
        let mut mesh = Model::with_vertices(1.0, Vec::new());
        models::orbital::build(&mut mesh, &world, &day, viewer, 0.0005);
        end_frame();
        if enabled {
            with_frame(|placements, pool, _| {
                for p in placements {
                    mesh.vertices.extend(pool[p.first as usize..(p.first + p.count) as usize]
                        .iter().map(|v| pose(v, p)));
                }
            });
        }
        set_enabled(false);
        let mut result: Vec<_> = mesh.vertices.iter().map(bits).collect();
        result.sort_unstable();
        result
    };
    let direct = draw(false);
    let repeat = draw(false);
    assert!(direct == repeat, "orbital CPU geometry changes across identical calls");
    let deferred = draw(true);
    if direct != deferred { diagnose("orbital-only cell zero", &direct, &deferred); }
    assert_eq!(direct.len(), deferred.len(), "orbital-only vertex count");
    assert!(direct == deferred, "orbital-only full-attribute geometry parity");
}
