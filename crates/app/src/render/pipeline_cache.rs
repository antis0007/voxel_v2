//! Driver pipeline cache kept on disk, so later launches skip shader compiles.
//!
//! Only Vulkan supports `Features::PIPELINE_CACHE` in wgpu 27; elsewhere this is
//! a no-op and every pipeline keeps `cache: None`.
use std::path::PathBuf;

/// Largest cache file read back; a bigger one is ignored and rebuilt.
const MAX_BYTES: u64 = 64 * 1024 * 1024;

/// The `--defer-pipelines` launch flag (or `VOXEL_DEFER_PIPELINES=1`) builds
/// pipelines the first frame never draws on first use instead of at bootstrap.
/// Off by default; parsed once.
pub(crate) fn defer_pipelines() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| prewarm_pipelines() || std::env::args().any(|arg| arg == "--defer-pipelines")
        || std::env::var("VOXEL_DEFER_PIPELINES").is_ok_and(|v| v.trim() == "1"))
}

/// The `--prewarm-pipelines` launch flag (or `VOXEL_PREWARM_PIPELINES=1`) defers
/// non-first-frame pipelines and builds them on one background thread after the
/// first world frame. Off by default; parsed once.
pub(crate) fn prewarm_pipelines() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().any(|arg| arg == "--prewarm-pipelines")
        || std::env::var("VOXEL_PREWARM_PIPELINES").is_ok_and(|v| v.trim() == "1"))
}

/// Compiles the independent startup WGSL modules on worker threads; on by
/// default, off (sequential on the calling thread) when
/// `VOXEL_PARALLEL_SHADER_MODULES=0`.
pub(crate) fn parallel_shader_modules() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| parallel_pipeline_init()
        || !std::env::var("VOXEL_PARALLEL_SHADER_MODULES").is_ok_and(|v| v.trim() == "0"))
}

/// Bootstrap pipelines build as 13 split jobs by default. `--serial-pipeline-groups`
/// or a set `VOXEL_PIPELINE_THREADS` selects the 11-job grouping. Parsed once.
pub(crate) fn split_bootstrap_groups() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| parallel_pipeline_init()
        || (!std::env::args().any(|arg| arg == "--serial-pipeline-groups")
            && std::env::var_os("VOXEL_PIPELINE_THREADS").is_none()))
}

/// The `--parallel-pipeline-init` launch flag compiles first-frame shader modules
/// and bootstrap pipeline groups on at most `min(available_parallelism, 4)`
/// workers, sharing the one disk-backed cache. Off by default; parsed once.
pub(crate) fn parallel_pipeline_init() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().any(|arg| arg == "--parallel-pipeline-init"))
}

/// The `--parallel-prewarm` launch flag runs background prewarm jobs (tier 0
/// early and the after-first-frame batch) on up to two workers instead of one.
/// Off by default; parsed once. `--prewarm-threads=N` still wins when given.
pub(crate) fn parallel_prewarm() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().any(|arg| arg == "--parallel-prewarm"))
}

/// The `--defer-shader-modules` launch flag leaves WGSL modules owned only by
/// deferred or prewarmed pipelines uncompiled at construction; each compiles on
/// first use (draw site or prewarm worker). Off by default; parsed once.
pub(crate) fn defer_shader_modules() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().any(|arg| arg == "--defer-shader-modules"))
}

/// The `--lazy-secondary-pipelines` launch flag leaves the portal composite and
/// far-voxel pipelines unbuilt until their first active draw. Off by default
/// (eager startup); parsed once.
pub(crate) fn lazy_secondary_pipelines() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().any(|arg| arg == "--lazy-secondary-pipelines"))
}

/// The `--lazy-portal-pipelines` launch flag (alias `--lazy-portal-pipeline`)
/// leaves the portal composite pipelines and their WGSL module uncompiled until
/// the first composite that draws a portal view, then builds them through the
/// shared disk-backed `PipelineCache`. Off by default (eager startup); parsed once.
pub(crate) fn lazy_portal_pipeline() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args()
        .any(|arg| arg == "--lazy-portal-pipelines" || arg == "--lazy-portal-pipeline"))
}

/// `--lazy-horizon-pipeline` (default off): the horizon backdrop draws with the
/// world pipeline, so this defers the one horizon-only pipeline, the shadow
/// horizon caster, to its first non-empty draw. Parsed once.
pub(crate) fn lazy_horizon_pipeline() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().any(|arg| arg == "--lazy-horizon-pipeline"))
}

/// The `--lazy-postprocess-pipelines` launch flag leaves the scene resolve
/// pipelines and their WGSL module unbuilt until the first resolve draw; the
/// present pipeline stays eager. Off by default; parsed once.
pub(crate) fn lazy_postprocess_pipelines() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| lazy_postprocess_render_pipelines()
        || std::env::args().any(|arg| arg == "--lazy-postprocess-pipelines"))
}

/// The `--lazy-postprocess-render-pipelines` launch flag implies
/// `--lazy-postprocess-pipelines` and also leaves the pixel present module and
/// pipeline unbuilt until the first present draw (built there through the
/// shared disk cache and timed as lazy). Off by default; parsed once.
pub(crate) fn lazy_postprocess_render_pipelines() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().any(|arg| arg == "--lazy-postprocess-render-pipelines"))
}

/// The `--lazy-sky-compute-pipelines` launch flag leaves the sky probe and sky
/// volume bake compute pipelines unbuilt until their first dispatch (built
/// inline then, timed as lazy). Off by default (eager startup); parsed once.
pub(crate) fn lazy_sky_compute_pipelines() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().any(|arg| arg == "--lazy-sky-compute-pipelines"))
}

/// A `(label, source)` shader module that compiles at most once. With
/// `--defer-shader-modules` off it compiles in `new`, exactly as a direct
/// `create_shader_module` call would; on, it compiles on the first `get`.
/// Clones share the one slot, so a prewarm closure and the draw site agree.
#[derive(Clone)]
pub(crate) struct LazyShaderModule {
    label: &'static str,
    source: std::sync::Arc<std::borrow::Cow<'static, str>>,
    module: std::sync::Arc<std::sync::OnceLock<wgpu::ShaderModule>>,
}

impl LazyShaderModule {
    pub(crate) fn new(device: &wgpu::Device, label: &'static str, source: &'static str) -> Self {
        Self::from_source(device, label, std::borrow::Cow::Borrowed(source))
    }

    /// As `new`, for a source assembled at runtime (e.g. with per-build defines).
    pub(crate) fn new_owned(device: &wgpu::Device, label: &'static str, source: String) -> Self {
        Self::from_source(device, label, std::borrow::Cow::Owned(source))
    }

    fn from_source(device: &wgpu::Device, label: &'static str, source: std::borrow::Cow<'static, str>) -> Self {
        let lazy = Self {
            label,
            source: std::sync::Arc::new(source),
            module: std::sync::Arc::new(std::sync::OnceLock::new()),
        };
        if defer_shader_modules() {
            let mut ledger = ledger();
            ledger.deferred_shader_modules = ledger.deferred_shader_modules.saturating_add(1);
        } else {
            let _ = lazy.module.get_or_init(|| create_module(device, label, &lazy.source));
        }
        lazy
    }

    /// A module left uncompiled regardless of `--defer-shader-modules`; the
    /// first `get` compiles it. Used by `--lazy-postprocess-pipelines`.
    pub(crate) fn deferred(label: &'static str, source: &'static str) -> Self {
        let mut ledger = ledger();
        ledger.deferred_shader_modules = ledger.deferred_shader_modules.saturating_add(1);
        Self {
            label,
            source: std::sync::Arc::new(std::borrow::Cow::Borrowed(source)),
            module: std::sync::Arc::new(std::sync::OnceLock::new()),
        }
    }

    /// As `deferred`, for a source assembled at runtime. Used by
    /// `--lazy-far-voxel-pipeline` so its first-draw compile lands in the ledger.
    pub(crate) fn deferred_owned(label: &'static str, source: String) -> Self {
        let mut ledger = ledger();
        ledger.deferred_shader_modules = ledger.deferred_shader_modules.saturating_add(1);
        Self {
            label,
            source: std::sync::Arc::new(std::borrow::Cow::Owned(source)),
            module: std::sync::Arc::new(std::sync::OnceLock::new()),
        }
    }

    /// As `deferred_owned` without touching the ledger; the caller counts it
    /// with `note_deferred_shader_module` once the deferral actually holds.
    pub(crate) fn pending_owned(label: &'static str, source: String) -> Self {
        Self {
            label,
            source: std::sync::Arc::new(std::borrow::Cow::Owned(source)),
            module: std::sync::Arc::new(std::sync::OnceLock::new()),
        }
    }

    /// Wraps a module already compiled elsewhere (eager or reload path); `get`
    /// returns it without compiling or touching the ledger.
    pub(crate) fn ready(label: &'static str, source: &'static str, module: wgpu::ShaderModule) -> Self {
        Self {
            label,
            source: std::sync::Arc::new(std::borrow::Cow::Borrowed(source)),
            module: std::sync::Arc::new(std::sync::OnceLock::from(module)),
        }
    }

    /// The compiled module, compiling it now when deferred.
    pub(crate) fn get(&self, device: &wgpu::Device) -> &wgpu::ShaderModule {
        self.module.get_or_init(|| {
            let begin = std::time::Instant::now();
            let module = create_module(device, self.label, &self.source);
            let ms = begin.elapsed().as_secs_f64() * 1000.0;
            println!("[startup] lazy_shader_module={} ms={ms:.2}", self.label);
            let mut ledger = ledger();
            ledger.lazy_shader_module_ms += ms;
            ledger.lazy_shader_modules_compiled = ledger.lazy_shader_modules_compiled.saturating_add(1);
            module
        })
    }
}

/// Counts one module left out of startup by a deferred pipeline build.
pub(crate) fn note_deferred_shader_module() {
    let mut ledger = ledger();
    ledger.deferred_shader_modules = ledger.deferred_shader_modules.saturating_add(1);
}

fn create_module(device: &wgpu::Device, label: &'static str, source: &std::borrow::Cow<'static, str>) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.clone()),
    })
}

/// Workers under `--parallel-prewarm`: `min(init_worker_cap(), 2, jobs)`, at least 1.
fn parallel_prewarm_threads(jobs: usize) -> usize {
    init_worker_cap().min(2).min(jobs).max(1)
}

/// Worker cap under `--parallel-pipeline-init`: `min(available_parallelism, 4)`, at least 1.
fn init_worker_cap() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get()).clamp(1, 4)
}

