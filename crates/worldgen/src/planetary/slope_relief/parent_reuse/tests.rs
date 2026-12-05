//! Literal original Levels oracle plus transient-state/concurrency invariants.
use super::*;
use super::super::*;
use crate::planetary::{connected_relief, evolved_watersheds, rifted_margins,
    WATERSHED_EROSION_GENERATOR};
use engine_core::VoxelScalePreset;
use std::sync::Barrier;
mod frozen;

fn cfg() -> WorldSampleConfig {
    WorldSampleConfig { generator_version: 287,
        seed: std::env::var("AXIOM_PARENT_REUSE_SEED").unwrap_or_else(|_| "74".into()).parse().unwrap(),
        world_type: crate::WorldType::Planet, voxel_scale: VoxelScalePreset::OneMeter, planet: None }
}
fn bits(v: &[f32]) -> Vec<u32> { v.iter().map(|x| x.to_bits()).collect() }
fn same_grid(a: &Grid, b: &Grid) {
    let Grid { n, cell_m, min_m } = a;
    assert_eq!(*n, b.n); assert_eq!(cell_m.to_bits(), b.cell_m.to_bits());
    assert_eq!(min_m.map(f64::to_bits), b.min_m.map(f64::to_bits));
}
fn same_stage(a: &Stage, b: &Stage) {
    let Stage { grid, rock_delta, soil, base } = a;
    same_grid(grid, &b.grid); assert_eq!(bits(rock_delta), bits(&b.rock_delta));
    assert_eq!(bits(soil), bits(&b.soil));
    assert_eq!(base.as_ref().map(|v| bits(v)), b.base.as_ref().map(|v| bits(v)));
}
fn same_tile(a: &Tile, b: &Tile) {
    let Tile { grid, delta, talus, base } = a;
    same_grid(grid, &b.grid); assert_eq!(bits(delta), bits(&b.delta));
    assert_eq!(bits(talus), bits(&b.talus));
    assert_eq!(base.as_ref().map(|v| bits(v)), b.base.as_ref().map(|v| bits(v)));
}
fn same_optional(a: Option<&Tile>, b: Option<&Tile>) {
    match (a,b) { (Some(a),Some(b)) => same_tile(a,b), (None,None) => {}, _ => panic!("tile presence") }
}
fn same_levels(a: &frozen::FrozenLevels, b: &Levels) {
    match (a.coarse.get(),b.coarse.get()) {
        (Some(a),Some(b)) => same_stage(a,b), (None,None) => {}, _ => panic!("coarse presence")
    }
    same_optional(a.cover.get(), b.cover.get());
    same_optional(a.detail.get(), b.detail.get());
    same_optional(a.rift_detail.get(), b.rift_detail.get());
}
fn output((h,g,s,b): (f64,DVec2,f64,DVec2)) -> [u64;6] {
    [h,g.x,g.y,s,b.x,b.y].map(f64::to_bits)
}
fn weight(footprint: f32) -> f64 { smooth(16.0,32.0,f64::from(footprint)) }
fn closed(p: &Pending) {
    let state=p.0.lock().unwrap(); assert!(state.closed); assert!(state.entry.is_none());
}
fn fixture() -> Stage {
    let values=|salt:usize| (0..88*88).map(|i| match (i+salt)%4 {
        0 => -0.0, 1 => 0.0, 2 => i as f32 * 0.0625 - 100.0,
        _ => f32::from_bits(1+i as u32),
    }).collect();
    Stage { grid:Grid { n:88,cell_m:8.0,min_m:[-128.0,320.0] },
        rock_delta:values(0),soil:values(1),base:Some(values(2)) }
}
fn expected_tile() -> Tile {
    let Stage { grid,rock_delta,soil,base }=fixture();
    Tile::new(grid,rock_delta,soil,base,true)
}
fn probe(world: &World, cfg: &WorldSampleConfig) -> (Key,DVec2) {
    let dir=world.mesh.directions.iter().copied().find(|&dir| {
        let volcanic=world.volcano_shape(dir);
        let g=world.ground_base(cfg,dir,8.0,volcanic);
        let (_,s,t)=Projection::Tangent.from_sphere(dir);
        s.abs().max(t.abs())<0.85 && !volcanic.active_caldera && world.edifice_lift(dir)<=12.0
            && exposure(&g,true,true,false,true)>0.1
    }).expect("exposed interior");
    let (face,s,t)=Projection::Tangent.from_sphere(dir);
    let p=DVec2::new(s*atlas::HALF_M,t*atlas::HALF_M);
    (Key { face:face as u8,x:(p.x/CORE_M).floor() as i32,z:(p.y/CORE_M).floor() as i32 },p)
}
fn sequence(world: &World, key: Key, p: DVec2, queries: &[(WorldSampleConfig,f32)]) {
    let old=frozen::FrozenLevels::default(); let new=Levels::default();
    for (cfg,footprint) in queries {
        let expected=old.sample(world,cfg,key,p,weight(*footprint),*footprint);
        let actual=new.sample(world,cfg,key,p,weight(*footprint),*footprint);
        assert_eq!(output(expected),output(actual));
        same_levels(&old,&new);
    }
    if new.rift_detail.get().is_some() { closed(&new.pending_parent); }
}

