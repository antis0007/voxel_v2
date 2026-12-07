//! Sparse heat exchange, finite fuel, and conservative gas transport.
use super::{
    cellular::{admission, changed},
    heat,
    residency::Residency,
    sandbox::ThermalCell,
};
use crate::world::{BlockId as B, World, chunk_coord_from_world_block as chunk};
use glam::IVec3;
use std::collections::HashSet;
const DIRS: [IVec3; 6] = [
    IVec3::Y,
    IVec3::NEG_Y,
    IVec3::X,
    IVec3::NEG_X,
    IVec3::Z,
    IVec3::NEG_Z,
];
const LAVA_MOVE_PERIOD: u64 = 12;
const ACID_MOVE_PERIOD: u64 = 4;

pub(super) fn acid_reaction(block: B) -> Option<&'static engine_core::reaction::Reaction> {
    engine_content::SIM_RULES.reactions().pair(B::SulfuricAcid.sim_byte(), block.sim_byte())
}

fn corrode(
    s: &mut Residency,
    w: &mut World,
    p: IVec3,
    visited: &mut HashSet<IVec3, impl std::hash::BuildHasher>,
    blocks: &mut HashSet<IVec3>,
    chunks: &mut HashSet<IVec3>,
) -> usize {
    use crate::world::effects::{Failure, dry_material_batch};
    use engine_core::material::MaterialId;

    let temperature = |world: &World, cell, block| {
        ((world.sandbox.cell_for(cell, block).temperature + 273.15) * 10.0).round() as u16
    };
    let seed = w.seed
        ^ (p.x as u32).wrapping_mul(0x9e37_79b1)
        ^ (p.y as u32).wrapping_mul(0x85eb_ca77)
        ^ (p.z as u32).wrapping_mul(0xc2b2_ae3d)
        ^ (w.activity.tick / ACID_MOVE_PERIOD) as u32;
    let mut waiting = false;
    // Check the floor first, then the other contacting faces.
    for (face, offset) in DIRS[1..].iter().chain(&DIRS[..1]).copied().enumerate() {
        let q = p + offset;
        let Some((block, _)) = s.read(w, q) else { continue };
        let Some(reaction) = acid_reaction(block) else { continue };
        if !super::cellular::allowed(w, q) {
            continue;
        }
        let conditioned = if reaction.on_second() { temperature(w, q, block) }
            else { temperature(w, p, B::SulfuricAcid) };
        if !reaction.holds(conditioned) {
            continue;
        }
        if !crate::world::factory::forcefield::allows(w, q, block, reaction.needs_containment()) {
            continue;
        }
        let roll = engine_core::hash::hash_u32(seed ^ (face as u32).wrapping_mul(0x27d4_eb2d));
        if !reaction.fires(roll) || !s.prepare(w, &[p, q]) {
            waiting = true;
            continue;
        }
        if w.get(p) != B::SulfuricAcid || w.get(q) != block {
            waiting = true;
            continue;
        }
        let product = |id: MaterialId, original| {
            if id == MaterialId::NONE { original } else { B::from_u32(u32::from(id.0)) }
        };
        let next = [(p, product(reaction.a_into, B::SulfuricAcid)), (q, product(reaction.b_into, block))];
        match dry_material_batch(w, &next, blocks, chunks) {
            Ok(()) => {
                visited.insert(q);
                return 2;
            }
            Err(Failure::Deferred | Failure::Conflict) => waiting = true,
            Err(Failure::Rejected | Failure::NoChange) => {}
        }
    }
    if waiting {
        w.activity.wake(p);
    }
    0
}

/// The legacy world stores one full voxel per cell for these liquids. Move it
/// downhill or from the top of a stack into an empty neighbour that can hold it.
fn liquid_destination(s: &mut Residency, w: &World, p: IVec3, liquid: B, period: u64) -> Result<Option<IVec3>, ()> {
    // A force field that holds liquid is a wall at its edge; no fields, no change.
    let held = |q: IVec3| {
        crate::world::factory::forcefield::blocks(w, p, q, crate::world::factory::forcefield::Filter::Liquid)
    };
    let down = p - IVec3::Y;
    let below = if super::cellular::allowed(w, down) && !held(down) {
        s.read(w, down).ok_or(())?.0
    } else {
        B::Bedrock
    };
    if below == B::Air {
        return Ok(Some(down));
    }
    if s.read(w, p + IVec3::Y).is_none_or(|(b, _)| b == liquid) {
        return Ok(None);
    }
    let sides = [IVec3::X, IVec3::Z, IVec3::NEG_X, IVec3::NEG_Z];
    let rotation = (w.activity.tick / period) as usize;
    let mut level = None;
    let mut waiting = false;
    for i in 0..sides.len() {
        let side = p + sides[(rotation + i) % sides.len()];
        if !s.read(w, side).is_some_and(|(b, _)| b == B::Air)
            || !super::cellular::allowed(w, side)
        {
            continue;
        }
        let landing = side - IVec3::Y;
        if !super::cellular::allowed(w, landing) || held(side) || held(landing) {
            continue;
        }
        if !s.request_for(w, chunk(landing), chunk(p)) {
            waiting = true;
            continue;
        }
        match s.read(w, landing) {
            Some((B::Air, _)) => return Ok(Some(landing)),
            Some((support, _)) if below == liquid && support.is_solid() => {
                level = level.or(Some(side));
            }
            _ => {}
        }
    }
    if level.is_none() && waiting { Err(()) } else { Ok(level) }
}

static QUOTA_TICK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);
static QUOTA_USED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static THERMAL_CELL_QUOTA: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Preference-driven per-tick thermal cell cap; 0 = unlimited (the old path).
pub fn set_thermal_cell_quota(n: u32) {
    THERMAL_CELL_QUOTA.store(n, std::sync::atomic::Ordering::Relaxed);
}

/// Per-tick thermal cell cap from preferences (0 = unlimited, the old path).
pub fn thermal_cell_quota() -> u32 {
    THERMAL_CELL_QUOTA.load(std::sync::atomic::Ordering::Relaxed)
}