/// Order the module workers pull jobs in. `--parallel-pipeline-init` starts the
/// longest sources first (a stable proxy for compile cost, ties keep input
/// order) so a capped pool does not finish behind one late heavy module; any
/// other path keeps input order. Results still land in input-order slots.
fn module_job_order(inputs: &[std::sync::Mutex<Option<(&'static str, String)>>]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..inputs.len()).collect();
    if parallel_pipeline_init() {
        let size = |index: usize| inputs.get(index).map_or(0, |input| input.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner).as_ref().map_or(0, |(_, source)| source.len()));
        let sizes: Vec<usize> = order.iter().map(|&index| size(index)).collect();
        order.sort_by_key(|&index| std::cmp::Reverse(sizes.get(index).copied().unwrap_or(0)));
        ledger().shader_module_heavy_first = true;
    }
    order
}

/// Creates one module per `(label, source)` in input order. With the flag off this
/// is a plain sequential loop; on, workers share one counter and every handle is
/// joined before returning, so pipeline creation sees all modules. Logs
/// `shader_module_compile_ms` (wall clock) into the startup ledger.
pub(crate) fn compile_shader_modules(
    device: &wgpu::Device,
    sources: Vec<(&'static str, String)>,
) -> anyhow::Result<Vec<wgpu::ShaderModule>> {
    let start = std::time::Instant::now();
    let parallel = parallel_shader_modules();
    let count = sources.len();
    let labels: Vec<&'static str> = sources.iter().map(|(label, _)| *label).collect();
    // Per-module build ms, filled by whichever thread compiled it (profiling only).
    let times: Vec<std::sync::Mutex<f64>> = (0..count).map(|_| std::sync::Mutex::new(0.0)).collect();
    let compile = |index: usize, label: &'static str, source: String| {
        let begin = std::time::Instant::now();
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        if let Some(time) = times.get(index) {
            *time.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = begin.elapsed().as_secs_f64() * 1000.0;
        }
        module
    };
    let mut threads = 1;
    let modules = if parallel {
        let inputs: Vec<std::sync::Mutex<Option<(&'static str, String)>>> =
            sources.into_iter().map(|s| std::sync::Mutex::new(Some(s))).collect();
        let slots: Vec<std::sync::Mutex<Option<wgpu::ShaderModule>>> =
            (0..count).map(|_| std::sync::Mutex::new(None)).collect();
        let cap = if parallel_pipeline_init() { init_worker_cap() } else { thread_cap() };
        threads = cap.min(count).max(1);
        let order = module_job_order(&inputs);
        run_jobs_inner(count, threads, &|job| {
            let Some(&index) = order.get(job) else { return };
            let (Some(input), Some(slot)) = (inputs.get(index), slots.get(index)) else { return };
            let taken = input.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
            if let Some((label, source)) = taken {
                fill(slot, compile(index, label, source));
            }
        })?;
        slots.into_iter().enumerate()
            .map(|(index, slot)| take(slot, &format!("shader module {index}")))
            .collect::<anyhow::Result<Vec<_>>>()?
    } else {
        sources.into_iter().enumerate().map(|(index, (label, source))| compile(index, label, source)).collect()
    };
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    println!("[startup] shader_module_compile_ms={ms:.2} modules={count} parallel={parallel} threads={threads}");
    let rows: Vec<(&'static str, f64)> = labels.into_iter()
        .zip(times.into_iter().map(|t| t.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner)))
        .collect();
    for (label, module_ms) in &rows {
        println!("[startup] shader_module={label} ms={module_ms:.2}");
    }
    // Batches accumulate: the world batch plus any later startup batch (post pair).
    let mut ledger = ledger();
    ledger.shader_module_compile_ms = Some(ledger.shader_module_compile_ms.unwrap_or(0.0) + ms);
    ledger.shader_module_count = ledger.shader_module_count.saturating_add(count);
    ledger.shader_module_threads = ledger.shader_module_threads.max(threads);
    ledger.shader_module_rows.extend(rows);
    ledger.shader_module_batches = ledger.shader_module_batches.saturating_add(1);
    Ok(modules)
}

/// Under `VOXEL_PARALLEL_SHADER_MODULES=1` compiles two independent startup modules
/// (the post resolve and present shaders) as one joined batch. Returns `None` with
/// the flag off or on any batch error, so the caller keeps its sequential path.
pub(crate) fn compile_module_pair(
    device: &wgpu::Device,
    first: (&'static str, &'static str),
    second: (&'static str, &'static str),
) -> Option<(wgpu::ShaderModule, wgpu::ShaderModule)> {
    if !parallel_shader_modules() {
        return None;
    }
    let sources = vec![(first.0, first.1.to_owned()), (second.0, second.1.to_owned())];
    match compile_shader_modules(device, sources) {
        Ok(modules) => {
            let mut modules = modules.into_iter();
            Some((modules.next()?, modules.next()?))
        }
        Err(error) => {
            eprintln!("[startup] parallel module pair failed, compiling sequentially: {error:#}");
            None
        }
    }
}

/// Marks the end of staged renderer init; logs `renderer_init_ms` since device creation.
pub(crate) fn note_renderer_init() {
    let ms = process_start().elapsed().as_secs_f64() * 1000.0;
    println!("[startup] renderer_init_ms={ms:.2} deferred_shader_modules={}", ledger().deferred_shader_modules);
    ledger().renderer_init_ms = Some(ms);
    if parallel_prewarm() && !prewarm_pipelines() {
        // The A/B is only valid with prewarm on; say so instead of a silent no-op.
        println!("[startup] --parallel-prewarm has no effect without --prewarm-pipelines");
    }
    if prewarm_pipelines() && defer_prewarm() {
        start_tier0_early();
    }
}

/// `--defer-prewarm`: tier 0 jobs queued so far start at renderer init, before
/// the first frame; tier 1 and later jobs wait for `after_world_frame` as before.
fn start_tier0_early() {
    let early: Vec<PrewarmJob> = {
        let mut queue = prewarm_queue();
        let (first, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut *queue).into_iter().partition(|(tier, _)| *tier == TIER_FIRST);
        *queue = rest;
        first.into_iter().map(|(_, job)| job).collect()
    };
    if early.is_empty() { return; }
    let count = early.len();
    {
        let mut ledger = ledger();
        ledger.prewarm_tier_jobs[0] += count;
        ledger.prewarm_tier0_early = count;
    }
    let threads = if parallel_prewarm() { parallel_prewarm_threads(count) } else { 1 };
    let spawned = std::thread::Builder::new().name("pipeline-prewarm-tier0".to_owned()).spawn(move || {
        crate::low_spec::set_background_priority();
        let start = std::time::Instant::now();
        if threads > 1 {
            // Each slot is taken once; run_prewarm_job catches job panics, so
            // run_jobs_inner only errors if a scoped worker itself dies.
            let slots: Vec<std::sync::Mutex<Option<PrewarmJob>>> =
                early.into_iter().map(|job| std::sync::Mutex::new(Some(job))).collect();
            let result = run_jobs_inner(count, threads, &|index| {
                crate::low_spec::set_background_priority();
                let Some(slot) = slots.get(index) else { return };
                let taken = slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
                if let Some(job) = taken { run_prewarm_job(job); }
            });
            if let Err(error) = result {
                println!("[startup] prewarm tier0 early worker failed: {error}");
            }
        } else {
            for job in early { run_prewarm_job(job); }
        }
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        println!("[startup] prewarm tier0 early done jobs={count} threads={threads} wall_ms={ms:.2}");
        let mut ledger = ledger();
        ledger.prewarm_tier0_early_wall_ms = Some(ms);
        ledger.prewarm_tier0_early_threads = threads;
    });
    if let Err(error) = spawned {
        // No worker: the draw sites build on first use, so none stays pending.
        println!("[startup] pipeline prewarm tier0 worker did not start: {error}");
        let mut ledger = ledger();
        ledger.prewarm_tier_jobs[0] = ledger.prewarm_tier_jobs[0].saturating_sub(count);
        ledger.prewarm_tier0_early = 0;
    }
}

type PrewarmJob = Box<dyn FnOnce() + Send>;
type PrewarmSlot = std::sync::Arc<PrewarmCell>;

/// One background build's result, and whether the draw site already built it
/// itself (a miss), in which case the worker skips or drops its copy.
#[derive(Default)]
struct PrewarmCell {
    value: std::sync::Mutex<Option<Box<dyn std::any::Any + Send>>>,
    claimed: std::sync::atomic::AtomicBool,
}

/// Bounds the queue and the finished map; deferral sites are few and fixed.
const MAX_PREWARM: usize = 64;

/// The `--defer-prewarm` launch flag: with prewarm on, tier 0 jobs run before
/// any tier 1 (deferred) job. Off by default keeps queue order; parsed once.
pub(crate) fn defer_prewarm() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().any(|arg| arg == "--defer-prewarm"))
}

/// Prewarm tier: 0 = pipelines the first frames use, 1 = deferred ones.
pub(crate) const TIER_FIRST: u8 = 0;
pub(crate) const TIER_DEFERRED: u8 = 1;

/// Builds queued before the first frame (with their tier), run by the worker afterwards.
fn prewarm_queue() -> std::sync::MutexGuard<'static, Vec<(u8, PrewarmJob)>> {
    static QUEUE: std::sync::OnceLock<std::sync::Mutex<Vec<(u8, PrewarmJob)>>> = std::sync::OnceLock::new();
    QUEUE.get_or_init(Default::default).lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Finished background builds by label, taken by the draw site's first use.
fn prewarm_slots() -> std::sync::MutexGuard<'static, Vec<(String, PrewarmSlot)>> {
    static SLOTS: std::sync::OnceLock<std::sync::Mutex<Vec<(String, PrewarmSlot)>>> = std::sync::OnceLock::new();
    SLOTS.get_or_init(Default::default).lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The `--defer-shadow-pipelines` launch flag: with `--prewarm-pipelines` on,
/// the shadow render pipelines build as a tier 0 prewarm job and shadow passes
/// draw nothing until they land. Off by default (synchronous init); parsed once.
pub(crate) fn defer_shadow_pipelines() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| prewarm_pipelines() && std::env::args().any(|arg| arg == "--defer-shadow-pipelines"))
}

/// The `--defer-atmosphere-pipelines` launch flag: with `--prewarm-pipelines` on,
/// the four atmosphere LUT compute pipelines build as a tier 0 prewarm job and the
/// first LUT solve waits for them (bounded, then builds inline). Off by default; parsed once.
pub(crate) fn defer_atmosphere_pipelines() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| prewarm_pipelines() && std::env::args().any(|arg| arg == "--defer-atmosphere-pipelines"))
}

/// The `--lazy-atmosphere-pipelines` launch flag: when no prewarm job took the
/// atmosphere LUT pipelines, they are left unbuilt at startup and built inline
/// on the first atmosphere update pass (timed as lazy). Off by default; parsed once.
pub(crate) fn lazy_atmosphere_pipelines() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().any(|arg| arg == "--lazy-atmosphere-pipelines"))
}

/// Queues a tier 0 build whose draw site polls with `poll_prewarmed`.
/// False when nothing was queued (prewarm off, queue full or label taken): build now.
pub(crate) fn queue_first_tier<T: Send + 'static>(label: &str, build: impl FnOnce() -> T + Send + 'static) -> bool {
    prewarm_pipelines() && queue_prewarm(label, TIER_FIRST, build)
}

/// A finished background build for `label`, without claiming the slot when it
/// is still building (the worker keeps going). Counts a prewarm hit.
pub(crate) fn poll_prewarmed<T: 'static>(label: &str) -> Option<T> {
    let slot = prewarm_slots().iter().find(|(name, _)| name == label).map(|(_, slot)| slot.clone())?;
    let boxed = slot.value.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take()?;
    let built = boxed.downcast::<T>().ok().map(|value| *value)?;
    record(&format!("prewarm_hit:{label}"), 0.0);
    ledger().prewarm_hits += 1;
    Some(built)
}

/// Queues one deferred build for the background worker; false when not queued.
fn queue_prewarm<T: Send + 'static>(label: &str, tier: u8, build: impl FnOnce() -> T + Send + 'static) -> bool {
    let mut queue = prewarm_queue();
    let mut slots = prewarm_slots();
    if queue.len() >= MAX_PREWARM || slots.len() >= MAX_PREWARM || slots.iter().any(|(name, _)| name == label) {
        return false;
    }
    let slot: PrewarmSlot = Default::default();
    slots.push((label.to_owned(), slot.clone()));
    let name = label.to_owned();
    queue.push((tier, Box::new(move || {
        use std::sync::atomic::Ordering;
        // Counts this tier 0 job finished on every exit, a panic included.
        let _tier0 = (tier == TIER_FIRST).then_some(Tier0Done);
        if tier != TIER_FIRST {
            // First deferred job to start marks where the deferred tier begins.
            let mut ledger = ledger();
            if ledger.prewarm_deferred_start_ms.is_none() {
                ledger.prewarm_deferred_start_ms = Some(process_start().elapsed().as_secs_f64() * 1000.0);
            }
        }
        if slot.claimed.load(Ordering::Acquire) {
            // The draw site already built this one on a miss: no second build.
            println!("[startup] pipeline=prewarm_skipped:{name}");
            ledger().prewarm_skipped += 1;
            return;
        }
        let start = std::time::Instant::now();
        let built = build();
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        println!("[startup] pipeline=prewarm:{name} ms={ms:.2}");
        record(&format!("prewarm:{name}"), ms);
        let mut value = slot.value.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if slot.claimed.load(Ordering::Acquire) {
            // Finished after the draw site built its own: drop the copy.
            drop(value);
            drop(built);
            ledger().prewarm_dropped += 1;
            return;
        }
        *value = Some(Box::new(built) as Box<dyn std::any::Any + Send>);
    })));
    drop(queue);
    drop(slots);
    if tier != TIER_FIRST {
        // Bounded by MAX_PREWARM through the slot cap above.
        ledger().prewarm_deferred_labels.push(label.to_owned());
    }
    true
}

/// Drop guard for one tier 0 prewarm job: the last one stamps
/// `prewarm_tier0_ready_ms`, so `--defer-prewarm` A/B runs compare when the
/// first-frames set is ready, not only the full drain.
struct Tier0Done;

impl Drop for Tier0Done {
    fn drop(&mut self) {
        let mut ledger = ledger();
        ledger.prewarm_tier0_done += 1;
        if ledger.prewarm_tier0_done >= ledger.prewarm_tier_jobs[0] && ledger.prewarm_tier0_ready_ms.is_none() {
            ledger.prewarm_tier0_ready_ms = Some(process_start().elapsed().as_secs_f64() * 1000.0);
        }
    }
}

/// A finished background build for `label`, if the worker got there first.
/// On a miss the slot is claimed so the worker skips or drops its own build.
fn take_prewarmed<T: 'static>(label: &str) -> Option<T> {
    let slot = prewarm_slots().iter().find(|(name, _)| name == label).map(|(_, slot)| slot.clone())?;
    let mut value = slot.value.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(boxed) = value.take() else {
        slot.claimed.store(true, std::sync::atomic::Ordering::Release);
        return None;
    };
    boxed.downcast::<T>().ok().map(|value| *value)
}

/// Asked prewarm worker count, parsed once: the `--prewarm-threads=N` launch
/// flag wins, else the existing `VOXEL_PREWARM_THREADS`; None when unset or unparsable.
fn prewarm_threads_asked() -> Option<usize> {
    static ASKED: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| {
        std::env::args()
            .find_map(|arg| arg.strip_prefix("--prewarm-threads=").map(|v| v.trim().parse::<usize>().ok()))
            .flatten()
            .or_else(|| std::env::var("VOXEL_PREWARM_THREADS").ok().and_then(|text| text.trim().parse::<usize>().ok()))
    })
}

