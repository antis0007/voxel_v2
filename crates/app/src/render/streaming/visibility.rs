//! Terrain bounds, incremental residency selection, LOD bands, and frustum culling.
use super::columns::ColumnPlans;
use super::{ChunkCache, ChunkKey};
use crate::render::{RenderDistanceSettings, render_distance_settings};
use crate::world::{CHUNK_SIZE, WorldSampleConfig, WorldSnapshot, terrain_height};
use engine_core::coords::chunk_axis_from_world_block;
use glam::{IVec3, Mat4, Vec3, Vec4};
use std::cmp::Reverse;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
pub(super) type ColumnRange = (i32, i32, i32);
pub fn lod_for_chunk(center: IVec3, chunk: IVec3) -> u8 {
    lod_for_chunk_with_settings(center, chunk, render_distance_settings())
}

pub(super) fn lod_for_chunk_with_settings(center: IVec3, chunk: IVec3, settings: RenderDistanceSettings) -> u8 {
    let dx = (chunk.x - center.x).abs();
    let dz = (chunk.z - center.z).abs();
    // A terrain column shares one detail level, including its tree crowns.
    let d = dx.max(dz);
    let lod = crate::mesh::low_spec_far_lod(d, lod_at_distance(d, settings), settings.lod_levels);
    far_governor_lod(d, lod, settings.lod_levels)
}

/// Frames over budget before the far governor coarsens one level.
const GOVERNOR_UP_FRAMES: u32 = 120;
/// Frames with headroom before it refines one level.
const GOVERNOR_DOWN_FRAMES: u32 = 600;
/// Minimum frames between two level changes.
const GOVERNOR_COOLDOWN_FRAMES: u32 = 120;
/// Terrain GPU stage budget (ms); headroom is under 70% of it.
const GOVERNOR_BUDGET_MS: f32 = 16.6;
const GOVERNOR_MAX_LEVEL: u8 = 2;

/// Measured far-region coarsening: level 0 keeps the default table, level 1
/// uses the low-spec far steps, level 2 one step coarser. Counted in frames.
#[derive(Clone, Copy, Default)]
struct FarGovernor {
    level: u8,
    over: u32,
    under: u32,
    cooldown: u32,
    switches: u32,
    stage_ms: f32,
}

impl FarGovernor {
    fn observe(&mut self, stage_ms: f32) {
        let stage_ms = if stage_ms.is_finite() { stage_ms.max(0.0) } else { 0.0 };
        self.stage_ms = stage_ms;
        self.cooldown = self.cooldown.saturating_sub(1);
        if stage_ms > GOVERNOR_BUDGET_MS {
            self.over = self.over.saturating_add(1);
            self.under = 0;
        } else if stage_ms < GOVERNOR_BUDGET_MS * 0.7 {
            self.under = self.under.saturating_add(1);
            self.over = 0;
        } else {
            self.over = 0;
            self.under = 0;
        }
        if self.cooldown > 0 {
            return;
        }
        if self.over >= GOVERNOR_UP_FRAMES && self.level < GOVERNOR_MAX_LEVEL {
            self.level += 1;
        } else if self.under >= GOVERNOR_DOWN_FRAMES && self.level > 0 {
            self.level -= 1;
        } else {
            return;
        }
        self.over = 0;
        self.under = 0;
        self.cooldown = GOVERNOR_COOLDOWN_FRAMES;
        self.switches = self.switches.saturating_add(1);
    }
}

static GOVERNOR_ON: AtomicBool = AtomicBool::new(false);
/// The saved preference; a live override (cull op) never changes it.
static GOVERNOR_PREF: AtomicBool = AtomicBool::new(false);
static GOVERNOR_LEVEL: AtomicU8 = AtomicU8::new(0);
static GOVERNOR: Mutex<FarGovernor> = Mutex::new(FarGovernor { level: 0, over: 0, under: 0, cooldown: 0, switches: 0, stage_ms: 0.0 });

/// Preference `far_governor` (default off). Turning it off returns to level 0.
pub(super) fn set_far_governor(on: bool) {
    GOVERNOR_PREF.store(on, Ordering::Relaxed);
    apply_far_governor(on);
}

/// The saved preference value (what preferences persist).
pub(super) fn far_governor_pref() -> bool {
    GOVERNOR_PREF.load(Ordering::Relaxed)
}

/// Session override for A/B runs; `None` returns to the saved preference.
pub(super) fn set_far_governor_live(on: Option<bool>) {
    apply_far_governor(on.unwrap_or_else(far_governor_pref));
}

fn apply_far_governor(on: bool) {
    GOVERNOR_ON.store(on, Ordering::Relaxed);
    if !on {
        if let Ok(mut g) = GOVERNOR.lock() {
            let switches = g.switches;
            *g = FarGovernor { switches, ..FarGovernor::default() };
        }
        if GOVERNOR_LEVEL.swap(0, Ordering::Relaxed) != 0 {
            GOVERNOR_CHANGED.store(true, Ordering::Relaxed);
        }
    }
}

/// Set when the governor level moves so resident LOD keys are re-chosen
/// without waiting for the player to cross a chunk.
static GOVERNOR_CHANGED: AtomicBool = AtomicBool::new(false);
static GOVERNOR_REFRESHES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Consume a pending level change (the visible-set sync rebuilds on true).
pub(super) fn take_far_governor_change() -> bool {
    let changed = GOVERNOR_CHANGED.swap(false, Ordering::Relaxed);
    if changed {
        GOVERNOR_REFRESHES.fetch_add(1, Ordering::Relaxed);
    }
    changed
}

pub(super) fn far_governor_on() -> bool {
    GOVERNOR_ON.load(Ordering::Relaxed)
}

/// Once per rendered frame with the terrain GPU stage time. No-op while off.
pub(super) fn observe_far_governor(stage_ms: f32) {
    if !far_governor_on() {
        return;
    }
    if let Ok(mut g) = GOVERNOR.lock() {
        g.observe(stage_ms);
        if GOVERNOR_LEVEL.swap(g.level, Ordering::Relaxed) != g.level {
            GOVERNOR_CHANGED.store(true, Ordering::Relaxed);
        }
    }
}

/// Largest frame count one synthetic feed accepts.
const GOVERNOR_FEED_MAX_FRAMES: u32 = 20_000;

/// Drive the governor with `frames` synthetic stage samples (headless proofs
/// and A/B rehearsal; no frames render there). No-op while off. Returns frames fed.
pub(super) fn feed_far_governor(stage_ms: f32, frames: u32) -> u32 {
    if !far_governor_on() {
        return 0;
    }
    let frames = frames.min(GOVERNOR_FEED_MAX_FRAMES);
    for _ in 0..frames {
        observe_far_governor(stage_ms);
    }
    frames
}

/// `far_governor {enabled, level, switches, stage_ms}` for `cull_counters()`.
pub(super) fn far_governor_counters() -> serde_json::Value {
    let g = GOVERNOR.lock().map(|g| *g).unwrap_or_default();
    serde_json::json!({"enabled":far_governor_on(),"level":g.level,"switches":g.switches,"stage_ms":g.stage_ms,
        "lod_refreshes":GOVERNOR_REFRESHES.load(Ordering::Relaxed),"refresh_pending":GOVERNOR_CHANGED.load(Ordering::Relaxed)})
}

