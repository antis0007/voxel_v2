//! Compact utility sequence: ordered steps, each with an input cost and an
//! explicit condition. Data lives in assets/utility_sequences.ron. Shown in
//! the recipe book when the `sequence_list` preference (Controls screen) or
//! `VOXEL_SEQUENCE_LIST=1` is on.
#![allow(dead_code)]
use serde::Deserialize;
use std::sync::OnceLock;

const SOURCE: &str = include_str!("../../../../../../assets/utility_sequences.ron");

#[derive(Deserialize, Clone, Debug)]
pub struct Step { pub action: String, pub input_cost: u32, pub condition: String }
#[derive(Deserialize, Clone, Debug)]
pub struct Sequence { pub id: String, pub steps: Vec<Step> }

pub fn sequences() -> Vec<Sequence> { ron::from_str(SOURCE).unwrap_or_default() }

/// 0 unread, 1 shown, 2 hidden.
static LIST_PREF: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
const LIST_PREF_FILE: &str = "sequence_list.pref";

fn list_pref_path() -> std::path::PathBuf {
    crate::world::storage::save_directory().join(LIST_PREF_FILE)
}

/// Recipe-book utility sequence list switch: the `sequence_list` preference
/// (default off) or `VOXEL_SEQUENCE_LIST=1`; off leaves the recipe book unchanged.
pub fn list_enabled() -> bool {
    use std::sync::atomic::Ordering;
    match LIST_PREF.load(Ordering::Relaxed) {
        0 => {
            let shown = std::env::var("VOXEL_SEQUENCE_LIST").as_deref() == Ok("1")
                || std::fs::read(list_pref_path()).is_ok_and(|b| b.first() == Some(&b'1'));
            LIST_PREF.store(if shown { 1 } else { 2 }, Ordering::Relaxed);
            shown
        }
        v => v == 1,
    }
}

/// Sets and stores the `sequence_list` preference; a failed write keeps it for this session.
pub fn set_list_enabled(shown: bool) {
    LIST_PREF.store(if shown { 1 } else { 2 }, std::sync::atomic::Ordering::Relaxed);
    let written = std::fs::create_dir_all(crate::world::storage::save_directory())
        .and_then(|()| std::fs::write(list_pref_path(), if shown { b"1" } else { b"0" }));
    if let Err(e) = written {
        eprintln!("[sequence] Cannot write sequence list preference: {e}");
    }
}

/// Cached sequence rows `(id, [(action, input_cost, condition)])` parsed once from `sequences()`.
pub fn rows() -> Vec<(String, Vec<(String, u32, String)>)> {
    static ROWS: OnceLock<Vec<(String, Vec<(String, u32, String)>)>> = OnceLock::new();
    ROWS.get_or_init(|| {
        sequences()
            .into_iter()
            .map(|s| {
                let steps = s.steps.into_iter().map(|t| (t.action, t.input_cost, t.condition)).collect();
                (s.id, steps)
            })
            .collect()
    })
    .clone()
}

#[derive(Clone, Copy, Default)]
pub struct Conditions { pub input_ready: bool, pub output_room: bool, pub powered: bool,
    /// Arena rules: pillars/altar lit, floor sealed, and boss engaged.
    pub arena_lit: bool, pub arena_sealed: bool, pub boss_engaged: bool,
    /// Sigil rules: the carrier holds the required mana (stock is mana).
    pub sigil_attuned: bool,
    /// Guardian lead: demonstrated production research reached the threshold.
    pub research_met: bool,
    /// A forcefield holds heat at the site (containment).
    pub contained: bool,
    /// Wire signal value read by "signal:<Op>:<n>" conditions.
    pub signal: i32,
    /// Bosses defeated in order so far; read by "boss_tier:<n>" conditions.
    pub boss_tier: u8,
    /// Pressure plate: entities standing on it and total item weight placed on it.
    pub plate_entities: u8, pub plate_weight: u32 }

/// Plate sensor: occupied by any entity, or by items weighing at least `needed`.
pub fn plate_pressed(entities: u8, weight: u32, needed: u32) -> bool { entities > 0 || weight >= needed }

/// Condition "boss_tier:<n>" is true once at least `n` bosses have fallen in order.
pub fn boss_tier_condition(cond: &str, tier: u8) -> bool {
    cond.strip_prefix("boss_tier:").and_then(|n| n.parse::<u8>().ok()).is_some_and(|n| tier >= n)
}

