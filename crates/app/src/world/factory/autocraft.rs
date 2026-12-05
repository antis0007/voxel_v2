//! Pure, deterministic crafting-plan owner: expands a recipe graph over a
//! storage snapshot into a job list, all-or-nothing. Data: assets/autocraft.ron.
use serde::Deserialize;
use std::collections::BTreeMap;

const AUTOCRAFT_RON: &str = include_str!("../../../../../assets/autocraft.ron");

#[derive(Clone, Debug, Deserialize)]
pub struct Row {
    pub item: String,
    pub inputs: Vec<(String, u32)>,
    #[serde(rename = "yield")]
    pub yield_: u32,
    pub ticks: u32,
    pub machine: String,
}

pub fn load() -> Vec<Row> {
    ron::from_str(AUTOCRAFT_RON).unwrap_or_default()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub item: String,
    pub runs: u32,
    pub ticks: u32,
    /// Machine name from the recipe row that runs this step.
    pub machine: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub steps: Vec<Step>,
    /// Raw stock reserved from the snapshot.
    pub reserved: BTreeMap<String, u32>,
}

fn expand(
    rows: &[Row],
    item: &str,
    need: u32,
    stock: &mut BTreeMap<String, u32>,
    reserved: &mut BTreeMap<String, u32>,
    steps: &mut Vec<Step>,
    stack: &mut Vec<String>,
) -> Result<(), PlanErr> {
    let have = stock.entry(item.to_string()).or_insert(0);
    let take = (*have).min(need);
    *have -= take;
    if take > 0 {
        *reserved.entry(item.to_string()).or_insert(0) += take;
    }
    let short = need - take;
    if short == 0 {
        return Ok(());
    }
    let Some(row) = rows.iter().find(|r| r.item == item) else { return Err(PlanErr::Missing(item.to_string(), short)) };
    if row.yield_ == 0 {
        return Err(PlanErr::Missing(item.to_string(), short));
    }
    if stack.iter().any(|s| s == item) {
        return Err(PlanErr::Cycle(item.to_string()));
    }
    if stack.len() >= MAX_DEPTH {
        return Err(PlanErr::TooDeep);
    }
    let runs = short.div_ceil(row.yield_);
    stack.push(item.to_string());
    for (input, n) in &row.inputs {
        if let Err(e) = expand(rows, input, n.saturating_mul(runs), stock, reserved, steps, stack) {
            stack.pop();
            return Err(e);
        }
    }
    stack.pop();
    steps.push(Step { item: item.to_string(), runs, ticks: row.ticks.saturating_mul(runs), machine: row.machine.clone() });
    Ok(())
}

/// Deepest recipe chain a plan may expand.
const MAX_DEPTH: usize = 8;

/// Why a plan could not be made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanErr {
    /// Raw item (no usable recipe) and the amount still short.
    Missing(String, u32),
    /// Item that needs itself.
    Cycle(String),
    TooDeep,
}

impl std::fmt::Display for PlanErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing(item, n) => write!(f, "missing {n} {item}"),
            Self::Cycle(item) => write!(f, "recipe cycle at {item}"),
            Self::TooDeep => write!(f, "recipe chain deeper than {MAX_DEPTH}"),
        }
    }
}

/// Plan `count` of `item`, with the reason when it cannot be made.
pub fn plan_checked(rows: &[Row], stock: &BTreeMap<String, u32>, item: &str, count: u32) -> Result<Plan, PlanErr> {
    let mut snap = stock.clone();
    let mut reserved = BTreeMap::new();
    let mut steps = Vec::new();
    expand(rows, item, count, &mut snap, &mut reserved, &mut steps, &mut Vec::new())?;
    Ok(Plan { steps, reserved })
}

/// Plan `count` of `item`; None when raw stock is short or the graph cycles.
#[allow(dead_code)]
pub fn plan(rows: &[Row], stock: &BTreeMap<String, u32>, item: &str, count: u32) -> Option<Plan> {
    plan_checked(rows, stock, item, count).ok()
}

/// Commit: remove the reservation from storage atomically.
pub fn commit(plan: &Plan, stock: &mut BTreeMap<String, u32>) {
    for (k, n) in &plan.reserved {
        if let Some(v) = stock.get_mut(k) {
            *v = v.saturating_sub(*n);
        }
    }
}

