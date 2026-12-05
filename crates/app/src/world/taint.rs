//! Spreading taint: spent mana becomes flux, flux spoils surface soil near the player, tainted
//! soil spreads on fixed steps with seeded rolls, and ash touching it repairs it. Tuning is
//! `assets/taint.ron`. Only the tainted blocks persist (in the world itself); the flux pool and
//! the tracked cells are runtime state, rebuilt by sampling columns near the player.
use super::{BlockId as B, World, effects};
use glam::IVec3;
use serde::Deserialize;
use std::collections::BTreeSet;
use std::sync::LazyLock;

const TAINT_RON: &str = include_str!("../../../../assets/taint.ron");
const DIRTY_LIMIT: usize = 2048;
const SIDES: [IVec3; 4] = [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z];

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub flux_per_patch: f32,
    pub max_flux: f32,
    pub radius: i32,
    pub interval: u64,
    pub spread_chance: f32,
    pub max_cells: usize,
    pub sample_columns: u32,
    pub targets: Vec<B>,
    pub cleaner: B,
    pub repaired_into: B,
    /// Blocks standing on tainted soil that wither away.
    #[serde(default)]
    pub blights: Vec<B>,
    /// More blocks that repair touching tainted soil, like `cleaner`.
    #[serde(default)]
    pub extra_cleaners: Vec<B>,
    /// Flux that dissipates each `interval` steps.
    #[serde(default)]
    pub flux_decay: f32,
    /// Extra spread chance when the flux pool is full (scaled by pool fraction).
    #[serde(default)]
    pub flux_spread_bonus: f32,
}

/// The authored tuning; a broken file logs once and disables taint (no targets).
pub static CONFIG: LazyLock<Config> = LazyLock::new(|| {
    ron::from_str(TAINT_RON).unwrap_or_else(|e| {
        eprintln!("[taint] assets/taint.ron: {e}");
        Config {
            flux_per_patch: 1.0, max_flux: 0.0, radius: 0, interval: u64::MAX, spread_chance: 0.0,
            max_cells: 0, sample_columns: 0, targets: Vec::new(), cleaner: B::Air, repaired_into: B::Dirt,
            blights: Vec::new(), extra_cleaners: Vec::new(),
            flux_decay: 0.0, flux_spread_bonus: 0.0,
        }
    })
});

#[derive(Clone, Debug, Default)]
pub struct State {
    pub clock: u64,
    /// Spent mana not yet turned into tainted soil.
    pub flux: f32,
    last_mana: Option<f32>,
    cells: BTreeSet<(i32, i32, i32)>,
}

fn hash(seed: u32, clock: u64, salt: u32) -> u32 {
    let mut x = u64::from(seed) ^ clock.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ u64::from(salt).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 30;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    (x ^ (x >> 31)) as u32
}

fn unit(h: u32) -> f32 {
    (h >> 8) as f32 / (1u32 << 24) as f32
}

fn surface_target(world: &World, p: IVec3, cfg: &Config) -> bool {
    cfg.targets.contains(&world.get(p)) && world.get(p + IVec3::Y).is_empty()
}

/// Column top near `p` (within 12 cells up or down) holding `want`.
fn column(world: &World, x: i32, z: i32, y: i32, want: impl Fn(IVec3) -> bool) -> Option<IVec3> {
    (-12..=12).rev().map(|dy| IVec3::new(x, y + dy, z)).find(|&p| want(p))
}

