//! Turret base rules (PK-16): range, ammo cost and target filter. Tuning in `assets/turret.ron`.
//! Pure and integer-only; only caller is the headless `TurretTrial` step (not wired to entities or a node kind).
use glam::IVec3;
use serde::Deserialize;

#[derive(Deserialize, Clone, Debug)]
pub(super) struct Config {
    pub range: i32,
    pub ammo_per_shot: u32,
    pub cooldown_ticks: u32,
}

const RON: &str = include_str!("../../../../../assets/turret.ron");
static CONFIG: std::sync::LazyLock<Option<Config>> = std::sync::LazyLock::new(|| match ron::from_str(RON) {
    Ok(c) => Some(c),
    Err(e) => {
        eprintln!("turret.ron: {e}");
        None
    }
});

/// Which candidates a turret accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Filter {
    Any,
    HostileOnly,
}

/// A candidate target: id, position, hostile flag.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Candidate {
    pub id: u64,
    pub pos: IVec3,
    pub hostile: bool,
}

/// Nearest eligible target within range (ties by lowest id). None without ammo.
pub(crate) fn pick_target(from: IVec3, ammo: u32, filter: Filter, cands: &[Candidate]) -> Option<u64> {
    let cfg = CONFIG.as_ref()?;
    if ammo < cfg.ammo_per_shot {
        return None;
    }
    let r2 = i64::from(cfg.range).pow(2);
    cands.iter()
        .filter(|c| filter == Filter::Any || c.hostile)
        .map(|c| {
            let d = c.pos - from;
            (i64::from(d.x).pow(2) + i64::from(d.y).pow(2) + i64::from(d.z).pow(2), c.id)
        })
        .filter(|(d2, _)| *d2 <= r2)
        .min()
        .map(|(_, id)| id)
}

/// Fixed-step trial: returns (tick, target id) per shot over `ticks` steps; None when the config failed to parse.
pub(crate) fn trial(from: IVec3, ammo: u32, filter: Filter, cands: &[Candidate], ticks: u32) -> Option<(Vec<(u32, u64)>, u32)> {
    let cfg = CONFIG.as_ref()?;
    let (mut ammo, mut cooldown, mut shots) = (ammo, 0u32, Vec::new());
    for t in 0..ticks {
        if cooldown > 0 {
            cooldown -= 1;
            continue;
        }
        if let Some(id) = pick_target(from, ammo, filter, cands) {
            ammo -= cfg.ammo_per_shot;
            cooldown = cfg.cooldown_ticks;
            shots.push((t, id));
        }
    }
    Some((shots, ammo))
}

/// One defense row from `assets/defenses.ron`.
#[derive(Deserialize, Clone, Debug)]
#[allow(dead_code)]
pub(super) struct Defense {
    pub id: String,
    pub range: i32,
    pub min_range: i32,
    pub ammo_per_shot: u32,
    pub cooldown_ticks: u32,
    pub heat_per_shot: u32,
    pub heat_max: u32,
    pub cool_per_tick: u32,
    pub damage: u32,
    pub arc: bool,
}

static DEFENSES: std::sync::LazyLock<Vec<Defense>> =
    std::sync::LazyLock::new(|| match ron::from_str(include_str!("../../../../../assets/defenses.ron")) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("defenses.ron: {e}");
            Vec::new()
        }
    });

/// Defense row by id.
#[allow(dead_code)]
pub(super) fn defense(id: &str) -> Option<&'static Defense> {
    DEFENSES.iter().find(|d| d.id == id)
}

/// Mutable defense state: ammo, heat, cooldown.
#[derive(Clone, Copy, Debug, Default)]
#[allow(dead_code)]
pub(super) struct DefenseState {
    pub ammo: u32,
    pub heat: u32,
    pub cooldown: u32,
}

/// One fixed step: cool, then fire at the nearest hostile in [min_range, range] if ready.
/// Returns (target id, damage). Overheated (heat + shot > heat_max) defenses hold fire.
#[allow(dead_code)]
pub(super) fn step(def: &Defense, st: &mut DefenseState, from: IVec3, cands: &[Candidate]) -> Option<(u64, u32)> {
    st.heat = st.heat.saturating_sub(def.cool_per_tick);
    if st.cooldown > 0 {
        st.cooldown -= 1;
        return None;
    }
    if st.ammo < def.ammo_per_shot || st.heat + def.heat_per_shot > def.heat_max {
        return None;
    }
    let (lo, hi) = (i64::from(def.min_range).pow(2), i64::from(def.range).pow(2));
    let (_, id) = cands
        .iter()
        .filter(|c| c.hostile)
        .map(|c| {
            let d = c.pos - from;
            (i64::from(d.x).pow(2) + i64::from(d.y).pow(2) + i64::from(d.z).pow(2), c.id)
        })
        .filter(|(d2, _)| *d2 >= lo && *d2 <= hi)
        .min()?;
    st.ammo -= def.ammo_per_shot;
    st.heat += def.heat_per_shot;
    st.cooldown = def.cooldown_ticks;
    Some((id, def.damage))
}

/// Ammo left after one shot (saturating).
pub(super) fn spend(ammo: u32) -> u32 {
    ammo.saturating_sub(CONFIG.as_ref().map_or(0, |c| c.ammo_per_shot))
}