/// Prewarm workers: no ask, an unparsable one or 1 keeps the single worker;
/// otherwise clamped to 1..=thread_cap() and the job count.
fn prewarm_threads(jobs: usize) -> usize {
    let Some(asked) = prewarm_threads_asked() else {
        // `--parallel-prewarm` without an explicit count: at most two workers.
        return if parallel_prewarm() { parallel_prewarm_threads(jobs) } else { 1 };
    };
    asked.clamp(1, thread_cap()).min(jobs.max(1))
}

/// Runs the prewarm jobs on `threads` background-priority workers sharing one
/// queue; the last worker to finish records the ledger and saves the cache.
fn start_prewarm_pool(jobs: Vec<PrewarmJob>, threads: usize, cache: Option<DiskCache>) {
    use std::sync::{Arc, Mutex, PoisonError, atomic::{AtomicUsize, Ordering}};
    let count = jobs.len();
    let queue = Arc::new(Mutex::new(jobs.into_iter().collect::<std::collections::VecDeque<_>>()));
    let cache = Arc::new(Mutex::new(cache));
    let live = Arc::new(AtomicUsize::new(threads));
    // Workers that failed to spawn, so the ledger reports the workers that ran.
    let failed = Arc::new(AtomicUsize::new(0));
    let start = std::time::Instant::now();
    let mut started = 0usize;
    // Whoever brings `live` to zero (last worker, or a failed spawn after the
    // others drained) records the ledger and saves the cache exactly once.
    let finish = {
        let (cache, failed) = (cache.clone(), failed.clone());
        move || {
            note_prewarm_done(count, threads.saturating_sub(failed.load(Ordering::Acquire)), start);
            let taken = cache.lock().unwrap_or_else(PoisonError::into_inner).take();
            if let Some(cache) = taken { cache.save(); }
        }
    };
    let finish = Arc::new(finish);
    for index in 0..threads {
        let (queue, live_worker, finish_worker) = (queue.clone(), live.clone(), finish.clone());
        let spawned = std::thread::Builder::new().name(format!("pipeline-prewarm-{index}")).spawn(move || {
            crate::low_spec::set_background_priority();
            let (mut done, mut busy_ms) = (0usize, 0.0f64);
            loop {
                let job = queue.lock().unwrap_or_else(PoisonError::into_inner).pop_front();
                let Some(job) = job else { break };
                let job_start = std::time::Instant::now();
                run_prewarm_job(job);
                busy_ms += job_start.elapsed().as_secs_f64() * 1000.0;
                done += 1;
            }
            // Before the drain hand-off, so the finishing worker sees every row.
            ledger().prewarm_worker_rows.push((done, busy_ms));
            if live_worker.fetch_sub(1, Ordering::AcqRel) == 1 { finish_worker(); }
        });
        match spawned {
            Ok(_) => started += 1,
            Err(error) => {
                println!("[startup] pipeline prewarm worker did not start: {error}");
                failed.fetch_add(1, Ordering::AcqRel);
                if live.fetch_sub(1, Ordering::AcqRel) == 1 && started > 0 { finish(); }
            }
        }
    }
    if started == 0 {
        // No worker: the draw sites build on first use as before.
        ledger().prewarm_threads = 0;
        let taken = cache.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(cache) = taken { cache.save(); }
    }
}

/// Records the drained prewarm in the ledger and prints one `[startup]` line, so
/// 1- and N-worker runs compare by wall ms straight from the log.
/// Startup baseline the `--defer-prewarm` A/B is compared against, in ms.
const STARTUP_BASELINE_MS: [f64; 2] = [30_000.0, 60_000.0];

/// "cold" when no driver cache bytes were loaded, "warm" when some were,
/// "unsupported" when the backend has no pipeline cache.
fn cache_state(ledger: &Ledger) -> &'static str {
    if !ledger.cache_supported { "unsupported" } else if ledger.seeded_bytes == 0 { "cold" } else { "warm" }
}

/// Disk-cache state ("cold"/"warm"/"unsupported") and seeded bytes, for
/// reports outside this module (the GPU-cull lazy pipeline readout).
pub(crate) fn disk_cache_state() -> (&'static str, usize) {
    let ledger = ledger();
    (cache_state(&ledger), ledger.seeded_bytes)
}

/// Busiest prewarm worker's busy ms over the mean (1 = even); None until drained.
fn worker_imbalance(rows: &[(usize, f64)]) -> Option<f64> {
    let total: f64 = rows.iter().map(|row| row.1).sum();
    let max = rows.iter().map(|row| row.1).fold(0.0f64, f64::max);
    (total > 0.0).then(|| max * rows.len() as f64 / total)
}

fn note_prewarm_done(count: usize, threads: usize, start: std::time::Instant) {
    let wall_ms = start.elapsed().as_secs_f64() * 1000.0;
    let mut ledger = ledger();
    ledger.prewarm_count = count;
    ledger.prewarm_threads = threads;
    ledger.prewarm_wall_ms = Some(wall_ms);
    let now_ms = process_start().elapsed().as_secs_f64() * 1000.0;
    ledger.prewarm_deferred_ms = ledger.prewarm_deferred_start_ms.map(|from| (now_ms - from).max(0.0));
    let (hits, misses, panicked) = (ledger.prewarm_hits, ledger.prewarm_misses, ledger.prewarm_panicked);
    let miss_max_ms = ledger.prewarm_miss_max_ms;
    let [tier0, tier1] = ledger.prewarm_tier_jobs;
    let first_frame_ms = ledger.first_frame_ms.unwrap_or(0.0);
    let deferred_ms = ledger.prewarm_deferred_ms.unwrap_or(0.0);
    let tier0_ready_ms = ledger.prewarm_tier0_ready_ms.unwrap_or(0.0);
    let [tier0_misses, tier1_misses] = ledger.prewarm_tier_misses;
    println!("[startup] prewarm tier misses tier0={tier0_misses} tier1={tier1_misses} tier1_miss_ms={:.2}", ledger.prewarm_tier_miss_ms[1]);
    println!("[startup] prewarm cache_state={} first_frame_ms={first_frame_ms:.2} baseline_ms={:.0}-{:.0}",
        cache_state(&ledger), STARTUP_BASELINE_MS[0], STARTUP_BASELINE_MS[1]);
    drop(ledger);
    println!("[startup] prewarm done jobs={count} threads={threads} wall_ms={wall_ms:.2} hits={hits} misses={misses} miss_max_ms={miss_max_ms:.2} panicked={panicked} first_frame_ms={first_frame_ms:.2} deferred_ms={deferred_ms:.2} tier0_jobs={tier0} tier1_jobs={tier1} tier0_ready_ms={tier0_ready_ms:.2} defer_prewarm={}", defer_prewarm());
}

/// Runs one prewarm job; a panic is counted instead of killing the worker, so
/// the remaining jobs still run and the last worker still saves the cache.
/// The draw site then builds that pipeline on first use as before.
fn run_prewarm_job(job: PrewarmJob) {
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).is_err() {
        println!("[startup] pipeline prewarm job panicked; built on first use instead");
        ledger().prewarm_panicked += 1;
    }
}

/// Starts the background worker(s) once; saves the driver cache when they drain.
fn start_prewarm(cache: Option<DiskCache>) {
    let mut tiered: Vec<(u8, PrewarmJob)> = std::mem::take(&mut *prewarm_queue());
    if tiered.is_empty() { return; }
    let deferred = tiered.iter().filter(|(tier, _)| *tier != TIER_FIRST).count();
    {
        // Adds to any tier 0 count the early worker already claimed.
        let mut ledger = ledger();
        ledger.prewarm_tier_jobs[0] += tiered.len() - deferred;
        ledger.prewarm_tier_jobs[1] += deferred;
    }
    if defer_prewarm() {
        // Stable: tier 0 in queue order, then tier 1. One worker finishes tier 0
        // before any tier 1 job; a pool pops every tier 0 job first.
        tiered.sort_by_key(|(tier, _)| *tier);
    }
    let jobs: Vec<PrewarmJob> = tiered.into_iter().map(|(_, job)| job).collect();
    let threads = prewarm_threads(jobs.len());
    if threads > 1 {
        start_prewarm_pool(jobs, threads, cache);
        return;
    }
    let spawned = std::thread::Builder::new().name("pipeline-prewarm".to_owned()).spawn(move || {
        let start = std::time::Instant::now();
        let count = jobs.len();
        for job in jobs { run_prewarm_job(job); }
        ledger().prewarm_worker_rows.push((count, start.elapsed().as_secs_f64() * 1000.0));
        note_prewarm_done(count, 1, start);
        if let Some(cache) = cache { cache.save(); }
    });
    if let Err(error) = spawned {
        println!("[startup] pipeline prewarm worker did not start: {error}");
    }
}

/// Worker threads for the bootstrap pipeline builds. `VOXEL_PIPELINE_THREADS`
/// unset or unparsable keeps `jobs` (one thread per build group, the original
/// path); otherwise clamped to 1..=max(available_parallelism - 1, 1) and `jobs`.
/// 1 builds every group on the calling thread, one after another.
pub(crate) fn pipeline_threads(jobs: usize) -> usize {
    let jobs = jobs.max(1);
    let Some(asked) = std::env::var("VOXEL_PIPELINE_THREADS").ok()
        .and_then(|text| text.trim().parse::<usize>().ok()) else {
        return if parallel_pipeline_init() { init_worker_cap().min(jobs) } else { jobs };
    };
    asked.clamp(1, thread_cap()).min(jobs)
}

/// Most workers any `VOXEL_PIPELINE_THREADS` value can get: available_parallelism - 1, at least 1.
fn thread_cap() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get().saturating_sub(1)).max(1)
}

/// Runs `jobs` indexed builds on `threads` workers pulling from one counter, so
/// each index runs exactly once; a worker panic becomes an error, not a panic.
pub(crate) fn run_jobs(jobs: usize, threads: usize, run: &(dyn Fn(usize) + Sync)) -> anyhow::Result<()> {
    let start = std::time::Instant::now();
    let result = run_jobs_inner(jobs, threads, run);
    note_batch(threads.max(1), start.elapsed().as_secs_f64() * 1000.0);
    ledger().batch_jobs = Some(jobs);
    result
}

/// Records the bootstrap batch: worker count and wall-clock ms (not the per-group sum).
fn note_batch(threads: usize, ms: f64) {
    let mut ledger = ledger();
    ledger.batch_threads = Some(threads);
    ledger.batch_wall_ms = Some(ms);
    // One A/B line: shader modules plus the bootstrap pipeline batch, wall clock.
    let modules_ms = ledger.shader_module_compile_ms.unwrap_or(0.0);
    println!("[startup] pipeline_batch_wall_ms={ms:.2} threads={threads} first_frame_compile_ms={:.2} parallel_pipeline_init={} split={}",
        modules_ms + ms, parallel_pipeline_init(), split_bootstrap_groups());
    // Same estimates the startup op reports, in the timing log for --parallel-pipeline-init A/B.
    let wall = modules_ms + ms;
    let (serial, critical, floor) = compile_estimates(&ledger);
    let speedup = if wall > 0.0 { serial / wall } else { 0.0 };
    let efficiency = if wall > 0.0 { floor / wall } else { 0.0 };
    let longest_first = longest_first_ms(&bootstrap_group_ms(&ledger), threads);
    println!("[startup] first_frame_estimate wall_ms={wall:.2} serial_ms={serial:.2} critical_path_ms={critical:.2} worker_floor_ms={floor:.2} speedup={speedup:.2} floor_efficiency={efficiency:.2} batch_longest_first_ms={longest_first:.2}");
    ledger.estimate_log_lines += 1;
}

/// First-frame compile estimates from the ledger: (one-thread serial sum, critical
/// path = slowest module + slowest bootstrap group, floor for the workers used).
fn compile_estimates(ledger: &Ledger) -> (f64, f64, f64) {
    let groups: Vec<f64> = ledger.pipelines.iter()
        .filter(|(label, _)| !label.starts_with("deferred:") && !label.starts_with("prewarm"))
        .map(|(_, ms)| *ms).collect();
    let group_sum: f64 = groups.iter().sum();
    let group_max = groups.iter().copied().fold(0.0f64, f64::max);
    let module_sum: f64 = ledger.shader_module_rows.iter().map(|(_, ms)| ms).sum();
    let module_max = ledger.shader_module_rows.iter().map(|(_, ms)| *ms).fold(0.0f64, f64::max);
    let module_workers = ledger.shader_module_threads.max(1) as f64;
    let batch_workers = ledger.batch_threads.unwrap_or(1).max(1) as f64;
    let floor = module_max.max(module_sum / module_workers) + group_max.max(group_sum / batch_workers);
    (module_sum + group_sum, module_max + group_max, floor)
}