/// Cancel: return the reservation (inverse of commit).
pub fn cancel(plan: &Plan, stock: &mut BTreeMap<String, u32>) {
    for (k, n) in &plan.reserved {
        *stock.entry(k.clone()).or_insert(0) += *n;
    }
}

/// Advance a plan by one fixed step; returns true when finished.
pub fn tick(remaining: &mut u32) -> bool {
    *remaining = remaining.saturating_sub(1);
    *remaining == 0
}

/// Running job: committed plan, current step index and ticks left in it.
#[derive(Clone, Debug)]
pub struct Job {
    pub item: String,
    pub count: u32,
    pub plan: Plan,
    pub step: usize,
    pub left: u32,
    /// A machine for the first step stood in the world when the job started;
    /// only bound jobs can block. Unbound jobs run as before.
    pub bound: bool,
    /// Fixed steps spent blocked in a row; 0 while running.
    pub blocked: u32,
    /// Fixed steps since the job started; paces the machine check.
    pub clock: u32,
    /// Bin controller the reservation was withdrawn from; a cancel returns
    /// the unspent stock there. None for jobs run against a named stock.
    pub source: Option<glam::IVec3>,
}

/// Most requests that may wait behind the running job.
pub const MAX_WAITING: usize = 8;

/// A request waiting for the running job to end. It holds no stock: it is
/// planned and committed only when it starts. Not saved.
#[derive(Clone, Debug)]
pub struct Waiting {
    pub item: String,
    pub count: u32,
    /// Bin controller to plan against; None plans against `stock`.
    pub source: Option<glam::IVec3>,
    pub stock: BTreeMap<String, u32>,
}

/// Key that pairs a recipe name with a storage resource name: lower case,
/// spaces and dashes as underscores, plural ending dropped
/// ("Iron ingots" and "iron_ingot" share one key).
pub fn stock_key(name: &str) -> String {
    name.trim().to_ascii_lowercase().replace([' ', '-'], "_").trim_end_matches('s').to_string()
}

/// Every name the table mentions (items and inputs), in table order, once each.
pub fn names(rows: &[Row]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for row in rows {
        for name in std::iter::once(&row.item).chain(row.inputs.iter().map(|(n, _)| n)) {
            if !out.contains(name) {
                out.push(name.clone());
            }
        }
    }
    out
}

/// Display name for a table name: words split on underscores, each capitalised
/// ("template_core" reads "Template Core").
pub fn label(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for word in name.split(['_', ' ']).filter(|w| !w.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        let mut chars = word.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
        }
    }
    out
}

/// A blocked job looks for its machine again this often (fixed steps).
pub const RETRY_STEPS: u32 = 20;
/// A job blocked this long (fixed steps) is cancelled.
pub const BLOCKED_CANCEL_STEPS: u32 = 600;

/// Machine name a bound job must find this step, when a check is due.
pub fn machine_due(job: &Job) -> Option<&str> {
    if !job.bound || job.clock % RETRY_STEPS != 0 {
        return None;
    }
    job.plan.steps.get(job.step).map(|s| s.machine.as_str())
}

/// Plan and commit against `stock`; returns the job to store in `Factory.autocraft`.
pub fn request(stock: &mut BTreeMap<String, u32>, item: &str, count: u32) -> Result<Job, PlanErr> {
    let plan = plan_checked(&load(), stock, item, count)?;
    commit(&plan, stock);
    let left = plan.steps.first().map_or(0, |s| s.ticks);
    Ok(Job { item: item.to_string(), count, plan, step: 0, left, bound: false, blocked: 0, clock: 0, source: None })
}

/// How the most recent job ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Every step ran; `count` of `item` was made.
    Done { item: String, count: u32 },
    /// Cancelled at step `step`; `returned` is the stock given back.
    Cancelled { item: String, step: usize, returned: BTreeMap<String, u32> },
}

/// Stock a job still holds: its reservation less the inputs of every step
/// that has started (a step consumes its inputs when it starts, and the
/// current step counts as started). Crafted intermediates are not returned.
fn unspent(job: &Job) -> BTreeMap<String, u32> {
    let rows = load();
    let mut held = job.plan.reserved.clone();
    for step in job.plan.steps.iter().take(job.step.saturating_add(1)) {
        let Some(row) = rows.iter().find(|r| r.item == step.item) else { continue };
        for (input, n) in &row.inputs {
            if let Some(slot) = held.get_mut(input) {
                *slot = slot.saturating_sub(n.saturating_mul(step.runs));
            }
        }
    }
    held.retain(|_, n| *n > 0);
    held
}

