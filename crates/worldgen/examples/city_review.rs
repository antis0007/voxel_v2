//! Lists walled towns near the origin and renders a shaded top-down PNG of the first one.
//! usage: city_review <output.png> [seed] [hills|ridged]
use engine_core::VoxelScalePreset;
use engine_voxel::{WorldSampleConfig, WorldType};
use engine_content::BlockId;
use engine_worldgen::{civilization::city, sample_block};
use glam::{IVec3, Vec3};
use std::time::Instant;

fn png(path: &str, w: u32, h: u32, rgb: &[u8]) -> std::io::Result<()> {
    fn crc(data: &[u8]) -> u32 {
        let mut c = !0u32;
        for &b in data {
            c ^= u32::from(b);
            for _ in 0..8 { c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 }; }
        }
        !c
    }
    let mut raw = Vec::new();
    for row in rgb.chunks(w as usize * 3) { raw.push(0); raw.extend_from_slice(row); }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw { a = (a + u32::from(x)) % 65521; b = (b + a) % 65521; }
    let mut z = vec![0x78, 0x01];
    let mut chunks = raw.chunks(65535).peekable();
    while let Some(c) = chunks.next() {
        z.push(u8::from(chunks.peek().is_none()));
        z.extend_from_slice(&(c.len() as u16).to_le_bytes());
        z.extend_from_slice(&(!(c.len() as u16)).to_le_bytes());
        z.extend_from_slice(c);
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut out = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10];
    let mut put = |kind: &[u8; 4], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend_from_slice(data);
        out.extend_from_slice(&body);
        out.extend_from_slice(&crc(&body).to_be_bytes());
    };
    let mut head = Vec::new();
    head.extend_from_slice(&w.to_be_bytes());
    head.extend_from_slice(&h.to_be_bytes());
    head.extend_from_slice(&[8, 2, 0, 0, 0]);
    put(b"IHDR", &head);
    put(b"IDAT", &z);
    put(b"IEND", &[]);
    std::fs::write(path, out)
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let output = args.next().ok_or_else(|| anyhow::anyhow!("usage: city_review <output.png> [seed] [hills|ridged]"))?;
    let seed: u32 = args.next().map_or(Ok(424242), |s| s.parse())?;
    let kind = if args.next().as_deref() == Some("ridged") { WorldType::Ridged } else { WorldType::Hills };
    let cfg = WorldSampleConfig {
        world_type: kind, generator_version: engine_voxel::CITY_DISTRICTS_GENERATOR, seed,
        voxel_scale: VoxelScalePreset::OneMeter, planet: None,
    };
    let start = Instant::now();
    let found = city::near(&cfg, Vec3::ZERO, 8000.0);
    println!("{} cities within 8 km in {:.2?}", found.len(), start.elapsed());
    for c in &found {
        println!("{:?} at ({:.0}, {:.0}) datum {:.1} half {:.0} lots {}", c.tier, c.center.x, c.center.y, c.datum, c.half, c.lots());
    }
    let Some(city) = found.iter().max_by_key(|c| c.lots()) else { return Ok(()) };
    // CITY_ZOOM="x,z,size" (city-local metres) renders that window at CITY_SCALE (1, 0.5, 0.25).
    if let Ok(zoom) = std::env::var("CITY_ZOOM") {
        let v: Vec<f32> = zoom.split(',').filter_map(|t| t.parse().ok()).collect();
        anyhow::ensure!(v.len() == 3, "CITY_ZOOM takes x,z,size");
        let scale = match std::env::var("CITY_SCALE").as_deref() {
            Ok("0.25") => VoxelScalePreset::QuarterMeter,
            Ok("0.5") => VoxelScalePreset::HalfMeter,
            _ => VoxelScalePreset::OneMeter,
        };
        let cfg = WorldSampleConfig { voxel_scale: scale, ..cfg };
        let vm = cfg.voxel_meters();
        let side = (v[2] / vm) as i32;
        let base = ((city.center.x + v[0] - v[2] / 2.0) / vm).floor() as i32;
        let base_z = ((city.center.y + v[1] - v[2] / 2.0) / vm).floor() as i32;
        let datum = (city.datum / vm) as i32;
        let mut pixels = vec![0u8; (side * side * 3) as usize];
        for z in 0..side {
            for x in 0..side {
                let mut hit = (BlockId::Air, 0);
                for y in (datum - (4.0 / vm) as i32..datum + (14.0 / vm) as i32).rev() {
                    let b = sample_block(&cfg, IVec3::new(base + x, y, base_z + z));
                    if b != BlockId::Air { hit = (b, y); break; }
                }
                let shade = 0.6 + 0.05 * (hit.1 - datum) as f32 * vm;
                let c = hit.0.color(IVec3::new(x, hit.1, z));
                for k in 0..3 { pixels[((z * side + x) * 3) as usize + k] = (c[k] * shade * 255.0).clamp(0.0, 255.0) as u8; }
            }
        }
        png(&output, side as u32, side as u32, &pixels)?;
        return Ok(());
    }
    let side = (city.half * 2.0 + 40.0) as i32;
    let mut pixels = vec![0u8; (side * side * 3) as usize];
    let start = Instant::now();
    let datum_voxel = (city.datum / cfg.voxel_meters()) as i32;
    for z in 0..side {
        for x in 0..side {
            let wx = (city.center.x - side as f32 / 2.0) as i32 + x;
            let wz = (city.center.y - side as f32 / 2.0) as i32 + z;
            let mut hit = (BlockId::Air, 0);
            for y in (datum_voxel - 8..datum_voxel + 20).rev() {
                let b = sample_block(&cfg, IVec3::new(wx, y, wz));
                if b != BlockId::Air { hit = (b, y); break; }
            }
            // Fake sun from the south-west: a block higher than its neighbour reads brighter.
            let shade = 0.55 + 0.05 * (hit.1 - datum_voxel) as f32;
            let c = hit.0.color(IVec3::ZERO);
            for k in 0..3 { pixels[((z * side + x) * 3) as usize + k] = (c[k] * shade * 255.0).clamp(0.0, 255.0) as u8; }
        }
    }
    println!("rendered {side}x{side} in {:.2?}", start.elapsed());
    {
        use engine_worldgen::civilization::city::economy::{self, Day};
        let start = Instant::now();
        let far = economy::ledger(*city, 96 * 100);
        println!("cold replay to year 100: {:.2?} -> {far:?}", start.elapsed());
        println!("census {:?}", economy::census_of(*city));
        let mut kinds = [0u32; 4];
        for day in 0..=960 {
            let l = economy::ledger(*city, day);
            kinds[match l.today { Day::Ordinary => 0, Day::Market => 1, Day::Festival => 2, Day::Famine => 3 }] += 1;
            if day % 96 == 0 { println!("day {day:4}: residents {:3} food {:5} goods {:4} coin {:5} hunger {} mood {:3} {:?}", l.residents, l.food, l.goods, l.coin, l.hunger, l.mood, l.today); }
        }
        println!("10 years: ordinary {} market {} festival {} famine {}", kinds[0], kinds[1], kinds[2], kinds[3]);
        // A player relief shipment before the first lean spell should cut the famine days.
        economy::set_deals(vec![economy::Deal { city: city.id, day: 40, food: 20_000, goods: 0, coin: 0 }]);
        let famine = (0..=960).filter(|&d| economy::ledger(*city, d).today == Day::Famine).count();
        println!("with a 20,000 food deal on day 40: famine {famine}; day 41 food {}", economy::ledger(*city, 41).food);
        economy::set_deals(Vec::new());
    }
    // Walk every citizen near the plaza through one day and count steps that end inside a block.
    use engine_worldgen::civilization::city::citizens;
    let centre = Vec3::new(city.center.x, city.datum, city.center.y);
    let people = engine_worldgen::households::nearby_surveyed(&cfg, centre);
    let start = Instant::now();
    let (mut steps, mut blocked, mut arrived, mut calls) = (0u32, 0u32, 0u32, 0u32);
    let mut at: Vec<Vec3> = people.iter().map(|h| h.home).collect();
    let ticks = 24 * 60 * 2;
    for tick in 0..ticks {
        let f = tick as f32 / ticks as f32;
        for (h, p) in people.iter().zip(at.iter_mut()) {
            let Some(goal) = citizens::destination(&cfg, h.id, *p, f, 3) else { continue };
            calls += 1;
            let delta = goal - *p;
            if delta.length() < 0.05 { arrived += 1; continue; }
            // 30 s per tick at 1.4 m/s would skip corners; walk it in 1 m strides toward live goals.
            let mut left = 42.0_f32;
            while left > 0.0 {
                let goal = citizens::destination(&cfg, h.id, *p, f, 3).unwrap_or(*p);
                let d = goal - *p;
                if d.length() < 0.05 { break; }
                let stride = d.length().min(1.0);
                *p += d / d.length() * stride;
                left -= stride;
                steps += 1;
                if std::env::var_os("CITY_TRACE").is_some() && h.id == people[0].id && tick % 240 < 2 { println!("t{tick} p=({:.1},{:.1}) goal=({:.1},{:.1})", p.x - city.center.x, p.z - city.center.y, goal.x - city.center.x, goal.z - city.center.y); }
                let cell = |dy: f32| IVec3::new(p.x.floor() as i32, (p.y + dy).floor() as i32, p.z.floor() as i32);
                if sample_block(&cfg, cell(0.5)) != BlockId::Air || sample_block(&cfg, cell(1.5)) != BlockId::Air { blocked += 1; if std::env::var_os("CITY_TRACE").is_some() { println!("B {:?}/{:?} l=({:.1},{:.1}) goal l=({:.1},{:.1})", sample_block(&cfg, cell(0.5)), sample_block(&cfg, cell(1.5)), (p.x - city.center.x + 11.0).rem_euclid(22.0) - 11.0, (p.z - city.center.y + 11.0).rem_euclid(22.0) - 11.0, (goal.x - city.center.x + 11.0).rem_euclid(22.0) - 11.0, (goal.z - city.center.y + 11.0).rem_euclid(22.0) - 11.0); } }
            }
        }
        if tick == ticks / 2 || tick == ticks * 3 / 8 {
            for p in &at {
                let x = (p.x - (city.center.x - side as f32 / 2.0)) as i32;
                let z = (p.z - (city.center.y - side as f32 / 2.0)) as i32;
                let colour = if tick == ticks / 2 { [255, 255, 0] } else { [0, 255, 255] };
                for (dx, dz) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let (x, z) = (x + dx, z + dz);
                    if (0..side).contains(&x) && (0..side).contains(&z) {
                        pixels[((z * side + x) * 3) as usize..][..3].copy_from_slice(&colour);
                    }
                }
            }
        }
    }
    println!("{} citizens, day kind {:?}: {steps} strides, {blocked} blocked, {arrived} idle ticks, {calls} goal calls in {:.2?}",
        people.len(), citizens::day_kind(*city, 3), start.elapsed());
    png(&output, side as u32, side as u32, &pixels)?;
    Ok(())
}