/// Fixed per-tick budget applied by `--thermal-step-quota` when no preference quota is set.
pub const THERMAL_STEP_QUOTA_CELLS: u32 = 2048;
static THERMAL_STEP_QUOTA: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Launch flag `--thermal-step-quota` (default off = old path): caps thermal cells at
/// `THERMAL_STEP_QUOTA_CELLS` per fixed tick and turns on the 64 m near-first order.
pub fn set_thermal_step_quota(on: bool) {
    THERMAL_STEP_QUOTA.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub fn thermal_step_quota() -> bool {
    THERMAL_STEP_QUOTA.load(std::sync::atomic::Ordering::Relaxed)
}

/// Cell count given as `--thermal-step-quota <N>` / `=N`; 0 = the fixed default budget.
static THERMAL_STEP_QUOTA_N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Startup `--thermal-step-quota <N>`: N > 0 turns the step quota on with N cells per
/// fixed tick; N = 0 leaves the legacy unbounded path untouched.
pub fn set_thermal_step_quota_cells(n: u32) {
    THERMAL_STEP_QUOTA_N.store(n, std::sync::atomic::Ordering::Relaxed);
    if n > 0 {
        set_thermal_step_quota(true);
    }
}

/// Cells per fixed tick the step-quota flag applies (the given N, else the default).
pub fn thermal_step_quota_cells() -> u32 {
    match THERMAL_STEP_QUOTA_N.load(std::sync::atomic::Ordering::Relaxed) {
        0 => THERMAL_STEP_QUOTA_CELLS,
        n => n,
    }
}

/// Parses the value after `--thermal-step-quota` (`None` = not a number: the bare flag).
pub fn parse_thermal_step_quota_arg(value: &str) -> Option<u32> {
    value.trim().parse::<u32>().ok()
}

/// Quota the stepper obeys: the preference when set, else the step-quota budget when
/// that flag is on, else 0 (unlimited). The stored preference is never rewritten.
pub fn effective_thermal_cell_quota() -> u32 {
    let pref = thermal_cell_quota();
    if pref == 0 && thermal_step_quota() { thermal_step_quota_cells() } else { pref }
}

/// Thermal cells counted in the most recent tick that used the quota.
pub fn thermal_cells_last_tick() -> u32 {
    QUOTA_USED.load(std::sync::atomic::Ordering::Relaxed)
}

static QUOTA_DEFERRED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Thermal cells deferred (re-woken) by the quota in the most recent quota-active tick.
pub fn thermal_cells_deferred() -> u32 {
    QUOTA_DEFERRED.load(std::sync::atomic::Ordering::Relaxed)
}

static KEPT_AWAKE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
fn heat_note_kept_awake() {
    KEPT_AWAKE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}
/// Thermal cells re-recorded by `keepmeltingiceawake` after an air-judged drop (process total).
pub fn melting_ice_kept_awake() -> u64 {
    KEPT_AWAKE.load(std::sync::atomic::Ordering::Relaxed)
}

static IDLE_STAGGER: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
static IDLE_STAGGER_OVERRIDE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static IDLE_STAGGER_SKIPS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Overrides `VOXEL_THERMAL_IDLE_STAGGER` for live profiling, preferences, and dev-panel probes.
pub fn set_thermal_idle_stagger(enabled: bool) {
    IDLE_STAGGER_OVERRIDE.store(if enabled { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
}

/// Opt-in 1-in-4 tick stagger for settled non-fire thermal cells within 2 C of ambient
/// and below phase-change thresholds (`VOXEL_THERMAL_IDLE_STAGGER=1` or
/// `set_thermal_idle_stagger(true)`). Default off.
pub fn thermal_idle_stagger_enabled() -> bool {
    match IDLE_STAGGER_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed) {
        2 => true,
        1 => false,
        _ => *IDLE_STAGGER.get_or_init(|| crate::dev_switches::is("VOXEL_THERMAL_IDLE_STAGGER", "1")),
    }
}

/// Settled thermal cells deferred by the idle-stagger pre-check.
pub fn thermal_idle_stagger_skips() -> u64 {
    IDLE_STAGGER_SKIPS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Zeroes the thermal idle-stagger skip counter for profiling runs.
pub fn reset_thermal_idle_stagger_skips() {
    IDLE_STAGGER_SKIPS.store(0, std::sync::atomic::Ordering::Relaxed);
}

fn below_phase_change(b: B, temp: f32) -> bool {
    let own = heat::of(b);
    if own.fuel > 0.0 && own.ignite_c.is_some_and(|t| temp >= t) {
        return false;
    }
    if own.boil_c.is_some_and(|t| temp >= t) {
        return false;
    }
    if own.melt_c.is_some_and(|t| temp >= t) && (b == B::Ice || b.material().sim.melts_into.is_some()) {
        return false;
    }
    if own.cool_c.is_some_and(|t| temp <= t) && (b == B::Water || b.material().sim.cools_into.is_some()) {
        return false;
    }
    true
}

/// Deterministic single-chunk 4-tick probe exercising `thermal::step` on settled, hot, fire,
/// and above-melt-threshold ice cells under the current `thermal_idle_stagger` setting.
#[derive(Clone, Copy, Debug, Default)]
pub struct ThermalIdleStaggerProbe {
    pub thermal_idle_stagger: bool,
    pub ticks: u64,
    pub settled_skips: u64,
    pub hot_skips: u64,
    pub fire_skips: u64,
    pub phase_skips: u64,
}

pub fn probe_thermal_idle_stagger() -> ThermalIdleStaggerProbe {
    use crate::{
        fluid::VoxelScalePreset,
        world::{ChunkData, WorldType},
    };
    use std::sync::Arc;

    let mut world = World::with_seed(WorldType::Superflat, VoxelScalePreset::OneMeter, 1);
    let mut blocks = Box::new([B::Air; 32 * 32 * 32]);
    let settled = IVec3::new(4, 4, 4);
    let hot = IVec3::new(10, 4, 4);
    let fire = IVec3::new(16, 4, 4);
    let phase = IVec3::new(22, 4, 4);
    blocks[ChunkData::local_index(4, 4, 4)] = B::Stone;
    blocks[ChunkData::local_index(10, 4, 4)] = B::Stone;
    blocks[ChunkData::local_index(16, 4, 4)] = B::Fire;
    blocks[ChunkData::local_index(22, 4, 4)] = B::Ice;
    world.chunks.insert(
        IVec3::ZERO,
        Arc::new(ChunkData {
            blocks,
            light: Default::default(),
            torches: HashSet::new(),
            modified_bounds: None,
            structural_bounds: None,
        }),
    );

    let ambient = world.sandbox.climate.ambient_for(settled, B::Stone);
    world.sandbox.set(settled, ThermalCell { temperature: ambient + 0.5, fuel: 0.0, gas: 0 });
    world.sandbox.set(hot, ThermalCell { temperature: ambient + 50.0, fuel: 0.0, gas: 0 });
    world.sandbox.set(fire, ThermalCell { temperature: 700.0, fuel: 80.0, gas: 0 });
    world.sandbox.set(phase, ThermalCell { temperature: ambient, fuel: 0.0, gas: 0 });

    let mut sources = Residency::default();
    let mut visited = HashSet::new();
    let mut dirty_blocks = HashSet::new();
    let mut dirty_chunks = HashSet::new();
    let (mut settled_skips, mut hot_skips, mut fire_skips, mut phase_skips) = (0, 0, 0, 0);

    for tick in 0..4u64 {
        world.activity.tick = tick;
        for (pos, acc) in [
            (settled, &mut settled_skips),
            (hot, &mut hot_skips),
            (fire, &mut fire_skips),
            (phase, &mut phase_skips),
        ] {
            visited.clear();
            let before = thermal_idle_stagger_skips();
            let _ = step(&mut sources, &mut world, pos, &mut visited, &mut dirty_blocks, &mut dirty_chunks);
            *acc += thermal_idle_stagger_skips().saturating_sub(before);
        }
    }

    ThermalIdleStaggerProbe {
        thermal_idle_stagger: thermal_idle_stagger_enabled(),
        ticks: 4,
        settled_skips,
        hot_skips,
        fire_skips,
        phase_skips,
    }
}

/// Block-light melt A/B: one 1 m ice cell in -1 °C air, stepped alone.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BlockLightMeltProbe {
    pub enabled: bool,
    pub off_melt_ticks: Option<u64>,
    pub lit_melt_ticks: Option<u64>,
    pub lit_again_melt_ticks: Option<u64>,
    pub dark_melt_ticks: Option<u64>,
    /// Ice cell itself dark, lit air (14) on one face: the in-game layout.
    pub face_lit_melt_ticks: Option<u64>,
    /// Torch placed 3 cells above unenrolled ice: cells the edit enrolled and
    /// the melt tick, switch off then on (off never steps the ice).
    pub torch_off_enrolled: u32,
    pub torch_on_enrolled: u32,
    pub torch_off_melt_ticks: Option<u64>,
    pub torch_on_melt_ticks: Option<u64>,
    pub lit_warmed_cells: u32,
    pub dark_warmed_cells: u32,
    pub lit_melted: u32,
}

/// Runs the block-light melt A/B with the switch forced per run, then
/// restores it. Fixed steps, up to 8,000 per run.
pub fn probe_block_light_melt() -> BlockLightMeltProbe {
    let enabled = heat::block_light_melt_enabled();
    let run = |on: bool, light: u8, face: bool| {
        heat::set_block_light_melt(on);
        let (w0, m0) = heat::block_light_melt_counters();
        let ticks = block_light_melt_run(light, face);
        let (w1, m1) = heat::block_light_melt_counters();
        (ticks, w1.saturating_sub(w0), m1.saturating_sub(m0))
    };
    let off = run(false, 14, false);
    let lit = run(true, 14, false);
    let again = run(true, 14, false);
    let dark = run(true, 10, false);
    let face = run(true, 14, true);
    heat::set_block_light_melt(false);
    let torch_off = block_light_torch_run();
    heat::set_block_light_melt(true);
    let torch_on = block_light_torch_run();
    heat::set_block_light_melt(enabled);
    BlockLightMeltProbe {
        enabled,
        off_melt_ticks: off.0,
        lit_melt_ticks: lit.0,
        lit_again_melt_ticks: again.0,
        dark_melt_ticks: dark.0,
        face_lit_melt_ticks: face.0,
        torch_off_enrolled: torch_off.0,
        torch_on_enrolled: torch_on.0,
        torch_off_melt_ticks: torch_off.1,
        torch_on_melt_ticks: torch_on.1,
        lit_warmed_cells: lit.1,
        dark_warmed_cells: dark.1,
        lit_melted: lit.2,
    }
}

/// Warm-substrate melt run with the switch forced for this run only: 3x3 ice
/// at -5 °C on stone held at 25 °C, stone walls and roof (no air face), in a
/// 25 °C climate. Steps the recorded cells, up to 14,400 fixed steps. Returns
/// (first melt tick, ice cells left).
pub fn probe_warm_substrate_melt(on: bool) -> (Option<u64>, u32) {
    probe_warm_substrate_melt_on(on, B::Stone)
}

/// As `probe_warm_substrate_melt` with `ground` as floor, walls and roof, to
/// compare substrate conductivity (e.g. dirt against stone).
pub fn probe_warm_substrate_melt_on(on: bool, ground: B) -> (Option<u64>, u32) {
    probe_warm_substrate_melt_at(on, ground, 25.0)
}

/// As `probe_warm_substrate_melt_on` with the held ground and climate at
/// `ground_c`; at or below 0 °C the switch must add no gain (frozen control).
pub fn probe_warm_substrate_melt_at(on: bool, ground: B, ground_c: f32) -> (Option<u64>, u32) {
    use crate::{
        fluid::VoxelScalePreset,
        world::{ChunkData, WorldType},
    };
    use std::sync::Arc;

    let prev = heat::warm_substrate_enabled();
    heat::set_warm_substrate(on);
    let mut world = World::with_seed(WorldType::Superflat, VoxelScalePreset::OneMeter, 1);
    let mut blocks = Box::new([B::Air; 32 * 32 * 32]);
    let mut ice = Vec::with_capacity(9);
    let mut stone = Vec::new();
    for x in 6..=10 {
        for z in 6..=10 {
            for y in 7..=9 {
                let inner = (7..=9).contains(&x) && (7..=9).contains(&z) && y == 8;
                let p = IVec3::new(x, y, z);
                blocks[ChunkData::local_index(x, y, z)] = if inner { B::Ice } else { ground };
                if inner { ice.push(p) } else { stone.push(p) }
            }
        }
    }
    let data = ChunkData {
        blocks,
        light: Default::default(),
        torches: HashSet::new(),
        modified_bounds: None,
        structural_bounds: None,
    };
    world.chunks.insert(IVec3::ZERO, Arc::new(data));
    world.sandbox.climate = super::climate::Climate::flat(ground_c);
    for &p in &ice {
        world.sandbox.set(p, ThermalCell { temperature: -5.0, fuel: 0.0, gas: 0 });
    }
    let mut sources = Residency::default();
    let (mut visited, mut dirty_blocks, mut dirty_chunks) = (HashSet::new(), HashSet::new(), HashSet::new());
    let mut first = None;
    let left = |world: &World, sources: &Residency| {
        ice.iter().filter(|&&p| matches!(sources.read(world, p), Some((B::Ice, _)))).count() as u32
    };
    for tick in 0..14_400u64 {
        world.activity.tick = tick;
        // Held ground: unrecorded stone reads the 25 °C climate ambient.
        for p in &stone {
            world.sandbox.cells.remove(&super::sandbox::key(*p));
        }
        visited.clear();
        for &p in &ice {
            if world.sandbox.cells.contains_key(&super::sandbox::key(p)) && !visited.contains(&p) {
                let _ = step(&mut sources, &mut world, p, &mut visited, &mut dirty_blocks, &mut dirty_chunks);
            }
        }
        let n = left(&world, &sources);
        if first.is_none() && n < 9 {
            first = Some(tick + 1);
        }
        if n == 0 {
            break;
        }
    }
    let n = left(&world, &sources);
    heat::set_warm_substrate(prev);
    (first, n)
}

fn block_light_melt_run(light: u8, face: bool) -> Option<u64> {
    use crate::{
        fluid::VoxelScalePreset,
        world::{ChunkData, WorldType},
    };
    use std::sync::Arc;

    let mut world = World::with_seed(WorldType::Superflat, VoxelScalePreset::OneMeter, 1);
    let mut blocks = Box::new([B::Air; 32 * 32 * 32]);
    let ice = IVec3::new(8, 8, 8);
    let index = ChunkData::local_index(8, 8, 8);
    blocks[index] = B::Ice;
    let mut data = ChunkData {
        blocks,
        light: Default::default(),
        torches: HashSet::new(),
        modified_bounds: None,
        structural_bounds: None,
    };
    let lit_index = if face { ChunkData::local_index(8, 9, 8) } else { index };
    let _ = data.light.set(lit_index, light & 0x0F);
    world.chunks.insert(IVec3::ZERO, Arc::new(data));
    world.sandbox.climate = super::climate::Climate::flat(-1.0);
    world.sandbox.set(ice, ThermalCell { temperature: -1.0, fuel: 0.0, gas: 0 });
    let mut sources = Residency::default();
    let (mut visited, mut dirty_blocks, mut dirty_chunks) = (HashSet::new(), HashSet::new(), HashSet::new());
    for tick in 0..8_000u64 {
        world.activity.tick = tick;
        visited.clear();
        let _ = step(&mut sources, &mut world, ice, &mut visited, &mut dirty_blocks, &mut dirty_chunks);
        if !matches!(sources.read(&world, ice), Some((B::Ice, _))) {
            return Some(tick + 1);
        }
    }
    None
}

/// Unenrolled ice in -1 C air, torch placed 3 cells above: the edit enrols
/// the lit ice, then only enrolled cells step (as the scheduler does).
fn block_light_torch_run() -> (u32, Option<u64>) {
    use crate::{
        fluid::VoxelScalePreset,
        world::{ChunkData, WorldType},
    };
    use std::sync::Arc;

    let mut world = World::with_seed(WorldType::Superflat, VoxelScalePreset::OneMeter, 1);
    let mut blocks = Box::new([B::Air; 32 * 32 * 32]);
    let ice = IVec3::new(8, 8, 8);
    let torch = IVec3::new(8, 11, 8);
    blocks[ChunkData::local_index(8, 8, 8)] = B::Ice;
    blocks[ChunkData::local_index(8, 11, 8)] = B::Torch;
    let data = ChunkData {
        blocks,
        light: Default::default(),
        torches: HashSet::from([torch]),
        modified_bounds: None,
        structural_bounds: None,
    };
    world.chunks.insert(IVec3::ZERO, Arc::new(data));
    crate::world::block_light::propagate_light(&mut world, torch, 14);
    world.sandbox.climate = super::climate::Climate::flat(-1.0);
    let enrolled = enrol_lit_meltables(&mut world, torch);
    let mut sources = Residency::default();
    let (mut visited, mut dirty_blocks, mut dirty_chunks) = (HashSet::new(), HashSet::new(), HashSet::new());
    for tick in 0..8_000u64 {
        world.activity.tick = tick;
        if !world.sandbox.cells.contains_key(&super::sandbox::key(ice)) {
            return (enrolled, None);
        }
        visited.clear();
        let _ = step(&mut sources, &mut world, ice, &mut visited, &mut dirty_blocks, &mut dirty_chunks);
        if !matches!(sources.read(&world, ice), Some((B::Ice, _))) {
            return (enrolled, Some(tick + 1));
        }
    }
    (enrolled, None)
}

/// Block-light melt (default off, `--thermal-block-light-melt`): an edit that
/// leaves a light source at `p` enrols, at local ambient, each unenrolled ice
/// or `melts_into` solid within 4 cells whose own or face light is 11+, so the
/// scheduler steps it. Bounded: 9^3 cells per edit and `MAX_CELLS`.
pub(super) fn enrol_lit_meltables(w: &mut World, p: IVec3) -> u32 {
    const R: i32 = 4;
    if !heat::block_light_melt_enabled() || !w.get(p).is_light_source() {
        return 0;
    }
    let mut enrolled = 0;
    for y in -R..=R {
        for z in -R..=R {
            for x in -R..=R {
                let q = p + IVec3::new(x, y, z);
                let b = w.get(q);
                if !(b == B::Ice || b.material().sim.melts_into.is_some()) {
                    continue;
                }
                let k = super::sandbox::key(q);
                if w.sandbox.cells.contains_key(&k) || w.sandbox.cells.len() >= super::sandbox::MAX_CELLS {
                    continue;
                }
                let level = |c: IVec3| crate::world::block_light::level_at(w, c);
                let light = DIRS.iter().fold(level(q), |m, &d| m.max(level(q + d)));
                if heat::block_light_gain(heat::of(b), light) <= 0.0 {
                    continue;
                }
                let temperature = w.sandbox.climate.ambient_for(q, b);
                w.sandbox.cells.insert(k, ThermalCell { temperature, fuel: 0.0, gas: 0 });
                w.activity.wake(q);
                enrolled += 1;
            }
        }
    }
    enrolled
}

static COOL_GAS_SKIP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
static COOL_GAS_SKIP_OVERRIDE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static COOL_GAS_SKIPS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Overrides `VOXEL_COOL_GAS_SKIP` for live profiling and dev-panel probes.
pub fn set_cool_gas_skip(enabled: bool) {
    COOL_GAS_SKIP_OVERRIDE.store(if enabled { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
}

/// Opt-in conduction skip for settled smoke/steam within 1 C of local ambient
/// (`VOXEL_COOL_GAS_SKIP=1` or `set_cool_gas_skip(true)`). Default off.
pub fn cool_gas_skip_enabled() -> bool {
    match COOL_GAS_SKIP_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed) {
        2 => true,
        1 => false,
        _ => *COOL_GAS_SKIP.get_or_init(|| crate::dev_switches::is("VOXEL_COOL_GAS_SKIP", "1")),
    }
}

/// Settled smoke/steam cells whose 6-face conduction and ambient relaxation were skipped.
pub fn cool_gas_skips() -> u64 {
    COOL_GAS_SKIPS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Zeroes the cool-gas skip counter for profiling runs.
pub fn reset_cool_gas_skips() {
    COOL_GAS_SKIPS.store(0, std::sync::atomic::Ordering::Relaxed);
}

/// Equivalence probe for `cool_gas_skip`: a cool smoke pocket beside one hot stone cell,
/// stepped with the switch off and then on; `equal` compares final blocks and temperatures.
#[derive(Clone, Copy, Debug, Default)]
pub struct CoolGasSkipProbe {
    pub ticks: u64,
    pub skips: u64,
    pub visited_off: u64,
    pub visited_on: u64,
    pub equal: bool,
}

const COOL_GAS_PROBE_TICKS: u64 = 8;

fn cool_gas_probe_run(skip: bool) -> (Vec<(B, u32)>, u64, u64) {
    use crate::{
        fluid::VoxelScalePreset,
        world::{ChunkData, WorldType},
    };
    use std::sync::Arc;

    let mut world = World::with_seed(WorldType::Superflat, VoxelScalePreset::OneMeter, 1);
    let mut blocks = Box::new([B::Air; 32 * 32 * 32]);
    let hot = IVec3::new(10, 4, 4);
    blocks[ChunkData::local_index(hot.x, hot.y, hot.z)] = B::Stone;
    let mut patch = vec![hot];
    for y in 4..=5 {
        for z in 4..=5 {
            for x in 11..=12 {
                blocks[ChunkData::local_index(x, y, z)] = B::Smoke;
                patch.push(IVec3::new(x, y, z));
            }
        }
    }
    world.chunks.insert(
        IVec3::ZERO,
        Arc::new(ChunkData {
            blocks,
            light: Default::default(),
            torches: HashSet::new(),
            modified_bounds: None,
            structural_bounds: None,
        }),
    );
    let ambient = world.sandbox.climate.ambient_for(hot, B::Stone);
    world.sandbox.set(hot, ThermalCell { temperature: ambient + 50.0, fuel: 0.0, gas: 0 });
    for &p in &patch[1..] {
        let a = world.sandbox.climate.ambient_for(p, B::Smoke);
        world.sandbox.set(p, ThermalCell { temperature: a + 0.25, fuel: 0.0, gas: 8 });
    }

    set_cool_gas_skip(skip);
    let mut sources = Residency::default();
    let mut visited = HashSet::new();
    let mut dirty_blocks = HashSet::new();
    let mut dirty_chunks = HashSet::new();
    let before = cool_gas_skips();
    let mut stepped = 0u64;
    for tick in 0..COOL_GAS_PROBE_TICKS {
        world.activity.tick = tick;
        for &p in &patch {
            visited.clear();
            stepped += 1;
            let _ = step(&mut sources, &mut world, p, &mut visited, &mut dirty_blocks, &mut dirty_chunks);
        }
    }
    let skips = cool_gas_skips().saturating_sub(before);
    let end = patch
        .iter()
        .map(|&p| {
            let b = world.chunks.get(&IVec3::ZERO).map_or(B::Air, |c| c.blocks[ChunkData::local_index(p.x, p.y, p.z)]);
            (b, world.sandbox.cell_for(p, b).temperature.to_bits())
        })
        .collect();
    (end, skips, stepped)
}

/// Runs the gas patch off then on and restores the previous switch state.
pub fn probe_cool_gas_skip() -> CoolGasSkipProbe {
    let previous = cool_gas_skip_enabled();
    let (off, _, visited_off) = cool_gas_probe_run(false);
    let (on, skips, visited_on) = cool_gas_probe_run(true);
    set_cool_gas_skip(previous);
    CoolGasSkipProbe { ticks: COOL_GAS_PROBE_TICKS, skips, visited_off, visited_on, equal: off == on }
}

/// Result of the deterministic thermal quota probe (two ticks, 8 hot cells, quota 5).
#[derive(Clone, Copy, Debug)]
pub struct ThermalQuotaProbe {
    pub quota: u32,
    pub cells: u32,
    pub used_first: u32,
    pub deferred_first: u32,
    pub pending_after_first: u32,
    pub used_second: u32,
    pub deferred_second: u32,
    pub equal: bool,
    /// Near-priority run (forced on, focus on the first cell, 6-cell radius), tick 0:
    /// near cells stepped, outer cells stepped, outer rotated out, outer share deferred.
    pub near_first: [u64; 4],
    /// Near-priority run end temperatures match on a second run.
    pub near_equal: bool,
    /// Ticks the report-only step timer published during the probe runs.
    pub timed_ticks: u64,
    /// The live per-tick timer (last, peak, timed ticks) was put back after the probe.
    pub timer_restored: bool,
}

const QUOTA_PROBE_CELLS: i32 = 8;
const QUOTA_PROBE_LIMIT: u32 = 5;

const NEAR_PROBE_RADIUS: i32 = 6;

/// Runs the quota probe with near priority forced on and focus on the first cell;
/// returns end temperatures and the tick-0 near/outer counter deltas.
fn thermal_near_probe_run() -> (Vec<u32>, [u64; 4]) {
    let saved_focus = NEAR_FOCUS.lock().ok().and_then(|f| *f);
    set_near_focus(IVec3::new(2, 4, 4), NEAR_PROBE_RADIUS);
    NEAR_FORCE.with(|f| f.set(true));
    let before = thermal_near_priority_counters();
    let (end, _, first) = thermal_quota_probe_run_with(true);
    NEAR_FORCE.with(|f| f.set(false));
    if let Ok(mut f) = NEAR_FOCUS.lock() {
        *f = saved_focus;
    }
    let d = [
        first.0.saturating_sub(before.0),
        first.1.saturating_sub(before.1),
        first.2.saturating_sub(before.2),
        first.3.saturating_sub(before.3),
    ];
    (end, d)
}

fn thermal_quota_probe_run() -> (Vec<u32>, [u32; 5]) {
    let (end, c, _) = thermal_quota_probe_run_with(false);
    (end, c)
}

fn thermal_quota_probe_run_with(near: bool) -> (Vec<u32>, [u32; 5], (u64, u64, u64, u64)) {
    use crate::{
        fluid::VoxelScalePreset,
        world::{ChunkData, WorldType},
    };
    use std::sync::{atomic::Ordering::Relaxed, Arc};

    let mut world = World::with_seed(WorldType::Superflat, VoxelScalePreset::OneMeter, 1);
    let mut blocks = Box::new([B::Air; 32 * 32 * 32]);
    let cells: Vec<IVec3> = (0..QUOTA_PROBE_CELLS).map(|i| IVec3::new(2 + i * 3, 4, 4)).collect();
    for &p in &cells {
        blocks[ChunkData::local_index(p.x, p.y, p.z)] = B::Stone;
    }
    world.chunks.insert(
        IVec3::ZERO,
        Arc::new(ChunkData {
            blocks,
            light: Default::default(),
            torches: HashSet::new(),
            modified_bounds: None,
            structural_bounds: None,
        }),
    );
    for &p in &cells {
        let ambient = world.sandbox.climate.ambient_for(p, B::Stone);
        world.sandbox.set(p, ThermalCell { temperature: ambient + 60.0, fuel: 0.0, gas: 0 });
    }
    set_thermal_cell_quota(QUOTA_PROBE_LIMIT);
    QUOTA_TICK.store(u64::MAX, Relaxed);
    let mut sources = Residency::default();
    let mut visited = HashSet::new();
    let mut dirty_blocks = HashSet::new();
    let mut dirty_chunks = HashSet::new();
    // Tick 0 steps every cell in order; the quota defers the tail and re-wakes it.
    world.activity.tick = 0;
    for &p in &cells {
        visited.clear();
        let _ = step(&mut sources, &mut world, p, &mut visited, &mut dirty_blocks, &mut dirty_chunks);
    }
    let used_first = QUOTA_USED.load(Relaxed);
    let deferred_first = QUOTA_DEFERRED.load(Relaxed);
    let near_first = thermal_near_priority_counters();
    let pending = u32::try_from(world.activity.pending()).unwrap_or(u32::MAX);
    // Tick 1 runs the deferred tail in the same order; the quota is tick-keyed.
    // The near-priority run steps every cell again, since its deferrals differ.
    world.activity.tick = 1;
    let tail = if near { &cells[..] } else { &cells[QUOTA_PROBE_LIMIT as usize..] };
    for &p in tail {
        visited.clear();
        let _ = step(&mut sources, &mut world, p, &mut visited, &mut dirty_blocks, &mut dirty_chunks);
    }
    let used_second = QUOTA_USED.load(Relaxed);
    let deferred_second = QUOTA_DEFERRED.load(Relaxed);
    let end = cells.iter().map(|&p| world.sandbox.cell_for(p, B::Stone).temperature.to_bits()).collect();
    (end, [used_first, deferred_first, pending, used_second, deferred_second], near_first)
}

/// Runs the quota probe twice and restores the quota and its counters.
pub fn probe_thermal_quota() -> ThermalQuotaProbe {
    use std::sync::atomic::Ordering::Relaxed;
    let saved = (thermal_cell_quota(), QUOTA_TICK.load(Relaxed), QUOTA_USED.load(Relaxed), QUOTA_DEFERRED.load(Relaxed));
    // The probe runs with the quota on, so the step timer runs; keep its live values apart.
    let timer = (
        STEP_TIME_TICK.load(Relaxed),
        STEP_TIME_NS_ACC.load(Relaxed),
        STEP_TIME_US_LAST.load(Relaxed),
        STEP_TIME_US_PEAK.load(Relaxed),
        STEP_TIME_TICKS.load(Relaxed),
    );
    STEP_TIME_TICK.store(u64::MAX, Relaxed);
    STEP_TIME_NS_ACC.store(0, Relaxed);
    STEP_TIME_TICKS.store(0, Relaxed);
    let (a, c) = thermal_quota_probe_run();
    let (b, _) = thermal_quota_probe_run();
    let (na, near_first) = thermal_near_probe_run();
    let (nb, _) = thermal_near_probe_run();
    let timed_ticks = STEP_TIME_TICKS.load(Relaxed);
    STEP_TIME_TICK.store(timer.0, Relaxed);
    STEP_TIME_NS_ACC.store(timer.1, Relaxed);
    STEP_TIME_US_LAST.store(timer.2, Relaxed);
    STEP_TIME_US_PEAK.store(timer.3, Relaxed);
    STEP_TIME_TICKS.store(timer.4, Relaxed);
    let timer_restored = thermal_step_us() == (timer.2, timer.3, timer.4);
    set_thermal_cell_quota(saved.0);
    QUOTA_TICK.store(saved.1, Relaxed);
    QUOTA_USED.store(saved.2, Relaxed);
    QUOTA_DEFERRED.store(saved.3, Relaxed);
    ThermalQuotaProbe {
        quota: QUOTA_PROBE_LIMIT,
        cells: QUOTA_PROBE_CELLS as u32,
        used_first: c[0],
        deferred_first: c[1],
        pending_after_first: c[2],
        used_second: c[3],
        deferred_second: c[4],
        equal: a == b,
        near_first,
        near_equal: na == nb,
        timed_ticks,
        timer_restored,
    }
}

fn over_quota(w: &World) -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    // Per-tick slot the near-priority check just counted as stepped (cleared on every call).
    let near_slot = NEAR_SLOT.with(std::cell::Cell::take);
    let limit = effective_thermal_cell_quota();
    // System `fixed_step_sim_quota` (default off): every 120 Hz step gets the same thermal cap.
    let limit = if w.rules.systems.enabled("fixed_step_sim_quota") {
        let fixed = super::world::FIXED_STEP_SIM_OPS as u32;
        if limit == 0 { fixed } else { limit.min(fixed) }
    } else {
        limit
    };
    if limit == 0 {
        return false;
    }
    if QUOTA_TICK.swap(w.activity.tick, Relaxed) != w.activity.tick {
        QUOTA_USED.store(0, Relaxed);
        QUOTA_DEFERRED.store(0, Relaxed);
    }
    // Phase-priority cells hold a reserved share: they still count toward the
    // quota (so general conduction gets less) but are never deferred by it.
    if PHASE_RESERVE_ACTIVE.with(std::cell::Cell::get) {
        if QUOTA_USED.load(Relaxed) >= limit {
            PHASE_RESERVE_SAVED.fetch_add(1, Relaxed);
        }
        QUOTA_USED.fetch_add(1, Relaxed);
        return false;
    }
    // Callers re-wake a skipped cell, so it stays in the active set and runs on a
    // later tick in the same activity order; the count is tick-keyed, never timed.
    if QUOTA_USED.load(Relaxed) >= limit {
        QUOTA_DEFERRED.fetch_add(1, Relaxed);
        // The cap deferred a cell the near-priority check counted as stepped: move it to the
        // per-tick deferred slot so last-tick near + far never exceeds the quota.
        if let Some(c) = near_slot.and_then(|s| NEAR_TICK_CUR.get(s)) {
            let _ = c.fetch_update(Relaxed, Relaxed, |v| v.checked_sub(1));
            bump_near_tick(2);
        }
        return true;
    }
    QUOTA_USED.fetch_add(1, Relaxed);
    false
}

/// True when the last completed near-priority tick stepped at most the effective quota.
pub fn thermal_near_last_tick_within_quota() -> bool {
    let (near, far, _) = thermal_near_priority_last_tick();
    let q = effective_thermal_cell_quota();
    q == 0 || near.saturating_add(far) <= q
}

/// Launch flag `--thermal-near-priority`, read once (default off = old quota order).
fn near_priority_flag() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FLAG.get_or_init(|| std::env::args().skip(1).any(|a| a == "--thermal-near-priority"))
        || NEAR_FORCE.with(std::cell::Cell::get)
        || thermal_step_quota()
}

thread_local! {
    /// Set only inside the quota probe to run the near-priority path without the flag.
    static NEAR_FORCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Per-tick stepped slot (0 near, 1 far) set by `near_priority_defers` for `over_quota`.
    static NEAR_SLOT: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// Outer cells step on one tick in this many (seeded by cell, indexed by tick).
const NEAR_PRIORITY_OUTER_STRIDE: u64 = 4;
static NEAR_FOCUS: std::sync::Mutex<Option<(IVec3, i32)>> = std::sync::Mutex::new(None);
static NEAR_STEPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static OUTER_STEPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static OUTER_ROTATED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static OUTER_SHARE_DEFERRED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Player cell and near radius in cells (64 m) for the near-priority quota.
pub(super) fn set_near_focus(center: IVec3, radius: i32) {
    if let Ok(mut f) = NEAR_FOCUS.lock() {
        *f = Some((center, radius.max(0)));
    }
}

/// Totals since launch: (near stepped, outer stepped, outer rotated out, outer share deferred).
pub fn thermal_near_priority_counters() -> (u64, u64, u64, u64) {
    use std::sync::atomic::Ordering::Relaxed;
    (NEAR_STEPPED.load(Relaxed), OUTER_STEPPED.load(Relaxed), OUTER_ROTATED.load(Relaxed), OUTER_SHARE_DEFERRED.load(Relaxed))
}

/// Per-tick near-priority counts [near stepped, far stepped, far deferred]: the tick being
/// filled and the last completed tick (keyed by `activity.tick`, never timed).
static NEAR_TICK_KEY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);
static NEAR_TICK_CUR: [std::sync::atomic::AtomicU32; 3] = [const { std::sync::atomic::AtomicU32::new(0) }; 3];
static NEAR_TICK_LAST: [std::sync::atomic::AtomicU32; 3] = [const { std::sync::atomic::AtomicU32::new(0) }; 3];

/// Moves `cur` into `last` and zeroes `cur` the first time `tick` is seen.
fn roll_near_tick_counts(
    key: &std::sync::atomic::AtomicU64,
    cur: &[std::sync::atomic::AtomicU32; 3],
    last: &[std::sync::atomic::AtomicU32; 3],
    tick: u64,
) {
    use std::sync::atomic::Ordering::Relaxed;
    if key.swap(tick, Relaxed) != tick {
        for (c, l) in cur.iter().zip(last.iter()) {
            l.store(c.swap(0, Relaxed), Relaxed);
        }
    }
}

fn bump_near_tick(slot: usize) {
    if let Some(c) = NEAR_TICK_CUR.get(slot) {
        c.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Last completed tick under the near-priority quota: (near stepped, far stepped, far deferred).
pub fn thermal_near_priority_last_tick() -> (u32, u32, u32) {
    use std::sync::atomic::Ordering::Relaxed;
    (NEAR_TICK_LAST[0].load(Relaxed), NEAR_TICK_LAST[1].load(Relaxed), NEAR_TICK_LAST[2].load(Relaxed))
}

/// Self-check of the per-tick rollover on local counters: counts stay in the tick that
/// made them, a new tick publishes them once, and a repeated tick does not re-publish.
pub fn thermal_near_tick_roll_check() -> bool {
    use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
    let key = AtomicU64::new(u64::MAX);
    let cur = [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)];
    let last = [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)];
    roll_near_tick_counts(&key, &cur, &last, 7);
    cur[0].fetch_add(3, Relaxed);
    cur[2].fetch_add(1, Relaxed);
    roll_near_tick_counts(&key, &cur, &last, 7);
    let same_tick_kept = cur[0].load(Relaxed) == 3 && last[0].load(Relaxed) == 0;
    roll_near_tick_counts(&key, &cur, &last, 8);
    let published = last[0].load(Relaxed) == 3 && last[1].load(Relaxed) == 0 && last[2].load(Relaxed) == 1;
    let cleared = cur.iter().all(|c| c.load(Relaxed) == 0);
    same_tick_kept && published && cleared
}

/// Near bucket test on |p - focus|: a cube of `radius` cells (the `--thermal-near-priority`
/// order), or the 64 m squared-distance sphere when `--thermal-step-quota` is on.
fn near_bucket_contains(d: IVec3, radius: i32, sphere: bool) -> bool {
    if sphere {
        let (x, y, z, r) = (i64::from(d.x), i64::from(d.y), i64::from(d.z), i64::from(radius));
        x * x + y * y + z * z <= r * r
    } else {
        d.x <= radius && d.y <= radius && d.z <= radius
    }
}

/// Self-check of the near bucket: a 64-cell cube corner is near only in cube mode,
/// an on-axis cell at the radius is near in both.
pub fn thermal_step_quota_sphere_check() -> bool {
    let r = 64;
    near_bucket_contains(IVec3::splat(r), r, false)
        && !near_bucket_contains(IVec3::splat(r), r, true)
        && near_bucket_contains(IVec3::new(r, 0, 0), r, true)
        && !near_bucket_contains(IVec3::new(r + 1, 0, 0), r, true)
}

/// Step-quota far window: (tick it was built for, sorted far cells allowed to step).
static FAR_WINDOW: std::sync::Mutex<(u64, Vec<IVec3>)> = std::sync::Mutex::new((u64::MAX, Vec::new()));
static FAR_WINDOW_LEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Picks `budget` keys of the sorted `far` list from the tick-seeded cursor (wrapping), sorted.
/// Selects the window's sorted ranks in O(n) instead of sorting every far key each tick;
/// keys are unique, so the window equals `far_window_pick_sorted` (checked in the probe).
fn far_window_pick(far: &mut [IVec3], tick: u64, budget: usize) -> Vec<IVec3> {
    let len = far.len();
    if len == 0 || budget == 0 {
        return Vec::new();
    }
    let take = len.min(budget);
    let start = ((tick % len as u64) as usize).wrapping_mul(budget % len) % len;
    let end = start + take;
    let mut chosen = far_rank_range(far, start, end.min(len));
    if end > len {
        chosen.extend(far_rank_range(far, 0, end - len));
    }
    chosen.sort_unstable_by_key(|q| (q.x, q.y, q.z));
    chosen
}

/// Keys whose sorted rank lies in `a..b` (unsorted), via two partial selections.
fn far_rank_range(far: &mut [IVec3], a: usize, b: usize) -> Vec<IVec3> {
    if a >= b || b > far.len() {
        return Vec::new();
    }
    let key = |q: &IVec3| (q.x, q.y, q.z);
    if a > 0 {
        far.select_nth_unstable_by_key(a, key);
    }
    let Some(rest) = far.get_mut(a..) else {
        return Vec::new();
    };
    let n = b - a;
    if n < rest.len() {
        rest.select_nth_unstable_by_key(n, key);
    }
    rest.get(..n).map(<[IVec3]>::to_vec).unwrap_or_default()
}

/// Reference full-sort window (the previous per-tick path), kept for the probe check.
fn far_window_pick_sorted(far: &mut [IVec3], tick: u64, budget: usize) -> Vec<IVec3> {
    far.sort_unstable_by_key(|q| (q.x, q.y, q.z));
    let len = far.len();
    if len == 0 || budget == 0 {
        return Vec::new();
    }
    let take = len.min(budget);
    let start = ((tick % len as u64) as usize).wrapping_mul(budget % len) % len;
    let mut chosen: Vec<IVec3> = (0..take).filter_map(|i| far.get((start + i) % len).copied()).collect();
    chosen.sort_unstable_by_key(|q| (q.x, q.y, q.z));
    chosen
}

/// Flag `--thermal-step-quota` only: builds this tick's far window from the sandbox cells
/// outside the 64 m sphere, half the quota wide, walked from a tick-seeded cursor.
pub(super) fn refresh_far_window(w: &World, center: IVec3, radius: i32) {
    if !thermal_step_quota() {
        return;
    }
    let mut far: Vec<IVec3> = w
        .sandbox
        .cells
        .keys()
        .map(|&(x, y, z)| IVec3::new(x, y, z))
        .filter(|&q| !near_bucket_contains((q - center).abs(), radius, true))
        .collect();
    let near = w.sandbox.cells.len().saturating_sub(far.len()) as u32;
    let budget = far_window_budget(effective_thermal_cell_quota(), near);
    FAR_WINDOW_NEAR.store(near, std::sync::atomic::Ordering::Relaxed);
    FAR_WINDOW_BUDGET.store(budget, std::sync::atomic::Ordering::Relaxed);
    let chosen = far_window_pick(&mut far, w.activity.tick, budget as usize);
    FAR_WINDOW_LEN.store(chosen.len() as u32, std::sync::atomic::Ordering::Relaxed);
    if let Ok(mut f) = FAR_WINDOW.lock() {
        *f = (w.activity.tick, chosen);
    }
}

/// Some(in window) when the step quota is on and a window exists for this or the previous
/// tick; None = use the hash stride (the old near-priority order).
fn far_window_contains(tick: u64, p: IVec3) -> Option<bool> {
    if !thermal_step_quota() {
        return None;
    }
    let f = FAR_WINDOW.lock().ok()?;
    (f.0 == tick || f.0.wrapping_add(1) == tick)
        .then(|| f.1.binary_search_by_key(&(p.x, p.y, p.z), |q| (q.x, q.y, q.z)).is_ok())
}

/// Far cells in the most recent step-quota window.
pub fn thermal_far_window_len() -> u32 {
    FAR_WINDOW_LEN.load(std::sync::atomic::Ordering::Relaxed)
}

static FAR_WINDOW_NEAR: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static FAR_WINDOW_BUDGET: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Far window width: half the quota, shrunk so the cells inside 64 m keep the slots they
/// need first, but never below an eighth of the quota so far cells keep rotating.
fn far_window_budget(quota: u32, near: u32) -> u32 {
    let half = quota.div_ceil(2);
    let floor = (quota / 8).min(half);
    half.min(quota.saturating_sub(near)).max(floor)
}

/// Most recent step-quota window: (sandbox cells inside 64 m, far window budget).
pub fn thermal_far_window_near_budget() -> (u32, u32) {
    use std::sync::atomic::Ordering::Relaxed;
    (FAR_WINDOW_NEAR.load(Relaxed), FAR_WINDOW_BUDGET.load(Relaxed))
}

/// Self-check of the near reserve: no near cells keeps half the quota for far cells,
/// many near cells shrink it to the 1/8 floor, a partial load leaves the rest.
pub fn thermal_far_window_budget_check() -> bool {
    far_window_budget(2048, 0) == 1024
        && far_window_budget(2048, 5000) == 256
        && far_window_budget(2048, 1500) == 548
        && far_window_budget(0, 10) == 0
}

/// Self-check of the cursor walk: 8 far keys, budget 4: consecutive ticks pick disjoint
/// halves that together cover every key, and the same tick picks the same window.
pub fn thermal_far_window_check() -> bool {
    let keys: Vec<IVec3> = (0..8).map(|i| IVec3::new(7 - i, 0, i)).collect();
    let a = far_window_pick(&mut keys.clone(), 10, 4);
    let b = far_window_pick(&mut keys.clone(), 11, 4);
    let again = far_window_pick(&mut keys.clone(), 10, 4);
    let disjoint = a.iter().all(|q| !b.contains(q));
    let covered = keys.iter().all(|q| a.contains(q) || b.contains(q));
    // Partial selection must match the full-sort window on scrambled keys, wrap included.
    let scrambled: Vec<IVec3> = (0..37).map(|i: i32| IVec3::new((i * 17) % 37 - 18, (i * 5) % 3, (i * 11) % 7)).collect();
    let same = [(0u64, 8usize), (3, 8), (4, 10), (9, 37), (2, 50), (5, 1), (36, 36)].iter().all(|&(t, n)| {
        far_window_pick(&mut scrambled.clone(), t, n) == far_window_pick_sorted(&mut scrambled.clone(), t, n)
    });
    a.len() == 4 && b.len() == 4 && disjoint && covered && a == again && same
}

/// Flag `--thermal-near-priority` with a non-zero quota (default off): cells within
/// 64 m of the player use the whole quota; outer cells step only on their
/// round-robin tick (cell hash + tick) and only while half the quota is unspent,
/// so near cells keep the other half. Deferred cells are re-woken by the caller.
/// Returns true when `p` must wait for a later tick. Counts are tick-keyed, never timed.
fn near_priority_defers(w: &World, p: IVec3) -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    NEAR_SLOT.with(|s| s.set(None));
    if !near_priority_flag() || effective_thermal_cell_quota() == 0 || PHASE_RESERVE_ACTIVE.with(std::cell::Cell::get) {
        return false;
    }
    let Some((center, radius)) = NEAR_FOCUS.lock().ok().and_then(|f| *f) else {
        return false;
    };
    roll_near_tick_counts(&NEAR_TICK_KEY, &NEAR_TICK_CUR, &NEAR_TICK_LAST, w.activity.tick);
    if near_bucket_contains((p - center).abs(), radius, thermal_step_quota()) {
        NEAR_STEPPED.fetch_add(1, Relaxed);
        bump_near_tick(0);
        NEAR_SLOT.with(|s| s.set(Some(0)));
        return false;
    }
    let h = (p.x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (p.y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ (p.z as u64).wrapping_mul(0x1656_67B1_9E37_79F9);
    // Step quota on: the sorted far-key window from the tick cursor replaces the hash stride.
    let rotated_out = match far_window_contains(w.activity.tick, p) {
        Some(inside) => !inside,
        None => h.wrapping_add(w.activity.tick) % NEAR_PRIORITY_OUTER_STRIDE != 0,
    };
    if rotated_out {
        OUTER_ROTATED.fetch_add(1, Relaxed);
        bump_near_tick(2);
        return true;
    }
    let tick_matches = QUOTA_TICK.load(Relaxed) == w.activity.tick;
    if tick_matches && QUOTA_USED.load(Relaxed) >= effective_thermal_cell_quota().div_ceil(2) {
        OUTER_SHARE_DEFERRED.fetch_add(1, Relaxed);
        bump_near_tick(2);
        return true;
    }
    OUTER_STEPPED.fetch_add(1, Relaxed);
    bump_near_tick(1);
    NEAR_SLOT.with(|s| s.set(Some(1)));
    false
}

pub(super) fn step_acid(
    s: &mut Residency,
    w: &mut World,
    p: IVec3,
    visited: &mut HashSet<IVec3, impl std::hash::BuildHasher>,
    blocks: &mut HashSet<IVec3>,
    chunks: &mut HashSet<IVec3>,
) -> usize {
    let phase =((p.x ^ p.y ^ p.z) as u64 & 1) * 2;
    if w.activity.tick % ACID_MOVE_PERIOD != phase {
        w.activity.wake(p);
        return 0;
    }
    if near_priority_defers(w, p) || over_quota(w) {
        w.activity.wake(p);
        return 0;
    }
    let mut ready = true;
    for offset in DIRS {
        let q = p + offset;
        if super::cellular::allowed(w, q) {
            ready &= s.request_for(w, chunk(q), chunk(p));
        }
    }
    if !ready {
        w.activity.wake(p);
        return 0;
    }
    let q = match liquid_destination(s, w, p, B::SulfuricAcid, ACID_MOVE_PERIOD) {
        Ok(Some(q)) => q,
        Ok(None) => return corrode(s, w, p, visited, blocks, chunks),
        Err(()) => { w.activity.wake(p); return 0; }
    };
    if !admission(w, p, q) || !s.prepare(w, &[p, q])
        || crate::world::effects::dry_material_batch(w, &[(p, B::Air), (q, B::SulfuricAcid)], blocks, chunks)
            .is_err()
    {
        w.activity.wake(p);
        return 0;
    }
    visited.insert(q);
    2
}

/// Set by the chunk scheduler while stepping a far chunk on its off tick
/// (`set_thermal_far_half_rate`); thermal steps defer to the next tick.
pub(super) static FAR_SKIP_CHUNK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static WARM_ICE_SCANNED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static WARM_ICE_ENROLLED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static WARM_ICE_EDIT_ENROLLED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Session rule `warm_ice_edit_enrol` (default off, not saved): edited ice
/// joins the thermal set on the next fixed step instead of waiting for the scan.
static WARM_ICE_EDIT_ENROL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn warm_ice_edit_enrol() -> bool {
    WARM_ICE_EDIT_ENROL.load(std::sync::atomic::Ordering::Relaxed)
}
pub fn set_warm_ice_edit_enrol(on: bool) {
    WARM_ICE_EDIT_ENROL.store(on, std::sync::atomic::Ordering::Relaxed);
}
static WARM_ICE_FRONT_ENROLLED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Session switch `melt_front_enrol` (default off, not saved); the world system
/// of the same id in `assets/systems.ron` also turns it on for one world.
static MELT_FRONT_ENROL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn melt_front_enrol() -> bool {
    MELT_FRONT_ENROL.load(std::sync::atomic::Ordering::Relaxed)
}
pub fn set_melt_front_enrol(on: bool) {
    MELT_FRONT_ENROL.store(on, std::sync::atomic::Ordering::Relaxed);
}
/// Cells sampled and ice cells enrolled by the `warm_ice_melts` scan since
/// start, then ice cells enrolled by `warm_ice_edit_enrol` edits, then ice
/// cells enrolled by the `melt_front_enrol` melt front.
pub fn warm_ice_counters() -> (u64, u64, u64, u64) {
    use std::sync::atomic::Ordering::Relaxed;
    (
        WARM_ICE_SCANNED.load(Relaxed),
        WARM_ICE_ENROLLED.load(Relaxed),
        WARM_ICE_EDIT_ENROLLED.load(Relaxed),
        WARM_ICE_FRONT_ENROLLED.load(Relaxed),
    )
}
/// Rule `melt_front_enrol`: the ice cell at `p` just melted; enrol its ice face
/// neighbours in fixed order (-x,+x,-y,+y,-z,+z) so the body melts inward.
/// Each enrolment counts against `thermal_cell_quota`; stops once it is spent.
fn enrol_melt_front(s: &mut Residency, w: &mut World, p: IVec3, melt: f32) {
    use std::sync::atomic::Ordering::Relaxed;
    const FRONT: [IVec3; 6] = [IVec3::NEG_X, IVec3::X, IVec3::NEG_Y, IVec3::Y, IVec3::NEG_Z, IVec3::Z];
    for d in FRONT {
        let q = p + d;
        if !matches!(s.read(w, q), Some((B::Ice, _))) {
            continue;
        }
        if w.sandbox.cells.contains_key(&super::sandbox::key(q)) {
            continue;
        }
        if over_quota(w) {
            break;
        }
        if enrol_ice_cell(s, w, q, melt) {
            WARM_ICE_FRONT_ENROLLED.fetch_add(1, Relaxed);
        }
    }
}
/// Gives resident warm ice at `p` a thermal cell at its melt point and a wake.
fn enrol_ice_cell(s: &mut Residency, w: &mut World, p: IVec3, melt: f32) -> bool {
    if !matches!(s.read(w, p), Some((B::Ice, _))) {
        return false;
    }
    if w.sandbox.cells.contains_key(&super::sandbox::key(p)) || w.sandbox.climate.ambient_for(p, B::Ice) <= melt {
        return false;
    }
    // Settled ice sat at or below its melt point; it starts there and warms
    // toward the air (an ambient cell would count as settled and be dropped).
    if !w.sandbox.set(p, ThermalCell { temperature: melt, ..ThermalCell::default() }) {
        return false;
    }
    w.activity.wake(p);
    true
}
/// Rule `warm_ice_edit_enrol`: enrol the edited cell `p` and its six
/// neighbours when they are ice in air above the melt point.
pub(super) fn enrol_edited_ice(s: &mut Residency, w: &mut World, p: IVec3) {
    use std::sync::atomic::Ordering::Relaxed;
    let melt = heat::of(B::Ice).melt_c.unwrap_or(0.0);
    for q in std::iter::once(p).chain(DIRS.iter().map(|&d| p + d)) {
        if enrol_ice_cell(s, w, q, melt) {
            WARM_ICE_EDIT_ENROLLED.fetch_add(1, Relaxed);
        }
    }
}
/// Cells sampled per fixed step by the `warm_ice_melts` scan.
const WARM_ICE_SAMPLES: u32 = 64;
/// Rule `warm_ice_melts`: settled ice from a loaded chunk has no thermal cell, so
/// the scheduler never steps it. Sample a few cells within `radius` blocks of
/// `center` by a tick-seeded hash and give warm resident ice a cell and a wake;
/// conduction then wakes the rest of the body.
pub(super) fn enrol_warm_ice(s: &mut Residency, w: &mut World, center: IVec3, radius: i32) {
    use std::sync::atomic::Ordering::Relaxed;
    let radius = radius.max(1);
    let span = (radius * 2 + 1) as u64;
    let tick = w.activity.tick;
    let melt = heat::of(B::Ice).melt_c.unwrap_or(0.0);
    for i in 0..u64::from(WARM_ICE_SAMPLES) {
        let mut h = tick.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ i.wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
        h ^= h >> 31;
        h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        h ^= h >> 29;
        let axis = |shift: u32| ((h >> shift) % span) as i32 - radius;
        let p = center + IVec3::new(axis(0), axis(21), axis(42));
        WARM_ICE_SCANNED.fetch_add(1, Relaxed);
        if enrol_ice_cell(s, w, p, melt) {
            WARM_ICE_ENROLLED.fetch_add(1, Relaxed);
        }
    }
}
static SHADED_ICE_WOKEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Ice cells enrolled by the shaded ice wake since start.
pub fn shaded_ice_woken() -> u64 {
    SHADED_ICE_WOKEN.load(std::sync::atomic::Ordering::Relaxed)
}
/// Switch `--thermal-shaded-ice-wake` (default off): visit 64 cells of the box
/// of `radius` around `center` in an order from a hash of (tick, chunk of
/// `center`). Ice whose local ambient is above its melt point and that touches
/// a ground face or unlit air warmer than its melt point gets a thermal cell
/// and a wake; no sky exposure is needed. Counts against `thermal_cell_quota`.
pub(super) fn wake_shaded_ice(s: &mut Residency, w: &mut World, center: IVec3, radius: i32) -> u32 {
    use std::sync::atomic::Ordering::Relaxed;
    // Warm-substrate melt (default off) wakes ice on warm ground faces only.
    let shaded_on = heat::shaded_ice_wake_enabled();
    if !shaded_on && !heat::warm_substrate_enabled() {
        return 0;
    }
    let radius = radius.clamp(1, 128);
    let span = (radius * 2 + 1) as u64;
    let c = chunk(center);
    let chunk_hash = (c.x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (c.y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ (c.z as u64).wrapping_mul(0x1656_67B1_9E37_79F9);
    let tick = w.activity.tick;
    let melt = heat::of(B::Ice).melt_c.unwrap_or(0.0);
    let mut enrolled = 0u32;
    for i in 0..u64::from(WARM_ICE_SAMPLES) {
        let mut h = chunk_hash ^ tick.wrapping_mul(0xD6E8_FEB8_6659_FD93) ^ i.wrapping_mul(0xA24B_AED4_963E_E407);
        h ^= h >> 31;
        h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        h ^= h >> 29;
        let axis = |shift: u32| ((h >> shift) % span) as i32 - radius;
        let p = center + IVec3::new(axis(0), axis(21), axis(42));
        if !matches!(s.read(w, p), Some((B::Ice, _))) {
            continue;
        }
        if w.sandbox.cells.contains_key(&super::sandbox::key(p)) {
            continue;
        }
        if w.sandbox.climate.ambient_for(p, B::Ice) <= melt.max(0.0) {
            continue;
        }
        let mut warm_face = false;
        for d in DIRS {
            let q = p + d;
            let Some((nb, _)) = s.read(w, q) else { continue };
            let hq = heat::of(nb);
            let shaded = shaded_on && hq.air && !w.sandbox.climate.sun_reaches(q);
            if (heat::ground_contact(hq) || shaded) && w.sandbox.cell_for(q, nb).temperature > melt {
                warm_face = true;
                break;
            }
        }
        if !warm_face {
            continue;
        }
        if over_quota(w) {
            break;
        }
        if enrol_ice_cell(s, w, p, melt) {
            enrolled += 1;
            SHADED_ICE_WOKEN.fetch_add(1, Relaxed);
        }
    }
    enrolled
}
/// One 1 m ice cell buried in stone (no air face) in a 25 °C climate, wake
/// switch off or on for this run only. Returns (melt tick, enrolled tick, melted
/// into water). Fixed steps, up to 6,000 thermal steps.
pub fn probe_shaded_ice_wake(on: bool) -> (Option<u64>, Option<u64>, bool) {
    shaded_ice_probe(on, ShadedScene::Buried)
}
/// One 1 m ice cell in open air under a stone roof two cells up (no ground
/// face, shaded air only) in a 25 °C climate; same reply as
/// `probe_shaded_ice_wake`.
pub fn probe_shaded_overhang_ice_wake(on: bool) -> (Option<u64>, Option<u64>, bool) {
    shaded_ice_probe(on, ShadedScene::Overhang)
}
/// A 2x2x2 ice block resting on a stone floor under a stone roof (ground faces
/// below, shaded air on the sides) in a 25 °C climate. Returns (tick of full
/// liquefaction, tick the last cell was enrolled, every cell turned to water).
/// Fixed steps, up to 12,000 thermal steps.
pub fn probe_shaded_floor_block_ice_wake(on: bool) -> (Option<u64>, Option<u64>, bool) {
    shaded_ice_probe(on, ShadedScene::FloorBlock)
}
/// One 1 m ice cell buried in stone with a single air cell above it (one warm
/// air face) in a 25 °C climate, shaded wake on; same reply as
/// `probe_shaded_ice_wake`. The exposed-face film must leave it unchanged.
pub fn probe_one_face_ice_melt() -> (Option<u64>, Option<u64>, bool) {
    shaded_ice_probe(true, ShadedScene::OneFace)
}
#[derive(Clone, Copy, PartialEq)]
enum ShadedScene {
    Buried,
    Overhang,
    FloorBlock,
    OneFace,
}
fn shaded_ice_probe(on: bool, scene: ShadedScene) -> (Option<u64>, Option<u64>, bool) {
    if scene == ShadedScene::FloorBlock {
        return shaded_floor_block_probe(on);
    }
    let overhang = scene == ShadedScene::Overhang;
    use crate::{
        fluid::VoxelScalePreset,
        world::{ChunkData, WorldType},
    };
    use std::sync::Arc;

    let prev = heat::shaded_ice_wake_enabled();
    heat::set_shaded_ice_wake(on);
    let mut world = World::with_seed(WorldType::Superflat, VoxelScalePreset::OneMeter, 1);
    let mut blocks = Box::new([B::Air; 32 * 32 * 32]);
    let ice = IVec3::new(8, 8, 8);
    if overhang {
        for dx in -2..=2 {
            for dz in -2..=2 {
                blocks[ChunkData::local_index(8 + dx, 10, 8 + dz)] = B::Stone;
            }
        }
    } else {
        for dx in -2..=2 {
            for dy in -2..=2 {
                for dz in -2..=2 {
                    blocks[ChunkData::local_index(8 + dx, 8 + dy, 8 + dz)] = B::Stone;
                }
            }
        }
    }
    if scene == ShadedScene::OneFace {
        blocks[ChunkData::local_index(8, 9, 8)] = B::Air;
    }
    blocks[ChunkData::local_index(8, 8, 8)] = B::Ice;
    world.chunks.insert(
        IVec3::ZERO,
        Arc::new(ChunkData {
            blocks,
            light: Default::default(),
            torches: HashSet::new(),
            modified_bounds: None,
            structural_bounds: None,
        }),
    );
    world.sandbox.climate = super::climate::Climate::flat(25.0);
    let mut sources = Residency::default();
    let (mut visited, mut dirty_blocks, mut dirty_chunks) = (HashSet::new(), HashSet::new(), HashSet::new());
    let (mut melt_tick, mut enrolled_tick, mut melted_into_water) = (None, None, false);
    for tick in 0..6_000u64 {
        world.activity.tick = tick;
        if enrolled_tick.is_none() {
            wake_shaded_ice(&mut sources, &mut world, ice, 1);
            if world.sandbox.cells.contains_key(&super::sandbox::key(ice)) {
                enrolled_tick = Some(tick);
            }
        }
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    let q = ice + IVec3::new(dx, dy, dz);
                    if world.sandbox.cells.contains_key(&super::sandbox::key(q)) {
                        visited.clear();
                        let _ = step(&mut sources, &mut world, q, &mut visited, &mut dirty_blocks, &mut dirty_chunks);
                    }
                }
            }
        }
        if !matches!(sources.read(&world, ice), Some((B::Ice, _))) {
            melt_tick = Some(tick + 1);
            melted_into_water = matches!(sources.read(&world, ice), Some((B::Water, _)));
            break;
        }
    }
    heat::set_shaded_ice_wake(prev);
    (melt_tick, enrolled_tick, melted_into_water)
}
fn shaded_floor_block_probe(on: bool) -> (Option<u64>, Option<u64>, bool) {
    use crate::{
        fluid::VoxelScalePreset,
        world::{ChunkData, WorldType},
    };
    use std::sync::Arc;

    let prev = heat::shaded_ice_wake_enabled();
    heat::set_shaded_ice_wake(on);
    let mut world = World::with_seed(WorldType::Superflat, VoxelScalePreset::OneMeter, 1);
    let mut blocks = Box::new([B::Air; 32 * 32 * 32]);
    for x in 5..=12 {
        for z in 5..=12 {
            blocks[ChunkData::local_index(x, 7, z)] = B::Stone;
            blocks[ChunkData::local_index(x, 11, z)] = B::Stone;
        }
    }
    let mut ice = Vec::with_capacity(8);
    for x in 8..=9 {
        for y in 8..=9 {
            for z in 8..=9 {
                blocks[ChunkData::local_index(x, y, z)] = B::Ice;
                ice.push(IVec3::new(x, y, z));
            }
        }
    }
    world.chunks.insert(
        IVec3::ZERO,
        Arc::new(ChunkData {
            blocks,
            light: Default::default(),
            torches: HashSet::new(),
            modified_bounds: None,
            structural_bounds: None,
        }),
    );
    world.sandbox.climate = super::climate::Climate::flat(25.0);
    let center = IVec3::new(8, 8, 8);
    let mut sources = Residency::default();
    let (mut visited, mut dirty_blocks, mut dirty_chunks) = (HashSet::new(), HashSet::new(), HashSet::new());
    let (mut melt_tick, mut enrolled_tick, mut all_water) = (None, None, false);
    for tick in 0..12_000u64 {
        world.activity.tick = tick;
        if enrolled_tick.is_none() {
            wake_shaded_ice(&mut sources, &mut world, center, 2);
            let pending = ice.iter().any(|&p| {
                matches!(sources.read(&world, p), Some((B::Ice, _)))
                    && !world.sandbox.cells.contains_key(&super::sandbox::key(p))
            });
            if !pending {
                enrolled_tick = Some(tick);
            }
        }
        for dx in -1..=2 {
            for dy in -1..=2 {
                for dz in -1..=2 {
                    let q = center + IVec3::new(dx, dy, dz);
                    if world.sandbox.cells.contains_key(&super::sandbox::key(q)) {
                        visited.clear();
                        let _ = step(&mut sources, &mut world, q, &mut visited, &mut dirty_blocks, &mut dirty_chunks);
                    }
                }
            }
        }
        if !ice.iter().any(|&p| matches!(sources.read(&world, p), Some((B::Ice, _)))) {
            melt_tick = Some(tick + 1);
            all_water = ice.iter().all(|&p| matches!(sources.read(&world, p), Some((B::Water, _))));
            break;
        }
    }
    heat::set_shaded_ice_wake(prev);
    (melt_tick, enrolled_tick, all_water)
}
/// Session switch `ambient_ice_sweep` (default off, not saved); the world system
/// of the same id in `assets/systems.ron` also turns it on for one world.
static AMBIENT_ICE_SWEEP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static SWEEP_ENROLLED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub fn ambient_ice_sweep() -> bool {
    AMBIENT_ICE_SWEEP.load(std::sync::atomic::Ordering::Relaxed)
}
pub fn set_ambient_ice_sweep(on: bool) {
    AMBIENT_ICE_SWEEP.store(on, std::sync::atomic::Ordering::Relaxed);
}
/// Half-width of the 96-cell box the `ambient_ice_sweep` visits around the player.
pub(super) const AMBIENT_ICE_SWEEP_RADIUS: i32 = 48;
/// Rule `ambient_ice_sweep`: visit 64 cells of the box of `radius` around
/// `center` in an order from a hash of (world seed, tick). Ice with an open
/// (air) face in air above its melt point gets a thermal cell and a wake, as
/// the melt front does; each enrolment counts against `thermal_cell_quota`.
pub(super) fn sweep_ambient_ice(s: &mut Residency, w: &mut World, center: IVec3, radius: i32) -> u32 {
    use std::sync::atomic::Ordering::Relaxed;
    let radius = radius.clamp(1, 128);
    let span = (radius * 2 + 1) as u64;
    let seed = u64::from(w.seed).wrapping_mul(0xA24B_AED4_963E_E407);
    let tick = w.activity.tick;
    let melt = heat::of(B::Ice).melt_c.unwrap_or(0.0);
    let mut enrolled = 0u32;
    for i in 0..u64::from(WARM_ICE_SAMPLES) {
        let mut h = seed ^ tick.wrapping_mul(0x9FB2_1C65_1E98_DF25) ^ i.wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
        h ^= h >> 31;
        h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        h ^= h >> 29;
        let axis = |shift: u32| ((h >> shift) % span) as i32 - radius;
        let p = center + IVec3::new(axis(0), axis(21), axis(42));
        if !matches!(s.read(w, p), Some((B::Ice, _))) {
            continue;
        }
        if !DIRS.iter().any(|&d| s.read(w, p + d).is_some_and(|(nb, _)| heat::of(nb).air)) {
            continue;
        }
        if w.sandbox.climate.ambient_open(p, B::Ice, true) <= melt.max(0.0) {
            continue;
        }
        if w.sandbox.cells.contains_key(&super::sandbox::key(p)) {
            continue;
        }
        if over_quota(w) {
            break;
        }
        if enrol_ice_cell(s, w, p, melt) {
            enrolled += 1;
            SWEEP_ENROLLED.fetch_add(1, Relaxed);
        }
    }
    enrolled
}
static FROZEN_CELLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static FREEZE_TICKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static FREEZE_LAST_TICK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static FREEZE_ENROLLED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Rule `freeze_surface_water` counters since start: open water cells turned
/// to ice, fixed steps in which open water stepped, and cells enrolled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FreezeStats {
    pub frozen_cells: u64,
    pub freeze_ticks: u64,
    pub enrolled: u64,
    /// Ice cells enrolled by the `ambient_ice_sweep` since start.
    pub sweep_enrolled: u64,
}
pub fn freeze_stats() -> FreezeStats {
    use std::sync::atomic::Ordering::Relaxed;
    FreezeStats {
        frozen_cells: FROZEN_CELLS.load(Relaxed),
        freeze_ticks: FREEZE_TICKS.load(Relaxed),
        enrolled: FREEZE_ENROLLED.load(Relaxed),
        sweep_enrolled: SWEEP_ENROLLED.load(Relaxed),
    }
}
/// Columns sampled and new records allowed per fixed step by `enrol_cold_water`.
const COLD_WATER_COLUMNS: u64 = 64;
const COLD_WATER_ENROL_CAP: u32 = 256;
/// Rule `freeze_surface_water`: settled water has no thermal cell, so it never
/// steps. Sample columns within `radius` of `center` by a seed-and-tick hash,
/// find the top non-air block, and give open water under air colder than its
/// `cool_c` a record and a wake. At most 256 records per step.
pub(super) fn enrol_cold_water(s: &mut Residency, w: &mut World, center: IVec3, radius: i32) -> u32 {
    use std::sync::atomic::Ordering::Relaxed;
    if !heat::freeze_surface_water_enabled() {
        return 0;
    }
    let Some(cool) = heat::of(B::Water).cool_c else { return 0 };
    let radius = radius.clamp(1, 128);
    let span = (radius * 2 + 1) as u64;
    let seed = u64::from(w.seed).wrapping_mul(0xD6E8_FEB8_6659_FD93);
    let tick = w.activity.tick;
    let mut enrolled = 0u32;
    for i in 0..COLD_WATER_COLUMNS {
        if enrolled >= COLD_WATER_ENROL_CAP {
            break;
        }
        let mut h = seed ^ tick.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ i.wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
        h ^= h >> 31;
        h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        h ^= h >> 29;
        let x = center.x + ((h % span) as i32 - radius);
        let z = center.z + (((h >> 32) % span) as i32 - radius);
        for y in (center.y - radius..=center.y + radius).rev() {
            let p = IVec3::new(x, y, z);
            match s.read(w, p) {
                Some((B::Air, _)) | None => continue,
                Some((B::Water, _)) => {
                    // A surface hit enrols its aligned 4x4 patch at the same
                    // height, so a pond can reach the 256-record cap in one step.
                    let (bx, bz) = (x - x.rem_euclid(4), z - z.rem_euclid(4));
                    for (dx, dz) in (0..16).map(|k| (k % 4, k / 4)) {
                        if enrolled >= COLD_WATER_ENROL_CAP {
                            break;
                        }
                        let q = IVec3::new(bx + dx, y, bz + dz);
                        if enrol_cold_water_cell(s, w, q, cool) {
                            enrolled += 1;
                            FREEZE_ENROLLED.fetch_add(1, Relaxed);
                        }
                    }
                    break;
                }
                Some(_) => break,
            }
        }
    }
    enrolled
}
/// One open water cell under air colder than `cool`, with no record yet,
/// gets a record and a wake.
fn enrol_cold_water_cell(s: &mut Residency, w: &mut World, q: IVec3, cool: f32) -> bool {
    if !matches!(s.read(w, q), Some((B::Water, _)))
        || !matches!(s.read(w, q + IVec3::Y), Some((B::Air, _)))
        || w.sandbox.cells.contains_key(&super::sandbox::key(q))
        || w.sandbox.climate.ambient_c(q + IVec3::Y) >= cool
    {
        return false;
    }
    let c = w.sandbox.cell_for(q, B::Water);
    if w.sandbox.set(q, c) {
        w.activity.wake(q);
        return true;
    }
    false
}
/// Records one `enrol_cold_water` step adds on a 32x32 open pond at -15 °C
/// in a scratch superflat chunk; the cap holds this at 256 or below.
fn probe_cold_water_pond() -> u32 {
    use crate::{
        fluid::VoxelScalePreset,
        world::{ChunkData, WorldType},
    };
    use std::sync::Arc;

    let mut world = World::with_seed(WorldType::Superflat, VoxelScalePreset::OneMeter, 1);
    let mut blocks = Box::new([B::Air; 32 * 32 * 32]);
    for x in 0..32 {
        for z in 0..32 {
            if let Some(b) = blocks.get_mut(ChunkData::local_index(x, 8, z)) {
                *b = B::Water;
            }
        }
    }
    world.chunks.insert(
        IVec3::ZERO,
        Arc::new(ChunkData {
            blocks,
            light: Default::default(),
            torches: HashSet::new(),
            modified_bounds: None,
            structural_bounds: None,
        }),
    );
    world.sandbox.climate = super::climate::Climate::flat(-15.0);
    let mut sources = Residency::default();
    world.activity.tick = 0;
    enrol_cold_water(&mut sources, &mut world, IVec3::new(16, 8, 16), 16)
}
/// Result of `probe_cold_water_freeze`: one full water cell under open air
/// (or under stone when `covered`) in -15 °C air, enrolled by `enrol_cold_water`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ColdWaterFreezeProbe {
    pub ticks_run: u64,
    pub enrolled: bool,
    pub freeze_ticks: Option<u64>,
    pub frozen: bool,
    /// Records one enrol step added on a 32x32 open pond (capped at 256).
    pub pond_first_step_enrolled: u32,
}
/// Scratch superflat chunk with one water cell; runs the cold-water enrol and
/// the thermal step on its cells for up to `max_ticks` steps. The caller owns
/// the switch; step counts only, no clock.
pub fn probe_cold_water_freeze(covered: bool, max_ticks: u64) -> ColdWaterFreezeProbe {
    use crate::{
        fluid::VoxelScalePreset,
        world::{ChunkData, WorldType},
    };
    use std::sync::Arc;

    let mut world = World::with_seed(WorldType::Superflat, VoxelScalePreset::OneMeter, 1);
    let mut blocks = Box::new([B::Air; 32 * 32 * 32]);
    let water = IVec3::new(8, 8, 8);
    blocks[ChunkData::local_index(8, 8, 8)] = B::Water;
    if covered {
        blocks[ChunkData::local_index(8, 9, 8)] = B::Stone;
    }
    world.chunks.insert(
        IVec3::ZERO,
        Arc::new(ChunkData {
            blocks,
            light: Default::default(),
            torches: HashSet::new(),
            modified_bounds: None,
            structural_bounds: None,
        }),
    );
    world.sandbox.climate = super::climate::Climate::flat(-15.0);
    let mut sources = Residency::default();
    let (mut visited, mut dirty_blocks, mut dirty_chunks) = (HashSet::new(), HashSet::new(), HashSet::new());
    let mut out = ColdWaterFreezeProbe { pond_first_step_enrolled: probe_cold_water_pond(), ..Default::default() };
    for tick in 0..max_ticks.min(200_000) {
        world.activity.tick = tick;
        out.ticks_run = tick + 1;
        if !out.enrolled {
            // Radius 0 clamps to 1: every sampled column is near the cell.
            enrol_cold_water(&mut sources, &mut world, water, 0);
            out.enrolled = world.sandbox.cells.contains_key(&super::sandbox::key(water));
        }
        if world.sandbox.cells.contains_key(&super::sandbox::key(water)) {
            visited.clear();
            let _ = step(&mut sources, &mut world, water, &mut visited, &mut dirty_blocks, &mut dirty_chunks);
        }
        if matches!(sources.read(&world, water), Some((B::Ice, _))) {
            out.freeze_ticks = Some(tick + 1);
            out.frozen = true;
            break;
        }
    }
    out
}
/// Result of `probe_cold_water_pond_freeze`: a 24x24 open pond (576 cells,
/// more than one step's 256-record cap) at -15 °C, enrolled and stepped.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ColdPondFreezeProbe {
    pub cells: u32,
    pub ticks_run: u64,
    /// Most records one enrol step added (the cap holds this at 256 or below).
    pub max_enrolled_per_step: u32,
    /// Step on which every pond cell had a record, if reached.
    pub all_enrolled_tick: Option<u64>,
    pub frozen: u32,
    pub first_freeze_tick: Option<u64>,
    pub last_freeze_tick: Option<u64>,
}
/// Scratch superflat chunk with a 24x24 pond at y 8; each step runs the
/// cold-water enrol, then the thermal step on every pond cell with a record,
/// until all are ice or `max_ticks`. The caller owns the switch; no clock.
pub fn probe_cold_water_pond_freeze(max_ticks: u64) -> ColdPondFreezeProbe {
    use crate::{
        fluid::VoxelScalePreset,
        world::{ChunkData, WorldType},
    };
    use std::sync::Arc;

    const SIDE: i32 = 24;
    let mut world = World::with_seed(WorldType::Superflat, VoxelScalePreset::OneMeter, 1);
    let mut blocks = Box::new([B::Air; 32 * 32 * 32]);
    let mut pond = Vec::with_capacity((SIDE * SIDE) as usize);
    for x in 4..4 + SIDE {
        for z in 4..4 + SIDE {
            if let Some(b) = blocks.get_mut(ChunkData::local_index(x, 8, z)) {
                *b = B::Water;
                pond.push(IVec3::new(x, 8, z));
            }
        }
    }
    world.chunks.insert(
        IVec3::ZERO,
        Arc::new(ChunkData {
            blocks,
            light: Default::default(),
            torches: HashSet::new(),
            modified_bounds: None,
            structural_bounds: None,
        }),
    );
    world.sandbox.climate = super::climate::Climate::flat(-15.0);
    let mut sources = Residency::default();
    let (mut visited, mut dirty_blocks, mut dirty_chunks) = (HashSet::new(), HashSet::new(), HashSet::new());
    let mut out = ColdPondFreezeProbe { cells: pond.len() as u32, ..Default::default() };
    let center = IVec3::new(4 + SIDE / 2, 8, 4 + SIDE / 2);
    for tick in 0..max_ticks.min(100_000) {
        world.activity.tick = tick;
        out.ticks_run = tick + 1;
        if out.all_enrolled_tick.is_none() {
            let n = enrol_cold_water(&mut sources, &mut world, center, SIDE / 2);
            out.max_enrolled_per_step = out.max_enrolled_per_step.max(n);
        }
        let mut frozen = 0u32;
        let mut recorded = 0u32;
        for &q in &pond {
            if matches!(sources.read(&world, q), Some((B::Ice, _))) {
                frozen += 1;
                continue;
            }
            if world.sandbox.cells.contains_key(&super::sandbox::key(q)) {
                recorded += 1;
                visited.clear();
                let _ = step(&mut sources, &mut world, q, &mut visited, &mut dirty_blocks, &mut dirty_chunks);
            }
        }
        if out.all_enrolled_tick.is_none() && recorded + frozen >= out.cells {
            out.all_enrolled_tick = Some(tick + 1);
        }
        if frozen > 0 && out.first_freeze_tick.is_none() {
            out.first_freeze_tick = Some(tick + 1);
        }
        out.frozen = frozen;
        if frozen >= out.cells {
            out.last_freeze_tick = Some(tick + 1);
            break;
        }
    }
    out
}
/// Result of `probe_warm_ice_melt`: one ice block placed the way a save load
/// does (no thermal cell) in 25 °C air, enrolled by the `warm_ice_melts` scan.
#[derive(Clone, Copy, Debug, Default)]
pub struct WarmIceMeltProbe {
    pub ticks_run: u64,
    pub enrolled: bool,
    pub enrolled_tick: Option<u64>,
    pub temp_c_at_400: Option<f32>,
    pub melt_ticks: Option<u64>,
    pub melted_into_water: bool,
}

