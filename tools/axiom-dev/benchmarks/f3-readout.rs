use std::{hint::black_box, time::Instant};

include!("render-stats.rs");
mod before;
mod after;

fn measure<T>(mut readout: impl FnMut() -> T) -> u128 {
    let start = Instant::now();
    for _ in 0..2048 { black_box(readout()); }
    start.elapsed().as_nanos()
}

fn main() {
    let mut baseline = before::PerfSnapshot::default();
    baseline.history.resize(120, before::PerfSample::default());
    baseline.resolution = [1920, 1080];
    let mut candidate = after::PerfSnapshot::default();
    candidate.history.resize(120, after::PerfSample::default());
    candidate.resolution = baseline.resolution;
    assert_eq!(before::right_lines(&baseline), after::right_lines(&candidate));
    for (case, hitch) in [("clean_history", false), ("hitch_history", true)] {
        if hitch {
            candidate.history[40].cpu.total_ms = 21.0;
            candidate.history[40].cpu.simulation_work.fixed_steps_deferred_by_budget = 3;
            baseline.history[40].cpu.total_ms = 21.0;
            assert!(after::right_lines(&candidate).iter().any(|(line, _)| line == "Hitch  21.0 ms CPU"));
        }
        for turn in 0..18 {
            let a = || measure(|| before::right_lines(black_box(&baseline)));
            let b = || measure(|| after::right_lines(black_box(&candidate)));
            let (old, new) = if turn % 2 == 0 { (a(), b()) } else {
                let new = b();
                (a(), new)
            };
            if turn >= 2 { println!("{case} {old} {new}"); }
        }
    }
}
