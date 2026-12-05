//! Wall-gap scan of planned dungeon complexes. For each complex it samples
//! every voxel in the bounding box and reports:
//! - slits: open voxels pinched one voxel wide between solid walls (x or z),
//!   two or more voxels tall, outside every room and passage box;
//! - leaks: open voxels outside rooms and passages whose 6-neighbour falls
//!   outside the complex (terrain fills it, so a cave there shows through).
//! `cargo run -p engine_worldgen --release --example dungeon_gaps -- [seeds version quarters]`
//! `quarters` is 4 for 1 m voxels, 2 for 0.5 m, 1 for 0.25 m.
use engine_core::VoxelScalePreset;
use engine_voxel::{WorldSampleConfig, WorldType};
use engine_worldgen::dungeon::v2;
use glam::{IVec3, Vec3};
use std::collections::HashMap;

fn main() {
    let arg = |i: usize, d: u32| std::env::args().nth(i).and_then(|s| s.parse().ok()).unwrap_or(d);
    let (seeds, version, quarters) = (arg(1, 20), arg(2, engine_voxel::CURRENT_GENERATOR_VERSION), arg(3, 4));
    let scale = match quarters {
        4 => VoxelScalePreset::OneMeter,
        2 => VoxelScalePreset::HalfMeter,
        _ => VoxelScalePreset::QuarterMeter,
    };
    let (mut slits, mut leaks) = (0usize, 0usize);
    let mut by_where: HashMap<String, usize> = HashMap::new();
    for s in 0..seeds {
        let seed = s.wrapping_mul(0x9e37_79b9) ^ 0x5bd1_e995;
        let cfg = WorldSampleConfig { generator_version: version, seed, world_type: WorldType::Hills, voxel_scale: scale, planet: None };
        let v = cfg.voxel_meters();
        let c = v2::generate(seed, 0.0, 0.0, 120.0, version);
        let height = (c.ground / v) as i32;
        let lo = (c.min / v).floor().as_ivec3();
        let hi = (c.max / v).ceil().as_ivec3();
        let cache: std::cell::RefCell<HashMap<IVec3, Option<engine_content::BlockId>>> = Default::default();
        let at = |p: IVec3| *cache.borrow_mut().entry(p).or_insert_with(|| c.sample(&cfg, (p.as_vec3() + Vec3::splat(0.5)) * v, height));
        let open = |b: Option<engine_content::BlockId>| b.is_some_and(|b| !b.is_solid());
        let solid = |b: Option<engine_content::BlockId>| b.is_none_or(|b| b.is_solid());
        // Intended space: room boxes (with sub-floor and vault) and passage boxes.
        let (sx, sz, top) = c.shaft;
        let entry_floor = c.rooms[c.entry].floor;
        let intended = |m: Vec3| {
            ((m.x - sx).abs() <= 2.6 && (m.z - sz).abs() <= 2.6 && m.y >= entry_floor - 1.0 && m.y < top + 1.0)
                || c.rooms.iter().any(|r| m.x >= r.x0 && m.x < r.x1 && m.z >= r.z0 && m.z < r.z1 && m.y >= r.floor - r.sub() - 1.0 && m.y < r.floor + r.top())
                || c.corrs.iter().any(|k| {
                    m.x >= k.x0 && m.x < k.x1 && m.z >= k.z0 && m.z < k.z1 && {
                        let f = k.floor_at(m.x, m.z);
                        m.y >= f - 1.0 && m.y < f + k.h + 1.0
                    }
                })
        };
        let label = |m: Vec3| -> String {
            let room = c.rooms.iter().filter(|r| m.x >= r.x0 - 3.0 && m.x < r.x1 + 3.0 && m.z >= r.z0 - 3.0 && m.z < r.z1 + 3.0 && m.y >= r.floor - r.sub() - 3.0 && m.y < r.floor + r.top() + 3.0).map(|r| format!("{:?}/{:?}/{:?}", r.kind, r.outline, r.damage)).next();
            room.unwrap_or_else(|| "passage".to_owned())
        };
        let mut found = 0;
        for y in lo.y..=hi.y {
            if (y as f32 + 0.5) * v > c.ground - 2.0 {
                continue;
            }
            for z in lo.z..=hi.z {
                for x in lo.x..=hi.x {
                    let p = IVec3::new(x, y, z);
                    if !open(at(p)) {
                        continue;
                    }
                    let m = (p.as_vec3() + Vec3::splat(0.5)) * v;
                    if intended(m) {
                        continue;
                    }
                    let pinched = |d: IVec3| solid(at(p + d)) && solid(at(p - d));
                    let tall = open(at(p + IVec3::Y)) || open(at(p - IVec3::Y));
                    let kind = if (pinched(IVec3::X) || pinched(IVec3::Z)) && tall {
                        slits += 1;
                        "slit"
                    } else if let Some(d) = [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z, IVec3::Y, IVec3::NEG_Y].into_iter().find(|&d| at(p + d).is_none()) {
                        leaks += 1;
                        if found < 4 {
                            println!("  leak opens toward {d}");
                        }
                        "leak"
                    } else {
                        continue;
                    };
                    let key = format!("{kind} {}", label(m));
                    *by_where.entry(key.clone()).or_default() += 1;
                    if found < 4 {
                        println!("seed {s} {key} at m=({:.2},{:.2},{:.2}) block {:?}", m.x, m.y, m.z, at(p));
                        found += 1;
                    }
                }
            }
        }
    }
    println!("gen {version} quarters {quarters} seeds {seeds}: slits {slits} leaks {leaks}");
    let mut rows: Vec<_> = by_where.into_iter().collect();
    rows.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    for (k, n) in rows.iter().take(30) {
        println!("{n:7} {k}");
    }
}
