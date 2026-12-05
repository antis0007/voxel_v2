//! Buried-history census (slice H1): event mix by kind, cover by landform,
//! and a cover map of the busiest region, for a Planet world.
//! `cargo run -p engine_worldgen --release --example burial_census -- [seed generator radius centre_x centre_z]`
use engine_core::VoxelScalePreset;
use engine_voxel::{WorldSampleConfig, WorldType};
use engine_worldgen::burial::{self, Kind, Record};
use glam::IVec2;
use std::{cell::RefCell, collections::HashMap, sync::Arc};

fn main() {
    let arg = |i: usize, d: u32| std::env::args().nth(i).and_then(|s| s.parse().ok()).unwrap_or(d);
    let (seed, generator, radius) = (arg(1, 2_738_958_700), arg(2, 731), arg(3, 3) as i32);
    let argf = |i: usize, d: f32| std::env::args().nth(i).and_then(|s| s.parse().ok()).unwrap_or(d);
    let centre = burial::region_of(argf(4, 4850.0), argf(5, 4350.0));
    let cfg = WorldSampleConfig { generator_version: generator, seed, world_type: WorldType::Planet, voxel_scale: VoxelScalePreset::OneMeter, planet: None };
    let cache: RefCell<HashMap<IVec2, Arc<Record>>> = RefCell::default();
    let records = |r: IVec2| -> Arc<Record> {
        if let Some(hit) = cache.borrow().get(&r) {
            return Arc::clone(hit);
        }
        let made = Arc::new(burial::record(&cfg, r));
        cache.borrow_mut().insert(r, Arc::clone(&made));
        made
    };
    let started = std::time::Instant::now();
    let mut kinds: HashMap<Kind, u32> = HashMap::new();
    let mut floods = 0u32;
    let mut busiest = (IVec2::ZERO, 0usize);
    let mut land_regions = 0;
    for rz in -radius..=radius {
        for rx in -radius..=radius {
            let r = centre + IVec2::new(rx, rz);
            let rec = records(r);
            if rec.events.is_empty() && rec.flood_events.is_empty() {
                continue;
            }
            land_regions += 1;
            for e in &rec.events {
                *kinds.entry(e.kind).or_default() += 1;
            }
            floods += rec.flood_events.len() as u32;
            if rec.events.len() > busiest.1 {
                busiest = (r, rec.events.len());
            }
        }
    }
    println!("seed {seed} gen {generator}: {land_regions} regions with events, record built in {:.1}s", started.elapsed().as_secs_f32());
    for k in Kind::ALL {
        let n = if k == Kind::Flood { floods } else { kinds.get(&k).copied().unwrap_or(0) };
        println!("  {:12} {n}", k.label());
    }

    // Cover by landform at a lattice of columns, since 1,000 and 12,000 years ago.
    let mut classes: HashMap<&str, Vec<(f32, f32)>> = HashMap::new();
    for rz in -radius..=radius {
        for rx in -radius..=radius {
            for j in 0..4 {
                for i in 0..4 {
                    let x = ((centre.x + rx) as f32 + (i as f32 + 0.5) / 4.0) * burial::REGION;
                    let z = ((centre.y + rz) as f32 + (j as f32 + 0.5) / 4.0) * burial::REGION;
                    let g = engine_worldgen::geo::ground(&cfg, x, z, 4.0);
                    if g.top_m < engine_voxel::WATER_LEVEL_METERS || g.water_m.is_some() {
                        continue;
                    }
                    let class = if g.slope > 0.5 {
                        "steep"
                    } else if g.slope < 0.1 && g.riparian.max(g.delta) > 0.2 {
                        "valley floor"
                    } else if g.slope < 0.1 {
                        "flat upland"
                    } else {
                        "hillside"
                    };
                    let a = burial::cover(&cfg, &records, x, z, 1_000).total_m();
                    let b = burial::cover(&cfg, &records, x, z, burial::SPAN_YEARS).total_m();
                    classes.entry(class).or_default().push((a, b));
                }
            }
        }
    }
    println!("cover by landform (metres): since 1,000 y / since 12,000 y");
    let mut names: Vec<_> = classes.keys().copied().collect();
    names.sort();
    for name in names {
        let v = &classes[name];
        let mean = |f: fn(&(f32, f32)) -> f32| v.iter().map(f).sum::<f32>() / v.len() as f32;
        let max = v.iter().map(|c| c.1).fold(f32::MIN, f32::max);
        let min = v.iter().map(|c| c.1).fold(f32::MAX, f32::min);
        println!("  {name:13} n={:4}  mean {:6.2} / {:6.2}   range {:6.2}..{:6.2}", v.len(), mean(|c| c.0), mean(|c| c.1), min, max);
    }

    // Holds and what lies over their storehouses (gate 737 and later).
    let mid = burial::REGION * (centre.as_vec2() + 0.5);
    let holds = engine_worldgen::civilization::settlements_near(&cfg, glam::Vec3::new(mid.x, 0.0, mid.y), burial::REGION * (radius as f32 + 0.5));
    println!("{} holds within the census area", holds.len());
    for h in holds.iter().take(12) {
        let Some(cache) = engine_worldgen::civilization::archive_position(&cfg, h.id) else { continue };
        let text = engine_worldgen::civilization::archive_text(&cfg, cache, engine_content::BlockId::SurveyCache).unwrap_or_default();
        let tail = text.find("The storehouse is older").map_or("(no burial record)", |i| &text[i..]);
        println!("  hold {} at ({:.0}, {:.0}) datum {:.1} m, cache voxel {cache}: {tail}", h.id, h.center.x, h.center.z, h.center.y);
    }

    // Cost of one record once the planet is solved (the census warmed it).
    let timed = std::time::Instant::now();
    for k in 0..9 {
        let _ = burial::record(&cfg, centre + IVec2::new(radius + 2 + k % 3, k / 3));
    }
    println!("record cost: {:.0} ms per region (9 fresh regions)", timed.elapsed().as_secs_f32() * 1000.0 / 9.0);

    // Map of the busiest region: one character per 16 m.
    let (r, n) = busiest;
    println!("cover since 12,000 y in region {r} ({n} events), 16 m per character");
    println!("  legend: ~ water  - eroded  . <0.2  : <1  o <3  O <8  # >=8 m");
    for j in 0..32 {
        let mut line = String::from("  ");
        for i in 0..32 {
            let x = (r.x as f32 + (i as f32 + 0.5) / 32.0) * burial::REGION;
            let z = (r.y as f32 + (j as f32 + 0.5) / 32.0) * burial::REGION;
            let g = engine_worldgen::geo::ground(&cfg, x, z, 16.0);
            let c = if g.top_m < engine_voxel::WATER_LEVEL_METERS || g.water_m.is_some() {
                '~'
            } else {
                let t = burial::cover(&cfg, &records, x, z, burial::SPAN_YEARS).total_m();
                match t {
                    t if t < 0.0 => '-',
                    t if t < 0.2 => '.',
                    t if t < 1.0 => ':',
                    t if t < 3.0 => 'o',
                    t if t < 8.0 => 'O',
                    _ => '#',
                }
            };
            line.push(c);
        }
        println!("{line}");
    }
}