/// Scratch superflat chunk with settled ice; runs the warm-ice scan and the
/// thermal step on its cells for up to 4,000 thermal steps.
pub fn probe_warm_ice_melt() -> WarmIceMeltProbe {
    probe_warm_ice_melt_air(0.0, 0.0)
}

/// As `probe_warm_ice_melt` with the flat climate's fixed-step wind and rain
/// shares set (each 0..1), for the weather air-film A/B.
pub fn probe_warm_ice_melt_air(wind: f32, rain: f32) -> WarmIceMeltProbe {
    probe_warm_ice_melt_air_roofed(wind, rain, false)
}

/// As `probe_warm_ice_melt_air`; `roofed` puts a stone block on top of the ice
/// so rain cannot reach its top face.
pub fn probe_warm_ice_melt_air_roofed(wind: f32, rain: f32, roofed: bool) -> WarmIceMeltProbe {
    probe_warm_ice_melt_air_sheltered(wind, rain, roofed, false, false)
}

/// `thermal_wind_convection` A/B: one open 1 m ice cell in 25 °C dry air with
/// the rule set on a scratch world only, at fixed-step wind share `wind`.
/// Restores the live rule mirror afterwards. Fixed steps, no wall clock.
pub fn probe_wind_convection_ice_melt(wind: f32, rule_on: bool) -> WarmIceMeltProbe {
    let prev = heat::thermal_wind_convection_enabled();
    let out = probe_warm_ice_melt_air_sheltered(wind, 0.0, false, false, rule_on);
    heat::set_thermal_wind_convection(prev);
    out
}