/// Measured bootstrap group ms (no deferred or prewarm rows), in build order.
fn bootstrap_group_ms(ledger: &Ledger) -> Vec<f64> {
    ledger.pipelines.iter()
        .filter(|(label, _)| !label.starts_with("deferred:") && !label.starts_with("prewarm"))
        .map(|(_, ms)| *ms).collect()
}

/// Makespan if the measured groups ran longest first on `workers` (each job goes to
/// the least-loaded worker). Compared with the real batch wall it shows what a
/// reordered bootstrap list could save; profiling only, the build order is unchanged.
fn longest_first_ms(groups: &[f64], workers: usize) -> f64 {
    let mut sorted = groups.to_vec();
    sorted.sort_by(|a, b| b.total_cmp(a));
    let mut loads = vec![0.0f64; workers.max(1)];
    for ms in sorted {
        let least = loads.iter_mut().min_by(|a, b| a.total_cmp(b));
        if let Some(load) = least { *load += ms; }
    }
    loads.into_iter().fold(0.0f64, f64::max)
}

fn run_jobs_inner(jobs: usize, threads: usize, run: &(dyn Fn(usize) + Sync)) -> anyhow::Result<()> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let worker = || loop {
        let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if index >= jobs { break; }
        run(index);
    };
    if threads <= 1 {
        worker();
        return Ok(());
    }
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..threads).map(|_| scope.spawn(&worker)).collect();
        let mut failed = false;
        for handle in handles {
            failed |= handle.join().is_err();
        }
        if failed { anyhow::bail!("pipeline creation thread panicked") }
        Ok(())
    })
}

/// Stores one finished build in its slot.
pub(crate) fn fill<T>(slot: &std::sync::Mutex<Option<T>>, value: T) {
    *slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(value);
}

/// Takes a finished build out of its slot, or names the one that is missing.
pub(crate) fn take<T>(slot: std::sync::Mutex<Option<T>>, label: &str) -> anyhow::Result<T> {
    slot.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner)
        .ok_or_else(|| anyhow::anyhow!("{label} was not built"))
}

/// Times one pipeline build and logs it; deferred builds carry a `deferred:` prefix.
pub(crate) fn timed<T: 'static>(label: &str, deferred: bool, build: impl FnOnce() -> T) -> T {
    if deferred && prewarm_pipelines() {
        if let Some(built) = take_prewarmed::<T>(label) {
            record(&format!("prewarm_hit:{label}"), 0.0);
            ledger().prewarm_hits += 1;
            return built;
        }
    }
    let start = std::time::Instant::now();
    let built = build();
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    if deferred && prewarm_pipelines() {
        // The workers had not finished this one: the draw site stalled on it.
        let mut ledger = ledger();
        ledger.prewarm_misses += 1;
        ledger.prewarm_miss_ms += ms;
        ledger.prewarm_miss_max_ms = ledger.prewarm_miss_max_ms.max(ms);
        // Deferred (tier 1) pipelines asked before their job ran fell back to this sync build.
        let tier = usize::from(ledger.prewarm_deferred_labels.iter().any(|name| name == label));
        ledger.prewarm_tier_misses[tier] += 1;
        ledger.prewarm_tier_miss_ms[tier] += ms;
    }
    println!("[startup] pipeline={}{label} ms={ms:.2}", if deferred { "deferred:" } else { "" });
    record(&format!("{}{label}", if deferred { "deferred:" } else { "" }), ms);
    built
}

