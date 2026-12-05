//! Column probe through one hold's storehouse (gate 737 review aid).
//! `cargo run -p engine_worldgen --example burial_probe -- seed generator x z`
use engine_core::VoxelScalePreset;
use engine_voxel::{WorldSampleConfig, WorldType};
use glam::IVec3;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let num = |i: usize, d: f32| a.get(i).and_then(|s| s.parse::<f32>().ok()).unwrap_or(d);
    let cfg = WorldSampleConfig { generator_version: num(2, 737.0) as u32, seed: num(1, 2_738_958_700.0) as u32, world_type: WorldType::Planet, voxel_scale: VoxelScalePreset::OneMeter, planet: None };
    let (x, z) = (num(3, 3460.0) as i32, num(4, 3840.0) as i32);
    println!("terrain_height {}  ground top {:.1}", engine_worldgen::terrain_height(&cfg, x, z), engine_worldgen::geo::ground(&cfg, x as f32 + 0.5, z as f32 + 0.5, 1.0).top_m);
    for dx in [-8, -5, 0, 3, 5] {
        let col: Vec<String> = (4..26).rev().map(|y| format!("{:?}", engine_worldgen::sample_block(&cfg, IVec3::new(x + dx, y, z)))).collect();
        println!("x{dx:+}: {}", col.join(" "));
    }
}
