//! Export generated wood and authored plants for an offline geometry review.
//! Usage: vegetation_shape_review <output.json> [placement-cell-x placement-cell-z]
use engine_content::{BlockId as B, flora};
use engine_core::VoxelScalePreset;
use engine_worldgen::{self as world, WorldSampleConfig, WorldType};
use glam::{IVec3, Vec3};
use std::{fmt::Write, fs, time::Instant};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let out = args.get(1).expect("output JSON path");
    let cfg = WorldSampleConfig { seed: 424242, generator_version: engine_voxel::ROOTED_VEGETATION_GENERATOR,
        world_type: WorldType::Hills, voxel_scale: VoxelScalePreset::QuarterMeter, planet: None };
    let cell = if args.len() >= 4 {
        (args[2].parse::<i32>().unwrap(), args[3].parse::<i32>().unwrap())
    } else {
        (-220..=-210).flat_map(|x| (-26..=-16).map(move |z| (x, z)))
            .find(|&(x, z)| world::tree_visual(&cfg, x, z).is_some_and(|v| v.radius < 13.0 && v.height > 7.0))
            .expect("No review tree in the bounded search")
    };
    eprintln!("review tree cell=({}, {})", cell.0, cell.1);
    let tree = world::tree_profile_for_cell(&cfg, cell.0, cell.1).expect("tree");
    let visual = world::tree_visual_from_profile(&cfg, tree);
    let base = (visual.base / cfg.voxel_meters()).round().as_ivec3() - IVec3::Y;
    let start = Instant::now();
    let mut body = format!(r#"{{"generator":{},"cell":[{},{}],"base":[{},{},{}],"scale":{},"wood_format":["x","y","z","buried"],"wood":["#,
        cfg.generator_version, cell.0, cell.1, base.x, base.y, base.z, cfg.voxel_meters());
    let mut count = 0;
    for z in -28..=28 {
        for x in -28..=28 {
            let p = base + IVec3::new(x, 0, z);
            let column = world::sample_column(&cfg, p.x, p.z);
            for y in -24..=16 {
                let q = p + IVec3::Y * y;
                if world::tree_block(&cfg, tree, q) != B::Log { continue; }
                if world::sample_block_in_column(&cfg, q, column) != B::Log { continue; }
                let buried = q.y <= column.height;
                if count > 0 { body.push(','); }
                write!(body, "[{x},{y},{z},{}]", u8::from(buried)).unwrap();
                count += 1;
            }
        }
    }
    body.push_str(r#"],"terrain":["#);
    let mut first = true;
    for z in -28..=28 {
        for x in -28..=28 {
            let c = world::sample_column(&cfg, base.x + x, base.z + z);
            if !first { body.push(','); }
            first = false;
            write!(body, "[{x},{},{z}]", c.height - base.y).unwrap();
        }
    }
    body.push_str(r#"],"plants":["#);
    for (index, block) in [B::Sapling, B::BerryBush, B::Lavender].into_iter().enumerate() {
        if index > 0 { body.push(','); }
        write!(body, r#"{{"name":"{block:?}","parts":["#).unwrap();
        let p = IVec3::new(7, 4, 19);
        let parts = flora::parts_in_world(block, p, |q| if q.y < p.y { B::Dirt } else { B::Air }).unwrap();
        for (j, part) in parts.iter().enumerate() {
            if j > 0 { body.push(','); }
            let color = part.color.unwrap_or([0.28, 0.48, 0.18]);
            let points: Vec<Vec3> = part.leaf.map(|points| points.to_vec()).unwrap_or_else(|| vec![part.lo, part.hi]);
            write!(body, r#"{{"color":[{},{},{}],"points":["#, color[0], color[1], color[2]).unwrap();
            for (k, p) in points.into_iter().enumerate() {
                if k > 0 { body.push(','); }
                write!(body, "[{},{},{}]", p.x, p.y, p.z).unwrap();
            }
            body.push_str("]}");
        }
        body.push_str("]}");
    }
    write!(body, r#"],"wood_cells":{count},"export_seconds":{}}}"#, start.elapsed().as_secs_f64()).unwrap();
    fs::write(out, body).expect("write review");
    println!("cell=({}, {}) wood_cells={} export_seconds={:.2} output={out}", cell.0, cell.1, count, start.elapsed().as_secs_f64());
}
