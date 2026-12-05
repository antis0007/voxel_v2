//! Opt-in perceptual image goldens for menu captures. Pure Rust; no clock, no RNG.
//! Enabled by `VOXEL_GOLDEN_VERIFY=<golden_dir>` while running `--capture-menu`.
//! `VOXEL_GOLDEN_BLESS=1` writes missing goldens from the capture.
use image::RgbaImage;
use serde::Deserialize;
use std::path::Path;

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct GoldenRule {
    pub label: String,
    pub max_mean_delta: f32,
    pub max_bad_pixel_frac: f32,
    pub pixel_tol: u8,
}

#[derive(Debug)]
pub(crate) struct GoldenReport {
    pub label: String,
    pub mean_delta: f32,
    pub bad_frac: f32,
    pub pass: bool,
    pub note: Option<String>,
}

#[derive(Deserialize)]
struct GoldenTable {
    rows: Vec<GoldenRule>,
}

pub(crate) fn load_rules(path: &Path) -> Result<Vec<GoldenRule>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    ron::from_str::<GoldenTable>(&text)
        .map(|t| t.rows)
        .map_err(|e| format!("{}: {e}", path.display()))
}

pub(crate) fn compare(a: &RgbaImage, b: &RgbaImage, rule: &GoldenRule) -> GoldenReport {
    let mut report = GoldenReport { label: rule.label.clone(), mean_delta: 1.0, bad_frac: 1.0, pass: false, note: None };
    if a.dimensions() != b.dimensions() {
        report.note = Some("size differs".into());
        return report;
    }
    let (mut sum, mut bad, mut px) = (0u64, 0u64, 0u64);
    for (p, q) in a.pixels().zip(b.pixels()) {
        let mut worst = 0u8;
        for c in 0..4 {
            let d = p.0[c].abs_diff(q.0[c]);
            sum += d as u64;
            worst = worst.max(d);
        }
        bad += (worst > rule.pixel_tol) as u64;
        px += 1;
    }
    if px == 0 {
        report.note = Some("empty image".into());
        return report;
    }
    report.mean_delta = sum as f32 / (px * 4 * 255) as f32;
    report.bad_frac = bad as f32 / px as f32;
    report.pass = report.mean_delta <= rule.max_mean_delta && report.bad_frac <= rule.max_bad_pixel_frac;
    report
}

/// Compares each listed capture; returns true when every row passes.
pub(crate) fn verify(capture_dir: &Path, golden_dir: &Path, rules_path: &Path) -> bool {
    let rules = match load_rules(rules_path) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("[golden] {e}");
            return false;
        }
    };
    let bless = std::env::var("VOXEL_GOLDEN_BLESS").is_ok_and(|v| v == "1");
    let mut all = true;
    let mut passed = 0usize;
    for rule in &rules {
        let name = format!("{}.png", rule.label);
        let Ok(cap) = image::open(capture_dir.join(&name)).map(|i| i.to_rgba8()) else {
            println!("[golden] {} FAIL no capture", rule.label);
            all = false;
            continue;
        };
        let golden_path = golden_dir.join(&name);
        let golden = match image::open(&golden_path) {
            Ok(g) => g.to_rgba8(),
            Err(_) if bless => {
                let _ = std::fs::create_dir_all(golden_dir);
                match cap.save(&golden_path) {
                    Ok(()) => println!("[golden] {} BLESSED", rule.label),
                    Err(e) => {
                        println!("[golden] {} FAIL bless: {e}", rule.label);
                        all = false;
                    }
                }
                continue;
            }
            Err(_) => {
                println!("[golden] {} FAIL missing golden", rule.label);
                all = false;
                continue;
            }
        };
        let r = compare(&cap, &golden, rule);
        println!(
            "[golden] {} {} mean={:.5} bad={:.5}{}",
            r.label,
            if r.pass { "PASS" } else { "FAIL" },
            r.mean_delta,
            r.bad_frac,
            r.note.map(|n| format!(" {n}")).unwrap_or_default()
        );
        if !r.pass && cap.dimensions() == golden.dimensions() {
            let mut diff = RgbaImage::new(cap.width(), cap.height());
            for (d, (p, q)) in diff.pixels_mut().zip(cap.pixels().zip(golden.pixels())) {
                let w = (0..4).map(|c| p.0[c].abs_diff(q.0[c])).max().unwrap_or(0);
                let v = if w > rule.pixel_tol { 255 } else { 0 };
                *d = image::Rgba([v, 0, 0, 255]);
            }
            let out = capture_dir.join(format!("{}.diff.png", rule.label));
            if diff.save(&out).is_ok() {
                println!("[golden] {} diff written {}", rule.label, out.display());
            }
        }
        all &= r.pass;
        passed += r.pass as usize;
    }
    println!("[golden] {passed}/{} rows passed", rules.len());
    all
}
