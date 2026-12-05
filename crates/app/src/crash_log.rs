//! Panic hook that keeps a record of crashes on disk.
//!
//! The release build runs windowed, so a panic's message goes to a console
//! nobody is watching. The hook appends the message, the thread and a forced
//! backtrace to `saves/crash.log` before the default handler runs.

use std::io::Write;

const CRASH_LOG: &str = "saves/crash.log";

static HEARTBEAT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Called once per redraw; the watchdog logs when it stops advancing.
pub(crate) fn heartbeat() {
    HEARTBEAT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

fn start_watchdog() {
    let _ = std::thread::Builder::new().name("hang-watchdog".into()).spawn(|| {
        let mut last = 0u64;
        let mut stalled = 0u32;
        loop {
            std::thread::sleep(std::time::Duration::from_secs(5));
            let now = HEARTBEAT.load(std::sync::atomic::Ordering::Relaxed);
            if now == 0 || now != last {
                stalled = 0;
            } else {
                stalled += 1;
                if stalled == 4 {
                    let _ = std::fs::create_dir_all("saves");
                    rotate_if_large(std::path::Path::new(CRASH_LOG));
                    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(CRASH_LOG) {
                        let stamp = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map_or(0, |d| d.as_secs());
                        let _ = file.write_all(format!("----\nunix_time={stamp}\nhang suspected: no frame for 20s\n{}", crash_context()).as_bytes());
                        // Keep a copy beside the world saves so the record travels with the bundle.
                        let save_log = crate::world::storage::output_directory("crash.log");
                        if save_log != std::path::Path::new(CRASH_LOG) {
                            rotate_if_large(&save_log);
                            if let Ok(mut copy) = std::fs::OpenOptions::new().create(true).append(true).open(&save_log) {
                                let _ = copy.write_all(format!("----\nunix_time={stamp}\nhang suspected: no frame for 20s\n{}", crash_context()).as_bytes());
                            }
                        }
                    }
                    rotate_if_large(std::path::Path::new(HANG_LOG));
                    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(HANG_LOG) {
                        let stamp = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map_or(0, |d| d.as_secs());
                        let _ = file.write_all(format!("{stamp}\n").as_bytes());
                    }
                }
            }
            last = now;
        }
    });
}

static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

pub fn install() {
    let _ = START.set(std::time::Instant::now());
    start_watchdog();
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let record = format!(
            "----\nunix_time={}\nthread={}\n{info}\n{}\n",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
            thread.name().unwrap_or("unnamed"),
            std::backtrace::Backtrace::force_capture(),
        );
        let record = format!("{record}{}", crash_context());
        // Logging must never turn one crash into a second one.
        let _ = std::fs::create_dir_all("saves");
        rotate_if_large(std::path::Path::new(CRASH_LOG));
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(CRASH_LOG)
        {
            let _ = file.write_all(record.as_bytes());
        }
        rotate_if_large(&crate::world::storage::output_directory("crash.log"));
        // Also keep a copy beside the world saves when that folder differs from
        // the relative one, so the record travels with the save bundle.
        let save_log = crate::world::storage::output_directory("crash.log");
        if save_log != std::path::Path::new(CRASH_LOG) {
            if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&save_log) {
                let _ = file.write_all(record.as_bytes());
            }
        }
        // Keep a separate exportable log. Panic text and backtraces can contain
        // names and local paths, so they stay in the original crash log.
        rotate_if_large(std::path::Path::new(REPORT_LOG));
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(REPORT_LOG)
        {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let (line, column) = info.location().map_or((0, 0), |at| (at.line(), at.column()));
            let _ = file.write_all(format!("{stamp} {line} {column}\n").as_bytes());
        }
        previous(info);
    }));
}

/// Moves an oversized crash log to `<name>.old` (replacing the previous one)
/// so repeated crashes cannot grow the file without bound.
fn rotate_if_large(path: &std::path::Path) {
    const MAX_LOG_BYTES: u64 = 1 << 20;
    if std::fs::metadata(path).is_ok_and(|m| m.len() > MAX_LOG_BYTES) {
        let _ = std::fs::rename(path, path.with_extension("log.old"));
    }
}

