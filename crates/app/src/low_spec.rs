//! Minimum-spec mode: `--low-spec` or `VOXEL_PRESET=minimum`.
//!
//! For machines with integrated graphics or little memory. It shrinks the
//! terrain radius and resolution, drops shadows (or, with
//! `--low-spec-near-shadows`, keeps one 64 m range on a 1024 map), bounce lighting, the analytic
//! LUT sky, the distant horizon and the exact-edit proxy cover (the work a
//! "Editing proxies" stall comes from), and ignores the saved preferences file
//! so a bad earlier choice cannot undo it and the preset is never written back.
//! `--low-spec-near-shadows` keeps one short shadow range (64 m, 1024 map).
use crate::preferences::Preferences;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

static ACTIVE: AtomicBool = AtomicBool::new(false);
static WEAK: AtomicBool = AtomicBool::new(false);

/// Dedicated video memory below this marks a discrete GPU as weak. At the
/// default terrain share a 2-3 GiB card holds about a six-chunk view.
const WEAK_VRAM_MIB: usize = 4096;
/// Installed memory below this marks the machine as weak.
const WEAK_RAM_MIB: u64 = 8 * 1024;
/// Logical processors at or below this mark the machine as weak: streaming,
/// meshing and the horizon share the workers.
const WEAK_THREADS: usize = 4;

/// Why this machine counts as weak, if it does. Call after the adapter is
/// selected: it reads the detected video memory.
pub(crate) fn weak_reason() -> Option<&'static str> {
    if crate::render::integrated_gpu() {
        return Some("integrated GPU");
    }
    let gpu = crate::render::gpu_residency_status();
    if gpu.detected && gpu.dedicated_mib > 0 && gpu.dedicated_mib < WEAK_VRAM_MIB {
        return Some("under 4 GiB video memory");
    }
    if installed_ram_mib().is_some_and(|mib| mib < WEAK_RAM_MIB) {
        return Some("under 8 GiB memory");
    }
    if std::thread::available_parallelism().is_ok_and(|n| n.get() <= WEAK_THREADS) {
        return Some("4 or fewer CPU threads");
    }
    None
}

/// Weak hardware detected at startup (see `detect_weak`).
pub fn weak() -> bool {
    WEAK.load(Ordering::Relaxed)
}

/// Detect weak hardware once the adapter is known and remember the result.
pub fn detect_weak() -> bool {
    let reason = weak_reason();
    if let Some(reason) = reason {
        eprintln!("[quality] weak hardware: {reason}; background_workers={}",
            budget_for(logical_threads(), true, background_workers_arg()));
    }
    WEAK.store(reason.is_some(), Ordering::Relaxed);
    reason.is_some()
}

/// Lowers the calling worker thread below normal priority (Windows only).
#[cfg(windows)]
pub(crate) fn set_background_priority() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThread() -> isize;
        fn SetThreadPriority(thread: isize, priority: i32) -> i32;
    }
    // The pseudo-handle needs no close; -1 is THREAD_PRIORITY_BELOW_NORMAL.
    unsafe { SetThreadPriority(GetCurrentThread(), -1); }
}
#[cfg(not(windows))]
pub(crate) fn set_background_priority() {}

/// Logical threads left to background pools: minus 2, minus 4 when weak.
/// On weak machines `--background-workers=N` (N > 0) replaces the formula.
pub(crate) fn background_budget(logical: usize) -> usize {
    budget_for(logical, weak(), background_workers_arg())
}

static CLAIMED_THREADS: AtomicUsize = AtomicUsize::new(0);

/// Grants up to `want` threads (at least 1) from what `budget` leaves after
/// earlier claims, and records them.
pub(crate) fn claim_background(want: usize, budget: usize) -> usize {
    let left = budget.saturating_sub(CLAIMED_THREADS.load(Ordering::Relaxed));
    let got = want.min(left).max(1);
    CLAIMED_THREADS.fetch_add(got, Ordering::Relaxed);
    got
}

/// Threads claimed by background pools so far.
pub(crate) fn claimed_threads() -> usize {
    CLAIMED_THREADS.load(Ordering::Relaxed)
}

/// `background_budget` without globals: `n` is the argument (0 = absent).
pub(crate) fn budget_for(logical: usize, weak: bool, n: usize) -> usize {
    if weak && n > 0 {
        return n.clamp(1, logical.saturating_sub(1).max(1));
    }
    logical.saturating_sub(if weak { 4 } else { 2 }).max(1)
}

/// Mesh pool size for `logical` threads under `budget` (shared with main.rs).
pub(crate) fn mesh_workers_for(logical: usize, budget: usize) -> usize {
    (logical * 3 / 8).clamp(1, 10).min(budget)
}