/// One fixed step. `at` is the player's cell.
pub fn tick(world: &mut World, at: IVec3) {
    if !world.rules.systems.enabled("magic") || world.ca_view.is_some() {
        return;
    }
    let cfg = &*CONFIG;
    let mut state = std::mem::take(&mut world.taint);
    state.clock = state.clock.wrapping_add(1);
    let mana = world.adventure.mana;
    if let Some(last) = state.last_mana
        && mana < last
    {
        state.flux = (state.flux + (last - mana)).min(cfg.max_flux);
    }
    state.last_mana = Some(mana);
    let mut changed = Vec::new();
    let seed = world.seed;
    let r = cfg.radius.max(0);
    let span = (2 * r + 1) as u32;
    let offset = |h: u32| (h % span) as i32 - r;
    // Flux byproduct: one patch per `flux_per_patch` spent.
    if state.flux >= cfg.flux_per_patch && r > 0 && state.cells.len() < cfg.max_cells {
        let (hx, hz) = (hash(seed, state.clock, 1), hash(seed, state.clock, 2));
        let (x, z) = (at.x + offset(hx), at.z + offset(hz));
        if let Some(p) = column(world, x, z, at.y, |p| surface_target(world, p, cfg))
            && let soil = world.get(p)
            && let Ok(old) = effects::replace(world, p, soil, B::TaintedSoil)
        {
            old.publish_voxel(world, &mut changed);
            state.cells.insert((p.x, p.y, p.z));
            state.flux -= cfg.flux_per_patch;
        }
    }
    if cfg.interval > 0 && state.clock % cfg.interval == 0 {
        state.flux = (state.flux - cfg.flux_decay).max(0.0);
        // Rediscover tainted cells near the player (they persist only as blocks).
        for i in 0..cfg.sample_columns {
            if r == 0 || state.cells.len() >= cfg.max_cells {
                break;
            }
            let (x, z) = (at.x + offset(hash(seed, state.clock, 10 + 2 * i)), at.z + offset(hash(seed, state.clock, 11 + 2 * i)));
            if let Some(p) = column(world, x, z, at.y, |p| world.get(p) == B::TaintedSoil) {
                state.cells.insert((p.x, p.y, p.z));
            }
        }
        let cells: Vec<_> = state.cells.iter().copied().collect();
        for (i, k) in cells.into_iter().enumerate() {
            if world.adventure.dirty_voxels.len() + changed.len() + 2 >= DIRTY_LIMIT {
                break;
            }
            let p = IVec3::new(k.0, k.1, k.2);
            if !world.chunks.contains_key(&super::chunk_coord_from_world_block(p)) {
                continue;
            }
            if world.get(p) != B::TaintedSoil {
                state.cells.remove(&k);
                continue;
            }
            // Cleanup: a touching cleaner block is consumed and the soil is repaired.
            let cleaner = SIDES.iter().copied().chain([IVec3::Y]).map(|d| p + d).find(|&q| {
                let b = world.get(q);
                b == cfg.cleaner || cfg.extra_cleaners.contains(&b)
            });
            if let Some(q) = cleaner {
                let used = world.get(q);
                if let Ok(c) = effects::replace(world, q, used, B::Air) {
                    c.publish_voxel(world, &mut changed);
                    if let Ok(c) = effects::replace(world, p, B::TaintedSoil, cfg.repaired_into) {
                        c.publish_voxel(world, &mut changed);
                        state.cells.remove(&k);
                    }
                }
                continue;
            }
            // Blight: plants growing on tainted soil wither.
            let above = world.get(p + IVec3::Y);
            if cfg.blights.contains(&above)
                && let Ok(c) = effects::replace(world, p + IVec3::Y, above, B::Air)
            {
                c.publish_voxel(world, &mut changed);
            }
            let h = hash(seed, state.clock, 1000 + i as u32);
            let boost = if cfg.max_flux > 0.0 { cfg.flux_spread_bonus * (state.flux / cfg.max_flux) } else { 0.0 };
            if unit(h) >= cfg.spread_chance + boost || state.cells.len() >= cfg.max_cells {
                continue;
            }
            let side = SIDES[(h % 4) as usize];
            let Some(q) = [0, 1, -1].into_iter().map(|dy| p + side + IVec3::Y * dy).find(|&q| surface_target(world, q, cfg)) else {
                continue;
            };
            let soil = world.get(q);
            if let Ok(c) = effects::replace(world, q, soil, B::TaintedSoil) {
                c.publish_voxel(world, &mut changed);
                state.cells.insert((q.x, q.y, q.z));
            }
        }
    }
    world.taint = state;
    world.adventure.dirty_voxels.extend(changed);
}
