//! Conifer wood probe: wood and needle voxel counts in the upper 40% and lower
//! 60% of conifers, plus wood not face-connected to the stem base, for
//! generator 702 against 716 (slender conifers).
//! `cargo run -p engine_worldgen --example conifer_wood_probe -- [span]`
use engine_content::BlockId;
use engine_core::VoxelScalePreset;
use engine_worldgen::{tree_block, tree_probe_info, tree_profile_for_cell, WorldSampleConfig, WorldType};
use glam::IVec3;
use std::collections::{HashSet, VecDeque};

fn main() {
    let span: i32 = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(10);
    for scale in [VoxelScalePreset::OneMeter, VoxelScalePreset::HalfMeter, VoxelScalePreset::QuarterMeter] {
        for version in [engine_voxel::ROAD_WEB_GENERATOR, engine_voxel::SLENDER_CONIFERS_GENERATOR] {
            let cfg = WorldSampleConfig { planet: None, generator_version: version, seed: 2_738_958_700,
                world_type: WorldType::Hills, voxel_scale: scale };
            let v = cfg.voxel_meters();
            // (trees, upper wood, upper needles, lower wood, lower needles, floating wood)
            let mut rows = [(0u32, 0u64, 0u64, 0u64, 0u64, 0u64); 2];
            'cells: for cz in -span..span {
                for cx in -span..span {
                    let Some(t) = tree_profile_for_cell(&cfg, cx, cz) else { continue };
                    let (a, trunk_h, ..) = tree_probe_info(&t);
                    let tall = usize::from(trunk_h as f32 * v >= 22.0);
                    if rows[tall].0 >= 12 { if rows[1 - tall].0 >= 12 { break 'cells; } continue; }
                    let n = (9.0 / v).ceil() as i32;
                    let top = trunk_h + (3.0 / v).ceil() as i32;
                    let split = (trunk_h as f32 * 0.6) as i32;
                    let (mut wood, mut counts, mut needles) = (HashSet::new(), [0u64; 4], false);
                    for y in 1..=top {
                        for z in -n..=n {
                            for x in -n..=n {
                                let p = IVec3::new(x, y, z);
                                let upper = usize::from(y > split);
                                match tree_block(&cfg, t, a + p) {
                                    BlockId::Log => { wood.insert(p); counts[upper * 2] += 1; }
                                    BlockId::PineLeaves => { needles = true; counts[upper * 2 + 1] += 1; }
                                    _ => {}
                                }
                            }
                        }
                    }
                    if !needles { continue; }
                    let mut reached: HashSet<IVec3> = wood.iter().filter(|p| p.y == 1).copied().collect();
                    let mut queue: VecDeque<IVec3> = reached.iter().copied().collect();
                    while let Some(p) = queue.pop_front() {
                        for d in [IVec3::X, -IVec3::X, IVec3::Y, -IVec3::Y, IVec3::Z, -IVec3::Z] {
                            if wood.contains(&(p + d)) && reached.insert(p + d) { queue.push_back(p + d); }
                        }
                    }
                    let r = &mut rows[tall];
                    r.0 += 1; r.1 += counts[2]; r.2 += counts[3]; r.3 += counts[0]; r.4 += counts[1];
                    r.5 += (wood.len() - reached.len()) as u64;
                }
            }
            for (label, r) in ["short", "tall "].iter().zip(rows) {
                if r.0 == 0 { continue; }
                println!("{v:.2} m gen {version} {label} trees {:2}: upper wood {:6} needles {:7} ({:4.1}% wood) | lower wood {:6} needles {:7} ({:4.1}% wood) | floating wood {}",
                    r.0, r.1, r.2, 100.0 * r.1 as f32 / (r.1 + r.2).max(1) as f32,
                    r.3, r.4, 100.0 * r.3 as f32 / (r.3 + r.4).max(1) as f32, r.5);
            }
        }
    }
}