/// Build, adapter, seed and recent actions for the crash record. Uses
/// try_lock so a panic while a lock is held cannot deadlock the hook.
fn crash_context() -> String {
    let mut out = format!("build={}\nplatform={}-{}\n", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH);
    out.push_str(if cfg!(debug_assertions) { "profile=debug\n" } else { "profile=release\n" });
    if let Some(start) = START.get() {
        out.push_str(&format!("uptime_s={}\nframes={}\n", start.elapsed().as_secs(), HEARTBEAT.load(std::sync::atomic::Ordering::Relaxed)));
    }
    if let Ok(gpu) = GPU.try_lock() {
        if !gpu.is_empty() {
            out.push_str(&format!("gpu={}\n", *gpu));
        }
    }
    if let Ok(capture) = CAPTURE.try_lock() {
        if let Some(state) = capture.active {
            let (seed, generator, kind) = state.replay;
            out.push_str(&format!("replay_seed={seed}\ngenerator={generator}\nworld_type={kind}\n"));
            out.push_str(&format!(
                "voxel_m={}\nvsync={}\nfxaa={}\natmosphere={}\nview_chunks={}\nlod_start_chunks={}\nlod_levels={}\nautosave={}\n",
                f32::from_bits(state.voxel_meters), state.vsync, state.fxaa, state.atmosphere,
                state.view_chunks, state.lod_start_chunks, state.lod_levels, state.autosave,
            ));
        }
        out.push_str("recent actions (oldest first):\n");
        for label in &capture.actions {
            out.push_str(label);
            out.push('\n');
        }
    }
    out
}

/// Read-only state for the dev engine: no file is written.
pub(crate) fn observe() -> serde_json::Value {
    let uptime = START.get().map(|s| s.elapsed().as_secs());
    let frames = HEARTBEAT.load(std::sync::atomic::Ordering::Relaxed);
    let context = crash_context();
    let context: String = context.chars().take(2048).collect();
    serde_json::json!({
        "has_record": uptime.is_some(),
        "uptime_s": uptime.unwrap_or(0),
        "frames": frames,
        "profile": if cfg!(debug_assertions) { "debug" } else { "release" },
        "context": context,
    })
}

const REPORT_LOG: &str = "saves/report-panic.log";
const HANG_LOG: &str = "saves/report-hang.log";

/// Exportable hang records: timestamps only, newest last, at most 8 shown.
fn hang_tail() -> String {
    let text = std::fs::read_to_string(HANG_LOG).unwrap_or_default();
    let stamps: Vec<u64> = text.lines().filter_map(|l| l.trim().parse().ok()).collect();
    if stamps.is_empty() {
        return "No hang records available.\n".into();
    }
    let skip = stamps.len().saturating_sub(8);
    stamps[skip..].iter().map(|s| format!("hang unix_time={s}\n")).collect()
}
const ACTION_LIMIT: usize = 32;
const SNAPSHOT_FILE: &str = "report-snapshot-v1.txt";
const SNAPSHOT_LIMIT: usize = 2048;
const ACTION_LABELS: [&str; 3] = ["buy study lesson", "buy study materials", "drop inventory item"];

type Replay = (u32, u32, u32);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Checkpoint {
    pub replay: Replay,
    pub voxel_meters: u32,
    pub vsync: bool,
    pub fxaa: bool,
    pub atmosphere: u32,
    pub view_chunks: u32,
    pub lod_start_chunks: u32,
    pub lod_levels: u32,
    pub autosave: bool,
}

struct Capture {
    active: Option<Checkpoint>,
    actions: std::collections::VecDeque<&'static str>,
    dirty: bool,
    retry_at: Option<std::time::Instant>,
}

static GPU: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

pub(crate) fn set_gpu(info: String) {
    if let Ok(mut gpu) = GPU.lock() {
        *gpu = info;
    }
}

static CAPTURE:std::sync::Mutex<Capture> = std::sync::Mutex::new(Capture {
    active: None,
    actions: std::collections::VecDeque::new(),
    dirty: false,
    retry_at: None,
});

pub(crate) enum AcceptedLocalAction {
    Study,
    StudyMaterials,
    DropInventory,
}

pub(crate) fn checkpoint(next: Option<Checkpoint>) {
    let Ok(mut capture) = CAPTURE.lock() else { return };
    if capture.active.map(|state| state.replay) != next.map(|state| state.replay) {
        capture.actions.clear();
        capture.retry_at = None;
    }
    if capture.active != next {
        capture.active = next;
        capture.dirty = next.is_some();
    }
    flush_checkpoint(&mut capture);
}

