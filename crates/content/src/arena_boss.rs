//! Arena boss rows (`assets/arena_bosses.ron`) and a pure fixed-step state machine.
use serde::Deserialize;

const SRC: &str = include_str!("../../../assets/arena_bosses.ron");

#[derive(Debug, Clone, Deserialize)]
pub struct ArenaBossDef {
    pub id: String,
    pub dimension_gate: u16,
    pub arena_radius_m: f32,
    pub pylon_count: u8,
    pub pylon_heal_hp_per_s: f32,
    pub respawn_item: String,
    pub respawn_cost: u8,
    pub max_hp: f32,
    /// Descending hp fractions at which the next phase starts.
    pub phase_thresholds: Vec<f32>,
    pub first_kill_xp: u32,
    pub repeat_kill_xp: u32,
}

pub static ARENA_BOSSES: std::sync::LazyLock<Vec<ArenaBossDef>> =
    std::sync::LazyLock::new(|| ron::from_str(SRC).unwrap_or_default());

pub const STEP_DT_S: f32 = 1.0 / 20.0;

#[derive(Debug, Clone, PartialEq)]
pub struct ArenaBossState {
    pub hp: f32,
    pub phase: u8,
    pub pylons: u8,
    pub kills: u32,
    pub dead: bool,
}

impl ArenaBossState {
    pub fn new(def: &ArenaBossDef, kills: u32) -> Self {
        Self { hp: def.max_hp, phase: 0, pylons: def.pylon_count, kills, dead: false }
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct StepOut {
    pub phase_changed: bool,
    pub killed: bool,
    pub xp: u32,
}

/// One fixed step: pylons heal, phase follows hp, death pays xp once.
pub fn step(state: &mut ArenaBossState, def: &ArenaBossDef, _tick: u64, _seed: u64) -> StepOut {
    let mut out = StepOut::default();
    if state.dead {
        return out;
    }
    state.hp = (state.hp + f32::from(state.pylons) * def.pylon_heal_hp_per_s * STEP_DT_S)
        .min(def.max_hp);
    if state.hp <= 0.0 {
        state.dead = true;
        out.killed = true;
        out.xp = if state.kills == 0 { def.first_kill_xp } else { def.repeat_kill_xp };
        state.kills += 1;
        return out;
    }
    let frac = state.hp / def.max_hp;
    let phase = def.phase_thresholds.iter().filter(|t| frac <= **t).count() as u8;
    if phase > state.phase {
        state.phase = phase;
        out.phase_changed = true;
    }
    out
}

/// Re-arm a dead boss for a repeat fight: full hp and pylons, kill count kept (repeat xp).
pub fn respawn(state: &mut ArenaBossState, def: &ArenaBossDef) -> bool {
    if !state.dead {
        return false;
    }
    *state = ArenaBossState::new(def, state.kills);
    true
}

/// Apply damage; with pylons alive hp cannot drop below 1 (pylons must be destroyed first).
pub fn damage(state: &mut ArenaBossState, amount: f32) {
    if state.dead || amount <= 0.0 {
        return;
    }
    let floor: f32 = if state.pylons > 0 { 1.0 } else { 0.0 };
    state.hp = (state.hp - amount).max(floor.min(state.hp));
}

/// Destroy one pylon; returns true when applied.
pub fn destroy_pylon(state: &mut ArenaBossState) -> bool {
    if state.dead || state.pylons == 0 {
        return false;
    }
    state.pylons -= 1;
    true
}

/// Rebuild one pylon by spending the respawn item; returns true when applied.
pub fn rebuild_pylon(state: &mut ArenaBossState, def: &ArenaBossDef) -> bool {
    if state.dead || state.pylons >= def.pylon_count {
        return false;
    }
    state.pylons += 1;
    true
}