/// Governor level in effect this frame (0 while off), for the frames.csv A/B split.
pub(super) fn far_governor_level() -> u8 {
    if far_governor_on() { GOVERNOR_LEVEL.load(Ordering::Relaxed) } else { 0 }
}

/// Raise `lod` for the governor level; the near ring (64 m) never changes.
fn far_governor_lod(d: i32, lod: u8, lod_levels: u8) -> u8 {
    let level = if far_governor_on() { GOVERNOR_LEVEL.load(Ordering::Relaxed) } else { 0 };
    if level == 0 || lod_levels <= 1 || d.saturating_mul(CHUNK_SIZE) < crate::mesh::LOW_SPEC_FULL_DETAIL_M {
        return lod;
    }
    let step = crate::mesh::low_spec_far_step(d, lod, lod_levels);
    let step = if level >= 2 { step.saturating_add(1) } else { step };
    lod.max(step.min(lod_levels - 1))
}

/// Highest coarse-ring bias step accepted (each step is 4 chunks).
const COARSE_RING_BIAS_MAX: u8 = 8;
/// Saved preference `terrain_coarse_ring_bias`; the live value may be overridden by the cull op.
static COARSE_RING_BIAS_PREF: AtomicU8 = AtomicU8::new(0);
static COARSE_RING_BIAS: AtomicU8 = AtomicU8::new(0);

/// Preference `terrain_coarse_ring_bias` (default 0 = current boundary).
pub(super) fn set_coarse_ring_bias(steps: u32) {
    let steps = u8::try_from(steps.min(u32::from(COARSE_RING_BIAS_MAX))).unwrap_or(0);
    COARSE_RING_BIAS_PREF.store(steps, Ordering::Relaxed);
    apply_coarse_ring_bias(steps);
}

pub(super) fn coarse_ring_bias_pref() -> u32 {
    u32::from(COARSE_RING_BIAS_PREF.load(Ordering::Relaxed))
}

/// Session override for A/B runs; `None` returns to the saved preference.
pub(super) fn set_coarse_ring_bias_live(steps: Option<u32>) {
    let steps = steps.map_or(COARSE_RING_BIAS_PREF.load(Ordering::Relaxed), |s| {
        u8::try_from(s.min(u32::from(COARSE_RING_BIAS_MAX))).unwrap_or(0)
    });
    apply_coarse_ring_bias(steps);
}

fn apply_coarse_ring_bias(steps: u8) {
    // A change re-chooses resident LOD keys through the governor's refresh path.
    if COARSE_RING_BIAS.swap(steps, Ordering::Relaxed) != steps {
        GOVERNOR_CHANGED.store(true, Ordering::Relaxed);
    }
}

pub(super) fn coarse_ring_bias() -> u8 {
    COARSE_RING_BIAS.load(Ordering::Relaxed)
}

/// Most chunks `--coarse-lod-ring-chunks` accepts.
const COARSE_RING_CLI_MAX: u32 = 32;

/// Session override of the startup ring pull (tune `coarse_lod_ring_chunks`);
/// `u32::MAX` = none, use the startup flag.
static COARSE_RING_LIVE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);

/// Tune `coarse_lod_ring_chunks`: `Some(n)` overrides the startup flag for the
/// session (clamped to 32), `None` returns to it. Re-chooses LOD keys on change.
pub(crate) fn set_coarse_ring_chunks_live(chunks: Option<u32>) {
    let v = chunks.map_or(u32::MAX, |c| c.min(COARSE_RING_CLI_MAX));
    if COARSE_RING_LIVE.swap(v, Ordering::Relaxed) != v {
        GOVERNOR_CHANGED.store(true, Ordering::Relaxed);
    }
}

/// Chunks the startup flag or its session override pulls the coarse ring inward.
pub(super) fn coarse_ring_cli_chunks() -> u32 {
    match COARSE_RING_LIVE.load(Ordering::Relaxed) {
        u32::MAX => coarse_ring_startup_chunks(),
        live => live,
    }
}

/// `--coarse-lod-ring-chunks=<n>` startup flag (default 0 = current boundary), parsed once.
fn coarse_ring_startup_chunks() -> u32 {
    static CHUNKS: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *CHUNKS.get_or_init(|| {
        std::env::args()
            .skip(1)
            .find_map(|a| a.strip_prefix("--coarse-lod-ring-chunks=").and_then(|v| v.parse::<u32>().ok()))
            .unwrap_or(0)
            .min(COARSE_RING_CLI_MAX)
    })
}

/// Last total pull applied; a change re-chooses resident LOD keys.
static COARSE_PULL_APPLIED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Total chunks the coarse ring starts closer: 4 per bias step, plus the startup
/// flag, plus the frame-pacer adaptive step. 0 with every source at its default.
fn coarse_pull_chunks(bias: u8) -> u32 {
    let pull = 4 * u32::from(bias) + coarse_ring_cli_chunks() + crate::render::frame_pacer::adaptive_coarse_ring_chunks();
    if COARSE_PULL_APPLIED.swap(pull, Ordering::Relaxed) != pull {
        GOVERNOR_CHANGED.store(true, Ordering::Relaxed);
    }
    pull
}

/// `lod_start_chunks` pulled inward by the total pull, never below the chunk ring
/// covering `LOW_SPEC_FULL_DETAIL_M` (64 m) and never further out than before.
fn biased_lod_start(lod_start: i32, bias: u8) -> i32 {
    let pull = coarse_pull_chunks(bias);
    if pull == 0 {
        return lod_start;
    }
    lod_start.saturating_sub(i32::try_from(pull).unwrap_or(i32::MAX)).max(coarse_floor_chunks().min(lod_start))
}

/// Chunk ring covering `LOW_SPEC_FULL_DETAIL_M` (64 m); the pull never goes inside it.
fn coarse_floor_chunks() -> i32 {
    (crate::mesh::LOW_SPEC_FULL_DETAIL_M + CHUNK_SIZE - 1) / CHUNK_SIZE.max(1)
}

/// Pulled-in coarse switchover radius in chunks last used by LOD selection; 0
/// while no pull is active (draw grouping then keeps its fixed rings).
static COARSE_RING_ACTIVE: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// Active pulled-in coarse switchover radius (Chebyshev chunks), 0 = no pull.
pub(super) fn active_coarse_ring_chunks() -> i32 {
    COARSE_RING_ACTIVE.load(Ordering::Relaxed)
}

/// `{bias, pref, cli_chunks, adaptive_chunks, pull_chunks, lod_start_chunks, biased_lod_start_chunks}` for the cull counters.
pub(super) fn coarse_ring_counters() -> serde_json::Value {
    let settings = render_distance_settings();
    let bias = coarse_ring_bias();
    let biased = biased_lod_start(settings.lod_start_chunks, bias);
    serde_json::json!({"bias":bias,"pref":coarse_ring_bias_pref(),"lod_start_chunks":settings.lod_start_chunks,
        "cli_chunks":coarse_ring_cli_chunks(),"startup_chunks":coarse_ring_startup_chunks(),
        "live_override":COARSE_RING_LIVE.load(Ordering::Relaxed) != u32::MAX,"adaptive_chunks":crate::render::frame_pacer::adaptive_coarse_ring_chunks(),
        "adaptive":crate::render::frame_pacer::adaptive_coarse_ring_enabled(),
        "pull_chunks":COARSE_PULL_APPLIED.load(Ordering::Relaxed),"active_ring_chunks":active_coarse_ring_chunks(),
        "biased_lod_start_chunks":biased,"floor_chunks":coarse_floor_chunks(),
        "floor_m":coarse_floor_chunks() * CHUNK_SIZE,
        "adaptive_state":crate::render::frame_pacer::adaptive_coarse_ring_report()})
}

