use std::{hint::black_box, time::Instant};

pub use engine_content::fabrication::CAPACITY;
include!("factory-types.rs");
mod before;
mod after;

const SHIPPED: &str = include_str!("processes.ron");

fn measure(mut build: impl FnMut(&str) -> Vec<(Kind, usize, recipes::Process)>, rows: usize) -> u128 {
    let start = Instant::now();
    for _ in 0..512 {
        let table = black_box(build(black_box(SHIPPED)));
        assert_eq!(table.len(), rows);
        black_box(table);
    }
    start.elapsed().as_nanos()
}

fn main() {
    let baseline = before::build(SHIPPED).unwrap();
    let candidate = after::build(SHIPPED).unwrap();
    assert!(!baseline.is_empty());
    assert_eq!(baseline, candidate);
    let invalid = "[(machine: Crusher, recipe: 7, inputs: [(0,64),(0,64)], output: (9,128), ticks: 24, power: 12)]";
    assert!(before::build(invalid).is_ok());
    assert!(after::build(invalid).unwrap_err().iter().any(|e| e.contains("listed twice")));
    let (a, b) = (
        || measure(|text| before::build(text).unwrap(), baseline.len()),
        || measure(|text| after::build(text).unwrap(), baseline.len()),
    );
    for sample in 0..18 {
        let (baseline, candidate) = if sample % 2 == 0 { (a(), b()) } else {
            let candidate = b();
            (a(), candidate)
        };
        if sample >= 2 { println!("valid_process_table {baseline} {candidate}"); }
    }
}