/// Startup ledger: profiling wall-clock only, never read by the simulation.
#[derive(Default)]
struct Ledger {
    backend: String,
    seeded_bytes: usize,
    saved_bytes: usize,
    pipelines: Vec<(String, f64)>,
    first_frame_ms: Option<f64>,
    batch_threads: Option<usize>,
    batch_wall_ms: Option<f64>,
    /// Indexed jobs in the bootstrap batch (more under `--parallel-pipeline-init`).
    batch_jobs: Option<usize>,
    switch: String,
    dx12_compiler: String,
    switch_note: String,
    cache_supported: bool,
    backend_fallback: bool,
    prewarm_count: usize,
    prewarm_wall_ms: Option<f64>,
    /// Queued prewarm jobs per tier: [first frame, deferred].
    prewarm_tier_jobs: [usize; 2],
    /// Process ms when the first deferred-tier job started.
    prewarm_deferred_start_ms: Option<f64>,
    /// Ms from the first deferred-tier job start to the prewarm drain.
    prewarm_deferred_ms: Option<f64>,
    /// Tier 0 prewarm jobs finished (built, skipped, dropped or panicked).
    prewarm_tier0_done: usize,
    /// Process ms when the last tier 0 job finished: the first-frames set is ready.
    prewarm_tier0_ready_ms: Option<f64>,
    /// Tier 0 jobs started at renderer init (`--defer-prewarm`), before the first frame.
    prewarm_tier0_early: usize,
    /// Wall ms and workers of that early tier 0 batch, once it drains.
    prewarm_tier0_early_wall_ms: Option<f64>,
    prewarm_tier0_early_threads: usize,
    /// Labels queued as tier 1, to split misses by tier.
    prewarm_deferred_labels: Vec<String>,
    /// Sync fallback builds per tier: [first frame, deferred], and their ms.
    prewarm_tier_misses: [usize; 2],
    prewarm_tier_miss_ms: [f64; 2],
    prewarm_threads: usize,
    prewarm_hits: usize,
    prewarm_misses: usize,
    prewarm_miss_ms: f64,
    /// Longest single main-thread stall on a pipeline the workers had not finished.
    prewarm_miss_max_ms: f64,
    /// Per prewarm worker: (jobs run, busy ms), in drain order; shows pool balance.
    prewarm_worker_rows: Vec<(usize, f64)>,
    /// Worker jobs skipped, or finished and dropped, because the draw site missed first.
    prewarm_skipped: usize,
    prewarm_dropped: usize,
    /// Worker jobs that panicked and were caught; their pipelines build on first use.
    prewarm_panicked: usize,
    shader_module_compile_ms: Option<f64>,
    shader_module_count: usize,
    /// Workers that compiled the startup modules (1 on the sequential path).
    shader_module_threads: usize,
    /// Per-module compile ms by label, in input order; the slowest bounds any parallel speedup.
    shader_module_rows: Vec<(&'static str, f64)>,
    /// `compile_shader_modules` calls (1 = world batch only; the post pair and the
    /// diffuse exchange gather+compose pair each add one).
    shader_module_batches: usize,
    /// A parallel module batch pulled its jobs longest source first (`--parallel-pipeline-init`).
    shader_module_heavy_first: bool,
    /// `[startup] first_frame_estimate` lines printed (one per bootstrap batch).
    estimate_log_lines: usize,
    renderer_init_ms: Option<f64>,
    /// Modules left uncompiled at construction under `--defer-shader-modules`.
    deferred_shader_modules: usize,
    /// Deferred modules compiled later on first use, and their summed ms.
    lazy_shader_modules_compiled: usize,
    lazy_shader_module_ms: f64,
    /// Secondary pipeline groups (portal composite, far voxels) skipped at
    /// construction under `--lazy-secondary-pipelines`, and those built later.
    lazy_secondary_deferred: usize,
    lazy_secondary_built: usize,
    /// Globe cloud shell pipeline left unbuilt by `--lazy-globe-shell-pipeline`,
    /// whether its first draw built it, and that build's ms.
    lazy_globe_shell_deferred: usize,
    lazy_globe_shell_built: usize,
    lazy_globe_shell_first_use_ms: f64,
    /// Far-voxel pipeline left unbuilt at startup (lazy flags), whether its
    /// first draw built it, and that build's ms.
    far_voxel_deferred: usize,
    far_voxel_built: usize,
    far_voxel_first_use_ms: f64,
    /// Far-voxel pipeline rebuilds after a brick-step tier move.
    far_voxel_rebuilds: usize,
    /// Tier moves served from a kept pipeline (`--lazy-far-voxel-pipeline`), no build.
    far_voxel_tier_reuses: usize,
    /// Total ms spent in those tier-move rebuilds (profiling only).
    far_voxel_rebuild_ms: f64,
    /// Of those builds, how many a worker thread finished before the shell showed.
    lazy_globe_shell_warmed: usize,
    /// Shell first shows that found the worker build still in flight and
    /// compiled it synchronously instead (the warm threshold was too late).
    lazy_globe_shell_warm_late: usize,
    /// Summed ms those late first shows waited on the in-flight worker build.
    lazy_globe_shell_late_wait_ms: f64,
    /// Scene resolve pipelines left unbuilt at construction under `--defer-pipelines`,
    /// those built on first draw, and their summed first-use compile ms.
    post_resolve_deferred: usize,
    post_resolve_built: usize,
    post_resolve_first_use_ms: f64,
    /// `--lazy-postprocess-pipelines` + `--prewarm-pipelines`: resolve pipelines
    /// the prewarm worker built (off the draw path) and their summed ms.
    post_resolve_prewarmed: usize,
    post_resolve_prewarm_ms: f64,
    /// Pixel present pipeline left to prewarm/first draw under `--defer-pipelines`,
    /// whether the draw site built it itself, and that build's ms.
    present_deferred: usize,
    present_built: usize,
    present_first_use_ms: f64,
    /// `--prewarm-pipelines`: present builds the prewarm worker finished, and their ms.
    present_prewarmed: usize,
    present_prewarm_ms: f64,
    /// First-use resolve/present builds made through a shared cache seeded from
    /// disk (non-empty file read at startup): the disk-cache hit candidates.
    post_resolve_disk_warm: usize,
    present_disk_warm: usize,
    /// `--lazy-postprocess-render-pipelines`: shared-cache disk writes started
    /// for resolve/present builds made after the first-frame save.
    postprocess_late_saves: usize,
    /// Default path: present pipelines built eagerly at construction and their
    /// summed ms, the "before" baseline beside the lazy first-use numbers.
    present_eager: usize,
    present_eager_ms: f64,
    /// Default path: resolve pipelines (scaled + native) built eagerly at
    /// construction and their summed ms (module compile included).
    post_resolve_eager: usize,
    post_resolve_eager_ms: f64,
    /// Prewarm-worker resolve/present builds made through a disk-seeded shared cache.
    postprocess_prewarm_disk_warm: usize,
    /// Shadow patch-reset pipelines left unbuilt under `--defer-pipelines`,
    /// those built on the first patch pass, and their summed ms.
    shadow_reset_deferred: usize,
    /// Shadow patch-reset builds the `--prewarm-pipelines` worker finished, and their ms.
    shadow_reset_prewarmed: usize,
    shadow_reset_prewarm_ms: f64,
    shadow_reset_built: usize,
    shadow_reset_first_use_ms: f64,
    /// Scene exposure meter compute pipeline (never built at startup, any flags):
    /// builds on the first metered frame and their summed ms.
    exposure_meter_built: usize,
    exposure_meter_first_use_ms: f64,
    /// Atmosphere LUT pipeline sets queued as a tier 0 prewarm job under
    /// `--defer-atmosphere-pipelines`, frames polled before the claim, and
    /// whether the claim fell back to an inline build.
    atmosphere_lut_deferred: usize,
    atmosphere_lut_claim_polls: u32,
    atmosphere_lut_inline: usize,
    /// Milliseconds since process start when the deferred LUT pipelines were
    /// claimed (0 until claimed), so A/B runs see how late the first solve ran.
    atmosphere_lut_ready_ms: f64,
    /// Sky probe pipelines queued as a tier 0 prewarm job under
    /// `--defer-atmosphere-pipelines`, first-record claims built inline because
    /// the worker had not finished, and ms since process start of the claim.
    sky_probe_deferred: usize,
    sky_probe_inline: usize,
    sky_probe_ready_ms: f64,
    /// Diffuse exchange / planar pipeline sets left unbuilt under
    /// `--lazy-indirect-pipelines`, those built on first draw, and their summed ms.
    lazy_indirect_deferred: usize,
    lazy_indirect_built: usize,
    lazy_indirect_first_use_ms: f64,
    /// `--lazy-horizon-pipeline`: horizon caster builds left for first use,
    /// those built on the first horizon draw, their summed ms, and ms since
    /// process start of the first such build (0 until built).
    horizon_deferred: usize,
    horizon_built: usize,
    horizon_first_use_ms: f64,
    horizon_ready_ms: f64,
    /// Eager (default path) horizon caster builds at startup/reload and their
    /// summed ms: the "before" baseline beside the lazy first-use numbers.
    horizon_eager: usize,
    horizon_eager_ms: f64,
}

/// Counts one horizon caster built eagerly at construction, with its ms.
pub(crate) fn note_horizon_eager(ms: f64) {
    let mut ledger = ledger();
    ledger.horizon_eager = ledger.horizon_eager.saturating_add(1);
    ledger.horizon_eager_ms += ms;
}

/// Horizon first-use counters plus the process-wide deferred shader-module
/// count, for the frame pacer pipeline report: (deferred, built, first-use ms,
/// deferred shader modules). Read-only.
pub(crate) fn horizon_deferral_counts() -> (usize, usize, f64, usize) {
    let ledger = ledger();
    (ledger.horizon_deferred, ledger.horizon_built, ledger.horizon_first_use_ms, ledger.deferred_shader_modules)
}

/// Counts one horizon caster build left for its first horizon draw.
pub(crate) fn note_horizon_deferred() {
    let mut ledger = ledger();
    ledger.horizon_deferred = ledger.horizon_deferred.saturating_add(1);
}

/// Counts one horizon caster built on its first draw, with its ms.
pub(crate) fn note_horizon_built(ms: f64) {
    let mut ledger = ledger();
    if ledger.horizon_built == 0 {
        ledger.horizon_ready_ms = process_start().elapsed().as_secs_f64() * 1000.0;
    }
    ledger.horizon_built = ledger.horizon_built.saturating_add(1);
    ledger.horizon_first_use_ms += ms;
}

/// Counts one indirect pipeline set left unbuilt at construction.
pub(crate) fn note_lazy_indirect_deferred() {
    let mut ledger = ledger();
    ledger.lazy_indirect_deferred = ledger.lazy_indirect_deferred.saturating_add(1);
}

/// Counts one lazily deferred indirect pipeline set built on first draw, with its ms.
pub(crate) fn note_lazy_indirect_built(ms: f64) {
    let mut ledger = ledger();
    ledger.lazy_indirect_built = ledger.lazy_indirect_built.saturating_add(1);
    ledger.lazy_indirect_first_use_ms += ms;
}

/// Counts an atmosphere LUT pipeline set queued for the prewarm worker.
pub(crate) fn note_atmosphere_lut_deferred() {
    let mut ledger = ledger();
    ledger.atmosphere_lut_deferred = ledger.atmosphere_lut_deferred.saturating_add(1);
}

/// Records the polls a deferred atmosphere LUT claim took and whether it built inline.
pub(crate) fn note_atmosphere_lut_claimed(polls: u32, inline: bool) {
    let mut ledger = ledger();
    ledger.atmosphere_lut_claim_polls = polls;
    ledger.atmosphere_lut_ready_ms = process_start().elapsed().as_secs_f64() * 1000.0;
    if inline {
        ledger.atmosphere_lut_inline = ledger.atmosphere_lut_inline.saturating_add(1);
    }
}

/// Counts a sky probe pipeline queued for the prewarm worker.
pub(crate) fn note_sky_probe_deferred() {
    let mut ledger = ledger();
    ledger.sky_probe_deferred = ledger.sky_probe_deferred.saturating_add(1);
}

/// Records when the deferred sky probe pipeline was claimed and whether it built inline.
pub(crate) fn note_sky_probe_claimed(inline: bool) {
    let mut ledger = ledger();
    ledger.sky_probe_ready_ms = process_start().elapsed().as_secs_f64() * 1000.0;
    if inline {
        ledger.sky_probe_inline = ledger.sky_probe_inline.saturating_add(1);
    }
}

/// Counts the pixel present pipeline left unbuilt at construction.
pub(crate) fn note_present_deferred() {
    let mut ledger = ledger();
    ledger.present_deferred = ledger.present_deferred.saturating_add(1);
}

/// Counts a present pipeline the first pixel-style draw had to build, with its ms.
pub(crate) fn note_present_built(ms: f64) {
    let mut ledger = ledger();
    ledger.present_built = ledger.present_built.saturating_add(1);
    ledger.present_first_use_ms += ms;
    if ledger.seeded_bytes > 0 && shared_slot().get().is_some() {
        ledger.present_disk_warm = ledger.present_disk_warm.saturating_add(1);
    }
}

/// `--lazy-postprocess-render-pipelines`: after a first-use resolve/present
/// build, writes the shared cache again when the first-frame save has already
/// run, so the next launch reads that pipeline from disk. Off: does nothing.
/// Call without holding the ledger lock.
pub(crate) fn save_postprocess_after_first_use() {
    if !lazy_postprocess_render_pipelines() { return; }
    if save_shared_after_first_frame() {
        let mut ledger = ledger();
        ledger.postprocess_late_saves = ledger.postprocess_late_saves.saturating_add(1);
    }
}

/// Counts a present pipeline the prewarm worker built, with its ms.
pub(crate) fn note_present_prewarmed(ms: f64) {
    let mut ledger = ledger();
    ledger.present_prewarmed = ledger.present_prewarmed.saturating_add(1);
    ledger.present_prewarm_ms += ms;
    note_postprocess_prewarm_disk_warm(&mut ledger);
}

/// Counts a prewarmed resolve/present build that ran through a disk-seeded shared cache.
fn note_postprocess_prewarm_disk_warm(ledger: &mut Ledger) {
    if ledger.seeded_bytes > 0 && shared_slot().get().is_some() {
        ledger.postprocess_prewarm_disk_warm = ledger.postprocess_prewarm_disk_warm.saturating_add(1);
    }
}

/// Counts a present pipeline built eagerly at construction (default path), with its ms.
pub(crate) fn note_present_eager(ms: f64) {
    let mut ledger = ledger();
    ledger.present_eager = ledger.present_eager.saturating_add(1);
    ledger.present_eager_ms += ms;
}

/// Counts resolve pipelines built eagerly at construction (default path), with their ms.
pub(crate) fn note_post_resolve_eager(count: usize, ms: f64) {
    let mut ledger = ledger();
    ledger.post_resolve_eager = ledger.post_resolve_eager.saturating_add(count);
    ledger.post_resolve_eager_ms += ms;
}

/// Counts a shadow patch-reset pipeline left unbuilt at construction.
pub(crate) fn note_shadow_reset_deferred() {
    let mut ledger = ledger();
    ledger.shadow_reset_deferred = ledger.shadow_reset_deferred.saturating_add(1);
}

/// Counts a shadow patch-reset pipeline the prewarm worker built, with its ms.
pub(crate) fn note_shadow_reset_prewarmed(ms: f64) {
    let mut ledger = ledger();
    ledger.shadow_reset_prewarmed = ledger.shadow_reset_prewarmed.saturating_add(1);
    ledger.shadow_reset_prewarm_ms += ms;
}

/// Counts a shadow patch-reset pipeline built on first patch pass, with its ms.
pub(crate) fn note_shadow_reset_built(ms: f64) {
    let mut ledger = ledger();
    ledger.shadow_reset_built = ledger.shadow_reset_built.saturating_add(1);
    ledger.shadow_reset_first_use_ms += ms;
}

/// Reports the elapsed ms since `.0` to `.1` when dropped (end of a first-use build).
pub(crate) struct FirstUseTimer(pub std::time::Instant, pub fn(f64));

impl Drop for FirstUseTimer {
    fn drop(&mut self) {
        (self.1)(self.0.elapsed().as_secs_f64() * 1000.0);
    }
}

/// Counts the scene exposure meter compute pipeline built on its first metered frame, with its ms.
pub(crate) fn note_exposure_meter_built(ms: f64) {
    let mut ledger = ledger();
    ledger.exposure_meter_built = ledger.exposure_meter_built.saturating_add(1);
    ledger.exposure_meter_first_use_ms += ms;
}

/// Counts one scene resolve pipeline left unbuilt at construction.
pub(crate) fn note_post_resolve_deferred() {
    let mut ledger = ledger();
    ledger.post_resolve_deferred = ledger.post_resolve_deferred.saturating_add(1);
}

/// Counts one deferred scene resolve pipeline built on first draw, with its ms.
pub(crate) fn note_post_resolve_built(ms: f64) {
    let mut ledger = ledger();
    ledger.post_resolve_built = ledger.post_resolve_built.saturating_add(1);
    ledger.post_resolve_first_use_ms += ms;
    if ledger.seeded_bytes > 0 && shared_slot().get().is_some() {
        ledger.post_resolve_disk_warm = ledger.post_resolve_disk_warm.saturating_add(1);
    }
}

/// Counts one lazy scene resolve pipeline built by the prewarm worker, with its ms.
pub(crate) fn note_post_resolve_prewarmed(ms: f64) {
    let mut ledger = ledger();
    ledger.post_resolve_prewarmed = ledger.post_resolve_prewarmed.saturating_add(1);
    ledger.post_resolve_prewarm_ms += ms;
    note_postprocess_prewarm_disk_warm(&mut ledger);
}

/// Counts one secondary pipeline group left unbuilt at construction.
pub(crate) fn note_lazy_secondary_deferred() {
    let mut ledger = ledger();
    ledger.lazy_secondary_deferred = ledger.lazy_secondary_deferred.saturating_add(1);
}

/// Counts one deferred secondary pipeline group built on its first active draw.
pub(crate) fn note_lazy_secondary_built() {
    let mut ledger = ledger();
    ledger.lazy_secondary_built = ledger.lazy_secondary_built.saturating_add(1);
}

/// Counts the globe shell pipeline left unbuilt by `--lazy-globe-shell-pipeline`.
pub(crate) fn note_lazy_globe_shell_deferred() {
    let mut ledger = ledger();
    ledger.lazy_globe_shell_deferred = ledger.lazy_globe_shell_deferred.saturating_add(1);
}

/// Counts the deferred globe shell pipeline built on its first draw, with its ms.
pub(crate) fn note_lazy_globe_shell_built(ms: f64) {
    let mut ledger = ledger();
    ledger.lazy_globe_shell_built = ledger.lazy_globe_shell_built.saturating_add(1);
    ledger.lazy_globe_shell_first_use_ms += ms;
}

/// Counts the far-voxel pipeline left unbuilt at startup by a lazy flag.
pub(crate) fn note_far_voxel_deferred() {
    let mut ledger = ledger();
    ledger.far_voxel_deferred = ledger.far_voxel_deferred.saturating_add(1);
}

/// Counts the deferred far-voxel pipeline built on its first draw, with its ms.
pub(crate) fn note_far_voxel_built(ms: f64) {
    let mut ledger = ledger();
    ledger.far_voxel_built = ledger.far_voxel_built.saturating_add(1);
    ledger.far_voxel_first_use_ms += ms;
}

/// Counts a far-voxel pipeline rebuilt after a brick-step tier move.
pub(crate) fn note_far_voxel_rebuilt(ms: f64) {
    let mut ledger = ledger();
    ledger.far_voxel_rebuilds = ledger.far_voxel_rebuilds.saturating_add(1);
    ledger.far_voxel_rebuild_ms += ms;
}

/// Counts a tier move that swapped in a kept far-voxel pipeline instead of building one.
pub(crate) fn note_far_voxel_tier_reused() {
    let mut ledger = ledger();
    ledger.far_voxel_tier_reuses = ledger.far_voxel_tier_reuses.saturating_add(1);
}

/// Counts a deferred globe shell pipeline a worker thread built ahead of its first draw.
pub(crate) fn note_lazy_globe_shell_warmed() {
    let mut ledger = ledger();
    ledger.lazy_globe_shell_warmed = ledger.lazy_globe_shell_warmed.saturating_add(1);
}

/// Counts a shell first show that outran its worker build (synchronous fallback).
pub(crate) fn note_lazy_globe_shell_warm_late() {
    let mut ledger = ledger();
    ledger.lazy_globe_shell_warm_late = ledger.lazy_globe_shell_warm_late.saturating_add(1);
}

/// Adds the ms a late shell first show waited on the worker build it joined.
pub(crate) fn note_lazy_globe_shell_late_wait(ms: f64) {
    let mut ledger = ledger();
    ledger.lazy_globe_shell_late_wait_ms += ms;
}

/// `AXIOM_SHADER_BACKEND` (`fxc`, `dxc`, `vulkan`) adjusts the instance before
/// creation; unset or unknown leaves `desc` untouched (today's path).
/// `dxc` uses the dynamic DXC compiler only when `dxcompiler.dll` sits beside
/// the executable; otherwise it keeps the default compiler and notes why.
/// Returns true when the switch narrowed the backends (`vulkan`), so the caller
/// can retry with the default instance if no adapter is found.
pub(crate) fn apply_shader_backend_switch(desc: &mut wgpu::InstanceDescriptor) -> bool {
    let asked = std::env::var("AXIOM_SHADER_BACKEND").map(|v| v.trim().to_ascii_lowercase()).unwrap_or_default();
    let mut note = String::new();
    match asked.as_str() {
        "" => {}
        "fxc" => desc.backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::Fxc,
        "dxc" => {
            let beside = std::env::current_exe().ok()
                .and_then(|exe| exe.parent().map(|dir| dir.join("dxcompiler.dll")))
                .is_some_and(|path| path.is_file());
            if beside {
                desc.backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::default_dynamic_dxc();
            } else {
                note = "dxcompiler.dll not beside the executable; default compiler kept".to_owned();
            }
        }
        "vulkan" => desc.backends = wgpu::Backends::VULKAN,
        other => note = format!("unknown value {other:?}; default path kept"),
    }
    if !note.is_empty() {
        println!("[startup] shader backend switch: {note}");
    }
    let mut ledger = ledger();
    ledger.switch = asked;
    ledger.dx12_compiler = format!("{:?}", desc.backend_options.dx12.shader_compiler);
    ledger.switch_note = note;
    ledger.switch == "vulkan"
}

/// The requested backend had no adapter; the default instance was used instead.
pub(crate) fn note_backend_fallback() {
    let note = "requested backend found no adapter; default backends used";
    println!("[startup] shader backend switch: {note}");
    let mut ledger = ledger();
    ledger.backend_fallback = true;
    ledger.switch_note = note.to_owned();
}

/// Records whether the adapter offers the on-disk pipeline cache feature.
pub(crate) fn note_cache_supported(supported: bool) {
    ledger().cache_supported = supported;
}

/// Bounds the ledger so repeated deferred builds cannot grow it without limit.
const MAX_ROWS: usize = 512;

fn ledger() -> std::sync::MutexGuard<'static, Ledger> {
    static LEDGER: std::sync::OnceLock<std::sync::Mutex<Ledger>> = std::sync::OnceLock::new();
    let lock = LEDGER.get_or_init(Default::default);
    lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn process_start() -> std::time::Instant {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    *START.get_or_init(std::time::Instant::now)
}

/// Records one pipeline build time in milliseconds.
pub(crate) fn record(label: &str, ms: f64) {
    let mut ledger = ledger();
    if ledger.pipelines.len() < MAX_ROWS {
        ledger.pipelines.push((label.to_owned(), ms));
    }
}

/// Total ledger ms recorded for `label` by any build path (synchronous,
/// `deferred:`, worker `prewarm:`); prewarm hits cost nothing and are skipped.
/// None when no build of `label` was recorded.
pub(crate) fn ledger_ms(label: &str) -> Option<f64> {
    let ledger = ledger();
    let rows = ledger.pipelines.iter().filter(|(name, _)| {
        name == label || name.strip_prefix("deferred:") == Some(label) || name.strip_prefix("prewarm:") == Some(label)
    });
    rows.fold(None, |sum, (_, ms)| Some(sum.unwrap_or(0.0) + ms))
}

/// Notes the graphics backend at device creation; also starts the first-frame clock.
pub(crate) fn note_backend(backend: wgpu::Backend) {
    let _ = process_start();
    ledger().backend = format!("{backend:?}");
}

/// Marks the first presented world frame; returns true only the first time.
pub(crate) fn mark_first_frame() -> bool {
    let mut ledger = ledger();
    if ledger.first_frame_ms.is_some() { return false; }
    ledger.first_frame_ms = Some(process_start().elapsed().as_secs_f64() * 1000.0);
    true
}

/// Summed ledger ms of atmosphere LUT pipeline rows recorded under `prefix`
/// ("" synchronous, "prewarm:" worker, "deferred:" inline fallback).
fn atmosphere_lut_ms(ledger: &Ledger, prefix: &str) -> f64 {
    labelled_ms(ledger, prefix, super::atmosphere::ATMOSPHERE_LUT_PIPELINES_LABEL)
}

/// Every pipeline `--defer-atmosphere-pipelines` moves (LUT set and sky probe),
/// summed under `prefix`, so one A/B pair of runs compares a single number per path.
fn atmosphere_total_ms(ledger: &Ledger, prefix: &str) -> f64 {
    atmosphere_lut_ms(ledger, prefix) + labelled_ms(ledger, prefix, "sky probe pipeline")
}

/// Summed ledger ms of rows named `label` recorded under `prefix`.
fn labelled_ms(ledger: &Ledger, prefix: &str, label: &str) -> f64 {
    ledger.pipelines.iter()
        .filter(|(name, _)| name.strip_prefix(prefix) == Some(label))
        .map(|(_, ms)| ms).sum()
}

/// Globe tile pipeline A/B: flag-on surface runs show 0 startup ms/builds
/// until the first globe draw moves the build into lazy ms.
fn globe_tile_compile(ledger: &Ledger) -> serde_json::Value {
    let count = |names: &[&str]| ledger.pipelines.iter()
        .filter(|(name, _)| names.contains(&name.as_str()))
        .count();
    serde_json::json!({
        "startup_ms": labelled_ms(ledger, "", "globe tiles"),
        "lazy_ms": labelled_ms(ledger, "deferred:", "globe tiles"),
        "eager_builds": count(&["globe tiles", "prewarm:globe tiles"]),
        "lazy_hits": count(&["deferred:globe tiles"]),
    })
}

/// Read-only pipeline cache counters for the `inspect memory` section:
/// disk cache state and bytes, compiled builds vs prewarm reuses, total compile ms.
pub(crate) fn memory_summary() -> serde_json::Value {
    let ledger = ledger();
    let reused = ledger.pipelines.iter().filter(|(label, _)| label.starts_with("prewarm_hit:")).count();
    let compiled = ledger.pipelines.len().saturating_sub(reused);
    let compile_ms: f64 = ledger.pipelines.iter().map(|(_, ms)| ms).sum();
    serde_json::json!({
        "cache_state": cache_state(&ledger),
        "cache_supported": ledger.cache_supported,
        "disk_cache_loaded_bytes": ledger.seeded_bytes,
        "disk_cache_saved_bytes": ledger.saved_bytes,
        "compiled": compiled,
        "prewarm_reused": reused.max(ledger.prewarm_hits),
        "compile_ms_total": (compile_ms * 1000.0).round() / 1000.0,
        "rows_capped": ledger.pipelines.len() >= MAX_ROWS,
    })
}

/// Read-only startup report for the `startup` engine op.
pub(crate) fn report() -> serde_json::Value {
    let ledger = ledger();
    let total: f64 = ledger.pipelines.iter().map(|(_, ms)| ms).sum();
    // Split so one run shows the bootstrap saving and the first-use cost apart.
    let (deferred_count, deferred_ms) = ledger.pipelines.iter()
        .filter(|(label, _)| label.starts_with("deferred:"))
        .fold((0usize, 0.0f64), |(n, sum), (_, ms)| (n + 1, sum + ms));
    let mut rows: Vec<&(String, f64)> = ledger.pipelines.iter().collect();
    rows.sort_by(|a, b| b.1.total_cmp(&a.1));
    let slowest: Vec<serde_json::Value> = rows.iter().take(8)
        .map(|(label, ms)| serde_json::json!({"label": label, "ms": ms})).collect();
    // Every bootstrap group by label, so 1-thread and 4-thread runs line up row for row
    // (completion order differs between thread counts).
    let mut groups: Vec<&(String, f64)> = ledger.pipelines.iter()
        .filter(|(label, _)| !label.starts_with("deferred:") && !label.starts_with("prewarm")).collect();
    let prewarm_hits = ledger.pipelines.iter().filter(|(label, _)| label.starts_with("prewarm_hit:")).count();
    let prewarm_ms: f64 = ledger.pipelines.iter()
        .filter(|(label, _)| label.starts_with("prewarm:")).map(|(_, ms)| ms).sum();
    groups.sort_by(|a, b| a.0.cmp(&b.0));
    let bootstrap_rows: Vec<serde_json::Value> = groups.iter()
        .map(|(label, ms)| serde_json::json!({"label": label, "ms": ms})).collect();
    let threads_asked = std::env::var("VOXEL_PIPELINE_THREADS").ok()
        .and_then(|text| text.trim().parse::<usize>().ok());
    // Bootstrap group ms summed and the slowest group: sum over batch wall is the overlap,
    // and the slowest group bounds any parallel saving.
    let bootstrap_sum_ms: f64 = groups.iter().map(|(_, ms)| ms).sum();
    let bootstrap_max_ms = groups.iter().map(|(_, ms)| *ms).fold(0.0f64, f64::max);
    let first_frame_compile_ms = match (ledger.shader_module_compile_ms, ledger.batch_wall_ms) {
        (None, None) => None,
        (modules, batch) => Some(modules.unwrap_or(0.0) + batch.unwrap_or(0.0)),
    };
    // Lower bound for any worker count (slowest module + slowest group) and the
    // one-thread estimate (every module + every group), so one run shows how much
    // of the possible parallel saving `--parallel-pipeline-init` reached.
    let module_sum_ms: f64 = ledger.shader_module_rows.iter().map(|(_, ms)| ms).sum();
    let module_max_ms = ledger.shader_module_rows.iter().map(|(_, ms)| *ms).fold(0.0f64, f64::max);
    let critical_path_ms = first_frame_compile_ms.map(|_| module_max_ms + bootstrap_max_ms);
    let serial_estimate_ms = first_frame_compile_ms.map(|_| module_sum_ms + bootstrap_sum_ms);
    // Floor for the worker counts actually used: per stage, the slowest job or the
    // summed work spread evenly over its workers, whichever is larger. Wall over
    // this floor near 1 means the capped pool is already as busy as it can be.
    let module_workers = ledger.shader_module_threads.max(1) as f64;
    let batch_workers = ledger.batch_threads.unwrap_or(1).max(1) as f64;
    let worker_floor_ms = first_frame_compile_ms.map(|_| module_max_ms.max(module_sum_ms / module_workers)
        + bootstrap_max_ms.max(bootstrap_sum_ms / batch_workers));
    // Globe shell pipeline ms split by where it compiled: startup (eager, what
    // --lazy-globe-shell-pipeline removes), worker prewarm, or first draw.
    let globe_shell = serde_json::json!({
        "startup_ms": labelled_ms(&ledger, "", "globe shell"),
        "startup_builds": ledger.pipelines.iter().filter(|(name, _)| name == "globe shell").count(),
        "worker_ms": labelled_ms(&ledger, "prewarm:", "globe shell"),
        "first_draw_ms": labelled_ms(&ledger, "deferred:", "globe shell"),
        "cache_backed": super::globe::shell_gpu::shell_cache().is_some(),
    });
    let mut report = serde_json::json!({
        "first_frame_worker_floor_ms": worker_floor_ms,
        "first_frame_floor_efficiency": first_frame_compile_ms.zip(worker_floor_ms)
            .filter(|(wall, _)| *wall > 0.0).map(|(wall, floor)| floor / wall),
        "first_frame_critical_path_ms": critical_path_ms,
        "first_frame_serial_estimate_ms": serial_estimate_ms,
        "first_frame_parallel_slack_ms": first_frame_compile_ms.zip(critical_path_ms).map(|(wall, floor)| wall - floor),
        "first_frame_parallel_speedup": first_frame_compile_ms.zip(serial_estimate_ms)
            .filter(|(wall, _)| *wall > 0.0).map(|(wall, serial)| serial / wall),
        "bootstrap_sum_ms": bootstrap_sum_ms,
        "bootstrap_max_ms": bootstrap_max_ms,
        "batch_overlap": ledger.batch_wall_ms.filter(|wall| *wall > 0.0).map(|wall| bootstrap_sum_ms / wall),
        // Shader modules plus bootstrap batch wall ms: the number to compare with and without the flag.
        "first_frame_compile_ms": first_frame_compile_ms,
        "backend": if ledger.backend.is_empty() { "none" } else { ledger.backend.as_str() },
        "seeded_bytes": ledger.seeded_bytes,
        "saved_bytes": ledger.saved_bytes,
        "pipelines": ledger.pipelines.len(),
        "pipelines_ms_total": total,
        "slowest": slowest,
        "time_to_first_frame_ms": ledger.first_frame_ms,
        "batch_threads": ledger.batch_threads,
        "batch_wall_ms": ledger.batch_wall_ms,
        "batch_jobs": ledger.batch_jobs,
        "split_bootstrap_groups": split_bootstrap_groups(),
        "threads_asked": threads_asked,
        "thread_cap": thread_cap(),
        "parallel_pipeline_init": parallel_pipeline_init(),
        "init_worker_cap": init_worker_cap(),
        "available_parallelism": std::thread::available_parallelism().map_or(1, |n| n.get()),
        "bootstrap_rows": bootstrap_rows,
        "defer_pipelines": defer_pipelines(),
        "deferred_pipelines": deferred_count,
        "deferred_ms_total": deferred_ms,
        "bootstrap_ms_total": total - deferred_ms - prewarm_ms,
        "prewarm_pipelines": prewarm_pipelines(),
        "prewarm_count": ledger.prewarm_count,
        "prewarm_wall_ms": ledger.prewarm_wall_ms,
        "defer_prewarm": defer_prewarm(),
        "parallel_prewarm": parallel_prewarm(),
        // True only when the flag actually fans out prewarm work (prewarm itself on).
        "parallel_prewarm_active": parallel_prewarm() && prewarm_pipelines(),
        "prewarm_tier0_jobs": ledger.prewarm_tier_jobs[0],
        "prewarm_tier1_jobs": ledger.prewarm_tier_jobs[1],
        "prewarm_deferred_ms": ledger.prewarm_deferred_ms,
        "prewarm_tier0_ready_ms": ledger.prewarm_tier0_ready_ms,
        "prewarm_tier0_early": ledger.prewarm_tier0_early,
        "prewarm_tier0_early_wall_ms": ledger.prewarm_tier0_early_wall_ms,
        "prewarm_tier0_early_threads": ledger.prewarm_tier0_early_threads,
        "prewarm_tier0_pending": ledger.prewarm_tier_jobs[0].saturating_sub(ledger.prewarm_tier0_done),
        "prewarm_hits": prewarm_hits.max(ledger.prewarm_hits),
        "prewarm_threads": ledger.prewarm_threads,
        "prewarm_misses": ledger.prewarm_misses,
        "prewarm_miss_ms": ledger.prewarm_miss_ms,
        "prewarm_miss_max_ms": ledger.prewarm_miss_max_ms,
        // Pool balance for the --prewarm-threads A/B: jobs and busy ms per worker,
        // and the busiest worker over the mean (1 = even; empty until drained).
        "prewarm_worker_jobs": ledger.prewarm_worker_rows.iter().map(|row| row.0).collect::<Vec<_>>(),
        "prewarm_worker_busy_ms": ledger.prewarm_worker_rows.iter().map(|row| row.1).collect::<Vec<_>>(),
        "prewarm_worker_imbalance": worker_imbalance(&ledger.prewarm_worker_rows),
        "prewarm_tier0_misses": ledger.prewarm_tier_misses[0],
        "prewarm_tier1_misses": ledger.prewarm_tier_misses[1],
        "prewarm_tier0_miss_ms": ledger.prewarm_tier_miss_ms[0],
        "prewarm_tier1_miss_ms": ledger.prewarm_tier_miss_ms[1],
        // Cold/warm label for --defer-prewarm A/B runs, and the 30-60 s baseline they compare to.
        "prewarm_cache_state": cache_state(&ledger),
        "startup_baseline_ms": STARTUP_BASELINE_MS,
        "first_frame_vs_baseline_low_ms": ledger.first_frame_ms.map(|ms| ms - STARTUP_BASELINE_MS[0]),
        "prewarm_tier0_ready_after_first_frame_ms": ledger.prewarm_tier0_ready_ms.zip(ledger.first_frame_ms).map(|(ready, first)| ready - first),
        "prewarm_skipped": ledger.prewarm_skipped,
        "prewarm_dropped": ledger.prewarm_dropped,
        "prewarm_panicked": ledger.prewarm_panicked,
        // Summed worker build ms over wall ms: ~1 with one worker, higher when the pool overlaps builds.
        "prewarm_build_ms_total": prewarm_ms,
        "prewarm_overlap": ledger.prewarm_wall_ms.filter(|wall| *wall > 0.0).map(|wall| prewarm_ms / wall),
        "prewarm_threads_asked": prewarm_threads_asked(),
        // Workers a prewarm would start with no job-count limit: 1 unless asked.
        "prewarm_threads_planned": prewarm_threads(usize::MAX),
        "prewarm_thread_cap": thread_cap(),
        "parallel_shader_modules": parallel_shader_modules(),
        "shader_module_compile_ms": ledger.shader_module_compile_ms,
        "shader_module_count": ledger.shader_module_count,
        "shader_module_threads": ledger.shader_module_threads,
        "shader_module_batches": ledger.shader_module_batches,
        "shader_module_heavy_first": ledger.shader_module_heavy_first,
        "first_frame_estimate_log_lines": ledger.estimate_log_lines,
        // Summed per-module ms over wall ms: ~1 sequential, higher when workers overlap.
        "shader_module_sum_ms": ledger.shader_module_rows.iter().map(|(_, ms)| ms).sum::<f64>(),
        "shader_module_max_ms": ledger.shader_module_rows.iter().map(|(_, ms)| *ms).fold(0.0f64, f64::max),
        "shader_module_rows": ledger.shader_module_rows.iter()
            .map(|(label, ms)| serde_json::json!({"label": label, "ms": ms})).collect::<Vec<_>>(),
        "renderer_init_ms": ledger.renderer_init_ms,
        "defer_shader_modules": defer_shader_modules(),
        "defer_atmosphere_pipelines": defer_atmosphere_pipelines(),
        "atmosphere_lut_deferred": ledger.atmosphere_lut_deferred,
        "atmosphere_lut_claim_polls": ledger.atmosphere_lut_claim_polls,
        "atmosphere_lut_inline": ledger.atmosphere_lut_inline,
        "atmosphere_lut_ready_ms": ledger.atmosphere_lut_ready_ms,
        // Atmosphere LUT compile cost split by path: the synchronous constructor
        // build (on the startup path), the worker build and the late inline fallback.
        "atmosphere_lut_startup_ms": atmosphere_lut_ms(&ledger, ""),
        "atmosphere_lut_worker_ms": atmosphere_lut_ms(&ledger, "prewarm:"),
        "atmosphere_lut_inline_ms": atmosphere_lut_ms(&ledger, "deferred:"),
        // `--lazy-atmosphere-pipelines` A/B: flag-on runs leave startup builds at 0
        // and move the LUT compile to inline_ms on the first atmosphere update.
        "lazy_atmosphere_pipelines": lazy_atmosphere_pipelines(),
        "atmosphere_lut_lazy_hits": ledger.pipelines.iter()
            .filter(|(name, _)| name == "deferred:atmosphere lut pipelines")
            .count(),
        "atmosphere_lut_eager_builds": ledger.pipelines.iter()
            .filter(|(name, _)| name == "atmosphere lut pipelines" || name == "prewarm:atmosphere lut pipelines")
            .count(),
        "sky_probe_deferred": ledger.sky_probe_deferred,
        "sky_probe_inline": ledger.sky_probe_inline,
        "sky_probe_ready_ms": ledger.sky_probe_ready_ms,
        "sky_probe_startup_ms": labelled_ms(&ledger, "", "sky probe pipeline"),
        "sky_probe_worker_ms": labelled_ms(&ledger, "prewarm:", "sky probe pipeline"),
        "sky_probe_inline_ms": labelled_ms(&ledger, "deferred:", "sky probe pipeline"),
        // Flag-off runs put the whole atmosphere compile in startup_ms; flag-on runs
        // move it to worker_ms (or inline_ms when the first pass outruns the worker).
        "atmosphere_startup_ms": atmosphere_total_ms(&ledger, ""),
        "atmosphere_worker_ms": atmosphere_total_ms(&ledger, "prewarm:"),
        "atmosphere_inline_ms": atmosphere_total_ms(&ledger, "deferred:"),
        "atmosphere_deferred_jobs": ledger.atmosphere_lut_deferred.saturating_add(ledger.sky_probe_deferred),
        // `--lazy-sky-compute-pipelines` A/B: flag-off runs put the bake compile in
        // startup_ms; flag-on runs move it to lazy_ms on the first bake.
        "lazy_sky_compute_pipelines": lazy_sky_compute_pipelines(),
        "sky_volume_bake_startup_ms": labelled_ms(&ledger, "", "sky volume bake"),
        "sky_volume_bake_lazy_ms": labelled_ms(&ledger, "deferred:", "sky volume bake"),
        "sky_compute_lazy_hits": ledger.pipelines.iter()
            .filter(|(name, _)| name == "deferred:sky volume bake" || name == "deferred:sky probe pipeline")
            .count(),
        // Counterparts for the same A/B: flag-off runs count both startup builds
        // here; flag-on runs leave eager_builds and startup_ms at 0.
        "sky_compute_eager_builds": ledger.pipelines.iter()
            .filter(|(name, _)| name == "sky volume bake" || name == "sky probe pipeline"
                || name == "prewarm:sky volume bake" || name == "prewarm:sky probe pipeline")
            .count(),
        "sky_compute_startup_ms": labelled_ms(&ledger, "", "sky volume bake")
            + labelled_ms(&ledger, "", "sky probe pipeline"),
        "sky_compute_lazy_ms": labelled_ms(&ledger, "deferred:", "sky volume bake")
            + labelled_ms(&ledger, "deferred:", "sky probe pipeline"),
        "deferred_shader_modules": ledger.deferred_shader_modules,
        "lazy_shader_modules_compiled": ledger.lazy_shader_modules_compiled,
        "lazy_shader_module_ms": ledger.lazy_shader_module_ms,
        "lazy_secondary_pipelines": lazy_secondary_pipelines(),
        "lazy_secondary_deferred": ledger.lazy_secondary_deferred,
        "lazy_secondary_built": ledger.lazy_secondary_built,
        // `--lazy-portal-pipeline` A/B: flag-on runs move the portal composite
        // build out of startup into lazy_ms on the first portal draw.
        "lazy_portal_pipeline": lazy_portal_pipeline(),
        "portal_composite_startup_ms": labelled_ms(&ledger, "", "portal composite"),
        "portal_composite_lazy_ms": labelled_ms(&ledger, "deferred:", "portal composite"),
        // Portal-only counts, apart from the globe/far-voxel share of lazy_secondary_*.
        "portal_composite_lazy_hits": ledger.pipelines.iter()
            .filter(|(name, _)| name == "deferred:portal composite")
            .count(),
        "portal_composite_eager_builds": ledger.pipelines.iter()
            .filter(|(name, _)| name == "portal composite" || name == "prewarm:portal composite")
            .count(),
        // Flag-only attribution: excludes --defer-pipelines and prewarm-miss builds.
        "portal_flag_deferred": super::portals::portal_flag_counters().0,
        "portal_flag_first_use_builds": super::portals::portal_flag_counters().1,
        "portal_flag_first_use_ms": super::portals::portal_flag_counters().2,
        // Launch flags behind the globe's share of the lazy_secondary counts (A/B attribution).
        "lazy_globe_shell_pipeline": super::globe::gpu::lazy_globe_shell_pipeline(),
        "lazy_globe_tile_pipelines": super::globe::gpu::lazy_globe_tile_pipelines(),
        "lazy_globe_shell_deferred": ledger.lazy_globe_shell_deferred,
        "lazy_globe_shell_built": ledger.lazy_globe_shell_built,
        "lazy_globe_shell_first_use_ms": ledger.lazy_globe_shell_first_use_ms,
        // Far-voxel share of the lazy_secondary counts and the flags behind it.
        "lazy_far_voxel_pipeline": super::far_voxels::lazy_far_voxel_pipeline(),
        "far_voxel_pipeline_cache": super::far_voxels::far_voxel_pipeline_cache(),
        "far_voxel_deferred": ledger.far_voxel_deferred,
        "far_voxel_built": ledger.far_voxel_built,
        "far_voxel_first_use_ms": ledger.far_voxel_first_use_ms,
        "far_voxel_rebuilds": ledger.far_voxel_rebuilds,
        "far_voxel_tier_reuses": ledger.far_voxel_tier_reuses,
        "far_voxel_rebuild_ms": ledger.far_voxel_rebuild_ms,
        "lazy_globe_shell_warmed": ledger.lazy_globe_shell_warmed,
        "lazy_globe_shell_warm_late": ledger.lazy_globe_shell_warm_late,
        "lazy_globe_shell_late_wait_ms": ledger.lazy_globe_shell_late_wait_ms,
        "post_resolve_deferred": ledger.post_resolve_deferred,
        "post_resolve_built": ledger.post_resolve_built,
        "post_resolve_first_use_ms": ledger.post_resolve_first_use_ms,
        "lazy_postprocess_pipelines": lazy_postprocess_pipelines(),
        "post_resolve_prewarmed": ledger.post_resolve_prewarmed,
        "post_resolve_prewarm_ms": ledger.post_resolve_prewarm_ms,
        // Lazy/prewarmed resolve builds go through this disk cache when present.
        "post_resolve_cache_backed": shared_cache().is_some(),
        "present_deferred": ledger.present_deferred,
        "present_built": ledger.present_built,
        "present_first_use_ms": ledger.present_first_use_ms,
        "present_prewarmed": ledger.present_prewarmed,
        "present_prewarm_ms": ledger.present_prewarm_ms,
        // Deferred/prewarmed present builds also go through the disk cache when present.
        "present_cache_backed": shared_cache().is_some(),
        "shadow_reset_deferred": ledger.shadow_reset_deferred,
        "shadow_reset_built": ledger.shadow_reset_built,
        "shadow_reset_first_use_ms": ledger.shadow_reset_first_use_ms,
        "shadow_reset_prewarmed": ledger.shadow_reset_prewarmed,
        "shadow_reset_prewarm_ms": ledger.shadow_reset_prewarm_ms,
        // Rollup of the postprocess + shadow-reset first-use pipelines: those still
        // unbuilt never cost startup or frame time; built ones moved their ms to first use.
        "post_shadow_first_use": post_shadow_first_use(&ledger),
        "lazy_indirect_pipelines": super::indirect::lazy_indirect_pipelines(),
        "lazy_indirect_deferred": ledger.lazy_indirect_deferred,
        "lazy_indirect_built": ledger.lazy_indirect_built,
        "lazy_indirect_first_use_ms": ledger.lazy_indirect_first_use_ms,
        "shader_backend_switch": if ledger.switch.is_empty() { "unset" } else { ledger.switch.as_str() },
        "switch_note": ledger.switch_note,
        "backend_fallback": ledger.backend_fallback,
        "dx12_compiler": if ledger.dx12_compiler.is_empty() { "none" } else { ledger.dx12_compiler.as_str() },
        "cache_supported": ledger.cache_supported,
        "cache_bytes_loaded": ledger.seeded_bytes,
        "pipeline_ms": total,
    });
    if let Some(map) = report.as_object_mut() {
        // `--lazy-postprocess-render-pipelines` A/B: first-use builds that went
        // through a disk-seeded shared cache (hit candidates; wgpu reports no per-pipeline hits).
        map.insert("lazy_postprocess_render_pipelines".to_owned(),
            serde_json::json!(lazy_postprocess_render_pipelines()));
        map.insert("post_resolve_disk_warm_builds".to_owned(), serde_json::json!(ledger.post_resolve_disk_warm));
        map.insert("present_disk_warm_builds".to_owned(), serde_json::json!(ledger.present_disk_warm));
        map.insert("postprocess_late_cache_saves".to_owned(), serde_json::json!(ledger.postprocess_late_saves));
        map.insert("present_eager_builds".to_owned(), serde_json::json!(ledger.present_eager));
        map.insert("present_eager_ms".to_owned(), serde_json::json!(ledger.present_eager_ms));
        map.insert("post_resolve_eager_builds".to_owned(), serde_json::json!(ledger.post_resolve_eager));
        map.insert("post_resolve_eager_ms".to_owned(), serde_json::json!(ledger.post_resolve_eager_ms));
        map.insert("postprocess_prewarm_disk_warm_builds".to_owned(),
            serde_json::json!(ledger.postprocess_prewarm_disk_warm));
        map.insert("postprocess_first_use".to_owned(), postprocess_first_use(&ledger));
        map.insert("globe_shell_compile".to_owned(), globe_shell);
        map.insert("globe_tile_compile".to_owned(), globe_tile_compile(&ledger));
        // `--lazy-horizon-pipeline` first-use horizon caster: deferred/built counts and timing.
        map.insert("horizon_first_use".to_owned(), serde_json::json!({
            "lazy": lazy_horizon_pipeline(),
            "deferred": ledger.horizon_deferred,
            "built": ledger.horizon_built,
            "first_use_ms": ledger.horizon_first_use_ms,
            "ready_ms": ledger.horizon_ready_ms,
            "eager": ledger.horizon_eager,
            "eager_ms": ledger.horizon_eager_ms,
            // Live caster state and deferred builds not yet drawn.
            "state": crate::render::shadow::horizon_caster_state(ledger.horizon_eager),
            "pending": ledger.horizon_deferred.saturating_sub(ledger.horizon_built),
            "cache_backed": shared_cache().is_some(),
        }));
        // Longest-first schedule of the measured bootstrap groups on the batch workers,
        // and how far the real batch wall ran over it (null before any batch).
        // Reuses the guard taken at the top (re-locking would deadlock).
        let longest_first = longest_first_ms(&bootstrap_group_ms(&ledger), ledger.batch_threads.unwrap_or(1));
        map.insert("bootstrap_longest_first_ms".to_owned(), serde_json::json!(longest_first));
        map.insert("bootstrap_order_slack_ms".to_owned(),
            serde_json::json!(ledger.batch_wall_ms.map(|wall| wall - longest_first)));
    }
    report
}

/// `--lazy-postprocess-render-pipelines` A/B in one object: resolve + present
/// ms spent at construction (eager, blocks startup) versus off the startup path
/// (first draw or prewarm worker), pending deferred builds and disk-warm builds.
fn postprocess_first_use(ledger: &Ledger) -> serde_json::Value {
    let eager = ledger.post_resolve_eager + ledger.present_eager;
    let eager_ms = ledger.post_resolve_eager_ms + ledger.present_eager_ms;
    let deferred = ledger.post_resolve_deferred + ledger.present_deferred;
    let built = ledger.post_resolve_built + ledger.present_built
        + ledger.post_resolve_prewarmed + ledger.present_prewarmed;
    let first_use_ms = ledger.post_resolve_first_use_ms + ledger.present_first_use_ms;
    let prewarm_ms = ledger.post_resolve_prewarm_ms + ledger.present_prewarm_ms;
    serde_json::json!({
        "lazy": lazy_postprocess_render_pipelines(),
        "eager": eager,
        "startup_ms": eager_ms,
        "deferred": deferred,
        "built": built,
        "pending": deferred.saturating_sub(built),
        "first_use_ms": first_use_ms,
        "prewarm_ms": prewarm_ms,
        "off_startup_ms": first_use_ms + prewarm_ms,
        "disk_warm": ledger.post_resolve_disk_warm + ledger.present_disk_warm
            + ledger.postprocess_prewarm_disk_warm,
        "late_cache_saves": ledger.postprocess_late_saves,
        "cache_backed": shared_cache().is_some(),
    })
}

/// Deferred / built / never-built counts and first-use ms of the postprocess
/// (scene resolve, present) and shadow-reset pipelines.
fn post_shadow_first_use(ledger: &Ledger) -> serde_json::Value {
    let deferred = ledger.post_resolve_deferred + ledger.present_deferred + ledger.shadow_reset_deferred;
    let built = ledger.post_resolve_built + ledger.present_built + ledger.shadow_reset_built;
    let ms = ledger.post_resolve_first_use_ms + ledger.present_first_use_ms + ledger.shadow_reset_first_use_ms;
    serde_json::json!({
        "deferred": deferred,
        "built": built,
        "never_built": deferred.saturating_sub(built),
        "first_use_ms": ms,
        // Always first-use (not flag-gated), so kept out of the deferred/built sums.
        "exposure_meter_built": ledger.exposure_meter_built,
        "exposure_meter_first_use_ms": ledger.exposure_meter_first_use_ms,
    })
}

/// Eager builds now unless deferral is on; the draw site's `get_or_init` builds the rest.
/// With prewarm on, the build is queued for the background worker instead.
pub(crate) fn eager<T: Send + 'static>(
    cell: &std::sync::OnceLock<T>,
    label: &str,
    build: impl FnOnce() -> T + Send + 'static,
) {
    eager_tier(cell, label, TIER_FIRST, build);
}