/// As `probe_wind_convection_ice_melt` with the rule on and the ice below the
/// weather line (a cave): wind must not reach it, so it melts as in calm air.
pub fn probe_wind_convection_ice_melt_cave(wind: f32) -> WarmIceMeltProbe {
    let prev = heat::thermal_wind_convection_enabled();
    let out = probe_warm_ice_melt_air_sheltered(wind, 0.0, false, true, true);
    heat::set_thermal_wind_convection(prev);
    out
}

/// As `probe_wind_convection_ice_melt` with the rule on and a stone roof on the
/// ice's top face: the roof blocks rain only, so wind still stirs the side faces.
pub fn probe_wind_convection_ice_melt_roofed(wind: f32) -> WarmIceMeltProbe {
    let prev = heat::thermal_wind_convection_enabled();
    let out = probe_warm_ice_melt_air_sheltered(wind, 0.0, true, false, true);
    heat::set_thermal_wind_convection(prev);
    out
}

/// Cold-air shedding A/B (`--thermal-cold-air-shedding`): one open 1 m ice
/// cell in 25 °C calm air with shedding forced `on`/off and air relax off.
/// Returns (melt tick, shed faces during this run). Restores both switches.
pub fn probe_cold_air_shed_ice_melt(on: bool) -> (Option<u64>, u32) {
    let (prev_shed, prev_relax) = (heat::cold_air_shed_mode(), heat::air_relax_enabled());
    heat::set_cold_air_shed(on);
    heat::set_air_relax(false);
    let before = heat::cold_air_shed_faces();
    let out = probe_warm_ice_melt_air_sheltered(0.0, 0.0, false, false, false);
    let faces = heat::cold_air_shed_faces().wrapping_sub(before);
    heat::restore_cold_air_shed_mode(prev_shed);
    heat::set_air_relax(prev_relax);
    (out.melt_ticks, faces)
}