fn state_checks(world: &mut World, cfg: &WorldSampleConfig, key: Key) {
    let token=Arc::clone(world.slope_tiles.publication.as_ref().unwrap());
    let pending=Pending::default();
    let weak_before=Arc::weak_count(&token);
    let transformed=pending.finish_detail(world,cfg,key,fixture(),true);
    same_tile(&transformed,&expected_tile());
    assert_eq!(Arc::weak_count(&token),weak_before+1);
    same_stage(&pending.begin_fine(world,cfg,key).expect("same request must reuse"),&fixture());
    closed(&pending); assert_eq!(Arc::weak_count(&token),weak_before);
    same_tile(&pending.finish_detail(world,cfg,key,fixture(),true),&expected_tile());
    closed(&pending);

    // Every complete cfg field participates, including None versus defaults.
    let mut variants=Vec::new();
    let mut c=*cfg; c.seed^=1; variants.push(c);
    let mut c=*cfg; c.generator_version=286; variants.push(c);
    let mut c=*cfg; c.world_type=crate::WorldType::Nether; variants.push(c);
    for scale in [VoxelScalePreset::HalfMeter,VoxelScalePreset::QuarterMeter] {
        let mut c=*cfg; c.voxel_scale=scale; variants.push(c);
    }
    let mut c=*cfg; c.planet=Some(engine_voxel::PlanetSettings::default()); variants.push(c);
    for query in variants {
        let pending=Pending::default(); pending.finish_detail(world,cfg,key,fixture(),true);
        assert!(pending.begin_fine(world,&query,key).is_none()); closed(&pending);
    }
    let pending=Pending::default(); pending.finish_detail(world,cfg,key,fixture(),true);
    assert!(pending.begin_fine(world,cfg,Key { x:key.x+1,..key }).is_none()); closed(&pending);

    let pending=Pending::default(); pending.finish_detail(world,cfg,key,fixture(),true);
    world.slope_tiles.seal_publication(); // distinct lifetime, identical config/state
    assert!(pending.begin_fine(world,cfg,key).is_none()); closed(&pending);
    // A missing publication token discards a previously saved entry too.
    let pending=Pending::default(); pending.finish_detail(world,cfg,key,fixture(),true);
    world.slope_tiles.publication=None;
    assert!(pending.begin_fine(world,cfg,key).is_none()); closed(&pending);
    let pending=Pending::default(); pending.finish_detail(world,cfg,key,fixture(),true);
    assert!(pending.0.lock().unwrap().entry.is_none());
    assert!(pending.begin_fine(world,cfg,key).is_none()); closed(&pending);
    world.slope_tiles.seal_publication();
    let pending=Pending::default(); pending.finish_detail(world,cfg,key,fixture(),true);
    world.slope_tiles.publication=None;
    assert!(pending.0.lock().unwrap().entry.as_ref().unwrap().world.upgrade().is_none());
    world.slope_tiles.seal_publication();
    assert!(pending.begin_fine(world,cfg,key).is_none()); closed(&pending);
    world.slope_tiles.publication=Some(token);
    let mut old=*cfg; old.generator_version=286;
    let pending=Pending::default(); pending.finish_detail(world,&old,key,fixture(),true);
    assert!(pending.0.lock().unwrap().entry.is_none());

    // A completed fine initializer before the delayed detail is deterministic.
    let pending=Pending::default(); let barrier=Barrier::new(2);
    std::thread::scope(|scope| {
        let store=scope.spawn(|| { barrier.wait(); pending.finish_detail(world,cfg,key,fixture(),true) });
        let take=scope.spawn(|| { assert!(pending.begin_fine(world,cfg,key).is_none()); barrier.wait(); });
        take.join().unwrap(); same_tile(&store.join().unwrap(),&expected_tile());
    });
    closed(&pending);
    // Real simultaneous store/take; whichever wins, nothing remains retained.
    for _ in 0..24 {
        let pending=Pending::default(); let barrier=Barrier::new(3);
        std::thread::scope(|scope| {
            let store=scope.spawn(|| { barrier.wait(); pending.finish_detail(world,cfg,key,fixture(),true) });
            let take=scope.spawn(|| { barrier.wait(); pending.begin_fine(world,cfg,key) });
            barrier.wait();
            same_tile(&store.join().unwrap(),&expected_tile());
            if let Some(stage)=take.join().unwrap() { same_stage(&stage,&fixture()); }
        });
        closed(&pending);
    }
}
fn level_races(world: &World,cfg: &WorldSampleConfig,key: Key,p:DVec2) {
    let reference=frozen::FrozenLevels::default();
    let detail=output(reference.sample(world,cfg,key,p,0.0,8.0));
    let fine=output(reference.sample(world,cfg,key,p,0.0,1.0));
    for _ in 0..3 {
        let levels=Levels::default(); let barrier=Barrier::new(3);
        std::thread::scope(|scope| {
            let a=scope.spawn(|| { barrier.wait(); output(levels.sample(world,cfg,key,p,0.0,8.0)) });
            let b=scope.spawn(|| { barrier.wait(); output(levels.sample(world,cfg,key,p,0.0,1.0)) });
            barrier.wait(); assert_eq!(a.join().unwrap(),detail); assert_eq!(b.join().unwrap(),fine);
        });
        same_levels(&reference,&levels); closed(&levels.pending_parent);
    }
}