/// Cancel the active job, releasing what it still holds. None when idle.
pub fn cancel_job(slot: &mut Option<Job>) -> Option<Outcome> {
    let job = slot.take()?;
    let returned = unspent(&job);
    Some(Outcome::Cancelled { item: job.item, step: job.step, returned })
}

/// One fixed step of the active job; clears it when all steps finish and
/// records the outcome in `last`. `machine` is the answer to `machine_due`
/// (None when no check was due): a missing machine blocks the job, it waits
/// without progress, and after `BLOCKED_CANCEL_STEPS` it is cancelled.
pub fn tick_job(slot: &mut Option<Job>, last: &mut Option<Outcome>, machine: Option<bool>) {
    let Some(job) = slot else { return };
    job.clock = job.clock.wrapping_add(1);
    if machine == Some(true) {
        job.blocked = 0;
    }
    if machine == Some(false) || job.blocked > 0 {
        job.blocked = job.blocked.saturating_add(1);
        if job.blocked >= BLOCKED_CANCEL_STEPS {
            *last = cancel_job(slot);
        }
        return;
    }
    let mut done = job.step >= job.plan.steps.len();
    if !done && (tick(&mut job.left) || job.left == 0) {
        job.step += 1;
        match job.plan.steps.get(job.step) {
            Some(s) => job.left = s.ticks,
            None => done = true,
        }
    }
    if done {
        *last = Some(Outcome::Done { item: job.item.clone(), count: job.count });
        *slot = None;
    }
}

/// Save bounds: longest name, most steps and most reserved rows a saved job may hold.
const MAX_SAVED_NAME: usize = 64;
const MAX_SAVED_ROWS: usize = 64;

fn put_name(name: &str, put: &mut impl FnMut(u32)) {
    put(name.len() as u32);
    for b in name.bytes() {
        put(u32::from(b));
    }
}

fn read_name(read: &mut impl FnMut() -> anyhow::Result<u32>) -> anyhow::Result<String> {
    let len = read()? as usize;
    anyhow::ensure!((1..=MAX_SAVED_NAME).contains(&len), "Invalid crafting job name length");
    let mut bytes = Vec::with_capacity(len);
    for _ in 0..len {
        bytes.push(u8::try_from(read()?).map_err(|_| anyhow::anyhow!("Invalid crafting job name"))?);
    }
    String::from_utf8(bytes).map_err(|_| anyhow::anyhow!("Invalid crafting job name"))
}

fn saveable(job: &Job) -> bool {
    let name = |s: &str| !s.is_empty() && s.len() <= MAX_SAVED_NAME;
    name(&job.item)
        && job.plan.steps.len() <= MAX_SAVED_ROWS
        && job.plan.reserved.len() <= MAX_SAVED_ROWS
        && job.plan.steps.iter().all(|s| name(&s.item) && name(&s.machine))
        && job.plan.reserved.keys().all(|k| name(k))
}

/// Factory format 30 tail: one word 0 (idle) or 1 followed by the active job.
/// A job outside the decode bounds is written as idle.
pub fn encode_job(slot: &Option<Job>, put: &mut impl FnMut(u32)) {
    let Some(job) = slot.as_ref().filter(|j| saveable(j)) else {
        put(0);
        return;
    };
    put(1);
    put_name(&job.item, put);
    for v in [job.count, job.step as u32, job.left, u32::from(job.bound), job.blocked, job.clock] {
        put(v);
    }
    match job.source {
        Some(at) => {
            put(1);
            for v in at.to_array() {
                put(v as u32);
            }
        }
        None => put(0),
    }
    put(job.plan.steps.len() as u32);
    for step in &job.plan.steps {
        put_name(&step.item, put);
        put(step.runs);
        put(step.ticks);
        put_name(&step.machine, put);
    }
    put(job.plan.reserved.len() as u32);
    for (name, n) in &job.plan.reserved {
        put_name(name, put);
        put(*n);
    }
}