/// Wet-melt ramp A/B (`--thermal-wet-melt-ramp`): one open 1 m ice cell in
/// 25 °C calm air with the ramp forced `on`/off. Returns (melt tick, boosted
/// air faces during this run). Restores the switch. Fixed steps only.
pub fn probe_wet_melt_ramp_ice_melt(on: bool) -> (Option<u64>, u32) {
    let prev = heat::thermal_wet_melt_ramp_enabled();
    heat::set_thermal_wet_melt_ramp(on);
    let before = heat::thermal_wet_melt_ramp_faces();
    let out = probe_warm_ice_melt_air_sheltered(0.0, 0.0, false, false, false);
    let faces = heat::thermal_wet_melt_ramp_faces().wrapping_sub(before);
    heat::set_thermal_wet_melt_ramp(prev);
    (out.melt_ticks, faces)
}

/// Wet-melt ramp A/B in wind (`--thermal-wet-melt-ramp`): the same open 1 m
/// ice cell in 25 °C air with 6 m/s wind under the wind rule, so the
/// weather-film branch carries the ramp. Returns (melt tick, boosted faces).
pub fn probe_wet_melt_ramp_ice_melt_windy(on: bool) -> (Option<u64>, u32) {
    let (prev, prev_wind) = (heat::thermal_wet_melt_ramp_enabled(), heat::thermal_wind_convection_enabled());
    heat::set_thermal_wet_melt_ramp(on);
    let before = heat::thermal_wet_melt_ramp_faces();
    let out = probe_warm_ice_melt_air_sheltered(6.0, 0.0, false, false, true);
    let faces = heat::thermal_wet_melt_ramp_faces().wrapping_sub(before);
    heat::set_thermal_wet_melt_ramp(prev);
    heat::set_thermal_wind_convection(prev_wind);
    (out.melt_ticks, faces)
}

/// Wet-melt ramp A/B in rain (`--thermal-wet-melt-ramp`): the same open 1 m
/// ice cell in 25 °C calm air under 1.0 rain with the rain-melt rule on, so
/// the rain-film branch carries the ramp on the top face. Restores switches.
pub fn probe_wet_melt_ramp_ice_melt_rainy(on: bool) -> (Option<u64>, u32) {
    let (prev, prev_rain) = (heat::thermal_wet_melt_ramp_enabled(), heat::rain_melt_enabled());
    heat::set_thermal_wet_melt_ramp(on);
    heat::set_rain_melt(true);
    let before = heat::thermal_wet_melt_ramp_faces();
    let out = probe_warm_ice_melt_air_sheltered(0.0, 1.0, false, false, false);
    let faces = heat::thermal_wet_melt_ramp_faces().wrapping_sub(before);
    heat::set_thermal_wet_melt_ramp(prev);
    heat::set_rain_melt(prev_rain);
    (out.melt_ticks, faces)
}

/// Corner boost A/B (`thermal_ice_corner_boost`): melt ticks of the one-face
/// buried ice and of the open ice block at 25 °C with the boost forced `on`/off.
/// Returns (one-face melt tick, open-block melt tick, boosted cell steps).
/// Restores the override. Fixed steps only.
pub fn probe_ice_corner_boost(on: bool) -> (Option<u64>, Option<u64>, u32) {
    let prev = heat::ice_corner_boost_force();
    heat::set_ice_corner_boost_force(Some(on));
    let before = heat::ice_corner_boosted_steps();
    let (one_face, _, _) = probe_one_face_ice_melt();
    let open = probe_warm_ice_melt_air_sheltered(0.0, 0.0, false, false, false);
    let steps = heat::ice_corner_boosted_steps().wrapping_sub(before);
    heat::set_ice_corner_boost_force(prev);
    (one_face, open.melt_ticks, steps)
}

/// Corner boost A/B on a five-face block: one 1 m ice cell in 25 °C calm air
/// with a stone cell on top (five warm-air faces), boost forced `on`/off.
/// Returns (melt tick, boosted cell steps). Restores the override.
pub fn probe_ice_corner_boost_five_face(on: bool) -> (Option<u64>, u32) {
    let prev = heat::ice_corner_boost_force();
    heat::set_ice_corner_boost_force(Some(on));
    let before = heat::ice_corner_boosted_steps();
    let out = probe_warm_ice_melt_air_sheltered(0.0, 0.0, true, false, false);
    let steps = heat::ice_corner_boosted_steps().wrapping_sub(before);
    heat::set_ice_corner_boost_force(prev);
    (out.melt_ticks, steps)
}

/// Session override for `--ice-condensation-melt`: 0 = launch flag, 1 = off, 2 = on.
static ICE_CONDENSATION_OVERRIDE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Air faces that delivered a condensation gain (session total; 0 while off).
static ICE_CONDENSATION_FACES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Condensation latent share, degC per second per degC above 0 C per exposed
/// air face, before dividing by heat capacity.
pub const ICE_CONDENSATION_K: f32 = 0.05;

/// Launch flag `--ice-condensation-melt`, read once (default off).
pub fn ice_condensation_melt_flag() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FLAG.get_or_init(|| std::env::args().skip(1).any(|a| a == "--ice-condensation-melt"))
}

pub fn ice_condensation_melt_enabled() -> bool {
    match ICE_CONDENSATION_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed) {
        0 => ice_condensation_melt_flag(),
        v => v == 2,
    }
}

pub fn ice_condensation_faces() -> u32 {
    ICE_CONDENSATION_FACES.load(std::sync::atomic::Ordering::Relaxed)
}

/// Session toggle for `/gamerule iceCondensation` (not saved): `Some` forces the
/// condensation term on/off, `None` returns to the launch flag.
pub fn set_ice_condensation_melt(force: Option<bool>) {
    let v = match force {
        None => 0,
        Some(false) => 1,
        Some(true) => 2,
    };
    ICE_CONDENSATION_OVERRIDE.store(v, std::sync::atomic::Ordering::Relaxed);
}

/// Fixed-step condensation gain for ice: `K * max(ambient, 0) * faces * STEP / capacity`.
/// Zero for non-finite input, no faces or air at or below 0 C. Pure.
pub fn ice_condensation_gain_c(ambient_c: f32, air_faces: u32, capacity: f32) -> f32 {
    if !ambient_c.is_finite() || air_faces == 0 {
        return 0.0;
    }
    let faces = air_faces.min(6) as f32;
    ICE_CONDENSATION_K * (ambient_c - 0.0).max(0.0) * faces * super::STEP_SECONDS / capacity.max(0.25)
}

/// Condensation A/B: one open 1 m ice cell in 25 C calm air with the switch
/// forced `on`/off. Returns (melt tick, condensation faces during the run).
/// Restores the session override. Fixed steps, no wall clock.
pub fn probe_condensation_ice_melt(on: bool) -> (Option<u64>, u32) {
    probe_condensation_ice_melt_case(on, false)
}

/// Face-count control for the condensation A/B: the same 25 C ice cell with a
/// stone roof (5 air faces instead of 6), so each step's gain is 5/6 of the
/// open case. Returns (melt tick, condensation faces during the run).
pub fn probe_condensation_ice_melt_roofed(on: bool) -> (Option<u64>, u32) {
    probe_condensation_ice_melt_case(on, true)
}

fn probe_condensation_ice_melt_case(on: bool, roofed: bool) -> (Option<u64>, u32) {
    let prev = ICE_CONDENSATION_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed);
    ICE_CONDENSATION_OVERRIDE.store(if on { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
    let before = ice_condensation_faces();
    let out = probe_warm_ice_melt_air_sheltered(0.0, 0.0, roofed, false, false);
    let faces = ice_condensation_faces().wrapping_sub(before);
    ICE_CONDENSATION_OVERRIDE.store(prev, std::sync::atomic::Ordering::Relaxed);
    (out.melt_ticks, faces)
}

/// As `probe_warm_ice_melt_air`, with the climate reporting the ice below the
/// weather line (a cave): wind and rain must not stir its film.
pub fn probe_warm_ice_melt_air_cave(wind: f32, rain: f32) -> WarmIceMeltProbe {
    probe_warm_ice_melt_air_sheltered(wind, rain, false, true, false)
}

fn probe_warm_ice_melt_air_sheltered(wind: f32, rain: f32, roofed: bool, cave: bool, wind_rule: bool) -> WarmIceMeltProbe {
    probe_warm_ice_melt_air_walled(wind, rain, roofed, cave, wind_rule, false)
}

/// Cold-air shedding trapped control: the ice sits at the bottom of a 1 m
/// stone well (stone below and on every side of the ice and of the air cell
/// above it), so the chilled air has no open lateral/downward neighbour and
/// must not shed. Returns (melt tick, shed faces during this run).
pub fn probe_cold_air_shed_ice_melt_well(on: bool) -> (Option<u64>, u32) {
    let (prev_shed, prev_relax) = (heat::cold_air_shed_mode(), heat::air_relax_enabled());
    heat::set_cold_air_shed(on);
    heat::set_air_relax(false);
    let before = heat::cold_air_shed_faces();
    let out = probe_warm_ice_melt_air_walled(0.0, 0.0, false, false, false, true);
    let faces = heat::cold_air_shed_faces().wrapping_sub(before);
    heat::restore_cold_air_shed_mode(prev_shed);
    heat::set_air_relax(prev_relax);
    (out.melt_ticks, faces)
}

fn probe_warm_ice_melt_air_walled(wind: f32, rain: f32, roofed: bool, cave: bool, wind_rule: bool, well: bool) -> WarmIceMeltProbe {
    probe_ice_melt_air_ambient(25.0, wind, rain, roofed, cave, wind_rule, well)
}

/// Subzero condensation control: one open 1 m ice cell in -5 C calm air with
/// the switch forced `on`/off. Air at or below 0 C condenses nothing, so both
/// runs must match and report zero faces. Returns (melt tick, faces).
pub fn probe_condensation_ice_melt_subzero(on: bool) -> (Option<u64>, u32) {
    let prev = ICE_CONDENSATION_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed);
    ICE_CONDENSATION_OVERRIDE.store(if on { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
    let before = ice_condensation_faces();
    let out = probe_ice_melt_air_ambient(-5.0, 0.0, 0.0, false, false, false, false);
    let faces = ice_condensation_faces().wrapping_sub(before);
    ICE_CONDENSATION_OVERRIDE.store(prev, std::sync::atomic::Ordering::Relaxed);
    (out.melt_ticks, faces)
}

/// Non-ice control for the condensation A/B: one open 1 m stone cell starting
/// at 0 C in 25 C calm air, stepped 400 fixed ticks with the switch forced
/// `on`/off. Condensation is ice only, so both runs must end at the same
/// temperature and report zero faces. Returns (temperature after the run, faces).
pub fn probe_condensation_non_ice(on: bool) -> (f32, u32) {
    use crate::{
        fluid::VoxelScalePreset,
        world::{ChunkData, WorldType},
    };
    use std::sync::Arc;

    let prev = ICE_CONDENSATION_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed);
    ICE_CONDENSATION_OVERRIDE.store(if on { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
    let before = ice_condensation_faces();
    let mut world = World::with_seed(WorldType::Superflat, VoxelScalePreset::OneMeter, 1);
    let mut blocks = Box::new([B::Air; 32 * 32 * 32]);
    let p = IVec3::new(8, 8, 8);
    blocks[ChunkData::local_index(8, 8, 8)] = B::Stone;
    world.chunks.insert(
        IVec3::ZERO,
        Arc::new(ChunkData {
            blocks,
            light: Default::default(),
            torches: HashSet::new(),
            modified_bounds: None,
            structural_bounds: None,
        }),
    );
    world.sandbox.climate = super::climate::Climate::flat(25.0);
    world.sandbox.climate.set_air_motion(0.0, 0.0);
    let mut sources = Residency::default();
    let (mut visited, mut dirty_blocks, mut dirty_chunks) = (HashSet::new(), HashSet::new(), HashSet::new());
    if world.sandbox.set(p, ThermalCell { temperature: 0.0, ..ThermalCell::default() }) {
        world.activity.wake(p);
    }
    for tick in 0..400u64 {
        world.activity.tick = tick;
        if world.sandbox.cells.contains_key(&super::sandbox::key(p)) {
            visited.clear();
            let _ = step(&mut sources, &mut world, p, &mut visited, &mut dirty_blocks, &mut dirty_chunks);
        }
    }
    let temp = world.sandbox.cell_for(p, B::Stone).temperature;
    let faces = ice_condensation_faces().wrapping_sub(before);
    ICE_CONDENSATION_OVERRIDE.store(prev, std::sync::atomic::Ordering::Relaxed);
    (temp, faces)
}

#[allow(clippy::too_many_arguments)]
fn probe_ice_melt_air_ambient(ambient_c: f32, wind: f32, rain: f32, roofed: bool, cave: bool, wind_rule: bool, well: bool) -> WarmIceMeltProbe {
    use crate::{
        fluid::VoxelScalePreset,
        world::{ChunkData, WorldType},
    };
    use std::sync::Arc;

    let mut world = World::with_seed(WorldType::Superflat, VoxelScalePreset::OneMeter, 1);
    let mut blocks = Box::new([B::Air; 32 * 32 * 32]);
    let ice = IVec3::new(8, 8, 8);
    blocks[ChunkData::local_index(8, 8, 8)] = B::Ice;
    if roofed {
        blocks[ChunkData::local_index(8, 9, 8)] = B::Stone;
    }
    if well {
        blocks[ChunkData::local_index(8, 7, 8)] = B::Stone;
        for y in 8..=9 {
            for (x, z) in [(7, 8), (9, 8), (8, 7), (8, 9)] {
                blocks[ChunkData::local_index(x, y, z)] = B::Stone;
            }
        }
    }
    world.chunks.insert(
        IVec3::ZERO,
        Arc::new(ChunkData {
            blocks,
            light: Default::default(),
            torches: HashSet::new(),
            modified_bounds: None,
            structural_bounds: None,
        }),
    );
    world.sandbox.climate = super::climate::Climate::flat(ambient_c);
    world.sandbox.climate.set_air_motion(wind, rain);
    world.sandbox.climate.set_probe_sheltered(cave);
    if wind_rule {
        world.rules.systems.set("thermal_wind_convection", true);
    }
    let mut sources = Residency::default();
    let (mut visited, mut dirty_blocks, mut dirty_chunks) = (HashSet::new(), HashSet::new(), HashSet::new());
    let mut out = WarmIceMeltProbe::default();
    for tick in 0..4_000u64 {
        world.activity.tick = tick;
        out.ticks_run = tick + 1;
        if out.enrolled_tick.is_none() {
            enrol_warm_ice(&mut sources, &mut world, ice, 4);
            if world.sandbox.cells.contains_key(&super::sandbox::key(ice)) {
                out.enrolled_tick = Some(tick);
            }
        }
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    let q = ice + IVec3::new(dx, dy, dz);
                    if world.sandbox.cells.contains_key(&super::sandbox::key(q)) {
                        visited.clear();
                        let _ = step(&mut sources, &mut world, q, &mut visited, &mut dirty_blocks, &mut dirty_chunks);
                    }
                }
            }
        }
        if tick == 400 {
            out.temp_c_at_400 = Some(world.sandbox.cell_for(ice, B::Ice).temperature);
        }
        if !matches!(sources.read(&world, ice), Some((B::Ice, _))) {
            out.melt_ticks = Some(tick + 1);
            out.melted_into_water = matches!(sources.read(&world, ice), Some((B::Water, _)));
            break;
        }
    }
    out.enrolled = out.enrolled_tick.is_some();
    out
}

/// One 1 m ice cell resting on a 25 °C water cell in 25 °C air, with the
/// `meltwater_convection` world system set to `on` for this scratch world only.
/// Returns (melt tick, boosted ice-water faces during the run). Fixed steps,
/// up to 4,000 thermal steps; the caller keeps the session switch off.
pub fn probe_meltwater_ice_melt(on: bool) -> (Option<u64>, u32) {
    use crate::{
        fluid::VoxelScalePreset,
        world::{ChunkData, WorldType},
    };
    use std::sync::Arc;

    let mut world = World::with_seed(WorldType::Superflat, VoxelScalePreset::OneMeter, 1);
    let mut blocks = Box::new([B::Air; 32 * 32 * 32]);
    let ice = IVec3::new(8, 8, 8);
    blocks[ChunkData::local_index(8, 8, 8)] = B::Ice;
    blocks[ChunkData::local_index(8, 7, 8)] = B::Water;
    world.chunks.insert(
        IVec3::ZERO,
        Arc::new(ChunkData {
            blocks,
            light: Default::default(),
            torches: HashSet::new(),
            modified_bounds: None,
            structural_bounds: None,
        }),
    );
    world.sandbox.climate = super::climate::Climate::flat(25.0);
    world.rules.systems.set("meltwater_convection", on);
    let boosted0 = heat::meltwater_boosted_faces();
    let mut sources = Residency::default();
    let (mut visited, mut dirty_blocks, mut dirty_chunks) = (HashSet::new(), HashSet::new(), HashSet::new());
    let mut melt = None;
    let mut enrolled = false;
    for tick in 0..4_000u64 {
        world.activity.tick = tick;
        if !enrolled {
            enrol_warm_ice(&mut sources, &mut world, ice, 4);
            enrolled = world.sandbox.cells.contains_key(&super::sandbox::key(ice));
        }
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    let q = ice + IVec3::new(dx, dy, dz);
                    if world.sandbox.cells.contains_key(&super::sandbox::key(q)) {
                        visited.clear();
                        let _ = step(&mut sources, &mut world, q, &mut visited, &mut dirty_blocks, &mut dirty_chunks);
                    }
                }
            }
        }
        if !matches!(sources.read(&world, ice), Some((B::Ice, _))) {
            melt = Some(tick + 1);
            break;
        }
    }
    (melt, heat::meltwater_boosted_faces().saturating_sub(boosted0))
}

/// 1 m ice sunk in 25 °C water (water below and on four sides, air above) in
/// 25 °C air. `mode` 0 = all meltwater switches off, 1 = `meltwater_convection`
/// world system (flat 2.5x film), 2 = wet-face-scaled film forced on (as
/// `--ice-meltwater-convection`). Returns (melt tick, boosted faces). Fixed
/// steps, up to 4,000; the scaled-film override is put back before returning.
pub fn probe_meltwater_scaled_ice_melt(mode: u8) -> (Option<u64>, u32) {
    use crate::{
        fluid::VoxelScalePreset,
        world::{ChunkData, WorldType},
    };
    use std::sync::Arc;

    let prev = heat::meltwater_scaled_override();
    heat::set_meltwater_scaled(Some(mode == 2));
    let mut world = World::with_seed(WorldType::Superflat, VoxelScalePreset::OneMeter, 1);
    let mut blocks = Box::new([B::Air; 32 * 32 * 32]);
    let ice = IVec3::new(8, 8, 8);
    blocks[ChunkData::local_index(8, 8, 8)] = B::Ice;
    for (x, y, z) in [(8, 7, 8), (7, 8, 8), (9, 8, 8), (8, 8, 7), (8, 8, 9)] {
        blocks[ChunkData::local_index(x, y, z)] = B::Water;
    }
    world.chunks.insert(
        IVec3::ZERO,
        Arc::new(ChunkData {
            blocks,
            light: Default::default(),
            torches: HashSet::new(),
            modified_bounds: None,
            structural_bounds: None,
        }),
    );
    world.sandbox.climate = super::climate::Climate::flat(25.0);
    world.rules.systems.set("meltwater_convection", mode == 1);
    let boosted0 = heat::meltwater_boosted_faces();
    let mut sources = Residency::default();
    let (mut visited, mut dirty_blocks, mut dirty_chunks) = (HashSet::new(), HashSet::new(), HashSet::new());
    let mut melt = None;
    let mut enrolled = false;
    for tick in 0..4_000u64 {
        world.activity.tick = tick;
        if !enrolled {
            enrol_warm_ice(&mut sources, &mut world, ice, 4);
            enrolled = world.sandbox.cells.contains_key(&super::sandbox::key(ice));
        }
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    let q = ice + IVec3::new(dx, dy, dz);
                    if world.sandbox.cells.contains_key(&super::sandbox::key(q)) {
                        visited.clear();
                        let _ = step(&mut sources, &mut world, q, &mut visited, &mut dirty_blocks, &mut dirty_chunks);
                    }
                }
            }
        }
        if !matches!(sources.read(&world, ice), Some((B::Ice, _))) {
            melt = Some(tick + 1);
            break;
        }
    }
    heat::set_meltwater_scaled(prev);
    (melt, heat::meltwater_boosted_faces().saturating_sub(boosted0))
}

/// Same scratch setup as `probe_meltwater_ice_melt` (1 m ice on water, flat
/// 25 C, meltwater convection off) with the warm-water contact switch forced
/// to `on` for the run and restored after. Returns (melt tick, warm-contact
/// faces during the run). Fixed steps, up to 4,000 thermal steps.
pub fn probe_warm_water_ice_melt(on: bool) -> (Option<u64>, u32) {
    use crate::{
        fluid::VoxelScalePreset,
        world::{ChunkData, WorldType},
    };
    use std::sync::Arc;

    let prev = heat::warm_water_ice_melt_state();
    heat::set_warm_water_ice_melt(on);
    let mut world = World::with_seed(WorldType::Superflat, VoxelScalePreset::OneMeter, 1);
    let mut blocks = Box::new([B::Air; 32 * 32 * 32]);
    let ice = IVec3::new(8, 8, 8);
    blocks[ChunkData::local_index(8, 8, 8)] = B::Ice;
    blocks[ChunkData::local_index(8, 7, 8)] = B::Water;
    world.chunks.insert(
        IVec3::ZERO,
        Arc::new(ChunkData {
            blocks,
            light: Default::default(),
            torches: HashSet::new(),
            modified_bounds: None,
            structural_bounds: None,
        }),
    );
    world.sandbox.climate = super::climate::Climate::flat(25.0);
    world.rules.systems.set("meltwater_convection", false);
    let faces0 = heat::warm_water_contact_faces();
    let mut sources = Residency::default();
    let (mut visited, mut dirty_blocks, mut dirty_chunks) = (HashSet::new(), HashSet::new(), HashSet::new());
    let mut melt = None;
    let mut enrolled = false;
    for tick in 0..4_000u64 {
        world.activity.tick = tick;
        if !enrolled {
            enrol_warm_ice(&mut sources, &mut world, ice, 4);
            enrolled = world.sandbox.cells.contains_key(&super::sandbox::key(ice));
        }
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    let q = ice + IVec3::new(dx, dy, dz);
                    if world.sandbox.cells.contains_key(&super::sandbox::key(q)) {
                        visited.clear();
                        let _ = step(&mut sources, &mut world, q, &mut visited, &mut dirty_blocks, &mut dirty_chunks);
                    }
                }
            }
        }
        if !matches!(sources.read(&world, ice), Some((B::Ice, _))) {
            melt = Some(tick + 1);
            break;
        }
    }
    let faces = heat::warm_water_contact_faces().saturating_sub(faces0);
    heat::restore_warm_water_ice_melt(prev);
    (melt, faces)
}