/// Terrain worker count before env/reservation caps (shared with terrain.rs).
/// Default keeps the headroom formula; an explicit weak `--background-workers`
/// budget is honoured as given, minus the mesh pool.
pub(crate) fn terrain_workers_for(logical: usize, mesh: usize, budget: usize, explicit: bool) -> usize {
    let left = budget.saturating_sub(mesh).max(1);
    if explicit {
        return left;
    }
    logical.saturating_sub(mesh + (logical / 6).max(2)).max(1).min(left)
}

/// True when `--background-workers=N` (N > 0) is replacing the weak formula.
pub(crate) fn explicit_budget() -> bool {
    weak() && background_workers_arg() > 0
}

/// Unparsed marker for `BACKGROUND_WORKERS`.
const WORKERS_UNSET: usize = usize::MAX;
static BACKGROUND_WORKERS: AtomicUsize = AtomicUsize::new(WORKERS_UNSET);

/// `--background-workers=N` from the command line, parsed once; 0 when
/// absent or unreadable.
pub(crate) fn background_workers_arg() -> usize {
    let cached = BACKGROUND_WORKERS.load(Ordering::Relaxed);
    if cached != WORKERS_UNSET {
        return cached;
    }
    let n = std::env::args().skip(1)
        .find_map(|a| a.strip_prefix("--background-workers=").map(|v| v.trim().parse::<usize>().unwrap_or(0)))
        .unwrap_or(0)
        .min(WORKERS_UNSET - 1);
    BACKGROUND_WORKERS.store(n, Ordering::Relaxed);
    n
}

fn logical_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

#[cfg(windows)]
pub(crate) fn installed_ram_mib() -> Option<u64> {
    #[repr(C)]
    #[derive(Default)]
    struct MemoryStatus {
        length: u32, load: u32, total_phys: u64, avail_phys: u64,
        total_page: u64, avail_page: u64, total_virtual: u64, avail_virtual: u64,
        avail_extended: u64,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" { fn GlobalMemoryStatusEx(status: *mut MemoryStatus) -> i32; }
    let mut status = MemoryStatus { length: std::mem::size_of::<MemoryStatus>() as u32, ..Default::default() };
    // Correct MEMORYSTATUSEX layout; initialized writable storage lives through
    // this synchronous read-only OS query. No handles are acquired.
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    (ok != 0).then_some(status.total_phys / (1024 * 1024))
}
#[cfg(not(windows))]
pub(crate) fn installed_ram_mib() -> Option<u64> { None }

/// `--low-spec-near-shadows`: the minimum preset (and the integrated
/// benchmark) keeps one short shadow range instead of none. Off by default.
pub fn near_shadows() -> bool {
    std::env::args().skip(1).any(|a| a == "--low-spec-near-shadows")
}

/// Receiver range and map edge used when `near_shadows` is on.
pub const NEAR_SHADOW_RANGE_M: u32 = 64;
pub const NEAR_SHADOW_MAP_SIZE: u32 = 1024;

/// Off: shadows disabled (the old path). On: enabled, 1024 map, 64 m range.
/// Must run before the renderer builds its shadow map.
fn apply_preset_shadows(near: bool) {
    if near {
        crate::render::shadow::set_shadow_map_size(NEAR_SHADOW_MAP_SIZE);
        crate::render::shadow::set_near_range_m(NEAR_SHADOW_RANGE_M);
        crate::render::shadow::set_enabled(true);
    } else {
        crate::render::shadow::set_enabled(false);
    }
}

pub fn requested() -> bool {
    std::env::args().skip(1).any(|a| a == "--low-spec" || a == "--low-spec-near-shadows")
        || std::env::var("VOXEL_PRESET").is_ok_and(|v| v.eq_ignore_ascii_case("minimum"))
}

pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// Lean render paths, resolved once on first use: the environment variable
/// when set, else on under the low-spec preset, else today's default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LeanPaths {
    pub terrain_prepass: bool,
    pub cloud_lean_march: bool,
    pub terrain_lean: bool,
    pub horizon_merge: bool,
    pub cave_water_fast: bool,
    /// Depth prepass draws only chunks within this many chunks of the eye
    /// (Chebyshev); farther chunks write depth in the main pass. 0 = unlimited.
    pub terrain_prepass_range_chunks: u32,
}

impl LeanPaths {
    /// Today's default with no preset and no variables.
    /// The depth prepass is on for every adapter since 2026-11-29. RTX 4090, same exe, one pose each:
    /// Planet 0.5 m, view 64, 3840x2035, 24 M triangles: terrain 45.7 -> 29.5 ms (17 -> 26 fps);
    /// Hills, view 12, 1080p, two interleaved rounds: terrain 10.0 -> 8.5 ms (59 -> 66 fps).
    /// No switch: AXIOM_TERRAIN_PREPASS was removed (ENG-REN-CAL016, no measured gain from an A/B).
    pub const DEFAULT: Self = Self {
        terrain_prepass: true, cloud_lean_march: false, terrain_lean: false,
        horizon_merge: false, cave_water_fast: true, terrain_prepass_range_chunks: 0,
    };
    /// Values under the low-spec preset.
    pub const LOW: Self = Self {
        terrain_prepass: true, cloud_lean_march: true, terrain_lean: true,
        horizon_merge: true, cave_water_fast: true, terrain_prepass_range_chunks: 12,
    };

