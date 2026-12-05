//! River cross-section numbers for one window: whether water stays inside its
//! banks, how wide the channels are, and how deep they sit in their valleys.
use crate::field::{Grid, SEA};

fn percentile(values: &mut [f32], p: f32) -> f32 {
    if values.is_empty() { return f32::NAN; }
    values.sort_by(f32::total_cmp);
    values[((values.len() - 1) as f32 * p).round() as usize]
}

/// One JSON object. Inland water is any wet cell more than 0.3 m above sea.
pub fn window(grid: &Grid, generator: u32) -> String {
    let n = grid.n;
    let s = grid.spacing as f32;
    let inland = |i: usize, j: usize| {
        let c = grid.at(i, j);
        c.wet() && c.water > SEA + 0.3
    };
    let (mut wet, mut leaking) = (0usize, 0usize);
    let mut excess = Vec::new();
    let mut widths = Vec::new();
    let mut depth_80 = Vec::new();
    let mut depth_200 = Vec::new();
    let mut raised = 0usize;
    // Rings sampled at 16 bearings; cells outside the window are skipped.
    let ring = |i: usize, j: usize, metres: f32| -> Option<f32> {
        let mut sum = 0.0;
        let mut count = 0;
        for k in 0..16 {
            let a = k as f32 * std::f32::consts::TAU / 16.0;
            let (u, v) = (i as f32 + a.cos() * metres / s, j as f32 + a.sin() * metres / s);
            if u < 0.0 || v < 0.0 || u >= (n - 1) as f32 || v >= (n - 1) as f32 { continue; }
            sum += grid.at(u.round() as usize, v.round() as usize).skin();
            count += 1;
        }
        (count >= 8).then(|| sum / count as f32)
    };
    for j in 1..n - 1 {
        for i in 1..n - 1 {
            if !inland(i, j) { continue; }
            wet += 1;
            let head = grid.at(i, j).water;
            // Leak: a dry neighbour (within two cells) whose ground is below this water.
            let mut worst = 0.0f32;
            for dj in -2i32..=2 {
                for di in -2i32..=2 {
                    let (a, b) = (i as i32 + di, j as i32 + dj);
                    if a < 0 || b < 0 || a >= n as i32 || b >= n as i32 { continue; }
                    let c = grid.at(a as usize, b as usize);
                    if !c.wet() { worst = worst.max(head - c.top); }
                }
            }
            if worst > 0.25 { leaking += 1; excess.push(worst); }
            // Width: the shorter of the wet runs along x and z through this cell.
            let run = |dx: i32, dz: i32| {
                let mut k = 1;
                loop {
                    let (a, b) = (i as i32 + dx * k, j as i32 + dz * k);
                    if a < 0 || b < 0 || a >= n as i32 || b >= n as i32 || !inland(a as usize, b as usize) { break; }
                    k += 1;
                }
                k - 1
            };
            let wx = run(1, 0) + run(-1, 0) + 1;
            let wz = run(0, 1) + run(0, -1) + 1;
            let diag = (run(1, 1) + run(-1, -1) + 1).min(run(1, -1) + run(-1, 1) + 1) as f32 * std::f32::consts::SQRT_2;
            widths.push((wx.min(wz) as f32).min(diag) * s);
            if let Some(m) = ring(i, j, 80.0) {
                depth_80.push(m - head);
                raised += usize::from(m < head);
            }
            if let Some(m) = ring(i, j, 200.0) { depth_200.push(m - head); }
        }
    }
    let total = (n * n) as f32;
    format!(concat!("{{\"generator\":{},\"wet_fraction\":{:.4},\"leak_fraction\":{:.4},\"leak_excess_m_p50\":{:.2},",
        "\"leak_excess_m_p95\":{:.2},\"raised_fraction\":{:.4},\"width_m_p50\":{:.1},\"width_m_p90\":{:.1},",
        "\"width_m_max\":{:.1},\"valley_depth_80m_p10\":{:.2},\"valley_depth_80m_p50\":{:.2},",
        "\"valley_depth_200m_p50\":{:.2},\"valley_depth_200m_p90\":{:.2}}}"),
        generator, wet as f32 / total, leaking as f32 / wet.max(1) as f32,
        percentile(&mut excess, 0.5), percentile(&mut excess, 0.95), raised as f32 / wet.max(1) as f32,
        percentile(&mut widths, 0.5), percentile(&mut widths, 0.9), percentile(&mut widths, 1.0),
        percentile(&mut depth_80, 0.1), percentile(&mut depth_80, 0.5),
        percentile(&mut depth_200, 0.5), percentile(&mut depth_200, 0.9))
}

/// Ground and water along a line through `(x, z)` at `yaw` degrees (0 = +z).
pub fn section(cfg: &engine_worldgen::WorldSampleConfig, x: f64, z: f64, yaw: f64, half: f64, step: f64) -> String {
    let (dx, dz) = (yaw.to_radians().sin(), yaw.to_radians().cos());
    let mut rows = Vec::new();
    let mut d = -half;
    while d <= half + 1e-9 {
        let c = crate::field::sample(cfg, x + dx * d, z + dz * d, 1.0);
        // [offset, top, water|null, coarse solved, base top, base water|null, after tiles]
        let st = engine_worldgen::planetary::review::lab::stages(cfg, x + dx * d, z + dz * d).unwrap_or([f64::NAN; 4]);
        let w = if c.wet() { format!("{:.2}", c.water) } else { "null".into() };
        let bw = if st[2].is_nan() { "null".into() } else { format!("{:.2}", st[2]) };
        rows.push(format!("[{d:.0},{:.2},{w},{:.2},{:.2},{bw},{:.2}]", c.top, st[0], st[1], st[3]));
        d += step;
    }
    format!("{{\"generator\":{},\"at\":[{x:.1},{z:.1}],\"yaw\":{yaw},\"rows\":[{}]}}", cfg.generator_version, rows.join(","))
}

/// How far dry land sits below the coarse solved surface, sampled every
/// `spacing` metres: the depth a river must cut below the solve to stay
/// beneath its surroundings.
pub fn offsets(cfg: &engine_worldgen::WorldSampleConfig, x: f64, z: f64, side: f64, spacing: f64) -> String {
    let n = ((side / spacing) as usize).clamp(8, 1024);
    let half = (n as f64 - 1.0) * 0.5 * spacing;
    let rows = crate::field::par_rows(n, |j| (0..n).filter_map(|i| {
        let (px, pz) = (x - half + i as f64 * spacing, z - half + j as f64 * spacing);
        let st = engine_worldgen::planetary::review::lab::stages(cfg, px, pz)?;
        (st[2].is_nan() && st[3] > f64::from(SEA) + 1.0).then(|| (st[0] - st[3]) as f32)
    }).collect());
    let mut v: Vec<f32> = rows.into_iter().collect();
    let count = v.len();
    format!("{{\"generator\":{},\"dry_samples\":{count},\"below_solve_m_p50\":{:.2},\"p90\":{:.2},\"p97\":{:.2},\"above_solve_m_p10\":{:.2}}}",
        cfg.generator_version, percentile(&mut v, 0.5), percentile(&mut v, 0.9), percentile(&mut v, 0.97), -percentile(&mut v, 0.1))
}
