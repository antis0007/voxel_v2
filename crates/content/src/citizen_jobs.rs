//! Citizen job catalogue loaded from `assets/citizen_jobs.ron`.
use serde::Deserialize;

#[derive(Clone, Debug, Deserialize)]
pub struct CitizenJobDef {
    pub id: String,
    pub name: String,
    pub site_kind: String,
    pub home_min_tier: u8,
    pub work_start_tick: u32,
    pub work_end_tick: u32,
    pub station_slots: u8,
    pub consumes: Vec<(String, u16)>,
    pub produces: Vec<(String, u16)>,
    pub cycle_ticks: u32,
    pub utility_weight: f32,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct CitizenJobCatalog {
    pub jobs: Vec<CitizenJobDef>,
}

pub const SRC: &str = include_str!("../../../assets/citizen_jobs.ron");

pub fn load_citizen_jobs(text: &str) -> Result<CitizenJobCatalog, String> {
    let cat: CitizenJobCatalog = ron::from_str(text).map_err(|e| e.to_string())?;
    for (i, j) in cat.jobs.iter().enumerate() {
        if cat.jobs[..i].iter().any(|o| o.id == j.id) {
            return Err(format!("duplicate citizen job id {}", j.id));
        }
    }
    Ok(cat)
}

/// Deterministic assignment: citizen `i` of a home at `tier` takes the next
/// eligible job (home_min_tier <= tier), rotating by a seeded hash.
pub fn assign_jobs(cat: &CitizenJobCatalog, tier: u8, citizens: u32, seed: u32) -> Vec<String> {
    let ok: Vec<&CitizenJobDef> = cat.jobs.iter().filter(|j| j.home_min_tier <= tier).collect();
    if ok.is_empty() {
        return Vec::new();
    }
    let start = seed.wrapping_mul(2654435761) as usize % ok.len();
    (0..citizens as usize).map(|i| ok[(start + i) % ok.len()].id.clone()).collect()
}

/// Whether a job is on shift at `tick` of a 24000-tick day (wraps).
pub fn on_shift(job: &CitizenJobDef, tick: u32) -> bool {
    let t = tick % 24000;
    if job.work_start_tick <= job.work_end_tick {
        t >= job.work_start_tick && t < job.work_end_tick
    } else {
        t >= job.work_start_tick || t < job.work_end_tick
    }
}

/// Count of jobs on shift at `tick`.
pub fn on_shift_count(cat: &CitizenJobCatalog, tick: u32) -> usize {
    cat.jobs.iter().filter(|j| on_shift(j, tick)).count()
}

/// Citizens a home of `tier` houses (2 per tier, one bed each).
pub fn home_capacity(tier: u8) -> u32 {
    tier as u32 * 2
}

/// Jobs a full home of `tier` fills, seeded by the home position hash.
pub fn home_jobs(cat: &CitizenJobCatalog, tier: u8, seed: u32) -> Vec<String> {
    assign_jobs(cat, tier, home_capacity(tier), seed)
}

pub fn builtin()-> Result<CitizenJobCatalog, String> {
    load_citizen_jobs(SRC)
}