/// Reads what `encode_job` wrote; every count and name is bounded.
pub fn decode_job(read: &mut impl FnMut() -> anyhow::Result<u32>) -> anyhow::Result<Option<Job>> {
    use anyhow::ensure;
    let present = read()?;
    ensure!(present <= 1, "Invalid crafting job flag");
    if present == 0 {
        return Ok(None);
    }
    let item = read_name(read)?;
    let (count, step, left, bound, blocked, clock) = (read()?, read()? as usize, read()?, read()?, read()?, read()?);
    ensure!(bound <= 1 && blocked < BLOCKED_CANCEL_STEPS, "Invalid crafting job state");
    let has_source = read()?;
    ensure!(has_source <= 1, "Invalid crafting job source");
    let source = if has_source == 1 {
        Some(glam::IVec3::new(read()? as i32, read()? as i32, read()? as i32))
    } else {
        None
    };
    let step_count = read()? as usize;
    ensure!(step_count <= MAX_SAVED_ROWS && step <= step_count, "Invalid crafting job steps");
    let mut steps = Vec::with_capacity(step_count);
    for _ in 0..step_count {
        let item = read_name(read)?;
        let (runs, ticks) = (read()?, read()?);
        steps.push(Step { item, runs, ticks, machine: read_name(read)? });
    }
    let reserved_count = read()? as usize;
    ensure!(reserved_count <= MAX_SAVED_ROWS, "Invalid crafting job reservation");
    let mut reserved = BTreeMap::new();
    for _ in 0..reserved_count {
        let name = read_name(read)?;
        ensure!(reserved.insert(name, read()?).is_none(), "Duplicate crafting job reservation");
    }
    Ok(Some(Job { item, count, plan: Plan { steps, reserved }, step, left, bound: bound == 1, blocked, clock, source }))
}

/// Factory format 31 tail: how the last job ended, then where its output went.
/// First word 0 (none), 1 (done: item, count) or 2 (cancelled: item, step,
/// returned rows); then 0, or 1 followed by the stored and unstored counts.
/// An outcome outside the decode bounds is written as none.
pub fn encode_outcome(last: &Option<Outcome>, stored: Option<(u32, u32)>, put: &mut impl FnMut(u32)) {
    let name = |s: &str| !s.is_empty() && s.len() <= MAX_SAVED_NAME;
    match last {
        Some(Outcome::Done { item, count }) if name(item) => {
            put(1);
            put_name(item, put);
            put(*count);
        }
        Some(Outcome::Cancelled { item, step, returned })
            if name(item) && *step <= MAX_SAVED_ROWS && returned.len() <= MAX_SAVED_ROWS && returned.keys().all(|k| name(k)) =>
        {
            put(2);
            put_name(item, put);
            put(*step as u32);
            put(returned.len() as u32);
            for (key, n) in returned {
                put_name(key, put);
                put(*n);
            }
        }
        _ => {
            put(0);
            put(0);
            return;
        }
    }
    match stored {
        Some((kept, spilled)) => {
            put(1);
            put(kept);
            put(spilled);
        }
        None => put(0),
    }
}

/// Reads what `encode_outcome` wrote; every count and name is bounded.
pub fn decode_outcome(read: &mut impl FnMut() -> anyhow::Result<u32>) -> anyhow::Result<(Option<Outcome>, Option<(u32, u32)>)> {
    use anyhow::ensure;
    let last = match read()? {
        0 => None,
        1 => {
            let item = read_name(read)?;
            Some(Outcome::Done { item, count: read()? })
        }
        2 => {
            let item = read_name(read)?;
            let step = read()? as usize;
            let rows = read()? as usize;
            ensure!(step <= MAX_SAVED_ROWS && rows <= MAX_SAVED_ROWS, "Invalid crafting outcome");
            let mut returned = BTreeMap::new();
            for _ in 0..rows {
                let key = read_name(read)?;
                ensure!(returned.insert(key, read()?).is_none(), "Duplicate crafting outcome row");
            }
            Some(Outcome::Cancelled { item, step, returned })
        }
        _ => anyhow::bail!("Invalid crafting outcome tag"),
    };
    let flag = read()?;
    ensure!(flag <= 1 && (flag == 0 || last.is_some()), "Invalid crafting outcome store flag");
    let stored = if flag == 1 { Some((read()?, read()?)) } else { None };
    Ok((last, stored))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chain_and_cancel() {
        let rows = load();
        let mut s = BTreeMap::from([("iron_ingot".to_string(), 100)]);
        let p = plan(&rows, &s, "template_core", 1).expect("plan");
        assert_eq!(p.reserved["iron_ingot"], 2 * 4 + 4 * 2 + 16);
        let before = s.clone();
        commit(&p, &mut s);
        cancel(&p, &mut s);
        assert_eq!(s, before);
        assert!(plan(&rows, &BTreeMap::new(), "gear", 1).is_none());
    }
}
