//! Does displayed relief travel with its plate? For frame pairs a few Myr
//! apart, compares each fine node's height with the older frame sampled at the
//! same spot (world-fixed relief) and at the spot its plate carried it from.
//! Usage: VOXEL_HISTORY_MYR=60 cargo run --release -p engine_worldgen --example plate_relief_probe -- <generator> [seed] [gap frames]
use engine_core::{VoxelScalePreset, cube_sphere::{Face, Projection}};
use engine_worldgen::{WorldSampleConfig, WorldType, planetary};
use glam::{DQuat, DVec3};

fn main() {
    let args: Vec<_> = std::env::args().collect();
    let version = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(engine_voxel::CURRENT_GENERATOR_VERSION);
    let seed = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(74);
    let cfg = WorldSampleConfig { seed, generator_version: version, world_type: WorldType::Planet,
        planet: None, voxel_scale: VoxelScalePreset::OneMeter };
    let start = std::time::Instant::now();
    let frames = planetary::review::history::frames(&cfg);
    println!("generator {version} seed {seed}: {} frames in {:.1} s", frames.len(), start.elapsed().as_secs_f64());
    let Some(n) = frames.last().and_then(|f| f.fine.as_ref()).map(|f| f.n) else {
        println!("no fine relief"); return;
    };
    let grid = |i: usize| -1.0 + 2.0 * i as f64 / (n - 1) as f64;
    let dirs: Vec<DVec3> = (0..6 * n * n).map(|i| Projection::Tangent.to_sphere(Face::ALL[i / (n * n)],
        grid(i % n), grid(i / n % n))).collect();
    // Bilinear corners and weights of a direction on the fine grid.
    let stencil = |d: DVec3| {
        let (face, s, t) = Projection::Tangent.from_sphere(d);
        let f = Face::ALL.iter().position(|&x| x == face).unwrap_or(0);
        let axis = |v: f64| {
            let c = (v + 1.0) * 0.5 * (n - 1) as f64;
            let lo = (c.floor() as usize).min(n - 2);
            (lo, c - lo as f64)
        };
        let ((x, tx), (z, tz)) = (axis(s), axis(t));
        let at = |dz: usize, dx: usize| (f * n + z + dz) * n + x + dx;
        [(at(0, 0), (1.0 - tx) * (1.0 - tz)), (at(0, 1), tx * (1.0 - tz)), (at(1, 0), (1.0 - tx) * tz), (at(1, 1), tx * tz)]
    };
    let gap: usize = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(5); // frames of 3 Myr
    for k in (gap..frames.len()).step_by(4) {
        let (old, new) = (&frames[k - gap], &frames[k]);
        let (Some(fo), Some(fnew)) = (&old.fine, &new.fine) else { continue };
        // Per plate, rotation from `old` to `new`, composed from the frame motions.
        let mut q = vec![DQuat::IDENTITY; 64];
        for f in &frames[k - gap + 1..=k] {
            for (p, a) in f.motion.iter().enumerate().take(64) {
                q[p] = (DQuat::from_scaled_axis(DVec3::new(a[0].into(), a[1].into(), a[2].into())) * q[p]).normalize();
            }
        }
        let (mut fixed, mut carried, mut count) = (0.0_f64, 0.0_f64, 0usize);
        let mut moved = 0.0_f64;
        for i in 0..dirs.len() {
            let p = usize::from(fnew.plate[i]);
            let back = (q[p].conjugate() * dirs[i]).normalize();
            let corners = stencil(back);
            // Interior nodes only: skip plates changing hands across the interval.
            if corners.iter().any(|&(j, _)| usize::from(fo.plate[j]) != p) || fo.plate[i] != fnew.plate[i] { continue; }
            let h = f64::from(fnew.height_m(i));
            if h <= 0.0 { continue; }
            let then: f64 = corners.iter().map(|&(j, w)| w * f64::from(fo.height_m(j))).sum();
            fixed += (h - f64::from(fo.height_m(i))).powi(2);
            carried += (h - then).powi(2);
            moved += dirs[i].angle_between(back);
            count += 1;
        }
        if count == 0 { continue; }
        let c = count as f64;
        println!("{:>3}->{:>3} Myr  land nodes {:>6}  mean carry {:.4} rad  rms diff world-fixed {:>7.2} m  plate-carried {:>7.2} m",
            old.myr, new.myr, count, moved / c, (fixed / c).sqrt(), (carried / c).sqrt());
    }
}