fn lod_at_distance(d: i32, settings: RenderDistanceSettings) -> u8 {
    let mut settings = settings;
    let unbiased = settings.lod_start_chunks;
    settings.lod_start_chunks = biased_lod_start(unbiased, coarse_ring_bias());
    let active = if settings.lod_start_chunks < unbiased { settings.lod_start_chunks } else { 0 };
    COARSE_RING_ACTIVE.store(active, Ordering::Relaxed);
    if settings.lod_levels <= 1 || d <= settings.lod_start_chunks {
        0
    } else if settings.lod_levels == 2 {
        1
    } else if settings.lod_levels == 3 {
        let far_band = (settings.view_distance_chunks - settings.lod_start_chunks).max(2);
        let lod2_start = settings.lod_start_chunks + if crate::render::terrain_lean() { ((far_band as f32 * 0.34).round() as i32).max(1) } else { (far_band * 2 / 3).max(1) };
        if d <= lod2_start { 1 } else { 2 }
    } else {
        // Bias the three bands toward finer cells near the player.
        let far_band = (settings.view_distance_chunks - settings.lod_start_chunks).max(3);
        let lean = crate::render::terrain_lean();
        let lod2_start = settings.lod_start_chunks + if lean { (far_band * 3 / 8).max(1) } else { far_band / 2 };
        let lod3_start = settings.lod_start_chunks + if lean { (far_band * 5 / 8).max(2) } else { far_band * 3 / 4 };
        if d <= lod2_start {
            1
        } else if d <= lod3_start {
            2
        } else {
            3
        }
    }
}

pub(super) fn realm_lod_settings(
    mut settings: RenderDistanceSettings,
    cfg: &WorldSampleConfig,
) -> RenderDistanceSettings {
    if settings.lod_levels > 1 && cfg.world_type.realm() == Some(engine_voxel::RealmKind::Gloaming) {
        let chunk_m = CHUNK_SIZE as f32 * cfg.voxel_meters();
        settings.lod_start_chunks = settings.lod_start_chunks.min((64.0 / chunk_m).ceil() as i32);
        settings.view_distance_chunks = crate::altitude::realm_view_chunks(cfg, settings.view_distance_chunks);
    }
    settings
}

/// Compute the terrain-driven Y-chunk range that should be loaded for an XZ column.
/// Returns (min_cy, max_cy) inclusive chunk Y coords.
pub(super) fn column_y_chunk_range(cx: i32, cz: i32, cfg: &WorldSampleConfig) -> ColumnRange {
    if cfg.world_type == engine_voxel::WorldType::Manyfold {
        let bands = manyfold_chunk_bands(cfg, cx, cz);
        let mut min_cy = i32::MAX;
        let mut max_cy = i32::MIN;
        for (lo, hi) in bands {
            if lo <= hi {
                min_cy = min_cy.min(lo);
                max_cy = max_cy.max(hi);
            }
        }
        if min_cy > max_cy {
            return (1, 0, 1);
        }
        return (min_cy, max_cy, min_cy);
    }
    // Sample a 5x5 grid of terrain heights within this column to find the Y extent.
    let ox = cx * CHUNK_SIZE;
    let oz = cz * CHUNK_SIZE;
    let mut min_h = i32::MAX;
    let mut max_h = i32::MIN;
    for dz in [0, 8, 16, 24, 31] {
        for dx in [0, 8, 16, 24, 31] {
            let h = terrain_height(cfg, ox + dx, oz + dz);
            min_h = min_h.min(h);
            max_h = max_h.max(h);
        }
    }
    if min_h == i32::MAX {
        min_h = cfg.min_world_y();
        max_h = cfg.max_world_y();
    }

    // Add margin for caves below and structures (trees) above.
    if cfg.generator_version >= 5 {
        // A crown can overhang from a higher neighbouring terrain column.
        let reach = cfg.blocks_for_span(10.0);
        for dz in [-reach, CHUNK_SIZE / 2, CHUNK_SIZE + reach] {
            for dx in [-reach, CHUNK_SIZE / 2, CHUNK_SIZE + reach] {
                max_h = max_h.max(terrain_height(cfg, ox + dx, oz + dz));
            }
        }
    }
    // This is terrain-driven only: do not force the player's Y chunk into every
    // XZ column, or flying high will generate a giant ring of empty air chunks.
    let cave_margin = CHUNK_SIZE * 2;
    // Retain the legacy margin as a floor; actual overlapping crowns below
    // provide the upper bound for taller trees and neighbouring trunks.
    let tree_margin = cfg.blocks_for_span(if cfg.generator_version >= 5 {
        26.0
    } else {
        13.0
    }) + 1;
    let water_level = cfg.water_level();
    let mut effective_min = if min_h <= water_level {
        (min_h - cave_margin).min(water_level - CHUNK_SIZE)
    } else {
        min_h - cave_margin
    };
    // Ocean surface chunks are required even when the seabed is several chunks
    // lower (especially at quarter-metre voxel scales).
    // Landmark crowns rise above the ordinary tree margin.
    let lo = (ox, oz);
    let hi = (ox + CHUNK_SIZE - 1, oz + CHUNK_SIZE - 1);
    let structure_top = if cfg.world_type.realm() == Some(engine_voxel::RealmKind::Gloaming) {
        engine_worldgen::gloaming::tree_top_near(cfg, lo, hi)
    } else {
        engine_worldgen::giant_tree_top_near(cfg, lo, hi)
            .max(engine_worldgen::ruins::top_near(cfg, lo, hi))
            .max(crown_top_over_column(cfg, ox, oz))
    };
    let mut landmark_volume = false;
    let mut effective_max = (max_h + tree_margin)
        .max(water_level)
        .max(structure_top.unwrap_or(i32::MIN));
    if cfg.world_type.realm() == Some(engine_voxel::RealmKind::Highfold)
        && let Some((bottom, top)) = engine_worldgen::highfold::island_bounds(cfg, lo, hi)
    {
        effective_min = effective_min.min(bottom);
        effective_max = effective_max.max(top);
        landmark_volume = cfg.generator_version == engine_voxel::ROMANTIC_REALMS_GENERATOR;
    }

    if let Some((bottom,top))=engine_worldgen::nether::vertical::bounds(cfg,lo,hi) {effective_min=effective_min.min(bottom);effective_max=effective_max.max(top);}
    for bounds in [engine_worldgen::hall::structure_bounds(cfg,lo,hi),
        engine_worldgen::gloaming::ruin_bounds(cfg,lo,hi),
        engine_worldgen::lightless::nave_bounds(cfg,lo,hi)] {
        if let Some((bottom,top))=bounds {
            effective_min=effective_min.min(bottom);effective_max=effective_max.max(top);
            landmark_volume=true;
        }
    }
    let min_cy =
        chunk_axis_from_world_block(effective_min).max(chunk_axis_from_world_block(cfg.min_world_y()));
    let max_cy = chunk_axis_from_world_block(effective_max)
        .min(chunk_axis_from_world_block(cfg.max_world_y() - 1));
    // Monument foundations, suspended islands and tall naves need their whole
    // vertical silhouette even in the distant bands of a fine-voxel world.
    let surface_base = if landmark_volume { effective_min } else if min_h <= water_level {
        min_h.min(water_level)
    } else {
        min_h - cfg.blocks_for_span(8.0)
    };
    (min_cy, max_cy, chunk_axis_from_world_block(surface_base))
}