/// One 1 m ice cell alone in 25 °C still air, with the `natural_convection_film`
/// world system set to `on` for this scratch world only (the session mirror is
/// restored after). Returns (melt tick, boosted air faces during the run,
/// first tick the cell reached `melt_c`; latent `fusion_k` is spent between
/// that tick and the melt tick). Fixed steps, up to `max_ticks`, no wall clock.
pub fn probe_natural_convection_ice_melt(on: bool, max_ticks: u64) -> (Option<u64>, u64, Option<u64>) {
    use crate::{
        fluid::VoxelScalePreset,
        world::{ChunkData, WorldType},
    };
    use std::sync::Arc;

    let prev = heat::natural_convection_film_enabled();
    let mut world = World::with_seed(WorldType::Superflat, VoxelScalePreset::OneMeter, 1);
    let mut blocks = Box::new([B::Air; 32 * 32 * 32]);
    let ice = IVec3::new(8, 8, 8);
    blocks[ChunkData::local_index(8, 8, 8)] = B::Ice;
    world.chunks.insert(
        IVec3::ZERO,
        Arc::new(ChunkData {
            blocks,
            light: Default::default(),
            torches: HashSet::new(),
            modified_bounds: None,
            structural_bounds: None,
        }),
    );
    world.sandbox.climate = super::climate::Climate::flat(25.0);
    world.rules.systems.set("natural_convection_film", on);
    let faces0 = heat::natural_convection_film_faces();
    let melt_c = heat::of(B::Ice).melt_c.unwrap_or(0.0);
    let mut sources = Residency::default();
    let (mut visited, mut dirty_blocks, mut dirty_chunks) = (HashSet::new(), HashSet::new(), HashSet::new());
    let mut melt = None;
    let mut reach = None;
    let mut enrolled = false;
    for tick in 0..max_ticks.min(40_000) {
        world.activity.tick = tick;
        if !enrolled {
            enrol_warm_ice(&mut sources, &mut world, ice, 4);
            enrolled = world.sandbox.cells.contains_key(&super::sandbox::key(ice));
        }
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    let q = ice + IVec3::new(dx, dy, dz);
                    if world.sandbox.cells.contains_key(&super::sandbox::key(q)) {
                        visited.clear();
                        let _ = step(&mut sources, &mut world, q, &mut visited, &mut dirty_blocks, &mut dirty_chunks);
                    }
                }
            }
        }
        if reach.is_none() && world.sandbox.cells.get(&super::sandbox::key(ice)).is_some_and(|c| c.temperature >= melt_c) {
            reach = Some(tick + 1);
        }
        if !matches!(sources.read(&world, ice), Some((B::Ice, _))) {
            melt = Some(tick + 1);
            reach = reach.or(melt);
            break;
        }
    }
    let faces = heat::natural_convection_film_faces().saturating_sub(faces0);
    heat::set_natural_convection_film(prev);
    (melt, faces, reach)
}
/// Result of `probe_edited_ice_melt`: first and last tick a cube cell melted.
#[derive(Clone, Copy, Debug, Default)]
pub struct EditedIceMeltProbe {
    pub edit_enrol: bool,
    pub cells: u32,
    pub ticks_run: u64,
    pub enrolled_by_edit: u64,
    pub first_melt_tick: Option<u64>,
    pub last_melt_tick: Option<u64>,
    pub melted: u32,
    /// Peak per-tick cells counted and deferred by `thermal_cell_quota` (0 when off).
    pub quota_used_max: u32,
    pub quota_deferred_max: u32,
}

/// Scratch chunk with a placed `size`³ ice cube in 25 °C air, run for up to
/// `ticks` thermal steps. With `edit_enrol` the cube cells go through
/// `enrol_edited_ice` on tick 0 (the edit queue path); without it only the
/// `warm_ice_melts` scan (32-cell radius around the cube) can find them.
pub fn probe_edited_ice_melt(size: i32, ticks: u64, edit_enrol: bool) -> EditedIceMeltProbe {
    probe_edited_ice_melt_at(size, ticks, edit_enrol, 0.5)
}

/// As `probe_edited_ice_melt` at a chosen fixed-step hour (0.5 noon, 0.0 midnight);
/// only the solar thaw switch reads the hour.
pub fn probe_edited_ice_melt_at(size: i32, ticks: u64, edit_enrol: bool, hour: f32) -> EditedIceMeltProbe {
    probe_ice_melt_inner(size, ticks, edit_enrol, hour, true, 0, 0.0, None, false)
}

/// As `probe_edited_ice_melt_at` at midnight with the cube inside a closed
/// stone room (one air layer between cube and walls, roof included), so no
/// cell sees open sky: the indoor case for the ambient radiation switch.
pub fn probe_edited_ice_melt_indoor(size: i32, ticks: u64) -> EditedIceMeltProbe {
    probe_ice_melt_inner(size, ticks, true, 0.0, true, 0, 0.0, None, true)
}

/// As `probe_edited_ice_melt_at` at noon under `cloud` cover (0 clear, 1 overcast);
/// only the solar thaw switch reads the cloud.
pub fn probe_edited_ice_melt_cloud(size: i32, ticks: u64, cloud: f32) -> EditedIceMeltProbe {
    probe_ice_melt_inner(size, ticks, true, 0.5, true, 0, cloud, None, false)
}

/// As `probe_edited_ice_melt_at` at clear noon on calendar `day` in the
/// northern hemisphere at full latitude; only the solar thaw switch reads it.
pub fn probe_edited_ice_melt_season(size: i32, ticks: u64, day: u32) -> EditedIceMeltProbe {
    probe_ice_melt_inner(size, ticks, true, 0.5, true, 0, 0.0, Some(day), false)
}

/// Radius the scratch probe sweeps; the 96-cell game box would almost never
/// land on a 2-4 cell cube in a single scratch chunk.
const SWEEP_PROBE_RADIUS: i32 = 8;

/// Unedited `size`³ ice cube in 25 °C air with neither edit enrolment nor the
/// `warm_ice_melts` scan; only the `ambient_ice_sweep` (when `sweep`) can enrol it.
pub fn probe_ambient_ice_sweep(size: i32, ticks: u64, sweep: bool) -> EditedIceMeltProbe {
    probe_ice_melt_inner(size, ticks, false, 0.5, false, if sweep { SWEEP_PROBE_RADIUS } else { 0 }, 0.0, None, false)
}

/// As `probe_ambient_ice_sweep` with the sweep on over the game's 96-cell box
/// (`AMBIENT_ICE_SWEEP_RADIUS`), so the probe reports the melt ticks a player
/// would see rather than the dense scratch radius.
pub fn probe_ambient_ice_sweep_game_box(size: i32, ticks: u64) -> EditedIceMeltProbe {
    probe_ice_melt_inner(size, ticks, false, 0.5, false, AMBIENT_ICE_SWEEP_RADIUS, 0.0, None, false)
}

/// `sweep_radius` 0 leaves the `ambient_ice_sweep` off in the scratch run;
/// `season_day` `Some` gives the flat climate a full-latitude northern season;
/// `room` encloses the cube in a hollow stone box two cells out.
#[allow(clippy::too_many_arguments)]
fn probe_ice_melt_inner(size: i32, ticks: u64, edit_enrol: bool, hour: f32, scan: bool, sweep_radius: i32, cloud: f32, season_day: Option<u32>, room: bool) -> EditedIceMeltProbe {
    use crate::{
        fluid::VoxelScalePreset,
        world::{ChunkData, WorldType},
    };
    use std::sync::Arc;

    let size = size.clamp(1, 4);
    let ticks = ticks.min(8_000);
    let mut world = World::with_seed(WorldType::Superflat, VoxelScalePreset::OneMeter, 1);
    let mut blocks = Box::new([B::Air; 32 * 32 * 32]);
    let origin = IVec3::splat(12);
    let mut cube = Vec::new();
    for x in 0..size {
        for y in 0..size {
            for z in 0..size {
                let p = origin + IVec3::new(x, y, z);
                blocks[ChunkData::local_index(p.x, p.y, p.z)] = B::Ice;
                cube.push(p);
            }
        }
    }
    if room {
        // Hollow shell from origin-2 to origin+size+1 (inside the scratch chunk).
        let (lo, hi) = (origin - IVec3::splat(2), origin + IVec3::splat(size + 1));
        for x in lo.x..=hi.x {
            for y in lo.y..=hi.y {
                for z in lo.z..=hi.z {
                    if x == lo.x || x == hi.x || y == lo.y || y == hi.y || z == lo.z || z == hi.z {
                        blocks[ChunkData::local_index(x, y, z)] = B::Stone;
                    }
                }
            }
        }
    }
    world.chunks.insert(
        IVec3::ZERO,
        Arc::new(ChunkData {
            blocks,
            light: Default::default(),
            torches: HashSet::new(),
            modified_bounds: None,
            structural_bounds: None,
        }),
    );
    world.sandbox.climate = super::climate::Climate::flat(25.0);
    if heat::ambient_boundary_probe_rule() {
        world.rules.systems.set("ambient_air_boundary", true);
    }
    // Noon: a flat ambient ignores the hour; only the solar thaw switch reads it.
    world.sandbox.climate.set_time_of_day(hour);
    world.sandbox.climate.set_cloud_cover(cloud);
    if let Some(day) = season_day {
        world.sandbox.climate.set_day_index(day);
        world.sandbox.climate.set_probe_hemisphere(Some(1.0));
    }
    let mut sources = Residency::default();
    let (mut visited, mut dirty_blocks, mut dirty_chunks) = (HashSet::new(), HashSet::new(), HashSet::new());
    let mut out = EditedIceMeltProbe { edit_enrol, cells: cube.len() as u32, ..Default::default() };
    let mut solid: Vec<bool> = vec![true; cube.len()];
    let before = warm_ice_counters().2;
    // Scratch ticks restart at 0: drop any stale quota tick so tick 0 counts afresh.
    QUOTA_TICK.store(u64::MAX, std::sync::atomic::Ordering::Relaxed);
    for tick in 0..ticks {
        world.activity.tick = tick;
        out.ticks_run = tick + 1;
        if edit_enrol && tick == 0 {
            for &p in &cube {
                enrol_edited_ice(&mut sources, &mut world, p);
            }
        }
        if heat::ambient_boundary_probe_on_tick().is_some_and(|t| u64::from(t) == tick) {
            heat::set_ambient_boundary(true);
        }
        if scan {
            enrol_warm_ice(&mut sources, &mut world, origin, 32);
        }
        if sweep_radius > 0 {
            sweep_ambient_ice(&mut sources, &mut world, origin, sweep_radius);
        }
        let lo = origin - IVec3::ONE;
        let hi = origin + IVec3::splat(size);
        for x in lo.x..=hi.x {
            for y in lo.y..=hi.y {
                for z in lo.z..=hi.z {
                    let q = IVec3::new(x, y, z);
                    if world.sandbox.cells.contains_key(&super::sandbox::key(q)) {
                        visited.clear();
                        let _ = step(&mut sources, &mut world, q, &mut visited, &mut dirty_blocks, &mut dirty_chunks);
                    }
                }
            }
        }
        {
            use std::sync::atomic::Ordering::Relaxed;
            if thermal_cell_quota() > 0 && QUOTA_TICK.load(Relaxed) == tick {
                out.quota_used_max = out.quota_used_max.max(QUOTA_USED.load(Relaxed));
                out.quota_deferred_max = out.quota_deferred_max.max(QUOTA_DEFERRED.load(Relaxed));
            }
        }
        for (i, &p) in cube.iter().enumerate() {
            if solid.get(i).copied().unwrap_or(false) && !matches!(sources.read(&world, p), Some((B::Ice, _))) {
                if let Some(s) = solid.get_mut(i) {
                    *s = false;
                }
                out.melted += 1;
                out.first_melt_tick.get_or_insert(tick + 1);
                out.last_melt_tick = Some(tick + 1);
            }
        }
        if out.melted == out.cells {
            break;
        }
    }
    out.enrolled_by_edit = warm_ice_counters().2.saturating_sub(before);
    out
}
pub(super) fn active(b: B) -> bool {
    crate::world::smeltery::metal(b).is_some() || matches!(b, B::Fire | B::Smoke | B::Steam | B::Lava)
}
/// Startup flag `--thermal-phase-priority` (default off, not saved): each fixed
/// tick steps up to `PHASE_PRIORITY_CELLS` phase-changing cells before the rest.
static THERMAL_PHASE_PRIORITY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static PHASE_PRIORITY_LAST: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
const PHASE_PRIORITY_CELLS: usize = 64;
pub fn thermal_phase_priority() -> bool {
    THERMAL_PHASE_PRIORITY.load(std::sync::atomic::Ordering::Relaxed)
}
pub fn set_thermal_phase_priority(on: bool) {
    THERMAL_PHASE_PRIORITY.store(on, std::sync::atomic::Ordering::Relaxed);
}
/// Cells the phase-priority pre-pass stepped on its latest tick (0 when off).
pub fn thermal_phase_priority_cells_last_tick() -> u32 {
    PHASE_PRIORITY_LAST.load(std::sync::atomic::Ordering::Relaxed)
}
/// Priority cells that ran past a full thermal cell quota under the reserve.
static PHASE_RESERVE_SAVED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Total priority cells the reserve let past a full quota (flag on only).
pub fn thermal_phase_priority_reserve_saved() -> u64 {
    PHASE_RESERVE_SAVED.load(std::sync::atomic::Ordering::Relaxed)
}
/// Reserved steps that ran past a set far-chunk skip flag (flag on only).
static PHASE_RESERVE_BYPASSED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub fn thermal_phase_priority_skips_bypassed() -> u64 {
    PHASE_RESERVE_BYPASSED.load(std::sync::atomic::Ordering::Relaxed)
}
/// Most skipped fixed steps one ambient catch-up replays (flag on only).
const PHASE_CATCHUP_MAX: u64 = 16;
/// Ambient-gain fixed steps replayed for ice the stagger or quota skipped.
static PHASE_CATCHUP_STEPS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub fn thermal_phase_priority_catchup_steps() -> u64 {
    PHASE_CATCHUP_STEPS.load(std::sync::atomic::Ordering::Relaxed)
}
/// Fixed steps of ambient gain owed to the ice cell at `p` this visit: 1, plus
/// the steps since its last visit (capped), so a skipped cell keeps its gain.
fn phase_catchup_steps(p: IVec3, tick: u64) -> u64 {
    PHASE_LAST_AMBIENT.with(|m| {
        let mut m = m.borrow_mut();
        if m.len() > 65_536 {
            m.clear();
        }
        let n = match m.insert(p, tick) {
            // A very old entry is a stale cell (removed or re-placed): no replay.
            Some(last) if tick > last && tick - last <= 4 * PHASE_CATCHUP_MAX => (tick - last).min(PHASE_CATCHUP_MAX),
            _ => 1,
        };
        if n > 1 {
            PHASE_CATCHUP_STEPS.fetch_add(n - 1, std::sync::atomic::Ordering::Relaxed);
        }
        n
    })
}
fn phase_catchup_forget(p: IVec3) {
    PHASE_LAST_AMBIENT.with(|m| {
        m.borrow_mut().remove(&p);
    });
}
thread_local! {
    /// Set only while the phase-priority pre-pass steps its chosen cells.
    static PHASE_RESERVE_ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// (tick + 1 of the last pre-pass, cells it stepped that tick).
    static PHASE_PRIORITY_DONE: std::cell::RefCell<(u64, Vec<IVec3>)> = const { std::cell::RefCell::new((0, Vec::new())) };
    /// Last fixed tick each warm-air ice cell took its ambient gain (flag on only, not saved).
    static PHASE_LAST_AMBIENT: std::cell::RefCell<std::collections::HashMap<IVec3, u64>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

static STEP_TIME_TICK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);
static STEP_TIME_NS_ACC: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static STEP_TIME_US_LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static STEP_TIME_US_PEAK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static STEP_TIME_TICKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Report-only thermal CPU time while the cell quota is on:
/// (last completed tick us, peak tick us, timed ticks). Never steers stepping.
pub fn thermal_step_us() -> (u64, u64, u64) {
    use std::sync::atomic::Ordering::Relaxed;
    (STEP_TIME_US_LAST.load(Relaxed), STEP_TIME_US_PEAK.load(Relaxed), STEP_TIME_TICKS.load(Relaxed))
}

const STEP_TIME_RING_LEN: usize = 128;
/// Last `STEP_TIME_RING_LEN` completed quota-on thermal tick times (us), report-only.
static STEP_TIME_RING: [std::sync::atomic::AtomicU64; STEP_TIME_RING_LEN] =
    [const { std::sync::atomic::AtomicU64::new(0) }; STEP_TIME_RING_LEN];

/// Report-only: (p95 us, sample count) over the last 128 timed thermal ticks, for the
/// owner's bounded-tick-time check. Peak alone is skewed by one-off stalls.
pub fn thermal_step_us_p95() -> (u64, usize) {
    use std::sync::atomic::Ordering::Relaxed;
    let samples = usize::try_from(STEP_TIME_TICKS.load(Relaxed)).unwrap_or(usize::MAX).min(STEP_TIME_RING_LEN);
    let mut v: Vec<u64> = STEP_TIME_RING.iter().take(samples).map(|a| a.load(Relaxed)).collect();
    if v.is_empty() {
        return (0, 0);
    }
    v.sort_unstable();
    let idx = (v.len() * 95).div_ceil(100).saturating_sub(1).min(v.len() - 1);
    (v.get(idx).copied().unwrap_or(0), v.len())
}

/// Self-check of the p95 index: 100 sorted samples 1..=100 pick 95, one sample picks itself.
pub fn thermal_step_p95_index_check() -> bool {
    let pick = |n: usize| (n * 95).div_ceil(100).saturating_sub(1).min(n.saturating_sub(1));
    pick(100) == 94 && pick(1) == 0 && pick(128) == 121
}

/// Quota on only (default 0 skips the clock): times one thermal step into its tick's total.
pub(super) fn step(
    s: &mut Residency,
    w: &mut World,
    p: IVec3,
    visited: &mut HashSet<IVec3, impl std::hash::BuildHasher>,
    blocks: &mut HashSet<IVec3>,
    chunks: &mut HashSet<IVec3>,
) -> usize {
    use std::sync::atomic::Ordering::Relaxed;
    if effective_thermal_cell_quota() == 0 {
        return step_untimed(s, w, p, visited, blocks, chunks);
    }
    let tick = w.activity.tick;
    if STEP_TIME_TICK.swap(tick, Relaxed) != tick {
        let us = STEP_TIME_NS_ACC.swap(0, Relaxed) / 1_000;
        STEP_TIME_US_LAST.store(us, Relaxed);
        STEP_TIME_US_PEAK.fetch_max(us, Relaxed);
        let n = STEP_TIME_TICKS.fetch_add(1, Relaxed);
        if let Some(slot) = STEP_TIME_RING.get(usize::try_from(n % STEP_TIME_RING_LEN as u64).unwrap_or(0)) {
            slot.store(us, Relaxed);
        }
    }
    let started = std::time::Instant::now();
    let count = step_untimed(s, w, p, visited, blocks, chunks);
    let ns = u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
    STEP_TIME_NS_ACC.fetch_add(ns, Relaxed);
    count
}

fn step_untimed(
    s: &mut Residency,
    w: &mut World,
    p: IVec3,
    visited: &mut HashSet<IVec3, impl std::hash::BuildHasher>,
    blocks: &mut HashSet<IVec3>,
    chunks: &mut HashSet<IVec3>,
) -> usize {
    if !thermal_phase_priority() {
        return step_cell(s, w, p, visited, blocks, chunks);
    }
    let count = phase_priority_prepass(s, w, visited, blocks, chunks);
    if PHASE_PRIORITY_DONE.with(|d| d.borrow().1.contains(&p)) {
        return count;
    }
    count + step_cell(s, w, p, visited, blocks, chunks)
}

/// `--thermal-phase-priority` reserve, run once per fixed tick (no-op when
/// off or already run this tick). The world step calls it before the shared
/// live budget so a spent budget cannot skip the reserve; `step` still calls
/// it as a fallback for callers that step cells directly.
pub(super) fn phase_priority_prepass(
    s: &mut Residency,
    w: &mut World,
    visited: &mut HashSet<IVec3, impl std::hash::BuildHasher>,
    blocks: &mut HashSet<IVec3>,
    chunks: &mut HashSet<IVec3>,
) -> usize {
    if !thermal_phase_priority() {
        return 0;
    }
    let mark = w.activity.tick.wrapping_add(1);
    let first = PHASE_PRIORITY_DONE.with(|d| {
        let mut d = d.borrow_mut();
        if d.0 == mark {
            return false;
        }
        d.0 = mark;
        d.1.clear();
        true
    });
    let mut count = 0;
    if first {
        // Coordinate order plus tick only: deterministic, no clock.
        let mut picks: Vec<IVec3> = w
            .sandbox
            .cells
            .iter()
            .filter_map(|(&(x, y, z), c)| {
                let q = IVec3::new(x, y, z);
                let (b, _) = s.read(w, q)?;
                let melt = heat::of(b).melt_c?;
                // Air-bordering ice still below its melt point but warming
                // toward a warmer ambient also counts, so a full quota cannot
                // hold it back before it reaches the latent store.
                let warming = b == B::Ice
                    && heat::ambient_surface_gain(Some(melt), w.sandbox.climate.ambient_for(q, b), c.temperature) > 0.0
                    && [IVec3::X, IVec3::NEG_X, IVec3::Y, IVec3::NEG_Y, IVec3::Z, IVec3::NEG_Z]
                        .iter()
                        .any(|&d| s.read(w, q + d).is_some_and(|(nb, _)| heat::of(nb).air));
                (c.fuel > 0.0 || c.temperature >= melt || warming).then_some(q)
            })
            .collect();
        picks.sort_unstable_by_key(|q| (q.x, q.y, q.z));
        let len = picks.len();
        let take = len.min(PHASE_PRIORITY_CELLS);
        let start = if len == 0 { 0 } else { ((w.activity.tick as usize).wrapping_mul(PHASE_PRIORITY_CELLS)) % len };
        let chosen: Vec<IVec3> = (0..take).filter_map(|i| picks.get((start + i) % len).copied()).collect();
        PHASE_PRIORITY_LAST.store(chosen.len() as u32, std::sync::atomic::Ordering::Relaxed);
        for q in chosen {
            PHASE_RESERVE_ACTIVE.with(|r| r.set(true));
            count += step_cell(s, w, q, visited, blocks, chunks);
            PHASE_RESERVE_ACTIVE.with(|r| r.set(false));
            visited.insert(q);
            PHASE_PRIORITY_DONE.with(|d| d.borrow_mut().1.push(q));
        }
    }
    count
}