#[test]
#[ignore="actual World plus frozen Levels; run alone; optional AXIOM_PARENT_REUSE_GEO_CACHE"]
fn retained_parent_matches_frozen_levels_and_releases_under_races() {
    if let Some(path)=std::env::var_os("AXIOM_PARENT_REUSE_GEO_CACHE") {
        assert!(crate::planetary::configure_geology_cache(path.into()));
    }
    let cfg=cfg(); HOT.with(|h| h.borrow_mut().clear());
    let slot=crate::planetary::Slot { world:OnceLock::new(),entry:Arc::new(geo::Entry::default()) };
    let published=crate::planetary::solve_in(&cfg,&slot);
    assert!(published.slope_tiles.publication.is_some());
    assert!(published.slope_tiles.persistence.is_none(),"run with disk relief disabled");
    drop(slot);
    let mut world=Arc::try_unwrap(published).unwrap_or_else(|_|panic!("unexpected World owner"));
    let (key,p)=probe(&world,&cfg);
    let mut quarter=cfg; quarter.voxel_scale=VoxelScalePreset::QuarterMeter;
    sequence(&world,key,p,&[(cfg,40.0),(cfg,8.0),(cfg,1.0),(cfg,5.0),(cfg,24.0)]);
    sequence(&world,key,p,&[(cfg,1.0),(cfg,8.0),(cfg,24.0)]);
    sequence(&world,key,p,&[(cfg,8.0),(quarter,1.0),(cfg,5.0)]);
    sequence(&world,key,p,&[(quarter,8.0),(cfg,1.0),(quarter,5.0)]);
    // Coarse may originate from a different cfg than either detail/fine query.
    sequence(&world,key,p,&[(quarter,40.0),(cfg,8.0),(cfg,1.0)]);
    state_checks(&mut world,&cfg,key);
    level_races(&world,&cfg,key,p);
    HOT.with(|h|h.borrow_mut().clear());
    eprintln!("[retained-parent-exact] seed={} full_fields=true concurrent=true",cfg.seed);
}