struct CrownBound {
    x: f32,
    z: f32,
    reach: f32,
    top: i32,
}

thread_local! {
    static TREE_BOUNDS: RefCell<(Option<WorldSampleConfig>, HashMap<(i32, i32), Option<CrownBound>>)> =
        RefCell::default();
}

/// Highest voxel of any tree crown overlapping the column at `(ox, oz)`.
/// The fixed tree margin sat below the tallest conifers (27 m trunks) and below
/// trunks rooted on bumps the 5x5 height sample missed, so their tops were cut.
fn crown_top_over_column(cfg: &WorldSampleConfig, ox: i32, oz: i32) -> Option<i32> {
    let m = cfg.voxel_meters();
    let cell = cfg.blocks_for_span(12.0);
    // Match structure_block's two-cell search around every voxel in the column.
    let cells = |o: i32| o.div_euclid(cell) - 2..=(o + CHUNK_SIZE - 1).div_euclid(cell) + 2;
    // Adjacent columns search many of the same placement cells. Cache misses
    // too, with a per-worker cap and a full reset on generator/config changes.
    TREE_BOUNDS.with_borrow_mut(|(cached_cfg, bounds)| {
        if *cached_cfg != Some(*cfg) || bounds.len() >= 16_384 {
            bounds.clear();
            *cached_cfg = Some(*cfg);
        }
        let mut top = None;
        for tz in cells(oz) {
            for tx in cells(ox) {
                let bound = bounds.entry((tx, tz)).or_insert_with(|| {
                    let tree = crate::world::tree_visual(cfg, tx, tz)?;
                    Some(CrownBound {
                        x: tree.base.x / m,
                        z: tree.base.z / m,
                        reach: tree.radius / m,
                        top: ((tree.base.y + tree.height + tree.crown_height) / m).ceil() as i32,
                    })
                });
                let Some(bound) = bound else { continue };
                if bound.x + bound.reach >= ox as f32
                    && bound.x - bound.reach <= (ox + CHUNK_SIZE) as f32
                    && bound.z + bound.reach >= oz as f32
                    && bound.z - bound.reach <= (oz + CHUNK_SIZE) as f32
                {
                    top = top.max(Some(bound.top));
                }
            }
        }
        top
    })
}

/// Surface/cave coverage plus a separate player-height band when underground.
/// Disjoint bands avoid generating an entire vertical mountain of unseen chunks.
fn manyfold_chunk_bands(cfg: &WorldSampleConfig, cx: i32, cz: i32) -> [(i32, i32); 2] {
    let metres = cfg.voxel_meters();
    let floor = chunk_axis_from_world_block(cfg.min_world_y());
    let ceiling = chunk_axis_from_world_block(cfg.max_world_y() - 1);
    let mut bands = [(1, 0), (1, 0)];
    for (i, (lo_m, hi_m)) in engine_worldgen::manyfold::column_shell_bands(cfg, cx, cz)
        .into_iter()
        .enumerate()
    {
        if lo_m > hi_m {
            continue;
        }
        let lo = chunk_axis_from_world_block((lo_m / metres).floor() as i32).max(floor);
        let hi = chunk_axis_from_world_block((hi_m / metres).floor() as i32).min(ceiling);
        if lo <= hi {
            bands[i] = (lo, hi);
        }
    }
    if bands[0].0 <= bands[0].1 && bands[1].0 <= bands[1].1 && bands[0].1 + 1 >= bands[1].0 && bands[1].1 + 1 >= bands[0].0
    {
        bands = [(bands[0].0.min(bands[1].0), bands[0].1.max(bands[1].1)), (1, 0)];
    }
    bands
}

fn column_y_bands(
    range: (i32, i32, i32),
    chebyshev: i32,
    center: IVec3,
    cx: i32,
    cz: i32,
    cfg: &WorldSampleConfig,
    eye_underground: bool,
) -> [(i32, i32); 2] {
    if cfg.world_type == engine_voxel::WorldType::Manyfold {
        return manyfold_chunk_bands(cfg, cx, cz);
    }
    let (min_y, max_y, surface_min) = range;
    // Horizontal visibility must not discard the ocean/ground when flying high.
    let floor = chunk_axis_from_world_block(cfg.min_world_y());
    let ceiling = chunk_axis_from_world_block(cfg.max_world_y() - 1);
    let surface_floor = if chebyshev > 4 {
        surface_min.max(min_y)
    } else if chebyshev > 2 {
        (surface_min - 1).max(min_y)
    } else {
        min_y
    };
    if cfg.world_type == engine_voxel::WorldType::Nether && matches!(cfg.generator_version, engine_voxel::HELL_VERTICAL_GENERATOR | engine_voxel::ROMANTIC_REALMS_GENERATOR) {return [(min_y.max(floor),max_y.min(ceiling)),(1,0)];}
    let interior_realm = matches!(cfg.world_type, engine_voxel::WorldType::Nether) || cfg.world_type.is_interior();
    let underground = if (chebyshev <= 2 || eye_underground || interior_realm) && center.y <= surface_min + 1 {
        // Only a player underground needs distant cave floors and ceilings.
        // Keep a small local band at shallow entrances and near the player.
        let depth = render_distance_settings().view_distance_chunks.clamp(2, 8);
        ((center.y - depth).max(floor), (center.y + depth).min(ceiling))
    } else {
        (1, 0)
    };
    let surface = (surface_floor.max(floor), max_y.min(ceiling));
    if underground.0 <= underground.1 && underground.1 + 1 >= surface.0 && underground.0 <= surface.1 + 1 {
        [(surface.0.min(underground.0), surface.1.max(underground.1)), (1, 0)]
    } else {
        [surface, underground]
    }
}

pub(super) fn chunk_radial_distance_sq(center: IVec3, chunk: IVec3) -> i32 {
    let dx = (chunk.x - center.x).abs();
    let dz = (chunk.z - center.z).abs();
    dx * dx + dz * dz
}

pub(super) fn chunk_sort_key(center: IVec3, key: ChunkKey) -> (u8, i32, i32, i32, i32) {
    let dx = (key.coord.x - center.x).abs();
    let dy = (key.coord.y - center.y).abs();
    let dz = (key.coord.z - center.z).abs();
    (
        key.lod,
        dx * dx + dz * dz,
        dy,
        dx.max(dy).max(dz),
        dx + dy + dz,
    )
}

pub(super) fn pending_priority(
    center: IVec3,
    key: ChunkKey,
    urgent: bool,
) -> Reverse<(i32, i32, i32, i32, i32, i32, i32, u8)> {
    let dx = (key.coord.x - center.x).abs();
    let dy = (key.coord.y - center.y).abs();
    let dz = (key.coord.z - center.z).abs();
    let radial = dx * dx + dz * dz;
    Reverse((
        if urgent { i32::MIN.saturating_add(radial) } else { radial },
        dy,
        key.lod as i32,
        dx.max(dy).max(dz),
        key.coord.x,
        key.coord.y,
        key.coord.z,
        key.lod,
    ))
}