pub(crate) fn note_action(action: AcceptedLocalAction) {
    let Ok(mut capture) = CAPTURE.lock() else { return };
    if capture.active.is_none() {
        return;
    }
    if capture.actions.len() == ACTION_LIMIT {
        capture.actions.pop_front();
    }
    capture.actions.push_back(ACTION_LABELS[action as usize]);
    capture.dirty = true;
    flush_checkpoint(&mut capture);
}

fn flush_checkpoint(capture: &mut Capture) {
    if !capture.dirty || capture.retry_at.is_some_and(|at| std::time::Instant::now() < at) {
        return;
    }
    let Some(state) = capture.active else { return };
    let (seed, generator, kind) = state.replay;
    let mut snapshot = format!(
        "{seed} {generator} {kind} {} {} {} {} {} {} {} {}\n",
        state.voxel_meters, u8::from(state.vsync), u8::from(state.fxaa), state.atmosphere,
        state.view_chunks, state.lod_start_chunks, state.lod_levels, u8::from(state.autosave),
    );
    for label in &capture.actions {
        snapshot.push_str(label);
        snapshot.push('\n');
    }
    let dir = crate::world::storage::save_directory();
    let saved = publish(&dir, snapshot.as_bytes(), |temporary, _| {
        std::fs::rename(temporary, dir.join(SNAPSHOT_FILE))
    });
    capture.dirty = saved.is_err();
    capture.retry_at = capture.dirty.then(|| std::time::Instant::now() + std::time::Duration::from_secs(1));
}

struct SavedSnapshot {
    replay: Replay,
    settings: String,
    actions: Vec<&'static str>,
}

fn read_snapshot(dir: &std::path::Path) -> std::io::Result<SavedSnapshot> {
    let file = std::fs::File::open(dir.join(SNAPSHOT_FILE))?;
    let mut bytes = String::new();
    std::io::Read::read_to_string(&mut std::io::Read::take(file, (SNAPSHOT_LIMIT + 1) as u64), &mut bytes)?;
    let invalid = || std::io::Error::from(std::io::ErrorKind::InvalidData);
    if bytes.len() > SNAPSHOT_LIMIT || !bytes.ends_with('\n') {
        return Err(invalid());
    }
    let mut lines = bytes.lines();
    let header = lines.next().ok_or_else(invalid)?;
    let values = header.split_whitespace().map(str::parse::<u32>).collect::<Result<Vec<_>, _>>()
        .map_err(|_| invalid())?;
    let [seed, generator, kind, meters, vsync, fxaa, atmosphere, view, lod_start, lod_levels, autosave] = values.as_slice() else {
        return Err(invalid());
    };
    let meters = f32::from_bits(*meters);
    if !meters.is_finite() || meters <= 0.0 || [*vsync, *fxaa, *autosave].into_iter().any(|value| value > 1) {
        return Err(invalid());
    }
    let mut actions = Vec::new();
    for line in lines {
        if actions.len() == ACTION_LIMIT {
            return Err(invalid());
        }
        actions.push(ACTION_LABELS.into_iter().find(|label| *label == line).ok_or_else(invalid)?);
    }
    Ok(SavedSnapshot {
        replay: (*seed, *generator, *kind),
        settings: format!(
            "voxel_m={meters}\nvsync={}\nfxaa={}\natmosphere={atmosphere}\nview_chunks={view}\nlod_start_chunks={lod_start}\nlod_levels={lod_levels}\nautosave={}\n",
            *vsync == 1, *fxaa == 1, *autosave == 1,
        ),
        actions,
    })
}

fn panic_tail(log: &std::path::Path) -> std::io::Result<String> {
    const MAX_BYTES: u64 = 4096;
    let mut file = match std::fs::File::open(log) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Err(err) => return Err(err),
    };
    let start = file.metadata()?.len().saturating_sub(MAX_BYTES);
    std::io::Seek::seek(&mut file, std::io::SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(file, MAX_BYTES), &mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    let complete = text.rsplit_once('\n').map_or("", |(records, _)| records);
    let mut tail = String::new();
    for record in complete.split('\n').skip(usize::from(start != 0)) {
        let mut fields = record.split_whitespace();
        let Some((stamp, line, column)) = fields.next().and_then(|stamp| {
            Some((stamp.parse::<u64>().ok()?, fields.next()?.parse::<u32>().ok()?, fields.next()?.parse::<u32>().ok()?))
        }) else { continue };
        if fields.next().is_none() {
            tail.push_str(&format!("panic unix_time={stamp} line={line} column={column}\n"));
        }
    }
    Ok(tail)
}

