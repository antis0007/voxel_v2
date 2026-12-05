use std::{hint::black_box, time::Instant};

mod before;
mod after;

const EDGE: usize = engine_core::CHUNK_SIZE as usize;

fn cells() -> Vec<usize> {
    (0..EDGE).step_by(8).flat_map(|y| {
        (0..EDGE).step_by(8).flat_map(move |z| {
            (0..EDGE).step_by(8).map(move |x| (y * EDGE + z) * EDGE + x)
        })
    }).collect()
}

macro_rules! workload {
    ($light:path, $cells:expr, $value:expr, $rounds:expr) => {{
        let mut light = <$light>::default();
        let start = Instant::now();
        let mut sum = 0;
        let mut peak = 0;
        for _ in 0..$rounds {
            for &index in $cells {
                assert!(light.set(black_box(index), black_box($value)));
            }
            peak = peak.max(light.allocated_bytes());
            for &index in $cells {
                sum += usize::from(black_box(light.get(black_box(index))));
                assert!(light.set(index, 0));
            }
        }
        let elapsed = start.elapsed().as_nanos();
        assert_eq!(light.allocated_bytes(), 0);
        (elapsed, peak, sum)
    }};
}

fn main() {
    let cells = cells();
    let rounds = 1024;
    for (case, value) in [("block", 0x09), ("sky", 0x90), ("both", 0x99)] {
        for sample in 0..17 {
            let before = || workload!(before::ChunkLight, &cells, value, rounds);
            let after = || workload!(after::ChunkLight, &cells, value, rounds);
            let (a, b) = if sample % 2 == 0 { (before(), after()) } else {
                let b = after();
                (before(), b)
            };
            assert_eq!(a.2, usize::from(value) * cells.len() * rounds);
            assert_eq!(a.2, b.2);
            if sample != 0 {
                println!("{case} {} {} {} {}", a.0, b.0, a.1, b.1);
            }
        }
    }
}
