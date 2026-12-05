//! Bit-exactness guard for generation speed-ups. Prints one FNV-1a digest per
//! (version, seed, scale) over every voxel of a spread of padded chunks; run it
//! on a baseline tree and on the optimised tree and diff the output:
//! `cargo test gen_golden -- --ignored --nocapture --test-threads=1`
use super::*;

fn digest(cfg: &WorldSampleConfig, coords: &[IVec3]) -> u64 {
    let never = std::sync::atomic::AtomicBool::new(false);
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &c in coords {
        let chunk = generate_padded(cfg, c, &never).unwrap();
        for b in chunk.blocks.iter() {
            h = (h ^ *b as u64).wrapping_mul(0x100_0000_01b3);
        }
        for v in chunk.sky_ceiling.iter().chain(chunk.bed_height.iter()) {
            h = (h ^ *v as u32 as u64).wrapping_mul(0x100_0000_01b3);
        }
    }
    h
}

/// Recorded digests for generators 36..=65, seed 1, Hills, one meter. Empty until
/// recorded with `GOLDEN_RECORD=1 cargo test golden_36_65 -- --ignored --nocapture`.
const GOLDEN: [(u32, u64); 0] = [];

#[test]
#[ignore]
fn golden_36_65() {
    let mut coords = Vec::new();
    for cx in [-9, -3, 0, 2, 6, 11] {
        for cz in [-6, -1, 0, 3, 8] {
            for cy in [-3, -1, 0, 1, 2] {
                coords.push(IVec3::new(cx, cy, cz));
            }
        }
    }
    let record = std::env::var("GOLDEN_RECORD").is_ok_and(|v| v == "1");
    let mut rows = Vec::new();
    for version in 36u32..=65 {
        let cfg = WorldSampleConfig {
            planet: None,
            generator_version: version,
            seed: 1,
            world_type: WorldType::Hills,
            voxel_scale: engine_core::VoxelScalePreset::OneMeter,
        };
        let d = digest(&cfg, &coords);
        if record {
            println!("    ({version}, 0x{d:016x}),");
        }
        rows.push((version, d));
    }
    if record {
        return;
    }
    for (version, d) in rows {
        if let Some((_, want)) = GOLDEN.iter().find(|(v, _)| *v == version) {
            assert_eq!(d, *want, "generator {version} terrain digest drifted");
        }
    }
}

/// One pinned digest row from `tests/golden_digests.ron`.
struct Pin {
    version: u32,
    world_type: String,
    scale: String,
    chunk: IVec3,
    digest: u64,
}

fn pins_path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden_digests.ron")
}

#[test]
fn unpinned_versions_all_pinned_is_empty() {
    let text = "[\n(1, A, B, (0, 0, 0), 0x1),\n(2, A, B, (0, 0, 0), 0x2),\n]";
    assert!(unpinned_versions(2, text).is_empty());
}

#[test]
fn unpinned_versions_reports_gap() {
    let text = "[\n(1, A, B, (0, 0, 0), 0x1),\nbad line\n(3, A, B, (0, 0, 0), 0x3),\n]";
    assert_eq!(unpinned_versions(3, text), vec![2]);
}

/// Parses `(version, World, Scale, (x, y, z), 0xdigest),` lines; skips comments and brackets.
fn parse_pins(text: &str) -> Result<Vec<Pin>, String> {
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("//") || line == "[" || line == "]" {
            continue;
        }
        let flat: String = line.chars().map(|c| if c == '(' || c == ')' { ' ' } else { c }).collect();
        let t: Vec<&str> = flat.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
        let bad = || format!("golden_digests.ron line {}: bad row `{line}`", n + 1);
        if t.len() != 7 {
            return Err(bad());
        }
        let int = |s: &str| s.parse::<i32>().map_err(|_| bad());
        out.push(Pin {
            version: t[0].parse().map_err(|_| bad())?,
            world_type: t[1].to_string(),
            scale: t[2].to_string(),
            chunk: IVec3::new(int(t[3])?, int(t[4])?, int(t[5])?),
            digest: u64::from_str_radix(t[6].trim_start_matches("0x"), 16).map_err(|_| bad())?,
        });
    }
    Ok(out)
}