pub fn desired_chunk_keys(center: IVec3) -> Vec<ChunkKey> {
    let mut out = Vec::new();

    // Snapshot-free fallback only.
    // Do NOT try to populate the whole distant horizon vertically from this path,
    // because without terrain sampling that recreates the high-altitude empty-air ring.
    //
    // This path should only provide a small local support volume until the snapshot-
    // aware path takes over.
    let local_air_radius = 2;
    let local_air_y_pad = 1;

    for dz in -local_air_radius..=local_air_radius {
        for dx in -local_air_radius..=local_air_radius {
            let cx = center.x + dx;
            let cz = center.z + dz;
            for cy in (center.y - local_air_y_pad)..=(center.y + local_air_y_pad) {
                let coord = IVec3::new(cx, cy, cz);
                let lod = lod_for_chunk(center, coord);
                out.push(ChunkKey { coord, lod });
            }
        }
    }

    out.sort_by_key(|key| chunk_sort_key(center, *key));
    out.dedup();
    out
}
/// Build visible chunk keys using a cached column Y-range lookup.
/// `radius` limits how far from center we scan (for incremental expansion).
pub(super) fn desired_chunk_keys_with_snapshot_cached(
    center: IVec3,
    snapshot: &WorldSnapshot,
    y_cache: &mut ColumnPlans,
    radius: i32,
) -> Vec<ChunkKey> {
    y_cache.set_interest(
        (center.x, center.z),
        render_distance_settings().view_distance_chunks + 2,
    );
    y_cache.begin(snapshot.cfg);
    let eye_underground = y_cache.eye_underground(center.y);
    let mut out = Vec::with_capacity((radius as usize * 2 + 1).pow(2) * 4);
    let mut seen = HashSet::new();
    let radius_sq = radius * radius;

    for dz in -radius..=radius {
        let extent = (radius_sq - dz * dz).isqrt();
        for dx in -extent..=extent {
            let cx = center.x + dx;
            let cz = center.z + dz;
            let Some(range) = y_cache.range((cx, cz)) else { continue };
            for key in keys_in_view(center, (cx, cz), range, &snapshot.cfg, eye_underground) {
                if seen.insert(key.coord) {
                    out.push(key);
                }
            }
        }
    }

    for coord in snapshot.edited_coords_near(center, radius) {
        if chunk_radial_distance_sq(center, coord) <= radius_sq && seen.insert(coord) {
            out.push(ChunkKey {
                coord,
                lod: lod_for_chunk(center, coord),
            });
        }
    }
    out.sort_by_key(|key| chunk_sort_key(center, *key));
    out
}

pub(super) fn keys_in_view(
    center: IVec3,
    column: (i32, i32),
    range: ColumnRange,
    cfg: &WorldSampleConfig,
    eye_underground: bool,
) -> Vec<ChunkKey> {
    let above_top = center.y - range.1;
    let distance = (center.x - column.0).abs().max((center.z - column.1).abs());
    let settings = realm_lod_settings(render_distance_settings(), cfg);
    // The altitude policy sets the resident radius. A second cutoff in
    // vertical chunks drops the ground while it is still visible below.
    let (cx, cz) = column;
    let lod = lod_at_distance(distance, settings);
    let bands = column_y_bands(range, distance, center, cx, cz, cfg, eye_underground);
    let mut keys = Vec::new();
    for (min, max) in bands {
        for y in min..=max {
            keys.push(ChunkKey { coord: IVec3::new(cx, y, cz), lod });
        }
    }
    if distance <= 2 && above_top <= 2 {
        for y in center.y - 1..=center.y + 1 {
            if !bands.iter().any(|&(min, max)| min <= y && y <= max) {
                keys.push(ChunkKey { coord: IVec3::new(cx, y, cz), lod });
            }
        }
    }
    keys
}

/// Build chunk keys only for the annular ring between `min_radius` and
/// `max_radius` (inclusive, circular XZ distance from center). Used by
/// `expand_visible` to append only the newly uncovered ring each frame
/// instead of rebuilding the entire visible list from scratch.
pub(super) fn desired_chunk_keys_ring(
    center: IVec3,
    snapshot: &WorldSnapshot,
    y_cache: &mut ColumnPlans,
    min_radius: i32,
    max_radius: i32,
) -> Vec<ChunkKey> {
    let mut out = Vec::new();
    let min_radius_sq = min_radius * min_radius;
    let max_radius_sq = max_radius * max_radius;
    let eye_underground = y_cache.eye_underground(center.y);

    for dz in -max_radius..=max_radius {
        let outer = (max_radius_sq - dz * dz).isqrt();
        let inner = min_radius_sq - dz * dz;
        let offsets = if inner >= 0 {
            let first = inner.isqrt() + 1;
            [(-outer)..=(-first), first..=outer]
        } else {
            [(-outer)..=outer, 1..=0]
        };
        for dx in offsets.into_iter().flatten() {
            let cx = center.x + dx;
            let cz = center.z + dz;
            let Some(range) = y_cache.range((cx, cz)) else { continue };
            out.extend(keys_in_view(center, (cx, cz), range, &snapshot.cfg, eye_underground));
        }
    }

    for coord in snapshot.edited_coords_near(center, max_radius) {
        let distance = chunk_radial_distance_sq(center, coord);
        if distance > min_radius_sq && distance <= max_radius_sq {
            out.push(ChunkKey {
                coord,
                lod: lod_for_chunk(center, coord),
            });
        }
    }
    let mut seen = HashSet::new();
    out.retain(|key| seen.insert(key.coord));
    out.sort_by_key(|key| chunk_sort_key(center, *key));
    out
}

pub fn chunk_bounds_sphere(chunk: IVec3) -> (Vec3, f32) {
    let half = CHUNK_SIZE as f32 * 0.5;
    let center = Vec3::new(
        chunk.x as f32 * CHUNK_SIZE as f32 + half,
        chunk.y as f32 * CHUNK_SIZE as f32 + half,
        chunk.z as f32 * CHUNK_SIZE as f32 + half,
    );
    // Circumradius of a cube: half * sqrt(3)
    // Fixed-metre torches can extend beyond a quarter-metre owning voxel.
    let radius = half * 3.0_f32.sqrt() + 4.5;
    (center, radius)
}

pub fn extract_planes(view_proj: Mat4) -> [Vec4; 6] {
    let m = view_proj.to_cols_array_2d();
    let row0 = Vec4::new(m[0][0], m[1][0], m[2][0], m[3][0]);
    let row1 = Vec4::new(m[0][1], m[1][1], m[2][1], m[3][1]);
    let row2 = Vec4::new(m[0][2], m[1][2], m[2][2], m[3][2]);
    let row3 = Vec4::new(m[0][3], m[1][3], m[2][3], m[3][3]);

    let mut planes = [
        row3 + row0,
        row3 - row0,
        row3 + row1,
        row3 - row1,
        row2, // WebGPU clip depth is 0..w, not OpenGL's -w..w.
        row3 - row2,
    ];

    for plane in &mut planes {
        let normal = plane.truncate();
        let len = normal.length();
        if len > 0.0 {
            *plane /= len;
        }
    }

    planes
}

