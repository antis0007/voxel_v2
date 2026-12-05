//! Gate 731 review: where the sandhill fields and hoodoo slopes of a Hills world lie.
//! args: seed half_m step_m
use engine_core::VoxelScalePreset;
use engine_worldgen::{WorldSampleConfig, WorldType, geo};

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let cfg = WorldSampleConfig { planet: None, seed: a[0].parse()?, generator_version: engine_voxel::STRUCTURAL_RELIEF_GENERATOR,
        world_type: WorldType::Hills, voxel_scale: VoxelScalePreset::OneMeter };
    let (half, step): (f32, f32) = (a[1].parse()?, a[2].parse()?);
    let n = (2.0 * half / step) as i32;
    let (mut sand, mut dry) = (Vec::new(), Vec::new());
    for j in 0..n { for i in 0..n {
        let (x, z) = (-half + i as f32 * step, -half + j as f32 * step);
        let (d, s) = geo::drylands::survey(&cfg, x, z);
        if d < 0.5 && s < 0.5 { continue; }
        let g = geo::ground(&cfg, x, z, 4.0);
        if g.water_m.is_some() || g.top_m < 14.0 { continue; }
        if s >= 0.5 && g.slope < 0.2 { sand.push((x.hypot(z), x, z, g.top_m, g.slope, s)); }
        if d >= 0.5 && (0.16..0.5).contains(&g.slope) { dry.push((x.hypot(z), x, z, g.top_m, g.slope, d)); }
    }}
    for (name, list) in [("sandhill", &mut sand), ("hoodoo slope", &mut dry)] {
        list.sort_by(|a, b| a.0.total_cmp(&b.0));
        println!("{name}: {} points", list.len());
        for p in list.iter().take(8) {
            println!("  x={:.0} z={:.0} top_m={:.1} slope={:.2} strength={:.2}", p.1, p.2, p.3, p.4, p.5);
        }
    }
    Ok(())
}