/// Condition "signal:<Op>:<n>" is true when `SignalOp::eval(signal, n)` is non-zero.
pub fn signal_condition(cond: &str, signal: i32) -> bool {
    let mut parts = cond.split(':');
    if parts.next() != Some("signal") { return false }
    let (Some(op), Some(n)) = (parts.next(), parts.next()) else { return false };
    let Ok(n) = n.parse::<i32>() else { return false };
    let Ok(op) = ron::from_str::<SignalOp>(op) else { return false };
    op.eval(signal, n) != 0
}

/// Research lead gate: true once operation `op` has completed `needed` cycles.
pub fn research_met(research: &std::collections::BTreeMap<u8, u32>, op: u8, needed: u32) -> bool {
    research.get(&op).copied().unwrap_or(0) >= needed
}

const ISLANDS: &str = include_str!("../../../../../../assets/chaos_islands.ron");

#[derive(Deserialize, Clone, Debug)]
pub struct ChaosIslandDef {
    pub id: String, pub spacing_cells: u32, pub min_alt: i32, pub radius: u8, pub hash_salt: u64,
    pub research_op: u8, pub research_needed: u32, pub guardian_kind: String,
    pub hint_ids: Vec<String>, pub reward_item: String,
}

pub fn chaos_islands() -> Vec<ChaosIslandDef> { ron::from_str(ISLANDS).unwrap_or_default() }

/// Seeded island centre for a spacing cell (x, z cell index); None when the cell is empty.
/// Pure: same seed, cell and def give the same answer. Dormant until gate 620 calls it.
pub fn island_in_cell(seed: u64, cell: (i32, i32), def: &ChaosIslandDef) -> Option<(i32, i32, i32)> {
    let mut h = seed ^ def.hash_salt.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    for v in [cell.0 as u64, cell.1 as u64] {
        h = (h ^ v).wrapping_mul(0xFF51_AFD7_ED55_8CCD);
        h ^= h >> 32;
    }
    if h % 3 != 0 { return None }
    let s = def.spacing_cells.max(1) as i64;
    let margin = def.radius as i64;
    let span = (s - 2 * margin).max(1) as u64;
    let x = cell.0 as i64 * s + margin + ((h >> 8) % span) as i64;
    let z = cell.1 as i64 * s + margin + ((h >> 24) % span) as i64;
    let y = def.min_alt + ((h >> 40) % 32) as i32;
    Some((x as i32, y, z as i32))
}

/// Capability-limited sigil request: a sequence may only run actions the sigil allows.
pub fn sigil_allows(seq: &Sequence, allowed: &[&str]) -> Option<String> {
    seq.steps.iter().find(|s| !allowed.contains(&s.action.as_str()))
        .map(|s| format!("Sigil cannot do {}", s.action))
}

/// Mana a sigil sequence charges: the sum of its step input costs.
pub fn sequence_mana(id: &str) -> Option<f32> {
    sequences().iter().find(|s| s.id == id)
        .map(|s| s.steps.iter().map(|t| t.input_cost).sum::<u32>() as f32)
}

/// Shared job ownership: a job belongs to one worker until released; a worker
/// may only claim when it is owner-bound to the same owner as the job.
pub fn claim_job(jobs: &mut std::collections::BTreeMap<u32, u32>, job: u32, worker: u32, worker_owner: u32, job_owner: u32) -> Result<(), String> {
    if worker_owner != job_owner { return Err("Worker belongs to another owner".into()) }
    match jobs.get(&job) {
        Some(w) if *w != worker => Err("Job already taken".into()),
        _ => { jobs.insert(job, worker); Ok(()) }
    }
}

/// Frees every job held by a worker (worker removed or finished).
pub fn release_jobs(jobs: &mut std::collections::BTreeMap<u32, u32>, worker: u32) {
    jobs.retain(|_, w| *w != worker);
}

/// Shared signal operation: one set of semantics for combinators and conditions.
#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignalOp { Add, Sub, Mul, Div, Rem, Min, Max, And, Or, Xor, Lt, Gt, Eq, Ne }