    /// Precedence: variable, then preset, then default. `var` returns a set variable's value.
    pub fn resolve_with(low: bool, var: impl Fn(&str) -> Option<String>) -> Self {
        let base = if low { Self::LOW } else { Self::DEFAULT };
        let on = |name: &str, fallback: bool| var(name).map_or(fallback, |v| v == "1");
        Self {
            terrain_prepass: base.terrain_prepass,
            cloud_lean_march: on("AXIOM_CLOUD_LEAN_MARCH", base.cloud_lean_march),
            terrain_lean: on("AXIOM_TERRAIN_LEAN", base.terrain_lean),
            horizon_merge: on("AXIOM_HORIZON_MERGE", base.horizon_merge),
            cave_water_fast: var("VOXEL_CAVE_WATER_FAST").map_or(base.cave_water_fast, |v| v != "0"),
            terrain_prepass_range_chunks: var("AXIOM_TERRAIN_PREPASS_RANGE")
                .and_then(|v| v.trim().parse::<u32>().ok())
                .map_or(base.terrain_prepass_range_chunks, |v| v.min(1024)),
        }
    }

    /// Session log header line with the five resolved values.
    pub fn line(&self, low: bool) -> String {
        format!(
            "[lean] preset_low={low} terrain_prepass={} cloud_lean_march={} terrain_lean={} horizon_merge={} cave_water_fast={} terrain_prepass_range_chunks={}",
            self.terrain_prepass, self.cloud_lean_march, self.terrain_lean, self.horizon_merge, self.cave_water_fast,
            self.terrain_prepass_range_chunks
        )
    }
}

/// Resolved lean paths. The preset counts when `--low-spec`/`VOXEL_PRESET=minimum`
/// was requested or the preset was applied before the first call.
pub fn lean_paths() -> LeanPaths {
    LEAN_PATHS.get_or_init(|| {
        let early = !active() && !requested() && auto_low_early();
        let low = active() || requested() || early;
        let paths = LeanPaths::resolve_with(low, |name| std::env::var(name).ok());
        crate::perf::session_log::header(paths.line(low));
        if early {
            crate::perf::session_log::header("[lean] early_auto=true source=cores".to_string());
        }
        (paths, low)
    }).0
}

static LEAN_PATHS: std::sync::OnceLock<(LeanPaths, bool)> = std::sync::OnceLock::new();

/// The resolved lean paths without resolving them (None until first use);
/// read by the headless `low_spec_preset_probe`.
pub fn lean_resolved() -> Option<LeanPaths> {
    LEAN_PATHS.get().map(|(p, _)| *p)
}

/// Opt-in (`preset_auto`, default off) and `VOXEL_PRESET` unset: the
/// cores-only suggestion is already "minimum" before the adapter is known, so
/// the pipeline-bound lean paths are built low instead of left pending.
fn auto_low_early() -> bool {
    let cores = std::thread::available_parallelism().map_or(0, |n| n.get());
    preset_auto() && !env_preset_set() && suggested(cores, false).1 == "cores"
}

/// The preset flag the lean paths were actually resolved with (includes
/// `auto_low_early`); false until resolved.
pub fn lean_low() -> bool {
    LEAN_PATHS.get().is_some_and(|(_, low)| *low)
}

/// True when the lean paths were resolved low from `auto_low_early`.
pub fn lean_early() -> bool {
    LEAN_PATHS.get().is_some_and(|(_, low)| *low) && !requested() && auto_low_early()
}

/// True when the lean paths were resolved without the preset and the preset
/// was applied afterwards (e.g. auto preset): they keep their non-low values.
pub fn lean_stale() -> bool {
    LEAN_PATHS.get().is_some_and(|(_, low)| !*low && active())
}

/// Lean paths for per-frame readers. When stale (auto preset applied after
/// resolution) the paths that need no pipeline rebuild, cloud lean march and
/// horizon merge, take the low preset's value unless their variable is set.
/// Pipeline-bound paths (lean terrain, cave water; the prepass is always on) keep `lean_paths`.
pub fn lean_live() -> LeanPaths {
    let p = lean_paths();
    if !lean_stale() {
        return p;
    }
    let low = *LEAN_LIVE.get_or_init(|| {
        let low = LeanPaths::resolve_with(true, |name| std::env::var(name).ok());
        crate::perf::session_log::header(format!(
            "[lean] live cloud_lean_march={} horizon_merge={} pending={}",
            low.cloud_lean_march, low.horizon_merge, pending_of(p, low).join(",")
        ));
        low
    });
    LeanPaths { cloud_lean_march: low.cloud_lean_march, horizon_merge: low.horizon_merge, ..p }
}

