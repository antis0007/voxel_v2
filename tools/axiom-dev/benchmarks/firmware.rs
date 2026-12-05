use std::{hint::black_box, time::Instant};

mod before;
mod after;

fn sample(trace: &[[u16; 4]], mut step: impl FnMut(bool, &[u16]) -> bool) -> u128 {
    let start = Instant::now();
    let mut state = false;
    for _ in 0..64 {
        for levels in trace { state = black_box(step(state, black_box(levels))); }
    }
    black_box(state);
    start.elapsed().as_nanos()
}

fn main() {
    let trace: Vec<_> = (0u16..2048)
        .map(|i| [i % 1001, i.wrapping_mul(313) % 1001, if i % 3 == 0 { before::OPEN } else { i % 601 }, before::OPEN])
        .collect();
    use before::Task as B;
    use after::Task as A;
    for (label, old, new) in [("fill", B::FillBand, A::FillBand), ("heat", B::HeatGuard, A::HeatGuard)] {
        let a = |prev, levels: &[u16]| before::decide(old, prev, levels, 370, 650);
        let b = |prev, levels: &[u16]| after::decide(new, prev, levels, 370, 650);
        for levels in trace.iter().chain(&[[before::OPEN; 4], [370, 650, before::OPEN, before::OPEN]]) {
            for prev in [false, true] { assert_eq!(a(prev, levels), b(prev, levels)); }
        }
        for turn in 0..18 {
            let (old, new) = if turn % 2 == 0 { (sample(&trace, a), sample(&trace, b)) } else {
                let new = sample(&trace, b);
                (sample(&trace, a), new)
            };
            if turn >= 2 { println!("{label} {old} {new}"); }
        }
    }
}