/// `eager` with an explicit prewarm tier (`TIER_FIRST` or `TIER_DEFERRED`).
pub(crate) fn eager_tier<T: Send + 'static>(
    cell: &std::sync::OnceLock<T>,
    label: &str,
    tier: u8,
    build: impl FnOnce() -> T + Send + 'static,
) {
    if prewarm_pipelines() {
        let _ = queue_prewarm(label, tier, build);
    } else if !defer_pipelines() {
        let _ = cell.get_or_init(|| timed(label, false, build));
    }
}

fn cache_directory() -> Option<PathBuf> {
    std::env::var_os("VOXEL_CACHE_DIR").filter(|path| !path.is_empty()).map(PathBuf::from)
        .or_else(|| {
            std::env::var_os(if cfg!(windows) { "LOCALAPPDATA" } else { "XDG_CACHE_HOME" })
                .filter(|path| !path.is_empty())
                .map(|path| PathBuf::from(path).join("VoxelWorkshop").join("cache"))
        })
}

fn read_cache(path: &std::path::Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len == 0 || len > MAX_BYTES { return None; }
    let mut bytes = Vec::with_capacity(len as usize);
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 == len).then_some(bytes)
}

#[derive(Clone)]
pub struct DiskCache {
    cache: wgpu::PipelineCache,
    path: PathBuf,
}

