//! Small, persistent bank dwellers. Never load terrain to create an animal.
use super::*;
use crate::{mesh::models::Model, world::chunk_coord_from_world_block};

pub(super) fn loaded(w:&World,p:Vec3)->bool {
    let s=w.voxel_scale.meters();
    [-2.0,2.0].into_iter().all(|x| [-2.0,2.0].into_iter().all(|z|
        [-2.0,3.0].into_iter().all(|y| w.chunks.contains_key(&chunk_coord_from_world_block(((p+Vec3::new(x,y,z))/s).floor().as_ivec3())))))
}

pub(super) fn spawn(a: &mut Adventure, world: &World, feet: Vec3, count: &mut usize) {
    if a.enemies.iter().filter(|e| e.kind == SALAMANDER).count() >= 4 { return; }
    let cfg = world.sample_config();
    let s = cfg.voxel_meters();
    let cx = (feet.x / 160.0).floor() as i32;
    let cz = (feet.z / 160.0).floor() as i32;
    for z in cz-1..=cz+1 { for x in cx-1..=cx+1 {
        let Some(home) = engine_worldgen::karst::garden(&cfg, x, z) else { continue; };
        if home.distance_squared(feet) > 48.0*48.0 { continue; }
        for slot in 2..4 {
            if *count >= ACTIVE_LIMIT || a.wildlife.residents.len() >= RECORD_LIMIT { return; }
            let key = (x,z,slot);
            if a.wildlife.residents.contains_key(&key) { continue; }
            let bank = home + Vec3::new(-4.0, 2.0, if slot == 2 { 5.0 } else { -5.0 });
            let top = (bank / s).floor().as_ivec3();
            for dy in 0..cfg.blocks_for_span(4.0) {
                let cell = top - IVec3::Y * dy;
                // Include the whole collision neighbourhood: World::get may read
                // disk for nonresident chunks, which must never stall a spawn.
                let loaded = [-2,2].into_iter().all(|dx| [-2,2].into_iter().all(|dz|
                    [0,2].into_iter().all(|dy| world.chunks.contains_key(&chunk_coord_from_world_block(cell+IVec3::new(dx,dy,dz))))));
                if !loaded { continue; }
                if !matches!(world.get(cell), BlockId::FungalSoil | BlockId::GroveMoss) { continue; }
                let p = (cell.as_vec3()+Vec3::new(0.5,1.0,0.5))*s + Vec3::Y*0.02;
                if !free(world,p,SALAMANDER) || !supported(world,p,0.2) { continue; }
                let r = Resident { kind:SALAMANDER, home:p, pos:p, health:super::super::enemy_health(SALAMANDER), yaw:slot as f32 };
                a.enemies.push(r.actor(key));
                a.wildlife.residents.insert(key,r);
                *count += 1;
                break;
            }
        }
    }}
}

pub(super) fn draw(e: &Enemy, m: &mut Model, time: f32, nether: bool) {
    let mark = m.mark();
    const HIDE: f32 = 70.0;
    let (pale, underside, gill, tip_gill) = if nether {
        ([0.42, 0.31, 0.23], [0.66, 0.43, 0.27], [0.81, 0.32, 0.13], [0.92, 0.48, 0.20])
    } else {
        ([0.60, 0.57, 0.68], [0.72, 0.66, 0.73], [0.62, 0.32, 0.38], [0.70, 0.40, 0.44])
    };
    let part = |m: &mut Model, at, size, color| {
        m.material_box(e.pos + at, size, Quat::IDENTITY, color, HIDE, 0.0);
    };
    part(m, Vec3::new(0.0, 0.16, 0.015), Vec3::new(0.27, 0.16, 0.61), pale);
    part(m, Vec3::new(0.0, 0.116, -0.015), Vec3::new(0.22, 0.10, 0.53), underside);
    let head = Vec3::new(0.0, 0.17, -0.34);
    let skull = Vec3::new(0.34, 0.15, 0.26);
    part(m, head, skull, pale);
    part(m, Vec3::new(0.0, 0.147, -0.465), Vec3::new(0.29, 0.11, 0.10), pale);
    super::super::fauna::eyes(m, e, head, skull, 0.037);
    for side in [-1.0, 1.0] {
        for z in [-0.18, 0.21] {
            let offset = if side * z < 0.0 { 0.0 } else { std::f32::consts::PI };
            let (stride, lift) = super::super::enemy_presentation::walk(e, 0.08, 0.03, offset, 1.0);
            let hip = e.pos + Vec3::new(side * 0.109, 0.133, z);
            let elbow = e.pos + Vec3::new(side * 0.191, 0.082 + lift * 0.5, z + stride * 0.4 + 0.025);
            let foot = Vec3::new(side * 0.224, 0.025 + lift, z + stride);
            m.material_beam(hip, elbow, 0.035, pale, HIDE);
            m.material_beam(elbow, e.pos + foot, 0.027, pale, HIDE);
            part(m, foot - Vec3::Z * 0.024, Vec3::new(0.067, 0.05, 0.097), underside);
        }
        for (z, rise, span) in [(-0.30, 0.105, 0.118), (-0.255, 0.052, 0.140), (-0.22, 0.008, 0.103)] {
            let root = e.pos + Vec3::new(side * 0.141, 0.19, z);
            let tip = root + Vec3::new(side * span, rise, 0.070);
            m.material_beam(root, tip, 0.016, gill, HIDE);
            let branch = root.lerp(tip, 0.57);
            m.material_beam(branch, branch + Vec3::new(side * 0.039, 0.047, 0.021),
                0.012, tip_gill, HIDE);
        }
    }
    let mut root = Vec3::new(0.0, 0.142, 0.268);
    for (i, (width, height, length)) in [(0.16, 0.13, 0.14), (0.112, 0.115, 0.14),
        (0.075, 0.086, 0.13), (0.041, 0.059, 0.12)].into_iter().enumerate() {
        let swing = (time * 2.6 - i as f32 * 0.65 + e.slot as f32).sin() * (0.14 + 0.18 * e.gait);
        let rotation = Quat::from_rotation_y(swing) * Quat::from_rotation_x(0.105);
        let delta = rotation * Vec3::Z * length;
        m.material_box(e.pos + root + delta * 0.5, Vec3::new(width, height, length + 0.026),
            rotation, pale, HIDE, 0.0);
        root += delta;
    }
    let up = if e.up.length_squared() > 0.5 { e.up.normalize() } else { Vec3::Y };
    m.rotate_since(mark, e.pos, Quat::from_rotation_arc(Vec3::Y, up) * Quat::from_rotation_y(e.yaw));
}