pub fn build_draw_list(cache: &ChunkCache, view_proj: Mat4) -> Vec<ChunkKey> {
    let distance = render_distance_settings().view_distance_chunks;
    let coverage = cache.resident_coverage(Vec3::ZERO, distance, 1.0);
    let mut out = Vec::new();
    build_draw_list_with_coverage(cache, view_proj, super::occlusion::eye_from(view_proj), &coverage, &mut DrawScratch::default(), &mut out);
    out
}

#[derive(Default)]
pub struct DrawScratch {
    occlusion: super::occlusion::Scratch,
    depth_keys: Vec<(f32, ChunkKey)>,
    last: Option<DrawListKey>,
    /// Side-plane normals the cached list was built against (pose cache only).
    built_normals: Option<[Vec3; 4]>,
    /// Chunks that failed only the frustum, for the GPU cull (gpu_cull.rs).
    gpu_outside: Vec<(f32, ChunkKey)>,
}

const POSE_CELL_M: f32 = 4.0;
const POSE_PAD_M: f32 = POSE_CELL_M * 1.732_050_8;

/// `--terrain-pose-cache` (parsed once, default off): reuse the draw list inside a 4 m eye cell
/// and a small rotation window, built against widened frustum planes.
fn pose_cache_enabled() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FLAG.get_or_init(|| std::env::args().skip(1).any(|a| a == "--terrain-pose-cache"))
}

/// Everything the draw list depends on besides wall-clock LOD handoffs.
#[derive(Clone, Copy, PartialEq)]
struct DrawListKey {
    view_proj: [u32; 16],
    eye: Option<[u32; 3]>,
    eye_cell: Option<IVec3>,
    pose_cache: bool,
    coverage: crate::render::coverage::ResidentCoverage,
    mesh_revision: u64,
    columns: usize,
    center: IVec3,
    spawn_ready: bool,
    radius_cap: Option<i32>,
    /// Live horizon switch, so a toggle with a still camera rebuilds the list.
    horizon: bool,
    /// Live GPU cull switch: on hands frustum rejects to the GPU, so a toggle must rebuild.
    gpu_cull: bool,
    /// Live GPU horizon switch: it drops GPU candidates, so a toggle must rebuild.
    gpu_horizon: bool,
    /// Screen-size threshold bits and scene height for the CPU fallback cull.
    screen_px: [u32; 2],
}

/// Last draw list per LOD ring: drawn chunks, triangles, near/far view depth (m bits),
/// drawn chunks whose mesh is finer than the LOD plan for their distance, and their triangles.
static RINGS: [[std::sync::atomic::AtomicU64; 6]; 5] = [const { [const { std::sync::atomic::AtomicU64::new(0) }; 6] }; 5];

fn record_rings(tris: &[u64; 5], draws: &[u32; 5], depth: &[(f32, f32); 5], finer: &[u32; 5], finer_tris: &[u64; 5]) {
    use std::sync::atomic::Ordering::Relaxed;
    for ring in 0..5 {
        let near = if draws[ring] == 0 { 0.0 } else { depth[ring].0 };
        let row = [u64::from(draws[ring]), tris[ring],
            u64::from(near.to_bits()), u64::from(depth[ring].1.to_bits()), u64::from(finer[ring]), finer_tris[ring]];
        for (slot, value) in RINGS[ring].iter().zip(row) {
            slot.store(value, Relaxed);
        }
    }
}

/// Per-ring counters from the last draw list build, for the `culling` inspect section.
pub fn ring_counters() -> serde_json::Value {
    use std::sync::atomic::Ordering::Relaxed;
    let rings: Vec<serde_json::Value> = RINGS.iter().enumerate().map(|(lod, row)| {
        let v = row.each_ref().map(|c| c.load(Relaxed));
        serde_json::json!({"lod":lod,"chunks":v[0],"triangles":v[1],
            "near_depth":f32::from_bits(v[2] as u32),"far_depth":f32::from_bits(v[3] as u32),
            "finer_than_plan":v[4],"finer_triangles":v[5]})
    }).collect();
    let finer_total: u64 = RINGS.iter().map(|row| row[4].load(Relaxed)).sum();
    let finer_tris_total: u64 = RINGS.iter().map(|row| row[5].load(Relaxed)).sum();
    let drawn_tris: u64 = RINGS.iter().map(|row| row[1].load(Relaxed)).sum();
    let finer_share = if drawn_tris == 0 { 0.0 } else { finer_tris_total as f64 / drawn_tris as f64 };
    serde_json::json!({"rings":rings,"finer_than_plan":finer_total,
        "finer_triangles":finer_tris_total,"finer_triangle_share":finer_share})
}