pub(crate) fn export_report(seed: u32, generator: u32, kind: u32, settings: &str) -> std::io::Result<String> {
    export_report_at(&crate::world::storage::save_directory(), REPORT_LOG.as_ref(), seed, generator, kind, settings)
}

pub(crate) fn export_report_at(save: &std::path::Path, log: &std::path::Path, seed: u32, generator: u32, kind: u32, settings: &str) -> std::io::Result<String> {
    let actions = CAPTURE.lock().ok().map(|capture| capture.actions.iter().copied().collect::<Vec<_>>());
    write_report(save, log, Some((seed, generator, kind)), Some(settings), actions.as_deref(), "")
}

pub(crate) fn export_last_report(identity: &str) -> std::io::Result<String> {
    let save = crate::world::storage::save_directory();
    let snapshot = read_snapshot(&save).ok();
    write_report(
        &save,
        REPORT_LOG.as_ref(),
        snapshot.as_ref().map(|state| state.replay),
        snapshot.as_ref().map(|state| state.settings.as_str()),
        snapshot.as_ref().map(|state| state.actions.as_slice()),
        identity,
    )
}

fn write_report(
    save: &std::path::Path,
    log: &std::path::Path,
    replay: Option<Replay>,
    settings: Option<&str>,
    actions: Option<&[&str]>,
    identity: &str,
) -> std::io::Result<String> {
    let mut report = format!("Axiom diagnostic report v1\nbuild={}\n", env!("CARGO_PKG_VERSION"));
    report.push_str(&format!("platform={}-{}\n", std::env::consts::OS, std::env::consts::ARCH));
    report.push_str(if cfg!(debug_assertions) { "profile=debug\n" } else { "profile=release\n" });
    if let Some(start) = START.get() {
        report.push_str(&format!("uptime_s={}\nframes={}\n", start.elapsed().as_secs(), HEARTBEAT.load(std::sync::atomic::Ordering::Relaxed)));
    }
    if let Ok(n) = std::thread::available_parallelism() {
        report.push_str(&format!("cpu_threads={n}\n"));
    }
    if let Ok(gpu) = GPU.lock() {
        if !gpu.is_empty() {
            report.push_str(&format!("gpu={}\n", *gpu));
        }
    }
    if let Some((seed, generator, kind)) = replay {
        report.push_str(&format!("replay_seed={seed}\ngenerator={generator}\nworld_type={kind}\n"));
    } else {
        report.push_str("Replay seed and world configuration unavailable.\n");
    }
    report.push_str("\n[settings]\n");
    report.push_str(settings.unwrap_or("Settings snapshot unavailable.\n"));
    report.push_str("\n[recent actions: oldest first]\n");
    match actions {
        None => report.push_str("Recent action snapshot unavailable.\n"),
        Some([]) => report.push_str("No accepted local actions recorded.\n"),
        Some(actions) => {
            for label in actions {
                report.push_str(label);
                report.push('\n');
            }
        }
    }
    report.push_str("\n[structured panic log tail]\n");
    match panic_tail(log) {
        Ok(tail) if !tail.is_empty() => report.push_str(&tail),
        Ok(_) => report.push_str("No structured panic records available.\n"),
        Err(_) => report.push_str("Structured panic log unavailable.\n"),
    }
    report.push_str("\n[hang records]\n");
    report.push_str(&hang_tail());
    report.push_str("\n[gpu device loss]\n");
    match crate::render::device_loss_report() {
        Some(text) => {
            report.push_str(&text);
            report.push('\n');
        }
        None => report.push_str("No device loss reported.\n"),
    }
    let identity = identity.trim();
    if !identity.is_empty() {
        report.push_str(&format!("\n[player-supplied identity]\n{identity:?}\n"));
    }

    let dir = save.join("reports");
    publish(&dir, report.as_bytes(), |temporary, name| {
        std::fs::hard_link(temporary, dir.join(name))
    })
}

fn publish(
    dir: &std::path::Path,
    contents: &[u8],
    commit: impl FnOnce(&std::path::Path, &str) -> std::io::Result<()>,
) -> std::io::Result<String> {
    static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    std::fs::create_dir_all(dir)?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let sequence = SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = format!("report-{stamp}-{}-{sequence}.txt", std::process::id());
    let temporary = dir.join(format!(".{name}.tmp"));
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&temporary)?;
    let written = file.write_all(contents).and_then(|_| file.sync_all());
    drop(file);
    let result = written.and_then(|()| commit(&temporary, &name));
    let _ = std::fs::remove_file(&temporary);
    result.map(|()| name)
}
