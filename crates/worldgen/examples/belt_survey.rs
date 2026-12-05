//! Gate 736 review: steep land inside Planet collision belts, where tilted
//! strata show. args: seed generator center_x center_z half_m step_m
use engine_core::VoxelScalePreset;
use engine_worldgen::{WorldSampleConfig, WorldType, planetary};

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let cfg = WorldSampleConfig { planet: None, seed: a[0].parse()?, generator_version: a[1].parse()?,
        world_type: WorldType::Planet, voxel_scale: VoxelScalePreset::OneMeter };
    let (cx, cz, half, step): (f64, f64, f64, f64) = (a[2].parse()?, a[3].parse()?, a[4].parse()?, a[5].parse()?);
    let n = (2.0 * half / step) as i64;
    let mut hits = Vec::new();
    let mut most = (0.0f64, 0.0, 0.0);
    for j in 0..=n { for i in 0..=n {
        let (x, z) = (cx - half + i as f64 * step, cz - half + j as f64 * step);
        let Some(p) = planetary::review::lab::probe(&cfg, planetary::direction(&cfg, x, z)) else { continue };
        if p.collision > most.0 && p.solved_m > planetary::review::lab::SEA_M { most = (p.collision, x, z); }
        if p.collision < 0.35 || p.solved_m < planetary::review::lab::SEA_M + 60.0 { continue; }
        let g = planetary::ground(&cfg, x as f32, z as f32, 8.0);
        if g.water_m.is_some() || g.slope < 0.35 { continue; }
        hits.push(((x - cx).hypot(z - cz), x, z, g.top_m, g.slope, p.collision));
    }}
    hits.sort_by(|a, b| a.0.total_cmp(&b.0));
    println!("{} steep belt points; highest collision on land {:.2} at x={:.0} z={:.0}", hits.len(), most.0, most.1, most.2);
    // With a second generator argument, compare ground heights against it.
    let other = a.get(6).map(|v| WorldSampleConfig { generator_version: v.parse().unwrap_or(cfg.generator_version), ..cfg });
    for h in hits.iter().take(12) {
        print!("  x={:.0} z={:.0} top_m={:.0} slope={:.2} collision={:.2}", h.1, h.2, h.3, h.4, h.5);
        if let Some(o) = &other {
            for fp in [1.0f32, 100.0] {
                let (x, z) = (h.1 as f32, h.2 as f32);
                let d = planetary::ground(&cfg, x, z, fp).top_m - planetary::ground(o, x, z, fp).top_m;
                print!("  d@{fp}m={d:+.2}");
            }
        }
        println!();
    }
    Ok(())
}