/// Pipeline-bound paths the low preset turns on that stay off in `p`.
fn pending_of(p: LeanPaths, low: LeanPaths) -> Vec<&'static str> {
    [
        ("terrain_lean", low.terrain_lean && !p.terrain_lean),
        ("cave_water_fast", low.cave_water_fast && !p.cave_water_fast),
    ]
    .into_iter()
    .filter_map(|(name, pending)| pending.then_some(name))
    .collect()
}

/// Pipeline-bound lean paths the applied low preset wants but this session
/// built without (stale resolution); they take effect from a `--low-spec` or
/// `VOXEL_PRESET=minimum` start. Empty when not stale or never resolved.
pub fn lean_pending() -> Vec<&'static str> {
    if LEAN_PATHS.get().is_none() || !lean_stale() {
        return Vec::new();
    }
    pending_of(lean_paths(), LeanPaths::resolve_with(true, |name| std::env::var(name).ok()))
}

static LEAN_LIVE: std::sync::OnceLock<LeanPaths> = std::sync::OnceLock::new();

/// Per-interval perf tag of the live lean paths, e.g. `lean=PC-H-W live=1`
/// (prepass, cloud march, terrain lean, horizon merge, cave water; `-` off).
/// Empty until the paths are resolved, so logging never forces resolution.
pub fn lean_tag() -> String {
    if LEAN_PATHS.get().is_none() {
        return String::new();
    }
    let p = lean_live();
    let flag = |on: bool, c: char| if on { c } else { '-' };
    format!(
        " lean={}{}{}{}{} live={}",
        flag(p.terrain_prepass, 'P'), flag(p.cloud_lean_march, 'C'), flag(p.terrain_lean, 'T'),
        flag(p.horizon_merge, 'H'), flag(p.cave_water_fast, 'W'), u8::from(lean_live_upgraded())
    )
}

/// True when `lean_live` upgraded the per-frame paths this session.
pub fn lean_live_upgraded() -> bool {
    LEAN_LIVE.get().is_some() && lean_stale()
}

static PRESET_AUTO: AtomicBool = AtomicBool::new(false);

/// Preference `preset_auto` (manual when off, the default): apply `suggested` at startup.
pub fn preset_auto() -> bool {
    PRESET_AUTO.load(Ordering::Relaxed)
}

pub fn set_preset_auto(on: bool) {
    PRESET_AUTO.store(on, Ordering::Relaxed);
}

/// Preset that fits the machine and why: `("minimum", "cores"|"adapter")`
/// when cores <= 4 or the adapter is integrated, else `("default", "none")`.
pub fn suggested(logical_cores: usize, adapter_is_integrated: bool) -> (&'static str, &'static str) {
    if logical_cores <= WEAK_THREADS {
        ("minimum", "cores")
    } else if adapter_is_integrated {
        ("minimum", "adapter")
    } else {
        ("default", "none")
    }
}

/// Session log header line for the suggestion: preset, reason, source, applied.
pub fn preset_line(name: &str, reason: &str, auto: bool, applied: bool, p: &Preferences) -> String {
    let source = if auto { "auto" } else { "manual" };
    format!(
        "[preset] suggested_preset={name} reason={reason} source={source} applied={applied} near_ground_detail_m={} weak_sim_quota={}",
        p.near_ground_detail_m, p.weak_sim_quota
    )
}

/// Once the adapter is known: log the suggestion, and in auto mode
/// when not already low-spec and `VOXEL_PRESET` is unset, apply the minimum
/// preset. True when it was applied.
pub fn apply_suggested(p: &mut Preferences, allowed: bool) -> bool {
    let cores = std::thread::available_parallelism().map_or(0, |n| n.get());
    let (name, reason) = suggested(cores, crate::render::integrated_gpu());
    let use_it = allowed && suggested_would_apply(name);
    crate::perf::session_log::header(preset_line(name, reason, preset_auto(), use_it, p));
    PRESET_APPLIED.store(use_it, Ordering::Relaxed);
    if use_it {
        apply(p);
    }
    use_it
}

static PRESET_APPLIED: AtomicBool = AtomicBool::new(false);
static REPORTED: AtomicBool = AtomicBool::new(false);

