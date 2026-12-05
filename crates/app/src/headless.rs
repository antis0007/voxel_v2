//! Headless, deterministic scenario runner: `--headless=<scenario.ron>`.
//!
//! No window; GPU cellular authority is opt-in. A scenario builds a world from a seed, applies steps
//! (place blocks, hold inputs, advance ticks) and checks world state. Every
//! pass runs with `Budget::UNBOUNDED` and waits for chunk generation, so the
//! same scenario file always produces the same world hash. Output is one JSON
//! object on stdout; the exit status is non-zero when any check fails.
//! Difference from the windowed game: nothing is meshed, so water that only
//! the mesher would have seeded stays asleep until an edit wakes it.
use crate::{
    fluid::VoxelScalePreset,
    material::{ALL_BLOCK_IDS, BlockId},
    player::{Input, Player},
    simulation::{Budget, WorldSimulation, fixed, cpu_region},
    world::{DEFAULT_START_TIME_OF_DAY, DayNightCycle, World, WorldType, default_day_length_seconds},
};
use glam::{IVec3, Vec3};
use serde::Deserialize;
use std::collections::HashSet;
mod options;
mod replay_check;
pub use replay_check::main as replay_check_main;
pub use replay_check::check as replay_check_json;
mod session;
mod threaded;
use options::RegionOptions;

#[derive(Deserialize, Debug)]
pub struct Scenario {
    #[serde(default)]
    pub name: String,
    pub world: WorldType,
    pub scale: VoxelScalePreset,
    pub seed: u32,
    /// Pins the generator; defaults to the current one.
    #[serde(default)]
    pub generator_version: Option<u32>,
    pub steps: Vec<Step>,
}