/// Pins the current generator's terrain: compares against committed digests when
/// rows exist for it, prints otherwise; `GEN_GOLDEN_WRITE=1` appends rows instead.
#[test]
#[ignore]
fn golden_pins() {
    use engine_core::VoxelScalePreset as S;
    let version = engine_voxel::CURRENT_GENERATOR_VERSION;
    // Origin, surface spread, starter-ruin area (z=-42 m), and deep cave chunks.
    // Settlement/cave picks are heuristics, not verified against the generator.
    let chunks = [
        IVec3::new(0, 0, 0),
        IVec3::new(0, -1, 0),
        IVec3::new(0, -2, 0),
        IVec3::new(0, 0, -2),
        IVec3::new(2, 0, -3),
        IVec3::new(6, 0, 3),
        IVec3::new(-9, 1, 8),
        IVec3::new(11, -3, -6),
    ];
    let cases = [(WorldType::Hills, S::OneMeter)];
    let path = pins_path();
    let text = std::fs::read_to_string(&path).unwrap_or_else(|_| "[\n]\n".to_string());
    let pins = parse_pins(&text).unwrap_or_else(|e| panic!("{e}"));
    let write = std::env::var("GEN_GOLDEN_WRITE").is_ok_and(|v| v == "1");
    let mut new_rows = String::new();
    let mut compared = 0usize;
    for (world_type, scale) in cases {
        let cfg = WorldSampleConfig {
            planet: None,
            generator_version: version,
            seed: 0x051f_1002,
            world_type,
            voxel_scale: scale,
        };
        let (wt, sc) = (format!("{world_type:?}"), format!("{scale:?}"));
        for c in chunks {
            let got = digest(&cfg, &[c]);
            let pin = pins.iter().find(|p| {
                p.version == version && p.world_type == wt && p.scale == sc && p.chunk == c
            });
            match pin {
                Some(p) if !write => {
                    compared += 1;
                    assert_eq!(
                        got, p.digest,
                        "generator {version} {wt} {sc} chunk ({}, {}, {}) drifted: expected {:016x}, actual {got:016x}",
                        c.x, c.y, c.z, p.digest
                    );
                }
                Some(_) => {}
                None => {
                    println!("golden v{version} {wt} {sc} ({}, {}, {}) {got:016x}", c.x, c.y, c.z);
                    new_rows.push_str(&format!(
                        "    ({version}, {wt}, {sc}, ({}, {}, {}), 0x{got:016x}),\n",
                        c.x, c.y, c.z
                    ));
                }
            }
        }
    }
    // Rows for this generator that no case/chunk above reaches would never be checked.
    let orphans: Vec<String> = pins
        .iter()
        .filter(|p| p.version == version)
        .filter(|p| {
            !cases.iter().any(|(w, s)| format!("{w:?}") == p.world_type && format!("{s:?}") == p.scale)
                || !chunks.contains(&p.chunk)
        })
        .map(|p| format!("{} {} ({}, {}, {})", p.world_type, p.scale, p.chunk.x, p.chunk.y, p.chunk.z))
        .collect();
    assert!(orphans.is_empty(), "golden_digests.ron has unchecked v{version} rows: {orphans:?}");
    if write && !new_rows.is_empty() {
        let at = text.rfind(']').unwrap_or(text.len());
        let mut updated = text.clone();
        updated.insert_str(at, &new_rows);
        std::fs::write(&path, updated).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
    }
    println!("golden_pins: generator {version}, {compared} pinned chunks compared");
}

/// Fast, not ignored: the committed pin file parses, has no duplicate keys, and the
/// row format `golden_pins` writes reads back unchanged.
#[test]
fn golden_pins_file_parses() {
    let text = std::fs::read_to_string(pins_path()).unwrap_or_else(|_| "[\n]\n".to_string());
    let pins = parse_pins(&text).unwrap_or_else(|e| panic!("{e}"));
    for (i, a) in pins.iter().enumerate() {
        let dup = pins[i + 1..].iter().any(|b| {
            a.version == b.version && a.world_type == b.world_type && a.scale == b.scale && a.chunk == b.chunk
        });
        assert!(!dup, "duplicate pin v{} {} {} {:?}", a.version, a.world_type, a.scale, a.chunk);
    }
    let row = "    (7, Hills, OneMeter, (-9, 1, 8), 0x00ff00ff00ff00ff),\n";
    let back = parse_pins(&format!("[\n{row}]\n")).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(back.len(), 1);
    let p = &back[0];
    assert_eq!((p.version, p.world_type.as_str(), p.scale.as_str()), (7, "Hills", "OneMeter"));
    assert_eq!((p.chunk, p.digest), (IVec3::new(-9, 1, 8), 0x00ff_00ff_00ff_00ff));
}

#[test]
#[ignore]
fn gen_golden() {
    use engine_core::VoxelScalePreset as S;
    // Surface, deep, sites (starter ruin near z=-42), shore, caves, dungeons.
    let mut coords = Vec::new();
    for cx in [-9, -3, 0, 2, 6, 11] {
        for cz in [-6, -1, 0, 3, 8] {
            for cy in [-3, -1, 0, 1, 2] {
                coords.push(IVec3::new(cx, cy, cz));
            }
        }
    }
    for version in [2u32, 9, 12, 15, 16, 20, 31, 32, 33, 34, engine_voxel::WORKSHOP_SUPPLY_GENERATOR, engine_voxel::SHARED_SURFACE_GENERATOR] {
        for (seed, world_type) in [(424242u32, WorldType::Hills), (7, WorldType::Hills)] {
            for scale in [S::OneMeter, S::HalfMeter] {
                let cfg = WorldSampleConfig {
                    planet: None,
                    generator_version: version,
                    seed,
                    world_type,
                    voxel_scale: scale,
                };
                println!(
                    "golden v{version} seed{seed} {:?} {:016x}",
                    scale,
                    digest(&cfg, &coords)
                );
            }
        }
    }
}