/// Startup hardware report: what this machine is, what the detector made of it and which quality profile is
/// running. Written once per launch to stderr, to the perf session log and to `hardware.txt` next to the world
/// saves, so a player on a machine nobody has seen can send one small file instead of describing the PC. Every
/// value comes from the same functions the decision uses (`suggested`, `weak_reason`, `gpu_residency_status`), so
/// the report cannot drift from the behaviour. `render_scale` is the scale the frame is drawn at, not the stored
/// preference: with `auto_quality` on, a strong machine draws at 100 % whatever the file says. No new dependency:
/// the CPU brand comes from `PROCESSOR_IDENTIFIER`, memory from `installed_ram_mib`, the rest from the selected
/// adapter.
pub fn report_hardware(adapter: &str, p: &Preferences) {
    if REPORTED.swap(true, Ordering::Relaxed) {
        return;
    }
    let cores = logical_threads();
    let gpu = crate::render::gpu_residency_status();
    let integrated = crate::render::integrated_gpu();
    let (name, reason) = suggested(cores, integrated);
    let cpu = std::env::var("PROCESSOR_IDENTIFIER").unwrap_or_else(|_| "unknown".to_string());
    let ram = installed_ram_mib().map_or_else(|| "?".to_string(), |mib| mib.to_string());
    let view = crate::render::render_distance_settings();
    let line = format!(
        "[hardware] cpu=\"{cpu}\" logical_threads={cores} ram_mib={ram} arch={} os={} gpu=\"{adapter}\" \
integrated={integrated} dedicated_mib={} os_budget_mib={} class={} weak_reason=\"{}\" suggested_preset={name} \
suggested_reason={reason} preset_active={} preset_applied={} auto_quality={} auto_restore={} \
view_chunks={} lod_start_chunks={} lod_levels={} render_scale={} stored_render_scale={}",
        std::env::consts::ARCH, std::env::consts::OS, gpu.dedicated_mib, gpu.os_budget_mib,
        if weak() { "weak" } else { "strong" }, weak_reason().unwrap_or("none"),
        active(), preset_applied(), crate::quality::auto_enabled(), crate::quality::restore_enabled(),
        view.view_distance_chunks, view.lod_start_chunks, view.lod_levels,
        crate::render::scene_scale_percent(), p.render_scale
    );
    eprintln!("{line}");
    crate::perf::session_log::header(line.clone());
    // Best effort: a read-only save directory must not stop the game. `save_directory` is the directory the
    // world saves already live in, so the file is findable (and empty-safe) without the preferences path.
    let _ = std::fs::write(crate::world::storage::save_directory().join("hardware.txt"), format!("{line}\n"));
}


/// Whether `apply_suggested` would apply the suggested preset `name` now
/// (no side effects; also read by the headless `low_spec_preset_probe`).
pub fn suggested_would_apply(name: &str) -> bool {
    preset_auto() && !active() && !env_preset_set() && name == "minimum"
}

/// True when `VOXEL_PRESET` is set to any value: an explicit choice that the
/// auto preset source never overrides.
pub fn env_preset_set() -> bool {
    std::env::var_os("VOXEL_PRESET").is_some()
}

/// True when `apply_suggested` applied the minimum preset this session.
pub fn preset_applied() -> bool {
    PRESET_APPLIED.load(Ordering::Relaxed)
}

/// Ground detail the minimum preset picks: Reduced when a near distance is saved, else Off.
pub fn preset_ground_detail(near_ground_detail_m: u32) -> crate::mesh::GroundDetail {
    if near_ground_detail_m == 0 {
        crate::mesh::GroundDetail::Off
    } else {
        crate::mesh::GroundDetail::Reduced
    }
}

/// Installs the minimum preset's ground detail for `near_ground_detail_m`
/// without remeshing. Reached by the headless `low_spec_preset_probe`
/// `apply_ground_detail` field; returns the level installed.
pub(crate) fn apply_preset_ground_detail(near_ground_detail_m: u32) -> crate::mesh::GroundDetail {
    let level = preset_ground_detail(near_ground_detail_m);
    crate::mesh::set_ground_detail(level, false);
    level
}

/// Overwrite every cost-driving preference. Autosave stays on but is rare.
/// The saved near ground detail distance and weak simulation caps are kept:
/// a non-zero distance keeps reduced ground detail, as `weak_profile` does.
pub fn apply(p: &mut Preferences) {
    *p = preset_preferences(p);
    ACTIVE.store(true, Ordering::Relaxed);
    apply_sim_quota(p.weak_sim_quota);
    if lean_stale() {
        crate::perf::session_log::header("[lean] stale=true preset applied after the lean paths were resolved".to_string());
    }
    apply_preset_shadows(near_shadows());
    crate::render::sky_volume::set_enabled(false);
}

