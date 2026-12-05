//! Prints the headless resident crowd day summary for a seed (default 7).
use std::io::Write;

fn main() -> std::io::Result<()> {
    let seed = std::env::args().nth(1).and_then(|a| a.parse::<u64>().ok()).unwrap_or(7);
    let s = engine_civ::crowd::crowd_day(seed);
    let mut out = std::io::stdout().lock();
    writeln!(out, "{}", engine_civ::crowd::crowd_day_line(seed, &s))
}
