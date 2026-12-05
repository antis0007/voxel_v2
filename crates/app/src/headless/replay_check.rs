//! `--replay-check=<scenario.ron>`: runs a seeded action log through the cellular kernel straight
//! to the end, then again through an encoded and decoded mid-run checkpoint, and reports whether
//! both runs agree step for step and byte for byte. Wall-clock time is only used for the
//! steps-per-second figure; it never feeds the simulation.
use engine_sim::{Action, BrickStore, Cell, RunCheckpoint, StepStats, decode_log, encode_log, run_log};
use glam::IVec3;
use serde::Deserialize;

/// Largest brick pool a scenario may ask for, so a bad file cannot reserve unbounded memory.
const MAX_CAPACITY: u32 = 1 << 16;
/// Longest run a scenario may ask for.
const MAX_STEPS: u32 = 1 << 20;

#[derive(Deserialize, Debug)]
struct ReplayScenario {
    #[serde(default)]
    name: String,
    seed: u32,
    steps: u32,
    checkpoint_at: u32,
    capacity: u32,
    actions: Vec<ReplayAction>,
    /// More split ticks to resume from, each compared with the straight run's final bytes.
    #[serde(default)]
    extra_checkpoints: Vec<u32>,
}

/// Most extra split points a scenario may ask for; each one reruns the whole log.
const MAX_EXTRA_CHECKPOINTS: usize = 16;

#[derive(Deserialize, Debug)]
struct ReplayAction {
    tick: u32,
    lo: (i32, i32, i32),
    hi: (i32, i32, i32),
    /// A `BlockId` name; "Air" clears the box.
    block: String,
}

struct Report {
    name: String,
    steps: u32,
    equal: bool,
    mismatches: usize,
    checkpoint_bytes: usize,
    first_divergent_step: Option<u32>,
    steps_per_s: f64,
    /// Split points resumed from (the main one plus any extras).
    checkpoints_checked: usize,
    /// Split ticks whose resumed run, or whose decoded-then-reencoded checkpoint, differed.
    failed_checkpoints: Vec<u32>,
    /// A second straight run from a fresh store matched the first step for step and byte for byte.
    repeat_equal: bool,
    /// The decoded action log re-encoded to the bytes it was decoded from.
    log_reencoded_same: bool,
    /// Coverage of the straight run, so a check where nothing moved is visible as trivial.
    coverage: Coverage,
}

/// How much the straight run actually exercised the kernel and the codecs.
#[derive(Default)]
struct Coverage {
    log_bytes: usize,
    final_bytes: usize,
    active_steps: u32,
    changed_blocks: u64,
    stalled_blocks: u64,
    peak_active_bricks: u32,
}

impl Coverage {
    fn from_stats(stats: &[StepStats], log_bytes: usize, final_bytes: usize) -> Self {
        stats.iter().fold(Self { log_bytes, final_bytes, ..Self::default() }, |mut c, s| {
            c.active_steps += u32::from(s.changed_blocks > 0);
            c.changed_blocks += u64::from(s.changed_blocks);
            c.stalled_blocks += u64::from(s.stalled_blocks);
            c.peak_active_bricks = c.peak_active_bricks.max(s.active_bricks);
            c
        })
    }
}

impl Report {
    fn json(&self) -> String {
        let first = self.first_divergent_step.map_or_else(|| "null".to_owned(), |s| s.to_string());
        let c = &self.coverage;
        format!(
            "{{\"name\":\"{}\",\"steps\":{},\"equal\":{},\"mismatches\":{},\"checkpoint_bytes\":{},\"first_divergent_step\":{},\"steps_per_s\":{:.1},\"log_bytes\":{},\"final_bytes\":{},\"active_steps\":{},\"changed_blocks\":{},\"stalled_blocks\":{},\"peak_active_bricks\":{},\"checkpoints_checked\":{},\"failed_checkpoints\":{:?},\"repeat_equal\":{},\"log_reencoded_same\":{}}}",
            self.name.replace('"', "'"),
            self.steps,
            self.equal,
            self.mismatches,
            self.checkpoint_bytes,
            first,
            self.steps_per_s,
            c.log_bytes,
            c.final_bytes,
            c.active_steps,
            c.changed_blocks,
            c.stalled_blocks,
            c.peak_active_bricks,
            self.checkpoints_checked,
            self.failed_checkpoints,
            self.repeat_equal,
            self.log_reencoded_same
        )
    }
}

fn load(path: &str) -> Result<ReplayScenario, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {path}: {e}"))?;
    let scenario: ReplayScenario = ron::from_str(&text).map_err(|e| format!("{path}: {e}"))?;
    if scenario.steps == 0 || scenario.steps > MAX_STEPS {
        return Err(format!("steps must be 1..={MAX_STEPS}"));
    }
    if scenario.checkpoint_at > scenario.steps {
        return Err("checkpoint_at must not exceed steps".to_owned());
    }
    if scenario.capacity == 0 || scenario.capacity > MAX_CAPACITY {
        return Err(format!("capacity must be 1..={MAX_CAPACITY}"));
    }
    if scenario.extra_checkpoints.len() > MAX_EXTRA_CHECKPOINTS {
        return Err(format!("at most {MAX_EXTRA_CHECKPOINTS} extra_checkpoints"));
    }
    if scenario.extra_checkpoints.iter().any(|&t| t > scenario.steps) {
        return Err("extra_checkpoints must not exceed steps".to_owned());
    }
    Ok(scenario)
}