pub fn build_draw_list_with_coverage(
    cache: &ChunkCache,
    view_proj: Mat4,
    eye: Option<Vec3>,
    coverage: &crate::render::coverage::ResidentCoverage,
    scratch: &mut DrawScratch,
    out: &mut Vec<ChunkKey>,
) {
    cache.tick_view_fill(view_proj);
    let pose_cache = pose_cache_enabled() && eye.is_some_and(|e| e.is_finite());
    let eye_cell = eye.filter(|_| pose_cache).map(|e| (e / POSE_CELL_M).floor().as_ivec3());
    let raw_planes = extract_planes(view_proj);
    let normals = [0, 1, 2, 3].map(|i| raw_planes[i].truncate());
    let key = DrawListKey {
        view_proj: if pose_cache { [0; 16] } else { view_proj.to_cols_array().map(f32::to_bits) },
        eye: if pose_cache { None } else { eye.map(|e| [e.x.to_bits(), e.y.to_bits(), e.z.to_bits()]) },
        eye_cell,
        pose_cache,
        coverage: *coverage,
        mesh_revision: cache.gpu_mesh_revision,
        columns: cache.published_columns.len(),
        center: cache.center_chunk,
        spawn_ready: cache.spawn_ready,
        radius_cap: cache.radius_cap,
        horizon: super::horizon_cull::enabled() || super::gpu_cull::horizon_active() || super::gpu_cull::terrain_horizon_active(),
        gpu_cull: super::gpu_cull::enabled(),
        gpu_horizon: super::gpu_cull::horizon_active(),
        screen_px: super::gpu_cull::cpu_screen_key(),
    };
    let normals_hold = !pose_cache || scratch.built_normals.is_some_and(|old|
        old.iter().zip(normals).all(|(a, b)| a.distance(b) <= crate::mesh::visibility_cone::NORMAL_SLACK));
    if scratch.last == Some(key) && normals_hold {
        // depth_keys still holds the sorted result for this key.
        out.clear();
        out.extend(scratch.depth_keys.iter().map(|&(_, key)| key));
        return;
    }
    scratch.last = None;
    scratch.built_normals = pose_cache.then_some(normals);
    let mut any_transition = false;
    let now = std::time::Instant::now();
    let mut planes = raw_planes;
    if pose_cache {
        // Superset of every pose in the eye cell and rotation window; near plane unpadded.
        let reach = render_distance_settings().view_distance_chunks as f32 * 32.0;
        let side = POSE_PAD_M + crate::mesh::visibility_cone::NORMAL_SLACK * reach;
        for (i, plane) in planes.iter_mut().enumerate() {
            if i != 4 {
                plane.w += if i == 5 { POSE_PAD_M } else { side };
            }
        }
    }
    let mut occlusion = super::occlusion::Occlusion::new(cache, eye, coverage, &planes[..4], &mut scratch.occlusion);
    let gpu_horizon = super::gpu_cull::horizon_active();
    let terrain_horizon = super::gpu_cull::terrain_horizon_active();
    // Far-only mode: only `--terrain-horizon-cull` asked for the pass.
    let far_only = terrain_horizon && !super::horizon_cull::enabled() && !gpu_horizon;
    let horizon = eye.filter(|e| (super::horizon_cull::enabled() || gpu_horizon || terrain_horizon) && e.is_finite())
        .map(|e| {
            let max_m = far_only.then_some(super::gpu_cull::TERRAIN_HORIZON_OCCLUDER_MAX_M);
            super::horizon_cull::Horizon::build_within(cache, e, max_m)
        });
    let mut horizon_hidden = 0usize;
    let mut horizon_hidden_indices = 0u64;
    // `--gpu-horizon-cull`: GPU candidates dropped by the horizon before upload.
    let mut gpu_horizon_slots = 0usize;
    let (mut cull_tested, mut cull_outside, mut horizon_tested) = (0usize, 0usize, 0usize);
    let keys = &mut scratch.depth_keys;
    keys.clear();
    let forward = Vec3::new(view_proj.x_axis.w, view_proj.y_axis.w, view_proj.z_axis.w);
    let gpu_cull = key.gpu_cull;
    // Off unless VOXEL_TERRAIN_MIN_PROJ_PX is set and the GPU pass is off.
    let screen = super::gpu_cull::cpu_screen_cull(&planes);
    let mut screen_culled = 0usize;
    scratch.gpu_outside.clear();
    let (mut ring_tris, mut ring_draws) = ([0u64; 5], [0u32; 5]);
    let mut ring_depth = [(f32::MAX, 0.0f32); 5];
    // LOD-plan check: a drawn mesh finer than its planned tier costs triangles far away.
    let mut ring_finer = [0u32; 5];
    let mut ring_finer_tris = [0u64; 5];
    let lod_settings = cache.terrain_lod_settings();
    // Per-stage survivors [chunks, triangles] (resident, column, frustum, occlusion, horizon, submitted).
    let mut stages = [[0u64; 2]; super::gpu_cull::STAGE_COUNT];
    let bump = |stages: &mut [[u64; 2]; super::gpu_cull::STAGE_COUNT], stage: usize, tris: u64| {
        stages[stage][0] += 1;
        stages[stage][1] += tris;
    };

    let mut tiers = [0u64; 4];
    let mut gpu_outside_submitted = [0u64; 2];
    // Coverage admits complete surface bundles or full underground/proxy
    // bundles. The horizon and draw list use the same ownership decision.
    for (&(x, z), members) in &cache.published_columns {
        if !coverage.contains_column(x, z) {
            continue;
        }
        // Members are published in height order. Reject a tall column only
        // when every member sphere is outside the same frustum plane.
        if let [first, _, _, .., last] = members.as_slice() {
            let (bottom, radius) = chunk_bounds_sphere(*first);
            let (top, _) = chunk_bounds_sphere(*last);
            if planes[..5].iter().any(|plane| {
                let endpoint = if plane.y >= 0.0 { top } else { bottom };
                plane.truncate().dot(endpoint) + plane.w < -radius
            }) {
                // Resident stage still counts rejected columns (diagnostics only).
                for coord in members {
                    if let Some(mesh) = cache.gpu_meshes.get(coord) {
                        if mesh.index_count > 0 || mesh.outgoing_lod.is_some() {
                            bump(&mut stages, 0, u64::from(mesh.index_count / 3));
                        }
                    }
                }
                continue;
            }
        }
        for &coord in members {
            let Some(mesh) = cache.gpu_meshes.get(&coord) else { continue; };
            if mesh.index_count > 0 || mesh.outgoing_lod.is_some() {
                bump(&mut stages, 0, u64::from(mesh.index_count / 3));
            }
            let transitioning = mesh.outgoing_lod.is_some()
                && cache.lod_transition(coord, now).is_some();
            any_transition |= transitioning;
            if mesh.index_count == 0 && !transitioning {
                continue;
            }

            let (center, radius) = chunk_bounds_sphere(coord);
            let mesh_tris = u64::from(mesh.index_count / 3);
            bump(&mut stages, 1, mesh_tris);
            // Residency bounds horizontal reach. A far plane can otherwise
            // cull terrain that the resident column already masks in the horizon.
            let outside = planes[..5]
                .iter()
                .any(|plane| plane.truncate().dot(center) + plane.w < -radius);
            cull_tested += 1;
            if outside {
                cull_outside += 1;
                if gpu_cull && !transitioning && !occlusion.peek(coord) {
                    if gpu_horizon && horizon.as_ref().is_some_and(|h| h.hides(coord)) {
                        gpu_horizon_slots += 1;
                        continue;
                    }
                    // Far-only pass beside the GPU cull: the candidate never reaches the GPU.
                    if far_only
                        && horizon.as_ref().is_some_and(|h| h.hides_beyond(coord, super::gpu_cull::TERRAIN_HORIZON_MIN_M))
                    {
                        gpu_horizon_slots += 1;
                        horizon_hidden_indices += u64::from(mesh.index_count);
                        continue;
                    }
                    scratch.gpu_outside.push((forward.dot(coord.as_vec3()), ChunkKey { coord, lod: mesh.lod }));
                    gpu_outside_submitted[0] += 1;
                    gpu_outside_submitted[1] += mesh_tris;
                }
                continue;
            }
            if !transitioning && screen.as_ref().is_some_and(|s| s.hides(center, radius)) {
                screen_culled += 1;
                continue;
            }
            bump(&mut stages, 2, mesh_tris);
            // The outgoing coarse mesh is still part of the visible handoff.
            if !transitioning && occlusion.hides(coord) {
                continue;
            }
            bump(&mut stages, 3, mesh_tris);
            horizon_tested += usize::from(!transitioning && horizon.is_some());
            if !transitioning
                && horizon.as_ref().is_some_and(|h| {
                    if far_only { h.hides_beyond(coord, super::gpu_cull::TERRAIN_HORIZON_MIN_M) } else { h.hides(coord) }
                })
            {
                horizon_hidden += 1;
                horizon_hidden_indices += u64::from(mesh.index_count);
                continue;
            }
            bump(&mut stages, 4, mesh_tris);

            {
                let ring = (mesh.lod as usize).min(ring_tris.len() - 1);
                ring_tris[ring] += u64::from(mesh.index_count) / 3;
                ring_draws[ring] += 1;
                // LOD-tier check: view depth span per ring shows overlap or fine meshes far away.
                let d = (view_proj.x_axis.w * center.x + view_proj.y_axis.w * center.y
                    + view_proj.z_axis.w * center.z + view_proj.w_axis.w).max(0.0);
                ring_depth[ring] = (ring_depth[ring].0.min(d), ring_depth[ring].1.max(d));
                if !transitioning && mesh.lod < lod_for_chunk_with_settings(cache.center_chunk, coord, lod_settings) {
                    ring_finer[ring] += 1;
                    ring_finer_tris[ring] += u64::from(mesh.index_count) / 3;
                }
            }
            keys.push((forward.dot(coord.as_vec3()), ChunkKey {
                coord,
                lod: mesh.lod,
            }));
            let base = if mesh.lod == 0 { 0 } else { 2 };
            tiers[base] += 1;
            tiers[base + 1] += mesh_tris;
        }
    }
    record_rings(&ring_tris, &ring_draws, &ring_depth, &ring_finer, &ring_finer_tris);
    let helpful = occlusion.publish(keys.len());
    if horizon.is_some() && super::horizon_cull::log_enabled() {
        println!("[horizon-cull] hidden={horizon_hidden} drawn={}", keys.len());
    }
    if horizon.is_some() {
        super::horizon_cull::record_frame(horizon_tested, horizon_hidden, keys.len());
    }
    if gpu_horizon || terrain_horizon {
        crate::render::frame_pacer::record_gpu_horizon_cull(horizon_hidden, gpu_horizon_slots);
        super::gpu_cull::record_terrain_horizon(horizon_tested, horizon_hidden_indices);
    }
    scratch.occlusion.settle(helpful);

    // Publication waits for a complete column so the horizon can safely
    // yield ownership. Keep nearby uploaded pieces visible until THEIR column
    // is complete. Restricting this to an empty draw list made every temporary
    // neighbour disappear when the first unrelated column finished loading.
    // This bounded local cover does not claim the horizon's column footprint.
    if cache.spawn_ready && cache.radius_cap != Some(0) {
        for dz in -2..=2 {
            for dx in -2..=2 {
                let column = cache.center_chunk + IVec3::new(dx, 0, dz);
                if coverage.contains_column(column.x, column.z) {
                    continue;
                }
                for dy in -1..=1 {
                    let coord = column + IVec3::Y * dy;
                    let Some(mesh) = cache.gpu_meshes.get(&coord) else { continue };
                    let local_transition = mesh.outgoing_lod.is_some();
                    any_transition |= local_transition;
                    if mesh.index_count == 0 && cache.lod_transition(coord, now).is_none() {
                        continue;
                    }
                    let (center, radius) = chunk_bounds_sphere(coord);
                    if planes[..5].iter().any(|plane| {
                        plane.truncate().dot(center) + plane.w < -radius
                    }) {
                        if gpu_cull && !local_transition {
                            scratch.gpu_outside.push((forward.dot(coord.as_vec3()), ChunkKey { coord, lod: mesh.lod }));
                            gpu_outside_submitted[0] += 1;
                            gpu_outside_submitted[1] += u64::from(mesh.index_count / 3);
                        }
                        continue;
                    }
                    keys.push((forward.dot(coord.as_vec3()), ChunkKey { coord, lod: mesh.lod }));
                    let base = if mesh.lod == 0 { 0 } else { 2 };
                    tiers[base] += 1;
                    tiers[base + 1] += u64::from(mesh.index_count / 3);
                }
            }
        }
    }

    // For a perspective camera clip W is forward depth. Submit nearer opaque
    // chunks first, rather than LOD/radial order used by the work scheduler.
    // Coordinate ties keep insertion/rehash order from changing overdraw.
    keys.sort_unstable_by(|(da, a), (db, b)| da.total_cmp(db)
        .then_with(|| (a.coord.x, a.coord.y, a.coord.z).cmp(&(b.coord.x, b.coord.y, b.coord.z))));
    out.clear();
    out.extend(keys.iter().map(|&(_, key)| key));
    super::gpu_cull::record_frame(cull_tested, cull_outside, horizon_hidden, out.len());
    super::gpu_cull::record_tiers(tiers);
    // Submitted: the CPU draw list plus, with the GPU cull on, the frustum
    // candidates handed to the GPU (its survivors need a readback: not counted).
    stages[5] = [tiers[0] + tiers[2] + gpu_outside_submitted[0], tiers[1] + tiers[3] + gpu_outside_submitted[1]];
    super::gpu_cull::record_stages(&stages);
    if !gpu_cull {
        super::gpu_cull::note_cpu_screen_culled(screen_culled);
    }
    if gpu_cull {
        super::gpu_cull::publish(&planes, forward, &mut scratch.gpu_outside);
    }
    // Report-only wall time of a full rebuild, for the perf `stages_ms` A/B of the GPU cull.
    crate::gameplay_trace::note("visibility.draw_list", now.elapsed().as_secs_f64() * 1000.0);
    // Timed LOD handoffs change the list without a revision bump.
    scratch.last = (!any_transition).then_some(key);
}