/// The preferences `apply` writes, with no side effects (read by the headless
/// `low_spec_preset_probe` so a scenario can see the preset without applying it).
pub fn preset_preferences(p: &Preferences) -> Preferences {
    let ground_detail = preset_ground_detail(p.near_ground_detail_m);
    Preferences {
        vsync: true,
        fxaa: false,
        atmosphere: 0,
        view: 5,
        lod: 3,
        levels: 2,
        horizon_m: crate::render::MIN_HORIZON_RANGE_M,
        cpu: 256,
        gpu: 0,
        mesh: 192,
        edited: 64,
        interval: 120,
        width: 1024,
        height: 576,
        fullscreen: false,
        cloud_scale: 4,
        // Volumetric clouds alone took 294 ms a frame on an Intel UHD 770.
        clouds: false,
        render_scale: crate::render::MIN_SCENE_SCALE_PERCENT, // slider may go to 33 once active
        indirect_lighting: false,
        ground_detail,
        ..*p
    }
}

/// Weak hardware (`detect_weak`). Unlike `apply`, this keeps the window and
/// the player's later choices. On an integrated GPU, shadows and the sky
/// volume stay off on every launch (they are not saved settings). The profile
/// itself is applied only when the player has no saved preferences.
///
/// Fragment cost dominates on an integrated GPU: an Intel UHD 770 spent about
/// 75 ns of terrain shading per pixel (2026-11-16, 1080p), while the view
/// radius moved the frame far less (6 chunks 164 ms, 12 chunks 218 ms at the
/// same resolution). So resolution drops further than distance; clouds alone
/// cost 294 ms there. A six-chunk view fits a 2-3 GiB card's terrain budget.
pub fn apply_integrated(p: &mut Preferences, first_run: bool) {
    let integrated = crate::render::integrated_gpu();
    if integrated {
        crate::render::shadow::set_wind_shadow_interval(3);
        crate::render::shadow::set_enabled(false);
        crate::render::sky_volume::set_enabled(false);
    }
    eprintln!("[quality] weak hardware: {}{}",
        if integrated { "shadows off" } else { "shadows kept" },
        if first_run { "; first run, low profile applied" } else { "; saved preferences kept" });
    apply_sim_quota(p.weak_sim_quota);
    if !first_run {
        return;
    }
    let keep = p.weak_sim_quota;
    *p = weak_profile(p, integrated);
    p.weak_sim_quota = keep;
}

/// The first-run profile `apply_integrated` writes, with no side effects
/// (read by the headless `low_spec_preset_probe`).
pub fn weak_profile_preview(p: &Preferences, integrated: bool) -> Preferences {
    Preferences { weak_sim_quota: p.weak_sim_quota, ..weak_profile(p, integrated) }
}

static SIM_QUOTA: AtomicBool = AtomicBool::new(false);

/// Whether the weak-CPU water and granular caps were switched on.
pub fn weak_sim_quota() -> bool {
    SIM_QUOTA.load(Ordering::Relaxed)
}

/// Per-tick water, granular and thermal cell caps `weak_sim_quota` installs.
pub const WEAK_SIM_CAPS: (u32, u32, u32) = (4096, 2048, 2048);

/// Opt-in per-tick caps; off leaves the quotas as preferences set them.
/// Also reached by the headless `low_spec_preset_probe` `apply_quota` field.
pub(crate) fn apply_sim_quota(on: bool) {
    SIM_QUOTA.store(on, Ordering::Relaxed);
    if on {
        let (water, granular, thermal) = WEAK_SIM_CAPS;
        crate::simulation::set_water_cell_quota(water);
        crate::simulation::set_granular_cell_quota(granular);
        crate::simulation::set_thermal_cell_quota(thermal);
        let (contacts, fractures) = WEAK_RIGID_CAPS;
        crate::simulation::rigid::contact::set_rigid_contact_quota(contacts);
        crate::simulation::rigid::fracture::set_rigid_fracture_quota(fractures);
    }
}

/// Per-tick rigid body-pair contact and fracture caps `weak_sim_quota` installs.
pub const WEAK_RIGID_CAPS: (u32, u32) = (96, 4);

/// Live `(contacts, fractures)` rigid quotas (0 = unlimited).
pub(crate) fn rigid_quotas() -> (u32, u32) {
    (crate::simulation::rigid::contact::rigid_contact_quota(),
        crate::simulation::rigid::fracture::rigid_fracture_quota())
}

/// Puts the rigid contact and fracture quotas back to saved values.
pub(crate) fn restore_rigid_quota((contacts, fractures): (u32, u32)) {
    crate::simulation::rigid::contact::set_rigid_contact_quota(contacts);
    crate::simulation::rigid::fracture::set_rigid_fracture_quota(fractures);
}

/// Puts the caps flag and the water, granular and thermal quotas back to saved
/// values. Reached by the headless `low_spec_preset_probe` `restore` field.
pub(crate) fn restore_sim_quota(on: bool, (water, granular, thermal): (u32, u32, u32)) {
    SIM_QUOTA.store(on, Ordering::Relaxed);
    crate::simulation::set_water_cell_quota(water);
    crate::simulation::set_granular_cell_quota(granular);
    crate::simulation::set_thermal_cell_quota(thermal);
}