/// Copy kept after bootstrap hands its cache off, for the save after the first frame.
fn parked() -> std::sync::MutexGuard<'static, Option<DiskCache>> {
    static PARKED: std::sync::OnceLock<std::sync::Mutex<Option<DiskCache>>> = std::sync::OnceLock::new();
    PARKED.get_or_init(Default::default).lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn shared_slot() -> &'static std::sync::OnceLock<wgpu::PipelineCache> {
    static SHARED: std::sync::OnceLock<wgpu::PipelineCache> = std::sync::OnceLock::new();
    &SHARED
}

/// The session's disk-backed pipeline cache, kept for pipelines built after
/// bootstrap (the parked copy is taken by the first-frame save). None when the
/// adapter or launch has no cache.
pub(crate) fn shared_cache() -> Option<&'static wgpu::PipelineCache> {
    shared_slot().get()
}

fn shared_path_slot() -> &'static std::sync::OnceLock<PathBuf> {
    static PATH: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    &PATH
}

/// Writes the shared cache once more for a pipeline built lazily after the
/// first-frame save. Before that save, or without a cache, does nothing.
/// Returns true when a background write was started.
pub(crate) fn save_shared_after_first_frame() -> bool {
    if ledger().first_frame_ms.is_none() { return false; }
    let (Some(cache), Some(path)) = (shared_slot().get(), shared_path_slot().get()) else { return false };
    DiskCache { cache: cache.clone(), path: path.clone() }.save();
    true
}

