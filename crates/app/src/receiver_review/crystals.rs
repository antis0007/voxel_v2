//! Disposable material review: real generated hedron, controlled backdrop,
//! moving views/light, production harvest and the ordinary publication path.
use crate::{
    player::Player,
    world::{self, BlockId as B, DayNightCycle, World},
};
use glam::{IVec3, Vec3};
use std::collections::HashSet;

fn site(w: &World) -> Option<engine_worldgen::hedrons::Hedron> {
    let cfg = w.sample_config();
    let mut sites: Vec<_> = (-3..=3)
        .flat_map(|z| (-3..=3).filter_map(move |x| engine_worldgen::hedrons::site(&cfg, x, z)))
        .collect();
    sites.sort_by_key(|h| i64::from(h.base.x).pow(2) + i64::from(h.base.z).pow(2));
    sites.first().copied()
}
fn pose(w: &World, p: &mut Player, offset: Vec3, ice: bool) {
    let vm = w.voxel_scale.meters();
    let Some(h) = site(w) else { return };
    let target = h.centre(vm) + if ice { Vec3::new(3.0, -0.35, 0.0) } else { Vec3::ZERO };
    look_at(w, p, target, offset);
}

fn look_at(w: &World, p: &mut Player, target: Vec3, offset: Vec3) {
    let vm = w.voxel_scale.meters();
    let eye = target + offset;
    p.gravity_frame = glam::Quat::IDENTITY;
    p.pos = eye / vm - Vec3::Y * world::player_eye_height_blocks(w.voxel_scale, p.scale);
    p.precise_pos = p.pos.as_dvec3();
    p.vel = Vec3::ZERO;
    p.flying = true;
    let direction = (target - eye).normalize();
    p.yaw = direction.x.atan2(-direction.z);
    p.pitch = direction.y.asin();
}

fn ore_target(h: engine_worldgen::hedrons::Hedron, vm: f32) -> IVec3 {
    IVec3::new(h.base.x, h.ground, h.base.z)
        + (Vec3::new(-3.5, 1.65, 0.0) / vm).round().as_ivec3()
}

