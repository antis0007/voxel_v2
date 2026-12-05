//! Storm bucket index against the full walk, from the public API only: for 60,000 directions over three skies the
//! indexed `storm_share` must equal the full-walk value within 1e-9, and the timing shows what the index buys.
//! Run: cargo run --release -p engine_worldgen --example storm_index_check
use engine_core::planet_frame::PlanetAxis;
use engine_worldgen::sphere::CloudSky;
use glam::DVec3;
use std::time::Instant;

fn dir(i: usize, n: usize) -> DVec3 {
    let golden = std::f64::consts::PI * (3.0 - 5.0_f64.sqrt());
    let y = 1.0 - 2.0 * (i as f64 + 0.5) / n as f64;
    let r = (1.0 - y * y).max(0.0).sqrt();
    DVec3::new(r * (golden * i as f64).cos(), y, r * (golden * i as f64).sin())
}

fn main() {
    let (mut checked, mut wrong, mut nonzero, mut inexact) = (0u64, 0u64, 0u64, 0u64);
    let mut worst = 0.0f64;
    let (mut entries, mut longest) = (0usize, 0usize);
    for (seed, time) in [(7u32, 40.0), (2_738_958_700, 912.5), (74, 3300.0)] {
        let sky = CloudSky::at(seed, PlanetAxis::EARTHLIKE, 0.3, time);
        let (cells, used, long, total) = sky.index_stats();
        println!("seed {seed}: buckets {cells}, non-empty {used}, longest {long}, entries {total}");
        entries += total;
        longest = longest.max(long);
        for i in 0..20_000 {
            let p = dir(i, 20_000);
            let (full, _) = sky.storm_share_full_walk(p);
            let fast = sky.storm_share(p);
            checked += 1;
            nonzero += u64::from(full > 0.0);
            // The full walk has no reach cut-off, so it keeps Gaussian tails past the template (about 1e-14);
            // the index drops them, as every density and advection loop already does. Exact bits are not the
            // contract, a difference above 1e-9 would be.
            let diff = (fast - full).abs();
            worst = worst.max(diff);
            inexact += u64::from(fast.to_bits() != full.to_bits());
            if diff > 1e-9 {
                wrong += 1;
                if wrong <= 5 { println!("MISMATCH seed {seed} dir {i}: indexed {fast} full {full}"); }
            }
        }
        // Timing: indexed against full walk over 400,000 samples, best of three.
        let best = |f: &dyn Fn(DVec3) -> f64| (0..3).map(|_| {
            let t = Instant::now();
            let mut acc = 0.0;
            for i in 0..400_000 { acc += f(dir(i % 20_000, 20_000)); }
            std::hint::black_box(acc);
            t.elapsed().as_secs_f64() * 1000.0
        }).fold(f64::MAX, f64::min);
        let indexed = best(&|p| sky.storm_share(p));
        let walk = best(&|p| sky.storm_share_full_walk(p).0);
        println!("  storm_share 400k samples: indexed {indexed:.1} ms, full walk {walk:.1} ms");
    }
    println!("{{\"checked\":{checked},\"material_mismatches\":{wrong},\"bit_differences\":{inexact},\"worst_abs_diff\":{worst:e},\"directions_with_storm_share\":{nonzero},\"entries\":{entries},\"longest_bucket\":{longest}}}");
    if wrong > 0 { std::process::exit(1); }
}
