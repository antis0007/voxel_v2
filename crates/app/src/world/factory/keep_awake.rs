//! Paid keep-awake banks. Machines far from the player sleep; a battery in
//! keep-awake mode spends its charge each factory tick to keep the machines
//! within its range running. Kept machines count against one awake cap, and
//! every kept machine records the bank that pays for it. Values live in
//! `assets/keep_awake.ron`; the plan is transient and rebuilt every step.
use super::{Factory, Kind, World};
use glam::{IVec3, Vec2, Vec3};
use std::sync::OnceLock;

/// Battery `Node::mode` that turns a bank into a keep-awake payer.
pub const MODE: u32 = 4;
pub const ASLEEP: &str = "Asleep: far away and outside every keep-awake bank";
pub const PAYING: &str = "Keep-awake: paying upkeep for distant machines";
pub const DRAINED: &str = "Keep-awake: out of charge";
const RON: &str = include_str!("../../../../../assets/keep_awake.ron");

#[derive(serde::Deserialize)]
pub struct Config {
    pub far_sleep_m: f32,
    pub range_m: f32,
    pub upkeep_per_machine: u32,
    pub awake_cap: usize,
}

/// A broken table logs once and turns sleeping off, as before banks existed.
pub fn config() -> &'static Config {
    static CONFIG: OnceLock<Config> = OnceLock::new();
    CONFIG.get_or_init(|| {
        ron::from_str(RON).unwrap_or_else(|e| {
            eprintln!("[keep_awake] assets/keep_awake.ron: {e}");
            Config { far_sleep_m: 0.0, range_m: 0.0, upkeep_per_machine: 0, awake_cap: 0 }
        })
    })
}

#[derive(Default)]
pub struct State {
    asleep: Vec<IVec3>,
    /// (machine, paying bank), sorted by machine position.
    kept: Vec<(IVec3, IVec3)>,
}

impl State {
    /// The bank paying to keep the far machine at `p` awake.
    pub fn payer(&self, p: IVec3) -> Option<IVec3> {
        let key = p.to_array();
        self.kept.binary_search_by_key(&key, |k| k.0.to_array()).ok().map(|i| self.kept[i].1)
    }
    pub fn kept_by(&self, bank: IVec3) -> usize {
        self.kept.iter().filter(|k| k.1 == bank).count()
    }
    /// (far machines kept awake, awake cap).
    pub fn awake(&self) -> (usize, usize) {
        (self.kept.len(), config().awake_cap)
    }
    pub fn is_asleep(&self, p: IVec3) -> bool {
        self.asleep.binary_search_by_key(&p.to_array(), |a| a.to_array()).is_ok()
    }
}

fn sleeps(kind: Kind) -> bool {
    kind.processor() || kind.excavates() || matches!(kind, Kind::Pump | Kind::Assembler)
}

/// Rebuilds who sleeps and who pays, in position order so it is deterministic.
pub(super) fn plan(world: &mut World, player_m: Vec3, size: i32) {
    let cfg = config();
    let scale = world.voxel_scale.meters();
    let on = world.rules.systems.enabled("automation") && cfg.far_sleep_m > 0.0;
    let f = &mut world.factory;
    f.awake.asleep.clear();
    f.awake.kept.clear();
    if !on {
        return;
    }
    let centre = |p: IVec3| (p.as_vec3() + Vec3::splat(size as f32 * 0.5)) * scale;
    let flat = |a: Vec3, b: Vec3| Vec2::new(a.x - b.x, a.z - b.z).length_squared();
    let upkeep = u64::from(cfg.upkeep_per_machine.max(1));
    let mut banks: Vec<(IVec3, Vec3, u64, u64)> = f
        .nodes
        .iter()
        .filter(|(_, n)| n.kind == Kind::Battery && n.enabled && n.mode == MODE && u64::from(n.energy) >= upkeep)
        .map(|(p, n)| (*p, centre(*p), u64::from(n.energy), 0))
        .collect();
    banks.sort_by_key(|b| b.0.to_array());
    let mut far: Vec<(IVec3, Vec3)> = f
        .nodes
        .iter()
        .filter(|(_, n)| n.enabled && sleeps(n.kind))
        .map(|(p, _)| (*p, centre(*p)))
        .filter(|(_, c)| flat(*c, player_m) > cfg.far_sleep_m * cfg.far_sleep_m)
        .collect();
    far.sort_by_key(|m| m.0.to_array());
    let reach = cfg.range_m * cfg.range_m;
    for (p, c) in far {
        let bank = (f.awake.kept.len() < cfg.awake_cap)
            .then(|| {
                banks
                    .iter_mut()
                    .filter(|b| flat(b.1, c) <= reach && (b.3 + 1) * upkeep <= b.2)
                    .min_by(|a, b| flat(a.1, c).total_cmp(&flat(b.1, c)))
            })
            .flatten();
        match bank {
            Some(b) => {
                b.3 += 1;
                f.awake.kept.push((p, b.0));
            }
            None => f.awake.asleep.push(p),
        }
    }
}

/// Before a factory tick: banks pay upkeep and sleeping machines pause.
/// Returns the machines to wake again in `resume`.
pub(super) fn suspend(f: &mut Factory) -> Vec<IVec3> {
    let upkeep = config().upkeep_per_machine;
    let mut paid = 0;
    for i in 0..f.awake.kept.len() {
        let bank = f.awake.kept[i].1;
        if let Some(n) = f.nodes.get_mut(&bank) {
            let units = upkeep.min(n.energy);
            n.energy -= units;
            paid += units;
        }
    }
    f.stats.power(0, paid);
    let mut slept = Vec::new();
    for &p in &f.awake.asleep {
        if let Some(n) = f.nodes.get_mut(&p).filter(|n| n.enabled) {
            n.enabled = false;
            slept.push(p);
        }
    }
    slept
}

/// After a factory tick: sleepers keep their switch and show why they idle;
/// banks show whether they still pay.
pub(super) fn resume(f: &mut Factory, slept: Vec<IVec3>) {
    for p in slept {
        if let Some(n) = f.nodes.get_mut(&p) {
            n.enabled = true;
            n.status = ASLEEP;
        }
    }
    for i in 0..f.awake.kept.len() {
        let bank = f.awake.kept[i].1;
        if let Some(n) = f.nodes.get_mut(&bank) {
            n.status = if n.energy > 0 { PAYING } else { DRAINED };
        }
    }
}