#[derive(Deserialize, Debug)]
pub enum Step {
    /// Run `ticks` fixed simulation steps (1/120 s each).
    Advance { ticks: u32 },
    /// Steps per frame for later `Advance`/`Hold`: 1 (default) settles each step unbounded; 2–8
    /// groups that many steps under one shared `WorldSimulation::live_budget`, as the window does.
    FrameSteps { steps: u8 },
    /// Opt-in: after the run, replay the same scenario on the inline driver with every
    /// `FrameSteps` forced to 1 and report the first diverging tick and section.
    TraceDiverge,
    /// Prints one `[indirect-stationary]` line with the stationary gather-reuse
    /// counters (`--indirect-stationary-reuse`); read-only, changes no state.
    IndirectStationarySnapshot,
    /// Sets the session-only `step_counted_residency` world rule for later steps.
    StepCountedResidency { on: bool },
    /// Sets the per-tick thermal cell quota (the `thermal_cell_quota` preference; 0 = old path)
    /// for later steps, so grouped `FrameSteps` cap thermal work by count, not wall time.
    ThermalCellQuota { cells: u32 },
    /// Sets the default-off `fixed_sand_quota` world system for later steps, so grouped
    /// `FrameSteps` cap sand work per tick instead of sharing a wall-clock frame budget.
    FixedSandQuota { on: bool },
    /// Sets the default-off `water_quota_per_tick` world system for later steps, so grouped
    /// `FrameSteps` cap water cells per fixed tick instead of sharing a frame budget.
    WaterQuotaPerTick { on: bool },
    /// Sets the default-off `fixed_step_sim_quota` world system for later steps, so every
    /// 120 Hz step in a grouped `FrameSteps` gets the same fluid/thermal/rigid op caps.
    FixedStepSimQuota { on: bool },
    /// Overrides `--cellular-water-quota` for later steps (0 = unbounded): water transfers per
    /// fixed tick, tick-seeded round-robin admission. Prints one `[water-quota]` line with the
    /// deferred total so far. Restored to the CLI flag when the run ends.
    WaterTransferQuota { cells: u32 },
    /// Overrides `--drainage-step-quota` for later steps (fixed 256 drained cells per tick,
    /// `(y, x, z)` wake order) and prints one `[drainage-quota]` line with the totals so far.
    /// Restored when the run ends.
    DrainageStepQuota { on: bool },
    /// Sets the per-tick granular (sand) cell quota (the `granular_cell_quota` preference;
    /// 0 = old path) for later steps, e.g. 2048, and prints one `[sand-quota]` line with the
    /// quota in force and cells deferred so far. Restored when the run ends.
    GranularCellQuota { cells: u32 },
    /// Sets the default-off `deterministic_rigid_quota` world system for later steps (fixed
    /// 64 contacts / 8 fracture sites per tick, no wall deadline). Prints one `[rigid-quota]`
    /// line with the quotas the last tick applied and last/peak rigid tick µs (report only),
    /// then resets the peak so the next toggle reports the span in between.
    DeterministicRigidQuota { on: bool },
    /// Overrides `--fixed-env-quota` for later steps: environment events per tick are a
    /// fixed count instead of stopping at the shared wall-clock frame budget.
    FixedEnvQuota { on: bool },
    /// Overrides `--env-sim-quota` for later steps (0 = off): at most `cells` soil/sediment
    /// cells per 120 Hz step, cells beyond 64 m only on even steps. Put back when the run ends.
    EnvSimQuota { cells: u32 },
    /// Overrides `--thermal-phase-priority` for later steps: up to 64 phase-changing cells
    /// step first each tick and ambient gain above the melt point goes into the latent store.
    ThermalPhasePriority { on: bool },
    /// Overrides `--tiered-far-environment-cadence` for later steps: soil cells beyond 64 m
    /// of every anchor reschedule at quarter cadence with a seeded phase.
    TieredFarEnvCadence { on: bool },
    /// Overrides `--tiered-fluid-cadence` for later steps: water beyond 64 m of the player
    /// steps on its chunk's seeded stride-4 tick under the far cell quota. Prints one
    /// `[tiered-fluid]` line with the totals so far, then resets them. Restored when the run ends.
    TieredFluidCadence { on: bool },
    /// Overrides `--far-fluid-stride` for later steps: water within 64 m steps every tick,
    /// 64..128 m on a seeded stride 4, beyond 128 m on stride 8. Prints one `[far-fluid-stride]`
    /// line with the live decision hash and counters so far (the toggle resets the live
    /// counters). Restored to off when the run ends.
    FarFluidStride { on: bool },
    /// Item ids (Debug names) a `--ledger-check` run may gain or lose in this scenario.
    LedgerAllow { ids: Vec<String> },
    /// Join two modular station modules at free docking ports (`VOXEL_MODULAR_STATIONS=1`).
    StationDock { a: u32, port_a: u8, b: u32, port_b: u8 },
    /// Split two docked station modules (`VOXEL_MODULAR_STATIONS=1`).
    /// `expect_fail` (default false) passes only when `undock` returns false.
    StationUndock { a: u32, b: u32, #[serde(default)] expect_fail: bool },
    /// Hold these inputs for `ticks` steps, then release them.
    Hold {
        ticks: u32,
        #[serde(default)]
        forward: bool,
        #[serde(default)]
        back: bool,
        #[serde(default)]
        left: bool,
        #[serde(default)]
        right: bool,
        #[serde(default)]
        jump: bool,
        #[serde(default)]
        sprint: bool,
        #[serde(default)]
        cast: bool,
        #[serde(default)]
        sneak: bool,
        /// Pressed on the first tick of the hold (a tap, like the key edge).
        #[serde(default)]
        dash: bool,
        #[serde(default)]
        place: bool,
        #[serde(default)]
        mine: bool,
        #[serde(default)]
        pick: bool,
    },
    /// Set a block at a voxel offset from the player's feet.
    Place { offset: [i32; 3], block: String },
    /// Set a block at an absolute voxel coordinate.
    PlaceAt { at: [i32; 3], block: String },
    /// Set a block (offset from the feet) through the player edit admission
    /// (`prepare_tool_edit`), stepping one tick at a time until it is admitted
    /// (at most `max_ticks`, default 240). With `TickClockedEdits` on, release
    /// follows the 120 Hz tick quota, so 1- and 4-step frames land it on the same tick.
    ToolEdit { offset: [i32; 3], block: String, #[serde(default)] max_ticks: Option<u32> },
    /// Exact development-region water volume (0..=64), without legacy rounding.
    Water64 { at: [i32; 3], volume: u8 },
    /// Conditional edit against the cell in the player's published view.
    EditAt { at: [i32; 3], block: String },
    /// Build a `size`³ cobblestone mass (2–8) on a one-cell pillar at `at` (offset from the
    /// player's feet, like `Place`), remove the pillar,
    /// advance `ticks` and print one `[rigid-collapse]` line; fails if bodies stay awake past
    /// `expect_asleep_by`. Step time is report only. Optional `stagger` / `near_first` override
    /// those rigid switches for this step only (restored after), so one run compares paths.
    MeasureRigid {
        at: [i32; 3], size: u8, ticks: u32, expect_asleep_by: u32,
        #[serde(default)] stagger: Option<bool>,
        #[serde(default)] near_first: Option<bool>,
        /// Optional warm-contact override for this step (restored to the env default after).
        #[serde(default)] warm: Option<bool>,
    },
    /// Place a `size`³ ice cube (1–4) at `at` (offset from the feet, like `Place`), advance
    /// `ticks` and print one `[ice-melt]` line with first and last melt tick. Optional
    /// `edit_enrol` overrides the warm-ice edit-enrol switch for this step (restored after).
    /// Fails when `expect_melted_by` is set and a cell is still ice after that tick.
    MeasureMelt {
        at: [i32; 3], size: u8, ticks: u32,
        #[serde(default)] expect_melted_by: Option<u32>,
        #[serde(default)] edit_enrol: Option<bool>,
        /// Optional convection-scaled air film override for this step (restored after).
        #[serde(default)] convection: Option<bool>,
        /// Optional check that the cube's ambient air (climate at its base, C) is within
        /// 0.5 C of this value, so a melt-tick comparison is pinned to one temperature.
        #[serde(default)] expect_ambient_c: Option<f32>,
        /// Optional flat ambient (C, clamped -80..80) for this step on a Superflat world,
        /// restored after; lets the 1-vs-4 FrameSteps melt pair run at 25 C.
        #[serde(default)] set_ambient_c: Option<f32>,
        /// Optional ambient ice warming override (`--thermal-ambient-melt`) for this step,
        /// restored after; the `[ice-melt]` line reports its gain ticks and melted cells.
        #[serde(default)] ambient_melt: Option<bool>,
    },
    /// Re-parse `assets/materials.ron` (needs `VOXEL_RON_LIVE_RELOAD=1`) and print one
    /// `[reload-materials]` line with reload_ms, material_count and revision. A rejected
    /// file keeps the active table; fails only when `expect_accepted` disagrees.
    ReloadMaterials {
        #[serde(default)] expect_accepted: Option<bool>,
    },
    /// Inventory-backed conditional placement from a selected hotbar slot.
    BuildAt { at: [i32; 3], slot: usize },
    /// Conditional mining with a retained inventory reward.
    MineAt { at: [i32; 3] },
    SelectSlot { slot: usize },
    Aim { yaw: f32, pitch: f32 },
    /// Print the published exact cell and its real CA tick to stderr.
    InspectCell { at: [i32; 3] },
    /// Move the player (metres).
    Teleport { to: [f32; 3] },
    Expect(Check),
    /// Generate and mesh the chunk columns within `radius` chunks of the
    /// player's chunk (one chunk above and below) on this thread.
    /// `shrink_slack` (optional) switches the opt-in exact-fit slack shrink for
    /// this and later rings; omitted keeps the current setting (default off).
    MeshRing { radius: u8, #[serde(default)] coarse: bool, #[serde(default)] shrink_slack: Option<bool> },
    /// Read-only: meshes only columns entering the ring per chunk crossing; reports to stderr.
    MeasureTravel { direction: [i32; 2], crossings: u8, radius: u8, #[serde(default)] coarse: bool, #[serde(default)] expect_entered: Option<u32>, #[serde(default)] near_fine_first: bool },
    /// Sum resident voxel data heap bytes (edited block storage and water map)
    /// for chunks within `radius` (at most 8) columns of the player, one chunk above and below.
    ChunkMemory { radius: u8 },
    /// Read-only: top-of-column surface histogram, bedrock beds and riser ratio
    /// over resident columns within `radius_m` (at most 64) of the player.
    /// `generated` (default false) reads unloaded cells from the generator via
    /// `World::get`, radius capped at 96 cells.
    SurfaceCapture { radius_m: u8, bedrock: Vec<String>, #[serde(default)] ignore: Vec<String>, #[serde(default)] generated: bool },
    /// Time `engine_worldgen::generate_padded` over the cube of chunks within `radius_chunks`
    /// (at most 8) of the player's chunk, in sorted coordinate order. Report only: no world mutation.
    /// `passes` (default 1, at most 8) repeats the cube, keeps each chunk's fastest time and
    /// fails the step if the generated content differs between passes.
    /// `expect_digest` (default none) fails the step when the FNV-1a 64 terrain digest differs.
    /// `workers` (default 0 = the original serial loop) generates on 1..=16 scoped threads and
    /// reports wall-clock `chunks_per_s` plus `scaling_milli` against the scenario's one-worker rate.
    MeasureGenerate { radius_chunks: u8, #[serde(default)] passes: u8, #[serde(default)] expect_digest: Option<u64>, #[serde(default)] workers: u8 },
    /// Advance `ticks` (at most 1<<16) fixed steps through the same path as `Advance` and time
    /// each one. Report only: p50/p95/max wall ms, steps over 8.33 ms and cells stepped per ms
    /// go into the summary's `step_time`; the simulation never reads them.
    MeasureStep { ticks: u32 },
    /// Turn the far-chunk half-rate thermal rule on or off (default off).
    ThermalFarHalfRate { on: bool },
    /// Write resident edited chunks within `radius` (at most 16) columns of the player to a
    /// scratch region store under `target/axiom-dev/save-measure`, read them back through the
    /// production reader, and report chunks, disk bytes, io p50/p95 and content hash equality.
    /// The live save directory is untouched.
    MeasureSave { radius: u8 },
    /// Place one factory machine, fill its input buffer, run `ticks` fixed 120 Hz factory steps and
    /// fail when its output buffer holds fewer than `expect_min` of `expect_output_item`.
    RunMachine { kind: String, at: [i32; 3], input_item: String, input_count: u32, ticks: u32,
        expect_output_item: String, expect_min: u32 },
    /// Write the production session checkpoint to a scratch folder, load it into a second
    /// session and compare per-section hashes (report-only; `expect_equal` fails on any difference).
    /// `advance_ticks` > 0 (cap 4096) then steps both sessions one `Advance` tick at a time with no
    /// new input and reports the first tick and section whose hashes diverge.
    MeasureCheckpoint { #[serde(default)] expect_equal: bool, #[serde(default)] advance_ticks: u32 },
    /// Write `count` (at most 4096) Stone cells picked by a seeded hash of (world seed, index)
    /// within `radius` (at most 8) chunks of the player's feet through `World::set`, mark each
    /// edit chunk plus halo with `mark_chunk_and_neighbors_dirty`, and time `mesh::measure`
    /// over that dirty set. Reports edits, dirty_chunks, chunks_per_edit_milli (deterministic)
    /// and report-only remesh_ms / ms_per_edit.
    MeasureEdits { count: u16, radius: u8 },
    /// Turn the session-only `activity_sleep_stamps` switch on or off.
    /// `cap` (default none = 65,536): a smaller stamp cap so a check reaches eviction.
    SleepStamps { on: bool, #[serde(default)] cap: Option<usize> },
    /// Cap cellular cells per fixed step (clamped to 1..=1<<20); `None` restores the default.
    SimBudget { cells: Option<u32> },
    /// Turn the low-power simulation preset on or off (far half rate, catch-up 1, half water quota).
    LowPower { on: bool },
    /// Counted cellular debt rule: carry-over in cells (quota - cells served), no wall-clock budget.
    CountedDebt { on: bool },
    /// Tick-clocked tool edits: a fixed count released per 120 Hz tick, no readiness-timed release.
    TickClockedEdits { on: bool },
    /// Record the world hash every `every` ticks into the summary's `trace` (0 turns it off).
    /// `sections` (default false = single hash only): also record per-section hashes
    /// (`TRACE_SECTIONS` order) so a trace diff names the diverging subsystem.
    HashTrace { every: u32, #[serde(default)] sections: bool },
    /// Run the unspawned shark controller (`assets/sharks.ron`) from `start` against scripted
    /// `(pos, bleeding)` prey for `ticks` fixed steps (at most 1<<16); the summary's `shark`
    /// records the picked target, each phase change tick and the first bite tick. No world mutation.
    /// Optional checks (omitted = report only): `expect_picked` is the prey index the shark
    /// must pick; `expect_spans_match` requires the Telegraph and Lunge spans to equal
    /// `telegraph_ticks` and `lunge_ticks`. A mismatch is a scenario failure.
    SharkTrial {
        start: [f32; 3],
        prey: Vec<([f32; 3], bool)>,
        ticks: u32,
        #[serde(default)] expect_picked: Option<usize>,
        #[serde(default)] expect_spans_match: bool,
    },
    /// Run the turret rules (`assets/turret.ron`) from `from` against scripted `(id, pos, hostile)`
    /// candidates for `ticks` fixed steps (at most 1<<16); appends `{shots,targets,ammo_left,first_tick}`
    /// to the summary's `controller`. No world mutation.
    TurretTrial {
        from: [i32; 3],
        ammo: u32,
        #[serde(default)] hostile_only: bool,
        candidates: Vec<(u64, [i32; 3], bool)>,
        ticks: u32,
    },
    /// Run `ops` on the shared controller VM once per fixed tick for `runs` ticks (at most
    /// `MAX_SHARK_TRIAL_TICKS`) against snapshot `slots`; `caps` defaults to `Caps::default()`.
    /// Appends one entry to the summary's `controller`: per run the actions and the end
    /// (Yielded/Halted/BudgetExhausted/Faulted). Stops after a halt or fault. No world mutation.
    ControllerProgram {
        #[serde(default)] name: String,
        #[serde(default)] ops: Vec<crate::simulation::controller_vm::Op>,
        /// Optional hex-stroke glyph patterns compiled via `compile_glyphs` instead of `ops`.
        #[serde(default)] glyphs: Vec<Vec<u8>>,
        #[serde(default)] slots: Vec<i64>,
        #[serde(default)] caps: Option<crate::simulation::controller_vm::Caps>,
        runs: u32,
        /// Optional checks: the last run's end label and the total action count; a
        /// mismatch is a scenario failure. Omitted means report only (old behaviour).
        #[serde(default)] expect_end: Option<String>,
        #[serde(default)] expect_actions_total: Option<usize>,
    },
}

/// Largest tick count a `SharkTrial` step may run.
const MAX_SHARK_TRIAL_TICKS: u32 = 1 << 16;

/// Largest cell cap a `SimBudget` step may set.
const MAX_SIM_BUDGET_CELLS: u32 = 1 << 20;

#[derive(Deserialize, Debug)]
pub enum Check {
    /// The block at a voxel offset from the player's feet is `is` (a `BlockId` name).
    Block { offset: [i32; 3], is: String },
    BlockAt { at: [i32; 3], is: String },
    /// Player height in metres lies in `[min, max]`.
    PlayerY { min: f32, max: f32 },
    /// Player position and velocity are finite.
    Finite,
    /// Water volume (0-8 per cell) at a voxel offset from the feet is at least `min`.
    Water { offset: [i32; 3], min: u8 },
    /// The world hash equals this value (taken from a previous run's summary).
    Hash { is: String },
    /// The latest `MeshRing` stays within these deterministic sizes; `max_p95_ms`
    /// (default none) also bounds its report-only per-chunk mesh p95 wall time.
    Mesh { max_bytes_per_chunk: u32, max_triangles: u64, #[serde(default)] max_p95_ms: Option<f64> },
    /// Coarse-to-fine ratio of the latest coarse `MeshRing` against the latest fine `MeshRing`
    /// at the same radius, in thousandths (`coarse * 1000 / fine`).
    MeshRatio { max_triangles_milli: u32, max_bytes_milli: u32 },
    /// The latest `ChunkMemory` stays within this voxel data size per chunk.
    ChunkMemory { max_bytes_per_chunk: u32 },
    /// Counted cellular work so far stays within these limits.
    Work { max_cells_per_step: u32, max_exhausted_steps: u32 },
    /// Total counted work so far stays within these integer limits (machine-independent).
    WorkTotal { max_cells_stepped: u64, max_bodies_stepped: u64, max_thermal_cells: u64 },
    /// Counted work so far reaches these floors (proves the counters are fed).
    /// `min_thermal_cells` / `min_bodies_stepped` default to 0 (no floor).
    WorkMin {
        min_cellular_steps: u64,
        min_cells_stepped: u64,
        #[serde(default)] min_thermal_cells: u64,
        #[serde(default)] min_bodies_stepped: u64,
        /// Default 0: at least this many steps stopped on the cap/budget with work left.
        #[serde(default)] min_exhausted_steps: u32,
    },
    /// Counted work so far equals these exact integers; omitted fields are not checked.
    /// Pin measured totals here so a simulation change moves a machine-independent number.
    WorkIs {
        #[serde(default)] cellular_steps: Option<u64>,
        #[serde(default)] cells_stepped: Option<u64>,
        #[serde(default)] bodies_stepped: Option<u64>,
        #[serde(default)] thermal_cells: Option<u64>,
        #[serde(default)] exhausted_steps: Option<u32>,
        #[serde(default)] peak_cells_in_step: Option<u32>,
    },
    /// Chunk sleep stamps so far reach these totals (`SleepStamps(on: true)` first).
    /// `min_gap` (default 0): the longest wake gap, in fixed-step ticks, is at least this.
    /// `max_gap` (default none): the longest wake gap is at most this (ticks between the
    /// first possible sleep and the waking edit), so the gap is bracketed from both sides.
    /// `exact_gap` (default false): the latest wake gap equals the ticks from the latest
    /// sleep stamp before that wake to the wake (one sleeping chunk: settle to edit).
    /// `min_evicted` (default 0): at least this many stamps were dropped at the cap.
    Slept { min_slept: u64, min_woken: u64, #[serde(default)] min_gap: u64, #[serde(default)] max_gap: Option<u64>, #[serde(default)] exact_gap: bool, #[serde(default)] min_evicted: u64 },
    /// The hash trace so far equals the `trace` in an earlier summary JSON file
    /// (entries up to the current tick); fails with the first divergent tick.
    /// `diverge_not_before` (default none = strict): a divergence at or after this tick
    /// passes (still printed as `first_diverge`); an earlier one fails.
    TraceMatches { path: String, #[serde(default)] diverge_not_before: Option<u64> },
    /// Every `MeasureMelt` so far melted the same cells on the same first/last 120 Hz tick
    /// as the reference scenario at `path` (run in memory); fails with the first mismatch.
    MeltMatches { path: String },
    /// Freight momentum ledger (hook delta + orbital stock + in transit - imported) has zero
    /// residual; a failure prints the four terms and the residual. Read-only.
    FreightLedgerBalanced,
    /// Modular station lowest pressure lies within `[min, max]` (`VOXEL_MODULAR_STATIONS=1`).
    StationLowestPressure { min: u16, max: u16 },
    /// Run the whole scenario a second time in this process after it ends; fails with the
    /// first divergent trace tick (or the differing final hash) when the two runs disagree.
    TraceRepeats,
    /// The latest `MeasureGenerate` produced at least `min_chunks` chunks and skipped at
    /// most `max_skipped`; `max_p95_ms` (default none) bounds the per-chunk p95 wall time;
    /// `content_hash` (default none) pins the generated block content; `min_scaling_milli`
    /// (default none) requires the latest worker step's scaling_milli to reach that floor.
    Generate { min_chunks: u64, #[serde(default)] max_skipped: u64, #[serde(default)] max_p95_ms: Option<f64>, #[serde(default)] content_hash: Option<u64>, #[serde(default)] min_scaling_milli: Option<i64> },
    /// The latest `MeasureSave` wrote at least `min_chunks` chunks at most
    /// `max_bytes_per_chunk` disk bytes each; `hash_equal` requires the reloaded content
    /// hash to equal the hash before writing.
    Save { min_chunks: u64, max_bytes_per_chunk: u32, hash_equal: bool,
        /// Optional ceilings on scratch-store write/read p95 milliseconds.
        #[serde(default)] max_write_ms_p95: Option<f64>, #[serde(default)] max_read_ms_p95: Option<f64>,
        /// Optional ceilings on scratch-store write/read p50 milliseconds.
        #[serde(default)] max_write_ms_p50: Option<f64>, #[serde(default)] max_read_ms_p50: Option<f64> },
    /// The latest `MeasureEdits` dirtied at most `max_chunks_per_edit_milli` chunks per
    /// thousand edits; `max_remesh_ms` (default none) bounds its report-only remesh wall time.
    EditFanout { max_chunks_per_edit_milli: u32, #[serde(default)] max_remesh_ms: Option<f64>, #[serde(default)] max_dirty_chunks: Option<u32> },
    /// The latest `MeasureStep` had at most `max_over_budget` steps over 8.33 ms; `max_p95_ms`
    /// (default none) bounds its per-step p95 wall time.
    StepTime { #[serde(default)] max_p95_ms: Option<f64>, max_over_budget: u32 },
    /// The last fixed tick on which cellular work stepped cells (`settle_tick`)
    /// lies in `[min_tick, max_tick]`.
    SettledBy { max_tick: u32, #[serde(default)] min_tick: u32 },
}

/// Largest `MeasureStep` tick count.
const MAX_MEASURE_STEP_TICKS: u32 = 1 << 16;
/// One fixed step's wall-time budget (1/120 s) in ms.
const STEP_BUDGET_MS: f64 = 1000.0 / 120.0;

/// Latest `MeasureStep` result; all wall times are report-only, never hashed.
#[derive(Debug, Clone, Copy)]
pub struct StepTime {
    pub steps: u32,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub max_ms: f64,
    pub over_budget: u32,
    pub cells_stepped: u64,
    pub cells_per_ms: f64,
    /// Hardware-independent per-phase work over the measured steps (counts only, no wall clock).
    pub work: PhaseWork,
}

/// Per-phase totals and per-step maxima of `WorldSimulation::update` work during one `MeasureStep`.
#[derive(Debug, Clone, Copy, Default)]
pub struct PhaseWork {
    pub cells_max: u64,
    pub bodies_total: u64,
    pub bodies_max: u64,
    pub thermal_total: u64,
    pub thermal_max: u64,
    /// Measured steps in which a cellular step stopped on the cell cap or shared budget with work left.
    pub budget_exhausted_ticks: u32,
    pub factory_total: u64,
    pub factory_max: u64,
    /// Measured steps that left cellular catch-up owed (`catch_up_deferred` rose): the starved phase.
    pub cellular_deferred_ticks: u32,
    /// Largest per-tick count of thermal cells the quota deferred (0 when uncapped).
    pub thermal_deferred_max: u32,
}

impl PhaseWork {
    /// Fold one step's counter delta (`after - before`) in.
    fn add(&mut self, before: &crate::simulation::WorkCounters, after: &crate::simulation::WorkCounters) {
        let cells = after.cells_stepped.saturating_sub(before.cells_stepped);
        let bodies = after.bodies_stepped.saturating_sub(before.bodies_stepped);
        let thermal = after.thermal_cells.saturating_sub(before.thermal_cells);
        self.cells_max = self.cells_max.max(cells);
        self.bodies_total = self.bodies_total.saturating_add(bodies);
        self.bodies_max = self.bodies_max.max(bodies);
        self.thermal_total = self.thermal_total.saturating_add(thermal);
        self.thermal_max = self.thermal_max.max(thermal);
        self.thermal_deferred_max = self.thermal_deferred_max.max(crate::simulation::thermal_cells_deferred());
        let jobs = after.factory_jobs.saturating_sub(before.factory_jobs);
        self.factory_total = self.factory_total.saturating_add(jobs);
        self.factory_max = self.factory_max.max(jobs);
        if after.budget_exhausted_steps > before.budget_exhausted_steps {
            self.budget_exhausted_ticks = self.budget_exhausted_ticks.saturating_add(1);
        }
    }
}

impl StepTime {
    fn from_samples(mut ms: Vec<f64>, cells_stepped: u64) -> Self {
        ms.sort_by(f64::total_cmp);
        let at = |q: f64| ms.get(((ms.len().saturating_sub(1)) as f64 * q).round() as usize).copied().unwrap_or(0.0);
        let total: f64 = ms.iter().sum();
        StepTime {
            steps: u32::try_from(ms.len()).unwrap_or(u32::MAX),
            p50_ms: at(0.5),
            p95_ms: at(0.95),
            max_ms: ms.last().copied().unwrap_or(0.0),
            over_budget: u32::try_from(ms.iter().filter(|&&m| m > STEP_BUDGET_MS).count()).unwrap_or(u32::MAX),
            cells_stepped,
            cells_per_ms: if total > 0.0 { cells_stepped as f64 / total } else { 0.0 },
            work: PhaseWork::default(),
        }
    }

    fn json(&self) -> String {
        format!(",\"step_time\":{{\"steps\":{},\"p50_ms\":{:.4},\"p95_ms\":{:.4},\"max_ms\":{:.4},\"over_budget\":{},\"cells_stepped\":{},\"cells_per_ms\":{:.1}}}",
            self.steps, self.p50_ms, self.p95_ms, self.max_ms, self.over_budget, self.cells_stepped, self.cells_per_ms)
    }
}

/// Latest `MeasureEdits` result; `remesh_ms` is report-only wall time, never hashed.
#[derive(Debug, Clone, Copy)]
struct EditFanout {
    edits: u32,
    dirty_chunks: u32,
    chunks_per_edit_milli: u32,
    remesh_ms: f64,
}

/// Largest `MeasureEdits` count and chunk radius.
const MAX_MEASURE_EDITS: u16 = 4096;
const MAX_MEASURE_EDITS_RADIUS: u8 = 8;

/// Seeded `MeasureEdits` cell for `index`: horizontal offset within `radius` chunks plus half a
/// chunk of the feet, vertical offset in -4..=3. Pure function of (seed, index, radius).
fn measure_edit_cell(seed: u32, index: u32, radius: u8, feet: IVec3) -> IVec3 {
    let mut h = (u64::from(seed) << 32 | u64::from(index)) ^ 0x9e37_79b9_7f4a_7c15;
    h ^= h >> 33;
    h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
    h ^= h >> 33;
    h = h.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    h ^= h >> 33;
    let size = crate::world::CHUNK_SIZE as i64;
    let reach = i64::from(radius) * size + size / 2;
    let span = (2 * reach).max(1) as u64;
    let dx = (h % span) as i64 - reach;
    let dz = ((h >> 21) % span) as i64 - reach;
    let dy = ((h >> 42) % 8) as i64 - 4;
    feet + IVec3::new(dx as i32, dy as i32, dz as i32)
}

/// Snapshot of one `MeshRing` step (fine or coarse) for `Check::MeshRatio` and summary output.
#[derive(Debug, Clone, Copy)]
pub struct MeshRingSnap {
    pub radius: u8,
    pub chunks: u64,
    pub triangles: u64,
    pub bytes: u64,
    /// Vertex and index byte totals (`bytes` is their sum).
    pub vertex_bytes: u64,
    pub index_bytes: u64,
    /// Per-chunk mesh bytes (vertex + index) spread: p50, p95, max.
    pub spread: (u64, u64, u64),
    /// (view distance, LOD start) chunks this ring was measured at.
    pub taken_at: (i64, i64),
    /// The prior `MeshRing` of the same kind in this run: (bytes per chunk, chunks, view, lod start);
    /// read-only before/after pairing, `None` on the first ring of that kind.
    pub previous: Option<(u64, u64, i64, i64)>,
}

impl MeshRingSnap {
    fn bytes_per_chunk(&self) -> u64 {
        self.bytes.checked_div(self.chunks).unwrap_or(0)
    }

    /// Read-only footprint for the `--report-chunk-memory` summary.
    fn footprint_json(&self) -> String {
        let previous = self.previous.map_or("null".to_string(), |(bytes, chunks, view, lod)| format!(
            "{{\"bytes_per_chunk\":{bytes},\"chunks\":{chunks},\"view_distance_chunks\":{view},\"lod_start_chunks\":{lod},\"delta_bytes_per_chunk\":{},\"settings_changed\":{}}}",
            self.bytes_per_chunk() as i64 - bytes as i64, self.taken_at != (view, lod)));
        format!("{{\"radius\":{},\"chunks\":{},\"vertex_bytes\":{},\"index_bytes\":{},\"total_bytes\":{},\"p50_bytes\":{},\"p95_bytes\":{},\"max_bytes\":{},\"bytes_per_chunk\":{},\"previous\":{previous}}}",
            self.radius, self.chunks, self.vertex_bytes, self.index_bytes, self.bytes, self.spread.0, self.spread.1, self.spread.2,
            self.bytes_per_chunk())
    }
}

/// Coarse-to-fine mesh cost ratio in thousandths (`coarse * 1000 / fine`).
#[derive(Debug, Clone, Copy)]
pub struct MeshRatio {
    pub radius: u8,
    pub fine_chunks: u64,
    pub coarse_chunks: u64,
    pub triangles_milli: u32,
    pub bytes_milli: u32,
}

impl MeshRatio {
    fn json(&self) -> String {
        format!(
            ",\"mesh_ratio\":{{\"radius\":{},\"fine_chunks\":{},\"coarse_chunks\":{},\"triangles_milli\":{},\"bytes_milli\":{}}}",
            self.radius, self.fine_chunks, self.coarse_chunks, self.triangles_milli, self.bytes_milli
        )
    }
}

fn mesh_ratio_between(fine: Option<MeshRingSnap>, coarse: Option<MeshRingSnap>) -> Result<MeshRatio, String> {
    let fine = fine.ok_or_else(|| "mesh ratio check requires a fine MeshRing".to_string())?;
    let coarse = coarse.ok_or_else(|| "mesh ratio check requires a coarse MeshRing".to_string())?;
    if fine.radius != coarse.radius {
        return Err(format!(
            "mesh ratio radii differ: fine radius {} vs coarse radius {}",
            fine.radius, coarse.radius
        ));
    }
    if fine.triangles == 0 || fine.bytes == 0 {
        return Err(format!(
            "mesh ratio fine ring is empty (triangles={}, bytes={})",
            fine.triangles, fine.bytes
        ));
    }
    let milli = |c: u64, f: u64| -> u32 {
        let v = (u128::from(c) * 1000) / u128::from(f);
        u32::try_from(v).unwrap_or(u32::MAX)
    };
    Ok(MeshRatio {
        radius: fine.radius,
        fine_chunks: fine.chunks,
        coarse_chunks: coarse.chunks,
        triangles_milli: milli(coarse.triangles, fine.triangles),
        bytes_milli: milli(coarse.bytes, fine.bytes),
    })
}

pub struct Session {
    pub world: World,
    pub player: Player,
    pub day_night: DayNightCycle,
    pub sim: WorldSimulation,
    pub input: Input,
    pub ticks: u64,
    dirty_blocks: HashSet<IVec3>,
    dirty_chunks: HashSet<IVec3>,
    /// `MeshRing` results in order, with report-only wall time and per-chunk mesh times in ms.
    mesh_rings: Vec<(crate::mesh::MeshMeasure, f64, Vec<f64>)>,
    /// Latest fine `MeshRing` result (`coarse: false`).
    latest_fine_mesh: Option<MeshRingSnap>,
    /// Latest coarse `MeshRing` result (`coarse: true`).
    latest_coarse_mesh: Option<MeshRingSnap>,
    /// Per-`MeshRing` build-byte deltas (JSON rows); filled only under `--report-mesh-memory`.
    mesh_ring_memory: Vec<String>,
    checkpoint_json: Option<String>,
    edit_fanout_json: Option<String>,
    travel_json: Option<String>,
    save_json: Option<String>,
    machine_json: Option<String>,
    surface_json: Option<String>,
    /// Latest `ChunkMemory` result.
    chunk_memory: Option<ChunkMemory>,
    /// Latest `MeasureGenerate` result (wall time is report-only, never hashed).
    generate: Option<GenerateMeasure>,
    /// Latest `MeasureSave` result (io timings are report-only, never hashed).
    save: Option<crate::world::regions::SaveRoundTrip>,
    /// Latest `MeasureEdits` result.
    edit_fanout: Option<EditFanout>,
    /// Latest `MeasureStep` result (wall time is report-only, never hashed).
    step_time: Option<StepTime>,
    /// Hash trace: `HashTrace { every }` records `(tick, hash)` each `every` ticks (0 = off).
    trace: HashTrace,
    /// Latest `SharkTrial` result as a JSON object.
    shark: Option<String>,
    /// `ControllerProgram` results in step order, each a JSON object.
    controller: Vec<String>,
    /// `FrameSteps` value, 1..=8; 1 keeps the per-step unbounded path.
    frame_steps: u8,
    /// `FrameSteps` group accounting: [grouped steps, steps given a split quota, steps that began
    /// with the group budget already spent]. Diagnostic only; never hashed.
    frame_budget_counts: [u64; 3],
}

/// Bounded `(tick, world hash)` record; off until a `HashTrace` step turns it on.
#[derive(Default)]
pub(crate) struct HashTrace {
    every: u32,
    entries: Vec<(u64, u64)>,
    truncated: bool,
    /// Record per-section hashes beside each entry.
    with_sections: bool,
    /// Per-section hashes, parallel to `entries` when `with_sections` was on.
    sections: Vec<[u64; TRACE_SECTION_COUNT]>,
}

/// At most this many trace entries are kept; later ones set `truncated`.
const TRACE_CAP: usize = 4096;

const TRACE_SECTION_COUNT: usize = 5;
/// Fixed section order for per-section trace hashes.
const TRACE_SECTIONS: [&str; TRACE_SECTION_COUNT] = ["terrain", "water", "factory", "adventure", "player"];
const FNV_OFFSET: u64 = 0xcbf29ce484222325;

fn fnv_feed(h: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *h = (*h ^ u64::from(b)).wrapping_mul(0x100000001b3);
    }
}

impl Session {
    pub fn new(
        world_type: WorldType,
        scale: VoxelScalePreset,
        seed: u32,
        generator_version: Option<u32>,
    ) -> Self {
        Self::new_with_storage(world_type, scale, seed, generator_version, None)
    }

    fn new_with_storage(world_type: WorldType, scale: VoxelScalePreset, seed: u32,
        generator_version: Option<u32>, directory: Option<&std::path::Path>) -> Self {
        let mut world = if let Some(directory) = directory {
            World::with_seed_in(world_type, scale, seed, directory)
        } else { World::with_seed(world_type, scale, seed) };
        if let Some(version) = generator_version {
            world.generator_version = version;
        }
        let mut player = Player::new();
        player.pos = world.suggested_spawn();
        player.precise_pos = player.pos.as_dvec3();
        let mut sim = WorldSimulation::new();
        sim.reset_for_world(scale);
        let mut day_night = DayNightCycle::new(DEFAULT_START_TIME_OF_DAY, default_day_length_seconds(world_type));
        day_night.reset(DEFAULT_START_TIME_OF_DAY);
        Self {
            world,
            player,
            day_night,
            sim,
            input: Input::default(),
            ticks: 0,
            dirty_blocks: HashSet::new(),
            dirty_chunks: HashSet::new(),
            mesh_rings: Vec::new(),
            latest_fine_mesh: None,
            latest_coarse_mesh: None,
            mesh_ring_memory: Vec::new(),
            checkpoint_json: None,
            edit_fanout_json: None,
            travel_json: None,
            save_json: None,
            machine_json: None,
            surface_json: None,
            chunk_memory: None,
            generate: None,
            save: None,
            edit_fanout: None,
            step_time: None,
            shark: None,
            controller: Vec::new(),
            trace: HashTrace::default(),
            frame_steps: 1,
            frame_budget_counts: [0; 3],
        }
    }

    /// One fixed simulation step, in the same order as the windowed game
    /// (`main.rs`: expedition, factory, player, adventure, cellular/rigid, day).
    pub fn tick(&mut self) {
        self.tick_with(Budget::UNBOUNDED);
    }

    /// One fixed step whose cellular/source work is bounded by `budget`.
    fn tick_with(&mut self, budget: Budget) {
        // `--deterministic-step-budget`: the counted per-step quota replaces any wall deadline,
        // identically for single and grouped steps.
        let budget = if fixed::deterministic_step_budget() {
            if !self.world.rules.systems.enabled("fixed_step_sim_quota") {
                self.world.rules.systems.set("fixed_step_sim_quota", true);
            }
            Budget::UNBOUNDED
        } else {
            budget
        };
        if !self.sim.prepare_step() { return; }
        let world = &mut self.world;
        if let Some(region) = self.sim.cpu_region.as_ref() {
            let slot = region.tool_slot;
            crate::simulation::tools::step(&mut self.sim, world, &mut self.player, &mut self.input, slot);
        } else {
            self.player.glide.wind = crate::player::glide::weather_wind(world, &self.day_night, self.player.pos);
            fixed::gameplay(world, &mut self.player, &mut self.input, true, |_, _, _, input| {
                fixed::Actions { cast: input.cast_spell || input.cast_pressed,
                    cycle: input.cycle_spell, melee: false }
            });
        }
        fixed::finish(&mut self.sim, world, &self.player, &mut self.day_night,
            &mut self.dirty_blocks, &mut self.dirty_chunks, budget, true, true);
        let before = self.ticks;
        self.ticks = self.sim.player_tick.0;
        if self.ticks != before && fixed::stage_hash::enabled() && let Ok(mut rows) = STAGE_HASHES.lock()
            && rows.len() < TRACE_CAP
        {
            rows.push((self.ticks, fixed::stage_hash::last()));
        }
        if self.ticks != before {
            let (p, v) = (self.player.pos, self.player.vel);
            crate::gameplay_trace::headless_pose_sample(self.ticks, [p.x, p.y, p.z, v.x, v.y, v.z]);
        }
        let every = u64::from(self.trace.every);
        if every > 0 && self.ticks != before && self.ticks % every == 0 {
            if self.trace.entries.len() >= TRACE_CAP {
                self.trace.truncated = true;
            } else {
                let cold = self.world.ca_view.is_some();
                let hashed = if self.trace.with_sections {
                    self.hash_sections(cold).map(|(hash, parts)| (hash, Some(parts)))
                } else { self.hash_snapshot(cold).map(|hash| (hash, None)) };
                match hashed {
                    Ok((hash, parts)) => {
                        self.trace.entries.push((self.ticks, hash));
                        if let Some(parts) = parts { self.trace.sections.push(parts); }
                    }
                    Err(error) => self.sim.authority_error = Some(error),
                }
            }
        }
    }

    pub fn advance(&mut self, ticks: u32) {
        // `FrameSteps` > 1: one shared budget per group of steps, created lazily like the window's.
        let mut frame_budget: Option<Budget> = None;
        let mut in_frame = 0u8;
        self.advance_grouped(ticks, &mut frame_budget, &mut in_frame);
    }

    /// `advance` with the frame group carried by the caller, so single-step calls (`MeasureStep`)
    /// still share one `live_budget` per `frame_steps` steps.
    /// One `FrameSteps` step's budget from the group's shared one, counting grouped/split/starved.
    /// `--fixed-step-sim-budget`: this step gets an even share of what the group has left
    /// (remaining / steps left), so step 1 cannot spend steps 2..n's time. Shared by the inline
    /// loop and the sim-thread runner so both replay the same quotas.
    pub(super) fn frame_step_budget(&mut self, group: Budget, in_frame: u8) -> Budget {
        let remaining = group.remaining();
        let counts = &mut self.frame_budget_counts;
        counts[0] = counts[0].saturating_add(1);
        if remaining.is_some_and(|left| left.is_zero()) { counts[2] = counts[2].saturating_add(1); }
        match remaining {
            Some(left) if fixed_step_sim_budget() => {
                counts[1] = counts[1].saturating_add(1);
                let steps_left = u32::from(self.frame_steps.saturating_sub(in_frame).max(1));
                group.child(left / steps_left)
            }
            _ => group,
        }
    }

    fn advance_grouped(&mut self, ticks: u32, frame_budget: &mut Option<Budget>, in_frame: &mut u8) {
        let Some(target) = self.ticks.checked_add(u64::from(ticks)) else {
            self.sim.authority_error = Some("headless tick target exhausted".into());
            return;
        };
        let mut waiting_since = std::time::Instant::now();
        while self.ticks < target {
            let before = self.ticks;
            if self.frame_steps > 1 {
                if *in_frame >= self.frame_steps { *frame_budget = None; *in_frame = 0; }
                let group = *frame_budget.get_or_insert_with(|| crate::simulation::residency::frame_budget(&self.world));
                let budget = self.frame_step_budget(group, *in_frame);
                *in_frame += 1;
                self.tick_with(budget);
            } else {
                self.tick();
            }
            if self.sim.authority_error.is_some() { break; }
            if self.ticks != before {
                waiting_since = std::time::Instant::now();
            } else if waiting_since.elapsed() >= std::time::Duration::from_secs(30) {
                self.sim.authority_error = Some("headless authority wait timed out without advancing its tick".into());
                break;
            } else {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
    }

    fn feet(&self) -> IVec3 {
        (self.player.pos / self.world.voxel_scale.meters()).floor().as_ivec3()
    }

    /// FNV-1a over resident chunk blocks, player pose, factory node coordinates
    /// and inventory stacks. Stable across runs of the same scenario.
    pub fn hash(&self) -> u64 {
        self.hash_snapshot(false).unwrap_or(0)
    }

    fn hash_snapshot(&self, include_cold: bool) -> Result<u64, String> {
        let mut h = FNV_OFFSET;
        self.hash_walk(include_cold, &mut |_, bytes| fnv_feed(&mut h, bytes))?;
        Ok(h)
    }

    /// The same total as `hash_snapshot` plus one hash per `TRACE_SECTIONS` entry.
    fn hash_sections(&self, include_cold: bool) -> Result<(u64, [u64; TRACE_SECTION_COUNT]), String> {
        let mut total = FNV_OFFSET;
        let mut parts = [FNV_OFFSET; TRACE_SECTION_COUNT];
        self.hash_walk(include_cold, &mut |section, bytes| {
            fnv_feed(&mut total, bytes);
            if let Some(part) = parts.get_mut(section) { fnv_feed(part, bytes); }
        })?;
        Ok((total, parts))
    }

    /// Feeds every hashed byte in fixed order, tagged with its `TRACE_SECTIONS` index.
    fn hash_walk(&self, include_cold: bool, sink: &mut dyn FnMut(usize, &[u8])) -> Result<(), String> {
        const TERRAIN: usize = 0;
        const WATER: usize = 1;
        const FACTORY: usize = 2;
        const ADVENTURE: usize = 3;
        const PLAYER: usize = 4;
        let feed = sink;
        if let Some(view) = &self.world.ca_view {
            feed(WATER, &view.tick.to_le_bytes());
            feed(WATER, bytemuck::cast_slice(&view.cells[..]));
        }
        let mut coords: Vec<IVec3> = self.world.chunks.keys().copied().collect();
        if include_cold { coords.extend(self.world.regions.view.records.keys().copied()); }
        coords.sort_unstable_by_key(|c| (c.y, c.z, c.x));
        coords.dedup();
        for c in coords {
            feed(TERRAIN, &c.x.to_le_bytes());
            feed(TERRAIN, &c.y.to_le_bytes());
            feed(TERRAIN, &c.z.to_le_bytes());
            let cold = if self.world.chunks.contains_key(&c) { None } else {
                Some(self.world.regions.view.load(c).map_err(|e| format!("cannot hash stored chunk: {e:#}"))?
                    .ok_or("stored chunk disappeared while hashing")?)
            };
            let chunk = self.world.chunks.get(&c).or_else(|| cold.as_ref().map(|data| &data.chunk))
                .ok_or("chunk disappeared while hashing")?;
            // One byte per id below 255 keeps recorded hashes; 255 escapes a two-byte id.
            let mut blocks: Vec<u8> = Vec::with_capacity(chunk.blocks.len());
            for &b in chunk.blocks.iter() {
                match u8::try_from(b as u16) {
                    Ok(byte) if byte < u8::MAX => blocks.push(byte),
                    _ => {
                        blocks.push(u8::MAX);
                        blocks.extend_from_slice(&(b as u16).to_le_bytes());
                    }
                }
            }
            feed(TERRAIN, &blocks);
        }
        // System deterministic_rigid_quota (default off): rigid-body state joins the terrain
        // section so TraceMatches sees sub-voxel rigid divergence; off, the hash is unchanged.
        if self.world.rules.systems.enabled("deterministic_rigid_quota") {
            for body in &self.world.sandbox.bodies {
                feed(TERRAIN, &body.origin.x.to_le_bytes());
                feed(TERRAIN, &body.origin.y.to_le_bytes());
                feed(TERRAIN, &body.origin.z.to_le_bytes());
                let r = body.rotation;
                for v in [body.position.x, body.position.y, body.position.z,
                    body.velocity.x, body.velocity.y, body.velocity.z,
                    r.x, r.y, r.z, r.w, body.angular.x, body.angular.y, body.angular.z] {
                    feed(TERRAIN, &v.to_bits().to_le_bytes());
                }
            }
        }
        let p = &self.player;
        for v in [p.pos.x, p.pos.y, p.pos.z, p.vel.x, p.vel.y, p.vel.z] {
            feed(PLAYER, &v.to_bits().to_le_bytes());
        }
        let mut nodes: Vec<IVec3> = self.world.factory.nodes.keys().copied().collect();
        nodes.sort_unstable_by_key(|c| (c.y, c.z, c.x));
        for c in nodes {
            feed(FACTORY, &c.x.to_le_bytes());
            feed(FACTORY, &c.y.to_le_bytes());
            feed(FACTORY, &c.z.to_le_bytes());
        }
        let inv = &self.world.inventory;
        for stack in inv.hotbar.iter().chain(inv.pack.iter()).chain(inv.equipment.iter()).flatten() {
            let (a, b) = stack.item.encode_u32();
            feed(ADVENTURE, &a.to_le_bytes());
            feed(ADVENTURE, &b.to_le_bytes());
            feed(ADVENTURE, &stack.count.to_le_bytes());
        }
        Ok(())
    }
}

fn block_by_name(name: &str) -> Option<BlockId> {
    ALL_BLOCK_IDS.iter().copied().find(|id| format!("{id:?}") == name)
}

pub struct Outcome {
    pub name: String,
    pub ticks: u64,
    pub hash: u64,
    pub failures: Vec<String>,
    pub ca: Option<String>,
    /// Totals over every `MeshRing` step, report-only wall time and per-chunk mesh times in ms.
    pub mesh: Option<(crate::mesh::MeshMeasure, f64, Vec<f64>)>,
    /// Coarse-to-fine ratio from the latest fine and coarse `MeshRing` steps at the same radius.
    pub mesh_ratio: Option<MeshRatio>,
    pub checkpoint_json: Option<String>,
    pub edit_fanout_json: Option<String>,
    pub travel_json: Option<String>,
    pub save_json: Option<String>,
    pub machine_json: Option<String>,
    /// Latest `SurfaceCapture` result; written only when a scenario measured one.
    pub surface_json: Option<String>,
    /// Counted cellular work; integer totals, independent of machine speed.
    /// Present only when the scenario has a `Work` check, so older snapshots stay byte-identical.
    pub work: Option<crate::simulation::WorkCounters>,
    /// Active `SimBudget` cell cap at the end, echoed into `work` only when set.
    pub budget_cells: Option<u32>,
    /// `(tick, hash)` from a `HashTrace` step; written only when non-empty, so older snapshots stay byte-identical.
    pub trace: Vec<(u64, u64)>,
    /// The trace hit its entry cap and later samples were dropped.
    pub trace_truncated: bool,
    /// Latest `ChunkMemory` result; written only when a scenario measured one.
    pub memory: Option<ChunkMemory>,
    /// Latest `MeasureGenerate` result; written only when a scenario measured one.
    pub generate: Option<GenerateMeasure>,
    /// Latest `MeasureStep` result; written only when a scenario measured one.
    pub step_time: Option<StepTime>,
    /// Per-section hashes parallel to `trace`; empty unless `HashTrace { sections: true }`.
    pub trace_sections: Vec<[u64; TRACE_SECTION_COUNT]>,
    /// Latest `SharkTrial` result; written only when a scenario ran one.
    pub shark: Option<String>,
    /// `ControllerProgram` results; written only when a scenario ran one.
    pub controller: Vec<String>,
    /// Latest fine and coarse `MeshRing` snapshots; printed only under `--report-mesh-memory`.
    pub mesh_rings_latest: (Option<MeshRingSnap>, Option<MeshRingSnap>),
    /// (edited chunks held, dirty regions awaiting write, regions pending read); same flag.
    pub backlog: (usize, usize, usize),
    /// Per-`MeshRing` build deltas (before/after each pass); same flag.
    pub mesh_ring_memory: Vec<String>,
    /// Simulation residency source cache at run end: (reserved bytes, chunks in flight).
    pub residency: (usize, usize),
}

/// `--report-chunk-memory` on the command line adds a read-only `chunk_report`
/// section (CPU/GPU bytes per chunk, remesh queue depth, remesh ms); off by default. Read once.
fn report_chunk_memory() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().any(|arg| arg == "--report-chunk-memory"))
}

impl Outcome {
    /// Aggregates the latest `ChunkMemory` and `MeshRing` measurements with the render queue depth.
    /// Fields a scenario did not measure are `null`.
    fn chunk_report_json(&self) -> String {
        let num = |v: Option<u64>| v.map_or("null".to_string(), |n| n.to_string());
        let ms = |v: Option<f64>| v.map_or("null".to_string(), |n| format!("{n:.3}"));
        let cpu_chunks = self.memory.as_ref().map(|m| m.chunks);
        let cpu = self.memory.as_ref().map(|m| m.bytes_per_chunk());
        let gpu_chunks = self.mesh.as_ref().map(|(m, _, _)| m.chunks);
        let gpu = self.mesh.as_ref().map(|(m, _, _)| (m.vertex_bytes + m.index_bytes).checked_div(m.chunks).unwrap_or(0));
        let mean = self.mesh.as_ref().map(|(_, _, c)| if c.is_empty() { 0.0 } else { c.iter().sum::<f64>() / c.len() as f64 });
        let p95 = self.mesh.as_ref().map(|(_, _, c)| mesh_ms_stats(c).1);
        let stream = crate::render::streaming_snapshot();
        // Process-wide mesh build counters (pow2-bucketed us), present even without a `MeshRing` step.
        let (built, pooled, built_live, built_slack) = crate::mesh::built_mesh_memory();
        let (build_p50, build_p95, copy_p50, copy_p95) = crate::mesh::built_mesh_quantiles();
        let (built_micros, copy_micros) = crate::mesh::built_mesh_micros();
        // Means over every build since start (or the last counter reset); 0 when nothing was built.
        let build_mean = built_micros.checked_div(built).unwrap_or(0);
        let live_per_build = built_live.checked_div(built).unwrap_or(0);
        let slack_per_build = built_slack.checked_div(built).unwrap_or(0);
        // Scratch-copy share of build time (zero with the scratch pool off); mean over pooled builds.
        let copy_mean = copy_micros.checked_div(pooled).unwrap_or(0);
        // Near (exact planner, LOD 0) vs coarsened (LOD 1) footprints from the latest `MeshRing` steps.
        let footprint = |r: Option<MeshRingSnap>| r.map_or("null".to_string(), |r| r.footprint_json());
        let (near, coarse) = (footprint(self.mesh_rings_latest.0), footprint(self.mesh_rings_latest.1));
        // Coarse per-chunk bytes over near per-chunk bytes (thousandths), and the view the bytes were taken at.
        let per_chunk = |r: Option<MeshRingSnap>| r.and_then(|r| r.bytes.checked_div(r.chunks)).filter(|n| *n > 0);
        let ratio = per_chunk(self.mesh_rings_latest.0).zip(per_chunk(self.mesh_rings_latest.1)).map(|(n, c)| c.saturating_mul(1000) / n);
        let vs = crate::render::render_distance_settings();
        // CPU block bytes plus near-ring mesh bytes over resident chunks (null without a `ChunkMemory` step).
        let gpu_total = self.mesh.as_ref().map_or(0, |(m, _, _)| m.vertex_bytes + m.index_bytes);
        let per_resident = self.memory.as_ref().and_then(|m| m.bytes.saturating_add(gpu_total).checked_div(m.chunks));
        // Prior `ChunkMemory` step in this run, for before/after pairing (null on a single step).
        let previous = self.memory.as_ref().and_then(|m| m.previous.map(|p| (m, p))).map_or("null".to_string(), |(m, (bytes, chunks, view, lod))| {
            let now = m.taken_at.unwrap_or((view, lod));
            // Edited-chunk count and p95/max spread paired too (null when the prior step lacked them).
            let spread = m.previous_spread.map_or("\"edited_chunks\":null".to_string(), |(edited, p95, max)| {
                format!("\"edited_chunks\":{edited},\"delta_edited_chunks\":{},\"cpu_p95_bytes\":{p95},\"delta_cpu_p95_bytes\":{},\"cpu_max_bytes\":{max},\"delta_cpu_max_bytes\":{}",
                    m.edited_chunks as i64 - edited as i64, m.p95 as i64 - p95 as i64, m.max as i64 - max as i64)
            });
            format!("{{\"bytes_per_chunk_cpu\":{bytes},\"resident_chunks\":{chunks},\"view_distance_chunks\":{view},\"lod_start_chunks\":{lod},\"delta_bytes_per_chunk_cpu\":{},\"delta_resident_chunks\":{},{spread},\"settings_changed\":{}}}",
                m.bytes_per_chunk() as i64 - bytes as i64, m.chunks as i64 - chunks as i64, now != (view, lod))
        });
        format!("{{\"previous\":{previous},\"resident_chunks\":{},\"bytes_per_chunk_cpu\":{},\"meshed_chunks\":{},\"bytes_per_chunk_gpu\":{},\"remesh_queue_depth\":{},\"remesh_mean_ms\":{},\"remesh_p95_ms\":{},\"residency_source_bytes\":{},\"residency_inflight_chunks\":{},\"residency_limit_bytes\":{},\"remesh_queue_peak\":{},\"upload_pending\":{},\"meshes_built\":{},\"build_p50_us\":{},\"build_p95_us\":{},\"build_mean_us\":{},\"mesh_live_bytes_per_build\":{},\"mesh_slack_bytes_per_build\":{},\"meshes_pooled\":{},\"copy_mean_us\":{},\"copy_p50_us\":{},\"copy_p95_us\":{},\"edited_chunks\":{},\"cpu_bytes_total\":{},\"cpu_p50_bytes\":{},\"cpu_p95_bytes\":{},\"cpu_max_bytes\":{},\"near_mesh\":{},\"coarse_mesh\":{},\"view_distance_chunks\":{},\"lod_start_chunks\":{},\"coarse_to_near_milli\":{},\"bytes_per_resident_chunk\":{},\"at_view_64\":{}}}",
            num(cpu_chunks), num(cpu), num(gpu_chunks), num(gpu), stream.backlog, ms(mean), ms(p95),
            self.residency.0, self.residency.1, crate::simulation::residency::byte_limit(),
            stream.peak_backlog, crate::render::upload_frames().pending, built, build_p50, build_p95,
            build_mean, live_per_build, slack_per_build, pooled, copy_mean, copy_p50, copy_p95,
            num(self.memory.as_ref().map(|m| m.edited_chunks)), num(self.memory.as_ref().map(|m| m.bytes)),
            num(self.memory.as_ref().map(|m| m.p50)), num(self.memory.as_ref().map(|m| m.p95)), num(self.memory.as_ref().map(|m| m.max)),
            near, coarse, vs.view_distance_chunks, vs.lod_start_chunks, num(ratio), num(per_resident),
            vs.view_distance_chunks == 64)
    }
}

/// `--report-mesh-memory` on the command line adds a read-only `mesh_memory`
/// section to the headless reply; off by default. Read once per process.
fn report_mesh_memory() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().any(|arg| arg == "--report-mesh-memory"))
}

/// Terrain generation timing over one chunk cube; wall times are report-only.
#[derive(Debug, Clone)]
pub struct GenerateMeasure {
    pub radius: u8,
    pub chunks: u64,
    pub skipped: u64,
    pub bytes: u64,
    pub ms_total: f64,
    pub p50_ms: f64,
    pub p95_ms: f64,
    /// Slowest single chunk; report-only.
    pub max_ms: f64,
    /// FNV-1a over every generated block id in sorted coordinate order; deterministic per seed,
    /// so a worldgen speed-up can prove identical output.
    pub content_hash: u64,
    /// Worker threads (0 = serial path); report-only.
    pub workers: u8,
    /// Best-pass wall time of the worker run; 0 on the serial path. Report-only.
    pub wall_ms: f64,
    /// One-worker rate this scenario measured at the same radius (chunks per second); report-only.
    pub base_rate: f64,
    /// Earlier worker steps at this radius as (workers, chunks_per_s, scaling_milli), in step
    /// order and including this one, so the summary keeps the whole 1/2/4 sweep. Report-only.
    pub sweep: Vec<(u8, f64, i64)>,
}

impl GenerateMeasure {
    /// Scaling against the one-worker rate in thousandths; 0 without a one-worker base.
    fn scaling_milli(&self) -> i64 {
        if self.workers > 0 && self.base_rate > 0.0 { (self.rate() * 1000.0 / (f64::from(self.workers) * self.base_rate)).round() as i64 } else { 0 }
    }

    /// Chunks per second: wall clock for worker runs, summed chunk time on the serial path.
    fn rate(&self) -> f64 {
        let ms = if self.workers > 0 { self.wall_ms } else { self.ms_total };
        if ms > 0.0 { self.chunks as f64 * 1000.0 / ms } else { 0.0 }
    }

    fn from_samples(radius: u8, mut samples: Vec<f64>, skipped: u64, bytes: u64, content_hash: u64) -> Self {
        samples.sort_by(f64::total_cmp);
        let max_ms = samples.last().copied().unwrap_or(0.0);
        let pick = |q: f64| {
            if samples.is_empty() { return 0.0; }
            let i = ((samples.len() - 1) as f64 * q).round() as usize;
            samples.get(i.min(samples.len() - 1)).copied().unwrap_or(0.0)
        };
        Self { radius, chunks: samples.len() as u64, skipped, bytes, ms_total: samples.iter().sum(), p50_ms: pick(0.5), p95_ms: pick(0.95), max_ms, content_hash, workers: 0, wall_ms: 0.0, base_rate: 0.0, sweep: Vec::new() }
    }

    fn json(&self) -> String {
        let per_s = self.rate();
        let workers = if self.workers > 0 {
            let scaling = self.scaling_milli();
            let sweep: Vec<String> = self.sweep.iter().map(|(w, r, sc)| format!("{{\"workers\":{w},\"chunks_per_s\":{r:.1},\"scaling_milli\":{sc}}}")).collect();
            // Logical cores of the measuring machine, so a sweep shows whether it met the 4-core condition.
            let cores = std::thread::available_parallelism().map_or(0, std::num::NonZeroUsize::get);
            format!(",\"workers\":{},\"wall_ms\":{:.3},\"scaling_milli\":{scaling},\"cores\":{cores},\"sweep\":[{}]", self.workers, self.wall_ms, sweep.join(","))
        } else { String::new() };
        format!(",\"generate\":{{\"radius_chunks\":{},\"chunks\":{},\"skipped\":{},\"bytes\":{},\"ms_total\":{:.3},\"p50_ms\":{:.3},\"p95_ms\":{:.3},\"chunks_per_s\":{per_s:.1},\"max_ms\":{:.3},\"content_hash\":\"{:016x}\"{workers}}}",
            self.radius, self.chunks, self.skipped, self.bytes, self.ms_total, self.p50_ms, self.p95_ms, self.max_ms, self.content_hash)
    }
}

/// One worker-sweep pass: per-chunk samples in chunk order and the serial-order digest.
#[derive(Default)]
struct GeneratePass { samples: Vec<f64>, skipped: u64, bytes: u64, content_hash: u64 }

/// Chunks a worker may run ahead of the in-order digest fold; bounds buffered terrain.
const GENERATE_FOLD_WINDOW: usize = 64;

/// Generates the `r` chunk cube on `workers` scoped threads pulling indices from one counter.
/// The calling thread folds results in x,y,z order so the digest equals the serial loop's.
/// Returns (wall ms, pass).
fn generate_with_workers(cfg: &crate::world::WorldSampleConfig, centre: IVec3, r: i32, workers: u8, never: &std::sync::atomic::AtomicBool) -> (f64, GeneratePass) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let coords: Vec<IVec3> = (-r..=r).flat_map(|x| (-r..=r).flat_map(move |y| (-r..=r).map(move |z| IVec3::new(x, y, z)))).collect();
    let next = AtomicUsize::new(0);
    let folded = AtomicUsize::new(0);
    let mut pass = GeneratePass { content_hash: 0xcbf2_9ce4_8422_2325, ..Default::default() };
    let started = std::time::Instant::now();
    std::thread::scope(|scope| {
        let (tx, rx) = std::sync::mpsc::channel::<(usize, f64, Option<(u64, Vec<u16>)>)>();
        for _ in 0..workers.max(1) {
            let tx = tx.clone();
            let (next, folded, coords) = (&next, &folded, &coords);
            scope.spawn(move || loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(&c) = coords.get(i) else { break };
                while i >= folded.load(Ordering::Acquire) + GENERATE_FOLD_WINDOW { std::thread::yield_now(); }
                let t0 = std::time::Instant::now();
                let terrain = engine_worldgen::generate_padded(cfg, centre + c, never);
                let ms = t0.elapsed().as_secs_f64() * 1000.0;
                let out = terrain.map(|t| (std::mem::size_of_val(t.blocks.as_slice()) as u64, t.blocks.iter().map(|b| *b as u16).collect()));
                if tx.send((i, ms, out)).is_err() { break; }
            });
        }
        drop(tx);
        let mut pending = std::collections::BTreeMap::new();
        let mut want = 0usize;
        for (i, ms, out) in rx.iter() {
            pending.insert(i, (ms, out));
            while let Some((ms, out)) = pending.remove(&want) {
                match out {
                    Some((bytes, ids)) => {
                        pass.samples.push(ms);
                        pass.bytes += bytes;
                        for id in ids {
                            for byte in id.to_le_bytes() {
                                pass.content_hash = (pass.content_hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
                            }
                        }
                    }
                    None => pass.skipped += 1,
                }
                want += 1;
                folded.store(want, Ordering::Release);
            }
        }
    });
    (started.elapsed().as_secs_f64() * 1000.0, pass)
}

/// Resident voxel data heap bytes over one ring of chunks.
#[derive(Clone, Copy, Debug, Default)]
pub struct ChunkMemory {
    pub chunks: u64,
    pub bytes: u64,
    pub edited_chunks: u64,
    pub max_chunk_bytes: u64,
    /// Per-chunk byte distribution over the same ring.
    pub p50: u64,
    pub p95: u64,
    pub max: u64,
    /// Chunks whose cells are all one block.
    pub single_block_chunks: u64,
    /// The prior `ChunkMemory` step in this run: (bytes per chunk, chunks, view, lod start);
    /// read-only before/after pairing, `None` on the first step.
    pub previous: Option<(u64, u64, i64, i64)>,
    /// The prior step's (edited chunks, p95 bytes, max bytes); read-only pairing, `None` on the first step.
    pub previous_spread: Option<(u64, u64, u64)>,
    /// (view distance, LOD start) chunks this step was taken at.
    pub taken_at: Option<(i64, i64)>,
}

impl ChunkMemory {
    pub fn bytes_per_chunk(&self) -> u64 {
        self.bytes.checked_div(self.chunks).unwrap_or(0)
    }

    /// Fills the spread fields from `(bytes, single_block)` per chunk.
    fn with_spread(mut self, stats: &[(u64, bool)]) -> Self {
        let mut sizes: Vec<u64> = stats.iter().map(|s| s.0).collect();
        sizes.sort_unstable();
        let at = |q: usize| sizes.get((sizes.len().saturating_sub(1) * q).div_ceil(100)).copied().unwrap_or(0);
        self.p50 = at(50);
        self.p95 = at(95);
        self.max = sizes.last().copied().unwrap_or(0);
        self.single_block_chunks = stats.iter().filter(|s| s.1).count() as u64;
        self
    }

    fn json(&self) -> String {
        format!(",\"memory\":{{\"chunks\":{},\"bytes\":{},\"bytes_per_chunk\":{},\"edited_chunks\":{},\"max_chunk_bytes\":{},\"p50\":{},\"p95\":{},\"max\":{},\"single_block_chunks\":{}}}",
            self.chunks, self.bytes, self.bytes_per_chunk(), self.edited_chunks, self.max_chunk_bytes,
            self.p50, self.p95, self.max, self.single_block_chunks)
    }
}

/// `,"trace":[[tick,"hash"],..]` plus `,"trace_truncated":true`; empty when no trace was recorded.
/// With section hashes parallel to `trace`, also `,"trace_sections":[["h",..5],..]`.
fn trace_json(trace: &[(u64, u64)], truncated: bool, sections: &[[u64; TRACE_SECTION_COUNT]]) -> String {
    if trace.is_empty() && !truncated { return String::new(); }
    let entries = trace.iter().map(|(t, h)| format!("[{t},\"{h:016x}\"]")).collect::<Vec<_>>().join(",");
    let flag = if truncated { ",\"trace_truncated\":true" } else { "" };
    let parts = if sections.is_empty() || sections.len() != trace.len() { String::new() } else {
        let rows = sections.iter().map(|row| format!("[{}]",
            row.iter().map(|h| format!("\"{h:016x}\"")).collect::<Vec<_>>().join(","))).collect::<Vec<_>>().join(",");
        format!(",\"trace_sections\":[{rows}]")
    };
    format!(",\"trace\":[{entries}]{flag}{parts}")
}

/// Names of the sections that differ at the first divergent entry; empty when either
/// side has no section hashes (older trace files) or the entry is missing on one side.
fn divergent_sections(mine: &[(u64, u64)], mine_parts: &[[u64; TRACE_SECTION_COUNT]],
    theirs: &[(u64, u64)], theirs_parts: &[[u64; TRACE_SECTION_COUNT]]) -> Vec<&'static str> {
    if mine_parts.len() != mine.len() || theirs_parts.len() != theirs.len() { return Vec::new(); }
    let Some(i) = mine.iter().zip(theirs).position(|(a, b)| a != b) else { return Vec::new() };
    let (Some(a), Some(b)) = (mine_parts.get(i), theirs_parts.get(i)) else { return Vec::new() };
    TRACE_SECTIONS.iter().zip(a.iter().zip(b)).filter(|(_, (x, y))| x != y).map(|(name, _)| *name).collect()
}

/// Per-section first diverging tick (in `TRACE_SECTIONS` order), comparing entries with the
/// same tick only; `None` for a section that never differs or when section hashes are missing.
fn section_first_diverging_ticks(mine: &[(u64, u64)], mine_parts: &[[u64; TRACE_SECTION_COUNT]],
    theirs: &[(u64, u64)], theirs_parts: &[[u64; TRACE_SECTION_COUNT]]) -> [Option<u64>; TRACE_SECTION_COUNT] {
    let mut out = [None; TRACE_SECTION_COUNT];
    if mine_parts.len() != mine.len() || theirs_parts.len() != theirs.len() { return out; }
    for (((ta, _), a), ((tb, _), b)) in mine.iter().zip(mine_parts).zip(theirs.iter().zip(theirs_parts)) {
        if ta != tb { break; }
        for (slot, (x, y)) in out.iter_mut().zip(a.iter().zip(b)) {
            if slot.is_none() && x != y { *slot = Some(*ta); }
        }
    }
    out
}

/// Reads `trace` from an earlier summary JSON and compares the entries up to `tick`.
/// `Ok((None, _))` when they agree; `Ok((Some(tick), names))` is the first divergent tick
/// plus the differing sections (empty unless both sides carry section hashes).
fn first_divergent_tick(path: &str, ours: &[(u64, u64)], our_parts: &[[u64; TRACE_SECTION_COUNT]], tick: u64)
    -> Result<(Option<u64>, Vec<&'static str>, Option<(u64, u64)>), String> {
    let (theirs, their_parts) = if path.ends_with(".ron") {
        // A scenario reference: run it in memory instead of reading a saved summary,
        // always on the inline driver so `VOXEL_SIM_THREAD=1` compares against one thread.
        // `--trace-subsystem-hash`: the nested run clears the shared stage rows, so keep
        // ours aside, compare with the reference's rows up to `tick`, then put ours back.
        let mine_stages = take_stage_hashes();
        let reference = threaded::inline(|| load(path).and_then(|sc| run_scenario(&sc)));
        let theirs_stages: Vec<_> = take_stage_hashes().into_iter().filter(|(t, _)| *t <= tick).collect();
        if fixed::stage_hash::enabled() {
            record_stage_diverge(&mine_stages, &theirs_stages);
        }
        if let Ok(mut g) = STAGE_HASHES.lock() { *g = mine_stages; }
        let reference = reference?;
        (reference.trace, reference.trace_sections)
    } else {
        let (_, t, p) = read_trace(path)?;
        (t, p)
    };
    // Keep section rows paired with their entries; a length mismatch drops sections (tick-only diff).
    let keep = |entries: &[(u64, u64)], parts: &[[u64; TRACE_SECTION_COUNT]]| {
        let paired = parts.len() == entries.len();
        let mut e = Vec::new();
        let mut p = Vec::new();
        for (i, entry) in entries.iter().enumerate().filter(|(_, (t, _))| *t <= tick) {
            e.push(*entry);
            if let Some(row) = parts.get(i).filter(|_| paired) { p.push(*row); }
        }
        (e, p)
    };
    let (mine, mine_parts) = keep(ours, our_parts);
    let (theirs, theirs_parts) = keep(&theirs, &their_parts);
    let pair = first_diverge_pair(&mine, &mine_parts, &theirs, &theirs_parts);
    let first = trace_divergence(&mine, &theirs);
    if fixed::stage_hash::report_trace_divergence() {
        report_section_deltas(path, first, &mine, &mine_parts, &theirs, &theirs_parts);
    }
    Ok((first, divergent_sections(&mine, &mine_parts, &theirs, &theirs_parts), pair))
}

/// `--report-trace-divergence`: prints one line with the first diverging tick, each
/// section's first diverging tick, and each section's hash delta (`ours ^ reference`) at
/// the first diverging tick. Report only; never adds a failure.
fn report_section_deltas(path: &str, first: Option<u64>, mine: &[(u64, u64)], mine_parts: &[[u64; TRACE_SECTION_COUNT]],
    theirs: &[(u64, u64)], theirs_parts: &[[u64; TRACE_SECTION_COUNT]]) {
    let per = section_first_diverging_ticks(mine, mine_parts, theirs, theirs_parts);
    let row = |entries: &[(u64, u64)], parts: &[[u64; TRACE_SECTION_COUNT]], tick: u64| {
        if parts.len() != entries.len() { return None; }
        entries.iter().position(|(t, _)| *t == tick).and_then(|i| parts.get(i).copied())
    };
    let pair = first.and_then(|t| Some((row(mine, mine_parts, t)?, row(theirs, theirs_parts, t)?)));
    let section = first.map_or("none", |_| divergent_sections(mine, mine_parts, theirs, theirs_parts).first().copied().unwrap_or("all"));
    let ticks = TRACE_SECTIONS.iter().zip(per.iter())
        .map(|(n, t)| format!("{n}:{}", t.map_or_else(|| "none".to_owned(), |t| t.to_string())))
        .collect::<Vec<_>>().join(",");
    let deltas = pair.map_or_else(|| "none".to_owned(), |(a, b)| TRACE_SECTIONS.iter().zip(a.iter().zip(b.iter()))
        .map(|(n, (x, y))| format!("{n}:{:016x}", x ^ y)).collect::<Vec<_>>().join(","));
    let diverged = per.iter().filter(|t| t.is_some()).count();
    let (diverging_entries, section_counts) = diverging_entry_counts(mine, mine_parts, theirs, theirs_parts);
    let counts = TRACE_SECTIONS.iter().zip(section_counts.iter())
        .map(|(n, c)| format!("{n}:{c}")).collect::<Vec<_>>().join(",");
    let shown = first.map_or_else(|| "none".to_owned(), |t| t.to_string());
    let (last, reconverged) = last_diverging_and_reconverged(mine, theirs);
    let last_shown = last.map_or_else(|| "none".to_owned(), |t| t.to_string());
    let (matched_prefix, last_per) = matched_prefix_and_section_last(mine, mine_parts, theirs, theirs_parts);
    let last_ticks = TRACE_SECTIONS.iter().zip(last_per.iter())
        .map(|(n, t)| format!("{n}:{}", t.map_or_else(|| "none".to_owned(), |t| t.to_string())))
        .collect::<Vec<_>>().join(",");
    let (first_index, tick_aligned) = first_index_and_tick_aligned(mine, theirs);
    let index_shown = first_index.map_or_else(|| "none".to_owned(), |i| i.to_string());
    let (order, longest_run) = section_order_and_longest_run(&per, mine, theirs);
    let order_shown = if order.is_empty() { "none".to_owned() } else { order.join(",") };
    // Sections whose hash differs at the first diverging tick itself (nonzero delta), and the
    // tick-matched entries before / after that tick, so a run sees how much of the trace agreed.
    let at_first: Vec<&'static str> = pair.map_or_else(Vec::new, |(a, b)| TRACE_SECTIONS.iter().zip(a.iter().zip(b.iter()))
        .filter(|(_, (x, y))| x != y).map(|(n, _)| *n).collect());
    let at_first_shown = if at_first.is_empty() { "none".to_owned() } else { at_first.join(",") };
    let aligned = mine.iter().zip(theirs).take_while(|(a, b)| a.0 == b.0);
    let (entries_before, entries_after) = first.map_or((tick_aligned, 0), |t| {
        aligned.fold((0usize, 0usize), |(lo, hi), (a, _)| if a.0 < t { (lo + 1, hi) } else { (lo, hi + 1) })
    });
    eprintln!("[trace-divergence] reference={path} section_divergence_order={order_shown} longest_diverging_run={longest_run} sections_at_first_tick={at_first_shown} entries_before_first={entries_before} entries_from_first={entries_after}");
    eprintln!("[trace-divergence] reference={path} entries={} reference_entries={} first_diverging_tick={shown} last_diverging_tick={last_shown} reconverged_entries={reconverged} section={section} diverged_sections={diverged} diverging_entries={diverging_entries} section_diverging_entries={counts} section_first_ticks={ticks} section_deltas={deltas} matched_prefix_entries={matched_prefix} section_last_ticks={last_ticks} first_diverging_entry_index={index_shown} tick_aligned_entries={tick_aligned}",
        mine.len(), theirs.len());
    // Same facts for the `sim_thread_probe` op, so a run can read the comparison without parsing stderr.
    let report = serde_json::json!({
        "reference": path,
        "entries": mine.len(),
        "reference_entries": theirs.len(),
        "first_diverging_tick": first,
        "last_diverging_tick": last,
        "reconverged_entries": reconverged,
        "section": section,
        "diverged_sections": diverged,
        "diverging_entries": diverging_entries,
        "section_diverging_entries": TRACE_SECTIONS.iter().zip(section_counts.iter())
            .map(|(n, c)| ((*n).to_owned(), serde_json::json!(c))).collect::<serde_json::Map<_, _>>(),
        "section_first_ticks": TRACE_SECTIONS.iter().zip(per.iter())
            .map(|(n, t)| ((*n).to_owned(), serde_json::json!(t))).collect::<serde_json::Map<_, _>>(),
        "section_deltas": pair.map(|(a, b)| TRACE_SECTIONS.iter().zip(a.iter().zip(b.iter()))
            .map(|(n, (x, y))| ((*n).to_owned(), serde_json::json!(format!("{:016x}", x ^ y)))).collect::<serde_json::Map<_, _>>()),
        "matched_prefix_entries": matched_prefix,
        "section_last_ticks": TRACE_SECTIONS.iter().zip(last_per.iter())
            .map(|(n, t)| ((*n).to_owned(), serde_json::json!(t))).collect::<serde_json::Map<_, _>>(),
        "first_diverging_entry_index": first_index,
        "tick_aligned_entries": tick_aligned,
        "section_divergence_order": order,
        "longest_diverging_run": longest_run,
        "sections_at_first_tick": at_first,
        "entries_before_first": entries_before,
        "entries_from_first": entries_after,
    });
    if let Ok(mut g) = LAST_TRACE_REPORT.lock() { *g = Some(report); }
}

/// Sections that diverged, ordered by first diverging tick (ties keep `TRACE_SECTIONS` order),
/// and the longest run of consecutive tick-matched entries whose whole hash differs.
fn section_order_and_longest_run(per: &[Option<u64>; TRACE_SECTION_COUNT], mine: &[(u64, u64)], theirs: &[(u64, u64)]) -> (Vec<&'static str>, usize) {
    let mut hit: Vec<(u64, usize)> = per.iter().enumerate().filter_map(|(i, t)| t.map(|t| (t, i))).collect();
    hit.sort();
    let order = hit.iter().filter_map(|(_, i)| TRACE_SECTIONS.get(*i).copied()).collect();
    let (mut run, mut best) = (0usize, 0usize);
    for (a, b) in mine.iter().zip(theirs).take_while(|(a, b)| a.0 == b.0) {
        run = if a.1 != b.1 { run + 1 } else { 0 };
        best = best.max(run);
    }
    (order, best)
}

/// Position of the first entry that differs (tick or hash, or present on one side only), and
/// how many leading entries share the same tick on both sides (hashes may still differ).
fn first_index_and_tick_aligned(mine: &[(u64, u64)], theirs: &[(u64, u64)]) -> (Option<usize>, usize) {
    let n = mine.len().max(theirs.len());
    let first = (0..n).find(|&i| mine.get(i) != theirs.get(i));
    let aligned = mine.iter().zip(theirs).take_while(|(a, b)| a.0 == b.0).count();
    (first, aligned)
}

/// How many tick-matched entries differ in their whole hash, and per section how many
/// entries differ (all zero when either side lacks paired section rows). Rows pair by
/// position up to the first tick mismatch, as `section_first_diverging_ticks` does.
fn diverging_entry_counts(mine: &[(u64, u64)], mine_parts: &[[u64; TRACE_SECTION_COUNT]],
    theirs: &[(u64, u64)], theirs_parts: &[[u64; TRACE_SECTION_COUNT]]) -> (usize, [usize; TRACE_SECTION_COUNT]) {
    let entries = mine.iter().zip(theirs).take_while(|(a, b)| a.0 == b.0).filter(|(a, b)| a.1 != b.1).count();
    let mut per = [0usize; TRACE_SECTION_COUNT];
    if mine_parts.len() == mine.len() && theirs_parts.len() == theirs.len() {
        for (((ta, _), a), ((tb, _), b)) in mine.iter().zip(mine_parts).zip(theirs.iter().zip(theirs_parts)) {
            if ta != tb { break; }
            for (slot, (x, y)) in per.iter_mut().zip(a.iter().zip(b)) {
                if x != y { *slot += 1; }
            }
        }
    }
    (entries, per)
}

/// Last tick-matched entry whose whole hash differs, and how many tick-matched entries after
/// the first divergence hash equal again (non-zero means the runs drifted and reconverged).
fn last_diverging_and_reconverged(mine: &[(u64, u64)], theirs: &[(u64, u64)]) -> (Option<u64>, usize) {
    let paired: Vec<_> = mine.iter().zip(theirs).take_while(|(a, b)| a.0 == b.0).collect();
    let last = paired.iter().rev().find(|(a, b)| a.1 != b.1).map(|(a, _)| a.0);
    let reconverged = paired.iter().skip_while(|(a, b)| a.1 == b.1).filter(|(a, b)| a.1 == b.1).count();
    (last, reconverged)
}

/// Entries that agree (same tick and hash) before the first mismatch, and per section the
/// last tick-matched entry whose section hash differs (all None without paired section rows).
fn matched_prefix_and_section_last(mine: &[(u64, u64)], mine_parts: &[[u64; TRACE_SECTION_COUNT]],
    theirs: &[(u64, u64)], theirs_parts: &[[u64; TRACE_SECTION_COUNT]]) -> (usize, [Option<u64>; TRACE_SECTION_COUNT]) {
    let prefix = mine.iter().zip(theirs).take_while(|(a, b)| a == b).count();
    let mut last = [None; TRACE_SECTION_COUNT];
    if mine_parts.len() == mine.len() && theirs_parts.len() == theirs.len() {
        for (((ta, _), a), ((tb, _), b)) in mine.iter().zip(mine_parts).zip(theirs.iter().zip(theirs_parts)) {
            if ta != tb { break; }
            for (slot, (x, y)) in last.iter_mut().zip(a.iter().zip(b)) {
                if x != y { *slot = Some(*ta); }
            }
        }
    }
    (prefix, last)
}

/// Last `--report-trace-divergence` comparison as JSON (None until one ran with the flag on).
static LAST_TRACE_REPORT: std::sync::Mutex<Option<serde_json::Value>> = std::sync::Mutex::new(None);

/// Hashes at the first divergent entry: the first differing section's pair when both
/// sides carry sections, else the whole-entry hashes (0 for a missing entry).
fn first_diverge_pair(mine: &[(u64, u64)], mine_parts: &[[u64; TRACE_SECTION_COUNT]],
    theirs: &[(u64, u64)], theirs_parts: &[[u64; TRACE_SECTION_COUNT]]) -> Option<(u64, u64)> {
    let n = mine.len().max(theirs.len());
    let i = (0..n).find(|&i| mine.get(i) != theirs.get(i))?;
    if mine_parts.len() == mine.len() && theirs_parts.len() == theirs.len() {
        if let (Some(a), Some(b)) = (mine_parts.get(i), theirs_parts.get(i)) {
            if let Some((x, y)) = a.iter().zip(b).find(|(x, y)| x != y) { return Some((*x, *y)); }
        }
    }
    Some((mine.get(i).map_or(0, |e| e.1), theirs.get(i).map_or(0, |e| e.1)))
}

/// Last `TraceMatches` first divergent tick, `u64::MAX` when none was found (or no check
/// ran); read by the `[sim-thread]` report line.
pub(crate) static LAST_FIRST_DIVERGE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);
/// First differing section of that check ("none" / "all" when no section hashes).
pub(crate) static LAST_FIRST_DIVERGE_SECTION: std::sync::Mutex<&'static str> = std::sync::Mutex::new("none");
/// Set when a `TraceMatches` check compared a trace in this run; gates the summary fields.
pub(crate) static LAST_TRACE_COMPARED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Per-section first diverging ticks of the last `TraceDiverge` comparison (None until one ran).
static LAST_SECTION_FIRST_TICKS: std::sync::Mutex<Option<[Option<u64>; TRACE_SECTION_COUNT]>> = std::sync::Mutex::new(None);
/// `(cells melted, first melt tick, last melt tick)` per `MeasureMelt` of the current run;
/// cleared when a run starts, read by `Expect(MeltMatches)`. Bounded by the step count.
static MELT_RESULTS: std::sync::Mutex<Vec<(u32, Option<u32>, Option<u32>)>> = std::sync::Mutex::new(Vec::new());
/// Thermal cell quota in force at the last `MeasureMelt` (the run restores the live quota on exit).
static MELT_QUOTA: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Runs the reference scenario in memory and compares its `MeasureMelt` results with
/// ours; `None` when they agree. The nested run clears the shared list, so ours is restored.
fn melt_mismatch(path: &str) -> Option<String> {
    let mine = MELT_RESULTS.lock().map(|mut g| std::mem::take(&mut *g)).unwrap_or_default();
    let reference = threaded::inline(|| load(path).and_then(|sc| run_scenario(&sc)));
    let theirs = MELT_RESULTS.lock().map(|mut g| std::mem::take(&mut *g)).unwrap_or_default();
    if let Ok(mut g) = MELT_RESULTS.lock() { *g = mine.clone(); }
    if let Err(error) = reference { return Some(format!("melt reference {path}: {error}")); }
    let show = |v: Option<u32>| v.map_or("none".to_string(), |t| t.to_string());
    let n = mine.len().max(theirs.len());
    let result = (0..n).find(|&i| mine.get(i) != theirs.get(i)).map(|i| {
        let fmt = |r: Option<&(u32, Option<u32>, Option<u32>)>| r.map_or("missing".to_string(),
            |(m, f, l)| format!("melted={m} first={} last={}", show(*f), show(*l)));
        format!("melt {i} differs: this run {} vs reference {}", fmt(mine.get(i)), fmt(theirs.get(i)))
    });
    eprintln!("[ice-melt] melt_matches={} compared={n} reference={path}", result.is_none());
    result
}

/// `--trace-subsystem-hash`: `(tick, per-stage digests)` of the current run, capped at
/// `TRACE_CAP`; cleared when a run starts.
static STAGE_HASHES: std::sync::Mutex<Vec<(u64, [u64; fixed::stage_hash::COUNT])>> = std::sync::Mutex::new(Vec::new());
/// First `(tick, stage)` whose stage digest differed in the last `TraceDiverge` comparison.
static LAST_STAGE_DIVERGE: std::sync::Mutex<Option<(u64, &'static str)>> = std::sync::Mutex::new(None);

fn take_stage_hashes() -> Vec<(u64, [u64; fixed::stage_hash::COUNT])> {
    STAGE_HASHES.lock().map(|mut g| std::mem::take(&mut *g)).unwrap_or_default()
}

/// First tick where a stage digest differs, naming the earliest such stage in
/// `fixed::stage_hash::STAGES` order. Rows are matched by tick number (both runs record in
/// rising tick order), so one skipped step reports that tick as "missing" instead of
/// shifting every later row; a tail past the shorter run's capped end is not compared.
fn first_stage_diverge(mine: &[(u64, [u64; fixed::stage_hash::COUNT])],
    theirs: &[(u64, [u64; fixed::stage_hash::COUNT])]) -> Option<(u64, &'static str)> {
    let capped = mine.len() >= TRACE_CAP || theirs.len() >= TRACE_CAP;
    let end = match (mine.last(), theirs.last()) {
        (Some(a), Some(b)) if capped => a.0.min(b.0),
        _ => u64::MAX,
    };
    let (mut i, mut j) = (0usize, 0usize);
    loop {
        match (mine.get(i), theirs.get(j)) {
            (Some(a), Some(b)) if a.0 == b.0 => {
                let first = |from: usize| fixed::stage_hash::STAGES.iter().zip(a.1.iter().zip(b.1.iter())).skip(from)
                    .find(|(_, (x, y))| x != y).map(|(name, _)| (a.0, *name));
                // Name the subsystem inside `simulation` when one of its split digests differs.
                let hit = match first(0) {
                    Some((_, "simulation")) => first(fixed::stage_hash::SUBSYSTEM_FIRST).or(Some((a.0, "simulation"))),
                    other => other,
                };
                if hit.is_some() { return hit; }
                i += 1;
                j += 1;
            }
            (Some(a), Some(b)) => return Some((a.0.min(b.0), "missing")).filter(|(t, _)| *t <= end),
            (Some(a), None) | (None, Some(a)) => return Some((a.0, "missing")).filter(|(t, _)| *t <= end),
            (None, None) => return None,
        }
    }
}

/// First differing tick per stage (`STAGES` order, `None` when that stage never differed)
/// over the tick-matched rows of both runs; tells a root stage from later knock-on stages.
fn per_stage_first_diverge(mine: &[(u64, [u64; fixed::stage_hash::COUNT])],
    theirs: &[(u64, [u64; fixed::stage_hash::COUNT])]) -> [Option<u64>; fixed::stage_hash::COUNT] {
    let mut first = [None; fixed::stage_hash::COUNT];
    let (mut i, mut j) = (0usize, 0usize);
    while let (Some(a), Some(b)) = (mine.get(i), theirs.get(j)) {
        if a.0 < b.0 { i += 1; continue; }
        if b.0 < a.0 { j += 1; continue; }
        for (slot, (x, y)) in first.iter_mut().zip(a.1.iter().zip(b.1.iter())) {
            if slot.is_none() && x != y { *slot = Some(a.0); }
        }
        i += 1;
        j += 1;
    }
    first
}

/// Per-stage first diverging ticks of the last stage comparison (summary JSON).
static LAST_STAGE_FIRST_TICKS: std::sync::Mutex<[Option<u64>; fixed::stage_hash::COUNT]> =
    std::sync::Mutex::new([None; fixed::stage_hash::COUNT]);

/// Stores and logs one `--trace-subsystem-hash` comparison: the first diverging
/// `(tick, stage)` plus every stage's own first diverging tick.
fn record_stage_diverge(mine: &[(u64, [u64; fixed::stage_hash::COUNT])],
    theirs: &[(u64, [u64; fixed::stage_hash::COUNT])]) {
    let stage = first_stage_diverge(mine, theirs);
    let per = per_stage_first_diverge(mine, theirs);
    if let Ok(mut g) = LAST_STAGE_DIVERGE.lock() { *g = stage; }
    if let Ok(mut g) = LAST_STAGE_FIRST_TICKS.lock() { *g = per; }
    let pair = stage_digest_pair(mine, theirs, stage);
    if let Ok(mut g) = LAST_STAGE_DIGESTS.lock() { *g = pair; }
    let (at, name) = stage.map_or_else(|| ("none".to_owned(), "none"), |(t, n)| (t.to_string(), n));
    let per_text = fixed::stage_hash::STAGES.iter().zip(per.iter())
        .map(|(n, t)| format!("{n}:{}", t.map_or_else(|| "none".to_owned(), |t| t.to_string())))
        .collect::<Vec<_>>().join(",");
    let pair_text = pair.map_or_else(|| "none".to_owned(), |(a, b)| format!("{a:016x}:{b:016x}"));
    eprintln!("[sim-thread] stage_diverge entries={} reference_entries={} first_diverging_stage_tick={at} diverging_stage={name} stage_first_ticks={per_text} stage_digests={pair_text}",
        mine.len(), theirs.len());
}

/// `(this run, reference)` digests of the first diverging stage at its tick in the last
/// stage comparison (summary JSON); `None` when nothing diverged or a row was missing.
static LAST_STAGE_DIGESTS: std::sync::Mutex<Option<(u64, u64)>> = std::sync::Mutex::new(None);

/// Digest pair of `stage` (as found by `first_stage_diverge`) from both runs' rows at its tick.
fn stage_digest_pair(mine: &[(u64, [u64; fixed::stage_hash::COUNT])],
    theirs: &[(u64, [u64; fixed::stage_hash::COUNT])], stage: Option<(u64, &'static str)>) -> Option<(u64, u64)> {
    let (tick, name) = stage?;
    let i = fixed::stage_hash::STAGES.iter().position(|s| *s == name)?;
    let at = |rows: &[(u64, [u64; fixed::stage_hash::COUNT])]| rows.iter().find(|r| r.0 == tick).and_then(|r| r.1.get(i).copied());
    Some((at(mine)?, at(theirs)?))
}

thread_local! {
    /// Set while a `TraceDiverge` reference runs: every `FrameSteps` applies as 1.
    static FORCE_ONE_FRAME_STEP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `Step::TraceDiverge`: reruns `scenario` inline with `FrameSteps(1)` and records the
/// first tick and section where `outcome`'s trace differs (report only, never a failure).
fn report_frame_step_divergence(scenario: &Scenario, options: RegionOptions, outcome: &Outcome) -> Result<(), String> {
    let mine_stages = take_stage_hashes();
    let previous = FORCE_ONE_FRAME_STEP.with(|c| c.replace(true));
    let reference = threaded::inline(|| run_once(scenario, options));
    FORCE_ONE_FRAME_STEP.with(|c| c.set(previous));
    let reference = reference?;
    if fixed::stage_hash::enabled() {
        let theirs_stages = take_stage_hashes();
        record_stage_diverge(&mine_stages, &theirs_stages);
    }
    let tick = trace_divergence(&outcome.trace, &reference.trace);
    let names = divergent_sections(&outcome.trace, &outcome.trace_sections, &reference.trace, &reference.trace_sections);
    let section = if tick.is_some() { names.first().copied().unwrap_or("all") } else { "none" };
    LAST_TRACE_COMPARED.store(true, std::sync::atomic::Ordering::Relaxed);
    LAST_FIRST_DIVERGE.store(tick.unwrap_or(u64::MAX), std::sync::atomic::Ordering::Relaxed);
    if let Ok(mut g) = LAST_FIRST_DIVERGE_SECTION.lock() { *g = section; }
    let per_section = section_first_diverging_ticks(&outcome.trace, &outcome.trace_sections, &reference.trace, &reference.trace_sections);
    if let Ok(mut g) = LAST_SECTION_FIRST_TICKS.lock() { *g = Some(per_section); }
    // `--report-trace-divergence`: same per-section tick/delta line and JSON as `TraceMatches`,
    // here against the inline `FrameSteps(1)` replay (report only, default off).
    if fixed::stage_hash::report_trace_divergence() {
        report_section_deltas("frame_steps_one(inline)", tick, &outcome.trace, &outcome.trace_sections,
            &reference.trace, &reference.trace_sections);
    }
    let shown = tick.map_or_else(|| "none".to_owned(), |t| t.to_string());
    // Water section on its own: the water_quota_per_tick acceptance reads this tick.
    let water_shown = TRACE_SECTIONS.iter().position(|n| *n == "water").and_then(|i| per_section.get(i).copied().flatten())
        .map_or_else(|| "none".to_owned(), |t| t.to_string());
    eprintln!("[sim-thread] trace_diverge threaded={} entries={} reference_entries={} first_diverging_tick={shown} diverging_section={section} water_first_diverging_tick={water_shown}",
        threaded::enabled(), outcome.trace.len(), reference.trace.len());
    Ok(())
}

/// Read-only stage-digest view for the `sim_thread_probe` op: whether digests are on, the
/// stage names, the last step's digests, and the last `FrameSteps(1)` stage comparison.
pub(crate) fn stage_diverge_probe() -> serde_json::Value {
    let on = fixed::stage_hash::enabled();
    let last = fixed::stage_hash::last();
    let per = LAST_STAGE_FIRST_TICKS.lock().map_or([None; fixed::stage_hash::COUNT], |g| *g);
    let stage = LAST_STAGE_DIVERGE.lock().ok().and_then(|g| *g);
    let digests = LAST_STAGE_DIGESTS.lock().ok().and_then(|g| *g);
    serde_json::json!({
        "enabled": on,
        "determinism_diff": fixed::stage_hash::determinism_diff(),
        "report_trace_divergence": fixed::stage_hash::report_trace_divergence(),
        "trace_divergence_report": LAST_TRACE_REPORT.lock().ok().and_then(|g| g.clone()),
        "stages": fixed::stage_hash::STAGES,
        "stage_count": fixed::stage_hash::COUNT,
        "last_digests": if on { last.iter().map(|h| format!("{h:016x}")).collect::<Vec<_>>() } else { Vec::new() },
        "first_diverging_stage_tick": stage.map(|(t, _)| t),
        "diverging_stage": stage.map(|(_, n)| n),
        "diverging_stage_digests": digests.map(|(a, b)| [format!("{a:016x}"), format!("{b:016x}")]),
        "trace_sections": TRACE_SECTIONS,
        "section_first_diverging_ticks": LAST_SECTION_FIRST_TICKS.lock().ok().and_then(|g| *g)
            .map(|per| TRACE_SECTIONS.iter().zip(per.iter()).map(|(n, t)| ((*n).to_owned(), serde_json::json!(t))).collect::<serde_json::Map<_, _>>()),
        "stage_first_ticks": fixed::stage_hash::STAGES.iter().zip(per.iter())
            .map(|(n, t)| ((*n).to_owned(), serde_json::json!(t))).collect::<serde_json::Map<_, _>>(),
    })
}

/// `,"first_diverging_tick":..,"diverging_section":..` when a trace was compared, else empty.
fn diverge_summary_json() -> String {
    if !LAST_TRACE_COMPARED.load(std::sync::atomic::Ordering::Relaxed) {
        return String::new();
    }
    let stage = if fixed::stage_hash::enabled() {
        let per = LAST_STAGE_FIRST_TICKS.lock().map_or([None; fixed::stage_hash::COUNT], |g| *g);
        let per_json = fixed::stage_hash::STAGES.iter().zip(per.iter())
            .map(|(n, t)| format!("\"{n}\":{}", t.map_or_else(|| "null".to_owned(), |t| t.to_string())))
            .collect::<Vec<_>>().join(",");
        let first = match LAST_STAGE_DIVERGE.lock().ok().and_then(|g| *g) {
            Some((tick, name)) => format!(",\"first_diverging_stage_tick\":{tick},\"diverging_stage\":\"{name}\""),
            None => ",\"first_diverging_stage_tick\":null,\"diverging_stage\":null".to_owned(),
        };
        let digests = match LAST_STAGE_DIGESTS.lock().ok().and_then(|g| *g) {
            Some((a, b)) => format!(",\"diverging_stage_digests\":[\"{a:016x}\",\"{b:016x}\"]"),
            None => ",\"diverging_stage_digests\":null".to_owned(),
        };
        first + &format!(",\"stage_first_ticks\":{{{per_json}}}") + &digests
    } else { String::new() };
    let sections = match LAST_SECTION_FIRST_TICKS.lock().ok().and_then(|g| *g) {
        Some(per) => format!(",\"section_first_diverging_ticks\":{{{}}}", TRACE_SECTIONS.iter().zip(per.iter())
            .map(|(n, t)| format!("\"{n}\":{}", t.map_or_else(|| "null".to_owned(), |t| t.to_string())))
            .collect::<Vec<_>>().join(",")),
        None => String::new(),
    };
    let stage = stage + &sections;
    stage + &match LAST_FIRST_DIVERGE.load(std::sync::atomic::Ordering::Relaxed) {
        u64::MAX => ",\"first_diverging_tick\":null,\"diverging_section\":null".to_owned(),
        tick => {
            let section = LAST_FIRST_DIVERGE_SECTION.lock().map_or("all", |g| *g);
            format!(",\"first_diverging_tick\":{tick},\"diverging_section\":\"{section}\"")
        }
    }
}

/// Parses a summary JSON into its top-level value and `(tick, hash)` trace entries.
fn read_trace(path: &str) -> Result<(serde_json::Value, Vec<(u64, u64)>, Vec<[u64; TRACE_SECTION_COUNT]>), String> {
    let text = std::fs::read_to_string(resolve_scenario_path(path)).map_err(|e| format!("cannot read trace {path}: {e}"))?;
    let value: serde_json::Value = serde_json::from_str(text.trim()).map_err(|e| format!("trace {path} is not JSON: {e}"))?;
    let mut entries = Vec::new();
    for entry in value.get("trace").and_then(|t| t.as_array()).map_or(&[][..], |a| a.as_slice()) {
        let t = entry.get(0).and_then(|t| t.as_u64()).ok_or_else(|| format!("trace {path}: entry without a tick"))?;
        let h = entry.get(1).and_then(|h| h.as_str()).and_then(|h| u64::from_str_radix(h, 16).ok())
            .ok_or_else(|| format!("trace {path}: entry without a hex hash"))?;
        entries.push((t, h));
    }
    // Optional; older files have none and a malformed row drops all sections (tick-only diff).
    let mut sections = Vec::new();
    for row in value.get("trace_sections").and_then(|t| t.as_array()).map_or(&[][..], |a| a.as_slice()) {
        let mut parts = [0u64; TRACE_SECTION_COUNT];
        let cells = row.as_array().map_or(&[][..], |a| a.as_slice());
        let ok = cells.len() == TRACE_SECTION_COUNT && parts.iter_mut().zip(cells).all(|(slot, cell)| {
            cell.as_str().and_then(|h| u64::from_str_radix(h, 16).ok()).map(|h| *slot = h).is_some()
        });
        if !ok { sections.clear(); break; }
        sections.push(parts);
    }
    Ok((value, entries, sections))
}

/// Entry for `--headless-trace-diff=<a.json>,<b.json>`: compares two saved summaries
/// (for example from two machines) and prints the first divergent trace tick.
/// Exit 0 when traces and final hashes agree, 1 on divergence, 2 on a read error.
pub fn trace_diff_main(arg: &str) -> i32 {
    let run = || -> Result<(Option<u64>, bool, usize, usize, Vec<&'static str>, bool, String), String> {
        let (a, b) = arg.split_once(',').ok_or("expected --headless-trace-diff=<a.json>,<b.json>")?;
        let ((va, ta, sa), (vb, tb, sb)) = (read_trace(a.trim())?, read_trace(b.trim())?);
        // Pose traces (window recorder, VOXEL_POSE_TRACE) hash only position and
        // velocity; diffing one against a full-state trace would always diverge.
        let kind = |v: &serde_json::Value| v.get("hash_kind").and_then(|k| k.as_str()).unwrap_or("state").to_owned();
        let (ka, kb) = (kind(&va), kind(&vb));
        if ka != kb { return Err(format!("hash kinds differ: {ka} vs {kb}")); }
        // The window samples before a step and headless after it, so their last
        // pose samples can sit one tick apart; then only the periodic entries compare.
        // A one-tick offset is aligned through the later file's `prev` sample.
        let aligned = (ka == "pose" && va.get("ticks") != vb.get("ticks"))
            .then(|| pose_prev_end(&va, &vb).or_else(|| pose_prev_end(&vb, &va))).flatten();
        let final_compared = ka != "pose" || va.get("ticks") == vb.get("ticks") || aligned.is_some();
        let same_end = !final_compared || aligned.unwrap_or_else(||
            va.get("hash") == vb.get("hash") && va.get("ticks") == vb.get("ticks"));
        // Window recordings note inputs the replay cannot reproduce; echo them so a
        // divergence caused by them is not mistaken for a simulation mismatch.
        let mut caveats = String::new();
        let dropped = [&va, &vb].iter().filter_map(|v| v.get("dropped_edits")?.as_u64()).max().unwrap_or(0);
        if dropped > 0 { caveats.push_str(&format!(",\"dropped_edits\":{dropped}")); }
        if [&va, &vb].iter().any(|v| v.get("recording_full").and_then(|f| f.as_bool()) == Some(true)) {
            caveats.push_str(",\"recording_full\":true");
        }
        Ok((trace_divergence(&ta, &tb), same_end, ta.len(), tb.len(), divergent_sections(&ta, &sa, &tb, &sb), final_compared, caveats))
    };
    match run() {
        Ok((tick, same_end, a, b, names, final_compared, caveats)) => {
            let names_or_flag = if final_compared { caveats } else { format!(",\"final_compared\":false{caveats}") };
            let first = tick.map_or_else(|| "null".to_owned(), |t| t.to_string());
            // `sections` only when both files carry section hashes, so older output is unchanged.
            let sections = if names.is_empty() { String::new() } else {
                format!(",\"sections\":[{}]", names.iter().map(|n| format!("\"{n}\"")).collect::<Vec<_>>().join(","))
            };
            println!("{{\"first_divergent_tick\":{first}{sections},\"final_equal\":{same_end}{names_or_flag},\"entries\":[{a},{b}]}}");
            i32::from(tick.is_some() || !same_end)
        }
        Err(message) => {
            println!("{{\"error\":\"{}\"}}", message.replace('"', "'"));
            2
        }
    }
}

/// `Some(equal)` when `short`'s final pose sample sits at the tick of `long`'s `prev`
/// sample, comparing those two hashes; `None` when the files cannot be aligned.
fn pose_prev_end(short: &serde_json::Value, long: &serde_json::Value) -> Option<bool> {
    let prev = long.get("prev")?.as_array()?;
    let (tick, hash) = (prev.first()?.as_u64()?, prev.get(1)?.as_str()?);
    (short.get("ticks")?.as_u64()? == tick).then(|| short.get("hash").and_then(|h| h.as_str()) == Some(hash))
}

/// First tick where two traces differ (a missing entry counts as a difference).
/// Per-tick environment cost beside a `TraceMatches` result, so one/four runs can be
/// compared with and without `--fixed-env-quota`: nonzero `budget_cuts` marks where the
/// shared wall-clock budget stopped environment work early.
fn env_quota_report(ticks: u64) {
    let (near, far, pruned) = crate::simulation::env_far_prune_stats();
    eprintln!(
        "env_far_prune on={} near_active={near} far_active={far} pruned={pruned} cost_us_last={}",
        crate::simulation::env_far_prune_enabled(),
        crate::simulation::env_step_cost_us().0
    );
    let (events, cuts) = crate::simulation::env_quota_totals();
    let per_tick = if ticks == 0 { 0.0 } else { events as f64 / ticks as f64 };
    let (last_us, peak_us, total_us) = crate::simulation::env_step_cost_us();
    let us_per_tick = if ticks == 0 { 0.0 } else { total_us as f64 / ticks as f64 };
    eprintln!(
        "env_quota fixed={} events_total={events} budget_cuts={cuts} events_per_tick={per_tick:.3} last_tick_events={} cost_us_per_tick={us_per_tick:.1} cost_us_last={last_us} cost_us_peak={peak_us} quota_saturated={} source_deferrals={}",
        crate::simulation::fixed_env_quota_enabled(),
        crate::simulation::env_events_last_tick(),
        crate::simulation::env_quota_saturated(),
        crate::simulation::env_source_deferrals()
    );
    let quota = crate::simulation::env_sim_quota();
    if quota > 0 {
        let (far_held, peak_cells) = crate::simulation::env_sim_quota_stats();
        let (carries, peak_step_us) = crate::simulation::env_sim_quota_carry_stats();
        eprintln!(
            "env_sim_quota cells={quota} peak_cells_per_step={peak_cells} far_held={far_held} carried_steps={carries} peak_step_us={peak_step_us} reclaimed_slots={}",
            crate::simulation::env_sim_quota_reclaimed_slots()
        );
    }
    // Per-tick water transfer quota: how much flood work the round-robin cap held back.
    let water_cap = crate::simulation::water_transfer_quota();
    if water_cap > 0 {
        let deferred = crate::simulation::water_transfer_deferred_total();
        let per_tick = if ticks == 0 { 0.0 } else { deferred as f64 / ticks as f64 };
        let (admitted, peak) = crate::simulation::water_transfer_admitted_stats();
        let (timed, p95_us) = crate::simulation::water_transfer_step_us_p95();
        eprintln!("water_transfer_quota cells={water_cap} deferred_total={deferred} deferred_per_tick={per_tick:.3} admitted_total={admitted} peak_admitted_per_tick={peak} timed_steps={timed} p95_step_us={p95_us}");
    }
}

fn trace_divergence(mine: &[(u64, u64)], theirs: &[(u64, u64)]) -> Option<u64> {
    for i in 0..mine.len().max(theirs.len()) {
        match (mine.get(i), theirs.get(i)) {
            (Some(a), Some(b)) if a == b => {}
            (a, b) => return Some(a.map_or(u64::MAX, |a| a.0).min(b.map_or(u64::MAX, |b| b.0))),
        }
    }
    None
}

/// Report-only (p50, p95, max) of per-chunk mesh times in ms; zeros when empty.
pub(crate) fn mesh_ms_stats(chunk_ms: &[f64]) -> (f64, f64, f64) {
    let mut sorted = chunk_ms.to_vec();
    sorted.sort_by(f64::total_cmp);
    let pick = |q: f64| {
        let Some(last) = sorted.len().checked_sub(1) else { return 0.0 };
        let i = ((last as f64) * q).round() as usize;
        sorted.get(i.min(last)).copied().unwrap_or(0.0)
    };
    (pick(0.5), pick(0.95), sorted.last().copied().unwrap_or(0.0))
}

fn mesh_json(m: &crate::mesh::MeshMeasure, ms: f64, chunk_ms: &[f64]) -> String {
    let bytes = m.vertex_bytes + m.index_bytes;
    let per_chunk = bytes.checked_div(m.chunks).unwrap_or(0);
    let per_s = if ms > 0.0 { m.chunks as f64 * 1000.0 / ms } else { 0.0 };
    let (p50, p95, max) = mesh_ms_stats(chunk_ms);
    format!(",\"mesh\":{{\"chunks\":{},\"triangles\":{},\"bytes\":{bytes},\"bytes_per_chunk\":{per_chunk},\"ms_total\":{ms:.3},\"chunks_per_s\":{per_s:.1},\"ms_p50\":{p50:.3},\"ms_p95\":{p95:.3},\"ms_max\":{max:.3}}}",
        m.chunks, m.triangles)
}

impl Outcome {
    pub fn json(&self) -> String {
        let mesh = self.mesh.as_ref().map_or(String::new(), |(m, ms, chunk_ms)| mesh_json(m, *ms, chunk_ms));
        let mesh = match &self.mesh_ratio { Some(r) => format!("{mesh}{}", r.json()), None => mesh };
        let mesh = match &self.checkpoint_json { Some(c) => format!("{mesh},\"checkpoint\":{c}"), None => mesh };
        let mesh = match &self.edit_fanout_json { Some(c) => format!("{mesh},\"edit_fanout\":{c}"), None => mesh };
        let mesh = match &self.travel_json { Some(c) => format!("{mesh},\"travel\":{c}"), None => mesh };
        let mesh = match &self.save_json { Some(c) => format!("{mesh},\"save\":{c}"), None => mesh };
        let mesh = match &self.machine_json { Some(c) => format!("{mesh},\"machine\":{c}"), None => mesh };
        let mesh = match &self.surface_json { Some(c) => format!("{mesh},\"surface\":{c}"), None => mesh };
        let mesh = match &self.work {
            Some(w) => {
                let mut block = w.json();
                if let Some(cells) = self.budget_cells && block.ends_with('}') {
                    block.pop();
                    block.push_str(&format!(",\"budget_cells\":{cells}}}"));
                }
                format!("{mesh},\"work\":{block}")
            }
            None => mesh,
        };
        let mesh = match &self.memory { Some(m) => format!("{mesh}{}", m.json()), None => mesh };
        let mesh = match &self.generate { Some(g) => format!("{mesh}{}", g.json()), None => mesh };
        let mesh = match &self.step_time { Some(t) => format!("{mesh}{}", t.json()), None => mesh };
        let mesh = match &self.shark { Some(j) => format!("{mesh},\"shark\":{j}"), None => mesh };
        let mesh = if self.controller.is_empty() { mesh } else { format!("{mesh},\"controller\":[{}]", self.controller.join(",")) };
        // `MeasureMelt` results of the last run (absent when none ran, so other replies are unchanged).
        let melts = MELT_RESULTS.lock().map(|g| g.clone()).unwrap_or_default();
        let mesh = if melts.is_empty() { mesh } else {
            let opt = |v: Option<u32>| v.map_or("null".to_string(), |t| t.to_string());
            let rows = melts.iter().map(|(m, f, l)| format!("{{\"melted\":{m},\"first_melt_tick\":{},\"last_melt_tick\":{}}}", opt(*f), opt(*l)))
                .collect::<Vec<_>>().join(",");
            // The run's quota is restored when it ends, so report the one the melts ran under.
            format!("{mesh},\"melt\":[{rows}],\"thermal_cell_quota\":{},\"thermal_cell_quota_after\":{}",
                MELT_QUOTA.load(std::sync::atomic::Ordering::Relaxed), crate::simulation::thermal_cell_quota())
        };
        // `--report-mesh-memory`: read-only mesh byte and ring counts (absent by default).
        let mesh = if report_mesh_memory() {
            let ring = |r: Option<MeshRingSnap>| r.map_or("null".to_string(), |r| format!(
                "{{\"chunks\":{},\"bytes\":{},\"bytes_per_chunk\":{}}}", r.chunks, r.bytes, r.bytes.checked_div(r.chunks).unwrap_or(0)));
            let (fine, coarse) = self.mesh_rings_latest;
            // Same render queue depths as the engine `chunk_memory` op (zeros headless: nothing meshes or uploads).
            let stream = crate::render::streaming_snapshot();
            format!("{mesh},\"mesh_memory\":{{\"build\":{},\"fine\":{},\"coarse\":{},\"edited_chunks\":{},\"dirty_regions\":{},\"pending_regions\":{},\"mesh_backlog\":{},\"mesh_backlog_peak\":{},\"edits_pending\":{},\"upload_pending\":{},\"rings\":[{}]}}",
                crate::mesh::mesh_memory_snapshot().json(), ring(fine), ring(coarse),
                self.backlog.0, self.backlog.1, self.backlog.2,
                stream.backlog, stream.peak_backlog, stream.edits_pending, crate::render::upload_frames().pending,
                self.mesh_ring_memory.join(","))
        } else { mesh };
        // `--report-chunk-memory`: one read-only chunk-memory and remesh-throughput summary (absent by default).
        let mesh = if report_chunk_memory() {
            let report = self.chunk_report_json();
            eprintln!("[chunk-report] {report}");
            format!("{mesh},\"chunk_report\":{report}")
        } else { mesh };
        // `--capture-lighting-probe`: read-only before/after shadow and ice-edge stats (absent by default).
        let mesh = if options::capture_lighting_probe() {
            let dir = options::parse().ok().and_then(|o| o.session_in);
            format!("{mesh},\"lighting_probe\":{}", Session::capture_lighting_probe(dir.as_deref().map(std::path::Path::new)))
        } else { mesh };
        let failures = self
            .failures
            .iter()
            .map(|f| format!("\"{}\"", f.replace('"', "'")))
            .collect::<Vec<_>>()
            .join(",");
        format!(
            "{{\"scenario\":\"{}\",\"ticks\":{},\"hash\":\"{:016x}\",\"failed\":{},\"failures\":[{}]{}{}}}",
            self.name,
            self.ticks,
            self.hash,
            self.failures.len(),
            failures,
            self.ca.as_ref().map_or(String::new(), |ca| format!(",{ca}")),
            format!("{mesh}{}{}", diverge_summary_json(), trace_json(&self.trace, self.trace_truncated, &self.trace_sections))
        )
    }
}

pub fn run_scenario(scenario: &Scenario) -> Result<Outcome, String> {
    run_with_region(scenario, RegionOptions::default())
}

/// Runs once; with `Expect(TraceRepeats)` runs again (no checkpoint or session writes)
/// and records the first divergent trace tick or final hash as a failure.
fn run_with_region(scenario: &Scenario, options: RegionOptions) -> Result<Outcome, String> {
    LAST_TRACE_COMPARED.store(false, std::sync::atomic::Ordering::Relaxed);
    if let Ok(mut g) = LAST_SECTION_FIRST_TICKS.lock() { *g = None; }
    if let Ok(mut g) = MELT_RESULTS.lock() { g.clear(); }
    let repeat =scenario.steps.iter().any(|step| matches!(step, Step::Expect(Check::TraceRepeats)));
    let again = repeat.then(|| RegionOptions { origin: options.origin, checkpoint_in: options.checkpoint_in.clone(),
        checkpoint_out: None, session_in: options.session_in.clone(), session_out: None,
        gpu_backend: options.gpu_backend, gpu_prelaunch: options.gpu_prelaunch,
        ledger_check: false, ledger_allow: Vec::new() });
    let diverge = fixed::stage_hash::determinism_diff() || scenario.steps.iter().any(|step| matches!(step, Step::TraceDiverge));
    let reference_options = diverge.then(|| RegionOptions { origin: options.origin, checkpoint_in: options.checkpoint_in.clone(),
        checkpoint_out: None, session_in: options.session_in.clone(), session_out: None,
        gpu_backend: options.gpu_backend, gpu_prelaunch: options.gpu_prelaunch,
        ledger_check: false, ledger_allow: Vec::new() });
    let mut outcome = run_once(scenario, options)?;
    if let Some(options) = reference_options {
        report_frame_step_divergence(scenario, options, &outcome)?;
    }
    if let Some(options) = again {
        let second = run_once(scenario, options)?;
        if let Some(tick) = trace_divergence(&outcome.trace, &second.trace) {
            let names = divergent_sections(&outcome.trace, &outcome.trace_sections, &second.trace, &second.trace_sections);
            let detail = if names.is_empty() { String::new() } else { format!(" in {}", names.join(", ")) };
            outcome.failures.push(format!("repeat run: first divergent tick {tick}{detail}"));
        } else if outcome.hash != second.hash || outcome.ticks != second.ticks {
            outcome.failures.push(format!("repeat run: final hash {:016x} at tick {}, expected {:016x} at tick {}",
                second.hash, second.ticks, outcome.hash, outcome.ticks));
        }
    }
    Ok(outcome)
}

/// Puts the process-wide `CountedDebt` rule back as it was when a run started, so a
/// scenario that fails or errors before its `CountedDebt(on: false)` step (or a nested
/// `TraceMatches` reference run) cannot leak the rule into the next scenario.
struct CountedDebtRestore(bool);

impl Drop for CountedDebtRestore {
    fn drop(&mut self) { crate::simulation::set_counted_debt(self.0); }
}

/// Puts the process-wide tick-clocked edit rule back as it was when a run started.
struct TickClockedRestore(bool);

impl Drop for TickClockedRestore {
    fn drop(&mut self) { crate::simulation::set_tick_clocked_edits(self.0); }
}

/// Puts the process-wide thermal cell quota back as it was when a run started, so a
/// scenario's `ThermalCellQuota` step does not leak into the live session or the next run.
struct ThermalQuotaRestore(u32);

impl Drop for ThermalQuotaRestore {
    fn drop(&mut self) { crate::simulation::set_thermal_cell_quota(self.0); }
}

/// Puts the granular cell quota back after a run, so a `GranularCellQuota` step does not leak.
struct GranularQuotaRestore(u32);

impl Drop for GranularQuotaRestore {
    fn drop(&mut self) { crate::simulation::set_granular_cell_quota(self.0); }
}

/// Puts the drainage step quota back after a run, so a `DrainageStepQuota` step does not leak.
struct DrainageQuotaRestore(bool);

impl Drop for DrainageQuotaRestore {
    fn drop(&mut self) { crate::simulation::set_drainage_step_quota(self.0); }
}

/// Clears the water transfer quota override after a run (back to the CLI flag), so a
/// `WaterTransferQuota` step does not leak.
struct WaterTransferQuotaRestore;

impl Drop for WaterTransferQuotaRestore {
    fn drop(&mut self) { crate::simulation::set_water_transfer_quota(u32::MAX); }
}

/// Turns the tiered fluid session toggle off after a run, so a `TieredFluidCadence` step does
/// not leak (the startup CLI flag is separate and still applies).
struct TieredFluidRestore;

impl Drop for TieredFluidRestore {
    fn drop(&mut self) { crate::simulation::set_tiered_fluid_cadence(false); }
}

/// Turns the far fluid stride session toggle off after a run, so a `FarFluidStride` step
/// does not leak (the startup CLI flag is separate and still applies).
struct FarFluidStrideRestore;

impl Drop for FarFluidStrideRestore {
    fn drop(&mut self) { crate::simulation::set_far_fluid_stride(false); }
}

/// Puts the environment step quota back after a run, so an `EnvSimQuota` step does not leak.
struct EnvSimQuotaRestore(u32);

impl Drop for EnvSimQuotaRestore {
    fn drop(&mut self) { crate::simulation::set_env_sim_quota(self.0); }
}

fn run_once(scenario: &Scenario, options: RegionOptions) -> Result<Outcome, String> {
    let _env_sim_quota = EnvSimQuotaRestore(crate::simulation::env_sim_quota());
    let _tiered_fluid = TieredFluidRestore;
    let _far_fluid_stride = FarFluidStrideRestore;
    let _water_transfer_quota = WaterTransferQuotaRestore;
    let _drainage_quota = DrainageQuotaRestore(crate::simulation::drainage_step_quota_flag());
    let _counted_debt = CountedDebtRestore(crate::simulation::counted_debt_enabled());
    let _tick_clocked = TickClockedRestore(crate::simulation::tick_clocked_edits());
    let _thermal_quota = ThermalQuotaRestore(crate::simulation::thermal_cell_quota());
    let _granular_quota = GranularQuotaRestore(crate::simulation::granular_cell_quota());
    drop(take_stage_hashes());
    let mut s = if let Some(directory) = &options.session_in {
        let loaded = Session::load_exact(std::path::Path::new(directory))?;
        let cfg = loaded.world.sample_config();
        if cfg.seed != scenario.seed || cfg.world_type != scenario.world || cfg.voxel_scale != scenario.scale
            || cfg.generator_version != scenario.generator_version.unwrap_or_else(|| World::default_generator(scenario.world)) {
            return Err("exact session world differs from the continuation document".into());
        }
        if options.origin.is_some_and(|origin| loaded.sim.cpu_region.as_ref().is_none_or(|region| region.published.origin != origin)) {
            return Err("exact session origin differs from requested region".into());
        }
        loaded
    } else {
        let directory = options.session_out.as_deref().map(|directory| -> Result<_, String> {
            std::fs::create_dir_all(directory).map_err(|e| format!("cannot create exact session directory: {e}"))?;
            std::fs::canonicalize(directory).map_err(|e| format!("invalid exact session directory: {e}"))
        }).transpose()?;
        Session::new_with_storage(scenario.world, scenario.scale, scenario.seed, scenario.generator_version, directory.as_deref())
    };
    if s.sim.cpu_region.is_none() && let Some(origin) = options.origin {
        let region = if let Some(path) = &options.checkpoint_in {
            let (region, tick) = cpu_region::Region::load_checkpoint(&s.world, origin, std::path::Path::new(path))?;
            s.ticks = tick;
            s.sim.player_tick = engine_core::time::TickId(tick);
            region
        } else {
            cpu_region::Region::import(&s.world, origin)?
        };
        s.sim.cpu_region = Some(region);
    }
    if let Some(region) = s.sim.cpu_region.as_mut() {
        if options.gpu_backend { region.enable_gpu()?; }
        region.set_prelaunch(options.gpu_prelaunch);
        s.world.publish_ca_view(region.published.clone(), &mut s.dirty_blocks, &mut s.dirty_chunks);
        region.publish_reservations(&mut s.world);
    }
    let ledger_totals = |s: &Session| {
        let inv = &s.world.inventory;
        crate::world::item_ledger::totals(inv.hotbar.iter().chain(inv.pack.iter()).chain(inv.equipment.iter())
            .flatten().map(|st| (format!("{:?}", st.item), st.count as u32)))
    };
    let ledger_before = options.ledger_check.then(|| ledger_totals(&s));
    let mut failures = Vec::new();
    if threaded::enabled() {
        // Same script, sent as tick-stamped commands to a simulation thread.
        (s, failures) = threaded::run(s, scenario)?;
    } else {
        for (index, step) in scenario.steps.iter().enumerate() {
            apply_step(&mut s, index, step, &mut failures)?;
        }
    }
    if let Some(before) = &ledger_before {
        let mut allow = options.ledger_allow.clone();
        for step in &scenario.steps {
            if let Step::LedgerAllow { ids } = step { allow.extend(ids.iter().cloned()); }
        }
        failures.extend(crate::world::item_ledger::diff_lines(before, &ledger_totals(&s), &allow));
    }
    let hash = s.hash_snapshot(s.world.ca_view.is_some())?;
    crate::gameplay_trace::finish_headless_pose();
    if failures.is_empty() && let Some(path) = &options.checkpoint_out {
        let region = s.sim.cpu_region.as_ref().ok_or("CPU checkpoint requires --ca-cpu-region")?;
        region.save_checkpoint(&s.world, s.ticks, std::path::Path::new(path))?;
    }
    if failures.is_empty() && let Some(directory) = &options.session_out {
        let captured = crate::world::storage::session::save(std::path::Path::new(directory), &mut s.world,
            &s.player, &s.day_night, &s.sim, &s.input).map_err(|e| format!("{e:#}"))?;
        if !captured { return Err("exact session deferred: region writeback must reduce capture memory".into()); }
    }
    let ca = s.sim.cpu_region.as_ref().map(cpu_region::Region::summary);
    let work = scenario.steps.iter().any(|step| matches!(step, Step::Expect(Check::Work { .. } | Check::WorkTotal { .. } | Check::WorkMin { .. } | Check::WorkIs { .. } | Check::Slept { .. } | Check::SettledBy { .. })))
        .then(|| s.sim.work.with_sleep(s.world.activity.sleep));
    let mesh = (!s.mesh_rings.is_empty()).then(|| s.mesh_rings.iter().fold(
        (crate::mesh::MeshMeasure::default(), 0.0, Vec::new()), |(mut total, ms, mut all), (m, t, chunk_ms)| {
            total.add(*m); all.extend_from_slice(chunk_ms); (total, ms + t, all)
        }));
    let mesh_ratio = mesh_ratio_between(s.latest_fine_mesh, s.latest_coarse_mesh).ok();
    let budget_cells = s.sim.unit_budget.map(|u| u32::try_from(u.quota).unwrap_or(u32::MAX));
    if let Ok(mut g) = LAST_FRAME_BUDGET_COUNTS.lock() { *g = s.frame_budget_counts; }
    LAST_LIVE_BUDGET_UNBOUNDED.store(WorldSimulation::live_budget(&s.world).remaining().is_none(),
        std::sync::atomic::Ordering::Relaxed);
    let trace_truncated = s.trace.truncated;
    let trace = std::mem::take(&mut s.trace.entries);
    let trace_sections = std::mem::take(&mut s.trace.sections);
    Ok(Outcome { name: scenario.name.clone(), ticks: s.ticks, hash, failures, ca, mesh, mesh_ratio, checkpoint_json: s.checkpoint_json.take(), edit_fanout_json: s.edit_fanout_json.take(), travel_json: s.travel_json.take(), save_json: s.save_json.take(), machine_json: s.machine_json.take(), surface_json: s.surface_json.take(), work, budget_cells, trace, trace_truncated, memory: s.chunk_memory, generate: s.generate.take(), step_time: s.step_time.take(), trace_sections, shark: s.shark.take(), controller: std::mem::take(&mut s.controller),
        mesh_rings_latest: (s.latest_fine_mesh, s.latest_coarse_mesh),
        backlog: (s.world.chunks.len(), s.world.regions.dirty_count(), s.world.regions.pending()),
        mesh_ring_memory: std::mem::take(&mut s.mesh_ring_memory),
        residency: { let st = s.sim.stats(); (st.source_bytes, st.inflight_chunks) } })
}

/// The inputs a `Hold` step presses. The caller advances, then releases them.
/// `--strict-step-time` on the command line makes `StepTime` checks fail the run; read once per process.
fn strict_step_time() -> bool {
    static STRICT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *STRICT.get_or_init(|| std::env::args().any(|arg| arg == "--strict-step-time"))
}

/// `--fixed-step-sim-budget`: under `FrameSteps(n > 1)` each step gets an even share of the
/// group's remaining `live_budget` instead of the whole of it; read once per process, default off.
fn fixed_step_sim_budget() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    match FIXED_STEP_SIM_BUDGET_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => *ON.get_or_init(|| std::env::args().any(|arg| arg == "--fixed-step-sim-budget")),
    }
}

/// `proof_run` A/B only: 0 follows the startup flag, 1 forces the split off, 2 forces it on.
/// Set and cleared around the comparison runs, so the default path never sees it.
static FIXED_STEP_SIM_BUDGET_OVERRIDE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Last finished run's `Session::frame_budget_counts` (grouped, split, starved), for `proof_run`.
static LAST_FRAME_BUDGET_COUNTS: std::sync::Mutex<[u64; 3]> = std::sync::Mutex::new([0; 3]);

/// Whether the last finished run's `WorldSimulation::live_budget` had no wall deadline.
static LAST_LIVE_BUDGET_UNBOUNDED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn frame_budget_counts_json() -> serde_json::Value {
    let [grouped, split, starved] = LAST_FRAME_BUDGET_COUNTS.lock().map(|g| *g).unwrap_or([0; 3]);
    serde_json::json!({"fixed_split": fixed_step_sim_budget(),
        "live_budget_unbounded": LAST_LIVE_BUDGET_UNBOUNDED.load(std::sync::atomic::Ordering::Relaxed),
        "deterministic_step_budget": fixed::deterministic_step_budget(), "grouped_steps": grouped,
        "split_steps": split, "starved_steps": starved})
}

fn hold_inputs(s: &mut Session, step: &Step) -> Result<(), String> {
    let Step::Hold { forward, back, left, right, jump, sprint, cast, sneak, dash, place, mine, pick, .. } = step else {
        return Ok(());
    };
    if (*place || *mine || *pick) && s.sim.cpu_region.is_none() {
        return Err("held terrain tools require cellular authority".into());
    }
    s.input.sneak = *sneak;
    s.input.press_dash(*dash);
    s.input.forward = *forward;
    s.input.back = *back;
    s.input.left = *left;
    s.input.right = *right;
    s.input.jump = *jump;
    s.input.sprint = *sprint;
    s.input.cast_spell = *cast;
    s.input.cast_pressed = *cast;
    s.input.place_block = *place;
    s.input.break_block = *mine;
    s.input.pick_block = *pick;
    Ok(())
}

/// One script step against the session. Both drivers call this, so a step
/// means the same thing inline and on the simulation thread.
fn apply_step(s: &mut Session, index: usize, step: &Step, failures: &mut Vec<String>) -> Result<(), String> {
        match step {
            Step::Advance { ticks } => s.advance(*ticks),
            Step::FrameSteps { steps } => {
                s.frame_steps = if FORCE_ONE_FRAME_STEP.with(std::cell::Cell::get) { 1 } else { (*steps).clamp(1, 8) };
            }
            Step::LedgerAllow { .. } | Step::TraceDiverge => {}
            Step::IndirectStationarySnapshot => {
                eprintln!("[indirect-stationary] step {index}: tick={} {}", s.ticks, crate::render::indirect_stationary_snapshot());
            }
            Step::StepCountedResidency { on } => s.world.rules.step_counted_residency = *on,
            Step::ThermalCellQuota { cells } => crate::simulation::set_thermal_cell_quota(*cells),
            Step::FixedEnvQuota { on } => crate::simulation::set_fixed_env_quota(*on),
            Step::EnvSimQuota { cells } => crate::simulation::set_env_sim_quota(*cells),
            Step::ThermalPhasePriority { on } => crate::simulation::set_thermal_phase_priority(*on),
            Step::TieredFarEnvCadence { on } => crate::simulation::set_tiered_far_environment_cadence(*on),
            Step::TieredFluidCadence { on } => {
                let [near, far, deferred] = crate::simulation::tiered_fluid_totals();
                let [off, cadence] = crate::simulation::tiered_fluid_cost_report();
                eprintln!("[tiered-fluid] step {index}: tick={} previous={} near_stepped={near} far_stepped={far} far_deferred={deferred} cost_off={off:?} cost_on={cadence:?} set={on}",
                    s.ticks, crate::simulation::tiered_fluid_cadence_flag());
                crate::simulation::set_tiered_fluid_cadence(*on);
            }
            Step::FarFluidStride { on } => {
                let [hash, near, near_deferred, latest] = crate::simulation::far_fluid_stride_live();
                eprintln!("[far-fluid-stride] step {index}: tick={} previous={} live_hash={hash:#018x} near_visits={near} near_deferred={near_deferred} latest_tick={latest} stepped={:?} deferred_tiers={:?} skip_permille={} cost={:?} set={on}",
                    s.ticks, crate::simulation::far_fluid_stride_enabled(), crate::simulation::far_fluid_stride_stepped(),
                    crate::simulation::far_fluid_stride_tiers(), crate::simulation::far_fluid_stride_skip_permille(),
                    crate::simulation::far_fluid_stride_cost());
                if near_deferred != 0 {
                    failures.push(format!("step {index}: far fluid stride deferred {near_deferred} cells within 64 m"));
                }
                crate::simulation::set_far_fluid_stride(*on);
            }
            Step::FixedSandQuota { on } => {
                if !s.world.rules.systems.set("fixed_sand_quota", *on) {
                    failures.push(format!("step {index}: world system fixed_sand_quota is unknown"));
                }
            }
            Step::WaterQuotaPerTick { on } => {
                if !s.world.rules.systems.set("water_quota_per_tick", *on) {
                    failures.push(format!("step {index}: world system water_quota_per_tick is unknown"));
                }
            }
            Step::FixedStepSimQuota { on } => {
                if !s.world.rules.systems.set("fixed_step_sim_quota", *on) {
                    failures.push(format!("step {index}: world system fixed_step_sim_quota is unknown"));
                }
            }
            Step::WaterTransferQuota { cells } => {
                eprintln!("[water-quota] step {index}: tick={} previous_quota={} flag={} deferred_total={} set={cells}",
                    s.ticks, crate::simulation::water_transfer_quota(), crate::simulation::water_transfer_quota_flag(),
                    crate::simulation::water_transfer_deferred_total());
                crate::simulation::set_water_transfer_quota(*cells);
            }
            Step::DrainageStepQuota { on } => {
                let (admitted, deferred, steps) = crate::simulation::drainage_totals();
                let (timed, p95_us) = crate::simulation::drainage_step_us_p95();
                eprintln!("[drainage-quota] step {index}: tick={} previous={} admitted_total={admitted} deferred_total={deferred} budget_steps={steps} peak={} timed_steps={timed} p95_step_us={p95_us} set={on}",
                    s.ticks, crate::simulation::drainage_step_quota_flag(), crate::simulation::drainage_cells_peak());
                crate::simulation::set_drainage_step_quota(*on);
            }
            Step::GranularCellQuota { cells } => {
                eprintln!("[sand-quota] step {index}: tick={} previous_quota={} deferred_total={} set={cells}",
                    s.ticks, crate::simulation::granular_effective_quota(), crate::simulation::granular_deferred_total());
                crate::simulation::set_granular_cell_quota(*cells);
            }
            Step::DeterministicRigidQuota { on } => {
                let (contacts, fractures) = crate::simulation::rigid::applied_quotas();
                let (last_us, peak_us) = crate::simulation::rigid::rigid_tick_us();
                eprintln!("[rigid-quota] step {index}: tick={} on={on} applied_contacts={contacts} applied_fractures={fractures} bodies={} tick_us_last={last_us} tick_us_peak={peak_us}",
                    s.ticks, s.world.sandbox.bodies.len());
                crate::simulation::rigid::reset_tick_time();
                if !s.world.rules.systems.set("deterministic_rigid_quota", *on) {
                    failures.push(format!("step {index}: world system deterministic_rigid_quota is unknown"));
                }
            }
            Step::StationDock { a, port_a, b, port_b } => {
                if !crate::world::orbital::modules::enabled() {
                    eprintln!("[station] step {index}: station modules are off");
                } else {
                    s.world.orbital.station_run.ensure_loaded(&mut s.world.orbital.station);
                    if !s.world.orbital.station.dock(*a, *port_a, *b, *port_b) {
                        failures.push(format!("step {index}: station dock ({a}:{port_a} <-> {b}:{port_b}) failed"));
                    } else {
                        eprintln!("[station] step {index}: docked {a}:{port_a} <-> {b}:{port_b} joints={}", s.world.orbital.station.joint_count());
                    }
                }
            }
            Step::StationUndock { a, b, expect_fail } => {
                if !crate::world::orbital::modules::enabled() {
                    eprintln!("[station] step {index}: station modules are off");
                } else {
                    s.world.orbital.station_run.ensure_loaded(&mut s.world.orbital.station);
                    let ok = s.world.orbital.station.undock(*a, *b);
                    if *expect_fail {
                        if ok {
                            failures.push(format!("step {index}: station undock ({a}, {b}) succeeded, expected failure"));
                        } else {
                            eprintln!("[station] step {index}: undock ({a}, {b}) failed as expected joints={}", s.world.orbital.station.joint_count());
                        }
                    } else if !ok {
                        failures.push(format!("step {index}: station undock ({a}, {b}) failed"));
                    } else {
                        eprintln!("[station] step {index}: undocked ({a}, {b}) joints={}", s.world.orbital.station.joint_count());
                    }
                }
            }
            Step::Hold { ticks, .. } => {
                hold_inputs(s, step)?;
                s.advance(*ticks);
                s.input = Input::default();
            }
            Step::Place { offset, block } | Step::PlaceAt { at: offset, block } => {
                let id = block_by_name(block)
                    .ok_or_else(|| format!("step {index}: unknown block `{block}`"))?;
                let at = if matches!(step, Step::Place { .. }) {
                    s.feet() + IVec3::from(*offset)
                } else {
                    IVec3::from(*offset)
                };
                if let Some(region) = s.sim.cpu_region.as_mut() {
                    let cell = if id == BlockId::Air { engine_sim::Cell::EMPTY } else { engine_sim::Cell::filled(id.sim_byte()) };
                    let receipt = region.submit(s.ticks, at, cell).map_err(|e| format!("step {index}: {e}"))?;
                    eprintln!("[ca-accepted] sequence={} player_tick={} earliest_ca_tick={}",
                        receipt.sequence, receipt.submitted_player_tick, receipt.earliest_ca_tick);
                } else if id == BlockId::Water {
                    // Water lives in the volume map (0-8 per cell), not in the block id.
                    s.world.set_water_volume(at, 8);
                } else {
                    s.world.set(at, id);
                }
            }
            Step::ToolEdit { offset, block, max_ticks } => {
                let id = block_by_name(block)
                    .ok_or_else(|| format!("step {index}: unknown block `{block}`"))?;
                let at = s.feet() + IVec3::from(*offset);
                let limit = max_ticks.unwrap_or(240).min(7200);
                let start = s.ticks;
                let mut waited = 0u32;
                while !s.sim.prepare_tool_edit(&mut s.world, at) {
                    if waited >= limit {
                        return Err(format!("step {index}: tool edit at {at} not admitted after {limit} ticks"));
                    }
                    s.advance(1);
                    if let Some(error) = s.sim.authority_error.clone() { return Err(format!("step {index}: {error}")); }
                    waited += 1;
                }
                s.world.set(at, id);
                eprintln!("[tool-edit] at={at} queued_tick={start} applied_tick={} waited={waited} tick_clocked={}",
                    s.ticks, crate::simulation::tick_clocked_edits());
            }
            Step::EditAt { at, block } => {
                let at = IVec3::from(*at);
                let id = block_by_name(block).ok_or_else(|| format!("step {index}: unknown block `{block}`"))?;
                let expected = s.world.ca_view.as_ref().and_then(|view| view.cell(at))
                    .ok_or("EditAt requires a cell inside --ca-cpu-region")?;
                let replacement = if id == BlockId::Air { engine_sim::Cell::EMPTY }
                    else { engine_sim::Cell::filled(id.sim_byte()) };
                let region = s.sim.cpu_region.as_mut().ok_or("EditAt requires --ca-cpu-region")?;
                let receipt = region.submit_replace(s.ticks, at, expected, replacement)
                    .map_err(|e| format!("step {index}: {e}"))?;
                eprintln!("[ca-accepted] sequence={} player_tick={} earliest_ca_tick={}",
                    receipt.sequence, receipt.submitted_player_tick, receipt.earliest_ca_tick);
            }
            Step::MeasureRigid { at, size, ticks, expect_asleep_by, stagger, near_first, warm } => {
                if warm.is_some() { crate::simulation::rigid::contact::set_warm_override(*warm); }
                let prev_stagger = crate::simulation::rigid::sleep_flood_stagger_enabled();
                let prev_near = s.world.sandbox.rigid_near_first;
                if let Some(on) = stagger { crate::simulation::rigid::set_sleep_flood_stagger(*on); }
                if let Some(on) = near_first { s.world.sandbox.rigid_near_first = *on; }
                let base = s.feet() + IVec3::from(*at);
                let n = i32::from((*size).clamp(2, 8));
                let ticks = (*ticks).min(120 * 600);
                // Pillar under the mass centre, mass on top; both detachable construction.
                let pillar = base + IVec3::new(n / 2, 0, n / 2);
                s.world.set(pillar, BlockId::Cobblestone);
                for y in 1..=n { for z in 0..n { for x in 0..n {
                    s.world.set(base + IVec3::new(x, y, z), BlockId::Cobblestone);
                }}}
                s.world.set(pillar, BlockId::Air);
                for p in std::iter::once(pillar).chain([IVec3::Y, IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z].map(|d| pillar + d)) {
                    s.world.activity.wake(p);
                }
                // Fracture-quota peaks cover this collapse only (deterministic counts, report only).
                crate::simulation::rigid::fracture::reset_rigid_fracture_quota_peaks();
                let mut times_ms = Vec::with_capacity(ticks as usize);
                let (mut peak_contacts, mut peak_bodies, mut asleep_tick) = (0u64, 0u64, None::<u32>);
                for t in 1..=ticks {
                    let started = std::time::Instant::now();
                    s.advance(1);
                    times_ms.push(started.elapsed().as_secs_f64() * 1000.0);
                    let c = crate::simulation::rigid::counters();
                    peak_contacts = peak_contacts.max(c.contacts);
                    peak_bodies = peak_bodies.max(c.bodies);
                    if peak_bodies > 0 && c.awake == 0 && asleep_tick.is_none() { asleep_tick = Some(t); }
                    if c.awake > 0 { asleep_tick = None; }
                    if s.sim.authority_error.is_some() { break; }
                }
                times_ms.sort_by(|a, b| a.total_cmp(b));
                let pct = |q: f64| times_ms.get(((times_ms.len() as f64 - 1.0) * q).round().max(0.0) as usize).copied().unwrap_or(0.0);
                let end = crate::simulation::rigid::counters();
                let asleep = asleep_tick.map_or("none".to_string(), |t| t.to_string());
                eprintln!("[rigid-collapse] step {index}: size={n} ticks={ticks} bodies={} peak_bodies={peak_bodies} awake_end={} asleep_tick={asleep} peak_contacts={peak_contacts} flood_skips={} stagger={} warm={} near_first={} step_ms_p50={:.3} p95={:.3} max={:.3} contact_budget={} far_sleep_last={} state_hash={:016x}",
                    end.bodies, end.awake, end.flood_checks_skipped, crate::simulation::rigid::sleep_flood_stagger_enabled(),
                    crate::simulation::rigid::contact::warm_probe().0, s.world.sandbox.rigid_near_first,
                    pct(0.5), pct(0.95), times_ms.last().copied().unwrap_or(0.0),
                    // `--rigid-contact-budget` replay check: equal hashes across repeated runs.
                    crate::simulation::rigid::rigid_contact_budget_enabled(),
                    crate::simulation::rigid::rigid_far_sleep_bodies(),
                    crate::simulation::rigid::rigid_state_hash(&s.world.sandbox.bodies));
                // `--rigid-far-sleep` metrics (printed only when the switch is on): active vs
                // sleeping bodies, far settle sleeps and rigid step microseconds.
                if crate::simulation::rigid::rigid_far_sleep_enabled() {
                    let (far_last, far_total) = crate::simulation::rigid::rigid_far_settle_sleeps();
                    let (us_last, us_peak) = crate::simulation::rigid::rigid_tick_us();
                    eprintln!("[rigid-far-sleep] step {index}: active={} sleeping={} far_sleeps_last={far_last} far_sleeps_total={far_total} step_us_last={us_last} step_us_peak={us_peak}",
                        end.awake, end.rigid_sleeping_count);
                }
                // `--rigid-fracture-quota` telemetry: per-tick checks/deferred peaks, queue drain
                // state and the rigid step wall time (us, report only). Quota 0 = the old path.
                let fx_quota = crate::simulation::rigid::fracture::rigid_fracture_quota();
                let (fx_peak, fx_def_peak, fx_ticks) = crate::simulation::rigid::fracture::rigid_fracture_quota_peaks();
                let fx_queue = crate::simulation::rigid::fracture::budget_report();
                let (step_us_last, step_us_peak) = crate::simulation::rigid::rigid_tick_us();
                eprintln!("[rigid-fracture-quota] step {index}: quota={fx_quota} fracture_checks_peak={fx_peak} fracture_deferred_peak={fx_def_peak} quota_ticks={fx_ticks} queued_end={} wait_peak={} drained={} rigid_step_us_last={step_us_last} rigid_step_us_peak={step_us_peak}",
                    fx_queue.queued, fx_queue.wait_peak, fx_queue.queued == 0);
                if fx_quota > 0 && fx_peak > fx_quota {
                    failures.push(format!("step {index}: fracture checks peaked at {fx_peak} per tick, above the quota {fx_quota}"));
                }
                // First drop without overrides is the baseline; later drops print deltas against it
                // on one `[rigid-compare]` line (report only, never fed back).
                static RIGID_BASELINE: std::sync::Mutex<Option<(f64, f64, Option<u32>, u64)>> = std::sync::Mutex::new(None);
                let overridden = stagger.is_some() || near_first.is_some() || warm.is_some();
                if let Ok(mut base) = RIGID_BASELINE.lock() {
                    let max_ms = times_ms.last().copied().unwrap_or(0.0);
                    match (*base, overridden) {
                        (None, false) => *base = Some((pct(0.95), max_ms, asleep_tick, peak_contacts)),
                        (Some((b95, bmax, basleep, bcontacts)), true) => {
                            let ratio = |v: f64, b: f64| if b > 0.0 { v / b } else { 0.0 };
                            let asleep_delta = match (asleep_tick, basleep) {
                                (Some(a), Some(b)) => (i64::from(a) - i64::from(b)).to_string(),
                                _ => "none".to_string(),
                            };
                            eprintln!("[rigid-compare] step {index}: stagger={} warm={} near_first={} p95_ratio={:.3} max_ratio={:.3} asleep_delta={asleep_delta} contacts_delta={}",
                                crate::simulation::rigid::sleep_flood_stagger_enabled(),
                                crate::simulation::rigid::contact::warm_probe().0, s.world.sandbox.rigid_near_first,
                                ratio(pct(0.95), b95), ratio(max_ms, bmax), peak_contacts as i64 - bcontacts as i64);
                        }
                        _ => {}
                    }
                }
                if stagger.is_some() { crate::simulation::rigid::set_sleep_flood_stagger(prev_stagger); }
                if near_first.is_some() { s.world.sandbox.rigid_near_first = prev_near; }
                if warm.is_some() { crate::simulation::rigid::contact::set_warm_override(None); }
                if peak_bodies == 0 {
                    failures.push(format!("step {index}: rigid collapse spawned no bodies"));
                } else if asleep_tick.is_none_or(|t| t > *expect_asleep_by) {
                    // Name up to four awake bodies (cells, settle, speed, spin, low cell,
                    // submerged) so the failure says what kept the pile awake.
                    let awake: Vec<String> = s.world.sandbox.bodies.iter()
                        .filter(|b| b.settle_time < 0.9).take(4)
                        .map(|b| format!("cells={} settle={:.2} v={:.3} w={:.3} low_y={} wet={}",
                            b.occupied.len(), b.settle_time, b.velocity.length(), b.angular.length(),
                            b.occupied.iter().map(|(p, _)| p.y).min().unwrap_or(0), b.was_submerged))
                        .collect();
                    failures.push(format!("step {index}: rigid bodies not asleep by tick {expect_asleep_by} (asleep_tick={asleep} bodies={} awake_end={} awake=[{}])",
                        end.bodies, end.awake, awake.join("; ")));
                }
            }
            Step::ReloadMaterials { expect_accepted } => {
                let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/materials.ron");
                let before = engine_content::material_table_revision();
                let started = std::time::Instant::now();
                let result = engine_content::reload_material_table(&path);
                // Refresh the lock-free thermal slots from the live table in place, so the
                // next fixed step melts and conducts with the new rows (no restart).
                let thermal = result.as_ref().ok()
                    .map(|_| crate::simulation::heat::reload_from_defs(&engine_content::material_table_live()));
                let accepted = result.is_ok() && !matches!(thermal, Some(Err(_)));
                let thermal_note = match &thermal {
                    Some(Ok(n)) => format!("thermal_slots_changed={n} thermal_slot_count={} thermal_generation={} ice_melt_c={:?}",
                        crate::simulation::heat::slot_count(),
                        crate::simulation::heat::table_generation(),
                        crate::simulation::heat::of(crate::world::BlockId::Ice).melt_c),
                    Some(Err(e)) => format!("thermal_rejected={e}"),
                    None => String::new(),
                };
                let reload_ms = started.elapsed().as_secs_f64() * 1000.0;
                match &result {
                    Ok((revision, count)) => eprintln!(
                        "[reload-materials] accepted reload_ms={reload_ms:.3} material_count={count} revision={before}->{revision} {thermal_note}"),
                    Err(error) => eprintln!(
                        "[reload-materials] rejected material_count={} revision={before} error={error}",
                        engine_content::material_table_live().len()),
                }
                if expect_accepted.is_some_and(|want| want != accepted) {
                    failures.push(format!("step {index}: reload-materials accepted={accepted}, expected the opposite"));
                }
            }
            Step::MeasureMelt { at, size, ticks, expect_melted_by, edit_enrol, convection, expect_ambient_c, set_ambient_c, ambient_melt } => {
                // A flat climate replaces the current one for this step only; sync keeps it
                // flat on Superflat and re-samples terrain worlds on the next step.
                let prev_climate = set_ambient_c.filter(|c| c.is_finite()).map(|c| {
                    let mut flat = crate::simulation::climate::Climate::flat(c.clamp(-80.0, 80.0));
                    flat.set_time_of_day(s.world.sandbox.climate.time_of_day());
                    flat.set_day_index(s.world.sandbox.climate.day_index());
                    std::mem::replace(&mut s.world.sandbox.climate, flat)
                });
                let prev_enrol = crate::simulation::warm_ice_edit_enrol();
                if let Some(on) = edit_enrol { crate::simulation::set_warm_ice_edit_enrol(*on); }
                let prev_convection = crate::simulation::heat::thermal_convection_enabled();
                if let Some(on) = convection { crate::simulation::heat::set_thermal_convection(*on); }
                let prev_ambient_melt = crate::simulation::heat::ambient_melt_enabled();
                if let Some(on) = ambient_melt { crate::simulation::heat::set_ambient_melt(*on); }
                let (amb_t0, amb_m0) = crate::simulation::heat::ambient_melt_counters();
                let base = s.feet() + IVec3::from(*at);
                let n = i32::from((*size).clamp(1, 4));
                let ambient_c = s.world.sandbox.climate.ambient_c(base);
                let ticks = (*ticks).min(120 * 600);
                let edit_before = crate::simulation::warm_ice_counters().2;
                let mut cube = Vec::new();
                for y in 0..n { for z in 0..n { for x in 0..n {
                    let p = base + IVec3::new(x, y, z);
                    s.world.set(p, BlockId::Ice);
                    cube.push(p);
                }}}
                let mut solid = vec![true; cube.len()];
                let (mut melted, mut first, mut last) = (0u32, None::<u32>, None::<u32>);
                // Carry the frame group so `FrameSteps` > 1 shares one budget per group, as the
                // window does; melt ticks stay per 120 Hz step (the thermal quota is tick-keyed).
                let (mut frame_budget, mut in_frame) = (None::<Budget>, 0u8);
                for t in 1..=ticks {
                    s.advance_grouped(1, &mut frame_budget, &mut in_frame);
                    for (i, &p) in cube.iter().enumerate() {
                        if solid.get(i).copied().unwrap_or(false) && s.world.get(p) != BlockId::Ice {
                            if let Some(c) = solid.get_mut(i) { *c = false; }
                            melted += 1;
                            first.get_or_insert(t);
                            last = Some(t);
                        }
                    }
                    if melted as usize == cube.len() || s.sim.authority_error.is_some() { break; }
                }
                let edit_enrolled = crate::simulation::warm_ice_counters().2.saturating_sub(edit_before);
                let front_enrolled = crate::simulation::warm_ice_counters().3;
                eprintln!("[ice-melt] step {index}: melt_front_enrol={} front_enrolled_total={front_enrolled}",
                    crate::simulation::melt_front_enrol());
                let on = crate::simulation::warm_ice_edit_enrol();
                if edit_enrol.is_some() { crate::simulation::set_warm_ice_edit_enrol(prev_enrol); }
                let conv = crate::simulation::heat::thermal_convection_enabled();
                if convection.is_some() { crate::simulation::heat::set_thermal_convection(prev_convection); }
                let amb_on = crate::simulation::heat::ambient_melt_enabled();
                let (amb_t1, amb_m1) = crate::simulation::heat::ambient_melt_counters();
                if ambient_melt.is_some() { crate::simulation::heat::set_ambient_melt(prev_ambient_melt); }
                eprintln!("[ice-melt] step {index}: ambient_melt={amb_on} ambient_gain_ticks={} ambient_melted={}",
                    amb_t1.wrapping_sub(amb_t0), amb_m1.wrapping_sub(amb_m0));
                if let Some(prev) = prev_climate { s.world.sandbox.climate = prev; }
                if let Ok(mut g) = MELT_RESULTS.lock() { g.push((melted, first, last)); }
                MELT_QUOTA.store(crate::simulation::thermal_cell_quota(), std::sync::atomic::Ordering::Relaxed);
                let show = |v: Option<u32>| v.map_or("none".to_string(), |t| t.to_string());
                eprintln!("[ice-melt] step {index}: size={n} cells={} melted={melted} first_melt_tick={} last_melt_tick={} edit_enrol={on} edit_enrolled={edit_enrolled} convection={conv} ticks={ticks} frame_steps={} thermal_cell_quota={} ambient_c={ambient_c:.2}",
                    cube.len(), show(first), show(last), s.frame_steps, crate::simulation::thermal_cell_quota());
                if let Some(want) = expect_ambient_c {
                    if !ambient_c.is_finite() || (ambient_c - *want).abs() > 0.5 {
                        failures.push(format!("step {index}: ambient {ambient_c:.2} C, expected {want} C"));
                    }
                }
                if let Some(by) = expect_melted_by {
                    if (melted as usize) < cube.len() || last.is_some_and(|t| t > *by) {
                        failures.push(format!("step {index}: ice not melted by tick {by} (melted={melted}/{} last_melt_tick={})", cube.len(), show(last)));
                    }
                }
            }
            Step::BuildAt { at, slot } => {
                let region = s.sim.cpu_region.as_mut().ok_or("BuildAt requires --ca-cpu-region")?;
                let receipt = region.place_owned(&mut s.world, s.ticks, IVec3::from(*at), *slot)
                    .map_err(|e| format!("step {index}: {e}"))?;
                eprintln!("[ca-owned] placement sequence={}", receipt.sequence);
            }
            Step::MineAt { at } => {
                let region = s.sim.cpu_region.as_mut().ok_or("MineAt requires --ca-cpu-region")?;
                let receipt = region.mine_owned(&s.world, s.ticks, IVec3::from(*at))
                    .map_err(|e| format!("step {index}: {e}"))?;
                eprintln!("[ca-owned] mining sequence={}", receipt.sequence);
            }
            Step::SelectSlot { slot } => {
                if *slot >= crate::world::inventory::HOTBAR_SLOTS { return Err("invalid hotbar slot".into()); }
                s.sim.cpu_region.as_mut().ok_or("SelectSlot requires cellular authority")?.tool_slot = *slot;
            }
            Step::Aim { yaw, pitch } => {
                if !yaw.is_finite() || !pitch.is_finite() || pitch.abs() > 1.54 {
                    return Err("invalid aim angles".into());
                }
                s.player.yaw = *yaw;
                s.player.pitch = *pitch;
            }
            Step::Water64 { at, volume } => {
                let region = s.sim.cpu_region.as_mut().ok_or("Water64 requires --ca-cpu-region")?;
                let cell = if *volume == 0 { engine_sim::Cell::EMPTY } else {
                    engine_sim::Cell { volume: *volume, ..engine_sim::Cell::filled(BlockId::Water as u8) }
                };
                let receipt = region.submit(s.ticks, IVec3::from(*at), cell).map_err(|e| format!("step {index}: {e}"))?;
                eprintln!("[ca-accepted] sequence={} player_tick={} earliest_ca_tick={}",
                    receipt.sequence, receipt.submitted_player_tick, receipt.earliest_ca_tick);
            }
            Step::InspectCell { at } => {
                let view = s.world.ca_view.as_ref().ok_or("InspectCell requires --ca-cpu-region")?;
                let cell = view.cell(IVec3::from(*at)).ok_or("cell outside CPU region and halo")?;
                eprintln!("[ca-cell] published_tick={} at={at:?} cell={cell:?}", view.tick);
            }
            Step::Teleport { to } => {
                s.player.pos = Vec3::from(*to);
                s.player.precise_pos = s.player.pos.as_dvec3();
                s.player.vel = Vec3::ZERO;
            }
            Step::Expect(check) => {
                if let Some(message) = evaluate(&s, check) {
                    // StepTime reads wall clock only (the step itself runs under Budget::UNBOUNDED), so
                    // by default it is report-only: the outcome stays a function of the inputs. The
                    // `step_time` JSON block still carries p95/over_budget; set
                    // the `--strict-step-time` CLI flag to make it a failure again.
                    let timing_only = matches!(check, Check::StepTime { .. }) && !strict_step_time();
                    if timing_only {
                        eprintln!("[step-time] advisory (not a failure; --strict-step-time gates): step {index}: {message}");
                    } else {
                        failures.push(format!("step {index}: {message}"));
                    }
                }
            }
            Step::MeshRing { radius, coarse, shrink_slack } => {
                if let Some(on) = shrink_slack {
                    crate::mesh::set_shrink_slack_override(*on);
                }
                let (_, _, _, slack_before) = crate::mesh::built_mesh_memory();
                let reclaimed_before = crate::mesh::shrink_slack_reclaimed_bytes();
                let memory_before = report_mesh_memory().then(crate::mesh::mesh_memory_snapshot);
                // Same flag: streaming backlog before the pass (read-only counts).
                let backlog_json = |s: &Session| format!(
                    "{{\"resident_chunks\":{},\"dirty_regions\":{},\"pending_regions\":{},\"mesh_backlog\":{},\"upload_pending\":{}}}",
                    s.world.chunks.len(), s.world.regions.dirty_count(), s.world.regions.pending(),
                    crate::render::streaming_snapshot().backlog, crate::render::upload_frames().pending);
                let backlog_before = memory_before.as_ref().map(|_| backlog_json(&*s));
                let r = i32::from(*radius);
                let centre = crate::world::chunk_coord_from_world_block(s.feet());
                let mut coords = Vec::new();
                for z in -r..=r { for x in -r..=r { for y in -1..=1 {
                    coords.push(centre + IVec3::new(x, y, z));
                } } }
                let cfg = s.world.sample_config();
                let started = std::time::Instant::now();
                let mut chunk_ms = Vec::with_capacity(coords.len());
                let mut chunk_bytes = Vec::with_capacity(coords.len());
                let measured = crate::mesh::measure_sized(&cfg, &coords, *coarse, &mut chunk_ms, &mut chunk_bytes);
                let ms = started.elapsed().as_secs_f64() * 1000.0;
                let (p50, p95, max) = mesh_ms_stats(&chunk_ms);
                let per_s = if ms > 0.0 { measured.chunks as f64 * 1000.0 / ms } else { 0.0 };
                eprintln!("[mesh-ring] radius={radius} coarse={coarse} {measured:?} ms={ms:.3} ms_p50={p50:.3} ms_p95={p95:.3} ms_max={max:.3} chunks_per_s={per_s:.1}");
                {
                    // Report-only: built slack and shrink reclaim during this ring,
                    // plus the cumulative build-time histogram quantiles.
                    let (_, _, _, slack_after) = crate::mesh::built_mesh_memory();
                    let reclaimed = crate::mesh::shrink_slack_reclaimed_bytes().saturating_sub(reclaimed_before);
                    let (build_p50, build_p95, _, _) = crate::mesh::built_mesh_quantiles();
                    eprintln!(
                        "[mesh-ring-slack] shrink_slack={} slack_bytes={} slack_reclaimed_bytes={reclaimed} build_us_p50={build_p50} build_us_p95={build_p95}",
                        crate::mesh::shrink_slack_enabled(),
                        slack_after.saturating_sub(slack_before),
                    );
                }
                let vs = crate::render::render_distance_settings();
                let prior = if *coarse { s.latest_coarse_mesh } else { s.latest_fine_mesh };
                let snap = MeshRingSnap {
                    taken_at: (i64::from(vs.view_distance_chunks), i64::from(vs.lod_start_chunks)),
                    previous: prior.map(|p| (p.bytes_per_chunk(), p.chunks, p.taken_at.0, p.taken_at.1)),
                    radius: *radius,
                    chunks: measured.chunks,
                    triangles: measured.triangles,
                    bytes: measured.vertex_bytes + measured.index_bytes,
                    vertex_bytes: measured.vertex_bytes,
                    index_bytes: measured.index_bytes,
                    spread: crate::mesh::byte_spread(&mut chunk_bytes),
                };
                // `--report-mesh-memory`: build bytes added by this pass alone (read-only).
                if let (Some(before), Some(backlog_before)) = (memory_before, backlog_before) {
                    let delta = crate::mesh::mesh_memory_snapshot().since(&before);
                    let backlog_after = backlog_json(&*s);
                    s.mesh_ring_memory.push(format!(
                        "{{\"step\":{index},\"radius\":{radius},\"coarse\":{coarse},\"chunks\":{},\"bytes\":{},\"bytes_per_chunk\":{},\"build\":{},\"backlog_before\":{backlog_before},\"backlog_after\":{backlog_after}}}",
                        snap.chunks, snap.bytes, snap.bytes.checked_div(snap.chunks).unwrap_or(0), delta.json()));
                }
                if *coarse {
                    s.latest_coarse_mesh = Some(snap);
                } else {
                    s.latest_fine_mesh = Some(snap);
                }
                s.mesh_rings.push((measured, ms, chunk_ms));
            }
            Step::MeasureTravel { direction, crossings, radius, coarse, expect_entered, near_fine_first } => {
                let (dx, dz) = (direction[0].clamp(-1, 1), direction[1].clamp(-1, 1));
                if dx == 0 && dz == 0 { return Err(format!("step {index}: MeasureTravel direction is zero")); }
                if *crossings > 32 || *radius > 8 { return Err(format!("step {index}: MeasureTravel crossings<=32, radius<=8")); }
                let r = i32::from(*radius);
                let start = crate::world::chunk_coord_from_world_block(s.feet());
                let cfg = s.world.sample_config();
                let (mut entered, mut tris, mut bytes) = (0u64, 0u64, 0u64);
                let mut crossing_ms = Vec::new();
                let mut all_ms = 0.0f64;
                let voxel_m = cfg.voxel_meters();
                let (mut near_peak, mut near_crossings, mut mesh_jobs) = (0usize, 0u32, 0u64);
                for c in 1..=i32::from(*crossings) {
                    let (ox, oz) = (start.x + dx * (c - 1), start.z + dz * (c - 1));
                    let (nx, nz) = (start.x + dx * c, start.z + dz * c);
                    let mut coords = Vec::new();
                    for z in -r..=r { for x in -r..=r {
                        let (cx, cz) = (nx + x, nz + z);
                        if (cx - ox).abs() <= r && (cz - oz).abs() <= r { continue; }
                        for y in -1..=1 { coords.push(IVec3::new(cx, start.y + y, cz)); }
                    } }
                    let started = std::time::Instant::now();
                    let mut chunk_ms = Vec::with_capacity(coords.len());
                    // Coarse chunks whose nearest point is within 64 m of the player's chunk.
                    let here = IVec3::new(nx, start.y, nz);
                    let (near, far): (Vec<IVec3>, Vec<IVec3>) = coords.iter().copied().partition(|q| {
                        *coarse && crate::render::chunk_within_m(here, *q, voxel_m, crate::render::NEAR_FINE_RADIUS_M)
                    });
                    let near_coarse = if *near_fine_first { 0 } else { near.len() };
                    near_peak = near_peak.max(near_coarse);
                    near_crossings += u32::from(near_coarse > 0);
                    let mut m = crate::mesh::measure(&cfg, &far, *coarse, &mut chunk_ms);
                    let n = crate::mesh::measure(&cfg, &near, *coarse && !*near_fine_first, &mut chunk_ms);
                    m.triangles += n.triangles;
                    m.vertex_bytes += n.vertex_bytes;
                    m.index_bytes += n.index_bytes;
                    mesh_jobs += coords.len() as u64;
                    let ms = started.elapsed().as_secs_f64() * 1000.0;
                    entered += (coords.len() / 3) as u64;
                    tris += m.triangles as u64;
                    bytes += (m.vertex_bytes + m.index_bytes) as u64;
                    all_ms += ms;
                    crossing_ms.push(ms);
                }
                let (p50, p95, _) = mesh_ms_stats(&crossing_ms);
                let per_s = if all_ms > 0.0 { entered as f64 * 1000.0 / all_ms } else { 0.0 };
                eprintln!("[travel] radius={radius} coarse={coarse} crossings={crossings} entered_chunks_total={entered} triangles={tris} bytes={bytes} ms_p50={p50:.3} ms_p95={p95:.3} chunks_per_s={per_s:.1} near_fine_first={near_fine_first} mesh_jobs={mesh_jobs} coarse_within_64m_peak={near_peak} coarse_within_64m_crossings={near_crossings}");
                s.travel_json = Some(format!("{{\"entered_chunks_total\":{entered},\"triangles\":{tris},\"bytes\":{bytes},\"ms_p50\":{p50:.3},\"ms_p95\":{p95:.3},\"chunks_per_s\":{per_s:.1},\"mesh_jobs\":{mesh_jobs},\"coarse_within_64m_peak\":{near_peak},\"coarse_within_64m_crossings\":{near_crossings}}}"));
                if let Some(want) = expect_entered && u64::from(*want) != entered {
                    failures.push(format!("step {index}: travel entered {entered} columns, expected {want}"));
                }
            }
            Step::ChunkMemory { radius } => {
                if *radius > 8 { return Err(format!("step {index}: ChunkMemory radius {radius} exceeds 8")); }
                let centre = crate::world::chunk_coord_from_world_block(s.feet());
                let (chunks, bytes, edited_chunks, max_chunk_bytes) = crate::world::ring_chunk_memory(&s.world, centre, *radius);
                let vs = crate::render::render_distance_settings();
                let previous = s.chunk_memory.as_ref().map(|p| {
                    let (view, lod) = p.taken_at.unwrap_or((i64::from(vs.view_distance_chunks), i64::from(vs.lod_start_chunks)));
                    (p.bytes_per_chunk(), p.chunks, view, lod)
                });
                let previous_spread = s.chunk_memory.as_ref().map(|p| (p.edited_chunks, p.p95, p.max));
                let m = ChunkMemory { chunks, bytes, edited_chunks, max_chunk_bytes, previous, previous_spread,
                    taken_at: Some((i64::from(vs.view_distance_chunks), i64::from(vs.lod_start_chunks))), ..ChunkMemory::default() }
                    .with_spread(&s.world.resident_chunk_stats(centre, *radius));
                eprintln!("[chunk-memory] radius={radius} {m:?} bytes_per_chunk={}", m.bytes_per_chunk());
                s.chunk_memory = Some(m);
            }
            Step::SurfaceCapture { radius_m, bedrock, ignore, generated } => {
                if *radius_m > 64 { return Err(format!("step {index}: SurfaceCapture radius_m {radius_m} exceeds 64")); }
                let resolve = |names: &[String]| -> Result<Vec<BlockId>, String> {
                    names.iter().map(|n| block_by_name(n).ok_or_else(|| format!("step {index}: unknown block `{n}`"))).collect()
                };
                let (bedrock, ignore) = (resolve(bedrock)?, resolve(ignore)?);
                let cell_m = s.world.voxel_scale.meters();
                let mut radius_cells = (f32::from(*radius_m) / cell_m.max(1e-3)).floor() as i32;
                if *generated { radius_cells = radius_cells.min(96); }
                let world = &s.world;
                let generated = *generated;
                let read = |p: IVec3| if generated { Some(world.get(p)) } else { world.resident_block(p) };
                let cap = crate::mesh::surface_capture(&read, s.feet(), radius_cells, &bedrock, &ignore);
                eprintln!("[surface] radius_m={radius_m} columns={} unloaded={} riser_milli={} bedrock_beds={} bedrock_level_runs={} bedrock_max_run={} duplex_horses={} monocline_flexure={} soft_recess={} crestal_grabens={} triangle_zone={} oblique_ramps={}",
                    cap.columns, cap.unloaded, cap.riser_milli(), cap.bedrock_beds, cap.bedrock_level_runs, cap.bedrock_max_run,
                    engine_worldgen::planetary::tilted_duplex_horses_on(),
                    engine_worldgen::planetary::tilted_monocline_flexure_on(),
                    engine_worldgen::planetary::tilted_soft_recess_on(),
                    engine_worldgen::planetary::tilted_crestal_grabens_on(),
                    engine_worldgen::planetary::tilted_triangle_zone_on(),
                    engine_worldgen::planetary::tilted_oblique_ramps_on());
                s.surface_json = Some(cap.json());
            }
            Step::MeasureCheckpoint { expect_equal, advance_ticks } => {
                let dir = s.world.regions.view.root.parent().and_then(std::path::Path::parent)
                    .map(std::path::Path::to_path_buf)
                    .unwrap_or_else(|| std::path::Path::new("target").join("axiom-dev").join("checkpoint-measure"));
                let checkpoints_dir = s.world.regions.view.root.join("checkpoints");
                let clean_checkpoint = || {
                    for name in ["simulation.vxs", "simulation.prev.vxs", ".checkpoint-lock"] {
                        let _ = std::fs::remove_file(dir.join(name));
                    }
                    let _ = std::fs::remove_dir_all(&checkpoints_dir);
                };
                clean_checkpoint();
                if s.sim.cpu_region.is_none() {
                    // Exact sessions need cellular authority: import a region at the world origin.
                    // Start its clock at the session tick so the checkpoint follows a completed step.
                    let region = cpu_region::Region::import_at(&s.world, glam::IVec3::ZERO, s.sim.player_tick.0)
                        .map_err(|e| format!("step {index}: MeasureCheckpoint region import failed: {e}"))?;
                    s.world.publish_ca_view(region.published.clone(), &mut s.dirty_blocks, &mut s.dirty_chunks);
                    region.publish_reservations(&mut s.world);
                    s.sim.cpu_region = Some(region);
                }
                let t0 = std::time::Instant::now();
                let written = crate::world::storage::session::save(&dir, &mut s.world, &s.player, &s.day_night, &s.sim, &s.input)
                    .map_err(|e| format!("step {index}: MeasureCheckpoint save failed: {e:#}"))?;
                let write_ms = t0.elapsed().as_secs_f64() * 1000.0;
                if !written { return Err(format!("step {index}: MeasureCheckpoint save deferred")); }
                let mut bytes = 0u64;
                let mut stack = vec![dir.clone()];
                while let Some(d) = stack.pop() {
                    let Ok(rd) = std::fs::read_dir(&d) else { continue };
                    for e in rd.flatten() {
                        match e.metadata() { Ok(m) if m.is_dir() => stack.push(e.path()), Ok(m) => bytes += m.len(), Err(_) => {} }
                    }
                }
                let t1 = std::time::Instant::now();
                let mut loaded = Session::load_exact(&dir).map_err(|e| format!("step {index}: MeasureCheckpoint load failed: {e}"))?;
                let read_ms = t1.elapsed().as_secs_f64() * 1000.0;
                let cold = s.world.ca_view.is_some();
                let (_, before) = s.hash_sections(cold)?;
                let (_, after) = loaded.hash_sections(cold)?;
                let differing: Vec<&'static str> = TRACE_SECTIONS.iter().zip(before.iter().zip(after.iter()))
                    .filter(|(_, (x, y))| x != y).map(|(name, _)| *name).collect();
                // Resume check: advance both sessions in lockstep, compare per tick in TRACE_SECTIONS order.
                let resume_ticks = (*advance_ticks).min(1 << 12);
                let mut resume_diverge: Option<(u32, &'static str)> = None;
                for tick in 1..=resume_ticks {
                    s.advance(1);
                    loaded.advance(1);
                    let (_, a) = s.hash_sections(cold)?;
                    let (_, b) = loaded.hash_sections(cold)?;
                    if let Some((name, _)) = TRACE_SECTIONS.iter().zip(a.iter().zip(b.iter())).find(|(_, (x, y))| x != y) {
                        resume_diverge = Some((tick, *name));
                        break;
                    }
                }
                clean_checkpoint();
                eprintln!("[checkpoint-measure] bytes={bytes} sections_total={} sections_equal={} differing={differing:?} write_ms={write_ms:.3} read_ms={read_ms:.3} resume_ticks={resume_ticks} resume_diverge={resume_diverge:?}",
                    TRACE_SECTIONS.len(), TRACE_SECTIONS.len() - differing.len());
                let names = differing.iter().map(|n| format!("\"{n}\"")).collect::<Vec<_>>().join(",");
                let resume = if resume_ticks == 0 { String::new() } else {
                    match resume_diverge {
                        Some((t, sec)) => format!(",\"resume_ticks\":{resume_ticks},\"resume_first_diverge\":{t},\"resume_section\":\"{sec}\""),
                        None => format!(",\"resume_ticks\":{resume_ticks},\"resume_first_diverge\":null,\"resume_section\":null"),
                    }
                };
                s.checkpoint_json = Some(format!("{{\"bytes\":{bytes},\"sections_total\":{},\"sections_equal\":{},\"differing\":[{names}],\"write_ms\":{write_ms:.3},\"read_ms\":{read_ms:.3}{resume}}}",
                    TRACE_SECTIONS.len(), TRACE_SECTIONS.len() - differing.len()));
                if *expect_equal && !differing.is_empty() {
                    return Err(format!("step {index}: MeasureCheckpoint sections differ after load: {differing:?}"));
                }
                if *expect_equal {
                    if let Some((t, sec)) = resume_diverge {
                        return Err(format!("step {index}: MeasureCheckpoint resume diverged at tick {t} in section {sec}"));
                    }
                }
            }
            Step::RunMachine { kind, at, input_item, input_count, ticks, expect_output_item, expect_min } => {
                if *ticks > 1_000_000 { return Err(format!("step {index}: RunMachine ticks {ticks} exceeds 1000000")); }
                let def = crate::world::factory::MACHINES.iter().find(|d| format!("{:?}", d.kind) == *kind)
                    .ok_or_else(|| format!("step {index}: RunMachine unknown machine kind {kind}"))?;
                let names = engine_content::factory_resources::NAMES.as_slice();
                let find = |n: &str| names.iter().position(|x| *x == n)
                    .ok_or_else(|| format!("step {index}: RunMachine unknown item {n}"));
                let in_id = find(input_item)?;
                let out_id = find(expect_output_item)?;
                let size = crate::world::factory::step(&s.world);
                let node = crate::world::factory::fixture_place(&mut s.world, glam::IVec3::new(at[0], at[1], at[2]), def.kind)
                    .ok_or_else(|| format!("step {index}: RunMachine could not place {kind}"))?;
                node.input[in_id] = *input_count;
                for _ in 0..*ticks { s.world.factory.fixture_tick(1.0 / 120.0, size); }
                let produced: u32 = s.world.factory.nodes.values()
                    .filter(|n| n.kind == def.kind).map(|n| n.output[out_id]).sum();
                let pass = produced >= *expect_min;
                eprintln!("[run-machine] kind={kind} ticks={ticks} produced={produced} expected_min={expect_min} pass={pass}");
                s.machine_json = Some(format!("{{\"kind\":\"{kind}\",\"ticks\":{ticks},\"produced\":{produced},\"expected_min\":{expect_min},\"pass\":{pass}}}"));
                if !pass {
                    return Err(format!("step {index}: RunMachine {kind} produced {produced} {expect_output_item}, expected at least {expect_min}"));
                }
            }
            Step::MeasureSave { radius } => {
                if *radius > 16 { return Err(format!("step {index}: MeasureSave radius {radius} exceeds 16")); }
                let centre = crate::world::chunk_coord_from_world_block(s.feet());
                let root = std::path::Path::new("target").join("axiom-dev").join("save-measure")
                    .join(format!("run-{}", std::process::id()));
                let m = s.world.measure_save_round_trip(&root, centre, *radius)
                    .map_err(|e| format!("step {index}: MeasureSave failed: {e:#}"))?;
                let _ = std::fs::remove_dir_all(&root);
                let per = if m.chunks == 0 { 0 } else { m.bytes / m.chunks };
                eprintln!(
                    "[save-measure] radius={radius} chunks={} bytes={} bytes_per_chunk={per} write_ms_p50={:.3} write_ms_p95={:.3} read_ms_p50={:.3} read_ms_p95={:.3} hash_before={:016x} hash_after={:016x} hash_equal={}",
                    m.chunks, m.bytes, m.io.write_ms_p50, m.io.write_ms_p95, m.io.read_ms_p50, m.io.read_ms_p95,
                    m.hash_before, m.hash_after, m.hash_before == m.hash_after
                );
                s.save_json = Some(format!("{{\"chunks\":{},\"bytes\":{},\"bytes_per_chunk\":{per},\"write_ms_p50\":{:.3},\"write_ms_p95\":{:.3},\"read_ms_p50\":{:.3},\"read_ms_p95\":{:.3},\"hash_equal\":{}}}",
                    m.chunks, m.bytes, m.io.write_ms_p50, m.io.write_ms_p95, m.io.read_ms_p50, m.io.read_ms_p95, m.hash_before == m.hash_after));
                s.save = Some(m);
            }
            Step::MeasureEdits { count, radius } => {
                if *count > MAX_MEASURE_EDITS { return Err(format!("step {index}: MeasureEdits count {count} exceeds {MAX_MEASURE_EDITS}")); }
                if *radius > MAX_MEASURE_EDITS_RADIUS { return Err(format!("step {index}: MeasureEdits radius {radius} exceeds {MAX_MEASURE_EDITS_RADIUS}")); }
                let feet = s.feet();
                let mut dirty: HashSet<IVec3> = HashSet::new();
                for i in 0..u32::from(*count) {
                    let at = measure_edit_cell(s.world.seed, i, *radius, feet);
                    s.world.set(at, BlockId::Stone);
                    crate::world::mark_chunk_and_neighbors_dirty(&mut dirty, at);
                }
                let mut coords: Vec<IVec3> = dirty.into_iter().collect();
                coords.sort_by_key(|c| (c.x, c.y, c.z));
                let cfg = s.world.sample_config();
                let mut chunk_ms = Vec::with_capacity(coords.len());
                let started = std::time::Instant::now();
                let _ = crate::mesh::measure(&cfg, &coords, false, &mut chunk_ms);
                let remesh_ms = started.elapsed().as_secs_f64() * 1000.0;
                let edits = u32::from(*count);
                let dirty_chunks = u32::try_from(coords.len()).unwrap_or(u32::MAX);
                let chunks_per_edit_milli = if edits == 0 { 0 } else {
                    u32::try_from(u64::from(dirty_chunks) * 1000 / u64::from(edits)).unwrap_or(u32::MAX)
                };
                let ms_per_edit = if edits == 0 { 0.0 } else { remesh_ms / f64::from(edits) };
                eprintln!("[edit-fanout] radius={radius} edits={edits} dirty_chunks={dirty_chunks} chunks_per_edit_milli={chunks_per_edit_milli} remesh_ms={remesh_ms:.3} ms_per_edit={ms_per_edit:.4}");
                s.edit_fanout_json = Some(format!("{{\"edits\":{edits},\"dirty_chunks\":{dirty_chunks},\"chunks_per_edit_milli\":{chunks_per_edit_milli},\"remesh_ms\":{remesh_ms:.3},\"ms_per_edit\":{ms_per_edit:.4}}}"));
                s.edit_fanout = Some(EditFanout { edits, dirty_chunks, chunks_per_edit_milli, remesh_ms });
            }
            Step::ThermalFarHalfRate { on } => {
                crate::simulation::set_thermal_far_half_rate(*on);
                eprintln!("[thermal-far] on={on} skips={}", crate::simulation::thermal_far_skips());
            }
            Step::MeasureStep { ticks } => {
                if *ticks > MAX_MEASURE_STEP_TICKS { return Err(format!("step {index}: MeasureStep ticks {ticks} exceeds {MAX_MEASURE_STEP_TICKS}")); }
                let cells_before = s.sim.work.cells_stepped;
                let mut ms = Vec::with_capacity(*ticks as usize);
                let mut work = PhaseWork::default();
                // One step at a time, each timed alone; under `FrameSteps(n > 1)` the frame group (one
                // shared `live_budget` per n steps) carries across steps as in `Advance`.
                let (mut frame_budget, mut in_frame) = (None, 0u8);
                for _ in 0..*ticks {
                    let before = s.sim.work;
                    let deferred_before = crate::simulation::catch_up_deferred();
                    let started = std::time::Instant::now();
                    s.advance_grouped(1, &mut frame_budget, &mut in_frame);
                    ms.push(started.elapsed().as_secs_f64() * 1000.0);
                    work.add(&before, &s.sim.work);
                    if crate::simulation::catch_up_deferred() > deferred_before {
                        work.cellular_deferred_ticks = work.cellular_deferred_ticks.saturating_add(1);
                    }
                    if s.sim.authority_error.is_some() { break; }
                }
                let mut m = StepTime::from_samples(ms, s.sim.work.cells_stepped.saturating_sub(cells_before));
                m.work = work;
                eprintln!("[step-time] steps={} p50_ms={:.4} p95_ms={:.4} max_ms={:.4} over_budget={} cells_stepped={} cells_per_ms={:.1}",
                    m.steps, m.p50_ms, m.p95_ms, m.max_ms, m.over_budget, m.cells_stepped, m.cells_per_ms);
                eprintln!("[step-work] steps={} frame_steps={} cellular_total={} cellular_max={} rigid_total={} rigid_max={} thermal_total={} thermal_max={} factory_total={} factory_max={} budget_exhausted_ticks={} cellular_deferred_ticks={} thermal_deferred_max={} thermal_cell_quota={}",
                    m.steps, s.frame_steps, m.cells_stepped, work.cells_max, work.bodies_total, work.bodies_max, work.thermal_total, work.thermal_max, work.factory_total, work.factory_max, work.budget_exhausted_ticks, work.cellular_deferred_ticks, work.thermal_deferred_max, crate::simulation::thermal_cell_quota());
                s.step_time = Some(m);
            }
            Step::MeasureGenerate { radius_chunks, passes, expect_digest, workers } => {
                if *radius_chunks > 8 { return Err(format!("step {index}: MeasureGenerate radius_chunks {radius_chunks} exceeds 8")); }
                if *passes > 8 { return Err(format!("step {index}: MeasureGenerate passes {passes} exceeds 8")); }
                let workers = (*workers).min(16);
                let r = i32::from(*radius_chunks);
                let centre = crate::world::chunk_coord_from_world_block(s.feet());
                let cfg = s.world.sample_config();
                let never = std::sync::atomic::AtomicBool::new(false);
                let mut best: Option<(Vec<f64>, u64, u64, u64)> = None;
                let mut best_wall = f64::INFINITY;
                for pass in 0..(*passes).max(1) {
                    let (mut samples, mut skipped, mut bytes) = (Vec::new(), 0u64, 0u64);
                    let mut content_hash: u64 = 0xcbf2_9ce4_8422_2325;
                    if workers > 0 {
                        let (wall, out) = generate_with_workers(&cfg, centre, r, workers, &never);
                        best_wall = best_wall.min(wall);
                        samples = out.samples;
                        skipped = out.skipped;
                        bytes = out.bytes;
                        content_hash = out.content_hash;
                    } else {
                    for x in -r..=r { for y in -r..=r { for z in -r..=r {
                        let started = std::time::Instant::now();
                        let terrain = engine_worldgen::generate_padded(&cfg, centre + IVec3::new(x, y, z), &never);
                        let ms = started.elapsed().as_secs_f64() * 1000.0;
                        match terrain {
                            Some(t) => {
                                samples.push(ms);
                                bytes += std::mem::size_of_val(t.blocks.as_slice()) as u64;
                                for b in &t.blocks {
                                    for byte in (*b as u16).to_le_bytes() {
                                        content_hash = (content_hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
                                    }
                                }
                            }
                            None => skipped += 1,
                        }
                    } } }
                    }
                    best = Some(match best.take() {
                        None => (samples, skipped, bytes, content_hash),
                        Some((prev, prev_skipped, prev_bytes, prev_hash)) => {
                            if prev_hash != content_hash || prev.len() != samples.len() || prev_skipped != skipped {
                                return Err(format!("step {index}: MeasureGenerate pass {pass} content {content_hash:016x} differs from {prev_hash:016x}"));
                            }
                            (prev.iter().zip(&samples).map(|(a, b)| a.min(*b)).collect(), prev_skipped, prev_bytes, prev_hash)
                        }
                    });
                }
                let (samples, skipped, bytes, content_hash) = best.unwrap_or_default();
                let mut m = GenerateMeasure::from_samples(*radius_chunks, samples, skipped, bytes, content_hash);
                if workers > 0 {
                    m.workers = workers;
                    m.wall_ms = if best_wall.is_finite() { best_wall } else { 0.0 };
                    // Digest check also covers a preceding serial (workers 0) step at this radius,
                    // so a scenario can prove the threaded path equals the original loop.
                    if let Some(p) = s.generate.as_ref().filter(|p| p.radius == *radius_chunks) && p.content_hash != content_hash {
                        return Err(format!("step {index}: MeasureGenerate digest {content_hash:016x} at {workers} workers differs from {:016x} at {} workers (0 = serial)", p.content_hash, p.workers));
                    }
                    let prev = s.generate.as_ref().filter(|p| p.radius == *radius_chunks && p.workers > 0);
                    m.base_rate = if workers == 1 { m.rate() } else { prev.map_or(0.0, |p| p.base_rate) };
                    m.sweep = prev.map(|p| p.sweep.clone()).unwrap_or_default();
                    if m.sweep.len() < 16 { m.sweep.push((workers, m.rate(), m.scaling_milli())); }
                }
                eprintln!("[measure-generate] digest={content_hash:016x} ms_total={:.3} p95_ms={:.3} {m:?}", m.ms_total, m.p95_ms);
                if let Some(want) = expect_digest && *want != content_hash {
                    return Err(format!("step {index}: MeasureGenerate digest {content_hash:016x}, expected {want:016x}"));
                }
                s.generate = Some(m);
            }
            Step::SleepStamps { on, cap } => {
                // Through the setter so off drops stale stamps (no wake gap spanning the
                // off time, e.g. the low_power_sleep reference) and on resets the counters.
                s.world.activity.stamp_cap = cap.unwrap_or(0);
                s.world.activity.set_sleep_stamps(*on);
            }
            Step::SimBudget { cells } => {
                s.sim.unit_budget = cells.map(|c| engine_core::time::UnitBudget {
                    quota: c.clamp(1, MAX_SIM_BUDGET_CELLS) as usize,
                });
            }
            Step::LowPower { on } => crate::simulation::apply_low_power(*on),
            Step::CountedDebt { on } => crate::simulation::set_counted_debt(*on),
            Step::TickClockedEdits { on } => crate::simulation::set_tick_clocked_edits(*on),
            Step::HashTrace { every, sections } => {
                s.trace.every = *every;
                s.trace.with_sections = *sections;
            }
            Step::SharkTrial { start, prey, ticks, expect_picked, expect_spans_match } => {
                match shark_trial(*start, prey, (*ticks).min(MAX_SHARK_TRIAL_TICKS), *expect_picked, *expect_spans_match) {
                    Ok((json, misses)) => {
                        failures.extend(misses.into_iter().map(|m| format!("step {index}: shark trial {m}")));
                        s.shark = Some(json);
                    }
                    Err(e) => {
                        failures.push(format!("step {index}: {e}"));
                        s.shark = Some("{\"ok\":false}".into());
                    }
                }
            }
            Step::TurretTrial { from, ammo, hostile_only, candidates, ticks } => {
                use crate::world::factory::turret::{trial, Candidate, Filter};
                let cands: Vec<Candidate> = candidates.iter()
                    .map(|(id, p, hostile)| Candidate { id: *id, pos: glam::IVec3::from_array(*p), hostile: *hostile })
                    .collect();
                let filter = if *hostile_only { Filter::HostileOnly } else { Filter::Any };
                match trial(glam::IVec3::from_array(*from), *ammo, filter, &cands, (*ticks).min(MAX_SHARK_TRIAL_TICKS)) {
                    Some((shots, left)) => {
                        let targets = shots.iter().map(|(_, id)| id.to_string()).collect::<Vec<_>>().join(",");
                        let first = shots.first().map_or("null".to_string(), |(t, _)| t.to_string());
                        s.controller.push(format!("{{\"shots\":{},\"targets\":[{targets}],\"ammo_left\":{left},\"first_tick\":{first}}}", shots.len()));
                    }
                    None => failures.push(format!("step {index}: turret.ron did not parse")),
                }
            }
            Step::ControllerProgram { name, ops, glyphs, slots, caps, runs, expect_end, expect_actions_total } => {
                let (json, last_end, actions_total) = controller_program(name, ops, glyphs, slots, caps.unwrap_or_default(), (*runs).min(MAX_SHARK_TRIAL_TICKS));
                if let Some(want) = expect_end {
                    if *want != last_end { failures.push(format!("step {index}: controller '{name}' ended {last_end}, expected {want}")); }
                }
                if let Some(want) = expect_actions_total {
                    if *want != actions_total { failures.push(format!("step {index}: controller '{name}' emitted {actions_total} actions, expected {want}")); }
                }
                s.controller.push(json);
            }
        }
        if let Some(error) = &s.sim.authority_error { return Err(error.clone()); }
        Ok(())
}

/// Run a controller VM program once per tick for `runs` ticks; returns the outcome JSON
/// (compile fault, or per run the actions and how the run ended). Deterministic.
fn controller_program(name: &str, ops: &[crate::simulation::controller_vm::Op], glyphs: &[Vec<u8>], slots: &[i64], caps: crate::simulation::controller_vm::Caps, runs: u32) -> (String, String, usize) {
    use crate::simulation::controller_vm::{compile, compile_glyphs, Outcome as VmOutcome, Snapshot, Vm};
    let name = name.replace(['"', '\\'], "'");
    let program = if !glyphs.is_empty() {
        match compile_glyphs(glyphs, &caps) {
            Ok(p) => p,
            Err(e) => return (format!("{{\"name\":\"{name}\",\"compile_fault\":\"{e:?}\",\"runs\":[]}}"), "CompileFault".into(), 0),
        }
    } else {
        match compile(ops, &caps) {
            Ok(p) => p,
            Err(f) => return (format!("{{\"name\":\"{name}\",\"compile_fault\":\"{f:?}\",\"runs\":[]}}"), "CompileFault".into(), 0),
        }
    };
    let snap = Snapshot { slots: slots.to_vec() };
    let mut vm = Vm::default();
    let mut out = Vec::new();
    let (mut actions_total, mut last_end) = (0usize, String::new());
    for _ in 0..runs {
        let end = vm.run(&program, &snap, &caps);
        actions_total += vm.actions.len();
        let actions = vm.actions.iter().map(|a| format!("[{},{},{}]", a.version, a.channel, a.value)).collect::<Vec<_>>().join(",");
        let (label, fault) = match end {
            VmOutcome::Faulted(f) => ("Faulted".to_string(), format!("\"{f:?}\"")),
            other => (format!("{other:?}"), "null".to_string()),
        };
        out.push(format!("{{\"end\":\"{label}\",\"fault\":{fault},\"actions\":[{actions}]}}"));
        last_end = label;
        if matches!(end, VmOutcome::Halted | VmOutcome::Faulted(_)) { break; }
    }
    let json = format!(
        "{{\"name\":\"{name}\",\"runs_done\":{},\"actions_total\":{actions_total},\"last_end\":\"{last_end}\",\"max_instructions\":{},\"runs\":[{}]}}",
        out.len(), caps.max_instructions, out.join(",")
    );
    (json, last_end, actions_total)
}

/// Drive `shark::Shark::step` from a fixed `start` for `ticks` steps and return the
/// outcome JSON: picked target, phase timeline, per-phase spans and the first bite tick.
fn shark_trial(
    start: [f32; 3],
    prey: &[([f32; 3], bool)],
    ticks: u32,
    expect_picked: Option<usize>,
    expect_spans_match: bool,
) -> Result<(String, Vec<String>), String> {
    use crate::world::adventure::shark::{self, Phase, Prey, Shark};
    let t = shark::tuning().ok_or("shark trial: assets/sharks.ron did not parse")?;
    let prey: Vec<Prey> = prey.iter().map(|&(pos, bleeding)| Prey { pos, bleeding }).collect();
    let picked = shark::pick_target(&t, start, &prey);
    let mut body = Shark::default();
    let mut changes: Vec<(u32, Phase)> = Vec::new();
    let mut first_bite: Option<u32> = None;
    for tick in 1..=ticks {
        let before = body.phase;
        let bit = body.step(&t, start, &prey);
        if bit && first_bite.is_none() {
            first_bite = Some(tick);
        }
        if body.phase != before {
            changes.push((tick, body.phase));
        }
    }
    // Span of the first visit to a phase: ticks from entering it until the next change.
    let span = |phase: Phase| -> Option<u32> {
        changes.windows(2).find(|w| w[0].1 == phase).map(|w| w[1].0.saturating_sub(w[0].0))
    };
    let opt = |v: Option<u32>| v.map_or("null".to_string(), |n| n.to_string());
    let mut misses = Vec::new();
    if let Some(want) = expect_picked {
        if picked != Some(want) {
            misses.push(format!("picked {}, expected {want}", opt(picked.map(|i| i as u32))));
        }
    }
    if expect_spans_match {
        for (name, got, want) in [
            ("telegraph", span(Phase::Telegraph), t.telegraph_ticks),
            ("lunge", span(Phase::Lunge), t.lunge_ticks),
        ] {
            if got != Some(want) {
                misses.push(format!("{name} span {}, expected {want}", opt(got)));
            }
        }
    }
    let timeline = changes.iter().map(|(tick, p)| format!("[{tick},\"{p:?}\"]")).collect::<Vec<_>>().join(",");
    let json = format!(
        "{{\"ok\":true,\"ticks\":{ticks},\"picked\":{},\"picked_bleeding\":{},\"phases\":[{timeline}],\"circle_span\":{},\"telegraph_span\":{},\"lunge_span\":{},\"telegraph_ticks\":{},\"lunge_ticks\":{},\"first_bite\":{},\"final\":\"{:?}\"}}",
        picked.map_or("null".to_string(), |i| i.to_string()),
        picked.and_then(|i| prey.get(i)).is_some_and(|p| p.bleeding),
        opt(span(Phase::Circle)),
        opt(span(Phase::Telegraph)),
        opt(span(Phase::Lunge)),
        t.telegraph_ticks,
        t.lunge_ticks,
        opt(first_bite),
        body.phase,
    );
    Ok((json, misses))
}

fn evaluate(s: &Session, check: &Check) -> Option<String> {
    match check {
        Check::Block { offset, is } | Check::BlockAt { at: offset, is } => {
            let at = if matches!(check, Check::Block { .. }) {
                s.feet() + IVec3::from(*offset)
            } else {
                IVec3::from(*offset)
            };
            let found = format!("{:?}", s.world.get(at));
            (&found != is).then(|| format!("block at {at:?} is {found}, expected {is}"))
        }
        Check::PlayerY { min, max } => {
            let y = s.player.pos.y;
            (!(*min..=*max).contains(&y)).then(|| format!("player y {y} outside [{min}, {max}]"))
        }
        Check::Finite => (!(s.player.pos.is_finite() && s.player.vel.is_finite())).then(|| {
            format!("non-finite player state pos={:?} vel={:?}", s.player.pos, s.player.vel)
        }),
        Check::Water { offset, min } => {
            let at = s.feet() + IVec3::from(*offset);
            let found = s.world.water_volume(at);
            (found < *min).then(|| format!("water at {at:?} is {found}, expected at least {min}"))
        }
        Check::Hash { is } => {
            let hash = match s.hash_snapshot(s.world.ca_view.is_some()) { Ok(hash) => hash, Err(error) => return Some(error) };
            let found = format!("{hash:016x}");
            (&found != is).then(|| format!("hash {found}, expected {is}"))
        }
        Check::Mesh { max_bytes_per_chunk, max_triangles, max_p95_ms } => {
            let Some((m, _, chunk_ms)) = s.mesh_rings.last() else { return Some("mesh check before any MeshRing".into()) };
            let p95 = mesh_ms_stats(chunk_ms).1;
            let per_chunk = (m.vertex_bytes + m.index_bytes).checked_div(m.chunks).unwrap_or(0);
            if per_chunk > u64::from(*max_bytes_per_chunk) {
                Some(format!("mesh bytes per chunk {per_chunk}, expected at most {max_bytes_per_chunk}"))
            } else if m.triangles > *max_triangles {
                Some(format!("mesh triangles {}, expected at most {max_triangles}", m.triangles))
            } else if let Some(max) = max_p95_ms && p95 > *max {
                Some(format!("mesh p95 {p95:.3} ms per chunk, expected at most {max:.3}"))
            } else { None }
        }
        Check::MeshRatio { max_triangles_milli, max_bytes_milli } => {
            let r = match mesh_ratio_between(s.latest_fine_mesh, s.latest_coarse_mesh) {
                Ok(r) => r,
                Err(msg) => return Some(msg),
            };
            if r.triangles_milli > *max_triangles_milli {
                Some(format!(
                    "coarse-to-fine triangles ratio {} milli, expected at most {max_triangles_milli}",
                    r.triangles_milli
                ))
            } else if r.bytes_milli > *max_bytes_milli {
                Some(format!(
                    "coarse-to-fine bytes ratio {} milli, expected at most {max_bytes_milli}",
                    r.bytes_milli
                ))
            } else { None }
        }
        Check::ChunkMemory { max_bytes_per_chunk } => {
            let Some(m) = &s.chunk_memory else { return Some("chunk memory check before any ChunkMemory".into()) };
            let per_chunk = m.bytes_per_chunk();
            (per_chunk > u64::from(*max_bytes_per_chunk))
                .then(|| format!("chunk data bytes per chunk {per_chunk}, expected at most {max_bytes_per_chunk}"))
        }
        Check::Work { max_cells_per_step, max_exhausted_steps } => {
            let w = &s.sim.work;
            if w.peak_cells_in_step > *max_cells_per_step {
                Some(format!("peak cells in a step {}, expected at most {max_cells_per_step}", w.peak_cells_in_step))
            } else if w.budget_exhausted_steps > *max_exhausted_steps {
                Some(format!("budget exhausted in {} steps, expected at most {max_exhausted_steps}", w.budget_exhausted_steps))
            } else { None }
        }
        Check::WorkTotal { max_cells_stepped, max_bodies_stepped, max_thermal_cells } => {
            let w = &s.sim.work;
            if w.cells_stepped > *max_cells_stepped {
                Some(format!("cells stepped {}, expected at most {max_cells_stepped}", w.cells_stepped))
            } else if w.bodies_stepped > *max_bodies_stepped {
                Some(format!("bodies stepped {}, expected at most {max_bodies_stepped}", w.bodies_stepped))
            } else if w.thermal_cells > *max_thermal_cells {
                Some(format!("thermal cells {}, expected at most {max_thermal_cells}", w.thermal_cells))
            } else { None }
        }
        Check::WorkMin { min_cellular_steps, min_cells_stepped, min_thermal_cells, min_bodies_stepped, min_exhausted_steps } => {
            let w = &s.sim.work;
            if w.cellular_steps < *min_cellular_steps {
                Some(format!("cellular steps {}, expected at least {min_cellular_steps}", w.cellular_steps))
            } else if w.cells_stepped < *min_cells_stepped {
                Some(format!("cells stepped {}, expected at least {min_cells_stepped}", w.cells_stepped))
            } else if w.thermal_cells < *min_thermal_cells {
                Some(format!("thermal cells {}, expected at least {min_thermal_cells}", w.thermal_cells))
            } else if w.bodies_stepped < *min_bodies_stepped {
                Some(format!("bodies stepped {}, expected at least {min_bodies_stepped}", w.bodies_stepped))
            } else if w.budget_exhausted_steps < *min_exhausted_steps {
                Some(format!("budget exhausted in {} steps, expected at least {min_exhausted_steps}", w.budget_exhausted_steps))
            } else { None }
        }
        Check::WorkIs { cellular_steps, cells_stepped, bodies_stepped, thermal_cells, exhausted_steps, peak_cells_in_step } => {
            let w = &s.sim.work;
            let pins: [(&str, Option<u64>, u64); 6] = [
                ("cellular steps", *cellular_steps, w.cellular_steps),
                ("cells stepped", *cells_stepped, w.cells_stepped),
                ("bodies stepped", *bodies_stepped, w.bodies_stepped),
                ("thermal cells", *thermal_cells, w.thermal_cells),
                ("budget exhausted steps", exhausted_steps.map(u64::from), u64::from(w.budget_exhausted_steps)),
                ("peak cells in a step", peak_cells_in_step.map(u64::from), u64::from(w.peak_cells_in_step)),
            ];
            pins.iter().find_map(|(label, want, got)| want.filter(|v| v != got)
                .map(|v| format!("{label} {got}, expected exactly {v}")))
        }
        Check::Slept { min_slept, min_woken, min_gap, max_gap, exact_gap, min_evicted } => {
            let z = s.world.activity.sleep;
            if z.cells_slept < *min_slept {
                Some(format!("chunks slept {}, expected at least {min_slept}", z.cells_slept))
            } else if z.cells_woken < *min_woken {
                Some(format!("chunks woken {}, expected at least {min_woken}", z.cells_woken))
            } else if z.wake_gap_ticks_max < *min_gap {
                Some(format!("longest wake gap {} ticks, expected at least {min_gap}", z.wake_gap_ticks_max))
            } else if let Some(max) = max_gap && z.wake_gap_ticks_max > *max {
                Some(format!("longest wake gap {} ticks, expected at most {max}", z.wake_gap_ticks_max))
            } else if *exact_gap && z.last_wake_gap != z.last_wake_tick.saturating_sub(z.last_wake_after_sleep) {
                Some(format!("latest wake gap {} ticks, expected {} (sleep at tick {}, wake at tick {})",
                    z.last_wake_gap, z.last_wake_tick.saturating_sub(z.last_wake_after_sleep), z.last_wake_after_sleep, z.last_wake_tick))
            } else if z.stamps_evicted < *min_evicted {
                Some(format!("stamps dropped {}, expected at least {min_evicted}", z.stamps_evicted))
            } else { None }
        }
        Check::TraceMatches { path, diverge_not_before } => { env_quota_report(s.ticks); match first_divergent_tick(path, &s.trace.entries, &s.trace.sections, s.ticks) {
            Ok((None, _, _)) => {
                LAST_TRACE_COMPARED.store(true, std::sync::atomic::Ordering::Relaxed);
                LAST_FIRST_DIVERGE.store(u64::MAX, std::sync::atomic::Ordering::Relaxed);
                if let Ok(mut g) = LAST_FIRST_DIVERGE_SECTION.lock() { *g = "none"; }
                eprintln!("first_diverge tick=none fixed_step_sim_budget={}", fixed_step_sim_budget());
                None
            }
            Ok((Some(tick), names, pair)) => {
                LAST_TRACE_COMPARED.store(true, std::sync::atomic::Ordering::Relaxed);
                LAST_FIRST_DIVERGE.store(tick, std::sync::atomic::Ordering::Relaxed);
                let section = names.first().copied().unwrap_or("all");
                if let Ok(mut g) = LAST_FIRST_DIVERGE_SECTION.lock() { *g = section; }
                let (a, b) = pair.unwrap_or((0, 0));
                let [grouped, split, starved] = s.frame_budget_counts;
                eprintln!("first_diverge tick={tick} section={section} a={a:016x} b={b:016x} fixed_step_sim_budget={} grouped_steps={grouped} split_steps={split} starved_steps={starved}", fixed_step_sim_budget());
                match diverge_not_before {
                    Some(floor) if tick >= *floor => None,
                    Some(floor) => Some(format!("first divergent tick {tick} is before the floor {floor}")),
                    None if names.is_empty() => Some(format!("first divergent tick {tick}")),
                    None => Some(format!("first divergent tick {tick} in {}", names.join(", "))),
                }
            }
            Err(error) => Some(error),
        } },
        Check::MeltMatches { path } => melt_mismatch(path),
        Check::FreightLedgerBalanced => {
            let d = &s.world.orbital.dynamics;
            let residual = d.ledger_residual();
            (residual != 0).then(|| {
                let [hook, stock, transit, imported] = d.ledger_terms();
                format!("freight ledger residual {residual}: hook delta {hook:.3} + orbital stock {stock:.3} + in transit {transit:.3} - imported {imported:.3}")
            })
        }
        Check::StationLowestPressure { min, max } => {
            if !crate::world::orbital::modules::enabled() {
                eprintln!("[station] station modules are off");
                return None;
            }
            match s.world.orbital.station.lowest_pressure() {
                Some(p) if (*min..=*max).contains(&p) => None,
                Some(p) => Some(format!("station lowest pressure {p}, expected [{min}, {max}]")),
                None => Some("station has no modules".into()),
            }
        }
        // Evaluated by `run_with_region` once both runs have finished.
        Check::TraceRepeats => None,
        Check::Generate { min_chunks, max_skipped, max_p95_ms, content_hash, min_scaling_milli } => {
            let Some(m) = &s.generate else { return Some("generate check before any MeasureGenerate".into()) };
            if m.chunks < *min_chunks {
                Some(format!("generated chunks {}, expected at least {min_chunks}", m.chunks))
            } else if m.skipped > *max_skipped {
                Some(format!("skipped chunks {}, expected at most {max_skipped}", m.skipped))
            } else if let Some(max) = max_p95_ms && m.p95_ms > *max {
                Some(format!("generate p95 {:.3} ms, expected at most {max:.3}", m.p95_ms))
            } else if let Some(want) = content_hash && m.content_hash != *want {
                Some(format!("generate content hash {:016x}, expected {want:016x}", m.content_hash))
            } else if let Some(floor) = min_scaling_milli && (m.workers == 0 || m.scaling_milli() < *floor) {
                Some(format!("generate scaling_milli {} at {} workers, expected at least {floor}", m.scaling_milli(), m.workers))
            } else { None }
        }
        Check::Save { min_chunks, max_bytes_per_chunk, hash_equal, max_write_ms_p95, max_read_ms_p95, max_write_ms_p50, max_read_ms_p50 } => {
            let Some(m) = &s.save else { return Some("save check before any MeasureSave".into()) };
            let per = if m.chunks == 0 { 0 } else { m.bytes / m.chunks };
            if m.chunks < *min_chunks {
                Some(format!("saved chunks {}, expected at least {min_chunks}", m.chunks))
            } else if per > u64::from(*max_bytes_per_chunk) {
                Some(format!("save bytes per chunk {per}, expected at most {max_bytes_per_chunk}"))
            } else if *hash_equal && m.hash_before != m.hash_after {
                Some(format!("save round trip hash {:016x} differs from {:016x}", m.hash_after, m.hash_before))
            } else if let Some(max) = max_write_ms_p95 && m.io.write_ms_p95 > *max {
                Some(format!("save write p95 {:.3} ms, expected at most {max}", m.io.write_ms_p95))
            } else if let Some(max) = max_read_ms_p95 && m.io.read_ms_p95 > *max {
                Some(format!("save read p95 {:.3} ms, expected at most {max}", m.io.read_ms_p95))
            } else if let Some(max) = max_write_ms_p50 && m.io.write_ms_p50 > *max {
                Some(format!("save write p50 {:.3} ms, expected at most {max}", m.io.write_ms_p50))
            } else if let Some(max) = max_read_ms_p50 && m.io.read_ms_p50 > *max {
                Some(format!("save read p50 {:.3} ms, expected at most {max}", m.io.read_ms_p50))
            } else { None }
        }
        Check::EditFanout { max_chunks_per_edit_milli, max_remesh_ms, max_dirty_chunks } => {
            let Some(m) = &s.edit_fanout else { return Some("edit fan-out check before any MeasureEdits".into()) };
            if let Some(max) = max_dirty_chunks && m.dirty_chunks > *max {
                Some(format!("edit fan-out dirtied {} chunks, expected at most {max}", m.dirty_chunks))
            } else if m.chunks_per_edit_milli > *max_chunks_per_edit_milli {
                Some(format!("edit fan-out {} chunks per 1000 edits ({} chunks for {} edits), expected at most {max_chunks_per_edit_milli}",
                    m.chunks_per_edit_milli, m.dirty_chunks, m.edits))
            } else if let Some(max) = max_remesh_ms && m.remesh_ms > *max {
                Some(format!("edit remesh {:.3} ms, expected at most {max:.3}", m.remesh_ms))
            } else { None }
        }
        Check::StepTime { max_p95_ms, max_over_budget } => {
            let Some(m) = &s.step_time else { return Some("step time check before any MeasureStep".into()) };
            if m.over_budget > *max_over_budget {
                Some(format!("{} of {} steps over {STEP_BUDGET_MS:.2} ms, expected at most {max_over_budget}", m.over_budget, m.steps))
            } else if let Some(max) = max_p95_ms && m.p95_ms > *max {
                Some(format!("step p95 {:.3} ms, expected at most {max:.3}", m.p95_ms))
            } else { None }
        }
        Check::SettledBy { max_tick, min_tick } => {
            let w = &s.sim.work;
            if w.settle_tick > u64::from(*max_tick) {
                Some(format!("settle tick {} (busy {} ticks), expected at most {max_tick}", w.settle_tick, w.busy_ticks))
            } else if w.settle_tick < u64::from(*min_tick) {
                Some(format!("settle tick {} (busy {} ticks), expected at least {min_tick}", w.settle_tick, w.busy_ticks))
            } else { None }
        }
    }
}

/// Dev-engine proof run: builds a small in-memory scenario (FrameSteps, MeasureGenerate, MeasureEdits,
/// Advance) and returns the outcome as JSON. Inputs are clamped; read-only for the live game.
pub fn proof_run(radius_chunks: u8, passes: u8, edits: u16, edit_radius: u8, frame_steps: u8, ticks: u32) -> Result<serde_json::Value, String> {
    let radius_chunks = radius_chunks.min(2);
    let passes = passes.clamp(1, 3);
    let edits = edits.min(64);
    let edit_radius = edit_radius.min(2);
    let frame_steps = frame_steps.clamp(1, 8);
    let ticks = ticks.min(240);
    let text = format!("(name:\"proof\",world:Superflat,scale:OneMeter,seed:1,steps:[FrameSteps(steps:{frame_steps}),MeasureGenerate(radius_chunks:{radius_chunks},passes:{passes}),MeasureEdits(count:{edits},radius:{edit_radius}),Advance(ticks:{ticks})])");
    let scenario: Scenario = ron::from_str(&text).map_err(|e| format!("proof scenario: {e}"))?;
    let o = run_scenario(&scenario)?;
    let generate = o.generate.as_ref().map(|g| serde_json::json!({
        "radius_chunks": g.radius, "chunks": g.chunks, "skipped": g.skipped, "bytes": g.bytes,
        "content_hash": format!("{:016x}", g.content_hash)}));
    let fanout = o.edit_fanout_json.as_deref().and_then(|j| serde_json::from_str::<serde_json::Value>(j).ok());
    let frame_budget = frame_budget_counts_json();
    // FrameSteps(n > 1): rerun the same scenario with the per-step split forced off, then on,
    // so the grouped/split/starved counts of both paths come from one op. The override is
    // cleared before returning (also on error), leaving the startup flag in charge.
    let frame_budget_ab = if frame_steps > 1 {
        type Trace = (Vec<(u64, u64)>, Vec<[u64; TRACE_SECTION_COUNT]>);
        let side = |mode: u8| -> (serde_json::Value, Option<Trace>) {
            FIXED_STEP_SIM_BUDGET_OVERRIDE.store(mode, std::sync::atomic::Ordering::Relaxed);
            let run = run_scenario(&scenario);
            FIXED_STEP_SIM_BUDGET_OVERRIDE.store(0, std::sync::atomic::Ordering::Relaxed);
            match run {
                Ok(r) => {
                    let mut v = frame_budget_counts_json();
                    if let Some(m) = v.as_object_mut() {
                        m.insert("fixed_split".into(), serde_json::json!(mode == 2));
                        m.insert("ticks".into(), serde_json::json!(r.ticks));
                        m.insert("hash".into(), serde_json::json!(format!("{:016x}", r.hash)));
                    }
                    (v, Some((r.trace, r.trace_sections)))
                }
                Err(e) => (serde_json::json!({"error": e.chars().take(200).collect::<String>()}), None),
            }
        };
        let (off, off_trace) = side(1);
        let (on, on_trace) = side(2);
        let same_ticks = off.get("ticks").is_some() && off.get("ticks") == on.get("ticks");
        // Split off vs on, tick by tick: first tick whose whole-trace hash differs (entries
        // with the same tick only) and the per-section first diverging ticks. Report only.
        let (diverge_tick, per_section, compared) = match (&off_trace, &on_trace) {
            (Some((a, ap)), Some((b, bp))) => {
                let tick = a.iter().zip(b).take_while(|(x, y)| x.0 == y.0)
                    .find(|(x, y)| x.1 != y.1).map(|(x, _)| x.0);
                let per = section_first_diverging_ticks(a, ap, b, bp);
                let per_json: serde_json::Map<String, serde_json::Value> = TRACE_SECTIONS.iter().zip(per.iter())
                    .map(|(name, t)| ((*name).to_owned(), serde_json::json!(t))).collect();
                (tick, serde_json::Value::Object(per_json), a.len().min(b.len()))
            }
            _ => (None, serde_json::Value::Null, 0),
        };
        if off_trace.is_some() && on_trace.is_some() {
            eprintln!("[frame-budget-ab] compared_entries={compared} first_diverging_tick={} same_ticks={same_ticks}",
                diverge_tick.map_or_else(|| "none".to_owned(), |t| t.to_string()));
        }
        // The row's parity question: does the split bring the n-step run closer to the
        // one-step reference (frame_steps_one vs frame_steps_four)? Rerun the same scenario
        // with FrameSteps(1) and diff each side against it. Report only.
        let reference = text.replacen(&format!("FrameSteps(steps:{frame_steps})"), "FrameSteps(steps:1)", 1);
        let ref_run = ron::from_str::<Scenario>(&reference).ok().and_then(|sc| run_scenario(&sc).ok());
        // End-of-run parity with the one-step reference: its ticks/hash and whether each side's
        // final world hash equals it (the replay question a trace prefix alone cannot answer).
        let reference_summary = ref_run.as_ref().map_or(serde_json::Value::Null, |r| {
            let hash = format!("{:016x}", r.hash);
            let matches = |side: &serde_json::Value| side.get("hash").and_then(serde_json::Value::as_str) == Some(hash.as_str());
            eprintln!("[frame-budget-ab] reference_hash={hash} off_hash_matches={} on_hash_matches={}", matches(&off), matches(&on));
            serde_json::json!({"ticks": r.ticks, "hash": hash,
                "off_hash_matches": matches(&off), "on_hash_matches": matches(&on)})
        });
        let ref_trace: Option<Trace> = ref_run.map(|r| (r.trace, r.trace_sections));
        let vs_ref = |side: &Option<Trace>| -> serde_json::Value {
            let (Some((a, ap)), Some((b, bp))) = (side, &ref_trace) else { return serde_json::Value::Null };
            let n = a.len().min(b.len());
            let tick = a.iter().zip(b).take_while(|(x, y)| x.0 == y.0)
                .find(|(x, y)| x.1 != y.1).map(|(x, _)| x.0);
            let per = section_first_diverging_ticks(a, ap, b, bp);
            let per_json: serde_json::Map<String, serde_json::Value> = TRACE_SECTIONS.iter().zip(per.iter())
                .map(|(name, t)| ((*name).to_owned(), serde_json::json!(t))).collect();
            // The row's "exact first diverging tick and section hash": at the first diverging
            // entry, the first section whose hash differs and both hashes. Report only.
            let first = a.iter().zip(b).take_while(|(x, y)| x.0 == y.0).position(|(x, y)| x.1 != y.1)
                .and_then(|i| Some((ap.get(i)?, bp.get(i)?)))
                .and_then(|(x, y)| TRACE_SECTIONS.iter().zip(x.iter().zip(y)).find(|(_, (p, q))| p != q)
                    .map(|(name, (p, q))| (*name, *p, *q)));
            let (section, side_hash, ref_hash) = match first {
                Some((name, p, q)) => (serde_json::json!(name), serde_json::json!(format!("{p:016x}")), serde_json::json!(format!("{q:016x}"))),
                None => (serde_json::Value::Null, serde_json::Value::Null, serde_json::Value::Null),
            };
            serde_json::json!({"trace_compared": n, "trace_matches": n > 0 && tick.is_none(),
                "first_diverging_tick": tick, "section_first_diverging_ticks": per_json,
                "first_diverging_section": section, "section_hash": side_hash, "reference_section_hash": ref_hash})
        };
        let off_vs_reference = vs_ref(&off_trace);
        let on_vs_reference = vs_ref(&on_trace);
        let field = |v: &serde_json::Value, k: &str| v.get(k).map_or_else(|| "null".to_owned(), |x| x.to_string());
        eprintln!("[frame-budget-ab] reference_ran={} off_vs_reference_tick={} off_section={} off_hash={} ref_hash={} on_vs_reference_tick={} on_section={} on_hash={} ref_hash={}",
            ref_trace.is_some(), field(&off_vs_reference, "first_diverging_tick"), field(&off_vs_reference, "first_diverging_section"),
            field(&off_vs_reference, "section_hash"), field(&off_vs_reference, "reference_section_hash"),
            field(&on_vs_reference, "first_diverging_tick"), field(&on_vs_reference, "first_diverging_section"),
            field(&on_vs_reference, "section_hash"), field(&on_vs_reference, "reference_section_hash"));
        // Verdict: does the split keep the n-step run matching the one-step reference longer?
        // A side that never diverges ranks as u64::MAX; per section the same ranking. Report only.
        let rank = |v: Option<&serde_json::Value>| -> u64 { v.and_then(serde_json::Value::as_u64).unwrap_or(u64::MAX) };
        let split_vs_reference = if ref_trace.is_some() && off_trace.is_some() && on_trace.is_some() {
            let off_t = rank(off_vs_reference.get("first_diverging_tick"));
            let on_t = rank(on_vs_reference.get("first_diverging_tick"));
            let verdict = match on_t.cmp(&off_t) {
                std::cmp::Ordering::Greater => "closer",
                std::cmp::Ordering::Equal => "same",
                std::cmp::Ordering::Less => "further",
            };
            let (mut closer, mut further) = (Vec::new(), Vec::new());
            for name in TRACE_SECTIONS.iter() {
                let a = rank(off_vs_reference.get("section_first_diverging_ticks").and_then(|m| m.get(*name)));
                let b = rank(on_vs_reference.get("section_first_diverging_ticks").and_then(|m| m.get(*name)));
                if b > a { closer.push(*name) } else if b < a { further.push(*name) }
            }
            eprintln!("[frame-budget-ab] split_vs_reference={verdict} sections_closer={closer:?} sections_further={further:?}");
            serde_json::json!({"verdict": verdict, "sections_closer": closer, "sections_further": further})
        } else {
            serde_json::Value::Null
        };
        serde_json::json!({"ran": true, "off": off, "on": on, "same_ticks": same_ticks,
            "split_vs_reference": split_vs_reference,
            "trace_compared": compared, "trace_matches": compared > 0 && diverge_tick.is_none(),
            "first_diverging_tick": diverge_tick, "section_first_diverging_ticks": per_section,
            "reference_ran": ref_trace.is_some(), "reference": reference_summary,
            "off_vs_reference": off_vs_reference,
            "on_vs_reference": on_vs_reference})
    } else {
        serde_json::json!({"ran": false})
    };
    // `--deterministic-step-budget` A/B (row acceptance, report only): with the flag forced off
    // ("before") and on ("after"), run FrameSteps(1) and FrameSteps(n) and report whether their
    // traces match and the first diverging tick. The override is cleared after each run.
    let deterministic_ab = if frame_steps > 1 {
        let reference = text.replacen(&format!("FrameSteps(steps:{frame_steps})"), "FrameSteps(steps:1)", 1);
        let run = |src: &str, mode: u8| -> Option<(u64, Vec<(u64, u64)>, bool)> {
            let sc = ron::from_str::<Scenario>(src).ok()?;
            fixed::DETERMINISTIC_STEP_BUDGET_OVERRIDE.store(mode, std::sync::atomic::Ordering::Relaxed);
            let r = run_scenario(&sc);
            let live_unbounded = LAST_LIVE_BUDGET_UNBOUNDED.load(std::sync::atomic::Ordering::Relaxed);
            fixed::DETERMINISTIC_STEP_BUDGET_OVERRIDE.store(0, std::sync::atomic::Ordering::Relaxed);
            r.ok().map(|r| (r.hash, r.trace, live_unbounded))
        };
        let side = |mode: u8| -> serde_json::Value {
            let (Some((ha, a, _)), Some((hb, b, live_unbounded))) = (run(&reference, mode), run(&text, mode)) else {
                return serde_json::json!({"ran": false});
            };
            let n = a.len().min(b.len());
            let tick = a.iter().zip(&b).take_while(|(x, y)| x.0 == y.0)
                .find(|(x, y)| x.1 != y.1).map(|(x, _)| x.0);
            serde_json::json!({"ran": true, "trace_compared": n, "trace_matches": n > 0 && tick.is_none(),
                "first_diverging_tick": tick, "hash_matches": ha == hb, "live_budget_unbounded": live_unbounded})
        };
        let (before, after) = (side(1), side(2));
        eprintln!("[deterministic-step-budget-ab] before={before} after={after}");
        serde_json::json!({"ran": true, "before": before, "after": after})
    } else {
        serde_json::json!({"ran": false})
    };
    Ok(serde_json::json!({
        "ticks": o.ticks, "hash": format!("{:016x}", o.hash), "failures": o.failures,
        "frame_steps": frame_steps, "trace_len": o.trace.len(), "trace_truncated": o.trace_truncated,
        "generate": generate, "edit_fanout": fanout, "shark": o.shark.is_some(),
        "frame_budget": frame_budget, "frame_budget_ab": frame_budget_ab,
        "deterministic_ab": deterministic_ab}))
}

/// Dev-engine shark trial: `prey` is [x,y,z]; returns the trial JSON (picked, spans, first_bite) with `misses`.
pub fn proof_shark(start: [f32; 3], prey: &[[f32; 3]], ticks: u32) -> Result<serde_json::Value, String> {
    let prey: Vec<([f32; 3], bool)> = prey.iter().take(8).map(|p| (*p, false)).collect();
    let (json, misses) = shark_trial(start, &prey, ticks.min(MAX_SHARK_TRIAL_TICKS), None, true)?;
    let mut v = serde_json::from_str::<serde_json::Value>(&json).map_err(|e| format!("shark json: {e}"))?;
    if let Some(o) = v.as_object_mut() {
        o.insert("misses".into(), serde_json::json!(misses));
    }
    Ok(v)
}

/// Dev-engine observer for the headless-only measurements (own in-memory world; live game untouched).
/// `step_ticks` (<=240) runs MeasureStep, `checkpoint` runs MeasureCheckpoint, `travel` runs a one-crossing
/// MeasureTravel, `trace_path` compares the run's hash trace with a trace file.
pub(crate) struct RegionProbe {
    pub summary: String,
    pub stall_exceeded: bool,
    pub hash: u64,
    pub ticks: u32,
    pub max_wait: u32,
}

/// Seeded CPU-region run on its own Superflat world: 8 seeded stone writes, then `ticks` (<=240) CA ticks.
pub(crate) fn region_probe(seed: u64, ticks: u32, prelaunch: bool) -> Result<RegionProbe, String> {
    use crate::simulation::cpu_region::{self, Region};
    let s = Session::new(WorldType::Superflat, VoxelScalePreset::OneMeter, 1, None);
    let mut region = Region::import(&s.world, glam::IVec3::ZERO)?;
    region.set_prelaunch(prelaunch);
    for i in 0..8u64 {
        let mut z = seed.wrapping_add(i.wrapping_add(1).wrapping_mul(0x9e3779b97f4a7c15));
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^= z >> 31;
        let at = cpu_region::local((z % cpu_region::CELLS as u64) as usize);
        region.submit(0, at, engine_sim::Cell::filled(crate::world::BlockId::Stone as u8))?;
    }
    let n = ticks.min(240);
    let mut done = 0u32;
    for tick in 1..=u64::from(n) {
        if !region.ready(tick)? { break; }
        region.advance(tick)?;
        done += 1;
    }
    Ok(RegionProbe {
        summary: region.summary(),
        stall_exceeded: region.stall_exceeded(),
        hash: region.published.cells_digest(),
        ticks: done,
        max_wait: region.stats.max_wait,
    })
}

/// `granular_quota` op: a short in-world copy of `frame_steps_four_granular_quota.ron` (sand
/// column, cap 2 cells per tick, `FrameSteps(4)` + `TraceDiverge`), so the 1-step vs 4-step
/// first diverging tick is observable without a CLI run. The quota preference is restored.
pub fn granular_quota_trace_check(ticks: u32) -> Result<serde_json::Value, String> {
    let previous = crate::simulation::granular_cell_quota();
    let deferred_before = crate::simulation::granular_deferred_total();
    let saturated_before = crate::simulation::granular_saturated_ticks();
    let text = format!("(name:\"granular_quota_trace\",world:Superflat,scale:OneMeter,seed:1,generator_version:Some(52),steps:[\
        GranularCellQuota(cells:2),FrameSteps(steps:4),TraceDiverge,HashTrace(every:1,sections:true),Advance(ticks:30),\
        Place(offset:(2,4,0),block:\"Sand\"),Place(offset:(2,5,0),block:\"Sand\"),Place(offset:(2,6,0),block:\"Sand\"),\
        Place(offset:(3,6,1),block:\"Sand\"),MeasureStep(ticks:{}),GranularCellQuota(cells:0)])", ticks.clamp(8, 600));
    let scenario: Scenario = ron::from_str(&text).map_err(|e| format!("granular trace scenario: {e}"))?;
    LAST_FIRST_DIVERGE.store(u64::MAX, std::sync::atomic::Ordering::Relaxed);
    let result = run_scenario(&scenario);
    crate::simulation::set_granular_cell_quota(previous);
    let o = result?;
    let tick = LAST_FIRST_DIVERGE.load(std::sync::atomic::Ordering::Relaxed);
    let section = LAST_FIRST_DIVERGE_SECTION.lock().map_or("all", |g| *g);
    // Same collapse on the legacy unbounded path (quota 0, no trace replay), so the owner gets
    // the quota-on vs quota-off step-time pair from one op. Report only, never read by the sim.
    let legacy_before = crate::simulation::granular_deferred_total();
    let legacy_text = format!("(name:\"granular_quota_legacy\",world:Superflat,scale:OneMeter,seed:1,generator_version:Some(52),steps:[\
        GranularCellQuota(cells:0),FrameSteps(steps:4),Advance(ticks:30),\
        Place(offset:(2,4,0),block:\"Sand\"),Place(offset:(2,5,0),block:\"Sand\"),Place(offset:(2,6,0),block:\"Sand\"),\
        Place(offset:(3,6,1),block:\"Sand\"),MeasureStep(ticks:{})])", ticks.clamp(8, 600));
    let legacy = ron::from_str::<Scenario>(&legacy_text)
        .map_err(|e| format!("granular legacy scenario: {e}"))
        .and_then(|s| run_scenario(&s));
    crate::simulation::set_granular_cell_quota(previous);
    let legacy_json = match &legacy {
        Ok(l) => serde_json::json!({
            "ran": true, "failures": l.failures,
            "deferred": crate::simulation::granular_deferred_total().saturating_sub(legacy_before),
            "collapse_steps": l.step_time.as_ref().map(|m| m.steps),
            "collapse_p95_ms": l.step_time.as_ref().map(|m| m.p95_ms),
            "collapse_max_ms": l.step_time.as_ref().map(|m| m.max_ms),
            "collapse_over_budget": l.step_time.as_ref().map(|m| m.over_budget),
        }),
        Err(e) => serde_json::json!({"ran": false, "error": e.chars().take(200).collect::<String>()}),
    };
    Ok(serde_json::json!({
        "ran": true, "ticks": o.ticks, "trace_len": o.trace.len(), "failures": o.failures,
        "matches": tick == u64::MAX, "first_diverging_tick": (tick != u64::MAX).then_some(tick),
        "diverging_section": section,
        "deferred": legacy_before.saturating_sub(deferred_before),
        "saturated_ticks": crate::simulation::granular_saturated_ticks().saturating_sub(saturated_before),
        "peak_per_tick": crate::simulation::granular_peak_per_tick(),
        // Report only (wall clock, never read by the simulation): the sand-collapse steps,
        // timed one by one through the same path as `Advance` (`MeasureStep`).
        "collapse_steps": o.step_time.as_ref().map(|m| m.steps),
        "collapse_p95_ms": o.step_time.as_ref().map(|m| m.p95_ms),
        "collapse_max_ms": o.step_time.as_ref().map(|m| m.max_ms),
        "collapse_over_budget": o.step_time.as_ref().map(|m| m.over_budget),
        "legacy": legacy_json,
    }))
}

/// `resume_ticks` (0 = old behaviour, capped at 4096 by `MeasureCheckpoint`) runs the lockstep
/// resume check after the checkpoint round trip; only used when `checkpoint` is set.
pub fn proof_observe(step_ticks: u32, checkpoint: bool, travel: bool, trace_path: Option<&str>, region_ticks: u32, resume_ticks: u32) -> Result<serde_json::Value, String> {
    let mut steps = String::new();
    if step_ticks > 0 { steps.push_str(&format!("MeasureStep(ticks:{}),", step_ticks.min(240))); }
    if travel { steps.push_str("MeasureTravel(direction:(1,0),crossings:1,radius:1),"); }
    if checkpoint { steps.push_str(&format!("MeasureCheckpoint(expect_equal:false,advance_ticks:{}),", resume_ticks.min(1 << 12))); }
    steps.push_str("Advance(ticks:2)");
    let text = format!("(name:\"observe\",world:Superflat,scale:OneMeter,seed:1,steps:[{steps}])");
    let scenario: Scenario = ron::from_str(&text).map_err(|e| format!("observe scenario: {e}"))?;
    let o = run_scenario(&scenario)?;
    let step = o.step_time.as_ref().map(|m| serde_json::json!({
        "steps": m.steps, "over_budget": m.over_budget, "cells_stepped": m.cells_stepped,
        "granular_deferred": crate::simulation::granular_cells_deferred(),
        "granular_peak_per_tick": crate::simulation::granular_peak_per_tick(),
        "quota_on": crate::low_spec::weak_sim_quota(),
        "budget_exhausted_steps": o.work.as_ref().map(|w| w.budget_exhausted_steps),
        "peak_cells_in_step": o.work.as_ref().map(|w| w.peak_cells_in_step),
        "phase_work": {"cellular_max": m.work.cells_max, "rigid_total": m.work.bodies_total, "rigid_max": m.work.bodies_max,
            "thermal_total": m.work.thermal_total, "thermal_max": m.work.thermal_max, "budget_exhausted_ticks": m.work.budget_exhausted_ticks,
            "factory_total": m.work.factory_total, "factory_max": m.work.factory_max, "cellular_deferred_ticks": m.work.cellular_deferred_ticks,
            "thermal_deferred_max": m.work.thermal_deferred_max,
            "thermal_cell_quota": crate::simulation::thermal_cell_quota()}}));
    let parse = |j: &Option<String>| j.as_deref().and_then(|t| serde_json::from_str::<serde_json::Value>(t).ok());
    let trace = match trace_path {
        None => serde_json::Value::Null,
        Some(p) => match first_divergent_tick(p, &o.trace, &o.trace_sections, o.ticks) {
            Ok((tick, names, _)) => serde_json::json!({"matches": tick.is_none(), "first_divergent_tick": tick, "sections": names}),
            Err(e) => serde_json::json!({"matches": false, "error": e.chars().take(200).collect::<String>()}),
        },
    };
    let mut out = serde_json::json!({
        "ticks": o.ticks, "hash": format!("{:016x}", o.hash), "failures": o.failures,
        "trace_len": o.trace.len(), "step_time": step,
        "checkpoint": parse(&o.checkpoint_json), "travel": parse(&o.travel_json), "trace": trace});
    if region_ticks > 0 {
        let p = region_probe(1, region_ticks, false)?;
        if let Some(m) = out.as_object_mut() {
            m.insert("region".into(), serde_json::json!({
                "summary": p.summary, "stall_exceeded": p.stall_exceeded,
                "hash": format!("{:016x}", p.hash), "ticks": p.ticks}));
        }
    }
    Ok(out)
}

/// Resolves a relative scenario/trace path: as given when it exists from the current
/// directory, else against the repository root, so `--headless-verify` runs from any cwd.
fn resolve_scenario_path(path: &str) -> std::path::PathBuf {
    let p = std::path::Path::new(path);
    if p.is_absolute() || p.exists() {
        return p.to_path_buf();
    }
    let rooted = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(p);
    if rooted.exists() { rooted } else { p.to_path_buf() }
}

pub fn load(path: &str) -> Result<Scenario, String> {
    let text = std::fs::read_to_string(resolve_scenario_path(path)).map_err(|e| format!("cannot read {path}: {e}"))?;
    ron::from_str(&text).map_err(|e| format!("{path}: {e}"))
}

/// Entry for `--headless=<path>`. Prints the JSON summary; returns the exit code.
pub fn main(path: &str) -> i32 {
    let run = || {
        let options = options::parse()?;
        let scenario = load(path)?;
        run_with_region(&scenario, options)
    };
    match run() {
        Ok(outcome) => {
            println!("{}", outcome.json());
            i32::from(!outcome.failures.is_empty())
        }
        Err(message) => {
            println!("{{\"error\":\"{}\"}}", message.replace('"', "'"));
            2
        }
    }
}

/// Sorted scenario files in assets/scenarios (empty when the folder is missing).
pub fn list_scenarios() -> Vec<std::path::PathBuf> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/scenarios");
    let Ok(read) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut files: Vec<_> = read
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "ron"))
        .collect();
    files.sort();
    files
}

/// Record written by `--headless-verify` to target/verify/record.json.
pub struct VerifyRecord {
    pub tree: String,
    pub scenarios: u32,
    pub failures: u32,
    pub world_hashes: Vec<(String, u64)>,
    pub hardware: String,
    pub budget_ms: u32,
    pub elapsed_ms: u32,
}

impl VerifyRecord {
    pub fn json(&self) -> String {
        let hashes = self
            .world_hashes
            .iter()
            .map(|(n, h)| format!("[\"{}\",{}]", n.replace('"', "'"), h))
            .collect::<Vec<_>>()
            .join(",");
        format!(
            "{{\"schema\":1,\"tree\":\"{}\",\"scenarios\":{},\"failures\":{},\"world_hashes\":[{}],\"hardware\":\"{}\",\"budget_ms\":{},\"elapsed_ms\":{}}}",
            self.tree,
            self.scenarios,
            self.failures,
            hashes,
            self.hardware,
            self.budget_ms,
            self.elapsed_ms
        )
    }
}

/// Entry for `--headless-verify[=budget_ms]`: runs every scenario and writes the record.
/// Exit 0 pass, 1 failure, 2 load or write error.
pub fn verify_main(budget_ms: u32) -> i32 {
    let tree = std::process::Command::new("git")
        .args(["rev-parse", "HEAD^{tree}"])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default();
    let dirty = std::process::Command::new("git")
        .args(["status", "--porcelain", "--untracked-files=no"])
        .output()
        .ok()
        .is_some_and(|o| !o.stdout.is_empty());
    let tree = if dirty { format!("{tree}-dirty") } else { tree };
    let threads = std::thread::available_parallelism().map_or(0, |n| n.get());
    let hardware = format!("{} {} {}t", std::env::consts::OS, std::env::consts::ARCH, threads);
    let start = std::time::Instant::now();
    let mut record = VerifyRecord { tree, scenarios: 0, failures: 0, world_hashes: Vec::new(), hardware, budget_ms, elapsed_ms: 0 };
    for path in list_scenarios() {
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let result = path.to_str().ok_or_else(|| "non-utf8 path".to_owned()).and_then(load).and_then(|s| run_scenario(&s));
        record.scenarios += 1;
        match result {
            Ok(outcome) => {
                println!("{}", outcome.json());
                if !outcome.failures.is_empty() {
                    record.failures += 1;
                }
                record.world_hashes.push((stem, outcome.hash));
            }
            Err(message) => {
                println!("{{\"scenario\":\"{stem}\",\"error\":\"{}\"}}", message.replace('"', "'"));
                record.failures += 1;
            }
        }
    }
    record.elapsed_ms = u32::try_from(start.elapsed().as_millis()).unwrap_or(u32::MAX);
    if record.elapsed_ms > budget_ms {
        println!("budget exceeded: {} ms > {budget_ms} ms", record.elapsed_ms);
        record.failures += 1;
    }
    let dir = std::path::Path::new("target/verify");
    if let Err(e) = std::fs::create_dir_all(dir).and_then(|_| std::fs::write(dir.join("record.json"), record.json())) {
        println!("{{\"error\":\"cannot write record: {e}\"}}");
        return 2;
    }
    if load_verify_config().install_push_hook {
        install_push_hook();
    }
    i32::from(record.failures > 0)
}

/// Second line of the hook this module writes; any other existing hook is left alone.
const HOOK_MARKER: &str = "# verify record hook v1";

#[derive(serde::Deserialize, Default)]
struct VerifyConfig {
    #[serde(default)]
    install_push_hook: bool,
}

/// assets/verify.ron; a missing or bad file means no hook.
fn load_verify_config() -> VerifyConfig {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/verify.ron");
    std::fs::read_to_string(path).ok().and_then(|t| ron::from_str(&t).ok()).unwrap_or_default()
}

/// Writes .git/hooks/pre-push: refuses a push unless the record matches the pushed tree.
fn install_push_hook() {
    let Some(hooks) = std::process::Command::new("git")
        .args(["rev-parse", "--git-path", "hooks"])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .filter(|s| !s.is_empty())
    else {
        return;
    };
    let file = std::path::Path::new(&hooks).join("pre-push");
    if let Ok(existing) = std::fs::read_to_string(&file) {
        if existing.lines().nth(1) != Some(HOOK_MARKER) {
            println!("pre-push hook exists and is not ours; left alone");
            return;
        }
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let exe = exe.to_string_lossy().replace('\\', "/");
    let script = format!(
        "#!/bin/sh\n{HOOK_MARKER}\nzero=0000000000000000000000000000000000000000\nwhile read lref lsha rref rsha; do\n  [ \"$lsha\" = \"$zero\" ] && continue\n  t=$(git rev-parse \"$lsha^{{tree}}\")\n  grep -q \"\\\"tree\\\":\\\"$t\\\"\" target/verify/record.json 2>/dev/null || {{ echo \"verify record missing or stale: run --headless-verify\"; exit 1; }}\ndone\nexec \"{exe}\" --verify-fresh\n"
    );
    if let Err(e) = std::fs::create_dir_all(&hooks).and_then(|_| std::fs::write(&file, script)) {
        println!("cannot write pre-push hook: {e}");
    }
}

/// Entry for `--verify-fresh`: exit 0 only when target/verify/record.json has zero failures
/// and was written for the current HEAD tree. A pre-push hook can call this.
pub fn verify_fresh_status() -> (bool, String, String, &'static str) {
    let tree = std::process::Command::new("git")
        .args(["rev-parse", "HEAD^{tree}"])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default();
    let Ok(text) = std::fs::read_to_string("target/verify/record.json") else {
        return (false, String::new(), tree, "no record");
    };
    let rec = text
        .split("\"tree\":\"")
        .nth(1)
        .and_then(|s| s.split('"').next())
        .unwrap_or("")
        .to_owned();
    if tree.is_empty() || rec != tree {
        return (false, rec, tree, "stale");
    }
    if !text.contains("\"failures\":0,") {
        return (false, rec, tree, "failures");
    }
    (true, rec, tree, "fresh")
}

pub fn verify_fresh_main() -> i32 {
    let tree = std::process::Command::new("git")
        .args(["rev-parse", "HEAD^{tree}"])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default();
    let Ok(text) = std::fs::read_to_string("target/verify/record.json") else {
        println!("no verify record: run --headless-verify first");
        return 1;
    };
    if tree.is_empty() || !text.contains(&format!("\"tree\":\"{tree}\"")) {
        println!("verify record is stale for tree {tree}");
        return 1;
    }
    if !text.contains("\"failures\":0,") {
        println!("verify record has failures");
        return 1;
    }
    println!("verify record fresh");
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::movement;

    fn scenarios() -> Vec<std::path::PathBuf> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/scenarios");
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .expect("assets/scenarios")
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "ron"))
            .collect();
        files.sort();
        files
    }

    /// Every scenario in assets/scenarios parses, passes its own checks and
    /// reproduces the committed summary (world hash included).
    #[test]
    fn scenarios_pass_and_match_their_snapshots() {
        for path in scenarios() {
            let scenario = load(path.to_str().unwrap()).unwrap();
            let outcome = run_scenario(&scenario).unwrap();
            assert!(outcome.failures.is_empty(), "{}: {:?}", path.display(), outcome.failures);
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            insta::assert_snapshot!(name, outcome.json());
        }
    }

    /// A placed block and a natural block both leave the world when written
    /// `Air`, in the same order the windowed tool loop uses.
    #[test]
    fn placed_and_natural_blocks_break_and_read_back() {
        let scenario = Scenario {
            name: "break_probe".into(),
            world: WorldType::Hills,
            scale: VoxelScalePreset::OneMeter,
            seed: 7,
            generator_version: None,
            steps: vec![
                Step::Advance { ticks: 120 },
                Step::Place { offset: [2, 0, 0], block: "Stone".into() },
                Step::Expect(Check::Block { offset: [2, 0, 0], is: "Stone".into() }),
                Step::Place { offset: [2, 0, 0], block: "Air".into() },
                Step::Expect(Check::Block { offset: [2, 0, 0], is: "Air".into() }),
                Step::Place { offset: [0, -1, 0], block: "Air".into() },
                Step::Expect(Check::Block { offset: [0, -1, 0], is: "Air".into() }),
            ],
        };
        let outcome = run_scenario(&scenario).expect("scenario runs");
        assert!(outcome.failures.is_empty(), "{:?}", outcome.failures);
    }

    /// A settled Superflat session facing -Z (yaw 0) with all Kinetic gear.
    fn flat() -> Session {
        let mut s = bare();
        s.player.gear_override = crate::world::inventory::Mobility::ALL;
        s
    }

    /// The same, wearing nothing that unlocks traversal.
    fn bare() -> Session {
        let mut s = Session::new(WorldType::Superflat, VoxelScalePreset::OneMeter, 7, None);
        s.advance(120);
        assert!(s.player.on_ground, "player settles on Superflat");
        s
    }

    /// A 1 m-thick stone wall along -Z, starting one block to the player's
    /// right (+X), floor to 6 m up, 40 m long.
    fn wall_on_right(s: &mut Session) {
        let feet = s.feet();
        for dz in -40..=2 {
            for dy in 0..6 {
                s.world.set(feet + IVec3::new(1, dy, dz), BlockId::Stone);
            }
        }
    }

    fn horizontal_speed(s: &Session) -> f32 {
        glam::Vec2::new(s.player.vel.x, s.player.vel.z).length()
    }

    /// Hold inputs for `ticks` steps; `setup` sets them on each tick. Keys not
    /// set by `setup` are released, as in `Step::Hold`.
    fn hold(s: &mut Session, ticks: u32, setup: impl Fn(&mut Input)) {
        for _ in 0..ticks {
            s.input = Input::default();
            setup(&mut s.input);
            s.tick();
        }
        s.input = Input::default();
    }

    #[test]
    fn movement_dash_bursts_then_carries_speed() {
        let mut s = flat();
        s.input.press_dash(true);
        s.tick();
        s.input.press_dash(false);
        assert!(s.player.movement.dashing());
        assert!(horizontal_speed(&s) > 15.0, "dash speed {}", horizontal_speed(&s));
        // After the 0.16 s burst, a second press inside the 0.75 s cooldown does nothing.
        hold(&mut s, 30, |_| {});
        assert!(!s.player.movement.dashing());
        s.input.press_dash(true);
        s.tick();
        s.input.press_dash(false);
        assert!(!s.player.movement.dashing());
        assert!(s.player.vel.is_finite() && s.player.pos.is_finite());
    }

    #[test]
    fn movement_air_dash_holds_height_and_is_spent_once() {
        let mut s = flat();
        hold(&mut s, 1, |i| i.jump = true);
        hold(&mut s, 20, |_| {});
        assert!(!s.player.on_ground);
        let y = s.player.pos.y;
        s.input.press_dash(true);
        s.tick();
        s.input.press_dash(false);
        assert!(s.player.movement.air_dash);
        hold(&mut s, 10, |i| i.forward = true);
        assert!((s.player.pos.y - y).abs() < 0.05, "air dash keeps height");
        assert_eq!(s.player.movement.dash_charges, 0);
    }

    #[test]
    fn movement_air_jump_once_without_toggling_flight() {
        let mut s = flat();
        hold(&mut s, 1, |i| i.jump = true);
        // Past the 0.25 s double-tap flight window, still rising or falling.
        hold(&mut s, 40, |_| {});
        assert!(!s.player.on_ground);
        hold(&mut s, 1, |i| i.jump = true);
        assert!(!s.player.flying, "air jump must not toggle flight");
        assert!(s.player.vel.y > 7.0, "air jump launches: {}", s.player.vel.y);
        hold(&mut s, 8, |_| {});
        let vy = s.player.vel.y;
        hold(&mut s, 1, |i| i.jump = true);
        assert!(s.player.vel.y < vy, "second air jump is refused");
        assert!(!s.player.flying);
    }

    #[test]
    fn movement_quick_double_tap_still_toggles_flight() {
        let mut s = flat();
        hold(&mut s, 1, |i| i.jump = true);
        hold(&mut s, 6, |_| {});
        hold(&mut s, 1, |i| i.jump = true);
        assert!(s.player.flying);
    }

    #[test]
    fn movement_slide_boosts_then_slide_jump_carries_it() {
        let mut s = flat();
        hold(&mut s, 120, |i| { i.forward = true; i.sprint = true; });
        let run = horizontal_speed(&s);
        hold(&mut s, 1, |i| { i.forward = true; i.sprint = true; i.sneak = true; });
        assert!(s.player.movement.sliding);
        assert!(horizontal_speed(&s) > run + 2.0, "slide boost {} vs {run}", horizontal_speed(&s));
        hold(&mut s, 20, |i| { i.forward = true; i.sneak = true; });
        assert!(s.player.movement.sliding);
        hold(&mut s, 1, |i| { i.forward = true; i.sneak = true; i.jump = true; });
        assert!(!s.player.movement.sliding);
        assert!(s.player.vel.y > 0.0);
        // Momentum is carried in the air above sprint speed.
        hold(&mut s, 20, |i| i.forward = true);
        assert!(horizontal_speed(&s) > 9.0, "carried {}", horizontal_speed(&s));
    }

    #[test]
    fn movement_slide_needs_speed_and_ends() {
        let mut s = flat();
        hold(&mut s, 1, |i| i.sneak = true);
        assert!(!s.player.movement.sliding, "standing sneak is not a slide");
        hold(&mut s, 120, |i| { i.forward = true; i.sprint = true; });
        hold(&mut s, 300, |i| i.sneak = true);
        assert!(!s.player.movement.sliding, "slide ends by time or speed");
        assert!(horizontal_speed(&s) < 3.0);
    }

    fn cues(s: &mut Session) -> Vec<crate::audio::Cue> {
        std::mem::take(&mut s.world.adventure.sounds).into_iter().map(|e| e.cue).collect()
    }

    #[test]
    fn movement_actions_queue_their_sounds_once() {
        use crate::audio::Cue;
        let mut s = flat();
        cues(&mut s);
        s.input.press_dash(true);
        s.tick();
        s.input.press_dash(false);
        assert!(cues(&mut s).contains(&Cue::Dash));
        hold(&mut s, 10, |_| {});
        assert!(!cues(&mut s).contains(&Cue::Dash), "one cue per dash");

        hold(&mut s, 120, |i| { i.forward = true; i.sprint = true; });
        cues(&mut s);
        hold(&mut s, 1, |i| { i.forward = true; i.sprint = true; i.sneak = true; });
        assert!(cues(&mut s).contains(&Cue::Slide));

        hold(&mut s, 200, |_| {});
        hold(&mut s, 1, |i| i.jump = true);
        hold(&mut s, 40, |_| {});
        cues(&mut s);
        hold(&mut s, 1, |i| i.jump = true);
        assert!(cues(&mut s).contains(&Cue::AirJump));
        // An ordinary hop lands softly: no thump.
        hold(&mut s, 200, |_| {});
        assert!(!cues(&mut s).contains(&Cue::Land));
    }

    #[test]
    fn movement_long_fall_lands_with_a_thump() {
        use crate::audio::Cue;
        let mut s = flat();
        let p = s.player.pos;
        s.player.pos = p + glam::Vec3::Y * 30.0;
        hold(&mut s, 400, |_| {});
        assert!(s.player.on_ground);
        assert!(cues(&mut s).contains(&Cue::Land));
    }

    #[test]
    fn movement_needs_kinetic_gear() {
        let mut s = bare();
        s.input.press_dash(true);
        s.tick();
        s.input.press_dash(false);
        assert!(!s.player.movement.dashing(), "no greaves, no dash");
        hold(&mut s, 1, |i| i.jump = true);
        hold(&mut s, 40, |_| {});
        let vy = s.player.vel.y;
        hold(&mut s, 1, |i| i.jump = true);
        assert!(s.player.vel.y < vy, "no greaves, no air jump");
        // The slide is a body skill and needs no gear.
        hold(&mut s, 200, |i| { i.forward = true; i.sprint = true; });
        hold(&mut s, 1, |i| { i.forward = true; i.sprint = true; i.sneak = true; });
        assert!(s.player.movement.sliding);
        // Worn greaves from the real inventory unlock the dash.
        s.world.inventory.equipment[crate::world::inventory::EquipSlot::Legs as usize] =
            Some(crate::world::inventory::ItemStack::new(
                crate::world::inventory::Item::Armor(
                    crate::world::inventory::EquipSlot::Legs,
                    crate::world::inventory::ArmorTier::Kinetic,
                ),
                1,
            ));
        hold(&mut s, 200, |_| {});
        s.input.press_dash(true);
        s.tick();
        s.input.press_dash(false);
        assert!(s.player.movement.dashing(), "greaves unlock the dash");
        assert!(!s.player.gear.wallrun, "greaves are not boots");
    }

    /// Sprint along the wall, jump, keep forward held.
    fn run_up_to_wall(s: &mut Session) {
        wall_on_right(s);
        hold(s, 90, |i| { i.forward = true; i.sprint = true; });
        hold(s, 1, |i| { i.forward = true; i.sprint = true; i.jump = true; });
    }

    #[test]
    fn movement_wallrun_holds_height_and_carries_speed() {
        let mut s = flat();
        run_up_to_wall(&mut s);
        let mut ran = false;
        for _ in 0..40 {
            hold(&mut s, 1, |i| { i.forward = true; i.sprint = true; });
            ran |= s.player.movement.wallrunning;
        }
        assert!(ran, "wall run starts beside a wall");
        assert!(s.player.movement.wallrunning);
        assert!(s.player.movement.camera_roll().abs() > 0.05, "camera leans");
        let y = s.player.pos.y;
        hold(&mut s, 60, |i| { i.forward = true; i.sprint = true; });
        assert!(s.player.pos.y > y - 1.0, "low gravity on the wall: {} -> {}", y, s.player.pos.y);
        assert!(horizontal_speed(&s) > 9.5, "run speed {}", horizontal_speed(&s));
        // The run ends on its own; gravity returns and the player lands.
        hold(&mut s, 400, |i| { i.forward = true; i.sprint = true; });
        assert!(!s.player.movement.wallrunning);
        assert!(s.player.vel.is_finite() && s.player.pos.is_finite());
    }

    #[test]
    fn movement_walljump_kicks_away_from_the_wall() {
        let mut s = flat();
        run_up_to_wall(&mut s);
        hold(&mut s, 40, |i| { i.forward = true; i.sprint = true; });
        assert!(s.player.movement.wallrunning);
        let x = s.player.pos.x;
        hold(&mut s, 1, |i| { i.forward = true; i.jump = true; });
        assert!(!s.player.movement.wallrunning);
        assert!(s.player.vel.y > 7.0);
        assert!(s.player.vel.x < -4.0, "pushed off the wall (-X): {}", s.player.vel.x);
        hold(&mut s, 20, |i| i.forward = true);
        assert!(s.player.pos.x < x - 1.0);
        assert_eq!(s.player.movement.air_jumps_used, 0, "wall jump refunds the air jump");
    }

    /// A settled session in Magnetic boots facing an iron or stone wall three
    /// blocks ahead (-Z): 9 wide, 8 tall, `depth` thick, optionally roofed by
    /// a slab of the same block that reaches 6 m back over the player.
    fn magnetic(block: BlockId, depth: i32, roofed: bool) -> Session {
        use crate::world::inventory::{ArmorTier, EquipSlot, Item, ItemStack};
        let mut s = bare();
        s.world.inventory.equipment[EquipSlot::Feet as usize] =
            Some(ItemStack::new(Item::Armor(EquipSlot::Feet, ArmorTier::Magnetic), 1));
        let feet = s.feet();
        for dx in -4..=4 {
            for dy in 0..8 {
                for dz in 0..depth {
                    s.world.set(feet + IVec3::new(dx, dy, -3 - dz), block);
                }
            }
            if roofed {
                for dz in -3..=6 {
                    s.world.set(feet + IVec3::new(dx, 8, dz), block);
                }
            }
        }
        s
    }

    fn upright(s: &Session) -> bool {
        (s.player.up_dir() - Vec3::Y).length() < 1e-3
    }

    #[test]
    fn magnetic_boots_climb_an_iron_wall_onto_its_top() {
        let mut s = magnetic(BlockId::IronBlock, 10, false);
        let y0 = s.player.pos.y;
        let mut on_wall = false;
        for _ in 0..360 {
            hold(&mut s, 1, |i| i.forward = true);
            on_wall |= s.player.mag.face() == Some(IVec3::Z);
        }
        assert!(on_wall, "soles take the wall facing the player");
        assert!(!s.player.mag.gripping(), "grip ends past the top edge");
        assert!(upright(&s) && s.player.on_ground, "standing again");
        assert!(s.player.pos.y > y0 + 7.5, "on top of the 8 m wall: {y0} -> {}", s.player.pos.y);
    }

    #[test]
    fn magnetic_boots_ignore_stone_sneak_and_a_switched_off_world() {
        let mut stone = magnetic(BlockId::Stone, 1, false);
        let mut sneaking = magnetic(BlockId::IronBlock, 1, false);
        let mut off = magnetic(BlockId::IronBlock, 1, false);
        assert!(off.world.rules.systems.set(crate::player::magwalk::SYSTEM, false));
        for _ in 0..180 {
            hold(&mut stone, 1, |i| i.forward = true);
            hold(&mut sneaking, 1, |i| { i.forward = true; i.sneak = true; });
            hold(&mut off, 1, |i| i.forward = true);
            assert!(!stone.player.mag.gripping(), "stone is not metal");
            assert!(!sneaking.player.mag.gripping(), "sneak keeps the soles down");
            assert!(!off.player.mag.gripping(), "the world plays without the boots");
        }
        assert!(stone.player.on_ground && sneaking.player.on_ground && off.player.on_ground);
    }

    #[test]
    fn magnetic_boots_jump_lets_go_and_pushes_off() {
        let mut s = magnetic(BlockId::IronBlock, 1, false);
        hold(&mut s, 120, |i| i.forward = true);
        assert!(s.player.mag.gripping());
        let z = s.player.pos.z;
        hold(&mut s, 1, |i| i.jump = true);
        assert!(!s.player.mag.gripping());
        assert!(s.player.vel.z > 7.0, "pushed along the wall normal (+Z): {}", s.player.vel.z);
        hold(&mut s, 90, |_| {});
        assert!(s.player.pos.z > z + 1.0, "{z} -> {}", s.player.pos.z);
        assert!(upright(&s) && s.player.on_ground);
    }

    #[test]
    fn magnetic_boots_follow_metal_onto_a_ceiling_and_drop_at_its_end() {
        let mut s = magnetic(BlockId::IronBlock, 1, true);
        let y0 = s.player.pos.y;
        hold(&mut s, 300, |i| i.forward = true);
        assert_eq!(s.player.mag.face(), Some(IVec3::NEG_Y), "the grip follows metal onto the ceiling");
        assert!((s.player.pos.y - (y0 + 8.0)).abs() < 0.05, "feet on the ceiling: {}", s.player.pos.y);
        assert!((s.player.up_dir() + Vec3::Y).length() < 1e-3, "hanging");
        // Past the end of the slab the grip ends; the body rolls upright about
        // its heading, so the player still faces the way they were walking.
        hold(&mut s, 400, |i| i.forward = true);
        assert!(!s.player.mag.gripping());
        assert!(upright(&s) && s.player.on_ground);
        assert!(s.player.flat_forward().z > 0.9, "heading kept: {:?}", s.player.flat_forward());
    }

    #[test]
    fn magnetic_boots_walk_down_a_wall_onto_the_floor() {
        let mut s = magnetic(BlockId::IronBlock, 1, false);
        hold(&mut s, 150, |i| i.forward = true);
        assert!(s.player.mag.gripping());
        let y0 = s.player.pos.y;
        hold(&mut s, 300, |i| i.back = true);
        assert!(!s.player.mag.gripping());
        assert!(upright(&s) && s.player.on_ground);
        assert!(s.player.pos.y < y0 - 2.0, "back on the floor: {y0} -> {}", s.player.pos.y);
    }

    #[test]
    fn magnetic_boots_take_a_low_ceiling_with_held_jump_and_drop_from_it() {
        use crate::world::inventory::{ArmorTier, EquipSlot, Item, ItemStack};
        let mut s = bare();
        s.world.inventory.equipment[EquipSlot::Feet as usize] =
            Some(ItemStack::new(Item::Armor(EquipSlot::Feet, ArmorTier::Magnetic), 1));
        let feet = s.feet();
        for dx in -2..=2 {
            for dz in -2..=2 {
                s.world.set(feet + IVec3::new(dx, 3, dz), BlockId::IronBlock);
            }
        }
        let y0 = s.player.pos.y;
        hold(&mut s, 60, |i| i.jump = true);
        assert_eq!(s.player.mag.face(), Some(IVec3::NEG_Y), "held Jump takes the ceiling");
        assert!((s.player.pos.y - (y0 + 3.0)).abs() < 0.05, "feet on the ceiling: {}", s.player.pos.y);
        hold(&mut s, 3, |_| {});
        hold(&mut s, 1, |i| i.jump = true);
        assert!(!s.player.mag.gripping());
        hold(&mut s, 90, |_| {});
        assert!(upright(&s) && s.player.on_ground, "landed upright in a 3 m room");
        assert!((s.player.pos.y - y0).abs() < 0.05, "on the floor: {}", s.player.pos.y);
        assert!(s.player.flat_forward().z < -0.9, "heading kept: {:?}", s.player.flat_forward());
    }

    #[test]
    fn movement_no_wallrun_without_boots() {
        let mut s = bare();
        run_up_to_wall(&mut s);
        for _ in 0..60 {
            hold(&mut s, 1, |i| { i.forward = true; i.sprint = true; });
            assert!(!s.player.movement.wallrunning);
        }
    }

    #[test]
    fn movement_air_strafe_gains_speed_while_turning() {
        // Quake: holding a strafe key while turning toward it adds speed in
        // the air; without boots the same input only bleeds speed off.
        fn strafe(mut s: Session) -> f32 {
            s.input.press_dash(true);
            s.tick();
            s.input.press_dash(false);
            hold(&mut s, 1, |i| i.jump = true);
            hold(&mut s, 18, |_| {});
            let start = horizontal_speed(&s);
            for _ in 0..50 {
                // Hold D and keep the mouse turning so the strafe direction
                // stays just ahead of perpendicular to the velocity, as a
                // player tracking the curve does. right_dir = (cos yaw, sin yaw).
                let heading = s.player.vel.z.atan2(s.player.vel.x);
                s.player.yaw = heading + 1.50;
                hold(&mut s, 1, |i| i.right = true);
                if s.player.on_ground { break; }
            }
            horizontal_speed(&s) - start
        }
        let with_boots = strafe(flat());
        let mut greaves_only = bare();
        greaves_only.player.gear_override.thrusters = true;
        let without = strafe(greaves_only);
        assert!(with_boots > -0.2, "strafing holds speed: {with_boots}");
        assert!(with_boots > without + 0.5, "boots {with_boots} vs none {without}");
    }

    #[test]
    fn movement_speed_cap_rises_with_gear() {
        use crate::world::inventory::Mobility;
        let (none, legs, all) = (
            movement::speed_cap(Mobility::default()),
            movement::speed_cap(Mobility { thrusters: true, wallrun: false }),
            movement::speed_cap(Mobility::ALL),
        );
        assert!(none < legs && legs < all);
        assert!(legs >= movement::DASH_SPEED, "greaves can reach dash speed");
    }

    #[test]
    fn movement_walk_speed_matches_the_old_controller() {
        let mut s = flat();
        hold(&mut s, 240, |i| i.forward = true);
        let v = horizontal_speed(&s);
        assert!((v - crate::world::WALK_SPEED).abs() < 0.05, "walk {v}");
        hold(&mut s, 240, |i| { i.forward = true; i.sprint = true; });
        let v = horizontal_speed(&s);
        assert!((v - crate::world::SPRINT_SPEED).abs() < 0.05, "sprint {v}");
    }

    #[test]
    fn the_same_scenario_hashes_the_same_twice() {
        let scenario = load(scenarios()[0].to_str().unwrap()).unwrap();
        let a = run_scenario(&scenario).unwrap().hash;
        let b = run_scenario(&scenario).unwrap().hash;
        assert_eq!(a, b);
    }
}