/// Applies the integrated profile to the benchmark's render settings, so a
/// benchmark measures what a first-run laptop player gets.
pub fn apply_benchmark_integrated() -> BenchProfile {
    let p = weak_profile(&Preferences::default(), true);
    apply_sim_quota(p.weak_sim_quota);
    crate::render::set_clouds_enabled(p.clouds);
    crate::render::set_indirect_lighting_enabled(p.indirect_lighting);
    crate::render::set_scene_scale_percent(p.render_scale as u32);
    apply_preset_shadows(near_shadows());
    crate::render::sky_volume::set_enabled(false);
    let profile = BenchProfile::from_prefs(&p);
    let full = bench_full_profile();
    if full {
        profile.apply();
    }
    println!("{}", profile.line(full));
    profile
}

/// Dev switch `VOXEL_BENCH_FULL_PROFILE=1`: the integrated benchmark also
/// applies ground detail, detail levels, horizon range and memory budgets.
/// Off by default so older benchmark numbers stay comparable.
pub fn bench_full_profile() -> bool {
    crate::dev_switches::is("VOXEL_BENCH_FULL_PROFILE", "1")
}

/// Read-only view of what `--benchmark-profile=integrated` would apply, built
/// from the same `weak_profile` without touching any setter. `matches_weak`
/// checks the carried struct against `weak_profile` field for field.
pub fn bench_profile_json() -> serde_json::Value {
    let p = weak_profile(&Preferences::default(), true);
    let b = BenchProfile::from_prefs(&p);
    let matches_weak = b.view == p.view && b.lod == p.lod && b.ground_detail == p.ground_detail
        && b.levels == p.levels && b.horizon_m == p.horizon_m && b.cpu == p.cpu && b.mesh == p.mesh
        && b.clouds == p.clouds && b.indirect_lighting == p.indirect_lighting
        && b.render_scale == p.render_scale as u32 && b.sim_quota == p.weak_sim_quota;
    let full = bench_full_profile();
    serde_json::json!({
        "full": full, "view": b.view, "lod": b.lod, "levels": b.levels,
        "ground_detail": format!("{:?}", b.ground_detail), "horizon_m": b.horizon_m,
        "cpu_mib": b.cpu, "mesh_mib": b.mesh, "clouds": b.clouds,
        "indirect_lighting": b.indirect_lighting, "scale_pct": b.render_scale,
        "sim_quota": b.sim_quota, "near_shadows": b.near_shadows,
        "near_shadow_range_m": if b.near_shadows { NEAR_SHADOW_RANGE_M } else { 0 },
        "shadow_range_m": crate::render::shadow::near_range_m(),
        "shadow_map_size": crate::render::shadow::shadow_map_size(), "matches_weak": matches_weak, "line": b.line(full),
        "background_workers": background_budget(logical_threads()),
        "background_workers_arg": background_workers_arg(),
        "background_formula": budget_for(logical_threads(), weak(), 0),
        "logical_threads": logical_threads(), "weak": weak(),
        // Weak four-thread budgets for N = 0 (formula), 1, 2, 3 and the
        // mesh pool each one allows, so a sweep can see what N changes.
        "four_thread_budget": (0..=3usize).map(|n| budget_for(4, true, n)).collect::<Vec<_>>(),
        "four_thread_mesh": (0..=3usize).map(|n| mesh_workers_for(4, budget_for(4, true, n))).collect::<Vec<_>>(),
        "four_thread_terrain": (0..=3usize).map(|n| {
            let budget = budget_for(4, true, n);
            terrain_workers_for(4, mesh_workers_for(4, budget), budget, n > 0)
        }).collect::<Vec<_>>(),
        "explicit_budget": explicit_budget(),
    })
}

/// The weak-profile values the integrated benchmark carries to its caller.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BenchProfile {
    pub view: i32,
    pub lod: i32,
    pub ground_detail: crate::mesh::GroundDetail,
    pub levels: u8,
    pub horizon_m: u32,
    pub cpu: usize,
    pub mesh: usize,
    pub clouds: bool,
    pub indirect_lighting: bool,
    pub render_scale: u32,
    pub sim_quota: bool,
    /// `--low-spec-near-shadows`: shadows kept at 64 m with a 1024 map.
    pub near_shadows: bool,
}

impl BenchProfile {
    fn from_prefs(p: &Preferences) -> Self {
        Self { view: p.view, lod: p.lod, ground_detail: p.ground_detail, levels: p.levels,
            horizon_m: p.horizon_m, cpu: p.cpu, mesh: p.mesh, clouds: p.clouds,
            indirect_lighting: p.indirect_lighting, render_scale: p.render_scale as u32,
            sim_quota: p.weak_sim_quota, near_shadows: near_shadows() }
    }