fn stage_ore(w: &mut World, target: IVec3) -> Vec<(IVec3, B)> {
    let vm = w.voxel_scale.meters();
    let half = (1.35 / vm).ceil() as i32;
    let front = (3.5 / vm).ceil() as i32;
    let seam = (0.54 / vm).ceil() as i32;
    let mut edits = Vec::new();
    for y in -half..=half {
        for x in -half..=half {
            for z in -2..=front {
                let lining = y.abs() == half || x.abs() == half || z <= 0;
                let vein = z == 0 && x.abs() <= seam && y.abs() <= seam
                    && (x.abs() + y.abs()) as f32 <= seam as f32 * 1.5;
                let material = if vein { B::Crystal } else if lining { B::Stone } else { B::Air };
                edits.push((target + IVec3::new(x, y, z), material));
            }
        }
    }
    edits.push((target + IVec3::new(-half + 1, -half + 1, (0.8 / vm).ceil() as i32), B::Torch));
    w.set_many(&edits);
    edits
}
pub fn install(w: &mut World, p: &mut Player, day: &mut DayNightCycle) -> Vec<IVec3> {
    let Some(h) = site(w) else {
        println!("[crystal-review] no mana site; staging skipped");
        return Vec::new();
    };
    let vm = w.voxel_scale.meters();
    let b = h.block;
    let extent = (6.0 / vm) as i32;
    let height = (5.0 / vm) as i32;
    let mut cells = Vec::new();
    for z in -extent..=extent {
        for y in -1..=height {
            for x in -extent..=extent {
                let cell = IVec3::new(h.base.x + x, h.ground + y, h.base.z + z);
                let mut block = if y <= 0 { B::StoneBricks } else { B::Air };
                if y > 0 && z == -(3.25 / vm) as i32 && y < (3.8 / vm) as i32 {
                    block = if (x / (0.75 / vm) as i32).rem_euclid(3) == 0 {
                        B::CopperBlock
                    } else {
                        B::Planks
                    };
                }
                if let Some(material) = h.material(cell, vm) {
                    block = material;
                }
                let centre = h.centre(vm) + Vec3::new(3.0, -0.35, 0.0);
                let q = (cell.as_vec3() + Vec3::splat(0.5)) * vm - centre;
                if q.x.abs() < 0.85 && q.z.abs() < 0.65 && q.y.abs() < 1.1 {
                    block = B::Ice;
                }
                cells.push((cell, block));
            }
        }
    }
    for foot in h.pylons() {
        for y in 1..=engine_content::mana_sources::TABLE.pylon_height {
            cells.push((
                foot + IVec3::Y * y,
                engine_content::mana_sources::TABLE.essences[h.row].pylon,
            ));
        }
    }
    for x in [-4, 4] {
        cells.push((h.base + IVec3::new(x * b, -2 * b + 1, 7 * b), B::Torch));
    }
    w.set_many(&cells);
    w.adventure.creative = true;
    day.set_time_of_day(0.42);
    day.set_day_length_seconds(86400.0);
    pose(w, p, Vec3::new(2.5, 0.35, 4.2), false);
    println!(
        "[crystal-review] staged base={:?} scale={} edited={} captured={}",
        h.base,
        vm,
        cells.len(),
        world::adventure::hedrons::report(w, h.centre(vm), 8.0)
            .first()
            .is_some_and(|r| r.captured)
    );
    cells.into_iter().map(|c| c.0).collect()
}
pub fn command(
    name: &str,
    w: &mut World,
    p: &mut Player,
    day: &mut DayNightCycle,
    dirty: &mut HashSet<IVec3>,
    chunks: &mut HashSet<IVec3>,
) {
    let Some(h) = site(w) else {
        println!("[crystal-review] command={name} skipped: no mana site");
        return;
    };
    let vm = w.voxel_scale.meters();
    println!("[crystal-review] command={name}");
    match name {
        "crystal-stage" => {
            for cell in install(w, p, day) {
                dirty.insert(cell);
                world::mark_chunk_and_neighbors_dirty(chunks, cell);
            }
        }
        "crystal-indirect-off" => crate::render::set_indirect_lighting_enabled(false),
        "crystal-indirect-on" => crate::render::set_indirect_lighting_enabled(true),
        "crystal-day" => day.set_time_of_day(0.42),
        "crystal-close" => pose(w, p, Vec3::new(-1.5, 0.3, 2.0), false),
        "crystal-front" => pose(w, p, Vec3::new(0.45, 0.15, 3.3), false),
        "crystal-left" => pose(w, p, Vec3::new(-3.0, 0.45, 3.1), false),
        "crystal-right" => pose(w, p, Vec3::new(3.0, 0.45, 3.1), false),
        "crystal-ice" => pose(w, p, Vec3::new(1.5, 0.45, 2.8), true),
        "crystal-night" => {
            day.set_time_of_day(0.0);
            pose(w, p, Vec3::new(0.45, 0.15, 3.3), false);
        }
        "crystal-ore-stage" | "crystal-ore-angle" => {
            let target = ore_target(h, vm);
            if name == "crystal-ore-stage" {
                for (cell, _) in stage_ore(w, target) {
                    dirty.insert(cell);
                    world::mark_chunk_and_neighbors_dirty(chunks, cell);
                }
            }
            day.set_time_of_day(0.0);
            let offset = if name == "crystal-ore-stage" {
                Vec3::new(0.28, 0.08, 1.65)
            } else {
                Vec3::new(0.92, 0.24, 1.12)
            };
            look_at(w, p, (target.as_vec3() + Vec3::splat(0.5)) * vm, offset);
        }
        "crystal-ore-mine" => {
            let target = ore_target(h, vm);
            let harvested = w.get(target) == B::Crystal
                && world::mining::harvest(w, target, None, dirty, chunks, None, Vec3::NEG_Z);
            println!("[crystal-review] ore={target:?} harvested={harvested} after={:?}", w.get(target));
        }
        "crystal-cut" => {
            let core = h.core(vm);
            let mut count = 0;
            for z in -(1.6 / vm) as i32..=(1.6 / vm) as i32 {
                for x in -1..=1 {
                    for y in -1..=1 {
                        let cell = core + IVec3::new(x, y, z);
                        if w.get(cell) == B::Crystal
                            && world::mining::harvest(w, cell, None, dirty, chunks, None, Vec3::NEG_Z)
                        {
                            count += 1;
                        }
                    }
                }
            }
            println!(
                "[crystal-review] harvested={count} core={:?} captured={}",
                w.get(core),
                world::adventure::hedrons::report(w, h.centre(vm), 8.0)
                    .first()
                    .is_some_and(|r| r.captured)
            );
        }
        "crystal-status" => {
            let core = h.core(vm);
            let extent = (engine_worldgen::hedrons::Hedron::radius(vm) / vm).ceil() as i32 + 2;
            let mut occupied = 0;
            let mut signature = 0xcbf29ce484222325_u64;
            for z in -extent..=extent { for y in -extent..=extent { for x in -extent..=extent {
                let present = w.get(core + IVec3::new(x, y, z)) == B::Crystal;
                occupied += u32::from(present);
                signature = (signature ^ u64::from(present)).wrapping_mul(0x100000001b3);
            }}}
            println!("[crystal-review] core={:?} occupied={occupied} signature={signature:016x} captured={} prompt={:?}",
                w.get(core),
                world::adventure::hedrons::report(w, h.centre(vm), 8.0).first().is_some_and(|r| r.captured),
                world::adventure::hedrons::prompt(w, p).map(|q| (q.title, q.action)));
        }
        _ => {}
    }
}