fn to_actions(rows: &[ReplayAction]) -> Result<Vec<Action>, String> {
    rows.iter()
        .map(|row| {
            let id = super::block_by_name(&row.block).ok_or_else(|| format!("unknown block {}", row.block))?;
            let cell = if id == crate::material::BlockId::Air { Cell::EMPTY } else { Cell::filled(id.sim_byte()) };
            Ok(Action { tick: row.tick, lo: IVec3::from(row.lo), hi: IVec3::from(row.hi), cell })
        })
        .collect()
}

fn run(scenario: &ReplayScenario) -> Result<Report, String> {
    let rules = &*engine_content::SIM_RULES;
    let seed = scenario.seed;
    let (steps, mid) = (scenario.steps, scenario.checkpoint_at);
    // Round-trip the log so the run uses exactly what a saved log would hold.
    let encoded_log = encode_log(&to_actions(&scenario.actions)?);
    let log = decode_log(&encoded_log).map_err(|e| format!("log decode: {e:?}"))?;
    // A decoded log must re-encode to the same bytes, or a saved log would drift on each save.
    let log_reencoded_same = encode_log(&log) == encoded_log;
    let pool_full = |_| "brick pool full".to_owned();
    let started = std::time::Instant::now();

    let mut straight = BrickStore::new(scenario.capacity);
    let stats_a = run_log(&mut straight, rules, seed, &log, 0..steps).map_err(pool_full)?;
    let final_a = RunCheckpoint { tick: steps, seed, store: straight }.encode();

    // Runs to `split`, encodes, decodes, resumes to the end. Returns the stats, the checkpoint
    // bytes, the final bytes and whether re-encoding the decoded checkpoint gave the same bytes.
    let split_run = |split: u32| -> Result<(Vec<StepStats>, Vec<u8>, Vec<u8>, bool), String> {
        let mut first_half = BrickStore::new(scenario.capacity);
        let mut stats = run_log(&mut first_half, rules, seed, &log, 0..split).map_err(pool_full)?;
        let bytes = RunCheckpoint { tick: split, seed, store: first_half }.encode();
        let mut resumed = RunCheckpoint::decode(&bytes).map_err(|e| format!("checkpoint decode: {e:?}"))?;
        let reencoded_same = resumed.encode() == bytes;
        stats.extend(resumed.resume(rules, &log, steps).map_err(pool_full)?);
        Ok((stats, bytes, resumed.encode(), reencoded_same))
    };
    let (stats_b, bytes, final_b, reencoded_b) = split_run(mid)?;
    let elapsed = started.elapsed().as_secs_f64();

    // A second straight run from a fresh store: the kernel must give the same answer twice.
    let mut repeat = BrickStore::new(scenario.capacity);
    let stats_r = run_log(&mut repeat, rules, seed, &log, 0..steps).map_err(pool_full)?;
    let repeat_equal = stats_r == stats_a && RunCheckpoint { tick: steps, seed, store: repeat }.encode() == final_a;

    let mut failed_checkpoints = Vec::new();
    if !reencoded_b {
        failed_checkpoints.push(mid);
    }
    for &split in &scenario.extra_checkpoints {
        let (stats_x, _, final_x, reencoded_x) = split_run(split)?;
        if stats_x != stats_a || final_x != final_a || !reencoded_x {
            failed_checkpoints.push(split);
        }
    }

    let diverging = |(i, (a, b)): (usize, (&StepStats, &StepStats))| (a != b).then_some(i as u32);
    let stat_diffs: Vec<u32> = stats_a.iter().zip(&stats_b).enumerate().filter_map(diverging).collect();
    let length_diff = stats_a.len() != stats_b.len();
    let bytes_diff = final_a != final_b;
    let mismatches = stat_diffs.len()
        + usize::from(length_diff)
        + usize::from(bytes_diff)
        + failed_checkpoints.len()
        + usize::from(!repeat_equal)
        + usize::from(!log_reencoded_same);
    let first_divergent_step = stat_diffs.first().copied().or_else(|| {
        (length_diff || bytes_diff).then_some(stats_a.len().min(stats_b.len()) as u32)
    });
    Ok(Report {
        name: scenario.name.clone(),
        steps,
        equal: mismatches == 0,
        mismatches,
        checkpoint_bytes: bytes.len(),
        first_divergent_step,
        steps_per_s: if elapsed > 0.0 { f64::from(steps) * 2.0 / elapsed } else { 0.0 },
        checkpoints_checked: 1 + scenario.extra_checkpoints.len(),
        failed_checkpoints,
        repeat_equal,
        log_reencoded_same,
        coverage: Coverage::from_stats(&stats_a, encoded_log.len(), final_a.len()),
    })
}

/// Engine `replay` op with `log`: the same check as the CLI, returned as a JSON object.
/// Only `.ron` files under `assets/scenarios/replay/` are accepted.
pub fn check(path: &str) -> Result<serde_json::Value, String> {
    let safe = path.starts_with("assets/scenarios/replay/") && path.ends_with(".ron") && !path.contains("..");
    if !safe {
        return Err("Replay: log must be a .ron file under assets/scenarios/replay/".to_owned());
    }
    let report = run(&load(path)?)?;
    serde_json::from_str(&report.json()).map_err(|e| format!("Replay: report did not encode: {e}"))
}

/// Entry for `--replay-check=<path>`. Prints one JSON line; returns 0 when both runs agree.
pub fn main(path: &str) -> i32 {
    match load(path).and_then(|scenario| run(&scenario)) {
        Ok(report) => {
            println!("{}", report.json());
            i32::from(!report.equal)
        }
        Err(message) => {
            println!("{{\"error\":\"{}\"}}", message.replace('"', "'"));
            2
        }
    }
}