    /// One `[bench] profile` line with every value the benchmark applied;
    /// the full-profile fields are marked as skipped when the switch is off.
    pub fn line(&self, full: bool) -> String {
        let base = format!(
            "[bench] profile full={} clouds={} indirect={} scale_pct={} shadows={} sky_volume=false sim_quota={} view={} lod={} background_workers={} near_shadows={}",
            full, self.clouds, self.indirect_lighting, self.render_scale, self.near_shadows, self.sim_quota, self.view, self.lod,
            background_budget(logical_threads()), self.near_shadows
        );
        if full {
            format!("{base} levels={} ground_detail={:?} horizon_m={} cpu_mib={} mesh_mib={}",
                self.levels, self.ground_detail, self.horizon_m, self.cpu, self.mesh)
        } else {
            format!("{base} levels=skipped ground_detail=skipped horizon_m=skipped cpu_mib=skipped mesh_mib=skipped")
        }
    }

    /// Applies the extra fields through the setters used for saved preferences.
    fn apply(&self) {
        crate::mesh::set_ground_detail(self.ground_detail, false);
        crate::render::set_horizon_range_m(self.horizon_m);
        crate::render::set_render_distance_settings(crate::render::RenderDistanceSettings {
            view_distance_chunks: self.view,
            lod_start_chunks: self.lod,
            lod_levels: self.levels,
        });
        let (_, gpu) = crate::render::world_residency_budgets_mib();
        crate::render::set_world_residency_budgets_mib(self.cpu, gpu);
        crate::render::set_mesh_budget_mib(self.mesh);
    }
}

fn weak_profile(p: &Preferences, integrated: bool) -> Preferences {
    Preferences {
        clouds: false,
        cloud_scale: 4,
        indirect_lighting: false,
        render_scale: if integrated { 60 } else { 85 },
        view: 6,
        // UHD 770: 14 ns/triangle, so one ring nearer cuts far terrain triangles.
        lod: if integrated { 3 } else { 4 },
        levels: 2,
        horizon_m: 2048,
        cpu: 192,
        mesh: 192,
        // Below about 1M pixels the UHD 770 terrain pass was triangle-bound,
        // and ground cover is most of the near triangles.
        ground_detail: if integrated && p.near_ground_detail_m == 0 {
            crate::mesh::GroundDetail::Off
        } else {
            crate::mesh::GroundDetail::Reduced
        },
        ..*p
    }
}

/// True when the preferences were last tuned for another adapter class.
pub fn class_changed(stored: Option<&str>, weak_now: bool) -> bool {
    let now = if weak_now { "weak" } else { "strong" };
    stored.map(str::trim) != Some(now)
}

fn class_path() -> std::path::PathBuf {
    crate::world::storage::preference_read_path().with_extension("gpu_class")
}

/// Compares the stored adapter class with the current one and records it.
pub fn take_class_change(weak_now: bool) -> bool {
    let path = class_path();
    let stored = std::fs::read_to_string(&path).ok();
    let changed = class_changed(stored.as_deref(), weak_now);
    if changed {
        let _ = std::fs::write(&path, if weak_now { "weak" } else { "strong" });
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn class_change_detects_new_adapter() {
        assert!(class_changed(None, true));
        assert!(class_changed(Some("strong"), true));
        assert!(!class_changed(Some("weak\n"), true));
    }

    #[test]
    fn minimum_preset_is_cheap_and_survives_sanitising() {
        let mut p = Preferences::default();
        apply(&mut p);
        assert!(p.view <= 8 && p.lod < p.view && p.lod >= 2);
        assert!(!p.indirect_lighting && !p.fxaa && p.atmosphere == 0 && !p.clouds);
        assert_eq!(p.cloud_scale, 4);
        assert!(active());
        assert!(!crate::render::shadow::enabled());
    }

    #[test]
    fn suggested_preset_from_cores_and_adapter() {
        assert_eq!(suggested(4, false), ("minimum", "cores"));
        assert_eq!(suggested(8, true), ("minimum", "adapter"));
        assert_eq!(suggested(8, false), ("default", "none"));
    }

    #[test]
    fn integrated_profile_keeps_near_terrain_and_a_saved_choice() {
        let mut p = Preferences::default();
        apply_integrated(&mut p, true);
        assert!(!p.clouds && !p.indirect_lighting && p.render_scale < 100);
        // Short, cheap view, still sharp to four chunks.
        assert!(p.view <= 6 && p.lod >= 3 && p.lod < p.view);
        assert_eq!(weak_profile_preview(&Preferences::default(), true).lod, 3);
        let mut saved = Preferences { clouds: true, view: 20, ..Preferences::default() };
        apply_integrated(&mut saved, false);
        assert!(saved.clouds && saved.view == 20);
    }
}
