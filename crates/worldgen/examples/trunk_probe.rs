//! Trunk probe: counts placed trees with no wood in the lowest metre near
//! their anchor, per form and voxel scale, and times the full-tree sampling.
//! `cargo run --release -p engine_worldgen --example trunk_probe -- [version] [span]`
use engine_content::BlockId;
use engine_core::VoxelScalePreset;
use engine_worldgen::{sample_block, tree_block, tree_probe_info, tree_profile_for_cell, WorldSampleConfig, WorldType};
use glam::IVec3;
use std::collections::BTreeMap;
use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let version = args.next().and_then(|a| a.parse().ok()).unwrap_or(engine_worldgen::CURRENT_GENERATOR_VERSION);
    let span: i32 = args.next().and_then(|a| a.parse().ok()).unwrap_or(12);
    let seed: u32 = args.next().and_then(|a| a.parse().ok()).unwrap_or(2_738_958_700);
    let mut total = 0;
    for scale in scales(std::env::var("PROBE_SCALES").ok()) {
        let cfg = WorldSampleConfig { planet: None, generator_version: version, seed, world_type: WorldType::Hills, voxel_scale: scale };
        let v = cfg.voxel_meters();
        let mut forms: BTreeMap<String, (u32, u32, Vec<String>)> = BTreeMap::new();
        let mut trees = Vec::new();
        let (mut low_sum, mut low_n, mut low_under) = (0.0f32, 0u32, 0u32);
        let mut world_lost: BTreeMap<String, u32> = BTreeMap::new();
        for cz in -span..span {
            for cx in -span..span {
                if let Some(t) = tree_profile_for_cell(&cfg, cx, cz) { trees.push((cx, cz, t)); }
            }
        }
        let n = (1.2 / v).ceil() as i32;
        let h = (1.0 / v).ceil() as i32;
        for &(cx, cz, t) in &trees {
            let (a, trunk_h, bs, _, _, form) = tree_probe_info(&t);
            let mut wood = false;
            'scan: for y in 1..=h {
                for z in -n..=n {
                    for x in -n..=n {
                        let p = IVec3::new(a.x + x, a.y + y, a.z + z);
                        if tree_block(&cfg, t, p) == BlockId::Log { wood = true; break 'scan; }
                    }
                }
            }
            // Lowest leaf within 1.5 m of the axis, metres above ground.
            let r = (1.5 / v).ceil() as i32;
            let mut low = None;
            'leaf: for y in 1..trunk_h.max(1) * 2 {
                for z in -r..=r {
                    for x in -r..=r {
                        let b = tree_block(&cfg, t, IVec3::new(a.x + x, a.y + y, a.z + z));
                        if matches!(b, BlockId::Leaves | BlockId::PineLeaves | BlockId::PalmLeaves) { low = Some(y as f32 * v); break 'leaf; }
                    }
                }
            }
            // In the composed world: does the tree's own axis Log survive?
            let mut lost: Option<BlockId> = None;
            for y in 1..=(2.0 / v).ceil() as i32 {
                let p = IVec3::new(a.x, a.y + y, a.z);
                if tree_block(&cfg, t, p) == BlockId::Log {
                    let world = sample_block(&cfg, p);
                    if world != BlockId::Log { lost = Some(world); }
                }
            }
            if let Some(b) = lost {
                *world_lost.entry(format!("{form} -> {b:?}")).or_insert(0u32) += 1;
                if v == 1.0 { println!("    lost ({cx},{cz}) at {a} ground={:?} y+1={:?}", sample_block(&cfg, a), sample_block(&cfg, a + IVec3::Y)); }
            }
            if let Some(l) = low { low_sum += l; low_n += 1; if l < 1.5 { low_under += 1; } }
            let e = forms.entry(form).or_default();
            e.0 += 1;
            if !wood {
                e.1 += 1;
                if e.2.len() < 3 {
                    e.2.push(format!("({cx},{cz}) trunk {:.1}m bs {:.1}m leaf@{:?}", trunk_h as f32 * v, bs as f32 * v, low));
                }
            }
        }
        // Timing: sample each tree's whole bounding box once.
        let start = Instant::now();
        let mut cells = 0u64;
        for &(_, _, t) in &trees {
            let (a, th, _, cr, ch, _) = tree_probe_info(&t);
            let rr = cr * 2 + 2;
            for y in 1..=(th + ch) * 2 {
                for z in -rr..=rr {
                    for x in -rr..=rr {
                        std::hint::black_box(tree_block(&cfg, t, IVec3::new(a.x + x, a.y + y, a.z + z)));
                        cells += 1;
                    }
                }
            }
        }
        let ns = start.elapsed().as_nanos() as f64 / cells.max(1) as f64;
        println!("v{version} {scale:?}: {} trees, {cells} samples, {ns:.1} ns/sample", trees.len());
        for (form, (n, missing, ex)) in &forms {
            println!("  {form:<14} {missing:>3}/{n:<4} trunkless {ex:?}");
            total += missing;
        }
        println!("  lowest leaf within 1.5 m of axis: mean {:.2} m, {low_under}/{low_n} below 1.5 m", low_sum / low_n.max(1) as f32);
        println!("  world axis-log lost: {world_lost:?}");
    }
    println!("total trunkless: {total}");
    let _ = &mut total;
}

fn scales(only: Option<String>) -> Vec<VoxelScalePreset> {
    let all = [VoxelScalePreset::OneMeter, VoxelScalePreset::HalfMeter, VoxelScalePreset::QuarterMeter];
    match only.as_deref() { Some("1") => vec![all[0]], Some("12") => all[..2].to_vec(), _ => all.to_vec() }
}