/// Called after each presented world frame: on the first, records the time and
/// writes the cache once more, so pipelines built lazily for that frame persist.
pub(crate) fn after_world_frame() {
    if !mark_first_frame() { return; }
    let cache = parked().take();
    if let Some(cache) = &cache {
        cache.save();
    }
    if prewarm_pipelines() {
        start_prewarm(cache);
    }
}

/// The feature to request when the adapter can keep a cache on disk.
pub fn feature(adapter: &wgpu::Adapter) -> wgpu::Features {
    if wgpu::util::pipeline_cache_key(&adapter.get_info()).is_some() {
        adapter.features() & wgpu::Features::PIPELINE_CACHE
    } else {
        wgpu::Features::empty()
    }
}

impl DiskCache {
    /// Opens the cache for this adapter, seeded from the last saved file.
    pub fn open(device: &wgpu::Device, info: &wgpu::AdapterInfo) -> Option<Self> {
        if std::env::var_os("VOXEL_NO_PIPELINE_CACHE").is_some()
            || !device.features().contains(wgpu::Features::PIPELINE_CACHE)
        {
            return None;
        }
        let key = wgpu::util::pipeline_cache_key(info)?;
        let legacy_path = || crate::world::storage::save_directory().join("pipeline-cache").join(&key);
        let shared_path = cache_directory().map(|dir| dir.join("pipeline-cache").join(&key));
        // Reuse existing caches on upgrade. Future launches can use the shared
        // cache without probing the world-save directory during GPU startup.
        let (path, data) = match shared_path {
            Some(path) => {
                let data = read_cache(&path).or_else(|| read_cache(&legacy_path()));
                (path, data)
            }
            None => {
                let path = legacy_path();
                let data = read_cache(&path);
                (path, data)
            }
        };
        // SAFETY: the file is only ever written from `PipelineCache::get_data`,
        // atomically (temp file then rename). wgpu checks its header, adapter key
        // and length, the driver checks its own header, and `fallback` starts an
        // empty cache when either rejects the data.
        let cache = unsafe {
            device.create_pipeline_cache(&wgpu::PipelineCacheDescriptor {
                label: Some("pipeline cache"),
                data: data.as_deref(),
                fallback: true,
            })
        };
        println!(
            "[pipeline-cache] path={} seeded_bytes={}",
            path.display(),
            data.as_ref().map_or(0, Vec::len)
        );
        ledger().seeded_bytes = data.as_ref().map_or(0, Vec::len);
        let _ = shared_slot().set(cache.clone());
        let _ = shared_path_slot().set(path.clone());
        let opened = Self { cache, path };
        *parked() = Some(opened.clone());
        Some(opened)
    }

    pub fn cache(&self) -> &wgpu::PipelineCache {
        &self.cache
    }

    /// Writes the current cache contents on a background thread.
    pub fn save(&self) {
        let cache = self.cache.clone();
        let path = self.path.clone();
        let spawned = std::thread::Builder::new().name("pipeline-cache".into()).spawn(move || {
            let Some(data) = cache.get_data() else { return };
            if data.is_empty() { return; }
            if data.len() as u64 > MAX_BYTES {
                // The driver blob only grows: it keeps every pipeline it was seeded with, including those
                // of shaders that no longer exist. Skipping the write kept the old file, so the next launch
                // seeded it again, compiled every current pipeline again and overflowed again. Measured
                // 2026-11-29 on the RTX 4090: a 67 MB file last written 2026-11-07 against a 4.6 MB fresh
                // cache, 30 s of pipeline compiles on every launch instead of 0.07 s. Remove the file so
                // the next launch starts empty and saves the live pipelines only.
                match std::fs::remove_file(&path) {
                    Ok(()) => eprintln!(
                        "[pipeline-cache] {} bytes is over the {MAX_BYTES} byte cap; removed {} so the next launch rebuilds it",
                        data.len(), path.display()),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => eprintln!("[pipeline-cache] cannot remove oversized {}: {error}", path.display()),
                }
                return;
            }
            let write = || -> std::io::Result<()> {
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                let temp = path.with_extension(format!("{}.tmp", std::process::id()));
                std::fs::write(&temp, &data)?;
                std::fs::rename(&temp, &path)
            };
            match write() {
                Ok(()) => ledger().saved_bytes = data.len(),
                Err(error) => eprintln!("[pipeline-cache] cannot save {}: {error}", path.display()),
            }
        });
        if let Err(error) = spawned {
            eprintln!("[pipeline-cache] cannot start writer: {error}");
        }
    }
}