fn step_cell(
    s: &mut Residency,
    w: &mut World,
    p: IVec3,
    visited: &mut HashSet<IVec3, impl std::hash::BuildHasher>,
    blocks: &mut HashSet<IVec3>,
    chunks: &mut HashSet<IVec3>,
) -> usize {
    // Phase-priority reserve cells (flag on only) bypass the far-chunk skip,
    // whose flag belongs to the caller's current chunk and is stale during the
    // pre-pass, and the idle stagger below, so a reserved cell always steps.
    let reserved = PHASE_RESERVE_ACTIVE.with(std::cell::Cell::get);
    if FAR_SKIP_CHUNK.load(std::sync::atomic::Ordering::Relaxed) {
        if reserved {
            PHASE_RESERVE_BYPASSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        } else {
            super::world::THERMAL_FAR_SKIPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            w.activity.wake(p);
            return 0;
        }
    }
    let Some((b, volume)) = s.read(w, p) else { return 0 };
    // Rule `freeze_surface_water` (default off): water under open air sees the
    // unfloored air ambient, so sub-zero air freezes it through the latent store.
    let open = b == B::Water
        && heat::freeze_surface_water_enabled()
        && matches!(s.read(w, p + IVec3::Y), Some((B::Air, _)));
    if thermal_idle_stagger_enabled()
        && !reserved
        && !matches!(b, B::Fire | B::Lava | B::Steam | B::Smoke)
        && ((w.activity.tick as usize)
            .wrapping_add(p.x as usize)
            .wrapping_add(p.y as usize)
            .wrapping_add(p.z as usize)
            & 3)
            != 0
    {
        let c = w.sandbox.cell_for(p, b);
        if c.fuel == 0.0
            && (c.temperature - w.sandbox.climate.ambient_open(p, b, open)).abs() < 2.0
            && below_phase_change(b, c.temperature)
        {
            IDLE_STAGGER_SKIPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            w.activity.wake(p);
            return 0;
        }
    }
    // Smoke and steam are visible but do not need a full neighbour solve at
    // 30 Hz. Staggering them halves the gas cost while keeping the cloud
    // moving; fire stays on every tick.
    if matches!(b, B::Smoke | B::Steam | B::Lava)
        && ((w.activity.tick as usize)
            .wrapping_add(p.x as usize)
            .wrapping_add(p.y as usize)
            .wrapping_add(p.z as usize)
            & 1)
            != 0
    {
        w.activity.wake(p);
        return 0;
    }
    if near_priority_defers(w, p) || over_quota(w) {
        w.activity.wake(p);
        return 0;
    }
    if open {
        let mark = w.activity.tick.wrapping_add(1);
        if FREEZE_LAST_TICK.swap(mark, std::sync::atomic::Ordering::Relaxed) != mark {
            FREEZE_TICKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    if b == B::Fire {
        w.sandbox.note_fire(p);
    }
    // Small fixed array instead of a heap Vec: thermal::step is called for
    // every active gas cell and allocation dominated the sparse update path.
    let mut positions = [p; 7];
    let mut position_count = 1usize;
    for d in DIRS {
        let q = p + d;
        if super::cellular::allowed(w, q) {
            positions[position_count] = q;
            position_count += 1;
        }
    }
    let positions = &positions[..position_count];
    let mut ready = true;
    for &q in positions {
        ready &= s.request_for(w, chunk(q), chunk(p));
    }
    if !ready || !w.sandbox.can_admit(&[p]) {
        w.activity.wake(p);
        return 0;
    }
    // Read the six-face neighbourhood once. The old path re-read the same
    // source cells for heat exchange, ignition oxygen, wet contact and lava
    // quenching, multiplying residence-map lookups for every burning cell.
    let mut neighbours = [(B::Air, 0u8); 6];
    for (slot, &q) in neighbours.iter_mut().zip(&positions[1..]) {
        *slot = s.read(w, q).unwrap_or((B::Air, 0));
    }
    let mut c = w.sandbox.cell_for(p, b);
    if b == B::Steam && c.gas == 0 {
        c.gas = 8;
        c.temperature = 120.0;
    }
    if b == B::Lava {
        c.temperature = 1200.0;
    }
    if b == B::Fire && c.fuel == 0.0 {
        c.fuel = 80.0;
        c.temperature = 700.0;
    }
    w.sandbox.set(p, c);
    // Each face moves equal and opposite energy; capacities turn it into
    // temperature, so water warms slowly and copper passes heat on quickly.
    let own = heat::of(b);
    let mut solar_lit = false;
    // Set when this step's weather air film (> 1x) stirred an air face.
    let mut weather_stirred = false;
    // Set when this step's warm-rain film (> 1x) washed the top air face.
    let mut rain_washed = false;
    // Set when a warm-liquid contact face (> 1x) exchanged this step.
    let mut warm_contact_seen = false;
    let skip_gas_conduction = cool_gas_skip_enabled()
        && matches!(b, B::Smoke | B::Steam)
        && (c.temperature - w.sandbox.climate.ambient_open(p, b, open)).abs() < 1.0;
    if skip_gas_conduction {
        COOL_GAS_SKIPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    } else {
        // Warm-air melt (default off): a meltable solid in air above its melt
        // point exchanges through a thicker-mixed film, 1x to 3x.
        let warm_boost = match own.melt_c {
            Some(m) if !own.gas && heat::warm_air_melt_enabled() => {
                heat::warm_air_film_boost(w.sandbox.climate.ambient_for(p, b), m)
            }
            _ => 1.0,
        };
        if warm_boost > 1.0 {
            heat::note_warm_air_boost();
        }
        // Weather air film (default off, `--thermal-convective-film`): wind and
        // warm rain stir the film on a meltable solid, 1x to 3.5x, fixed-step state.
        // World rule `thermal_wind_convection` (saved, default off): wind-forced
        // film `AIR_FILM * (1 + (wind_mps / 6).clamp(0, 2))` on open warm-air ice.
        let wind_rule = w.rules.systems.enabled("thermal_wind_convection");
        heat::set_thermal_wind_convection(wind_rule);
        let weather_on = heat::weather_air_film_enabled();
        let weather_film = if own.melt_c.is_some() && !own.gas && (weather_on || wind_rule) {
            let climate = &w.sandbox.climate;
            // Rain only reaches a cell whose top face is open air; a roofed
            // cell keeps the wind share alone.
            let up = p + IVec3::Y;
            let rain_reaches = positions[1..].iter().zip(&neighbours).any(|(&q, &(nb, _))| q == up && heat::of(nb).air);
            // Below the generated ground top (caves) neither wind nor rain reaches.
            let open = climate.open_to_weather(p);
            let rain = if rain_reaches && open { climate.rain() } else { 0.0 };
            let wind = if open { climate.wind() } else { 0.0 };
            let ambient_c = climate.ambient_for(p, b);
            let warm = own.melt_c.is_some_and(|m| ambient_c > m);
            if weather_on && !open && warm {
                heat::note_weather_film_sheltered();
            }
            let weather = if weather_on { heat::weather_film_multiplier_on(own, ambient_c, wind, rain) } else { 1.0 };
            let forced = if wind_rule && warm {
                heat::wind_air_film(heat::wind_share_to_mps(wind)) / heat::wind_air_film(0.0)
            } else {
                1.0
            };
            if forced > 1.0 {
                heat::note_wind_film_boost();
            }
            weather.max(forced)
        } else {
            1.0
        };
        // Warm-rain film (default off, `--thermal-rain-melt`): rain on the open
        // top face of sky-exposed ice scales AIR_FILM toward RAIN_FILM.
        let rain_film = if own.melt_c.is_some() && !own.gas && heat::rain_melt_enabled() {
            let climate = &w.sandbox.climate;
            let up = p + IVec3::Y;
            let air_above = positions[1..].iter().zip(&neighbours).any(|(&q, &(nb, _))| q == up && heat::of(nb).air);
            if air_above && climate.open_to_weather(p) {
                heat::rain_film_multiplier_on(own, climate.ambient_for(p, b), climate.rain_at(p))
            } else {
                1.0
            }
        } else {
            1.0
        };
        // Solar thaw (default off): the top face of a sunlit meltable solid
        // under open air gets an extra film share, fixed-step hour only.
        // On through `--solar-thaw` or the `solar_ice_melt` world system.
        let solar_on = heat::solar_thaw_enabled() || w.rules.systems.enabled("solar_ice_melt");
        let solar_gain = if solar_on && own.melt_c.is_some() && !own.gas {
            let up = p + IVec3::Y;
            let air_above = positions[1..].iter().zip(&neighbours).any(|(&q, &(nb, _))| q == up && heat::of(nb).air);
            let climate = &w.sandbox.climate;
            let lit = air_above && climate.sun_reaches(p);
            // Overcast thins the gain (x1 clear sky, x0.25 full cloud); a low
            // sun thins it too (x1 at noon, toward 0 at dawn and dusk), and so
            // does the winter sun away from the equator (x1 to x0.5).
            let g = heat::solar_film_gain_on(own, climate.ambient_for(p, b), lit)
                * climate.sun_share() * climate.sun_height() * climate.sun_season(p);
            if g > 0.0 {
                heat::note_solar_face();
                solar_lit = true;
            }
            g
        } else {
            0.0
        };
        // Meltwater convection (default off): an ice-water face with the water
        // above the melt point exchanges through a stirred liquid film, 2.5x.
        let meltwater_scaled = heat::meltwater_scaled_enabled();
        let meltwater = matches!(b, B::Ice | B::Water)
            && (meltwater_scaled
                || heat::meltwater_convection_enabled()
                || w.rules.systems.enabled("meltwater_convection"));
        // Launch flag `--ice-meltwater-convection` (default off): an ice cell's
        // wet faces share a 2x..6x film scaled by its count of liquid-water
        // neighbours above the melt point, from this step's lattice state.
        let wet_film = match own.melt_c {
            Some(m) if meltwater_scaled && b == B::Ice => {
                let wet = positions[1..]
                    .iter()
                    .zip(&neighbours)
                    .filter(|&(&q, &(nb, _))| nb == B::Water && w.sandbox.cell_for(q, nb).temperature > m)
                    .count();
                heat::meltwater_film_scaled(u32::try_from(wet).unwrap_or(0))
            }
            _ => 0.0,
        };
        // Session switch, or the saved world system `warm_water_ice_melt` (default off).
        let warm_water = heat::warm_water_ice_melt_enabled() || w.rules.systems.enabled("warm_water_ice_melt");
        // World rule `ambient_air_boundary` (saved, default off) or the session switch.
        let boundary_rule = w.rules.systems.enabled("ambient_air_boundary");
        // World rule `natural_convection_film` (saved, default off): cube-root air film.
        heat::set_natural_convection_film(w.rules.systems.enabled("natural_convection_film"));
        // Exposed-face film (default off, `--thermal-exposed-film`): a meltable
        // solid with two or more warm-air faces exchanges through a thinner
        // film on each, from this step's lattice state only.
        let exposed_scale = match own.melt_c {
            // World rule `exposed_air_film` (saved, default off) or the session switch.
            Some(m) if !own.gas && (heat::exposed_film_enabled() || w.rules.systems.enabled("exposed_air_film")) => {
                let warm = positions[1..]
                    .iter()
                    .zip(&neighbours)
                    .filter(|&(&q, &(nb, _))| heat::of(nb).air && w.sandbox.cell_for(q, nb).temperature > m)
                    .count();
                heat::exposed_air_film_scale(u32::try_from(warm).unwrap_or(0))
            }
            _ => 1.0,
        };
        // Multi-face warm-air melt (default off, `--ice-multiface-melt`): the
        // film scales with warm gas faces, 1x to 2.25x; the larger scale wins.
        let exposed_scale = match own.melt_c {
            Some(m) if !own.gas && super::sandbox::ice_multiface_melt() => {
                let warm = positions[1..]
                    .iter()
                    .zip(&neighbours)
                    .filter(|&(&q, &(nb, _))| heat::of(nb).gas && w.sandbox.cell_for(q, nb).temperature > m)
                    .count();
                exposed_scale.max(super::sandbox::ice_multiface_scale(u32::try_from(warm).unwrap_or(0)))
            }
            _ => exposed_scale,
        };
        // World rule `thermal_ice_corner_boost` (saved, default off): a melting
        // solid in air warmer than its melt point scales the film by its count
        // of warm-air faces, 1x at one face to 2x at five or six; larger wins.
        let corner_on = match heat::ice_corner_boost_force() {
            Some(on) => on,
            None => w.rules.systems.enabled("thermal_ice_corner_boost"),
        };
        let exposed_scale = match own.melt_c {
            Some(m) if corner_on && !own.gas && w.sandbox.climate.ambient_for(p, b) > m => {
                let warm = positions[1..]
                    .iter()
                    .zip(&neighbours)
                    .filter(|&(&q, &(nb, _))| heat::of(nb).air && w.sandbox.cell_for(q, nb).temperature > m)
                    .count();
                let boost = heat::air_exposure_face_boost(u8::try_from(warm.min(6)).unwrap_or(6));
                if boost > exposed_scale {
                    heat::note_ice_corner_boost();
                }
                exposed_scale.max(boost)
            }
            _ => exposed_scale,
        };
        for (&q, &(nb, _)) in positions[1..].iter().zip(&neighbours) {
            if !w.sandbox.can_admit(&[q]) {
                continue;
            }
            let other = heat::of(nb);
            // Ambient boundary (default off): unrecorded air stays at the climate
            // ambient `cell_for` gives it and is not chilled or recorded.
            let mut recorded = w.sandbox.cells.contains_key(&super::sandbox::key(q));
            // Reclaim: air chilled before the boundary was switched on returns to it.
            if recorded && other.air && !own.gas && (boundary_rule || heat::ambient_boundary_enabled()) {
                let ambient_c = w.sandbox.climate.ambient_for(q, nb);
                if heat::ambient_boundary_reclaims(w.sandbox.cell_for(q, nb).temperature, ambient_c, own.melt_c) {
                    w.sandbox.cells.remove(&super::sandbox::key(q));
                    heat::note_ambient_boundary_reclaim();
                    recorded = false;
                }
            }
            let boundary = heat::ambient_boundary_applies(other, recorded)
                || (boundary_rule && other.air && !recorded);
            let mut n = w.sandbox.cell_for(q, nb);
            let delta = c.temperature - n.temperature;
            let boost = if solar_gain > 0.0 && q == p + IVec3::Y { warm_boost + solar_gain } else { warm_boost };
            // Unrecorded water sits at `Climate::ambient_for` through `cell_for`.
            let film = match (meltwater, b, nb) {
                (true, B::Ice, B::Water) if wet_film > 1.0 => match heat::meltwater_film_boost(own.melt_c, n.temperature) {
                    f if f > 1.0 => wet_film,
                    f => f,
                },
                (true, B::Ice, B::Water) => heat::meltwater_film_boost(own.melt_c, n.temperature),
                (true, B::Water, B::Ice) => heat::meltwater_film_boost(other.melt_c, c.temperature),
                _ => 1.0,
            };
            // Warm-liquid contact (default off, `--warm-water-ice-melt` or
            // `/gamerule warmWaterIceMelt`): 4x on liquid/meltable-solid faces.
            let warm_contact = if warm_water {
                let liquid = |id: B| id.material().physics.matter_state == engine_content::MatterState::Liquid;
                heat::warm_water_contact_multiplier(own, liquid(b), c.temperature, other, liquid(nb), n.temperature)
            } else {
                1.0
            };
            let flow = if warm_contact > 1.0 {
                heat::note_warm_water_face();
                warm_contact_seen = true;
                delta * heat::conductance_warm_contact(own, other, delta, warm_contact)
            } else if film > 1.0 {
                heat::note_meltwater_boost();
                if wet_film > 1.0 && film == wet_film && b == B::Ice && nb == B::Water {
                    heat::note_meltwater_scaled_face();
                }
                delta * heat::conductance_liquid_film(own, other, delta, film)
            } else if rain_film > 1.0 && other.air && q == p + IVec3::Y {
                rain_washed = true;
                // Wet-melt ramp also on the rain-washed top face (default off).
                let wet = heat::wet_melt_ramp_multiplier(own, c.temperature, c.fuel);
                delta * heat::conductance_wet_melt(own, other, heat::conductance_rain(own, other, delta, boost, rain_film), wet)
            } else if weather_film > 1.0 {
                if other.air {
                    weather_stirred = true;
                }
                let mut k = heat::conductance_weather(own, other, delta, boost, weather_film);
                // Wet-melt ramp also on wind/weather-stirred air faces (default off).
                if other.air {
                    let wet = heat::wet_melt_ramp_multiplier(own, c.temperature, c.fuel);
                    k = heat::conductance_wet_melt(own, other, k, wet);
                }
                if exposed_scale > 1.0 { delta * heat::conductance_exposed(own, other, k, exposed_scale) } else { delta * k }
            } else {
                let mut k = heat::conductance_boosted(own, other, delta, boost);
                // Wet-melt ramp (default off, `--thermal-wet-melt-ramp`): the air
                // film on ice part-way through melting grows with latent progress.
                if other.air {
                    let wet = heat::wet_melt_ramp_multiplier(own, c.temperature, c.fuel);
                    k = heat::conductance_wet_melt(own, other, k, wet);
                }
                if exposed_scale > 1.0 { delta * heat::conductance_exposed(own, other, k, exposed_scale) } else { delta * k }
            };
            if flow.abs() > 0.01 {
                c.temperature -= flow / own.capacity;
                if boundary {
                    heat::note_ambient_boundary_face();
                } else {
                    n.temperature += flow / other.capacity;
                    // Air relax (default off, `--thermal-air-relax`): still air on a
                    // melting solid closes a share of its gap to the local ambient.
                    if other.air && !own.gas && heat::air_relax_enabled() {
                        let ambient_c = w.sandbox.climate.ambient_for(q, nb);
                        if own.melt_c.is_some_and(|m| ambient_c > m) {
                            n.temperature = heat::air_relaxed(n.temperature, ambient_c);
                            heat::note_air_relax_face();
                        }
                    }
                    w.sandbox.set(q, n);
                    w.activity.wake(q);
                }
            } else if !boundary && other.air && !own.gas && heat::air_relax_enabled() {
                // Stalled pocket: air already at the ice temperature exchanges
                // nothing, so relax it here or it never warms back up.
                let ambient_c = w.sandbox.climate.ambient_for(q, nb);
                if own.melt_c.is_some_and(|m| ambient_c > m)
                    && (ambient_c - n.temperature).abs() > heat::AIR_RELAX_STILL_GAP_C
                {
                    n.temperature = heat::air_relaxed(n.temperature, ambient_c);
                    heat::note_air_relax_still_face();
                    w.sandbox.set(q, n);
                    w.activity.wake(q);
                }
            }
            // Cold-air shedding (default off, `--thermal-cold-air-shedding`):
            // chilled air on a meltable solid sinks or spills into open air,
            // so it closes a fixed share of its chill each step when it has an
            // open lateral or downward air neighbour other than this cell.
            if !boundary && other.air && !own.gas && own.melt_c.is_some() && heat::cold_air_shed_enabled() {
                let ambient_c = w.sandbox.climate.ambient_for(q, nb);
                let air = w.sandbox.cell_for(q, nb);
                if let Some(shed) = heat::cold_air_shed(air.temperature, ambient_c) {
                    const SPILL: [IVec3; 5] = [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z, IVec3::NEG_Y];
                    let open = SPILL.iter().map(|&d| q + d).filter(|&r| r != p).any(|r| {
                        s.read(w, r).is_some_and(|(rb, _)| heat::of(rb).air)
                    });
                    if open {
                        let mut air = air;
                        air.temperature = shed;
                        heat::note_cold_air_shed_face();
                        w.sandbox.set(q, air);
                        w.activity.wake(q);
                    }
                }
            }
        }
        // Open air is the reservoir at the local climate ambient. Ice under water
        // or ground has no air contact and changes only by conduction, so a lake
        // freezes from its surface down.
        let exposed = neighbours[..position_count - 1].iter().any(|(nb, _)| heat::of(*nb).gas);
        let rate = if matches!(b, B::Air | B::Steam | B::Smoke) {
            0.025
        } else if b == B::Ice && !exposed {
            // Shaded ice wake (default off): a ground face carries the ambient in.
            if heat::shaded_ice_wake_enabled() {
                neighbours[..position_count - 1]
                    .iter()
                    .map(|(nb, _)| heat::of(*nb))
                    .find(|h| heat::ground_contact(*h))
                    .map_or(0.0, |g| heat::ground_to_ice_rate(own, g))
            } else {
                0.0
            }
        } else if exposed {
            0.002 / own.capacity * warm_boost
        } else {
            0.002 / own.capacity
        };
        c.temperature += (w.sandbox.climate.ambient_open(p, b, open) - c.temperature) * rate;
        w.sandbox.set(p, c);
    }
    let mut count = 0;
    let mut replace = None;
    let mut steam_at = None;
    if own.fuel > 0.0 && own.ignite_c.is_some_and(|t| c.temperature >= t) {
        c.fuel = own.fuel;
        replace = Some(B::Fire);
    }
    if b == B::Fire {
        let oxygen = neighbours
            .iter()
            .take(position_count - 1)
            .any(|(b, _)| *b == B::Air);
        let wet = neighbours
            .iter()
            .take(position_count - 1)
            .any(|(b, _)| *b == B::Water);
        if wet || !oxygen {
            c.temperature = c.temperature.min(180.0);
            replace = Some(B::Ash);
            c.fuel = 0.0;
            if wet {
                // Quenching flashes the contact water to a short steam puff
                // above the fire instead of silently deleting the flame.
                steam_at = Some(p + IVec3::Y);
            }
        } else {
            // Fuel supplies enough heat to overcome six-face diffusion and ignite neighbours.
            c.temperature = (c.temperature + 250.0).min(950.0);
            c.fuel = (c.fuel - 1.0).max(0.0);
            if c.fuel == 0.0 {
                replace = Some(B::Ash);
            } else if w.activity.tick.is_multiple_of(4) {
                let q = p + IVec3::Y;
                if admission(w, p, q)
                    && w.sandbox.can_admit(&[q])
                    && s.read(w, q).is_some_and(|(b, _)| b == B::Air)
                    && s.prepare(w, &[q])
                {
                    w.set(q, B::Smoke);
                    w.sandbox.set(
                        q,
                        ThermalCell {
                            temperature: 200.0,
                            fuel: 0.0,
                            gas: 2,
                        },
                    );
                    visited.insert(q);
                    changed(q, blocks, chunks);
                    count += 1;
                }
            }
        }
    }
    if b == B::Lava {
        let water_neighbor = positions[1..]
            .iter()
            .copied()
            .zip(neighbours.iter())
            .find(|(_, (nb, _))| *nb == B::Water)
            .map(|(q, _)| q);
        let quench = engine_content::SIM_RULES.reactions().pair(b.sim_byte(), B::Water.sim_byte());
        if let (Some(wq), Some(reaction)) = (water_neighbor, quench)
            && reaction.a_into != engine_core::material::MaterialId::NONE
            && reaction.b_into.0 == B::Steam.sim_byte()
        {
            let mut water = w.sandbox.cell_for(wq, B::Water);
            let conditioned = if reaction.on_second() { water.temperature } else { c.temperature };
            let roll = engine_core::hash::hash_u32(
                w.seed ^ (p.x as u32).wrapping_mul(0x9e37_79b1)
                    ^ (p.y as u32).wrapping_mul(0x85eb_ca77)
                    ^ (p.z as u32).wrapping_mul(0xc2b2_ae3d)
                    ^ w.activity.tick as u32,
            );
            if reaction.holds(((conditioned + 273.15) * 10.0).round() as u16)
                && reaction.fires(roll)
            {
                if !admission(w, p, wq) || !w.sandbox.can_admit(&[wq]) || !s.prepare(w, &[p, wq]) {
                    w.activity.wake(p);
                    return count;
                }
                if w.get(p) != b || w.get(wq) != B::Water {
                    w.activity.wake(p);
                    return count;
                }
                let product = B::from_u32(u32::from(reaction.a_into.0));
                w.set(p, product);
                if w.get(p) != product {
                    w.activity.wake(p);
                    return count;
                }
                c.temperature = if reaction.a_temp == 0 { 320.0 }
                    else { f32::from(reaction.a_temp) / 10.0 - 273.15 };
                w.sandbox.set(p, c);
                // The water phase solver carries the existing fill into steam.
                let contact_heat = f32::from(reaction.b_temp) / 10.0 - 273.15;
                water.temperature = water.temperature.max(140.0).max(contact_heat);
                w.sandbox.set(wq, water);
                w.activity.wake(wq);
                changed(p, blocks, chunks);
                return count + 1;
            }
        } else if w.activity.tick.is_multiple_of(8) && s.read(w, p + IVec3::Y).is_some_and(|(b, _)| b == B::Air) {
            // Open lava licks short flames into the air above it; the
            // positional hash keeps the flicker deterministic.
            let roll = engine_core::hash::hash_u32(
                (p.x as u32).wrapping_mul(0x9e37_79b1)
                    ^ (p.y as u32).wrapping_mul(0x85eb_ca77)
                    ^ (p.z as u32).wrapping_mul(0xc2b2_ae3d)
                    ^ w.activity.tick as u32,
            );
            let q = p + IVec3::Y;
            if roll % 100 < 4 && admission(w, p, q) && w.sandbox.can_admit(&[q]) && s.prepare(w, &[q]) {
                w.set(q, B::Fire);
                w.sandbox.set(q, ThermalCell { temperature: 900.0, fuel: 5.0, gas: 0 });
                visited.insert(q);
                changed(q, blocks, chunks);
                count += 1;
            }
        }
    }
    // Block-light melt (default off, `--thermal-block-light-melt`): ice or a
    // `melts_into` solid on a cell of block light 11..=15 gains a bounded
    // fixed-step share; the latent store below takes it past the melt point.
    let mut light_warmed = false;
    if heat::block_light_melt_enabled() && (b == B::Ice || b.material().sim.melts_into.is_some()) {
        // Opaque ice never holds block light itself (the flood stops at
        // occluders), so it takes the brightest of its own and its six faces.
        let level = |q: IVec3| crate::world::block_light::level_at(w, q);
        let light = [IVec3::X, -IVec3::X, IVec3::Y, -IVec3::Y, IVec3::Z, -IVec3::Z]
            .into_iter()
            .fold(level(p), |m, d| m.max(level(p + d)));
        let gain = heat::block_light_gain(own, light);
        if gain > 0.0 {
            c.temperature += gain;
            light_warmed = true;
            heat::note_block_light_warmed();
        }
    }
    // Warm-substrate conduction (world system `warm_substrate_ice_melt`, default
    // off): a low-melting solid draws a bounded fixed-step share from ground
    // faces above 0 C; the latent store below takes it past the melt point.
    let mut substrate_warmed = false;
    if heat::warm_substrate_enabled() && !own.gas && own.melt_c.is_some_and(|m| m <= 100.0) {
        let mut faces = [(own, f32::NEG_INFINITY); 5];
        let mut n = 0;
        for d in heat::SUBSTRATE_DIRS {
            let q = p + d;
            let Some((nb, _)) = s.read(w, q) else { continue };
            let g = heat::of(nb);
            if heat::ground_contact(g) {
                faces[n] = (g, w.sandbox.cell_for(q, nb).temperature);
                n += 1;
            }
        }
        let gain = heat::substrate_gain_c(own, c.temperature, &faces[..n], super::STEP_SECONDS);
        if gain > 0.0 {
            c.temperature += gain;
            substrate_warmed = true;
            heat::note_substrate_warmed();
        }
    }
    // Direct solar shortwave (default off, `--ice-solar-shortwave-melt`): a
    // meltable solid with open air above and the sun reaching it gains a
    // bounded fixed-step share, thinned by cloud, low sun and winter.
    let mut sun_warmed = false;
    if super::sandbox::ice_solar_shortwave_melt()
        && !own.gas
        && let Some(point) = own.melt_c
        && (b == B::Ice || b.material().sim.melts_into.is_some())
    {
        let up = p + IVec3::Y;
        let air_above = positions[1..].iter().zip(&neighbours).any(|(&q, &(nb, _))| q == up && heat::of(nb).air);
        let climate = &w.sandbox.climate;
        if air_above && climate.sun_reaches(p) {
            let sky = (15.0 * climate.sun_height() * climate.sun_season(p)).round().clamp(0.0, 15.0) as u8;
            let cloud = (1.0 - climate.sun_share()) / 0.75;
            let gain = heat::solar_shortwave_ice_gain(sky, cloud, climate.ambient_for(p, b), point) / own.capacity.max(0.25);
            if gain > 0.0 {
                c.temperature += gain;
                sun_warmed = true;
                heat::note_solar_shortwave_warmed();
            }
        }
    }
    // Longwave sky (default off, `--thermal-longwave-sky-melt`): a meltable
    // solid with open air above and open sky over its column gains a bounded
    // fixed-step share toward warmer ambient air, in shade as well as sun.
    let mut sky_warmed = false;
    if heat::longwave_sky_melt_enabled() && !own.gas && (b == B::Ice || b.material().sim.melts_into.is_some()) {
        let up = p + IVec3::Y;
        let air_above = positions[1..].iter().zip(&neighbours).any(|(&q, &(nb, _))| q == up && heat::of(nb).air);
        let climate = &w.sandbox.climate;
        if air_above && climate.open_to_weather(p) {
            let gain = heat::longwave_sky_gain(own, c.temperature, climate.ambient_for(p, b));
            if gain > 0.0 {
                c.temperature += gain;
                sky_warmed = true;
                heat::note_longwave_sky_warmed();
            }
        }
    }
    // Ambient radiation (default off, `--thermal-ambient-radiation`): a
    // meltable solid gains a clamped linearised longwave share on each air
    // face from warmer surroundings, with or without open sky.
    let mut rad_warmed = false;
    if heat::ambient_radiation_enabled() && !own.gas && own.melt_c.is_some() {
        let faces = neighbours[..position_count - 1].iter().filter(|&&(nb, _)| heat::of(nb).air).count() as u32;
        let gain = heat::ambient_radiation_gain(own, c.temperature, w.sandbox.climate.ambient_for(p, b), faces);
        if gain > 0.0 {
            c.temperature += gain;
            rad_warmed = true;
            heat::note_ambient_radiation(gain);
        }
    }
    // Humid-air condensation (default off, `--ice-condensation-melt`): ice in
    // air above 0 C gains a fixed-step latent share per exposed air face; the
    // latent store below takes it past the melt point. Ice only.
    if b == B::Ice && !own.gas && ice_condensation_melt_enabled() {
        let faces = neighbours[..position_count - 1].iter().filter(|(nb, _)| heat::of(*nb).air).count();
        let gain = ice_condensation_gain_c(w.sandbox.climate.ambient_for(p, b), u32::try_from(faces).unwrap_or(0), own.capacity);
        if gain > 0.0 {
            c.temperature += gain;
            ICE_CONDENSATION_FACES.fetch_add(u32::try_from(faces).unwrap_or(0), std::sync::atomic::Ordering::Relaxed);
        }
    }
    // All non-water authored phase pairs use the same conduction and latent
    // store as ice. Metal cools by exchanging energy, not by a fixed decrement.
    if !matches!(b, B::Ice | B::Water | B::Steam) {
        let sim = b.material().sim;
        if let (Some(point), Some(product)) = (own.melt_c, sim.melts_into) {
            if heat::latent(&mut c, point, true, own.fusion_k) {
                replace = Some(product);
                if light_warmed {
                    heat::note_block_light_melt();
                }
                if sun_warmed {
                    heat::note_solar_shortwave_melt();
                }
                if sky_warmed {
                    heat::note_longwave_sky_melt();
                }
                if rad_warmed {
                    heat::note_ambient_radiation_melt();
                }
            }
        } else if let (Some(point), Some(product)) = (own.cool_c, sim.cools_into) {
            if heat::latent(&mut c, point, false, own.fusion_k) { replace = Some(product); }
        }
    }
    // Ambient melt (default off): air-bordering ice warms toward a warmer
    // local ambient by a fixed fraction per step; latent takes the excess.
    // `--thermal-phase-priority` also turns this on so its unclipped latent
    // gain reaches ice in warm air without a second flag.
    let mut ambient_gain = false;
    let mut ambient_melted = false;
    if b == B::Ice && (heat::ambient_melt_enabled() || thermal_phase_priority()) && neighbours[..position_count - 1].iter().any(|&(nb, _)| heat::of(nb).air) {
        let gain = heat::ambient_surface_gain(own.melt_c, w.sandbox.climate.ambient_for(p, b), c.temperature);
        if gain > 0.0 {
            match own.melt_c {
                Some(point) if thermal_phase_priority() => {
                    // Replay the steps this cell was skipped, each from its
                    // own temperature, so melt ticks do not depend on visits.
                    let ambient = w.sandbox.climate.ambient_for(p, b);
                    let mut g = gain;
                    for _ in 0..phase_catchup_steps(p, w.activity.tick) {
                        if g <= 0.0 || ambient_melted {
                            break;
                        }
                        ambient_melted = heat::latent_gain(&mut c, point, g, own.fusion_k);
                        g = heat::ambient_surface_gain(own.melt_c, ambient, c.temperature.min(point));
                    }
                    if ambient_melted {
                        phase_catchup_forget(p);
                    }
                }
                _ => c.temperature += gain,
            }
            ambient_gain = true;
            heat::note_ambient_gain(w.activity.tick);
        }
    }
    if b == B::Ice
        && let Some(point) = own.melt_c
        && (ambient_melted || heat::latent(&mut c, point, true, own.fusion_k))
    {
        replace = Some(B::Water);
        if solar_lit {
            heat::note_solar_melt();
        }
        if sun_warmed {
            heat::note_solar_shortwave_melt();
        }
        if sky_warmed {
            heat::note_longwave_sky_melt();
        }
        if rad_warmed {
            heat::note_ambient_radiation_melt();
        }
        if weather_stirred {
            heat::note_weather_film_melt();
        }
        if rain_washed {
            heat::note_rain_film_melt();
        }
        if warm_contact_seen {
            heat::note_warm_water_melt();
        }
        if ambient_gain {
            heat::note_ambient_melt();
        }
        if light_warmed {
            heat::note_block_light_melt();
        }
        c.gas = if crate::world::environment::State::enabled(w.generator_version) && c.gas > 0 { c.gas } else { 8 };
    }
    if b == B::Water && own.boil_c.is_some_and(|t| c.temperature >= t) {
        replace = Some(B::Steam);
        c.gas = volume;
        c.fuel = 0.0;
        c.temperature = own.boil_c.unwrap_or(c.temperature);
    } else if b == B::Water
        && volume >= 8
        && let Some(point) = own.cool_c
        && heat::latent(&mut c, point, false, own.fusion_k)
    {
        // Only a full cell freezes: World::set refuses ice from a partial one.
        replace = Some(B::Ice);
        if open {
            FROZEN_CELLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    if b == B::Steam {
        if c.gas == 0 {
            c.gas = 8;
        }
        if own.cool_c.is_some_and(|t| c.temperature < t) {
            replace = Some(B::Water);
        }
    }
    if let Some(id) = replace {
        if s.prepare(w, &[p]) {
            if b == B::Fire && id != B::Fire {
                w.sandbox.clear_fire(p);
            }
            if id == B::Water {
                w.set_water_volume(p, c.gas.max(1));
                c.gas = 0;
            } else {
                w.set(p, id);
            }
            changed(p, blocks, chunks);
            count += 1;
            if b == B::Ice
                && id == B::Water
                && (melt_front_enrol()
                    || w.rules.systems.enabled("melt_front_enrol")
                    || w.rules.systems.enabled("ice_thaw"))
                && let Some(point) = own.melt_c
            {
                enrol_melt_front(s, w, p, point);
            }
        } else {
            w.activity.wake(p);
            return count;
        }
    }
    if let Some(q) = steam_at
        && admission(w, p, q)
            && !crate::world::factory::forcefield::blocks(w, p, q, crate::world::factory::forcefield::Filter::Gas)
            && w.sandbox.can_admit(&[q])
            && s.read(w, q).is_some_and(|(id, _)| id == B::Air)
            && s.prepare(w, &[q])
        {
            w.set(q, B::Steam);
            w.sandbox.set(
                q,
                ThermalCell {
                    temperature: 160.0,
                    fuel: 0.0,
                    gas: 4,
                },
            );
            visited.insert(q);
            changed(q, blocks, chunks);
            count += 1;
        }
    w.sandbox.set(p, c);
    // Stagger movement over two separated phases of the thermal checkerboard.
    // Adjacent cells must have a turn without letting a falling parcel hop twice
    // on consecutive ticks.
    let parity = (p.x ^ p.y ^ p.z) as u64 & 1;
    if b == B::Lava
        && replace.is_none()
        && w.activity.tick % LAVA_MOVE_PERIOD == parity * 5
        && let Ok(Some(q)) = liquid_destination(s, w, p, B::Lava, LAVA_MOVE_PERIOD)
        && w.sandbox.can_admit(&[q])
        && admission(w, p, q)
        && s.prepare(w, &[p, q])
        && crate::world::effects::dry_material_batch(w, &[(p, B::Air), (q, B::Lava)], blocks, chunks)
            .is_ok()
    {
        w.sandbox.cells.remove(&super::sandbox::key(p));
        w.sandbox.set(q, c);
        w.activity.wake(q);
        visited.insert(q);
        return count + 2;
    }
    if replace.is_none()
        && crate::world::smeltery::metal(b).is_some()
        && !crate::world::smeltery::contained(w, p)
    {
        if w.rules.systems.enabled("forging")
            && let Some(reacted) = crate::world::smeltery::alloy(w, p, blocks, chunks) { return count + reacted; }
        for d in std::iter::once(IVec3::NEG_Y).chain(crate::world::smeltery::SIDES) {
            let q = p + d;
            let empty = s.read(w, q).is_some_and(|(b, _)| b == B::Air);
            let drains = d == IVec3::NEG_Y || s.read(w, q - IVec3::Y).is_some_and(|(b, _)| b == B::Air);
            if empty && drains && s.prepare(w, &[p, q])
                && crate::world::smeltery::transfer(w, p, q, blocks, chunks) {
                visited.insert(q);
                return count + 2;
            }
        }
    }
    if replace.is_none() && matches!(b, B::Smoke | B::Steam) {
        if c.gas == 0 {
            c.gas = 8;
            w.sandbox.set(p, c);
        }
        // Vent only at the explicit open upper world boundary.
        if p.y + 1 >= w.sample_config().max_world_y() && s.prepare(w, &[p]) {
            w.set(p, B::Air);
            let air = w.sandbox.ambient_cell(p, B::Air);
            w.sandbox.set(p, air);
            changed(p, blocks, chunks);
            return count + 1;
        }
        let rotation = (w.activity.tick as usize) & 3;
        let sides = [IVec3::X, IVec3::Z, IVec3::NEG_X, IVec3::NEG_Z];
        for d in std::iter::once(IVec3::Y).chain((0..4).map(|i| sides[(i + rotation) & 3])) {
            let q = p + d;
            let Some((target, _)) = s.read(w, q) else {
                continue;
            };
            if target != B::Air && target != b {
                continue;
            }
            // A force field that holds gas is a wall at its edge; no fields, no change.
            if crate::world::factory::forcefield::blocks(w, p, q, crate::world::factory::forcefield::Filter::Gas) {
                continue;
            }
            let mut n = w.sandbox.cell(q);
            let amount = if target == b {
                if n.gas == 0 { 8 } else { n.gas }
            } else {
                0
            };
            let moved = if d == IVec3::Y {
                c.gas.min(8 - amount)
            } else {
                c.gas.saturating_sub(amount) / 2
            };
            let exact = b == B::Steam && crate::world::environment::State::enabled(w.generator_version);
            let source_ul = w.environment.exact_water(p, c.gas);
            let target_ul = w.environment.exact_water(q, amount);
            let moved_ul = source_ul * u64::from(moved) / u64::from(c.gas.max(1));
            let mut affected = [p; 14];
            for (i, at) in [p, q].into_iter().enumerate() {
                for (j, d) in std::iter::once(IVec3::ZERO).chain(DIRS).enumerate() {
                    affected[i * 7 + j] = at + d;
                }
            }
            if moved == 0
                || (exact && !w.environment.can_encode(&[(p, source_ul - moved_ul), (q, target_ul + moved_ul)]))
                || (crate::world::environment::State::enabled(w.generator_version) && !w.environment.can_wake(&affected))
                || !w.sandbox.can_admit(&[q])
                || !admission(w, p, q)
                || !s.prepare(w, &[p, q])
            {
                continue;
            }
            n.temperature = (n.temperature * amount as f32 + c.temperature * moved as f32)
                / (amount + moved) as f32;
            n.gas = amount + moved;
            c.gas -= moved;
            w.set(q, b);
            if exact {
                n.gas = (target_ul + moved_ul).div_ceil(w.environment.quantum()) as u8;
                c.gas = (source_ul - moved_ul).div_ceil(w.environment.quantum()) as u8;
            }
            w.sandbox.set(q, n);
            if c.gas == 0 {
                w.set(p, B::Air);
                c = w.sandbox.ambient_cell(p, B::Air);
            }
            w.sandbox.set(p, c);
            if exact {
                w.environment.encode_water(q, target_ul + moved_ul);
                w.environment.encode_water(p, source_ul - moved_ul);
            }
            visited.insert(q);
            changed(p, blocks, chunks);
            changed(q, blocks, chunks);
            count += 2;
            break;
        }
    }
    let now = s.read(w, p).map_or(b, |(id, _)| id);
    // A block-lit meltable (switch on) is never settled: it stays enrolled until it melts.
    if w.sandbox.settled(p, now, c) && !((light_warmed || substrate_warmed || sun_warmed) && now == b) {
        // Water at its floor is settled though the air ambient is colder.
        w.sandbox.cells.remove(&super::sandbox::key(p));
    } else {
        // `Sandbox::set` judged the cell against air, so warm ice with no latent
        // progress yet was dropped; keep it recorded while it must still melt.
        // Wet ice under the warm-liquid contact switch stays recorded too, so the
        // 4x face keeps exchanging until it melts (only reachable when switched on).
        let wet_meltable = warm_contact_seen && now == b && !own.gas && own.melt_c.is_some();
        let multiface_meltable = super::sandbox::ice_multiface_melt() && now == b && !own.gas && own.melt_c.is_some();
        // Sun-warmed ice (`icesolarshortwavemelt` on) stays enrolled the same way.
        let lit_meltable = (light_warmed || substrate_warmed || sun_warmed) && now == b;
        if super::sandbox::keep_melting_ice_awake() || wet_meltable || multiface_meltable || lit_meltable {
            let k = super::sandbox::key(p);
            if !w.sandbox.cells.contains_key(&k) && w.sandbox.cells.len() < super::sandbox::MAX_CELLS {
                w.sandbox.cells.insert(k, c);
                heat_note_kept_awake();
            }
        }
        w.activity.wake(p);
    }
    if active(now) {
        w.activity.wake(p);
    }
    count
}