impl SignalOp {
    /// Pure, saturating, total: division/remainder by zero yield 0; comparisons yield 1/0.
    pub fn eval(self, a: i32, b: i32) -> i32 {
        match self {
            Self::Add => a.saturating_add(b), Self::Sub => a.saturating_sub(b),
            Self::Mul => a.saturating_mul(b),
            Self::Div => if b == 0 { 0 } else { a.saturating_div(b) },
            Self::Rem => if b == 0 { 0 } else { a.wrapping_rem(b) },
            Self::Min => a.min(b), Self::Max => a.max(b),
            Self::And => a & b, Self::Or => a | b, Self::Xor => a ^ b,
            Self::Lt => (a < b) as i32, Self::Gt => (a > b) as i32,
            Self::Eq => (a == b) as i32, Self::Ne => (a != b) as i32,
        }
    }
}

/// Fold ordered wire inputs left to right with one op; empty input gives 0.
pub fn combine(op: SignalOp, inputs: &[i32]) -> i32 {
    let Some((first, rest)) = inputs.split_first() else { return 0 };
    rest.iter().fold(*first, |acc, v| op.eval(acc, *v))
}

pub const BUFFER_MODULE_SLOTS: usize = 4;

/// Move: src -> buf. Pull: dst -> buf. Place: buf -> dst (needs room).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BufferOp { Move, Pull, Place }

/// Runs at most `BUFFER_MODULE_SLOTS` ops in order, one item per op; stops at
/// the first blocked op. No reservation or rollback across ops.
pub fn run_buffer(ops: &[BufferOp], src: &mut u32, buf: &mut u32, dst: &mut u32, dst_room: u32) -> Option<String> {
    let mut room = dst_room;
    for (i, op) in ops.iter().take(BUFFER_MODULE_SLOTS).enumerate() {
        let (from, to, name) = match op {
            BufferOp::Move => (&mut *src, &mut *buf, "move"),
            BufferOp::Pull => (&mut *dst, &mut *buf, "pull"),
            BufferOp::Place => (&mut *buf, &mut *dst, "place"),
        };
        // Buffer is bounded: it never holds more than BUFFER_MODULE_SLOTS items.
        let buf_full = *op != BufferOp::Place && *to >= BUFFER_MODULE_SLOTS as u32;
        if *from == 0 || buf_full || (*op == BufferOp::Place && room == 0) {
            return Some(format!("Step {} blocked: {}", i + 1, name));
        }
        *from -= 1;
        *to += 1;
        match op {
            BufferOp::Place => room -= 1,
            BufferOp::Pull => room += 1,
            BufferOp::Move => {}
        }
    }
    None
}

/// Transactional run: if any op blocks, all endpoints are restored so no item
/// is stranded in the buffer. Returns the blocked-step message on rollback.
pub fn run_buffer_atomic(ops: &[BufferOp], src: &mut u32, buf: &mut u32, dst: &mut u32, dst_room: u32) -> Option<String> {
    let saved = (*src, *buf, *dst);
    let msg = run_buffer(ops, src, buf, dst, dst_room);
    if msg.is_some() {
        (*src, *buf, *dst) = saved;
    }
    msg.map(|m| format!("{m} (rolled back)"))
}

/// Fixed-step runner: `progress` is the next step index. Returns the new
/// progress and, when blocked, the message naming the blocked step.
pub fn advance(seq: &Sequence, progress: usize, stock: &mut u32, c: Conditions) -> (usize, Option<String>) {
    let Some(step) = seq.steps.get(progress) else { return (0, None) };
    let ok = match step.condition.as_str() {
        "input_ready" => c.input_ready,
        "output_room" => c.output_room,
        "powered" => c.powered,
        "arena_lit" => c.arena_lit,
        "arena_sealed" => c.arena_sealed,
        "boss_engaged" => c.boss_engaged,
        "sigil_attuned" => c.sigil_attuned,
        "research_met" => c.research_met,
        "contained" => c.contained,
        "plate_pressed" => plate_pressed(c.plate_entities, c.plate_weight, 10),
        other if other.starts_with("boss_tier:") => boss_tier_condition(other, c.boss_tier),
        other => signal_condition(other, c.signal),
    };
    if !ok { return (progress, Some(format!("Step {} blocked: {}", step.action, step.condition.replace('_', " ")))) }
    if *stock < step.input_cost { return (progress, Some(format!("Step {} needs {} input", step.action, step.input_cost))) }
    *stock -= step.input_cost;
    ((progress + 1) % seq.steps.len(), None)
}
