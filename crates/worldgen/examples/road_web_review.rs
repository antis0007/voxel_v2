//! Settlement roads before and after the road web gate, as one SVG per generator.
//! Usage: road_web_review <output directory> [seed] [radius_m]
use std::{fmt::Write, fs, path::Path, time::Instant};

use engine_core::VoxelScalePreset;
use engine_voxel::{WorldSampleConfig, WorldType};
use engine_worldgen::civilization;
use glam::Vec3;

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let output = args.next().ok_or_else(|| anyhow::anyhow!("usage: road_web_review <output directory> [seed] [radius_m]"))?;
    let seed: u32 = args.next().map_or(Ok(2_738_958_700), |v| v.parse())?;
    let radius: f32 = args.next().map_or(Ok(2400.0), |v| v.parse())?;
    fs::create_dir_all(&output)?;
    for version in [engine_voxel::FULL_CROWNS_GENERATOR, engine_voxel::ROAD_WEB_GENERATOR] {
        let cfg = WorldSampleConfig {
            world_type: WorldType::Planet, generator_version: version, seed,
            voxel_scale: VoxelScalePreset::OneMeter, planet: None,
        };
        let at = engine_worldgen::planetary::spawn_point(&cfg);
        let centre = Vec3::new(at.x as f32, 0.0, at.z as f32);
        let started = Instant::now();
        let sites = civilization::settlements_near(&cfg, centre, radius);
        let roads = civilization::roads_near(&cfg, centre, radius);
        let length: f32 = roads.iter().flat_map(|road| road.windows(2)).map(|edge| edge[0].distance(edge[1])).sum();
        // Count the holds no road touches: the isolated ones the web is meant to reach.
        let touched = |p: glam::Vec2| roads.iter().any(|road| {
            road.first().is_some_and(|q| q.distance(p) < 2.0) || road.last().is_some_and(|q| q.distance(p) < 2.0)
        });
        let lonely = sites.iter().filter(|site| !touched(glam::Vec2::new(site.center.x, site.center.z))).count();
        println!("generator={version} sites={} roads={} road_m={length:.0} unreached={lonely} elapsed_s={:.2}",
            sites.len(), roads.len(), started.elapsed().as_secs_f64());
        let scale = 512.0 / (radius * 2.0);
        let project = |x: f32, z: f32| ((x - centre.x + radius) * scale, (z - centre.z + radius) * scale);
        let mut svg = String::from("<svg xmlns='http://www.w3.org/2000/svg' width='1024' height='1024' viewBox='0 0 512 512'><rect width='512' height='512' fill='#172124'/>");
        for road in &roads {
            let points: Vec<String> = road.iter().map(|p| { let (x, y) = project(p.x, p.y); format!("{x:.1},{y:.1}") }).collect();
            write!(svg, "<polyline points='{}' fill='none' stroke='#c9b48a' stroke-width='1.2'/>", points.join(" "))?;
        }
        for site in &sites {
            let (x, y) = project(site.center.x, site.center.z);
            let fill = if site.history.households > 0 { "#8fd18a" } else { "#6b7478" };
            write!(svg, "<circle cx='{x:.1}' cy='{y:.1}' r='3' fill='{fill}'/>")?;
        }
        svg.push_str("</svg>");
        fs::write(Path::new(&output).join(format!("roads-{version}.svg")), svg)?;
    }
    Ok(())
}
