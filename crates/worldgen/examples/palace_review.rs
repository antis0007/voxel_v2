//! Plan slices of the origin infernal palace (generator 352) as one PNG:
//! one panel per height above the podium, 1 px per metre, for route review.
//! usage: palace_review <output.png> [seed]
use engine_core::VoxelScalePreset;
use engine_content::BlockId;
use engine_voxel::{WorldSampleConfig, WorldType, ROMANTIC_REALMS_GENERATOR};
use engine_worldgen::{nether::palace_origin_plan, sample_block};
use glam::IVec3;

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

fn colour(b: BlockId) -> [u8; 3] {
    match b {
        BlockId::Air => [18, 14, 14],
        BlockId::Lava => [255, 110, 20],
        BlockId::Fire | BlockId::Torch => [255, 230, 90],
        BlockId::SalvageCrate | BlockId::SurveyCache => [60, 255, 120],
        BlockId::GildedRelief => [210, 170, 60],
        BlockId::CarvedSandstone => [170, 140, 100],
        BlockId::WeatheredBricks => [120, 80, 70],
        BlockId::Ash => [90, 90, 90],
        _ => [70, 55, 60],
    }
}

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let out = args.get(1).map_or("palace_review.png", String::as_str);
    let seed = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(2_738_958_700u32);
    let cfg = WorldSampleConfig {
        generator_version: ROMANTIC_REALMS_GENERATOR,
        seed,
        world_type: WorldType::Nether,
        voxel_scale: VoxelScalePreset::OneMeter,
        planet: None,
    };
    let Some((centre, base, half, keep_x, three, breach)) = palace_origin_plan(&cfg) else {
        eprintln!("no origin palace for generator {ROMANTIC_REALMS_GENERATOR}");
        return Ok(());
    };
    println!("centre=({:.1},{:.1}) base={base:.1} half={half} keep_x={keep_x} three_tiers={three} breach={breach}", centre.x, centre.y);
    // Heights above the podium floor: undercroft floor, quay deck, hall,
    // first gallery, second gallery, keep mid, keep top.
    let levels = [-19.5f32, -7.5, 0.5, 2.5, 32.5, 57.5, 70.5, 110.5];
    let (w, d) = (440i32, 330i32);
    let cols = 4i32;
    let rows = (levels.len() as i32 + cols - 1) / cols;
    let (iw, ih) = ((w + 4) * cols, (d + 4) * rows);
    let mut rgb = vec![0u8; (iw * ih * 3) as usize];
    for (i, &lv) in levels.iter().enumerate() {
        let (ox, oy) = ((i as i32 % cols) * (w + 4), (i as i32 / cols) * (d + 4));
        let y = (base + lv).floor() as i32;
        let mut caches = 0;
        for j in 0..d {
            for k in 0..w {
                // Local x along the facade, z from the lake (-180) to the back (+150).
                let lx = k as f32 - w as f32 / 2.0;
                let lz = j as f32 - 180.0;
                let p = IVec3::new((centre.x + lx).floor() as i32, y, (centre.y + lz).floor() as i32);
                let b = sample_block(&cfg, p);
                if matches!(b, BlockId::SalvageCrate | BlockId::SurveyCache) { caches += 1; }
                let c = colour(b);
                let idx = (((oy + d - 1 - j) * iw + ox + k) * 3) as usize;
                rgb[idx..idx + 3].copy_from_slice(&c);
            }
        }
        println!("panel {i}: y={lv:+.1} m caches={caches}");
    }
    png(out, iw as u32, ih as u32, &rgb)
}