#[cfg(test)]
mod crown_coverage {
    use super::*;
    use crate::fluid::VoxelScalePreset;
    use crate::world::{World, WorldType};

    /// Every tree crown that reaches into a column must sit inside that column's
    /// resident Y range, or the chunk holding its top is never generated and the
    /// crown is sliced flat at a chunk boundary.
    fn uncovered_crowns(world_type: WorldType, scale: VoxelScalePreset) -> (usize, usize, i32) {
        let cfg = World::with_seed(world_type, scale, 7).sample_config();
        let m = cfg.voxel_meters();
        let cell = cfg.blocks_for_span(12.0);
        let (mut missed, mut checked, mut worst) = (0, 0, 0);
        for cz in -24..24 {
            for cx in -24..24 {
                let (_, max_cy, _) = column_y_chunk_range(cx, cz, &cfg);
                let top_allowed = (max_cy + 1) * CHUNK_SIZE;
                let (x0, z0) = (cx * CHUNK_SIZE, cz * CHUNK_SIZE);
                for tz in
                    z0.div_euclid(cell) - 2..=(z0 + CHUNK_SIZE - 1).div_euclid(cell) + 2
                {
                    for tx in
                        x0.div_euclid(cell) - 2..=(x0 + CHUNK_SIZE - 1).div_euclid(cell) + 2
                    {
                        let Some(tree) = crate::world::tree_visual(&cfg, tx, tz) else {
                            continue;
                        };
                        let reach = tree.radius;
                        let (bx, bz) = (tree.base.x / m, tree.base.z / m);
                        if bx + reach / m < x0 as f32
                            || bx - reach / m > (x0 + CHUNK_SIZE) as f32
                            || bz + reach / m < z0 as f32
                            || bz - reach / m > (z0 + CHUNK_SIZE) as f32
                        {
                            continue;
                        }
                        checked += 1;
                        let top =
                            ((tree.base.y + tree.height + tree.crown_height) / m).ceil() as i32;
                        if top >= top_allowed {
                            missed += 1;
                            worst = worst.max(top - top_allowed);
                        }
                    }
                }
            }
        }
        (missed, checked, worst)
    }

    #[test]
    fn resident_columns_cover_whole_tree_crowns() {
        for world_type in [WorldType::Hills, WorldType::Ridged] {
            for scale in [VoxelScalePreset::OneMeter, VoxelScalePreset::QuarterMeter] {
                let (missed, checked, worst) = uncovered_crowns(world_type, scale);
                println!(
                    "{world_type:?} {scale:?}: {missed}/{checked} crowns exceed range (worst +{worst} voxels)"
                );
                assert_eq!(missed, 0);
            }
        }
    }
}
