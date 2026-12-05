//! Seeded daily incident draw. Pure: depends only on (seed, day, measure, state). Slice 1 schedules only.
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub(crate) enum IncidentKind {
    Raid,
    Shortage,
    Windfall,
    Quiet,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct IncidentDef {
    pub id: String,
    pub label: String,
    pub min_threat: f32,
    pub max_threat: f32,
    pub weight: u32,
    pub cooldown_days: u16,
    pub kind: IncidentKind,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Incidents {
    pub threat_per_wealth: f32,
    pub threat_cap: f32,
    pub loss_relief: f32,
    pub loss_decay: f32,
    pub rows: Vec<IncidentDef>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct DirectorState {
    pub last_fired: Vec<(u16, u32)>,
    pub loss_score: f32,
}

pub(crate) struct ColonyMeasure {
    pub wealth: f32,
    pub losses_today: f32,
}

pub(crate) struct ScheduleEntry {
    pub day: u32,
    pub def: u16,
}

static DEFS: LazyLock<Incidents> = LazyLock::new(|| {
    ron::from_str(include_str!("../../../../../../assets/incidents.ron")).unwrap_or_else(|error| {
        eprintln!("incidents.ron invalid: {error}");
        Incidents { threat_per_wealth: 0.0, threat_cap: 1.0, loss_relief: 0.0, loss_decay: 0.0, rows: Vec::new() }
    })
});

pub(crate) fn defs() -> &'static Incidents {
    &DEFS
}

fn mix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// Returns the chosen row index (0 when the table is empty).
pub(crate) fn draw(seed: u64, day: u32, m: &ColonyMeasure, st: &mut DirectorState, defs: &Incidents) -> u16 {
    st.loss_score = st.loss_score * defs.loss_decay + m.losses_today;
    let threat = (m.wealth * defs.threat_per_wealth - st.loss_score * defs.loss_relief).clamp(0.0, defs.threat_cap);
    let eligible = |i: usize, d: &IncidentDef| {
        d.weight > 0
            && d.min_threat <= threat
            && threat <= d.max_threat
            && !st.last_fired.iter().any(|&(j, at)| j as usize == i && day.saturating_sub(at) < u32::from(d.cooldown_days))
    };
    let total: u64 = defs.rows.iter().enumerate().filter(|(i, d)| eligible(*i, d)).map(|(_, d)| u64::from(d.weight)).sum();
    let mut pick = defs.rows.iter().position(|d| d.kind == IncidentKind::Quiet).unwrap_or(0);
    if total > 0 {
        let r = mix(mix(seed ^ 0xC012) ^ u64::from(day)) % total;
        let mut acc = 0u64;
        for (i, d) in defs.rows.iter().enumerate() {
            if !eligible(i, d) {
                continue;
            }
            acc += u64::from(d.weight);
            if acc > r {
                pick = i;
                break;
            }
        }
    }
    let pick = pick as u16;
    if defs.rows.get(pick as usize).is_some_and(|d| d.kind != IncidentKind::Quiet) {
        st.last_fired.retain(|&(j, _)| j != pick);
        st.last_fired.push((pick, day));
    }
    pick
}

pub(crate) fn schedule(seed: u64, days: u32, m: &ColonyMeasure, defs: &Incidents) -> Vec<ScheduleEntry> {
    let mut st = DirectorState::default();
    (0..days).map(|day| ScheduleEntry { day, def: draw(seed, day, m, &mut st, defs) }).collect()
}
